//! Backend-agnostic optimization passes over `TypedIR`.
//!
//! Runs automatically at the end of `ia_ir::lower`:
//! - Constant folding (`i64`, `f64`, unary negation, boolean negation)
//! - Safe algebraic simplification (`x + 0`, `x - 0`, `x * 1`, pure `x * 0`)
//! - Dead branch elimination (`if 1 { a } else { b }` -> `a`)
//! - Unreachable code pruning after `return` / `break` / `continue`
//! - Reachable-function dead-code elimination (preserving `FnId` dense indexing)

use crate::{FnId, IrBinOp, IrExpr, IrModule, IrStmt};
use std::collections::{HashSet, VecDeque};

pub fn optimize(module: &mut IrModule) {
    for func in &mut module.functions {
        func.body = opt_stmts(std::mem::take(&mut func.body));
    }
    eliminate_unreachable_functions(module);
}

fn is_pure_expr(expr: &IrExpr) -> bool {
    match expr {
        IrExpr::ConstI64(_) | IrExpr::ConstF64(_) | IrExpr::StrConst(_) | IrExpr::LocalGet(_) => {
            true
        }
        IrExpr::BinOp { op, lhs, rhs } => {
            let div_like = matches!(
                op,
                IrBinOp::I64SDiv | IrBinOp::I64UDiv | IrBinOp::I64SRem | IrBinOp::I64URem
            );
            !div_like && is_pure_expr(lhs) && is_pure_expr(rhs)
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => is_pure_expr(x),
        IrExpr::Call { .. }
        | IrExpr::CallIndirect { .. }
        | IrExpr::CallExtern { .. }
        | IrExpr::Builtin { .. } => false,
    }
}

fn opt_expr(expr: IrExpr) -> IrExpr {
    match expr {
        IrExpr::NegI64(inner) => match opt_expr(*inner) {
            IrExpr::ConstI64(v) => IrExpr::ConstI64(v.wrapping_neg()),
            other => IrExpr::NegI64(Box::new(other)),
        },
        IrExpr::NegF64(inner) => match opt_expr(*inner) {
            IrExpr::ConstF64(v) => IrExpr::ConstF64(-v),
            other => IrExpr::NegF64(Box::new(other)),
        },
        IrExpr::BoolNot(inner) => match opt_expr(*inner) {
            IrExpr::ConstI64(v) => IrExpr::ConstI64(i64::from(v == 0)),
            other => IrExpr::BoolNot(Box::new(other)),
        },
        IrExpr::BinOp { op, lhs, rhs } => {
            let l = opt_expr(*lhs);
            let r = opt_expr(*rhs);
            match (&l, &r) {
                (IrExpr::ConstI64(a), IrExpr::ConstI64(b)) => {
                    if let Some(folded) = fold_i64_binop(op, *a, *b) {
                        return IrExpr::ConstI64(folded);
                    }
                }
                (IrExpr::ConstF64(a), IrExpr::ConstF64(b)) => {
                    if let Some(folded) = fold_f64_binop(op, *a, *b) {
                        return folded;
                    }
                }
                _ => {}
            }
            // Safe algebraic identities
            match op {
                IrBinOp::I64Add => {
                    if matches!(r, IrExpr::ConstI64(0)) {
                        return l;
                    }
                    if matches!(l, IrExpr::ConstI64(0)) {
                        return r;
                    }
                }
                IrBinOp::I64Sub => {
                    if matches!(r, IrExpr::ConstI64(0)) {
                        return l;
                    }
                }
                IrBinOp::I64Mul => {
                    if matches!(r, IrExpr::ConstI64(1)) {
                        return l;
                    }
                    if matches!(l, IrExpr::ConstI64(1)) {
                        return r;
                    }
                    if matches!(r, IrExpr::ConstI64(0)) && is_pure_expr(&l) {
                        return IrExpr::ConstI64(0);
                    }
                    if matches!(l, IrExpr::ConstI64(0)) && is_pure_expr(&r) {
                        return IrExpr::ConstI64(0);
                    }
                }
                _ => {}
            }
            IrExpr::BinOp {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            }
        }
        IrExpr::Call { fn_id, args, ret_ty } => IrExpr::Call {
            fn_id,
            args: args.into_iter().map(opt_expr).collect(),
            ret_ty,
        },
        IrExpr::CallIndirect {
            fn_idx,
            args,
            param_tys,
            ret_ty,
        } => IrExpr::CallIndirect {
            fn_idx: Box::new(opt_expr(*fn_idx)),
            args: args.into_iter().map(opt_expr).collect(),
            param_tys,
            ret_ty,
        },
        IrExpr::CallExtern {
            extern_id,
            args,
            ret_ty,
        } => IrExpr::CallExtern {
            extern_id,
            args: args.into_iter().map(opt_expr).collect(),
            ret_ty,
        },
        IrExpr::Builtin { op, args } => IrExpr::Builtin {
            op,
            args: args.into_iter().map(opt_expr).collect(),
        },
        other => other,
    }
}

fn fold_i64_binop(op: IrBinOp, a: i64, b: i64) -> Option<i64> {
    let val = match op {
        IrBinOp::I64Add => a.wrapping_add(b),
        IrBinOp::I64Sub => a.wrapping_sub(b),
        IrBinOp::I64Mul => a.wrapping_mul(b),
        IrBinOp::I64SDiv => {
            if b == 0 || (a == i64::MIN && b == -1) {
                return None;
            }
            a / b
        }
        IrBinOp::I64UDiv => {
            if b == 0 {
                return None;
            }
            ((a as u64) / (b as u64)) as i64
        }
        IrBinOp::I64SRem => {
            if b == 0 || (a == i64::MIN && b == -1) {
                return None;
            }
            a % b
        }
        IrBinOp::I64URem => {
            if b == 0 {
                return None;
            }
            ((a as u64) % (b as u64)) as i64
        }
        IrBinOp::I64Eq => i64::from(a == b),
        IrBinOp::I64Ne => i64::from(a != b),
        IrBinOp::I64SLt => i64::from(a < b),
        IrBinOp::I64SLe => i64::from(a <= b),
        IrBinOp::I64SGt => i64::from(a > b),
        IrBinOp::I64SGe => i64::from(a >= b),
        IrBinOp::I64ULt => i64::from((a as u64) < (b as u64)),
        IrBinOp::I64ULe => i64::from((a as u64) <= (b as u64)),
        IrBinOp::I64UGt => i64::from((a as u64) > (b as u64)),
        IrBinOp::I64UGe => i64::from((a as u64) >= (b as u64)),
        IrBinOp::BitAnd => a & b,
        IrBinOp::BitOr => a | b,
        IrBinOp::BitXor => a ^ b,
        IrBinOp::Shl => a.wrapping_shl(b as u32),
        IrBinOp::ShrS => a.wrapping_shr(b as u32),
        IrBinOp::ShrU => ((a as u64).wrapping_shr(b as u32)) as i64,
        _ => return None,
    };
    Some(val)
}

fn fold_f64_binop(op: IrBinOp, a: f64, b: f64) -> Option<IrExpr> {
    Some(match op {
        IrBinOp::F64Add => IrExpr::ConstF64(a + b),
        IrBinOp::F64Sub => IrExpr::ConstF64(a - b),
        IrBinOp::F64Mul => IrExpr::ConstF64(a * b),
        IrBinOp::F64Div => IrExpr::ConstF64(a / b),
        IrBinOp::F64Eq => IrExpr::ConstI64(i64::from(a == b)),
        IrBinOp::F64Ne => IrExpr::ConstI64(i64::from(a != b)),
        IrBinOp::F64Lt => IrExpr::ConstI64(i64::from(a < b)),
        IrBinOp::F64Le => IrExpr::ConstI64(i64::from(a <= b)),
        IrBinOp::F64Gt => IrExpr::ConstI64(i64::from(a > b)),
        IrBinOp::F64Ge => IrExpr::ConstI64(i64::from(a >= b)),
        _ => return None,
    })
}

fn opt_stmts(stmts: Vec<IrStmt>) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => out.push(IrStmt::SetLocal {
                local,
                value: opt_expr(value),
            }),
            IrStmt::StoreI64 { ptr, offset, value } => out.push(IrStmt::StoreI64 {
                ptr: opt_expr(ptr),
                offset,
                value: opt_expr(value),
            }),
            IrStmt::StoreF64 { ptr, offset, value } => out.push(IrStmt::StoreF64 {
                ptr: opt_expr(ptr),
                offset,
                value: opt_expr(value),
            }),
            IrStmt::StoreU8 { ptr, value } => out.push(IrStmt::StoreU8 {
                ptr: opt_expr(ptr),
                value: opt_expr(value),
            }),
            IrStmt::MemCopy { dst, src, len } => out.push(IrStmt::MemCopy {
                dst: opt_expr(dst),
                src: opt_expr(src),
                len: opt_expr(len),
            }),
            IrStmt::Expr(e) => {
                let oe = opt_expr(e);
                if !is_pure_expr(&oe) {
                    out.push(IrStmt::Expr(oe));
                }
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let oc = opt_expr(cond);
                let tb = opt_stmts(then_body);
                let eb = opt_stmts(else_body);
                if let IrExpr::ConstI64(c) = oc {
                    let chosen = if c != 0 { tb } else { eb };
                    for inner in chosen {
                        let is_term = matches!(
                            inner,
                            IrStmt::Return(_) | IrStmt::Break | IrStmt::Continue
                        );
                        out.push(inner);
                        if is_term {
                            return out;
                        }
                    }
                } else {
                    out.push(IrStmt::If {
                        cond: oc,
                        then_body: tb,
                        else_body: eb,
                    });
                }
            }
            IrStmt::Loop(body) => {
                out.push(IrStmt::Loop(opt_stmts(body)));
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                let oc = opt_expr(cond);
                if matches!(oc, IrExpr::ConstI64(c) if c != 0) {
                    continue;
                }
                out.push(IrStmt::TrapIfFalse { cond: oc, msg });
            }
            IrStmt::Return(v) => {
                out.push(IrStmt::Return(v.map(opt_expr)));
                break;
            }
            IrStmt::Break => {
                out.push(IrStmt::Break);
                break;
            }
            IrStmt::Continue => {
                out.push(IrStmt::Continue);
                break;
            }
        }
    }
    out
}

