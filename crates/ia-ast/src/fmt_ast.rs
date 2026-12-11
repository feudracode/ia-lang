//! Canonical source formatter for IA AST (`ia fmt`).

use crate::*;

pub fn format_program(program: &Program) -> String {
    let mut out = String::new();
    for (idx, item) in program.items.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        format_item(item, &mut out);
        out.push('\n');
    }
    out
}

pub fn format_type_expr(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeExprKind::Named(n) => n.clone(),
        TypeExprKind::Generic { name, args } => {
            let arg_s: Vec<String> = args.iter().map(format_type_expr).collect();
            format!("{name}<{}>", arg_s.join(", "))
        }
        TypeExprKind::Fn {
            params,
            ret,
            effects,
        } => {
            let ps: Vec<String> = params.iter().map(format_type_expr).collect();
            format!("fn({}) -> {} {effects}", ps.join(", "), format_type_expr(ret))
        }
        TypeExprKind::Tuple(elems) => {
            let es: Vec<String> = elems.iter().map(format_type_expr).collect();
            format!("({})", es.join(", "))
        }
        TypeExprKind::DynTrait(tr) => format!("dyn {tr}"),
        TypeExprKind::AssocType { base, name } => format!("{base}::{name}"),
        TypeExprKind::Array { elem, len } => format!("[{}; {len}]", format_type_expr(elem)),
        TypeExprKind::Slice(elem) => format!("[{}]", format_type_expr(elem)),
        TypeExprKind::Unit => "unit".to_string(),
    }
}

/// Format an expression collapsed onto a single readable line (used by `ia surface`).
pub fn format_expr_inline(expr: &Expr) -> String {
    let mut raw = String::new();
    format_expr(expr, 0, &mut raw);
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_attrs(attrs: &[Attr], out: &mut String) {
    for attr in attrs {
        out.push('@');
        out.push_str(&attr.name);
        if !attr.args.is_empty() {
            out.push('(');
            out.push_str(&attr.args.join(", "));
            out.push(')');
        }
        out.push('\n');
    }
}

fn format_item(item: &Item, out: &mut String) {
    match item {
        Item::Use(u) => {
            out.push_str("use ");
            out.push_str(&u.path.join("::"));
            if !u.items.is_empty() {
                out.push_str("::{");
                out.push_str(&u.items.join(", "));
                out.push('}');
            }
        }
        Item::TypeAlias(t) => {
            if t.is_pub {
                out.push_str("pub ");
            }
            out.push_str("type ");
            out.push_str(&t.name);
            format_type_params(&t.type_params, out);
            out.push_str(" = ");
            out.push_str(&format_type_expr(&t.target));
        }
        Item::Struct(s) => {
            format_attrs(&s.attrs, out);
            if s.is_pub {
                out.push_str("pub ");
            }
            out.push_str("struct ");
            out.push_str(&s.name);
            format_type_params_with_bounds(&s.type_params, &s.type_param_bounds, out);
            out.push_str(" {\n");
            for f in &s.fields {
                out.push_str(&format!("    {}: {},\n", f.name, format_type_expr(&f.ty)));
            }
            out.push('}');
        }
        Item::Enum(e) => {
            format_attrs(&e.attrs, out);
            if e.is_pub {
                out.push_str("pub ");
            }
            out.push_str("enum ");
            out.push_str(&e.name);
            format_type_params_with_bounds(&e.type_params, &e.type_param_bounds, out);
            out.push_str(" {\n");
            for v in &e.variants {
                if v.fields.is_empty() {
                    out.push_str(&format!("    {},\n", v.name));
                } else {
                    let fs: Vec<String> = v.fields.iter().map(format_type_expr).collect();
                    out.push_str(&format!("    {}({}),\n", v.name, fs.join(", ")));
                }
            }
            out.push('}');
        }
        Item::Trait(tr) => {
            format_attrs(&tr.attrs, out);
            if tr.is_pub {
                out.push_str("pub ");
            }
            out.push_str("trait ");
            out.push_str(&tr.name);
            format_type_params(&tr.type_params, out);
            out.push_str(" {\n");
            for at in &tr.assoc_types {
                out.push_str(&format!("    type {at}\n"));
            }
            for m in &tr.methods {
                out.push_str("    ");
                if m.is_async {
                    out.push_str("async ");
                }
                out.push_str("fn ");
                out.push_str(&m.name);
                out.push('(');
                format_fn_params(&m.params, out);
                out.push(')');
                if let Some(rt) = &m.return_type {
                    out.push_str(" -> ");
                    out.push_str(&format_type_expr(rt));
                }
                out.push(' ');
                out.push_str(&m.effects.to_string());
                if let Some(body) = &m.default_body {
                    out.push(' ');
                    format_block(body, 1, out);
                }
                out.push('\n');
            }
            out.push('}');
        }
        Item::Impl(imp) => {
            out.push_str("impl");
            format_type_params_with_bounds(&imp.type_params, &imp.type_param_bounds, out);
            out.push(' ');
            if let Some(tr) = &imp.trait_name {
                out.push_str(tr);
                out.push_str(" for ");
            }
            out.push_str(&format_type_expr(&imp.target_type));
            out.push_str(" {\n");
            for (aname, aty) in &imp.assoc_types {
                out.push_str(&format!("    type {aname} = {}\n", format_type_expr(aty)));
            }
            for (i, m) in imp.methods.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                format_fn_with_indent(m, 1, out);
                out.push('\n');
            }
            out.push('}');
        }
        Item::ExternFn(ef) => {
            format_attrs(&ef.attrs, out);
            if ef.is_pub {
                out.push_str("pub ");
            }
            out.push_str(&format!("extern \"{}\" fn {}(", escape_str(&ef.abi), ef.name));
            format_fn_params(&ef.params, out);
            out.push(')');
            if let Some(rt) = &ef.return_type {
                out.push_str(" -> ");
                out.push_str(&format_type_expr(rt));
            }
            out.push(' ');
            out.push_str(&ef.effects.to_string());
        }
        Item::Fn(f) => format_fn_with_indent(f, 0, out),
        Item::Test(t) => {
            out.push_str(&format!("test \"{}\" ", escape_str(&t.name)));
            format_block(&t.body, 0, out);
        }
    }
}

