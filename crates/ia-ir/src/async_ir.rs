//! State-machine compiler for `async fn`, `await`, `Future<T>`, `block_on`, and `async_join`.
//!
//! Every `async fn foo(args...) -> R` compiles into TWO backend-agnostic `TypedIR` functions:
//! 1. `foo(args...) -> Future<R>`: allocates a state frame `{ state @ 0, poll_fn_idx @ 8,
//!    result @ 16, sub_fut @ 24, locals... @ 32+ }`, initializes `state = 0` and parameter slots,
//!    and returns the frame pointer.
//! 2. `__async_poll_foo(frame: i64) -> i64`: registered in `fn_table`, reloads saved locals,
//!    dispatches on `state`, polls suspended sub-futures via `CallIndirect`, saves locals &
//!    returns `0` (`Pending`) on suspension, or writes `result` @ 16, sets `state = -1`, and
//!    returns `1` (`Ready`) on completion.

use crate::{
    BuiltinOp, FnBuilder, IrBinOp, IrExpr, IrFunction, IrLocal, IrStmt, IrType, LocalId,
    Lowerer,
};
use ia_ast::*;
use ia_typeck::Ty;
use std::collections::HashMap;

/// Maximum number of locals/temps persisted in an async frame (all poll locals are saved).
const FRAME_HEADER_BYTES: i32 = 32;

fn eq_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64Eq,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn ne_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64Ne,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

/// Returns true if an expression tree contains any `ExprKind::Await`.
fn expr_has_await(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Await(_) => true,
        ExprKind::Binary { left, right, .. } | ExprKind::Range { start: left, end: right, .. } => {
            expr_has_await(left) || expr_has_await(right)
        }
        ExprKind::Unary { operand, .. }
        | ExprKind::Ok(operand)
        | ExprKind::Err(operand)
        | ExprKind::Some(operand)
        | ExprKind::Try(operand)
        | ExprKind::Field { target: operand, .. }
        | ExprKind::TupleIndex { target: operand, .. }
        | ExprKind::ArrayRepeat { value: operand, .. } => expr_has_await(operand),
        ExprKind::Call { callee, args, .. } => {
            expr_has_await(callee) || args.iter().any(expr_has_await)
        }
        ExprKind::Index { target, index } => expr_has_await(target) || expr_has_await(index),
        ExprKind::StructLit { fields, .. } => fields.iter().any(|(_, v)| expr_has_await(v)),
        ExprKind::EnumLit { args, .. } | ExprKind::ListLit(args) | ExprKind::TupleLit(args) => {
            args.iter().any(expr_has_await)
        }
        ExprKind::FormatStr(parts) => parts.iter().any(|p| match p {
            FormatPart::Literal(_) => false,
            FormatPart::Expr(x) | FormatPart::FormattedExpr(x, _) => expr_has_await(x),
        }),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_has_await(cond)
                || block_has_await(then_branch)
                || else_branch.as_deref().is_some_and(expr_has_await)
        }
        ExprKind::IfLet {
            value,
            then_branch,
            else_branch,
            ..
        } => {
            expr_has_await(value)
                || block_has_await(then_branch)
                || else_branch.as_deref().is_some_and(expr_has_await)
        }
        ExprKind::Match { scrutinee, arms } => {
            expr_has_await(scrutinee)
                || arms
                    .iter()
                    .any(|a| a.guard.as_ref().is_some_and(expr_has_await) || expr_has_await(&a.body))
        }
        ExprKind::Block(b) => block_has_await(b),
        _ => false,
    }
}

fn stmt_has_await(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Let { value, .. } | StmtKind::LetTuple { value, .. } => expr_has_await(value),
        StmtKind::Assign { target, value } => expr_has_await(target) || expr_has_await(value),
        StmtKind::Return(Some(e)) | StmtKind::Expr(e) | StmtKind::Assert { cond: e, .. } => {
            expr_has_await(e)
        }
        StmtKind::While { cond, body } => expr_has_await(cond) || block_has_await(body),
        StmtKind::WhileLet { value, body, .. } => expr_has_await(value) || block_has_await(body),
        StmtKind::For { iter, body, .. } => expr_has_await(iter) || block_has_await(body),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
    }
}

fn block_has_await(b: &Block) -> bool {
    b.stmts.iter().any(stmt_has_await) || b.tail_expr.as_deref().is_some_and(expr_has_await)
}

/// Linearized state-machine CFG node for an `async fn` body.
struct StateBlock {
    id: i64,
    stmts: Vec<IrStmt>,
    term: StateTerm,
}

