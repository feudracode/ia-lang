//! Backend-agnostic optimization & memory-reclamation passes over `TypedIR`.
//!
//! Runs automatically at the end of `ia_ir::lower`:
//! 1. Constant folding, algebraic simplification, dead branch & unreachable code pruning
//! 2. Inter-procedural inlining of small non-recursive, non-trapping functions
//! 3. Redundant bounds-check elimination (flow-sensitive range facts + duplicate removal)
//! 4. Escape analysis -> stack allocation (`IrExpr::StackAddr` / `IrFunction::stack_slots`)
//! 5. Leak-free temporary & loop-reassignment heap reclamation (`str`, `Option`, `Result`, tuples, structs)
//! 6. Reachable-function dead-code elimination (preserving `FnId` dense indexing)

use crate::{BuiltinOp, FnId, IrBinOp, IrExpr, IrFunction, IrLocal, IrModule, IrStmt, IrType, LocalId};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptStats {
    pub inlined_calls: usize,
    pub stack_promoted_allocs: usize,
    pub eliminated_bounds_checks: usize,
    pub reclaimed_heap_temps: usize,
    pub dead_fns_removed: usize,
}

pub fn optimize(module: &mut IrModule) {
    let mut stats = OptStats::default();

    // 1. Initial local simplification
    for func in &mut module.functions {
        func.body = opt_stmts(std::mem::take(&mut func.body));
    }

    // 2. Inter-procedural inlining (2 rounds for chained small helpers)
    for _ in 0..2 {
        let count = inline_small_functions(module);
        stats.inlined_calls += count;
        if count == 0 {
            break;
        }
        for func in &mut module.functions {
            func.body = opt_stmts(std::mem::take(&mut func.body));
        }
    }

    // 3. Redundant bounds-check elimination
    for func in &mut module.functions {
        stats.eliminated_bounds_checks += eliminate_redundant_bounds_checks(func);
    }

    // 4. Escape analysis -> stack allocation for small fixed-size non-escaping structs/tuples/Options/Results/arrays
    for func in &mut module.functions {
        stats.stack_promoted_allocs += stack_allocate_non_escaping(func);
    }

    // 5. Leak-free temporary & loop-reassignment heap reclamation
    let fresh_producers = collect_fresh_heap_producers(module);
    let non_retaining = collect_non_retaining_helpers(module);
    for func in &mut module.functions {
        if func.name.starts_with("__ia_") || func.name.starts_with("__async_poll_") {
            continue;
        }
        stats.reclaimed_heap_temps +=
            reclaim_heap_temporaries(func, &fresh_producers, &non_retaining);
    }

    // 6. Final local cleanup + dead function elimination
    for func in &mut module.functions {
        func.body = opt_stmts(std::mem::take(&mut func.body));
    }
    stats.dead_fns_removed = eliminate_unreachable_functions(module);
    module.opt_stats = stats;
}

fn is_pure_expr(expr: &IrExpr) -> bool {
    match expr {
        IrExpr::ConstI64(_)
        | IrExpr::ConstF64(_)
        | IrExpr::StrConst(_)
        | IrExpr::LocalGet(_)
        | IrExpr::StackAddr(_) => true,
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
            IrStmt::StoreI32 { ptr, offset, value } => out.push(IrStmt::StoreI32 {
                ptr: opt_expr(ptr),
                offset,
                value: opt_expr(value),
            }),
            IrStmt::StoreI16 { ptr, offset, value } => out.push(IrStmt::StoreI16 {
                ptr: opt_expr(ptr),
                offset,
                value: opt_expr(value),
            }),
            IrStmt::StoreF32 { ptr, offset, value } => out.push(IrStmt::StoreF32 {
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
            IrStmt::SourceLine(line) => {
                out.push(IrStmt::SourceLine(line));
            }
        }
    }
    out
}

// ============================================================================
// Pass 2: Inter-procedural Inlining
// ============================================================================

fn count_stmts(stmts: &[IrStmt]) -> usize {
    let mut n = 0;
    for s in stmts {
        n += 1;
        match s {
            IrStmt::If {
                then_body,
                else_body,
                ..
            } => {
                n += count_stmts(then_body) + count_stmts(else_body);
            }
            IrStmt::Loop(b) => n += count_stmts(b),
            _ => {}
        }
    }
    n
}

fn stmts_disqualify_inline(stmts: &[IrStmt], self_id: FnId, allow_tail_return: bool) -> bool {
    for (idx, s) in stmts.iter().enumerate() {
        let is_last = idx + 1 == stmts.len();
        match s {
            IrStmt::TrapIfFalse { .. } => return true, // preserve exact stack frames on trap
            IrStmt::Loop(_) => return true,
            IrStmt::Return(_) if !(allow_tail_return && is_last) => return true,
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if expr_calls_self_or_trace(cond, self_id)
                    || stmts_disqualify_inline(then_body, self_id, false)
                    || stmts_disqualify_inline(else_body, self_id, false)
                {
                    return true;
                }
            }
            IrStmt::SetLocal { value, .. } | IrStmt::Expr(value) | IrStmt::Return(Some(value)) => {
                if expr_calls_self_or_trace(value, self_id) {
                    return true;
                }
            }
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreI32 { ptr, value, .. }
            | IrStmt::StoreI16 { ptr, value, .. }
            | IrStmt::StoreF32 { ptr, value, .. }
            | IrStmt::StoreU8 { ptr, value } => {
                if expr_calls_self_or_trace(ptr, self_id)
                    || expr_calls_self_or_trace(value, self_id)
                {
                    return true;
                }
            }
            IrStmt::MemCopy { dst, src, len } => {
                if expr_calls_self_or_trace(dst, self_id)
                    || expr_calls_self_or_trace(src, self_id)
                    || expr_calls_self_or_trace(len, self_id)
                {
                    return true;
                }
            }
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue | IrStmt::SourceLine(_) => {}
        }
    }
    false
}

