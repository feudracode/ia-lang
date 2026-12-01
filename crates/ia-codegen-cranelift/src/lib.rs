//! Native machine-code backend (x86_64 / ARM64) powered by Cranelift in pure Rust.
//!
//! Supports two execution modes from the exact same `TypedIR`:
//! - **JIT execution** (`run_jit`): compiles directly to native machine code in memory
//!   with captured stdout, thread-local arena allocation (zero leaks), and UB-free trap propagation.
//! - **AOT object compilation** (`compile_object`): emits a real ELF/Mach-O `.o` object file
//!   that can be linked into a standalone native executable.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types;
use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ia_ir::*;
use std::cell::RefCell;

/// Result of running a function via native Cranelift JIT.
#[derive(Debug, Clone)]
pub struct NativeRunResult {
    pub stdout: String,
    pub trap: Option<String>,
}

// Thread-local execution context for safe, leak-free JIT execution.
struct JitCtx {
    stdout: String,
    trap: Option<String>,
    allocations: Vec<Box<[u8]>>,
}

impl JitCtx {
    fn new() -> Self {
        Self {
            stdout: String::new(),
            trap: None,
            allocations: Vec::new(),
        }
    }
}

thread_local! {
    static JIT_CTX: RefCell<JitCtx> = RefCell::new(JitCtx::new());
}

unsafe fn read_ia_str(ptr: i64) -> String {
    if ptr == 0 {
        return String::new();
    }
    let raw = ptr as *const u8;
    let len = unsafe { *(raw as *const i64) } as usize;
    let slice = unsafe { std::slice::from_raw_parts(raw.add(8), len) };
    String::from_utf8_lossy(slice).into_owned()
}

extern "C" fn rt_print_i64(v: i64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&v.to_string()));
}

extern "C" fn rt_print_u64(v: i64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&(v as u64).to_string()));
}

extern "C" fn rt_print_f64(v: f64) {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&format_f64_canonical(v)));
}

extern "C" fn rt_print_bool(v: i64) {
    JIT_CTX.with(|c| {
        c.borrow_mut()
            .stdout
            .push_str(if v != 0 { "true" } else { "false" })
    });
}

extern "C" fn rt_print_str(ptr: i64) {
    let s = unsafe { read_ia_str(ptr) };
    JIT_CTX.with(|c| c.borrow_mut().stdout.push_str(&s));
}

extern "C" fn rt_print_newline() {
    JIT_CTX.with(|c| c.borrow_mut().stdout.push('\n'));
}

extern "C" fn rt_alloc(size: i64) -> i64 {
    let bytes = ((size.max(8) as usize) + 7) & !7;
    let mut buf = vec![0u8; bytes].into_boxed_slice();
    let ptr = buf.as_mut_ptr() as i64;
    JIT_CTX.with(|c| c.borrow_mut().allocations.push(buf));
    ptr
}

extern "C" fn rt_str_eq(a: i64, b: i64) -> i64 {
    if a == b {
        return 1;
    }
    if a == 0 || b == 0 {
        return 0;
    }
    unsafe {
        let pa = a as *const u8;
        let pb = b as *const u8;
        let la = *(pa as *const i64) as usize;
        let lb = *(pb as *const i64) as usize;
        if la != lb {
            return 0;
        }
        let sa = std::slice::from_raw_parts(pa.add(8), la);
        let sb = std::slice::from_raw_parts(pb.add(8), lb);
        i64::from(sa == sb)
    }
}

extern "C" fn rt_trap(msg_ptr: i64) {
    let msg = unsafe { read_ia_str(msg_ptr) };
    JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        if ctx.trap.is_none() {
            ctx.trap = Some(msg);
        }
    });
}

extern "C" fn rt_is_trapped() -> i64 {
    JIT_CTX.with(|c| i64::from(c.borrow().trap.is_some()))
}

extern "C" fn rt_memcpy(dst: i64, src: i64, len: i64) {
    if len <= 0 || dst == 0 || src == 0 {
        return;
    }
    unsafe {
        std::ptr::copy(src as *const u8, dst as *mut u8, len as usize);
    }
}