fn collect_calls_in_expr(expr: &IrExpr, q: &mut VecDeque<FnId>, seen: &mut HashSet<u32>) {
    match expr {
        IrExpr::Call { fn_id, args, .. } => {
            if seen.insert(fn_id.0) {
                q.push_back(*fn_id);
            }
            for a in args {
                collect_calls_in_expr(a, q, seen);
            }
        }
        IrExpr::CallIndirect { fn_idx, args, .. } => {
            collect_calls_in_expr(fn_idx, q, seen);
            for a in args {
                collect_calls_in_expr(a, q, seen);
            }
        }
        IrExpr::CallExtern { args, .. } | IrExpr::Builtin { args, .. } => {
            for a in args {
                collect_calls_in_expr(a, q, seen);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_calls_in_expr(lhs, q, seen);
            collect_calls_in_expr(rhs, q, seen);
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => {
            collect_calls_in_expr(x, q, seen);
        }
        _ => {}
    }
}

fn collect_calls_in_stmts(stmts: &[IrStmt], q: &mut VecDeque<FnId>, seen: &mut HashSet<u32>) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { value, .. } | IrStmt::Expr(value) => {
                collect_calls_in_expr(value, q, seen)
            }
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreU8 { ptr, value } => {
                collect_calls_in_expr(ptr, q, seen);
                collect_calls_in_expr(value, q, seen);
            }
            IrStmt::MemCopy { dst, src, len } => {
                collect_calls_in_expr(dst, q, seen);
                collect_calls_in_expr(src, q, seen);
                collect_calls_in_expr(len, q, seen);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_calls_in_expr(cond, q, seen);
                collect_calls_in_stmts(then_body, q, seen);
                collect_calls_in_stmts(else_body, q, seen);
            }
            IrStmt::Loop(b) => collect_calls_in_stmts(b, q, seen),
            IrStmt::Return(Some(e)) => collect_calls_in_expr(e, q, seen),
            IrStmt::TrapIfFalse { cond, .. } => collect_calls_in_expr(cond, q, seen),
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue => {}
        }
    }
}

