//! Native Language Server Protocol (LSP 3.17) server over stdio (`ia lsp`).
//!
//! Provides live diagnostics, Quick Fix code actions backed by IA's self-healing
//! `suggested_patches`, hover signatures (with effects & contracts), autocomplete,
//! document symbols, go-to-definition, and canonical formatting (`ia fmt`).

use ia_ast::fmt_ast::{format_expr_inline, format_program, format_type_expr};
use ia_ast::{Contract, Item, Program};
use ia_diagnostics::{Diagnostic, DiagnosticCategory, Severity, Span};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};

struct DocState {
    text: String,
    program: Program,
    diagnostics: Vec<Diagnostic>,
    checked: ia_typeck::CheckedProgram,
}

pub struct LspServer {
    docs: HashMap<String, DocState>,
    shutdown_requested: bool,
}

impl LspServer {
    pub fn new() -> Self {
        Self {
            docs: HashMap::new(),
            shutdown_requested: false,
        }
    }

    fn analyze_doc(&mut self, uri: &str, text: String) -> Value {
        let local_parsed = ia_parser::parse(&text, uri);
        let has_uses = local_parsed
            .program
            .items
            .iter()
            .any(|it| matches!(it, Item::Use(_)));

        let (merged_program, mut diags) = if has_uses && let Some(fs_path) = uri_to_fs_path(uri) {
            let manifest_info = ia_project::find_manifest(&fs_path);
            let project_root = manifest_info.as_ref().map(|(r, _)| r.clone());
            let deps = manifest_info
                .map(|(_, m)| m.dependencies)
                .unwrap_or_default();
            let entry_str = fs_path.display().to_string();
            let loaded = ia_project::resolve_with_loader(&entry_str, &text, |mod_path, from| {
                let from_dir = std::path::Path::new(from)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                let rel: std::path::PathBuf = mod_path.iter().collect();
                let mut cands = vec![
                    from_dir.join(&rel).with_extension("ia"),
                    from_dir.join(&rel).join("mod.ia"),
                ];
                if let Some(ref root) = project_root {
                    cands.push(root.join("src").join(&rel).with_extension("ia"));
                    cands.push(root.join("src").join(&rel).join("mod.ia"));
                }
                if let Some(first) = mod_path.first()
                    && let Some(dep_dir) = deps.get(first)
                {
                    if mod_path.len() == 1 {
                        cands.push(dep_dir.join("src").join("lib.ia"));
                    } else {
                        let tail: std::path::PathBuf = mod_path[1..].iter().collect();
                        cands.push(dep_dir.join("src").join(&tail).with_extension("ia"));
                    }
                }
                let mut searched = Vec::new();
                for c in cands {
                    if c.is_file() {
                        let s = std::fs::read_to_string(&c)
                            .map_err(|e| vec![format!("read `{}`: {e}", c.display())])?;
                        return Ok((c.display().to_string(), s));
                    }
                    searched.push(c.display().to_string());
                }
                Err(searched)
            });
            (loaded.program, loaded.diagnostics)
        } else {
            (local_parsed.program.clone(), local_parsed.diagnostics)
        };

        let checked = ia_typeck::check(&merged_program, &text, uri);
        diags.extend(checked.diagnostics.clone());

        let entry_fs = uri_to_fs_path(uri).map(|p| p.display().to_string());
        let lsp_diags: Vec<Value> = diags
            .iter()
            .filter(|d| {
                d.file == uri || entry_fs.as_ref().is_some_and(|ef| ef == &d.file)
            })
            .map(|d| diagnostic_to_lsp(d, &text))
            .collect();
        self.docs.insert(
            uri.to_string(),
            DocState {
                text,
                program: local_parsed.program,
                diagnostics: diags,
                checked,
            },
        );

        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": uri,
                "diagnostics": lsp_diags
            }
        })
    }

    /// Process a single LSP JSON-RPC message and return zero or more outgoing messages
    /// (response and/or notifications such as `publishDiagnostics`) plus whether to exit.
    pub fn handle_message(&mut self, msg: &Value) -> (Vec<Value>, bool) {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();

        match method {
            "initialize" => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "result": {
                        "capabilities": {
                            "textDocumentSync": {
                                "openClose": true,
                                "change": 1,
                                "save": { "includeText": true }
                            },
                            "hoverProvider": true,
                            "completionProvider": {
                                "triggerCharacters": [".", ":", "@"]
                            },
                            "codeActionProvider": {
                                "codeActionKinds": ["quickfix"]
                            },
                            "documentFormattingProvider": true,
                            "documentSymbolProvider": true,
                            "definitionProvider": true,
                            "referencesProvider": true,
                            "renameProvider": { "prepareProvider": true },
                            "inlayHintProvider": true,
                            "signatureHelpProvider": { "triggerCharacters": ["(", ","] },
                            "codeLensProvider": { "resolveProvider": false }
                        },
                        "serverInfo": {
                            "name": "ia-lsp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                });
                (vec![resp], false)
            }
            "initialized" => (vec![], false),
            "shutdown" => {
                self.shutdown_requested = true;
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": Value::Null
                    })],
                    false,
                )
            }
            "exit" => (vec![], true),
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    msg.pointer("/params/textDocument/uri").and_then(Value::as_str),
                    msg.pointer("/params/textDocument/text").and_then(Value::as_str),
                ) {
                    let notif = self.analyze_doc(uri, text.to_string());
                    return (vec![notif], false);
                }
                (vec![], false)
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(text)) = (
                    msg.pointer("/params/textDocument/uri").and_then(Value::as_str),
                    msg.pointer("/params/contentChanges/0/text").and_then(Value::as_str),
                ) {
                    let notif = self.analyze_doc(uri, text.to_string());
                    return (vec![notif], false);
                }
                (vec![], false)
            }
            "textDocument/didClose" => {
                if let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) {
                    self.docs.remove(uri);
                    return (
                        vec![json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": { "uri": uri, "diagnostics": [] }
                        })],
                        false,
                    );
                }
                (vec![], false)
            }
            "textDocument/didSave" => {
                if let (Some(uri), Some(text)) = (
                    msg.pointer("/params/textDocument/uri").and_then(Value::as_str),
                    msg.pointer("/params/text").and_then(Value::as_str),
                ) {
                    let notif = self.analyze_doc(uri, text.to_string());
                    return (vec![notif], false);
                }
                (vec![], false)
            }
            "textDocument/hover" => {
                let result = self.compute_hover(msg).unwrap_or(Value::Null);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": result
                    })],
                    false,
                )
            }
            "textDocument/completion" => {
                let items = self.compute_completions(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": items
                    })],
                    false,
                )
            }
            "textDocument/codeAction" => {
                let actions = self.compute_code_actions(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": actions
                    })],
                    false,
                )
            }
            "textDocument/formatting" => {
                let edits = self.compute_formatting(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": edits
                    })],
                    false,
                )
            }
            "textDocument/documentSymbol" => {
                let syms = self.compute_document_symbols(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": syms
                    })],
                    false,
                )
            }
            "textDocument/definition" => {
                let def = self.compute_definition(msg).unwrap_or(Value::Null);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": def
                    })],
                    false,
                )
            }
            "textDocument/references" => {
                let refs = self.compute_references(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": refs
                    })],
                    false,
                )
            }
            "textDocument/prepareRename" => {
                let prep = self.compute_prepare_rename(msg).unwrap_or(Value::Null);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": prep
                    })],
                    false,
                )
            }
            "textDocument/rename" => {
                let edit = self.compute_rename(msg).unwrap_or(Value::Null);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": edit
                    })],
                    false,
                )
            }
            "textDocument/inlayHint" => {
                let hints = self.compute_inlay_hints(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": hints
                    })],
                    false,
                )
            }
            "textDocument/signatureHelp" => {
                let sig = self.compute_signature_help(msg).unwrap_or(Value::Null);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": sig
                    })],
                    false,
                )
            }
            "textDocument/codeLens" => {
                let lenses = self.compute_code_lenses(msg);
                (
                    vec![json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": lenses
                    })],
                    false,
                )
            }
            _ => {
                if let Some(req_id) = id {
                    (
                        vec![json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": Value::Null
                        })],
                        false,
                    )
                } else {
                    (vec![], false)
                }
            }
        }
    }

    fn compute_hover(&self, msg: &Value) -> Option<Value> {
        let uri = msg.pointer("/params/textDocument/uri")?.as_str()?;
        let line = msg.pointer("/params/position/line")?.as_u64()? as usize;
        let ch = msg.pointer("/params/position/character")?.as_u64()? as usize;
        let doc = self.docs.get(uri)?;
        let word = word_at_position(&doc.text, line, ch)?;

        // 1. User declarations
        for item in &doc.program.items {
            match item {
                Item::Fn(f) if f.name == word => {
                    let ps: Vec<String> = f
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    let ret = f
                        .return_type
                        .as_ref()
                        .map(|r| format!(" -> {}", format_type_expr(r)))
                        .unwrap_or_default();
                    let mut md = format!(
                        "```ia\n{}{}fn {}({}){ret} {}\n```",
                        if f.is_pub { "pub " } else { "" },
                        if f.is_async { "async " } else { "" },
                        f.name,
                        ps.join(", "),
                        f.effects
                    );
                    for c in &f.contracts {
                        match c {
                            Contract::Requires { expr, .. } => {
                                md.push_str(&format!("\n- `requires({})`", format_expr_inline(expr)));
                            }
                            Contract::Ensures { binding, expr, .. } => {
                                if let Some(b) = binding {
                                    md.push_str(&format!(
                                        "\n- `ensures({b} => {})`",
                                        format_expr_inline(expr)
                                    ));
                                } else {
                                    md.push_str(&format!(
                                        "\n- `ensures({})`",
                                        format_expr_inline(expr)
                                    ));
                                }
                            }
                        }
                    }
                    return Some(json!({
                        "contents": { "kind": "markdown", "value": md }
                    }));
                }
                Item::Struct(s) if s.name == word => {
                    let fs: Vec<String> = s
                        .fields
                        .iter()
                        .map(|f| format!("    {}: {},", f.name, format_type_expr(&f.ty)))
                        .collect();
                    let md = format!("```ia\nstruct {} {{\n{}\n}}\n```", s.name, fs.join("\n"));
                    return Some(json!({
                        "contents": { "kind": "markdown", "value": md }
                    }));
                }
                Item::Enum(e) if e.name == word => {
                    let vs: Vec<String> = e
                        .variants
                        .iter()
                        .map(|v| {
                            if v.fields.is_empty() {
                                format!("    {},", v.name)
                            } else {
                                let ft: Vec<String> =
                                    v.fields.iter().map(format_type_expr).collect();
                                format!("    {}({}),", v.name, ft.join(", "))
                            }
                        })
                        .collect();
                    let md = format!("```ia\nenum {} {{\n{}\n}}\n```", e.name, vs.join("\n"));
                    return Some(json!({
                        "contents": { "kind": "markdown", "value": md }
                    }));
                }
                Item::Trait(tr) if tr.name == word => {
                    let md = format!("```ia\ntrait {} ({} method(s))\n```", tr.name, tr.methods.len());
                    return Some(json!({
                        "contents": { "kind": "markdown", "value": md }
                    }));
                }
                Item::ExternFn(ef) if ef.name == word => {
                    let ps: Vec<String> = ef
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                        .collect();
                    let ret = ef
                        .return_type
                        .as_ref()
                        .map(|r| format!(" -> {}", format_type_expr(r)))
                        .unwrap_or_default();
                    let md = format!(
                        "```ia\nextern \"{}\" fn {}({}){ret} {}\n```",
                        ef.abi,
                        ef.name,
                        ps.join(", "),
                        ef.effects
                    );
                    return Some(json!({
                        "contents": { "kind": "markdown", "value": md }
                    }));
                }
                _ => {}
            }
        }

        // 2. Builtin hover docs
        for (name, sig, desc) in BUILTIN_DOCS {
            if *name == word {
                let md = format!("```ia\n{sig}\n```\n{desc}");
                return Some(json!({
                    "contents": { "kind": "markdown", "value": md }
                }));
            }
        }
        None
    }

    fn compute_completions(&self, msg: &Value) -> Vec<Value> {
        let mut items = Vec::new();

        for kw in [
            "fn", "let", "mut", "pub", "struct", "enum", "trait", "impl", "extern", "type", "use",
            "if", "else", "match", "for", "in", "while", "return", "break", "continue", "requires",
            "ensures", "test", "assert", "ok", "err", "some", "none", "true", "false", "async",
            "await", "dyn",
        ] {
            items.push(json!({
                "label": kw,
                "kind": 14 // Keyword
            }));
        }

        for (attr_label, attr_detail) in [
            ("@hot_reload", "Mark MVU State struct for hot-reload state preservation"),
            ("@derive(Show, Json)", "Derive .to_str(), .to_json(), and T::from_json(raw)"),
            ("@repr(C)", "Use C-compatible struct layout and alignment for FFI"),
        ] {
            items.push(json!({
                "label": attr_label,
                "kind": 14, // Keyword / Attribute
                "detail": attr_detail
            }));
        }

        for (name, sig, desc) in BUILTIN_DOCS {
            items.push(json!({
                "label": name,
                "kind": 3, // Function
                "detail": sig,
                "documentation": desc
            }));
        }

        if let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str)
            && let Some(doc) = self.docs.get(uri)
        {
            for item in &doc.program.items {
                match item {
                    Item::Fn(f) => items.push(json!({
                        "label": f.name,
                        "kind": 3,
                        "detail": format!("fn {} {}", f.name, f.effects)
                    })),
                    Item::Struct(s) => items.push(json!({
                        "label": s.name,
                        "kind": 22, // Struct
                        "detail": format!("struct {}", s.name)
                    })),
                    Item::Enum(e) => {
                        items.push(json!({
                            "label": e.name,
                            "kind": 13, // Enum
                            "detail": format!("enum {}", e.name)
                        }));
                        for v in &e.variants {
                            items.push(json!({
                                "label": format!("{}::{}", e.name, v.name),
                                "kind": 20 // EnumMember
                            }));
                        }
                    }
                    Item::Trait(tr) => items.push(json!({
                        "label": tr.name,
                        "kind": 8, // Interface
                        "detail": format!("trait {}", tr.name)
                    })),
                    Item::ExternFn(ef) => items.push(json!({
                        "label": ef.name,
                        "kind": 3, // Function
                        "detail": format!("extern \"{}\" fn {}", ef.abi, ef.name)
                    })),
                    _ => {}
                }
            }
        }
        items
    }

    fn compute_code_actions(&self, msg: &Value) -> Vec<Value> {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return vec![];
        };
        let Some(doc) = self.docs.get(uri) else {
            return vec![];
        };
        let req_start_line = msg
            .pointer("/params/range/start/line")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let req_end_line = msg
            .pointer("/params/range/end/line")
            .and_then(Value::as_u64)
            .unwrap_or(usize::MAX as u64) as usize;

        let mut actions = Vec::new();
        for d in &doc.diagnostics {
            let d_start = d.span.line.saturating_sub(1);
            let d_end = d.span.end_line.saturating_sub(1).max(d_start);
            if d_end < req_start_line || d_start > req_end_line {
                continue;
            }
            for patch in &d.suggested_patches {
                let p_line = patch.line.saturating_sub(1);
                let line_len = line_utf16_len(&doc.text, p_line);
                actions.push(json!({
                    "title": format!("IA Quick Fix [{}]: {}", d.code, patch.description),
                    "kind": "quickfix",
                    "diagnostics": [diagnostic_to_lsp(d, &doc.text)],
                    "isPreferred": true,
                    "edit": {
                        "changes": {
                            uri: [{
                                "range": {
                                    "start": { "line": p_line, "character": 0 },
                                    "end": { "line": p_line, "character": line_len }
                                },
                                "newText": patch.with
                            }]
                        }
                    }
                }));
            }
        }
        actions
    }

    fn compute_formatting(&self, msg: &Value) -> Vec<Value> {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return vec![];
        };
        let Some(doc) = self.docs.get(uri) else {
            return vec![];
        };
        let has_syntax_err = doc.diagnostics.iter().any(|d| {
            matches!(
                d.category,
                DiagnosticCategory::Lexer | DiagnosticCategory::Syntax
            )
        });
        if has_syntax_err {
            return vec![];
        }
        let formatted = format_program(&doc.program);
        let (end_line, end_col) = doc_end_position(&doc.text);
        vec![json!({
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": end_line, "character": end_col }
            },
            "newText": formatted
        })]
    }

    fn compute_document_symbols(&self, msg: &Value) -> Vec<Value> {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return vec![];
        };
        let Some(doc) = self.docs.get(uri) else {
            return vec![];
        };
        let mut syms = Vec::new();
        for item in &doc.program.items {
            match item {
                Item::Fn(f) => syms.push(json!({
                    "name": f.name,
                    "detail": f.effects.to_string(),
                    "kind": 12, // Function
                    "range": span_to_lsp_range(f.span, &doc.text),
                    "selectionRange": span_to_lsp_range(f.sig_span, &doc.text),
                })),
                Item::Struct(s) => syms.push(json!({
                    "name": s.name,
                    "kind": 23, // Struct
                    "range": span_to_lsp_range(s.span, &doc.text),
                    "selectionRange": span_to_lsp_range(s.span, &doc.text),
                })),
                Item::Enum(e) => syms.push(json!({
                    "name": e.name,
                    "kind": 10, // Enum
                    "range": span_to_lsp_range(e.span, &doc.text),
                    "selectionRange": span_to_lsp_range(e.span, &doc.text),
                })),
                Item::TypeAlias(t) => syms.push(json!({
                    "name": t.name,
                    "kind": 26, // TypeParameter
                    "range": span_to_lsp_range(t.span, &doc.text),
                    "selectionRange": span_to_lsp_range(t.span, &doc.text),
                })),
                Item::Test(t) => syms.push(json!({
                    "name": format!("test \"{}\"", t.name),
                    "kind": 12,
                    "range": span_to_lsp_range(t.span, &doc.text),
                    "selectionRange": span_to_lsp_range(t.span, &doc.text),
                })),
                Item::Trait(tr) => syms.push(json!({
                    "name": tr.name,
                    "kind": 11, // Interface
                    "range": span_to_lsp_range(tr.span, &doc.text),
                    "selectionRange": span_to_lsp_range(tr.span, &doc.text),
                })),
                Item::Impl(imp) => syms.push(json!({
                    "name": match &imp.trait_name {
                        Some(t) => format!("impl {t} for {}", format_type_expr(&imp.target_type)),
                        None => format!("impl {}", format_type_expr(&imp.target_type)),
                    },
                    "kind": 5, // Class
                    "range": span_to_lsp_range(imp.span, &doc.text),
                    "selectionRange": span_to_lsp_range(imp.span, &doc.text),
                })),
                Item::ExternFn(ef) => syms.push(json!({
                    "name": ef.name,
                    "detail": format!("extern \"{}\" {}", ef.abi, ef.effects),
                    "kind": 12,
                    "range": span_to_lsp_range(ef.span, &doc.text),
                    "selectionRange": span_to_lsp_range(ef.span, &doc.text),
                })),
                Item::Use(_) => {}
            }
        }
        syms
    }

    fn compute_definition(&self, msg: &Value) -> Option<Value> {
        let uri = msg.pointer("/params/textDocument/uri")?.as_str()?;
        let line = msg.pointer("/params/position/line")?.as_u64()? as usize;
        let ch = msg.pointer("/params/position/character")?.as_u64()? as usize;
        let doc = self.docs.get(uri)?;
        let word = word_at_position(&doc.text, line, ch)?;

        for item in &doc.program.items {
            let span = match item {
                Item::Fn(f) if f.name == word => Some(f.sig_span),
                Item::Struct(s) if s.name == word => Some(s.span),
                Item::Enum(e) if e.name == word => Some(e.span),
                Item::TypeAlias(t) if t.name == word => Some(t.span),
                Item::Trait(tr) if tr.name == word => Some(tr.span),
                Item::ExternFn(ef) if ef.name == word => Some(ef.span),
                _ => None,
            };
            if let Some(sp) = span {
                return Some(json!({
                    "uri": uri,
                    "range": span_to_lsp_range(sp, &doc.text)
                }));
            }
        }
        let item = Item::Fn(Box::new(ia_ast::FnDecl {
            attrs: vec![],
            is_pub: false,
            is_async: false,
            name: "".into(),
            type_params: vec![],
            type_param_bounds: vec![],
            params: vec![],
            return_type: None,
            effects: ia_ast::EffectSet::pure(),
            effects_explicit: false,
            contracts: vec![],
            body: ia_ast::Block { stmts: vec![], tail_expr: None, span: Span::new(0, 0, 1, 1, 1, 1) },
            span: Span::new(0, 0, 1, 1, 1, 1),
            sig_span: Span::new(0, 0, 1, 1, 1, 1),
        }));
        let _ = item;
        None
    }

    fn ident_reference_ranges(&self, uri: &str, word: &str) -> Vec<Value> {
        let Some(doc) = self.docs.get(uri) else {
            return Vec::new();
        };
        let lexed = ia_lexer::lex(&doc.text, uri);
        lexed
            .tokens
            .iter()
            .filter_map(|tok| match &tok.kind {
                ia_lexer::TokenKind::Ident(name) if name == word => {
                    Some(span_to_lsp_range(tok.span, &doc.text))
                }
                _ => None,
            })
            .collect()
    }

    fn compute_references(&self, msg: &Value) -> Value {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return json!([]);
        };
        let Some(line) = msg.pointer("/params/position/line").and_then(Value::as_u64) else {
            return json!([]);
        };
        let Some(ch) = msg.pointer("/params/position/character").and_then(Value::as_u64) else {
            return json!([]);
        };
        let Some(doc) = self.docs.get(uri) else {
            return json!([]);
        };
        let Some(word) = word_at_position(&doc.text, line as usize, ch as usize) else {
            return json!([]);
        };
        let locs: Vec<Value> = self
            .ident_reference_ranges(uri, &word)
            .into_iter()
            .map(|range| json!({ "uri": uri, "range": range }))
            .collect();
        json!(locs)
    }

    fn compute_prepare_rename(&self, msg: &Value) -> Option<Value> {
        let uri = msg.pointer("/params/textDocument/uri")?.as_str()?;
        let line = msg.pointer("/params/position/line")?.as_u64()? as usize;
        let ch = msg.pointer("/params/position/character")?.as_u64()? as usize;
        let doc = self.docs.get(uri)?;
        let word = word_at_position(&doc.text, line, ch)?;
        let lexed = ia_lexer::lex(&doc.text, uri);
        for tok in &lexed.tokens {
            if let ia_lexer::TokenKind::Ident(name) = &tok.kind
                && name == &word
            {
                let r = span_to_lsp_range(tok.span, &doc.text);
                let sl = r["start"]["line"].as_u64()? as usize;
                let sc = r["start"]["character"].as_u64()? as usize;
                let ec = r["end"]["character"].as_u64()? as usize;
                if sl == line && ch >= sc && ch <= ec {
                    return Some(json!({ "range": r, "placeholder": word }));
                }
            }
        }
        None
    }

    fn compute_rename(&self, msg: &Value) -> Option<Value> {
        let uri = msg.pointer("/params/textDocument/uri")?.as_str()?;
        let line = msg.pointer("/params/position/line")?.as_u64()? as usize;
        let ch = msg.pointer("/params/position/character")?.as_u64()? as usize;
        let new_name = msg.pointer("/params/newName")?.as_str()?;
        let doc = self.docs.get(uri)?;
        let word = word_at_position(&doc.text, line, ch)?;
        let edits: Vec<Value> = self
            .ident_reference_ranges(uri, &word)
            .into_iter()
            .map(|range| json!({ "range": range, "newText": new_name }))
            .collect();
        Some(json!({ "changes": { uri: edits } }))
    }

    fn compute_inlay_hints(&self, msg: &Value) -> Value {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return json!([]);
        };
        let Some(doc) = self.docs.get(uri) else {
            return json!([]);
        };
        fn collect_block_hints(
            block: &ia_ast::Block,
            text: &str,
            expr_map: &std::collections::HashMap<(usize, usize), ia_typeck::Ty>,
            global_map: &std::collections::HashMap<(usize, usize), ia_typeck::Ty>,
            out: &mut Vec<Value>,
        ) {
            for stmt in &block.stmts {
                match &stmt.kind {
                    ia_ast::StmtKind::Let { name, ty: None, value, .. } => {
                        let span = stmt.span;
                        let key = (value.span.start, value.span.end);
                        if let Some(inferred) = expr_map.get(&key).or_else(|| global_map.get(&key))
                            && *inferred != ia_typeck::Ty::Unknown
                        {
                            let line0 = span.line.saturating_sub(1);
                            if let Some(raw_line) = text.split('\n').nth(line0) {
                                let line_str = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                                if let Some(pos) = line_str.find(name.as_str()) {
                                    let utf16_col = line_str[..pos + name.len()].encode_utf16().count();
                                    out.push(json!({
                                        "position": { "line": line0, "character": utf16_col },
                                        "label": format!(": {inferred}"),
                                        "kind": 1
                                    }));
                                }
                            }
                        }
                    }
                    ia_ast::StmtKind::While { body, .. }
                    | ia_ast::StmtKind::WhileLet { body, .. }
                    | ia_ast::StmtKind::For { body, .. } => {
                        collect_block_hints(body, text, expr_map, global_map, out);
                    }
                    ia_ast::StmtKind::Expr(e) => {
                        if let ia_ast::ExprKind::If { then_branch, else_branch, .. } = &e.kind {
                            collect_block_hints(then_branch, text, expr_map, global_map, out);
                            if let Some(eb) = else_branch
                                && let ia_ast::ExprKind::Block(b) = &eb.kind
                            {
                                collect_block_hints(b, text, expr_map, global_map, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut hints = Vec::new();
        for item in &doc.program.items {
            if let Item::Fn(f) = item {
                let expr_map = doc
                    .checked
                    .fn_expr_types
                    .get(&f.name)
                    .unwrap_or(&doc.checked.expr_types);
                collect_block_hints(&f.body, &doc.text, expr_map, &doc.checked.expr_types, &mut hints);
            }
        }
        json!(hints)
    }

    fn compute_signature_help(&self, msg: &Value) -> Option<Value> {
        let uri = msg.pointer("/params/textDocument/uri")?.as_str()?;
        let line = msg.pointer("/params/position/line")?.as_u64()? as usize;
        let ch = msg.pointer("/params/position/character")?.as_u64()? as usize;
        let doc = self.docs.get(uri)?;
        let raw_line = doc.text.split('\n').nth(line)?;
        let line_str = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let chars: Vec<char> = line_str.chars().collect();
        let mut cursor = chars.len();
        let mut utf16 = 0usize;
        for (i, &c) in chars.iter().enumerate() {
            if utf16 >= ch {
                cursor = i;
                break;
            }
            utf16 += c.len_utf16();
        }
        let mut depth = 0i32;
        let mut commas = 0u64;
        let mut open_idx = None;
        for i in (0..cursor).rev() {
            match chars[i] {
                ')' | ']' | '}' => depth += 1,
                '(' if depth == 0 => {
                    open_idx = Some(i);
                    break;
                }
                '(' | '[' | '{' => depth -= 1,
                ',' if depth == 0 => commas += 1,
                _ => {}
            }
        }
        let open = open_idx?;
        if open == 0 {
            return None;
        }
        let mut start = open;
        while start > 0 && (chars[start - 1].is_ascii_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }
        let fn_name: String = chars[start..open].iter().collect();
        if fn_name.is_empty() {
            return None;
        }
        for item in &doc.program.items {
            if let Item::Fn(f) = item
                && f.name == fn_name
            {
                let params: Vec<Value> = f
                    .params
                    .iter()
                    .map(|p| json!({ "label": format!("{}: {}", p.name, format_type_expr(&p.ty)) }))
                    .collect();
                let sig_params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let ret = f
                    .return_type
                    .as_ref()
                    .map(|r| format!(" -> {}", format_type_expr(r)))
                    .unwrap_or_default();
                let label = format!("fn {}({}){} {}", f.name, sig_params.join(", "), ret, f.effects);
                return Some(json!({
                    "signatures": [{ "label": label, "parameters": params }],
                    "activeSignature": 0,
                    "activeParameter": commas
                }));
            }
        }
        for &(bname, bsig, bdesc) in BUILTIN_DOCS {
            if bname == fn_name {
                return Some(json!({
                    "signatures": [{ "label": bsig, "documentation": bdesc }],
                    "activeSignature": 0,
                    "activeParameter": commas
                }));
            }
        }
        None
    }

    fn compute_code_lenses(&self, msg: &Value) -> Value {
        let Some(uri) = msg.pointer("/params/textDocument/uri").and_then(Value::as_str) else {
            return json!([]);
        };
        let Some(doc) = self.docs.get(uri) else {
            return json!([]);
        };
        let mut lenses = Vec::new();
        for item in &doc.program.items {
            match item {
                Item::Test(t) => {
                    lenses.push(json!({
                        "range": span_to_lsp_range(t.span, &doc.text),
                        "command": {
                            "title": format!("▶ Run test \"{}\"", t.name),
                            "command": "ia.runTest",
                            "arguments": [uri, t.name]
                        }
                    }));
                }
                Item::Fn(f) if !f.contracts.is_empty() => {
                    lenses.push(json!({
                        "range": span_to_lsp_range(f.sig_span, &doc.text),
                        "command": {
                            "title": format!("✓ Verify {} contract(s)", f.contracts.len()),
                            "command": "ia.verifyContracts",
                            "arguments": [uri, f.name]
                        }
                    }));
                }
                _ => {}
            }
        }
        json!(lenses)
    }
}

fn uri_to_fs_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let trimmed = if rest.starts_with('/') && rest.as_bytes().get(2) == Some(&b':') {
        &rest[1..]
    } else {
        rest
    };
    Some(std::path::PathBuf::from(trimmed.replace("%20", " ")))
}

fn char_col_to_utf16(text: &str, line_0: usize, col_1: usize) -> usize {
    let Some(line_str) = text.split('\n').nth(line_0) else {
        return col_1.saturating_sub(1);
    };
    let line_str = line_str.strip_suffix('\r').unwrap_or(line_str);
    line_str
        .chars()
        .take(col_1.saturating_sub(1))
        .map(char::len_utf16)
        .sum()
}

fn line_utf16_len(text: &str, line_0: usize) -> usize {
    text.split('\n')
        .nth(line_0)
        .map(|l| l.strip_suffix('\r').unwrap_or(l).encode_utf16().count())
        .unwrap_or(0)
}

fn doc_end_position(text: &str) -> (usize, usize) {
    let mut line = 0usize;
    let mut col_utf16 = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            line += 1;
            col_utf16 = 0;
        } else if ch != '\r' {
            col_utf16 += ch.len_utf16();
        }
    }
    (line, col_utf16)
}

fn span_to_lsp_range(span: Span, text: &str) -> Value {
    let start_line = span.line.saturating_sub(1);
    let start_col = char_col_to_utf16(text, start_line, span.col);
    let end_line = span.end_line.saturating_sub(1).max(start_line);
    let raw_end_col = char_col_to_utf16(text, end_line, span.end_col);
    let end_col = if end_line == start_line {
        raw_end_col.max(start_col + 1)
    } else {
        raw_end_col
    };
    json!({
        "start": { "line": start_line, "character": start_col },
        "end": { "line": end_line, "character": end_col }
    })
}

fn diagnostic_to_lsp(d: &Diagnostic, text: &str) -> Value {
    let sev = match d.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
    };
    json!({
        "range": span_to_lsp_range(d.span, text),
        "severity": sev,
        "code": d.code,
        "source": "ia",
        "message": d.message
    })
}

fn word_at_position(text: &str, line: usize, character_utf16: usize) -> Option<String> {
    let raw_line = text.split('\n').nth(line)?;
    let line_str = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    let chars: Vec<char> = line_str.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut utf16 = 0usize;
    let mut idx = chars.len();
    for (i, &c) in chars.iter().enumerate() {
        if utf16 >= character_utf16 {
            idx = i;
            break;
        }
        utf16 += c.len_utf16();
    }
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if idx == chars.len() || !is_ident(chars[idx]) {
        if idx > 0 && is_ident(chars[idx - 1]) {
            idx -= 1;
        } else {
            return None;
        }
    }
    let mut start = idx;
    while start > 0 && is_ident(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && is_ident(chars[end]) {
        end += 1;
    }
    Some(chars[start..end].iter().collect())
}

const BUILTIN_DOCS: &[(&str, &str, &str)] = &[
    ("print", "fn print(v: primitive) [io]", "Print value to stdout without trailing newline."),
    ("println", "fn println(v: primitive) [io]", "Print value to stdout followed by a newline."),
    ("abs", "fn abs(x: i64) -> i64 [pure]", "Absolute value of a signed 64-bit integer."),
    ("min", "fn min(a: i64, b: i64) -> i64 [pure]", "Minimum of two i64 values."),
    ("max", "fn max(a: i64, b: i64) -> i64 [pure]", "Maximum of two i64 values."),
    ("str_len", "fn str_len(s: str) -> i64 [pure]", "UTF-8 byte length of a string."),
    ("str_concat", "fn str_concat(a: str, b: str) -> str [pure]", "Concatenate two strings (also available via `a + b`)."),
    ("str_eq", "fn str_eq(a: str, b: str) -> bool [pure]", "Compare two strings for byte equality."),
    ("i64_to_str", "fn i64_to_str(n: i64) -> str [pure]", "Convert a signed 64-bit integer to decimal string."),
    ("u64_to_str", "fn u64_to_str(n: u64) -> str [pure]", "Convert an unsigned 64-bit integer to decimal string."),
    ("bool_to_str", "fn bool_to_str(b: bool) -> str [pure]", "Convert a boolean to `\"true\"` or `\"false\"`."),
    ("text", "fn text(s: str) -> Html [pure]", "Create HTML-escaped text node (XSS-safe)."),
    ("el", "fn el(tag: str, attrs: str, children: List<Html>) -> Html [pure]", "Construct a pure HTML element."),
    ("div", "fn div(attrs: str, children: List<Html>) -> Html [pure]", "Construct a `<div>` element."),
    ("span", "fn span(attrs: str, children: List<Html>) -> Html [pure]", "Construct a `<span>` element."),
    ("h1", "fn h1(content: str) -> Html [pure]", "Construct an escaped `<h1>` heading."),
    ("p", "fn p(content: str) -> Html [pure]", "Construct an escaped `<p>` paragraph."),
    ("btn", "fn btn(label: str, action: str) -> Html [pure]", "Construct a `<button data-ia-click=\"action\">label</button>` bound to MVU `update`."),
    ("on_click", "fn on_click(action: str) -> str [pure]", "Return a `data-ia-click=\"action\"` HTML attribute."),
    ("attr", "fn attr(name: str, value: str) -> str [pure]", "Return an escaped `name=\"value\"` HTML attribute."),
    ("html_to_str", "fn html_to_str(h: Html) -> str [pure]", "Render a pure `Html` value to its string representation."),
    ("list_new", "fn list_new() -> List<T> [pure]", "Create an empty growable `List<T>`."),
    ("list_push", "fn list_push(xs: List<T>, v: T) [pure]", "Append an element to `List<T>`."),
    ("list_pop", "fn list_pop(xs: List<T>) -> Option<T> [pure]", "Pop and return the last element of `List<T>`."),
    ("list_len", "fn list_len(xs: List<T>) -> i64 [pure]", "Return the number of elements in `List<T>`."),
    ("list_get", "fn list_get(xs: List<T>, idx: i64) -> Option<T> [pure]", "Bounds-checked optional lookup into `List<T>`."),
    ("list_set", "fn list_set(xs: List<T>, idx: i64, v: T) [pure]", "Bounds-checked index assignment in `List<T>`."),
    ("map_new", "fn map_new() -> Map<K, V> [pure]", "Create a deterministic insertion-ordered `Map<K, V>`."),
    ("map_set", "fn map_set(m: Map<K, V>, k: K, v: V) [pure]", "Insert or overwrite a key-value entry in `Map<K, V>`."),
    ("map_get", "fn map_get(m: Map<K, V>, k: K) -> Option<V> [pure]", "Lookup a key in `Map<K, V>`."),
    ("map_has", "fn map_has(m: Map<K, V>, k: K) -> bool [pure]", "Check whether a key exists in `Map<K, V>`."),
    ("map_len", "fn map_len(m: Map<K, V>) -> i64 [pure]", "Number of entries in `Map<K, V>`."),
    ("map_remove", "fn map_remove(m: Map<K, V>, k: K) -> Option<V> [pure]", "Remove a key from `Map<K, V>` and return its previous value."),
    ("rc_new", "fn rc_new(v: T) -> Rc<T> [pure]", "Allocate a deterministically reference-counted `Rc<T>` cell."),
    ("rc_clone", "fn rc_clone(r: Rc<T>) -> Rc<T> [pure]", "Increment refcount and return a handle to the same cell."),
    ("rc_get", "fn rc_get(r: Rc<T>) -> T [pure]", "Read inner value of live `Rc<T>` (traps if dropped)."),
    ("rc_count", "fn rc_count(r: Rc<T>) -> i64 [pure]", "Return current deterministic refcount."),
    ("rc_drop", "fn rc_drop(r: Rc<T>) -> i64 [pure]", "Decrement refcount and return remaining count."),
    ("arena_new", "fn arena_new(cap_bytes: i64) -> Arena [pure]", "Allocate a zero-GC bump allocator arena."),
    ("arena_alloc", "fn arena_alloc(a: Arena, size: i64) -> Buffer [pure]", "O(1) bump-allocate an 8-byte aligned `Buffer` from an `Arena`."),
    ("arena_used", "fn arena_used(a: Arena) -> i64 [pure]", "Bytes currently allocated in the `Arena`."),
    ("arena_cap", "fn arena_cap(a: Arena) -> i64 [pure]", "Total capacity in bytes of the `Arena`."),
    ("arena_reset", "fn arena_reset(a: Arena) [pure]", "O(1) bulk reset of all arena allocations."),
    ("buf_new", "fn buf_new(len: i64) -> Buffer [pure]", "Allocate a zeroed bounds-checked byte `Buffer`."),
    ("buf_len", "fn buf_len(b: Buffer) -> i64 [pure]", "Length in bytes of `Buffer`."),
    ("buf_get_u8", "fn buf_get_u8(b: Buffer, idx: i64) -> u64 [pure]", "Bounds-checked byte read."),
    ("buf_set_u8", "fn buf_set_u8(b: Buffer, idx: i64, v: u64) [pure]", "Bounds-checked byte write."),
    ("buf_get_i64", "fn buf_get_i64(b: Buffer, off: i64) -> i64 [pure]", "Bounds-checked 64-bit integer read."),
    ("buf_set_i64", "fn buf_set_i64(b: Buffer, off: i64, v: i64) [pure]", "Bounds-checked 64-bit integer write."),
    ("buf_ptr", "fn buf_ptr(b: Buffer) -> u64 [unsafe]", "Extract raw base address of a `Buffer` (requires `[unsafe]`)."),
    ("ptr_offset", "fn ptr_offset(addr: u64, off: i64) -> u64 [unsafe]", "Raw pointer byte offset arithmetic (requires `[unsafe]`)."),
    ("ptr_read_u8", "fn ptr_read_u8(addr: u64) -> u64 [unsafe]", "Unchecked raw byte read (requires `[unsafe]`)."),
    ("math_abs", "fn math_abs(x: f64) -> f64 [pure]", "Floating-point absolute value."),
    ("math_sqrt", "fn math_sqrt(x: f64) -> f64 [pure]", "Square root of a float."),
    ("math_floor", "fn math_floor(x: f64) -> f64 [pure]", "Floor of a float."),
    ("math_ceil", "fn math_ceil(x: f64) -> f64 [pure]", "Ceiling of a float."),
    ("math_round", "fn math_round(x: f64) -> f64 [pure]", "Round half away from zero."),
    ("math_sin", "fn math_sin(x: f64) -> f64 [pure]", "Sine in radians."),
    ("math_cos", "fn math_cos(x: f64) -> f64 [pure]", "Cosine in radians."),
    ("math_tan", "fn math_tan(x: f64) -> f64 [pure]", "Tangent in radians."),
    ("math_pow", "fn math_pow(base: f64, exp: f64) -> f64 [pure]", "Raise `base` to `exp`."),
    ("math_log", "fn math_log(x: f64) -> f64 [pure]", "Natural logarithm ln(x)."),
    ("math_exp", "fn math_exp(x: f64) -> f64 [pure]", "Exponential e^x."),
    ("base64_encode", "fn base64_encode(s: str) -> str [pure]", "Encode UTF-8 string/bytes as RFC 4648 Base64."),
    ("base64_decode", "fn base64_decode(s: str) -> Result<str, str> [pure]", "Decode RFC 4648 Base64."),
    ("hex_encode", "fn hex_encode(s: str) -> str [pure]", "Encode bytes to lowercase hexadecimal."),
    ("hex_decode", "fn hex_decode(s: str) -> Result<str, str> [pure]", "Decode hexadecimal string."),
    ("gzip_compress", "fn gzip_compress(s: str) -> Result<Buffer, str> [pure]", "Compress string with gzip."),
    ("gzip_decompress", "fn gzip_decompress(b: Buffer) -> Result<str, str> [pure]", "Decompress gzip Buffer to UTF-8 string."),
    ("set_new", "fn set_new() -> Set<T> [pure]", "Create an empty insertion-ordered `Set<T>`."),
    ("set_insert", "fn set_insert(s: Set<T>, v: T) -> bool [pure]", "Insert element into `Set<T>`; returns `true` if newly added."),
    ("set_remove", "fn set_remove(s: Set<T>, v: T) -> bool [pure]", "Remove element from `Set<T>`."),
    ("set_contains", "fn set_contains(s: Set<T>, v: T) -> bool [pure]", "Check membership in `Set<T>`."),
    ("set_len", "fn set_len(s: Set<T>) -> i64 [pure]", "Number of unique elements in `Set<T>`."),
    ("set_to_list", "fn set_to_list(s: Set<T>) -> List<T> [pure]", "Convert `Set<T>` to `List<T>`."),
    ("set_union", "fn set_union(a: Set<T>, b: Set<T>) -> Set<T> [pure]", "Return union of two `Set<T>` values."),
    ("set_intersect", "fn set_intersect(a: Set<T>, b: Set<T>) -> Set<T> [pure]", "Return intersection of two `Set<T>` values."),
    ("stdin_read_line", "fn stdin_read_line() -> Result<str, str> [io]", "Read a line from standard input."),
    ("cmd_run", "fn cmd_run(prog: str, args: List<str>) -> Result<(i64, str, str), str> [io]", "Run an external process and capture `(exit_code, stdout, stderr)`."),
    ("fs_mkdir", "fn fs_mkdir(path: str) -> Result<unit, str> [fs]", "Create directory and parent directories."),
    ("fs_walk_dir", "fn fs_walk_dir(path: str) -> Result<List<str>, str> [fs]", "Recursively walk directory returning sorted paths."),
    ("fs_is_dir", "fn fs_is_dir(path: str) -> bool [fs]", "Check whether `path` is an existing directory."),
    ("http_try_accept", "fn http_try_accept(srv: i64) -> Option<i64> [net]", "Non-blocking accept on an HTTP listener."),
    ("ptr_write_u8", "fn ptr_write_u8(addr: u64, v: u64) [unsafe]", "Unchecked raw byte write (requires `[unsafe]`)."),
    ("ptr_read_i64", "fn ptr_read_i64(addr: u64) -> i64 [unsafe]", "Unchecked raw 64-bit read (requires `[unsafe]`)."),
    ("ptr_write_i64", "fn ptr_write_i64(addr: u64, v: i64) [unsafe]", "Unchecked raw 64-bit write (requires `[unsafe]`)."),
    ("mem_copy", "fn mem_copy(dst: u64, src: u64, len: u64) [unsafe]", "Overlap-safe raw byte copy (requires `[unsafe]`)."),
    ("mem_free", "fn mem_free(addr: u64) [unsafe]", "Manually release a heap allocation (requires `[unsafe]`)."),
    ("heap_live_allocs", "fn heap_live_allocs() -> i64 [pure]", "Current number of live heap allocations (for leak verification)."),
    ("heap_live_bytes", "fn heap_live_bytes() -> i64 [pure]", "Current total live heap bytes allocated."),
    ("buf_free", "fn buf_free(b: Buffer) [pure]", "Deterministically free a `Buffer` and its header."),
    ("arena_free", "fn arena_free(a: Arena) [pure]", "Deterministically free an `Arena` slab and its header."),
    ("f64_to_str", "fn f64_to_str(v: f64) -> str [pure]", "Convert a 64-bit float to canonical decimal string."),
    ("str_slice", "fn str_slice(s: str, start: i64, end: i64) -> str [pure]", "Return clamped byte slice `s[start..end]`."),
    ("str_contains", "fn str_contains(s: str, pat: str) -> bool [pure]", "Check whether `s` contains substring `pat`."),
    ("str_starts_with", "fn str_starts_with(s: str, prefix: str) -> bool [pure]", "Check whether `s` starts with `prefix`."),
    ("str_ends_with", "fn str_ends_with(s: str, suffix: str) -> bool [pure]", "Check whether `s` ends with `suffix`."),
    ("str_trim", "fn str_trim(s: str) -> str [pure]", "Strip leading and trailing ASCII whitespace."),
    ("str_split", "fn str_split(s: str, sep: str) -> List<str> [pure]", "Split string `s` by separator `sep`."),
    ("str_replace", "fn str_replace(s: str, from: str, to: str) -> str [pure]", "Replace all occurrences of `from` with `to`."),
    ("str_index_of", "fn str_index_of(s: str, pat: str) -> Option<i64> [pure]", "Return byte offset of first occurrence of `pat` in `s`."),
    ("str_parse_i64", "fn str_parse_i64(s: str) -> Result<i64, str> [pure]", "Parse signed 64-bit decimal integer from string."),
    ("list_map", "fn list_map(xs: List<T>, f: fn(T) -> U) -> List<U> [pure]", "Transform each element of `xs` using function/closure `f`."),
    ("list_filter", "fn list_filter(xs: List<T>, f: fn(T) -> bool) -> List<T> [pure]", "Filter elements of `xs` matching predicate `f`."),
    ("list_fold", "fn list_fold(xs: List<T>, init: A, f: fn(A, T) -> A) -> A [pure]", "Left-fold elements of `xs` starting from `init`."),
    ("fs_read", "fn fs_read(path: str) -> Result<str, str> [fs]", "Read UTF-8 text file (requires `[fs]`)."),
    ("fs_write", "fn fs_write(path: str, content: str) -> Result<(), str> [fs]", "Write file contents (requires `[fs]`)."),
    ("fs_exists", "fn fs_exists(path: str) -> bool [fs]", "Check whether path exists on filesystem (requires `[fs]`)."),
    ("fs_remove", "fn fs_remove(path: str) -> Result<(), str> [fs]", "Delete a file (requires `[fs]`)."),
    ("net_http_get", "fn net_http_get(url: str) -> Result<str, str> [net]", "Perform an HTTP/1.1 GET request (requires `[net]`)."),
    ("env_get", "fn env_get(name: str) -> Option<str> [io]", "Read an environment variable (requires `[io]`)."),
    ("args_len", "fn args_len() -> i64 [io]", "Return CLI argument count (requires `[io]`)."),
    ("args_get", "fn args_get(idx: i64) -> Option<str> [io]", "Return CLI argument at index (requires `[io]`)."),
    ("clock_ms", "fn clock_ms() -> i64 [io]", "Unix epoch timestamp in milliseconds (requires `[io]`)."),
    ("i64_to_f64", "fn i64_to_f64(x: i64) -> f64 [pure]", "Convert 64-bit signed integer to IEEE 754 `f64`."),
    ("f64_to_i64", "fn f64_to_i64(x: f64) -> i64 [pure]", "Truncate `f64` to signed 64-bit integer (saturating)."),
    ("str_to_upper", "fn str_to_upper(s: str) -> str [pure]", "Uppercase ASCII characters in `s`."),
    ("str_to_lower", "fn str_to_lower(s: str) -> str [pure]", "Lowercase ASCII characters in `s`."),
    ("str_repeat", "fn str_repeat(s: str, count: i64) -> str [pure]", "Repeat string `s` `count` times."),
    ("str_char_at", "fn str_char_at(s: str, idx: i64) -> Option<i64> [pure]", "Byte value at offset `idx`, or `none` when out of bounds."),
    ("str_parse_f64", "fn str_parse_f64(s: str) -> Result<f64, str> [pure]", "Parse floating-point decimal string into `f64`."),
    ("hash_fnv64", "fn hash_fnv64(s: str) -> u64 [pure]", "Compute deterministic 64-bit FNV-1a hash."),
    ("hash_sha256", "fn hash_sha256(s: str) -> str [pure]", "Compute lowercase 64-char FIPS 180-4 SHA-256 hex digest."),
    ("rand_next", "fn rand_next(seed: u64) -> u64 [pure]", "Deterministic SplitMix64 PRNG step."),
    ("json_escape", "fn json_escape(s: str) -> str [pure]", "Escape string safely for JSON embedding."),
    ("json_get_str", "fn json_get_str(raw: str, key: str) -> Result<str, str> [pure]", "Extract string field from JSON object."),
    ("json_get_i64", "fn json_get_i64(raw: str, key: str) -> Result<i64, str> [pure]", "Extract `i64` field from JSON object."),
    ("json_get_f64", "fn json_get_f64(raw: str, key: str) -> Result<f64, str> [pure]", "Extract `f64` field from JSON object."),
    ("json_get_bool", "fn json_get_bool(raw: str, key: str) -> Result<bool, str> [pure]", "Extract `bool` field from JSON object."),
    ("json_get_raw", "fn json_get_raw(raw: str, key: str) -> Result<str, str> [pure]", "Extract raw JSON value token for `key`."),
    ("json_array_items", "fn json_array_items(raw: str) -> List<str> [pure]", "Split top-level elements of a JSON array into raw JSON strings."),
    ("json_is_valid", "fn json_is_valid(raw: str) -> bool [pure]", "Check structural validity of a JSON document."),
    ("list_find", "fn list_find(xs: List<T>, f: fn(T) -> bool) -> Option<T> [pure]", "Return first element matching predicate `f`."),
    ("list_any", "fn list_any(xs: List<T>, f: fn(T) -> bool) -> bool [pure]", "Return true if any element satisfies predicate `f`."),
    ("list_all", "fn list_all(xs: List<T>, f: fn(T) -> bool) -> bool [pure]", "Return true if all elements satisfy predicate `f`."),
    ("chan_new", "fn chan_new() -> Channel<T> [pure]", "Create a bounded/unbounded typed FIFO channel."),
    ("chan_send", "fn chan_send(ch: Channel<T>, v: T) [pure]", "Send value `v` into channel `ch`."),
    ("chan_recv", "fn chan_recv(ch: Channel<T>) -> Option<T> [pure]", "Receive next item or `none` if closed and empty."),
    ("chan_len", "fn chan_len(ch: Channel<T>) -> i64 [pure]", "Number of queued items currently in `ch`."),
    ("chan_close", "fn chan_close(ch: Channel<T>) [pure]", "Mark channel closed (no more sends expected)."),
    ("chan_is_closed", "fn chan_is_closed(ch: Channel<T>) -> bool [pure]", "Check whether `ch` has been closed."),
    ("spawn", "fn spawn(f: fn() -> T) -> Task<T> [pure]", "Spawn a concurrent task (OS thread on Native JIT, deferred cooperative task on WASM)."),
    ("join", "fn join(t: Task<T>) -> T [pure]", "Await task `t` completion and return its result."),
    ("task_is_done", "fn task_is_done(t: Task<T>) -> bool [pure]", "Check whether task `t` has finished."),
    ("btn_attrs", "fn btn_attrs(attrs: str, label: str, action: str) -> Html [pure]", "Build an MVU `<button>` element with custom HTML attributes."),
    ("input", "fn input(attrs: str, value: str, action: str) -> Html [pure]", "Build an MVU `<input>` element emitting `action:<value>` on change."),
    ("on_input", "fn on_input(action: str) -> str [pure]", "Build a `data-ia-input` attribute fragment."),
    ("on_submit", "fn on_submit(action: str) -> str [pure]", "Build a `data-ia-submit` attribute fragment (dispatched on Enter / submit)."),
    ("attrs_join", "fn attrs_join(attrs: List<str>) -> str [pure]", "Join HTML attribute fragments with single spaces."),
    ("fs_list_dir", "fn fs_list_dir(path: str) -> Result<List<str>, str> [fs]", "List sorted directory entry names (requires `[fs]`)."),
    ("net_http_post", "fn net_http_post(url: str, body: str, content_type: str) -> Result<str, str> [net]", "Perform an HTTP/1.1 POST request (requires `[net]`)."),
    ("http_listen", "fn http_listen(addr: str) -> Result<i64, str> [net]", "Bind an HTTP/1.1 TCP server handle on `addr` (e.g. `127.0.0.1:0`)."),
    ("http_local_port", "fn http_local_port(srv: i64) -> i64 [net]", "Return bound TCP port of listener handle `srv`."),
    ("http_accept", "fn http_accept(srv: i64) -> Result<i64, str> [net]", "Accept next incoming HTTP request handle from `srv`."),
    ("http_req_method", "fn http_req_method(req: i64) -> str [net]", "HTTP request method (e.g. `GET`, `POST`)."),
    ("http_req_path", "fn http_req_path(req: i64) -> str [net]", "HTTP request path (e.g. `/health`)."),
    ("http_req_body", "fn http_req_body(req: i64) -> str [net]", "HTTP request body string."),
    ("http_respond", "fn http_respond(req: i64, status: i64, content_type: str, body: str) -> Result<(), str> [net]", "Send HTTP/1.1 response and close request socket."),
    ("http_close", "fn http_close(srv: i64) [net]", "Close HTTP server listener handle."),
    ("storage_set", "fn storage_set(key: str, val: str) [io]", "Persist key-value string pair in host/browser storage."),
    ("storage_get", "fn storage_get(key: str) -> Option<str> [io]", "Read key from host/browser storage."),
    ("storage_remove", "fn storage_remove(key: str) [io]", "Delete key from host/browser storage."),
    // v0.4 Unicode, Regex, Dates, URL, Async, SQLite, HTTPS/TLS & WebSockets
    ("str_chars_len", "fn str_chars_len(s: str) -> i64 [pure]", "Count UTF-8 Unicode scalar values in `s`."),
    ("str_char_nth", "fn str_char_nth(s: str, idx: i64) -> Option<str> [pure]", "Return `idx`-th Unicode scalar value as a 1-char string."),
    ("str_chars", "fn str_chars(s: str) -> List<str> [pure]", "Split string into Unicode scalar values."),
    ("str_graphemes_len", "fn str_graphemes_len(s: str) -> i64 [pure]", "Count extended grapheme clusters in `s`."),
    ("str_graphemes", "fn str_graphemes(s: str) -> List<str> [pure]", "Split string into extended grapheme clusters."),
    ("str_slice_chars", "fn str_slice_chars(s: str, start: i64, end: i64) -> str [pure]", "Unicode-safe slice by codepoint indices `[start..end)`."),
    ("regex_is_match", "fn regex_is_match(pattern: str, text: str) -> bool [pure]", "Test whether `pattern` matches anywhere in `text`."),
    ("regex_find", "fn regex_find(pattern: str, text: str) -> Option<str> [pure]", "Return first regex match substring."),
    ("regex_find_all", "fn regex_find_all(pattern: str, text: str) -> List<str> [pure]", "Return all non-overlapping regex match substrings."),
    ("regex_replace", "fn regex_replace(pattern: str, text: str, rep: str) -> str [pure]", "Replace all regex matches of `pattern` in `text` with `rep`."),
    ("date_format_iso", "fn date_format_iso(epoch_ms: i64, tz_offset_min: i64) -> str [pure]", "Format Unix epoch ms as ISO-8601 datetime string."),
    ("date_parse_iso", "fn date_parse_iso(iso: str) -> Result<i64, str> [pure]", "Parse ISO-8601 date/datetime into Unix epoch ms."),
    ("date_from_ymd_hms", "fn date_from_ymd_hms(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64, tz_min: i64) -> i64 [pure]", "Build Unix epoch ms from Gregorian calendar components."),
    ("date_parts", "fn date_parts(epoch_ms: i64, tz_offset_min: i64) -> (i64, i64, i64, i64, i64, i64) [pure]", "Decompose epoch ms into `(year, month, day, hour, min, sec)`."),
    ("date_weekday", "fn date_weekday(epoch_ms: i64, tz_offset_min: i64) -> i64 [pure]", "Day of week (`0` = Monday .. `6` = Sunday)."),
    ("date_add_days", "fn date_add_days(epoch_ms: i64, days: i64) -> i64 [pure]", "Add `days` days (signed) to epoch ms."),
    ("url_encode", "fn url_encode(s: str) -> str [pure]", "RFC 3986 percent-encode a URL component."),
    ("url_decode", "fn url_decode(s: str) -> str [pure]", "Percent-decode a URL component."),
    ("url_query_get", "fn url_query_get(url: str, key: str) -> Option<str> [pure]", "Extract and decode query parameter `key` from URL."),
    ("yield_now", "fn yield_now() -> Future<()> [pure]", "Yield execution once inside an `async fn`."),
    ("block_on", "fn block_on(fut: Future<T>) -> T [pure]", "Drive a `Future<T>` to completion from synchronous code."),
    ("async_join", "fn async_join(a: Future<A>, b: Future<B>) -> (A, B) [pure]", "Poll two futures concurrently until both complete."),
    ("chan_try_recv", "fn chan_try_recv(ch: Channel<T>) -> Option<T> [pure]", "Non-blocking receive from `Channel<T>`."),
    ("size_of", "fn size_of::<T>() -> i64 [pure]", "Compile-time byte size of type `T` (respects `@repr(C)`/`@repr(packed)`)."),
    ("align_of", "fn align_of::<T>() -> i64 [pure]", "Compile-time byte alignment of type `T`."),
    ("time_now_ms", "fn time_now_ms() -> i64 [io]", "Current Unix epoch timestamp in milliseconds."),
    ("time_local_offset_min", "fn time_local_offset_min() -> i64 [io]", "Local OS/browser timezone offset from UTC in minutes."),
    ("sleep_ms", "fn sleep_ms(ms: i64) [io]", "Sleep current thread for `ms` milliseconds."),
    ("db_open", "fn db_open(path: str) -> Result<i64, str> [fs]", "Open a SQLite database file or `\":memory:\"` (requires `[fs]`)."),
    ("db_exec", "fn db_exec(db: i64, sql: str) -> Result<i64, str> [fs]", "Execute SQLite DDL/DML statement(s) and return rows changed."),
    ("db_exec_params", "fn db_exec_params(db: i64, sql: str, params: List<str>) -> Result<i64, str> [fs]", "Execute parameterized SQLite statement with `?` bindings."),
    ("db_query", "fn db_query(db: i64, sql: str) -> Result<str, str> [fs]", "Execute SQLite `SELECT` returning JSON array of row objects."),
    ("db_query_params", "fn db_query_params(db: i64, sql: str, params: List<str>) -> Result<str, str> [fs]", "Execute parameterized SQLite `SELECT` returning JSON array of rows."),
    ("db_close", "fn db_close(db: i64) [fs]", "Close SQLite database connection handle."),
    ("net_http_put", "fn net_http_put(url: str, body: str, content_type: str) -> Result<str, str> [net]", "Perform an HTTP/HTTPS PUT request."),
    ("net_http_patch", "fn net_http_patch(url: str, body: str, content_type: str) -> Result<str, str> [net]", "Perform an HTTP/HTTPS PATCH request."),
    ("net_http_delete", "fn net_http_delete(url: str) -> Result<str, str> [net]", "Perform an HTTP/HTTPS DELETE request."),
    ("net_http_request", "fn net_http_request(method: str, url: str, headers: str, body: str) -> Result<str, str> [net]", "Perform a full HTTP/HTTPS request with custom newline-separated headers."),
    ("http_req_header", "fn http_req_header(req: i64, name: str) -> Option<str> [net]", "Case-insensitive lookup of an HTTP request header."),
    ("http_req_query", "fn http_req_query(req: i64) -> str [net]", "Raw query string of an HTTP request."),
    ("http_req_query_param", "fn http_req_query_param(req: i64, key: str) -> Option<str> [net]", "Decoded query parameter value from an HTTP request."),
    ("http_respond_headers", "fn http_respond_headers(req: i64, status: i64, headers: str, body: str) -> Result<(), str> [net]", "Send HTTP/1.1 response with custom newline-separated headers."),
    ("ws_connect", "fn ws_connect(url: str) -> Result<i64, str> [net]", "Connect to a `ws://` or `wss://` WebSocket server (RFC 6455)."),
    ("ws_send", "fn ws_send(ws: i64, msg: str) -> Result<(), str> [net]", "Send a UTF-8 WebSocket text frame."),
    ("ws_recv", "fn ws_recv(ws: i64) -> Result<str, str> [net]", "Receive the next WebSocket text message."),
    ("ws_close", "fn ws_close(ws: i64) [net]", "Close a WebSocket connection handle."),
    ("http_upgrade_ws", "fn http_upgrade_ws(req: i64) -> Result<i64, str> [net]", "Upgrade an accepted HTTP request to a server WebSocket connection."),
];

pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            if saw_header {
                break;
            }
            continue;
        }
        saw_header = true;
        if let Some((k, v)) = line.split_once(':')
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
    let val: Value = serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

pub fn write_lsp_message<W: Write>(writer: &mut W, msg: &Value) -> io::Result<()> {
    let text = serde_json::to_string(msg).unwrap();
    write!(writer, "Content-Length: {}\r\n\r\n{text}", text.len())?;
    writer.flush()
}

/// Run the stdio LSP server loop until `exit` or EOF.
pub fn run_lsp_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut server = LspServer::new();

    while let Some(msg) = read_lsp_message(&mut reader).map_err(|e| e.to_string())? {
        let (outgoing, should_exit) = server.handle_message(&msg);
        for out in outgoing {
            write_lsp_message(&mut writer, &out).map_err(|e| e.to_string())?;
        }
        if should_exit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_publishes_diagnostics_quickfix_hover_symbols_definition_and_format() {
        let mut srv = LspServer::new();
        let uri = "file:///demo.ia";

        // 1. initialize
        let (out, exit) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}
        }));
        assert!(!exit);
        assert_eq!(out[0]["result"]["capabilities"]["hoverProvider"], true);

        // 2. didOpen with an effect violation (`println` in `[pure]`)
        let src = "fn calc(x: i64) -> i64 [pure] {\n    println(x)\n    x + 1\n}\n";
        let (diags_out, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri, "languageId": "ia", "version": 1, "text": src }
            }
        }));
        assert_eq!(diags_out[0]["method"], "textDocument/publishDiagnostics");
        assert_eq!(diags_out[0]["params"]["diagnostics"][0]["code"], "E0302");

        // 3. codeAction returns the suggested [io] quick fix patch!
        let (ca_out, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 3, "character": 0 } }
            }
        }));
        let actions = ca_out[0]["result"].as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert!(actions[0]["title"].as_str().unwrap().contains("E0302"));
        assert!(actions[0]["edit"]["changes"][uri][0]["newText"]
            .as_str()
            .unwrap()
            .contains("[io]"));

        // 4. hover on `calc` and on builtin `println`
        let (hv1, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 4 } }
        }));
        assert!(hv1[0]["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("fn calc(x: i64) -> i64 [pure]"));

        let (hv2, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 4, "method": "textDocument/hover",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 1, "character": 6 } }
        }));
        assert!(hv2[0]["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("[io]"));

        // 5. documentSymbol + definition + completion + formatting
        let (syms, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/documentSymbol",
            "params": { "textDocument": { "uri": uri } }
        }));
        assert_eq!(syms[0]["result"][0]["name"], "calc");

        let (def, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 6, "method": "textDocument/definition",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 4 } }
        }));
        assert_eq!(def[0]["result"]["uri"], uri);

        let (comp, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 7, "method": "textDocument/completion",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 1, "character": 4 } }
        }));
        assert!(comp[0]["result"].as_array().unwrap().len() > 40);

        let (fmt, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 8, "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": uri } }
        }));
        assert!(!fmt[0]["result"].as_array().unwrap().is_empty());

        // 6. Content-Length framing round-trip test (including leading blank lines)
        let mut wire = b"\r\n\r\n".to_vec();
        let req = json!({"jsonrpc": "2.0", "id": 9, "method": "shutdown"});
        write_lsp_message(&mut wire, &req).unwrap();
        let mut cursor = BufReader::new(wire.as_slice());
        let decoded = read_lsp_message(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn lsp_handles_unicode_utf16_offsets_and_exact_formatting_eof_range() {
        let mut srv = LspServer::new();
        let uri = "file:///unicode.ia";
        // No trailing newline; contains em-dash (3 UTF-8 bytes, 1 UTF-16 unit) and rocket emoji (4 UTF-8 bytes, 2 UTF-16 units)
        let src = "fn greet(x: str) -> str [pure] {\n    let s = \"🚀 — \" + x\n    println(s)\n    s\n}";
        let (diags, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri, "languageId": "ia", "version": 1, "text": src }
            }
        }));
        assert_eq!(diags[0]["params"]["diagnostics"][0]["code"], "E0302");

        // Formatting range end MUST be exact (line 4, character 1), NOT past EOF (line 5)
        let (fmt, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 10, "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": uri } }
        }));
        let end = &fmt[0]["result"][0]["range"]["end"];
        assert_eq!(end["line"], 4);
        assert_eq!(end["character"], 1);

        // Hover at end of identifier `greet` (right before `(`) and after emoji on line 1
        let (hv_end, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 11, "method": "textDocument/hover",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 8 } }
        }));
        assert!(hv_end[0]["result"]["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("fn greet"));

        // CodeAction UTF-16 line length on line containing non-ASCII characters (`—`)
        let src_non_ascii_patch = "fn f() [pure] { // —\n    println(1)\n}";
        let _ = srv.handle_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [{ "text": src_non_ascii_patch }]
            }
        }));
        let (ca, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 12, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 10 } }
            }
        }));
        let edit_end_col = ca[0]["result"][0]["edit"]["changes"][uri][0]["range"]["end"]["character"]
            .as_u64()
            .unwrap();
        // "fn f() [pure] { // —" is 20 UTF-16 units (22 UTF-8 bytes)
        assert_eq!(edit_end_col, 20);
    }

    #[test]
    fn lsp_pro_references_rename_inlay_signature_and_codelens() {
        let mut srv = LspServer::new();
        let uri = "file:///pro.ia";
        let src = "fn add_one(x: i64, y: i64 = 1) -> i64 [pure]\n    requires(x >= 0)\n{\n    x + y\n}\n\npub fn main() [io] {\n    let total = add_one(41)\n    println(total)\n}\n\ntest \"demo\" {\n    assert add_one(1) == 2\n}\n";
        let _ = srv.handle_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "ia", "version": 1, "text": src } }
        }));

        // References for `add_one`
        let (refs, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 20, "method": "textDocument/references",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 4 } }
        }));
        assert_eq!(refs[0]["result"].as_array().unwrap().len(), 3);

        // PrepareRename + Rename `total` -> `sum_val`
        let (prep, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 21, "method": "textDocument/prepareRename",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 7, "character": 9 } }
        }));
        assert_eq!(prep[0]["result"]["placeholder"], "total");
        let (ren, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 22, "method": "textDocument/rename",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 7, "character": 9 }, "newName": "sum_val" }
        }));
        assert_eq!(ren[0]["result"]["changes"][uri].as_array().unwrap().len(), 2);

        // InlayHint for `let total` -> `: i64`
        let (hints, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 23, "method": "textDocument/inlayHint",
            "params": { "textDocument": { "uri": uri } }
        }));
        assert_eq!(hints[0]["result"][0]["label"], ": i64");

        // CodeLens for contracted fn + test block
        let (lenses, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 24, "method": "textDocument/codeLens",
            "params": { "textDocument": { "uri": uri } }
        }));
        assert_eq!(lenses[0]["result"].as_array().unwrap().len(), 2);

        // SignatureHelp inside `add_one(41, `
        let src_sig = "fn add_one(x: i64, y: i64 = 1) -> i64 [pure] { x + y }\npub fn main() [io] {\n    let z = add_one(41, )\n}\n";
        let _ = srv.handle_message(&json!({
            "jsonrpc": "2.0", "method": "textDocument/didChange",
            "params": { "textDocument": { "uri": uri, "version": 2 }, "contentChanges": [{ "text": src_sig }] }
        }));
        let (sig, _) = srv.handle_message(&json!({
            "jsonrpc": "2.0", "id": 25, "method": "textDocument/signatureHelp",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 2, "character": 24 } }
        }));
        assert_eq!(sig[0]["result"]["activeParameter"], 1);
    }
}
