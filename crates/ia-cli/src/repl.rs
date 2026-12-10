//! Interactive REPL (`ia repl`) powered by Cranelift Native JIT (or WASM via `:target wasm`).

use ia_diagnostics::Severity;
use ia_runtime::{run_module, Target};
use std::io::{self, BufRead, Write};
use std::path::Path;

pub struct ReplSession {
    pub decls: Vec<String>,
    pub bindings: Vec<String>,
    pub target: Target,
}

#[derive(Debug, Clone)]
pub struct ReplOutput {
    pub stdout: String,
    pub value: Option<String>,
    pub ty: Option<String>,
    pub error: Option<String>,
    pub should_quit: bool,
}

impl ReplSession {
    pub fn new(target: Target) -> Self {
        Self {
            decls: Vec::new(),
            bindings: Vec::new(),
            target,
        }
    }

    fn build_source(&self, extra_decl: Option<&str>, main_tail: &str) -> String {
        let mut s = String::new();
        for d in &self.decls {
            s.push_str(d);
            s.push('\n');
        }
        if let Some(ed) = extra_decl {
            s.push_str(ed);
            s.push('\n');
        }
        s.push_str("pub fn main() [io, fs, net, unsafe] {\n");
        for b in &self.bindings {
            s.push_str("    ");
            s.push_str(b);
            s.push('\n');
        }
        if !main_tail.is_empty() {
            s.push_str("    ");
            s.push_str(main_tail);
            s.push('\n');
        }
        s.push_str("}\n");
        s
    }