fn remap_expr_fn_ids(expr: &mut IrExpr, remap: &[Option<FnId>]) {
    match expr {
        IrExpr::Call { fn_id, args, .. } => {
            if let Some(new_id) = remap[fn_id.0 as usize] {
                *fn_id = new_id;
            }
            for a in args {
                remap_expr_fn_ids(a, remap);
            }
        }
        IrExpr::CallIndirect { fn_idx, args, .. } => {
            remap_expr_fn_ids(fn_idx, remap);
            for a in args {
                remap_expr_fn_ids(a, remap);
            }
        }
        IrExpr::CallExtern { args, .. } | IrExpr::Builtin { args, .. } => {
            for a in args {
                remap_expr_fn_ids(a, remap);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            remap_expr_fn_ids(lhs, remap);
            remap_expr_fn_ids(rhs, remap);
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => {
            remap_expr_fn_ids(x, remap);
        }
        _ => {}
    }
}

fn remap_stmts_fn_ids(stmts: &mut [IrStmt], remap: &[Option<FnId>]) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { value, .. } | IrStmt::Expr(value) => remap_expr_fn_ids(value, remap),
            IrStmt::StoreI64 { ptr, value, .. } | IrStmt::StoreF64 { ptr, value, .. } => {
                remap_expr_fn_ids(ptr, remap);
                remap_expr_fn_ids(value, remap);
            }
            IrStmt::StoreU8 { ptr, value } => {
                remap_expr_fn_ids(ptr, remap);
                remap_expr_fn_ids(value, remap);
            }
            IrStmt::MemCopy { dst, src, len } => {
                remap_expr_fn_ids(dst, remap);
                remap_expr_fn_ids(src, remap);
                remap_expr_fn_ids(len, remap);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                remap_expr_fn_ids(cond, remap);
                remap_stmts_fn_ids(then_body, remap);
                remap_stmts_fn_ids(else_body, remap);
            }
            IrStmt::Loop(b) => remap_stmts_fn_ids(b, remap),
            IrStmt::Return(Some(e)) => remap_expr_fn_ids(e, remap),
            IrStmt::TrapIfFalse { cond, .. } => remap_expr_fn_ids(cond, remap),
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue => {}
        }
    }
}