enum StateTerm {
    /// Jump unconditionally to `next_state` inside the poll dispatch loop.
    Goto(i64),
    /// Branch on `cond` to `then_state` or `else_state`.
    Branch {
        cond: IrExpr,
        then_state: i64,
        else_state: i64,
    },
    /// Suspend waiting for `sub_fut_local` to complete; once Ready, store its result
    /// into `result_local` (with `result_ty`) and continue at `resume_state`.
    Await {
        sub_fut_local: LocalId,
        result_local: Option<LocalId>,
        result_ty: Ty,
        resume_state: i64,
    },
    /// Complete the future with optional value (stores into frame+16, sets state=-1, returns 1).
    Complete(Option<IrExpr>),
}

struct AsyncSmBuilder<'a, 'b> {
    fb: FnBuilder<'a, 'b>,
    states: Vec<StateBlock>,
    cur_state: i64,
    cur_stmts: Vec<IrStmt>,
    next_state_id: i64,
    inner_ret_ty: Ty,
    loop_targets: Vec<(i64, i64)>, // (continue_state, break_state)
}

impl<'a, 'b> AsyncSmBuilder<'a, 'b> {
    fn alloc_state(&mut self) -> i64 {
        let id = self.next_state_id;
        self.next_state_id += 1;
        id
    }

    fn seal_state(&mut self, term: StateTerm) {
        let stmts = std::mem::take(&mut self.cur_stmts);
        self.states.push(StateBlock {
            id: self.cur_state,
            stmts,
            term,
        });
    }

    fn switch_to(&mut self, state_id: i64) {
        self.cur_state = state_id;
    }