fn expr_calls_self_or_trace(expr: &IrExpr, self_id: FnId) -> bool {
    match expr {
        IrExpr::Call { fn_id, args, .. } => {
            *fn_id == self_id || args.iter().any(|a| expr_calls_self_or_trace(a, self_id))
        }
        IrExpr::CallIndirect { fn_idx, args, .. } => {
            expr_calls_self_or_trace(fn_idx, self_id)
                || args.iter().any(|a| expr_calls_self_or_trace(a, self_id))
        }
        IrExpr::CallExtern { args, .. } => {
            args.iter().any(|a| expr_calls_self_or_trace(a, self_id))
        }
        IrExpr::Builtin { op, args } => {
            matches!(op, BuiltinOp::TracePush | BuiltinOp::TracePop)
                || args.iter().any(|a| expr_calls_self_or_trace(a, self_id))
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            expr_calls_self_or_trace(lhs, self_id) || expr_calls_self_or_trace(rhs, self_id)
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => {
            expr_calls_self_or_trace(x, self_id)
        }
        _ => false,
    }
}

fn is_inlinable(f: &IrFunction) -> bool {
    if !f.stack_slots.is_empty()
        || f.name == "main"
        || f.name.starts_with("__ia_test_")
        || f.name.starts_with("__ia_mvu_")
        || f.name.starts_with("__async_poll_")
    {
        return false;
    }
    if count_stmts(&f.body) > 16 || f.body.is_empty() {
        return false;
    }
    if stmts_disqualify_inline(&f.body, f.id, true) {
        return false;
    }
    matches!(f.body.last(), Some(IrStmt::Return(_)))
}

fn remap_expr_locals(expr: &IrExpr, offset: u32) -> IrExpr {
    match expr {
        IrExpr::LocalGet(l) => IrExpr::LocalGet(LocalId(l.0 + offset)),
        IrExpr::BinOp { op, lhs, rhs } => IrExpr::BinOp {
            op: *op,
            lhs: Box::new(remap_expr_locals(lhs, offset)),
            rhs: Box::new(remap_expr_locals(rhs, offset)),
        },
        IrExpr::NegI64(x) => IrExpr::NegI64(Box::new(remap_expr_locals(x, offset))),
        IrExpr::NegF64(x) => IrExpr::NegF64(Box::new(remap_expr_locals(x, offset))),
        IrExpr::BoolNot(x) => IrExpr::BoolNot(Box::new(remap_expr_locals(x, offset))),
        IrExpr::Call { fn_id, args, ret_ty } => IrExpr::Call {
            fn_id: *fn_id,
            args: args.iter().map(|a| remap_expr_locals(a, offset)).collect(),
            ret_ty: *ret_ty,
        },
        IrExpr::CallIndirect {
            fn_idx,
            args,
            param_tys,
            ret_ty,
        } => IrExpr::CallIndirect {
            fn_idx: Box::new(remap_expr_locals(fn_idx, offset)),
            args: args.iter().map(|a| remap_expr_locals(a, offset)).collect(),
            param_tys: param_tys.clone(),
            ret_ty: *ret_ty,
        },
        IrExpr::CallExtern {
            extern_id,
            args,
            ret_ty,
        } => IrExpr::CallExtern {
            extern_id: *extern_id,
            args: args.iter().map(|a| remap_expr_locals(a, offset)).collect(),
            ret_ty: *ret_ty,
        },
        IrExpr::Builtin { op, args } => IrExpr::Builtin {
            op: *op,
            args: args.iter().map(|a| remap_expr_locals(a, offset)).collect(),
        },
        other => other.clone(),
    }
}

fn remap_stmt_locals(stmt: &IrStmt, offset: u32) -> IrStmt {
    match stmt {
        IrStmt::SetLocal { local, value } => IrStmt::SetLocal {
            local: LocalId(local.0 + offset),
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreI64 { ptr, offset: o, value } => IrStmt::StoreI64 {
            ptr: remap_expr_locals(ptr, offset),
            offset: *o,
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreF64 { ptr, offset: o, value } => IrStmt::StoreF64 {
            ptr: remap_expr_locals(ptr, offset),
            offset: *o,
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreI32 { ptr, offset: o, value } => IrStmt::StoreI32 {
            ptr: remap_expr_locals(ptr, offset),
            offset: *o,
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreI16 { ptr, offset: o, value } => IrStmt::StoreI16 {
            ptr: remap_expr_locals(ptr, offset),
            offset: *o,
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreF32 { ptr, offset: o, value } => IrStmt::StoreF32 {
            ptr: remap_expr_locals(ptr, offset),
            offset: *o,
            value: remap_expr_locals(value, offset),
        },
        IrStmt::StoreU8 { ptr, value } => IrStmt::StoreU8 {
            ptr: remap_expr_locals(ptr, offset),
            value: remap_expr_locals(value, offset),
        },
        IrStmt::MemCopy { dst, src, len } => IrStmt::MemCopy {
            dst: remap_expr_locals(dst, offset),
            src: remap_expr_locals(src, offset),
            len: remap_expr_locals(len, offset),
        },
        IrStmt::Expr(e) => IrStmt::Expr(remap_expr_locals(e, offset)),
        IrStmt::If {
            cond,
            then_body,
            else_body,
        } => IrStmt::If {
            cond: remap_expr_locals(cond, offset),
            then_body: then_body.iter().map(|s| remap_stmt_locals(s, offset)).collect(),
            else_body: else_body.iter().map(|s| remap_stmt_locals(s, offset)).collect(),
        },
        IrStmt::Loop(b) => IrStmt::Loop(b.iter().map(|s| remap_stmt_locals(s, offset)).collect()),
        IrStmt::Return(v) => IrStmt::Return(v.as_ref().map(|e| remap_expr_locals(e, offset))),
        IrStmt::TrapIfFalse { cond, msg } => IrStmt::TrapIfFalse {
            cond: remap_expr_locals(cond, offset),
            msg: *msg,
        },
        IrStmt::Break => IrStmt::Break,
        IrStmt::Continue => IrStmt::Continue,
        IrStmt::SourceLine(line) => IrStmt::SourceLine(*line),
    }
}

fn inline_in_expr(
    expr: IrExpr,
    caller_id: FnId,
    caller_locals: &mut Vec<IrLocal>,
    next_local: &mut u32,
    candidates: &HashMap<FnId, IrFunction>,
    pre: &mut Vec<IrStmt>,
    inlined: &mut usize,
) -> IrExpr {
    match expr {
        IrExpr::Call { fn_id, args, ret_ty } => {
            let new_args: Vec<IrExpr> = args
                .into_iter()
                .map(|a| inline_in_expr(a, caller_id, caller_locals, next_local, candidates, pre, inlined))
                .collect();
            if fn_id != caller_id
                && let Some(callee) = candidates.get(&fn_id)
                && callee.params.len() == new_args.len()
            {
                let base = *next_local;
                for p in &callee.params {
                    let lid = LocalId(*next_local);
                    *next_local += 1;
                    caller_locals.push(IrLocal {
                        id: lid,
                        name: format!("__inl_{}_{}", callee.name, p.name),
                        ty: p.ty,
                    });
                }
                for l in &callee.locals {
                    let lid = LocalId(*next_local);
                    *next_local += 1;
                    caller_locals.push(IrLocal {
                        id: lid,
                        name: format!("__inl_{}_{}", callee.name, l.name),
                        ty: l.ty,
                    });
                }
                for (i, a) in new_args.into_iter().enumerate() {
                    pre.push(IrStmt::SetLocal {
                        local: LocalId(base + i as u32),
                        value: a,
                    });
                }
                let last_idx = callee.body.len() - 1;
                for s in &callee.body[..last_idx] {
                    pre.push(remap_stmt_locals(s, base));
                }
                *inlined += 1;
                if let IrStmt::Return(Some(ret_e)) = &callee.body[last_idx] {
                    let remapped = remap_expr_locals(ret_e, base);
                    if ret_ty != IrType::Void {
                        let res_loc = LocalId(*next_local);
                        *next_local += 1;
                        caller_locals.push(IrLocal {
                            id: res_loc,
                            name: "__inl_res".into(),
                            ty: ret_ty,
                        });
                        pre.push(IrStmt::SetLocal {
                            local: res_loc,
                            value: remapped,
                        });
                        return IrExpr::LocalGet(res_loc);
                    }
                    return IrExpr::ConstI64(0);
                }
                return IrExpr::ConstI64(0);
            }
            IrExpr::Call {
                fn_id,
                args: new_args,
                ret_ty,
            }
        }
        IrExpr::BinOp { op, lhs, rhs } => {
            let l = inline_in_expr(*lhs, caller_id, caller_locals, next_local, candidates, pre, inlined);
            let r = inline_in_expr(*rhs, caller_id, caller_locals, next_local, candidates, pre, inlined);
            IrExpr::BinOp {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            }
        }
        IrExpr::NegI64(x) => IrExpr::NegI64(Box::new(inline_in_expr(
            *x,
            caller_id,
            caller_locals,
            next_local,
            candidates,
            pre,
            inlined,
        ))),
        IrExpr::NegF64(x) => IrExpr::NegF64(Box::new(inline_in_expr(
            *x,
            caller_id,
            caller_locals,
            next_local,
            candidates,
            pre,
            inlined,
        ))),
        IrExpr::BoolNot(x) => IrExpr::BoolNot(Box::new(inline_in_expr(
            *x,
            caller_id,
            caller_locals,
            next_local,
            candidates,
            pre,
            inlined,
        ))),
        IrExpr::Builtin { op, args } => IrExpr::Builtin {
            op,
            args: args
                .into_iter()
                .map(|a| inline_in_expr(a, caller_id, caller_locals, next_local, candidates, pre, inlined))
                .collect(),
        },
        IrExpr::CallIndirect {
            fn_idx,
            args,
            param_tys,
            ret_ty,
        } => {
            let f = inline_in_expr(*fn_idx, caller_id, caller_locals, next_local, candidates, pre, inlined);
            let a = args
                .into_iter()
                .map(|x| inline_in_expr(x, caller_id, caller_locals, next_local, candidates, pre, inlined))
                .collect();
            IrExpr::CallIndirect {
                fn_idx: Box::new(f),
                args: a,
                param_tys,
                ret_ty,
            }
        }
        IrExpr::CallExtern {
            extern_id,
            args,
            ret_ty,
        } => IrExpr::CallExtern {
            extern_id,
            args: args
                .into_iter()
                .map(|x| inline_in_expr(x, caller_id, caller_locals, next_local, candidates, pre, inlined))
                .collect(),
            ret_ty,
        },
        other => other,
    }
}

fn inline_in_stmts(
    stmts: Vec<IrStmt>,
    caller_id: FnId,
    caller_locals: &mut Vec<IrLocal>,
    next_local: &mut u32,
    candidates: &HashMap<FnId, IrFunction>,
    inlined: &mut usize,
) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::SetLocal { local, value: v });
            }
            IrStmt::StoreI64 { ptr, offset, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreI64 { ptr: p, offset, value: v });
            }
            IrStmt::StoreF64 { ptr, offset, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreF64 { ptr: p, offset, value: v });
            }
            IrStmt::StoreI32 { ptr, offset, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreI32 { ptr: p, offset, value: v });
            }
            IrStmt::StoreI16 { ptr, offset, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreI16 { ptr: p, offset, value: v });
            }
            IrStmt::StoreF32 { ptr, offset, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreF32 { ptr: p, offset, value: v });
            }
            IrStmt::StoreU8 { ptr, value } => {
                let p = inline_in_expr(ptr, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let v = inline_in_expr(value, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::StoreU8 { ptr: p, value: v });
            }
            IrStmt::MemCopy { dst, src, len } => {
                let d = inline_in_expr(dst, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let sr = inline_in_expr(src, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let l = inline_in_expr(len, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::MemCopy { dst: d, src: sr, len: l });
            }
            IrStmt::Expr(e) => {
                let v = inline_in_expr(e, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::Expr(v));
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let c = inline_in_expr(cond, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                let tb = inline_in_stmts(then_body, caller_id, caller_locals, next_local, candidates, inlined);
                let eb = inline_in_stmts(else_body, caller_id, caller_locals, next_local, candidates, inlined);
                out.push(IrStmt::If {
                    cond: c,
                    then_body: tb,
                    else_body: eb,
                });
            }
            IrStmt::Loop(b) => {
                let nb = inline_in_stmts(b, caller_id, caller_locals, next_local, candidates, inlined);
                out.push(IrStmt::Loop(nb));
            }
            IrStmt::Return(Some(e)) => {
                let v = inline_in_expr(e, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::Return(Some(v)));
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                let c = inline_in_expr(cond, caller_id, caller_locals, next_local, candidates, &mut out, inlined);
                out.push(IrStmt::TrapIfFalse { cond: c, msg });
            }
            other => out.push(other),
        }
    }
    out
}

fn inline_small_functions(module: &mut IrModule) -> usize {
    let mut candidates = HashMap::new();
    for f in &module.functions {
        if is_inlinable(f) {
            candidates.insert(f.id, f.clone());
        }
    }
    if candidates.is_empty() {
        return 0;
    }
    let mut total = 0usize;
    for f in &mut module.functions {
        let mut next_local = (f.params.len() + f.locals.len()) as u32;
        let body = std::mem::take(&mut f.body);
        f.body = inline_in_stmts(body, f.id, &mut f.locals, &mut next_local, &candidates, &mut total);
    }
    total
}

// ============================================================================
// Pass 3: Redundant Bounds-Check Elimination (BCE)
// ============================================================================

#[derive(Clone, Default)]
struct BceFacts {
    /// Locals known to be >= 0.
    non_negative: HashSet<LocalId>,
    /// Pairs `(idx_local, bound_local)` where `idx_local < bound_local`.
    lt_local: HashSet<(LocalId, LocalId)>,
    /// Pairs `(idx_local, upper_const)` where `idx_local < upper_const`.
    lt_const: HashMap<LocalId, i64>,
    /// Map `len_local -> list_local` where `len_local == LoadI64(0, list_local)`.
    len_of_list: HashMap<LocalId, LocalId>,
    /// Exact proven boolean condition keys in current straight-line scope.
    proven_conds: HashSet<String>,
}

fn expr_key(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::ConstI64(v) => Some(format!("c{v}")),
        IrExpr::LocalGet(l) => Some(format!("l{}", l.0)),
        IrExpr::BinOp { op, lhs, rhs } => Some(format!("({op:?} {} {})", expr_key(lhs)?, expr_key(rhs)?)),
        IrExpr::Builtin { op: BuiltinOp::LoadI64(off), args } if args.len() == 1 => {
            Some(format!("ld{off}({})", expr_key(&args[0])?))
        }
        _ => None,
    }
}

