//! Native Model Context Protocol (MCP) server over stdio (`ia mcp`).
//!
//! Exposes 5 AI-native compiler & verification tools for Claude Code, Cursor, and Antigravity:
//! - `ia_check`   — static type, effect, exhaustiveness & contract diagnostics with patches
//! - `ia_surface` — compact public API & contract outline (5x–10x LLM context reduction)
//! - `ia_test`    — execute inline `test "..."` suites (+ optional contract fuzzing) on WASM / Native / Both
//! - `ia_fuzz`    — property-based contract fuzzer returning reproducible counterexamples
//! - `ia_run`     — compile and execute `main()` on WebAssembly or Cranelift Native

use ia_diagnostics::{DiagnosticReport, Severity};
use ia_runtime::fuzz::{fuzz_contracts, FuzzConfig, FuzzTarget};
use ia_runtime::{run_module, run_parity, Target};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

enum Framing {
    Newline,
    ContentLength,
}

/// Run the stdio MCP JSON-RPC 2.0 server loop until EOF.
pub fn run_mcp_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    while let Some((msg_str, framing)) = read_message(&mut reader).map_err(|e| e.to_string())? {
        if msg_str.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&msg_str) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                write_message(&mut writer, &err_resp, framing).map_err(|e| e.to_string())?;
                continue;
            }
        };

        if let Some(resp) = handle_jsonrpc_request(&req) {
            write_message(&mut writer, &resp, framing).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<(String, Framing)>> {
    let mut first_line = String::new();
    loop {
        first_line.clear();
        let n = reader.read_line(&mut first_line)?;
        if n == 0 {
            return Ok(None);
        }
        if !first_line.trim().is_empty() {
            break;
        }
    }

    // Support both LSP-style HTTP headers (`Content-Length:` / `Content-Type:`) and standard MCP newline-delimited JSON
    let trimmed = first_line.trim_start();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') && trimmed.contains(':') {
        let mut content_length: Option<usize> = None;
        if let Some((k, v)) = first_line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse::<usize>().ok();
        }
        // Drain remaining headers until blank line
        loop {
            let mut h = String::new();
            let n = reader.read_line(&mut h)?;
            if n == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse::<usize>().ok();
            }
        }
        let len = content_length.unwrap_or(0);
        if len == 0 {
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(Some((text, Framing::ContentLength)))
    } else {
        Ok(Some((first_line, Framing::Newline)))
    }
}

fn write_message<W: Write>(writer: &mut W, payload: &Value, framing: Framing) -> io::Result<()> {
    let text = serde_json::to_string(payload).unwrap();
    match framing {
        Framing::Newline => {
            writeln!(writer, "{text}")?;
        }
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n{text}", text.len())?;
        }
    }
    writer.flush()
}

/// Pure JSON-RPC request dispatcher (directly unit-testable without stdio pipes).
pub fn handle_jsonrpc_request(req: &Value) -> Option<Value> {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = req.get("id").cloned();

    // Per JSON-RPC 2.0, any request omitting `id` is a notification and must not receive a response.
    let id = id?;

    match method {
        "initialize" => {
            let client_ver = req
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_VERSION);
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "ia-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }))
        }
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": tool_definitions()
            }
        })),
        "tools/call" => {
            let tool_name = req
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = req
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (is_error, result_json) = dispatch_tool(tool_name, &args);
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&result_json).unwrap()
                    }],
                    "isError": is_error
                }
            }))
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("method not found: `{method}`")
            }
        })),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "ia_check",
            "description": "Type-check, effect-check, exhaustiveness-check, and validate contracts in an IA (.ia) file or inline source. Returns structured diagnostics with suggested_patches and SKILL.md references.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" }
                }
            }
        },
        {
            "name": "ia_surface",
            "description": "Extract compact public API surface (types, signatures, effects, contracts) from a .ia file or inline source to save 5x-10x LLM context tokens.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" },
                    "include_private": { "type": "boolean", "description": "Include non-pub declarations", "default": false }
                }
            }
        },
        {
            "name": "ia_test",
            "description": "Run all inline `test \"...\"` blocks (and optional property-based contract fuzzing) on WebAssembly, Cranelift Native, or both with strict parity verification.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" },
                    "target": { "type": "string", "enum": ["wasm", "native", "both"], "default": "both" },
                    "fuzz": { "type": "integer", "description": "Optional number of fuzz inputs per contracted pure function", "minimum": 0 },
                    "seed": { "type": "integer", "description": "Deterministic PRNG seed for fuzzing" }
                }
            }
        },
        {
            "name": "ia_fuzz",
            "description": "Run the automatic property-based contract fuzzer on all `[pure]` functions with `requires`/`ensures` and return reproducible counterexamples.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" },
                    "cases": { "type": "integer", "default": 64, "minimum": 1 },
                    "seed": { "type": "integer", "description": "Deterministic PRNG seed" },
                    "target": { "type": "string", "enum": ["wasm", "native", "both"], "default": "both" }
                }
            }
        },
        {
            "name": "ia_run",
            "description": "Compile and execute `main()` of an IA (.ia) program on WebAssembly (wasmtime), Cranelift Native JIT, or both (parity check), returning captured stdout and any runtime trap.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" },
                    "target": { "type": "string", "enum": ["wasm", "native", "both"], "default": "wasm" }
                }
            }
        },
        {
            "name": "ia_fix",
            "description": "Automatically apply compiler-emitted `suggested_patches` in up to 8 iterative passes to repair IA (.ia) code.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" },
                    "write": { "type": "boolean", "description": "When true and `file` is given, write the fixed source back to disk", "default": false }
                }
            }
        },
        {
            "name": "ia_verify",
            "description": "Statically prove `requires`/`ensures` contracts, division safety, and fixed-array bounds using the built-in QF_LIA symbolic prover, returning PROVED/REFUTED/UNKNOWN with counterexamples and SMT-LIB2 scripts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Path to a .ia source file" },
                    "source": { "type": "string", "description": "Inline IA source code (alternative to file)" }
                }
            }
        }
    ])
}

