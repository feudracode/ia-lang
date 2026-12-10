//! Pure-IR Standard Library & `@derive` code generators.
//!
//! All implementations here lower strictly to backend-agnostic `TypedIR`
//! (zero host imports, guaranteeing 100% parity across WASM, Cranelift Native,
//! AOT executables, and the Browser Playground).

use crate::{BuiltinOp, FnBuilder, FnId, IrBinOp, IrExpr, IrFunction, IrLocal, IrStmt, IrType, LocalId};
use ia_typeck::Ty;

const SHA256_K: [i64; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const SHA256_H0: [i64; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

fn add_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64Add,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn sub_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64Sub,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn mul_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64Mul,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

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

fn lt_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64SLt,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn ge_i64(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::I64SGe,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn bit_and(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::BitAnd,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn bit_or(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::BitOr,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn bit_xor(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::BitXor,
        lhs: Box::new(a),
        rhs: Box::new(b),
    }
}

fn shl(a: IrExpr, n: i64) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::Shl,
        lhs: Box::new(a),
        rhs: Box::new(IrExpr::ConstI64(n)),
    }
}

fn shru(a: IrExpr, n: i64) -> IrExpr {
    IrExpr::BinOp {
        op: IrBinOp::ShrU,
        lhs: Box::new(a),
        rhs: Box::new(IrExpr::ConstI64(n)),
    }
}

fn mask32(x: IrExpr) -> IrExpr {
    bit_and(x, IrExpr::ConstI64(0xFFFF_FFFF))
}

fn rotr32(x: IrExpr, n: i64) -> IrExpr {
    let xm = mask32(x);
    mask32(bit_or(shru(xm.clone(), n), shl(xm, 32 - n)))
}

fn str_len_expr(s: LocalId) -> IrExpr {
    IrExpr::Builtin {
        op: BuiltinOp::LoadI64(0),
        args: vec![IrExpr::LocalGet(s)],
    }
}

fn str_byte_expr(s: LocalId, idx: IrExpr) -> IrExpr {
    IrExpr::Builtin {
        op: BuiltinOp::LoadU8,
        args: vec![add_i64(add_i64(IrExpr::LocalGet(s), IrExpr::ConstI64(8)), idx)],
    }
}

fn store_str_byte(dst: LocalId, idx: IrExpr, val: IrExpr) -> IrStmt {
    IrStmt::StoreU8 {
        ptr: add_i64(add_i64(IrExpr::LocalGet(dst), IrExpr::ConstI64(8)), idx),
        value: val,
    }
}

fn is_ws_expr(ch: LocalId) -> IrExpr {
    bit_or(
        bit_or(
            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(32)),
            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(9)),
        ),
        bit_or(
            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(10)),
            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(13)),
        ),
    )
}

impl<'a, 'b> FnBuilder<'a, 'b> {
    /// Emit or reuse an internal stdlib IR helper function.
    pub fn ensure_stdlib_fn(
        &mut self,
        key: &str,
        params_meta: &[(&str, IrType)],
        ret_ty: IrType,
        build: impl FnOnce(&mut FnBuilder<'_, '_>, &mut Vec<IrStmt>),
    ) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get(key) {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert(key.to_string(), fid);

        let mut ir_params = Vec::with_capacity(params_meta.len());
        let mut scope = std::collections::HashMap::new();
        for (i, (pname, pty)) in params_meta.iter().enumerate() {
            let lid = LocalId(i as u32);
            ir_params.push(IrLocal {
                id: lid,
                name: (*pname).to_string(),
                ty: *pty,
            });
            let ty_hint = if *pty == IrType::F64 { Ty::F64 } else { Ty::I64 };
            scope.insert((*pname).to_string(), (lid, ty_hint));
        }

        let mut helper_fb = FnBuilder {
            lowerer: self.lowerer,
            fn_name: format!("__std_{key}"),
            locals: Vec::new(),
            scopes: vec![scope],
            scope_drops: vec![Vec::new()],
            loop_scope_depths: Vec::new(),
            next_local: ir_params.len() as u32,
            ret_ty: if ret_ty == IrType::F64 {
                Ty::F64
            } else if ret_ty == IrType::Void {
                Ty::Unit
            } else {
                Ty::I64
            },
            ensures: Vec::new(),
            in_ensures: false,
        };
        let mut body = Vec::new();
        build(&mut helper_fb, &mut body);
        let ir_func = IrFunction {
            id: fid,
            name: format!("__ia_std_{key}"),
            exported: false,
            params: ir_params,
            locals: helper_fb.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty,
            body,
        };
        self.lowerer.extra_functions.push(ir_func);
        fid
    }

    pub fn emit_str_case(&mut self, s_val: IrExpr, to_upper: bool, out: &mut Vec<IrStmt>) -> IrExpr {
        let s = self.alloc_local("__case_s", IrType::I64);
        let len = self.alloc_local("__case_len", IrType::I64);
        let dst = self.alloc_local("__case_dst", IrType::I64);
        let i = self.alloc_local("__case_i", IrType::I64);
        let ch = self.alloc_local("__case_ch", IrType::I64);

        out.push(IrStmt::SetLocal { local: s, value: s_val });
        out.push(IrStmt::SetLocal {
            local: len,
            value: str_len_expr(s),
        });
        out.push(IrStmt::SetLocal {
            local: dst,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![add_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(8))],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(dst),
            offset: 0,
            value: IrExpr::LocalGet(len),
        });
        out.push(IrStmt::SetLocal {
            local: i,
            value: IrExpr::ConstI64(0),
        });