/// (index, bound local, list local, const bound)
type BoundsCond = (LocalId, Option<LocalId>, Option<LocalId>, Option<i64>);

fn extract_bounds_cond(cond: &IrExpr) -> Option<BoundsCond> {
    // Matches `(idx >= 0) & (idx < bound_local)` or `(idx >= 0) & (idx < LoadI64(0, list_local))` or `(idx >= 0) & (idx < const)`
    if let IrExpr::BinOp {
        op: IrBinOp::BitAnd,
        lhs,
        rhs,
    } = cond
        && let IrExpr::BinOp {
            op: IrBinOp::I64SGe,
            lhs: gl,
            rhs: gr,
        } = lhs.as_ref()
        && let IrExpr::LocalGet(idx1) = gl.as_ref()
        && matches!(gr.as_ref(), IrExpr::ConstI64(0))
        && let IrExpr::BinOp {
            op: IrBinOp::I64SLt,
            lhs: ll,
            rhs: lr,
        } = rhs.as_ref()
        && let IrExpr::LocalGet(idx2) = ll.as_ref()
        && idx1 == idx2
    {
        return match lr.as_ref() {
            IrExpr::LocalGet(bound_l) => Some((*idx1, Some(*bound_l), None, None)),
            IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args,
            } if matches!(args.first(), Some(IrExpr::LocalGet(_))) => {
                if let IrExpr::LocalGet(list_l) = &args[0] {
                    Some((*idx1, None, Some(*list_l), None))
                } else {
                    None
                }
            }
            IrExpr::ConstI64(k) => Some((*idx1, None, None, Some(*k))),
            _ => None,
        };
    }
    None
}

