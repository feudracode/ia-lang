//! Automatic property-based contract fuzzer for `[pure]` IA functions.
//!
//! Discovers every `[pure]` function that declares `requires(...)` or `ensures(...)`,
//! generates deterministic edge-case + random typed inputs (`i64`, `u64`, `f64`, `bool`,
//! `str`, `struct`, `enum`, `Option<T>`, `Result<T, E>`, `List<T>`), synthesizes a single
//! `TypedIR` fuzz harness module, and executes all cases on WASM, Cranelift Native, or BOTH
//! (with parity verification).
//!
//! Inputs that violate `requires(...)` are cleanly filtered out as rejected preconditions;
//! any input that satisfies `requires(...)` and violates `ensures(...)` or traps produces a
//! minimal, reproducible counterexample.

use crate::{run_batch, run_parity_batch, Target};
use ia_ast::{Item, Program};
use ia_ir::{BuiltinOp, FnId, IrExpr, IrFunction, IrLocal, IrModule, IrStmt, IrType, LocalId, StrId};
use ia_typeck::{CheckedProgram, Ty};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuzzTarget {
    Wasm,
    Native,
    Both,
}

#[derive(Debug, Clone)]
pub struct FuzzConfig {
    pub cases_per_fn: usize,
    pub seed: u64,
    pub target: FuzzTarget,
}

impl Default for FuzzConfig {
    fn default() -> Self {
        Self {
            cases_per_fn: 64,
            seed: 0x1A00_C0DE_CAFE_0001,
            target: FuzzTarget::Both,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FuzzCounterexample {
    pub args: String,
    pub error: String,
    pub seed: u64,
    pub case_index: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FuzzFnReport {
    pub fn_name: String,
    pub ok: bool,
    pub generated: usize,
    pub passed: usize,
    pub precondition_rejected: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counterexample: Option<FuzzCounterexample>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FuzzSuiteReport {
    pub ok: bool,
    pub seed: u64,
    pub functions_fuzzed: usize,
    pub total_passed: usize,
    pub total_rejected: usize,
    pub total_failed: usize,
    pub functions: Vec<FuzzFnReport>,
}

/// Deterministic SplitMix64 PRNG (zero external crate dependencies).
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi - lo + 1) as u64;
        lo + (self.next_u64() % span) as i64
    }
}

/// Concrete generated value used both for IR emission and human-readable counterexamples.
#[derive(Debug, Clone)]
enum GenVal {
    I64(i64),
    U64(u64),
    F64(f64),
    Bool(bool),
    Str(String),
    Struct {
        name: String,
        fields: Vec<(String, Ty, GenVal)>,
    },
    Enum {
        name: String,
        variant: String,
        tag: i64,
        args: Vec<(Ty, GenVal)>,
    },
    OptionSome(Ty, Box<GenVal>),
    OptionNone,
    ResultOk(Ty, Box<GenVal>),
    ResultErr(Ty, Box<GenVal>),
    List(Ty, Vec<GenVal>),
    Set(Ty, Vec<GenVal>),
    Tuple(Vec<(Ty, GenVal)>),
}

impl GenVal {
    fn pretty(&self) -> String {
        match self {
            GenVal::I64(v) => v.to_string(),
            GenVal::U64(v) => v.to_string(),
            GenVal::F64(v) => {
                if v.fract() == 0.0 {
                    format!("{v:.1}")
                } else {
                    format!("{v}")
                }
            }
            GenVal::Bool(b) => b.to_string(),
            GenVal::Str(s) => format!("{s:?}"),
            GenVal::Struct { name, fields } => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(n, _, v)| format!("{n}: {}", v.pretty()))
                    .collect();
                format!("{name} {{ {} }}", fs.join(", "))
            }
            GenVal::Enum {
                name,
                variant,
                args,
                ..
            } => {
                if args.is_empty() {
                    format!("{name}::{variant}")
                } else {
                    let ps: Vec<String> = args.iter().map(|(_, v)| v.pretty()).collect();
                    format!("{name}::{variant}({})", ps.join(", "))
                }
            }
            GenVal::OptionSome(_, v) => format!("some({})", v.pretty()),
            GenVal::OptionNone => "none".to_string(),
            GenVal::ResultOk(_, v) => format!("ok({})", v.pretty()),
            GenVal::ResultErr(_, v) => format!("err({})", v.pretty()),
            GenVal::List(_, items) => {
                let ps: Vec<String> = items.iter().map(GenVal::pretty).collect();
                format!("[{}]", ps.join(", "))
            }
            GenVal::Set(_, items) => {
                let ps: Vec<String> = items.iter().map(GenVal::pretty).collect();
                format!("Set([{}])", ps.join(", "))
            }
            GenVal::Tuple(items) => {
                let ps: Vec<String> = items.iter().map(|(_, v)| v.pretty()).collect();
                format!("({})", ps.join(", "))
            }
        }
    }
}