pub fn format_f64_canonical(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// Compile `ir_module` to native machine code in memory via Cranelift JIT
/// and execute the exported zero-argument function `entry_name`.
pub fn run_jit(ir_module: &IrModule, entry_name: &str) -> Result<NativeRunResult, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("is_pic", "false")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    jit_builder.symbol("ia_rt_print_i64", rt_print_i64 as *const u8);
    jit_builder.symbol("ia_rt_print_u64", rt_print_u64 as *const u8);
    jit_builder.symbol("ia_rt_print_f64", rt_print_f64 as *const u8);
    jit_builder.symbol("ia_rt_print_bool", rt_print_bool as *const u8);
    jit_builder.symbol("ia_rt_print_str", rt_print_str as *const u8);
    jit_builder.symbol("ia_rt_print_newline", rt_print_newline as *const u8);
    jit_builder.symbol("ia_rt_alloc", rt_alloc as *const u8);
    jit_builder.symbol("ia_rt_str_eq", rt_str_eq as *const u8);
    jit_builder.symbol("ia_rt_trap", rt_trap as *const u8);
    jit_builder.symbol("ia_rt_is_trapped", rt_is_trapped as *const u8);
    jit_builder.symbol("ia_rt_memcpy", rt_memcpy as *const u8);

    let mut module = JITModule::new(jit_builder);
    let fn_ids = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let target_ir = ir_module
        .functions
        .iter()
        .find(|f| f.name == entry_name)
        .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
    let func_id = fn_ids[target_ir.id.0 as usize];
    let code_ptr = module.get_finalized_function(func_id);

    // Reset thread-local runtime context
    JIT_CTX.with(|c| *c.borrow_mut() = JitCtx::new());

    match target_ir.ret_ty {
        IrType::Void => {
            let f: extern "C" fn() = unsafe { std::mem::transmute(code_ptr) };
            f();
        }
        IrType::I64 => {
            let f: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code_ptr) };
            let _ = f();
        }
        IrType::F64 => {
            let f: extern "C" fn() -> f64 = unsafe { std::mem::transmute(code_ptr) };
            let _ = f();
        }
    }

    let result = JIT_CTX.with(|c| {
        let mut ctx = c.borrow_mut();
        let res = NativeRunResult {
            stdout: std::mem::take(&mut ctx.stdout),
            trap: ctx.trap.take(),
        };
        ctx.allocations.clear();
        res
    });

    Ok(result)
}

/// Compile `ir_module` ONCE via Cranelift JIT and execute each zero-argument entry function in `entries`.
pub fn run_jit_batch(
    ir_module: &IrModule,
    entries: &[String],
) -> Result<Vec<NativeRunResult>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("is_pic", "false")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    jit_builder.symbol("ia_rt_print_i64", rt_print_i64 as *const u8);
    jit_builder.symbol("ia_rt_print_u64", rt_print_u64 as *const u8);
    jit_builder.symbol("ia_rt_print_f64", rt_print_f64 as *const u8);
    jit_builder.symbol("ia_rt_print_bool", rt_print_bool as *const u8);
    jit_builder.symbol("ia_rt_print_str", rt_print_str as *const u8);
    jit_builder.symbol("ia_rt_print_newline", rt_print_newline as *const u8);
    jit_builder.symbol("ia_rt_alloc", rt_alloc as *const u8);
    jit_builder.symbol("ia_rt_str_eq", rt_str_eq as *const u8);
    jit_builder.symbol("ia_rt_trap", rt_trap as *const u8);
    jit_builder.symbol("ia_rt_is_trapped", rt_is_trapped as *const u8);
    jit_builder.symbol("ia_rt_memcpy", rt_memcpy as *const u8);

    let mut module = JITModule::new(jit_builder);
    let fn_ids = compile_into_module(&mut module, ir_module, true)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let mut results = Vec::with_capacity(entries.len());
    for entry_name in entries {
        let target_ir = ir_module
            .functions
            .iter()
            .find(|f| f.name == *entry_name)
            .ok_or_else(|| format!("entry function `{entry_name}` not found"))?;
        let func_id = fn_ids[target_ir.id.0 as usize];
        let code_ptr = module.get_finalized_function(func_id);

        JIT_CTX.with(|c| *c.borrow_mut() = JitCtx::new());
        match target_ir.ret_ty {
            IrType::Void => {
                let f: extern "C" fn() = unsafe { std::mem::transmute(code_ptr) };
                f();
            }
            IrType::I64 => {
                let f: extern "C" fn() -> i64 = unsafe { std::mem::transmute(code_ptr) };
                let _ = f();
            }
            IrType::F64 => {
                let f: extern "C" fn() -> f64 = unsafe { std::mem::transmute(code_ptr) };
                let _ = f();
            }
        }
        let res = JIT_CTX.with(|c| {
            let mut ctx = c.borrow_mut();
            let out = NativeRunResult {
                stdout: std::mem::take(&mut ctx.stdout),
                trap: ctx.trap.take(),
            };
            ctx.allocations.clear();
            out
        });
        results.push(res);
    }

    Ok(results)
}