fn collect_modified_locals(stmts: &[IrStmt], out: &mut HashSet<LocalId>, has_mem_writes: &mut bool) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                out.insert(*local);
                if matches!(value, IrExpr::Call { .. } | IrExpr::CallIndirect { .. } | IrExpr::CallExtern { .. }) {
                    *has_mem_writes = true;
                }
            }
            IrStmt::StoreI64 { .. }
            | IrStmt::StoreF64 { .. }
            | IrStmt::StoreI32 { .. }
            | IrStmt::StoreI16 { .. }
            | IrStmt::StoreF32 { .. }
            | IrStmt::StoreU8 { .. }
            | IrStmt::MemCopy { .. } => *has_mem_writes = true,
            IrStmt::Expr(IrExpr::Call { .. } | IrExpr::CallIndirect { .. } | IrExpr::CallExtern { .. }) => {
                *has_mem_writes = true;
            }
            IrStmt::If { then_body, else_body, .. } => {
                collect_modified_locals(then_body, out, has_mem_writes);
                collect_modified_locals(else_body, out, has_mem_writes);
            }
            IrStmt::Loop(b) => collect_modified_locals(b, out, has_mem_writes),
            _ => {}
        }
    }
}

fn bce_is_proven(facts: &BceFacts, cond: &IrExpr) -> bool {
    if let Some(k) = expr_key(cond)
        && facts.proven_conds.contains(&k)
    {
        return true;
    }
    if let Some((idx, bound_l, list_l, bound_c)) = extract_bounds_cond(cond)
        && facts.non_negative.contains(&idx)
    {
        if let Some(bl) = bound_l
            && facts.lt_local.contains(&(idx, bl))
        {
            return true;
        }
        if let Some(ll) = list_l {
            for &(li, bl) in &facts.lt_local {
                if li == idx && facts.len_of_list.get(&bl) == Some(&ll) {
                    return true;
                }
            }
        }
        if let Some(k) = bound_c
            && let Some(&known) = facts.lt_const.get(&idx)
            && known <= k
        {
            return true;
        }
    }
    false
}

fn bce_pass(stmts: Vec<IrStmt>, facts: &mut BceFacts, eliminated: &mut usize) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                // Invalidate old facts about `local`
                facts.non_negative.remove(&local);
                facts.lt_local.retain(|&(a, b)| a != local && b != local);
                facts.lt_const.remove(&local);
                facts.len_of_list.remove(&local);
                facts.proven_conds.clear();

                // Record new facts
                match &value {
                    IrExpr::ConstI64(v) if *v >= 0 => {
                        facts.non_negative.insert(local);
                        facts.lt_const.insert(local, v.saturating_add(1));
                    }
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args,
                    } if matches!(args.first(), Some(IrExpr::LocalGet(_))) => {
                        if let IrExpr::LocalGet(list_l) = &args[0] {
                            facts.len_of_list.insert(local, *list_l);
                        }
                    }
                    IrExpr::LocalGet(src) => {
                        if facts.non_negative.contains(src) {
                            facts.non_negative.insert(local);
                        }
                        if let Some(&k) = facts.lt_const.get(src) {
                            facts.lt_const.insert(local, k);
                        }
                        let inherited: Vec<LocalId> = facts
                            .lt_local
                            .iter()
                            .filter(|&&(a, _)| a == *src)
                            .map(|&(_, b)| b)
                            .collect();
                        for b in inherited {
                            facts.lt_local.insert((local, b));
                        }
                    }
                    _ => {}
                }
                out.push(IrStmt::SetLocal { local, value });
            }
            IrStmt::TrapIfFalse { cond, msg } => {
                if bce_is_proven(facts, &cond) {
                    *eliminated += 1;
                    continue;
                }
                if let Some(k) = expr_key(&cond) {
                    facts.proven_conds.insert(k);
                }
                if let Some((idx, bound_l, _, bound_c)) = extract_bounds_cond(&cond) {
                    facts.non_negative.insert(idx);
                    if let Some(bl) = bound_l {
                        facts.lt_local.insert((idx, bl));
                    }
                    if let Some(k) = bound_c {
                        facts.lt_const.insert(idx, k);
                    }
                }
                out.push(IrStmt::TrapIfFalse { cond, msg });
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut then_f = facts.clone();
                let mut else_f = facts.clone();
                if let Some((idx, bound_l, _, bound_c)) = extract_bounds_cond(&cond) {
                    then_f.non_negative.insert(idx);
                    if let Some(bl) = bound_l {
                        then_f.lt_local.insert((idx, bl));
                    }
                    if let Some(k) = bound_c {
                        then_f.lt_const.insert(idx, k);
                    }
                }
                let tb = bce_pass(then_body, &mut then_f, eliminated);
                let eb = bce_pass(else_body, &mut else_f, eliminated);
                // After merge, drop facts on locals modified in either branch
                let mut mod_locs = HashSet::new();
                let mut mem_w = false;
                collect_modified_locals(&tb, &mut mod_locs, &mut mem_w);
                collect_modified_locals(&eb, &mut mod_locs, &mut mem_w);
                for l in &mod_locs {
                    facts.non_negative.remove(l);
                    facts.lt_local.retain(|&(a, b)| a != *l && b != *l);
                    facts.lt_const.remove(l);
                    facts.len_of_list.remove(l);
                }
                if mem_w {
                    facts.len_of_list.clear();
                }
                facts.proven_conds.clear();
                out.push(IrStmt::If {
                    cond,
                    then_body: tb,
                    else_body: eb,
                });
            }
            IrStmt::Loop(body) => {
                let mut mod_locs = HashSet::new();
                let mut mem_w = false;
                collect_modified_locals(&body, &mut mod_locs, &mut mem_w);

                // Preserve monotonic induction variable facts (`i >= 0`, `i < bound`) when
                // loop starts with `if i >= bound { break }` and `i` only increments by +1!
                let mut loop_facts = facts.clone();
                for l in &mod_locs {
                    loop_facts.lt_local.retain(|&(a, b)| a != *l && b != *l);
                    loop_facts.lt_const.remove(l);
                    loop_facts.len_of_list.remove(l);
                }
                if mem_w {
                    // Only keep len_of_list if body doesn't call mutating list ops (conservatively clear)
                    loop_facts.len_of_list.clear();
                }
                loop_facts.proven_conds.clear();

                // Detect standard `for i in 0..end` guard at top of loop:
                // `if i >= end { break }` where `i` was >= 0 before loop and `end` is loop-invariant!
                let mut guarded_idx = None;
                if let Some(IrStmt::If {
                    cond:
                        IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs,
                            rhs,
                        },
                    then_body,
                    else_body,
                }) = body.first()
                    && then_body.len() == 1
                    && matches!(then_body[0], IrStmt::Break)
                    && else_body.is_empty()
                    && let IrExpr::LocalGet(idx_l) = lhs.as_ref()
                {
                    // Check `idx_l` only changes via `idx_l = idx_l + 1`
                    let mono_inc = is_only_incremented_by_one(&body, *idx_l);
                    if mono_inc && facts.non_negative.contains(idx_l) {
                        loop_facts.non_negative.insert(*idx_l);
                        guarded_idx = Some(*idx_l);
                        match rhs.as_ref() {
                            IrExpr::LocalGet(end_l) if !mod_locs.contains(end_l) => {
                                loop_facts.lt_local.insert((*idx_l, *end_l));
                                // If `end_l` was `len_of_list` and list header isn't mutated in loop, restore fact!
                                if let Some(&ll) = facts.len_of_list.get(end_l)
                                    && !mod_locs.contains(&ll)
                                    && !body_mutates_list_len(&body)
                                {
                                    loop_facts.len_of_list.insert(*end_l, ll);
                                }
                            }
                            IrExpr::ConstI64(k) => {
                                loop_facts.lt_const.insert(*idx_l, *k);
                            }
                            _ => {}
                        }
                    }
                }
                for l in &mod_locs {
                    if Some(*l) != guarded_idx {
                        loop_facts.non_negative.remove(l);
                    }
                }

                let mut nb = Vec::with_capacity(body.len());
                for (i, st) in body.into_iter().enumerate() {
                    if i == 0 && guarded_idx.is_some() {
                        nb.push(st);
                    } else {
                        let mut one = bce_pass(vec![st], &mut loop_facts, eliminated);
                        nb.append(&mut one);
                    }
                }

                // Invalidate loop-modified locals after loop exit
                for l in &mod_locs {
                    facts.non_negative.remove(l);
                    facts.lt_local.retain(|&(a, b)| a != *l && b != *l);
                    facts.lt_const.remove(l);
                    facts.len_of_list.remove(l);
                }
                if mem_w {
                    facts.len_of_list.clear();
                }
                facts.proven_conds.clear();
                out.push(IrStmt::Loop(nb));
            }
            IrStmt::StoreI64 { .. }
            | IrStmt::StoreF64 { .. }
            | IrStmt::StoreI32 { .. }
            | IrStmt::StoreI16 { .. }
            | IrStmt::StoreF32 { .. }
            | IrStmt::StoreU8 { .. }
            | IrStmt::MemCopy { .. } => {
                facts.len_of_list.clear();
                facts.proven_conds.clear();
                out.push(s);
            }
            other => {
                if matches!(
                    other,
                    IrStmt::Expr(IrExpr::Call { .. } | IrExpr::CallIndirect { .. } | IrExpr::CallExtern { .. })
                ) {
                    facts.len_of_list.clear();
                    facts.proven_conds.clear();
                }
                out.push(other);
            }
        }
    }
    out
}

