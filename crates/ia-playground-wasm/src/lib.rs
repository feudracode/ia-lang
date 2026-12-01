//! Zero-backend Browser Playground compiler entrypoints (`wasm32-unknown-unknown`).
//!
//! Compiles the complete IA frontend (`lexer` -> `parser` -> `typeck` -> `surface` -> `ir`)
//! and `ia-codegen-wasm` into a standalone WebAssembly module with zero OS dependencies
//! and zero JS-bundler tooling required.

use ia_diagnostics::{Diagnostic, DiagnosticCategory, DiagnosticReport, Severity};
use serde::Serialize;
use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;

thread_local! {
    static RESULT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static LAST_WASM_CACHE: RefCell<Option<(String, Vec<u8>)>> = const { RefCell::new(None) };
}

fn cache_wasm(source: &str, bytes: &[u8]) {
    LAST_WASM_CACHE.with(|c| {
        *c.borrow_mut() = Some((source.to_string(), bytes.to_vec()));
    });
}

fn get_cached_wasm(source: &str) -> Option<Vec<u8>> {
    LAST_WASM_CACHE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(s, _)| s == source)
            .map(|(_, b)| b.clone())
    })
}

fn set_result(bytes: Vec<u8>) {
    RESULT_BUF.with(|b| {
        *b.borrow_mut() = bytes;
    });
}

/// # Safety
///
/// If `ptr` is non-null and `len > 0`, `ptr` must be valid for reads of `len` bytes.
unsafe fn read_utf8_slice(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(slice).into_owned()
}

fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(|d| d.severity == Severity::Error)
}

/// Core compilation helper usable both from native Rust tests and WASM exports.
pub fn check_source_json(source: &str) -> (bool, String) {
    let parsed = ia_parser::parse(source, "playground.ia");
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, source, "playground.ia");
    diags.extend(checked.diagnostics);
    let report = DiagnosticReport::from_diagnostics(diags);
    (report.ok, report.to_json_pretty())
}

#[derive(Serialize)]
pub struct PlaygroundTestMeta {
    pub display_name: String,
    pub export_name: String,
}

#[derive(Serialize)]
pub struct PlaygroundCompileInfo {
    pub ok: bool,
    pub has_main: bool,
    pub has_mvu: bool,
    pub tests: Vec<PlaygroundTestMeta>,
    pub wasm_bytes_len: usize,
    pub diagnostics: Vec<Diagnostic>,
}

/// Compile `.ia` source into validated WASM bytes (or return structured diagnostics JSON).
pub fn compile_source_wasm(source: &str) -> Result<Vec<u8>, String> {
    if let Some(cached) = get_cached_wasm(source) {
        return Ok(cached);
    }
    let parsed = ia_parser::parse(source, "playground.ia");
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, source, "playground.ia");
    diags.extend(checked.diagnostics.clone());
    if has_errors(&diags) {
        return Err(DiagnosticReport::from_diagnostics(diags).to_json_pretty());
    }
    let ir = ia_ir::lower(&parsed.program, &checked);
    let wasm = ia_codegen_wasm::compile_wasm(&ir).map_err(|e| {
        serde_json::json!({
            "ok": false,
            "diagnostics": [{
                "code": "E0500",
                "severity": "error",
                "category": "codegen",
                "file": "playground.ia",
                "span": { "start": 0, "end": 0, "line": 1, "col": 1, "end_line": 1, "end_col": 1 },
                "message": e
            }]
        })
        .to_string()
    })?;
    cache_wasm(source, &wasm);
    Ok(wasm)
}

