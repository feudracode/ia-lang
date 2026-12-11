//! Hash index for `Map<K, V>` with `i64`/`u64`/`bool`/`str` keys.
//!
//! The map keeps its insertion-ordered `keys`/`vals` arrays (header: len @0, cap @8,
//! keys @16, vals @24); this adds an open-addressing table of `entry_index + 1`
//! (0 = empty) at header @32 (table), @40 (table slots, power of two, 0 = rebuild),
//! @48 (entries already indexed). `map_set` appends entries that are indexed lazily on
//! the next lookup; `map_remove` (swap-with-last) zeroes @40 to force a rebuild.

use crate::stdlib_v4::{HelperBuilder, add, band, c, eq, ge, get, lt, make_params, mul, set};
use crate::{BuiltinOp, FnBuilder, FnId, IrBinOp, IrExpr, IrFunction, IrStmt, IrType, LocalId};

/// Maps smaller than this are scanned linearly by the caller, as before.
const MIN_INDEXED: i64 = 8;

fn load(ptr: IrExpr, off: i32) -> IrExpr {
    IrExpr::Builtin { op: BuiltinOp::LoadI64(off), args: vec![ptr] }
}

fn store(ptr: IrExpr, off: i32, value: IrExpr) -> IrStmt {
    IrStmt::StoreI64 { ptr, offset: off, value }
}

fn slot(tab: LocalId, i: IrExpr) -> IrExpr {
    add(get(tab), mul(i, c(8)))
}

fn bin(op: IrBinOp, a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op, lhs: Box::new(a), rhs: Box::new(b) }
}

/// `h = hash(key)` for an i64-slot key, or FNV-1a over a `str` key's bytes.
fn emit_hash(b: &mut HelperBuilder, key: IrExpr, is_str: bool, h: LocalId, out: &mut Vec<IrStmt>) {
    if !is_str {
        // Fibonacci hashing: the high bits are well mixed.
        out.push(set(h, bin(IrBinOp::ShrU, mul(key, c(0x9E37_79B9_7F4A_7C15_u64 as i64)), c(29))));
        return;
    }
    let s = b.loc("hs");
    let n = b.loc("hn");
    let i = b.loc("hi");
    out.push(set(s, key));
    out.push(set(n, load(get(s), 0)));
    out.push(set(h, c(0xcbf2_9ce4_8422_2325_u64 as i64)));
    out.push(set(i, c(0)));
    out.push(IrStmt::Loop(vec![
        IrStmt::If { cond: ge(get(i), get(n)), then_body: vec![IrStmt::Break], else_body: vec![] },
        set(
            h,
            mul(
                bin(
                    IrBinOp::BitXor,
                    get(h),
                    IrExpr::Builtin { op: BuiltinOp::LoadU8, args: vec![add(add(get(s), c(8)), get(i))] },
                ),
                c(0x0100_0000_01b3),
            ),
        ),
        set(i, add(get(i), c(1))),
    ]));
    out.push(set(h, bin(IrBinOp::ShrU, mul(get(h), c(0x9E37_79B9_7F4A_7C15_u64 as i64)), c(29))));
}

fn keys_equal(a: IrExpr, b: IrExpr, is_str: bool) -> IrExpr {
    if is_str { IrExpr::Builtin { op: BuiltinOp::StrEq, args: vec![a, b] } } else { eq(a, b) }
}