fn eliminate_unreachable_functions(module: &mut IrModule) {
    let total = module.functions.len();
    if total == 0 {
        return;
    }
    let mut seen = HashSet::new();
    let mut q = VecDeque::new();

    for f in &module.functions {
        if f.exported && seen.insert(f.id.0) {
            q.push_back(f.id);
        }
    }
    if let Some(mid) = module.main_fn
        && seen.insert(mid.0)
    {
        q.push_back(mid);
    }
    for t in &module.tests {
        if seen.insert(t.fn_id.0) {
            q.push_back(t.fn_id);
        }
    }
    for fid in &module.fn_table {
        if seen.insert(fid.0) {
            q.push_back(*fid);
        }
    }

    while let Some(fid) = q.pop_front() {
        if let Some(func) = module.functions.get(fid.0 as usize) {
            collect_calls_in_stmts(&func.body, &mut q, &mut seen);
        }
    }

    if seen.len() == total {
        return;
    }

    let mut remap = vec![None; total];
    let mut kept = Vec::with_capacity(seen.len());
    for mut f in std::mem::take(&mut module.functions) {
        if seen.contains(&f.id.0) {
            let new_id = FnId(kept.len() as u32);
            remap[f.id.0 as usize] = Some(new_id);
            f.id = new_id;
            kept.push(f);
        }
    }
    for f in &mut kept {
        remap_stmts_fn_ids(&mut f.body, &remap);
    }
    module.functions = kept;
    if let Some(mid) = module.main_fn {
        module.main_fn = remap[mid.0 as usize];
    }
    for t in &mut module.tests {
        if let Some(nid) = remap[t.fn_id.0 as usize] {
            t.fn_id = nid;
        }
    }
    for fid in &mut module.fn_table {
        if let Some(nid) = remap[fid.0 as usize] {
            *fid = nid;
        }
    }
}
