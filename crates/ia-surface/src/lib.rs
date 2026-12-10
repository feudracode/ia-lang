//! Compact public API / surface extractor (`ia surface`).
//!
//! Strips function implementations while preserving types, structs, enums,
//! function signatures, explicit effects, and contracts—cutting LLM context
//! token usage by 5x–10x on multi-file repositories.

use ia_ast::{fmt_ast::format_type_expr, Attr, Contract, Item, Program};

fn format_attr_prefix(attrs: &[Attr]) -> String {
    let mut s = String::new();
    for a in attrs {
        s.push('@');
        s.push_str(&a.name);
        if !a.args.is_empty() {
            s.push('(');
            s.push_str(&a.args.join(", "));
            s.push(')');
        }
        s.push(' ');
    }
    s
}

#[derive(Default)]
pub struct SurfaceOptions {
    pub include_private: bool,
}

/// Fns written without an effect annotation get their effects inferred by the type checker:
/// show those (what an agent must know before calling them), not the `[pure]` placeholder.
fn with_inferred_effects(program: &Program, module_name: &str) -> Program {
    let checked = ia_typeck::check(program, "", module_name);
    let mut program = program.clone();
    for item in &mut program.items {
        match item {
            Item::Fn(f) if !f.effects_explicit => {
                if let Some(sig) = checked.functions.get(&f.name) {
                    f.effects = sig.effects.clone();
                }
            }
            Item::Impl(imp) => {
                let target = format_type_expr(&imp.target_type);
                for m in imp.methods.iter_mut().filter(|m| !m.effects_explicit) {
                    if let Some(sig) = checked.functions.get(&format!("{target}__{}", m.name)) {
                        m.effects = sig.effects.clone();
                    }
                }
            }
            _ => {}
        }
    }
    program
}