fn load_project_from_args(
    args: &Value,
    include_local_tests: bool,
) -> Result<ia_project::LoadedProject, String> {
    if let Some(src) = args.get("source").and_then(Value::as_str) {
        let name = args
            .get("file")
            .and_then(Value::as_str)
            .unwrap_or("inline.ia")
            .to_string();
        return Ok(ia_project::resolve_with_loader_opts(
            &name,
            src,
            include_local_tests,
            |path, from_file| {
                let from_dir = Path::new(from_file)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let rel: std::path::PathBuf = path.iter().collect();
                let cand = from_dir.join(&rel).with_extension("ia");
                if cand.is_file() {
                    let s = std::fs::read_to_string(&cand)
                        .map_err(|e| vec![format!("failed to read `{}`: {e}", cand.display())])?;
                    return Ok((cand.display().to_string(), s));
                }
                Err(vec![cand.display().to_string()])
            },
        ));
    }
    if let Some(file) = args.get("file").and_then(Value::as_str) {
        return ia_project::load_from_path_with_options(Path::new(file), include_local_tests);
    }
    Err("expected either `file` or `source` argument".to_string())
}

fn parse_fuzz_target(s: &str) -> FuzzTarget {
    match s {
        "wasm" => FuzzTarget::Wasm,
        "native" => FuzzTarget::Native,
        _ => FuzzTarget::Both,
    }
}