        let (lo, hi, delta) = if to_upper {
            (97, 122, -32)
        } else {
            (65, 90, 32)
        };
        let in_range = bit_and(
            ge_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(lo)),
            lt_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(hi + 1)),
        );
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(len)),
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::SetLocal {
                local: ch,
                value: str_byte_expr(s, IrExpr::LocalGet(i)),
            },
            IrStmt::If {
                cond: in_range,
                then_body: vec![IrStmt::SetLocal {
                    local: ch,
                    value: add_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(delta)),
                }],
                else_body: vec![],
            },
            store_str_byte(dst, IrExpr::LocalGet(i), IrExpr::LocalGet(ch)),
            IrStmt::SetLocal {
                local: i,
                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
            },
        ]));
        IrExpr::LocalGet(dst)
    }

    pub fn emit_str_repeat(
        &mut self,
        s_val: IrExpr,
        n_val: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let s = self.alloc_local("__rep_s", IrType::I64);
        let n = self.alloc_local("__rep_n", IrType::I64);
        let slen = self.alloc_local("__rep_sl", IrType::I64);
        let tot = self.alloc_local("__rep_tot", IrType::I64);
        let dst = self.alloc_local("__rep_dst", IrType::I64);
        let i = self.alloc_local("__rep_i", IrType::I64);
        let empty_sid = self.lowerer.intern_str("");

        out.push(IrStmt::SetLocal { local: s, value: s_val });
        out.push(IrStmt::SetLocal { local: n, value: n_val });
        out.push(IrStmt::SetLocal {
            local: slen,
            value: str_len_expr(s),
        });
        out.push(IrStmt::If {
            cond: bit_or(
                lt_i64(IrExpr::LocalGet(n), IrExpr::ConstI64(1)),
                eq_i64(IrExpr::LocalGet(slen), IrExpr::ConstI64(0)),
            ),
            then_body: vec![IrStmt::SetLocal {
                local: dst,
                value: IrExpr::StrConst(empty_sid),
            }],
            else_body: vec![
                IrStmt::SetLocal {
                    local: tot,
                    value: mul_i64(IrExpr::LocalGet(slen), IrExpr::LocalGet(n)),
                },
                IrStmt::SetLocal {
                    local: dst,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![add_i64(IrExpr::LocalGet(tot), IrExpr::ConstI64(8))],
                    },
                },
                IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst),
                    offset: 0,
                    value: IrExpr::LocalGet(tot),
                },
                IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                },
                IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(n)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::MemCopy {
                        dst: add_i64(
                            add_i64(IrExpr::LocalGet(dst), IrExpr::ConstI64(8)),
                            mul_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(slen)),
                        ),
                        src: add_i64(IrExpr::LocalGet(s), IrExpr::ConstI64(8)),
                        len: IrExpr::LocalGet(slen),
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]),
            ],
        });
        IrExpr::LocalGet(dst)
    }

    pub fn emit_str_char_at(
        &mut self,
        s_val: IrExpr,
        idx_val: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let s = self.alloc_local("__sca_s", IrType::I64);
        let idx = self.alloc_local("__sca_i", IrType::I64);
        let len = self.alloc_local("__sca_l", IrType::I64);
        let res = self.alloc_local("__sca_r", IrType::I64);

        out.push(IrStmt::SetLocal { local: s, value: s_val });
        out.push(IrStmt::SetLocal {
            local: idx,
            value: idx_val,
        });
        out.push(IrStmt::SetLocal {
            local: len,
            value: str_len_expr(s),
        });
        let in_bounds = bit_and(
            ge_i64(IrExpr::LocalGet(idx), IrExpr::ConstI64(0)),
            lt_i64(IrExpr::LocalGet(idx), IrExpr::LocalGet(len)),
        );
        let mut some_b = Vec::new();
        let ch = str_byte_expr(s, IrExpr::LocalGet(idx));
        let some_v = self.alloc_tagged_1(0, &Ty::I64, ch, &mut some_b);
        some_b.push(IrStmt::SetLocal {
            local: res,
            value: some_v,
        });
        let mut none_b = Vec::new();
        let none_v = self.alloc_none(&mut none_b);
        none_b.push(IrStmt::SetLocal {
            local: res,
            value: none_v,
        });
        out.push(IrStmt::If {
            cond: in_bounds,
            then_body: some_b,
            else_body: none_b,
        });
        IrExpr::LocalGet(res)
    }

    pub fn emit_str_parse_i64_helper(&mut self, s_val: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "str_parse_i64",
            &[("s", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let slen = fb.alloc_local("slen", IrType::I64);
                let st = fb.alloc_local("st", IrType::I64);
                let en = fb.alloc_local("en", IrType::I64);
                let neg = fb.alloc_local("neg", IrType::I64);
                let ok = fb.alloc_local("ok", IrType::I64);
                let acc = fb.alloc_local("acc", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: slen,
                    value: str_len_expr(s),
                });
                body.push(IrStmt::SetLocal {
                    local: st,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: en,
                    value: IrExpr::LocalGet(slen),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(st)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: st,
                            value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1))),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: en,
                            value: sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));

                body.push(IrStmt::SetLocal {
                    local: neg,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: ok,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::SetLocal {
                    local: acc,
                    value: IrExpr::ConstI64(0),
                });

                body.push(IrStmt::If {
                    cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                    then_body: vec![IrStmt::SetLocal {
                        local: ok,
                        value: IrExpr::ConstI64(0),
                    }],
                    else_body: vec![
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(s, IrExpr::LocalGet(st)),
                        },
                        IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(45)),
                            then_body: vec![
                                IrStmt::SetLocal {
                                    local: neg,
                                    value: IrExpr::ConstI64(1),
                                },
                                IrStmt::SetLocal {
                                    local: st,
                                    value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                                },
                            ],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(43)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: st,
                                    value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                                }],
                                else_body: vec![],
                            }],
                        },
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                            then_body: vec![IrStmt::SetLocal {
                                local: ok,
                                value: IrExpr::ConstI64(0),
                            }],
                            else_body: vec![IrStmt::Loop(vec![
                                IrStmt::If {
                                    cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                                    then_body: vec![IrStmt::Break],
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: ch,
                                    value: str_byte_expr(s, IrExpr::LocalGet(st)),
                                },
                                IrStmt::If {
                                    cond: bit_or(
                                        lt_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(48)),
                                        ge_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(58)),
                                    ),
                                    then_body: vec![
                                        IrStmt::SetLocal {
                                            local: ok,
                                            value: IrExpr::ConstI64(0),
                                        },
                                        IrStmt::Break,
                                    ],
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: acc,
                                    value: add_i64(
                                        mul_i64(IrExpr::LocalGet(acc), IrExpr::ConstI64(10)),
                                        sub_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(48)),
                                    ),
                                },
                                IrStmt::SetLocal {
                                    local: st,
                                    value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                                },
                            ])],
                        },
                        IrStmt::If {
                            cond: IrExpr::LocalGet(neg),
                            then_body: vec![IrStmt::SetLocal {
                                local: acc,
                                value: IrExpr::NegI64(Box::new(IrExpr::LocalGet(acc))),
                            }],
                            else_body: vec![],
                        },
                    ],
                });

                let res = fb.alloc_local("res", IrType::I64);
                let mut ok_b = Vec::new();
                let ok_v = fb.alloc_tagged_1(0, &Ty::I64, IrExpr::LocalGet(acc), &mut ok_b);
                ok_b.push(IrStmt::SetLocal {
                    local: res,
                    value: ok_v,
                });
                let err_sid = fb.lowerer.intern_str("invalid integer");
                let mut err_b = Vec::new();
                let err_v = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut err_b);
                err_b.push(IrStmt::SetLocal {
                    local: res,
                    value: err_v,
                });
                body.push(IrStmt::If {
                    cond: IrExpr::LocalGet(ok),
                    then_body: ok_b,
                    else_body: err_b,
                });
                body.push(IrStmt::Return(Some(IrExpr::LocalGet(res))));
            },
        );
        let _ = out;
        IrExpr::Call {
            fn_id: fid,
            args: vec![s_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_str_parse_f64(&mut self, s_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "str_parse_f64",
            &[("s", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let slen = fb.alloc_local("slen", IrType::I64);
                let st = fb.alloc_local("st", IrType::I64);
                let en = fb.alloc_local("en", IrType::I64);
                let neg = fb.alloc_local("neg", IrType::I64);
                let ok = fb.alloc_local("ok", IrType::I64);
                let seen_dot = fb.alloc_local("dot", IrType::I64);
                let seen_dig = fb.alloc_local("dig", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let acc = fb.alloc_local("acc", IrType::F64);
                let scale = fb.alloc_local("scale", IrType::F64);

                body.push(IrStmt::SetLocal {
                    local: slen,
                    value: str_len_expr(s),
                });
                body.push(IrStmt::SetLocal {
                    local: st,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: en,
                    value: IrExpr::LocalGet(slen),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(st)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: st,
                            value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1))),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: en,
                            value: sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));

                body.push(IrStmt::SetLocal {
                    local: neg,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: ok,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::SetLocal {
                    local: seen_dot,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: seen_dig,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: acc,
                    value: IrExpr::ConstF64(0.0),
                });
                body.push(IrStmt::SetLocal {
                    local: scale,
                    value: IrExpr::ConstF64(1.0),
                });

                body.push(IrStmt::If {
                    cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                    then_body: vec![IrStmt::SetLocal {
                        local: ok,
                        value: IrExpr::ConstI64(0),
                    }],
                    else_body: vec![
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(s, IrExpr::LocalGet(st)),
                        },
                        IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(45)),
                            then_body: vec![
                                IrStmt::SetLocal {
                                    local: neg,
                                    value: IrExpr::ConstI64(1),
                                },
                                IrStmt::SetLocal {
                                    local: st,
                                    value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                                },
                            ],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(43)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: st,
                                    value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                                }],
                                else_body: vec![],
                            }],
                        },
                        IrStmt::Loop(vec![
                            IrStmt::If {
                                cond: ge_i64(IrExpr::LocalGet(st), IrExpr::LocalGet(en)),
                                then_body: vec![IrStmt::Break],
                                else_body: vec![],
                            },
                            IrStmt::SetLocal {
                                local: ch,
                                value: str_byte_expr(s, IrExpr::LocalGet(st)),
                            },
                            IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(46)),
                                then_body: vec![IrStmt::If {
                                    cond: IrExpr::LocalGet(seen_dot),
                                    then_body: vec![
                                        IrStmt::SetLocal {
                                            local: ok,
                                            value: IrExpr::ConstI64(0),
                                        },
                                        IrStmt::Break,
                                    ],
                                    else_body: vec![IrStmt::SetLocal {
                                        local: seen_dot,
                                        value: IrExpr::ConstI64(1),
                                    }],
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: bit_and(
                                        ge_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(48)),
                                        lt_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(58)),
                                    ),
                                    then_body: vec![
                                        IrStmt::SetLocal {
                                            local: seen_dig,
                                            value: IrExpr::ConstI64(1),
                                        },
                                        IrStmt::SetLocal {
                                            local: acc,
                                            value: IrExpr::BinOp {
                                                op: IrBinOp::F64Add,
                                                lhs: Box::new(IrExpr::BinOp {
                                                    op: IrBinOp::F64Mul,
                                                    lhs: Box::new(IrExpr::LocalGet(acc)),
                                                    rhs: Box::new(IrExpr::ConstF64(10.0)),
                                                }),
                                                rhs: Box::new(IrExpr::Builtin {
                                                    op: BuiltinOp::I64ToF64,
                                                    args: vec![sub_i64(
                                                        IrExpr::LocalGet(ch),
                                                        IrExpr::ConstI64(48),
                                                    )],
                                                }),
                                            },
                                        },
                                        IrStmt::If {
                                            cond: IrExpr::LocalGet(seen_dot),
                                            then_body: vec![IrStmt::SetLocal {
                                                local: scale,
                                                value: IrExpr::BinOp {
                                                    op: IrBinOp::F64Mul,
                                                    lhs: Box::new(IrExpr::LocalGet(scale)),
                                                    rhs: Box::new(IrExpr::ConstF64(10.0)),
                                                },
                                            }],
                                            else_body: vec![],
                                        },
                                    ],
                                    else_body: vec![
                                        IrStmt::SetLocal {
                                            local: ok,
                                            value: IrExpr::ConstI64(0),
                                        },
                                        IrStmt::Break,
                                    ],
                                }],
                            },
                            IrStmt::SetLocal {
                                local: st,
                                value: add_i64(IrExpr::LocalGet(st), IrExpr::ConstI64(1)),
                            },
                        ]),
                    ],
                });

                body.push(IrStmt::SetLocal {
                    local: acc,
                    value: IrExpr::BinOp {
                        op: IrBinOp::F64Div,
                        lhs: Box::new(IrExpr::LocalGet(acc)),
                        rhs: Box::new(IrExpr::LocalGet(scale)),
                    },
                });
                body.push(IrStmt::If {
                    cond: IrExpr::LocalGet(neg),
                    then_body: vec![IrStmt::SetLocal {
                        local: acc,
                        value: IrExpr::NegF64(Box::new(IrExpr::LocalGet(acc))),
                    }],
                    else_body: vec![],
                });

                let res = fb.alloc_local("res", IrType::I64);
                let mut ok_b = Vec::new();
                let ok_v = fb.alloc_tagged_1(0, &Ty::F64, IrExpr::LocalGet(acc), &mut ok_b);
                ok_b.push(IrStmt::SetLocal {
                    local: res,
                    value: ok_v,
                });
                let err_sid = fb.lowerer.intern_str("invalid float");
                let mut err_b = Vec::new();
                let err_v = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut err_b);
                err_b.push(IrStmt::SetLocal {
                    local: res,
                    value: err_v,
                });
                body.push(IrStmt::If {
                    cond: bit_and(IrExpr::LocalGet(ok), IrExpr::LocalGet(seen_dig)),
                    then_body: ok_b,
                    else_body: err_b,
                });
                body.push(IrStmt::Return(Some(IrExpr::LocalGet(res))));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![s_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_hash_fnv64(&mut self, s_val: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        let s = self.alloc_local("__fnv_s", IrType::I64);
        let len = self.alloc_local("__fnv_l", IrType::I64);
        let h = self.alloc_local("__fnv_h", IrType::I64);
        let i = self.alloc_local("__fnv_i", IrType::I64);

        out.push(IrStmt::SetLocal { local: s, value: s_val });
        out.push(IrStmt::SetLocal {
            local: len,
            value: str_len_expr(s),
        });
        out.push(IrStmt::SetLocal {
            local: h,
            value: IrExpr::ConstI64(0xcbf2_9ce4_8422_2325_u64 as i64),
        });
        out.push(IrStmt::SetLocal {
            local: i,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(len)),
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            out_xor_mul_fnv(s, h, i),
            IrStmt::SetLocal {
                local: i,
                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
            },
        ]));
        IrExpr::LocalGet(h)
    }

    pub fn emit_rand_next(&mut self, seed_val: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        let z = self.alloc_local("__rng_z", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: z,
            value: add_i64(seed_val, IrExpr::ConstI64(0x9e37_79b9_7f4a_7c15_u64 as i64)),
        });
        out.push(IrStmt::SetLocal {
            local: z,
            value: mul_i64(
                bit_xor(IrExpr::LocalGet(z), shru(IrExpr::LocalGet(z), 30)),
                IrExpr::ConstI64(0xbf58_476d_1ce4_e5b9_u64 as i64),
            ),
        });
        out.push(IrStmt::SetLocal {
            local: z,
            value: mul_i64(
                bit_xor(IrExpr::LocalGet(z), shru(IrExpr::LocalGet(z), 27)),
                IrExpr::ConstI64(0x94d0_49bb_1331_11eb_u64 as i64),
            ),
        });
        bit_xor(IrExpr::LocalGet(z), shru(IrExpr::LocalGet(z), 31))
    }

    pub fn emit_hash_sha256(&mut self, s_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "hash_sha256",
            &[("s", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let len = fb.alloc_local("len", IrType::I64);
                let num_blocks = fb.alloc_local("nblk", IrType::I64);
                let pad_len = fb.alloc_local("plen", IrType::I64);
                let pad = fb.alloc_local("pad", IrType::I64);
                let ktab = fb.alloc_local("ktab", IrType::I64);
                let w = fb.alloc_local("w", IrType::I64);
                let h_arr = fb.alloc_local("h", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let blk = fb.alloc_local("blk", IrType::I64);
                let boff = fb.alloc_local("boff", IrType::I64);
                let bitlen = fb.alloc_local("bitlen", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: len,
                    value: str_len_expr(s),
                });
                // num_blocks = ((len + 9) + 63) / 64 = (len + 72) / 64
                body.push(IrStmt::SetLocal {
                    local: num_blocks,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64UDiv,
                        lhs: Box::new(add_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(72))),
                        rhs: Box::new(IrExpr::ConstI64(64)),
                    },
                });
                body.push(IrStmt::SetLocal {
                    local: pad_len,
                    value: mul_i64(IrExpr::LocalGet(num_blocks), IrExpr::ConstI64(64)),
                });
                body.push(IrStmt::SetLocal {
                    local: pad,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::LocalGet(pad_len)],
                    },
                });
                // Copy message & pad 0x80 + big-endian bit length
                body.push(IrStmt::If {
                    cond: lt_i64(IrExpr::ConstI64(0), IrExpr::LocalGet(len)),
                    then_body: vec![IrStmt::MemCopy {
                        dst: IrExpr::LocalGet(pad),
                        src: add_i64(IrExpr::LocalGet(s), IrExpr::ConstI64(8)),
                        len: IrExpr::LocalGet(len),
                    }],
                    else_body: vec![],
                });
                // Zero-fill padding bytes `pad[len + 1 .. pad_len - 8]` (realloc/tcache is not zeroed!)
                body.push(IrStmt::StoreU8 {
                    ptr: add_i64(IrExpr::LocalGet(pad), IrExpr::LocalGet(len)),
                    value: IrExpr::ConstI64(0x80),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: add_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(1)),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(
                            IrExpr::LocalGet(i),
                            sub_i64(IrExpr::LocalGet(pad_len), IrExpr::ConstI64(8)),
                        ),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::StoreU8 {
                        ptr: add_i64(IrExpr::LocalGet(pad), IrExpr::LocalGet(i)),
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));
                body.push(IrStmt::SetLocal {
                    local: bitlen,
                    value: mul_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(8)),
                });
                for bidx in 0..8i64 {
                    let shift = 56 - bidx * 8;
                    let byte_val = bit_and(shru(IrExpr::LocalGet(bitlen), shift), IrExpr::ConstI64(0xFF));
                    body.push(IrStmt::StoreU8 {
                        ptr: add_i64(
                            IrExpr::LocalGet(pad),
                            sub_i64(IrExpr::LocalGet(pad_len), IrExpr::ConstI64(8 - bidx)),
                        ),
                        value: byte_val,
                    });
                }

                // Allocate K[64], W[64], H[8]
                body.push(IrStmt::SetLocal {
                    local: ktab,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(512)],
                    },
                });
                for (idx, kval) in SHA256_K.iter().enumerate() {
                    body.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(ktab),
                        offset: (idx * 8) as i32,
                        value: IrExpr::ConstI64(*kval),
                    });
                }
                body.push(IrStmt::SetLocal {
                    local: w,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(512)],
                    },
                });
                body.push(IrStmt::SetLocal {
                    local: h_arr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(64)],
                    },
                });
                for (idx, hval) in SHA256_H0.iter().enumerate() {
                    body.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(h_arr),
                        offset: (idx * 8) as i32,
                        value: IrExpr::ConstI64(*hval),
                    });
                }

                let load_arr = |arr: LocalId, idx_expr: IrExpr| -> IrExpr {
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![add_i64(
                            IrExpr::LocalGet(arr),
                            mul_i64(idx_expr, IrExpr::ConstI64(8)),
                        )],
                    }
                };
                let store_arr = |arr: LocalId, idx_expr: IrExpr, val: IrExpr| -> IrStmt {
                    IrStmt::StoreI64 {
                        ptr: add_i64(
                            IrExpr::LocalGet(arr),
                            mul_i64(idx_expr, IrExpr::ConstI64(8)),
                        ),
                        offset: 0,
                        value: val,
                    }
                };
                let pad_u8 = |off_expr: IrExpr| -> IrExpr {
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadU8,
                        args: vec![add_i64(IrExpr::LocalGet(pad), off_expr)],
                    }
                };

                let a = fb.alloc_local("a", IrType::I64);
                let b = fb.alloc_local("b", IrType::I64);
                let c = fb.alloc_local("c", IrType::I64);
                let d = fb.alloc_local("d", IrType::I64);
                let e = fb.alloc_local("e", IrType::I64);
                let f = fb.alloc_local("f", IrType::I64);
                let g = fb.alloc_local("g", IrType::I64);
                let h = fb.alloc_local("hv", IrType::I64);
                let s0 = fb.alloc_local("s0", IrType::I64);
                let s1 = fb.alloc_local("s1", IrType::I64);
                let w15 = fb.alloc_local("w15", IrType::I64);
                let w2 = fb.alloc_local("w2", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let maj = fb.alloc_local("maj", IrType::I64);
                let t1 = fb.alloc_local("t1", IrType::I64);
                let t2 = fb.alloc_local("t2", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: blk,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(blk), IrExpr::LocalGet(num_blocks)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: boff,
                        value: mul_i64(IrExpr::LocalGet(blk), IrExpr::ConstI64(64)),
                    },
                    // Load W[0..15]
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(16)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        {
                            let base = add_i64(
                                IrExpr::LocalGet(boff),
                                mul_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(4)),
                            );
                            let word = bit_or(
                                bit_or(
                                    shl(pad_u8(base.clone()), 24),
                                    shl(pad_u8(add_i64(base.clone(), IrExpr::ConstI64(1))), 16),
                                ),
                                bit_or(
                                    shl(pad_u8(add_i64(base.clone(), IrExpr::ConstI64(2))), 8),
                                    pad_u8(add_i64(base, IrExpr::ConstI64(3))),
                                ),
                            );
                            store_arr(w, IrExpr::LocalGet(i), mask32(word))
                        },
                        IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        },
                    ]),
                    // Extend W[16..63]
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::ConstI64(16),
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(64)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: w15,
                            value: load_arr(w, sub_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(15))),
                        },
                        IrStmt::SetLocal {
                            local: w2,
                            value: load_arr(w, sub_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(2))),
                        },
                        IrStmt::SetLocal {
                            local: s0,
                            value: mask32(bit_xor(
                                bit_xor(
                                    rotr32(IrExpr::LocalGet(w15), 7),
                                    rotr32(IrExpr::LocalGet(w15), 18),
                                ),
                                shru(IrExpr::LocalGet(w15), 3),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: s1,
                            value: mask32(bit_xor(
                                bit_xor(
                                    rotr32(IrExpr::LocalGet(w2), 17),
                                    rotr32(IrExpr::LocalGet(w2), 19),
                                ),
                                shru(IrExpr::LocalGet(w2), 10),
                            )),
                        },
                        store_arr(
                            w,
                            IrExpr::LocalGet(i),
                            mask32(add_i64(
                                add_i64(
                                    load_arr(w, sub_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(16))),
                                    IrExpr::LocalGet(s0),
                                ),
                                add_i64(
                                    load_arr(w, sub_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(7))),
                                    IrExpr::LocalGet(s1),
                                ),
                            )),
                        ),
                        IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        },
                    ]),
                    // Init working vars a..h
                    IrStmt::SetLocal {
                        local: a,
                        value: load_arr(h_arr, IrExpr::ConstI64(0)),
                    },
                    IrStmt::SetLocal {
                        local: b,
                        value: load_arr(h_arr, IrExpr::ConstI64(1)),
                    },
                    IrStmt::SetLocal {
                        local: c,
                        value: load_arr(h_arr, IrExpr::ConstI64(2)),
                    },
                    IrStmt::SetLocal {
                        local: d,
                        value: load_arr(h_arr, IrExpr::ConstI64(3)),
                    },
                    IrStmt::SetLocal {
                        local: e,
                        value: load_arr(h_arr, IrExpr::ConstI64(4)),
                    },
                    IrStmt::SetLocal {
                        local: f,
                        value: load_arr(h_arr, IrExpr::ConstI64(5)),
                    },
                    IrStmt::SetLocal {
                        local: g,
                        value: load_arr(h_arr, IrExpr::ConstI64(6)),
                    },
                    IrStmt::SetLocal {
                        local: h,
                        value: load_arr(h_arr, IrExpr::ConstI64(7)),
                    },
                    // 64 rounds
                    IrStmt::SetLocal {
                        local: i,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(64)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: s1,
                            value: mask32(bit_xor(
                                bit_xor(
                                    rotr32(IrExpr::LocalGet(e), 6),
                                    rotr32(IrExpr::LocalGet(e), 11),
                                ),
                                rotr32(IrExpr::LocalGet(e), 25),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: mask32(bit_xor(
                                bit_and(IrExpr::LocalGet(e), IrExpr::LocalGet(f)),
                                bit_and(
                                    bit_xor(IrExpr::LocalGet(e), IrExpr::ConstI64(0xFFFF_FFFF)),
                                    IrExpr::LocalGet(g),
                                ),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: t1,
                            value: mask32(add_i64(
                                add_i64(
                                    add_i64(IrExpr::LocalGet(h), IrExpr::LocalGet(s1)),
                                    IrExpr::LocalGet(ch),
                                ),
                                add_i64(
                                    load_arr(ktab, IrExpr::LocalGet(i)),
                                    load_arr(w, IrExpr::LocalGet(i)),
                                ),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: s0,
                            value: mask32(bit_xor(
                                bit_xor(
                                    rotr32(IrExpr::LocalGet(a), 2),
                                    rotr32(IrExpr::LocalGet(a), 13),
                                ),
                                rotr32(IrExpr::LocalGet(a), 22),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: maj,
                            value: mask32(bit_xor(
                                bit_xor(
                                    bit_and(IrExpr::LocalGet(a), IrExpr::LocalGet(b)),
                                    bit_and(IrExpr::LocalGet(a), IrExpr::LocalGet(c)),
                                ),
                                bit_and(IrExpr::LocalGet(b), IrExpr::LocalGet(c)),
                            )),
                        },
                        IrStmt::SetLocal {
                            local: t2,
                            value: mask32(add_i64(IrExpr::LocalGet(s0), IrExpr::LocalGet(maj))),
                        },
                        IrStmt::SetLocal {
                            local: h,
                            value: IrExpr::LocalGet(g),
                        },
                        IrStmt::SetLocal {
                            local: g,
                            value: IrExpr::LocalGet(f),
                        },
                        IrStmt::SetLocal {
                            local: f,
                            value: IrExpr::LocalGet(e),
                        },
                        IrStmt::SetLocal {
                            local: e,
                            value: mask32(add_i64(IrExpr::LocalGet(d), IrExpr::LocalGet(t1))),
                        },
                        IrStmt::SetLocal {
                            local: d,
                            value: IrExpr::LocalGet(c),
                        },
                        IrStmt::SetLocal {
                            local: c,
                            value: IrExpr::LocalGet(b),
                        },
                        IrStmt::SetLocal {
                            local: b,
                            value: IrExpr::LocalGet(a),
                        },
                        IrStmt::SetLocal {
                            local: a,
                            value: mask32(add_i64(IrExpr::LocalGet(t1), IrExpr::LocalGet(t2))),
                        },
                        IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        },
                    ]),
                    // Add chunk to H[0..8]
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(0),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(0)),
                            IrExpr::LocalGet(a),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(1),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(1)),
                            IrExpr::LocalGet(b),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(2),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(2)),
                            IrExpr::LocalGet(c),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(3),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(3)),
                            IrExpr::LocalGet(d),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(4),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(4)),
                            IrExpr::LocalGet(e),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(5),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(5)),
                            IrExpr::LocalGet(f),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(6),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(6)),
                            IrExpr::LocalGet(g),
                        )),
                    ),
                    store_arr(
                        h_arr,
                        IrExpr::ConstI64(7),
                        mask32(add_i64(
                            load_arr(h_arr, IrExpr::ConstI64(7)),
                            IrExpr::LocalGet(h),
                        )),
                    ),
                    IrStmt::SetLocal {
                        local: blk,
                        value: add_i64(IrExpr::LocalGet(blk), IrExpr::ConstI64(1)),
                    },
                ]));

                // Convert H[0..8] -> 64 hex chars
                let out_str = fb.alloc_local("hex", IrType::I64);
                let nib = fb.alloc_local("nib", IrType::I64);
                let hex_digits = fb.lowerer.intern_str("0123456789abcdef");
                body.push(IrStmt::SetLocal {
                    local: out_str,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(72)],
                    },
                });
                body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(out_str),
                    offset: 0,
                    value: IrExpr::ConstI64(64),
                });
                for widx in 0..8usize {
                    let wv = load_arr(h_arr, IrExpr::ConstI64(widx as i64));
                    for nidx in 0..8usize {
                        let shift = ((7 - nidx) * 4) as i64;
                        let pos = (widx * 8 + nidx) as i64;
                        body.push(IrStmt::SetLocal {
                            local: nib,
                            value: bit_and(shru(wv.clone(), shift), IrExpr::ConstI64(0xF)),
                        });
                        body.push(store_str_byte(
                            out_str,
                            IrExpr::ConstI64(pos),
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadU8,
                                args: vec![add_i64(
                                    add_i64(IrExpr::StrConst(hex_digits), IrExpr::ConstI64(8)),
                                    IrExpr::LocalGet(nib),
                                )],
                            },
                        ));
                    }
                }
                // Free scratch allocations before returning
                for scratch in [pad, ktab, w, h_arr] {
                    body.push(IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::Free,
                        args: vec![IrExpr::LocalGet(scratch)],
                    }));
                }
                body.push(IrStmt::Return(Some(IrExpr::LocalGet(out_str))));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![s_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_escape(&mut self, s_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_escape",
            &[("s", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let len = fb.alloc_local("len", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let olen = fb.alloc_local("olen", IrType::I64);
                let dst = fb.alloc_local("dst", IrType::I64);
                let pos = fb.alloc_local("pos", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: len,
                    value: str_len_expr(s),
                });
                body.push(IrStmt::SetLocal {
                    local: olen,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                });
                let needs_esc = |c: LocalId| -> IrExpr {
                    bit_or(
                        bit_or(
                            eq_i64(IrExpr::LocalGet(c), IrExpr::ConstI64(34)), // '"'
                            eq_i64(IrExpr::LocalGet(c), IrExpr::ConstI64(92)), // '\\'
                        ),
                        bit_or(
                            eq_i64(IrExpr::LocalGet(c), IrExpr::ConstI64(10)), // '\n'
                            bit_or(
                                eq_i64(IrExpr::LocalGet(c), IrExpr::ConstI64(13)), // '\r'
                                eq_i64(IrExpr::LocalGet(c), IrExpr::ConstI64(9)),  // '\t'
                            ),
                        ),
                    )
                };
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(len)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::SetLocal {
                        local: olen,
                        value: add_i64(
                            IrExpr::LocalGet(olen),
                            IrExpr::ConstI64(1),
                        ),
                    },
                    IrStmt::If {
                        cond: needs_esc(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: olen,
                            value: add_i64(IrExpr::LocalGet(olen), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));

                let emit_two = |code: i64| -> Vec<IrStmt> {
                    vec![
                        store_str_byte(dst, IrExpr::LocalGet(pos), IrExpr::ConstI64(92)),
                        store_str_byte(
                            dst,
                            add_i64(IrExpr::LocalGet(pos), IrExpr::ConstI64(1)),
                            IrExpr::ConstI64(code),
                        ),
                        IrStmt::SetLocal {
                            local: pos,
                            value: add_i64(IrExpr::LocalGet(pos), IrExpr::ConstI64(2)),
                        },
                    ]
                };

                body.push(IrStmt::If {
                    cond: eq_i64(IrExpr::LocalGet(olen), IrExpr::LocalGet(len)),
                    then_body: vec![IrStmt::Return(Some(IrExpr::LocalGet(s)))],
                    else_body: vec![],
                });
                body.push(IrStmt::SetLocal {
                    local: dst,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![add_i64(IrExpr::LocalGet(olen), IrExpr::ConstI64(8))],
                    },
                });
                body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst),
                    offset: 0,
                    value: IrExpr::LocalGet(olen),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(len)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                        then_body: emit_two(34),
                        else_body: vec![IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                            then_body: emit_two(92),
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(10)),
                                then_body: emit_two(110),
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(13)),
                                    then_body: emit_two(114),
                                    else_body: vec![IrStmt::If {
                                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(9)),
                                        then_body: emit_two(116),
                                        else_body: vec![
                                            store_str_byte(
                                                dst,
                                                IrExpr::LocalGet(pos),
                                                IrExpr::LocalGet(ch),
                                            ),
                                            IrStmt::SetLocal {
                                                local: pos,
                                                value: add_i64(
                                                    IrExpr::LocalGet(pos),
                                                    IrExpr::ConstI64(1),
                                                ),
                                            },
                                        ],
                                    }],
                                }],
                            }],
                        }],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));
                body.push(IrStmt::Return(Some(IrExpr::LocalGet(dst))));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![s_val],
            ret_ty: IrType::I64,
        }
    }

    /// Scans a flat JSON object `{ ... }` for `"key": <raw_val>` at nesting depth 1.
    pub fn emit_json_get_raw(&mut self, json_val: IrExpr, key_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_get_raw",
            &[("json", IrType::I64), ("key", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let js = LocalId(0);
                let key = LocalId(1);
                let jlen = fb.alloc_local("jlen", IrType::I64);
                let klen = fb.alloc_local("klen", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let in_str = fb.alloc_local("in_str", IrType::I64);
                let esc = fb.alloc_local("esc", IrType::I64);
                let depth = fb.alloc_local("depth", IrType::I64);
                let expect_key = fb.alloc_local("exp_k", IrType::I64);
                let key_start = fb.alloc_local("kst", IrType::I64);
                let key_end = fb.alloc_local("ken", IrType::I64);
                let val_start = fb.alloc_local("vst", IrType::I64);
                let val_end = fb.alloc_local("ven", IrType::I64);
                let kmatch = fb.alloc_local("km", IrType::I64);
                let j = fb.alloc_local("j", IrType::I64);
                let res = fb.alloc_local("res", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: jlen,
                    value: str_len_expr(js),
                });
                body.push(IrStmt::SetLocal {
                    local: klen,
                    value: str_len_expr(key),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                });
                // Skip leading whitespace
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(js, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                // Must start with '{'
                let not_obj_sid = fb.lowerer.intern_str("expected JSON object `{...}`");
                let mut not_obj_b = Vec::new();
                let err_obj = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(not_obj_sid), &mut not_obj_b);
                not_obj_b.push(IrStmt::Return(Some(err_obj)));
                body.push(IrStmt::If {
                    cond: bit_or(
                        ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        ne_i64(str_byte_expr(js, IrExpr::LocalGet(i)), IrExpr::ConstI64(123)),
                    ),
                    then_body: not_obj_b,
                    else_body: vec![],
                });

                body.push(IrStmt::SetLocal {
                    local: i,
                    value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                });
                body.push(IrStmt::SetLocal {
                    local: depth,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::SetLocal {
                    local: expect_key,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(0),
                });

                // Main scan at depth == 1
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    // Skip whitespace
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(js, IrExpr::LocalGet(i)),
                        },
                        IrStmt::If {
                            cond: is_ws_expr(ch),
                            then_body: vec![IrStmt::SetLocal {
                                local: i,
                                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        },
                    ]),
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(js, IrExpr::LocalGet(i)),
                    },
                    // If '}' -> end of object
                    IrStmt::If {
                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(125)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    // Expecting a quoted key `"..."`
                    IrStmt::If {
                        cond: ne_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                        then_body: vec![
                            IrStmt::SetLocal {
                                local: i,
                                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                            },
                            IrStmt::Continue,
                        ],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                    IrStmt::SetLocal {
                        local: key_start,
                        value: IrExpr::LocalGet(i),
                    },
                    IrStmt::SetLocal {
                        local: esc,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(js, IrExpr::LocalGet(i)),
                        },
                        IrStmt::If {
                            cond: IrExpr::LocalGet(esc),
                            then_body: vec![IrStmt::SetLocal {
                                local: esc,
                                value: IrExpr::ConstI64(0),
                            }],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: esc,
                                    value: IrExpr::ConstI64(1),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                                    then_body: vec![IrStmt::Break],
                                    else_body: vec![],
                                }],
                            }],
                        },
                        IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        },
                    ]),
                    IrStmt::SetLocal {
                        local: key_end,
                        value: IrExpr::LocalGet(i),
                    },
                    IrStmt::If {
                        cond: lt_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        then_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                    // Check if key equals target `key`
                    IrStmt::SetLocal {
                        local: kmatch,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::If {
                        cond: eq_i64(
                            sub_i64(IrExpr::LocalGet(key_end), IrExpr::LocalGet(key_start)),
                            IrExpr::LocalGet(klen),
                        ),
                        then_body: vec![
                            IrStmt::SetLocal {
                                local: kmatch,
                                value: IrExpr::ConstI64(1),
                            },
                            IrStmt::SetLocal {
                                local: j,
                                value: IrExpr::ConstI64(0),
                            },
                            IrStmt::Loop(vec![
                                IrStmt::If {
                                    cond: ge_i64(IrExpr::LocalGet(j), IrExpr::LocalGet(klen)),
                                    then_body: vec![IrStmt::Break],
                                    else_body: vec![],
                                },
                                IrStmt::If {
                                    cond: ne_i64(
                                        str_byte_expr(
                                            js,
                                            add_i64(IrExpr::LocalGet(key_start), IrExpr::LocalGet(j)),
                                        ),
                                        str_byte_expr(key, IrExpr::LocalGet(j)),
                                    ),
                                    then_body: vec![
                                        IrStmt::SetLocal {
                                            local: kmatch,
                                            value: IrExpr::ConstI64(0),
                                        },
                                        IrStmt::Break,
                                    ],
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: j,
                                    value: add_i64(IrExpr::LocalGet(j), IrExpr::ConstI64(1)),
                                },
                            ]),
                        ],
                        else_body: vec![],
                    },
                    // Skip whitespace then ':' then whitespace
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(js, IrExpr::LocalGet(i)),
                        },
                        IrStmt::If {
                            cond: is_ws_expr(ch),
                            then_body: vec![IrStmt::SetLocal {
                                local: i,
                                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        },
                    ]),
                    IrStmt::If {
                        cond: bit_or(
                            ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            ne_i64(str_byte_expr(js, IrExpr::LocalGet(i)), IrExpr::ConstI64(58)),
                        ),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(js, IrExpr::LocalGet(i)),
                        },
                        IrStmt::If {
                            cond: is_ws_expr(ch),
                            then_body: vec![IrStmt::SetLocal {
                                local: i,
                                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        },
                    ]),
                    // Scan value until ',' or '}' at depth == 1 outside strings
                    IrStmt::SetLocal {
                        local: val_start,
                        value: IrExpr::LocalGet(i),
                    },
                    IrStmt::SetLocal {
                        local: depth,
                        value: IrExpr::ConstI64(1),
                    },
                    IrStmt::SetLocal {
                        local: in_str,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::SetLocal {
                        local: esc,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(js, IrExpr::LocalGet(i)),
                        },
                        IrStmt::If {
                            cond: IrExpr::LocalGet(in_str),
                            then_body: vec![IrStmt::If {
                                cond: IrExpr::LocalGet(esc),
                                then_body: vec![IrStmt::SetLocal {
                                    local: esc,
                                    value: IrExpr::ConstI64(0),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: esc,
                                        value: IrExpr::ConstI64(1),
                                    }],
                                    else_body: vec![IrStmt::If {
                                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                                        then_body: vec![IrStmt::SetLocal {
                                            local: in_str,
                                            value: IrExpr::ConstI64(0),
                                        }],
                                        else_body: vec![],
                                    }],
                                }],
                            }],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: in_str,
                                    value: IrExpr::ConstI64(1),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: bit_or(
                                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(123)),
                                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(91)),
                                    ),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: depth,
                                        value: add_i64(IrExpr::LocalGet(depth), IrExpr::ConstI64(1)),
                                    }],
                                    else_body: vec![IrStmt::If {
                                        cond: bit_or(
                                            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(125)),
                                            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(93)),
                                        ),
                                        then_body: vec![
                                            IrStmt::If {
                                                cond: bit_and(
                                                    eq_i64(
                                                        IrExpr::LocalGet(depth),
                                                        IrExpr::ConstI64(1),
                                                    ),
                                                    eq_i64(
                                                        IrExpr::LocalGet(ch),
                                                        IrExpr::ConstI64(125),
                                                    ),
                                                ),
                                                then_body: vec![IrStmt::Break],
                                                else_body: vec![],
                                            },
                                            IrStmt::SetLocal {
                                                local: depth,
                                                value: sub_i64(
                                                    IrExpr::LocalGet(depth),
                                                    IrExpr::ConstI64(1),
                                                ),
                                            },
                                        ],
                                        else_body: vec![IrStmt::If {
                                            cond: bit_and(
                                                eq_i64(
                                                    IrExpr::LocalGet(depth),
                                                    IrExpr::ConstI64(1),
                                                ),
                                                eq_i64(
                                                    IrExpr::LocalGet(ch),
                                                    IrExpr::ConstI64(44),
                                                ),
                                            ),
                                            then_body: vec![IrStmt::Break],
                                            else_body: vec![],
                                        }],
                                    }],
                                }],
                            }],
                        },
                        IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        },
                    ]),
                    // Trim trailing ws on [val_start..i]
                    IrStmt::If {
                        cond: IrExpr::LocalGet(kmatch),
                        then_body: {
                            let mut kb = vec![IrStmt::SetLocal {
                                local: val_end,
                                value: IrExpr::LocalGet(i),
                            }];
                            kb.push(IrStmt::Loop(vec![
                                IrStmt::If {
                                    cond: ge_i64(IrExpr::LocalGet(val_start), IrExpr::LocalGet(val_end)),
                                    then_body: vec![IrStmt::Break],
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: ch,
                                    value: str_byte_expr(
                                        js,
                                        sub_i64(IrExpr::LocalGet(val_end), IrExpr::ConstI64(1)),
                                    ),
                                },
                                IrStmt::If {
                                    cond: is_ws_expr(ch),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: val_end,
                                        value: sub_i64(IrExpr::LocalGet(val_end), IrExpr::ConstI64(1)),
                                    }],
                                    else_body: vec![IrStmt::Break],
                                },
                            ]));
                            let sl = fb.emit_str_slice_raw(
                                js,
                                IrExpr::LocalGet(val_start),
                                IrExpr::LocalGet(val_end),
                                &mut kb,
                            );
                            let ok_v = fb.alloc_tagged_1(0, &Ty::Str, sl, &mut kb);
                            kb.push(IrStmt::Return(Some(ok_v)));
                            kb
                        },
                        else_body: vec![],
                    },
                    IrStmt::If {
                        cond: lt_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(jlen)),
                        then_body: vec![IrStmt::If {
                            cond: eq_i64(str_byte_expr(js, IrExpr::LocalGet(i)), IrExpr::ConstI64(44)),
                            then_body: vec![IrStmt::SetLocal {
                                local: i,
                                value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                    IrStmt::SetLocal {
                        local: expect_key,
                        value: IrExpr::LocalGet(expect_key),
                    },
                ]));

                let miss_prefix = fb.lowerer.intern_str("missing JSON key: ");
                let mut miss_msg_b = Vec::new();
                let miss_msg = fb.emit_str_concat(
                    IrExpr::StrConst(miss_prefix),
                    IrExpr::LocalGet(key),
                    &mut miss_msg_b,
                );
                let err_v = fb.alloc_tagged_1(1, &Ty::Str, miss_msg, &mut miss_msg_b);
                miss_msg_b.push(IrStmt::Return(Some(err_v)));
                body.extend(miss_msg_b);
                let _ = res;
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![json_val, key_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_unquote_raw(&mut self, raw_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_unquote_raw",
            &[("raw", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw = LocalId(0);
                let len = fb.alloc_local("len", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let dst = fb.alloc_local("dst", IrType::I64);
                let pos = fb.alloc_local("pos", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let esc = fb.alloc_local("esc", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: len,
                    value: str_len_expr(raw),
                });
                let mut err_b = Vec::new();
                let err_sid = fb.lowerer.intern_str("expected JSON string literal");
                let err_v = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut err_b);
                err_b.push(IrStmt::Return(Some(err_v)));
                body.push(IrStmt::If {
                    cond: bit_or(
                        lt_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(2)),
                        bit_or(
                            ne_i64(str_byte_expr(raw, IrExpr::ConstI64(0)), IrExpr::ConstI64(34)),
                            ne_i64(
                                str_byte_expr(raw, sub_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(1))),
                                IrExpr::ConstI64(34),
                            ),
                        ),
                    ),
                    then_body: err_b,
                    else_body: vec![],
                });

                body.push(IrStmt::SetLocal {
                    local: dst,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![add_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(8))],
                    },
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: esc,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(
                            IrExpr::LocalGet(i),
                            sub_i64(IrExpr::LocalGet(len), IrExpr::ConstI64(1)),
                        ),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(raw, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: IrExpr::LocalGet(esc),
                        then_body: vec![
                            IrStmt::SetLocal {
                                local: esc,
                                value: IrExpr::ConstI64(0),
                            },
                            IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(110)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: ch,
                                    value: IrExpr::ConstI64(10),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(114)),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: ch,
                                        value: IrExpr::ConstI64(13),
                                    }],
                                    else_body: vec![IrStmt::If {
                                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(116)),
                                        then_body: vec![IrStmt::SetLocal {
                                            local: ch,
                                            value: IrExpr::ConstI64(9),
                                        }],
                                        else_body: vec![],
                                    }],
                                }],
                            },
                            store_str_byte(dst, IrExpr::LocalGet(pos), IrExpr::LocalGet(ch)),
                            IrStmt::SetLocal {
                                local: pos,
                                value: add_i64(IrExpr::LocalGet(pos), IrExpr::ConstI64(1)),
                            },
                        ],
                        else_body: vec![IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                            then_body: vec![IrStmt::SetLocal {
                                local: esc,
                                value: IrExpr::ConstI64(1),
                            }],
                            else_body: vec![
                                store_str_byte(dst, IrExpr::LocalGet(pos), IrExpr::LocalGet(ch)),
                                IrStmt::SetLocal {
                                    local: pos,
                                    value: add_i64(IrExpr::LocalGet(pos), IrExpr::ConstI64(1)),
                                },
                            ],
                        }],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));
                body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst),
                    offset: 0,
                    value: IrExpr::LocalGet(pos),
                });
                let ok_v = fb.alloc_tagged_1(0, &Ty::Str, IrExpr::LocalGet(dst), body);
                body.push(IrStmt::Return(Some(ok_v)));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![raw_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_get_str(&mut self, json_val: IrExpr, key_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_get_str",
            &[("json", IrType::I64), ("key", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw_res = fb.alloc_local("rr", IrType::I64);
                let call = fb.emit_json_get_raw(IrExpr::LocalGet(LocalId(0)), IrExpr::LocalGet(LocalId(1)));
                body.push(IrStmt::SetLocal {
                    local: raw_res,
                    value: call,
                });
                let mut ok_b = Vec::new();
                let uq = fb.emit_json_unquote_raw(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(8),
                    args: vec![IrExpr::LocalGet(raw_res)],
                });
                ok_b.push(IrStmt::Return(Some(uq)));
                body.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_res)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::Return(Some(IrExpr::LocalGet(raw_res)))],
                });
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![json_val, key_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_get_i64(&mut self, json_val: IrExpr, key_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_get_i64",
            &[("json", IrType::I64), ("key", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw_res = fb.alloc_local("rr", IrType::I64);
                let call = fb.emit_json_get_raw(IrExpr::LocalGet(LocalId(0)), IrExpr::LocalGet(LocalId(1)));
                body.push(IrStmt::SetLocal {
                    local: raw_res,
                    value: call,
                });
                let mut ok_b = Vec::new();
                let parsed = fb.emit_str_parse_i64_helper(
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(raw_res)],
                    },
                    &mut ok_b,
                );
                ok_b.push(IrStmt::Return(Some(parsed)));
                body.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_res)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::Return(Some(IrExpr::LocalGet(raw_res)))],
                });
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![json_val, key_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_get_f64(&mut self, json_val: IrExpr, key_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_get_f64",
            &[("json", IrType::I64), ("key", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw_res = fb.alloc_local("rr", IrType::I64);
                let call = fb.emit_json_get_raw(IrExpr::LocalGet(LocalId(0)), IrExpr::LocalGet(LocalId(1)));
                body.push(IrStmt::SetLocal {
                    local: raw_res,
                    value: call,
                });
                let mut ok_b = Vec::new();
                let parsed = fb.emit_str_parse_f64(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(8),
                    args: vec![IrExpr::LocalGet(raw_res)],
                });
                ok_b.push(IrStmt::Return(Some(parsed)));
                body.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_res)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::Return(Some(IrExpr::LocalGet(raw_res)))],
                });
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![json_val, key_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_parse_bool_raw(&mut self, raw_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_parse_bool_raw",
            &[("raw", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw = LocalId(0);
                let true_sid = fb.lowerer.intern_str("true");
                let false_sid = fb.lowerer.intern_str("false");
                let err_sid = fb.lowerer.intern_str("expected JSON bool");

                let mut tb = Vec::new();
                let tv = fb.alloc_tagged_1(0, &Ty::Bool, IrExpr::ConstI64(1), &mut tb);
                tb.push(IrStmt::Return(Some(tv)));

                let mut fb_b = Vec::new();
                let fv = fb.alloc_tagged_1(0, &Ty::Bool, IrExpr::ConstI64(0), &mut fb_b);
                fb_b.push(IrStmt::Return(Some(fv)));

                let mut eb = Vec::new();
                let ev = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut eb);
                eb.push(IrStmt::Return(Some(ev)));

                body.push(IrStmt::If {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::StrEq,
                        args: vec![IrExpr::LocalGet(raw), IrExpr::StrConst(true_sid)],
                    },
                    then_body: tb,
                    else_body: vec![IrStmt::If {
                        cond: IrExpr::Builtin {
                            op: BuiltinOp::StrEq,
                            args: vec![IrExpr::LocalGet(raw), IrExpr::StrConst(false_sid)],
                        },
                        then_body: fb_b,
                        else_body: eb,
                    }],
                });
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![raw_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_get_bool(&mut self, json_val: IrExpr, key_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_get_bool",
            &[("json", IrType::I64), ("key", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let raw_res = fb.alloc_local("rr", IrType::I64);
                let call = fb.emit_json_get_raw(IrExpr::LocalGet(LocalId(0)), IrExpr::LocalGet(LocalId(1)));
                body.push(IrStmt::SetLocal {
                    local: raw_res,
                    value: call,
                });
                let mut ok_b = Vec::new();
                let parsed = fb.emit_json_parse_bool_raw(IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(8),
                    args: vec![IrExpr::LocalGet(raw_res)],
                });
                ok_b.push(IrStmt::Return(Some(parsed)));
                body.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_res)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::Return(Some(IrExpr::LocalGet(raw_res)))],
                });
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![json_val, key_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_array_items(&mut self, arr_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_array_items",
            &[("arr", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let len = fb.alloc_local("len", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let en = fb.alloc_local("en", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let depth = fb.alloc_local("depth", IrType::I64);
                let in_str = fb.alloc_local("in_str", IrType::I64);
                let esc = fb.alloc_local("esc", IrType::I64);
                let est = fb.alloc_local("est", IrType::I64);
                let een = fb.alloc_local("een", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: len,
                    value: str_len_expr(s),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: en,
                    value: IrExpr::LocalGet(len),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1))),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: en,
                            value: sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));

                let err_sid = fb.lowerer.intern_str("expected JSON array `[...]`");
                let mut eb = Vec::new();
                let ev = fb.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut eb);
                eb.push(IrStmt::Return(Some(ev)));
                body.push(IrStmt::If {
                    cond: bit_or(
                        lt_i64(sub_i64(IrExpr::LocalGet(en), IrExpr::LocalGet(i)), IrExpr::ConstI64(2)),
                        bit_or(
                            ne_i64(str_byte_expr(s, IrExpr::LocalGet(i)), IrExpr::ConstI64(91)),
                            ne_i64(
                                str_byte_expr(s, sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1))),
                                IrExpr::ConstI64(93),
                            ),
                        ),
                    ),
                    then_body: eb,
                    else_body: vec![],
                });

                let list_loc = fb.emit_list_alloc(0, 4, body);
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                });
                body.push(IrStmt::SetLocal {
                    local: en,
                    value: sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1)),
                });
                // Skip ws inside '['
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));

                let mut empty_ret = Vec::new();
                let empty_ok = fb.alloc_tagged_1(
                    0,
                    &Ty::List(Box::new(Ty::Str)),
                    IrExpr::LocalGet(list_loc),
                    &mut empty_ret,
                );
                empty_ret.push(IrStmt::Return(Some(empty_ok)));
                body.push(IrStmt::If {
                    cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                    then_body: empty_ret,
                    else_body: vec![],
                });

                body.push(IrStmt::SetLocal {
                    local: est,
                    value: IrExpr::LocalGet(i),
                });
                body.push(IrStmt::SetLocal {
                    local: depth,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: in_str,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: esc,
                    value: IrExpr::ConstI64(0),
                });

                let mut emit_push = |b: &mut Vec<IrStmt>, end_expr: IrExpr| {
                    b.push(IrStmt::SetLocal {
                        local: een,
                        value: end_expr,
                    });
                    b.push(IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(est), IrExpr::LocalGet(een)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(s, IrExpr::LocalGet(est)),
                        },
                        IrStmt::If {
                            cond: is_ws_expr(ch),
                            then_body: vec![IrStmt::SetLocal {
                                local: est,
                                value: add_i64(IrExpr::LocalGet(est), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        },
                    ]));
                    b.push(IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: ge_i64(IrExpr::LocalGet(est), IrExpr::LocalGet(een)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: str_byte_expr(s, sub_i64(IrExpr::LocalGet(een), IrExpr::ConstI64(1))),
                        },
                        IrStmt::If {
                            cond: is_ws_expr(ch),
                            then_body: vec![IrStmt::SetLocal {
                                local: een,
                                value: sub_i64(IrExpr::LocalGet(een), IrExpr::ConstI64(1)),
                            }],
                            else_body: vec![IrStmt::Break],
                        },
                    ]));
                    let sl = fb.emit_str_slice_raw(
                        s,
                        IrExpr::LocalGet(est),
                        IrExpr::LocalGet(een),
                        b,
                    );
                    fb.emit_list_push_local(list_loc, sl, &Ty::Str, b);
                };

                let mut comma_b = Vec::new();
                emit_push(&mut comma_b, IrExpr::LocalGet(i));
                comma_b.push(IrStmt::SetLocal {
                    local: est,
                    value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                });

                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: IrExpr::LocalGet(in_str),
                        then_body: vec![IrStmt::If {
                            cond: IrExpr::LocalGet(esc),
                            then_body: vec![IrStmt::SetLocal {
                                local: esc,
                                value: IrExpr::ConstI64(0),
                            }],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: esc,
                                    value: IrExpr::ConstI64(1),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: in_str,
                                        value: IrExpr::ConstI64(0),
                                    }],
                                    else_body: vec![],
                                }],
                            }],
                        }],
                        else_body: vec![IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                            then_body: vec![IrStmt::SetLocal {
                                local: in_str,
                                value: IrExpr::ConstI64(1),
                            }],
                            else_body: vec![IrStmt::If {
                                cond: bit_or(
                                    eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(123)),
                                    eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(91)),
                                ),
                                then_body: vec![IrStmt::SetLocal {
                                    local: depth,
                                    value: add_i64(IrExpr::LocalGet(depth), IrExpr::ConstI64(1)),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: bit_or(
                                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(125)),
                                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(93)),
                                    ),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: depth,
                                        value: sub_i64(IrExpr::LocalGet(depth), IrExpr::ConstI64(1)),
                                    }],
                                    else_body: vec![IrStmt::If {
                                        cond: bit_and(
                                            eq_i64(IrExpr::LocalGet(depth), IrExpr::ConstI64(0)),
                                            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(44)),
                                        ),
                                        then_body: comma_b,
                                        else_body: vec![],
                                    }],
                                }],
                            }],
                        }],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));

                emit_push(body, IrExpr::LocalGet(en));
                let ok_v = fb.alloc_tagged_1(
                    0,
                    &Ty::List(Box::new(Ty::Str)),
                    IrExpr::LocalGet(list_loc),
                    body,
                );
                body.push(IrStmt::Return(Some(ok_v)));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![arr_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_json_is_valid(&mut self, s_val: IrExpr) -> IrExpr {
        let fid = self.ensure_stdlib_fn(
            "json_is_valid",
            &[("s", IrType::I64)],
            IrType::I64,
            |fb, body| {
                let s = LocalId(0);
                let len = fb.alloc_local("len", IrType::I64);
                let i = fb.alloc_local("i", IrType::I64);
                let en = fb.alloc_local("en", IrType::I64);
                let ch = fb.alloc_local("ch", IrType::I64);
                let in_str = fb.alloc_local("in_str", IrType::I64);
                let esc = fb.alloc_local("esc", IrType::I64);
                let b_depth = fb.alloc_local("bd", IrType::I64);
                let a_depth = fb.alloc_local("ad", IrType::I64);
                let ok = fb.alloc_local("ok", IrType::I64);

                body.push(IrStmt::SetLocal {
                    local: len,
                    value: str_len_expr(s),
                });
                body.push(IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: en,
                    value: IrExpr::LocalGet(len),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: i,
                            value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1))),
                    },
                    IrStmt::If {
                        cond: is_ws_expr(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: en,
                            value: sub_i64(IrExpr::LocalGet(en), IrExpr::ConstI64(1)),
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));

                body.push(IrStmt::If {
                    cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                    then_body: vec![IrStmt::Return(Some(IrExpr::ConstI64(0)))],
                    else_body: vec![],
                });

                body.push(IrStmt::SetLocal {
                    local: ch,
                    value: str_byte_expr(s, IrExpr::LocalGet(i)),
                });
                let is_valid_start = bit_or(
                    bit_or(
                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(123)), // {
                        eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(91)),  // [
                    ),
                    bit_or(
                        bit_or(
                            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)), // "
                            eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(45)), // -
                        ),
                        bit_or(
                            bit_and(
                                ge_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(48)),
                                lt_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(58)),
                            ),
                            bit_or(
                                eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(116)), // t
                                bit_or(
                                    eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(102)), // f
                                    eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(110)), // n
                                ),
                            ),
                        ),
                    ),
                );
                body.push(IrStmt::If {
                    cond: IrExpr::BoolNot(Box::new(is_valid_start)),
                    then_body: vec![IrStmt::Return(Some(IrExpr::ConstI64(0)))],
                    else_body: vec![],
                });

                // Require balanced quotes & braces/brackets; also for `{...}` or `[...]`, require ending at matching close
                body.push(IrStmt::SetLocal {
                    local: in_str,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: esc,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: b_depth,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: a_depth,
                    value: IrExpr::ConstI64(0),
                });
                body.push(IrStmt::SetLocal {
                    local: ok,
                    value: IrExpr::ConstI64(1),
                });
                body.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(i), IrExpr::LocalGet(en)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: str_byte_expr(s, IrExpr::LocalGet(i)),
                    },
                    IrStmt::If {
                        cond: IrExpr::LocalGet(in_str),
                        then_body: vec![IrStmt::If {
                            cond: IrExpr::LocalGet(esc),
                            then_body: vec![IrStmt::SetLocal {
                                local: esc,
                                value: IrExpr::ConstI64(0),
                            }],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(92)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: esc,
                                    value: IrExpr::ConstI64(1),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                                    then_body: vec![IrStmt::SetLocal {
                                        local: in_str,
                                        value: IrExpr::ConstI64(0),
                                    }],
                                    else_body: vec![],
                                }],
                            }],
                        }],
                        else_body: vec![IrStmt::If {
                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(34)),
                            then_body: vec![IrStmt::SetLocal {
                                local: in_str,
                                value: IrExpr::ConstI64(1),
                            }],
                            else_body: vec![IrStmt::If {
                                cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(123)),
                                then_body: vec![IrStmt::SetLocal {
                                    local: b_depth,
                                    value: add_i64(IrExpr::LocalGet(b_depth), IrExpr::ConstI64(1)),
                                }],
                                else_body: vec![IrStmt::If {
                                    cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(125)),
                                    then_body: vec![
                                        IrStmt::SetLocal {
                                            local: b_depth,
                                            value: sub_i64(IrExpr::LocalGet(b_depth), IrExpr::ConstI64(1)),
                                        },
                                        IrStmt::If {
                                            cond: lt_i64(IrExpr::LocalGet(b_depth), IrExpr::ConstI64(0)),
                                            then_body: vec![
                                                IrStmt::SetLocal {
                                                    local: ok,
                                                    value: IrExpr::ConstI64(0),
                                                },
                                                IrStmt::Break,
                                            ],
                                            else_body: vec![],
                                        },
                                    ],
                                    else_body: vec![IrStmt::If {
                                        cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(91)),
                                        then_body: vec![IrStmt::SetLocal {
                                            local: a_depth,
                                            value: add_i64(IrExpr::LocalGet(a_depth), IrExpr::ConstI64(1)),
                                        }],
                                        else_body: vec![IrStmt::If {
                                            cond: eq_i64(IrExpr::LocalGet(ch), IrExpr::ConstI64(93)),
                                            then_body: vec![
                                                IrStmt::SetLocal {
                                                    local: a_depth,
                                                    value: sub_i64(
                                                        IrExpr::LocalGet(a_depth),
                                                        IrExpr::ConstI64(1),
                                                    ),
                                                },
                                                IrStmt::If {
                                                    cond: lt_i64(
                                                        IrExpr::LocalGet(a_depth),
                                                        IrExpr::ConstI64(0),
                                                    ),
                                                    then_body: vec![
                                                        IrStmt::SetLocal {
                                                            local: ok,
                                                            value: IrExpr::ConstI64(0),
                                                        },
                                                        IrStmt::Break,
                                                    ],
                                                    else_body: vec![],
                                                },
                                            ],
                                            else_body: vec![],
                                        }],
                                    }],
                                }],
                            }],
                        }],
                    },
                    IrStmt::SetLocal {
                        local: i,
                        value: add_i64(IrExpr::LocalGet(i), IrExpr::ConstI64(1)),
                    },
                ]));
                body.push(IrStmt::Return(Some(bit_and(
                    IrExpr::LocalGet(ok),
                    bit_and(
                        IrExpr::BoolNot(Box::new(IrExpr::LocalGet(in_str))),
                        bit_and(
                            eq_i64(IrExpr::LocalGet(b_depth), IrExpr::ConstI64(0)),
                            eq_i64(IrExpr::LocalGet(a_depth), IrExpr::ConstI64(0)),
                        ),
                    ),
                ))));
            },
        );
        IrExpr::Call {
            fn_id: fid,
            args: vec![s_val],
            ret_ty: IrType::I64,
        }
    }

    pub fn emit_derive_to_str(
        &mut self,
        struct_name: &str,
        self_loc: LocalId,
        fields: &[(String, Ty)],
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let head = self.lowerer.intern_str(&format!("{struct_name} {{ "));
        let mut acc = IrExpr::StrConst(head);
        for (i, (fname, fty)) in fields.iter().enumerate() {
            let label = if i == 0 {
                format!("{fname}: ")
            } else {
                format!(", {fname}: ")
            };
            let label_sid = self.lowerer.intern_str(&label);
            acc = self.emit_str_concat(acc, IrExpr::StrConst(label_sid), out);
            let load_op = if IrType::slot_type(fty) == IrType::F64 {
                BuiltinOp::LoadF64((i * 8) as i32)
            } else {
                BuiltinOp::LoadI64((i * 8) as i32)
            };
            let fval = IrExpr::Builtin {
                op: load_op,
                args: vec![IrExpr::LocalGet(self_loc)],
            };
            let fstr = self.emit_any_value_to_str(fval, fty, out);
            acc = self.emit_str_concat(acc, fstr, out);
        }
        let tail = self.lowerer.intern_str(" }");
        self.emit_str_concat(acc, IrExpr::StrConst(tail), out)
    }

    fn emit_any_value_to_str(&mut self, val: IrExpr, ty: &Ty, out: &mut Vec<IrStmt>) -> IrExpr {
        match ty {
            Ty::Struct(sname) if self.lowerer.checked.derived_show.contains(sname) => {
                if let Some(&fid) = self.lowerer.fn_ids.get(&format!("{sname}__to_str")) {
                    return IrExpr::Call {
                        fn_id: fid,
                        args: vec![val],
                        ret_ty: IrType::I64,
                    };
                }
                let sid = self.lowerer.intern_str(sname);
                IrExpr::StrConst(sid)
            }
            _ => self.emit_value_to_str(val, ty, out),
        }
    }

    pub fn emit_derive_to_json(
        &mut self,
        self_loc: LocalId,
        fields: &[(String, Ty)],
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let open = self.lowerer.intern_str("{");
        let mut acc = IrExpr::StrConst(open);
        for (i, (fname, fty)) in fields.iter().enumerate() {
            let prefix = if i == 0 {
                format!("\"{fname}\":")
            } else {
                format!(",\"{fname}\":")
            };
            let psid = self.lowerer.intern_str(&prefix);
            acc = self.emit_str_concat(acc, IrExpr::StrConst(psid), out);
            let load_op = if IrType::slot_type(fty) == IrType::F64 {
                BuiltinOp::LoadF64((i * 8) as i32)
            } else {
                BuiltinOp::LoadI64((i * 8) as i32)
            };
            let fval = IrExpr::Builtin {
                op: load_op,
                args: vec![IrExpr::LocalGet(self_loc)],
            };
            let jval = self.emit_value_to_json(fval, fty, out);
            acc = self.emit_str_concat(acc, jval, out);
        }
        let close = self.lowerer.intern_str("}");
        self.emit_str_concat(acc, IrExpr::StrConst(close), out)
    }

    fn emit_value_to_json(&mut self, val: IrExpr, ty: &Ty, out: &mut Vec<IrStmt>) -> IrExpr {
        match ty {
            Ty::Str | Ty::Html => {
                let q = self.lowerer.intern_str("\"");
                let esc = self.emit_json_escape(val);
                let s1 = self.emit_str_concat(IrExpr::StrConst(q), esc, out);
                self.emit_str_concat(s1, IrExpr::StrConst(q), out)
            }
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool => self.emit_value_to_str(val, ty, out),
            Ty::Struct(sname) if self.lowerer.checked.derived_json.contains(sname) => {
                if let Some(&fid) = self.lowerer.fn_ids.get(&format!("{sname}__to_json")) {
                    IrExpr::Call {
                        fn_id: fid,
                        args: vec![val],
                        ret_ty: IrType::I64,
                    }
                } else {
                    IrExpr::StrConst(self.lowerer.intern_str("{}"))
                }
            }
            Ty::Option(inner) => {
                let ptr = self.alloc_local("__oj_p", IrType::I64);
                let res = self.alloc_local("__oj_r", IrType::I64);
                out.push(IrStmt::SetLocal { local: ptr, value: val });
                let mut some_b = Vec::new();
                let load_op = if IrType::slot_type(inner) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let iv = IrExpr::Builtin {
                    op: load_op,
                    args: vec![IrExpr::LocalGet(ptr)],
                };
                let jv = self.emit_value_to_json(iv, inner, &mut some_b);
                some_b.push(IrStmt::SetLocal {
                    local: res,
                    value: jv,
                });
                let null_sid = self.lowerer.intern_str("null");
                out.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(ptr)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: some_b,
                    else_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::StrConst(null_sid),
                    }],
                });
                IrExpr::LocalGet(res)
            }
            Ty::List(elem) => {
                let l = self.alloc_local("__lj_l", IrType::I64);
                let len = self.alloc_local("__lj_len", IrType::I64);
                let data = self.alloc_local("__lj_d", IrType::I64);
                let idx = self.alloc_local("__lj_i", IrType::I64);
                let acc = self.alloc_local("__lj_acc", IrType::I64);
                let open = self.lowerer.intern_str("[");
                let comma = self.lowerer.intern_str(",");
                let close = self.lowerer.intern_str("]");

                out.push(IrStmt::SetLocal { local: l, value: val });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: acc,
                    value: IrExpr::StrConst(open),
                });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });

                let load_op = if IrType::slot_type(elem) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut loop_body = vec![IrStmt::If {
                    cond: ge_i64(IrExpr::LocalGet(idx), IrExpr::LocalGet(len)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                }];
                let slot_val = IrExpr::Builtin {
                    op: load_op,
                    args: vec![add_i64(
                        IrExpr::LocalGet(data),
                        mul_i64(IrExpr::LocalGet(idx), IrExpr::ConstI64(8)),
                    )],
                };
                let mut comma_then = Vec::new();
                let ccat = self.emit_str_concat(
                    IrExpr::LocalGet(acc),
                    IrExpr::StrConst(comma),
                    &mut comma_then,
                );
                comma_then.push(IrStmt::SetLocal {
                    local: acc,
                    value: ccat,
                });
                loop_body.push(IrStmt::If {
                    cond: lt_i64(IrExpr::ConstI64(0), IrExpr::LocalGet(idx)),
                    then_body: comma_then,
                    else_body: vec![],
                });
                let ej = self.emit_value_to_json(slot_val, elem, &mut loop_body);
                let ecat = self.emit_str_concat(IrExpr::LocalGet(acc), ej, &mut loop_body);
                loop_body.push(IrStmt::SetLocal {
                    local: acc,
                    value: ecat,
                });
                loop_body.push(IrStmt::SetLocal {
                    local: idx,
                    value: add_i64(IrExpr::LocalGet(idx), IrExpr::ConstI64(1)),
                });
                out.push(IrStmt::Loop(loop_body));
                self.emit_str_concat(IrExpr::LocalGet(acc), IrExpr::StrConst(close), out)
            }
            _ => IrExpr::StrConst(self.lowerer.intern_str("null")),
        }
    }

    pub fn emit_derive_from_json(
        &mut self,
        raw_loc: LocalId,
        fields: &[(String, Ty)],
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let s_ptr = self.alloc_local("__dfj_s", IrType::I64);
        let sz = (fields.len().max(1) * 8) as i64;
        out.push(IrStmt::SetLocal {
            local: s_ptr,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(sz)],
            },
        });
        for (i, (fname, fty)) in fields.iter().enumerate() {
            let key_sid = self.lowerer.intern_str(fname);
            let res_loc = self.alloc_local(&format!("__dfj_f{i}"), IrType::I64);
            let call_res = self.emit_parse_json_field(
                IrExpr::LocalGet(raw_loc),
                IrExpr::StrConst(key_sid),
                fty,
                out,
            );
            out.push(IrStmt::SetLocal {
                local: res_loc,
                value: call_res,
            });
            out.push(IrStmt::If {
                cond: ne_i64(
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(res_loc)],
                    },
                    IrExpr::ConstI64(0),
                ),
                then_body: vec![
                    IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::Free,
                        args: vec![IrExpr::LocalGet(s_ptr)],
                    }),
                    IrStmt::Return(Some(IrExpr::LocalGet(res_loc))),
                ],
                else_body: vec![],
            });
            let offset = (i * 8) as i32;
            if IrType::slot_type(fty) == IrType::F64 {
                out.push(IrStmt::StoreF64 {
                    ptr: IrExpr::LocalGet(s_ptr),
                    offset,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadF64(8),
                        args: vec![IrExpr::LocalGet(res_loc)],
                    },
                });
            } else {
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(s_ptr),
                    offset,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(res_loc)],
                    },
                });
            }
        }
        self.alloc_tagged_1(0, &Ty::I64, IrExpr::LocalGet(s_ptr), out)
    }

    fn emit_parse_json_field(
        &mut self,
        json_val: IrExpr,
        key_val: IrExpr,
        fty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match fty {
            Ty::Str => self.emit_json_get_str(json_val, key_val),
            Ty::I64 | Ty::U64 => self.emit_json_get_i64(json_val, key_val),
            Ty::F64 => self.emit_json_get_f64(json_val, key_val),
            Ty::Bool => self.emit_json_get_bool(json_val, key_val),
            Ty::Struct(sname) if self.lowerer.checked.derived_json.contains(sname) => {
                let raw_r = self.alloc_local("__dj_sub", IrType::I64);
                let rr = self.emit_json_get_raw(json_val, key_val);
                out.push(IrStmt::SetLocal {
                    local: raw_r,
                    value: rr,
                });
                let out_r = self.alloc_local("__dj_sub_out", IrType::I64);
                let mut ok_b = Vec::new();
                if let Some(&fid) = self.lowerer.fn_ids.get(&format!("{sname}__from_json")) {
                    let sub_call = IrExpr::Call {
                        fn_id: fid,
                        args: vec![IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(8),
                            args: vec![IrExpr::LocalGet(raw_r)],
                        }],
                        ret_ty: IrType::I64,
                    };
                    ok_b.push(IrStmt::SetLocal {
                        local: out_r,
                        value: sub_call,
                    });
                }
                out.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_r)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::SetLocal {
                        local: out_r,
                        value: IrExpr::LocalGet(raw_r),
                    }],
                });
                IrExpr::LocalGet(out_r)
            }
            Ty::Option(inner) => {
                let raw_r = self.alloc_local("__dj_opt_r", IrType::I64);
                let raw_s = self.alloc_local("__dj_opt_s", IrType::I64);
                let out_r = self.alloc_local("__dj_opt_o", IrType::I64);
                let rr = self.emit_json_get_raw(json_val, key_val);
                out.push(IrStmt::SetLocal {
                    local: raw_r,
                    value: rr,
                });
                let null_sid = self.lowerer.intern_str("null");

                let mut some_from_raw = Vec::new();
                some_from_raw.push(IrStmt::SetLocal {
                    local: raw_s,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(raw_r)],
                    },
                });
                let mut parse_inner_b = Vec::new();
                let inner_res = self.emit_parse_json_raw(IrExpr::LocalGet(raw_s), inner, &mut parse_inner_b);
                let ir_loc = self.alloc_local("__dj_opt_ir", IrType::I64);
                parse_inner_b.push(IrStmt::SetLocal {
                    local: ir_loc,
                    value: inner_res,
                });
                let mut wrap_some = Vec::new();
                let load_op = if IrType::slot_type(inner) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let some_v = self.alloc_tagged_1(
                    0,
                    inner,
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(ir_loc)],
                    },
                    &mut wrap_some,
                );
                let ok_some = self.alloc_tagged_1(0, &Ty::Option(inner.clone()), some_v, &mut wrap_some);
                wrap_some.push(IrStmt::SetLocal {
                    local: out_r,
                    value: ok_some,
                });
                parse_inner_b.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(ir_loc)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: wrap_some,
                    else_body: vec![IrStmt::SetLocal {
                        local: out_r,
                        value: IrExpr::LocalGet(ir_loc),
                    }],
                });

                let mut null_b = Vec::new();
                let nv = self.alloc_none(&mut null_b);
                let ok_none = self.alloc_tagged_1(0, &Ty::Option(inner.clone()), nv, &mut null_b);
                null_b.push(IrStmt::SetLocal {
                    local: out_r,
                    value: ok_none,
                });

                some_from_raw.push(IrStmt::If {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::StrEq,
                        args: vec![IrExpr::LocalGet(raw_s), IrExpr::StrConst(null_sid)],
                    },
                    then_body: null_b.clone(),
                    else_body: parse_inner_b,
                });

                out.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_r)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: some_from_raw,
                    else_body: null_b,
                });
                IrExpr::LocalGet(out_r)
            }
            Ty::List(elem) => {
                let raw_r = self.alloc_local("__dj_lr", IrType::I64);
                let rr = self.emit_json_get_raw(json_val, key_val);
                out.push(IrStmt::SetLocal {
                    local: raw_r,
                    value: rr,
                });
                let out_r = self.alloc_local("__dj_lout", IrType::I64);
                let mut ok_b = Vec::new();
                let lr = self.emit_parse_json_raw(
                    IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(raw_r)],
                    },
                    &Ty::List(elem.clone()),
                    &mut ok_b,
                );
                ok_b.push(IrStmt::SetLocal {
                    local: out_r,
                    value: lr,
                });
                out.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(raw_r)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: ok_b,
                    else_body: vec![IrStmt::SetLocal {
                        local: out_r,
                        value: IrExpr::LocalGet(raw_r),
                    }],
                });
                IrExpr::LocalGet(out_r)
            }
            _ => {
                let err_sid = self.lowerer.intern_str("unsupported field type for from_json");
                self.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), out)
            }
        }
    }

    fn emit_parse_json_raw(&mut self, raw_s: IrExpr, ty: &Ty, out: &mut Vec<IrStmt>) -> IrExpr {
        match ty {
            Ty::Str => self.emit_json_unquote_raw(raw_s),
            Ty::I64 | Ty::U64 => self.emit_str_parse_i64_helper(raw_s, out),
            Ty::F64 => self.emit_str_parse_f64(raw_s),
            Ty::Bool => self.emit_json_parse_bool_raw(raw_s),
            Ty::Struct(sname) if self.lowerer.checked.derived_json.contains(sname) => {
                if let Some(&fid) = self.lowerer.fn_ids.get(&format!("{sname}__from_json")) {
                    IrExpr::Call {
                        fn_id: fid,
                        args: vec![raw_s],
                        ret_ty: IrType::I64,
                    }
                } else {
                    let err_sid = self.lowerer.intern_str("missing struct from_json");
                    self.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), out)
                }
            }
            Ty::List(elem) => {
                let items_r = self.alloc_local("__pjr_ir", IrType::I64);
                let items_l = self.alloc_local("__pjr_il", IrType::I64);
                let dst = self.emit_list_alloc(0, 4, out);
                let out_r = self.alloc_local("__pjr_out", IrType::I64);
                let len = self.alloc_local("__pjr_len", IrType::I64);
                let idx = self.alloc_local("__pjr_i", IrType::I64);
                let raw_item = self.alloc_local("__pjr_ri", IrType::I64);
                let parsed_r = self.alloc_local("__pjr_pr", IrType::I64);
                let ok_flag = self.alloc_local("__pjr_ok", IrType::I64);

                let arr_call = self.emit_json_array_items(raw_s);
                out.push(IrStmt::SetLocal {
                    local: items_r,
                    value: arr_call,
                });

                let mut build_b = vec![
                    IrStmt::SetLocal {
                        local: items_l,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(8),
                            args: vec![IrExpr::LocalGet(items_r)],
                        },
                    },
                    IrStmt::SetLocal {
                        local: len,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(items_l)],
                        },
                    },
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::SetLocal {
                        local: ok_flag,
                        value: IrExpr::ConstI64(1),
                    },
                ];

                let mut loop_b = vec![
                    IrStmt::If {
                        cond: ge_i64(IrExpr::LocalGet(idx), IrExpr::LocalGet(len)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: raw_item,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![add_i64(
                                IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(16),
                                    args: vec![IrExpr::LocalGet(items_l)],
                                },
                                mul_i64(IrExpr::LocalGet(idx), IrExpr::ConstI64(8)),
                            )],
                        },
                    },
                ];
                let item_res = self.emit_parse_json_raw(IrExpr::LocalGet(raw_item), elem, &mut loop_b);
                loop_b.push(IrStmt::SetLocal {
                    local: parsed_r,
                    value: item_res,
                });
                let load_op = if IrType::slot_type(elem) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let mut push_b = Vec::new();
                self.emit_list_push_local(
                    dst,
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(parsed_r)],
                    },
                    elem,
                    &mut push_b,
                );
                loop_b.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(parsed_r)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: push_b,
                    else_body: vec![
                        IrStmt::SetLocal {
                            local: ok_flag,
                            value: IrExpr::ConstI64(0),
                        },
                        IrStmt::SetLocal {
                            local: out_r,
                            value: IrExpr::LocalGet(parsed_r),
                        },
                        IrStmt::Break,
                    ],
                });
                loop_b.push(IrStmt::SetLocal {
                    local: idx,
                    value: add_i64(IrExpr::LocalGet(idx), IrExpr::ConstI64(1)),
                });
                build_b.push(IrStmt::Loop(loop_b));
                let mut finish_ok = Vec::new();
                let ok_list = self.alloc_tagged_1(
                    0,
                    &Ty::List(elem.clone()),
                    IrExpr::LocalGet(dst),
                    &mut finish_ok,
                );
                finish_ok.push(IrStmt::SetLocal {
                    local: out_r,
                    value: ok_list,
                });
                build_b.push(IrStmt::If {
                    cond: IrExpr::LocalGet(ok_flag),
                    then_body: finish_ok,
                    else_body: vec![],
                });

                out.push(IrStmt::If {
                    cond: eq_i64(
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(items_r)],
                        },
                        IrExpr::ConstI64(0),
                    ),
                    then_body: build_b,
                    else_body: vec![IrStmt::SetLocal {
                        local: out_r,
                        value: IrExpr::LocalGet(items_r),
                    }],
                });
                IrExpr::LocalGet(out_r)
            }
            _ => {
                let err_sid = self.lowerer.intern_str("unsupported type in JSON array");
                self.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), out)
            }
        }
    }
}

fn out_xor_mul_fnv(s: LocalId, h: LocalId, i: LocalId) -> IrStmt {
    let x = bit_xor(IrExpr::LocalGet(h), str_byte_expr(s, IrExpr::LocalGet(i)));
    IrStmt::SetLocal {
        local: h,
        value: mul_i64(x, IrExpr::ConstI64(0x0000_0100_0000_01b3_u64 as i64)),
    }
}