/// Compile `ir_module` into a standalone native object file (`.o` ELF/Mach-O).
pub fn compile_object(ir_module: &IrModule) -> Result<Vec<u8>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| e.to_string())?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| e.to_string())?;

    let isa_builder = cranelift_native::builder().map_err(|e| e.to_string())?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| e.to_string())?;

    let obj_builder = ObjectBuilder::new(
        isa,
        "ia_module",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|e| e.to_string())?;

    let mut module = ObjectModule::new(obj_builder);
    compile_into_module(&mut module, ir_module, false)?;
    let product = module.finish();
    product.emit().map_err(|e| e.to_string())
}

/// Minimal C runtime shim source linked with Cranelift `.o` files to produce
/// a standalone native executable (`ia build --target native`).
pub const NATIVE_RUNTIME_SHIM_C: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

void ia_rt_print_i64(int64_t v) { printf("%lld", (long long)v); }
void ia_rt_print_u64(int64_t v) { printf("%llu", (unsigned long long)(uint64_t)v); }
void ia_rt_print_f64(double v) {
    if (isfinite(v) && floor(v) == v) { printf("%.1f", v); }
    else { printf("%g", v); }
}
void ia_rt_print_bool(int64_t v) { fputs(v ? "true" : "false", stdout); }
void ia_rt_print_str(int64_t ptr) {
    if (!ptr) return;
    const uint8_t* raw = (const uint8_t*)(uintptr_t)ptr;
    int64_t len = *(const int64_t*)raw;
    fwrite(raw + 8, 1, (size_t)len, stdout);
}
void ia_rt_print_newline(void) { putchar('\n'); }
int64_t ia_rt_alloc(int64_t size) {
    size_t n = (size < 8) ? 8 : (size_t)((size + 7) & ~7);
    void* p = calloc(1, n);
    if (!p) { fprintf(stderr, "ia: out of memory\n"); exit(1); }
    return (int64_t)(uintptr_t)p;
}
int64_t ia_rt_str_eq(int64_t a, int64_t b) {
    if (a == b) return 1;
    if (!a || !b) return 0;
    const uint8_t* pa = (const uint8_t*)(uintptr_t)a;
    const uint8_t* pb = (const uint8_t*)(uintptr_t)b;
    int64_t la = *(const int64_t*)pa;
    int64_t lb = *(const int64_t*)pb;
    if (la != lb) return 0;
    return memcmp(pa + 8, pb + 8, (size_t)la) == 0 ? 1 : 0;
}
void ia_rt_trap(int64_t msg_ptr) {
    fputs("ia runtime trap: ", stderr);
    if (msg_ptr) {
        const uint8_t* raw = (const uint8_t*)(uintptr_t)msg_ptr;
        int64_t len = *(const int64_t*)raw;
        fwrite(raw + 8, 1, (size_t)len, stderr);
    }
    fputc('\n', stderr);
    exit(1);
}
int64_t ia_rt_is_trapped(void) { return 0; }
void ia_rt_memcpy(int64_t dst, int64_t src, int64_t len) {
    if (len <= 0 || !dst || !src) return;
    memmove((void*)(uintptr_t)dst, (const void*)(uintptr_t)src, (size_t)len);
}

extern void ia_user_main(void);
int main(void) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ia_user_main();
    return 0;
}
"#;