    /// Lower an expression that may contain `await`, suspending & creating states as needed.
    fn lower_async_expr(&mut self, expr: &Expr) -> IrExpr {
        if !expr_has_await(expr) {
            let mut tmp = Vec::new();
            let v = self.fb.lower_expr(expr, &mut tmp);
            self.cur_stmts.extend(tmp);
            return v;
        }
        let ty = self.fb.expr_ty(expr);
        match &expr.kind {
            ExprKind::Await(sub_expr) => {
                let fut_val = self.lower_async_expr(sub_expr);
                let sub_loc = self.fb.alloc_local("__aw_fut", IrType::I64);
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: sub_loc,
                    value: fut_val,
                });
                let res_loc = if ty == Ty::Unit {
                    None
                } else {
                    Some(self.fb.alloc_local("__aw_res", IrType::slot_type(&ty)))
                };
                let resume = self.alloc_state();
                self.seal_state(StateTerm::Await {
                    sub_fut_local: sub_loc,
                    result_local: res_loc,
                    result_ty: ty,
                    resume_state: resume,
                });
                self.switch_to(resume);
                res_loc.map(IrExpr::LocalGet).unwrap_or(IrExpr::ConstI64(0))
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.fb.expr_ty(left);
                let lv = self.lower_async_expr(left);
                let lloc = self.fb.alloc_local("__aw_l", IrType::slot_type(&lt));
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: lloc,
                    value: lv,
                });
                let rv = self.lower_async_expr(right);
                let rloc = self.fb.alloc_local("__aw_r", IrType::slot_type(&self.fb.expr_ty(right)));
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: rloc,
                    value: rv,
                });
                let mut tmp = Vec::new();
                let res = self.fb.lower_binary_values(
                    *op,
                    &lt,
                    IrExpr::LocalGet(lloc),
                    IrExpr::LocalGet(rloc),
                    &mut tmp,
                );
                self.cur_stmts.extend(tmp);
                res
            }
            ExprKind::Unary { op, operand } => {
                let ot = self.fb.expr_ty(operand);
                let ov = self.lower_async_expr(operand);
                match (op, ot) {
                    (UnaryOp::Neg, Ty::F64) => IrExpr::NegF64(Box::new(ov)),
                    (UnaryOp::Neg, _) => IrExpr::NegI64(Box::new(ov)),
                    (UnaryOp::Not, _) => IrExpr::BoolNot(Box::new(ov)),
                }
            }
            ExprKind::Block(b) => self
                .lower_async_block(b)
                .unwrap_or(IrExpr::ConstI64(0)),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let cv = self.lower_async_expr(cond);
                let res_loc = if ty == Ty::Unit {
                    None
                } else {
                    Some(self.fb.alloc_local("__aw_if", IrType::slot_type(&ty)))
                };
                let then_s = self.alloc_state();
                let else_s = self.alloc_state();
                let merge_s = self.alloc_state();
                self.seal_state(StateTerm::Branch {
                    cond: cv,
                    then_state: then_s,
                    else_state: else_s,
                });

                self.switch_to(then_s);
                if let Some(tv) = self.lower_async_block(then_branch)
                    && let Some(rl) = res_loc
                {
                    self.cur_stmts.push(IrStmt::SetLocal {
                        local: rl,
                        value: tv,
                    });
                }
                self.seal_state(StateTerm::Goto(merge_s));

                self.switch_to(else_s);
                if let Some(el) = else_branch {
                    let ev = self.lower_async_expr(el);
                    if let Some(rl) = res_loc {
                        self.cur_stmts.push(IrStmt::SetLocal {
                            local: rl,
                            value: ev,
                        });
                    }
                }
                self.seal_state(StateTerm::Goto(merge_s));

                self.switch_to(merge_s);
                res_loc.map(IrExpr::LocalGet).unwrap_or(IrExpr::ConstI64(0))
            }
            ExprKind::Ok(inner) | ExprKind::Some(inner) => {
                let it = self.fb.expr_ty(inner);
                let iv = self.lower_async_expr(inner);
                let mut tmp = Vec::new();
                let v = self.fb.alloc_tagged_1(0, &it, iv, &mut tmp);
                self.cur_stmts.extend(tmp);
                v
            }
            ExprKind::Err(inner) => {
                let it = self.fb.expr_ty(inner);
                let iv = self.lower_async_expr(inner);
                let mut tmp = Vec::new();
                let v = self.fb.alloc_tagged_1(1, &it, iv, &mut tmp);
                self.cur_stmts.extend(tmp);
                v
            }
            ExprKind::TupleLit(items) => {
                let mut vals = Vec::with_capacity(items.len());
                for it in items {
                    let it_ty = self.fb.expr_ty(it);
                    let v = self.lower_async_expr(it);
                    let loc = self.fb.alloc_local("__aw_ti", IrType::slot_type(&it_ty));
                    self.cur_stmts.push(IrStmt::SetLocal { local: loc, value: v });
                    vals.push((loc, it_ty));
                }
                let ptr = self.fb.alloc_local("__aw_tup", IrType::I64);
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64((vals.len().max(1) * 8) as i64)],
                    },
                });
                for (i, (loc, it_ty)) in vals.into_iter().enumerate() {
                    if IrType::slot_type(&it_ty) == IrType::F64 {
                        self.cur_stmts.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: (i * 8) as i32,
                            value: IrExpr::LocalGet(loc),
                        });
                    } else {
                        self.cur_stmts.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: (i * 8) as i32,
                            value: IrExpr::LocalGet(loc),
                        });
                    }
                }
                IrExpr::LocalGet(ptr)
            }
            _ => {
                let mut tmp = Vec::new();
                let v = self.fb.lower_expr(expr, &mut tmp);
                self.cur_stmts.extend(tmp);
                v
            }
        }
    }

    fn lower_async_block(&mut self, block: &Block) -> Option<IrExpr> {
        self.fb.push_scope();
        for stmt in &block.stmts {
            self.lower_async_stmt(stmt, block);
        }
        let res = block.tail_expr.as_ref().map(|e| self.lower_async_expr(e));
        self.fb.pop_scope();
        res
    }

    fn lower_async_stmt(&mut self, stmt: &Stmt, enclosing: &Block) {
        if !stmt_has_await(stmt) && !matches!(stmt.kind, StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue) {
            let mut tmp = Vec::new();
            self.fb.lower_stmt_in_block(stmt, enclosing, &mut tmp);
            self.cur_stmts.extend(tmp);
            return;
        }
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                let ty = self.fb.expr_ty(value);
                let val = self.lower_async_expr(value);
                let lid = self.fb.alloc_local(name, IrType::slot_type(&ty));
                self.fb.bind_var(name.clone(), lid, ty);
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: lid,
                    value: val,
                });
            }
            StmtKind::LetTuple { bindings, value, .. } => {
                let tup_ty = self.fb.expr_ty(value);
                let val = self.lower_async_expr(value);
                let tup_loc = self.fb.alloc_local("__aw_ltup", IrType::I64);
                self.cur_stmts.push(IrStmt::SetLocal {
                    local: tup_loc,
                    value: val,
                });
                let elem_tys = match tup_ty {
                    Ty::Tuple(ts) => ts,
                    _ => Vec::new(),
                };
                for (i, (_, bname)) in bindings.iter().enumerate() {
                    if bname != "_" {
                        let ety = elem_tys.get(i).cloned().unwrap_or(Ty::I64);
                        let bl = self.fb.alloc_local(bname, IrType::slot_type(&ety));
                        self.fb.bind_var(bname.clone(), bl, ety.clone());
                        let load_op = if IrType::slot_type(&ety) == IrType::F64 {
                            BuiltinOp::LoadF64((i * 8) as i32)
                        } else {
                            BuiltinOp::LoadI64((i * 8) as i32)
                        };
                        self.cur_stmts.push(IrStmt::SetLocal {
                            local: bl,
                            value: IrExpr::Builtin {
                                op: load_op,
                                args: vec![IrExpr::LocalGet(tup_loc)],
                            },
                        });
                    }
                }
            }
            StmtKind::Assign { target, value } => {
                let val = self.lower_async_expr(value);
                if let ExprKind::Ident(name) = &target.kind
                    && let Some((lid, _)) = self.fb.lookup_var(name)
                {
                    self.cur_stmts.push(IrStmt::SetLocal {
                        local: lid,
                        value: val,
                    });
                }
            }
            StmtKind::Return(opt_e) => {
                let val = opt_e.as_ref().map(|e| self.lower_async_expr(e));
                self.seal_state(StateTerm::Complete(val));
                let dead = self.alloc_state();
                self.switch_to(dead);
            }
            StmtKind::While { cond, body } => {
                let head_s = self.alloc_state();
                let body_s = self.alloc_state();
                let exit_s = self.alloc_state();
                self.seal_state(StateTerm::Goto(head_s));

                self.switch_to(head_s);
                let cv = self.lower_async_expr(cond);
                self.seal_state(StateTerm::Branch {
                    cond: cv,
                    then_state: body_s,
                    else_state: exit_s,
                });

                self.switch_to(body_s);
                self.loop_targets.push((head_s, exit_s));
                self.lower_async_block(body);
                self.loop_targets.pop();
                self.seal_state(StateTerm::Goto(head_s));

                self.switch_to(exit_s);
            }
            StmtKind::For { var, iter, body } => {
                if let ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } = &iter.kind
                {
                    let sv = self.lower_async_expr(start);
                    let ev = self.lower_async_expr(end);
                    let var_loc = self.fb.alloc_local(var, IrType::I64);
                    let end_loc = self.fb.alloc_local("__aw_fend", IrType::I64);
                    self.cur_stmts.push(IrStmt::SetLocal {
                        local: var_loc,
                        value: sv,
                    });
                    self.cur_stmts.push(IrStmt::SetLocal {
                        local: end_loc,
                        value: ev,
                    });
                    let head_s = self.alloc_state();
                    let body_s = self.alloc_state();
                    let step_s = self.alloc_state();
                    let exit_s = self.alloc_state();
                    self.seal_state(StateTerm::Goto(head_s));

                    self.switch_to(head_s);
                    let cond = IrExpr::BinOp {
                        op: if *inclusive {
                            IrBinOp::I64SLe
                        } else {
                            IrBinOp::I64SLt
                        },
                        lhs: Box::new(IrExpr::LocalGet(var_loc)),
                        rhs: Box::new(IrExpr::LocalGet(end_loc)),
                    };
                    self.seal_state(StateTerm::Branch {
                        cond,
                        then_state: body_s,
                        else_state: exit_s,
                    });

                    self.switch_to(body_s);
                    self.fb.push_scope();
                    self.fb.bind_var(var.clone(), var_loc, Ty::I64);
                    self.loop_targets.push((step_s, exit_s));
                    self.lower_async_block(body);
                    self.loop_targets.pop();
                    self.fb.pop_scope();
                    self.seal_state(StateTerm::Goto(step_s));

                    self.switch_to(step_s);
                    self.cur_stmts.push(IrStmt::SetLocal {
                        local: var_loc,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(var_loc)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    });
                    self.seal_state(StateTerm::Goto(head_s));

                    self.switch_to(exit_s);
                } else {
                    let mut tmp = Vec::new();
                    self.fb.lower_stmt_in_block(stmt, enclosing, &mut tmp);
                    self.cur_stmts.extend(tmp);
                }
            }
            StmtKind::Break => {
                if let Some(&(_, exit_s)) = self.loop_targets.last() {
                    self.seal_state(StateTerm::Goto(exit_s));
                    let dead = self.alloc_state();
                    self.switch_to(dead);
                }
            }
            StmtKind::Continue => {
                if let Some(&(cont_s, _)) = self.loop_targets.last() {
                    self.seal_state(StateTerm::Goto(cont_s));
                    let dead = self.alloc_state();
                    self.switch_to(dead);
                }
            }
            StmtKind::Expr(e) => {
                let _ = self.lower_async_expr(e);
            }
            StmtKind::Assert { cond, message } => {
                let c = self.lower_async_expr(cond);
                let text = message
                    .clone()
                    .unwrap_or_else(|| format!("assertion failed at line {}", stmt.span.line));
                let msg = self.fb.lowerer.intern_str(&text);
                self.cur_stmts.push(IrStmt::TrapIfFalse { cond: c, msg });
            }
            StmtKind::WhileLet { .. } => {
                let mut tmp = Vec::new();
                self.fb.lower_stmt_in_block(stmt, enclosing, &mut tmp);
                self.cur_stmts.extend(tmp);
            }
        }
    }
}