/// Compile `.ia` source and return metadata JSON (`has_main`, `has_mvu`, `tests`, `diagnostics`).
pub fn compile_info_json(source: &str) -> (bool, String) {
    let parsed = ia_parser::parse(source, "playground.ia");
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, source, "playground.ia");
    diags.extend(checked.diagnostics.clone());
    if has_errors(&diags) {
        let info = PlaygroundCompileInfo {
            ok: false,
            has_main: false,
            has_mvu: false,
            tests: vec![],
            wasm_bytes_len: 0,
            diagnostics: diags,
        };
        return (false, serde_json::to_string_pretty(&info).unwrap());
    }
    let ir = ia_ir::lower(&parsed.program, &checked);
    let wasm_len = match ia_codegen_wasm::compile_wasm(&ir) {
        Ok(b) => {
            let len = b.len();
            cache_wasm(source, &b);
            len
        }
        Err(_) => 0,
    };
    let info = PlaygroundCompileInfo {
        ok: true,
        has_main: ir.main_fn.is_some(),
        has_mvu: ir.has_mvu,
        tests: ir
            .tests
            .iter()
            .map(|t| PlaygroundTestMeta {
                display_name: t.display_name.clone(),
                export_name: t.export_name.clone(),
            })
            .collect(),
        wasm_bytes_len: wasm_len,
        diagnostics: diags,
    };
    (true, serde_json::to_string_pretty(&info).unwrap())
}

#[derive(Serialize)]
struct SurfaceReport {
    surface: String,
    source_chars: usize,
    surface_chars: usize,
    reduction_pct: f64,
}

/// Extract compact LLM API surface as JSON.
pub fn surface_json(source: &str, include_private: bool) -> String {
    let parsed = ia_parser::parse(source, "playground.ia");
    let surface = ia_surface::extract_surface(
        "playground",
        &parsed.program,
        &ia_surface::SurfaceOptions { include_private },
    );
    let reduction = if source.is_empty() {
        0.0
    } else {
        (100.0 * (1.0 - (surface.len() as f64 / source.len() as f64))).max(0.0)
    };
    serde_json::to_string_pretty(&SurfaceReport {
        source_chars: source.len(),
        surface_chars: surface.len(),
        reduction_pct: (reduction * 10.0).round() / 10.0,
        surface,
    })
    .unwrap()
}

/// Inspect lowered backend-agnostic TypedIR.
pub fn lower_ir_text(source: &str) -> Result<String, String> {
    let parsed = ia_parser::parse(source, "playground.ia");
    let mut diags = parsed.diagnostics;
    let checked = ia_typeck::check(&parsed.program, source, "playground.ia");
    diags.extend(checked.diagnostics.clone());
    if has_errors(&diags) {
        return Err(DiagnosticReport::from_diagnostics(diags).to_json_pretty());
    }
    let ir = ia_ir::lower(&parsed.program, &checked);
    Ok(format!("{ir}"))
}

/// Format `.ia` source into canonical style.
pub fn format_source(source: &str) -> Result<String, String> {
    let parsed = ia_parser::parse(source, "playground.ia");
    let parse_errs: Vec<_> = parsed
        .diagnostics
        .into_iter()
        .filter(|d| matches!(d.category, DiagnosticCategory::Lexer | DiagnosticCategory::Syntax))
        .collect();
    if !parse_errs.is_empty() {
        return Err(DiagnosticReport::from_diagnostics(parse_errs).to_json_pretty());
    }
    Ok(ia_ast::fmt_ast::format_program(&parsed.program))
}

// === C / WASM FFI exports for browser JavaScript host ===

#[unsafe(no_mangle)]
pub extern "C" fn ia_alloc(len: usize) -> *mut u8 {
    let size = len.max(1);
    let layout = Layout::from_size_align(size, 1).unwrap();
    unsafe { alloc(layout) }
}