/// Link a compiled Cranelift object file with the C runtime shim into a standalone native executable.
/// Supports `cc` on Linux/macOS and automatically discovers MSVC (`cl.exe` via `vswhere.exe`) or `cc`/`clang`/`gcc` on Windows.
pub fn link_native_executable(
    obj_bytes: &[u8],
    out_path: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();

    #[cfg(windows)]
    {
        let final_out = if out_path.extension().is_none() {
            out_path.with_extension("exe")
        } else {
            out_path.to_path_buf()
        };
        let obj_path = tmp_dir.join(format!("ia_build_{pid}_{seq}.obj"));
        let shim_path = tmp_dir.join(format!("ia_shim_{pid}_{seq}.c"));
        let shim_obj = tmp_dir.join(format!("ia_shim_{pid}_{seq}.obj"));

        std::fs::write(&obj_path, obj_bytes)
            .map_err(|e| format!("error writing object file: {e}"))?;
        std::fs::write(&shim_path, NATIVE_RUNTIME_SHIM_C)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let cleanup = || {
            let _ = std::fs::remove_file(&obj_path);
            let _ = std::fs::remove_file(&shim_path);
            let _ = std::fs::remove_file(&shim_obj);
        };

        // 1. Try POSIX-style compilers if present in PATH (`cc`, `clang`, `gcc`)
        for compiler in ["cc", "clang", "gcc"] {
            if let Ok(status) = Command::new(compiler)
                .arg(&obj_path)
                .arg(&shim_path)
                .arg("-lm")
                .arg("-o")
                .arg(&final_out)
                .status()
            {
                cleanup();
                if status.success() {
                    return Ok(final_out);
                }
                return Err(format!("linker `{compiler}` exited with status {status}"));
            }
        }

        // 2. Discover Visual Studio MSVC toolchain via `vswhere.exe`
        let vswhere = std::path::Path::new(
            r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe",
        );
        let vs_install = if vswhere.exists() {
            Command::new(vswhere)
                .args([
                    "-latest",
                    "-products",
                    "*",
                    "-requires",
                    "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                    "-property",
                    "installationPath",
                ])
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if s.is_empty() { None } else { Some(s) }
                    } else {
                        None
                    }
                })
        } else {
            None
        };

        let out_abs = if final_out.is_absolute() {
            final_out.clone()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("cwd error: {e}"))?
                .join(&final_out)
        };

        let bat_path = tmp_dir.join(format!("ia_link_{pid}_{seq}.bat"));
        let status = if let Some(vs_root) = vs_install {
            let vcvars = std::path::PathBuf::from(&vs_root)
                .join("VC")
                .join("Auxiliary")
                .join("Build")
                .join("vcvars64.bat");
            let bat_content = format!(
                "@echo off\r\ncall \"{}\" >NUL 2>&1\r\ncl /nologo /O2 /Fo:\"{}\" /Fe:\"{}\" \"{}\" \"{}\"\r\n",
                vcvars.display(),
                shim_obj.display(),
                out_abs.display(),
                obj_path.display(),
                shim_path.display()
            );
            std::fs::write(&bat_path, bat_content)
                .map_err(|e| format!("error writing linker script: {e}"))?;
            Command::new("cmd").arg("/C").arg(&bat_path).output()
        } else {
            Command::new("cl")
                .arg("/nologo")
                .arg("/O2")
                .arg(format!("/Fo:{}", shim_obj.display()))
                .arg(format!("/Fe:{}", out_abs.display()))
                .arg(&obj_path)
                .arg(&shim_path)
                .output()
        };

        let _ = std::fs::remove_file(&bat_path);
        cleanup();

        match status {
            Ok(out) if out.status.success() => Ok(final_out),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                Err(format!(
                    "MSVC linker failed ({}):\n{stdout}\n{stderr}",
                    out.status
                ))
            }
            Err(e) => Err(format!(
                "failed to invoke native linker (`cc`/`cl.exe`): {e}"
            )),
        }
    }

    #[cfg(not(windows))]
    {
        let obj_path = tmp_dir.join(format!("ia_build_{pid}_{seq}.o"));
        let shim_path = tmp_dir.join(format!("ia_shim_{pid}_{seq}.c"));

        std::fs::write(&obj_path, obj_bytes)
            .map_err(|e| format!("error writing object file: {e}"))?;
        std::fs::write(&shim_path, NATIVE_RUNTIME_SHIM_C)
            .map_err(|e| format!("error writing runtime shim: {e}"))?;

        let status = Command::new("cc")
            .arg(&obj_path)
            .arg(&shim_path)
            .arg("-lm")
            .arg("-o")
            .arg(out_path)
            .status();

        let _ = std::fs::remove_file(&obj_path);
        let _ = std::fs::remove_file(&shim_path);

        match status {
            Ok(s) if s.success() => Ok(out_path.to_path_buf()),
            Ok(s) => Err(format!("linker exited with status {s}")),
            Err(e) => Err(format!("failed to invoke system linker `cc`: {e}")),
        }
    }
}

struct RtFuncs {
    print_i64: FuncId,
    print_u64: FuncId,
    print_f64: FuncId,
    print_bool: FuncId,
    print_str: FuncId,
    print_newline: FuncId,
    alloc: FuncId,
    str_eq: FuncId,
    trap: FuncId,
    is_trapped: FuncId,
    memcpy: FuncId,
}

