//! Pure-IR v0.5 Standard Library Generators & Lowers:
//! - f-string format specifiers (`:.Nf`, `:x`, `:X`, `:b`, `:d`, `:0N`, `:<N`, `:>N`, `:^N`)
//! - RFC 4648 Base64 & lowercase Hex encode/decode
//! - `Set<T>` collection (insert, remove, contains, len, to_list, union, intersect, equality)
//! - Functional `List<T>` operations (deterministic stable merge sort, `sort_by`, `dedup`,
//!   `take`, `skip`, `zip`, `enumerate`, `sum`, `join`)
//!
//! Zero host imports -> guaranteed 100% parity across WASM, Cranelift JIT,
//! Cranelift AOT native binaries, and the zero-backend Browser Playground.

use crate::{
    BuiltinOp, FnBuilder, FnId, IrBinOp, IrExpr, IrFunction, IrLocal, IrStmt, IrType, LocalId,
};
use ia_typeck::Ty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortKind {
    I64,
    U64,
    F64,
    Str,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ParsedFmtSpec {
    pub fill: u8,
    pub align: i64, // 0=left, 1=right, 2=center, 3=zero-pad, -1=none
    pub width: i64,
    pub prec: Option<i64>,
    pub kind: Option<char>,
}

pub(crate) fn parse_fmt_spec(spec: &str) -> ParsedFmtSpec {
    let chars: Vec<char> = spec.chars().collect();
    let mut i = 0;
    let mut fill: u8 = b' ';
    let mut align: i64 = -1;
    if i + 1 < chars.len() && matches!(chars[i + 1], '<' | '>' | '^') {
        fill = if chars[i].is_ascii() { chars[i] as u8 } else { b' ' };
        align = match chars[i + 1] {
            '<' => 0,
            '>' => 1,
            _ => 2,
        };
        i += 2;
    } else if i < chars.len() && matches!(chars[i], '<' | '>' | '^') {
        align = match chars[i] {
            '<' => 0,
            '>' => 1,
            _ => 2,
        };
        i += 1;
    }
    if i < chars.len() && chars[i] == '0' && align == -1 {
        fill = b'0';
        align = 3;
        i += 1;
    }
    let mut width: i64 = 0;
    while i < chars.len() && chars[i].is_ascii_digit() {
        width = width.saturating_mul(10).saturating_add(i64::from((chars[i] as u8) - b'0'));
        i += 1;
    }
    let mut prec: Option<i64> = None;
    if i < chars.len() && chars[i] == '.' {
        i += 1;
        let mut p: i64 = 0;
        while i < chars.len() && chars[i].is_ascii_digit() {
            p = p.saturating_mul(10).saturating_add(i64::from((chars[i] as u8) - b'0'));
            i += 1;
        }
        prec = Some(p);
    }
    let kind = if i < chars.len() { Some(chars[i]) } else { None };
    ParsedFmtSpec {
        fill,
        align,
        width,
        prec,
        kind,
    }
}

fn c(v: i64) -> IrExpr {
    IrExpr::ConstI64(v)
}
fn cf(v: f64) -> IrExpr {
    IrExpr::ConstF64(v)
}
fn get(id: LocalId) -> IrExpr {
    IrExpr::LocalGet(id)
}
fn set(id: LocalId, value: IrExpr) -> IrStmt {
    IrStmt::SetLocal { local: id, value }
}
fn add(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Add, lhs: Box::new(a), rhs: Box::new(b) }
}
fn sub(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Sub, lhs: Box::new(a), rhs: Box::new(b) }
}
fn mul(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Mul, lhs: Box::new(a), rhs: Box::new(b) }
}
fn sdiv(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SDiv, lhs: Box::new(a), rhs: Box::new(b) }
}
fn srem(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SRem, lhs: Box::new(a), rhs: Box::new(b) }
}
fn eq(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Eq, lhs: Box::new(a), rhs: Box::new(b) }
}
fn ne(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64Ne, lhs: Box::new(a), rhs: Box::new(b) }
}
fn lt(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SLt, lhs: Box::new(a), rhs: Box::new(b) }
}
fn le(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SLe, lhs: Box::new(a), rhs: Box::new(b) }
}
fn gt(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SGt, lhs: Box::new(a), rhs: Box::new(b) }
}
fn ge(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::I64SGe, lhs: Box::new(a), rhs: Box::new(b) }
}
fn band(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::BitAnd, lhs: Box::new(a), rhs: Box::new(b) }
}
fn shl(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::Shl, lhs: Box::new(a), rhs: Box::new(b) }
}
fn shr_u(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::ShrU, lhs: Box::new(a), rhs: Box::new(b) }
}
fn bit_or(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::BitOr, lhs: Box::new(a), rhs: Box::new(b) }
}
fn bit_and(a: IrExpr, b: IrExpr) -> IrExpr {
    IrExpr::BinOp { op: IrBinOp::BitAnd, lhs: Box::new(a), rhs: Box::new(b) }
}
fn load_str_len(s: LocalId) -> IrExpr {
    IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(s)] }
}
fn load_str_byte(s: LocalId, idx: IrExpr) -> IrExpr {
    IrExpr::Builtin { op: BuiltinOp::LoadU8, args: vec![add(add(get(s), c(8)), idx)] }
}
fn store_str_byte(s: LocalId, idx: IrExpr, val: IrExpr) -> IrStmt {
    IrStmt::StoreU8 { ptr: add(add(get(s), c(8)), idx), value: val }
}
fn alloc_str(len: IrExpr) -> IrExpr {
    IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![add(c(8), len)] }
}
fn alloc_result(tag: i64, payload: IrExpr, dst: LocalId, out: &mut Vec<IrStmt>) {
    out.push(set(dst, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }));
    out.push(IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: c(tag) });
    out.push(IrStmt::StoreI64 { ptr: get(dst), offset: 8, value: payload });
}

struct HelperBuilder {
    locals: Vec<IrLocal>,
    next_id: u32,
}

impl HelperBuilder {
    fn new(num_params: u32) -> Self {
        Self { locals: Vec::new(), next_id: num_params }
    }
    fn loc(&mut self, name: &str) -> LocalId {
        let id = LocalId(self.next_id);
        self.next_id += 1;
        self.locals.push(IrLocal { id, name: name.into(), ty: IrType::I64 });
        id
    }
    fn loc_f64(&mut self, name: &str) -> LocalId {
        let id = LocalId(self.next_id);
        self.next_id += 1;
        self.locals.push(IrLocal { id, name: name.into(), ty: IrType::F64 });
        id
    }
}

fn make_params(types: &[(&str, IrType)]) -> Vec<IrLocal> {
    types
        .iter()
        .enumerate()
        .map(|(i, (n, ty))| IrLocal { id: LocalId(i as u32), name: (*n).into(), ty: *ty })
        .collect()
}

fn slot_load(op_ty: IrType, addr: IrExpr) -> IrExpr {
    IrExpr::Builtin {
        op: if op_ty == IrType::F64 { BuiltinOp::LoadF64(0) } else { BuiltinOp::LoadI64(0) },
        args: vec![addr],
    }
}

fn slot_store(op_ty: IrType, addr: IrExpr, value: IrExpr) -> IrStmt {
    if op_ty == IrType::F64 {
        IrStmt::StoreF64 { ptr: addr, offset: 0, value }
    } else {
        IrStmt::StoreI64 { ptr: addr, offset: 0, value }
    }
}

fn list_elem_addr(data_ptr: LocalId, idx: IrExpr) -> IrExpr {
    add(get(data_ptr), mul(idx, c(8)))
}

fn emit_alloc_list_from_len(
    b: &mut HelperBuilder,
    len: LocalId,
    out: &mut Vec<IrStmt>,
) -> (LocalId, LocalId, LocalId) {
    let cap = b.loc("cap");
    let ndata = b.loc("ndata");
    let nhdr = b.loc("nhdr");
    out.push(IrStmt::If {
        cond: lt(get(len), c(4)),
        then_body: vec![set(cap, c(4))],
        else_body: vec![set(cap, get(len))],
    });
    out.push(set(ndata, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(cap), c(8))] }));
    out.push(set(nhdr, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(24)] }));
    out.push(IrStmt::StoreI64 { ptr: get(nhdr), offset: 0, value: get(len) });
    out.push(IrStmt::StoreI64 { ptr: get(nhdr), offset: 8, value: get(cap) });
    out.push(IrStmt::StoreI64 { ptr: get(nhdr), offset: 16, value: get(ndata) });
    (nhdr, ndata, cap)
}

impl FnBuilder<'_, '_> {
    pub(crate) fn is_v5_builtin(&self, name: &str) -> bool {
        matches!(
            name,
            "base64_encode"
                | "base64_decode"
                | "hex_encode"
                | "hex_decode"
                | "math_abs"
                | "math_sqrt"
                | "math_floor"
                | "math_ceil"
                | "math_round"
                | "math_sin"
                | "math_cos"
                | "math_tan"
                | "math_pow"
                | "math_log"
                | "math_exp"
                | "math_min"
                | "math_max"
                | "math_clamp"
                | "math_pi"
                | "math_e"
                | "gzip_compress"
                | "gzip_decompress"
                | "stdin_read_line"
                | "cmd_run"
                | "fs_mkdir"
                | "fs_walk_dir"
                | "fs_is_dir"
                | "http_try_accept"
                | "list_sort"
                | "list_sort_by"
                | "list_reverse"
                | "list_dedup"
                | "list_take"
                | "list_skip"
                | "list_zip"
                | "list_enumerate"
                | "list_sum"
                | "list_join"
                | "set_new"
                | "set_insert"
                | "set_remove"
                | "set_contains"
                | "set_len"
                | "set_to_list"
                | "set_union"
                | "set_intersect"
        )
    }

