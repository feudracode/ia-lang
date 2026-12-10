//! Command-line interface for the IA programming language (`ia`).

mod dev_server;
mod lsp;
mod mcp;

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
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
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
    /// Scaffold a new multi-file IA project (`ia.toml` + `src/main.ia` + `src/math.ia`)
    New {
        name: PathBuf,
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
    /// Run the built-in Model Context Protocol (MCP) server over stdio for AI agents
    Mcp,
    /// Run the built-in Language Server Protocol (LSP) server over stdio for editors/IDEs
    Lsp,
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.cmd {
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
            let include_local = path.is_dir()
                || path.file_name().and_then(|s| s.to_str()) == Some("ia.toml");
            let bundle = match compile_frontend(&path, include_local) {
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
        Cmd::New { name } => match ia_project::scaffold_new_project(&name) {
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
        },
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
        Cmd::Mcp => match mcp::run_mcp_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mcp server error: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::Lsp => match lsp::run_lsp_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("lsp server error: {e}");
                ExitCode::FAILURE
            }
        },
    }
}