    fn check_and_infer_tail(&self, expr: &str) -> Result<ia_typeck::Ty, String> {
        let probe = self.build_source(None, &format!("let __repl_probe = {expr}"));
        let parsed = ia_parser::parse(&probe, "<repl>");
        let mut diags = parsed.diagnostics;
        let checked = ia_typeck::check(&parsed.program, &probe, "<repl>");
        diags.extend(checked.diagnostics);
        if diags.iter().any(|d| d.severity == Severity::Error) {
            let rendered: Vec<String> = diags
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| d.render_human(&probe))
                .collect();
            return Err(rendered.join("\n"));
        }
        // Find the `let __repl_probe = <expr>` statement in `main` to inspect its inferred type
        for item in &parsed.program.items {
            if let ia_ast::Item::Fn(f) = item
                && f.name == "main"
                && let Some(ia_ast::Stmt {
                    kind: ia_ast::StmtKind::Let { value, .. },
                    ..
                }) = f.body.stmts.last()
            {
                let key = (value.span.start, value.span.end);
                if let Some(ty) = checked
                    .fn_expr_types
                    .get("main")
                    .and_then(|m| m.get(&key))
                    .or_else(|| checked.expr_types.get(&key))
                {
                    return Ok(ty.clone());
                }
            }
        }
        Ok(ia_typeck::Ty::Unit)
    }

    fn run_source(&self, src: &str) -> Result<String, String> {
        let parsed = ia_parser::parse(src, "<repl>");
        let mut diags = parsed.diagnostics;
        let checked = ia_typeck::check(&parsed.program, src, "<repl>");
        diags.extend(checked.diagnostics.clone());
        if diags.iter().any(|d| d.severity == Severity::Error) {
            let rendered: Vec<String> = diags
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| d.render_human(src))
                .collect();
            return Err(rendered.join("\n"));
        }
        let ir = ia_ir::lower(&parsed.program, &checked);
        let outcome = run_module(&ir, "main", self.target)?;
        if let Some(trap) = outcome.trap {
            return Err(format!("runtime trap: {trap}"));
        }
        Ok(outcome.stdout)
    }

    pub fn eval_line(&mut self, raw: &str) -> ReplOutput {
        let line = raw.trim();
        if line.is_empty() {
            return ReplOutput {
                stdout: String::new(),
                value: None,
                ty: None,
                error: None,
                should_quit: false,
            };
        }

        // REPL meta-commands
        if let Some(cmd_rest) = line.strip_prefix(':') {
            let mut parts = cmd_rest.splitn(2, char::is_whitespace);
            let cmd = parts.next().unwrap_or("");
            let arg = parts.next().unwrap_or("").trim();
            return match cmd {
                "q" | "quit" | "exit" => ReplOutput {
                    stdout: String::new(),
                    value: None,
                    ty: None,
                    error: None,
                    should_quit: true,
                },
                "help" | "h" => ReplOutput {
                    stdout: "IA REPL commands:\n  :help              show this help\n  :type <expr>       inspect inferred type without executing\n  :env               list active declarations and bindings\n  :target wasm|native switch execution backend\n  :load <file.ia>    load top-level declarations from a .ia file\n  :clear             reset session state\n  :quit              exit REPL\n".into(),
                    value: None,
                    ty: None,
                    error: None,
                    should_quit: false,
                },
                "clear" => {
                    self.decls.clear();
                    self.bindings.clear();
                    ReplOutput {
                        stdout: "session cleared\n".into(),
                        value: None,
                        ty: None,
                        error: None,
                        should_quit: false,
                    }
                }
                "env" => {
                    let mut out = String::new();
                    out.push_str(&format!(
                        "target: {}\n",
                        if self.target == Target::Native { "native" } else { "wasm" }
                    ));
                    if self.decls.is_empty() && self.bindings.is_empty() {
                        out.push_str("(empty)\n");
                    } else {
                        for d in &self.decls {
                            out.push_str(&format!("  decl: {}\n", d.lines().next().unwrap_or("")));
                        }
                        for b in &self.bindings {
                            out.push_str(&format!("  bind: {b}\n"));
                        }
                    }
                    ReplOutput {
                        stdout: out,
                        value: None,
                        ty: None,
                        error: None,
                        should_quit: false,
                    }
                }
                "target" => match arg {
                    "wasm" => {
                        self.target = Target::Wasm;
                        ReplOutput {
                            stdout: "switched backend to wasm\n".into(),
                            value: None,
                            ty: None,
                            error: None,
                            should_quit: false,
                        }
                    }
                    "native" => {
                        self.target = Target::Native;
                        ReplOutput {
                            stdout: "switched backend to native (Cranelift JIT)\n".into(),
                            value: None,
                            ty: None,
                            error: None,
                            should_quit: false,
                        }
                    }
                    _ => ReplOutput {
                        stdout: String::new(),
                        value: None,
                        ty: None,
                        error: Some("usage: :target wasm | native".into()),
                        should_quit: false,
                    },
                },
                "type" | "t" => {
                    if arg.is_empty() {
                        return ReplOutput {
                            stdout: String::new(),
                            value: None,
                            ty: None,
                            error: Some("usage: :type <expr>".into()),
                            should_quit: false,
                        };
                    }
                    match self.check_and_infer_tail(arg) {
                        Ok(ty) => ReplOutput {
                            stdout: String::new(),
                            value: None,
                            ty: Some(format!("{ty}")),
                            error: None,
                            should_quit: false,
                        },
                        Err(e) => ReplOutput {
                            stdout: String::new(),
                            value: None,
                            ty: None,
                            error: Some(e),
                            should_quit: false,
                        },
                    }
                }
                "load" => {
                    if arg.is_empty() {
                        return ReplOutput {
                            stdout: String::new(),
                            value: None,
                            ty: None,
                            error: Some("usage: :load <file.ia>".into()),
                            should_quit: false,
                        };
                    }
                    match std::fs::read_to_string(Path::new(arg)) {
                        Ok(src) => {
                            let parsed = ia_parser::parse(&src, arg);
                            if parsed
                                .diagnostics
                                .iter()
                                .any(|d| d.severity == Severity::Error)
                            {
                                return ReplOutput {
                                    stdout: String::new(),
                                    value: None,
                                    ty: None,
                                    error: Some(format!("parse error loading `{arg}`")),
                                    should_quit: false,
                                };
                            }
                            let mut kept = Vec::new();
                            for item in &parsed.program.items {
                                if let ia_ast::Item::Fn(f) = item
                                    && f.name == "main"
                                {
                                    continue;
                                }
                                if matches!(item, ia_ast::Item::Test(_)) {
                                    continue;
                                }
                                let sub = ia_ast::Program {
                                    items: vec![item.clone()],
                                };
                                kept.push(ia_ast::fmt_ast::format_program(&sub));
                            }
                            let count = kept.len();
                            self.decls.extend(kept);
                            ReplOutput {
                                stdout: format!("loaded {count} declaration(s) from `{arg}`\n"),
                                value: None,
                                ty: None,
                                error: None,
                                should_quit: false,
                            }
                        }
                        Err(e) => ReplOutput {
                            stdout: String::new(),
                            value: None,
                            ty: None,
                            error: Some(format!("failed to read `{arg}`: {e}")),
                            should_quit: false,
                        },
                    }
                }
                _ => ReplOutput {
                    stdout: String::new(),
                    value: None,
                    ty: None,
                    error: Some(format!("unknown REPL command `:{cmd}` (try `:help`)")),
                    should_quit: false,
                },
            };
        }

        // 1. Top-level declaration (`fn`, `pub`, `async fn`, `struct`, `enum`, `trait`, `impl`, `@derive`, `@repr`, `use`)
        let is_decl = [
            "fn ", "pub ", "async fn ", "struct ", "enum ", "trait ", "impl ", "@derive", "@repr",
            "@hot_reload", "use ", "extern ",
        ]
        .iter()
        .any(|p| line.starts_with(p));
        if is_decl {
            let probe = self.build_source(Some(line), "");
            if let Err(e) = self.run_source(&probe) {
                return ReplOutput {
                    stdout: String::new(),
                    value: None,
                    ty: None,
                    error: Some(e),
                    should_quit: false,
                };
            }
            self.decls.push(line.to_string());
            return ReplOutput {
                stdout: String::new(),
                value: Some("defined".into()),
                ty: None,
                error: None,
                should_quit: false,
            };
        }

        // 2. Persistent `let` binding
        if line.starts_with("let ") {
            let test_src = self.build_source(None, line);
            match self.run_source(&test_src) {
                Ok(out) => {
                    self.bindings.push(line.to_string());
                    return ReplOutput {
                        stdout: out,
                        value: None,
                        ty: None,
                        error: None,
                        should_quit: false,
                    };
                }
                Err(e) => {
                    return ReplOutput {
                        stdout: String::new(),
                        value: None,
                        ty: None,
                        error: Some(e),
                        should_quit: false,
                    };
                }
            }
        }

        // 3. Statement (`while`, `for`, `assert`, assignment)
        let is_stmt = line.starts_with("while ")
            || line.starts_with("for ")
            || line.starts_with("assert ");
        if is_stmt {
            let src = self.build_source(None, line);
            return match self.run_source(&src) {
                Ok(out) => {
                    self.bindings.push(line.to_string());
                    ReplOutput {
                        stdout: out,
                        value: None,
                        ty: None,
                        error: None,
                        should_quit: false,
                    }
                }
                Err(e) => ReplOutput {
                    stdout: String::new(),
                    value: None,
                    ty: None,
                    error: Some(e),
                    should_quit: false,
                },
            };
        }

        // 4. Expression evaluation with inferred type and value display
        match self.check_and_infer_tail(line) {
            Ok(ty) => {
                let ty_str = format!("{ty}");
                let printable = matches!(
                    ty,
                    ia_typeck::Ty::I64
                        | ia_typeck::Ty::U64
                        | ia_typeck::Ty::F64
                        | ia_typeck::Ty::Bool
                        | ia_typeck::Ty::Str
                        | ia_typeck::Ty::Html
                );
                let tail = if ty == ia_typeck::Ty::Unit {
                    line.to_string()
                } else if printable {
                    format!("let __repl_val = {line}\n    print(\"__IA_REPL_VAL__\")\n    print(__repl_val)")
                } else {
                    format!("let __repl_val = {line}\n    print(\"__IA_REPL_VAL__\")\n    print(f\"{{__repl_val}}\")")
                };
                // Wait: f-strings only format printable/Show types; fallback to plain eval if f-string fails
                let src = self.build_source(None, &tail);
                match self.run_source(&src) {
                    Ok(raw_out) => {
                        if let Some((before, val)) = raw_out.rsplit_once("__IA_REPL_VAL__") {
                            ReplOutput {
                                stdout: before.to_string(),
                                value: Some(val.to_string()),
                                ty: Some(ty_str),
                                error: None,
                                should_quit: false,
                            }
                        } else {
                            ReplOutput {
                                stdout: raw_out,
                                value: None,
                                ty: if ty == ia_typeck::Ty::Unit {
                                    None
                                } else {
                                    Some(ty_str)
                                },
                                error: None,
                                should_quit: false,
                            }
                        }
                    }
                    Err(_) if !printable => {
                        let fallback_src = self.build_source(None, &format!("let _ = {line}"));
                        match self.run_source(&fallback_src) {
                            Ok(out) => ReplOutput {
                                stdout: out,
                                value: Some(format!("<{ty_str}>")),
                                ty: Some(ty_str),
                                error: None,
                                should_quit: false,
                            },
                            Err(e) => ReplOutput {
                                stdout: String::new(),
                                value: None,
                                ty: None,
                                error: Some(e),
                                should_quit: false,
                            },
                        }
                    }
                    Err(e) => ReplOutput {
                        stdout: String::new(),
                        value: None,
                        ty: None,
                        error: Some(e),
                        should_quit: false,
                    },
                }
            }
            Err(_) => {
                // Might be an assignment statement like `x = x + 1`
                let src = self.build_source(None, line);
                match self.run_source(&src) {
                    Ok(out) => {
                        self.bindings.push(line.to_string());
                        ReplOutput {
                            stdout: out,
                            value: None,
                            ty: None,
                            error: None,
                            should_quit: false,
                        }
                    }
                    Err(e) => ReplOutput {
                        stdout: String::new(),
                        value: None,
                        ty: None,
                        error: Some(e),
                        should_quit: false,
                    },
                }
            }
        }
    }
}