fn is_only_incremented_by_one(stmts: &[IrStmt], target: LocalId) -> bool {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } if *local == target => {
                let ok = matches!(
                    value,
                    IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs,
                        rhs,
                    } if matches!(lhs.as_ref(), IrExpr::LocalGet(l) if *l == target)
                        && matches!(rhs.as_ref(), IrExpr::ConstI64(1))
                );
                if !ok {
                    return false;
                }
            }
            IrStmt::If { then_body, else_body, .. } => {
                if !is_only_incremented_by_one(then_body, target)
                    || !is_only_incremented_by_one(else_body, target)
                {
                    return false;
                }
            }
            IrStmt::Loop(b) if !is_only_incremented_by_one(b, target) => return false,
            _ => {}
        }
    }
    true
}

fn body_mutates_list_len(stmts: &[IrStmt]) -> bool {
    for s in stmts {
        match s {
            IrStmt::StoreI64 { offset: 0, .. } => return true,
            IrStmt::Expr(IrExpr::Call { .. } | IrExpr::CallIndirect { .. })
            | IrStmt::SetLocal {
                value: IrExpr::Call { .. } | IrExpr::CallIndirect { .. },
                ..
            } => return true,
            IrStmt::If { then_body, else_body, .. } => {
                if body_mutates_list_len(then_body) || body_mutates_list_len(else_body) {
                    return true;
                }
            }
            IrStmt::Loop(b) if body_mutates_list_len(b) => return true,
            _ => {}
        }
    }
    false
}

fn eliminate_redundant_bounds_checks(func: &mut IrFunction) -> usize {
    let mut facts = BceFacts::default();
    let mut eliminated = 0usize;
    let body = std::mem::take(&mut func.body);
    func.body = bce_pass(body, &mut facts, &mut eliminated);
    eliminated
}

// ============================================================================
// Pass 4: Escape Analysis -> Stack Allocation (P0.1)
// ============================================================================

fn collect_alloc_candidates(stmts: &[IrStmt], in_loop: bool, counts: &mut HashMap<LocalId, (usize, Option<u32>, bool)>) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                let entry = counts.entry(*local).or_insert((0, None, false));
                entry.0 += 1;
                if in_loop {
                    entry.2 = true;
                }
                if let IrExpr::Builtin {
                    op: BuiltinOp::Alloc,
                    args,
                } = value
                    && args.len() == 1
                    && let IrExpr::ConstI64(sz) = args[0]
                    && (1..=256).contains(&sz)
                {
                    entry.1 = Some(sz as u32);
                }
            }
            IrStmt::If { then_body, else_body, .. } => {
                collect_alloc_candidates(then_body, in_loop, counts);
                collect_alloc_candidates(else_body, in_loop, counts);
            }
            IrStmt::Loop(b) => collect_alloc_candidates(b, true, counts),
            _ => {}
        }
    }
}

fn expr_mentions_any(expr: &IrExpr, set: &HashSet<LocalId>) -> bool {
    match expr {
        IrExpr::LocalGet(l) => set.contains(l),
        IrExpr::BinOp { lhs, rhs, .. } => expr_mentions_any(lhs, set) || expr_mentions_any(rhs, set),
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => expr_mentions_any(x, set),
        IrExpr::Call { args, .. } | IrExpr::CallExtern { args, .. } | IrExpr::Builtin { args, .. } => {
            args.iter().any(|a| expr_mentions_any(a, set))
        }
        IrExpr::CallIndirect { fn_idx, args, .. } => {
            expr_mentions_any(fn_idx, set) || args.iter().any(|a| expr_mentions_any(a, set))
        }
        _ => false,
    }
}

fn is_safe_ptr_expr(expr: &IrExpr, alias_set: &HashSet<LocalId>) -> bool {
    match expr {
        IrExpr::LocalGet(l) => alias_set.contains(l),
        IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs,
            rhs,
        } => {
            (is_safe_ptr_expr(lhs, alias_set) && !expr_mentions_any(rhs, alias_set))
                || (is_safe_ptr_expr(rhs, alias_set) && !expr_mentions_any(lhs, alias_set))
        }
        _ => false,
    }
}

