//! Lowering for chainable stdlib receiver methods (`xs.filter(...).map(...)`, `s.trim().to_upper()`,
//! `opt.unwrap_or(...)`, `res.map(...)`, `arr.slice(...)`, etc.) and `dyn Trait` fat-pointer boxing/dispatch.

use crate::{BuiltinOp, FnBuilder, IrBinOp, IrExpr, IrStmt, IrType};
use ia_ast::Expr;
use ia_typeck::Ty;

impl<'a, 'b> FnBuilder<'a, 'b> {
    /// Box a concrete value `val` of type `concrete_name` into a 16-byte `dyn Trait` fat pointer
    /// `{ data_ptr: i64 @ 0, vtable_ptr: i64 @ 8 }`.
    pub(crate) fn emit_dyn_box(
        &mut self,
        val: IrExpr,
        concrete_name: &str,
        trait_name: &str,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let Some(tr_def) = self.lowerer.checked.traits.get(trait_name).cloned() else {
            return val;
        };
        let n_methods = tr_def.methods.len().max(1);
        let vtable = self.alloc_local("__dyn_vt", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: vtable,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64((n_methods * 8) as i64)],
            },
        });
        for (i, m) in tr_def.methods.iter().enumerate() {
            let full_name = format!("{concrete_name}__{}", m.name);
            let tbl_idx = if let Some(&fid) = self.lowerer.fn_ids.get(&full_name) {
                self.lowerer.register_fn_table(fid)
            } else {
                0
            };
            out.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(vtable),
                offset: (i * 8) as i32,
                value: IrExpr::ConstI64(tbl_idx),
            });
        }
        let fat = self.alloc_local("__dyn_fat", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: fat,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(16)],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(fat),
            offset: 0,
            value: val,
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(fat),
            offset: 8,
            value: IrExpr::LocalGet(vtable),
        });
        IrExpr::LocalGet(fat)
    }

    /// Lower a `dyn Trait` dynamic method call via vtable `CallIndirect`.
    pub(crate) fn lower_dyn_method_call(
        &mut self,
        target: &Expr,
        trait_name: &str,
        method_name: &str,
        args: &[Expr],
        ret_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let Some(tr_def) = self.lowerer.checked.traits.get(trait_name).cloned() else {
            return IrExpr::ConstI64(0);
        };
        let Some((midx, tm)) = tr_def
            .methods
            .iter()
            .enumerate()
            .find(|(_, m)| m.name == method_name)
        else {
            return IrExpr::ConstI64(0);
        };
        let fat_val = self.lower_expr(target, out);
        let fat_loc = self.alloc_local("__dyn_call", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: fat_loc,
            value: fat_val,
        });
        let data_ptr = IrExpr::Builtin {
            op: BuiltinOp::LoadI64(0),
            args: vec![IrExpr::LocalGet(fat_loc)],
        };
        let vt_ptr = IrExpr::Builtin {
            op: BuiltinOp::LoadI64(8),
            args: vec![IrExpr::LocalGet(fat_loc)],
        };
        let fn_idx = IrExpr::Builtin {
            op: BuiltinOp::LoadI64((midx * 8) as i32),
            args: vec![vt_ptr],
        };
        let mut call_args = Vec::with_capacity(1 + args.len());
        call_args.push(data_ptr);
        for a in args {
            call_args.push(self.lower_expr(a, out));
        }
        let mut param_tys = Vec::with_capacity(tm.params.len());
        param_tys.push(IrType::I64); // self pointer
        for (_, pty) in tm.params.iter().skip(1) {
            param_tys.push(IrType::slot_type(pty));
        }
        IrExpr::CallIndirect {
            fn_idx: Box::new(fn_idx),
            args: call_args,
            param_tys,
            ret_ty: IrType::from_ty(ret_ty),
        }
    }

    /// Lower a chainable built-in receiver method (`__method__{kind}__{method}`).
    pub(crate) fn lower_builtin_method_call(
        &mut self,
        resolved: &str,
        target: &Expr,
        args: &[Expr],
        ret_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let rest = resolved.strip_prefix("__method__").unwrap_or("");
        let Some((kind, method)) = rest.split_once("__") else {
            return IrExpr::ConstI64(0);
        };

        // Helper: build combined `[target, ...args]` slice by cloning AST nodes for delegation
        let mut full_args: Vec<Expr> = Vec::with_capacity(1 + args.len());
        full_args.push(target.clone());
        full_args.extend(args.iter().cloned());

        match (kind, method) {
            // --- str methods ---
            ("str", "len") => self.lower_builtin_call("str_len", &full_args, ret_ty, out),
            ("str", "is_empty") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin {
                    op: BuiltinOp::StrLen,
                    args: vec![self.lower_expr(target, out)],
                }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("str", "trim") => self.lower_builtin_call("str_trim", &full_args, ret_ty, out),
            ("str", "to_upper") => self.lower_builtin_call("str_to_upper", &full_args, ret_ty, out),
            ("str", "to_lower") => self.lower_builtin_call("str_to_lower", &full_args, ret_ty, out),
            ("str", "contains") => self.lower_builtin_call("str_contains", &full_args, ret_ty, out),
            ("str", "starts_with") => {
                self.lower_builtin_call("str_starts_with", &full_args, ret_ty, out)
            }
            ("str", "ends_with") => {
                self.lower_builtin_call("str_ends_with", &full_args, ret_ty, out)
            }
            ("str", "split") => self.lower_builtin_call("str_split", &full_args, ret_ty, out),
            ("str", "replace") => self.lower_builtin_call("str_replace", &full_args, ret_ty, out),
            ("str", "slice") => self.lower_builtin_call("str_slice", &full_args, ret_ty, out),
            ("str", "index_of") => self.lower_builtin_call("str_index_of", &full_args, ret_ty, out),
            ("str", "repeat") => self.lower_builtin_call("str_repeat", &full_args, ret_ty, out),
            ("str", "char_at") => self.lower_builtin_call("str_char_at", &full_args, ret_ty, out),
            ("str", "chars_len") => {
                self.lower_builtin_call("str_chars_len", &full_args, ret_ty, out)
            }
            ("str", "chars") => self.lower_builtin_call("str_chars", &full_args, ret_ty, out),
            ("str", "graphemes_len") => {
                self.lower_builtin_call("str_graphemes_len", &full_args, ret_ty, out)
            }
            ("str", "graphemes") => {
                self.lower_builtin_call("str_graphemes", &full_args, ret_ty, out)
            }
            ("str", "slice_chars") => {
                self.lower_builtin_call("str_slice_chars", &full_args, ret_ty, out)
            }
            ("str", "parse_i64") => {
                self.lower_builtin_call("str_parse_i64", &full_args, ret_ty, out)
            }
            ("str", "parse_f64") => {
                self.lower_builtin_call("str_parse_f64", &full_args, ret_ty, out)
            }
            ("str", "regex_match") => {
                let re_args = vec![args[0].clone(), target.clone()];
                self.lower_builtin_call("regex_is_match", &re_args, ret_ty, out)
            }
            ("str", "regex_find") => {
                let re_args = vec![args[0].clone(), target.clone()];
                self.lower_builtin_call("regex_find", &re_args, ret_ty, out)
            }
            ("str", "regex_replace") => {
                let re_args = vec![args[0].clone(), target.clone(), args[1].clone()];
                self.lower_builtin_call("regex_replace", &re_args, ret_ty, out)
            }

            // --- List<T> methods ---
            ("list", "len") => self.lower_builtin_call("list_len", &full_args, ret_ty, out),
            ("list", "is_empty") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![self.lower_expr(target, out)],
                }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("list", "push") => self.lower_builtin_call("list_push", &full_args, ret_ty, out),
            ("list", "pop") => self.lower_builtin_call("list_pop", &full_args, ret_ty, out),
            ("list", "get") => self.lower_builtin_call("list_get", &full_args, ret_ty, out),
            ("list", "set") => self.lower_builtin_call("list_set", &full_args, ret_ty, out),
            ("list", "map") => self.lower_builtin_call("list_map", &full_args, ret_ty, out),
            ("list", "filter") => self.lower_builtin_call("list_filter", &full_args, ret_ty, out),
            ("list", "fold") => self.lower_builtin_call("list_fold", &full_args, ret_ty, out),
            ("list", "find") => self.lower_builtin_call("list_find", &full_args, ret_ty, out),
            ("list", "any") => self.lower_builtin_call("list_any", &full_args, ret_ty, out),
            ("list", "all") => self.lower_builtin_call("list_all", &full_args, ret_ty, out),
            ("list", "sort") => self.lower_builtin_call("list_sort", &full_args, ret_ty, out),
            ("list", "sort_by") => self.lower_builtin_call("list_sort_by", &full_args, ret_ty, out),
            ("list", "dedup") => self.lower_builtin_call("list_dedup", &full_args, ret_ty, out),
            ("list", "take") => self.lower_builtin_call("list_take", &full_args, ret_ty, out),
            ("list", "skip") => self.lower_builtin_call("list_skip", &full_args, ret_ty, out),
            ("list", "zip") => self.lower_builtin_call("list_zip", &full_args, ret_ty, out),
            ("list", "enumerate") => {
                self.lower_builtin_call("list_enumerate", &full_args, ret_ty, out)
            }
            ("list", "sum") => self.lower_builtin_call("list_sum", &full_args, ret_ty, out),
            ("list", "as_slice") => {
                let lv = self.lower_expr(target, out);
                let ll = self.alloc_local("__las_l", IrType::I64);
                let sl = self.alloc_local("__las_s", IrType::I64);
                out.push(IrStmt::SetLocal { local: ll, value: lv });
                out.push(IrStmt::SetLocal {
                    local: sl,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(16)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(sl),
                    offset: 0,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(ll)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(sl),
                    offset: 8,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(ll)],
                    },
                });
                IrExpr::LocalGet(sl)
            }
            ("list", "contains") => {
                let elem_ty = match self.expr_ty(target) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(target, out);
                let needle_v = self.lower_expr(&args[0], out);
                let ll = self.alloc_local("__lc_l", IrType::I64);
                let nl = self.alloc_local("__lc_n", IrType::slot_type(&elem_ty));
                let len = self.alloc_local("__lc_len", IrType::I64);
                let data = self.alloc_local("__lc_d", IrType::I64);
                let i = self.alloc_local("__lc_i", IrType::I64);
                let found = self.alloc_local("__lc_f", IrType::I64);
                out.push(IrStmt::SetLocal { local: ll, value: lv });
                out.push(IrStmt::SetLocal { local: nl, value: needle_v });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(ll)] },
                });
                out.push(IrStmt::SetLocal {
                    local: data,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![IrExpr::LocalGet(ll)] },
                });
                out.push(IrStmt::SetLocal { local: i, value: IrExpr::ConstI64(0) });
                out.push(IrStmt::SetLocal { local: found, value: IrExpr::ConstI64(0) });
                let elem_addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(data)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let cur_el = IrExpr::Builtin {
                    op: if IrType::slot_type(&elem_ty) == IrType::F64 { BuiltinOp::LoadF64(0) } else { BuiltinOp::LoadI64(0) },
                    args: vec![elem_addr],
                };
                let mut eq_stmts = Vec::new();
                let eq_expr = self.lower_eq_values(&elem_ty, cur_el, IrExpr::LocalGet(nl), &mut eq_stmts);
                let mut lb = vec![IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                }];
                lb.extend(eq_stmts);
                lb.push(IrStmt::If {
                    cond: eq_expr,
                    then_body: vec![
                        IrStmt::SetLocal { local: found, value: IrExpr::ConstI64(1) },
                        IrStmt::Break,
                    ],
                    else_body: vec![],
                });
                lb.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                out.push(IrStmt::Loop(lb));
                IrExpr::LocalGet(found)
            }
            ("list", "reverse") => {
                let lv = self.lower_expr(target, out);
                let ll = self.alloc_local("__lr_l", IrType::I64);
                let len = self.alloc_local("__lr_len", IrType::I64);
                let data = self.alloc_local("__lr_d", IrType::I64);
                let nhdr = self.alloc_local("__lr_nh", IrType::I64);
                let ndata = self.alloc_local("__lr_nd", IrType::I64);
                let cap = self.alloc_local("__lr_cap", IrType::I64);
                let i = self.alloc_local("__lr_i", IrType::I64);
                out.push(IrStmt::SetLocal { local: ll, value: lv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(ll)] },
                });
                out.push(IrStmt::SetLocal {
                    local: data,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![IrExpr::LocalGet(ll)] },
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(len)), rhs: Box::new(IrExpr::ConstI64(4)) },
                    then_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::ConstI64(4) }],
                    else_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::LocalGet(len) }],
                });
                out.push(IrStmt::SetLocal {
                    local: ndata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(cap)), rhs: Box::new(IrExpr::ConstI64(8)) }],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: nhdr,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(24)] },
                });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 0, value: IrExpr::LocalGet(len) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 8, value: IrExpr::LocalGet(cap) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 16, value: IrExpr::LocalGet(ndata) });
                out.push(IrStmt::SetLocal { local: i, value: IrExpr::ConstI64(0) });
                let rev_idx = IrExpr::BinOp {
                    op: IrBinOp::I64Sub,
                    lhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(IrExpr::LocalGet(len)), rhs: Box::new(IrExpr::ConstI64(1)) }),
                    rhs: Box::new(IrExpr::LocalGet(i)),
                };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::LocalGet(len)) },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::StoreI64 {
                        ptr: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(ndata)),
                            rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(8)) }),
                        },
                        offset: 0,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(data)),
                                rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(rev_idx), rhs: Box::new(IrExpr::ConstI64(8)) }),
                            }],
                        },
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(1)) },
                    },
                ]));
                IrExpr::LocalGet(nhdr)
            }
            ("list", "slice") => {
                let lv = self.lower_expr(target, out);
                let sv = self.lower_expr(&args[0], out);
                let ev = self.lower_expr(&args[1], out);
                let ll = self.alloc_local("__lsl_l", IrType::I64);
                let st = self.alloc_local("__lsl_s", IrType::I64);
                let en = self.alloc_local("__lsl_e", IrType::I64);
                let len = self.alloc_local("__lsl_len", IrType::I64);
                let nlen = self.alloc_local("__lsl_nlen", IrType::I64);
                let cap = self.alloc_local("__lsl_cap", IrType::I64);
                let ndata = self.alloc_local("__lsl_nd", IrType::I64);
                let nhdr = self.alloc_local("__lsl_nh", IrType::I64);
                out.push(IrStmt::SetLocal { local: ll, value: lv });
                out.push(IrStmt::SetLocal { local: st, value: sv });
                out.push(IrStmt::SetLocal { local: en, value: ev });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(ll)] },
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::ConstI64(0)) },
                    then_body: vec![IrStmt::SetLocal { local: st, value: IrExpr::ConstI64(0) }],
                    else_body: vec![],
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(IrExpr::LocalGet(en)), rhs: Box::new(IrExpr::LocalGet(len)) },
                    then_body: vec![IrStmt::SetLocal { local: en, value: IrExpr::LocalGet(len) }],
                    else_body: vec![],
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::LocalGet(en)) },
                    then_body: vec![IrStmt::SetLocal { local: nlen, value: IrExpr::ConstI64(0) }],
                    else_body: vec![IrStmt::SetLocal {
                        local: nlen,
                        value: IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(IrExpr::LocalGet(en)), rhs: Box::new(IrExpr::LocalGet(st)) },
                    }],
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(nlen)), rhs: Box::new(IrExpr::ConstI64(4)) },
                    then_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::ConstI64(4) }],
                    else_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::LocalGet(nlen) }],
                });
                out.push(IrStmt::SetLocal {
                    local: ndata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(cap)), rhs: Box::new(IrExpr::ConstI64(8)) }],
                    },
                });
                out.push(IrStmt::MemCopy {
                    dst: IrExpr::LocalGet(ndata),
                    src: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![IrExpr::LocalGet(ll)] }),
                        rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::ConstI64(8)) }),
                    },
                    len: IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(nlen)), rhs: Box::new(IrExpr::ConstI64(8)) },
                });
                out.push(IrStmt::SetLocal {
                    local: nhdr,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(24)] },
                });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 0, value: IrExpr::LocalGet(nlen) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 8, value: IrExpr::LocalGet(cap) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 16, value: IrExpr::LocalGet(ndata) });
                IrExpr::LocalGet(nhdr)
            }
            ("list", "join") => {
                let lv = self.lower_expr(target, out);
                let sepv = self.lower_expr(&args[0], out);
                let ll = self.alloc_local("__lj_l", IrType::I64);
                let sep = self.alloc_local("__lj_sep", IrType::I64);
                let len = self.alloc_local("__lj_len", IrType::I64);
                let data = self.alloc_local("__lj_d", IrType::I64);
                let i = self.alloc_local("__lj_i", IrType::I64);
                let tot = self.alloc_local("__lj_tot", IrType::I64);
                let seplen = self.alloc_local("__lj_sl", IrType::I64);
                let out_s = self.alloc_local("__lj_out", IrType::I64);
                let off = self.alloc_local("__lj_off", IrType::I64);
                let cur = self.alloc_local("__lj_cur", IrType::I64);
                let clen = self.alloc_local("__lj_cl", IrType::I64);
                out.push(IrStmt::SetLocal { local: ll, value: lv });
                out.push(IrStmt::SetLocal { local: sep, value: sepv });
                out.push(IrStmt::SetLocal { local: len, value: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(ll)] } });
                out.push(IrStmt::SetLocal { local: data, value: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![IrExpr::LocalGet(ll)] } });
                out.push(IrStmt::SetLocal { local: seplen, value: IrExpr::Builtin { op: BuiltinOp::StrLen, args: vec![IrExpr::LocalGet(sep)] } });
                out.push(IrStmt::SetLocal { local: tot, value: IrExpr::ConstI64(0) });
                out.push(IrStmt::SetLocal { local: i, value: IrExpr::ConstI64(0) });
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::LocalGet(len)) },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::If {
                        cond: IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(0)) },
                        then_body: vec![IrStmt::SetLocal {
                            local: tot,
                            value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(tot)), rhs: Box::new(IrExpr::LocalGet(seplen)) },
                        }],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: cur,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(data)),
                                rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(8)) }),
                            }],
                        },
                    },
                    IrStmt::SetLocal {
                        local: tot,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(tot)),
                            rhs: Box::new(IrExpr::Builtin { op: BuiltinOp::StrLen, args: vec![IrExpr::LocalGet(cur)] }),
                        },
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(1)) },
                    },
                ]));
                out.push(IrStmt::SetLocal {
                    local: out_s,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::ConstI64(8)), rhs: Box::new(IrExpr::LocalGet(tot)) }],
                    },
                });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(out_s), offset: 0, value: IrExpr::LocalGet(tot) });
                out.push(IrStmt::SetLocal { local: off, value: IrExpr::ConstI64(0) });
                out.push(IrStmt::SetLocal { local: i, value: IrExpr::ConstI64(0) });
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::LocalGet(len)) },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::If {
                        cond: IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(0)) },
                        then_body: vec![
                            IrStmt::MemCopy {
                                dst: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(out_s)), rhs: Box::new(IrExpr::ConstI64(8)) }), rhs: Box::new(IrExpr::LocalGet(off)) },
                                src: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(sep)), rhs: Box::new(IrExpr::ConstI64(8)) },
                                len: IrExpr::LocalGet(seplen),
                            },
                            IrStmt::SetLocal {
                                local: off,
                                value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(off)), rhs: Box::new(IrExpr::LocalGet(seplen)) },
                            },
                        ],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: cur,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(data)),
                                rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(8)) }),
                            }],
                        },
                    },
                    IrStmt::SetLocal { local: clen, value: IrExpr::Builtin { op: BuiltinOp::StrLen, args: vec![IrExpr::LocalGet(cur)] } },
                    IrStmt::MemCopy {
                        dst: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(out_s)), rhs: Box::new(IrExpr::ConstI64(8)) }), rhs: Box::new(IrExpr::LocalGet(off)) },
                        src: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(cur)), rhs: Box::new(IrExpr::ConstI64(8)) },
                        len: IrExpr::LocalGet(clen),
                    },
                    IrStmt::SetLocal {
                        local: off,
                        value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(off)), rhs: Box::new(IrExpr::LocalGet(clen)) },
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(IrExpr::LocalGet(i)), rhs: Box::new(IrExpr::ConstI64(1)) },
                    },
                ]));
                IrExpr::LocalGet(out_s)
            }

            // --- Option<T> & Result<T, E> methods ---
            ("option", "is_some") | ("result", "is_ok") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![self.lower_expr(target, out)],
                }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("option", "is_none") | ("result", "is_err") => IrExpr::BinOp {
                op: IrBinOp::I64Ne,
                lhs: Box::new(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![self.lower_expr(target, out)],
                }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("option", "unwrap") | ("result", "unwrap") => {
                let tv = self.lower_expr(target, out);
                let tl = self.alloc_local("__unw_p", IrType::I64);
                out.push(IrStmt::SetLocal { local: tl, value: tv });
                let msg = self.lowerer.intern_str(if kind == "option" {
                    "called `Option.unwrap()` on `none`"
                } else {
                    "called `Result.unwrap()` on `err`"
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(tl)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                let load_op = if IrType::slot_type(ret_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                IrExpr::Builtin { op: load_op, args: vec![IrExpr::LocalGet(tl)] }
            }
            ("option", "unwrap_or") | ("result", "unwrap_or") => {
                let tv = self.lower_expr(target, out);
                let dv = self.lower_expr(&args[0], out);
                let tl = self.alloc_local("__uo_p", IrType::I64);
                let res = self.alloc_local("__uo_r", IrType::slot_type(ret_ty));
                out.push(IrStmt::SetLocal { local: tl, value: tv });
                let load_op = if IrType::slot_type(ret_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(tl)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::Builtin { op: load_op, args: vec![IrExpr::LocalGet(tl)] },
                    }],
                    else_body: vec![IrStmt::SetLocal { local: res, value: dv }],
                });
                IrExpr::LocalGet(res)
            }
            ("option", "map") => {
                let in_ty = match self.expr_ty(target) {
                    Ty::Option(t) => *t,
                    _ => Ty::I64,
                };
                let out_inner = match ret_ty {
                    Ty::Option(t) => t.as_ref().clone(),
                    _ => Ty::I64,
                };
                let tv = self.lower_expr(target, out);
                let fv = self.lower_expr(&args[0], out);
                let tl = self.alloc_local("__om_p", IrType::I64);
                let fl = self.alloc_local("__om_f", IrType::I64);
                let res = self.alloc_local("__om_r", IrType::I64);
                out.push(IrStmt::SetLocal { local: tl, value: tv });
                out.push(IrStmt::SetLocal { local: fl, value: fv });
                let mut some_b = Vec::new();
                let payload = IrExpr::Builtin {
                    op: if IrType::slot_type(&in_ty) == IrType::F64 { BuiltinOp::LoadF64(8) } else { BuiltinOp::LoadI64(8) },
                    args: vec![IrExpr::LocalGet(tl)],
                };
                let mapped = IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(fl)] }),
                    args: vec![IrExpr::LocalGet(fl), payload],
                    param_tys: vec![IrType::I64, IrType::slot_type(&in_ty)],
                    ret_ty: IrType::slot_type(&out_inner),
                };
                let sv = self.alloc_tagged_1(0, &out_inner, mapped, &mut some_b);
                some_b.push(IrStmt::SetLocal { local: res, value: sv });
                let mut none_b = Vec::new();
                let nv = self.alloc_none(&mut none_b);
                none_b.push(IrStmt::SetLocal { local: res, value: nv });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(tl)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: some_b,
                    else_body: none_b,
                });
                IrExpr::LocalGet(res)
            }
            ("option", "and_then") => {
                let in_ty = match self.expr_ty(target) {
                    Ty::Option(t) => *t,
                    _ => Ty::I64,
                };
                let tv = self.lower_expr(target, out);
                let fv = self.lower_expr(&args[0], out);
                let tl = self.alloc_local("__oat_p", IrType::I64);
                let fl = self.alloc_local("__oat_f", IrType::I64);
                let res = self.alloc_local("__oat_r", IrType::I64);
                out.push(IrStmt::SetLocal { local: tl, value: tv });
                out.push(IrStmt::SetLocal { local: fl, value: fv });
                let payload = IrExpr::Builtin {
                    op: if IrType::slot_type(&in_ty) == IrType::F64 { BuiltinOp::LoadF64(8) } else { BuiltinOp::LoadI64(8) },
                    args: vec![IrExpr::LocalGet(tl)],
                };
                let mapped = IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(fl)] }),
                    args: vec![IrExpr::LocalGet(fl), payload],
                    param_tys: vec![IrType::I64, IrType::slot_type(&in_ty)],
                    ret_ty: IrType::I64,
                };
                let mut none_b = Vec::new();
                let nv = self.alloc_none(&mut none_b);
                none_b.push(IrStmt::SetLocal { local: res, value: nv });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(tl)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::SetLocal { local: res, value: mapped }],
                    else_body: none_b,
                });
                IrExpr::LocalGet(res)
            }
            ("result", "map") => {
                let (in_ok, in_err) = match self.expr_ty(target) {
                    Ty::Result(ok, err) => (*ok, *err),
                    _ => (Ty::I64, Ty::Str),
                };
                let out_ok = match ret_ty {
                    Ty::Result(ok, _) => ok.as_ref().clone(),
                    _ => Ty::I64,
                };
                let tv = self.lower_expr(target, out);
                let fv = self.lower_expr(&args[0], out);
                let tl = self.alloc_local("__rm_p", IrType::I64);
                let fl = self.alloc_local("__rm_f", IrType::I64);
                let res = self.alloc_local("__rm_r", IrType::I64);
                out.push(IrStmt::SetLocal { local: tl, value: tv });
                out.push(IrStmt::SetLocal { local: fl, value: fv });
                let mut ok_b = Vec::new();
                let payload = IrExpr::Builtin {
                    op: if IrType::slot_type(&in_ok) == IrType::F64 { BuiltinOp::LoadF64(8) } else { BuiltinOp::LoadI64(8) },
                    args: vec![IrExpr::LocalGet(tl)],
                };
                let mapped = IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(fl)] }),
                    args: vec![IrExpr::LocalGet(fl), payload],
                    param_tys: vec![IrType::I64, IrType::slot_type(&in_ok)],
                    ret_ty: IrType::slot_type(&out_ok),
                };
                let okv = self.alloc_tagged_1(0, &out_ok, mapped, &mut ok_b);
                ok_b.push(IrStmt::SetLocal { local: res, value: okv });
                let mut err_b = Vec::new();
                let err_val = IrExpr::Builtin {
                    op: if IrType::slot_type(&in_err) == IrType::F64 { BuiltinOp::LoadF64(8) } else { BuiltinOp::LoadI64(8) },
                    args: vec![IrExpr::LocalGet(tl)],
                };
                let ev = self.alloc_tagged_1(1, &in_err, err_val, &mut err_b);
                err_b.push(IrStmt::SetLocal { local: res, value: ev });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(tl)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: ok_b,
                    else_body: err_b,
                });
                IrExpr::LocalGet(res)
            }

            // --- Map<K, V> methods ---
            ("map", "len") => self.lower_builtin_call("map_len", &full_args, ret_ty, out),
            ("map", "is_empty") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![self.lower_expr(target, out)] }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("map", "set") => self.lower_builtin_call("map_set", &full_args, ret_ty, out),
            ("map", "get") => self.lower_builtin_call("map_get", &full_args, ret_ty, out),
            ("map", "has") => self.lower_builtin_call("map_has", &full_args, ret_ty, out),
            ("map", "remove") => self.lower_builtin_call("map_remove", &full_args, ret_ty, out),
            ("map", "keys") => {
                let mv = self.lower_expr(target, out);
                let ml = self.alloc_local("__mk_m", IrType::I64);
                let len = self.alloc_local("__mk_len", IrType::I64);
                let cap = self.alloc_local("__mk_cap", IrType::I64);
                let ndata = self.alloc_local("__mk_nd", IrType::I64);
                let nhdr = self.alloc_local("__mk_nh", IrType::I64);
                out.push(IrStmt::SetLocal { local: ml, value: mv });
                out.push(IrStmt::SetLocal { local: len, value: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(ml)] } });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(len)), rhs: Box::new(IrExpr::ConstI64(4)) },
                    then_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::ConstI64(4) }],
                    else_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::LocalGet(len) }],
                });
                out.push(IrStmt::SetLocal {
                    local: ndata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(cap)), rhs: Box::new(IrExpr::ConstI64(8)) }],
                    },
                });
                out.push(IrStmt::MemCopy {
                    dst: IrExpr::LocalGet(ndata),
                    src: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![IrExpr::LocalGet(ml)] },
                    len: IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(len)), rhs: Box::new(IrExpr::ConstI64(8)) },
                });
                out.push(IrStmt::SetLocal { local: nhdr, value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(24)] } });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 0, value: IrExpr::LocalGet(len) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 8, value: IrExpr::LocalGet(cap) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 16, value: IrExpr::LocalGet(ndata) });
                IrExpr::LocalGet(nhdr)
            }

            // --- Fixed Array `[T; N]` methods ---
            ("array", "len") => {
                let n = match self.expr_ty(target) {
                    Ty::Array(_, len) => len as i64,
                    _ => 0,
                };
                let _ = self.lower_expr(target, out);
                IrExpr::ConstI64(n)
            }
            ("array", "is_empty") => {
                let n = match self.expr_ty(target) {
                    Ty::Array(_, len) => len,
                    _ => 0,
                };
                let _ = self.lower_expr(target, out);
                IrExpr::ConstI64(i64::from(n == 0))
            }
            ("array", "as_slice") => {
                let n = match self.expr_ty(target) {
                    Ty::Array(_, len) => len as i64,
                    _ => 0,
                };
                let av = self.lower_expr(target, out);
                let sl = self.alloc_local("__arr_sl", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: sl,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(16)] },
                });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(sl), offset: 0, value: av });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(sl), offset: 8, value: IrExpr::ConstI64(n) });
                IrExpr::LocalGet(sl)
            }
            ("array", "get") => {
                let (elem_ty, n) = match self.expr_ty(target) {
                    Ty::Array(e, len) => (*e, len as i64),
                    _ => (Ty::I64, 0),
                };
                let av = self.lower_expr(target, out);
                let iv = self.lower_expr(&args[0], out);
                self.emit_ptr_len_get(av, IrExpr::ConstI64(n), iv, &elem_ty, out)
            }
            ("array", "slice") => {
                let n = match self.expr_ty(target) {
                    Ty::Array(_, len) => len as i64,
                    _ => 0,
                };
                let av = self.lower_expr(target, out);
                let sv = self.lower_expr(&args[0], out);
                let ev = self.lower_expr(&args[1], out);
                self.emit_make_subslice(av, IrExpr::ConstI64(n), sv, ev, out)
            }

            // --- Slice `[T]` methods ---
            ("slice", "len") => IrExpr::Builtin {
                op: BuiltinOp::LoadI64(8),
                args: vec![self.lower_expr(target, out)],
            },
            ("slice", "is_empty") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![self.lower_expr(target, out)] }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("slice", "get") => {
                let elem_ty = match self.expr_ty(target) {
                    Ty::Slice(e) => *e,
                    _ => Ty::I64,
                };
                let sv = self.lower_expr(target, out);
                let sl = self.alloc_local("__slg_s", IrType::I64);
                out.push(IrStmt::SetLocal { local: sl, value: sv });
                let iv = self.lower_expr(&args[0], out);
                self.emit_ptr_len_get(
                    IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(sl)] },
                    IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![IrExpr::LocalGet(sl)] },
                    iv,
                    &elem_ty,
                    out,
                )
            }
            ("slice", "slice") => {
                let sv = self.lower_expr(target, out);
                let sl = self.alloc_local("__sls_s", IrType::I64);
                out.push(IrStmt::SetLocal { local: sl, value: sv });
                let st = self.lower_expr(&args[0], out);
                let en = self.lower_expr(&args[1], out);
                self.emit_make_subslice(
                    IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(sl)] },
                    IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![IrExpr::LocalGet(sl)] },
                    st,
                    en,
                    out,
                )
            }
            ("slice", "to_list") => {
                let sv = self.lower_expr(target, out);
                let sl = self.alloc_local("__stl_s", IrType::I64);
                let len = self.alloc_local("__stl_len", IrType::I64);
                let cap = self.alloc_local("__stl_cap", IrType::I64);
                let ndata = self.alloc_local("__stl_nd", IrType::I64);
                let nhdr = self.alloc_local("__stl_nh", IrType::I64);
                out.push(IrStmt::SetLocal { local: sl, value: sv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![IrExpr::LocalGet(sl)] },
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(4)),
                    },
                    then_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::ConstI64(4) }],
                    else_body: vec![IrStmt::SetLocal { local: cap, value: IrExpr::LocalGet(len) }],
                });
                out.push(IrStmt::SetLocal {
                    local: ndata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(cap)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }],
                    },
                });
                out.push(IrStmt::MemCopy {
                    dst: IrExpr::LocalGet(ndata),
                    src: IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(sl)] },
                    len: IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: nhdr,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(24)] },
                });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 0, value: IrExpr::LocalGet(len) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 8, value: IrExpr::LocalGet(cap) });
                out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(nhdr), offset: 16, value: IrExpr::LocalGet(ndata) });
                IrExpr::LocalGet(nhdr)
            }

            // --- Set<T> methods ---
            ("set", "len") => self.lower_builtin_call("set_len", &full_args, ret_ty, out),
            ("set", "is_empty") => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![self.lower_expr(target, out)] }),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            ("set", "insert") => self.lower_builtin_call("set_insert", &full_args, ret_ty, out),
            ("set", "remove") => self.lower_builtin_call("set_remove", &full_args, ret_ty, out),
            ("set", "contains") => self.lower_builtin_call("set_contains", &full_args, ret_ty, out),
            ("set", "to_list") => self.lower_builtin_call("set_to_list", &full_args, ret_ty, out),
            ("set", "union") => self.lower_builtin_call("set_union", &full_args, ret_ty, out),
            ("set", "intersect") => self.lower_builtin_call("set_intersect", &full_args, ret_ty, out),

            // --- Channel<T> & Task<T> methods ---
            ("chan", "send") => self.lower_builtin_call("chan_send", &full_args, ret_ty, out),
            ("chan", "recv") => self.lower_builtin_call("chan_recv", &full_args, ret_ty, out),
            ("chan", "try_recv") => {
                self.lower_builtin_call("chan_try_recv", &full_args, ret_ty, out)
            }
            ("chan", "len") => self.lower_builtin_call("chan_len", &full_args, ret_ty, out),
            ("chan", "close") => self.lower_builtin_call("chan_close", &full_args, ret_ty, out),
            ("chan", "is_closed") => {
                self.lower_builtin_call("chan_is_closed", &full_args, ret_ty, out)
            }
            ("task", "join") => self.lower_builtin_call("join", &full_args, ret_ty, out),
            ("task", "is_done") => {
                self.lower_builtin_call("task_is_done", &full_args, ret_ty, out)
            }

            _ => IrExpr::ConstI64(0),
        }
    }

    pub(crate) fn emit_ptr_len_get(
        &mut self,
        base: IrExpr,
        len: IrExpr,
        idx: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let bl = self.alloc_local("__plg_b", IrType::I64);
        let ll = self.alloc_local("__plg_l", IrType::I64);
        let il = self.alloc_local("__plg_i", IrType::I64);
        let res = self.alloc_local("__plg_r", IrType::I64);
        out.push(IrStmt::SetLocal { local: bl, value: base });
        out.push(IrStmt::SetLocal { local: ll, value: len });
        out.push(IrStmt::SetLocal { local: il, value: idx });
        let in_bounds = IrExpr::BinOp {
            op: IrBinOp::BitAnd,
            lhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(il)), rhs: Box::new(IrExpr::ConstI64(0)) }),
            rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(il)), rhs: Box::new(IrExpr::LocalGet(ll)) }),
        };
        let mut some_b = Vec::new();
        let load_op = if IrType::slot_type(elem_ty) == IrType::F64 {
            BuiltinOp::LoadF64(0)
        } else {
            BuiltinOp::LoadI64(0)
        };
        let elem_val = IrExpr::Builtin {
            op: load_op,
            args: vec![IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(bl)),
                rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(il)), rhs: Box::new(IrExpr::ConstI64(8)) }),
            }],
        };
        let sv = self.alloc_tagged_1(0, elem_ty, elem_val, &mut some_b);
        some_b.push(IrStmt::SetLocal { local: res, value: sv });
        let mut none_b = Vec::new();
        let nv = self.alloc_none(&mut none_b);
        none_b.push(IrStmt::SetLocal { local: res, value: nv });
        out.push(IrStmt::If { cond: in_bounds, then_body: some_b, else_body: none_b });
        IrExpr::LocalGet(res)
    }

    pub(crate) fn emit_make_subslice(
        &mut self,
        base: IrExpr,
        len: IrExpr,
        start: IrExpr,
        end: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let bl = self.alloc_local("__sub_b", IrType::I64);
        let ll = self.alloc_local("__sub_l", IrType::I64);
        let st = self.alloc_local("__sub_s", IrType::I64);
        let en = self.alloc_local("__sub_e", IrType::I64);
        let nlen = self.alloc_local("__sub_nl", IrType::I64);
        let sl = self.alloc_local("__sub_out", IrType::I64);
        out.push(IrStmt::SetLocal { local: bl, value: base });
        out.push(IrStmt::SetLocal { local: ll, value: len });
        out.push(IrStmt::SetLocal { local: st, value: start });
        out.push(IrStmt::SetLocal { local: en, value: end });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::ConstI64(0)) },
            then_body: vec![IrStmt::SetLocal { local: st, value: IrExpr::ConstI64(0) }],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(IrExpr::LocalGet(en)), rhs: Box::new(IrExpr::LocalGet(ll)) },
            then_body: vec![IrStmt::SetLocal { local: en, value: IrExpr::LocalGet(ll) }],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::LocalGet(en)) },
            then_body: vec![IrStmt::SetLocal { local: nlen, value: IrExpr::ConstI64(0) }],
            else_body: vec![IrStmt::SetLocal {
                local: nlen,
                value: IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(IrExpr::LocalGet(en)), rhs: Box::new(IrExpr::LocalGet(st)) },
            }],
        });
        out.push(IrStmt::SetLocal {
            local: sl,
            value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(16)] },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(sl),
            offset: 0,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(bl)),
                rhs: Box::new(IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(IrExpr::LocalGet(st)), rhs: Box::new(IrExpr::ConstI64(8)) }),
            },
        });
        out.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(sl), offset: 8, value: IrExpr::LocalGet(nlen) });
        IrExpr::LocalGet(sl)
    }
}
