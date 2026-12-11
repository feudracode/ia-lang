//! Command-line interface for the IA programming language (`ia`).

mod assoc;
mod dev_server;
mod lsp;
mod mcp;
mod package;
mod repl;

use clap::{Parser, Subcommand, ValueEnum};
use ia_codegen_cranelift::{compile_object_for_target, link_native_executable};
use ia_codegen_wasm::compile_wasm;
use ia_diagnostics::{Diagnostic, DiagnosticReport, Severity};
use ia_ir::verify::{ProofStatus, VerifyReport};
use ia_runtime::fuzz::{fuzz_contracts, FuzzConfig, FuzzSuiteReport, FuzzTarget};
use ia_runtime::{run_module, run_parity, Target};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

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
        /// Emit DWARF v4 debug info sections in the native binary
        #[arg(long)]
        debug: bool,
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
    /// Statically verify contracts (`requires`/`ensures`), division safety, and fixed-array bounds (QF_LIA)
    Verify {
        /// Path to `.ia` file, `ia.toml`, or project directory (defaults to `.`)
        file: Option<PathBuf>,
        /// Emit structured JSON verification report
        #[arg(long)]
        json: bool,
        /// Print generated SMT-LIB2 (QF_LIA) scripts for each proof obligation
        #[arg(long)]
        smt2: bool,
        /// Invoke external `z3` SMT solver on unresolved obligations
        #[arg(long)]
        z3: bool,
    },
    /// Add a local path or Git/SemVer dependency to `ia.toml` and update `ia.lock`
    Add {
        name: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        git: Option<String>,
        #[arg(long)]
        rev: Option<String>,
        /// SemVer version constraint (e.g. `^1.2.0`, `~0.4.0`, `>=1.0.0, <2.0.0`) for `--git` deps
        #[arg(long)]
        version: Option<String>,
        /// Project directory containing `ia.toml` (defaults to `.`)
        #[arg(long)]
        manifest: Option<PathBuf>,
    },
    /// Fetch and check out all Git/SemVer dependencies declared in `ia.toml` and update `ia.lock`
    Install {
        /// Project directory containing `ia.toml` (defaults to `.`)
        dir: Option<PathBuf>,
        /// Explicit project directory containing `ia.toml`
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
    /// Emit WebAssembly Component Model WIT interface for a `.ia` file or project
    Wit {
        file: Option<PathBuf>,
        /// Write WIT output to a file instead of stdout
        #[arg(short = 'o', long)]
        out: Option<PathBuf>,
        /// Override package name in the WIT header
        #[arg(long)]
        name: Option<String>,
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
        /// Target triple (e.g. `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`)
        #[arg(long)]
        target: Option<String>,
        /// Embed DWARF debug info in the native binary
        #[arg(long)]
        debug: bool,
    },
    /// Register `.ia` files to open with `ia` (double-click to run)
    InstallAssoc,
    /// Remove the `.ia` file association
    UninstallAssoc,
    /// Install `ia` permanently into user bin, add to PATH, and register `.ia` double-click
    SelfInstall,
}

/// Double-click entrypoint: serve MVU web apps in the browser, run `main()` (or tests) natively.
fn launch(file: &Path) -> bool {
    let abs_file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    if let Some(parent) = abs_file.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::env::set_current_dir(parent);
    }
    let bundle = match compile_frontend(&abs_file, false) {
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
        return report(
            dev_server::run_dev_cli_with_open(&abs_file, "127.0.0.1", 0, true)
                .map(|()| String::new()),
        ) == ExitCode::SUCCESS;
    }
    let ir = ia_ir::lower(&bundle.program, &bundle.checked);
    if ir.main_fn.is_some() {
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
    } else if !ir.tests.is_empty() {
        let mut all_ok = true;
        let mut passed = 0usize;
        let mut failed = 0usize;
        for t in &ir.tests {
            match run_module(&ir, &t.export_name, Target::Native) {
                Ok(out) if out.trap.is_none() => {
                    passed += 1;
                    println!("  PASS  {}", t.display_name);
                }
                Ok(out) => {
                    failed += 1;
                    all_ok = false;
                    println!(
                        "  FAIL  {}: {}",
                        t.display_name,
                        out.trap.as_deref().unwrap_or("runtime trap")
                    );
                }
                Err(e) => {
                    failed += 1;
                    all_ok = false;
                    println!("  FAIL  {}: {e}", t.display_name);
                }
            }
        }
        println!("\n{passed} passed, {failed} failed");
        all_ok
    } else {
        eprintln!(
            "error: `{}` defines no `main` function, MVU app (`init`/`update`/`view`), or `test` blocks",
            abs_file.display()
        );
        false
    }
}