/// # Safety
///
/// If `ptr` is non-null, it must have been allocated by [`ia_alloc`] with the same `len`
/// and not yet deallocated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    let size = len.max(1);
    let layout = Layout::from_size_align(size, 1).unwrap();
    unsafe { dealloc(ptr, layout) }
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_result_ptr() -> *const u8 {
    RESULT_BUF.with(|b| b.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn ia_result_len() -> usize {
    RESULT_BUF.with(|b| b.borrow().len())
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_check_json(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    let (ok, json) = check_source_json(&src);
    set_result(json.into_bytes());
    i32::from(ok)
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_compile_wasm(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    match compile_source_wasm(&src) {
        Ok(wasm_bytes) => {
            set_result(wasm_bytes);
            1
        }
        Err(err_json) => {
            set_result(err_json.into_bytes());
            0
        }
    }
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_compile_info_json(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    let (ok, json) = compile_info_json(&src);
    set_result(json.into_bytes());
    i32::from(ok)
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_surface(
    src_ptr: *const u8,
    src_len: usize,
    include_private: i32,
) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    let json = surface_json(&src, include_private != 0);
    set_result(json.into_bytes());
    1
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_ir(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    match lower_ir_text(&src) {
        Ok(ir_text) => {
            set_result(ir_text.into_bytes());
            1
        }
        Err(err_json) => {
            set_result(err_json.into_bytes());
            0
        }
    }
}

/// # Safety
///
/// If `src_ptr` is non-null and `src_len > 0`, `src_ptr` must be valid for reads of `src_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ia_fmt(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = unsafe { read_utf8_slice(src_ptr, src_len) };
    match format_source(&src) {
        Ok(formatted) => {
            set_result(formatted.into_bytes());
            1
        }
        Err(err_json) => {
            set_result(err_json.into_bytes());
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playground_checks_compiles_surfaces_and_formats() {
        let src = r#"
pub fn double(x: i64) -> i64 [pure]
    ensures(r => r == x * 2)
{
    x * 2
}

pub fn main() [io] {
    println(double(21))
}
"#;
        let (ok, json) = check_source_json(src);
        assert!(ok, "check failed: {json}");
        let wasm = compile_source_wasm(src).expect("wasm compile");
        assert!(wasm.starts_with(b"\0asm"), "valid WASM magic header");

        let (info_ok, info_json) = compile_info_json(src);
        assert!(info_ok);
        assert!(info_json.contains("\"has_main\": true"));

        let surf = surface_json(src, false);
        assert!(surf.contains("pub fn double"));

        let ir = lower_ir_text(src).expect("ir");
        assert!(ir.contains("TypedIR Module"));

        let formatted = format_source(src).expect("fmt");
        assert!(formatted.contains("pub fn double"));
    }

    #[test]
    fn playground_returns_effect_patch_on_violation() {
        let bad = "fn oops(x: i64) -> i64 [pure] { println(x)\n x }";
        let (ok, json) = check_source_json(bad);
        assert!(!ok);
        assert!(json.contains("E0302"));
        assert!(json.contains("suggested_patches"));
        assert!(compile_source_wasm(bad).is_err());
    }

    #[test]
    fn playground_ffi_roundtrip_and_null_edge_cases() {
        let src = b"pub fn main() [io] { println(42) }";
        let ptr = ia_alloc(src.len());
        assert!(!ptr.is_null());
        unsafe {
            std::ptr::copy_nonoverlapping(src.as_ptr(), ptr, src.len());
            assert_eq!(ia_check_json(ptr, src.len()), 1);
            let chk = std::slice::from_raw_parts(ia_result_ptr(), ia_result_len());
            let chk_str = std::str::from_utf8(chk).unwrap();
            assert!(chk_str.contains("\"ok\": true"));

            assert_eq!(ia_compile_wasm(ptr, src.len()), 1);
            let wasm = std::slice::from_raw_parts(ia_result_ptr(), ia_result_len());
            assert!(wasm.starts_with(b"\0asm"));

            assert_eq!(ia_compile_info_json(ptr, src.len()), 1);
            assert_eq!(ia_surface(ptr, src.len(), 0), 1);
            assert_eq!(ia_ir(ptr, src.len()), 1);
            assert_eq!(ia_fmt(ptr, src.len()), 1);

            ia_dealloc(ptr, src.len());

            // Edge cases: null pointer and zero-length buffers should never UB or crash
            ia_dealloc(std::ptr::null_mut(), 0);
            assert_eq!(ia_check_json(std::ptr::null(), 0), 1);
            assert_eq!(ia_check_json(std::ptr::null(), 16), 1);
            let zero_ptr = ia_alloc(0);
            assert!(!zero_ptr.is_null());
            assert_eq!(ia_fmt(zero_ptr, 0), 1);
            ia_dealloc(zero_ptr, 0);
        }
    }
}