impl<'a> Lowerer<'a> {
    /// Lower an `async fn` into constructor `f.name(...) -> Future<R>` + state-machine `__async_poll_<name>(frame) -> i64`.
    pub(crate) fn lower_async_fn(&mut self, f: &FnDecl) -> IrFunction {
        let fid = self.fn_ids[&f.name];
        let sig = self.checked.functions[&f.name].clone();
        let inner_ret = match &sig.ret {
            Ty::Future(t) => t.as_ref().clone(),
            other => other.clone(),
        };

        // Reserve LocalId(0) in poll fn for `frame: i64`, LocalId(1) for `__cur_state: i64`,
        // LocalId(2) for `__poll_res: i64`, followed by params 3..3+P and user/temp locals!
        let frame_loc = LocalId(0);
        let cur_state_loc = LocalId(1);
        let poll_res_loc = LocalId(2);
        let mut poll_locals = vec![
            IrLocal {
                id: cur_state_loc,
                name: "__cur_state".into(),
                ty: IrType::I64,
            },
            IrLocal {
                id: poll_res_loc,
                name: "__poll_res".into(),
                ty: IrType::I64,
            },
        ];

        let mut scope = HashMap::new();
        let mut param_slot_locals = Vec::with_capacity(sig.params.len());
        let mut next_loc = 3u32;
        for (pname, pty) in &sig.params {
            let lid = LocalId(next_loc);
            next_loc += 1;
            let ir_ty = IrType::slot_type(pty);
            poll_locals.push(IrLocal {
                id: lid,
                name: pname.clone(),
                ty: ir_ty,
            });
            scope.insert(pname.clone(), (lid, pty.clone()));
            param_slot_locals.push((lid, ir_ty));
        }

        let fb = FnBuilder {
            lowerer: self,
            fn_name: f.name.clone(),
            locals: poll_locals,
            scopes: vec![scope],
            scope_drops: vec![Vec::new()],
            loop_scope_depths: Vec::new(),
            next_local: next_loc,
            ret_ty: inner_ret.clone(),
            ensures: Vec::new(),
            in_ensures: false,
        };

        let mut sm = AsyncSmBuilder {
            fb,
            states: Vec::new(),
            cur_state: 0,
            cur_stmts: Vec::new(),
            next_state_id: 1,
            inner_ret_ty: inner_ret.clone(),
            loop_targets: Vec::new(),
        };

        // Emit precondition checks in state 0
        for c in &f.contracts {
            if let Contract::Requires { expr, span } = c {
                let mut tmp = Vec::new();
                let cond = sm.fb.lower_expr(expr, &mut tmp);
                sm.cur_stmts.extend(tmp);
                let msg = sm.fb.lowerer.intern_str(&format!(
                    "precondition failed in `{}` (line {})",
                    f.name, span.line
                ));
                sm.cur_stmts.push(IrStmt::TrapIfFalse { cond, msg });
            }
        }

        let tail = sm.lower_async_block(&f.body);
        if sm.inner_ret_ty == Ty::Unit {
            sm.seal_state(StateTerm::Complete(None));
        } else {
            sm.seal_state(StateTerm::Complete(tail));
        }

        // Collect all locals to persist across suspension (indices 3..next_local)
        let saved_locals: Vec<(LocalId, IrType)> = sm
            .fb
            .locals
            .iter()
            .filter(|l| l.id.0 >= 3)
            .map(|l| (l.id, l.ty))
            .collect();
        let frame_bytes = (FRAME_HEADER_BYTES as usize + saved_locals.len() * 8) as i64;

        let emit_save_locals = |dst: &mut Vec<IrStmt>| {
            for (slot_idx, &(lid, lty)) in saved_locals.iter().enumerate() {
                let off = FRAME_HEADER_BYTES + (slot_idx as i32) * 8;
                if lty == IrType::F64 {
                    dst.push(IrStmt::StoreF64 {
                        ptr: IrExpr::LocalGet(frame_loc),
                        offset: off,
                        value: IrExpr::LocalGet(lid),
                    });
                } else {
                    dst.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(frame_loc),
                        offset: off,
                        value: IrExpr::LocalGet(lid),
                    });
                }
            }
        };

        let mut poll_body = Vec::new();
        // Reload all saved locals from frame
        for (slot_idx, &(lid, lty)) in saved_locals.iter().enumerate() {
            let off = FRAME_HEADER_BYTES + (slot_idx as i32) * 8;
            let op = if lty == IrType::F64 {
                BuiltinOp::LoadF64(off)
            } else {
                BuiltinOp::LoadI64(off)
            };
            poll_body.push(IrStmt::SetLocal {
                local: lid,
                value: IrExpr::Builtin {
                    op,
                    args: vec![IrExpr::LocalGet(frame_loc)],
                },
            });
        }
        poll_body.push(IrStmt::SetLocal {
            local: cur_state_loc,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(frame_loc)],
            },
        });

        // Build state dispatch loop
        let mut loop_body = Vec::new();
        // Completed check: if cur_state < 0 -> Ready(1)
        loop_body.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(cur_state_loc)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::Return(Some(IrExpr::ConstI64(1)))],
            else_body: vec![],
        });

        let mut await_wait_states: Vec<(i64, Option<LocalId>, Ty, i64)> = Vec::new();
        let mut next_wait_id = sm.next_state_id;

        for st in sm.states {
            let mut block_body = st.stmts;
            match st.term {
                StateTerm::Goto(nxt) => {
                    block_body.push(IrStmt::SetLocal {
                        local: cur_state_loc,
                        value: IrExpr::ConstI64(nxt),
                    });
                    block_body.push(IrStmt::Continue);
                }
                StateTerm::Branch {
                    cond,
                    then_state,
                    else_state,
                } => {
                    block_body.push(IrStmt::If {
                        cond,
                        then_body: vec![IrStmt::SetLocal {
                            local: cur_state_loc,
                            value: IrExpr::ConstI64(then_state),
                        }],
                        else_body: vec![IrStmt::SetLocal {
                            local: cur_state_loc,
                            value: IrExpr::ConstI64(else_state),
                        }],
                    });
                    block_body.push(IrStmt::Continue);
                }
                StateTerm::Await {
                    sub_fut_local,
                    result_local,
                    result_ty,
                    resume_state,
                } => {
                    let wait_id = next_wait_id;
                    next_wait_id += 1;
                    // Store sub_fut into frame+24, advance to wait_id
                    block_body.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(frame_loc),
                        offset: 24,
                        value: IrExpr::LocalGet(sub_fut_local),
                    });
                    block_body.push(IrStmt::SetLocal {
                        local: cur_state_loc,
                        value: IrExpr::ConstI64(wait_id),
                    });
                    block_body.push(IrStmt::Continue);
                    await_wait_states.push((wait_id, result_local, result_ty, resume_state));
                }
                StateTerm::Complete(opt_val) => {
                    if let Some(val) = opt_val
                        && sm.inner_ret_ty != Ty::Unit
                    {
                        if IrType::slot_type(&sm.inner_ret_ty) == IrType::F64 {
                            block_body.push(IrStmt::StoreF64 {
                                ptr: IrExpr::LocalGet(frame_loc),
                                offset: 16,
                                value: val,
                            });
                        } else {
                            block_body.push(IrStmt::StoreI64 {
                                ptr: IrExpr::LocalGet(frame_loc),
                                offset: 16,
                                value: val,
                            });
                        }
                    }
                    block_body.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(frame_loc),
                        offset: 0,
                        value: IrExpr::ConstI64(-1),
                    });
                    block_body.push(IrStmt::Return(Some(IrExpr::ConstI64(1))));
                }
            }
            loop_body.push(IrStmt::If {
                cond: eq_i64(IrExpr::LocalGet(cur_state_loc), IrExpr::ConstI64(st.id)),
                then_body: block_body,
                else_body: vec![],
            });
        }

        // Emit poll-wait states for each await boundary
        let sub_tmp = sm.fb.alloc_local("__sub_f", IrType::I64);
        for (wait_id, result_local, result_ty, resume_state) in await_wait_states {
            let mut wait_body = vec![
                IrStmt::SetLocal {
                    local: sub_tmp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(24),
                        args: vec![IrExpr::LocalGet(frame_loc)],
                    },
                },
                IrStmt::SetLocal {
                    local: poll_res_loc,
                    value: IrExpr::CallIndirect {
                        fn_idx: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(8),
                            args: vec![IrExpr::LocalGet(sub_tmp)],
                        }),
                        args: vec![IrExpr::LocalGet(sub_tmp)],
                        param_tys: vec![IrType::I64],
                        ret_ty: IrType::I64,
                    },
                },
            ];
            let mut suspend_b = Vec::new();
            suspend_b.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(frame_loc),
                offset: 0,
                value: IrExpr::ConstI64(wait_id),
            });
            emit_save_locals(&mut suspend_b);
            suspend_b.push(IrStmt::Return(Some(IrExpr::ConstI64(0))));

            let mut ready_b = Vec::new();
            if let Some(rl) = result_local {
                let load_op = if IrType::slot_type(&result_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(16)
                } else {
                    BuiltinOp::LoadI64(16)
                };
                ready_b.push(IrStmt::SetLocal {
                    local: rl,
                    value: IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(sub_tmp)],
                    },
                });
            }
            ready_b.push(IrStmt::Expr(IrExpr::Builtin {
                op: BuiltinOp::Free,
                args: vec![IrExpr::LocalGet(sub_tmp)],
            }));
            ready_b.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(frame_loc),
                offset: 24,
                value: IrExpr::ConstI64(0),
            });
            ready_b.push(IrStmt::SetLocal {
                local: cur_state_loc,
                value: IrExpr::ConstI64(resume_state),
            });
            ready_b.push(IrStmt::Continue);

            wait_body.push(IrStmt::If {
                cond: eq_i64(IrExpr::LocalGet(poll_res_loc), IrExpr::ConstI64(0)),
                then_body: suspend_b,
                else_body: ready_b,
            });

            loop_body.push(IrStmt::If {
                cond: eq_i64(IrExpr::LocalGet(cur_state_loc), IrExpr::ConstI64(wait_id)),
                then_body: wait_body,
                else_body: vec![],
            });
        }

        loop_body.push(IrStmt::Return(Some(IrExpr::ConstI64(1))));
        poll_body.push(IrStmt::Loop(loop_body));

        let poll_locals_final = sm.fb.locals;
        let poll_fid = self.alloc_extra_fn_id();
        let poll_table_idx = self.register_fn_table(poll_fid);
        self.extra_functions.push(IrFunction {
            id: poll_fid,
            name: format!("__async_poll_{}", f.name),
            exported: false,
            params: vec![IrLocal {
                id: frame_loc,
                name: "frame".into(),
                ty: IrType::I64,
            }],
            locals: poll_locals_final,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: f.span.line,
            source_col: f.span.col,
            ret_ty: IrType::I64,
            body: poll_body,
        });

        // Build constructor function `f.name(params...) -> Future<R>`
        let mut ctor_params = Vec::with_capacity(sig.params.len());
        for (i, (pname, pty)) in sig.params.iter().enumerate() {
            ctor_params.push(IrLocal {
                id: LocalId(i as u32),
                name: pname.clone(),
                ty: IrType::slot_type(pty),
            });
        }
        let ctor_frame = LocalId(ctor_params.len() as u32);
        let mut ctor_body = vec![
            IrStmt::SetLocal {
                local: ctor_frame,
                value: IrExpr::Builtin {
                    op: BuiltinOp::Alloc,
                    args: vec![IrExpr::ConstI64(frame_bytes)],
                },
            },
            IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ctor_frame),
                offset: 0,
                value: IrExpr::ConstI64(0),
            },
            IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ctor_frame),
                offset: 8,
                value: IrExpr::ConstI64(poll_table_idx),
            },
            IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ctor_frame),
                offset: 16,
                value: IrExpr::ConstI64(0),
            },
            IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ctor_frame),
                offset: 24,
                value: IrExpr::ConstI64(0),
            },
        ];
        for (i, &(_, pty)) in param_slot_locals.iter().enumerate() {
            let off = FRAME_HEADER_BYTES + (i as i32) * 8;
            if pty == IrType::F64 {
                ctor_body.push(IrStmt::StoreF64 {
                    ptr: IrExpr::LocalGet(ctor_frame),
                    offset: off,
                    value: IrExpr::LocalGet(LocalId(i as u32)),
                });
            } else {
                ctor_body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ctor_frame),
                    offset: off,
                    value: IrExpr::LocalGet(LocalId(i as u32)),
                });
            }
        }
        ctor_body.push(IrStmt::Return(Some(IrExpr::LocalGet(ctor_frame))));

        IrFunction {
            id: fid,
            name: f.name.clone(),
            exported: f.is_pub || f.name == "main",
            params: ctor_params,
            locals: vec![IrLocal {
                id: ctor_frame,
                name: "__frame".into(),
                ty: IrType::I64,
            }],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: f.span.line,
            source_col: f.span.col,
            ret_ty: IrType::I64,
            body: ctor_body,
        }
    }
}