fn compile_into_module<M: Module>(
    module: &mut M,
    ir_module: &IrModule,
    jit_mode: bool,
) -> Result<Vec<FuncId>, String> {
    let target_config = module.target_config();
    let ptr_ty = target_config.pointer_type();

    // 1. Declare runtime helper imports
    let rt = RtFuncs {
        print_i64: declare_rt(module, "ia_rt_print_i64", &[types::I64], &[])?,
        print_u64: declare_rt(module, "ia_rt_print_u64", &[types::I64], &[])?,
        print_f64: declare_rt(module, "ia_rt_print_f64", &[types::F64], &[])?,
        print_bool: declare_rt(module, "ia_rt_print_bool", &[types::I64], &[])?,
        print_str: declare_rt(module, "ia_rt_print_str", &[types::I64], &[])?,
        print_newline: declare_rt(module, "ia_rt_print_newline", &[], &[])?,
        alloc: declare_rt(module, "ia_rt_alloc", &[types::I64], &[types::I64])?,
        str_eq: declare_rt(module, "ia_rt_str_eq", &[types::I64, types::I64], &[types::I64])?,
        trap: declare_rt(module, "ia_rt_trap", &[types::I64], &[])?,
        is_trapped: declare_rt(module, "ia_rt_is_trapped", &[], &[types::I64])?,
        memcpy: declare_rt(
            module,
            "ia_rt_memcpy",
            &[types::I64, types::I64, types::I64],
            &[],
        )?,
    };

    // 2. Define static string data objects `{ len: i64, bytes: [u8] }`
    let mut data_ids: Vec<DataId> = Vec::with_capacity(ir_module.strings.len());
    for (i, s) in ir_module.strings.iter().enumerate() {
        let mut bytes = Vec::with_capacity(8 + s.len());
        bytes.extend_from_slice(&(s.len() as i64).to_le_bytes());
        bytes.extend_from_slice(s.as_bytes());
        let mut desc = DataDescription::new();
        desc.define(bytes.into_boxed_slice());
        desc.set_align(8);
        let did = module
            .declare_data(&format!("__ia_str_{i}"), Linkage::Local, false, false)
            .map_err(|e| e.to_string())?;
        module.define_data(did, &desc).map_err(|e| e.to_string())?;
        data_ids.push(did);
    }

    // 3. Declare all user functions
    let mut user_fn_ids = Vec::with_capacity(ir_module.functions.len());
    for func in &ir_module.functions {
        let mut sig = module.make_signature();
        for p in &func.params {
            sig.params.push(AbiParam::new(ir_to_cl_ty(p.ty)));
        }
        if func.ret_ty != IrType::Void {
            sig.returns.push(AbiParam::new(ir_to_cl_ty(func.ret_ty)));
        }
        let symbol_name = if !jit_mode && func.name == "main" {
            "ia_user_main".to_string()
        } else {
            func.name.clone()
        };
        let linkage = if func.exported {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let fid = module
            .declare_function(&symbol_name, linkage, &sig)
            .map_err(|e| e.to_string())?;
        user_fn_ids.push(fid);
    }

    // 4. Compile each user function body
    let mut fn_ctx = FunctionBuilderContext::new();
    let mut ctx = module.make_context();

    for func in &ir_module.functions {
        ctx.func.signature = module.make_signature();
        for p in &func.params {
            ctx.func
                .signature
                .params
                .push(AbiParam::new(ir_to_cl_ty(p.ty)));
        }
        if func.ret_ty != IrType::Void {
            ctx.func
                .signature
                .returns
                .push(AbiParam::new(ir_to_cl_ty(func.ret_ty)));
        }

        let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fn_ctx);
        let entry_block = builder.create_block();
        builder.append_block_params_for_function_params(entry_block);
        builder.switch_to_block(entry_block);
        builder.seal_block(entry_block);

        // Declare variables for params + locals
        let total_vars = func.params.len() + func.locals.len();
        let mut vars = Vec::with_capacity(total_vars);

        for (i, p) in func.params.iter().enumerate() {
            let var = builder.declare_var(ir_to_cl_ty(p.ty));
            let val = builder.block_params(entry_block)[i];
            builder.def_var(var, val);
            vars.push(var);
        }
        for l in &func.locals {
            let cl_ty = ir_to_cl_ty(l.ty);
            let var = builder.declare_var(cl_ty);
            let zero = if cl_ty == types::F64 {
                builder.ins().f64const(0.0)
            } else {
                builder.ins().iconst(types::I64, 0)
            };
            builder.def_var(var, zero);
            vars.push(var);
        }

        let mut compiler = ClFnCompiler {
            module,
            builder,
            vars,
            rt: &rt,
            user_fn_ids: &user_fn_ids,
            data_ids: &data_ids,
            ptr_ty,
            ret_ty: func.ret_ty,
            jit_mode,
            terminated: false,
            loop_stack: Vec::new(),
        };

        compiler.compile_stmts(&func.body);

        if !compiler.terminated {
            compiler.emit_default_return();
        }

        compiler.builder.finalize(target_config);

        let fid = user_fn_ids[func.id.0 as usize];
        module
            .define_function(fid, &mut ctx)
            .map_err(|e| format!("Cranelift error in `{}`: {e:?}", func.name))?;
        module.clear_context(&mut ctx);
    }

    Ok(user_fn_ids)
}