fn tokenize_smt_sexp(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_comment = false;
    for ch in s.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            continue;
        }
        match ch {
            ';' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                in_comment = true;
            }
            '(' | ')' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                tokens.push(ch.to_string());
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn parse_z3_model(output: &str) -> Option<BTreeMap<String, i64>> {
    let tokens = tokenize_smt_sexp(output);
    let mut model = BTreeMap::new();
    let mut i = 0usize;
    while i + 5 < tokens.len() {
        // Match: ( define-fun <var> ( ) Int <val> )
        if tokens[i] == "("
            && tokens[i + 1] == "define-fun"
            && tokens[i + 3] == "("
            && tokens[i + 4] == ")"
            && tokens[i + 5] == "Int"
        {
            let var = &tokens[i + 2];
            if i + 7 < tokens.len()
                && tokens[i + 6] == "("
                && tokens[i + 7] == "-"
                && i + 9 < tokens.len()
                && tokens[i + 9] == ")"
            {
                if let Ok(v) = tokens[i + 8].parse::<i64>() {
                    model.insert(var.clone(), -v);
                }
                i += 10;
                continue;
            } else if i + 6 < tokens.len()
                && let Ok(v) = tokens[i + 6].parse::<i64>()
            {
                model.insert(var.clone(), v);
                i += 7;
                continue;
            }
        }
        i += 1;
    }
    if model.is_empty() { None } else { Some(model) }
}

fn refine_verify_report_with_solver<F>(
    report: &mut VerifyReport,
    mut run_solver: F,
) -> Result<(), String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    for ob in &mut report.obligations {
        if ob.status != ProofStatus::Unknown {
            continue;
        }
        if ob.z3_queries.is_empty() {
            ob.note = Some("skipped z3: obligation is not faithfully expressible in QF_LIA".into());
            continue;
        }
        let mut all_unsat = true;
        let mut refuted_cex = None;
        let mut last_other: Option<String> = None;
        for script in &ob.z3_queries {
            let stdout = run_solver(script)?;
            let first_line = stdout.lines().next().unwrap_or("").trim();
            match first_line {
                "unsat" => {}
                "sat" => {
                    all_unsat = false;
                    refuted_cex = Some(parse_z3_model(&stdout));
                    break;
                }
                other => {
                    all_unsat = false;
                    last_other = Some(other.to_string());
                }
            }
        }
        if let Some(cex) = refuted_cex {
            ob.status = ProofStatus::Refuted;
            ob.counterexample = cex;
            ob.note = Some("refuted by z3".into());
        } else if all_unsat && ob.z3_complete {
            ob.status = ProofStatus::Proved;
            ob.counterexample = None;
            ob.note = Some("proved by z3".into());
        } else if let Some(other) = last_other {
            ob.note = Some(format!("z3 returned `{other}`"));
        } else {
            ob.note = Some("partial QF_LIA paths unsat in z3, but unmodeled paths remain".into());
        }
    }
    report.proved = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Proved)
        .count();
    report.refuted = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Refuted)
        .count();
    report.unknown = report
        .obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Unknown)
        .count();
    Ok(())
}