    pub(crate) fn lower_v5_builtin(
        &mut self,
        name: &str,
        args: &[ia_ast::Expr],
        ret_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match name {
            "base64_encode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_base64_encode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "base64_decode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_base64_decode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "hex_encode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_hex_encode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "hex_decode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_hex_decode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "math_pi" => IrExpr::ConstF64(std::f64::consts::PI),
            "math_e" => IrExpr::ConstF64(std::f64::consts::E),
            "math_abs" => IrExpr::Builtin {
                op: BuiltinOp::MathAbs,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "math_sqrt" => IrExpr::Builtin {
                op: BuiltinOp::MathSqrt,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "math_floor" => IrExpr::Builtin {
                op: BuiltinOp::MathFloor,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "math_ceil" => IrExpr::Builtin {
                op: BuiltinOp::MathCeil,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "math_round" => {
                let v = self.lower_expr(&args[0], out);
                let x = self.alloc_local("__mround", IrType::F64);
                let res = self.alloc_local("__mround_r", IrType::F64);
                out.push(set(x, v));
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::F64Ge,
                        lhs: Box::new(get(x)),
                        rhs: Box::new(cf(0.0)),
                    },
                    then_body: vec![set(
                        res,
                        IrExpr::Builtin {
                            op: BuiltinOp::MathFloor,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::F64Add,
                                lhs: Box::new(get(x)),
                                rhs: Box::new(cf(0.5)),
                            }],
                        },
                    )],
                    else_body: vec![set(
                        res,
                        IrExpr::Builtin {
                            op: BuiltinOp::MathCeil,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::F64Sub,
                                lhs: Box::new(get(x)),
                                rhs: Box::new(cf(0.5)),
                            }],
                        },
                    )],
                });
                get(res)
            }
            "math_min" | "math_max" => {
                let av = self.lower_expr(&args[0], out);
                let bv = self.lower_expr(&args[1], out);
                let a = self.alloc_local("__mf_a", IrType::F64);
                let b = self.alloc_local("__mf_b", IrType::F64);
                let r = self.alloc_local("__mf_r", IrType::F64);
                out.push(set(a, av));
                out.push(set(b, bv));
                let op = if name == "math_min" { IrBinOp::F64Lt } else { IrBinOp::F64Gt };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp { op, lhs: Box::new(get(a)), rhs: Box::new(get(b)) },
                    then_body: vec![set(r, get(a))],
                    else_body: vec![set(r, get(b))],
                });
                get(r)
            }
            "math_clamp" => {
                let xv = self.lower_expr(&args[0], out);
                let lov = self.lower_expr(&args[1], out);
                let hiv = self.lower_expr(&args[2], out);
                let x = self.alloc_local("__mcl_x", IrType::F64);
                let lo = self.alloc_local("__mcl_lo", IrType::F64);
                let hi = self.alloc_local("__mcl_hi", IrType::F64);
                out.push(set(x, xv));
                out.push(set(lo, lov));
                out.push(set(hi, hiv));
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::F64Lt,
                        lhs: Box::new(get(x)),
                        rhs: Box::new(get(lo)),
                    },
                    then_body: vec![set(x, get(lo))],
                    else_body: vec![],
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::F64Gt,
                        lhs: Box::new(get(x)),
                        rhs: Box::new(get(hi)),
                    },
                    then_body: vec![set(x, get(hi))],
                    else_body: vec![],
                });
                get(x)
            }
            "math_sin" | "math_cos" | "math_tan" | "math_pow" | "math_log" | "math_exp"
            | "gzip_compress" | "gzip_decompress" | "stdin_read_line" | "cmd_run"
            | "fs_mkdir" | "fs_walk_dir" | "fs_is_dir" | "http_try_accept" => {
                let op = match name {
                    "math_sin" => BuiltinOp::MathSin,
                    "math_cos" => BuiltinOp::MathCos,
                    "math_tan" => BuiltinOp::MathTan,
                    "math_pow" => BuiltinOp::MathPow,
                    "math_log" => BuiltinOp::MathLog,
                    "math_exp" => BuiltinOp::MathExp,
                    "gzip_compress" => BuiltinOp::GzipCompress,
                    "gzip_decompress" => BuiltinOp::GzipDecompress,
                    "stdin_read_line" => BuiltinOp::StdinReadLine,
                    "cmd_run" => BuiltinOp::CmdRun,
                    "fs_mkdir" => BuiltinOp::FsMkdir,
                    "fs_walk_dir" => BuiltinOp::FsWalkDir,
                    "fs_is_dir" => BuiltinOp::FsIsDir,
                    _ => BuiltinOp::HttpTryAccept,
                };
                let lowered: Vec<IrExpr> = args.iter().map(|a| self.lower_expr(a, out)).collect();
                IrExpr::Builtin { op, args: lowered }
            }
            "list_sort" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let kind = match elem_ty {
                    Ty::U64 => SortKind::U64,
                    Ty::F64 => SortKind::F64,
                    Ty::Str => SortKind::Str,
                    _ => SortKind::I64,
                };
                let fid = self.get_or_build_list_sort(kind);
                IrExpr::Call { fn_id: fid, args: vec![lv], ret_ty: IrType::I64 }
            }
            "list_sort_by" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let slot_ty = IrType::slot_type(&elem_ty);
                let fid = self.get_or_build_list_sort_by(slot_ty);
                IrExpr::Call { fn_id: fid, args: vec![lv, fv], ret_ty: IrType::I64 }
            }
            "list_reverse" => {
                let lv = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_list_reverse();
                IrExpr::Call { fn_id: fid, args: vec![lv], ret_ty: IrType::I64 }
            }
            "list_dedup" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                self.emit_list_dedup(lv, &elem_ty, out)
            }
            "list_take" => {
                let lv = self.lower_expr(&args[0], out);
                let nv = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_list_take();
                IrExpr::Call { fn_id: fid, args: vec![lv, nv], ret_ty: IrType::I64 }
            }
            "list_skip" => {
                let lv = self.lower_expr(&args[0], out);
                let nv = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_list_skip();
                IrExpr::Call { fn_id: fid, args: vec![lv, nv], ret_ty: IrType::I64 }
            }
            "list_zip" => {
                let av = self.lower_expr(&args[0], out);
                let bv = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_list_zip();
                IrExpr::Call { fn_id: fid, args: vec![av, bv], ret_ty: IrType::I64 }
            }
            "list_enumerate" => {
                let lv = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_list_enumerate();
                IrExpr::Call { fn_id: fid, args: vec![lv], ret_ty: IrType::I64 }
            }
            "list_sum" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => ret_ty.clone(),
                };
                let lv = self.lower_expr(&args[0], out);
                if elem_ty == Ty::F64 {
                    let fid = self.get_or_build_list_sum_f64();
                    IrExpr::Call { fn_id: fid, args: vec![lv], ret_ty: IrType::F64 }
                } else {
                    let fid = self.get_or_build_list_sum_i64();
                    IrExpr::Call { fn_id: fid, args: vec![lv], ret_ty: IrType::I64 }
                }
            }
            "list_join" => {
                let lv = self.lower_expr(&args[0], out);
                let sep = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_list_join();
                IrExpr::Call { fn_id: fid, args: vec![lv, sep], ret_ty: IrType::I64 }
            }
            "set_new" => self.emit_set_new(out),
            "set_insert" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Set(e) => *e,
                    _ => Ty::I64,
                };
                let sv = self.lower_expr(&args[0], out);
                let kv = self.lower_expr(&args[1], out);
                self.emit_set_insert(sv, kv, &elem_ty, out)
            }
            "set_remove" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Set(e) => *e,
                    _ => Ty::I64,
                };
                let sv = self.lower_expr(&args[0], out);
                let kv = self.lower_expr(&args[1], out);
                self.emit_set_remove(sv, kv, &elem_ty, out)
            }
            "set_contains" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Set(e) => *e,
                    _ => Ty::I64,
                };
                let sv = self.lower_expr(&args[0], out);
                let kv = self.lower_expr(&args[1], out);
                self.emit_set_contains(sv, kv, &elem_ty, out)
            }
            "set_len" => {
                let sv = self.lower_expr(&args[0], out);
                IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![sv] }
            }
            "set_to_list" => {
                let sv = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_set_to_list();
                IrExpr::Call { fn_id: fid, args: vec![sv], ret_ty: IrType::I64 }
            }
            "set_union" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Set(e) => *e,
                    _ => Ty::I64,
                };
                let av = self.lower_expr(&args[0], out);
                let bv = self.lower_expr(&args[1], out);
                self.emit_set_union(av, bv, &elem_ty, out)
            }
            "set_intersect" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Set(e) => *e,
                    _ => Ty::I64,
                };
                let av = self.lower_expr(&args[0], out);
                let bv = self.lower_expr(&args[1], out);
                self.emit_set_intersect(av, bv, &elem_ty, out)
            }
            _ => IrExpr::ConstI64(0),
        }
    }

    pub(crate) fn emit_formatted_value(
        &mut self,
        val: IrExpr,
        ty: &Ty,
        spec: &str,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let p = parse_fmt_spec(spec);
        let raw_str = match (p.kind, p.prec, ty) {
            (Some('f'), _, _) | (None, Some(_), _) => {
                let prec = p.prec.unwrap_or(6).clamp(0, 9);
                let fid = self.get_or_build_fmt_f64_fixed();
                IrExpr::Call { fn_id: fid, args: vec![val, c(prec)], ret_ty: IrType::I64 }
            }
            (Some('x'), _, _) => {
                let fid = self.get_or_build_fmt_i64_base();
                IrExpr::Call { fn_id: fid, args: vec![val, c(16), c(0)], ret_ty: IrType::I64 }
            }
            (Some('X'), _, _) => {
                let fid = self.get_or_build_fmt_i64_base();
                IrExpr::Call { fn_id: fid, args: vec![val, c(16), c(1)], ret_ty: IrType::I64 }
            }
            (Some('b'), _, _) => {
                let fid = self.get_or_build_fmt_i64_base();
                IrExpr::Call { fn_id: fid, args: vec![val, c(2), c(0)], ret_ty: IrType::I64 }
            }
            (Some('d'), _, Ty::U64) => self.emit_int_to_str(val, false, out),
            (Some('d'), _, _) => self.emit_int_to_str(val, true, out),
            _ => self.emit_value_to_str(val, ty, out),
        };
        if p.width > 0 {
            let align = if p.align >= 0 { p.align } else { 1 };
            let fid = self.get_or_build_fmt_pad();
            let padded = IrExpr::Call {
                fn_id: fid,
                args: vec![raw_str, c(p.width), c(i64::from(p.fill)), c(align)],
                ret_ty: IrType::I64,
            };
            let pl = self.alloc_local("__fmt_p", IrType::I64);
            out.push(set(pl, padded));
            IrExpr::LocalGet(pl)
        } else if matches!(ty, Ty::Str | Ty::Html) {
            raw_str
        } else {
            let pl = self.alloc_local("__fmt_s", IrType::I64);
            out.push(set(pl, raw_str));
            IrExpr::LocalGet(pl)
        }
    }

    pub(crate) fn get_or_build_fmt_i64_base(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_fmt_i64_base") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_fmt_i64_base".into(), fid);
        let lower_hex = self.lowerer.intern_str("0123456789abcdef");
        let upper_hex = self.lowerer.intern_str("0123456789ABCDEF");
        let zero_str = self.lowerer.intern_str("0");
        let mut b = HelperBuilder::new(3);
        let val = LocalId(0);
        let base = LocalId(1);
        let upper = LocalId(2);
        let cur = b.loc("cur");
        let neg = b.loc("neg");
        let n = b.loc("n");
        let rem = b.loc("rem");
        let tbl = b.loc("tbl");
        let buf = b.loc("buf");
        let dst = b.loc("dst");
        let i = b.loc("i");

        let mut body = vec![
            IrStmt::If {
                cond: eq(get(val), c(0)),
                then_body: vec![IrStmt::Return(Some(IrExpr::StrConst(zero_str)))],
                else_body: vec![],
            },
            set(tbl, IrExpr::StrConst(lower_hex)),
            IrStmt::If {
                cond: ne(get(upper), c(0)),
                then_body: vec![set(tbl, IrExpr::StrConst(upper_hex))],
                else_body: vec![],
            },
            set(neg, lt(get(val), c(0))),
            set(cur, get(val)),
            set(n, c(0)),
            set(buf, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(72)] }),
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: eq(get(cur), c(0)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                set(rem, srem(get(cur), get(base))),
                IrStmt::If {
                    cond: lt(get(rem), c(0)),
                    then_body: vec![set(rem, sub(c(0), get(rem)))],
                    else_body: vec![],
                },
                IrStmt::StoreU8 {
                    ptr: add(get(buf), get(n)),
                    value: load_str_byte(tbl, get(rem)),
                },
                set(n, add(get(n), c(1))),
                set(cur, sdiv(get(cur), get(base))),
            ]),
        ];
        let total = b.loc("total");
        let out_i = b.loc("out_i");
        body.push(set(total, add(get(n), get(neg))));
        body.push(set(dst, alloc_str(get(total))));
        body.push(IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(total) });
        body.push(set(out_i, c(0)));
        body.push(IrStmt::If {
            cond: ne(get(neg), c(0)),
            then_body: vec![
                store_str_byte(dst, c(0), c(b'-' as i64)),
                set(out_i, c(1)),
            ],
            else_body: vec![],
        });
        body.push(set(i, sub(get(n), c(1))));
        body.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: lt(get(i), c(0)),
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            store_str_byte(
                dst,
                get(out_i),
                IrExpr::Builtin { op: BuiltinOp::LoadU8, args: vec![add(get(buf), get(i))] },
            ),
            set(out_i, add(get(out_i), c(1))),
            set(i, sub(get(i), c(1))),
        ]));
        body.push(IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(buf)] }));
        body.push(IrStmt::Return(Some(get(dst))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_fmt_i64_base".into(),
            exported: false,
            params: make_params(&[("val", IrType::I64), ("base", IrType::I64), ("upper", IrType::I64)]),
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

    pub(crate) fn get_or_build_fmt_f64_fixed(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_fmt_f64_fixed") {
            return fid;
        }
        let base_fn = self.get_or_build_fmt_i64_base();
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_fmt_f64_fixed".into(), fid);
        let nan_str = self.lowerer.intern_str("NaN");
        let mut b = HelperBuilder::new(2);
        let val = LocalId(0);
        let prec = LocalId(1);
        let ax = b.loc_f64("ax");
        let fscale = b.loc_f64("fscale");
        let iscale = b.loc("iscale");
        let neg = b.loc("neg");
        let p = b.loc("p");
        let i = b.loc("i");
        let rounded = b.loc("rounded");
        let ipart = b.loc("ipart");
        let fpart = b.loc("fpart");
        let istr = b.loc("istr");
        let ilen = b.loc("ilen");
        let need_dot = b.loc("need_dot");
        let total = b.loc("total");
        let dst = b.loc("dst");
        let pos = b.loc("pos");

        let body = vec![
            IrStmt::If {
                cond: IrExpr::BinOp { op: IrBinOp::F64Ne, lhs: Box::new(get(val)), rhs: Box::new(get(val)) },
                then_body: vec![IrStmt::Return(Some(IrExpr::StrConst(nan_str)))],
                else_body: vec![],
            },
            set(neg, IrExpr::BinOp { op: IrBinOp::F64Lt, lhs: Box::new(get(val)), rhs: Box::new(cf(0.0)) }),
            IrStmt::If {
                cond: ne(get(neg), c(0)),
                then_body: vec![set(ax, IrExpr::NegF64(Box::new(get(val))))],
                else_body: vec![set(ax, get(val))],
            },
            // Fallback for huge / inf values where i64 scaling would saturate
            IrStmt::If {
                cond: IrExpr::BinOp { op: IrBinOp::F64Gt, lhs: Box::new(get(ax)), rhs: Box::new(cf(1.0e14)) },
                then_body: vec![IrStmt::Return(Some(IrExpr::Builtin {
                    op: BuiltinOp::F64ToStr,
                    args: vec![get(val)],
                }))],
                else_body: vec![],
            },
            set(p, get(prec)),
            IrStmt::If {
                cond: lt(get(p), c(0)),
                then_body: vec![set(p, c(0))],
                else_body: vec![],
            },
            IrStmt::If {
                cond: gt(get(p), c(9)),
                then_body: vec![set(p, c(9))],
                else_body: vec![],
            },
            set(fscale, cf(1.0)),
            set(iscale, c(1)),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: ge(get(i), get(p)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                set(fscale, IrExpr::BinOp { op: IrBinOp::F64Mul, lhs: Box::new(get(fscale)), rhs: Box::new(cf(10.0)) }),
                set(iscale, mul(get(iscale), c(10))),
                set(i, add(get(i), c(1))),
            ]),
            set(
                rounded,
                IrExpr::Builtin {
                    op: BuiltinOp::F64ToI64,
                    args: vec![IrExpr::Builtin {
                        op: BuiltinOp::MathFloor,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::F64Add,
                            lhs: Box::new(IrExpr::BinOp { op: IrBinOp::F64Mul, lhs: Box::new(get(ax)), rhs: Box::new(get(fscale)) }),
                            rhs: Box::new(cf(0.5)),
                        }],
                    }],
                },
            ),
            set(ipart, sdiv(get(rounded), get(iscale))),
            set(fpart, srem(get(rounded), get(iscale))),
            set(istr, IrExpr::Call { fn_id: base_fn, args: vec![get(ipart), c(10), c(0)], ret_ty: IrType::I64 }),
            set(ilen, load_str_len(istr)),
            set(need_dot, gt(get(p), c(0))),
            IrStmt::If {
                cond: eq(get(rounded), c(0)),
                then_body: vec![set(neg, c(0))],
                else_body: vec![],
            },
            set(total, add(add(get(neg), get(ilen)), add(get(need_dot), get(p)))),
            set(dst, alloc_str(get(total))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(total) },
            set(pos, c(0)),
            IrStmt::If {
                cond: ne(get(neg), c(0)),
                then_body: vec![store_str_byte(dst, c(0), c(b'-' as i64)), set(pos, c(1))],
                else_body: vec![],
            },
            IrStmt::MemCopy {
                dst: add(add(get(dst), c(8)), get(pos)),
                src: add(get(istr), c(8)),
                len: get(ilen),
            },
            set(pos, add(get(pos), get(ilen))),
            IrStmt::If {
                cond: ne(get(need_dot), c(0)),
                then_body: vec![
                    store_str_byte(dst, get(pos), c(b'.' as i64)),
                    set(i, sub(get(p), c(1))),
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: lt(get(i), c(0)),
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        store_str_byte(
                            dst,
                            add(add(get(pos), c(1)), get(i)),
                            add(c(b'0' as i64), srem(get(fpart), c(10))),
                        ),
                        set(fpart, sdiv(get(fpart), c(10))),
                        set(i, sub(get(i), c(1))),
                    ]),
                ],
                else_body: vec![],
            },
            IrStmt::Return(Some(get(dst))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_fmt_f64_fixed".into(),
            exported: false,
            params: make_params(&[("val", IrType::F64), ("prec", IrType::I64)]),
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

    pub(crate) fn get_or_build_fmt_pad(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_fmt_pad") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_fmt_pad".into(), fid);
        let mut b = HelperBuilder::new(4);
        let s = LocalId(0);
        let width = LocalId(1);
        let fill = LocalId(2);
        let align = LocalId(3);
        let len = b.loc("len");
        let pad = b.loc("pad");
        let lpad = b.loc("lpad");
        let dst = b.loc("dst");
        let i = b.loc("i");

        let body = vec![
            set(len, load_str_len(s)),
            IrStmt::If {
                cond: le(get(width), get(len)),
                then_body: vec![
                    set(dst, alloc_str(get(len))),
                    IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(len) },
                    IrStmt::MemCopy { dst: add(get(dst), c(8)), src: add(get(s), c(8)), len: get(len) },
                    IrStmt::Return(Some(get(dst))),
                ],
                else_body: vec![],
            },
            set(pad, sub(get(width), get(len))),
            set(dst, alloc_str(get(width))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(width) },
            // Fill entire target with fill byte first, then MemCopy s into right slice
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: ge(get(i), get(width)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                store_str_byte(dst, get(i), get(fill)),
                set(i, add(get(i), c(1))),
            ]),
            set(lpad, c(0)),
            IrStmt::If {
                cond: eq(get(align), c(1)),
                then_body: vec![set(lpad, get(pad))],
                else_body: vec![],
            },
            IrStmt::If {
                cond: eq(get(align), c(2)),
                then_body: vec![set(lpad, sdiv(get(pad), c(2)))],
                else_body: vec![],
            },
            IrStmt::If {
                cond: eq(get(align), c(3)),
                then_body: vec![
                    IrStmt::If {
                        cond: band(gt(get(len), c(0)), eq(load_str_byte(s, c(0)), c(b'-' as i64))),
                        then_body: vec![
                            store_str_byte(dst, c(0), c(b'-' as i64)),
                            IrStmt::MemCopy {
                                dst: add(add(get(dst), c(8)), add(get(pad), c(1))),
                                src: add(get(s), c(9)),
                                len: sub(get(len), c(1)),
                            },
                            IrStmt::Return(Some(get(dst))),
                        ],
                        else_body: vec![set(lpad, get(pad))],
                    },
                ],
                else_body: vec![],
            },
            IrStmt::MemCopy {
                dst: add(add(get(dst), c(8)), get(lpad)),
                src: add(get(s), c(8)),
                len: get(len),
            },
            IrStmt::Return(Some(get(dst))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_fmt_pad".into(),
            exported: false,
            params: make_params(&[
                ("s", IrType::I64),
                ("width", IrType::I64),
                ("fill", IrType::I64),
                ("align", IrType::I64),
            ]),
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

    pub(crate) fn get_or_build_base64_encode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_base64_encode") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_base64_encode".into(), fid);
        let alpha_sid = self.lowerer.intern_str("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/");
        let empty_sid = self.lowerer.intern_str("");
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let out_len = b.loc("out_len");
        let dst = b.loc("dst");
        let tbl = b.loc("tbl");
        let i = b.loc("i");
        let j = b.loc("j");
        let b0 = b.loc("b0");
        let b1 = b.loc("b1");
        let b2 = b.loc("b2");
        let n = b.loc("n");

        let body = vec![
            set(len, load_str_len(s)),
            IrStmt::If {
                cond: eq(get(len), c(0)),
                then_body: vec![IrStmt::Return(Some(IrExpr::StrConst(empty_sid)))],
                else_body: vec![],
            },
            set(out_len, mul(sdiv(add(get(len), c(2)), c(3)), c(4))),
            set(dst, alloc_str(get(out_len))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(out_len) },
            set(tbl, IrExpr::StrConst(alpha_sid)),
            set(i, c(0)),
            set(j, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: ge(get(i), get(len)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                set(b0, load_str_byte(s, get(i))),
                set(b1, c(0)),
                set(b2, c(0)),
                IrStmt::If {
                    cond: lt(add(get(i), c(1)), get(len)),
                    then_body: vec![set(b1, load_str_byte(s, add(get(i), c(1))))],
                    else_body: vec![],
                },
                IrStmt::If {
                    cond: lt(add(get(i), c(2)), get(len)),
                    then_body: vec![set(b2, load_str_byte(s, add(get(i), c(2))))],
                    else_body: vec![],
                },
                set(n, bit_or(bit_or(shl(get(b0), c(16)), shl(get(b1), c(8))), get(b2))),
                store_str_byte(dst, get(j), load_str_byte(tbl, bit_and(shr_u(get(n), c(18)), c(63)))),
                store_str_byte(dst, add(get(j), c(1)), load_str_byte(tbl, bit_and(shr_u(get(n), c(12)), c(63)))),
                IrStmt::If {
                    cond: lt(add(get(i), c(1)), get(len)),
                    then_body: vec![store_str_byte(
                        dst,
                        add(get(j), c(2)),
                        load_str_byte(tbl, bit_and(shr_u(get(n), c(6)), c(63))),
                    )],
                    else_body: vec![store_str_byte(dst, add(get(j), c(2)), c(b'=' as i64))],
                },
                IrStmt::If {
                    cond: lt(add(get(i), c(2)), get(len)),
                    then_body: vec![store_str_byte(
                        dst,
                        add(get(j), c(3)),
                        load_str_byte(tbl, bit_and(get(n), c(63))),
                    )],
                    else_body: vec![store_str_byte(dst, add(get(j), c(3)), c(b'=' as i64))],
                },
                set(i, add(get(i), c(3))),
                set(j, add(get(j), c(4))),
            ]),
            IrStmt::Return(Some(get(dst))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_base64_encode".into(),
            exported: false,
            params: make_params(&[("s", IrType::I64)]),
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

    pub(crate) fn get_or_build_base64_decode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_base64_decode") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_base64_decode".into(), fid);
        let err_sid = self.lowerer.intern_str("invalid base64");
        let empty_sid = self.lowerer.intern_str("");
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let pad = b.loc("pad");
        let out_len = b.loc("out_len");
        let dst = b.loc("dst");
        let res = b.loc("res");
        let i = b.loc("i");
        let j = b.loc("j");
        let ch = b.loc("ch");
        let v = b.loc("v");
        let k = b.loc("k");
        let acc = b.loc("acc");
        let bad = b.loc("bad");

        // Decode 1 char `ch` into `v`, sets `bad = 1` on invalid
        let decode_char = |ch: LocalId, v: LocalId, bad: LocalId| -> Vec<IrStmt> {
            vec![
                set(v, c(-1)),
                IrStmt::If {
                    cond: band(ge(get(ch), c(b'A' as i64)), le(get(ch), c(b'Z' as i64))),
                    then_body: vec![set(v, sub(get(ch), c(b'A' as i64)))],
                    else_body: vec![IrStmt::If {
                        cond: band(ge(get(ch), c(b'a' as i64)), le(get(ch), c(b'z' as i64))),
                        then_body: vec![set(v, add(sub(get(ch), c(b'a' as i64)), c(26)))],
                        else_body: vec![IrStmt::If {
                            cond: band(ge(get(ch), c(b'0' as i64)), le(get(ch), c(b'9' as i64))),
                            then_body: vec![set(v, add(sub(get(ch), c(b'0' as i64)), c(52)))],
                            else_body: vec![IrStmt::If {
                                cond: eq(get(ch), c(b'+' as i64)),
                                then_body: vec![set(v, c(62))],
                                else_body: vec![IrStmt::If {
                                    cond: eq(get(ch), c(b'/' as i64)),
                                    then_body: vec![set(v, c(63))],
                                    else_body: vec![set(bad, c(1))],
                                }],
                            }],
                        }],
                    }],
                },
            ]
        };

        let mut err_ret = Vec::new();
        alloc_result(1, IrExpr::StrConst(err_sid), res, &mut err_ret);
        err_ret.push(IrStmt::Return(Some(get(res))));

        let mut ok_empty = Vec::new();
        alloc_result(0, IrExpr::StrConst(empty_sid), res, &mut ok_empty);
        ok_empty.push(IrStmt::Return(Some(get(res))));

        let mut quad_body = vec![
            set(ch, load_str_byte(s, add(get(i), get(k)))),
            IrStmt::If {
                cond: band(eq(get(ch), c(b'=' as i64)), ge(add(get(i), get(k)), sub(get(len), get(pad)))),
                then_body: vec![set(v, c(0))],
                else_body: decode_char(ch, v, bad),
            },
            set(acc, bit_or(shl(get(acc), c(6)), get(v))),
            set(k, add(get(k), c(1))),
        ];
        quad_body.insert(
            0,
            IrStmt::If { cond: ge(get(k), c(4)), then_body: vec![IrStmt::Break], else_body: vec![] },
        );

        let mut body = vec![
            set(len, load_str_len(s)),
            IrStmt::If { cond: eq(get(len), c(0)), then_body: ok_empty, else_body: vec![] },
            IrStmt::If { cond: ne(srem(get(len), c(4)), c(0)), then_body: err_ret.clone(), else_body: vec![] },
            set(pad, c(0)),
            IrStmt::If {
                cond: eq(load_str_byte(s, sub(get(len), c(1))), c(b'=' as i64)),
                then_body: vec![set(pad, c(1))],
                else_body: vec![],
            },
            IrStmt::If {
                cond: band(eq(get(pad), c(1)), eq(load_str_byte(s, sub(get(len), c(2))), c(b'=' as i64))),
                then_body: vec![set(pad, c(2))],
                else_body: vec![],
            },
            set(out_len, sub(mul(sdiv(get(len), c(4)), c(3)), get(pad))),
            set(dst, alloc_str(get(out_len))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(out_len) },
            set(i, c(0)),
            set(j, c(0)),
            set(bad, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(acc, c(0)),
                set(k, c(0)),
                IrStmt::Loop(quad_body),
                IrStmt::If { cond: ne(get(bad), c(0)), then_body: vec![IrStmt::Break], else_body: vec![] },
                IrStmt::If {
                    cond: lt(get(j), get(out_len)),
                    then_body: vec![store_str_byte(dst, get(j), bit_and(shr_u(get(acc), c(16)), c(255)))],
                    else_body: vec![],
                },
                IrStmt::If {
                    cond: lt(add(get(j), c(1)), get(out_len)),
                    then_body: vec![store_str_byte(dst, add(get(j), c(1)), bit_and(shr_u(get(acc), c(8)), c(255)))],
                    else_body: vec![],
                },
                IrStmt::If {
                    cond: lt(add(get(j), c(2)), get(out_len)),
                    then_body: vec![store_str_byte(dst, add(get(j), c(2)), bit_and(get(acc), c(255)))],
                    else_body: vec![],
                },
                set(i, add(get(i), c(4))),
                set(j, add(get(j), c(3))),
            ]),
            IrStmt::If {
                cond: ne(get(bad), c(0)),
                then_body: vec![
                    IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(dst)] }),
                    {
                        let mut r = Vec::new();
                        alloc_result(1, IrExpr::StrConst(err_sid), res, &mut r);
                        IrStmt::If { cond: c(1), then_body: r, else_body: vec![] }
                    },
                    IrStmt::Return(Some(get(res))),
                ],
                else_body: vec![],
            },
        ];
        alloc_result(0, get(dst), res, &mut body);
        body.push(IrStmt::Return(Some(get(res))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_base64_decode".into(),
            exported: false,
            params: make_params(&[("s", IrType::I64)]),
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

    pub(crate) fn get_or_build_hex_encode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_hex_encode") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_hex_encode".into(), fid);
        let hex_sid = self.lowerer.intern_str("0123456789abcdef");
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let dst = b.loc("dst");
        let tbl = b.loc("tbl");
        let i = b.loc("i");
        let byte = b.loc("byte");
        let body = vec![
            set(len, load_str_len(s)),
            set(dst, alloc_str(mul(get(len), c(2)))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: mul(get(len), c(2)) },
            set(tbl, IrExpr::StrConst(hex_sid)),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(byte, load_str_byte(s, get(i))),
                store_str_byte(dst, mul(get(i), c(2)), load_str_byte(tbl, shr_u(get(byte), c(4)))),
                store_str_byte(dst, add(mul(get(i), c(2)), c(1)), load_str_byte(tbl, bit_and(get(byte), c(15)))),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Return(Some(get(dst))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_hex_encode".into(),
            exported: false,
            params: make_params(&[("s", IrType::I64)]),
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

    pub(crate) fn get_or_build_hex_decode(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_hex_decode") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_hex_decode".into(), fid);
        let err_sid = self.lowerer.intern_str("invalid hex");
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let out_len = b.loc("out_len");
        let dst = b.loc("dst");
        let res = b.loc("res");
        let i = b.loc("i");
        let ch = b.loc("ch");
        let nib = b.loc("nib");
        let hi = b.loc("hi");
        let lo = b.loc("lo");
        let bad = b.loc("bad");

        let parse_nib = |ch: LocalId, nib: LocalId, bad: LocalId| -> IrStmt {
            IrStmt::If {
                cond: band(ge(get(ch), c(b'0' as i64)), le(get(ch), c(b'9' as i64))),
                then_body: vec![set(nib, sub(get(ch), c(b'0' as i64)))],
                else_body: vec![IrStmt::If {
                    cond: band(ge(get(ch), c(b'a' as i64)), le(get(ch), c(b'f' as i64))),
                    then_body: vec![set(nib, add(sub(get(ch), c(b'a' as i64)), c(10)))],
                    else_body: vec![IrStmt::If {
                        cond: band(ge(get(ch), c(b'A' as i64)), le(get(ch), c(b'F' as i64))),
                        then_body: vec![set(nib, add(sub(get(ch), c(b'A' as i64)), c(10)))],
                        else_body: vec![set(bad, c(1))],
                    }],
                }],
            }
        };

        let mut err_ret = Vec::new();
        alloc_result(1, IrExpr::StrConst(err_sid), res, &mut err_ret);
        err_ret.push(IrStmt::Return(Some(get(res))));

        let mut body = vec![
            set(len, load_str_len(s)),
            IrStmt::If { cond: ne(srem(get(len), c(2)), c(0)), then_body: err_ret, else_body: vec![] },
            set(out_len, sdiv(get(len), c(2))),
            set(dst, alloc_str(get(out_len))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(out_len) },
            set(i, c(0)),
            set(bad, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(out_len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(ch, load_str_byte(s, mul(get(i), c(2)))),
                parse_nib(ch, nib, bad),
                set(hi, get(nib)),
                set(ch, load_str_byte(s, add(mul(get(i), c(2)), c(1)))),
                parse_nib(ch, nib, bad),
                set(lo, get(nib)),
                IrStmt::If { cond: ne(get(bad), c(0)), then_body: vec![IrStmt::Break], else_body: vec![] },
                store_str_byte(dst, get(i), bit_or(shl(get(hi), c(4)), get(lo))),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::If {
                cond: ne(get(bad), c(0)),
                then_body: {
                    let mut r = vec![IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(dst)] })];
                    alloc_result(1, IrExpr::StrConst(err_sid), res, &mut r);
                    r.push(IrStmt::Return(Some(get(res))));
                    r
                },
                else_body: vec![],
            },
        ];
        alloc_result(0, get(dst), res, &mut body);
        body.push(IrStmt::Return(Some(get(res))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_hex_decode".into(),
            exported: false,
            params: make_params(&[("s", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_reverse(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_reverse") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_reverse".into(), fid);
        let mut b = HelperBuilder::new(1);
        let xs = LocalId(0);
        let len = b.loc("len");
        let data = b.loc("data");
        let i = b.loc("i");
        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
        ];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, len, &mut body);
        body.push(set(i, c(0)));
        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            IrStmt::StoreI64 {
                ptr: list_elem_addr(ndata, get(i)),
                offset: 0,
                value: slot_load(IrType::I64, list_elem_addr(data, sub(sub(get(len), c(1)), get(i)))),
            },
            set(i, add(get(i), c(1))),
        ]));
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_reverse".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_take(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_take") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_take".into(), fid);
        let mut b = HelperBuilder::new(2);
        let xs = LocalId(0);
        let n = LocalId(1);
        let len = b.loc("len");
        let take_n = b.loc("take_n");
        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(take_n, get(n)),
            IrStmt::If { cond: lt(get(take_n), c(0)), then_body: vec![set(take_n, c(0))], else_body: vec![] },
            IrStmt::If { cond: gt(get(take_n), get(len)), then_body: vec![set(take_n, get(len))], else_body: vec![] },
        ];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, take_n, &mut body);
        body.push(IrStmt::MemCopy {
            dst: get(ndata),
            src: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] },
            len: mul(get(take_n), c(8)),
        });
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_take".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64), ("n", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_skip(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_skip") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_skip".into(), fid);
        let mut b = HelperBuilder::new(2);
        let xs = LocalId(0);
        let n = LocalId(1);
        let len = b.loc("len");
        let skip_n = b.loc("skip_n");
        let rem_len = b.loc("rem_len");
        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(skip_n, get(n)),
            IrStmt::If { cond: lt(get(skip_n), c(0)), then_body: vec![set(skip_n, c(0))], else_body: vec![] },
            IrStmt::If { cond: gt(get(skip_n), get(len)), then_body: vec![set(skip_n, get(len))], else_body: vec![] },
            set(rem_len, sub(get(len), get(skip_n))),
        ];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, rem_len, &mut body);
        body.push(IrStmt::MemCopy {
            dst: get(ndata),
            src: add(
                IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] },
                mul(get(skip_n), c(8)),
            ),
            len: mul(get(rem_len), c(8)),
        });
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_skip".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64), ("n", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_zip(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_zip") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_zip".into(), fid);
        let mut b = HelperBuilder::new(2);
        let xs = LocalId(0);
        let ys = LocalId(1);
        let lx = b.loc("lx");
        let ly = b.loc("ly");
        let n = b.loc("n");
        let dx = b.loc("dx");
        let dy = b.loc("dy");
        let i = b.loc("i");
        let tup = b.loc("tup");
        let mut body = vec![
            set(lx, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(ly, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(ys)] }),
            set(n, get(lx)),
            IrStmt::If { cond: lt(get(ly), get(n)), then_body: vec![set(n, get(ly))], else_body: vec![] },
            set(dx, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
            set(dy, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(ys)] }),
        ];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, n, &mut body);
        body.push(set(i, c(0)));
        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(n)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(tup, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }),
            IrStmt::StoreI64 { ptr: get(tup), offset: 0, value: slot_load(IrType::I64, list_elem_addr(dx, get(i))) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 8, value: slot_load(IrType::I64, list_elem_addr(dy, get(i))) },
            IrStmt::StoreI64 { ptr: list_elem_addr(ndata, get(i)), offset: 0, value: get(tup) },
            set(i, add(get(i), c(1))),
        ]));
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_zip".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64), ("ys", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_enumerate(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_enumerate") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_enumerate".into(), fid);
        let mut b = HelperBuilder::new(1);
        let xs = LocalId(0);
        let len = b.loc("len");
        let data = b.loc("data");
        let i = b.loc("i");
        let tup = b.loc("tup");
        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
        ];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, len, &mut body);
        body.push(set(i, c(0)));
        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(tup, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(16)] }),
            IrStmt::StoreI64 { ptr: get(tup), offset: 0, value: get(i) },
            IrStmt::StoreI64 { ptr: get(tup), offset: 8, value: slot_load(IrType::I64, list_elem_addr(data, get(i))) },
            IrStmt::StoreI64 { ptr: list_elem_addr(ndata, get(i)), offset: 0, value: get(tup) },
            set(i, add(get(i), c(1))),
        ]));
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_enumerate".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_sum_i64(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_sum_i64") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_sum_i64".into(), fid);
        let mut b = HelperBuilder::new(1);
        let xs = LocalId(0);
        let len = b.loc("len");
        let data = b.loc("data");
        let acc = b.loc("acc");
        let i = b.loc("i");
        let body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
            set(acc, c(0)),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(acc, add(get(acc), slot_load(IrType::I64, list_elem_addr(data, get(i))))),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Return(Some(get(acc))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_sum_i64".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_sum_f64(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_sum_f64") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_sum_f64".into(), fid);
        let mut b = HelperBuilder::new(1);
        let xs = LocalId(0);
        let len = b.loc("len");
        let data = b.loc("data");
        let acc = b.loc_f64("acc");
        let i = b.loc("i");
        let body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
            set(acc, cf(0.0)),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(
                    acc,
                    IrExpr::BinOp {
                        op: IrBinOp::F64Add,
                        lhs: Box::new(get(acc)),
                        rhs: Box::new(slot_load(IrType::F64, list_elem_addr(data, get(i)))),
                    },
                ),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Return(Some(get(acc))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_sum_f64".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64)]),
            locals: b.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::F64,
            body,
        });
        fid
    }

    pub(crate) fn get_or_build_list_join(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_list_join") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_list_join".into(), fid);
        let empty_sid = self.lowerer.intern_str("");
        let mut b = HelperBuilder::new(2);
        let xs = LocalId(0);
        let sep = LocalId(1);
        let len = b.loc("len");
        let data = b.loc("data");
        let sep_len = b.loc("sep_len");
        let total = b.loc("total");
        let i = b.loc("i");
        let item = b.loc("item");
        let ilen = b.loc("ilen");
        let dst = b.loc("dst");
        let pos = b.loc("pos");
        let body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            IrStmt::If {
                cond: le(get(len), c(0)),
                then_body: vec![IrStmt::Return(Some(IrExpr::StrConst(empty_sid)))],
                else_body: vec![],
            },
            set(data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
            set(sep_len, load_str_len(sep)),
            set(total, mul(sub(get(len), c(1)), get(sep_len))),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(item, slot_load(IrType::I64, list_elem_addr(data, get(i)))),
                set(total, add(get(total), load_str_len(item))),
                set(i, add(get(i), c(1))),
            ]),
            set(dst, alloc_str(get(total))),
            IrStmt::StoreI64 { ptr: get(dst), offset: 0, value: get(total) },
            set(pos, c(0)),
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                IrStmt::If {
                    cond: gt(get(i), c(0)),
                    then_body: vec![
                        IrStmt::MemCopy {
                            dst: add(add(get(dst), c(8)), get(pos)),
                            src: add(get(sep), c(8)),
                            len: get(sep_len),
                        },
                        set(pos, add(get(pos), get(sep_len))),
                    ],
                    else_body: vec![],
                },
                set(item, slot_load(IrType::I64, list_elem_addr(data, get(i)))),
                set(ilen, load_str_len(item)),
                IrStmt::MemCopy {
                    dst: add(add(get(dst), c(8)), get(pos)),
                    src: add(get(item), c(8)),
                    len: get(ilen),
                },
                set(pos, add(get(pos), get(ilen))),
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Return(Some(get(dst))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_list_join".into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64), ("sep", IrType::I64)]),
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

    fn get_or_build_str_cmp(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_str_cmp") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_str_cmp".into(), fid);
        let mut b = HelperBuilder::new(2);
        let a = LocalId(0);
        let bv = LocalId(1);
        let la = b.loc("la");
        let lb = b.loc("lb");
        let n = b.loc("n");
        let i = b.loc("i");
        let ba = b.loc("ba");
        let bb = b.loc("bb");
        let body = vec![
            set(la, load_str_len(a)),
            set(lb, load_str_len(bv)),
            set(n, get(la)),
            IrStmt::If { cond: lt(get(lb), get(n)), then_body: vec![set(n, get(lb))], else_body: vec![] },
            set(i, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(n)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(ba, load_str_byte(a, get(i))),
                set(bb, load_str_byte(bv, get(i))),
                IrStmt::If {
                    cond: ne(get(ba), get(bb)),
                    then_body: vec![IrStmt::Return(Some(sub(get(ba), get(bb))))],
                    else_body: vec![],
                },
                set(i, add(get(i), c(1))),
            ]),
            IrStmt::Return(Some(sub(get(la), get(lb)))),
        ];
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_str_cmp".into(),
            exported: false,
            params: make_params(&[("a", IrType::I64), ("b", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_sort(&mut self, kind: SortKind) -> FnId {
        let key = match kind {
            SortKind::I64 => "__ia_list_sort_i64",
            SortKind::U64 => "__ia_list_sort_u64",
            SortKind::F64 => "__ia_list_sort_f64",
            SortKind::Str => "__ia_list_sort_str",
        };
        if let Some(&fid) = self.lowerer.stdlib_helpers.get(key) {
            return fid;
        }
        let str_cmp_fid = if kind == SortKind::Str { Some(self.get_or_build_str_cmp()) } else { None };
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert(key.into(), fid);
        let slot_ty = if kind == SortKind::F64 { IrType::F64 } else { IrType::I64 };
        let mut b = HelperBuilder::new(1);
        let xs = LocalId(0);
        let len = b.loc("len");
        let src = b.loc("src");
        let cur_buf = b.loc("cur_buf");
        let tmp_buf = b.loc("tmp_buf");
        let width = b.loc("width");
        let start = b.loc("start");
        let mid = b.loc("mid");
        let end = b.loc("end");
        let li = b.loc("li");
        let ri = b.loc("ri");
        let ki = b.loc("ki");
        let take_left = b.loc("take_left");
        let lv = if slot_ty == IrType::F64 { b.loc_f64("lv") } else { b.loc("lv") };
        let rv = if slot_ty == IrType::F64 { b.loc_f64("rv") } else { b.loc("rv") };
        let swap = b.loc("swap");

        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(src, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
        ];
        let (nhdr, ndata, cap) = emit_alloc_list_from_len(&mut b, len, &mut body);
        body.push(IrStmt::MemCopy {
            dst: get(ndata),
            src: get(src),
            len: mul(get(len), c(8)),
        });
        body.push(IrStmt::If {
            cond: le(get(len), c(1)),
            then_body: vec![IrStmt::Return(Some(get(nhdr)))],
            else_body: vec![],
        });

        body.push(set(cur_buf, get(ndata)));
        body.push(set(
            tmp_buf,
            IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(cap), c(8))] },
        ));
        body.push(set(width, c(1)));

        let cmp_le = match kind {
            SortKind::I64 => le(get(lv), get(rv)),
            SortKind::U64 => IrExpr::BinOp { op: IrBinOp::I64ULe, lhs: Box::new(get(lv)), rhs: Box::new(get(rv)) },
            SortKind::F64 => IrExpr::BinOp { op: IrBinOp::F64Le, lhs: Box::new(get(lv)), rhs: Box::new(get(rv)) },
            SortKind::Str => le(
                IrExpr::Call {
                    fn_id: str_cmp_fid.unwrap_or(FnId(0)),
                    args: vec![get(lv), get(rv)],
                    ret_ty: IrType::I64,
                },
                c(0),
            ),
        };

        let merge_loop = vec![
            IrStmt::If { cond: ge(get(ki), get(end)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(take_left, c(0)),
            IrStmt::If {
                cond: lt(get(li), get(mid)),
                then_body: vec![IrStmt::If {
                    cond: ge(get(ri), get(end)),
                    then_body: vec![set(take_left, c(1))],
                    else_body: vec![
                        set(lv, slot_load(slot_ty, list_elem_addr(cur_buf, get(li)))),
                        set(rv, slot_load(slot_ty, list_elem_addr(cur_buf, get(ri)))),
                        IrStmt::If {
                            cond: cmp_le,
                            then_body: vec![set(take_left, c(1))],
                            else_body: vec![],
                        },
                    ],
                }],
                else_body: vec![],
            },
            IrStmt::If {
                cond: ne(get(take_left), c(0)),
                then_body: vec![
                    slot_store(
                        slot_ty,
                        list_elem_addr(tmp_buf, get(ki)),
                        slot_load(slot_ty, list_elem_addr(cur_buf, get(li))),
                    ),
                    set(li, add(get(li), c(1))),
                ],
                else_body: vec![
                    slot_store(
                        slot_ty,
                        list_elem_addr(tmp_buf, get(ki)),
                        slot_load(slot_ty, list_elem_addr(cur_buf, get(ri))),
                    ),
                    set(ri, add(get(ri), c(1))),
                ],
            },
            set(ki, add(get(ki), c(1))),
        ];

        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(width), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(start, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(start), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(mid, add(get(start), get(width))),
                IrStmt::If { cond: gt(get(mid), get(len)), then_body: vec![set(mid, get(len))], else_body: vec![] },
                set(end, add(get(start), mul(get(width), c(2)))),
                IrStmt::If { cond: gt(get(end), get(len)), then_body: vec![set(end, get(len))], else_body: vec![] },
                set(li, get(start)),
                set(ri, get(mid)),
                set(ki, get(start)),
                IrStmt::Loop(merge_loop),
                set(start, add(get(start), mul(get(width), c(2)))),
            ]),
            set(swap, get(cur_buf)),
            set(cur_buf, get(tmp_buf)),
            set(tmp_buf, get(swap)),
            set(width, mul(get(width), c(2))),
        ]));
        body.push(IrStmt::If {
            cond: ne(get(cur_buf), get(ndata)),
            then_body: vec![
                IrStmt::MemCopy { dst: get(ndata), src: get(cur_buf), len: mul(get(len), c(8)) },
                IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(cur_buf)] }),
            ],
            else_body: vec![IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(tmp_buf)] })],
        });
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: key.into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64)]),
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

    pub(crate) fn get_or_build_list_sort_by(&mut self, slot_ty: IrType) -> FnId {
        let key = if slot_ty == IrType::F64 {
            "__ia_list_sort_by_f64"
        } else {
            "__ia_list_sort_by_i64"
        };
        if let Some(&fid) = self.lowerer.stdlib_helpers.get(key) {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert(key.into(), fid);
        let mut b = HelperBuilder::new(2);
        let xs = LocalId(0);
        let cmp = LocalId(1);
        let len = b.loc("len");
        let src = b.loc("src");
        let cur_buf = b.loc("cur_buf");
        let tmp_buf = b.loc("tmp_buf");
        let width = b.loc("width");
        let start = b.loc("start");
        let mid = b.loc("mid");
        let end = b.loc("end");
        let li = b.loc("li");
        let ri = b.loc("ri");
        let ki = b.loc("ki");
        let take_left = b.loc("take_left");
        let lv = if slot_ty == IrType::F64 { b.loc_f64("lv") } else { b.loc("lv") };
        let rv = if slot_ty == IrType::F64 { b.loc_f64("rv") } else { b.loc("rv") };
        let swap = b.loc("swap");

        let mut body = vec![
            set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(xs)] }),
            set(src, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(xs)] }),
        ];
        let (nhdr, ndata, cap) = emit_alloc_list_from_len(&mut b, len, &mut body);
        body.push(IrStmt::MemCopy {
            dst: get(ndata),
            src: get(src),
            len: mul(get(len), c(8)),
        });
        body.push(IrStmt::If {
            cond: le(get(len), c(1)),
            then_body: vec![IrStmt::Return(Some(get(nhdr)))],
            else_body: vec![],
        });
        body.push(set(cur_buf, get(ndata)));
        body.push(set(
            tmp_buf,
            IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(cap), c(8))] },
        ));
        body.push(set(width, c(1)));

        let cmp_call = IrExpr::CallIndirect {
            fn_idx: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(cmp)] }),
            args: vec![get(cmp), get(lv), get(rv)],
            param_tys: vec![IrType::I64, slot_ty, slot_ty],
            ret_ty: IrType::I64,
        };

        let merge_loop = vec![
            IrStmt::If { cond: ge(get(ki), get(end)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(take_left, c(0)),
            IrStmt::If {
                cond: lt(get(li), get(mid)),
                then_body: vec![IrStmt::If {
                    cond: ge(get(ri), get(end)),
                    then_body: vec![set(take_left, c(1))],
                    else_body: vec![
                        set(lv, slot_load(slot_ty, list_elem_addr(cur_buf, get(li)))),
                        set(rv, slot_load(slot_ty, list_elem_addr(cur_buf, get(ri)))),
                        IrStmt::If {
                            cond: le(cmp_call, c(0)),
                            then_body: vec![set(take_left, c(1))],
                            else_body: vec![],
                        },
                    ],
                }],
                else_body: vec![],
            },
            IrStmt::If {
                cond: ne(get(take_left), c(0)),
                then_body: vec![
                    slot_store(
                        slot_ty,
                        list_elem_addr(tmp_buf, get(ki)),
                        slot_load(slot_ty, list_elem_addr(cur_buf, get(li))),
                    ),
                    set(li, add(get(li), c(1))),
                ],
                else_body: vec![
                    slot_store(
                        slot_ty,
                        list_elem_addr(tmp_buf, get(ki)),
                        slot_load(slot_ty, list_elem_addr(cur_buf, get(ri))),
                    ),
                    set(ri, add(get(ri), c(1))),
                ],
            },
            set(ki, add(get(ki), c(1))),
        ];

        body.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(width), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(start, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(start), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                set(mid, add(get(start), get(width))),
                IrStmt::If { cond: gt(get(mid), get(len)), then_body: vec![set(mid, get(len))], else_body: vec![] },
                set(end, add(get(start), mul(get(width), c(2)))),
                IrStmt::If { cond: gt(get(end), get(len)), then_body: vec![set(end, get(len))], else_body: vec![] },
                set(li, get(start)),
                set(ri, get(mid)),
                set(ki, get(start)),
                IrStmt::Loop(merge_loop),
                set(start, add(get(start), mul(get(width), c(2)))),
            ]),
            set(swap, get(cur_buf)),
            set(cur_buf, get(tmp_buf)),
            set(tmp_buf, get(swap)),
            set(width, mul(get(width), c(2))),
        ]));
        body.push(IrStmt::If {
            cond: ne(get(cur_buf), get(ndata)),
            then_body: vec![
                IrStmt::MemCopy { dst: get(ndata), src: get(cur_buf), len: mul(get(len), c(8)) },
                IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(cur_buf)] }),
            ],
            else_body: vec![IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(tmp_buf)] })],
        });
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: key.into(),
            exported: false,
            params: make_params(&[("xs", IrType::I64), ("cmp", IrType::I64)]),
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

    pub(crate) fn emit_list_dedup(
        &mut self,
        lv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let ll = self.alloc_local("__dd_l", IrType::I64);
        let len = self.alloc_local("__dd_len", IrType::I64);
        let src_data = self.alloc_local("__dd_sd", IrType::I64);
        let i = self.alloc_local("__dd_i", IrType::I64);
        let j = self.alloc_local("__dd_j", IrType::I64);
        let dlen = self.alloc_local("__dd_dl", IrType::I64);
        let ddata = self.alloc_local("__dd_dd", IrType::I64);
        let dup = self.alloc_local("__dd_dup", IrType::I64);
        let slot_ty = IrType::slot_type(elem_ty);
        let item = self.alloc_local("__dd_item", slot_ty);

        out.push(set(ll, lv));
        out.push(set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(ll)] }));
        out.push(set(src_data, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(ll)] }));
        let dst_hdr = self.emit_list_alloc(0, 4, out);
        out.push(set(i, c(0)));
        let mut inner_eq = Vec::new();
        let is_eq = self.lower_structural_eq(
            elem_ty,
            get(item),
            slot_load(slot_ty, list_elem_addr(ddata, get(j))),
            &mut inner_eq,
        );
        inner_eq.push(IrStmt::If {
            cond: is_eq,
            then_body: vec![set(dup, c(1)), IrStmt::Break],
            else_body: vec![],
        });
        let mut push_stmts = Vec::new();
        self.emit_list_push_local(dst_hdr, get(item), elem_ty, &mut push_stmts);
        out.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(item, slot_load(slot_ty, list_elem_addr(src_data, get(i)))),
            set(dlen, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(dst_hdr)] }),
            set(ddata, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(dst_hdr)] }),
            set(j, c(0)),
            set(dup, c(0)),
            IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(j), get(dlen)), then_body: vec![IrStmt::Break], else_body: vec![] },
                IrStmt::If { cond: c(1), then_body: inner_eq, else_body: vec![] },
                set(j, add(get(j), c(1))),
            ]),
            IrStmt::If { cond: eq(get(dup), c(0)), then_body: push_stmts, else_body: vec![] },
            set(i, add(get(i), c(1))),
        ]));
        get(dst_hdr)
    }

    pub(crate) fn emit_set_new(&mut self, out: &mut Vec<IrStmt>) -> IrExpr {
        let s = self.alloc_local("__s_new", IrType::I64);
        out.push(set(s, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(32)] }));
        out.push(IrStmt::StoreI64 { ptr: get(s), offset: 0, value: c(0) });
        out.push(IrStmt::StoreI64 { ptr: get(s), offset: 8, value: c(8) });
        out.push(IrStmt::StoreI64 {
            ptr: get(s),
            offset: 16,
            value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(64)] },
        });
        out.push(IrStmt::StoreI64 {
            ptr: get(s),
            offset: 24,
            value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![c(64)] },
        });
        get(s)
    }

    fn emit_set_find_idx(
        &mut self,
        sl: LocalId,
        kl: LocalId,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> LocalId {
        let len = self.alloc_local("__sf_len", IrType::I64);
        let kp = self.alloc_local("__sf_kp", IrType::I64);
        let i = self.alloc_local("__sf_i", IrType::I64);
        let idx = self.alloc_local("__sf_idx", IrType::I64);
        let slot_ty = IrType::slot_type(elem_ty);
        out.push(set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(sl)] }));
        out.push(set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(sl)] }));
        out.push(set(i, c(0)));
        out.push(set(idx, c(-1)));
        let mut cmp = Vec::new();
        let is_eq = self.lower_structural_eq(
            elem_ty,
            slot_load(slot_ty, list_elem_addr(kp, get(i))),
            get(kl),
            &mut cmp,
        );
        cmp.push(IrStmt::If {
            cond: is_eq,
            then_body: vec![set(idx, get(i)), IrStmt::Break],
            else_body: vec![],
        });
        out.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            IrStmt::If { cond: c(1), then_body: cmp, else_body: vec![] },
            set(i, add(get(i), c(1))),
        ]));
        idx
    }

    pub(crate) fn emit_set_insert(
        &mut self,
        sv: IrExpr,
        kv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let sl = self.alloc_local("__si_s", IrType::I64);
        let kl = self.alloc_local("__si_k", slot_ty);
        out.push(set(sl, sv));
        out.push(set(kl, kv));
        let idx = self.emit_set_find_idx(sl, kl, elem_ty, out);
        let len = self.alloc_local("__si_len", IrType::I64);
        let cap = self.alloc_local("__si_cap", IrType::I64);
        let kp = self.alloc_local("__si_kp", IrType::I64);
        let ncap = self.alloc_local("__si_nc", IrType::I64);
        let nkp = self.alloc_local("__si_nkp", IrType::I64);
        let res = self.alloc_local("__si_res", IrType::I64);

        let grow = vec![
            set(ncap, mul(get(cap), c(2))),
            set(nkp, IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![mul(get(ncap), c(8))] }),
            IrStmt::MemCopy { dst: get(nkp), src: get(kp), len: mul(get(len), c(8)) },
            IrStmt::Expr(IrExpr::Builtin { op: BuiltinOp::Free, args: vec![get(kp)] }),
            IrStmt::StoreI64 { ptr: get(sl), offset: 8, value: get(ncap) },
            IrStmt::StoreI64 { ptr: get(sl), offset: 16, value: get(nkp) },
            set(kp, get(nkp)),
        ];
        out.push(IrStmt::If {
            cond: ge(get(idx), c(0)),
            then_body: vec![set(res, c(0))],
            else_body: vec![
                set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(sl)] }),
                set(cap, IrExpr::Builtin { op: BuiltinOp::LoadI64(8), args: vec![get(sl)] }),
                set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(sl)] }),
                IrStmt::If { cond: ge(get(len), get(cap)), then_body: grow, else_body: vec![] },
                slot_store(slot_ty, list_elem_addr(kp, get(len)), get(kl)),
                IrStmt::StoreI64 { ptr: get(sl), offset: 0, value: add(get(len), c(1)) },
                set(res, c(1)),
            ],
        });
        get(res)
    }

    pub(crate) fn emit_set_remove(
        &mut self,
        sv: IrExpr,
        kv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let sl = self.alloc_local("__sr_s", IrType::I64);
        let kl = self.alloc_local("__sr_k", slot_ty);
        out.push(set(sl, sv));
        out.push(set(kl, kv));
        let idx = self.emit_set_find_idx(sl, kl, elem_ty, out);
        let len = self.alloc_local("__sr_len", IrType::I64);
        let kp = self.alloc_local("__sr_kp", IrType::I64);
        let rem_tail = self.alloc_local("__sr_tail", IrType::I64);
        let res = self.alloc_local("__sr_res", IrType::I64);
        out.push(IrStmt::If {
            cond: lt(get(idx), c(0)),
            then_body: vec![set(res, c(0))],
            else_body: vec![
                set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(sl)] }),
                set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(sl)] }),
                set(rem_tail, sub(sub(get(len), get(idx)), c(1))),
                IrStmt::If {
                    cond: gt(get(rem_tail), c(0)),
                    then_body: vec![IrStmt::MemCopy {
                        dst: list_elem_addr(kp, get(idx)),
                        src: list_elem_addr(kp, add(get(idx), c(1))),
                        len: mul(get(rem_tail), c(8)),
                    }],
                    else_body: vec![],
                },
                IrStmt::StoreI64 { ptr: get(sl), offset: 0, value: sub(get(len), c(1)) },
                set(res, c(1)),
            ],
        });
        get(res)
    }

    pub(crate) fn emit_set_contains(
        &mut self,
        sv: IrExpr,
        kv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let sl = self.alloc_local("__sc_s", IrType::I64);
        let kl = self.alloc_local("__sc_k", slot_ty);
        out.push(set(sl, sv));
        out.push(set(kl, kv));
        let idx = self.emit_set_find_idx(sl, kl, elem_ty, out);
        ge(get(idx), c(0))
    }

    pub(crate) fn get_or_build_set_to_list(&mut self) -> FnId {
        if let Some(&fid) = self.lowerer.stdlib_helpers.get("__ia_set_to_list") {
            return fid;
        }
        let fid = self.lowerer.alloc_extra_fn_id();
        self.lowerer.stdlib_helpers.insert("__ia_set_to_list".into(), fid);
        let mut b = HelperBuilder::new(1);
        let s = LocalId(0);
        let len = b.loc("len");
        let mut body = vec![set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(s)] })];
        let (nhdr, ndata, _) = emit_alloc_list_from_len(&mut b, len, &mut body);
        body.push(IrStmt::MemCopy {
            dst: get(ndata),
            src: IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(s)] },
            len: mul(get(len), c(8)),
        });
        body.push(IrStmt::Return(Some(get(nhdr))));
        self.lowerer.extra_functions.push(IrFunction {
            id: fid,
            name: "__ia_set_to_list".into(),
            exported: false,
            params: make_params(&[("s", IrType::I64)]),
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

    pub(crate) fn emit_set_union(
        &mut self,
        av: IrExpr,
        bv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let al = self.alloc_local("__su_a", IrType::I64);
        let bl = self.alloc_local("__su_b", IrType::I64);
        out.push(set(al, av));
        out.push(set(bl, bv));
        let dst = self.emit_set_new(out);
        let dl = self.alloc_local("__su_d", IrType::I64);
        out.push(set(dl, dst));
        for src in [al, bl] {
            let len = self.alloc_local("__su_len", IrType::I64);
            let kp = self.alloc_local("__su_kp", IrType::I64);
            let i = self.alloc_local("__su_i", IrType::I64);
            out.push(set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(src)] }));
            out.push(set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(src)] }));
            out.push(set(i, c(0)));
            let mut ins = Vec::new();
            let val = slot_load(slot_ty, list_elem_addr(kp, get(i)));
            let _ = self.emit_set_insert(get(dl), val, elem_ty, &mut ins);
            out.push(IrStmt::Loop(vec![
                IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
                IrStmt::If { cond: c(1), then_body: ins, else_body: vec![] },
                set(i, add(get(i), c(1))),
            ]));
        }
        get(dl)
    }

    pub(crate) fn emit_set_intersect(
        &mut self,
        av: IrExpr,
        bv: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let al = self.alloc_local("__sx_a", IrType::I64);
        let bl = self.alloc_local("__sx_b", IrType::I64);
        out.push(set(al, av));
        out.push(set(bl, bv));
        let dst = self.emit_set_new(out);
        let dl = self.alloc_local("__sx_d", IrType::I64);
        let len = self.alloc_local("__sx_len", IrType::I64);
        let kp = self.alloc_local("__sx_kp", IrType::I64);
        let i = self.alloc_local("__sx_i", IrType::I64);
        let kl = self.alloc_local("__sx_k", slot_ty);
        out.push(set(dl, dst));
        out.push(set(len, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(al)] }));
        out.push(set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(al)] }));
        out.push(set(i, c(0)));
        let mut ins = Vec::new();
        let _ = self.emit_set_insert(get(dl), get(kl), elem_ty, &mut ins);
        let mut check_and_ins = Vec::new();
        let has = self.emit_set_contains(get(bl), get(kl), elem_ty, &mut check_and_ins);
        check_and_ins.push(IrStmt::If { cond: has, then_body: ins, else_body: vec![] });
        out.push(IrStmt::Loop(vec![
            IrStmt::If { cond: ge(get(i), get(len)), then_body: vec![IrStmt::Break], else_body: vec![] },
            set(kl, slot_load(slot_ty, list_elem_addr(kp, get(i)))),
            IrStmt::If { cond: c(1), then_body: check_and_ins, else_body: vec![] },
            set(i, add(get(i), c(1))),
        ]));
        get(dl)
    }

    pub(crate) fn lower_set_eq(
        &mut self,
        elem_ty: &Ty,
        lv: IrExpr,
        rv: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slot_ty = IrType::slot_type(elem_ty);
        let al = self.alloc_local("__seq_a", IrType::I64);
        let bl = self.alloc_local("__seq_b", IrType::I64);
        let la = self.alloc_local("__seq_la", IrType::I64);
        let lb = self.alloc_local("__seq_lb", IrType::I64);
        let kp = self.alloc_local("__seq_kp", IrType::I64);
        let i = self.alloc_local("__seq_i", IrType::I64);
        let res = self.alloc_local("__seq_r", IrType::I64);
        out.push(set(al, lv));
        out.push(set(bl, rv));
        out.push(set(la, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(al)] }));
        out.push(set(lb, IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![get(bl)] }));
        out.push(set(res, c(0)));
        let mut check = Vec::new();
        let item = slot_load(slot_ty, list_elem_addr(kp, get(i)));
        let has = self.emit_set_contains(get(bl), item, elem_ty, &mut check);
        check.push(IrStmt::If {
            cond: eq(has, c(0)),
            then_body: vec![set(res, c(0)), IrStmt::Break],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: eq(get(la), get(lb)),
            then_body: vec![
                set(res, c(1)),
                set(kp, IrExpr::Builtin { op: BuiltinOp::LoadI64(16), args: vec![get(al)] }),
                set(i, c(0)),
                IrStmt::Loop(vec![
                    IrStmt::If { cond: ge(get(i), get(la)), then_body: vec![IrStmt::Break], else_body: vec![] },
                    IrStmt::If { cond: c(1), then_body: check, else_body: vec![] },
                    set(i, add(get(i), c(1))),
                ]),
            ],
            else_body: vec![],
        });
        get(res)
    }
}