fn declare_rt<M: Module>(
    module: &mut M,
    name: &str,
    params: &[types::Type],
    rets: &[types::Type],
) -> Result<FuncId, String> {
    let mut sig = module.make_signature();
    for &p in params {
        sig.params.push(AbiParam::new(p));
    }
    for &r in rets {
        sig.returns.push(AbiParam::new(r));
    }
    module
        .declare_function(name, Linkage::Import, &sig)
        .map_err(|e| e.to_string())
}

fn ir_to_cl_ty(ty: IrType) -> types::Type {
    match ty {
        IrType::F64 => types::F64,
        _ => types::I64,
    }
}

struct ClFnCompiler<'a, M: Module> {
    module: &'a mut M,
    builder: FunctionBuilder<'a>,
    vars: Vec<Variable>,
    rt: &'a RtFuncs,
    user_fn_ids: &'a [FuncId],
    data_ids: &'a [DataId],
    ptr_ty: types::Type,
    ret_ty: IrType,
    jit_mode: bool,
    terminated: bool,
    loop_stack: Vec<(cranelift_codegen::ir::Block, cranelift_codegen::ir::Block)>,
}

impl<'a, M: Module> ClFnCompiler<'a, M> {
    fn emit_default_return(&mut self) {
        match self.ret_ty {
            IrType::Void => {
                self.builder.ins().return_(&[]);
            }
            IrType::I64 => {
                let z = self.builder.ins().iconst(types::I64, 0);
                self.builder.ins().return_(&[z]);
            }
            IrType::F64 => {
                let z = self.builder.ins().f64const(0.0);
                self.builder.ins().return_(&[z]);
            }
        }
        self.terminated = true;
    }

    fn call_rt(&mut self, fid: FuncId, args: &[Value]) -> Vec<Value> {
        let fref = self.module.declare_func_in_func(fid, self.builder.func);
        let call = self.builder.ins().call(fref, args);
        self.builder.inst_results(call).to_vec()
    }

    fn compile_stmts(&mut self, stmts: &[IrStmt]) {
        for stmt in stmts {
            if self.terminated {
                break;
            }
            self.compile_stmt(stmt);
        }
    }