fn expr_escapes_set(expr: &IrExpr, alias_set: &HashSet<LocalId>) -> bool {
    if !expr_mentions_any(expr, alias_set) {
        return false;
    }
    match expr {
        IrExpr::Builtin { op, args } => match op {
            BuiltinOp::LoadI64(_)
            | BuiltinOp::LoadF64(_)
            | BuiltinOp::LoadI32(_)
            | BuiltinOp::LoadU32(_)
            | BuiltinOp::LoadI16(_)
            | BuiltinOp::LoadU16(_)
            | BuiltinOp::LoadI8(_)
            | BuiltinOp::LoadF32(_)
            | BuiltinOp::LoadU8
            | BuiltinOp::StrLen => args.len() == 1 && !is_safe_ptr_expr(&args[0], alias_set),
            BuiltinOp::PrintStr | BuiltinOp::StrEq => {
                args.iter().any(|a| !is_safe_ptr_expr(a, alias_set) && expr_mentions_any(a, alias_set))
            }
            BuiltinOp::Free => args.len() != 1 || !matches!(&args[0], IrExpr::LocalGet(l) if alias_set.contains(l)),
            _ => true,
        },
        IrExpr::BinOp {
            op: IrBinOp::I64Eq | IrBinOp::I64Ne,
            lhs,
            rhs,
        } => {
            let l_is_alias = matches!(lhs.as_ref(), IrExpr::LocalGet(l) if alias_set.contains(l));
            let r_is_alias = matches!(rhs.as_ref(), IrExpr::LocalGet(l) if alias_set.contains(l));
            let l_is_zero = matches!(lhs.as_ref(), IrExpr::ConstI64(0));
            let r_is_zero = matches!(rhs.as_ref(), IrExpr::ConstI64(0));
            !((l_is_alias && r_is_zero) || (r_is_alias && l_is_zero) || (l_is_alias && r_is_alias))
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            expr_escapes_set(lhs, alias_set) || expr_escapes_set(rhs, alias_set)
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => expr_escapes_set(x, alias_set),
        IrExpr::LocalGet(_) => true, // raw value usage outside load/store/copy escapes!
        IrExpr::Call { .. } | IrExpr::CallIndirect { .. } | IrExpr::CallExtern { .. } => true,
        _ => false,
    }
}

fn stmts_escape_set(stmts: &[IrStmt], alias_set: &HashSet<LocalId>) -> bool {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                if alias_set.contains(local) {
                    // Allowed: Alloc, Copy from alias, or Zeroing
                    let ok = matches!(value, IrExpr::ConstI64(0))
                        || matches!(value, IrExpr::LocalGet(l) if alias_set.contains(l))
                        || matches!(value, IrExpr::Builtin { op: BuiltinOp::Alloc, .. });
                    if !ok {
                        return true;
                    }
                } else if expr_escapes_set(value, alias_set) {
                    return true;
                }
            }
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreI32 { ptr, value, .. }
            | IrStmt::StoreI16 { ptr, value, .. }
            | IrStmt::StoreF32 { ptr, value, .. }
            | IrStmt::StoreU8 { ptr, value } => {
                if expr_mentions_any(value, alias_set) && expr_escapes_set(value, alias_set) {
                    return true;
                }
                if expr_mentions_any(ptr, alias_set) && !is_safe_ptr_expr(ptr, alias_set) {
                    return true;
                }
            }
            IrStmt::MemCopy { dst, src, len } => {
                if (expr_mentions_any(dst, alias_set) && !is_safe_ptr_expr(dst, alias_set))
                    || (expr_mentions_any(src, alias_set) && !is_safe_ptr_expr(src, alias_set))
                    || expr_escapes_set(len, alias_set)
                {
                    return true;
                }
            }
            IrStmt::Expr(e) => {
                if expr_escapes_set(e, alias_set) {
                    return true;
                }
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if expr_escapes_set(cond, alias_set)
                    || stmts_escape_set(then_body, alias_set)
                    || stmts_escape_set(else_body, alias_set)
                {
                    return true;
                }
            }
            IrStmt::Loop(b) => {
                if stmts_escape_set(b, alias_set) {
                    return true;
                }
            }
            IrStmt::Return(Some(e)) => {
                if expr_escapes_set(e, alias_set) {
                    return true;
                }
            }
            IrStmt::TrapIfFalse { cond, .. } => {
                if expr_escapes_set(cond, alias_set) {
                    return true;
                }
            }
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue | IrStmt::SourceLine(_) => {}
        }
    }
    false
}

fn collect_direct_copies(stmts: &[IrStmt], copies: &mut Vec<(LocalId, LocalId)>, all_writes: &mut HashMap<LocalId, usize>) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                *all_writes.entry(*local).or_insert(0) += 1;
                if let IrExpr::LocalGet(src) = value {
                    copies.push((*src, *local));
                }
            }
            IrStmt::If { then_body, else_body, .. } => {
                collect_direct_copies(then_body, copies, all_writes);
                collect_direct_copies(else_body, copies, all_writes);
            }
            IrStmt::Loop(b) => collect_direct_copies(b, copies, all_writes),
            _ => {}
        }
    }
}

fn rewrite_promoted_allocs(
    stmts: Vec<IrStmt>,
    promoted: &HashMap<LocalId, u32>,
    all_promoted_aliases: &HashSet<LocalId>,
) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                if let Some(&slot_idx) = promoted.get(&local)
                    && matches!(value, IrExpr::Builtin { op: BuiltinOp::Alloc, .. })
                {
                    out.push(IrStmt::SetLocal {
                        local,
                        value: IrExpr::StackAddr(slot_idx),
                    });
                } else {
                    out.push(IrStmt::SetLocal { local, value });
                }
            }
            IrStmt::Expr(IrExpr::Builtin {
                op: BuiltinOp::Free,
                ref args,
            }) if args.len() == 1
                && matches!(&args[0], IrExpr::LocalGet(l) if all_promoted_aliases.contains(l)) =>
            {
                // Stack slot needs no heap free
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => out.push(IrStmt::If {
                cond,
                then_body: rewrite_promoted_allocs(then_body, promoted, all_promoted_aliases),
                else_body: rewrite_promoted_allocs(else_body, promoted, all_promoted_aliases),
            }),
            IrStmt::Loop(b) => out.push(IrStmt::Loop(rewrite_promoted_allocs(
                b,
                promoted,
                all_promoted_aliases,
            ))),
            other => out.push(other),
        }
    }
    out
}

fn stack_allocate_non_escaping(func: &mut IrFunction) -> usize {
    if func.name.starts_with("__ia_mvu_") || func.name.starts_with("__async_poll_") {
        return 0;
    }
    let param_ids: HashSet<LocalId> = func.params.iter().map(|p| p.id).collect();
    let mut alloc_cands = HashMap::new();
    collect_alloc_candidates(&func.body, false, &mut alloc_cands);
    let mut copies = Vec::new();
    let mut all_writes = HashMap::new();
    collect_direct_copies(&func.body, &mut copies, &mut all_writes);

    let mut promoted: HashMap<LocalId, u32> = HashMap::new();
    let mut all_aliases: HashSet<LocalId> = HashSet::new();

    let mut cand_list: Vec<(LocalId, u32, bool)> = alloc_cands
        .into_iter()
        .filter_map(|(lid, (cnt, sz_opt, in_loop))| {
            if cnt == 1 && !param_ids.contains(&lid) {
                sz_opt.map(|sz| (lid, sz, in_loop))
            } else {
                None
            }
        })
        .collect();
    cand_list.sort_by_key(|(lid, _, _)| lid.0);

    for (root, sz, _in_loop) in cand_list {
        let mut alias_set = HashSet::new();
        alias_set.insert(root);
        let mut changed = true;
        let mut bad_alias = false;
        while changed {
            changed = false;
            for &(src, dst) in &copies {
                if alias_set.contains(&src) && !alias_set.contains(&dst) {
                    if param_ids.contains(&dst)
                        || all_writes.get(&dst).copied().unwrap_or(0) > 2
                        || all_aliases.contains(&dst)
                    {
                        bad_alias = true;
                        break;
                    }
                    alias_set.insert(dst);
                    changed = true;
                }
            }
            if bad_alias {
                break;
            }
        }
        if bad_alias {
            continue;
        }
        if !stmts_escape_set(&func.body, &alias_set) {
            let aligned_sz = (sz.max(8) + 7) & !7;
            let slot_idx = func.stack_slots.len() as u32;
            func.stack_slots.push(aligned_sz);
            promoted.insert(root, slot_idx);
            all_aliases.extend(alias_set);
        }
    }

    if promoted.is_empty() {
        return 0;
    }
    let count = promoted.len();
    let body = std::mem::take(&mut func.body);
    func.body = rewrite_promoted_allocs(body, &promoted, &all_aliases);
    count
}

// ============================================================================
// Pass 5: Leak-Free Reclamation of Dynamic Heap Temporaries (P0.1)
// ============================================================================

fn collect_fresh_heap_producers(module: &IrModule) -> HashSet<FnId> {
    let mut set = HashSet::new();
    for f in &module.functions {
        if matches!(
            f.name.as_str(),
            "__ia_str_concat"
                | "__ia_str_slice"
                | "__ia_str_trim"
                | "__ia_str_replace"
                | "__ia_str_to_upper"
                | "__ia_str_to_lower"
                | "__ia_str_repeat"
                | "__ia_str_char_at"
                | "__ia_str_char_nth"
                | "__ia_str_slice_chars"
                | "__ia_i64_to_str"
                | "__ia_u64_to_str"
                | "__ia_bool_to_str"
                | "__ia_json_escape"
                | "__ia_sha256"
                | "__ia_date_format_iso"
                | "__ia_date_parts"
                | "__ia_date_parse_iso"
                | "__ia_url_encode"
                | "__ia_url_decode"
                | "__ia_url_query_get"
                | "__ia_regex_find"
                | "__ia_regex_replace"
        ) || f.name.ends_with("__to_str")
            || f.name.ends_with("__to_json")
        {
            set.insert(f.id);
        }
    }
    set
}