impl<'a, 'b> FnBuilder<'a, 'b> {
    /// `__ia_map_find_{i64,str}(m, k) -> i64`: index of `k` in the entry arrays, `len` when
    /// absent, or 0 for small maps (the caller's linear scan then starts at the beginning).
    pub(crate) fn get_or_build_map_find(&mut self, is_str: bool) -> FnId {
        let name = if is_str { "__ia_map_find_str" } else { "__ia_map_find_i64" };
        if let Some(&fid) = self.lowerer.stdlib_helpers.get(name) {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert(name.into(), fid);

        let mut b = HelperBuilder::new(2);
        let (m, k) = (LocalId(0), LocalId(1));
        let len = b.loc("len");
        let kp = b.loc("kp");
        let tab = b.loc("tab");
        let cap = b.loc("cap");
        let done = b.loc("done");
        let mask = b.loc("mask");
        let j = b.loc("j");
        let h = b.loc("h");
        let e = b.loc("e");

        let mut body = vec![
            set(len, load(get(m), 0)),
            IrStmt::If {
                cond: lt(get(len), c(MIN_INDEXED)),
                then_body: vec![IrStmt::Return(Some(c(0)))],
                else_body: vec![],
            },
            set(kp, load(get(m), 16)),
            set(tab, load(get(m), 32)),
            set(cap, load(get(m), 40)),
            set(done, load(get(m), 48)),
        ];

        // Rebuild when missing, invalidated (cap 0) or above load factor 1/2.
        let mut rebuild = vec![
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(tab)] }),
            set(cap, c(16)),
        ];
        rebuild.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(cap), mul(get(len), c(4))), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(cap, mul(get(cap), c(2))),
        ]));
        rebuild.push(set(tab, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(cap), c(8))] }));
        // The WASM free list hands back dirty blocks: clear explicitly.
        rebuild.push(set(j, c(0)));
        rebuild.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(j), get(cap)), then_body: vec![IrStmt::Break], else_body: vec![] },
            IrStmt::StoreI64 { ptr: slot(tab, get(j)), offset: 0, value: c(0) },
            set(j, add(get(j), c(1))),
        ]));
        rebuild.push(store(get(m), 32, get(tab)));
        rebuild.push(store(get(m), 40, get(cap)));
        rebuild.push(set(done, c(0)));
        body.push(IrStmt::If {
            cond: lt(get(cap), mul(get(len), c(2))),
            then_body: rebuild,
            else_body: vec![],
        });
        body.push(set(mask, IrExpr::BinOp {
            op: IrBinOp::I64Sub,
            lhs: Box::new(get(cap)),
            rhs: Box::new(c(1)),
        }));

        // Index entries appended since the last lookup.
        let mut probe_ins = Vec::new();
        emit_hash(&mut b, load(add(get(kp), mul(get(done), c(8))), 0), is_str, h, &mut probe_ins);
        probe_ins.push(set(h, band(get(h), get(mask))));
        probe_ins.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: eq(load(slot(tab, get(h)), 0), c(0)),
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            set(h, band(add(get(h), c(1)), get(mask))),
        ]));
        probe_ins.push(IrStmt::StoreI64 { ptr: slot(tab, get(h)), offset: 0, value: add(get(done), c(1)) });
        probe_ins.push(set(done, add(get(done), c(1))));
        let mut ins_loop = vec![IrStmt::If {
            cond: ge(get(done), get(len)),
            then_body: vec![IrStmt::Break],
            else_body: vec![],
        }];
        ins_loop.extend(probe_ins);
        body.push(IrStmt::Loop(ins_loop));
        body.push(store(get(m), 48, get(len)));

        // Lookup.
        emit_hash(&mut b, get(k), is_str, h, &mut body);
        body.push(set(h, band(get(h), get(mask))));
        body.push(IrStmt::Loop(vec![
            set(e, load(slot(tab, get(h)), 0)),
            IrStmt::If { cond: eq(get(e), c(0)), then_body: vec![IrStmt::Return(Some(get(len)))], else_body: vec![] },
            set(j, IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(get(e)), rhs: Box::new(c(1)) }),
            IrStmt::If {
                cond: keys_equal(load(add(get(kp), mul(get(j), c(8))), 0), get(k), is_str),
                then_body: vec![IrStmt::Return(Some(get(j)))],
                else_body: vec![],
            },
            set(h, band(add(get(h), c(1)), get(mask))),
        ]));
        body.push(IrStmt::Return(Some(get(len))));

        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: name.into(),
            exported: false,
            params: make_params(&["m", "k"]),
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

    /// Start index for the linear key scan of `map_set`/`map_get`/`map_has`/`map_remove`.
    pub(crate) fn map_scan_start(&mut self, kt: &ia_typeck::Ty, m: LocalId, k: LocalId) -> IrExpr {
        use ia_typeck::Ty;
        let is_str = match kt {
            Ty::Str => true,
            Ty::I64 | Ty::U64 | Ty::Bool => false,
            _ => return c(0),
        };
        let fid = self.get_or_build_map_find(is_str);
        IrExpr::Call { fn_id: fid, args: vec![get(m), get(k)], ret_ty: IrType::I64 }
    }
}