fn format_fn_params(params: &[Param], out: &mut String) {
    let ps: Vec<String> = params
        .iter()
        .map(|p| {
            if p.name == "self" {
                "self".to_string()
            } else if let Some(ref def) = p.default {
                format!("{}: {} = {}", p.name, format_type_expr(&p.ty), format_expr_inline(def))
            } else {
                format!("{}: {}", p.name, format_type_expr(&p.ty))
            }
        })
        .collect();
    out.push_str(&ps.join(", "));
}

fn format_fn_with_indent(f: &FnDecl, indent: usize, out: &mut String) {
    let pad = "    ".repeat(indent);
    for attr in &f.attrs {
        out.push_str(&pad);
        out.push('@');
        out.push_str(&attr.name);
        if !attr.args.is_empty() {
            out.push('(');
            out.push_str(&attr.args.join(", "));
            out.push(')');
        }
        out.push('\n');
    }
    out.push_str(&pad);
    if f.is_pub {
        out.push_str("pub ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    out.push_str("fn ");
    out.push_str(&f.name);
    format_type_params_with_bounds(&f.type_params, &f.type_param_bounds, out);
    out.push('(');
    format_fn_params(&f.params, out);
    out.push(')');
    if let Some(rt) = &f.return_type {
        out.push_str(" -> ");
        out.push_str(&format_type_expr(rt));
    }
    out.push(' ');
    out.push_str(&f.effects.to_string());
    if f.contracts.is_empty() {
        out.push(' ');
    } else {
        out.push('\n');
        let cpad = "    ".repeat(indent + 1);
        for c in &f.contracts {
            match c {
                Contract::Requires { expr, .. } => {
                    out.push_str(&cpad);
                    out.push_str("requires(");
                    format_expr(expr, indent + 1, out);
                    out.push_str(")\n");
                }
                Contract::Ensures { binding, expr, .. } => {
                    out.push_str(&cpad);
                    out.push_str("ensures(");
                    if let Some(b) = binding {
                        out.push_str(b);
                        out.push_str(" => ");
                    }
                    format_expr(expr, indent + 1, out);
                    out.push_str(")\n");
                }
            }
        }
        out.push_str(&pad);
    }
    format_block(&f.body, indent, out);
}

fn format_type_params_with_bounds(
    params: &[String],
    bounds: &[(String, Vec<String>)],
    out: &mut String,
) {
    if !params.is_empty() {
        out.push('<');
        let items: Vec<String> = params
            .iter()
            .map(|p| {
                let b = bounds
                    .iter()
                    .find(|(n, _)| n == p)
                    .map(|(_, bs)| bs.as_slice())
                    .unwrap_or(&[]);
                if b.is_empty() {
                    p.clone()
                } else {
                    format!("{p}: {}", b.join(" + "))
                }
            })
            .collect();
        out.push_str(&items.join(", "));
        out.push('>');
    }
}

fn format_type_params(params: &[String], out: &mut String) {
    if !params.is_empty() {
        out.push('<');
        out.push_str(&params.join(", "));
        out.push('>');
    }
}

fn format_block(block: &Block, indent: usize, out: &mut String) {
    let inner = "    ".repeat(indent + 1);
    let outer = "    ".repeat(indent);
    out.push_str("{\n");
    for stmt in &block.stmts {
        out.push_str(&inner);
        format_stmt(stmt, indent + 1, out);
        out.push('\n');
    }
    if let Some(tail) = &block.tail_expr {
        out.push_str(&inner);
        format_expr(tail, indent + 1, out);
        out.push('\n');
    }
    out.push_str(&outer);
    out.push('}');
}

fn format_stmt(stmt: &Stmt, indent: usize, out: &mut String) {
    match &stmt.kind {
        StmtKind::Let {
            is_mut,
            name,
            ty,
            value,
        } => {
            out.push_str("let ");
            if *is_mut {
                out.push_str("mut ");
            }
            out.push_str(name);
            if let Some(t) = ty {
                out.push_str(": ");
                out.push_str(&format_type_expr(t));
            }
            out.push_str(" = ");
            format_expr(value, indent, out);
        }
        StmtKind::LetTuple {
            bindings,
            ty,
            value,
        } => {
            out.push_str("let (");
            for (i, (is_mut, name)) in bindings.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                if *is_mut {
                    out.push_str("mut ");
                }
                out.push_str(name);
            }
            out.push(')');
            if let Some(t) = ty {
                out.push_str(": ");
                out.push_str(&format_type_expr(t));
            }
            out.push_str(" = ");
            format_expr(value, indent, out);
        }
        StmtKind::Assign { target, value } => {
            format_expr(target, indent, out);
            out.push_str(" = ");
            format_expr(value, indent, out);
        }
        StmtKind::Return(expr) => {
            out.push_str("return");
            if let Some(e) = expr {
                out.push(' ');
                format_expr(e, indent, out);
            }
        }
        StmtKind::For { var, iter, body } => {
            out.push_str("for ");
            out.push_str(var);
            out.push_str(" in ");
            format_expr(iter, indent, out);
            out.push(' ');
            format_block(body, indent, out);
        }
        StmtKind::While { cond, body } => {
            out.push_str("while ");
            format_expr(cond, indent, out);
            out.push(' ');
            format_block(body, indent, out);
        }
        StmtKind::WhileLet {
            pattern,
            value,
            body,
        } => {
            out.push_str("while let ");
            format_pattern(pattern, out);
            out.push_str(" = ");
            format_expr(value, indent, out);
            out.push(' ');
            format_block(body, indent, out);
        }
        StmtKind::Break => out.push_str("break"),
        StmtKind::Continue => out.push_str("continue"),
        StmtKind::Assert { cond, message } => {
            out.push_str("assert ");
            format_expr(cond, indent, out);
            if let Some(msg) = message {
                out.push_str(&format!(", \"{}\"", escape_str(msg)));
            }
        }
        StmtKind::Expr(e) => format_expr(e, indent, out),
    }
}

fn format_expr(expr: &Expr, indent: usize, out: &mut String) {
    match &expr.kind {
        ExprKind::IntLit(v) => out.push_str(&v.to_string()),
        ExprKind::FloatLit(v) => {
            let s = v.to_string();
            if s.contains('.') {
                out.push_str(&s);
            } else {
                out.push_str(&format!("{s}.0"));
            }
        }
        ExprKind::BoolLit(v) => out.push_str(if *v { "true" } else { "false" }),
        ExprKind::StrLit(s) => out.push_str(&format!("\"{}\"", escape_str(s))),
        ExprKind::FormatStr(parts) => {
            out.push_str("f\"");
            for part in parts {
                match part {
                    FormatPart::Literal(lit) => {
                        let escaped = escape_str(lit).replace('{', "{{").replace('}', "}}");
                        out.push_str(&escaped);
                    }
                    FormatPart::Expr(e) => {
                        out.push('{');
                        format_expr(e, indent, out);
                        out.push('}');
                    }
                    FormatPart::FormattedExpr(e, spec) => {
                        out.push('{');
                        format_expr(e, indent, out);
                        out.push(':');
                        out.push_str(spec);
                        out.push('}');
                    }
                }
            }
            out.push('"');
        }
        ExprKind::UnitLit => out.push_str("()"),
        ExprKind::Ident(name) => out.push_str(name),
        ExprKind::Binary { op, left, right } => {
            let prec = binop_prec(*op);
            let wrap_left = matches!(&left.kind, ExprKind::Binary { op: lop, .. } if binop_prec(*lop) < prec);
            let wrap_right = matches!(&right.kind, ExprKind::Binary { op: rop, .. }
                if binop_prec(*rop) < prec
                    || (binop_prec(*rop) == prec
                        && !matches!(
                            op,
                            BinOp::Add
                                | BinOp::Mul
                                | BinOp::And
                                | BinOp::Or
                                | BinOp::BitAnd
                                | BinOp::BitOr
                                | BinOp::BitXor
                        )));
            if wrap_left {
                out.push('(');
                format_expr(left, indent, out);
                out.push(')');
            } else {
                format_expr(left, indent, out);
            }
            out.push_str(&format!(" {op} "));
            if wrap_right {
                out.push('(');
                format_expr(right, indent, out);
                out.push(')');
            } else {
                format_expr(right, indent, out);
            }
        }
        ExprKind::Unary { op, operand } => {
            out.push_str(&op.to_string());
            if matches!(operand.kind, ExprKind::Binary { .. }) {
                out.push('(');
                format_expr(operand, indent, out);
                out.push(')');
            } else {
                format_expr(operand, indent, out);
            }
        }
        ExprKind::Call {
            callee,
            type_args,
            args,
            arg_names,
        } => {
            format_expr(callee, indent, out);
            if !type_args.is_empty() {
                let ts: Vec<String> = type_args.iter().map(format_type_expr).collect();
                out.push_str(&format!("::<{}>", ts.join(", ")));
            }
            out.push('(');
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                if let Some(Some(aname)) = arg_names.get(i) {
                    out.push_str(aname);
                    out.push_str(": ");
                }
                format_expr(a, indent, out);
            }
            out.push(')');
        }
        ExprKind::Closure { params, ret, body } => {
            out.push('|');
            for (i, (pname, pty)) in params.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(pname);
                if let Some(t) = pty {
                    out.push_str(": ");
                    out.push_str(&format_type_expr(t));
                }
            }
            out.push('|');
            if let Some(r) = ret {
                out.push_str(" -> ");
                out.push_str(&format_type_expr(r));
            }
            out.push(' ');
            format_expr(body, indent, out);
        }
        ExprKind::Field { target, field } => {
            format_expr(target, indent, out);
            out.push('.');
            out.push_str(field);
        }
        ExprKind::TupleLit(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_expr(item, indent, out);
            }
            if items.len() == 1 {
                out.push(',');
            }
            out.push(')');
        }
        ExprKind::TupleIndex { target, index } => {
            format_expr(target, indent, out);
            out.push('.');
            out.push_str(&index.to_string());
        }
        ExprKind::Index { target, index } => {
            format_expr(target, indent, out);
            out.push('[');
            format_expr(index, indent, out);
            out.push(']');
        }
        ExprKind::StructLit {
            name,
            type_args,
            fields,
        } => {
            out.push_str(name);
            if !type_args.is_empty() {
                let ts: Vec<String> = type_args.iter().map(format_type_expr).collect();
                out.push_str(&format!("<{}>", ts.join(", ")));
            }
            out.push_str(" { ");
            for (i, (fname, fexpr)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(fname);
                out.push_str(": ");
                format_expr(fexpr, indent, out);
            }
            out.push_str(" }");
        }
        ExprKind::EnumLit {
            enum_name,
            type_args,
            variant,
            args,
        } => {
            out.push_str(enum_name);
            if !type_args.is_empty() {
                let ts: Vec<String> = type_args.iter().map(format_type_expr).collect();
                out.push_str(&format!("<{}>", ts.join(", ")));
            }
            out.push_str(&format!("::{variant}"));
            if !args.is_empty() {
                out.push('(');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    format_expr(a, indent, out);
                }
                out.push(')');
            }
        }
        ExprKind::Ok(inner) => {
            out.push_str("ok(");
            format_expr(inner, indent, out);
            out.push(')');
        }
        ExprKind::Err(inner) => {
            out.push_str("err(");
            format_expr(inner, indent, out);
            out.push(')');
        }
        ExprKind::Some(inner) => {
            out.push_str("some(");
            format_expr(inner, indent, out);
            out.push(')');
        }
        ExprKind::None => out.push_str("none"),
        ExprKind::Try(inner) => {
            format_expr(inner, indent, out);
            out.push('?');
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            out.push_str("if ");
            format_expr(cond, indent, out);
            out.push(' ');
            format_block(then_branch, indent, out);
            if let Some(el) = else_branch {
                out.push_str(" else ");
                format_expr(el, indent, out);
            }
        }
        ExprKind::IfLet {
            pattern,
            value,
            then_branch,
            else_branch,
        } => {
            out.push_str("if let ");
            format_pattern(pattern, out);
            out.push_str(" = ");
            format_expr(value, indent, out);
            out.push(' ');
            format_block(then_branch, indent, out);
            if let Some(el) = else_branch {
                out.push_str(" else ");
                format_expr(el, indent, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            let inner = "    ".repeat(indent + 1);
            let outer = "    ".repeat(indent);
            out.push_str("match ");
            format_expr(scrutinee, indent, out);
            out.push_str(" {\n");
            for arm in arms {
                out.push_str(&inner);
                format_pattern(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    out.push_str(" if ");
                    format_expr(g, indent + 1, out);
                }
                out.push_str(" => ");
                format_expr(&arm.body, indent + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&outer);
            out.push('}');
        }
        ExprKind::Block(b) => format_block(b, indent, out),
        ExprKind::Range {
            start,
            end,
            inclusive,
        } => {
            format_expr(start, indent, out);
            out.push_str(if *inclusive { "..=" } else { ".." });
            format_expr(end, indent, out);
        }
        ExprKind::ListLit(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_expr(item, indent, out);
            }
            out.push(']');
        }
        ExprKind::ArrayRepeat { value, len } => {
            out.push('[');
            format_expr(value, indent, out);
            out.push_str(&format!("; {len}]"));
        }
        ExprKind::Await(inner) => {
            out.push_str("await ");
            format_expr(inner, indent, out);
        }
    }
}