pub fn extract_surface(module_name: &str, program: &Program, opts: &SurfaceOptions) -> String {
    let program = &with_inferred_effects(program, module_name);
    let mut out = format!("mod {module_name}:\n");
    for item in &program.items {
        match item {
            Item::Struct(s) if opts.include_private || s.is_pub => {
                let attrs = format_attr_prefix(&s.attrs);
                let vis = if s.is_pub { "pub " } else { "" };
                let tp = if s.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", s.type_params.join(", "))
                };
                let fields: Vec<String> = s
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, format_type_expr(&f.ty)))
                    .collect();
                out.push_str(&format!(
                    "  {attrs}{vis}struct {}{tp} {{ {} }}\n",
                    s.name,
                    fields.join(", ")
                ));
            }
            Item::Enum(e) if opts.include_private || e.is_pub => {
                let attrs = format_attr_prefix(&e.attrs);
                let vis = if e.is_pub { "pub " } else { "" };
                let tp = if e.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", e.type_params.join(", "))
                };
                let variants: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| {
                        if v.fields.is_empty() {
                            v.name.clone()
                        } else {
                            let fs: Vec<String> = v.fields.iter().map(format_type_expr).collect();
                            format!("{}({})", v.name, fs.join(", "))
                        }
                    })
                    .collect();
                out.push_str(&format!(
                    "  {attrs}{vis}enum {}{tp} {{ {} }}\n",
                    e.name,
                    variants.join(" | ")
                ));
            }
            Item::TypeAlias(t) if opts.include_private || t.is_pub => {
                let vis = if t.is_pub { "pub " } else { "" };
                out.push_str(&format!(
                    "  {vis}type {} = {}\n",
                    t.name,
                    format_type_expr(&t.target)
                ));
            }
            Item::Trait(tr) if opts.include_private || tr.is_pub => {
                let attrs = format_attr_prefix(&tr.attrs);
                let vis = if tr.is_pub { "pub " } else { "" };
                let tp = if tr.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", tr.type_params.join(", "))
                };
                out.push_str(&format!("  {attrs}{vis}trait {}{tp} {{\n", tr.name));
                for at in &tr.assoc_types {
                    out.push_str(&format!("    type {at}\n"));
                }
                for m in &tr.methods {
                    let async_kw = if m.is_async { "async " } else { "" };
                    let params: Vec<String> = m
                        .params
                        .iter()
                        .map(|p| {
                            if p.name == "self" {
                                "self".into()
                            } else {
                                format!("{}: {}", p.name, format_type_expr(&p.ty))
                            }
                        })
                        .collect();
                    let ret = m
                        .return_type
                        .as_ref()
                        .map(|r| format!(" -> {}", format_type_expr(r)))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "    {async_kw}fn {}({}){ret} {}\n",
                        m.name,
                        params.join(", "),
                        m.effects
                    ));
                }
                out.push_str("  }\n");
            }
            Item::Impl(imp) if opts.include_private || imp.methods.iter().any(|m| m.is_pub) => {
                let tp = if imp.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", imp.type_params.join(", "))
                };
                let head = match &imp.trait_name {
                    Some(t) => format!("impl{tp} {t} for {}", format_type_expr(&imp.target_type)),
                    None => format!("impl{tp} {}", format_type_expr(&imp.target_type)),
                };
                out.push_str(&format!("  {head} {{\n"));
                for m in &imp.methods {
                    if !opts.include_private && !m.is_pub && imp.trait_name.is_none() {
                        continue;
                    }
                    let vis = if m.is_pub { "pub " } else { "" };
                    let params: Vec<String> = m
                        .params
                        .iter()
                        .map(|p| {
                            if p.name == "self" {
                                "self".into()
                            } else {
                                format!("{}: {}", p.name, format_type_expr(&p.ty))
                            }
                        })
                        .collect();
                    let ret = m
                        .return_type
                        .as_ref()
                        .map(|r| format!(" -> {}", format_type_expr(r)))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "    {vis}fn {}({}){ret} {}\n",
                        m.name,
                        params.join(", "),
                        m.effects
                    ));
                }
                out.push_str("  }\n");
            }
            Item::ExternFn(ef) if opts.include_private || ef.is_pub => {
                let attrs = format_attr_prefix(&ef.attrs);
                let vis = if ef.is_pub { "pub " } else { "" };
                let params: Vec<String> = ef
                    .params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let ret = ef
                    .return_type
                    .as_ref()
                    .map(|r| format!(" -> {}", format_type_expr(r)))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  {attrs}{vis}extern \"{}\" fn {}({}){ret} {}\n",
                    ef.abi,
                    ef.name,
                    params.join(", "),
                    ef.effects
                ));
            }
            Item::Fn(f) if opts.include_private || f.is_pub => {
                let attrs = format_attr_prefix(&f.attrs);
                let vis = if f.is_pub { "pub " } else { "" };
                let async_kw = if f.is_async { "async " } else { "" };
                let tp = if f.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", f.type_params.join(", "))
                };
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, format_type_expr(&p.ty)))
                    .collect();
                let ret = f
                    .return_type
                    .as_ref()
                    .map(|r| format!(" -> {}", format_type_expr(r)))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  {attrs}{vis}{async_kw}fn {}{tp}({}){ret} {}\n",
                    f.name,
                    params.join(", "),
                    f.effects
                ));
                for c in &f.contracts {
                    match c {
                        Contract::Requires { expr, .. } => {
                            let body_expr = ia_ast::fmt_ast::format_expr_inline(expr);
                            out.push_str(&format!("    requires({body_expr})\n"));
                        }
                        Contract::Ensures { binding, expr, .. } => {
                            let body_expr = ia_ast::fmt_ast::format_expr_inline(expr);
                            if let Some(b) = binding {
                                out.push_str(&format!("    ensures({b} => {body_expr})\n"));
                            } else {
                                out.push_str(&format!("    ensures({body_expr})\n"));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}