impl<'a, 'b> FnBuilder<'a, 'b> {
    /// Emit `block_on(fut) -> T` driving a `Future<T>` state machine to completion and freeing its frame.
    pub(crate) fn emit_block_on(
        &mut self,
        fut_expr: &Expr,
        out_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let fv = self.lower_expr(fut_expr, out);
        let f_loc = self.alloc_local("__bo_fut", IrType::I64);
        let r_loc = self.alloc_local("__bo_r", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: f_loc,
            value: fv,
        });
        out.push(IrStmt::Loop(vec![
            IrStmt::SetLocal {
                local: r_loc,
                value: IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(f_loc)],
                    }),
                    args: vec![IrExpr::LocalGet(f_loc)],
                    param_tys: vec![IrType::I64],
                    ret_ty: IrType::I64,
                },
            },
            IrStmt::If {
                cond: ne_i64(IrExpr::LocalGet(r_loc), IrExpr::ConstI64(0)),
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
        ]));
        if *out_ty == Ty::Unit {
            out.push(IrStmt::Expr(IrExpr::Builtin {
                op: BuiltinOp::Free,
                args: vec![IrExpr::LocalGet(f_loc)],
            }));
            return IrExpr::ConstI64(0);
        }
        let val_loc = self.alloc_local("__bo_val", IrType::slot_type(out_ty));
        let load_op = if IrType::slot_type(out_ty) == IrType::F64 {
            BuiltinOp::LoadF64(16)
        } else {
            BuiltinOp::LoadI64(16)
        };
        out.push(IrStmt::SetLocal {
            local: val_loc,
            value: IrExpr::Builtin {
                op: load_op,
                args: vec![IrExpr::LocalGet(f_loc)],
            },
        });
        out.push(IrStmt::Expr(IrExpr::Builtin {
            op: BuiltinOp::Free,
            args: vec![IrExpr::LocalGet(f_loc)],
        }));
        IrExpr::LocalGet(val_loc)
    }

    /// Emit `async_join(f1, f2) -> (A, B)` polling BOTH futures interleaved in round-robin ticks!
    pub(crate) fn emit_async_join(
        &mut self,
        f1_expr: &Expr,
        f2_expr: &Expr,
        t1: &Ty,
        t2: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let v1 = self.lower_expr(f1_expr, out);
        let v2 = self.lower_expr(f2_expr, out);
        let f1 = self.alloc_local("__aj_f1", IrType::I64);
        let f2 = self.alloc_local("__aj_f2", IrType::I64);
        let d1 = self.alloc_local("__aj_d1", IrType::I64);
        let d2 = self.alloc_local("__aj_d2", IrType::I64);
        out.push(IrStmt::SetLocal { local: f1, value: v1 });
        out.push(IrStmt::SetLocal { local: f2, value: v2 });
        out.push(IrStmt::SetLocal { local: d1, value: IrExpr::ConstI64(0) });
        out.push(IrStmt::SetLocal { local: d2, value: IrExpr::ConstI64(0) });
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: eq_i64(IrExpr::LocalGet(d1), IrExpr::ConstI64(0)),
                then_body: vec![IrStmt::SetLocal {
                    local: d1,
                    value: IrExpr::CallIndirect {
                        fn_idx: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(8),
                            args: vec![IrExpr::LocalGet(f1)],
                        }),
                        args: vec![IrExpr::LocalGet(f1)],
                        param_tys: vec![IrType::I64],
                        ret_ty: IrType::I64,
                    },
                }],
                else_body: vec![],
            },
            IrStmt::If {
                cond: eq_i64(IrExpr::LocalGet(d2), IrExpr::ConstI64(0)),
                then_body: vec![IrStmt::SetLocal {
                    local: d2,
                    value: IrExpr::CallIndirect {
                        fn_idx: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(8),
                            args: vec![IrExpr::LocalGet(f2)],
                        }),
                        args: vec![IrExpr::LocalGet(f2)],
                        param_tys: vec![IrType::I64],
                        ret_ty: IrType::I64,
                    },
                }],
                else_body: vec![],
            },
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::BitAnd,
                    lhs: Box::new(ne_i64(IrExpr::LocalGet(d1), IrExpr::ConstI64(0))),
                    rhs: Box::new(ne_i64(IrExpr::LocalGet(d2), IrExpr::ConstI64(0))),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
        ]));
        let tup = self.alloc_local("__aj_tup", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: tup,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(16)],
            },
        });
        if IrType::slot_type(t1) == IrType::F64 {
            out.push(IrStmt::StoreF64 {
                ptr: IrExpr::LocalGet(tup),
                offset: 0,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadF64(16),
                    args: vec![IrExpr::LocalGet(f1)],
                },
            });
        } else {
            out.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(tup),
                offset: 0,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(16),
                    args: vec![IrExpr::LocalGet(f1)],
                },
            });
        }
        if IrType::slot_type(t2) == IrType::F64 {
            out.push(IrStmt::StoreF64 {
                ptr: IrExpr::LocalGet(tup),
                offset: 8,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadF64(16),
                    args: vec![IrExpr::LocalGet(f2)],
                },
            });
        } else {
            out.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(tup),
                offset: 8,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(16),
                    args: vec![IrExpr::LocalGet(f2)],
                },
            });
        }
        out.push(IrStmt::Expr(IrExpr::Builtin {
            op: BuiltinOp::Free,
            args: vec![IrExpr::LocalGet(f1)],
        }));
        out.push(IrStmt::Expr(IrExpr::Builtin {
            op: BuiltinOp::Free,
            args: vec![IrExpr::LocalGet(f2)],
        }));
        IrExpr::LocalGet(tup)
    }

    pub(crate) fn emit_yield_now(&mut self, out: &mut Vec<IrStmt>) -> IrExpr {
        let poll_idx = self.get_or_build_yield_now_poll();
        let f = self.alloc_local("__yn_f", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: f,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(24)],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(f),
            offset: 0,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(f),
            offset: 8,
            value: IrExpr::ConstI64(poll_idx),
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(f),
            offset: 16,
            value: IrExpr::ConstI64(0),
        });
        IrExpr::LocalGet(f)
    }
}
