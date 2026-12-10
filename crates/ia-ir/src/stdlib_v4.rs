//! Pure-IR v0.4 Standard Library Generators:
//! - UTF-8 Unicode scalar & extended grapheme cluster operations
//! - Exact Gregorian Dates & Timezones (ISO-8601 parse/format/parts/weekday)
//! - URL percent-encoding/decoding & query parameter parsing
//! - Pure-IR Regex engine (alternation, groups, char classes, `\d`/`\w`/`\s`, anchors, `*`/`+`/`?`/`{m,n}`)
//! - `yield_now()` async state-machine primitive
//!
//! Zero host imports -> guaranteed 100% parity across WASM, Cranelift JIT,
//! Cranelift AOT native binaries, and the zero-backend Browser Playground.

use crate::{
    BuiltinOp, FnBuilder, FnId, IrBinOp, IrExpr, IrFunction, IrLocal, IrStmt, IrType, LocalId,
};

pub(crate) fn add(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn sub(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn mul(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(a), rhs: Box::new(b) }
}
fn sdiv(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SDiv, lhs: Box::new(a), rhs: Box::new(b) }
}
fn srem(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SRem, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn eq(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Eq, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn ne(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Ne, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn lt(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(a), rhs: Box::new(b) }
}
fn le(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SLe, lhs: Box::new(a), rhs: Box::new(b) }
}
fn gt(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn ge(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn band(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::BitAnd, lhs: Box::new(a), rhs: Box::new(b) }
}
fn bor(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::BitOr, lhs: Box::new(a), rhs: Box::new(b) }
}
fn shl(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::Shl, lhs: Box::new(a), rhs: Box::new(b) }
}
pub(crate) fn c(v: i64) -> IrExpr {
    IrExpr::ConstI64(v)
}
pub(crate) fn get(l: LocalId) -> IrExpr {
    IrExpr::LocalGet(l)
}
pub(crate) fn set(l: LocalId, v: IrExpr) -> IrStmt {
    IrStmt::SetLocal { local: l, value: v }
}
fn load_str_len(s: LocalId) -> IrExpr {
    IrExpr::Builtin { op: BuiltinOp::StrLen, args: vec![get(s)] }
}
fn load_str_byte(s: LocalId, idx: IrExpr) -> IrExpr {
    IrExpr::Builtin {
        op: BuiltinOp::LoadU8,
        args: vec![add(add(get(s), c(8)), idx)],
    }
}
fn store_str_byte(s: LocalId, idx: IrExpr, val: IrExpr) -> IrStmt {
    IrStmt::StoreU8 {
        ptr: add(add(get(s), c(8)), idx),
        value: val,
    }
}
fn in_range(v: IrExpr, lo: i64, hi: i64) -> IrExpr {
    band(ge(v.clone(), c(lo)), le(v, c(hi)))
}

pub(crate) struct HelperBuilder {
    pub(crate) locals: Vec<IrLocal>,
    next_id: u32,
}

impl HelperBuilder {
    pub(crate) fn new(num_params: u32) -> Self {
        Self { locals: Vec::new(), next_id: num_params }
    }
    pub(crate) fn loc(&mut self, name: &str) -> LocalId {
        let id = LocalId(self.next_id);
        self.next_id += 1;
        self.locals.push(IrLocal { id, name: name.into(), ty: IrType::I64 });
        id
    }
}

pub(crate) fn make_params(names: &[&str]) -> Vec<IrLocal> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| IrLocal { id: LocalId(i as u32), name: (*n).into(), ty: IrType::I64 })
        .collect()
}

fn emit_alloc_substr(
    b: &mut HelperBuilder,
    src: LocalId,
    start: LocalId,
    slen: LocalId,
    out: &mut Vec<IrStmt>,
) -> LocalId {
    let dst = b.loc("sub");
    out.push(set(
        dst,
        IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), get(slen))] },
    ));
    out.push(IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(slen) });
    out.push(IrStmt::MemCopy {
        dst: add(get(dst), c(8)),
        src: add(add(get(src), c(8)), get(start)),
        len: get(slen),
    });
    dst
}

fn emit_list_init(b: &mut HelperBuilder, out: &mut Vec<IrStmt>) -> (LocalId, LocalId, LocalId, LocalId) {
    let hdr = b.loc("lhdr");
    let data = b.loc("ldata");
    let llen = b.loc("llen");
    let lcap = b.loc("lcap");
    out.push(set(lcap, c(8)));
    out.push(set(llen, c(0)));
    out.push(set(data, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(64)] }));
    out.push(set(hdr, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(24)] }));
    out.push(IrStmt::StoreI64 { ptr: get(hdr), offset: 0, value: c(0) });
    out.push(IrStmt::StoreI64 { ptr: get(hdr), offset: 8, value: c(8) });
    out.push(IrStmt::StoreI64 { ptr: get(hdr), offset: 16, value: get(data) });
    (hdr, data, llen, lcap)
}

fn emit_list_push_i64(
    b: &mut HelperBuilder,
    hdr: LocalId,
    data: LocalId,
    llen: LocalId,
    lcap: LocalId,
    val: IrExpr,
    out: &mut Vec<IrStmt>,
) {
    let ncap = b.loc("ncap");
    let ndata = b.loc("ndata");
    out.push(IrStmt::If {
        cond: ge(get(llen), get(lcap)),
        then_body: vec![
            set(ncap, mul(get(lcap), c(2))),
            set(ndata, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(ncap), c(8))] }),
            IrStmt::MemCopy { dst: get(ndata), src: get(data), len: mul(get(llen), c(8)) },
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(data)] }),
            set(data, get(ndata)),
            set(lcap, get(ncap)),
            IrStmt::StoreI64 { ptr: get(hdr), offset: 8, value: get(lcap) },
            IrStmt::StoreI64 { ptr: get(hdr), offset: 16, value: get(data) },
        ],
        else_body: vec![],
    });
    out.push(IrStmt::StoreI64 {
        ptr: add(get(data), mul(get(llen), c(8))),
        offset: 0,
        value: val,
    });
    out.push(set(llen, add(get(llen), c(1))));
    out.push(IrStmt::StoreI64 { ptr: get(hdr), offset: 0, value: get(llen) });
}

/// Emit UTF-8 decode of one Unicode scalar at `s[pos..len]`, setting `cp` and `step` (1..=4).
fn emit_utf8_decode(
    b: &mut HelperBuilder,
    s: LocalId,
    pos: LocalId,
    len: LocalId,
    cp: LocalId,
    step: LocalId,
    out: &mut Vec<IrStmt>,
) {
    let b0 = b.loc("b0");
    let b1 = b.loc("b1");
    let b2 = b.loc("b2");
    let b3 = b.loc("b3");
    out.push(set(b0, load_str_byte(s, get(pos))));
    out.push(set(cp, get(b0)));
    out.push(set(step, c(1)));
    out.push(IrStmt::If {
        cond: lt(get(b0), c(0x80)),
        then_body: vec![],
        else_body: vec![IrStmt::If {
            cond: band(eq(band(get(b0), c(0xE0)), c(0xC0)), le(add(get(pos), c(2)), get(len))),
            then_body: vec![
                set(b1, load_str_byte(s, add(get(pos), c(1)))),
                set(cp, bor(shl(band(get(b0), c(0x1F)), c(6)), band(get(b1), c(0x3F)))),
                set(step, c(2)),
            ],
            else_body: vec![IrStmt::If {
                cond: band(eq(band(get(b0), c(0xF0)), c(0xE0)), le(add(get(pos), c(3)), get(len))),
                then_body: vec![
                    set(b1, load_str_byte(s, add(get(pos), c(1)))),
                    set(b2, load_str_byte(s, add(get(pos), c(2)))),
                    set(
                        cp,
                        bor(
                            bor(shl(band(get(b0), c(0x0F)), c(12)), shl(band(get(b1), c(0x3F)), c(6))),
                            band(get(b2), c(0x3F)),
                        ),
                    ),
                    set(step, c(3)),
                ],
                else_body: vec![IrStmt::If {
                    cond: band(eq(band(get(b0), c(0xF8)), c(0xF0)), le(add(get(pos), c(4)), get(len))),
                    then_body: vec![
                        set(b1, load_str_byte(s, add(get(pos), c(1)))),
                        set(b2, load_str_byte(s, add(get(pos), c(2)))),
                        set(b3, load_str_byte(s, add(get(pos), c(3)))),
                        set(
                            cp,
                            bor(
                                bor(
                                    shl(band(get(b0), c(0x07)), c(18)),
                                    shl(band(get(b1), c(0x3F)), c(12)),
                                ),
                                bor(shl(band(get(b2), c(0x3F)), c(6)), band(get(b3), c(0x3F))),
                            ),
                        ),
                        set(step, c(4)),
                    ],
                    else_body: vec![],
                }],
            }],
        }],
    });
}