fn collect_non_retaining_helpers(module: &IrModule) -> HashSet<FnId> {
    let mut set = HashSet::new();
    for f in &module.functions {
        if matches!(
            f.name.as_str(),
            "__ia_str_concat"
                | "__ia_str_slice"
                | "__ia_str_trim"
                | "__ia_str_replace"
                | "__ia_str_to_upper"
                | "__ia_str_to_lower"
                | "__ia_str_repeat"
                | "__ia_str_contains"
                | "__ia_str_starts_with"
                | "__ia_str_ends_with"
                | "__ia_str_index_of"
                | "__ia_str_parse_i64"
                | "__ia_str_parse_f64"
                | "__ia_str_char_at"
                | "__ia_str_chars_len"
                | "__ia_str_char_nth"
                | "__ia_str_graphemes_len"
                | "__ia_str_slice_chars"
                | "__ia_json_escape"
                | "__ia_json_is_valid"
                | "__ia_json_get_i64"
                | "__ia_json_get_f64"
                | "__ia_json_get_bool"
                | "__ia_sha256"
                | "__ia_fnv64"
                | "__ia_date_parse_iso"
                | "__ia_url_encode"
                | "__ia_url_decode"
                | "__ia_url_query_get"
                | "__ia_regex_is_match"
                | "__ia_regex_find"
                | "__ia_regex_replace"
        ) {
            set.insert(f.id);
        }
    }
    set
}

fn is_fresh_alloc_expr(expr: &IrExpr, fresh_producers: &HashSet<FnId>) -> bool {
    match expr {
        IrExpr::Builtin {
            op: BuiltinOp::Alloc | BuiltinOp::F64ToStr,
            ..
        } => true,
        IrExpr::Call { fn_id, .. } => fresh_producers.contains(fn_id),
        _ => false,
    }
}

fn is_owned_init_or_static(expr: &IrExpr, fresh_producers: &HashSet<FnId>) -> bool {
    is_fresh_alloc_expr(expr, fresh_producers)
        || matches!(expr, IrExpr::StrConst(_) | IrExpr::ConstI64(0))
}

#[derive(Default)]
struct OwnershipScan {
    all_writes_owned: bool,
    has_fresh_write: bool,
    write_count: usize,
    in_loop_write: bool,
    returned: bool,
    escaped_other: bool,
    already_freed: bool,
}

fn scan_owned_local_expr(
    expr: &IrExpr,
    target: LocalId,
    non_retaining: &HashSet<FnId>,
    info: &mut OwnershipScan,
) {
    match expr {
        IrExpr::LocalGet(l) if *l == target => {
            info.escaped_other = true;
        }
        IrExpr::Builtin { op, args } => match op {
            BuiltinOp::Free => {
                if args.len() == 1 && matches!(&args[0], IrExpr::LocalGet(l) if *l == target) {
                    info.already_freed = true;
                } else {
                    for a in args {
                        scan_owned_local_expr(a, target, non_retaining, info);
                    }
                }
            }
            BuiltinOp::StrLen
            | BuiltinOp::StrEq
            | BuiltinOp::PrintStr
            | BuiltinOp::LoadI64(_)
            | BuiltinOp::LoadF64(_)
            | BuiltinOp::LoadI32(_)
            | BuiltinOp::LoadU32(_)
            | BuiltinOp::LoadI16(_)
            | BuiltinOp::LoadU16(_)
            | BuiltinOp::LoadI8(_)
            | BuiltinOp::LoadF32(_)
            | BuiltinOp::LoadU8 => {
                for a in args {
                    if !matches!(a, IrExpr::LocalGet(l) if *l == target)
                        && !is_target_plus_offset(a, target)
                    {
                        scan_owned_local_expr(a, target, non_retaining, info);
                    }
                }
            }
            _ => {
                for a in args {
                    scan_owned_local_expr(a, target, non_retaining, info);
                }
            }
        },
        IrExpr::Call { fn_id, args, .. } => {
            for a in args {
                if non_retaining.contains(fn_id) && matches!(a, IrExpr::LocalGet(l) if *l == target)
                {
                    continue;
                }
                scan_owned_local_expr(a, target, non_retaining, info);
            }
        }
        IrExpr::CallIndirect { fn_idx, args, .. } => {
            scan_owned_local_expr(fn_idx, target, non_retaining, info);
            for a in args {
                scan_owned_local_expr(a, target, non_retaining, info);
            }
        }
        IrExpr::CallExtern { args, .. } => {
            for a in args {
                scan_owned_local_expr(a, target, non_retaining, info);
            }
        }
        IrExpr::BinOp {
            op: IrBinOp::I64Eq | IrBinOp::I64Ne,
            lhs,
            rhs,
        } => {
            let l_is = matches!(lhs.as_ref(), IrExpr::LocalGet(l) if *l == target);
            let r_is = matches!(rhs.as_ref(), IrExpr::LocalGet(l) if *l == target);
            let l_z = matches!(lhs.as_ref(), IrExpr::ConstI64(0));
            let r_z = matches!(rhs.as_ref(), IrExpr::ConstI64(0));
            if !((l_is && r_z) || (r_is && l_z)) {
                scan_owned_local_expr(lhs, target, non_retaining, info);
                scan_owned_local_expr(rhs, target, non_retaining, info);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_owned_local_expr(lhs, target, non_retaining, info);
            scan_owned_local_expr(rhs, target, non_retaining, info);
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => {
            scan_owned_local_expr(x, target, non_retaining, info);
        }
        _ => {}
    }
}

fn is_target_plus_offset(expr: &IrExpr, target: LocalId) -> bool {
    match expr {
        IrExpr::LocalGet(l) => *l == target,
        IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs,
            rhs,
        } => is_target_plus_offset(lhs, target) && !expr_mentions_single(rhs, target),
        _ => false,
    }
}

fn expr_mentions_single(expr: &IrExpr, target: LocalId) -> bool {
    let mut s = HashSet::new();
    s.insert(target);
    expr_mentions_any(expr, &s)
}

fn scan_owned_local_stmts(
    stmts: &[IrStmt],
    target: LocalId,
    in_loop: bool,
    fresh_producers: &HashSet<FnId>,
    non_retaining: &HashSet<FnId>,
    info: &mut OwnershipScan,
) {
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } => {
                scan_owned_local_expr(value, target, non_retaining, info);
                if *local == target {
                    info.write_count += 1;
                    if in_loop {
                        info.in_loop_write = true;
                    }
                    if is_fresh_alloc_expr(value, fresh_producers) {
                        info.has_fresh_write = true;
                    }
                    if !is_owned_init_or_static(value, fresh_producers) {
                        info.all_writes_owned = false;
                    }
                }
            }
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreI32 { ptr, value, .. }
            | IrStmt::StoreI16 { ptr, value, .. }
            | IrStmt::StoreF32 { ptr, value, .. }
            | IrStmt::StoreU8 { ptr, value } => {
                if !is_target_plus_offset(ptr, target) {
                    scan_owned_local_expr(ptr, target, non_retaining, info);
                }
                scan_owned_local_expr(value, target, non_retaining, info);
            }
            IrStmt::MemCopy { dst, src, len } => {
                if !is_target_plus_offset(dst, target) {
                    scan_owned_local_expr(dst, target, non_retaining, info);
                }
                if !is_target_plus_offset(src, target) {
                    scan_owned_local_expr(src, target, non_retaining, info);
                }
                scan_owned_local_expr(len, target, non_retaining, info);
            }
            IrStmt::Expr(e) | IrStmt::TrapIfFalse { cond: e, .. } => {
                scan_owned_local_expr(e, target, non_retaining, info);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                scan_owned_local_expr(cond, target, non_retaining, info);
                scan_owned_local_stmts(then_body, target, in_loop, fresh_producers, non_retaining, info);
                scan_owned_local_stmts(else_body, target, in_loop, fresh_producers, non_retaining, info);
            }
            IrStmt::Loop(b) => {
                scan_owned_local_stmts(b, target, true, fresh_producers, non_retaining, info);
            }
            IrStmt::Return(Some(e)) => {
                if matches!(e, IrExpr::LocalGet(l) if *l == target) {
                    info.returned = true;
                } else {
                    scan_owned_local_expr(e, target, non_retaining, info);
                }
            }
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue | IrStmt::SourceLine(_) => {}
        }
    }
}

