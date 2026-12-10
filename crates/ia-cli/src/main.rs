//! Command-line interface for the IA programming language (`ia`).

mod assoc;
mod dev_server;
mod lsp;
mod mcp;
mod package;
mod repl;

use clap::{Parser, Subcommand, ValueEnum};
use ia_codegen_cranelift::{compile_object, link_native_executable};
use ia_codegen_wasm::compile_wasm;
use ia_diagnostics::{Diagnostic, DiagnosticReport, Severity};
use ia_runtime::fuzz::{fuzz_contracts, FuzzConfig, FuzzSuiteReport, FuzzTarget};
use ia_runtime::{run_module, run_parity, Target};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "ia",
    version,
    about = "The IA (.ia) compiler — AI-first, dual-backend (WASM + Cranelift native) language"
)]
#[command(arg_required_else_help = true)]
struct Cli {
    /// Run a `.ia` file as if double-clicked (used by `ia install-assoc`)
    #[arg(long, hide = true, value_name = "FILE")]
    launch: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Clone, Copy, ValueEnum)]
enum TargetArg {
    Wasm,
    Native,
}

#[derive(Clone, Copy, ValueEnum)]
enum TestTargetArg {
    Wasm,
    Native,
    Both,
}

#[derive(Clone, Copy, ValueEnum)]
enum TemplateArg {
    Cli,
    Web,
    Api,
}

#[derive(Subcommand)]
enum McpSubCmd {
    /// Generate ready-to-paste MCP client configuration JSON (`claude`, `cursor`, `antigravity`, `generic`)
    Init {
        #[arg(long, default_value = "generic")]
        client: String,
        #[arg(long)]
        write: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum Cmd {
    /// Check, type-check, effect-check, and validate contracts in a `.ia` file or `ia.toml` project
    Check {
        /// Path to `.ia` file, `ia.toml`, or project directory (defaults to `.`)
        file: Option<PathBuf>,
        /// Emit structured JSON diagnostics for AI coding agents
        #[arg(long)]
        json: bool,
    },
    /// Compile and run `main()` on WebAssembly (wasmtime) or native CPU (Cranelift JIT)
    Run {
        file: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "wasm")]
        target: TargetArg,
    },
    /// Compile a `.ia` file or `ia.toml` project to a `.wasm` module or standalone native binary
    Build {
        file: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "wasm")]
        target: TargetArg,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Run all `test "..."` blocks (defaults to verifying parity across BOTH WASM and Native!)
    Test {
        file: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "both")]
        target: TestTargetArg,
        /// Automatically fuzz all contracted `[pure]` functions with N random/edge inputs (e.g. `--fuzz` or `--fuzz 100`)
        #[arg(long, num_args = 0..=1, default_missing_value = "64")]
        fuzz: Option<usize>,
        /// Deterministic PRNG seed for contract fuzzing
        #[arg(long, default_value_t = 0x1A00_C0DE_CAFE_0001)]
        seed: u64,
        #[arg(long)]
        json: bool,
    },
    /// Property-based contract fuzzer for all `[pure]` functions with `requires`/`ensures`
    Fuzz {
        file: Option<PathBuf>,
        /// Number of generated inputs per contracted `[pure]` function
        #[arg(long, default_value_t = 100)]
        cases: usize,
        /// Deterministic PRNG seed
        #[arg(long, default_value_t = 0x1A00_C0DE_CAFE_0001)]
        seed: u64,
        #[arg(long, value_enum, default_value = "both")]
        target: TestTargetArg,
        #[arg(long)]
        json: bool,
    },
    /// Automatically apply compiler-emitted `suggested_patches` to repair `.ia` source code
    Fix {
        file: PathBuf,
        /// Compute fixes without writing changes to disk
        #[arg(long)]
        dry_run: bool,
        /// Emit structured JSON summary
        #[arg(long)]
        json: bool,
    },
    /// Continuously check, test, and fuzz `.ia` files on every save
    Watch {
        file: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "both")]
        target: TestTargetArg,
        #[arg(long, num_args = 0..=1, default_missing_value = "64")]
        fuzz: Option<usize>,
        /// Run one check+test pass and exit immediately
        #[arg(long)]
        once: bool,
    },
    /// Scaffold a new IA project (`cli`, `web`, or `api` template)
    New {
        name: PathBuf,
        #[arg(long, value_enum, default_value = "cli")]
        template: TemplateArg,
    },
    /// Add a local path or git dependency to `ia.toml` and update `ia.lock`
    Add {
        name: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        git: Option<String>,
        #[arg(long)]
        rev: Option<String>,
        /// Project directory containing `ia.toml` (defaults to `.`)
        #[arg(long)]
        manifest: Option<PathBuf>,
    },
    /// Format a `.ia` file to canonical style
    Fmt {
        file: PathBuf,
        /// Check formatting without modifying the file
        #[arg(long)]
        check: bool,
    },
    /// Extract compact public API surface (types, signatures, effects, contracts) for LLM context
    Surface {
        file: Option<PathBuf>,
        /// Include private items in the extracted surface
        #[arg(long)]
        all: bool,
    },
    /// Print lowered backend-agnostic TypedIR (for compiler inspection)
    Ir {
        file: Option<PathBuf>,
    },
    /// Start the <20ms Hot Reload WebAssembly dev server for a `.ia` web app
    Dev {
        file: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(short, long, default_value_t = 3000)]
        port: u16,
    },
    /// Run the built-in Model Context Protocol (MCP) server over stdio, or generate config via `ia mcp init`
    Mcp {
        #[command(subcommand)]
        cmd: Option<McpSubCmd>,
    },
    /// Run the built-in Language Server Protocol (LSP) server over stdio for editors/IDEs
    Lsp,
    /// Interactive read-eval-print loop
    Repl {
        #[arg(long, value_enum, default_value = "native")]
        target: TargetArg,
    },
    /// Package a program as a distributable app (zip, tar, deb, AppImage, .app, dmg)
    Package {
        file: Option<PathBuf>,
        #[arg(long, value_enum)]
        format: package::PackageFormat,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "0.1.0")]
        version: String,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Embed DWARF debug info in the native binary
        #[arg(long)]
        debug: bool,
    },
    /// Register `.ia` files to open with `ia` (double-click to run)
    InstallAssoc,
    /// Remove the `.ia` file association
    UninstallAssoc,
}

