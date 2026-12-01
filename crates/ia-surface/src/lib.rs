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

pub struct SurfaceOptions {
    pub include_private: bool,
}

impl Default for SurfaceOptions {
    fn default() -> Self {
        Self {
            include_private: false,
        }
    }
}

pub fn extract_surface(module_name: &str, program: &Program, opts: &SurfaceOptions) -> String {
    let mut out = format!("mod {module_name}:\n");
    for item in &program.items {
        match item {
            Item::Struct(s) if opts.include_private || s.is_pub => {
                let attrs = format_attr_prefix(&s.attrs);
                let vis = if s.is_pub { "pub " } else { "" };
                let fields: Vec<String> = s
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, format_type_expr(&f.ty)))
                    .collect();
                out.push_str(&format!(
                    "  {attrs}{vis}struct {} {{ {} }}\n",
                    s.name,
                    fields.join(", ")
                ));
            }
            Item::Enum(e) if opts.include_private || e.is_pub => {
                let attrs = format_attr_prefix(&e.attrs);
                let vis = if e.is_pub { "pub " } else { "" };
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
                    "  {attrs}{vis}enum {} {{ {} }}\n",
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
            Item::Fn(f) if opts.include_private || f.is_pub => {
                let attrs = format_attr_prefix(&f.attrs);
                let vis = if f.is_pub { "pub " } else { "" };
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
                    "  {attrs}{vis}fn {}({}){ret} {}\n",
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