fn rewrite_reclaim_stmts(
    stmts: Vec<IrStmt>,
    free_on_overwrite: &HashSet<LocalId>,
    free_on_return: &[LocalId],
    locals: &mut Vec<IrLocal>,
    next_local: &mut u32,
) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::SetLocal { local, value } if free_on_overwrite.contains(&local) => {
                let tmp = LocalId(*next_local);
                *next_local += 1;
                locals.push(IrLocal {
                    id: tmp,
                    name: "__reclaim_tmp".into(),
                    ty: IrType::I64,
                });
                out.push(IrStmt::SetLocal { local: tmp, value });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::BitAnd,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Ne,
                            lhs: Box::new(IrExpr::LocalGet(local)),
                            rhs: Box::new(IrExpr::ConstI64(0)),
                        }),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Ne,
                            lhs: Box::new(IrExpr::LocalGet(local)),
                            rhs: Box::new(IrExpr::LocalGet(tmp)),
                        }),
                    },
                    then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::Free,
                        args: vec![IrExpr::LocalGet(local)],
                    })],
                    else_body: vec![],
                });
                out.push(IrStmt::SetLocal {
                    local,
                    value: IrExpr::LocalGet(tmp),
                });
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => out.push(IrStmt::If {
                cond,
                then_body: rewrite_reclaim_stmts(then_body, free_on_overwrite, free_on_return, locals, next_local),
                else_body: rewrite_reclaim_stmts(else_body, free_on_overwrite, free_on_return, locals, next_local),
            }),
            IrStmt::Loop(b) => out.push(IrStmt::Loop(rewrite_reclaim_stmts(
                b,
                free_on_overwrite,
                free_on_return,
                locals,
                next_local,
            ))),
            IrStmt::Return(val) => {
                if !free_on_return.is_empty() {
                    let ret_tmp = val.map(|v| {
                        let t = LocalId(*next_local);
                        *next_local += 1;
                        let rty = match &v {
                            IrExpr::ConstF64(_) | IrExpr::NegF64(_) => IrType::F64,
                            IrExpr::LocalGet(l) => locals
                                .iter()
                                .find(|x| x.id == *l)
                                .map(|x| x.ty)
                                .unwrap_or(IrType::I64),
                            IrExpr::Call { ret_ty, .. }
                            | IrExpr::CallIndirect { ret_ty, .. }
                            | IrExpr::CallExtern { ret_ty, .. } => {
                                if *ret_ty == IrType::F64 { IrType::F64 } else { IrType::I64 }
                            }
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadF64(_)
                                    | BuiltinOp::I64ToF64
                                    | BuiltinOp::MathAbs
                                    | BuiltinOp::MathSqrt
                                    | BuiltinOp::MathFloor
                                    | BuiltinOp::MathCeil
                                    | BuiltinOp::MathSin
                                    | BuiltinOp::MathCos
                                    | BuiltinOp::MathTan
                                    | BuiltinOp::MathPow
                                    | BuiltinOp::MathLog
                                    | BuiltinOp::MathExp,
                                ..
                            } => IrType::F64,
                            _ => IrType::I64,
                        };
                        locals.push(IrLocal {
                            id: t,
                            name: "__reclaim_ret".into(),
                            ty: rty,
                        });
                        out.push(IrStmt::SetLocal { local: t, value: v });
                        t
                    });
                    for &lid in free_on_return {
                        out.push(IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Ne,
                                lhs: Box::new(IrExpr::LocalGet(lid)),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: vec![
                                IrStmt::Expr(IrExpr::Builtin {
                                    op: BuiltinOp::Free,
                                    args: vec![IrExpr::LocalGet(lid)],
                                }),
                                IrStmt::SetLocal {
                                    local: lid,
                                    value: IrExpr::ConstI64(0),
                                },
                            ],
                            else_body: vec![],
                        });
                    }
                    out.push(IrStmt::Return(ret_tmp.map(IrExpr::LocalGet)));
                } else {
                    out.push(IrStmt::Return(val));
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn reclaim_heap_temporaries(
    func: &mut IrFunction,
    fresh_producers: &HashSet<FnId>,
    non_retaining: &HashSet<FnId>,
) -> usize {
    let mut free_on_overwrite = HashSet::new();
    let mut free_on_return = Vec::new();
    let local_ids: Vec<LocalId> = func
        .locals
        .iter()
        .filter(|l| l.ty == IrType::I64)
        .map(|l| l.id)
        .collect();

    for lid in local_ids {
        let mut info = OwnershipScan {
            all_writes_owned: true,
            ..Default::default()
        };
        scan_owned_local_stmts(&func.body, lid, false, fresh_producers, non_retaining, &mut info);
        if info.all_writes_owned
            && info.has_fresh_write
            && !info.escaped_other
            && !info.already_freed
        {
            if info.write_count > 1 || info.in_loop_write {
                free_on_overwrite.insert(lid);
            }
            if !info.returned {
                free_on_return.push(lid);
            }
        }
    }

    let reclaimed = free_on_overwrite.len().max(free_on_return.len());
    if reclaimed == 0 {
        return 0;
    }
    let mut next_local = (func.params.len() + func.locals.len()) as u32;
    let body = std::mem::take(&mut func.body);
    func.body = rewrite_reclaim_stmts(
        body,
        &free_on_overwrite,
        &free_on_return,
        &mut func.locals,
        &mut next_local,
    );
    reclaimed
}

// ============================================================================
// Pass 6: Dead Function Elimination
// ============================================================================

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
            | IrStmt::StoreI32 { ptr, value, .. }
            | IrStmt::StoreI16 { ptr, value, .. }
            | IrStmt::StoreF32 { ptr, value, .. }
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
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue | IrStmt::SourceLine(_) => {}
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
            IrStmt::StoreI64 { ptr, value, .. }
            | IrStmt::StoreF64 { ptr, value, .. }
            | IrStmt::StoreI32 { ptr, value, .. }
            | IrStmt::StoreI16 { ptr, value, .. }
            | IrStmt::StoreF32 { ptr, value, .. } => {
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
            IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue | IrStmt::SourceLine(_) => {}
        }
    }
}

fn eliminate_unreachable_functions(module: &mut IrModule) -> usize {
    let total = module.functions.len();
    if total == 0 {
        return 0;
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
        return 0;
    }
    let removed = total - seen.len();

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
    removed
}