/// Double-click entrypoint: serve MVU web apps in the browser, run everything else natively.
fn launch(file: &Path) -> bool {
    let bundle = match compile_frontend(file, false) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return false;
        }
    };
    if has_errors(&bundle.diags) {
        print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
        return false;
    }
    if assoc::is_mvu_web_app(&bundle.checked) {
        return report(dev_server::run_dev_cli_with_open(file, "127.0.0.1", 0, true).map(|()| String::new()))
            == ExitCode::SUCCESS;
    }
    let ir = ia_ir::lower(&bundle.program, &bundle.checked);
    match run_module(&ir, "main", Target::Native) {
        Ok(out) => {
            print!("{}", out.stdout);
            match out.trap {
                Some(trap) => {
                    eprintln!("runtime trap: {trap}");
                    false
                }
                None => true,
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            false
        }
    }
}

fn report(r: Result<String, String>) -> ExitCode {
    match r {
        Ok(msg) => {
            if !msg.is_empty() {
                println!("{msg}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn resolve_target_path(file: Option<PathBuf>) -> PathBuf {
    file.unwrap_or_else(|| PathBuf::from("."))
}

struct FrontendBundle {
    entry_file: PathBuf,
    entry_source: String,
    sources: std::collections::HashMap<String, String>,
    program: ia_ast::Program,
    checked: ia_typeck::CheckedProgram,
    diags: Vec<Diagnostic>,
}

fn compile_frontend(path: &Path, include_local_tests: bool) -> Result<FrontendBundle, String> {
    let loaded = ia_project::load_from_path_with_options(path, include_local_tests)?;
    let mut diags = loaded.diagnostics;
    let checked = ia_typeck::check(&loaded.program, &loaded.entry_source, &loaded.entry_file);
    diags.extend(checked.diagnostics.clone());
    Ok(FrontendBundle {
        entry_file: PathBuf::from(&loaded.entry_file),
        entry_source: loaded.entry_source,
        sources: loaded.sources,
        program: loaded.program,
        checked,
        diags,
    })
}

fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(|d| d.severity == Severity::Error)
}

fn print_diagnostics(
    diags: &[Diagnostic],
    sources: &std::collections::HashMap<String, String>,
    fallback_source: &str,
    as_json: bool,
) {
    if as_json {
        let report = DiagnosticReport::from_diagnostics(diags.to_vec());
        println!("{}", report.to_json_pretty());
    } else {
        for d in diags {
            let src = sources
                .get(&d.file)
                .map(String::as_str)
                .unwrap_or(fallback_source);
            eprintln!("{}", d.render_human(src));
        }
    }
}

#[derive(Serialize)]
struct TestCaseReport {
    name: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct TestSuiteReport {
    ok: bool,
    passed: usize,
    failed: usize,
    cases: Vec<TestCaseReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fuzz: Option<FuzzSuiteReport>,
}

fn print_fuzz_human(report: &FuzzSuiteReport) {
    if report.functions.is_empty() {
        println!("  (no contracted [pure] functions found to fuzz)");
        return;
    }
    for f in &report.functions {
        if f.ok {
            println!(
                "  FUZZ  {} — {} passed, {} precondition-rejected (seed={})",
                f.fn_name, f.passed, f.precondition_rejected, report.seed
            );
        } else if let Some(ce) = &f.counterexample {
            println!(
                "  FAIL  {}({}) => {} (seed={}, case #{})",
                f.fn_name, ce.args, ce.error, ce.seed, ce.case_index
            );
        }
    }
}

fn to_fuzz_target(t: TestTargetArg) -> FuzzTarget {
    match t {
        TestTargetArg::Wasm => FuzzTarget::Wasm,
        TestTargetArg::Native => FuzzTarget::Native,
        TestTargetArg::Both => FuzzTarget::Both,
    }
}

#[derive(Serialize)]
pub(crate) struct AutoFixResult {
    pub ok: bool,
    pub passes: usize,
    pub patches_applied: usize,
    pub remaining_errors: usize,
    pub diagnostics: Vec<Diagnostic>,
    pub fixed_source: String,
}

pub(crate) fn auto_fix_source(file_name: &str, source: &str) -> AutoFixResult {
    let mut current = source.to_string();
    let mut passes = 0usize;
    let mut patches_applied = 0usize;
    let ends_with_nl = source.ends_with('\n');

    let mut latest_diags = Vec::new();
    for pass in 1..=8 {
        passes = pass;
        let parsed = ia_parser::parse(&current, file_name);
        let mut diags = parsed.diagnostics;
        let checked = ia_typeck::check(&parsed.program, &current, file_name);
        diags.extend(checked.diagnostics);

        let err_count = diags
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        latest_diags = diags.clone();
        if err_count == 0 {
            break;
        }

        let mut lines: Vec<String> = current
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect();
        if ends_with_nl && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }

        let mut used_lines = std::collections::HashSet::new();
        let mut applied_here = 0usize;
        for d in &diags {
            if d.severity != Severity::Error {
                continue;
            }
            for patch in &d.suggested_patches {
                if patch.line == 0 {
                    continue;
                }
                let idx = patch.line - 1;
                if idx >= lines.len() || used_lines.contains(&idx) {
                    continue;
                }
                if lines[idx] == patch.replace {
                    lines[idx] = patch.with.clone();
                    used_lines.insert(idx);
                    applied_here += 1;
                    break;
                } else if !patch.replace.is_empty() && lines[idx].contains(&patch.replace) {
                    lines[idx] = lines[idx].replacen(&patch.replace, &patch.with, 1);
                    used_lines.insert(idx);
                    applied_here += 1;
                    break;
                }
            }
        }

        if applied_here == 0 {
            break;
        }
        patches_applied += applied_here;
        current = lines.join("\n");
        if ends_with_nl || !current.is_empty() {
            current.push('\n');
        }
        if pass == 8 {
            let p2 = ia_parser::parse(&current, file_name);
            let mut d2 = p2.diagnostics;
            d2.extend(ia_typeck::check(&p2.program, &current, file_name).diagnostics);
            latest_diags = d2;
        }
    }

    let remaining_errors = latest_diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    AutoFixResult {
        ok: remaining_errors == 0,
        passes,
        patches_applied,
        remaining_errors,
        diagnostics: latest_diags,
        fixed_source: current,
    }
}

fn collect_watch_files(target: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![target.to_path_buf()];
    while let Some(p) = stack.pop() {
        if p.is_file() {
            let keep = p.extension().is_some_and(|e| e == "ia")
                || p.file_name().is_some_and(|n| n == "ia.toml");
            if keep {
                files.push(p);
            }
        } else if p.is_dir()
            && let Ok(entries) = fs::read_dir(&p)
        {
            for entry in entries.flatten() {
                let child = entry.path();
                let name = child.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name == "target" || name == ".git" {
                    continue;
                }
                stack.push(child);
            }
        }
    }
    files.sort();
    files
}

fn run_test_and_fuzz(
    target_path: &Path,
    target: TestTargetArg,
    fuzz: Option<usize>,
    seed: u64,
    json: bool,
) -> ExitCode {
    let include_local = target_path.is_dir()
        || target_path.file_name().and_then(|s| s.to_str()) == Some("ia.toml");
    let bundle = match compile_frontend(target_path, include_local) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if has_errors(&bundle.diags) {
        print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, json);
        return ExitCode::FAILURE;
    }
    let ir = ia_ir::lower(&bundle.program, &bundle.checked);
    let mut cases = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;

    for t in &ir.tests {
        let res = match target {
            TestTargetArg::Wasm => run_module(&ir, &t.export_name, Target::Wasm),
            TestTargetArg::Native => run_module(&ir, &t.export_name, Target::Native),
            TestTargetArg::Both => run_parity(&ir, &t.export_name),
        };
        match res {
            Ok(out) if out.trap.is_none() => {
                passed += 1;
                cases.push(TestCaseReport {
                    name: t.display_name.clone(),
                    ok: true,
                    error: None,
                });
            }
            Ok(out) => {
                failed += 1;
                cases.push(TestCaseReport {
                    name: t.display_name.clone(),
                    ok: false,
                    error: out.trap,
                });
            }
            Err(e) => {
                failed += 1;
                cases.push(TestCaseReport {
                    name: t.display_name.clone(),
                    ok: false,
                    error: Some(e),
                });
            }
        }
    }

    let fuzz_report = if let Some(n) = fuzz.filter(|&n| n > 0) {
        let cfg = FuzzConfig {
            cases_per_fn: n,
            seed,
            target: to_fuzz_target(target),
        };
        match fuzz_contracts(&bundle.program, &bundle.checked, &ir, &cfg) {
            Ok(rep) => Some(rep),
            Err(e) => {
                eprintln!("fuzz error: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let fuzz_ok = fuzz_report.as_ref().is_none_or(|r| r.ok);
    let all_ok = failed == 0 && fuzz_ok;

    if json {
        let report = TestSuiteReport {
            ok: all_ok,
            passed,
            failed,
            cases,
            fuzz: fuzz_report,
        };
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        for c in &cases {
            if c.ok {
                println!("  PASS  {}", c.name);
            } else {
                println!(
                    "  FAIL  {}: {}",
                    c.name,
                    c.error.as_deref().unwrap_or("unknown failure")
                );
            }
        }
        if let Some(ref fr) = fuzz_report {
            println!();
            print_fuzz_human(fr);
        }
        println!("\n{passed} passed, {failed} failed");
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(crate) fn mcp_init_json(_client: &str) -> serde_json::Value {
    serde_json::json!({
        "mcpServers": {
            "ia": {
                "command": "ia",
                "args": ["mcp"]
            }
        }
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(file) = cli.launch {
        let ok = launch(&file);
        assoc::pause_before_exit(ok);
        return if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let Some(cmd) = cli.cmd else {
        return ExitCode::FAILURE; // unreachable: clap prints help when no args are given
    };
    match cmd {
        Cmd::Check { file, json } => {
            let target = resolve_target_path(file);
            let bundle = match compile_frontend(&target, false) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, true);
            } else if bundle.diags.is_empty() {
                println!(
                    "ok: {} passed type, effect, and contract checks",
                    bundle.entry_file.display()
                );
            } else {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
            }
            if has_errors(&bundle.diags) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Cmd::Run { file, target } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if has_errors(&bundle.diags) {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
                return ExitCode::FAILURE;
            }
            let ir = ia_ir::lower(&bundle.program, &bundle.checked);
            if ir.main_fn.is_none() {
                eprintln!(
                    "error: `{}` defines no `main` function",
                    bundle.entry_file.display()
                );
                return ExitCode::FAILURE;
            }
            let rt_target = match target {
                TargetArg::Wasm => Target::Wasm,
                TargetArg::Native => Target::Native,
            };
            match run_module(&ir, "main", rt_target) {
                Ok(out) => {
                    print!("{}", out.stdout);
                    if let Some(trap) = out.trap {
                        eprintln!("runtime trap: {trap}");
                        return ExitCode::FAILURE;
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Build { file, target, out } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if has_errors(&bundle.diags) {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
                return ExitCode::FAILURE;
            }
            let ir = ia_ir::lower(&bundle.program, &bundle.checked);
            match target {
                TargetArg::Wasm => {
                    let out_path = out.unwrap_or_else(|| bundle.entry_file.with_extension("wasm"));
                    match compile_wasm(&ir) {
                        Ok(bytes) => {
                            if let Err(e) = fs::write(&out_path, &bytes) {
                                eprintln!("error writing `{}`: {e}", out_path.display());
                                return ExitCode::FAILURE;
                            }
                            println!(
                                "built WASM module: {} ({} bytes)",
                                out_path.display(),
                                bytes.len()
                            );
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("codegen error: {e}");
                            ExitCode::FAILURE
                        }
                    }
                }
                TargetArg::Native => {
                    let out_path = out.unwrap_or_else(|| {
                        #[cfg(windows)]
                        {
                            bundle.entry_file.with_extension("exe")
                        }
                        #[cfg(not(windows))]
                        {
                            bundle.entry_file.with_extension("")
                        }
                    });
                    let obj_bytes = match compile_object(&ir) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("cranelift codegen error: {e}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match link_native_executable(&obj_bytes, &out_path) {
                        Ok(built_path) => {
                            println!("built native executable: {}", built_path.display());
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("{e}");
                            ExitCode::FAILURE
                        }
                    }
                }
            }
        }
        Cmd::Test {
            file,
            target,
            fuzz,
            seed,
            json,
        } => {
            let path = resolve_target_path(file);
            run_test_and_fuzz(&path, target, fuzz, seed, json)
        }
        Cmd::Fuzz {
            file,
            cases,
            seed,
            target,
            json,
        } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if has_errors(&bundle.diags) {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, json);
                return ExitCode::FAILURE;
            }
            let ir = ia_ir::lower(&bundle.program, &bundle.checked);
            let cfg = FuzzConfig {
                cases_per_fn: cases,
                seed,
                target: to_fuzz_target(target),
            };
            let report = match fuzz_contracts(&bundle.program, &bundle.checked, &ir, &cfg) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("fuzz error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            } else {
                print_fuzz_human(&report);
                println!(
                    "\nfuzzed {} function(s): {} passed, {} precondition-rejected, {} failed",
                    report.functions_fuzzed,
                    report.total_passed,
                    report.total_rejected,
                    report.total_failed
                );
            }
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Cmd::Fix {
            file,
            dry_run,
            json,
        } => {
            let src = match fs::read_to_string(&file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: failed to read `{}`: {e}", file.display());
                    return ExitCode::FAILURE;
                }
            };
            let res = auto_fix_source(&file.display().to_string(), &src);
            if !dry_run
                && res.fixed_source != src
                && let Err(e) = fs::write(&file, &res.fixed_source)
            {
                eprintln!("error: failed to write `{}`: {e}", file.display());
                return ExitCode::FAILURE;
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&res).unwrap());
            } else {
                let verb = if dry_run { "would apply" } else { "applied" };
                println!(
                    "{}: {verb} {} patch(es) in {} pass(es); {} remaining error(s)",
                    file.display(),
                    res.patches_applied,
                    res.passes,
                    res.remaining_errors
                );
                if res.remaining_errors > 0 {
                    let mut map = std::collections::HashMap::new();
                    map.insert(file.display().to_string(), res.fixed_source.clone());
                    print_diagnostics(&res.diagnostics, &map, &res.fixed_source, false);
                }
            }
            if res.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Cmd::Watch {
            file,
            target,
            fuzz,
            once,
        } => {
            let watch_target = resolve_target_path(file);
            let mut run_num = 1usize;
            println!("watching `{}`...", watch_target.display());
            let first_code =
                run_test_and_fuzz(&watch_target, target, fuzz, 0x1A00_C0DE_CAFE_0001, false);
            if once {
                return first_code;
            }
            let snapshot_mtimes = |root: &Path| -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
                collect_watch_files(root)
                    .into_iter()
                    .map(|p| {
                        let mt = fs::metadata(&p).ok().and_then(|m| m.modified().ok());
                        (p, mt)
                    })
                    .collect()
            };
            let mut prev = snapshot_mtimes(&watch_target);
            loop {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let cur = snapshot_mtimes(&watch_target);
                if cur != prev {
                    prev = cur;
                    run_num += 1;
                    println!("\n--- change detected (run #{run_num}) ---");
                    let _ =
                        run_test_and_fuzz(&watch_target, target, fuzz, 0x1A00_C0DE_CAFE_0001, false);
                }
            }
        }
        Cmd::New { name, template } => {
            let tpl = match template {
                TemplateArg::Cli => ia_project::ProjectTemplate::Cli,
                TemplateArg::Web => ia_project::ProjectTemplate::Web,
                TemplateArg::Api => ia_project::ProjectTemplate::Api,
            };
            match ia_project::scaffold_new_project_with_template(&name, tpl) {
                Ok(()) => {
                    println!(
                        "created IA project at `{}` (run `ia test {}` or `ia run {}`)",
                        name.display(),
                        name.display(),
                        name.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Add {
            name,
            path,
            git,
            rev,
            manifest,
        } => {
            let root = manifest.unwrap_or_else(|| PathBuf::from("."));
            match ia_project::add_dependency(
                &root,
                &name,
                path.as_deref(),
                git.as_deref(),
                rev.as_deref(),
            ) {
                Ok(lock_path) => {
                    println!(
                        "added dependency `{name}` to `ia.toml` and updated `{}`",
                        lock_path.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Fmt { file, check } => {
            let source = match fs::read_to_string(&file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: failed to read `{}`: {e}", file.display());
                    return ExitCode::FAILURE;
                }
            };
            let parsed = ia_parser::parse(&source, &file.display().to_string());
            let parse_errs: Vec<_> = parsed
                .diagnostics
                .into_iter()
                .filter(|d| {
                    matches!(
                        d.category,
                        ia_diagnostics::DiagnosticCategory::Lexer
                            | ia_diagnostics::DiagnosticCategory::Syntax
                    )
                })
                .collect();
            if !parse_errs.is_empty() {
                let mut m = std::collections::HashMap::new();
                m.insert(file.display().to_string(), source.clone());
                print_diagnostics(&parse_errs, &m, &source, false);
                return ExitCode::FAILURE;
            }
            let formatted = ia_ast::fmt_ast::format_program(&parsed.program);
            if check {
                if formatted == source {
                    println!("ok: {} is formatted", file.display());
                    ExitCode::SUCCESS
                } else {
                    eprintln!("diff: {} needs formatting (`ia fmt`)", file.display());
                    ExitCode::FAILURE
                }
            } else {
                if let Err(e) = fs::write(&file, formatted) {
                    eprintln!("error writing `{}`: {e}", file.display());
                    return ExitCode::FAILURE;
                }
                println!("formatted {}", file.display());
                ExitCode::SUCCESS
            }
        }
        Cmd::Surface { file, all } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let mod_name = bundle
                .entry_file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("main");
            let surface = ia_surface::extract_surface(
                mod_name,
                &bundle.program,
                &ia_surface::SurfaceOptions {
                    include_private: all,
                },
            );
            let reduction = if bundle.entry_source.is_empty() {
                0.0
            } else {
                100.0 * (1.0 - (surface.len() as f64 / bundle.entry_source.len() as f64))
            };
            println!(
                "// surface: {} chars ({:.1}% smaller than {} chars)\n{}",
                surface.len(),
                reduction.max(0.0),
                bundle.entry_source.len(),
                surface
            );
            ExitCode::SUCCESS
        }
        Cmd::Ir { file } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if has_errors(&bundle.diags) {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
                return ExitCode::FAILURE;
            }
            let ir = ia_ir::lower(&bundle.program, &bundle.checked);
            use std::io::Write;
            let _ = writeln!(std::io::stdout(), "{ir}");
            ExitCode::SUCCESS
        }
        Cmd::Dev { file, host, port } => match dev_server::run_dev_cli(&file, &host, port) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("dev server error: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::Mcp { cmd } => match cmd {
            None => match mcp::run_mcp_stdio() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("mcp server error: {e}");
                    ExitCode::FAILURE
                }
            },
            Some(McpSubCmd::Init { client, write }) => {
                let cfg = mcp_init_json(&client);
                let text = format!("{}\n", serde_json::to_string_pretty(&cfg).unwrap());
                if let Some(dest) = write {
                    if let Some(parent) = dest.parent()
                        && !parent.as_os_str().is_empty()
                        && let Err(e) = fs::create_dir_all(parent)
                    {
                        eprintln!("error: {e}");
                        return ExitCode::FAILURE;
                    }
                    if let Err(e) = fs::write(&dest, &text) {
                        eprintln!("error: failed to write `{}`: {e}", dest.display());
                        return ExitCode::FAILURE;
                    }
                    println!("wrote {client} MCP config to `{}`", dest.display());
                } else {
                    print!("{text}");
                }
                ExitCode::SUCCESS
            }
        },
        Cmd::Lsp => match lsp::run_lsp_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("lsp server error: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::Repl { target } => {
            let t = match target {
                TargetArg::Wasm => Target::Wasm,
                TargetArg::Native => Target::Native,
            };
            report(repl::run_repl(t).map(|()| String::new()))
        }
        Cmd::Package { file, format, name, version, out, debug } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => return report(Err(e)),
            };
            if has_errors(&bundle.diags) {
                print_diagnostics(&bundle.diags, &bundle.sources, &bundle.entry_source, false);
                return ExitCode::FAILURE;
            }
            let ir = ia_ir::lower(&bundle.program, &bundle.checked);
            let app_name = name.unwrap_or_else(|| {
                bundle.entry_file.file_stem().map_or("ia-app".into(), |s| s.to_string_lossy().into_owned())
            });
            let opts = package::PackageOptions {
                format,
                out_path: out.unwrap_or_else(|| PathBuf::from("dist")),
                app_name,
                version,
                target_triple: None,
                source_file: bundle.entry_file.display().to_string(),
                source_text: bundle.entry_source.clone(),
                debug_info: debug,
            };
            report(package::build_package(&ir, &opts).map(|a| {
                let note = a.cross_compiled_note.map(|n| format!("
{n}")).unwrap_or_default();
                format!("packaged {}: {}{note}", a.format_label, a.output_path.display())
            }))
        }
        Cmd::InstallAssoc => report(assoc::install_file_association()),
        Cmd::UninstallAssoc => report(assoc::uninstall_file_association()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_fix_source_cascades_syntax_effect_and_exhaustive_match() {
        let broken = r#"function log_plus(x: i64) -> i64 [pure] {
    println(x)
    x + 1
}
"#;
        let fixed = auto_fix_source("broken.ia", broken);
        assert!(fixed.ok, "remaining errors: {:?}", fixed.diagnostics);
        assert!(fixed.patches_applied >= 2);
        assert!(fixed.fixed_source.contains("fn log_plus("));
        assert!(fixed.fixed_source.contains("[io]"));

        let cfg = mcp_init_json("claude");
        assert_eq!(cfg["mcpServers"]["ia"]["command"], "ia");
        assert_eq!(cfg["mcpServers"]["ia"]["args"][0], "mcp");
    }
}