    fn compile_stmt(&mut self, stmt: &IrStmt) {
        match stmt {
            IrStmt::SetLocal { local, value } => {
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder.def_var(self.vars[local.0 as usize], v);
                }
            }
            IrStmt::StoreI64 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreF64 { ptr, offset, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), v, p, *offset);
                }
            }
            IrStmt::StoreU8 { ptr, value } => {
                let p = self.compile_expr(ptr);
                let v = self.compile_expr(value);
                if !self.terminated {
                    self.builder.ins().istore8(MemFlagsData::new(), v, p, 0);
                }
            }
            IrStmt::MemCopy { dst, src, len } => {
                let d = self.compile_expr(dst);
                let s = self.compile_expr(src);
                let l = self.compile_expr(len);
                if !self.terminated {
                    self.call_rt(self.rt.memcpy, &[d, s, l]);
                }
            }
            IrStmt::Expr(expr) => {
                let _ = self.compile_expr(expr);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let c = self.compile_expr(cond);
                if self.terminated {
                    return;
                }
                let then_blk = self.builder.create_block();
                let else_blk = self.builder.create_block();
                let merge_blk = self.builder.create_block();

                self.builder.ins().brif(c, then_blk, &[], else_blk, &[]);

                self.builder.switch_to_block(then_blk);
                self.builder.seal_block(then_blk);
                self.terminated = false;
                self.compile_stmts(then_body);
                let then_term = self.terminated;
                if !then_term {
                    self.builder.ins().jump(merge_blk, &[]);
                }

                self.builder.switch_to_block(else_blk);
                self.builder.seal_block(else_blk);
                self.terminated = false;
                self.compile_stmts(else_body);
                let else_term = self.terminated;
                if !else_term {
                    self.builder.ins().jump(merge_blk, &[]);
                }

                if !then_term || !else_term {
                    self.builder.switch_to_block(merge_blk);
                    self.builder.seal_block(merge_blk);
                    self.terminated = false;
                } else {
                    self.builder.seal_block(merge_blk);
                    self.terminated = true;
                }
            }
            IrStmt::Loop(body) => {
                let header_blk = self.builder.create_block();
                let exit_blk = self.builder.create_block();
                self.builder.ins().jump(header_blk, &[]);

                self.builder.switch_to_block(header_blk);
                self.loop_stack.push((header_blk, exit_blk));
                self.terminated = false;
                self.compile_stmts(body);
                if !self.terminated {
                    self.builder.ins().jump(header_blk, &[]);
                }
                self.loop_stack.pop();

                self.builder.seal_block(header_blk);
                self.builder.switch_to_block(exit_blk);
                self.builder.seal_block(exit_blk);
                self.terminated = false;
            }
            IrStmt::Break => {
                if let Some(&(_, exit_blk)) = self.loop_stack.last() {
                    self.builder.ins().jump(exit_blk, &[]);
                    self.terminated = true;
                }
            }
            IrStmt::Continue => {
                if let Some(&(header_blk, _)) = self.loop_stack.last() {
                    self.builder.ins().jump(header_blk, &[]);
                    self.terminated = true;
                }
            }
            IrStmt::Return(opt_val) => {
                if let Some(v) = opt_val {
                    if self.ret_ty != IrType::Void {
                        let rv = self.compile_expr(v);
                        if !self.terminated {
                            self.builder.ins().return_(&[rv]);
                            self.terminated = true;
                        }
                        return;
                    }
                }
                self.builder.ins().return_(&[]);
                self.terminated = true;
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                let c = self.compile_expr(cond);
                if self.terminated {
                    return;
                }
                let ok_blk = self.builder.create_block();
                let trap_blk = self.builder.create_block();
                self.builder.ins().brif(c, ok_blk, &[], trap_blk, &[]);

                self.builder.switch_to_block(trap_blk);
                self.builder.seal_block(trap_blk);
                let msg_val = self.emit_str_addr(*msg);
                self.call_rt(self.rt.trap, &[msg_val]);
                self.emit_default_return();

                self.builder.switch_to_block(ok_blk);
                self.builder.seal_block(ok_blk);
                self.terminated = false;
            }
        }
    }

    fn emit_str_addr(&mut self, sid: StrId) -> Value {
        let did = self.data_ids[sid.0 as usize];
        let gv = self.module.declare_data_in_func(did, self.builder.func);
        self.builder.ins().symbol_value(self.ptr_ty, gv)
    }

    fn compile_expr(&mut self, expr: &IrExpr) -> Value {
        if self.terminated {
            return self.builder.ins().iconst(types::I64, 0);
        }
        match expr {
            IrExpr::ConstI64(v) => self.builder.ins().iconst(types::I64, *v),
            IrExpr::ConstF64(v) => self.builder.ins().f64const(*v),
            IrExpr::StrConst(sid) => self.emit_str_addr(*sid),
            IrExpr::LocalGet(lid) => self.builder.use_var(self.vars[lid.0 as usize]),
            IrExpr::NegI64(e) => {
                let v = self.compile_expr(e);
                self.builder.ins().ineg(v)
            }
            IrExpr::NegF64(e) => {
                let v = self.compile_expr(e);
                self.builder.ins().fneg(v)
            }
            IrExpr::BoolNot(e) => {
                let v = self.compile_expr(e);
                let cmp = self.builder.ins().icmp_imm_s(IntCC::Equal, v, 0);
                self.builder.ins().uextend(types::I64, cmp)
            }
            IrExpr::BinOp { op, lhs, rhs } => {
                let l = self.compile_expr(lhs);
                let r = self.compile_expr(rhs);
                match op {
                    IrBinOp::I64Add => self.builder.ins().iadd(l, r),
                    IrBinOp::I64Sub => self.builder.ins().isub(l, r),
                    IrBinOp::I64Mul => self.builder.ins().imul(l, r),
                    IrBinOp::I64SDiv => self.builder.ins().sdiv(l, r),
                    IrBinOp::I64UDiv => self.builder.ins().udiv(l, r),
                    IrBinOp::I64SRem => self.builder.ins().srem(l, r),
                    IrBinOp::I64URem => self.builder.ins().urem(l, r),
                    IrBinOp::BitAnd => self.builder.ins().band(l, r),
                    IrBinOp::BitOr => self.builder.ins().bor(l, r),
                    IrBinOp::BitXor => self.builder.ins().bxor(l, r),
                    IrBinOp::Shl => self.builder.ins().ishl(l, r),
                    IrBinOp::ShrS => self.builder.ins().sshr(l, r),
                    IrBinOp::ShrU => self.builder.ins().ushr(l, r),
                    IrBinOp::F64Add => self.builder.ins().fadd(l, r),
                    IrBinOp::F64Sub => self.builder.ins().fsub(l, r),
                    IrBinOp::F64Mul => self.builder.ins().fmul(l, r),
                    IrBinOp::F64Div => self.builder.ins().fdiv(l, r),
                    IrBinOp::I64Eq => {
                        let b = self.builder.ins().icmp(IntCC::Equal, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64Ne => {
                        let b = self.builder.ins().icmp(IntCC::NotEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SLt => {
                        let b = self.builder.ins().icmp(IntCC::SignedLessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SLe => {
                        let b = self.builder.ins().icmp(IntCC::SignedLessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SGt => {
                        let b = self.builder.ins().icmp(IntCC::SignedGreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64SGe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::SignedGreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64ULt => {
                        let b = self.builder.ins().icmp(IntCC::UnsignedLessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64ULe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64UGt => {
                        let b = self.builder.ins().icmp(IntCC::UnsignedGreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::I64UGe => {
                        let b = self
                            .builder
                            .ins()
                            .icmp(IntCC::UnsignedGreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Eq => {
                        let b = self.builder.ins().fcmp(FloatCC::Equal, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Ne => {
                        let b = self.builder.ins().fcmp(FloatCC::NotEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Lt => {
                        let b = self.builder.ins().fcmp(FloatCC::LessThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Le => {
                        let b = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Gt => {
                        let b = self.builder.ins().fcmp(FloatCC::GreaterThan, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                    IrBinOp::F64Ge => {
                        let b = self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r);
                        self.builder.ins().uextend(types::I64, b)
                    }
                }
            }
            IrExpr::Call { fn_id, args, .. } => {
                let arg_vals: Vec<Value> = args.iter().map(|a| self.compile_expr(a)).collect();
                let fid = self.user_fn_ids[fn_id.0 as usize];
                let fref = self.module.declare_func_in_func(fid, self.builder.func);
                let call = self.builder.ins().call(fref, &arg_vals);
                let results = self.builder.inst_results(call).to_vec();

                // In JIT mode, immediately unwind safely if callee recorded a contract/assert trap
                if self.jit_mode {
                    let trapped = self.call_rt(self.rt.is_trapped, &[])[0];
                    let cont_blk = self.builder.create_block();
                    let unwind_blk = self.builder.create_block();
                    self.builder
                        .ins()
                        .brif(trapped, unwind_blk, &[], cont_blk, &[]);
                    self.builder.switch_to_block(unwind_blk);
                    self.builder.seal_block(unwind_blk);
                    self.emit_default_return();
                    self.builder.switch_to_block(cont_blk);
                    self.builder.seal_block(cont_blk);
                    self.terminated = false;
                }

                results
                    .first()
                    .copied()
                    .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0))
            }
            IrExpr::Builtin { op, args } => match op {
                BuiltinOp::PrintI64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_i64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintU64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_u64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintF64 => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_f64, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintBool => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_bool, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintStr => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.print_str, &[v]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::PrintNewline => {
                    self.call_rt(self.rt.print_newline, &[]);
                    self.builder.ins().iconst(types::I64, 0)
                }
                BuiltinOp::Alloc => {
                    let v = self.compile_expr(&args[0]);
                    self.call_rt(self.rt.alloc, &[v])[0]
                }
                BuiltinOp::LoadI64(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadF64(off) => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::F64, MemFlagsData::new(), p, *off)
                }
                BuiltinOp::LoadU8 => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .uload8(types::I64, MemFlagsData::new(), p, 0)
                }
                BuiltinOp::StrEq => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    self.call_rt(self.rt.str_eq, &[a, b])[0]
                }
                BuiltinOp::StrLen => {
                    let p = self.compile_expr(&args[0]);
                    self.builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), p, 0)
                }
                BuiltinOp::AbsI64 => {
                    let x = self.compile_expr(&args[0]);
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    let neg = self.builder.ins().ineg(x);
                    let is_neg = self.builder.ins().icmp(IntCC::SignedLessThan, x, zero);
                    self.builder.ins().select(is_neg, neg, x)
                }
                BuiltinOp::MinI64 => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let lt = self.builder.ins().icmp(IntCC::SignedLessThan, a, b);
                    self.builder.ins().select(lt, a, b)
                }
                BuiltinOp::MaxI64 => {
                    let a = self.compile_expr(&args[0]);
                    let b = self.compile_expr(&args[1]);
                    let gt = self.builder.ins().icmp(IntCC::SignedGreaterThan, a, b);
                    self.builder.ins().select(gt, a, b)
                }
            },
        }
    }
}
