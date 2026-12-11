//! WebAssembly Component Model WIT (`*.wit`) interface emitter (`ia wit`).
//!
//! Translates IA public structs, enums, type aliases, and functions from AST
//! (`ia_ast::Program`) into standard Component Model WIT definitions.

use ia_ast::{Item, Program, TypeExpr, TypeExprKind};

/// Convert an IA identifier (`snake_case` or `PascalCase`) into WIT `kebab-case`.
pub fn to_kebab_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev_lower_or_digit = false;
    for ch in name.chars() {
        if ch == '_' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
            prev_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_lower_or_digit && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else {
            out.push(ch);
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

fn wit_type(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeExprKind::Named(name) => match name.as_str() {
            "i8" => "s8".into(),
            "i16" => "s16".into(),
            "i32" => "s32".into(),
            "i64" | "int" => "s64".into(),
            "u8" => "u8".into(),
            "u16" => "u16".into(),
            "u32" => "u32".into(),
            "u64" => "u64".into(),
            "f32" => "f32".into(),
            "f64" | "float" => "f64".into(),
            "bool" => "bool".into(),
            "str" | "Html" => "string".into(),
            "unit" => "_".into(),
            "Buffer" => "list<u8>".into(),
            other => to_kebab_case(other),
        },
        TypeExprKind::Generic { name, args } => match (name.as_str(), args.as_slice()) {
            ("Option", [inner]) => format!("option<{}>", wit_type(inner)),
            ("Result", [ok, err]) => {
                let ok_w = wit_type(ok);
                let err_w = wit_type(err);
                match (ok_w.as_str(), err_w.as_str()) {
                    ("_", "_") => "result".into(),
                    ("_", _) => format!("result<_, {err_w}>"),
                    (_, "_") => format!("result<{ok_w}>"),
                    _ => format!("result<{ok_w}, {err_w}>"),
                }
            }
            ("List", [inner]) | ("Set", [inner]) | ("Rc", [inner]) => {
                format!("list<{}>", wit_type(inner))
            }
            ("Map", [k, v]) => format!("list<tuple<{}, {}>>", wit_type(k), wit_type(v)),
            _ => to_kebab_case(name),
        },
        TypeExprKind::Tuple(items) => {
            if items.is_empty() {
                "_".into()
            } else {
                let parts: Vec<String> = items.iter().map(wit_type).collect();
                format!("tuple<{}>", parts.join(", "))
            }
        }
        TypeExprKind::Array { elem, .. } | TypeExprKind::Slice(elem) => {
            format!("list<{}>", wit_type(elem))
        }
        TypeExprKind::Unit => "_".into(),
        TypeExprKind::DynTrait(tr) => to_kebab_case(tr),
        TypeExprKind::AssocType { base, name } => to_kebab_case(&format!("{base}_{name}")),
        TypeExprKind::Fn { .. } => "u64".into(),
    }
}

/// Emit a WebAssembly Component Model WIT file (`package ia:<pkg>@0.5.0;`)
/// from an IA `Program`.
pub fn emit_wit(program: &Program, pkg_name: &str) -> String {
    let pkg = to_kebab_case(pkg_name);
    let mut out = format!("package ia:{pkg}@0.5.0;\n\ninterface api {{\n");

    for item in &program.items {
        match item {
            Item::TypeAlias(ta) if ta.is_pub => {
                out.push_str(&format!(
                    "  type {} = {};\n",
                    to_kebab_case(&ta.name),
                    wit_type(&ta.target)
                ));
            }
            Item::Struct(s) if s.is_pub && s.type_params.is_empty() => {
                out.push_str(&format!("  record {} {{\n", to_kebab_case(&s.name)));
                for f in &s.fields {
                    out.push_str(&format!("    {}: {},\n", to_kebab_case(&f.name), wit_type(&f.ty)));
                }
                out.push_str("  }\n");
            }
            Item::Enum(e) if e.is_pub && e.type_params.is_empty() => {
                out.push_str(&format!("  variant {} {{\n", to_kebab_case(&e.name)));
                for v in &e.variants {
                    if v.fields.is_empty() {
                        out.push_str(&format!("    {},\n", to_kebab_case(&v.name)));
                    } else if v.fields.len() == 1 {
                        out.push_str(&format!(
                            "    {}({}),\n",
                            to_kebab_case(&v.name),
                            wit_type(&v.fields[0])
                        ));
                    } else {
                        let fs: Vec<String> = v.fields.iter().map(wit_type).collect();
                        out.push_str(&format!(
                            "    {}(tuple<{}>),\n",
                            to_kebab_case(&v.name),
                            fs.join(", ")
                        ));
                    }
                }
                out.push_str("  }\n");
            }
            Item::Fn(f) if f.is_pub && f.name != "main" && f.type_params.is_empty() => {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .filter(|p| p.name != "self")
                    .map(|p| format!("{}: {}", to_kebab_case(&p.name), wit_type(&p.ty)))
                    .collect();
                let ret = f
                    .return_type
                    .as_ref()
                    .map(wit_type)
                    .filter(|w| w != "_")
                    .map(|w| format!(" -> {w}"))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  {}: func({}){};\n",
                    to_kebab_case(&f.name),
                    params.join(", "),
                    ret
                ));
            }
            _ => {}
        }
    }

    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ia_diagnostics::Span;

    #[test]
    fn emits_component_model_wit_from_ast() {
        let sp = Span::new(0, 1, 1, 1, 1, 2);
        let prog = Program {
            items: vec![
                Item::Struct(ia_ast::StructDecl {
                    attrs: vec![],
                    is_pub: true,
                    name: "TransferReq".into(),
                    type_params: vec![],
                    type_param_bounds: vec![],
                    fields: vec![
                        ia_ast::FieldDecl {
                            name: "from_id".into(),
                            ty: TypeExpr { kind: TypeExprKind::Named("u64".into()), span: sp },
                            span: sp,
                        },
                        ia_ast::FieldDecl {
                            name: "amount".into(),
                            ty: TypeExpr { kind: TypeExprKind::Named("i64".into()), span: sp },
                            span: sp,
                        },
                    ],
                    span: sp,
                }),
                Item::Enum(ia_ast::EnumDecl {
                    attrs: vec![],
                    is_pub: true,
                    name: "Shape".into(),
                    type_params: vec![],
                    type_param_bounds: vec![],
                    variants: vec![
                        ia_ast::VariantDecl { name: "Point".into(), fields: vec![], span: sp },
                        ia_ast::VariantDecl {
                            name: "Circle".into(),
                            fields: vec![TypeExpr { kind: TypeExprKind::Named("f64".into()), span: sp }],
                            span: sp,
                        },
                    ],
                    span: sp,
                }),
                Item::Fn(Box::new(ia_ast::FnDecl {
                    attrs: vec![],
                    is_pub: true,
                    is_async: false,
                    name: "apply_transfer".into(),
                    type_params: vec![],
                    type_param_bounds: vec![],
                    params: vec![
                        ia_ast::Param {
                            name: "req".into(),
                            ty: TypeExpr { kind: TypeExprKind::Named("TransferReq".into()), span: sp },
                            default: None,
                            span: sp,
                        },
                    ],
                    return_type: Some(TypeExpr {
                        kind: TypeExprKind::Generic {
                            name: "Result".into(),
                            args: vec![
                                TypeExpr { kind: TypeExprKind::Named("u64".into()), span: sp },
                                TypeExpr { kind: TypeExprKind::Named("str".into()), span: sp },
                            ],
                        },
                        span: sp,
                    }),
                    effects: ia_ast::EffectSet::pure(),
                    effects_explicit: true,
                    contracts: vec![],
                    body: ia_ast::Block { stmts: vec![], tail_expr: None, span: sp },
                    span: sp,
                    sig_span: sp,
                })),
            ],
        };
        let wit = emit_wit(&prog, "banking_demo");
        assert!(wit.contains("package ia:banking-demo@0.5.0;"), "{wit}");
        assert!(wit.contains("record transfer-req"), "{wit}");
        assert!(wit.contains("from-id: u64,"), "{wit}");
        assert!(wit.contains("variant shape"), "{wit}");
        assert!(wit.contains("circle(f64),"), "{wit}");
        assert!(wit.contains("apply-transfer: func(req: transfer-req) -> result<u64, string>;"), "{wit}");
    }
}