fn refine_verify_report_with_z3(report: &mut VerifyReport) -> Result<(), String> {
    refine_verify_report_with_solver(report, |script| {
        let mut child = Command::new("z3")
            .args(["-in", "-smt2"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "`--z3` requested, but failed to invoke `z3` ({e}); install Z3 and ensure it is on PATH"
                )
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(script.as_bytes())
                .map_err(|e| format!("failed sending SMT-LIB2 to `z3`: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("failed waiting on `z3`: {e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    })
}

fn resolve_manifest_root(path: PathBuf) -> PathBuf {
    if path.file_name().and_then(|n| n.to_str()) == Some("ia.toml") {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        if parent.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            parent.to_path_buf()
        }
    } else {
        path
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
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // Handle `ia --launch <file.ia> [extra_args...]` directly so Windows `%*` / drag-and-drop
    // arguments are never rejected as unknown Clap subcommands and remain visible to `args_get()`.
    if raw_args.len() >= 3 && raw_args[1] == "--launch" {
        let ok = launch(Path::new(&raw_args[2]));
        assoc::pause_before_exit(ok);
        return if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    // Support direct `ia <file.ia> [extra_args...]` execution (terminal shortcut or drag-and-drop).
    if raw_args.len() >= 2 {
        let candidate = Path::new(&raw_args[1]);
        let is_flag = raw_args[1]
            .to_str()
            .is_some_and(|s| s.starts_with('-'));
        let is_ia = candidate
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ia"));
        if !is_flag && is_ia {
            return if launch(candidate) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
    }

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
        Cmd::Build {
            file,
            target,
            out,
            debug,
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
                    let source_file = bundle.entry_file.display().to_string();
                    let obj_bytes = match compile_object_for_target(&ir, None, &source_file, debug) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("cranelift codegen error: {e}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match link_native_executable(&obj_bytes, &out_path) {
                        Ok(built_path) => {
                            let dbg_note = if debug { " (with DWARF debug info)" } else { "" };
                            println!(
                                "built native executable: {}{dbg_note}",
                                built_path.display()
                            );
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
        Cmd::Verify {
            file,
            json,
            smt2,
            z3,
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
            let mut report = ia_ir::verify::verify_program(&bundle.program, &bundle.checked);
            if z3 && let Err(e) = refine_verify_report_with_z3(&mut report) {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            let ok = !report.has_refuted();
            if json {
                let obligations: Vec<serde_json::Value> = report
                    .obligations
                    .iter()
                    .map(|o| {
                        let mut obj = serde_json::json!({
                            "function": o.function,
                            "kind": o.kind,
                            "line": o.line,
                            "description": o.description,
                            "status": o.status.as_str(),
                            "counterexample": o.counterexample,
                            "note": o.note,
                        });
                        if smt2 {
                            obj["smt2"] = serde_json::Value::String(o.smt2.clone());
                        }
                        obj
                    })
                    .collect();
                let payload = serde_json::json!({
                    "ok": ok,
                    "proved": report.proved,
                    "refuted": report.refuted,
                    "unknown": report.unknown,
                    "obligations": obligations,
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            } else {
                for o in &report.obligations {
                    println!(
                        "  {:7} {} (line {}, {}): {}",
                        o.status.as_str(),
                        o.function,
                        o.line,
                        o.kind,
                        o.description
                    );
                    if let Some(ref cex) = o.counterexample {
                        let pairs: Vec<String> =
                            cex.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        println!("          counterexample: {}", pairs.join(", "));
                    }
                    if let Some(ref note) = o.note {
                        println!("          note: {note}");
                    }
                    if smt2 && !o.smt2.trim().is_empty() {
                        println!("; --- SMT-LIB2 ({} line {} {}) ---", o.function, o.line, o.kind);
                        print!("{}", o.smt2);
                    }
                }
                if report.obligations.is_empty() {
                    println!("0 proved, 0 refuted, 0 unknown (no proof obligations found)");
                } else {
                    println!(
                        "\n{} proved, {} refuted, {} unknown",
                        report.proved, report.refuted, report.unknown
                    );
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Cmd::Add {
            name,
            path,
            git,
            rev,
            version,
            manifest,
        } => {
            let root = resolve_manifest_root(manifest.unwrap_or_else(|| PathBuf::from(".")));
            match ia_project::add_dependency_with_version(
                &root,
                &name,
                path.as_deref(),
                git.as_deref(),
                rev.as_deref(),
                version.as_deref(),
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
        Cmd::Install { dir, manifest } => {
            let root = resolve_manifest_root(manifest.or(dir).unwrap_or_else(|| PathBuf::from(".")));
            match ia_project::install_dependencies(&root) {
                Ok(summary) => {
                    if summary.is_empty() {
                        println!("no dependencies declared in `ia.toml`; updated `ia.lock`");
                    } else {
                        for item in &summary {
                            println!("  installed {item}");
                        }
                        println!(
                            "installed {} dependency(ies) and updated `ia.lock`",
                            summary.len()
                        );
                    }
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
        Cmd::Wit { file, out, name } => {
            let path = resolve_target_path(file);
            let bundle = match compile_frontend(&path, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let pkg_name = name.as_deref().unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ia-module")
            });
            let wit = ia_surface::emit_wit(&bundle.program, pkg_name);
            if let Some(out_path) = out {
                if let Err(e) = fs::write(&out_path, &wit) {
                    eprintln!("error: failed to write {}: {e}", out_path.display());
                    return ExitCode::FAILURE;
                }
                println!("wrote {}", out_path.display());
            } else {
                print!("{wit}");
            }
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
        Cmd::Package {
            file,
            format,
            name,
            version,
            out,
            target,
            debug,
        } => {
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
                bundle
                    .entry_file
                    .file_stem()
                    .map_or("ia-app".into(), |s| s.to_string_lossy().into_owned())
            });
            let out_path = out.unwrap_or_else(|| PathBuf::from("dist").join(&app_name));
            let opts = package::PackageOptions {
                format,
                out_path,
                app_name,
                version,
                target_triple: target,
                source_file: bundle.entry_file.display().to_string(),
                source_text: bundle.entry_source.clone(),
                debug_info: debug,
            };
            report(package::build_package(&ir, &opts).map(|a| {
                let note = a
                    .cross_compiled_note
                    .map(|n| format!("\n{n}"))
                    .unwrap_or_default();
                format!(
                    "packaged {}: {}{note}",
                    a.format_label,
                    a.output_path.display()
                )
            }))
        }
        Cmd::InstallAssoc => report(assoc::install_file_association()),
        Cmd::UninstallAssoc => report(assoc::uninstall_file_association()),
        Cmd::SelfInstall => report(assoc::self_install()),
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

    #[test]
    fn cli_parses_v04_subcommands_and_flags() {
        let cli_v = Cli::try_parse_from(["ia", "verify", "app.ia", "--json", "--smt2", "--z3"])
            .expect("verify args");
        assert!(matches!(
            cli_v.cmd,
            Some(Cmd::Verify {
                json: true,
                smt2: true,
                z3: true,
                ..
            })
        ));

        let cli_add = Cli::try_parse_from([
            "ia",
            "add",
            "kit",
            "--git",
            "https://example.com/kit.git",
            "--version",
            "^1.2.0",
        ])
        .expect("add --version");
        assert!(matches!(
            cli_add.cmd,
            Some(Cmd::Add {
                version: Some(ref v),
                ..
            }) if v == "^1.2.0"
        ));

        let cli_inst = Cli::try_parse_from(["ia", "install", "my_proj"]).expect("install");
        assert!(matches!(cli_inst.cmd, Some(Cmd::Install { dir: Some(_), .. })));

        let cli_build = Cli::try_parse_from(["ia", "build", "--target", "native", "--debug", "a.ia"])
            .expect("build --debug");
        assert!(matches!(cli_build.cmd, Some(Cmd::Build { debug: true, .. })));

        let cli_pkg = Cli::try_parse_from([
            "ia",
            "package",
            "--format",
            "macos-dmg",
            "--target",
            "aarch64-apple-darwin",
            "--debug",
            "a.ia",
        ])
        .expect("package --target");
        assert!(matches!(
            cli_pkg.cmd,
            Some(Cmd::Package {
                format: package::PackageFormat::MacosDmg,
                target: Some(ref t),
                debug: true,
                ..
            }) if t == "aarch64-apple-darwin"
        ));

        let cli_wit = Cli::try_parse_from([
            "ia",
            "wit",
            "examples/transfer.ia",
            "--name",
            "bank",
            "-o",
            "bank.wit",
        ])
        .expect("wit");
        assert!(matches!(
            cli_wit.cmd,
            Some(Cmd::Wit {
                out: Some(_),
                name: Some(ref n),
                ..
            }) if n == "bank"
        ));

        let cli_si = Cli::try_parse_from(["ia", "self-install"]).expect("self-install");
        assert!(matches!(cli_si.cmd, Some(Cmd::SelfInstall)));
    }

    #[test]
    fn parses_z3_model_positive_and_negative_values() {
        let sample = "sat\n(\n  (define-fun x () Int\n    (- 5))\n  (define-fun myInt () Int (- 12))\n  (define-fun y () Int\n    12)\n)\n";
        let m = parse_z3_model(sample).expect("model");
        assert_eq!(m.get("x"), Some(&-5));
        assert_eq!(m.get("myInt"), Some(&-12));
        assert_eq!(m.get("y"), Some(&12));

        let single = "sat\n(model (define-fun a () Int (- 3)) (define-fun b () Int 7))";
        let m2 = parse_z3_model(single).expect("single-line model");
        assert_eq!(m2.get("a"), Some(&-3));
        assert_eq!(m2.get("b"), Some(&7));
    }

    #[test]
    fn z3_refinement_is_sound_for_unmodeled_and_multipath_obligations() {
        // 1. `transfer.ia` is now natively proved by v0.5 struct/Result/match verifier!
        let transfer_src = include_str!("../../../examples/transfer.ia");
        let parsed = ia_parser::parse(transfer_src, "transfer.ia");
        let checked = ia_typeck::check(&parsed.program, transfer_src, "transfer.ia");
        let transfer_rep = ia_ir::verify::verify_program(&parsed.program, &checked);
        assert_eq!(transfer_rep.proved, 1);
        assert_eq!(transfer_rep.unknown, 0);

        // 1b. Truly unmodeled obligation (e.g. string call in postcondition) MUST NOT be sent to Z3 or falsely proved!
        let unmodeled_src = r#"
pub fn greet_len(s: str) -> i64 [pure]
    ensures(r => r == str_len(s) + 1)
{
    str_len(s) + 1
}
"#;
        let up = ia_parser::parse(unmodeled_src, "unmodeled.ia");
        let uc = ia_typeck::check(&up.program, unmodeled_src, "unmodeled.ia");
        let mut rep = ia_ir::verify::verify_program(&up.program, &uc);
        assert_eq!(rep.unknown, 1);
        assert!(
            rep.obligations[0].z3_queries.is_empty(),
            "unmodeled ensures must not emit bogus QF_LIA query"
        );
        refine_verify_report_with_solver(&mut rep, |_| {
            panic!("solver must not be invoked on unmodeled obligation")
        })
        .unwrap();
        assert_eq!(rep.proved, 0);
        assert_eq!(rep.unknown, 1);

        // 2. Buggy loop mutating variable must NEVER be marked PROVED!
        let loop_src = r#"
pub fn buggy_loop(n: i64) -> i64 [pure]
    requires(n > 0)
    ensures(r => r >= 0)
{
    let mut x = 1
    let mut i = 0
    while i < n {
        x = -100
        i = i + 1
    }
    x
}
"#;
        let lp = ia_parser::parse(loop_src, "loop.ia");
        let lc = ia_typeck::check(&lp.program, loop_src, "loop.ia");
        let lrep = ia_ir::verify::verify_program(&lp.program, &lc);
        assert_eq!(lrep.proved, 0, "buggy loop must NEVER be PROVED");
        assert_eq!(lrep.unknown, 1);

        // 3. Complete exact QF_LIA obligation becomes PROVED when all queries return unsat,
        //    and REFUTED with counterexample when any query returns sat.
        let mut mock_rep = VerifyReport {
            obligations: vec![
                ia_ir::verify::ProofObligation {
                    function: "f".into(),
                    kind: "ensures".into(),
                    line: 1,
                    description: "exact".into(),
                    status: ProofStatus::Unknown,
                    counterexample: None,
                    smt2: "(check-sat)".into(),
                    z3_queries: vec!["q1".into(), "q2".into()],
                    z3_complete: true,
                    note: None,
                },
                ia_ir::verify::ProofObligation {
                    function: "g".into(),
                    kind: "ensures".into(),
                    line: 2,
                    description: "partial".into(),
                    status: ProofStatus::Unknown,
                    counterexample: None,
                    smt2: "(check-sat)".into(),
                    z3_queries: vec!["q3".into()],
                    z3_complete: false,
                    note: None,
                },
            ],
            proved: 0,
            refuted: 0,
            unknown: 2,
        };
        refine_verify_report_with_solver(&mut mock_rep, |_| Ok("unsat\n".into())).unwrap();
        assert_eq!(mock_rep.obligations[0].status, ProofStatus::Proved);
        assert_eq!(
            mock_rep.obligations[1].status,
            ProofStatus::Unknown,
            "incomplete multi-path obligation must stay Unknown"
        );
        assert_eq!(mock_rep.proved, 1);
        assert_eq!(mock_rep.unknown, 1);
    }

    #[test]
    fn resolves_manifest_file_or_dir_path() {
        assert_eq!(
            resolve_manifest_root(PathBuf::from("examples/multi_file_app/ia.toml")),
            PathBuf::from("examples/multi_file_app")
        );
        assert_eq!(
            resolve_manifest_root(PathBuf::from("ia.toml")),
            PathBuf::from(".")
        );
        assert_eq!(
            resolve_manifest_root(PathBuf::from("examples/multi_file_app")),
            PathBuf::from("examples/multi_file_app")
        );
    }
}