fn is_fuzzable(ty: &Ty, checked: &CheckedProgram, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match ty {
        Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str | Ty::Html => true,
        Ty::Struct(name) => checked
            .structs
            .get(name)
            .is_some_and(|d| d.fields.iter().all(|(_, ft)| is_fuzzable(ft, checked, depth + 1))),
        Ty::Enum(name) => checked.enums.get(name).is_some_and(|d| {
            !d.variants.is_empty()
                && d.variants
                    .iter()
                    .all(|(_, fts)| fts.iter().all(|ft| is_fuzzable(ft, checked, depth + 1)))
        }),
        Ty::Option(t) | Ty::List(t) | Ty::Set(t) => is_fuzzable(t, checked, depth + 1),
        Ty::Tuple(ts) => ts.iter().all(|t| is_fuzzable(t, checked, depth + 1)),
        Ty::Result(ok, err) => {
            is_fuzzable(ok, checked, depth + 1) && is_fuzzable(err, checked, depth + 1)
        }
        _ => false,
    }
}

fn gen_value(ty: &Ty, checked: &CheckedProgram, rng: &mut Rng, case_idx: usize, depth: usize) -> GenVal {
    const I64_EDGES: &[i64] = &[0, 1, -1, 2, -2, 3, -3, 5, -5, 10, -10, 15, -15, 18, -18];
    const U64_EDGES: &[u64] = &[0, 1, 2, 5, 10, 25, 50, 100, 250, 500, 1000];
    const F64_EDGES: &[f64] = &[0.0, 1.0, -1.0, 0.5, -0.5, 2.5, 10.0, -10.0, 100.0];
    const STR_SAMPLES: &[&str] = &["", "a", "ia", "ok", "err", "hello", "transfer", "0"];

    match ty {
        Ty::I64 => {
            if case_idx < I64_EDGES.len() && depth == 0 {
                GenVal::I64(I64_EDGES[case_idx])
            } else if rng.range_usize(4) == 0 {
                GenVal::I64(I64_EDGES[rng.range_usize(I64_EDGES.len())])
            } else {
                GenVal::I64(rng.range_i64(-18, 18))
            }
        }
        Ty::U64 => {
            if case_idx < U64_EDGES.len() && depth == 0 {
                GenVal::U64(U64_EDGES[case_idx])
            } else if rng.range_usize(4) == 0 {
                GenVal::U64(U64_EDGES[rng.range_usize(U64_EDGES.len())])
            } else {
                GenVal::U64(rng.next_u64() % 1001)
            }
        }
        Ty::F64 => {
            if case_idx < F64_EDGES.len() && depth == 0 {
                GenVal::F64(F64_EDGES[case_idx])
            } else if rng.range_usize(3) == 0 {
                GenVal::F64(F64_EDGES[rng.range_usize(F64_EDGES.len())])
            } else {
                let raw = rng.range_i64(-200, 200) as f64 / 4.0;
                GenVal::F64(raw)
            }
        }
        Ty::Bool => GenVal::Bool((rng.next_u64() & 1) == 1),
        Ty::Str => GenVal::Str(STR_SAMPLES[rng.range_usize(STR_SAMPLES.len())].to_string()),
        Ty::Html => {
            const HTML_SAMPLES: &[&str] = &["", "hello", "<span>ok</span>", "<div>ia</div>"];
            GenVal::Str(HTML_SAMPLES[rng.range_usize(HTML_SAMPLES.len())].to_string())
        }
        Ty::Struct(name) => {
            let def = &checked.structs[name];
            let fields = def
                .fields
                .iter()
                .map(|(fname, fty)| {
                    (
                        fname.clone(),
                        fty.clone(),
                        gen_value(fty, checked, rng, case_idx, depth + 1),
                    )
                })
                .collect();
            GenVal::Struct {
                name: name.clone(),
                fields,
            }
        }
        Ty::Enum(name) => {
            let def = &checked.enums[name];
            let vidx = if depth == 0 && case_idx < def.variants.len() {
                case_idx
            } else {
                rng.range_usize(def.variants.len())
            };
            let (vname, ftys) = &def.variants[vidx];
            let args = ftys
                .iter()
                .map(|ft| (ft.clone(), gen_value(ft, checked, rng, case_idx, depth + 1)))
                .collect();
            GenVal::Enum {
                name: name.clone(),
                variant: vname.clone(),
                tag: vidx as i64,
                args,
            }
        }
        Ty::Option(inner) => {
            if rng.range_usize(3) == 0 {
                GenVal::OptionNone
            } else {
                GenVal::OptionSome(
                    inner.as_ref().clone(),
                    Box::new(gen_value(inner, checked, rng, case_idx, depth + 1)),
                )
            }
        }
        Ty::Result(ok, err) => {
            if rng.range_usize(2) == 0 {
                GenVal::ResultOk(
                    ok.as_ref().clone(),
                    Box::new(gen_value(ok, checked, rng, case_idx, depth + 1)),
                )
            } else {
                GenVal::ResultErr(
                    err.as_ref().clone(),
                    Box::new(gen_value(err, checked, rng, case_idx, depth + 1)),
                )
            }
        }
        Ty::List(elem) => {
            let len = if depth >= 2 {
                rng.range_usize(3)
            } else {
                rng.range_usize(6)
            };
            let items = (0..len)
                .map(|_| gen_value(elem, checked, rng, case_idx, depth + 1))
                .collect();
            GenVal::List(elem.as_ref().clone(), items)
        }
        Ty::Set(elem) => {
            let len = if depth >= 2 {
                rng.range_usize(3)
            } else {
                rng.range_usize(6)
            };
            let mut items: Vec<GenVal> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for _ in 0..len {
                let v = gen_value(elem, checked, rng, case_idx, depth + 1);
                if seen.insert(v.pretty()) {
                    items.push(v);
                }
            }
            GenVal::Set(elem.as_ref().clone(), items)
        }
        Ty::Tuple(ts) => {
            let elems = ts
                .iter()
                .map(|t| (t.clone(), gen_value(t, checked, rng, case_idx, depth + 1)))
                .collect();
            GenVal::Tuple(elems)
        }
        _ => GenVal::I64(0),
    }
}