fn is_grapheme_extend_expr(cp: LocalId) -> IrExpr {
    // Combining marks, variation selectors, Fitzpatrick skin-tone modifiers, zero-width non-joiner
    bor(
        bor(
            bor(in_range(get(cp), 0x0300, 0x036F), in_range(get(cp), 0x1AB0, 0x1AFF)),
            bor(in_range(get(cp), 0x1DC0, 0x1DFF), in_range(get(cp), 0x20D0, 0x20FF)),
        ),
        bor(
            bor(in_range(get(cp), 0xFE00, 0xFE0F), in_range(get(cp), 0xFE20, 0xFE2F)),
            bor(in_range(get(cp), 0x1F3FB, 0x1F3FF), in_range(get(cp), 0xE0100, 0xE01EF)),
        ),
    )
}

impl<'a, 'b> FnBuilder<'a, 'b> {
    pub(crate) fn get_or_build_str_chars_len(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_chars_len") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_chars_len".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let pos = b.loc("pos");
        let cnt = b.loc("cnt");
        let cp = b.loc("cp");
        let step = b.loc("step");
        let mut body = vec![set(len, load_str_len(s)), set(pos, c(0)), set(cnt, c(0))];
        let mut lb = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        emit_utf8_decode(&mut b, s, pos, len, cp, step, &mut lb);
        lb.push(set(pos, add(get(pos), get(step))));
        lb.push(set(cnt, add(get(cnt), c(1))));
        body.push(IrStmt::Loop(lb));
        body.push(IrStmt::Return(Some(get(cnt))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_chars_len".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_str_char_nth(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_char_nth") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_char_nth".into(), fid);
        let mut b = HelperBuilder::new(2);
        let s = LocalId(0);
        let idx = LocalId(1);
        let len = b.loc("len");
        let pos = b.loc("pos");
        let cnt = b.loc("cnt");
        let cp = b.loc("cp");
        let step = b.loc("step");
        let opt = b.loc("opt");
        let mut body = vec![set(len, load_str_len(s)), set(pos, c(0)), set(cnt, c(0))];
        let mut hit_b = Vec::new();
        let sub = emit_alloc_substr(&mut b, s, pos, step, &mut hit_b);
        hit_b.push(set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }));
        hit_b.push(IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(0) });
        hit_b.push(IrStmt::StoreI64 { ptr: get(opt), offset: 8, value: get(sub) });
        hit_b.push(IrStmt::Return(Some(get(opt))));

        let mut lb = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        emit_utf8_decode(&mut b, s, pos, len, cp, step, &mut lb);
        lb.push(IrStmt::If { cond: eq(get(cnt), get(idx)), then_body: hit_b, else_body: vec![] });
        lb.push(set(pos, add(get(pos), get(step))));
        lb.push(set(cnt, add(get(cnt), c(1))));
        body.push(IrStmt::If {
            cond: ge(get(idx), c(0)),
            then_body: vec![IrStmt::Loop(lb)],
            else_body: vec![],
        });
        body.push(set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(8)] }));
        body.push(IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(1) });
        body.push(IrStmt::Return(Some(get(opt))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_char_nth".into(),
            exported: false,
            params: make_params(&["s", "idx"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_str_chars(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_chars") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_chars".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let pos = b.loc("pos");
        let cp = b.loc("cp");
        let step = b.loc("step");
        let mut body = vec![set(len, load_str_len(s)), set(pos, c(0))];
        let (hdr, data, llen, lcap) = emit_list_init(&mut b, &mut body);
        let mut lb = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        emit_utf8_decode(&mut b, s, pos, len, cp, step, &mut lb);
        let sub = emit_alloc_substr(&mut b, s, pos, step, &mut lb);
        emit_list_push_i64(&mut b, hdr, data, llen, lcap, get(sub), &mut lb);
        lb.push(set(pos, add(get(pos), get(step))));
        body.push(IrStmt::Loop(lb));
        body.push(IrStmt::Return(Some(get(hdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_chars".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_str_slice_chars(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_slice_chars") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_slice_chars".into(), fid);
        let mut b = HelperBuilder::new(3);
        let s = LocalId(0);
        let start = LocalId(1);
        let end = LocalId(2);
        let len = b.loc("len");
        let pos = b.loc("pos");
        let cnt = b.loc("cnt");
        let cp = b.loc("cp");
        let step = b.loc("step");
        let bstart = b.loc("bstart");
        let bend = b.loc("bend");
        let slen = b.loc("slen");
        let mut body = vec![
            set(len, load_str_len(s)),
            set(pos, c(0)),
            set(cnt, c(0)),
            set(bstart, get(len)),
            set(bend, get(len)),
        ];
        body.push(IrStmt::If {
            cond: le(get(start), c(0)),
            then_body: vec![set(bstart, c(0))],
            else_body: vec![],
        });
        body.push(IrStmt::If {
            cond: le(get(end), c(0)),
            then_body: vec![set(bend, c(0))],
            else_body: vec![],
        });
        let mut lb = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        emit_utf8_decode(&mut b, s, pos, len, cp, step, &mut lb);
        lb.push(IrStmt::If {
            cond: eq(get(cnt), get(start)),
            then_body: vec![set(bstart, get(pos))],
            else_body: vec![],
        });
        lb.push(IrStmt::If {
            cond: eq(get(cnt), get(end)),
            then_body: vec![set(bend, get(pos)), IrStmt::Break],
            else_body: vec![],
        });
        lb.push(set(pos, add(get(pos), get(step))));
        lb.push(set(cnt, add(get(cnt), c(1))));
        body.push(IrStmt::Loop(lb));
        body.push(IrStmt::If {
            cond: lt(get(bend), get(bstart)),
            then_body: vec![set(slen, c(0))],
            else_body: vec![set(slen, sub(get(bend), get(bstart)))],
        });
        let dst = emit_alloc_substr(&mut b, s, bstart, slen, &mut body);
        body.push(IrStmt::Return(Some(get(dst))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_slice_chars".into(),
            exported: false,
            params: make_params(&["s", "start", "end"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_str_graphemes(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_graphemes") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_graphemes".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let pos = b.loc("pos");
        let cstart = b.loc("cstart");
        let cp = b.loc("cp");
        let step = b.loc("step");
        let ncp = b.loc("ncp");
        let nstep = b.loc("nstep");
        let clen = b.loc("clen");
        let mut body = vec![set(len, load_str_len(s)), set(pos, c(0))];
        let (hdr, data, llen, lcap) = emit_list_init(&mut b, &mut body);

        let mut outer = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        outer.push(set(cstart, get(pos)));
        emit_utf8_decode(&mut b, s, pos, len, cp, step, &mut outer);
        outer.push(set(pos, add(get(pos), get(step))));

        // Handle CRLF `\r\n` as a single grapheme
        let mut crlf_check = Vec::new();
        emit_utf8_decode(&mut b, s, pos, len, ncp, nstep, &mut crlf_check);
        crlf_check.push(IrStmt::If {
            cond: eq(get(ncp), c(10)),
            then_body: vec![set(pos, add(get(pos), get(nstep)))],
            else_body: vec![],
        });
        outer.push(IrStmt::If {
            cond: band(eq(get(cp), c(13)), lt(get(pos), get(len))),
            then_body: crlf_check,
            else_body: vec![],
        });

        // Handle regional indicator flag pair (two consecutive U+1F1E6..=U+1F1FF)
        let mut ri_check = Vec::new();
        emit_utf8_decode(&mut b, s, pos, len, ncp, nstep, &mut ri_check);
        ri_check.push(IrStmt::If {
            cond: in_range(get(ncp), 0x1F1E6, 0x1F1FF),
            then_body: vec![set(pos, add(get(pos), get(nstep)))],
            else_body: vec![],
        });
        outer.push(IrStmt::If {
            cond: band(in_range(get(cp), 0x1F1E6, 0x1F1FF), lt(get(pos), get(len))),
            then_body: ri_check,
            else_body: vec![],
        });

        // Consume trailing combining marks, variation selectors, skin tones, and ZWJ sequences
        let mut ext_loop = vec![IrStmt::If {
            cond: ge(get(pos), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        emit_utf8_decode(&mut b, s, pos, len, ncp, nstep, &mut ext_loop);
        let mut zwj_body = vec![set(pos, add(get(pos), get(nstep)))];
        let mut after_zwj = Vec::new();
        emit_utf8_decode(&mut b, s, pos, len, ncp, nstep, &mut after_zwj);
        after_zwj.push(set(pos, add(get(pos), get(nstep))));
        zwj_body.push(IrStmt::If {
            cond: lt(get(pos), get(len)),
            then_body: after_zwj,
            else_body: vec![],
        });
        ext_loop.push(IrStmt::If {
            cond: eq(get(ncp), c(0x200D)),
            then_body: zwj_body,
            else_body: vec![IrStmt::If {
                cond: is_grapheme_extend_expr(ncp),
                then_body: vec![set(pos, add(get(pos), get(nstep)))],
                else_body: vec![IrStmt::Break],
            }],
        });
        outer.push(IrStmt::Loop(ext_loop));

        outer.push(set(clen, sub(get(pos), get(cstart))));
        let sub = emit_alloc_substr(&mut b, s, cstart, clen, &mut outer);
        emit_list_push_i64(&mut b, hdr, data, llen, lcap, get(sub), &mut outer);

        body.push(IrStmt::Loop(outer));
        body.push(IrStmt::Return(Some(get(hdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_graphemes".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_str_graphemes_len(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_graphemes_len") {
            return fid;
        }
        let gfn = self.get_or_build_str_graphemes();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_graphemes_len".into(), fid);
        let mut b = HelperBuilder::new(1);
        let lst = b.loc("lst");
        let n = b.loc("n");
        let dptr = b.loc("dptr");
        let i = b.loc("i");
        let body = vec![
            set(lst, IrExpr::Call { fn_id: gfn, args: vec![get(LocalId(0))], ret_ty: IrType::I64 }),
            set(n, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(lst)] }),
            set(dptr, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(lst)] }),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: ge(get(i), get(n)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                IrStmt::Expr(IrExpr::Builtin {
                    op: BuiltinOp::Free,
                    args: vec![IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![add(get(dptr), mul(get(i), c(8)))],
                    }],
                }),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(dptr)] }),
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(lst)] }),
            IrStmt::Return(Some(get(n))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_graphemes_len".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    /// Howard Hinnant exact civil date -> epoch ms with timezone offset in minutes.
    pub(crate) fn get_or_build_date_from_ymd_hms(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_date_from_ymd_hms") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_date_from_ymd_hms".into(), fid);
        let mut b = HelperBuilder::new(7);
        let (y, m, d, hh, mm, ss, tz) = (
            LocalId(0), LocalId(1), LocalId(2), LocalId(3), LocalId(4), LocalId(5), LocalId(6),
        );
        let y_adj = b.loc("y_adj");
        let era = b.loc("era");
        let yoe = b.loc("yoe");
        let mp = b.loc("mp");
        let doy = b.loc("doy");
        let doe = b.loc("doe");
        let days = b.loc("days");
        let secs = b.loc("secs");
        let body = vec![
            set(y_adj, get(y)),
            IrStmt::If {
                cond: le(get(m), c(2)),
                then_body: vec![set(y_adj, sub(get(y_adj), c(1)))],
                else_body: vec![],
            },
            IrStmt::If {
                cond: ge(get(y_adj), c(0)),
                then_body: vec![set(era, sdiv(get(y_adj), c(400)))],
                else_body: vec![set(era, sdiv(sub(get(y_adj), c(399)), c(400)))],
            },
            set(yoe, sub(get(y_adj), mul(get(era), c(400)))),
            IrStmt::If {
                cond: gt(get(m), c(2)),
                then_body: vec![set(mp, sub(get(m), c(3)))],
                else_body: vec![set(mp, add(get(m), c(9)))],
            },
            set(doy, sub(add(sdiv(add(mul(c(153), get(mp)), c(2)), c(5)), get(d)), c(1))),
            set(doe, add(sub(add(mul(get(yoe), c(365)), sdiv(get(yoe), c(4))), sdiv(get(yoe), c(100))), get(doy))),
            set(days, sub(add(mul(get(era), c(146097)), get(doe)), c(719468))),
            set(
                secs,
                sub(
                    add(
                        add(add(mul(get(days), c(86400)), mul(get(hh), c(3600))), mul(get(mm), c(60))),
                        get(ss),
                    ),
                    mul(get(tz), c(60)),
                ),
            ),
            IrStmt::Return(Some(mul(get(secs), c(1000)))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_date_from_ymd_hms".into(),
            exported: false,
            params: make_params(&["y", "m", "d", "hh", "mm", "ss", "tz"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    /// Exact civil parts tuple `(year, month, day, hour, minute, second)` from `(epoch_ms, tz_offset_min)`.
    pub(crate) fn get_or_build_date_parts(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_date_parts") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_date_parts".into(), fid);
        let mut b = HelperBuilder::new(2);
        let ms = LocalId(0);
        let tz = LocalId(1);
        let adj_sec = b.loc("adj_sec");
        let days = b.loc("days");
        let rem = b.loc("rem");
        let z = b.loc("z");
        let era = b.loc("era");
        let doe = b.loc("doe");
        let yoe = b.loc("yoe");
        let yr = b.loc("yr");
        let doy = b.loc("doy");
        let mp = b.loc("mp");
        let day = b.loc("day");
        let mon = b.loc("mon");
        let hh = b.loc("hh");
        let mm = b.loc("mm");
        let ss = b.loc("ss");
        let tup = b.loc("tup");
        let body = vec![
            // floor div by 1000
            set(adj_sec, add(sdiv(get(ms), c(1000)), mul(get(tz), c(60)))),
            IrStmt::If {
                cond: band(lt(get(ms), c(0)), ne(srem(get(ms), c(1000)), c(0))),
                then_body: vec![set(adj_sec, sub(get(adj_sec), c(1)))],
                else_body: vec![],
            },
            set(days, sdiv(get(adj_sec), c(86400))),
            set(rem, srem(get(adj_sec), c(86400))),
            IrStmt::If {
                cond: lt(get(rem), c(0)),
                then_body: vec![set(rem, add(get(rem), c(86400))), set(days, sub(get(days), c(1)))],
                else_body: vec![],
            },
            set(hh, sdiv(get(rem), c(3600))),
            set(mm, sdiv(srem(get(rem), c(3600)), c(60))),
            set(ss, srem(get(rem), c(60))),
            set(z, add(get(days), c(719468))),
            IrStmt::If {
                cond: ge(get(z), c(0)),
                then_body: vec![set(era, sdiv(get(z), c(146097)))],
                else_body: vec![set(era, sdiv(sub(get(z), c(146096)), c(146097)))],
            },
            set(doe, sub(get(z), mul(get(era), c(146097)))),
            set(
                yoe,
                sdiv(
                    sub(add(sub(get(doe), sdiv(get(doe), c(1460))), sdiv(get(doe), c(36524))), sdiv(get(doe), c(146096))),
                    c(365),
                ),
            ),
            set(yr, add(get(yoe), mul(get(era), c(400)))),
            set(doy, sub(get(doe), sub(add(mul(c(365), get(yoe)), sdiv(get(yoe), c(4))), sdiv(get(yoe), c(100))))),
            set(mp, sdiv(add(mul(c(5), get(doy)), c(2)), c(153))),
            set(day, add(sub(get(doy), sdiv(add(mul(c(153), get(mp)), c(2)), c(5))), c(1))),
            IrStmt::If {
                cond: lt(get(mp), c(10)),
                then_body: vec![set(mon, add(get(mp), c(3)))],
                else_body: vec![set(mon, sub(get(mp), c(9)))],
            },
            IrStmt::If {
                cond: le(get(mon), c(2)),
                then_body: vec![set(yr, add(get(yr), c(1)))],
                else_body: vec![],
            },
            set(tup, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(48)] }),
            IrStmt::StoreI64 { ptr: get(tup), offset: 0, value: get(yr) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 8, value: get(mon) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 16, value: get(day) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 24, value: get(hh) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 32, value: get(mm) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 40, value: get(ss) },
            IrStmt::Return(Some(get(tup))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_date_parts".into(),
            exported: false,
            params: make_params(&["ms", "tz"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_date_format_iso(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_date_format_iso") {
            return fid;
        }
        let parts_fn = self.get_or_build_date_parts();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_date_format_iso".into(), fid);
        let mut b = HelperBuilder::new(2);
        let ms = LocalId(0);
        let tz = LocalId(1);
        let tup = b.loc("tup");
        let yr = b.loc("yr");
        let mon = b.loc("mon");
        let day = b.loc("day");
        let hh = b.loc("hh");
        let mm = b.loc("mm");
        let ss = b.loc("ss");
        let slen = b.loc("slen");
        let out_s = b.loc("out_s");
        let atz = b.loc("atz");
        let tzh = b.loc("tzh");
        let tzm = b.loc("tzm");
        let mut body = vec![
            set(tup, IrExpr::Call { fn_id: parts_fn, args: vec![get(ms), get(tz)], ret_ty: IrType::I64 }),
            set(yr, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(tup)] }),
            set(mon, IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![get(tup)] }),
            set(day, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(tup)] }),
            set(hh, IrExpr::Builtin { op: BuiltinOp::LoadI64(24), args: vec![get(tup)] }),
            set(mm, IrExpr::Builtin { op: BuiltinOp::LoadI64(32), args: vec![get(tup)] }),
            set(ss, IrExpr::Builtin { op: BuiltinOp::LoadI64(40), args: vec![get(tup)] }),
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(tup)] }),
            IrStmt::If {
                cond: eq(get(tz), c(0)),
                then_body: vec![set(slen, c(20))],
                else_body: vec![set(slen, c(25))],
            },
            set(out_s, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), get(slen))] }),
            IrStmt::StoreI64 { ptr: get(out_s), offset: 0, value: get(slen) },
            // YYYY-MM-DDTHH:MM:SS
            store_str_byte(out_s, c(0), add(c(48), srem(sdiv(get(yr), c(1000)), c(10)))),
            store_str_byte(out_s, c(1), add(c(48), srem(sdiv(get(yr), c(100)), c(10)))),
            store_str_byte(out_s, c(2), add(c(48), srem(sdiv(get(yr), c(10)), c(10)))),
            store_str_byte(out_s, c(3), add(c(48), srem(get(yr), c(10)))),
            store_str_byte(out_s, c(4), c(45)), // '-'
            store_str_byte(out_s, c(5), add(c(48), sdiv(get(mon), c(10)))),
            store_str_byte(out_s, c(6), add(c(48), srem(get(mon), c(10)))),
            store_str_byte(out_s, c(7), c(45)), // '-'
            store_str_byte(out_s, c(8), add(c(48), sdiv(get(day), c(10)))),
            store_str_byte(out_s, c(9), add(c(48), srem(get(day), c(10)))),
            store_str_byte(out_s, c(10), c(84)), // 'T'
            store_str_byte(out_s, c(11), add(c(48), sdiv(get(hh), c(10)))),
            store_str_byte(out_s, c(12), add(c(48), srem(get(hh), c(10)))),
            store_str_byte(out_s, c(13), c(58)), // ':'
            store_str_byte(out_s, c(14), add(c(48), sdiv(get(mm), c(10)))),
            store_str_byte(out_s, c(15), add(c(48), srem(get(mm), c(10)))),
            store_str_byte(out_s, c(16), c(58)), // ':'
            store_str_byte(out_s, c(17), add(c(48), sdiv(get(ss), c(10)))),
            store_str_byte(out_s, c(18), add(c(48), srem(get(ss), c(10)))),
        ];
        body.push(IrStmt::If {
            cond: eq(get(tz), c(0)),
            then_body: vec![store_str_byte(out_s, c(19), c(90))], // 'Z'
            else_body: vec![
                IrStmt::If {
                    cond: ge(get(tz), c(0)),
                    then_body: vec![
                        store_str_byte(out_s, c(19), c(43)), // '+'
                        set(atz, get(tz)),
                    ],
                    else_body: vec![
                        store_str_byte(out_s, c(19), c(45)), // '-'
                        set(atz, IrExpr::NegI64(Box::new(get(tz)))),
                    ],
                },
                set(tzh, sdiv(get(atz), c(60))),
                set(tzm, srem(get(atz), c(60))),
                store_str_byte(out_s, c(20), add(c(48), sdiv(get(tzh), c(10)))),
                store_str_byte(out_s, c(21), add(c(48), srem(get(tzh), c(10)))),
                store_str_byte(out_s, c(22), c(58)), // ':'
                store_str_byte(out_s, c(23), add(c(48), sdiv(get(tzm), c(10)))),
                store_str_byte(out_s, c(24), add(c(48), srem(get(tzm), c(10)))),
            ],
        });
        body.push(IrStmt::Return(Some(get(out_s))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_date_format_iso".into(),
            exported: false,
            params: make_params(&["ms", "tz"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_date_parse_iso(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_date_parse_iso") {
            return fid;
        }
        let ymd_fn = self.get_or_build_date_from_ymd_hms();
        let err_sid = self.lowerer.intern_str("invalid ISO-8601 date");
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_date_parse_iso".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let yr = b.loc("yr");
        let mon = b.loc("mon");
        let day = b.loc("day");
        let hh = b.loc("hh");
        let mm = b.loc("mm");
        let ss = b.loc("ss");
        let tz = b.loc("tz");
        let ch = b.loc("ch");
        let res = b.loc("res");
        let ms = b.loc("ms");
        let ret_err = || -> Vec<IrStmt> {
            vec![
                set(res, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }),
                IrStmt::StoreI64 { ptr: get(res), offset: 0, value: c(1) },
                IrStmt::StoreI64 { ptr: get(res), offset: 8, value: IrExpr::StrConst(err_sid) },
                IrStmt::Return(Some(get(res))),
            ]
        };
        let d2 = |off: i64| -> IrExpr {
            add(
                mul(sub(load_str_byte(s, c(off)), c(48)), c(10)),
                sub(load_str_byte(s, c(off + 1)), c(48)),
            )
        };
        let mut body = vec![
            set(len, load_str_len(s)),
            IrStmt::If { cond: lt(get(len), c(10)), then_body: ret_err(), else_body: vec![] },
            IrStmt::If {
                cond: bor(ne(load_str_byte(s, c(4)), c(45)), ne(load_str_byte(s, c(7)), c(45))),
                then_body: ret_err(),
                else_body: vec![],
            },
            set(yr, add(mul(d2(0), c(100)), d2(2))),
            set(mon, d2(5)),
            set(day, d2(8)),
            set(hh, c(0)),
            set(mm, c(0)),
            set(ss, c(0)),
            set(tz, c(0)),
            IrStmt::If {
                cond: bor(lt(get(mon), c(1)), bor(gt(get(mon), c(12)), bor(lt(get(day), c(1)), gt(get(day), c(31))))),
                then_body: ret_err(),
                else_body: vec![],
            },
        ];
        // Optional `THH:MM:SS` + `Z` / `+HH:MM` / `-HH:MM`
        body.push(IrStmt::If {
            cond: ge(get(len), c(19)),
            then_body: vec![
                set(hh, d2(11)),
                set(mm, d2(14)),
                set(ss, d2(17)),
                IrStmt::If {
                    cond: ge(get(len), c(25)),
                    then_body: vec![
                        set(ch, load_str_byte(s, c(19))),
                        IrStmt::If {
                            cond: eq(get(ch), c(43)), // '+'
                            then_body: vec![set(tz, add(mul(d2(20), c(60)), d2(23)))],
                            else_body: vec![IrStmt::If {
                                cond: eq(get(ch), c(45)), // '-'
                                then_body: vec![set(tz, IrExpr::NegI64(Box::new(add(mul(d2(20), c(60)), d2(23)))))],
                                else_body: vec![],
                            }],
                        },
                    ],
                    else_body: vec![],
                },
            ],
            else_body: vec![],
        });
        body.push(set(
            ms,
            IrExpr::Call {
                fn_id: ymd_fn,
                args: vec![get(yr), get(mon), get(day), get(hh), get(mm), get(ss), get(tz)],
                ret_ty: IrType::I64,
            },
        ));
        body.push(set(res, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }));
        body.push(IrStmt::StoreI64 { ptr: get(res), offset: 0, value: c(0) });
        body.push(IrStmt::StoreI64 { ptr: get(res), offset: 8, value: get(ms) });
        body.push(IrStmt::Return(Some(get(res))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_date_parse_iso".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_date_weekday(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_date_weekday") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_date_weekday".into(), fid);
        let mut b = HelperBuilder::new(2);
        let ms = LocalId(0);
        let tz = LocalId(1);
        let adj_sec = b.loc("adj_sec");
        let days = b.loc("days");
        let rem = b.loc("rem");
        let wd = b.loc("wd");
        let body = vec![
            set(adj_sec, add(sdiv(get(ms), c(1000)), mul(get(tz), c(60)))),
            IrStmt::If {
                cond: band(lt(get(ms), c(0)), ne(srem(get(ms), c(1000)), c(0))),
                then_body: vec![set(adj_sec, sub(get(adj_sec), c(1)))],
                else_body: vec![],
            },
            set(days, sdiv(get(adj_sec), c(86400))),
            set(rem, srem(get(adj_sec), c(86400))),
            IrStmt::If {
                cond: lt(get(rem), c(0)),
                then_body: vec![set(days, sub(get(days), c(1)))],
                else_body: vec![],
            },
            // 1970-01-01 was Thursday (3 in Mon=0..Sun=6)
            set(wd, srem(add(srem(add(get(days), c(3)), c(7)), c(7)), c(7))),
            IrStmt::Return(Some(get(wd))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_date_weekday".into(),
            exported: false,
            params: make_params(&["ms", "tz"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_url_encode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_url_encode") {
            return fid;
        }
        let hex_sid = self.lowerer.intern_str("0123456789ABCDEF");
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_url_encode".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let out_s = b.loc("out_s");
        let i = b.loc("i");
        let oi = b.loc("oi");
        let ch = b.loc("ch");
        let hex = b.loc("hex");
        let is_unreserved = bor(
            bor(in_range(get(ch), 48, 57), in_range(get(ch), 65, 90)),
            bor(
                in_range(get(ch), 97, 122),
                bor(bor(eq(get(ch), c(45)), eq(get(ch), c(95))), bor(eq(get(ch), c(46)), eq(get(ch), c(126)))),
            ),
        );
        let body = vec![
            set(len, load_str_len(s)),
            set(hex, IrExpr::StrConst(hex_sid)),
            set(out_s, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), mul(get(len), c(3)))] }),
            set(i, c(0)),
            set(oi, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(ch, load_str_byte(s, get(i))),
                IrStmt::If {
                    cond: is_unreserved,
                    then_body: vec![
                        store_str_byte(out_s, get(oi), get(ch)),
                        set(oi, add(get(oi), c(1))),
                    ],
                    else_body: vec![
                        store_str_byte(out_s, get(oi), c(37)), // '%'
                        store_str_byte(out_s, add(get(oi), c(1)), load_str_byte(hex, sdiv(get(ch), c(16)))),
                        store_str_byte(out_s, add(get(oi), c(2)), load_str_byte(hex, srem(get(ch), c(16)))),
                        set(oi, add(get(oi), c(3))),
                    ],
                },
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::StoreI64 { ptr: get(out_s), offset: 0, value: get(oi) },
            IrStmt::Return(Some(get(out_s))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_url_encode".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_url_decode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_url_decode") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_url_decode".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let out_s = b.loc("out_s");
        let i = b.loc("i");
        let oi = b.loc("oi");
        let ch = b.loc("ch");
        let h1 = b.loc("h1");
        let h2 = b.loc("h2");
        let hex_val = |src_l: LocalId, dst_l: LocalId| -> IrStmt {
            IrStmt::If {
                cond: in_range(get(src_l), 48, 57),
                then_body: vec![set(dst_l, sub(get(src_l), c(48)))],
                else_body: vec![IrStmt::If {
                    cond: in_range(get(src_l), 65, 70),
                    then_body: vec![set(dst_l, sub(get(src_l), c(55)))],
                    else_body: vec![IrStmt::If {
                        cond: in_range(get(src_l), 97, 102),
                        then_body: vec![set(dst_l, sub(get(src_l), c(87)))],
                        else_body: vec![set(dst_l, c(-1))],
                    }],
                }],
            }
        };
        let d1 = b.loc("d1");
        let d2 = b.loc("d2");
        let body = vec![
            set(len, load_str_len(s)),
            set(out_s, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), get(len))] }),
            set(i, c(0)),
            set(oi, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(ch, load_str_byte(s, get(i))),
                IrStmt::If {
                    cond: eq(get(ch), c(43)), // '+'
                    then_body: vec![
                        store_str_byte(out_s, get(oi), c(32)),
                        set(oi, add(get(oi), c(1))),
                        set(i, add(get(i), c(1))),
                    ],
                    else_body: vec![IrStmt::If {
                        cond: band(eq(get(ch), c(37)), le(add(get(i), c(3)), get(len))),
                        then_body: vec![
                            set(h1, load_str_byte(s, add(get(i), c(1)))),
                            set(h2, load_str_byte(s, add(get(i), c(2)))),
                            hex_val(h1, d1),
                            hex_val(h2, d2),
                            IrStmt::If {
                                cond: band(ge(get(d1), c(0)), ge(get(d2), c(0))),
                                then_body: vec![
                                    store_str_byte(out_s, get(oi), add(mul(get(d1), c(16)), get(d2))),
                                    set(oi, add(get(oi), c(1))),
                                    set(i, add(get(i), c(3))),
                                ],
                                else_body: vec![
                                    store_str_byte(out_s, get(oi), get(ch)),
                                    set(oi, add(get(oi), c(1))),
                                    set(i, add(get(i), c(1))),
                                ],
                            },
                        ],
                        else_body: vec![
                            store_str_byte(out_s, get(oi), get(ch)),
                            set(oi, add(get(oi), c(1))),
                            set(i, add(get(i), c(1))),
                        ],
                    }],
                },
            ]),
            IrStmt::StoreI64 { ptr: get(out_s), offset: 0, value: get(oi) },
            IrStmt::Return(Some(get(out_s))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_url_decode".into(),
            exported: false,
            params: make_params(&["s"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_url_query_get(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_url_query_get") {
            return fid;
        }
        let dec_fn = self.get_or_build_url_decode();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_url_query_get".into(), fid);
        let mut b = HelperBuilder::new(2);
        let url = LocalId(0);
        let key = LocalId(1);
        let ulen = b.loc("ulen");
        let pos = b.loc("pos");
        let pstart = b.loc("pstart");
        let eq_pos = b.loc("eq_pos");
        let pend = b.loc("pend");
        let ch = b.loc("ch");
        let klen = b.loc("klen");
        let vstart = b.loc("vstart");
        let vlen = b.loc("vlen");
        let opt = b.loc("opt");

        let mut body = vec![set(ulen, load_str_len(url)), set(pos, c(0))];
        // If `?` exists in url, advance pos right past `?`
        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(pos), get(ulen)), then_body: vec![set(pos, c(0)), IrStmt::Break], else_body: vec![] },
            IrStmt::If {
                cond: eq(load_str_byte(url, get(pos)), c(63)), // '?'
                then_body: vec![set(pos, add(get(pos), c(1))), IrStmt::Break],
                else_body: vec![],
            },
            set(pos, add(get(pos), c(1))),
        ]));

        let mut pair_loop = vec![IrStmt::If {
            cond: ge(get(pos), get(ulen)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        pair_loop.push(set(pstart, get(pos)));
        pair_loop.push(set(eq_pos, c(-1)));
        pair_loop.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(pos), get(ulen)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(ch, load_str_byte(url, get(pos))),
            IrStmt::If { cond: eq(get(ch), c(38)), then_body: vec![IrStmt::Break], else_body: vec![] }, // '&'
            IrStmt::If {
                cond: band(eq(get(ch), c(61)), eq(get(eq_pos), c(-1))), // '='
                then_body: vec![set(eq_pos, get(pos))],
                else_body: vec![],
            },
            set(pos, add(get(pos), c(1))),
        ]));
        pair_loop.push(set(pend, get(pos)));
        pair_loop.push(IrStmt::If {
            cond: lt(get(pos), get(ulen)),
            then_body: vec![set(pos, add(get(pos), c(1)))],
            else_body: vec![],
        });
        let mut check_k = Vec::new();
        check_k.push(set(klen, sub(get(eq_pos), get(pstart))));
        let ksub = emit_alloc_substr(&mut b, url, pstart, klen, &mut check_k);
        let kdec = b.loc("kdec");
        check_k.push(set(kdec, IrExpr::Call { fn_id: dec_fn, args: vec![get(ksub)], ret_ty: IrType::I64 }));
        check_k.push(IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(ksub)] }));
        let mut hit = vec![
            set(vstart, add(get(eq_pos), c(1))),
            set(vlen, sub(get(pend), get(vstart))),
        ];
        let vsub = emit_alloc_substr(&mut b, url, vstart, vlen, &mut hit);
        let vdec = b.loc("vdec");
        hit.push(set(vdec, IrExpr::Call { fn_id: dec_fn, args: vec![get(vsub)], ret_ty: IrType::I64 }));
        hit.push(IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(vsub)] }));
        hit.push(IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(kdec)] }));
        hit.push(set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }));
        hit.push(IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(0) });
        hit.push(IrStmt::StoreI64 { ptr: get(opt), offset: 8, value: get(vdec) });
        hit.push(IrStmt::Return(Some(get(opt))));
        check_k.push(IrStmt::If {
            cond: IrExpr::Builtin { op: BuiltinOp::StrEq, args: vec![get(kdec), get(key)] },
            then_body: hit,
            else_body: vec![IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(kdec)] })],
        });
        pair_loop.push(IrStmt::If {
            cond: ge(get(eq_pos), c(0)),
            then_body: check_k,
            else_body: vec![],
        });
        body.push(IrStmt::Loop(pair_loop));
        body.push(set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(8)] }));
        body.push(IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(1) });
        body.push(IrStmt::Return(Some(get(opt))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_url_query_get".into(),
            exported: false,
            params: make_params(&["url", "key"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    /// Pure-IR regex engine:
    /// `__ia_regex_match_alt(pat, p_start, p_end, text, t_pos, t_len) -> end_pos (>=0) or -1`.
    fn get_or_build_regex_core(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_regex_match_alt") {
            return fid;
        }
        let alt_fid = self.lowerer.alloc_extra_fn_id();
        let seq_fid = self.lowerer.alloc_extra_fn_id();
        let atom_fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_regex_match_alt".into(), alt_fid);

        // 1. __ia_regex_match_atom(pat, a_start, a_end, text, t_pos, t_len) -> end_pos or -1
        {
            let mut b = HelperBuilder::new(6);
            let (pat, ps, pe, text, ti, tlen) = (
                LocalId(0), LocalId(1), LocalId(2), LocalId(3), LocalId(4), LocalId(5),
            );
            let ch = b.loc("ch");
            let tc = b.loc("tc");
            let esc = b.loc("esc");
            let ci = b.loc("ci");
            let neg = b.loc("neg");
            let matched = b.loc("matched");
            let lo = b.loc("lo");
            let hi = b.loc("hi");
            let is_digit = |x: LocalId| in_range(get(x), 48, 57);
            let is_word = |x: LocalId| {
                bor(bor(in_range(get(x), 48, 57), in_range(get(x), 65, 90)), bor(in_range(get(x), 97, 122), eq(get(x), c(95))))
            };
            let is_space = |x: LocalId| {
                bor(bor(eq(get(x), c(32)), eq(get(x), c(9))), bor(eq(get(x), c(10)), eq(get(x), c(13))))
            };
            let body = vec![
                set(ch, load_str_byte(pat, get(ps))),
                // Parenthesized group `(...)`
                IrStmt::If {
                    cond: eq(get(ch), c(40)), // '('
                    then_body: vec![IrStmt::Return(Some(IrExpr::Call {
                        fn_id: alt_fid,
                        args: vec![get(pat), add(get(ps), c(1)), sub(get(pe), c(1)), get(text), get(ti), get(tlen)],
                        ret_ty: IrType::I64,
                    }))],
                    else_body: vec![],
                },
                // Need at least 1 byte in text for single-char atoms
                IrStmt::If { cond: ge(get(ti), get(tlen)), then_body: vec![IrStmt::Return(Some(c(-1)))], else_body: vec![] },
                set(tc, load_str_byte(text, get(ti))),
                // Wildcard `.`
                IrStmt::If {
                    cond: eq(get(ch), c(46)), // '.'
                    then_body: vec![IrStmt::If {
                        cond: ne(get(tc), c(10)),
                        then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))],
                        else_body: vec![IrStmt::Return(Some(c(-1)))],
                    }],
                    else_body: vec![],
                },
                // Backslash escape `\d`, `\D`, `\w`, `\W`, `\s`, `\S`, `\x`
                IrStmt::If {
                    cond: band(eq(get(ch), c(92)), lt(add(get(ps), c(1)), get(pe))),
                    then_body: vec![
                        set(esc, load_str_byte(pat, add(get(ps), c(1)))),
                        IrStmt::If {
                            cond: eq(get(esc), c(100)), // 'd'
                            then_body: vec![IrStmt::If { cond: is_digit(tc), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(esc), c(68)), // 'D'
                            then_body: vec![IrStmt::If { cond: IrExpr::BoolNot(Box::new(is_digit(tc))), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(esc), c(119)), // 'w'
                            then_body: vec![IrStmt::If { cond: is_word(tc), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(esc), c(87)), // 'W'
                            then_body: vec![IrStmt::If { cond: IrExpr::BoolNot(Box::new(is_word(tc))), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(esc), c(115)), // 's'
                            then_body: vec![IrStmt::If { cond: is_space(tc), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(esc), c(83)), // 'S'
                            then_body: vec![IrStmt::If { cond: IrExpr::BoolNot(Box::new(is_space(tc))), then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))], else_body: vec![IrStmt::Return(Some(c(-1)))] }],
                            else_body: vec![],
                        },
                        IrStmt::If {
                            cond: eq(get(tc), get(esc)),
                            then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))],
                            else_body: vec![IrStmt::Return(Some(c(-1)))],
                        },
                    ],
                    else_body: vec![],
                },
                // Character class `[...]` or `[^...]`
                IrStmt::If {
                    cond: eq(get(ch), c(91)), // '['
                    then_body: vec![
                        set(ci, add(get(ps), c(1))),
                        set(neg, c(0)),
                        set(matched, c(0)),
                        IrStmt::If {
                            cond: band(lt(get(ci), sub(get(pe), c(1))), eq(load_str_byte(pat, get(ci)), c(94))),
                            then_body: vec![set(neg, c(1)), set(ci, add(get(ci), c(1)))],
                            else_body: vec![],
                        },
                        IrStmt::Loop(vec![
                            IrStmt::If { cond: ge(get(ci), sub(get(pe), c(1))), then_body: vec![IrStmt::Break], else_body: vec![] },
                            set(lo, load_str_byte(pat, get(ci))),
                            IrStmt::If {
                                cond: band(
                                    lt(add(get(ci), c(2)), sub(get(pe), c(1))),
                                    eq(load_str_byte(pat, add(get(ci), c(1))), c(45)),
                                ),
                                then_body: vec![
                                    set(hi, load_str_byte(pat, add(get(ci), c(2)))),
                                    IrStmt::If {
                                        cond: band(ge(get(tc), get(lo)), le(get(tc), get(hi))),
                                        then_body: vec![set(matched, c(1))],
                                        else_body: vec![],
                                    },
                                    set(ci, add(get(ci), c(3))),
                                ],
                                else_body: vec![
                                    IrStmt::If {
                                        cond: eq(get(tc), get(lo)),
                                        then_body: vec![set(matched, c(1))],
                                        else_body: vec![],
                                    },
                                    set(ci, add(get(ci), c(1))),
                                ],
                            },
                        ]),
                        IrStmt::If {
                            cond: ne(get(matched), get(neg)),
                            then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))],
                            else_body: vec![IrStmt::Return(Some(c(-1)))],
                        },
                    ],
                    else_body: vec![],
                },
                // Literal byte match
                IrStmt::If {
                    cond: eq(get(tc), get(ch)),
                    then_body: vec![IrStmt::Return(Some(add(get(ti), c(1))))],
                    else_body: vec![IrStmt::Return(Some(c(-1)))],
                },
            ];
            self.lowerer.extra_functions.push(IrFunction {
                id: atom_fid,
                name: "__ia_regex_match_atom".into(),
                exported: false,
                params: make_params(&["pat", "ps", "pe", "text", "ti", "tlen"]),
                locals: b.locals,
                stack_slots: Vec::new(),
                source_file: String::new(),
                source_line: 0,
                source_col: 0,
                ret_ty: IrType::I64,
                body,
            });
        }

        // 2. __ia_regex_match_seq(pat, ps, pe, text, ti, tlen) -> end_pos or -1
        {
            let mut b = HelperBuilder::new(6);
            let (pat, ps, pe, text, ti, tlen) = (
                LocalId(0), LocalId(1), LocalId(2), LocalId(3), LocalId(4), LocalId(5),
            );
            let ch = b.loc("ch");
            let aend = b.loc("aend");
            let qend = b.loc("qend");
            let qmin = b.loc("qmin");
            let qmax = b.loc("qmax");
            let depth = b.loc("depth");
            let qi = b.loc("qi");
            let num = b.loc("num");
            let has_comma = b.loc("has_comma");
            let pos_arr = b.loc("pos_arr");
            let cnt = b.loc("cnt");
            let cur = b.loc("cur");
            let nxt = b.loc("nxt");
            let r = b.loc("r");
            let k = b.loc("k");

            let body = vec![
                // Base case: empty sequence matches at `ti`
                IrStmt::If { cond: ge(get(ps), get(pe)), then_body: vec![IrStmt::Return(Some(get(ti)))], else_body: vec![] },
                set(ch, load_str_byte(pat, get(ps))),
                // Anchor `^`
                IrStmt::If {
                    cond: eq(get(ch), c(94)), // '^'
                    then_body: vec![IrStmt::If {
                        cond: eq(get(ti), c(0)),
                        then_body: vec![IrStmt::Return(Some(IrExpr::Call {
                            fn_id: seq_fid,
                            args: vec![get(pat), add(get(ps), c(1)), get(pe), get(text), get(ti), get(tlen)],
                            ret_ty: IrType::I64,
                        }))],
                        else_body: vec![IrStmt::Return(Some(c(-1)))],
                    }],
                    else_body: vec![],
                },
                // Anchor `$`
                IrStmt::If {
                    cond: eq(get(ch), c(36)), // '$'
                    then_body: vec![IrStmt::If {
                        cond: eq(get(ti), get(tlen)),
                        then_body: vec![IrStmt::Return(Some(IrExpr::Call {
                            fn_id: seq_fid,
                            args: vec![get(pat), add(get(ps), c(1)), get(pe), get(text), get(ti), get(tlen)],
                            ret_ty: IrType::I64,
                        }))],
                        else_body: vec![IrStmt::Return(Some(c(-1)))],
                    }],
                    else_body: vec![],
                },
                // Determine atom boundary `[ps, aend)`
                set(aend, add(get(ps), c(1))),
                IrStmt::If {
                    cond: band(eq(get(ch), c(92)), lt(add(get(ps), c(1)), get(pe))), // '\x'
                    then_body: vec![set(aend, add(get(ps), c(2)))],
                    else_body: vec![IrStmt::If {
                        cond: eq(get(ch), c(91)), // '[...]'
                        then_body: vec![
                            set(aend, add(get(ps), c(1))),
                            IrStmt::Loop(vec![
                                IrStmt::If { cond: ge(get(aend), get(pe)), then_body: vec![IrStmt::Break], else_body: vec![] },
                                IrStmt::If {
                                    cond: eq(load_str_byte(pat, get(aend)), c(93)), // ']'
                                    then_body: vec![set(aend, add(get(aend), c(1))), IrStmt::Break],
                                    else_body: vec![],
                                },
                                set(aend, add(get(aend), c(1))),
                            ]),
                        ],
                        else_body: vec![IrStmt::If {
                            cond: eq(get(ch), c(40)), // '(...)'
                            then_body: vec![
                                set(depth, c(1)),
                                set(aend, add(get(ps), c(1))),
                                IrStmt::Loop(vec![
                                    IrStmt::If { cond: bor(ge(get(aend), get(pe)), le(get(depth), c(0))), then_body: vec![IrStmt::Break], else_body: vec![] },
                                    IrStmt::If {
                                        cond: eq(load_str_byte(pat, get(aend)), c(92)),
                                        then_body: vec![set(aend, add(get(aend), c(2))), IrStmt::Continue],
                                        else_body: vec![],
                                    },
                                    IrStmt::If {
                                        cond: eq(load_str_byte(pat, get(aend)), c(40)),
                                        then_body: vec![set(depth, add(get(depth), c(1)))],
                                        else_body: vec![IrStmt::If {
                                            cond: eq(load_str_byte(pat, get(aend)), c(41)),
                                            then_body: vec![set(depth, sub(get(depth), c(1)))],
                                            else_body: vec![],
                                        }],
                                    },
                                    set(aend, add(get(aend), c(1))),
                                ]),
                            ],
                            else_body: vec![],
                        }],
                    }],
                },
                // Parse optional quantifier at `aend`
                set(qend, get(aend)),
                set(qmin, c(1)),
                set(qmax, c(1)),
                IrStmt::If {
                    cond: lt(get(aend), get(pe)),
                    then_body: vec![
                        set(ch, load_str_byte(pat, get(aend))),
                        IrStmt::If {
                            cond: eq(get(ch), c(42)), // '*'
                            then_body: vec![set(qmin, c(0)), set(qmax, c(1000000)), set(qend, add(get(aend), c(1)))],
                            else_body: vec![IrStmt::If {
                                cond: eq(get(ch), c(43)), // '+'
                                then_body: vec![set(qmin, c(1)), set(qmax, c(1000000)), set(qend, add(get(aend), c(1)))],
                                else_body: vec![IrStmt::If {
                                    cond: eq(get(ch), c(63)), // '?'
                                    then_body: vec![set(qmin, c(0)), set(qmax, c(1)), set(qend, add(get(aend), c(1)))],
                                    else_body: vec![IrStmt::If {
                                        cond: eq(get(ch), c(123)), // '{m,n}'
                                        then_body: vec![
                                            set(qi, add(get(aend), c(1))),
                                            set(num, c(0)),
                                            IrStmt::Loop(vec![
                                                IrStmt::If { cond: ge(get(qi), get(pe)), then_body: vec![IrStmt::Break], else_body: vec![] },
                                                set(ch, load_str_byte(pat, get(qi))),
                                                IrStmt::If {
                                                    cond: in_range(get(ch), 48, 57),
                                                    then_body: vec![set(num, add(mul(get(num), c(10)), sub(get(ch), c(48)))), set(qi, add(get(qi), c(1)))],
                                                    else_body: vec![IrStmt::Break],
                                                },
                                            ]),
                                            set(qmin, get(num)),
                                            set(qmax, get(num)),
                                            set(has_comma, c(0)),
                                            IrStmt::If {
                                                cond: band(lt(get(qi), get(pe)), eq(load_str_byte(pat, get(qi)), c(44))),
                                                then_body: vec![
                                                    set(has_comma, c(1)),
                                                    set(qi, add(get(qi), c(1))),
                                                    set(num, c(0)),
                                                    IrStmt::If {
                                                        cond: band(lt(get(qi), get(pe)), eq(load_str_byte(pat, get(qi)), c(125))),
                                                        then_body: vec![set(qmax, c(1000000))],
                                                        else_body: vec![
                                                            IrStmt::Loop(vec![
                                                                IrStmt::If { cond: ge(get(qi), get(pe)), then_body: vec![IrStmt::Break], else_body: vec![] },
                                                                set(ch, load_str_byte(pat, get(qi))),
                                                                IrStmt::If {
                                                                    cond: in_range(get(ch), 48, 57),
                                                                    then_body: vec![set(num, add(mul(get(num), c(10)), sub(get(ch), c(48)))), set(qi, add(get(qi), c(1)))],
                                                                    else_body: vec![IrStmt::Break],
                                                                },
                                                            ]),
                                                            set(qmax, get(num)),
                                                        ],
                                                    },
                                                ],
                                                else_body: vec![],
                                            },
                                            IrStmt::If {
                                                cond: band(lt(get(qi), get(pe)), eq(load_str_byte(pat, get(qi)), c(125))),
                                                then_body: vec![set(qend, add(get(qi), c(1)))],
                                                else_body: vec![set(qmin, c(1)), set(qmax, c(1))],
                                            },
                                            // suppress unused warning
                                            IrStmt::If { cond: eq(get(has_comma), c(-99)), then_body: vec![], else_body: vec![] },
                                        ],
                                        else_body: vec![],
                                    }],
                                }],
                            }],
                        },
                    ],
                    else_body: vec![],
                },
                // Fast path: non-quantified atom (`qmin == 1 && qmax == 1`)
                IrStmt::If {
                    cond: band(eq(get(qmin), c(1)), eq(get(qmax), c(1))),
                    then_body: vec![
                        set(nxt, IrExpr::Call {
                            fn_id: atom_fid,
                            args: vec![get(pat), get(ps), get(aend), get(text), get(ti), get(tlen)],
                            ret_ty: IrType::I64,
                        }),
                        IrStmt::If {
                            cond: lt(get(nxt), c(0)),
                            then_body: vec![IrStmt::Return(Some(c(-1)))],
                            else_body: vec![IrStmt::Return(Some(IrExpr::Call {
                                fn_id: seq_fid,
                                args: vec![get(pat), get(qend), get(pe), get(text), get(nxt), get(tlen)],
                                ret_ty: IrType::I64,
                            }))],
                        },
                    ],
                    else_body: vec![],
                },
                // Quantified atom: collect greedy match positions up to qmax (bounded by text len + 1)
                set(pos_arr, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(add(get(tlen), c(2)), c(8))] }),
                IrStmt::StoreI64 { ptr: get(pos_arr), offset: 0, value: get(ti) },
                set(cnt, c(0)),
                set(cur, get(ti)),
                IrStmt::Loop(vec![
                    IrStmt::If { cond: ge(get(cnt), get(qmax)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    IrStmt::If { cond: gt(get(cnt), get(tlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    set(nxt, IrExpr::Call {
                        fn_id: atom_fid,
                        args: vec![get(pat), get(ps), get(aend), get(text), get(cur), get(tlen)],
                        ret_ty: IrType::I64,
                    }),
                    IrStmt::If { cond: le(get(nxt), get(cur)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    set(cnt, add(get(cnt), c(1))),
                    set(cur, get(nxt)),
                    IrStmt::StoreI64 { ptr: add(get(pos_arr), mul(get(cnt), c(8))), offset: 0, value: get(cur) },
                ]),
                // Backtrack from `k = cnt` down to `qmin`
                set(k, get(cnt)),
                set(r, c(-1)),
                IrStmt::Loop(vec![
                    IrStmt::If { cond: lt(get(k), get(qmin)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    set(cur, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![add(get(pos_arr), mul(get(k), c(8)))] }),
                    set(r, IrExpr::Call {
                        fn_id: seq_fid,
                        args: vec![get(pat), get(qend), get(pe), get(text), get(cur), get(tlen)],
                        ret_ty: IrType::I64,
                    }),
                    IrStmt::If { cond: ge(get(r), c(0)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    set(k, sub(get(k), c(1))),
                ]),
                IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(pos_arr)] }),
                IrStmt::Return(Some(get(r))),
            ];
            self.lowerer.extra_functions.push(IrFunction {
                id: seq_fid,
                name: "__ia_regex_match_seq".into(),
                exported: false,
                params: make_params(&["pat", "ps", "pe", "text", "ti", "tlen"]),
                locals: b.locals,
                stack_slots: Vec::new(),
                source_file: String::new(),
                source_line: 0,
                source_col: 0,
                ret_ty: IrType::I64,
                body,
            });
        }

        // 3. __ia_regex_match_alt(pat, ps, pe, text, ti, tlen) -> splits on top-level `|`
        {
            let mut b = HelperBuilder::new(6);
            let (pat, ps, pe, text, ti, tlen) = (
                LocalId(0), LocalId(1), LocalId(2), LocalId(3), LocalId(4), LocalId(5),
            );
            let seg = b.loc("seg");
            let i = b.loc("i");
            let depth = b.loc("depth");
            let in_cc = b.loc("in_cc");
            let ch = b.loc("ch");
            let r = b.loc("r");
            let body = vec![
                set(seg, get(ps)),
                set(i, get(ps)),
                set(depth, c(0)),
                set(in_cc, c(0)),
                IrStmt::Loop(vec![
                    IrStmt::If { cond: ge(get(i), get(pe)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    set(ch, load_str_byte(pat, get(i))),
                    IrStmt::If {
                        cond: eq(get(ch), c(92)), // '\'
                        then_body: vec![set(i, add(get(i), c(2))), IrStmt::Continue],
                        else_body: vec![],
                    },
                    IrStmt::If {
                        cond: eq(get(in_cc), c(1)),
                        then_body: vec![
                            IrStmt::If { cond: eq(get(ch), c(93)), then_body: vec![set(in_cc, c(0))], else_body: vec![] },
                            set(i, add(get(i), c(1))),
                            IrStmt::Continue,
                        ],
                        else_body: vec![],
                    },
                    IrStmt::If { cond: eq(get(ch), c(91)), then_body: vec![set(in_cc, c(1))], else_body: vec![] },
                    IrStmt::If { cond: eq(get(ch), c(40)), then_body: vec![set(depth, add(get(depth), c(1)))], else_body: vec![] },
                    IrStmt::If { cond: eq(get(ch), c(41)), then_body: vec![set(depth, sub(get(depth), c(1)))], else_body: vec![] },
                    IrStmt::If {
                        cond: band(eq(get(ch), c(124)), eq(get(depth), c(0))), // top-level '|'
                        then_body: vec![
                            set(r, IrExpr::Call {
                                fn_id: seq_fid,
                                args: vec![get(pat), get(seg), get(i), get(text), get(ti), get(tlen)],
                                ret_ty: IrType::I64,
                            }),
                            IrStmt::If { cond: ge(get(r), c(0)), then_body: vec![IrStmt::Return(Some(get(r)))], else_body: vec![] },
                            set(seg, add(get(i), c(1))),
                        ],
                        else_body: vec![],
                    },
                    set(i, add(get(i), c(1))),
                ]),
                IrStmt::Return(Some(IrExpr::Call {
                    fn_id: seq_fid,
                    args: vec![get(pat), get(seg), get(pe), get(text), get(ti), get(tlen)],
                    ret_ty: IrType::I64,
                })),
            ];
            self.lowerer.extra_functions.push(IrFunction {
                id: alt_fid,
                name: "__ia_regex_match_alt".into(),
                exported: false,
                params: make_params(&["pat", "ps", "pe", "text", "ti", "tlen"]),
                locals: b.locals,
                stack_slots: Vec::new(),
                source_file: String::new(),
                source_line: 0,
                source_col: 0,
                ret_ty: IrType::I64,
                body,
            });
        }
        alt_fid
    }

    pub(crate) fn get_or_build_regex_is_match(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_regex_is_match") {
            return fid;
        }
        let alt_fn = self.get_or_build_regex_core();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_regex_is_match".into(), fid);
        let mut b = HelperBuilder::new(2);
        let (pat, text) = (LocalId(0), LocalId(1));
        let plen = b.loc("plen");
        let tlen = b.loc("tlen");
        let pos = b.loc("pos");
        let r = b.loc("r");
        let body = vec![
            set(plen, load_str_len(pat)),
            set(tlen, load_str_len(text)),
            set(pos, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: gt(get(pos), get(tlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(r, IrExpr::Call {
                    fn_id: alt_fn,
                    args: vec![get(pat), c(0), get(plen), get(text), get(pos), get(tlen)],
                    ret_ty: IrType::I64,
                }),
                IrStmt::If { cond: ge(get(r), c(0)), then_body: vec![IrStmt::Return(Some(c(1)))], else_body: vec![] },
                set(pos, add(get(pos), c(1))),
            ]),
            IrStmt::Return(Some(c(0))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_regex_is_match".into(),
            exported: false,
            params: make_params(&["pat", "text"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_regex_find(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_regex_find") {
            return fid;
        }
        let alt_fn = self.get_or_build_regex_core();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_regex_find".into(), fid);
        let mut b = HelperBuilder::new(2);
        let (pat, text) = (LocalId(0), LocalId(1));
        let plen = b.loc("plen");
        let tlen = b.loc("tlen");
        let pos = b.loc("pos");
        let r = b.loc("r");
        let mlen = b.loc("mlen");
        let opt = b.loc("opt");
        let mut hit = vec![set(mlen, sub(get(r), get(pos)))];
        let sub = emit_alloc_substr(&mut b, text, pos, mlen, &mut hit);
        hit.push(set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }));
        hit.push(IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(0) });
        hit.push(IrStmt::StoreI64 { ptr: get(opt), offset: 8, value: get(sub) });
        hit.push(IrStmt::Return(Some(get(opt))));
        let body = vec![
            set(plen, load_str_len(pat)),
            set(tlen, load_str_len(text)),
            set(pos, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: gt(get(pos), get(tlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(r, IrExpr::Call {
                    fn_id: alt_fn,
                    args: vec![get(pat), c(0), get(plen), get(text), get(pos), get(tlen)],
                    ret_ty: IrType::I64,
                }),
                IrStmt::If { cond: ge(get(r), c(0)), then_body: hit, else_body: vec![] },
                set(pos, add(get(pos), c(1))),
            ]),
            set(opt, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(8)] }),
            IrStmt::StoreI64 { ptr: get(opt), offset: 0, value: c(1) },
            IrStmt::Return(Some(get(opt))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_regex_find".into(),
            exported: false,
            params: make_params(&["pat", "text"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_regex_find_all(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_regex_find_all") {
            return fid;
        }
        let alt_fn = self.get_or_build_regex_core();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_regex_find_all".into(), fid);
        let mut b = HelperBuilder::new(2);
        let (pat, text) = (LocalId(0), LocalId(1));
        let plen = b.loc("plen");
        let tlen = b.loc("tlen");
        let pos = b.loc("pos");
        let r = b.loc("r");
        let mlen = b.loc("mlen");
        let mut body = vec![
            set(plen, load_str_len(pat)),
            set(tlen, load_str_len(text)),
            set(pos, c(0)),
        ];
        let (hdr, data, llen, lcap) = emit_list_init(&mut b, &mut body);
        let mut hit = vec![set(mlen, sub(get(r), get(pos)))];
        let sub = emit_alloc_substr(&mut b, text, pos, mlen, &mut hit);
        emit_list_push_i64(&mut b, hdr, data, llen, lcap, get(sub), &mut hit);
        hit.push(IrStmt::If {
            cond: gt(get(r), get(pos)),
            then_body: vec![set(pos, get(r))],
            else_body: vec![set(pos, add(get(pos), c(1)))],
        });
        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: gt(get(pos), get(tlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(r, IrExpr::Call {
                fn_id: alt_fn,
                args: vec![get(pat), c(0), get(plen), get(text), get(pos), get(tlen)],
                ret_ty: IrType::I64,
            }),
            IrStmt::If {
                cond: ge(get(r), c(0)),
                then_body: hit,
                else_body: vec![set(pos, add(get(pos), c(1)))],
            },
        ]));
        body.push(IrStmt::Return(Some(get(hdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_regex_find_all".into(),
            exported: false,
            params: make_params(&["pat", "text"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_regex_replace(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_regex_replace") {
            return fid;
        }
        let alt_fn = self.get_or_build_regex_core();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_regex_replace".into(), fid);
        let mut b = HelperBuilder::new(3);
        let (pat, text, rep) = (LocalId(0), LocalId(1), LocalId(2));
        let plen = b.loc("plen");
        let tlen = b.loc("tlen");
        let rlen = b.loc("rlen");
        let cap = b.loc("cap");
        let olen = b.loc("olen");
        let out_s = b.loc("out_s");
        let pos = b.loc("pos");
        let r = b.loc("r");
        let ncap = b.loc("ncap");
        let nout = b.loc("nout");
        let need = b.loc("need");

        let grow = |b_need: IrExpr| -> IrStmt {
            IrStmt::If {
                cond: gt(b_need.clone(), get(cap)),
                then_body: vec![
                    set(ncap, add(mul(get(cap), c(2)), b_need)),
                    set(nout, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), get(ncap))] }),
                    IrStmt::MemCopy { dst: add(get(nout), c(8)), src: add(get(out_s), c(8)), len: get(olen) },
                    IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(out_s)] }),
                    set(out_s, get(nout)),
                    set(cap, get(ncap)),
                ],
                else_body: vec![],
            }
        };

        let body = vec![
            set(plen, load_str_len(pat)),
            set(tlen, load_str_len(text)),
            set(rlen, load_str_len(rep)),
            set(cap, add(add(get(tlen), get(rlen)), c(32))),
            set(olen, c(0)),
            set(out_s, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), get(cap))] }),
            set(pos, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(pos), get(tlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(r, IrExpr::Call {
                    fn_id: alt_fn,
                    args: vec![get(pat), c(0), get(plen), get(text), get(pos), get(tlen)],
                    ret_ty: IrType::I64,
                }),
                IrStmt::If {
                    cond: band(ge(get(r), c(0)), gt(get(r), get(pos))),
                    then_body: vec![
                        set(need, add(get(olen), get(rlen))),
                        grow(get(need)),
                        IrStmt::MemCopy {
                            dst: add(add(get(out_s), c(8)), get(olen)),
                            src: add(get(rep), c(8)),
                            len: get(rlen),
                        },
                        set(olen, add(get(olen), get(rlen))),
                        set(pos, get(r)),
                    ],
                    else_body: vec![
                        set(need, add(get(olen), c(1))),
                        grow(get(need)),
                        store_str_byte(out_s, get(olen), load_str_byte(text, get(pos))),
                        set(olen, add(get(olen), c(1))),
                        set(pos, add(get(pos), c(1))),
                    ],
                },
            ]),
            IrStmt::StoreI64 { ptr: get(out_s), offset: 0, value: get(olen) },
            IrStmt::Return(Some(get(out_s))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_regex_replace".into(),
            exported: false,
            params: make_params(&["pat", "text", "rep"]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_yield_now_poll(&mut self) -> i64 {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_yield_now_poll") {
            return self.lowerer.register_fn_table(fid);
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_yield_now_poll".into(), fid);
        let frame = LocalId(0);
        let body = vec![
            IrStmt::If {
                cond: eq(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(frame)] }, c(0)),
                then_body: vec![
                    IrStmt::StoreI64 { ptr: get(frame), offset: 0, value: c(1) },
                    IrStmt::Return(Some(c(0))), // Pending once
                ],
                else_body: vec![
                    IrStmt::StoreI64 { ptr: get(frame), offset: 0, value: c(-1) },
                    IrStmt::Return(Some(c(1))), // Ready on 2nd poll
                ],
            },
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_yield_now_poll".into(),
            exported: false,
            params: make_params(&["frame"]),
            locals: Vec::new(),
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body,
        });
        self.lowerer.register_fn_table(fid)
    }
}