fn brace_balance(s: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for ch in s.chars() {
        if escape {
            escape = false;
            continue;
        }
        if in_str {
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Run interactive stdin/stdout REPL loop.
pub fn run_repl(target: Target) -> Result<(), String> {
    println!(
        "IA v0.4 interactive REPL ({} backend) — type `:help` for commands, `:quit` to exit.",
        if target == Target::Native {
            "Cranelift Native JIT"
        } else {
            "WASM"
        }
    );
    let mut session = ReplSession::new(target);
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut buf = String::new();
    let mut lines = stdin.lock().lines();
    loop {
        if buf.is_empty() {
            print!("ia> ");
        } else {
            print!("... ");
        }
        let _ = stdout.flush();
        let Some(Ok(line)) = lines.next() else { break };
        if !buf.is_empty() {
            buf.push('\n');
        }
        buf.push_str(&line);
        if brace_balance(&buf) > 0 {
            continue;
        }
        let input = std::mem::take(&mut buf);
        let res = session.eval_line(&input);
        if !res.stdout.is_empty() {
            print!("{}", res.stdout);
            if !res.stdout.ends_with('\n') {
                println!();
            }
        }
        if let Some(err) = res.error {
            eprintln!("{err}");
        } else if let Some(val) = res.value {
            if let Some(ty) = res.ty {
                println!("=> {val} : {ty}");
            } else {
                println!("=> {val}");
            }
        } else if let Some(ty) = res.ty {
            println!(": {ty}");
        }
        if res.should_quit {
            break;
        }
    }
    Ok(())
}