struct WrapperBuilder<'a> {
    strings: &'a mut Vec<String>,
    locals: Vec<IrLocal>,
    body: Vec<IrStmt>,
}

impl<'a> WrapperBuilder<'a> {
    fn new(strings: &'a mut Vec<String>) -> Self {
        Self {
            strings,
            locals: Vec::new(),
            body: Vec::new(),
        }
    }

    fn alloc_local(&mut self, ty: IrType) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(IrLocal {
            id,
            name: format!("__fz_{}", id.0),
            ty,
        });
        id
    }

    fn intern_str(&mut self, s: &str) -> StrId {
        if let Some(pos) = self.strings.iter().position(|x| x == s) {
            return StrId(pos as u32);
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_string());
        id
    }

    fn emit_val(&mut self, val: &GenVal) -> IrExpr {
        match val {
            GenVal::I64(v) => IrExpr::ConstI64(*v),
            GenVal::U64(v) => IrExpr::ConstI64(*v as i64),
            GenVal::F64(v) => IrExpr::ConstF64(*v),
            GenVal::Bool(b) => IrExpr::ConstI64(i64::from(*b)),
            GenVal::Str(s) => IrExpr::StrConst(self.intern_str(s)),
            GenVal::Struct { fields, .. } => {
                let ptr = self.alloc_local(IrType::I64);
                let sz = (fields.len().max(1) * 8) as i64;
                self.body.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(sz)],
                    },
                });
                for (i, (_, fty, fv)) in fields.iter().enumerate() {
                    let v = self.emit_val(fv);
                    let off = (i * 8) as i32;
                    if IrType::slot_type(fty) == IrType::F64 {
                        self.body.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    } else {
                        self.body.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    }
                }
                IrExpr::LocalGet(ptr)
            }
            GenVal::Enum { tag, args, .. } => {
                let ptr = self.alloc_local(IrType::I64);
                let sz = ((args.len() + 1) * 8) as i64;
                self.body.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(sz)],
                    },
                });
                self.body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ptr),
                    offset: 0,
                    value: IrExpr::ConstI64(*tag),
                });
                for (i, (fty, fv)) in args.iter().enumerate() {
                    let v = self.emit_val(fv);
                    let off = ((i + 1) * 8) as i32;
                    if IrType::slot_type(fty) == IrType::F64 {
                        self.body.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    } else {
                        self.body.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    }
                }
                IrExpr::LocalGet(ptr)
            }
            GenVal::OptionNone => {
                let ptr = self.alloc_local(IrType::I64);
                self.body.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(8)],
                    },
                });
                self.body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ptr),
                    offset: 0,
                    value: IrExpr::ConstI64(1),
                });
                IrExpr::LocalGet(ptr)
            }
            GenVal::OptionSome(ty, inner) | GenVal::ResultOk(ty, inner) => {
                self.emit_tagged_1(0, ty, inner)
            }
            GenVal::ResultErr(ty, inner) => self.emit_tagged_1(1, ty, inner),
            GenVal::List(elem_ty, items) => {
                let cap = items.len().max(4) as i64;
                let hdr = self.alloc_local(IrType::I64);
                let data = self.alloc_local(IrType::I64);
                self.body.push(IrStmt::SetLocal {
                    local: hdr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(24)],
                    },
                });
                self.body.push(IrStmt::SetLocal {
                    local: data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(cap * 8)],
                    },
                });
                self.body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 0,
                    value: IrExpr::ConstI64(items.len() as i64),
                });
                self.body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 8,
                    value: IrExpr::ConstI64(cap),
                });
                self.body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 16,
                    value: IrExpr::LocalGet(data),
                });
                for (i, it) in items.iter().enumerate() {
                    let v = self.emit_val(it);
                    let off = (i * 8) as i32;
                    if IrType::slot_type(elem_ty) == IrType::F64 {
                        self.body.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(data),
                            offset: off,
                            value: v,
                        });
                    } else {
                        self.body.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(data),
                            offset: off,
                            value: v,
                        });
                    }
                }
                IrExpr::LocalGet(hdr)
            }
            GenVal::Set(elem_ty, items) => {
                let cap = items.len().max(8) as i64;
                let hdr = self.alloc_local(IrType::I64);
                let kp = self.alloc_local(IrType::I64);
                let vp = self.alloc_local(IrType::I64);
                self.body.push(IrStmt::SetLocal {
                    local: hdr,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(32)] },
                });
                self.body.push(IrStmt::SetLocal {
                    local: kp,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(cap * 8)] },
                });
                self.body.push(IrStmt::SetLocal {
                    local: vp,
                    value: IrExpr::Builtin { op: BuiltinOp::Alloc, args: vec![IrExpr::ConstI64(cap * 8)] },
                });
                self.body.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(hdr), offset: 0, value: IrExpr::ConstI64(items.len() as i64) });
                self.body.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(hdr), offset: 8, value: IrExpr::ConstI64(cap) });
                self.body.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(hdr), offset: 16, value: IrExpr::LocalGet(kp) });
                self.body.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(hdr), offset: 24, value: IrExpr::LocalGet(vp) });
                for (i, it) in items.iter().enumerate() {
                    let v = self.emit_val(it);
                    let off = (i * 8) as i32;
                    if IrType::slot_type(elem_ty) == IrType::F64 {
                        self.body.push(IrStmt::StoreF64 { ptr: IrExpr::LocalGet(kp), offset: off, value: v });
                    } else {
                        self.body.push(IrStmt::StoreI64 { ptr: IrExpr::LocalGet(kp), offset: off, value: v });
                    }
                }
                IrExpr::LocalGet(hdr)
            }
            GenVal::Tuple(elems) => {
                let ptr = self.alloc_local(IrType::I64);
                let sz = (elems.len().max(1) * 8) as i64;
                self.body.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(sz)],
                    },
                });
                for (i, (fty, fv)) in elems.iter().enumerate() {
                    let v = self.emit_val(fv);
                    let off = (i * 8) as i32;
                    if IrType::slot_type(fty) == IrType::F64 {
                        self.body.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    } else {
                        self.body.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr),
                            offset: off,
                            value: v,
                        });
                    }
                }
                IrExpr::LocalGet(ptr)
            }
        }
    }

    fn emit_tagged_1(&mut self, tag: i64, ty: &Ty, inner: &GenVal) -> IrExpr {
        let ptr = self.alloc_local(IrType::I64);
        let v = self.emit_val(inner);
        self.body.push(IrStmt::SetLocal {
            local: ptr,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(16)],
            },
        });
        self.body.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(ptr),
            offset: 0,
            value: IrExpr::ConstI64(tag),
        });
        if IrType::slot_type(ty) == IrType::F64 {
            self.body.push(IrStmt::StoreF64 {
                ptr: IrExpr::LocalGet(ptr),
                offset: 8,
                value: v,
            });
        } else {
            self.body.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ptr),
                offset: 8,
                value: v,
            });
        }
        IrExpr::LocalGet(ptr)
    }
}