fn dispatch_tool(name: &str, args: &Value) -> (bool, Value) {
    if name == "ia_fix" {
        let (file_label, source_text, file_path) =
            if let Some(src) = args.get("source").and_then(Value::as_str) {
                let lbl = args
                    .get("file")
                    .and_then(Value::as_str)
                    .unwrap_or("inline.ia")
                    .to_string();
                (lbl, src.to_string(), None)
            } else if let Some(file) = args.get("file").and_then(Value::as_str) {
                match std::fs::read_to_string(file) {
                    Ok(s) => (file.to_string(), s, Some(file.to_string())),
                    Err(e) => {
                        return (
                            true,
                            json!({ "ok": false, "error": format!("failed to read `{file}`: {e}") }),
                        );
                    }
                }
            } else {
                return (
                    true,
                    json!({ "ok": false, "error": "expected either `file` or `source` argument" }),
                );
            };
        let res = crate::auto_fix_source(&file_label, &source_text);
        if args.get("write").and_then(Value::as_bool).unwrap_or(false)
            && let Some(fp) = file_path
            && res.fixed_source != source_text
            && let Err(e) = std::fs::write(&fp, &res.fixed_source)
        {
            return (
                true,
                json!({ "ok": false, "error": format!("failed to write `{fp}`: {e}") }),
            );
        }
        return (!res.ok, serde_json::to_value(res).unwrap());
    }

    if !matches!(
        name,
        "ia_check" | "ia_surface" | "ia_test" | "ia_fuzz" | "ia_run" | "ia_verify"
    ) {
        return (
            true,
            json!({ "ok": false, "error": format!("unknown tool `{name}`") }),
        );
    }

    let loaded = match load_project_from_args(args, name == "ia_test") {
        Ok(v) => v,
        Err(e) => return (true, json!({ "ok": false, "error": e })),
    };

    match name {
        "ia_check" => {
            let mut diags = loaded.diagnostics;
            let checked = ia_typeck::check(
                &loaded.program,
                &loaded.entry_source,
                &loaded.entry_file,
            );
            diags.extend(checked.diagnostics);
            let report = DiagnosticReport::from_diagnostics(diags);
            let ok = report.ok;
            (!ok, serde_json::to_value(report).unwrap())
        }
        "ia_surface" => {
            let include_private = args
                .get("include_private")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mod_name = Path::new(&loaded.entry_file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("main");
            let surface = ia_surface::extract_surface(
                mod_name,
                &loaded.program,
                &ia_surface::SurfaceOptions { include_private },
            );
            let reduction_pct = if loaded.entry_source.is_empty() {
                0.0
            } else {
                (100.0 * (1.0 - surface.len() as f64 / loaded.entry_source.len() as f64)).max(0.0)
            };
            (
                false,
                json!({
                    "ok": true,
                    "module": mod_name,
                    "source_chars": loaded.entry_source.len(),
                    "surface_chars": surface.len(),
                    "reduction_pct": (reduction_pct * 10.0).round() / 10.0,
                    "surface": surface,
                }),
            )
        }
        "ia_test" => {
            let mut diags = loaded.diagnostics;
            let checked = ia_typeck::check(
                &loaded.program,
                &loaded.entry_source,
                &loaded.entry_file,
            );
            diags.extend(checked.diagnostics.clone());
            if diags.iter().any(|d| d.severity == Severity::Error) {
                let report = DiagnosticReport::from_diagnostics(diags);
                return (true, serde_json::to_value(report).unwrap());
            }

            let target_str = args
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("both");
            let ir = ia_ir::lower(&loaded.program, &checked);

            let mut cases = Vec::new();
            let mut passed = 0usize;
            let mut failed = 0usize;

            for t in &ir.tests {
                let res = match target_str {
                    "wasm" => run_module(&ir, &t.export_name, Target::Wasm),
                    "native" => run_module(&ir, &t.export_name, Target::Native),
                    _ => run_parity(&ir, &t.export_name),
                };
                match res {
                    Ok(out) if out.trap.is_none() => {
                        passed += 1;
                        cases.push(json!({ "name": t.display_name, "ok": true }));
                    }
                    Ok(out) => {
                        failed += 1;
                        cases.push(json!({ "name": t.display_name, "ok": false, "error": out.trap }));
                    }
                    Err(e) => {
                        failed += 1;
                        cases.push(json!({ "name": t.display_name, "ok": false, "error": e }));
                    }
                }
            }

            let fuzz_cases = args.get("fuzz").and_then(Value::as_u64).unwrap_or(0) as usize;
            let seed = args
                .get("seed")
                .and_then(Value::as_u64)
                .unwrap_or(0x1A00_C0DE_CAFE_0001);

            let fuzz_val = if fuzz_cases > 0 {
                let cfg = FuzzConfig {
                    cases_per_fn: fuzz_cases,
                    seed,
                    target: parse_fuzz_target(target_str),
                };
                match fuzz_contracts(&loaded.program, &checked, &ir, &cfg) {
                    Ok(rep) => Some(rep),
                    Err(e) => return (true, json!({ "ok": false, "error": e })),
                }
            } else {
                None
            };

            let fuzz_ok = fuzz_val.as_ref().is_none_or(|r| r.ok);
            let all_ok = failed == 0 && fuzz_ok;
            (
                !all_ok,
                json!({
                    "ok": all_ok,
                    "passed": passed,
                    "failed": failed,
                    "cases": cases,
                    "fuzz": fuzz_val,
                }),
            )
        }
        "ia_fuzz" => {
            let mut diags = loaded.diagnostics;
            let checked = ia_typeck::check(
                &loaded.program,
                &loaded.entry_source,
                &loaded.entry_file,
            );
            diags.extend(checked.diagnostics.clone());
            if diags.iter().any(|d| d.severity == Severity::Error) {
                let report = DiagnosticReport::from_diagnostics(diags);
                return (true, serde_json::to_value(report).unwrap());
            }
            let ir = ia_ir::lower(&loaded.program, &checked);
            let cases = args.get("cases").and_then(Value::as_u64).unwrap_or(64) as usize;
            let seed = args
                .get("seed")
                .and_then(Value::as_u64)
                .unwrap_or(0x1A00_C0DE_CAFE_0001);
            let target = parse_fuzz_target(
                args.get("target")
                    .and_then(Value::as_str)
                    .unwrap_or("both"),
            );
            let cfg = FuzzConfig {
                cases_per_fn: cases.max(1),
                seed,
                target,
            };
            match fuzz_contracts(&loaded.program, &checked, &ir, &cfg) {
                Ok(rep) => (!rep.ok, serde_json::to_value(rep).unwrap()),
                Err(e) => (true, json!({ "ok": false, "error": e })),
            }
        }
        "ia_run" => {
            let mut diags = loaded.diagnostics;
            let checked = ia_typeck::check(
                &loaded.program,
                &loaded.entry_source,
                &loaded.entry_file,
            );
            diags.extend(checked.diagnostics.clone());
            if diags.iter().any(|d| d.severity == Severity::Error) {
                let report = DiagnosticReport::from_diagnostics(diags);
                return (true, serde_json::to_value(report).unwrap());
            }
            let ir = ia_ir::lower(&loaded.program, &checked);
            if ir.main_fn.is_none() {
                return (
                    true,
                    json!({ "ok": false, "error": format!("`{}` defines no `main` function", loaded.entry_file) }),
                );
            }
            let target_str = args.get("target").and_then(Value::as_str).unwrap_or("wasm");
            let run_res = match target_str {
                "wasm" => run_module(&ir, "main", Target::Wasm),
                "native" => run_module(&ir, "main", Target::Native),
                "both" => run_parity(&ir, "main"),
                other => {
                    return (
                        true,
                        json!({ "ok": false, "error": format!("invalid target `{other}` (expected `wasm`, `native`, or `both`)") }),
                    );
                }
            };
            match run_res {
                Ok(out) => {
                    let ok = out.trap.is_none();
                    (
                        !ok,
                        json!({
                            "ok": ok,
                            "stdout": out.stdout,
                            "trap": out.trap,
                        }),
                    )
                }
                Err(e) => (true, json!({ "ok": false, "error": e })),
            }
        }
        "ia_verify" => {
            let mut diags = loaded.diagnostics;
            let checked = ia_typeck::check(
                &loaded.program,
                &loaded.entry_source,
                &loaded.entry_file,
            );
            diags.extend(checked.diagnostics.clone());
            if diags.iter().any(|d| d.severity == Severity::Error) {
                let report = DiagnosticReport::from_diagnostics(diags);
                return (true, serde_json::to_value(report).unwrap());
            }
            let report = ia_ir::verify::verify_program(&loaded.program, &checked);
            let obligations: Vec<Value> = report
                .obligations
                .iter()
                .map(|o| {
                    json!({
                        "function": o.function,
                        "kind": o.kind,
                        "line": o.line,
                        "description": o.description,
                        "status": o.status.as_str(),
                        "counterexample": o.counterexample,
                        "note": o.note,
                    })
                })
                .collect();
            let ok = !report.has_refuted();
            (
                !ok,
                json!({
                    "ok": ok,
                    "proved": report.proved,
                    "refuted": report.refuted,
                    "unknown": report.unknown,
                    "obligations": obligations,
                }),
            )
        }
        other => (true, json!({ "ok": false, "error": format!("unknown tool `{other}`") })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_and_lists_all_five_tools() {
        let init = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }))
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "ia-mcp");

        // Notification returns None (both `notifications/*` and arbitrary id-less notifications like `initialized`)
        assert!(handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .is_none());
        assert!(handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0",
            "method": "initialized"
        }))
        .is_none());

        // Unknown tool with empty arguments reports `unknown tool`, not missing `file`/`source`
        let unk = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "nonexistent_tool", "arguments": {} }
        }))
        .unwrap();
        assert_eq!(unk["result"]["isError"], true);
        assert!(unk["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool `nonexistent_tool`"));

        // Content-Type header preceding Content-Length header parses cleanly
        let body = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;
        let framed = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut cursor = BufReader::new(framed.as_bytes());
        let (msg, _) = read_message(&mut cursor).unwrap().unwrap();
        assert_eq!(msg, body);

        let list = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "ia_check",
                "ia_surface",
                "ia_test",
                "ia_fuzz",
                "ia_run",
                "ia_fix",
                "ia_verify"
            ]
        );
    }

    #[test]
    fn mcp_executes_check_surface_test_fuzz_and_run() {
        let src = r#"
pub fn safe_inc(x: i64) -> i64 [pure]
    requires(x >= 0)
    ensures(r => r == x + 1)
{
    x + 1
}

pub fn main() [io] {
    println(safe_inc(41))
}

test "safe_inc works" {
    assert safe_inc(5) == 6
}
"#;

        // 1. ia_check (valid + invalid)
        let chk = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "ia_check", "arguments": { "source": src } }
        }))
        .unwrap();
        assert_eq!(chk["result"]["isError"], false);

        let bad_chk = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "ia_check", "arguments": { "source": "fn f() [pure] { println(1) }" } }
        }))
        .unwrap();
        assert_eq!(bad_chk["result"]["isError"], true);
        assert!(bad_chk["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("E0302"));

        // 2. ia_surface
        let surf = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "ia_surface", "arguments": { "source": src } }
        }))
        .unwrap();
        assert_eq!(surf["result"]["isError"], false);
        assert!(surf["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("pub fn safe_inc"));

        // 3. ia_test with fuzz
        let tst = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "ia_test", "arguments": { "source": src, "target": "both", "fuzz": 16 } }
        }))
        .unwrap();
        assert_eq!(tst["result"]["isError"], false);
        let tst_payload: Value =
            serde_json::from_str(tst["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(tst_payload["passed"], 1);
        assert_eq!(tst_payload["fuzz"]["ok"], true);

        // 4. ia_fuzz catching a buggy contract
        let buggy = r#"
pub fn bad_abs(x: i64) -> i64 [pure]
    ensures(r => r >= 0)
{
    x
}
"#;
        let fz = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "ia_fuzz", "arguments": { "source": buggy, "cases": 32, "seed": 42 } }
        }))
        .unwrap();
        assert_eq!(fz["result"]["isError"], true);
        let fz_payload: Value =
            serde_json::from_str(fz["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(fz_payload["ok"], false);
        assert!(fz_payload["functions"][0]["counterexample"].is_object());

        // 5. ia_run (native + parity `both` + invalid target rejection)
        let run = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": "ia_run", "arguments": { "source": src, "target": "both" } }
        }))
        .unwrap();
        assert_eq!(run["result"]["isError"], false);
        let run_payload: Value =
            serde_json::from_str(run["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(run_payload["stdout"], "42\n");

        let bad_target = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "ia_run", "arguments": { "source": src, "target": "bogus" } }
        }))
        .unwrap();
        assert_eq!(bad_target["result"]["isError"], true);
        assert!(bad_target["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("invalid target"));

        // 6. ia_fix repairs syntax + missing effect automatically
        let fix = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 8, "method": "tools/call",
            "params": {
                "name": "ia_fix",
                "arguments": {
                    "source": "function demo() -> i64 [pure] {\n    println(42)\n    42\n}\n"
                }
            }
        }))
        .unwrap();
        assert_eq!(fix["result"]["isError"], false);
        let fix_payload: Value =
            serde_json::from_str(fix["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(fix_payload["ok"], true);
        assert!(fix_payload["patches_applied"].as_u64().unwrap() >= 2);
        assert!(fix_payload["fixed_source"].as_str().unwrap().contains("fn demo("));
        assert!(fix_payload["fixed_source"].as_str().unwrap().contains("[io]"));

        // 7. ia_verify proves valid contracts and refutes buggy ones with counterexamples
        let ver_ok = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": "ia_verify", "arguments": { "source": src } }
        }))
        .unwrap();
        assert_eq!(ver_ok["result"]["isError"], false);
        let ver_ok_payload: Value =
            serde_json::from_str(ver_ok["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ver_ok_payload["ok"], true);
        assert!(ver_ok_payload["proved"].as_u64().unwrap() >= 1);
        assert_eq!(ver_ok_payload["refuted"], 0);

        let ver_bad = handle_jsonrpc_request(&json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "ia_verify", "arguments": { "source": buggy } }
        }))
        .unwrap();
        assert_eq!(ver_bad["result"]["isError"], true);
        let ver_bad_payload: Value =
            serde_json::from_str(ver_bad["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ver_bad_payload["ok"], false);
        assert!(ver_bad_payload["refuted"].as_u64().unwrap() >= 1);
    }
}