fn format_pattern(pat: &Pattern, out: &mut String) {
    match &pat.kind {
        PatternKind::Wildcard => out.push('_'),
        PatternKind::Ident(n) => out.push_str(n),
        PatternKind::IntLit(v) => out.push_str(&v.to_string()),
        PatternKind::BoolLit(v) => out.push_str(if *v { "true" } else { "false" }),
        PatternKind::StrLit(s) => out.push_str(&format!("\"{}\"", escape_str(s))),
        PatternKind::Ok(inner) => {
            out.push_str("ok(");
            format_pattern(inner, out);
            out.push(')');
        }
        PatternKind::Err(inner) => {
            out.push_str("err(");
            format_pattern(inner, out);
            out.push(')');
        }
        PatternKind::Some(inner) => {
            out.push_str("some(");
            format_pattern(inner, out);
            out.push(')');
        }
        PatternKind::None => out.push_str("none"),
        PatternKind::EnumVariant {
            enum_name,
            variant,
            args,
        } => {
            out.push_str(&format!("{enum_name}::{variant}"));
            if !args.is_empty() {
                out.push('(');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    format_pattern(a, out);
                }
                out.push(')');
            }
        }
        PatternKind::Struct { name, fields } => {
            out.push_str(name);
            out.push_str(" { ");
            for (i, (fname, fpat)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(fname);
                out.push_str(": ");
                format_pattern(fpat, out);
            }
            out.push_str(" }");
        }
        PatternKind::Tuple(elems) => {
            out.push('(');
            for (i, e) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_pattern(e, out);
            }
            out.push(')');
        }
        PatternKind::Or(alts) => {
            for (i, p) in alts.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                format_pattern(p, out);
            }
        }
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => {
            out.push_str(&format!(
                "{start}{}{end}",
                if *inclusive { "..=" } else { ".." }
            ));
        }
    }
}

fn binop_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 2,
        BinOp::And => 3,
        BinOp::BitOr => 4,
        BinOp::BitXor => 5,
        BinOp::BitAnd => 6,
        BinOp::Eq | BinOp::Ne => 7,
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 8,
        BinOp::Shl | BinOp::Shr => 9,
        BinOp::Add | BinOp::Sub => 10,
        BinOp::Mul | BinOp::Div | BinOp::Rem => 11,
    }
}

fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}