/// Automatically fuzz all contracted `[pure]` functions in `program`.
pub fn fuzz_contracts(
    program: &Program,
    checked: &CheckedProgram,
    base_ir: &IrModule,
    config: &FuzzConfig,
) -> Result<FuzzSuiteReport, String> {
    let mut rng = Rng::new(config.seed);
    let mut harness = base_ir.clone();
    let mut fn_plans: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut all_entries: Vec<String> = Vec::new();

    for item in &program.items {
        let Item::Fn(f) = item else { continue };
        if !f.type_params.is_empty() || !f.effects.is_pure() || f.contracts.is_empty() {
            continue;
        }
        let Some(sig) = checked.functions.get(&f.name) else {
            continue;
        };
        if !sig
            .params
            .iter()
            .all(|(_, pty)| is_fuzzable(pty, checked, 0))
        {
            continue;
        }
        let Some(target_ir_fn) = base_ir.functions.iter().find(|irf| irf.name == f.name) else {
            continue;
        };
        let target_fn_id = target_ir_fn.id;
        let target_ret_ty = target_ir_fn.ret_ty;

        let mut cases_meta = Vec::with_capacity(config.cases_per_fn);
        for case_idx in 0..config.cases_per_fn {
            let mut gen_args = Vec::with_capacity(sig.params.len());
            let mut pretty_parts = Vec::with_capacity(sig.params.len());
            for (pname, pty) in &sig.params {
                let val = gen_value(pty, checked, &mut rng, case_idx, 0);
                pretty_parts.push(format!("{pname} = {}", val.pretty()));
                gen_args.push(val);
            }

            let export_name = format!("__ia_fuzz_{}_{case_idx}", f.name);
            let mut wb = WrapperBuilder::new(&mut harness.strings);
            let ir_args: Vec<IrExpr> = gen_args.iter().map(|v| wb.emit_val(v)).collect();
            wb.body.push(IrStmt::Expr(IrExpr::Call {
                fn_id: target_fn_id,
                args: ir_args,
                ret_ty: target_ret_ty,
            }));
            wb.body.push(IrStmt::Return(None));

            let new_fn_id = FnId(harness.functions.len() as u32);
            harness.functions.push(IrFunction {
                id: new_fn_id,
                name: export_name.clone(),
                exported: true,
                params: vec![],
                locals: wb.locals,
                stack_slots: Vec::new(),
                source_file: String::new(),
                source_line: 0,
                source_col: 0,
                ret_ty: IrType::Void,
                body: wb.body,
            });

            cases_meta.push((export_name.clone(), pretty_parts.join(", ")));
            all_entries.push(export_name);
        }

        fn_plans.push((f.name.clone(), cases_meta));
    }

    if all_entries.is_empty() {
        return Ok(FuzzSuiteReport {
            ok: true,
            seed: config.seed,
            functions_fuzzed: 0,
            total_passed: 0,
            total_rejected: 0,
            total_failed: 0,
            functions: vec![],
        });
    }

    let outcomes = match config.target {
        FuzzTarget::Wasm => run_batch(&harness, &all_entries, Target::Wasm)?,
        FuzzTarget::Native => run_batch(&harness, &all_entries, Target::Native)?,
        FuzzTarget::Both => run_parity_batch(&harness, &all_entries)?,
    };

    let mut cursor = 0usize;
    let mut total_passed = 0usize;
    let mut total_rejected = 0usize;
    let mut total_failed = 0usize;
    let mut fn_reports = Vec::with_capacity(fn_plans.len());

    for (fn_name, cases) in fn_plans {
        let mut passed = 0usize;
        let mut rejected = 0usize;
        let mut counterexample: Option<FuzzCounterexample> = None;

        for (case_idx, (_, args_pretty)) in cases.iter().enumerate() {
            let outcome = &outcomes[cursor];
            cursor += 1;
            match &outcome.trap {
                None => {
                    passed += 1;
                }
                Some(msg) if msg.starts_with("precondition failed in ") => {
                    rejected += 1;
                }
                Some(msg) => {
                    if counterexample.is_none() {
                        counterexample = Some(FuzzCounterexample {
                            args: args_pretty.clone(),
                            error: msg.clone(),
                            seed: config.seed,
                            case_index: case_idx,
                        });
                    }
                }
            }
        }

        let ok = counterexample.is_none();
        total_passed += passed;
        total_rejected += rejected;
        if !ok {
            total_failed += 1;
        }
        fn_reports.push(FuzzFnReport {
            fn_name,
            ok,
            generated: cases.len(),
            passed,
            precondition_rejected: rejected,
            counterexample,
        });
    }

    Ok(FuzzSuiteReport {
        ok: total_failed == 0,
        seed: config.seed,
        functions_fuzzed: fn_reports.len(),
        total_passed,
        total_rejected,
        total_failed,
        functions: fn_reports,
    })
}
