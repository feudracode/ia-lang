//! Backend-agnostic Structured Typed IR (`TypedIR`) shared by the WASM and Cranelift backends.
//!
//! Every runtime value in IA v0.1 fits in a uniform 64-bit slot (`I64` or `F64`):
//! - Scalars (`i64`, `u64`, `bool`) use `I64`; floats (`f64`) use `F64`.
//! - Strings (`str`) are pointers (`I64`) to `{ len: i64, bytes: [u8; len] }`.
//! - Structs are heap allocations of `8 * num_fields` bytes with field `i` at offset `8 * i`.
//! - Enums / `Option` / `Result` store `tag: i64` at offset `0` and payload field `i` at `8 * (i + 1)`.
//!   For `Option` and `Result`, `tag == 0` always denotes success (`some`/`ok`) and `tag == 1` denotes `none`/`err`.

pub mod async_ir;
mod map_index;
mod methods_v4;
pub mod opt;
pub mod stdlib_ir;
pub mod stdlib_v4;
pub mod verify;

use ia_ast::*;
use ia_diagnostics::Span;
use ia_typeck::{CheckedProgram, Ty};
use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FnId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StrId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IrType {
    I64,
    F64,
    Void,
}

impl IrType {
    pub fn from_ty(ty: &Ty) -> Self {
        match ty {
            Ty::F64 => IrType::F64,
            Ty::Unit => IrType::Void,
            _ => IrType::I64,
        }
    }

    pub fn slot_type(ty: &Ty) -> Self {
        match ty {
            Ty::F64 => IrType::F64,
            _ => IrType::I64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrBinOp {
    I64Add,
    I64Sub,
    I64Mul,
    I64SDiv,
    I64UDiv,
    I64SRem,
    I64URem,
    I64Eq,
    I64Ne,
    I64SLt,
    I64SLe,
    I64SGt,
    I64SGe,
    I64ULt,
    I64ULe,
    I64UGt,
    I64UGe,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    ShrS,
    ShrU,
    F64Add,
    F64Sub,
    F64Mul,
    F64Div,
    F64Eq,
    F64Ne,
    F64Lt,
    F64Le,
    F64Gt,
    F64Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinOp {
    PrintI64,
    PrintU64,
    PrintF64,
    PrintBool,
    PrintStr,
    PrintNewline,
    Alloc,
    Free,
    IsLivePtr,
    HeapLiveAllocs,
    HeapLiveBytes,
    LoadI64(i32),
    LoadF64(i32),
    LoadI32(i32),
    LoadU32(i32),
    LoadI16(i32),
    LoadU16(i32),
    LoadI8(i32),
    LoadF32(i32),
    LoadU8,
    StrEq,
    StrLen,
    AbsI64,
    MinI64,
    MaxI64,
    F64ToStr,
    I64ToF64,
    F64ToI64,
    FsRead,
    FsWrite,
    FsExists,
    FsRemove,
    FsListDir,
    NetHttpGet,
    NetHttpPost,
    NetHttpPut,
    NetHttpPatch,
    NetHttpDelete,
    NetHttpRequest,
    HttpListen,
    HttpLocalPort,
    HttpAccept,
    HttpReqMethod,
    HttpReqPath,
    HttpReqBody,
    HttpReqHeader,
    HttpReqQuery,
    HttpReqQueryParam,
    HttpRespond,
    HttpRespondHeaders,
    HttpClose,
    WsConnect,
    WsSend,
    WsRecv,
    WsClose,
    HttpUpgradeWs,
    DbOpen,
    DbExec,
    DbExecParams,
    DbQuery,
    DbQueryParams,
    DbClose,
    StorageSet,
    StorageGet,
    StorageRemove,
    EnvGet,
    ArgsLen,
    ArgsGet,
    ClockMs,
    TimeLocalOffsetMin,
    SleepMs,
    // Symbolic stack trace frames
    TracePush,
    TracePop,
    // Concurrency (real OS threads & Mutex+Condvar channels on Cranelift; cooperative on WASM)
    ThreadSpawn,
    ThreadJoin,
    ThreadJoinF64,
    ThreadIsDone,
    ThreadFree,
    ChanNew,
    ChanSend,
    ChanSendF64,
    ChanRecv,
    ChanRecvF64,
    ChanTryRecv,
    ChanTryRecvF64,
    ChanLen,
    ChanClose,
    ChanIsClosed,
    ChanFree,
}

#[derive(Debug, Clone)]
pub enum IrExpr {
    ConstI64(i64),
    ConstF64(f64),
    StrConst(StrId),
    LocalGet(LocalId),
    /// Address of a function-local stack slot (`IrFunction::stack_slots[idx]`), zero heap cost.
    StackAddr(u32),
    BinOp {
        op: IrBinOp,
        lhs: Box<IrExpr>,
        rhs: Box<IrExpr>,
    },
    NegI64(Box<IrExpr>),
    NegF64(Box<IrExpr>),
    BoolNot(Box<IrExpr>),
    Call {
        fn_id: FnId,
        args: Vec<IrExpr>,
        ret_ty: IrType,
    },
    CallIndirect {
        fn_idx: Box<IrExpr>,
        args: Vec<IrExpr>,
        param_tys: Vec<IrType>,
        ret_ty: IrType,
    },
    CallExtern {
        extern_id: u32,
        args: Vec<IrExpr>,
        ret_ty: IrType,
    },
    Builtin {
        op: BuiltinOp,
        args: Vec<IrExpr>,
    },
}

#[derive(Debug, Clone)]
pub enum IrStmt {
    SetLocal {
        local: LocalId,
        value: IrExpr,
    },
    StoreI64 {
        ptr: IrExpr,
        offset: i32,
        value: IrExpr,
    },
    StoreF64 {
        ptr: IrExpr,
        offset: i32,
        value: IrExpr,
    },
    StoreI32 {
        ptr: IrExpr,
        offset: i32,
        value: IrExpr,
    },
    StoreI16 {
        ptr: IrExpr,
        offset: i32,
        value: IrExpr,
    },
    StoreF32 {
        ptr: IrExpr,
        offset: i32,
        value: IrExpr,
    },
    StoreU8 {
        ptr: IrExpr,
        value: IrExpr,
    },
    MemCopy {
        dst: IrExpr,
        src: IrExpr,
        len: IrExpr,
    },
    Expr(IrExpr),
    If {
        cond: IrExpr,
        then_body: Vec<IrStmt>,
        else_body: Vec<IrStmt>,
    },
    /// Infinite loop exited explicitly by `Break` and restarted by `Continue`.
    Loop(Vec<IrStmt>),
    Break,
    Continue,
    Return(Option<IrExpr>),
    TrapIfFalse {
        cond: IrExpr,
        msg: StrId,
    },
}

#[derive(Debug, Clone)]
pub struct IrLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: IrType,
}

#[derive(Debug, Clone)]
pub struct IrFunction {
    pub id: FnId,
    pub name: String,
    pub exported: bool,
    pub params: Vec<IrLocal>,
    pub locals: Vec<IrLocal>,
    pub stack_slots: Vec<u32>,
    pub source_file: String,
    pub source_line: usize,
    pub source_col: usize,
    pub ret_ty: IrType,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone)]
pub struct IrTestEntry {
    pub display_name: String,
    pub export_name: String,
    pub fn_id: FnId,
}

#[derive(Debug, Clone)]
pub struct IrExternFn {
    pub id: u32,
    pub name: String,
    pub link_name: String,
    pub params: Vec<IrType>,
    pub ret_ty: IrType,
}

#[derive(Debug, Clone)]
pub struct IrModule {
    pub strings: Vec<String>,
    pub functions: Vec<IrFunction>,
    pub tests: Vec<IrTestEntry>,
    pub fn_table: Vec<FnId>,
    pub extern_fns: Vec<IrExternFn>,
    pub main_fn: Option<FnId>,
    pub has_mvu: bool,
    pub opt_stats: opt::OptStats,
}

impl fmt::Display for IrModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "; IA TypedIR Module ({} strings, {} functions, {} externs, {} indirect table entries; opt: inlined={}, stack_allocs={}, bce={}, reclaimed={}, dce={})",
            self.strings.len(),
            self.functions.len(),
            self.extern_fns.len(),
            self.fn_table.len(),
            self.opt_stats.inlined_calls,
            self.opt_stats.stack_promoted_allocs,
            self.opt_stats.eliminated_bounds_checks,
            self.opt_stats.reclaimed_heap_temps,
            self.opt_stats.dead_fns_removed,
        )?;
        for (i, s) in self.strings.iter().enumerate() {
            writeln!(f, "  str#{i} = {:?}", s)?;
        }
        for ext in &self.extern_fns {
            writeln!(
                f,
                "  extern #{} {} (\"{}\") -> {:?}",
                ext.id, ext.name, ext.link_name, ext.ret_ty
            )?;
        }
        for func in &self.functions {
            let exp = if func.exported { "export " } else { "" };
            let ps: Vec<String> = func
                .params
                .iter()
                .map(|p| format!("%{}: {:?}", p.id.0, p.ty))
                .collect();
            writeln!(
                f,
                "\n{exp}fn #{} {}({}) -> {:?} {{",
                func.id.0,
                func.name,
                ps.join(", "),
                func.ret_ty
            )?;
            for stmt in &func.body {
                writeln!(f, "  {stmt:?}")?;
            }
            writeln!(f, "}}")?;
        }
        Ok(())
    }
}

pub fn lower(program: &Program, checked: &CheckedProgram) -> IrModule {
    let mut lowerer = Lowerer::new(checked);
    lowerer.lower_program(program);
    let mut module = IrModule {
        strings: lowerer.strings,
        functions: lowerer.functions,
        tests: lowerer.tests,
        fn_table: lowerer.fn_table,
        extern_fns: lowerer.extern_fns,
        main_fn: lowerer.main_fn,
        has_mvu: lowerer.has_mvu,
        opt_stats: opt::OptStats::default(),
    };
    // `IA_NO_OPT=1` skips the optimizer: bisect miscompiles against the unoptimized IR.
    if std::env::var_os("IA_NO_OPT").is_none() {
        opt::optimize(&mut module);
    }
    module
}

#[derive(Debug, Clone, Copy)]
enum DropAction {
    UserDrop(FnId),
    FreeBuffer,
    FreeArena,
    FreeList,
    FreeMap,
    FreeChannel,
    FreeTask,
    FreeFlat,
    /// Free the owned `str` stored at this byte offset of the struct (the struct itself
    /// is released by the `FreeFlat` registered just before it).
    FreeStrField(i32),
}

struct Lowerer<'a> {
    checked: &'a CheckedProgram,
    /// Per plain user fn: which params are only read (never stored, returned or reassigned),
    /// so a caller may free a fresh temporary it passes there once the call returns.
    borrowed_params: HashMap<String, Vec<bool>>,
    /// Plain user fns returning `str` whose every result is a fresh allocation (callers own it).
    fresh_ret_fns: std::collections::HashSet<String>,
    /// While lowering a method on a fresh `Option`/`Result` receiver: (receiver span, temp).
    overrides: Vec<((usize, usize), LocalId)>,
    strings: Vec<String>,
    string_map: HashMap<String, StrId>,
    fn_ids: HashMap<String, FnId>,
    extern_ids: HashMap<String, u32>,
    extern_fns: Vec<IrExternFn>,
    fn_table: Vec<FnId>,
    trampolines: HashMap<String, i64>,
    stdlib_helpers: HashMap<String, FnId>,
    functions: Vec<IrFunction>,
    extra_functions: Vec<IrFunction>,
    next_fn_id: u32,
    closure_counter: u32,
    tests: Vec<IrTestEntry>,
    main_fn: Option<FnId>,
    has_mvu: bool,
}

struct FnBuilder<'a, 'b> {
    lowerer: &'a mut Lowerer<'b>,
    fn_name: String,
    locals: Vec<IrLocal>,
    scopes: Vec<HashMap<String, (LocalId, Ty)>>,
    scope_drops: Vec<Vec<(String, LocalId, DropAction)>>,
    loop_scope_depths: Vec<usize>,
    next_local: u32,
    ret_ty: Ty,
    ensures: Vec<(Option<String>, Expr)>,
    in_ensures: bool,
}

impl<'a> Lowerer<'a> {
    fn new(checked: &'a CheckedProgram) -> Self {
        Self {
            checked,
            borrowed_params: HashMap::new(),
            fresh_ret_fns: std::collections::HashSet::new(),
            overrides: Vec::new(),
            strings: Vec::new(),
            string_map: HashMap::new(),
            fn_ids: HashMap::new(),
            extern_ids: HashMap::new(),
            extern_fns: Vec::new(),
            fn_table: Vec::new(),
            trampolines: HashMap::new(),
            stdlib_helpers: HashMap::new(),
            functions: Vec::new(),
            extra_functions: Vec::new(),
            next_fn_id: 0,
            closure_counter: 0,
            tests: Vec::new(),
            main_fn: None,
            has_mvu: false,
        }
    }

    fn alloc_extra_fn_id(&mut self) -> FnId {
        let id = FnId(self.next_fn_id);
        self.next_fn_id += 1;
        id
    }

    fn register_fn_table(&mut self, fid: FnId) -> i64 {
        if let Some(pos) = self.fn_table.iter().position(|x| *x == fid) {
            return pos as i64;
        }
        let idx = self.fn_table.len() as i64;
        self.fn_table.push(fid);
        idx
    }

    fn intern_str(&mut self, s: &str) -> StrId {
        if let Some(&id) = self.string_map.get(s) {
            return id;
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_string());
        self.string_map.insert(s.to_string(), id);
        id
    }

    fn impl_target_name(te: &TypeExpr) -> Option<String> {
        match &te.kind {
            TypeExprKind::Named(n) => Some(n.clone()),
            TypeExprKind::Generic { name, args } => {
                let segs: Vec<String> = args
                    .iter()
                    .map(|a| match &a.kind {
                        TypeExprKind::Named(n) => match n.as_str() {
                            "i8" | "i16" | "i32" | "i64" | "int" => "i64".into(),
                            "u8" | "u16" | "u32" | "u64" => "u64".into(),
                            "f32" | "f64" | "float" => "f64".into(),
                            other => other.into(),
                        },
                        TypeExprKind::Unit => "unit".into(),
                        _ => Self::impl_target_name(a).unwrap_or_else(|| "unknown".into()),
                    })
                    .collect();
                Some(format!("{name}__{}", segs.join("__")))
            }
            _ => None,
        }
    }

    /// `value` always evaluates to a newly allocated string (or a static one, which `Free`
    /// ignores) that nothing else references, so its owner may free it.
    fn fresh_str_expr(&self, cx: &EscCx, value: &Expr) -> bool {
        match &value.kind {
            ExprKind::FormatStr(parts) => {
                // Mirrors the FormatStr lowering: 2+ segments means at least one fresh concat.
                let mut segs = 0;
                let mut first_owned = false;
                for p in parts {
                    match p {
                        FormatPart::Literal(s) if s.is_empty() && segs > 0 => continue,
                        FormatPart::Literal(_) => {}
                        FormatPart::Expr(e) => {
                            first_owned |= segs == 0 && !matches!(cx.ty(e), Some(Ty::Str | Ty::Html));
                        }
                    }
                    segs += 1;
                }
                segs >= 2 || first_owned
            }
            ExprKind::Binary { op: BinOp::Add, .. } => true,
            // Callers only ask in a struct-typed context: a literal is a fresh flat block.
            ExprKind::StructLit { .. } => true,
            // `[a, b]` and `xs.map(f)` / `xs.filter(p)` build a new list nobody else references.
            ExprKind::ListLit(_) => true,
            ExprKind::Call { callee, .. } if matches!(cx.ty(value), Some(Ty::List(_))) => matches!(
                &callee.kind,
                ExprKind::Field { target, field }
                    if matches!(field.as_str(), "map" | "filter")
                        && matches!(cx.ty(target), Some(Ty::List(_)))
            ),
            // Option/Result constructors and producers allocate a new tagged wrapper.
            ExprKind::Some(_) | ExprKind::None | ExprKind::Ok(_) | ExprKind::Err(_) => true,
            ExprKind::Call { callee, .. }
                if matches!(cx.ty(value), Some(Ty::Option(_) | Ty::Result(..))) =>
            {
                match &callee.kind {
                    ExprKind::Ident(n) => {
                        is_fresh_wrapper_builtin(n) && !self.fn_ids.contains_key(n)
                    }
                    ExprKind::Field { target, field } => {
                        matches!(
                            cx.ty(target),
                            Some(Ty::List(_) | Ty::Map(..) | Ty::Str | Ty::Option(_) | Ty::Result(..))
                        ) && is_fresh_wrapper_method(field)
                    }
                    _ => false,
                }
            }
            ExprKind::Call { callee, .. } => match &callee.kind {
                ExprKind::Ident(n) => {
                    self.fresh_ret_fns.contains(n)
                        || (matches!(n.as_str(), "i64_to_str" | "u64_to_str" | "f64_to_str" | "str_concat")
                            && !self.fn_ids.contains_key(n))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The body's tail is a fresh string, directly or through an immutable local bound to one.
    fn tail_is_fresh(&self, f: &FnDecl) -> bool {
        let cx = EscCx {
            fn_types: self.checked.fn_expr_types.get(&f.name),
            global_types: &self.checked.expr_types,
            borrowed: Some(&self.borrowed_params),
        };
        let Some(tail) = f.body.tail_expr.as_deref() else {
            return false;
        };
        if let ExprKind::Ident(x) = &tail.kind {
            return f.body.stmts.iter().rev().find_map(|st| match &st.kind {
                StmtKind::Let { is_mut, name, value, .. } if name == x => {
                    Some(!is_mut && self.fresh_str_expr(&cx, value))
                }
                _ => None,
            }) == Some(true);
        }
        self.fresh_str_expr(&cx, tail)
    }

    fn lower_program(&mut self, program: &Program) {
        let checked = self.checked;
        // Fixpoint: a param passed only to read-only params of other fns is read-only too.
        // Each round only uses flags proven by the previous one, so recursion stays escaping.
        loop {
            let mut next: HashMap<String, Vec<bool>> = HashMap::new();
            for item in &program.items {
                // Async fns keep their params in a heap frame past the call: never borrowed.
                if let Item::Fn(f) = item
                    && f.type_params.is_empty()
                    && !f.is_async
                {
                    let cx = EscCx {
                        fn_types: checked.fn_expr_types.get(&f.name),
                        global_types: &checked.expr_types,
                        borrowed: Some(&self.borrowed_params),
                    };
                    let borrowed = f
                        .params
                        .iter()
                        .map(|p| !local_escapes_block(&cx, &p.name, &f.body))
                        .collect();
                    next.insert(f.name.clone(), borrowed);
                }
            }
            if next == self.borrowed_params {
                break;
            }
            self.borrowed_params = next;
        }
        // Fixpoint: `fn a() -> str { b() }` is fresh once `b` is.
        let mut changed = true;
        while changed {
            changed = false;
            for item in &program.items {
                if let Item::Fn(f) = item
                    && f.type_params.is_empty()
                    && !f.is_async
                    && !self.fresh_ret_fns.contains(&f.name)
                    && checked.functions.get(&f.name).is_some_and(|sig| match &sig.ret {
                        Ty::Str => true,
                        Ty::Struct(s) => !checked.drop_types.contains(s),
                        _ => false,
                    })
                    // shortcut: Debug-text scan for early `return`s (conservative); use an AST visitor if more passes need one.
                    && !format!("{:?}", f.body).contains("Return(")
                    && self.tail_is_fresh(f)
                {
                    self.fresh_ret_fns.insert(f.name.clone());
                    changed = true;
                }
            }
        }

        // 0. Collect extern "C" functions
        for item in &program.items {
            if let Item::ExternFn(ef) = item {
                let id = self.extern_fns.len() as u32;
                let sig = &self.checked.extern_fns[&ef.name];
                self.extern_ids.insert(ef.name.clone(), id);
                self.extern_fns.push(IrExternFn {
                    id,
                    name: ef.name.clone(),
                    link_name: ef.link_name.clone(),
                    params: sig.params.iter().map(|(_, t)| IrType::slot_type(t)).collect(),
                    ret_ty: IrType::from_ty(&sig.ret),
                });
            }
        }

        // 1. Pre-assign FnIds to concrete user functions, concrete impl methods,
        // monomorphized generic functions, and tests in exact lowering order.
        let mut next_id = 0u32;
        let mut concrete_impl_methods: Vec<FnDecl> = Vec::new();
        for item in &program.items {
            match item {
                Item::Fn(f) if f.type_params.is_empty() => {
                    let fid = FnId(next_id);
                    next_id += 1;
                    self.fn_ids.insert(f.name.clone(), fid);
                    if f.name == "main" {
                        self.main_fn = Some(fid);
                    }
                }
                Item::Impl(imp) if imp.type_params.is_empty() => {
                    if let Some(target_name) = Self::impl_target_name(&imp.target_type) {
                        for m in &imp.methods {
                            let full_name = format!("{target_name}__{}", m.name);
                            if !self.fn_ids.contains_key(&full_name) {
                                let fid = FnId(next_id);
                                next_id += 1;
                                self.fn_ids.insert(full_name.clone(), fid);
                                let mut renamed = m.clone();
                                renamed.name = full_name;
                                concrete_impl_methods.push(renamed);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let mono_fns: Vec<FnDecl> = self
            .checked
            .monomorphized_fns
            .iter()
            .filter(|mf| !self.fn_ids.contains_key(&mf.name) && self.checked.functions.contains_key(&mf.name))
            .cloned()
            .collect();
        for mf in &mono_fns {
            let fid = FnId(next_id);
            next_id += 1;
            self.fn_ids.insert(mf.name.clone(), fid);
        }

        // Pre-assign FnIds for @derive(Show) and @derive(Json) methods
        let mut derived_show_structs: Vec<String> = self.checked.derived_show.iter().cloned().collect();
        derived_show_structs.sort();
        for sname in &derived_show_structs {
            let fn_name = format!("{sname}__to_str");
            self.fn_ids.entry(fn_name).or_insert_with(|| {
                let fid = FnId(next_id);
                next_id += 1;
                fid
            });
        }
        let mut derived_json_structs: Vec<String> = self.checked.derived_json.iter().cloned().collect();
        derived_json_structs.sort();
        for sname in &derived_json_structs {
            for suffix in ["__to_json", "__from_json"] {
                let fn_name = format!("{sname}{suffix}");
                self.fn_ids.entry(fn_name).or_insert_with(|| {
                    let fid = FnId(next_id);
                    next_id += 1;
                    fid
                });
            }
        }

        let mut test_entries = Vec::new();
        for (idx, item) in program.items.iter().enumerate() {
            if let Item::Test(t) = item {
                let fid = FnId(next_id);
                next_id += 1;
                let export_name = format!("__ia_test_{}", test_entries.len());
                test_entries.push((idx, t.name.clone(), export_name, fid));
            }
        }
        self.next_fn_id = next_id;

        // 2. Lower concrete top-level functions
        for item in &program.items {
            if let Item::Fn(f) = item
                && f.type_params.is_empty()
            {
                let ir_fn = self.lower_fn(f);
                self.functions.push(ir_fn);
            }
        }

        // 3. Lower concrete impl methods
        for m in &concrete_impl_methods {
            let ir_fn = self.lower_fn(m);
            self.functions.push(ir_fn);
        }

        // 4. Lower monomorphized generic functions & default trait methods
        for mf in &mono_fns {
            if self.checked.functions.contains_key(&mf.name) {
                let ir_fn = self.lower_fn(mf);
                self.functions.push(ir_fn);
            }
        }

        // 4b. Synthesize @derive(Show) and @derive(Json) implementations
        for sname in &derived_show_structs {
            if let Some(&fid) = self.fn_ids.get(&format!("{sname}__to_str"))
                && let Some(def) = self.checked.structs.get(sname).cloned()
            {
                let self_loc = LocalId(0);
                let mut fb = FnBuilder {
                    lowerer: self,
                    fn_name: format!("{sname}__to_str"),
                    locals: Vec::new(),
                    scopes: vec![HashMap::new()],
                    scope_drops: vec![Vec::new()],
                    loop_scope_depths: Vec::new(),
                    next_local: 1,
                    ret_ty: Ty::Str,
                    ensures: Vec::new(),
                    in_ensures: false,
                };
                let mut body = Vec::new();
                let res = fb.emit_derive_to_str(sname, self_loc, &def.fields, &mut body);
                body.push(IrStmt::Return(Some(res)));
                let ir_fn = IrFunction {
                    id: fid,
                    name: format!("{sname}__to_str"),
                    exported: false,
                    params: vec![IrLocal {
                        id: self_loc,
                        name: "self".into(),
                        ty: IrType::I64,
                    }],
                    locals: fb.locals,
                    stack_slots: Vec::new(),
                    source_file: String::new(),
                    source_line: 0,
                    source_col: 0,
                    ret_ty: IrType::I64,
                    body,
                };
                self.functions.push(ir_fn);
            }
        }
        for sname in &derived_json_structs {
            if let Some(&fid) = self.fn_ids.get(&format!("{sname}__to_json"))
                && let Some(def) = self.checked.structs.get(sname).cloned()
            {
                let self_loc = LocalId(0);
                let mut fb = FnBuilder {
                    lowerer: self,
                    fn_name: format!("{sname}__to_json"),
                    locals: Vec::new(),
                    scopes: vec![HashMap::new()],
                    scope_drops: vec![Vec::new()],
                    loop_scope_depths: Vec::new(),
                    next_local: 1,
                    ret_ty: Ty::Str,
                    ensures: Vec::new(),
                    in_ensures: false,
                };
                let mut body = Vec::new();
                let res = fb.emit_derive_to_json(self_loc, &def.fields, &mut body);
                body.push(IrStmt::Return(Some(res)));
                let ir_fn = IrFunction {
                    id: fid,
                    name: format!("{sname}__to_json"),
                    exported: false,
                    params: vec![IrLocal {
                        id: self_loc,
                        name: "self".into(),
                        ty: IrType::I64,
                    }],
                    locals: fb.locals,
                    stack_slots: Vec::new(),
                    source_file: String::new(),
                    source_line: 0,
                    source_col: 0,
                    ret_ty: IrType::I64,
                    body,
                };
                self.functions.push(ir_fn);
            }
            if let Some(&fid) = self.fn_ids.get(&format!("{sname}__from_json"))
                && let Some(def) = self.checked.structs.get(sname).cloned()
            {
                let raw_loc = LocalId(0);
                let mut fb = FnBuilder {
                    lowerer: self,
                    fn_name: format!("{sname}__from_json"),
                    locals: Vec::new(),
                    scopes: vec![HashMap::new()],
                    scope_drops: vec![Vec::new()],
                    loop_scope_depths: Vec::new(),
                    next_local: 1,
                    ret_ty: Ty::Result(Box::new(Ty::Struct(sname.clone())), Box::new(Ty::Str)),
                    ensures: Vec::new(),
                    in_ensures: false,
                };
                let mut body = Vec::new();
                let res = fb.emit_derive_from_json(raw_loc, &def.fields, &mut body);
                body.push(IrStmt::Return(Some(res)));
                let ir_fn = IrFunction {
                    id: fid,
                    name: format!("{sname}__from_json"),
                    exported: false,
                    params: vec![IrLocal {
                        id: raw_loc,
                        name: "raw".into(),
                        ty: IrType::I64,
                    }],
                    locals: fb.locals,
                    stack_slots: Vec::new(),
                    source_file: String::new(),
                    source_line: 0,
                    source_col: 0,
                    ret_ty: IrType::I64,
                    body,
                };
                self.functions.push(ir_fn);
            }
        }

        // 5. Lower all tests
        for (item_idx, display_name, export_name, fid) in test_entries {
            if let Item::Test(t) = &program.items[item_idx] {
                let ir_fn = self.lower_test(t, &export_name, fid);
                self.functions.push(ir_fn);
                self.tests.push(IrTestEntry {
                    display_name,
                    export_name,
                    fn_id: fid,
                });
            }
        }

        // 6. Append dynamically synthesized closures & function trampolines and ensure dense `FnId` order
        let extras = std::mem::take(&mut self.extra_functions);
        self.functions.extend(extras);
        self.functions.sort_by_key(|f| f.id.0);

        // 7. Synthesize Elm/MVU & @hot_reload bridge exports when `init`, `update`, `view` are present
        self.synthesize_mvu_bridges();
    }

    fn synthesize_mvu_bridges(&mut self) {
        let (Some(&init_id), Some(&update_id), Some(&view_id)) = (
            self.fn_ids.get("init"),
            self.fn_ids.get("update"),
            self.fn_ids.get("view"),
        ) else {
            return;
        };
        let (Some(init_sig), Some(update_sig), Some(view_sig)) = (
            self.checked.functions.get("init"),
            self.checked.functions.get("update"),
            self.checked.functions.get("view"),
        ) else {
            return;
        };

        let Ty::Struct(state_name) = &init_sig.ret else {
            return;
        };
        if !init_sig.params.is_empty()
            || update_sig.params.len() != 2
            || update_sig.params[0].1 != Ty::Struct(state_name.clone())
            || update_sig.ret != Ty::Struct(state_name.clone())
            || view_sig.params.len() != 1
            || view_sig.params[0].1 != Ty::Struct(state_name.clone())
            || view_sig.ret != Ty::Html
        {
            return;
        }

        self.has_mvu = true;
        let state_name = state_name.clone();
        let event_ty = update_sig.params[1].1.clone();

        // 1. __ia_mvu_init() -> i64
        let f_init_id = FnId(self.functions.len() as u32);
        self.functions.push(IrFunction {
            id: f_init_id,
            name: "__ia_mvu_init".to_string(),
            exported: true,
            params: vec![],
            locals: vec![],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![IrStmt::Return(Some(IrExpr::Call {
                fn_id: init_id,
                args: vec![],
                ret_ty: IrType::I64,
            }))],
        });

        // 2. __ia_mvu_view(state: i64) -> i64
        let f_view_id = FnId(self.functions.len() as u32);
        self.functions.push(IrFunction {
            id: f_view_id,
            name: "__ia_mvu_view".to_string(),
            exported: true,
            params: vec![IrLocal {
                id: LocalId(0),
                name: "state".to_string(),
                ty: IrType::I64,
            }],
            locals: vec![],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![IrStmt::Return(Some(IrExpr::Call {
                fn_id: view_id,
                args: vec![IrExpr::LocalGet(LocalId(0))],
                ret_ty: IrType::I64,
            }))],
        });

        // 3. __ia_mvu_dispatch(state: i64, action: i64, arg: i64) -> i64
        let f_dispatch_id = FnId(self.functions.len() as u32);
        let mut dispatch_locals = Vec::new();
        let mut dispatch_body = Vec::new();
        match &event_ty {
            Ty::Str => {
                dispatch_body.push(IrStmt::Return(Some(IrExpr::Call {
                    fn_id: update_id,
                    args: vec![
                        IrExpr::LocalGet(LocalId(0)),
                        IrExpr::LocalGet(LocalId(1)),
                    ],
                    ret_ty: IrType::I64,
                })));
            }
            Ty::Enum(ename) => {
                if let Some(edef) = self.checked.enums.get(ename).cloned() {
                    let ev_loc = LocalId(3);
                    dispatch_locals.push(IrLocal {
                        id: ev_loc,
                        name: "__ev".to_string(),
                        ty: IrType::I64,
                    });
                    for (vidx, (vname, ftys)) in edef.variants.iter().enumerate() {
                        let sid = self.intern_str(vname);
                        let sz = ((ftys.len() + 1) * 8) as i64;
                        let mut then_body = vec![
                            IrStmt::SetLocal {
                                local: ev_loc,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::Alloc,
                                    args: vec![IrExpr::ConstI64(sz)],
                                },
                            },
                            IrStmt::StoreI64 {
                                ptr: IrExpr::LocalGet(ev_loc),
                                offset: 0,
                                value: IrExpr::ConstI64(vidx as i64),
                            },
                        ];
                        if !ftys.is_empty() {
                            // Store raw 64-bit payload slot (i64/u64/bool/ptr, or IEEE-754 bits for f64).
                            then_body.push(IrStmt::StoreI64 {
                                ptr: IrExpr::LocalGet(ev_loc),
                                offset: 8,
                                value: IrExpr::LocalGet(LocalId(2)),
                            });
                        }
                        then_body.push(IrStmt::Return(Some(IrExpr::Call {
                            fn_id: update_id,
                            args: vec![
                                IrExpr::LocalGet(LocalId(0)),
                                IrExpr::LocalGet(ev_loc),
                            ],
                            ret_ty: IrType::I64,
                        })));
                        dispatch_body.push(IrStmt::If {
                            cond: IrExpr::Builtin {
                                op: BuiltinOp::StrEq,
                                args: vec![
                                    IrExpr::LocalGet(LocalId(1)),
                                    IrExpr::StrConst(sid),
                                ],
                            },
                            then_body,
                            else_body: vec![],
                        });
                    }
                }
                dispatch_body.push(IrStmt::Return(Some(IrExpr::LocalGet(LocalId(0)))));
            }
            _ => {
                dispatch_body.push(IrStmt::Return(Some(IrExpr::LocalGet(LocalId(0)))));
            }
        }
        self.functions.push(IrFunction {
            id: f_dispatch_id,
            name: "__ia_mvu_dispatch".to_string(),
            exported: true,
            params: vec![
                IrLocal {
                    id: LocalId(0),
                    name: "state".to_string(),
                    ty: IrType::I64,
                },
                IrLocal {
                    id: LocalId(1),
                    name: "action".to_string(),
                    ty: IrType::I64,
                },
                IrLocal {
                    id: LocalId(2),
                    name: "arg".to_string(),
                    ty: IrType::I64,
                },
            ],
            locals: dispatch_locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: dispatch_body,
        });

        // 4. __ia_mvu_alloc(size: i64) -> i64
        let f_alloc_id = FnId(self.functions.len() as u32);
        self.functions.push(IrFunction {
            id: f_alloc_id,
            name: "__ia_mvu_alloc".to_string(),
            exported: true,
            params: vec![IrLocal {
                id: LocalId(0),
                name: "size".to_string(),
                ty: IrType::I64,
            }],
            locals: vec![],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![IrStmt::Return(Some(IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::LocalGet(LocalId(0))],
            }))],
        });

        // 5. __ia_mvu_alloc_str(len: i64) -> i64
        let f_alloc_str_id = FnId(self.functions.len() as u32);
        let ptr_loc = LocalId(1);
        self.functions.push(IrFunction {
            id: f_alloc_str_id,
            name: "__ia_mvu_alloc_str".to_string(),
            exported: true,
            params: vec![IrLocal {
                id: LocalId(0),
                name: "len".to_string(),
                ty: IrType::I64,
            }],
            locals: vec![IrLocal {
                id: ptr_loc,
                name: "ptr".to_string(),
                ty: IrType::I64,
            }],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![
                IrStmt::SetLocal {
                    local: ptr_loc,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(LocalId(0))),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }],
                    },
                },
                IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ptr_loc),
                    offset: 0,
                    value: IrExpr::LocalGet(LocalId(0)),
                },
                IrStmt::Return(Some(IrExpr::LocalGet(ptr_loc))),
            ],
        });

        // 6. __ia_mvu_meta() -> i64 (JSON descriptor for schema-aware hot reload)
        let meta_json = self.build_mvu_meta_json(&state_name, &event_ty);
        let meta_sid = self.intern_str(&meta_json);
        let f_meta_id = FnId(self.functions.len() as u32);
        self.functions.push(IrFunction {
            id: f_meta_id,
            name: "__ia_mvu_meta".to_string(),
            exported: true,
            params: vec![],
            locals: vec![],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![IrStmt::Return(Some(IrExpr::StrConst(meta_sid)))],
        });

        // 7. __ia_mvu_update(state: i64, event: slot) -> i64 (direct bridge for multi-arg / structured events)
        let f_update_id = FnId(self.functions.len() as u32);
        self.functions.push(IrFunction {
            id: f_update_id,
            name: "__ia_mvu_update".to_string(),
            exported: true,
            params: vec![
                IrLocal {
                    id: LocalId(0),
                    name: "state".to_string(),
                    ty: IrType::I64,
                },
                IrLocal {
                    id: LocalId(1),
                    name: "event".to_string(),
                    ty: IrType::slot_type(&event_ty),
                },
            ],
            locals: vec![],
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: IrType::I64,
            body: vec![IrStmt::Return(Some(IrExpr::Call {
                fn_id: update_id,
                args: vec![
                    IrExpr::LocalGet(LocalId(0)),
                    IrExpr::LocalGet(LocalId(1)),
                ],
                ret_ty: IrType::I64,
            }))],
        });
    }

    fn build_mvu_meta_json(&self, state_name: &str, event_ty: &Ty) -> String {
        fn esc(s: &str) -> String {
            s.replace('\\', "\\\\").replace('"', "\\\"")
        }
        fn ty_json(ty: &Ty) -> String {
            match ty {
                Ty::I64 => "\"i64\"".into(),
                Ty::U64 => "\"u64\"".into(),
                Ty::F64 => "\"f64\"".into(),
                Ty::Bool => "\"bool\"".into(),
                Ty::Str => "\"str\"".into(),
                Ty::Html => "\"Html\"".into(),
                Ty::Unit => "\"unit\"".into(),
                Ty::Struct(n) => format!("{{\"struct\":\"{}\"}}", esc(n)),
                Ty::Enum(n) => format!("{{\"enum\":\"{}\"}}", esc(n)),
                Ty::Option(t) => format!("{{\"option\":{}}}", ty_json(t)),
                Ty::Result(ok, err) => {
                    format!("{{\"result\":[{},{}]}}", ty_json(ok), ty_json(err))
                }
                Ty::List(t) => format!("{{\"list\":{}}}", ty_json(t)),
                Ty::Tuple(ts) => {
                    let parts: Vec<String> = ts.iter().map(ty_json).collect();
                    format!("{{\"tuple\":[{}]}}", parts.join(","))
                }
                _ => "\"unknown\"".into(),
            }
        }

        let hot_reload = self.checked.hot_reload_structs.contains(state_name);
        let mut struct_names: Vec<&String> = self.checked.structs.keys().collect();
        struct_names.sort();
        let structs_json: Vec<String> = struct_names
            .into_iter()
            .map(|sname| {
                let def = &self.checked.structs[sname];
                let fields: Vec<String> = def
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, (fname, fty))| {
                        format!(
                            "{{\"name\":\"{}\",\"type\":{},\"offset\":{}}}",
                            esc(fname),
                            ty_json(fty),
                            i * 8
                        )
                    })
                    .collect();
                format!("\"{}\":[{}]", esc(sname), fields.join(","))
            })
            .collect();

        let mut enum_names: Vec<&String> = self.checked.enums.keys().collect();
        enum_names.sort();
        let enums_json: Vec<String> = enum_names
            .into_iter()
            .map(|ename| {
                let def = &self.checked.enums[ename];
                let vars: Vec<String> = def
                    .variants
                    .iter()
                    .enumerate()
                    .map(|(tag, (vname, ftys))| {
                        let fs: Vec<String> = ftys.iter().map(ty_json).collect();
                        format!(
                            "{{\"name\":\"{}\",\"tag\":{},\"fields\":[{}]}}",
                            esc(vname),
                            tag,
                            fs.join(",")
                        )
                    })
                    .collect();
                format!("\"{}\":[{}]", esc(ename), vars.join(","))
            })
            .collect();

        format!(
            "{{\"state_struct\":\"{}\",\"hot_reload\":{},\"event_type\":{},\"structs\":{{{}}},\"enums\":{{{}}}}}",
            esc(state_name),
            hot_reload,
            ty_json(event_ty),
            structs_json.join(","),
            enums_json.join(",")
        )
    }

    fn lower_fn(&mut self, f: &FnDecl) -> IrFunction {
        if f.is_async {
            return self.lower_async_fn(f);
        }
        let fid = self.fn_ids[&f.name];
        let sig = self.checked.functions[&f.name].clone();

        let mut params = Vec::new();
        let mut scope = HashMap::new();
        for (i, (pname, pty)) in sig.params.iter().enumerate() {
            let lid = LocalId(i as u32);
            params.push(IrLocal {
                id: lid,
                name: pname.clone(),
                ty: IrType::slot_type(pty),
            });
            scope.insert(pname.clone(), (lid, pty.clone()));
        }

        let ensures: Vec<(Option<String>, Expr)> = f
            .contracts
            .iter()
            .filter_map(|c| match c {
                Contract::Ensures { binding, expr, .. } => Some((binding.clone(), expr.clone())),
                _ => None,
            })
            .collect();

        let mut fb = FnBuilder {
            lowerer: self,
            fn_name: f.name.clone(),
            locals: Vec::new(),
            scopes: vec![scope],
            scope_drops: vec![Vec::new()],
            loop_scope_depths: Vec::new(),
            next_local: params.len() as u32,
            ret_ty: sig.ret.clone(),
            ensures,
            in_ensures: false,
        };

        let mut body = Vec::new();

        // Emit precondition checks at function entry
        for c in &f.contracts {
            if let Contract::Requires { expr, span } = c {
                let cond = fb.lower_expr(expr, &mut body);
                let msg = fb.lowerer.intern_str(&format!(
                    "precondition failed in `{}` (line {})",
                    f.name, span.line
                ));
                body.push(IrStmt::TrapIfFalse { cond, msg });
            }
        }

        let tail_val = fb.lower_block_stmts(&f.body, &mut body);
        let moved_tail = f.body.tail_expr.as_deref().and_then(|e| match &e.kind {
            ExprKind::Ident(n) => Some(n.as_str()),
            _ => None,
        });

        if sig.ret == Ty::Unit {
            fb.emit_scope_drops_for_level(0, None, &mut body);
            if !fb.ensures.is_empty() {
                fb.emit_ensures_checks(None, &mut body);
            }
            body.push(IrStmt::Return(None));
        } else if let Some(val) = tail_val {
            fb.emit_return_with_ensures_moved(Some(val), moved_tail, &mut body);
        } else {
            fb.emit_scope_drops_for_level(0, None, &mut body);
        }

        let mut locals = fb.locals;
        let ir_ret = IrType::from_ty(&sig.ret);
        let mut next_loc = fb.next_local;

        // Symbolic stack trace frame instrumentation for functions that may trap or call
        if stmts_may_trap_or_call(&body, fid) {
            let label_sid = self.intern_str(&format!(
                "{} (line {}:{})",
                f.name, f.span.line, f.span.col
            ));
            let mut wrapped = Vec::with_capacity(body.len() + 2);
            wrapped.push(IrStmt::Expr(IrExpr::Builtin {
                op: BuiltinOp::TracePush,
                args: vec![IrExpr::StrConst(label_sid)],
            }));
            wrapped.extend(inject_trace_pop_before_returns(body, ir_ret, &mut locals, &mut next_loc));
            body = wrapped;
        }

        IrFunction {
            id: fid,
            name: f.name.clone(),
            exported: f.is_pub || f.name == "main" || (!f.contracts.is_empty() && sig.effects.is_pure()),
            params,
            locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: f.span.line,
            source_col: f.span.col,
            ret_ty: ir_ret,
            body,
        }
    }

    fn lower_test(&mut self, t: &TestDecl, export_name: &str, fid: FnId) -> IrFunction {
        let mut fb = FnBuilder {
            lowerer: self,
            fn_name: format!("test \"{}\"", t.name),
            locals: Vec::new(),
            scopes: vec![HashMap::new()],
            scope_drops: vec![Vec::new()],
            loop_scope_depths: Vec::new(),
            next_local: 0,
            ret_ty: Ty::Unit,
            ensures: Vec::new(),
            in_ensures: false,
        };
        let mut body = Vec::new();
        fb.lower_block_stmts(&t.body, &mut body);
        fb.emit_scope_drops_for_level(0, None, &mut body);
        body.push(IrStmt::Return(None));
        IrFunction {
            id: fid,
            name: export_name.to_string(),
            exported: true,
            params: Vec::new(),
            locals: fb.locals,
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: t.span.line,
            source_col: t.span.col,
            ret_ty: IrType::Void,
            body,
        }
    }
}

impl<'a, 'b> FnBuilder<'a, 'b> {
    fn alloc_local(&mut self, name: &str, ty: IrType) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        let slot_ty = if ty == IrType::Void { IrType::I64 } else { ty };
        self.locals.push(IrLocal {
            id,
            name: name.to_string(),
            ty: slot_ty,
        });
        id
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.scope_drops.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.scope_drops.pop();
    }

    fn bind_var(&mut self, name: String, id: LocalId, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, (id, ty));
        }
    }

    fn lookup_var(&self, name: &str) -> Option<(LocalId, Ty)> {
        for scope in self.scopes.iter().rev() {
            if let Some(found) = scope.get(name) {
                return Some(found.clone());
            }
        }
        None
    }

    fn expr_ty(&self, expr: &Expr) -> Ty {
        let key = (expr.span.start, expr.span.end);
        self.lowerer
            .checked
            .fn_expr_types
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.expr_types.get(&key))
            .cloned()
            .unwrap_or(Ty::I64)
    }

    fn call_resolution(&self, span: Span) -> Option<String> {
        let key = (span.start, span.end);
        self.lowerer
            .checked
            .fn_call_resolutions
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.call_resolutions.get(&key))
            .cloned()
    }

    fn nominal_resolution(&self, span: Span) -> Option<String> {
        let key = (span.start, span.end);
        self.lowerer
            .checked
            .fn_nominal_resolutions
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.nominal_resolutions.get(&key))
            .cloned()
    }

    fn closure_captures(&self, span: Span) -> Vec<(String, Ty)> {
        let key = (span.start, span.end);
        self.lowerer
            .checked
            .fn_closure_captures
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.closure_captures.get(&key))
            .cloned()
            .unwrap_or_default()
    }

    fn dyn_coercion(&self, span: Span) -> Option<(String, String)> {
        let key = (span.start, span.end);
        self.lowerer
            .checked
            .fn_dyn_coercions
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.dyn_coercions.get(&key))
            .cloned()
    }

    fn const_eval_i64(&self, span: Span) -> Option<i64> {
        let key = (span.start, span.end);
        self.lowerer
            .checked
            .fn_const_eval_i64
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.lowerer.checked.const_eval_i64.get(&key))
            .copied()
    }

    /// True when `value` always evaluates to a newly allocated string (or a static one, which
    /// `Free` ignores) that nothing else references, so its owner may free it.
    fn is_fresh_str_init(&self, value: &Expr) -> bool {
        self.lowerer.fresh_str_expr(&self.esc_cx(), value)
    }

    /// Integer `/` and `%` by zero trap with a message on both backends (the CPU would kill a
    /// native process with SIGILL). Non-zero constant divisors need no check.
    fn guard_divisor(&mut self, rv: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        if matches!(rv, IrExpr::ConstI64(c) if c != 0) {
            return rv;
        }
        let l = self.alloc_local("__divisor", IrType::I64);
        out.push(IrStmt::SetLocal { local: l, value: rv });
        let msg = self.lowerer.intern_str("division by zero");
        out.push(IrStmt::TrapIfFalse {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64Ne,
                lhs: Box::new(IrExpr::LocalGet(l)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            msg,
        });
        IrExpr::LocalGet(l)
    }

    fn esc_cx(&self) -> EscCx<'_> {
        EscCx {
            fn_types: self.lowerer.checked.fn_expr_types.get(&self.fn_name),
            global_types: &self.lowerer.checked.expr_types,
            borrowed: Some(&self.lowerer.borrowed_params),
        }
    }

    fn remove_drop_var(&mut self, name: &str) {
        for scope in self.scope_drops.iter_mut().rev() {
            if let Some(pos) = scope.iter().rposition(|(n, _, _)| n == name) {
                let lid = scope[pos].1;
                scope.retain(|(_, l, _)| *l != lid);
                return;
            }
        }
    }

    fn emit_single_drop(&self, lid: LocalId, action: DropAction, out: &mut Vec<IrStmt>) {
        match action {
            DropAction::UserDrop(fid) => {
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::Expr(IrExpr::Call {
                            fn_id: fid,
                            args: vec![IrExpr::LocalGet(lid)],
                            ret_ty: IrType::Void,
                        }),
                        IrStmt::SetLocal {
                            local: lid,
                            value: IrExpr::ConstI64(0),
                        },
                    ],
                    else_body: vec![],
                });
            }
            DropAction::FreeBuffer => {
                let data_ptr = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(lid)],
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Ne,
                                lhs: Box::new(data_ptr.clone()),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                                op: BuiltinOp::Free,
                                args: vec![data_ptr],
                            })],
                            else_body: vec![],
                        },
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
            DropAction::FreeArena => {
                let base_ptr = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(lid)],
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Ne,
                                lhs: Box::new(base_ptr.clone()),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                                op: BuiltinOp::Free,
                                args: vec![base_ptr],
                            })],
                            else_body: vec![],
                        },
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
            DropAction::FreeList => {
                let data_ptr = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(16),
                    args: vec![IrExpr::LocalGet(lid)],
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Ne,
                                lhs: Box::new(data_ptr.clone()),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                                op: BuiltinOp::Free,
                                args: vec![data_ptr],
                            })],
                            else_body: vec![],
                        },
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
            DropAction::FreeMap => {
                let kp = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(16),
                    args: vec![IrExpr::LocalGet(lid)],
                };
                let vp = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(24),
                    args: vec![IrExpr::LocalGet(lid)],
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::Free,
                            args: vec![kp],
                        }),
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::Free,
                            args: vec![vp],
                        }),
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::Free,
                            args: vec![IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(32),
                                args: vec![IrExpr::LocalGet(lid)],
                            }],
                        }),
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
            DropAction::FreeChannel => {
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::ChanFree,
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
            DropAction::FreeTask => {
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::ThreadFree,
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
            DropAction::FreeStrField(off) => {
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(lid)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::Free,
                        args: vec![IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(off),
                            args: vec![IrExpr::LocalGet(lid)],
                        }],
                    })],
                    else_body: vec![],
                });
            }
            DropAction::FreeFlat => {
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
        }
    }

    fn emit_scope_drops_for_level(
        &self,
        level: usize,
        skip_var: Option<&str>,
        out: &mut Vec<IrStmt>,
    ) {
        if let Some(items) = self.scope_drops.get(level) {
            for (name, lid, action) in items.iter().rev() {
                if skip_var == Some(name.as_str()) {
                    continue;
                }
                self.emit_single_drop(*lid, *action, out);
            }
        }
    }

    fn emit_scope_drops_from_depth(
        &self,
        min_depth: usize,
        skip_var: Option<&str>,
        out: &mut Vec<IrStmt>,
    ) {
        let mut skipped: Option<LocalId> = None;
        for level in (min_depth..self.scope_drops.len()).rev() {
            if let Some(items) = self.scope_drops.get(level) {
                for (name, lid, action) in items.iter().rev() {
                    if skipped == Some(*lid)
                        || (skipped.is_none() && skip_var == Some(name.as_str()))
                    {
                        skipped = Some(*lid);
                        continue;
                    }
                    self.emit_single_drop(*lid, *action, out);
                }
            }
        }
    }

    fn emit_ensures_checks(&mut self, ret_local: Option<LocalId>, out: &mut Vec<IrStmt>) {
        if self.ensures.is_empty() || self.in_ensures {
            return;
        }
        self.in_ensures = true;
        let ensures_cloned = self.ensures.clone();
        let ret_ty = self.ret_ty.clone();
        for (binding, cond_expr) in ensures_cloned {
            self.push_scope();
            if let (Some(b), Some(rloc)) = (binding, ret_local) {
                self.bind_var(b, rloc, ret_ty.clone());
            }
            let cond = self.lower_expr(&cond_expr, out);
            let msg = self.lowerer.intern_str(&format!(
                "postcondition `ensures` failed in `{}` (line {})",
                self.fn_name, cond_expr.span.line
            ));
            out.push(IrStmt::TrapIfFalse { cond, msg });
            self.pop_scope();
        }
        self.in_ensures = false;
    }

    fn emit_return_with_ensures(&mut self, val: Option<IrExpr>, out: &mut Vec<IrStmt>) {
        self.emit_return_with_ensures_moved(val, None, out);
    }

    fn emit_return_with_ensures_moved(
        &mut self,
        val: Option<IrExpr>,
        moved_var: Option<&str>,
        out: &mut Vec<IrStmt>,
    ) {
        let rloc = val.map(|v| {
            let loc = self.alloc_local("__ret", IrType::slot_type(&self.ret_ty));
            out.push(IrStmt::SetLocal {
                local: loc,
                value: v,
            });
            loc
        });
        if !self.in_ensures {
            self.emit_ensures_checks(rloc, out);
            self.emit_scope_drops_from_depth(0, moved_var, out);
        }
        out.push(IrStmt::Return(rloc.map(IrExpr::LocalGet)));
    }

    fn lower_block_stmts(&mut self, block: &Block, out: &mut Vec<IrStmt>) -> Option<IrExpr> {
        self.push_scope();
        for stmt in &block.stmts {
            self.lower_stmt_in_block(stmt, block, out);
        }
        let res = block.tail_expr.as_ref().map(|e| {
            let v = self.lower_expr(e, out);
            let ty = self.expr_ty(e);
            if matches!(v, IrExpr::ConstI64(_) | IrExpr::ConstF64(_) | IrExpr::LocalGet(_)) {
                v
            } else if ty == Ty::Unit {
                // Most callers drop a unit tail value: emit it here so `fn f() { g() }` calls `g`.
                keep_effects(v, out);
                IrExpr::ConstI64(0)
            } else {
                let tmp = self.alloc_local("__blk_res", IrType::slot_type(&ty));
                out.push(IrStmt::SetLocal { local: tmp, value: v });
                IrExpr::LocalGet(tmp)
            }
        });
        let moved_tail = block.tail_expr.as_deref().and_then(|e| match &e.kind {
            ExprKind::Ident(n) => Some(n.as_str()),
            _ => None,
        });
        let top_level = self.scope_drops.len() - 1;
        self.emit_scope_drops_for_level(top_level, moved_tail, out);
        self.pop_scope();
        res
    }

    fn lower_stmt_in_block(&mut self, stmt: &Stmt, enclosing: &Block, out: &mut Vec<IrStmt>) {
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                let ty = self.expr_ty(value);
                let val = self.lower_expr(value, out);
                let lid = self.alloc_local(name, IrType::slot_type(&ty));
                self.bind_var(name.clone(), lid, ty.clone());
                out.push(IrStmt::SetLocal {
                    local: lid,
                    value: val,
                });

                // Move semantics when rebinding an existing Drop value (`let b = a`)
                if let ExprKind::Ident(src_name) = &value.kind {
                    self.remove_drop_var(src_name);
                }

                // Register deterministic scope-exit Drop / non-escaping memory reclamation
                if name != "_" {
                    let drop_action = match &ty {
                        Ty::Struct(sname) | Ty::Enum(sname)
                            if self.lowerer.checked.drop_types.contains(sname) =>
                        {
                            self.lowerer
                                .fn_ids
                                .get(&format!("{sname}__drop"))
                                .copied()
                                .map(DropAction::UserDrop)
                        }
                        Ty::Buffer
                            if is_owned_buffer_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeBuffer)
                        }
                        Ty::Arena
                            if is_owned_arena_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeArena)
                        }
                        Ty::List(_)
                            if is_owned_list_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeList)
                        }
                        Ty::Map(_, _)
                            if is_owned_map_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeMap)
                        }
                        Ty::Channel(_)
                            if is_owned_channel_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeChannel)
                        }
                        Ty::Task(_)
                            if is_owned_task_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeTask)
                        }
                        Ty::Array(_, _)
                            if matches!(value.kind, ExprKind::ListLit(_) | ExprKind::ArrayRepeat { .. })
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        Ty::Tuple(_)
                            if matches!(value.kind, ExprKind::TupleLit(_))
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        Ty::Option(_)
                            if matches!(value.kind, ExprKind::Some(_) | ExprKind::None)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        Ty::Result(_, _)
                            if matches!(value.kind, ExprKind::Ok(_) | ExprKind::Err(_))
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        Ty::Struct(sname)
                            if !self.lowerer.checked.drop_types.contains(sname)
                                && self.is_fresh_str_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        Ty::Str | Ty::Option(_) | Ty::Result(..)
                            if self.is_fresh_str_init(value)
                                && !local_escapes_block(&self.esc_cx(), name, enclosing) =>
                        {
                            Some(DropAction::FreeFlat)
                        }
                        _ => None,
                    };
                    let mut field_drops = Vec::new();
                    if let (Some(DropAction::FreeFlat), Ty::Struct(sname), ExprKind::StructLit { fields, .. }) =
                        (drop_action, &ty, &value.kind)
                    {
                        for (fname, fexpr) in fields {
                            if let Some((fl, Ty::Str)) = self.struct_field_info(sname, fname)
                                && self.is_fresh_str_init(fexpr)
                            {
                                field_drops.push(DropAction::FreeStrField(fl.offset as i32));
                            }
                        }
                    }
                    if let Some(act) = drop_action
                        && let Some(drops) = self.scope_drops.last_mut()
                    {
                        drops.push((name.clone(), lid, act));
                        // Pushed after the struct so the reverse-order exit frees fields first.
                        drops.extend(field_drops.into_iter().map(|a| (name.clone(), lid, a)));
                    }
                }
            }
            StmtKind::LetTuple {
                bindings, value, ..
            } => {
                let tup_ty = self.expr_ty(value);
                let tup_val = self.lower_expr(value, out);
                let tup_loc = self.alloc_local("__tup_bind", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: tup_loc,
                    value: tup_val,
                });
                let elem_tys = match &tup_ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => Vec::new(),
                };
                for (i, (_, bname)) in bindings.iter().enumerate() {
                    if bname == "_" {
                        continue;
                    }
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::I64);
                    let load_op = if IrType::slot_type(&ety) == IrType::F64 {
                        BuiltinOp::LoadF64((i * 8) as i32)
                    } else {
                        BuiltinOp::LoadI64((i * 8) as i32)
                    };
                    let lid = self.alloc_local(bname, IrType::slot_type(&ety));
                    self.bind_var(bname.clone(), lid, ety);
                    out.push(IrStmt::SetLocal {
                        local: lid,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(tup_loc)],
                        },
                    });
                }
            }
            StmtKind::Assign { target, value } => {
                let val = self.lower_expr(value, out);
                match &target.kind {
                    ExprKind::Ident(name) => {
                        if let Some((lid, _)) = self.lookup_var(name) {
                            out.push(IrStmt::SetLocal {
                                local: lid,
                                value: val,
                            });
                        }
                    }
                    ExprKind::Field { target: obj, field } => {
                        let obj_ty = self.expr_ty(obj);
                        let ptr = self.lower_expr(obj, out);
                        if let Ty::Struct(sname) = obj_ty
                            && let Some((fl, fty)) = self.struct_field_info(&sname, field)
                        {
                            self.emit_layout_store(ptr, &fl, &fty, val, out);
                        }
                    }
                    ExprKind::Index { target: list_expr, index } => {
                        let list_ty = self.expr_ty(list_expr);
                        let lptr = self.lower_expr(list_expr, out);
                        let idx = self.lower_expr(index, out);
                        match list_ty {
                            Ty::List(e) => {
                                self.emit_list_set(lptr, idx, val, &e, out);
                            }
                            Ty::Array(e, n) => {
                                let pl = self.alloc_local("__aset_p", IrType::I64);
                                let il = self.alloc_local("__aset_i", IrType::I64);
                                out.push(IrStmt::SetLocal { local: pl, value: lptr });
                                out.push(IrStmt::SetLocal { local: il, value: idx });
                                let msg = self.lowerer.intern_str("array index out of bounds");
                                out.push(IrStmt::TrapIfFalse {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SGe,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::ConstI64(0)),
                                    },
                                    msg,
                                });
                                out.push(IrStmt::TrapIfFalse {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SLt,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::ConstI64(n as i64)),
                                    },
                                    msg,
                                });
                                let addr = IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(pl)),
                                    rhs: Box::new(IrExpr::BinOp {
                                        op: IrBinOp::I64Mul,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::ConstI64(8)),
                                    }),
                                };
                                if IrType::slot_type(&e) == IrType::F64 {
                                    out.push(IrStmt::StoreF64 { ptr: addr, offset: 0, value: val });
                                } else {
                                    out.push(IrStmt::StoreI64 { ptr: addr, offset: 0, value: val });
                                }
                            }
                            Ty::Slice(e) => {
                                let sl = self.alloc_local("__sset_s", IrType::I64);
                                let il = self.alloc_local("__sset_i", IrType::I64);
                                let len = self.alloc_local("__sset_len", IrType::I64);
                                out.push(IrStmt::SetLocal { local: sl, value: lptr });
                                out.push(IrStmt::SetLocal { local: il, value: idx });
                                out.push(IrStmt::SetLocal {
                                    local: len,
                                    value: IrExpr::Builtin {
                                        op: BuiltinOp::LoadI64(8),
                                        args: vec![IrExpr::LocalGet(sl)],
                                    },
                                });
                                let msg = self.lowerer.intern_str("slice index out of bounds");
                                out.push(IrStmt::TrapIfFalse {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SGe,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::ConstI64(0)),
                                    },
                                    msg,
                                });
                                out.push(IrStmt::TrapIfFalse {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SLt,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::LocalGet(len)),
                                    },
                                    msg,
                                });
                                let addr = IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::Builtin {
                                        op: BuiltinOp::LoadI64(0),
                                        args: vec![IrExpr::LocalGet(sl)],
                                    }),
                                    rhs: Box::new(IrExpr::BinOp {
                                        op: IrBinOp::I64Mul,
                                        lhs: Box::new(IrExpr::LocalGet(il)),
                                        rhs: Box::new(IrExpr::ConstI64(8)),
                                    }),
                                };
                                if IrType::slot_type(&e) == IrType::F64 {
                                    out.push(IrStmt::StoreF64 { ptr: addr, offset: 0, value: val });
                                } else {
                                    out.push(IrStmt::StoreI64 { ptr: addr, offset: 0, value: val });
                                }
                            }
                            _ => {
                                self.emit_list_set(lptr, idx, val, &Ty::I64, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
            StmtKind::Return(opt_e) => {
                let moved = opt_e.as_ref().and_then(|e| match &e.kind {
                    ExprKind::Ident(n) => Some(n.as_str()),
                    _ => None,
                });
                let val = opt_e.as_ref().map(|e| self.lower_expr(e, out));
                self.emit_return_with_ensures_moved(val, moved, out);
            }
            StmtKind::While { cond, body } => {
                let mut loop_body = Vec::new();
                let cond_val = self.lower_expr(cond, &mut loop_body);
                loop_body.push(IrStmt::If {
                    cond: IrExpr::BoolNot(Box::new(cond_val)),
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                });
                self.loop_scope_depths.push(self.scope_drops.len());
                self.lower_block_stmts(body, &mut loop_body);
                self.loop_scope_depths.pop();
                out.push(IrStmt::Loop(loop_body));
            }
            StmtKind::WhileLet {
                pattern,
                value,
                body,
            } => {
                let val_ty = self.expr_ty(value);
                let val_loc = self.alloc_local("__wlet_v", IrType::slot_type(&val_ty));
                let mut loop_body = Vec::new();
                let val_expr = self.lower_expr(value, &mut loop_body);
                loop_body.push(IrStmt::SetLocal {
                    local: val_loc,
                    value: val_expr,
                });
                let mut cond_stmts = Vec::new();
                let mut bind_stmts = Vec::new();
                self.push_scope();
                let cond = self.lower_pattern_test(
                    pattern,
                    val_loc,
                    &val_ty,
                    &mut cond_stmts,
                    &mut bind_stmts,
                );
                loop_body.extend(cond_stmts);
                if let Some(c) = cond {
                    loop_body.push(IrStmt::If {
                        cond: IrExpr::BoolNot(Box::new(c)),
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    });
                }
                loop_body.extend(bind_stmts);
                self.loop_scope_depths.push(self.scope_drops.len());
                self.lower_block_stmts(body, &mut loop_body);
                self.loop_scope_depths.pop();
                self.pop_scope();
                out.push(IrStmt::Loop(loop_body));
            }
            StmtKind::For { var, iter, body } => {
                if let ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } = &iter.kind
                {
                    let start_val = self.lower_expr(start, out);
                    let end_val = self.lower_expr(end, out);
                    let var_loc = self.alloc_local(var, IrType::I64);
                    let end_loc = self.alloc_local("__for_end", IrType::I64);
                    out.push(IrStmt::SetLocal {
                        local: var_loc,
                        value: start_val,
                    });
                    out.push(IrStmt::SetLocal {
                        local: end_loc,
                        value: end_val,
                    });
                    let mut loop_body = Vec::new();
                    loop_body.push(IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: if *inclusive {
                                IrBinOp::I64SGt
                            } else {
                                IrBinOp::I64SGe
                            },
                            lhs: Box::new(IrExpr::LocalGet(var_loc)),
                            rhs: Box::new(IrExpr::LocalGet(end_loc)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    });
                    self.push_scope();
                    self.bind_var(var.clone(), var_loc, Ty::I64);
                    self.loop_scope_depths.push(self.scope_drops.len());
                    let mut inner_stmts = Vec::new();
                    self.lower_block_stmts(body, &mut inner_stmts);
                    self.loop_scope_depths.pop();
                    let inc = IrStmt::SetLocal {
                        local: var_loc,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(var_loc)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    };
                    let patched = inject_before_continue(inner_stmts, &inc);
                    loop_body.extend(patched);
                    loop_body.push(inc);
                    self.pop_scope();
                    out.push(IrStmt::Loop(loop_body));
                } else {
                    match self.expr_ty(iter) {
                        Ty::List(elem_ty) => {
                            let list_val = self.lower_expr(iter, out);
                            let list_loc = self.alloc_local("__for_list", IrType::I64);
                            let idx_loc = self.alloc_local("__for_idx", IrType::I64);
                            let len_loc = self.alloc_local("__for_len", IrType::I64);
                            let var_loc = self.alloc_local(var, IrType::slot_type(&elem_ty));
                            out.push(IrStmt::SetLocal {
                                local: list_loc,
                                value: list_val,
                            });
                            out.push(IrStmt::SetLocal {
                                local: idx_loc,
                                value: IrExpr::ConstI64(0),
                            });
                            out.push(IrStmt::SetLocal {
                                local: len_loc,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(0),
                                    args: vec![IrExpr::LocalGet(list_loc)],
                                },
                            });
                            let mut loop_body = Vec::new();
                            loop_body.push(IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64SGe,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::LocalGet(len_loc)),
                                },
                                then_body: vec![IrStmt::Break],
                                else_body: vec![],
                            });
                            let elem_addr = IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(16),
                                    args: vec![IrExpr::LocalGet(list_loc)],
                                }),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }),
                            };
                            let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                                BuiltinOp::LoadF64(0)
                            } else {
                                BuiltinOp::LoadI64(0)
                            };
                            loop_body.push(IrStmt::SetLocal {
                                local: var_loc,
                                value: IrExpr::Builtin {
                                    op: load_op,
                                    args: vec![elem_addr],
                                },
                            });
                            self.push_scope();
                            self.bind_var(var.clone(), var_loc, *elem_ty);
                            self.loop_scope_depths.push(self.scope_drops.len());
                            let mut inner_stmts = Vec::new();
                            self.lower_block_stmts(body, &mut inner_stmts);
                            self.loop_scope_depths.pop();
                            let inc = IrStmt::SetLocal {
                                local: idx_loc,
                                value: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::ConstI64(1)),
                                },
                            };
                            let patched = inject_before_continue(inner_stmts, &inc);
                            loop_body.extend(patched);
                            loop_body.push(inc);
                            self.pop_scope();
                            out.push(IrStmt::Loop(loop_body));
                        }
                        Ty::Array(elem_ty, arr_len) => {
                            let arr_val = self.lower_expr(iter, out);
                            let base_loc = self.alloc_local("__for_arr", IrType::I64);
                            let idx_loc = self.alloc_local("__for_idx", IrType::I64);
                            let var_loc = self.alloc_local(var, IrType::slot_type(&elem_ty));
                            out.push(IrStmt::SetLocal { local: base_loc, value: arr_val });
                            out.push(IrStmt::SetLocal { local: idx_loc, value: IrExpr::ConstI64(0) });
                            let mut loop_body = Vec::new();
                            loop_body.push(IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64SGe,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::ConstI64(arr_len as i64)),
                                },
                                then_body: vec![IrStmt::Break],
                                else_body: vec![],
                            });
                            let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                                BuiltinOp::LoadF64(0)
                            } else {
                                BuiltinOp::LoadI64(0)
                            };
                            loop_body.push(IrStmt::SetLocal {
                                local: var_loc,
                                value: IrExpr::Builtin {
                                    op: load_op,
                                    args: vec![IrExpr::BinOp {
                                        op: IrBinOp::I64Add,
                                        lhs: Box::new(IrExpr::LocalGet(base_loc)),
                                        rhs: Box::new(IrExpr::BinOp {
                                            op: IrBinOp::I64Mul,
                                            lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                            rhs: Box::new(IrExpr::ConstI64(8)),
                                        }),
                                    }],
                                },
                            });
                            self.push_scope();
                            self.bind_var(var.clone(), var_loc, *elem_ty);
                            self.loop_scope_depths.push(self.scope_drops.len());
                            let mut inner_stmts = Vec::new();
                            self.lower_block_stmts(body, &mut inner_stmts);
                            self.loop_scope_depths.pop();
                            let inc = IrStmt::SetLocal {
                                local: idx_loc,
                                value: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::ConstI64(1)),
                                },
                            };
                            let patched = inject_before_continue(inner_stmts, &inc);
                            loop_body.extend(patched);
                            loop_body.push(inc);
                            self.pop_scope();
                            out.push(IrStmt::Loop(loop_body));
                        }
                        Ty::Slice(elem_ty) => {
                            let sl_val = self.lower_expr(iter, out);
                            let sl_loc = self.alloc_local("__for_sl", IrType::I64);
                            let base_loc = self.alloc_local("__for_sb", IrType::I64);
                            let len_loc = self.alloc_local("__for_slen", IrType::I64);
                            let idx_loc = self.alloc_local("__for_idx", IrType::I64);
                            let var_loc = self.alloc_local(var, IrType::slot_type(&elem_ty));
                            out.push(IrStmt::SetLocal { local: sl_loc, value: sl_val });
                            out.push(IrStmt::SetLocal {
                                local: base_loc,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(0),
                                    args: vec![IrExpr::LocalGet(sl_loc)],
                                },
                            });
                            out.push(IrStmt::SetLocal {
                                local: len_loc,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(8),
                                    args: vec![IrExpr::LocalGet(sl_loc)],
                                },
                            });
                            out.push(IrStmt::SetLocal { local: idx_loc, value: IrExpr::ConstI64(0) });
                            let mut loop_body = Vec::new();
                            loop_body.push(IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64SGe,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::LocalGet(len_loc)),
                                },
                                then_body: vec![IrStmt::Break],
                                else_body: vec![],
                            });
                            let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                                BuiltinOp::LoadF64(0)
                            } else {
                                BuiltinOp::LoadI64(0)
                            };
                            loop_body.push(IrStmt::SetLocal {
                                local: var_loc,
                                value: IrExpr::Builtin {
                                    op: load_op,
                                    args: vec![IrExpr::BinOp {
                                        op: IrBinOp::I64Add,
                                        lhs: Box::new(IrExpr::LocalGet(base_loc)),
                                        rhs: Box::new(IrExpr::BinOp {
                                            op: IrBinOp::I64Mul,
                                            lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                            rhs: Box::new(IrExpr::ConstI64(8)),
                                        }),
                                    }],
                                },
                            });
                            self.push_scope();
                            self.bind_var(var.clone(), var_loc, *elem_ty);
                            self.loop_scope_depths.push(self.scope_drops.len());
                            let mut inner_stmts = Vec::new();
                            self.lower_block_stmts(body, &mut inner_stmts);
                            self.loop_scope_depths.pop();
                            let inc = IrStmt::SetLocal {
                                local: idx_loc,
                                value: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(idx_loc)),
                                    rhs: Box::new(IrExpr::ConstI64(1)),
                                },
                            };
                            let patched = inject_before_continue(inner_stmts, &inc);
                            loop_body.extend(patched);
                            loop_body.push(inc);
                            self.pop_scope();
                            out.push(IrStmt::Loop(loop_body));
                        }
                        _ => {}
                    }
                }
            }
            StmtKind::Break => {
                if let Some(&depth) = self.loop_scope_depths.last() {
                    self.emit_scope_drops_from_depth(depth, None, out);
                }
                out.push(IrStmt::Break);
            }
            StmtKind::Continue => {
                if let Some(&depth) = self.loop_scope_depths.last() {
                    self.emit_scope_drops_from_depth(depth, None, out);
                }
                out.push(IrStmt::Continue);
            }
            StmtKind::Assert { cond, message } => {
                let c = self.lower_expr(cond, out);
                let text = message
                    .clone()
                    .unwrap_or_else(|| format!("assertion failed at line {}", stmt.span.line));
                let msg = self.lowerer.intern_str(&text);
                out.push(IrStmt::TrapIfFalse { cond: c, msg });
            }
            StmtKind::Expr(e) => {
                let ty = self.expr_ty(e);
                let val = self.lower_expr(e, out);
                if ty == Ty::Unit {
                    if matches!(
                        val,
                        IrExpr::Call { .. }
                            | IrExpr::CallIndirect { .. }
                            | IrExpr::CallExtern { .. }
                            | IrExpr::Builtin { .. }
                    ) {
                        out.push(IrStmt::Expr(val));
                    }
                } else {
                    out.push(IrStmt::Expr(val));
                }
            }
        }
    }

    fn lower_expr(&mut self, expr: &Expr, out: &mut Vec<IrStmt>) -> IrExpr {
        let key = (expr.span.start, expr.span.end);
        if let Some((_, l)) = self.lowerer.overrides.iter().find(|(sp, _)| *sp == key) {
            return IrExpr::LocalGet(*l);
        }
        let raw = self.lower_expr_inner(expr, out);
        if let Some((concrete, tr_name)) = self.dyn_coercion(expr.span) {
            self.emit_dyn_box(raw, &concrete, &tr_name, out)
        } else {
            raw
        }
    }

    pub(crate) fn lower_binary_values(
        &mut self,
        op: BinOp,
        lt: &Ty,
        lv: IrExpr,
        rv: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let eq_expr = self.lower_structural_eq(lt, lv, rv, out);
            return if op == BinOp::Eq {
                eq_expr
            } else {
                IrExpr::BoolNot(Box::new(eq_expr))
            };
        }
        if op == BinOp::Add && *lt == Ty::Str {
            return self.emit_str_concat(lv, rv, out);
        }
        let rv = if matches!(op, BinOp::Div | BinOp::Rem) && *lt != Ty::F64 {
            self.guard_divisor(rv, out)
        } else {
            rv
        };
        let ir_op = match (lt, op) {
            (Ty::F64, BinOp::Add) => IrBinOp::F64Add,
            (Ty::F64, BinOp::Sub) => IrBinOp::F64Sub,
            (Ty::F64, BinOp::Mul) => IrBinOp::F64Mul,
            (Ty::F64, BinOp::Div) => IrBinOp::F64Div,
            (Ty::F64, BinOp::Lt) => IrBinOp::F64Lt,
            (Ty::F64, BinOp::Le) => IrBinOp::F64Le,
            (Ty::F64, BinOp::Gt) => IrBinOp::F64Gt,
            (Ty::F64, BinOp::Ge) => IrBinOp::F64Ge,
            (Ty::U64, BinOp::Div) => IrBinOp::I64UDiv,
            (Ty::U64, BinOp::Rem) => IrBinOp::I64URem,
            (Ty::U64, BinOp::Lt) => IrBinOp::I64ULt,
            (Ty::U64, BinOp::Le) => IrBinOp::I64ULe,
            (Ty::U64, BinOp::Gt) => IrBinOp::I64UGt,
            (Ty::U64, BinOp::Ge) => IrBinOp::I64UGe,
            (Ty::U64, BinOp::Shr) => IrBinOp::ShrU,
            (_, BinOp::Add) => IrBinOp::I64Add,
            (_, BinOp::Sub) => IrBinOp::I64Sub,
            (_, BinOp::Mul) => IrBinOp::I64Mul,
            (_, BinOp::Div) => IrBinOp::I64SDiv,
            (_, BinOp::Rem) => IrBinOp::I64SRem,
            (_, BinOp::Lt) => IrBinOp::I64SLt,
            (_, BinOp::Le) => IrBinOp::I64SLe,
            (_, BinOp::Gt) => IrBinOp::I64SGt,
            (_, BinOp::Ge) => IrBinOp::I64SGe,
            (_, BinOp::BitAnd) => IrBinOp::BitAnd,
            (_, BinOp::BitOr) => IrBinOp::BitOr,
            (_, BinOp::BitXor) => IrBinOp::BitXor,
            (_, BinOp::Shl) => IrBinOp::Shl,
            (_, BinOp::Shr) => IrBinOp::ShrS,
            _ => IrBinOp::I64Add,
        };
        IrExpr::BinOp {
            op: ir_op,
            lhs: Box::new(lv),
            rhs: Box::new(rv),
        }
    }

    pub(crate) fn lower_eq_values(
        &mut self,
        ty: &Ty,
        lv: IrExpr,
        rv: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        self.lower_structural_eq(ty, lv, rv, out)
    }

    pub(crate) fn lower_builtin_call(
        &mut self,
        fn_name: &str,
        args: &[Expr],
        ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match fn_name {
            "str_len" => {
                let s = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::StrLen,
                    args: vec![s],
                }
            }
            "str_concat" => {
                let a = self.lower_expr(&args[0], out);
                let b = self.lower_expr(&args[1], out);
                self.emit_str_concat(a, b, out)
            }
            "str_eq" => {
                let a = self.lower_expr(&args[0], out);
                let b = self.lower_expr(&args[1], out);
                IrExpr::Builtin {
                    op: BuiltinOp::StrEq,
                    args: vec![a, b],
                }
            }
            other if self.is_jalon2_builtin(other) => {
                self.lower_jalon2_builtin(other, args, ty, out)
            }
            other if self.is_v2_builtin(other) => {
                self.lower_v2_builtin(other, args, ty, out)
            }
            _ => IrExpr::ConstI64(0),
        }
    }

    fn lower_expr_inner(&mut self, expr: &Expr, out: &mut Vec<IrStmt>) -> IrExpr {
        let ty = self.expr_ty(expr);
        match &expr.kind {
            ExprKind::IntLit(v) => IrExpr::ConstI64(*v),
            ExprKind::FloatLit(v) => IrExpr::ConstF64(*v),
            ExprKind::BoolLit(b) => IrExpr::ConstI64(i64::from(*b)),
            ExprKind::StrLit(s) => IrExpr::StrConst(self.lowerer.intern_str(s)),
            ExprKind::FormatStr(parts) => {
                // Evaluate every segment once, then build the result with ONE allocation
                // (len prefix + bytes) instead of a chain of pairwise concatenations.
                // (value local, owned): owned segments are compiler temporaries freed after copying.
                let mut segs: Vec<(IrExpr, Option<LocalId>)> = Vec::new();
                for p in parts {
                    match p {
                        FormatPart::Literal(s) => {
                            if s.is_empty() && !segs.is_empty() {
                                continue;
                            }
                            segs.push((IrExpr::StrConst(self.lowerer.intern_str(s)), None));
                        }
                        FormatPart::Expr(e) => {
                            let ety = self.expr_ty(e);
                            let v = self.lower_expr(e, out);
                            let sv = self.emit_value_to_str(v, &ety, out);
                            let l = self.alloc_local("__fs_seg", IrType::I64);
                            out.push(IrStmt::SetLocal { local: l, value: sv });
                            let owned = !matches!(ety, Ty::Str | Ty::Html);
                            segs.push((IrExpr::LocalGet(l), owned.then_some(l)));
                        }
                    }
                }
                match segs.len() {
                    0 => IrExpr::StrConst(self.lowerer.intern_str("")),
                    1 => segs.pop().map(|(v, _)| v).unwrap_or(IrExpr::ConstI64(0)),
                    _ => {
                        let load_len = |v: &IrExpr| IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![v.clone()],
                        };
                        let total = self.alloc_local("__fs_tot", IrType::I64);
                        let total_expr = segs.iter().skip(1).fold(load_len(&segs[0].0), |acc, (v, _)| {
                            IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(acc),
                                rhs: Box::new(load_len(v)),
                            }
                        });
                        out.push(IrStmt::SetLocal { local: total, value: total_expr });
                        let dst = self.alloc_local("__fs_dst", IrType::I64);
                        out.push(IrStmt::SetLocal {
                            local: dst,
                            value: IrExpr::Builtin {
                                op: BuiltinOp::Alloc,
                                args: vec![IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(total)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }],
                            },
                        });
                        out.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(dst),
                            offset: 0,
                            value: IrExpr::LocalGet(total),
                        });
                        let pos = self.alloc_local("__fs_pos", IrType::I64);
                        out.push(IrStmt::SetLocal {
                            local: pos,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(dst)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            },
                        });
                        for (v, owned) in segs {
                            let seg_len = self.alloc_local("__fs_len", IrType::I64);
                            out.push(IrStmt::SetLocal { local: seg_len, value: load_len(&v) });
                            out.push(IrStmt::MemCopy {
                                dst: IrExpr::LocalGet(pos),
                                src: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(v),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                },
                                len: IrExpr::LocalGet(seg_len),
                            });
                            out.push(IrStmt::SetLocal {
                                local: pos,
                                value: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(pos)),
                                    rhs: Box::new(IrExpr::LocalGet(seg_len)),
                                },
                            });
                            if let Some(l) = owned {
                                emit_free(IrExpr::LocalGet(l), out);
                            }
                        }
                        IrExpr::LocalGet(dst)
                    }
                }
            }
            ExprKind::Closure { params, body, .. } => {
                let captures = self.closure_captures(expr.span);
                let Ty::Fn {
                    params: fn_param_tys,
                    ret: fn_ret_ty,
                    ..
                } = ty.clone()
                else {
                    return IrExpr::ConstI64(0);
                };
                let c_id = self.lowerer.closure_counter;
                self.lowerer.closure_counter += 1;
                let cname = format!("__ia_closure_{c_id}");
                let fid = self.lowerer.alloc_extra_fn_id();
                let table_idx = self.lowerer.register_fn_table(fid);

                // Lower lifted closure function body
                let env_lid = LocalId(0);
                let mut c_params = vec![IrLocal {
                    id: env_lid,
                    name: "__env".to_string(),
                    ty: IrType::I64,
                }];
                let mut c_scope = HashMap::new();
                for (i, ((pname, _), pty)) in params.iter().zip(fn_param_tys.iter()).enumerate() {
                    let lid = LocalId((i + 1) as u32);
                    c_params.push(IrLocal {
                        id: lid,
                        name: pname.clone(),
                        ty: IrType::slot_type(pty),
                    });
                    c_scope.insert(pname.clone(), (lid, pty.clone()));
                }

                let mut c_fb = FnBuilder {
                    lowerer: self.lowerer,
                    fn_name: self.fn_name.clone(),
                    locals: Vec::new(),
                    scopes: vec![c_scope],
                    scope_drops: vec![Vec::new()],
                    loop_scope_depths: Vec::new(),
                    next_local: c_params.len() as u32,
                    ret_ty: (*fn_ret_ty).clone(),
                    ensures: Vec::new(),
                    in_ensures: false,
                };
                let mut c_body = Vec::new();
                for (i, (cap_name, cap_ty)) in captures.iter().enumerate() {
                    let cap_lid = c_fb.alloc_local(cap_name, IrType::slot_type(cap_ty));
                    let offset = ((i + 1) * 8) as i32;
                    let load_op = if IrType::slot_type(cap_ty) == IrType::F64 {
                        BuiltinOp::LoadF64(offset)
                    } else {
                        BuiltinOp::LoadI64(offset)
                    };
                    c_body.push(IrStmt::SetLocal {
                        local: cap_lid,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(env_lid)],
                        },
                    });
                    c_fb.bind_var(cap_name.clone(), cap_lid, cap_ty.clone());
                }
                let body_val = c_fb.lower_expr(body, &mut c_body);
                let moved_tail = match &body.kind {
                    ExprKind::Ident(n) => Some(n.as_str()),
                    _ => None,
                };
                if *fn_ret_ty == Ty::Unit {
                    keep_effects(body_val, &mut c_body);
                    c_fb.emit_scope_drops_for_level(0, None, &mut c_body);
                    c_body.push(IrStmt::Return(None));
                } else {
                    c_fb.emit_scope_drops_for_level(0, moved_tail, &mut c_body);
                    c_body.push(IrStmt::Return(Some(body_val)));
                }
                let ir_closure = IrFunction {
                    id: fid,
                    name: cname,
                    exported: false,
                    params: c_params,
                    locals: c_fb.locals,
                    stack_slots: Vec::new(),
                    source_file: String::new(),
                    source_line: expr.span.line,
                    source_col: expr.span.col,
                    ret_ty: IrType::from_ty(&fn_ret_ty),
                    body: c_body,
                };
                self.lowerer.extra_functions.push(ir_closure);

                // Allocate closure environment `[table_idx, cap0, cap1, ...]`
                let env_size = ((1 + captures.len()) * 8) as i64;
                let env_ptr = self.alloc_local("__clos_env", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: env_ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(env_size)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(env_ptr),
                    offset: 0,
                    value: IrExpr::ConstI64(table_idx),
                });
                for (i, (cap_name, cap_ty)) in captures.iter().enumerate() {
                    let cap_val = if let Some((lid, _)) = self.lookup_var(cap_name) {
                        IrExpr::LocalGet(lid)
                    } else {
                        IrExpr::ConstI64(0)
                    };
                    let offset = ((i + 1) * 8) as i32;
                    if IrType::slot_type(cap_ty) == IrType::F64 {
                        out.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(env_ptr),
                            offset,
                            value: cap_val,
                        });
                    } else {
                        out.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(env_ptr),
                            offset,
                            value: cap_val,
                        });
                    }
                }
                IrExpr::LocalGet(env_ptr)
            }
            ExprKind::UnitLit => IrExpr::ConstI64(0),
            ExprKind::Ident(name) => {
                if let Some((lid, _)) = self.lookup_var(name) {
                    IrExpr::LocalGet(lid)
                } else if let Some(&target_fid) = self.lowerer.fn_ids.get(name) {
                    // Top-level named function used as a first-class fn value -> trampoline closure
                    let table_idx = self.get_or_create_trampoline(name, target_fid);
                    let env_ptr = self.alloc_local("__fn_val", IrType::I64);
                    out.push(IrStmt::SetLocal {
                        local: env_ptr,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::Alloc,
                            args: vec![IrExpr::ConstI64(8)],
                        },
                    });
                    out.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(env_ptr),
                        offset: 0,
                        value: IrExpr::ConstI64(table_idx),
                    });
                    IrExpr::LocalGet(env_ptr)
                } else {
                    IrExpr::ConstI64(0)
                }
            }
            ExprKind::Unary { op, operand } => {
                let op_ty = self.expr_ty(operand);
                let v = self.lower_expr(operand, out);
                match op {
                    UnaryOp::Neg => {
                        if op_ty == Ty::F64 {
                            IrExpr::NegF64(Box::new(v))
                        } else {
                            IrExpr::NegI64(Box::new(v))
                        }
                    }
                    UnaryOp::Not => IrExpr::BoolNot(Box::new(v)),
                }
            }
            ExprKind::Binary { op: BinOp::Coalesce, left, right } => {
                // `a ?? b`: payload of `some`/`ok`, else `b`, which is only evaluated then.
                let lt = self.expr_ty(left);
                let lv = self.lower_expr(left, out);
                let t = self.alloc_local("__coal_v", IrType::I64);
                out.push(IrStmt::SetLocal { local: t, value: lv });
                let res = self.alloc_local("__coal_r", IrType::slot_type(&ty));
                let load_op = if IrType::slot_type(&ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let mut else_body = Vec::new();
                let dv = self.lower_expr(right, &mut else_body);
                else_body.push(IrStmt::SetLocal { local: res, value: dv });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::Builtin { op: BuiltinOp::LoadI64(0), args: vec![IrExpr::LocalGet(t)] }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::Builtin { op: load_op, args: vec![IrExpr::LocalGet(t)] },
                    }],
                    else_body,
                });
                if matches!(lt, Ty::Option(_) | Ty::Result(..)) && self.is_fresh_str_init(left) {
                    emit_free(IrExpr::LocalGet(t), out);
                }
                IrExpr::LocalGet(res)
            }
            ExprKind::Binary { op, left, right } => {
                // Short-circuit logical && and ||
                if *op == BinOp::And {
                    let res = self.alloc_local("__and", IrType::I64);
                    let lhs = self.lower_expr(left, out);
                    let mut rhs_stmts = Vec::new();
                    let rhs = self.lower_expr(right, &mut rhs_stmts);
                    rhs_stmts.push(IrStmt::SetLocal {
                        local: res,
                        value: rhs,
                    });
                    out.push(IrStmt::If {
                        cond: lhs,
                        then_body: rhs_stmts,
                        else_body: vec![IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::ConstI64(0),
                        }],
                    });
                    return IrExpr::LocalGet(res);
                }
                if *op == BinOp::Or {
                    let res = self.alloc_local("__or", IrType::I64);
                    let lhs = self.lower_expr(left, out);
                    let mut rhs_stmts = Vec::new();
                    let rhs = self.lower_expr(right, &mut rhs_stmts);
                    rhs_stmts.push(IrStmt::SetLocal {
                        local: res,
                        value: rhs,
                    });
                    out.push(IrStmt::If {
                        cond: lhs,
                        then_body: vec![IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::ConstI64(1),
                        }],
                        else_body: rhs_stmts,
                    });
                    return IrExpr::LocalGet(res);
                }

                let lt = self.expr_ty(left);
                let lv = self.lower_expr(left, out);
                let rv = self.lower_expr(right, out);

                // `label(i) + "!"`, `f"{x}" == s`: fresh string operands are temporaries.
                if lt == Ty::Str
                    && matches!(op, BinOp::Add | BinOp::Eq | BinOp::Ne)
                    && (self.is_fresh_str_init(left) || self.is_fresh_str_init(right))
                {
                    let hold = |fb: &mut Self, v: IrExpr, e: &Expr, out: &mut Vec<IrStmt>| {
                        if fb.is_fresh_str_init(e) {
                            let l = fb.alloc_local("__bin_tmp", IrType::I64);
                            out.push(IrStmt::SetLocal { local: l, value: v });
                            (IrExpr::LocalGet(l), Some(l))
                        } else {
                            (v, None)
                        }
                    };
                    let (lv, lt_tmp) = hold(self, lv, left, out);
                    let (rv, rt_tmp) = hold(self, rv, right, out);
                    let res = self.alloc_local("__bin_res", IrType::I64);
                    let v = if *op == BinOp::Add {
                        self.emit_str_concat(lv, rv, out)
                    } else {
                        let eq = self.lower_structural_eq(&lt, lv, rv, out);
                        if *op == BinOp::Eq { eq } else { IrExpr::BoolNot(Box::new(eq)) }
                    };
                    out.push(IrStmt::SetLocal { local: res, value: v });
                    for l in [lt_tmp, rt_tmp].into_iter().flatten() {
                        emit_free(IrExpr::LocalGet(l), out);
                    }
                    return IrExpr::LocalGet(res);
                }

                if matches!(op, BinOp::Eq | BinOp::Ne) {
                    let eq_expr = self.lower_structural_eq(&lt, lv, rv, out);
                    return if *op == BinOp::Eq {
                        eq_expr
                    } else {
                        IrExpr::BoolNot(Box::new(eq_expr))
                    };
                }

                if *op == BinOp::Add && lt == Ty::Str {
                    return self.emit_str_concat(lv, rv, out);
                }

                let rv = if matches!(op, BinOp::Div | BinOp::Rem) && lt != Ty::F64 {
                    self.guard_divisor(rv, out)
                } else {
                    rv
                };
                let ir_op = match (&lt, op) {
                    (Ty::F64, BinOp::Add) => IrBinOp::F64Add,
                    (Ty::F64, BinOp::Sub) => IrBinOp::F64Sub,
                    (Ty::F64, BinOp::Mul) => IrBinOp::F64Mul,
                    (Ty::F64, BinOp::Div) => IrBinOp::F64Div,
                    (Ty::F64, BinOp::Lt) => IrBinOp::F64Lt,
                    (Ty::F64, BinOp::Le) => IrBinOp::F64Le,
                    (Ty::F64, BinOp::Gt) => IrBinOp::F64Gt,
                    (Ty::F64, BinOp::Ge) => IrBinOp::F64Ge,
                    (Ty::U64, BinOp::Div) => IrBinOp::I64UDiv,
                    (Ty::U64, BinOp::Rem) => IrBinOp::I64URem,
                    (Ty::U64, BinOp::Lt) => IrBinOp::I64ULt,
                    (Ty::U64, BinOp::Le) => IrBinOp::I64ULe,
                    (Ty::U64, BinOp::Gt) => IrBinOp::I64UGt,
                    (Ty::U64, BinOp::Ge) => IrBinOp::I64UGe,
                    (Ty::U64, BinOp::Shr) => IrBinOp::ShrU,
                    (_, BinOp::Add) => IrBinOp::I64Add,
                    (_, BinOp::Sub) => IrBinOp::I64Sub,
                    (_, BinOp::Mul) => IrBinOp::I64Mul,
                    (_, BinOp::Div) => IrBinOp::I64SDiv,
                    (_, BinOp::Rem) => IrBinOp::I64SRem,
                    (_, BinOp::Lt) => IrBinOp::I64SLt,
                    (_, BinOp::Le) => IrBinOp::I64SLe,
                    (_, BinOp::Gt) => IrBinOp::I64SGt,
                    (_, BinOp::Ge) => IrBinOp::I64SGe,
                    (_, BinOp::BitAnd) => IrBinOp::BitAnd,
                    (_, BinOp::BitOr) => IrBinOp::BitOr,
                    (_, BinOp::BitXor) => IrBinOp::BitXor,
                    (_, BinOp::Shl) => IrBinOp::Shl,
                    (_, BinOp::Shr) => IrBinOp::ShrS,
                    _ => IrBinOp::I64Add,
                };
                IrExpr::BinOp {
                    op: ir_op,
                    lhs: Box::new(lv),
                    rhs: Box::new(rv),
                }
            }
            ExprKind::Call { callee, args, .. } => {
                // Compile-time layout intrinsics `size_of::<T>()` / `align_of::<T>()`
                if let Some(cval) = self.const_eval_i64(expr.span) {
                    return IrExpr::ConstI64(cval);
                }

                // Method call (`obj.method(args...)`) resolved by typechecker
                if let ExprKind::Field { target, .. } = &callee.kind {
                    if let Some(resolved_fn) = self.call_resolution(expr.span) {
                        if let Some(rest) = resolved_fn.strip_prefix("__dyn__")
                            && let Some((tr_name, m_name)) = rest.split_once("__")
                        {
                            return self.lower_dyn_method_call(target, tr_name, m_name, args, &ty, out);
                        }
                        if resolved_fn.starts_with("__method__") {
                            let mname = resolved_fn.rsplit("__").next().unwrap_or("");
                            let recv_ty = self.expr_ty(target);
                            let is_list = matches!(recv_ty, Ty::List(_));
                            let consumes = if is_list {
                                is_list_consuming_method(mname)
                            } else {
                                is_option_consuming_method(mname)
                            };
                            let consume_recv = consumes
                                && (is_list || matches!(recv_ty, Ty::Option(_) | Ty::Result(..)))
                                && self.is_fresh_str_init(target);
                            let kind = resolved_fn
                                .strip_prefix("__method__")
                                .and_then(|r| r.split_once("__"))
                                .map_or("", |(k, _)| k);
                            // Closure literals passed to these methods die with the call: free their env.
                            let closure_args: Vec<&Expr> = if closure_not_retained(kind, mname) {
                                args.iter().filter(|a| matches!(a.kind, ExprKind::Closure { .. })).collect()
                            } else {
                                Vec::new()
                            };
                            if consume_recv || !closure_args.is_empty() {
                                let mark = self.lowerer.overrides.len();
                                let mut recv_tmp = None;
                                if consume_recv {
                                    let tv = self.lower_expr(target, out);
                                    let t = self.alloc_local("__recv_tmp", IrType::I64);
                                    out.push(IrStmt::SetLocal { local: t, value: tv });
                                    self.lowerer.overrides.push(((target.span.start, target.span.end), t));
                                    recv_tmp = Some(t);
                                }
                                let mut env_tmps = Vec::new();
                                for a in &closure_args {
                                    let cv = self.lower_expr(a, out);
                                    let l = self.alloc_local("__clo_env", IrType::I64);
                                    out.push(IrStmt::SetLocal { local: l, value: cv });
                                    self.lowerer.overrides.push(((a.span.start, a.span.end), l));
                                    env_tmps.push(l);
                                }
                                let r = self.lower_builtin_method_call(&resolved_fn, target, args, &ty, out);
                                self.lowerer.overrides.truncate(mark);
                                let res = self.alloc_local("__recv_res", IrType::slot_type(&ty));
                                out.push(IrStmt::SetLocal { local: res, value: r });
                                if let Some(t) = recv_tmp {
                                    if is_list {
                                        // Header and element array go; the elements live on elsewhere.
                                        self.emit_single_drop(t, DropAction::FreeList, out);
                                    } else {
                                        emit_free(IrExpr::LocalGet(t), out);
                                    }
                                }
                                for l in env_tmps {
                                    emit_free(IrExpr::LocalGet(l), out);
                                }
                                return IrExpr::LocalGet(res);
                            }
                            return self.lower_builtin_method_call(&resolved_fn, target, args, &ty, out);
                        }
                        if let Some(&fid) = self.lowerer.fn_ids.get(&resolved_fn) {
                            let mut lowered_args = Vec::with_capacity(1 + args.len());
                            lowered_args.push(self.lower_expr(target, out));
                            for a in args {
                                lowered_args.push(self.lower_expr(a, out));
                            }
                            return IrExpr::Call {
                                fn_id: fid,
                                args: lowered_args,
                                ret_ty: IrType::from_ty(&ty),
                            };
                        }
                    }
                    return IrExpr::ConstI64(0);
                }

                // Generic monomorphized function call resolved by typechecker
                if let Some(resolved_fn) = self.call_resolution(expr.span)
                    && let Some(&fid) = self.lowerer.fn_ids.get(&resolved_fn)
                {
                    let lowered_args: Vec<IrExpr> =
                        args.iter().map(|a| self.lower_expr(a, out)).collect();
                    return IrExpr::Call {
                        fn_id: fid,
                        args: lowered_args,
                        ret_ty: IrType::from_ty(&ty),
                    };
                }

                if let ExprKind::Ident(fn_name) = &callee.kind {
                    // Local variable holding closure / fn value
                    if let Some((lid, var_ty)) = self.lookup_var(fn_name)
                        && let Ty::Fn {
                            params: p_tys,
                            ret: r_ty,
                            ..
                        } = var_ty
                    {
                        let mut all_args = Vec::with_capacity(1 + args.len());
                        all_args.push(IrExpr::LocalGet(lid));
                        for a in args {
                            all_args.push(self.lower_expr(a, out));
                        }
                        let mut param_tys = Vec::with_capacity(1 + p_tys.len());
                        param_tys.push(IrType::I64);
                        for pt in &p_tys {
                            param_tys.push(IrType::slot_type(pt));
                        }
                        let fn_idx = IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(lid)],
                        };
                        return IrExpr::CallIndirect {
                            fn_idx: Box::new(fn_idx),
                            args: all_args,
                            param_tys,
                            ret_ty: IrType::from_ty(&r_ty),
                        };
                    }

                    // Extern "C" function call
                    if let Some(&ext_id) = self.lowerer.extern_ids.get(fn_name) {
                        let lowered_args: Vec<IrExpr> =
                            args.iter().map(|a| self.lower_expr(a, out)).collect();
                        return IrExpr::CallExtern {
                            extern_id: ext_id,
                            args: lowered_args,
                            ret_ty: IrType::from_ty(&ty),
                        };
                    }

                    match fn_name.as_str() {
                        "print" | "println" => {
                            let arg = &args[0];
                            let arg_ty = self.expr_ty(arg);
                            let mut val = self.lower_expr(arg, out);
                            let tmp_str = (arg_ty == Ty::Str && self.is_fresh_str_init(arg)).then(|| {
                                let l = self.alloc_local("__print_tmp", IrType::I64);
                                out.push(IrStmt::SetLocal { local: l, value: val.clone() });
                                l
                            });
                            if let Some(l) = tmp_str {
                                val = IrExpr::LocalGet(l);
                            }
                            let op = match arg_ty {
                                Ty::U64 => BuiltinOp::PrintU64,
                                Ty::F64 => BuiltinOp::PrintF64,
                                Ty::Bool => BuiltinOp::PrintBool,
                                Ty::Str | Ty::Html => BuiltinOp::PrintStr,
                                _ => BuiltinOp::PrintI64,
                            };
                            out.push(IrStmt::Expr(IrExpr::Builtin {
                                op,
                                args: vec![val],
                            }));
                            if fn_name == "println" {
                                out.push(IrStmt::Expr(IrExpr::Builtin {
                                    op: BuiltinOp::PrintNewline,
                                    args: vec![],
                                }));
                            }
                            if let Some(l) = tmp_str {
                                emit_free(IrExpr::LocalGet(l), out);
                            }
                            return IrExpr::ConstI64(0);
                        }
                        "abs" => {
                            let v = self.lower_expr(&args[0], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::AbsI64,
                                args: vec![v],
                            };
                        }
                        "min" => {
                            let a = self.lower_expr(&args[0], out);
                            let b = self.lower_expr(&args[1], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::MinI64,
                                args: vec![a, b],
                            };
                        }
                        "max" => {
                            let a = self.lower_expr(&args[0], out);
                            let b = self.lower_expr(&args[1], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::MaxI64,
                                args: vec![a, b],
                            };
                        }
                        "str_len" => {
                            let s = self.lower_expr(&args[0], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::StrLen,
                                args: vec![s],
                            };
                        }
                        "str_concat" => {
                            let a = self.lower_expr(&args[0], out);
                            let b = self.lower_expr(&args[1], out);
                            return self.emit_str_concat(a, b, out);
                        }
                        "str_eq" => {
                            let a = self.lower_expr(&args[0], out);
                            let b = self.lower_expr(&args[1], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::StrEq,
                                args: vec![a, b],
                            };
                        }
                        "i64_to_str" => {
                            let v = self.lower_expr(&args[0], out);
                            return self.emit_int_to_str(v, true, out);
                        }
                        "u64_to_str" => {
                            let v = self.lower_expr(&args[0], out);
                            return self.emit_int_to_str(v, false, out);
                        }
                        "f64_to_str" => {
                            let v = self.lower_expr(&args[0], out);
                            return IrExpr::Builtin {
                                op: BuiltinOp::F64ToStr,
                                args: vec![v],
                            };
                        }
                        "bool_to_str" => {
                            let b = self.lower_expr(&args[0], out);
                            let res = self.alloc_local("__b2s", IrType::I64);
                            let t_sid = self.lowerer.intern_str("true");
                            let f_sid = self.lowerer.intern_str("false");
                            out.push(IrStmt::If {
                                cond: b,
                                then_body: vec![IrStmt::SetLocal {
                                    local: res,
                                    value: IrExpr::StrConst(t_sid),
                                }],
                                else_body: vec![IrStmt::SetLocal {
                                    local: res,
                                    value: IrExpr::StrConst(f_sid),
                                }],
                            });
                            return IrExpr::LocalGet(res);
                        }
                        "html_to_str" => {
                            return self.lower_expr(&args[0], out);
                        }
                        "text" => {
                            let s = self.lower_expr(&args[0], out);
                            return self.emit_html_escape(s, out);
                        }
                        "on_click" => {
                            let act = self.lower_expr(&args[0], out);
                            let esc = self.emit_html_escape(act, out);
                            let pfx = IrExpr::StrConst(self.lowerer.intern_str("data-ia-click=\""));
                            let sfx = IrExpr::StrConst(self.lowerer.intern_str("\""));
                            let step1 = self.emit_str_concat(pfx, esc, out);
                            return self.emit_str_concat(step1, sfx, out);
                        }
                        "attr" => {
                            let name = self.lower_expr(&args[0], out);
                            let val = self.lower_expr(&args[1], out);
                            let esc = self.emit_html_escape(val, out);
                            let eq_q = IrExpr::StrConst(self.lowerer.intern_str("=\""));
                            let q = IrExpr::StrConst(self.lowerer.intern_str("\""));
                            let s1 = self.emit_str_concat(name, eq_q, out);
                            let s2 = self.emit_str_concat(s1, esc, out);
                            return self.emit_str_concat(s2, q, out);
                        }
                        "h1" => {
                            let s = self.lower_expr(&args[0], out);
                            let esc = self.emit_html_escape(s, out);
                            let open = IrExpr::StrConst(self.lowerer.intern_str("<h1>"));
                            let close = IrExpr::StrConst(self.lowerer.intern_str("</h1>"));
                            let s1 = self.emit_str_concat(open, esc, out);
                            return self.emit_str_concat(s1, close, out);
                        }
                        "p" => {
                            let s = self.lower_expr(&args[0], out);
                            let esc = self.emit_html_escape(s, out);
                            let open = IrExpr::StrConst(self.lowerer.intern_str("<p>"));
                            let close = IrExpr::StrConst(self.lowerer.intern_str("</p>"));
                            let s1 = self.emit_str_concat(open, esc, out);
                            return self.emit_str_concat(s1, close, out);
                        }
                        "btn" => {
                            let label = self.lower_expr(&args[0], out);
                            let action = self.lower_expr(&args[1], out);
                            let esc_act = self.emit_html_escape(action, out);
                            let esc_lbl = self.emit_html_escape(label, out);
                            let p1 = IrExpr::StrConst(
                                self.lowerer.intern_str("<button data-ia-click=\""),
                            );
                            let p2 = IrExpr::StrConst(self.lowerer.intern_str("\">"));
                            let p3 = IrExpr::StrConst(self.lowerer.intern_str("</button>"));
                            let s1 = self.emit_str_concat(p1, esc_act, out);
                            let s2 = self.emit_str_concat(s1, p2, out);
                            let s3 = self.emit_str_concat(s2, esc_lbl, out);
                            return self.emit_str_concat(s3, p3, out);
                        }
                        "el" => {
                            let tag = self.lower_expr(&args[0], out);
                            let attrs = self.lower_expr(&args[1], out);
                            let children = self.lower_expr(&args[2], out);
                            return self.emit_html_el(tag, attrs, children, out);
                        }
                        "div" => {
                            let tag = IrExpr::StrConst(self.lowerer.intern_str("div"));
                            let attrs = self.lower_expr(&args[0], out);
                            let children = self.lower_expr(&args[1], out);
                            return self.emit_html_el(tag, attrs, children, out);
                        }
                        "span" => {
                            let tag = IrExpr::StrConst(self.lowerer.intern_str("span"));
                            let attrs = self.lower_expr(&args[0], out);
                            let children = self.lower_expr(&args[1], out);
                            return self.emit_html_el(tag, attrs, children, out);
                        }
                        "btn_attrs" => {
                            let attrs = self.lower_expr(&args[0], out);
                            let label = self.lower_expr(&args[1], out);
                            let action = self.lower_expr(&args[2], out);
                            let esc_act = self.emit_html_escape(action, out);
                            let esc_lbl = self.emit_html_escape(label, out);
                            let p0 = IrExpr::StrConst(self.lowerer.intern_str("<button "));
                            let p1 = IrExpr::StrConst(self.lowerer.intern_str(" data-ia-click=\""));
                            let p2 = IrExpr::StrConst(self.lowerer.intern_str("\">"));
                            let p3 = IrExpr::StrConst(self.lowerer.intern_str("</button>"));
                            let s1 = self.emit_str_concat(p0, attrs, out);
                            let s2 = self.emit_str_concat(s1, p1, out);
                            let s3 = self.emit_str_concat(s2, esc_act, out);
                            let s4 = self.emit_str_concat(s3, p2, out);
                            let s5 = self.emit_str_concat(s4, esc_lbl, out);
                            return self.emit_str_concat(s5, p3, out);
                        }
                        "input" => {
                            let attrs = self.lower_expr(&args[0], out);
                            let val = self.lower_expr(&args[1], out);
                            let action = self.lower_expr(&args[2], out);
                            let esc_val = self.emit_html_escape(val, out);
                            let esc_act = self.emit_html_escape(action, out);
                            let p0 = IrExpr::StrConst(self.lowerer.intern_str("<input "));
                            let p1 = IrExpr::StrConst(self.lowerer.intern_str(" value=\""));
                            let p2 = IrExpr::StrConst(self.lowerer.intern_str("\" data-ia-input=\""));
                            let p3 = IrExpr::StrConst(self.lowerer.intern_str("\" />"));
                            let s1 = self.emit_str_concat(p0, attrs, out);
                            let s2 = self.emit_str_concat(s1, p1, out);
                            let s3 = self.emit_str_concat(s2, esc_val, out);
                            let s4 = self.emit_str_concat(s3, p2, out);
                            let s5 = self.emit_str_concat(s4, esc_act, out);
                            return self.emit_str_concat(s5, p3, out);
                        }
                        "on_input" => {
                            let act = self.lower_expr(&args[0], out);
                            let esc_act = self.emit_html_escape(act, out);
                            let open = IrExpr::StrConst(self.lowerer.intern_str("data-ia-input=\""));
                            let close = IrExpr::StrConst(self.lowerer.intern_str("\""));
                            let s1 = self.emit_str_concat(open, esc_act, out);
                            return self.emit_str_concat(s1, close, out);
                        }
                        "on_submit" => {
                            let act = self.lower_expr(&args[0], out);
                            let esc_act = self.emit_html_escape(act, out);
                            let open = IrExpr::StrConst(self.lowerer.intern_str("data-ia-submit=\""));
                            let close = IrExpr::StrConst(self.lowerer.intern_str("\""));
                            let s1 = self.emit_str_concat(open, esc_act, out);
                            return self.emit_str_concat(s1, close, out);
                        }
                        "attrs_join" => {
                            let xs = self.lower_expr(&args[0], out);
                            let l = self.alloc_local("__aj_l", IrType::I64);
                            let len = self.alloc_local("__aj_len", IrType::I64);
                            let data = self.alloc_local("__aj_d", IrType::I64);
                            let idx = self.alloc_local("__aj_i", IrType::I64);
                            let acc = self.alloc_local("__aj_acc", IrType::I64);
                            let cur_s = self.alloc_local("__aj_s", IrType::I64);
                            let empty_sid = self.lowerer.intern_str("");
                            let sp_sid = self.lowerer.intern_str(" ");
                            out.push(IrStmt::SetLocal { local: l, value: xs });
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
                                value: IrExpr::StrConst(empty_sid),
                            });
                            out.push(IrStmt::SetLocal {
                                local: idx,
                                value: IrExpr::ConstI64(0),
                            });
                            let mut non_empty = Vec::new();
                            let mut sp_cat = Vec::new();
                            let cat1 = self.emit_str_concat(
                                IrExpr::LocalGet(acc),
                                IrExpr::StrConst(sp_sid),
                                &mut sp_cat,
                            );
                            sp_cat.push(IrStmt::SetLocal { local: acc, value: cat1 });
                            non_empty.push(IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64SGt,
                                    lhs: Box::new(IrExpr::Builtin {
                                        op: BuiltinOp::LoadI64(0),
                                        args: vec![IrExpr::LocalGet(acc)],
                                    }),
                                    rhs: Box::new(IrExpr::ConstI64(0)),
                                },
                                then_body: sp_cat,
                                else_body: vec![],
                            });
                            let cat2 = self.emit_str_concat(
                                IrExpr::LocalGet(acc),
                                IrExpr::LocalGet(cur_s),
                                &mut non_empty,
                            );
                            non_empty.push(IrStmt::SetLocal { local: acc, value: cat2 });
                            out.push(IrStmt::Loop(vec![
                                IrStmt::If {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SGe,
                                        lhs: Box::new(IrExpr::LocalGet(idx)),
                                        rhs: Box::new(IrExpr::LocalGet(len)),
                                    },
                                    then_body: vec![IrStmt::Break],
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: cur_s,
                                    value: IrExpr::Builtin {
                                        op: BuiltinOp::LoadI64(0),
                                        args: vec![IrExpr::BinOp {
                                            op: IrBinOp::I64Add,
                                            lhs: Box::new(IrExpr::LocalGet(data)),
                                            rhs: Box::new(IrExpr::BinOp {
                                                op: IrBinOp::I64Mul,
                                                lhs: Box::new(IrExpr::LocalGet(idx)),
                                                rhs: Box::new(IrExpr::ConstI64(8)),
                                            }),
                                        }],
                                    },
                                },
                                IrStmt::If {
                                    cond: IrExpr::BinOp {
                                        op: IrBinOp::I64SGt,
                                        lhs: Box::new(IrExpr::Builtin {
                                            op: BuiltinOp::LoadI64(0),
                                            args: vec![IrExpr::LocalGet(cur_s)],
                                        }),
                                        rhs: Box::new(IrExpr::ConstI64(0)),
                                    },
                                    then_body: non_empty,
                                    else_body: vec![],
                                },
                                IrStmt::SetLocal {
                                    local: idx,
                                    value: IrExpr::BinOp {
                                        op: IrBinOp::I64Add,
                                        lhs: Box::new(IrExpr::LocalGet(idx)),
                                        rhs: Box::new(IrExpr::ConstI64(1)),
                                    },
                                },
                            ]));
                            return IrExpr::LocalGet(acc);
                        }
                        other if self.is_jalon2_builtin(other) => {
                            return self.lower_jalon2_builtin(other, args, &ty, out);
                        }
                        other if self.is_v2_builtin(other) => {
                            return self.lower_v2_builtin(other, args, &ty, out);
                        }
                        _ => {
                            if let Some(&fid) = self.lowerer.fn_ids.get(fn_name) {
                                let borrowed = self.lowerer.borrowed_params.get(fn_name).cloned();
                                let mut temps = Vec::new();
                                let mut lowered_args = Vec::with_capacity(args.len());
                                for (i, a) in args.iter().enumerate() {
                                    let v = self.lower_expr(a, out);
                                    let owned_tmp = borrowed.as_ref().is_some_and(|b| b.get(i) == Some(&true))
                                        && match self.expr_ty(a) {
                                            Ty::Str => true,
                                            Ty::Struct(s) => !self.lowerer.checked.drop_types.contains(&s),
                                            _ => false,
                                        }
                                        && self.is_fresh_str_init(a);
                                    if owned_tmp {
                                        let l = self.alloc_local("__arg_tmp", IrType::I64);
                                        out.push(IrStmt::SetLocal { local: l, value: v });
                                        temps.push(l);
                                        lowered_args.push(IrExpr::LocalGet(l));
                                    } else {
                                        lowered_args.push(v);
                                    }
                                }
                                let call = IrExpr::Call {
                                    fn_id: fid,
                                    args: lowered_args,
                                    ret_ty: IrType::from_ty(&ty),
                                };
                                if temps.is_empty() {
                                    return call;
                                }
                                let res = if ty == Ty::Unit {
                                    out.push(IrStmt::Expr(call));
                                    IrExpr::ConstI64(0)
                                } else {
                                    let r = self.alloc_local("__call_res", IrType::slot_type(&ty));
                                    out.push(IrStmt::SetLocal { local: r, value: call });
                                    IrExpr::LocalGet(r)
                                };
                                for l in temps {
                                    emit_free(IrExpr::LocalGet(l), out);
                                }
                                return res;
                            }
                            return IrExpr::ConstI64(0);
                        }
                    }
                }

                // Arbitrary indirect callee expression (e.g., `(|x| x + 1)(5)`)
                let callee_ty = self.expr_ty(callee);
                let cptr = self.lower_expr(callee, out);
                let cptr_loc = self.alloc_local("__ind_c", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: cptr_loc,
                    value: cptr,
                });
                let (p_tys, r_ty) = match callee_ty {
                    Ty::Fn { params, ret, .. } => (params, *ret),
                    _ => (vec![], ty),
                };
                let mut all_args = Vec::with_capacity(1 + args.len());
                all_args.push(IrExpr::LocalGet(cptr_loc));
                for a in args {
                    all_args.push(self.lower_expr(a, out));
                }
                let mut param_tys = Vec::with_capacity(1 + p_tys.len());
                param_tys.push(IrType::I64);
                for pt in &p_tys {
                    param_tys.push(IrType::slot_type(pt));
                }
                let fn_idx = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(cptr_loc)],
                };
                IrExpr::CallIndirect {
                    fn_idx: Box::new(fn_idx),
                    args: all_args,
                    param_tys,
                    ret_ty: IrType::from_ty(&r_ty),
                }
            }
            ExprKind::StructLit { name, fields, .. } => {
                let effective_name = self
                    .nominal_resolution(expr.span)
                    .unwrap_or_else(|| name.clone());
                let def = self.lowerer.checked.structs[&effective_name].clone();
                let size = def.total_size.max(8) as i64;
                let ptr_loc = self.alloc_local("__struct", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: ptr_loc,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(size)],
                    },
                });
                for (fname, fexpr) in fields {
                    if fname == ".." {
                        // `..base`: copy the fields that are not written explicitly.
                        let bv = self.lower_expr(fexpr, out);
                        let base = self.alloc_local("__struct_base", IrType::I64);
                        out.push(IrStmt::SetLocal { local: base, value: bv });
                        for (dname, _) in &def.fields {
                            if fields.iter().any(|(n, _)| n == dname) {
                                continue;
                            }
                            if let Some((fl, fty)) = self.struct_field_info(&effective_name, dname) {
                                let v = self.emit_layout_load(IrExpr::LocalGet(base), &fl, &fty);
                                self.emit_layout_store(IrExpr::LocalGet(ptr_loc), &fl, &fty, v, out);
                            }
                        }
                        continue;
                    }
                    let fval = self.lower_expr(fexpr, out);
                    if let Some((fl, fty)) = self.struct_field_info(&effective_name, fname) {
                        self.emit_layout_store(IrExpr::LocalGet(ptr_loc), &fl, &fty, fval, out);
                    }
                }
                IrExpr::LocalGet(ptr_loc)
            }
            ExprKind::Field { target, field } => {
                let target_ty = self.expr_ty(target);
                let ptr = self.lower_expr(target, out);
                if let Ty::Struct(sname) = target_ty
                    && let Some((fl, fty)) = self.struct_field_info(&sname, field)
                {
                    return self.emit_layout_load(ptr, &fl, &fty);
                }
                IrExpr::ConstI64(0)
            }
            ExprKind::TupleLit(items) => {
                let elem_tys = match &ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => items.iter().map(|it| self.expr_ty(it)).collect(),
                };
                let size = (items.len().max(1) * 8) as i64;
                let ptr_loc = self.alloc_local("__tup", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: ptr_loc,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(size)],
                    },
                });
                for (i, it) in items.iter().enumerate() {
                    let fval = self.lower_expr(it, out);
                    let fty = elem_tys.get(i).cloned().unwrap_or(Ty::I64);
                    let offset = (i * 8) as i32;
                    if IrType::slot_type(&fty) == IrType::F64 {
                        out.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr_loc),
                            offset,
                            value: fval,
                        });
                    } else {
                        out.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr_loc),
                            offset,
                            value: fval,
                        });
                    }
                }
                IrExpr::LocalGet(ptr_loc)
            }
            ExprKind::TupleIndex { target, index } => {
                let target_ty = self.expr_ty(target);
                let ptr = self.lower_expr(target, out);
                let elem_ty = match target_ty {
                    Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Ty::I64),
                    _ => Ty::I64,
                };
                let offset = (index * 8) as i32;
                let op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(offset)
                } else {
                    BuiltinOp::LoadI64(offset)
                };
                IrExpr::Builtin {
                    op,
                    args: vec![ptr],
                }
            }
            ExprKind::EnumLit {
                enum_name,
                variant,
                args,
                ..
            } => {
                // Associated function call (e.g. `Point::new(1, 2)` or `Pair<i64, str>::new(...)`)
                if let Some(resolved_fn) = self.call_resolution(expr.span)
                    && let Some(&fid) = self.lowerer.fn_ids.get(&resolved_fn)
                {
                    let lowered_args: Vec<IrExpr> =
                        args.iter().map(|a| self.lower_expr(a, out)).collect();
                    return IrExpr::Call {
                        fn_id: fid,
                        args: lowered_args,
                        ret_ty: IrType::from_ty(&ty),
                    };
                }

                let effective_enum = self
                    .nominal_resolution(expr.span)
                    .unwrap_or_else(|| enum_name.clone());
                let def = self.lowerer.checked.enums[&effective_enum].clone();
                let (tag, field_tys) = def
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, (v, _))| v == variant)
                    .map(|(i, (_, ft))| (i as i64, ft.clone()))
                    .unwrap_or((0, vec![]));
                let size = ((field_tys.len() + 1) * 8) as i64;
                let ptr_loc = self.alloc_local("__enum", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: ptr_loc,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(size)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ptr_loc),
                    offset: 0,
                    value: IrExpr::ConstI64(tag),
                });
                for (i, (arg, fty)) in args.iter().zip(field_tys.iter()).enumerate() {
                    let val = self.lower_expr(arg, out);
                    let offset = ((i + 1) * 8) as i32;
                    if IrType::slot_type(fty) == IrType::F64 {
                        out.push(IrStmt::StoreF64 {
                            ptr: IrExpr::LocalGet(ptr_loc),
                            offset,
                            value: val,
                        });
                    } else {
                        out.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(ptr_loc),
                            offset,
                            value: val,
                        });
                    }
                }
                IrExpr::LocalGet(ptr_loc)
            }
            ExprKind::Ok(inner) | ExprKind::Some(inner) => {
                let inner_ty = self.expr_ty(inner);
                let val = self.lower_expr(inner, out);
                self.alloc_tagged_1(0, &inner_ty, val, out)
            }
            ExprKind::Err(inner) => {
                let inner_ty = self.expr_ty(inner);
                let val = self.lower_expr(inner, out);
                self.alloc_tagged_1(1, &inner_ty, val, out)
            }
            ExprKind::None => self.alloc_none(out),
            ExprKind::Try(inner) => {
                let inner_ty = self.expr_ty(inner);
                let scr_val = self.lower_expr(inner, out);
                let scr_loc = self.alloc_local("__try", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: scr_loc,
                    value: scr_val,
                });
                let tag = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(scr_loc)],
                };
                let mut early_ret = Vec::new();
                self.emit_return_with_ensures(Some(IrExpr::LocalGet(scr_loc)), &mut early_ret);
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(tag),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: early_ret,
                    else_body: vec![],
                });
                let ok_ty = match inner_ty {
                    Ty::Result(ok_t, _) => *ok_t,
                    Ty::Option(t) => *t,
                    _ => Ty::I64,
                };
                let load_op = if IrType::slot_type(&ok_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                IrExpr::Builtin {
                    op: load_op,
                    args: vec![IrExpr::LocalGet(scr_loc)],
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let c = self.lower_expr(cond, out);
                let res_loc = if ty != Ty::Unit {
                    Some(self.alloc_local("__if", IrType::slot_type(&ty)))
                } else {
                    None
                };
                let mut then_stmts = Vec::new();
                if let Some(tv) = self.lower_block_stmts(then_branch, &mut then_stmts)
                    && let Some(rl) = res_loc
                {
                    then_stmts.push(IrStmt::SetLocal {
                        local: rl,
                        value: tv,
                    });
                }
                let mut else_stmts = Vec::new();
                if let Some(el) = else_branch {
                    let ev = self.lower_expr(el, &mut else_stmts);
                    if let Some(rl) = res_loc {
                        else_stmts.push(IrStmt::SetLocal {
                            local: rl,
                            value: ev,
                        });
                    }
                }
                out.push(IrStmt::If {
                    cond: c,
                    then_body: then_stmts,
                    else_body: else_stmts,
                });
                res_loc.map(IrExpr::LocalGet).unwrap_or(IrExpr::ConstI64(0))
            }
            ExprKind::IfLet {
                pattern,
                value,
                then_branch,
                else_branch,
            } => {
                let val_ty = self.expr_ty(value);
                let val_expr = self.lower_expr(value, out);
                let val_loc = self.alloc_local("__iflet_v", IrType::slot_type(&val_ty));
                out.push(IrStmt::SetLocal {
                    local: val_loc,
                    value: val_expr,
                });
                let res_loc = if ty != Ty::Unit {
                    Some(self.alloc_local("__iflet_r", IrType::slot_type(&ty)))
                } else {
                    None
                };
                let mut cond_stmts = Vec::new();
                let mut then_stmts = Vec::new();
                self.push_scope();
                let cond = self.lower_pattern_test(
                    pattern,
                    val_loc,
                    &val_ty,
                    &mut cond_stmts,
                    &mut then_stmts,
                );
                if let Some(tv) = self.lower_block_stmts(then_branch, &mut then_stmts)
                    && let Some(rl) = res_loc
                {
                    then_stmts.push(IrStmt::SetLocal {
                        local: rl,
                        value: tv,
                    });
                }
                self.pop_scope();
                let mut else_stmts = Vec::new();
                if let Some(el) = else_branch {
                    let ev = self.lower_expr(el, &mut else_stmts);
                    if let Some(rl) = res_loc {
                        else_stmts.push(IrStmt::SetLocal {
                            local: rl,
                            value: ev,
                        });
                    }
                }
                out.extend(cond_stmts);
                match cond {
                    None => out.extend(then_stmts),
                    Some(c) => out.push(IrStmt::If {
                        cond: c,
                        then_body: then_stmts,
                        else_body: else_stmts,
                    }),
                }
                if matches!(val_ty, Ty::Option(_) | Ty::Result(..))
                    && self.is_fresh_str_init(value)
                    && !pattern_binds_whole(pattern)
                {
                    emit_free(IrExpr::LocalGet(val_loc), out);
                }
                res_loc.map(IrExpr::LocalGet).unwrap_or(IrExpr::ConstI64(0))
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr_ty = self.expr_ty(scrutinee);
                let scr_val = self.lower_expr(scrutinee, out);
                let scr_loc = self.alloc_local("__match", IrType::slot_type(&scr_ty));
                out.push(IrStmt::SetLocal {
                    local: scr_loc,
                    value: scr_val,
                });
                let res_loc = if ty != Ty::Unit {
                    Some(self.alloc_local("__match_res", IrType::slot_type(&ty)))
                } else {
                    None
                };
                let chain = self.lower_match_arms(scr_loc, &scr_ty, arms, res_loc);
                out.extend(chain);
                // `match m.get(k) { ... }`: arms only extract payloads, so the wrapper dies here.
                if matches!(scr_ty, Ty::Option(_) | Ty::Result(..))
                    && self.is_fresh_str_init(scrutinee)
                    && !arms.iter().any(|a| pattern_binds_whole(&a.pattern))
                {
                    emit_free(IrExpr::LocalGet(scr_loc), out);
                }
                res_loc.map(IrExpr::LocalGet).unwrap_or(IrExpr::ConstI64(0))
            }
            ExprKind::Block(b) => self
                .lower_block_stmts(b, out)
                .unwrap_or(IrExpr::ConstI64(0)),
            ExprKind::Index { target, index } => {
                let target_ty = self.expr_ty(target);
                if let ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } = &index.kind
                {
                    let tval = self.lower_expr(target, out);
                    let tloc = self.alloc_local("__sl_t", IrType::I64);
                    out.push(IrStmt::SetLocal {
                        local: tloc,
                        value: tval,
                    });
                    let sv = self.lower_expr(start, out);
                    let raw_ev = self.lower_expr(end, out);
                    let ev = if *inclusive {
                        IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(raw_ev),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        }
                    } else {
                        raw_ev
                    };
                    return match target_ty {
                        Ty::List(_) => self.emit_make_subslice(
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(16),
                                args: vec![IrExpr::LocalGet(tloc)],
                            },
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(tloc)],
                            },
                            sv,
                            ev,
                            out,
                        ),
                        Ty::Array(_, n) => self.emit_make_subslice(
                            IrExpr::LocalGet(tloc),
                            IrExpr::ConstI64(n as i64),
                            sv,
                            ev,
                            out,
                        ),
                        Ty::Slice(_) => self.emit_make_subslice(
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(tloc)],
                            },
                            IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(8),
                                args: vec![IrExpr::LocalGet(tloc)],
                            },
                            sv,
                            ev,
                            out,
                        ),
                        _ => IrExpr::ConstI64(0),
                    };
                }
                let lptr = self.lower_expr(target, out);
                let idx = self.lower_expr(index, out);
                match target_ty {
                    Ty::List(e) => self.emit_list_index(lptr, idx, &e, out),
                    Ty::Array(e, n) => {
                        let pl = self.alloc_local("__ai_p", IrType::I64);
                        let il = self.alloc_local("__ai_i", IrType::I64);
                        out.push(IrStmt::SetLocal { local: pl, value: lptr });
                        out.push(IrStmt::SetLocal { local: il, value: idx });
                        let msg = self.lowerer.intern_str("array index out of bounds");
                        out.push(IrStmt::TrapIfFalse {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SGe,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            msg,
                        });
                        out.push(IrStmt::TrapIfFalse {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SLt,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::ConstI64(n as i64)),
                            },
                            msg,
                        });
                        let addr = IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(pl)),
                            rhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                        };
                        let load_op = if IrType::slot_type(&e) == IrType::F64 {
                            BuiltinOp::LoadF64(0)
                        } else {
                            BuiltinOp::LoadI64(0)
                        };
                        IrExpr::Builtin {
                            op: load_op,
                            args: vec![addr],
                        }
                    }
                    Ty::Slice(e) => {
                        let sl = self.alloc_local("__si_s", IrType::I64);
                        let il = self.alloc_local("__si_i", IrType::I64);
                        let len = self.alloc_local("__si_len", IrType::I64);
                        out.push(IrStmt::SetLocal { local: sl, value: lptr });
                        out.push(IrStmt::SetLocal { local: il, value: idx });
                        out.push(IrStmt::SetLocal {
                            local: len,
                            value: IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(8),
                                args: vec![IrExpr::LocalGet(sl)],
                            },
                        });
                        let msg = self.lowerer.intern_str("slice index out of bounds");
                        out.push(IrStmt::TrapIfFalse {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SGe,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            msg,
                        });
                        out.push(IrStmt::TrapIfFalse {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SLt,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::LocalGet(len)),
                            },
                            msg,
                        });
                        let addr = IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(sl)],
                            }),
                            rhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(il)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                        };
                        let load_op = if IrType::slot_type(&e) == IrType::F64 {
                            BuiltinOp::LoadF64(0)
                        } else {
                            BuiltinOp::LoadI64(0)
                        };
                        IrExpr::Builtin {
                            op: load_op,
                            args: vec![addr],
                        }
                    }
                    _ => self.emit_list_index(lptr, idx, &Ty::I64, out),
                }
            }
            ExprKind::ListLit(items) => {
                if let Ty::Array(elem_ty, _) = &ty {
                    let elem_ty = elem_ty.as_ref().clone();
                    let size = (items.len().max(1) * 8) as i64;
                    let ptr = self.alloc_local("__arr", IrType::I64);
                    out.push(IrStmt::SetLocal {
                        local: ptr,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::Alloc,
                            args: vec![IrExpr::ConstI64(size)],
                        },
                    });
                    for (i, item) in items.iter().enumerate() {
                        let v = self.lower_expr(item, out);
                        let off = (i * 8) as i32;
                        if IrType::slot_type(&elem_ty) == IrType::F64 {
                            out.push(IrStmt::StoreF64 {
                                ptr: IrExpr::LocalGet(ptr),
                                offset: off,
                                value: v,
                            });
                        } else {
                            out.push(IrStmt::StoreI64 {
                                ptr: IrExpr::LocalGet(ptr),
                                offset: off,
                                value: v,
                            });
                        }
                    }
                    return IrExpr::LocalGet(ptr);
                }
                let elem_ty = match &ty {
                    Ty::List(e) => e.as_ref().clone(),
                    _ => Ty::I64,
                };
                let cap = items.len().max(4) as i64;
                let hdr = self.emit_list_alloc(items.len() as i64, cap, out);
                let data_loc = self.alloc_local("__lit_data", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: data_loc,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(hdr)],
                    },
                });
                for (i, item) in items.iter().enumerate() {
                    let v = self.lower_expr(item, out);
                    let addr = IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(data_loc)),
                        rhs: Box::new(IrExpr::ConstI64((i * 8) as i64)),
                    };
                    if IrType::slot_type(&elem_ty) == IrType::F64 {
                        out.push(IrStmt::StoreF64 {
                            ptr: addr,
                            offset: 0,
                            value: v,
                        });
                    } else {
                        out.push(IrStmt::StoreI64 {
                            ptr: addr,
                            offset: 0,
                            value: v,
                        });
                    }
                }
                IrExpr::LocalGet(hdr)
            }
            ExprKind::ArrayRepeat { value, len } => {
                let elem_ty = match &ty {
                    Ty::Array(e, _) => e.as_ref().clone(),
                    _ => self.expr_ty(value),
                };
                let v = self.lower_expr(value, out);
                let vloc = self.alloc_local("__ar_v", IrType::slot_type(&elem_ty));
                let ptr = self.alloc_local("__ar_p", IrType::I64);
                let idx = self.alloc_local("__ar_i", IrType::I64);
                let size = ((*len).max(1) * 8) as i64;
                out.push(IrStmt::SetLocal { local: vloc, value: v });
                out.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(size)],
                    },
                });
                out.push(IrStmt::SetLocal { local: idx, value: IrExpr::ConstI64(0) });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(ptr)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let store = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    IrStmt::StoreF64 { ptr: addr, offset: 0, value: IrExpr::LocalGet(vloc) }
                } else {
                    IrStmt::StoreI64 { ptr: addr, offset: 0, value: IrExpr::LocalGet(vloc) }
                };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(*len as i64)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    store,
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(ptr)
            }
            ExprKind::Await(inner) => self.emit_block_on(inner, &ty, out),
            ExprKind::Range { .. } => IrExpr::ConstI64(0),
        }
    }

    fn alloc_tagged_1(
        &mut self,
        tag: i64,
        payload_ty: &Ty,
        payload: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let ptr_loc = self.alloc_local("__tagged", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: ptr_loc,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(16)],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(ptr_loc),
            offset: 0,
            value: IrExpr::ConstI64(tag),
        });
        if IrType::slot_type(payload_ty) == IrType::F64 {
            out.push(IrStmt::StoreF64 {
                ptr: IrExpr::LocalGet(ptr_loc),
                offset: 8,
                value: payload,
            });
        } else {
            out.push(IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(ptr_loc),
                offset: 8,
                value: payload,
            });
        }
        IrExpr::LocalGet(ptr_loc)
    }

    fn lower_match_arms(
        &mut self,
        scr_loc: LocalId,
        scr_ty: &Ty,
        arms: &[MatchArm],
        res_loc: Option<LocalId>,
    ) -> Vec<IrStmt> {
        let Some((first, rest)) = arms.split_first() else {
            let msg = self.lowerer.intern_str("non-exhaustive match reached at runtime");
            return vec![IrStmt::TrapIfFalse {
                cond: IrExpr::ConstI64(0),
                msg,
            }];
        };

        let mut cond_stmts = Vec::new();
        let mut bind_stmts = Vec::new();
        self.push_scope();
        let cond = self.lower_pattern_test(
            &first.pattern,
            scr_loc,
            scr_ty,
            &mut cond_stmts,
            &mut bind_stmts,
        );

        match &first.guard {
            None => {
                let body_val = self.lower_expr(&first.body, &mut bind_stmts);
                if let Some(rl) = res_loc {
                    bind_stmts.push(IrStmt::SetLocal {
                        local: rl,
                        value: body_val,
                    });
                } else {
                    keep_effects(body_val, &mut bind_stmts);
                }
                self.pop_scope();

                match cond {
                    None => {
                        // Irrefutable pattern (`_` or bare identifier)
                        cond_stmts.extend(bind_stmts);
                        cond_stmts
                    }
                    Some(c) => {
                        let else_body = self.lower_match_arms(scr_loc, scr_ty, rest, res_loc);
                        cond_stmts.push(IrStmt::If {
                            cond: c,
                            then_body: bind_stmts,
                            else_body,
                        });
                        cond_stmts
                    }
                }
            }
            Some(guard) => {
                let guard_val = self.lower_expr(guard, &mut bind_stmts);
                let mut body_stmts = Vec::new();
                let body_val = self.lower_expr(&first.body, &mut body_stmts);
                if let Some(rl) = res_loc {
                    body_stmts.push(IrStmt::SetLocal {
                        local: rl,
                        value: body_val,
                    });
                } else {
                    keep_effects(body_val, &mut body_stmts);
                }
                self.pop_scope();

                let else_body = self.lower_match_arms(scr_loc, scr_ty, rest, res_loc);
                match cond {
                    None => {
                        cond_stmts.extend(bind_stmts);
                        cond_stmts.push(IrStmt::If {
                            cond: guard_val,
                            then_body: body_stmts,
                            else_body,
                        });
                        cond_stmts
                    }
                    Some(c) => {
                        let matched_loc = self.alloc_local("__match_ok", IrType::I64);
                        cond_stmts.push(IrStmt::SetLocal {
                            local: matched_loc,
                            value: IrExpr::ConstI64(0),
                        });
                        body_stmts.insert(
                            0,
                            IrStmt::SetLocal {
                                local: matched_loc,
                                value: IrExpr::ConstI64(1),
                            },
                        );
                        bind_stmts.push(IrStmt::If {
                            cond: guard_val,
                            then_body: body_stmts,
                            else_body: vec![],
                        });
                        cond_stmts.push(IrStmt::If {
                            cond: c,
                            then_body: bind_stmts,
                            else_body: vec![],
                        });
                        cond_stmts.push(IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Eq,
                                lhs: Box::new(IrExpr::LocalGet(matched_loc)),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: else_body,
                            else_body: vec![],
                        });
                        cond_stmts
                    }
                }
            }
        }
    }

    /// Returns `None` if pattern is irrefutable, or `Some(bool_cond)` if guarded.
    fn lower_pattern_test(
        &mut self,
        pat: &Pattern,
        val_loc: LocalId,
        ty: &Ty,
        cond_stmts: &mut Vec<IrStmt>,
        bind_stmts: &mut Vec<IrStmt>,
    ) -> Option<IrExpr> {
        match &pat.kind {
            PatternKind::Wildcard => None,
            PatternKind::Ident(name) => {
                self.bind_var(name.clone(), val_loc, ty.clone());
                None
            }
            PatternKind::IntLit(v) => Some(IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::LocalGet(val_loc)),
                rhs: Box::new(IrExpr::ConstI64(*v)),
            }),
            PatternKind::BoolLit(b) => Some(IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::LocalGet(val_loc)),
                rhs: Box::new(IrExpr::ConstI64(i64::from(*b))),
            }),
            PatternKind::StrLit(s) => {
                let sid = self.lowerer.intern_str(s);
                Some(IrExpr::Builtin {
                    op: BuiltinOp::StrEq,
                    args: vec![IrExpr::LocalGet(val_loc), IrExpr::StrConst(sid)],
                })
            }
            PatternKind::Ok(inner) => {
                let ok_ty = match ty {
                    Ty::Result(ok_t, _) => ok_t.as_ref().clone(),
                    _ => Ty::I64,
                };
                self.lower_tagged_pattern(val_loc, 0, &[(inner.as_ref(), ok_ty)], cond_stmts, bind_stmts)
            }
            PatternKind::Err(inner) => {
                let err_ty = match ty {
                    Ty::Result(_, err_t) => err_t.as_ref().clone(),
                    _ => Ty::I64,
                };
                self.lower_tagged_pattern(val_loc, 1, &[(inner.as_ref(), err_ty)], cond_stmts, bind_stmts)
            }
            PatternKind::Some(inner) => {
                let inner_ty = match ty {
                    Ty::Option(t) => t.as_ref().clone(),
                    _ => Ty::I64,
                };
                self.lower_tagged_pattern(val_loc, 0, &[(inner.as_ref(), inner_ty)], cond_stmts, bind_stmts)
            }
            PatternKind::None => {
                let tag = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(val_loc)],
                };
                Some(IrExpr::BinOp {
                    op: IrBinOp::I64Eq,
                    lhs: Box::new(tag),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                })
            }
            PatternKind::EnumVariant {
                enum_name,
                variant,
                args,
            } => {
                let effective_enum = match ty {
                    Ty::Enum(n) => n.as_str(),
                    _ => enum_name.as_str(),
                };
                let def = self.lowerer.checked.enums[effective_enum].clone();
                let (tag, field_tys) = def
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, (v, _))| v == variant)
                    .map(|(i, (_, ft))| (i as i64, ft.clone()))
                    .unwrap_or((0, vec![]));
                let pairs: Vec<(&Pattern, Ty)> = args.iter().zip(field_tys).collect();
                self.lower_tagged_pattern(val_loc, tag, &pairs, cond_stmts, bind_stmts)
            }
            PatternKind::Struct { name, fields } => {
                let effective_struct = match ty {
                    Ty::Struct(n) => n.as_str(),
                    _ => name.as_str(),
                };
                let mut overall_cond: Option<IrExpr> = None;
                for (fname, fpat) in fields {
                    let Some((fl, fty)) = self.struct_field_info(effective_struct, fname)
                    else {
                        continue;
                    };
                    let field_loc = self.alloc_local("__s_pat", IrType::slot_type(&fty));
                    let load_expr = self.emit_layout_load(IrExpr::LocalGet(val_loc), &fl, &fty);
                    match &fpat.kind {
                        PatternKind::Wildcard => {}
                        PatternKind::Ident(bname) => {
                            bind_stmts.push(IrStmt::SetLocal {
                                local: field_loc,
                                value: load_expr,
                            });
                            self.bind_var(bname.clone(), field_loc, fty);
                        }
                        _ => {
                            cond_stmts.push(IrStmt::SetLocal {
                                local: field_loc,
                                value: load_expr,
                            });
                            if let Some(sub_cond) = self.lower_pattern_test(
                                fpat,
                                field_loc,
                                &fty,
                                cond_stmts,
                                bind_stmts,
                            ) {
                                overall_cond = Some(match overall_cond {
                                    None => sub_cond,
                                    Some(prev) => IrExpr::BinOp {
                                        op: IrBinOp::BitAnd,
                                        lhs: Box::new(prev),
                                        rhs: Box::new(sub_cond),
                                    },
                                });
                            }
                        }
                    }
                }
                overall_cond
            }
            PatternKind::Tuple(elems) => {
                let elem_tys = match ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => Vec::new(),
                };
                let mut overall_cond: Option<IrExpr> = None;
                for (i, epat) in elems.iter().enumerate() {
                    let fty = elem_tys.get(i).cloned().unwrap_or(Ty::I64);
                    let offset = (i * 8) as i32;
                    let load_op = if IrType::slot_type(&fty) == IrType::F64 {
                        BuiltinOp::LoadF64(offset)
                    } else {
                        BuiltinOp::LoadI64(offset)
                    };
                    let field_loc = self.alloc_local("__t_pat", IrType::slot_type(&fty));
                    let load_expr = IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(val_loc)],
                    };
                    match &epat.kind {
                        PatternKind::Wildcard => {}
                        PatternKind::Ident(bname) => {
                            bind_stmts.push(IrStmt::SetLocal {
                                local: field_loc,
                                value: load_expr,
                            });
                            self.bind_var(bname.clone(), field_loc, fty);
                        }
                        _ => {
                            cond_stmts.push(IrStmt::SetLocal {
                                local: field_loc,
                                value: load_expr,
                            });
                            if let Some(sub_cond) = self.lower_pattern_test(
                                epat,
                                field_loc,
                                &fty,
                                cond_stmts,
                                bind_stmts,
                            ) {
                                overall_cond = Some(match overall_cond {
                                    None => sub_cond,
                                    Some(prev) => IrExpr::BinOp {
                                        op: IrBinOp::BitAnd,
                                        lhs: Box::new(prev),
                                        rhs: Box::new(sub_cond),
                                    },
                                });
                            }
                        }
                    }
                }
                overall_cond
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let (ge_op, hi_op) = if *ty == Ty::U64 {
                    (
                        IrBinOp::I64UGe,
                        if *inclusive {
                            IrBinOp::I64ULe
                        } else {
                            IrBinOp::I64ULt
                        },
                    )
                } else {
                    (
                        IrBinOp::I64SGe,
                        if *inclusive {
                            IrBinOp::I64SLe
                        } else {
                            IrBinOp::I64SLt
                        },
                    )
                };
                Some(IrExpr::BinOp {
                    op: IrBinOp::BitAnd,
                    lhs: Box::new(IrExpr::BinOp {
                        op: ge_op,
                        lhs: Box::new(IrExpr::LocalGet(val_loc)),
                        rhs: Box::new(IrExpr::ConstI64(*start)),
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: hi_op,
                        lhs: Box::new(IrExpr::LocalGet(val_loc)),
                        rhs: Box::new(IrExpr::ConstI64(*end)),
                    }),
                })
            }
            PatternKind::Or(alts) => {
                if alts.is_empty() {
                    return Some(IrExpr::ConstI64(0));
                }
                let or_ok = self.alloc_local("__or_ok", IrType::I64);
                cond_stmts.push(IrStmt::SetLocal {
                    local: or_ok,
                    value: IrExpr::ConstI64(0),
                });
                let mut shared_bindings: Vec<(String, LocalId, Ty)> = Vec::new();
                for (i, alt) in alts.iter().enumerate() {
                    let mut alt_cond_stmts = Vec::new();
                    let mut alt_bind_stmts = Vec::new();
                    self.push_scope();
                    let alt_cond = self.lower_pattern_test(
                        alt,
                        val_loc,
                        ty,
                        &mut alt_cond_stmts,
                        &mut alt_bind_stmts,
                    );
                    let bound_in_alt: Vec<(String, LocalId, Ty)> = self
                        .scopes
                        .last()
                        .map(|m| m.iter().map(|(k, (l, t))| (k.clone(), *l, t.clone())).collect())
                        .unwrap_or_default();
                    self.pop_scope();
                    if i == 0 {
                        for (bname, _, bty) in &bound_in_alt {
                            let shared_lid = self.alloc_local(bname, IrType::slot_type(bty));
                            self.bind_var(bname.clone(), shared_lid, bty.clone());
                            shared_bindings.push((bname.clone(), shared_lid, bty.clone()));
                        }
                    }
                    for (bname, shared_lid, _) in &shared_bindings {
                        if let Some((_, alt_lid, _)) = bound_in_alt.iter().find(|(n, _, _)| n == bname) {
                            alt_bind_stmts.push(IrStmt::SetLocal {
                                local: *shared_lid,
                                value: IrExpr::LocalGet(*alt_lid),
                            });
                        }
                    }
                    alt_bind_stmts.push(IrStmt::SetLocal {
                        local: or_ok,
                        value: IrExpr::ConstI64(1),
                    });
                    let mut try_alt = alt_cond_stmts;
                    match alt_cond {
                        None => try_alt.extend(alt_bind_stmts),
                        Some(c) => try_alt.push(IrStmt::If {
                            cond: c,
                            then_body: alt_bind_stmts,
                            else_body: vec![],
                        }),
                    }
                    if i == 0 {
                        cond_stmts.extend(try_alt);
                    } else {
                        cond_stmts.push(IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Eq,
                                lhs: Box::new(IrExpr::LocalGet(or_ok)),
                                rhs: Box::new(IrExpr::ConstI64(0)),
                            },
                            then_body: try_alt,
                            else_body: vec![],
                        });
                    }
                }
                Some(IrExpr::LocalGet(or_ok))
            }
        }
    }

    fn lower_tagged_pattern(
        &mut self,
        ptr_loc: LocalId,
        expected_tag: i64,
        subpats: &[(&Pattern, Ty)],
        cond_stmts: &mut Vec<IrStmt>,
        bind_stmts: &mut Vec<IrStmt>,
    ) -> Option<IrExpr> {
        let tag_ok = IrExpr::BinOp {
            op: IrBinOp::I64Eq,
            lhs: Box::new(IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(ptr_loc)],
            }),
            rhs: Box::new(IrExpr::ConstI64(expected_tag)),
        };

        let mut overall_cond = tag_ok;
        for (i, (sp, fty)) in subpats.iter().enumerate() {
            let offset = ((i + 1) * 8) as i32;
            let load_op = if IrType::slot_type(fty) == IrType::F64 {
                BuiltinOp::LoadF64(offset)
            } else {
                BuiltinOp::LoadI64(offset)
            };
            let field_loc = self.alloc_local("__pat_field", IrType::slot_type(fty));
            // Only safe to load payload after tag matches; if subpat needs a guard, guard inside `If(tag_ok)`
            match &sp.kind {
                PatternKind::Wildcard => {}
                PatternKind::Ident(name) => {
                    bind_stmts.push(IrStmt::SetLocal {
                        local: field_loc,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(ptr_loc)],
                        },
                    });
                    self.bind_var(name.clone(), field_loc, fty.clone());
                }
                _ => {
                    let guard_loc = self.alloc_local("__pat_guard", IrType::I64);
                    let mut inner_cond_stmts = vec![IrStmt::SetLocal {
                        local: field_loc,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(ptr_loc)],
                        },
                    }];
                    let sub_cond = self.lower_pattern_test(
                        sp,
                        field_loc,
                        fty,
                        &mut inner_cond_stmts,
                        bind_stmts,
                    );
                    inner_cond_stmts.push(IrStmt::SetLocal {
                        local: guard_loc,
                        value: sub_cond.unwrap_or(IrExpr::ConstI64(1)),
                    });
                    cond_stmts.push(IrStmt::If {
                        cond: overall_cond,
                        then_body: inner_cond_stmts,
                        else_body: vec![IrStmt::SetLocal {
                            local: guard_loc,
                            value: IrExpr::ConstI64(0),
                        }],
                    });
                    overall_cond = IrExpr::LocalGet(guard_loc);
                }
            }
        }
        Some(overall_cond)
    }

    fn lower_structural_eq(
        &mut self,
        ty: &Ty,
        lv: IrExpr,
        rv: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match ty {
            Ty::F64 => IrExpr::BinOp {
                op: IrBinOp::F64Eq,
                lhs: Box::new(lv),
                rhs: Box::new(rv),
            },
            Ty::Str | Ty::Html => IrExpr::Builtin {
                op: BuiltinOp::StrEq,
                args: vec![lv, rv],
            },
            Ty::Option(inner_ty) => {
                let l = self.alloc_local("__eq_l", IrType::I64);
                let r = self.alloc_local("__eq_r", IrType::I64);
                let res = self.alloc_local("__eq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let lt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(l)],
                };
                let rt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(r)],
                };
                let load_op = if IrType::slot_type(inner_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let mut some_cmp = Vec::new();
                let payload_eq = self.lower_structural_eq(
                    inner_ty,
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(l)],
                    },
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    &mut some_cmp,
                );
                some_cmp.push(IrStmt::SetLocal {
                    local: res,
                    value: payload_eq,
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(lt.clone()),
                        rhs: Box::new(rt),
                    },
                    then_body: vec![IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64Eq,
                            lhs: Box::new(lt),
                            rhs: Box::new(IrExpr::ConstI64(0)),
                        },
                        then_body: some_cmp,
                        else_body: vec![IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::ConstI64(1),
                        }],
                    }],
                    else_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(0),
                    }],
                });
                IrExpr::LocalGet(res)
            }
            Ty::Result(ok_ty, err_ty) => {
                let l = self.alloc_local("__eq_l", IrType::I64);
                let r = self.alloc_local("__eq_r", IrType::I64);
                let res = self.alloc_local("__eq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let lt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(l)],
                };
                let rt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(r)],
                };
                let ok_load = if IrType::slot_type(ok_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let err_load = if IrType::slot_type(err_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                let mut ok_cmp = Vec::new();
                let ok_eq = self.lower_structural_eq(
                    ok_ty,
                    IrExpr::Builtin {
                        op: ok_load,
                        args: vec![IrExpr::LocalGet(l)],
                    },
                    IrExpr::Builtin {
                        op: ok_load,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    &mut ok_cmp,
                );
                ok_cmp.push(IrStmt::SetLocal {
                    local: res,
                    value: ok_eq,
                });
                let mut err_cmp = Vec::new();
                let err_eq = self.lower_structural_eq(
                    err_ty,
                    IrExpr::Builtin {
                        op: err_load,
                        args: vec![IrExpr::LocalGet(l)],
                    },
                    IrExpr::Builtin {
                        op: err_load,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    &mut err_cmp,
                );
                err_cmp.push(IrStmt::SetLocal {
                    local: res,
                    value: err_eq,
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(lt.clone()),
                        rhs: Box::new(rt),
                    },
                    then_body: vec![IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64Eq,
                            lhs: Box::new(lt),
                            rhs: Box::new(IrExpr::ConstI64(0)),
                        },
                        then_body: ok_cmp,
                        else_body: err_cmp,
                    }],
                    else_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(0),
                    }],
                });
                IrExpr::LocalGet(res)
            }
            Ty::Struct(sname) => {
                let def = self.lowerer.checked.structs[sname].clone();
                let l = self.alloc_local("__eq_l", IrType::I64);
                let r = self.alloc_local("__eq_r", IrType::I64);
                let res = self.alloc_local("__eq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                out.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(1),
                });
                for (i, (_, fty)) in def.fields.iter().enumerate() {
                    let fl = &def.field_layouts[i];
                    let mut cmp_stmts = Vec::new();
                    let lv_f = self.emit_layout_load(IrExpr::LocalGet(l), fl, fty);
                    let rv_f = self.emit_layout_load(IrExpr::LocalGet(r), fl, fty);
                    let feq = self.lower_structural_eq(fty, lv_f, rv_f, &mut cmp_stmts);
                    cmp_stmts.push(IrStmt::SetLocal {
                        local: res,
                        value: feq,
                    });
                    out.push(IrStmt::If {
                        cond: IrExpr::LocalGet(res),
                        then_body: cmp_stmts,
                        else_body: vec![],
                    });
                }
                IrExpr::LocalGet(res)
            }
            Ty::Tuple(elems) => {
                let l = self.alloc_local("__eq_l", IrType::I64);
                let r = self.alloc_local("__eq_r", IrType::I64);
                let res = self.alloc_local("__eq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                out.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(1),
                });
                for (i, fty) in elems.iter().enumerate() {
                    let off = (i * 8) as i32;
                    let load_op = if IrType::slot_type(fty) == IrType::F64 {
                        BuiltinOp::LoadF64(off)
                    } else {
                        BuiltinOp::LoadI64(off)
                    };
                    let mut cmp_stmts = Vec::new();
                    let feq = self.lower_structural_eq(
                        fty,
                        IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(l)],
                        },
                        IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::LocalGet(r)],
                        },
                        &mut cmp_stmts,
                    );
                    cmp_stmts.push(IrStmt::SetLocal {
                        local: res,
                        value: feq,
                    });
                    out.push(IrStmt::If {
                        cond: IrExpr::LocalGet(res),
                        then_body: cmp_stmts,
                        else_body: vec![],
                    });
                }
                IrExpr::LocalGet(res)
            }
            Ty::Enum(ename) => {
                let def = self.lowerer.checked.enums[ename].clone();
                let l = self.alloc_local("__eq_l", IrType::I64);
                let r = self.alloc_local("__eq_r", IrType::I64);
                let res = self.alloc_local("__eq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let lt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(l)],
                };
                let rt = IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(r)],
                };
                out.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(0),
                });
                let mut variant_checks = Vec::new();
                for (vidx, (_, ftys)) in def.variants.iter().enumerate() {
                    let mut body = vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(1),
                    }];
                    for (fi, fty) in ftys.iter().enumerate() {
                        let off = ((fi + 1) * 8) as i32;
                        let load_op = if IrType::slot_type(fty) == IrType::F64 {
                            BuiltinOp::LoadF64(off)
                        } else {
                            BuiltinOp::LoadI64(off)
                        };
                        let mut cmp = Vec::new();
                        let feq = self.lower_structural_eq(
                            fty,
                            IrExpr::Builtin {
                                op: load_op,
                                args: vec![IrExpr::LocalGet(l)],
                            },
                            IrExpr::Builtin {
                                op: load_op,
                                args: vec![IrExpr::LocalGet(r)],
                            },
                            &mut cmp,
                        );
                        cmp.push(IrStmt::SetLocal {
                            local: res,
                            value: feq,
                        });
                        body.push(IrStmt::If {
                            cond: IrExpr::LocalGet(res),
                            then_body: cmp,
                            else_body: vec![],
                        });
                    }
                    variant_checks.push(IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64Eq,
                            lhs: Box::new(lt.clone()),
                            rhs: Box::new(IrExpr::ConstI64(vidx as i64)),
                        },
                        then_body: body,
                        else_body: vec![],
                    });
                }
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(lt),
                        rhs: Box::new(rt),
                    },
                    then_body: variant_checks,
                    else_body: vec![],
                });
                IrExpr::LocalGet(res)
            }
            Ty::List(elem_ty) => {
                let l = self.alloc_local("__leq_l", IrType::I64);
                let r = self.alloc_local("__leq_r", IrType::I64);
                let len_l = self.alloc_local("__leq_ll", IrType::I64);
                let len_r = self.alloc_local("__leq_lr", IrType::I64);
                let idx = self.alloc_local("__leq_i", IrType::I64);
                let res = self.alloc_local("__leq_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: r, value: rv });
                out.push(IrStmt::SetLocal {
                    local: len_l,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: len_r,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(r)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(0),
                });
                let load_op = if IrType::slot_type(elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut loop_body = vec![IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::LocalGet(len_l)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                }];
                let addr_l = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let addr_r = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(r)],
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let elem_eq = self.lower_structural_eq(
                    elem_ty,
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![addr_l],
                    },
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![addr_r],
                    },
                    &mut loop_body,
                );
                loop_body.push(IrStmt::If {
                    cond: IrExpr::BoolNot(Box::new(elem_eq)),
                    then_body: vec![
                        IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::ConstI64(0),
                        },
                        IrStmt::Break,
                    ],
                    else_body: vec![],
                });
                loop_body.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::LocalGet(len_l)),
                        rhs: Box::new(IrExpr::LocalGet(len_r)),
                    },
                    then_body: vec![
                        IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::ConstI64(1),
                        },
                        IrStmt::SetLocal {
                            local: idx,
                            value: IrExpr::ConstI64(0),
                        },
                        IrStmt::Loop(loop_body),
                    ],
                    else_body: vec![],
                });
                IrExpr::LocalGet(res)
            }
            _ => IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(lv),
                rhs: Box::new(rv),
            },
        }
    }

    /// The shared immutable `none`: an `Option` is `{ tag @0, payload @8 }` and `none` only
    /// needs tag 1, which is exactly the layout of the static 1-byte string "\0" (len @0 = 1).
    /// `Free` ignores static data on both backends, so no allocation and nothing to release.
    fn alloc_none(&mut self, _out: &mut Vec<IrStmt>) -> IrExpr {
        IrExpr::StrConst(self.lowerer.intern_str("\0"))
    }

    fn emit_list_alloc(&mut self, len: i64, cap: i64, out: &mut Vec<IrStmt>) -> LocalId {
        let hdr = self.alloc_local("__list_hdr", IrType::I64);
        let data = self.alloc_local("__list_data", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: hdr,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(24)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: data,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(cap.max(4) * 8)],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(hdr),
            offset: 0,
            value: IrExpr::ConstI64(len),
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(hdr),
            offset: 8,
            value: IrExpr::ConstI64(cap.max(4)),
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(hdr),
            offset: 16,
            value: IrExpr::LocalGet(data),
        });
        hdr
    }

    fn emit_list_index(
        &mut self,
        lptr: IrExpr,
        idx: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let l = self.alloc_local("__lidx_l", IrType::I64);
        let i = self.alloc_local("__lidx_i", IrType::I64);
        let len = self.alloc_local("__lidx_len", IrType::I64);
        out.push(IrStmt::SetLocal { local: l, value: lptr });
        out.push(IrStmt::SetLocal { local: i, value: idx });
        out.push(IrStmt::SetLocal {
            local: len,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(l)],
            },
        });
        let msg = self.lowerer.intern_str("list index out of bounds");
        out.push(IrStmt::TrapIfFalse {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGe,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            msg,
        });
        out.push(IrStmt::TrapIfFalse {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::LocalGet(len)),
            },
            msg,
        });
        let addr = IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs: Box::new(IrExpr::Builtin {
                op: BuiltinOp::LoadI64(16),
                args: vec![IrExpr::LocalGet(l)],
            }),
            rhs: Box::new(IrExpr::BinOp {
                op: IrBinOp::I64Mul,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            }),
        };
        let load_op = if IrType::slot_type(elem_ty) == IrType::F64 {
            BuiltinOp::LoadF64(0)
        } else {
            BuiltinOp::LoadI64(0)
        };
        IrExpr::Builtin {
            op: load_op,
            args: vec![addr],
        }
    }

    fn emit_list_set(
        &mut self,
        lptr: IrExpr,
        idx: IrExpr,
        val: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) {
        let l = self.alloc_local("__lset_l", IrType::I64);
        let i = self.alloc_local("__lset_i", IrType::I64);
        let len = self.alloc_local("__lset_len", IrType::I64);
        out.push(IrStmt::SetLocal { local: l, value: lptr });
        out.push(IrStmt::SetLocal { local: i, value: idx });
        out.push(IrStmt::SetLocal {
            local: len,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(l)],
            },
        });
        let msg = self.lowerer.intern_str("list index out of bounds");
        out.push(IrStmt::TrapIfFalse {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGe,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            msg,
        });
        out.push(IrStmt::TrapIfFalse {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::LocalGet(len)),
            },
            msg,
        });
        let addr = IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs: Box::new(IrExpr::Builtin {
                op: BuiltinOp::LoadI64(16),
                args: vec![IrExpr::LocalGet(l)],
            }),
            rhs: Box::new(IrExpr::BinOp {
                op: IrBinOp::I64Mul,
                lhs: Box::new(IrExpr::LocalGet(i)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            }),
        };
        if IrType::slot_type(elem_ty) == IrType::F64 {
            out.push(IrStmt::StoreF64 {
                ptr: addr,
                offset: 0,
                value: val,
            });
        } else {
            out.push(IrStmt::StoreI64 {
                ptr: addr,
                offset: 0,
                value: val,
            });
        }
    }

    fn is_jalon2_builtin(&self, name: &str) -> bool {
        matches!(
            name,
            "list_new"
                | "list_push"
                | "list_pop"
                | "list_len"
                | "list_get"
                | "list_set"
                | "map_new"
                | "map_set"
                | "map_get"
                | "map_has"
                | "map_len"
                | "map_remove"
                | "rc_new"
                | "rc_clone"
                | "rc_get"
                | "rc_count"
                | "rc_drop"
                | "arena_new"
                | "arena_alloc"
                | "arena_used"
                | "arena_cap"
                | "arena_reset"
                | "buf_new"
                | "buf_len"
                | "buf_get_u8"
                | "buf_set_u8"
                | "buf_get_i64"
                | "buf_set_i64"
                | "buf_ptr"
                | "ptr_read_u8"
                | "ptr_write_u8"
                | "ptr_read_i64"
                | "ptr_write_i64"
                | "mem_copy"
                | "ptr_offset"
        )
    }

    fn lower_jalon2_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        _ret_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match name {
            "list_new" => {
                let hdr = self.emit_list_alloc(0, 4, out);
                IrExpr::LocalGet(hdr)
            }
            "list_len" => {
                let l = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![l],
                }
            }
            "list_push" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lptr = self.lower_expr(&args[0], out);
                let val = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__lp_l", IrType::I64);
                let v = self.alloc_local("__lp_v", IrType::slot_type(&elem_ty));
                let len = self.alloc_local("__lp_len", IrType::I64);
                let cap = self.alloc_local("__lp_cap", IrType::I64);
                let data = self.alloc_local("__lp_data", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lptr });
                out.push(IrStmt::SetLocal { local: v, value: val });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: cap,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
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
                let new_cap = self.alloc_local("__lp_ncap", IrType::I64);
                let new_data = self.alloc_local("__lp_ndata", IrType::I64);
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::LocalGet(cap)),
                    },
                    then_body: vec![
                        IrStmt::SetLocal {
                            local: new_cap,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(cap)),
                                rhs: Box::new(IrExpr::ConstI64(2)),
                            },
                        },
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SLt,
                                lhs: Box::new(IrExpr::LocalGet(new_cap)),
                                rhs: Box::new(IrExpr::ConstI64(4)),
                            },
                            then_body: vec![IrStmt::SetLocal {
                                local: new_cap,
                                value: IrExpr::ConstI64(4),
                            }],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: new_data,
                            value: IrExpr::Builtin {
                                op: BuiltinOp::Alloc,
                                args: vec![IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(new_cap)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }],
                            },
                        },
                        IrStmt::MemCopy {
                            dst: IrExpr::LocalGet(new_data),
                            src: IrExpr::LocalGet(data),
                            len: IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(len)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            },
                        },
                        IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(l),
                            offset: 8,
                            value: IrExpr::LocalGet(new_cap),
                        },
                        IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(l),
                            offset: 16,
                            value: IrExpr::LocalGet(new_data),
                        },
                        IrStmt::SetLocal {
                            local: data,
                            value: IrExpr::LocalGet(new_data),
                        },
                    ],
                    else_body: vec![],
                });
                let slot_addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(data)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                if IrType::slot_type(&elem_ty) == IrType::F64 {
                    out.push(IrStmt::StoreF64 {
                        ptr: slot_addr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    });
                } else {
                    out.push(IrStmt::StoreI64 {
                        ptr: slot_addr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    });
                }
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(l),
                    offset: 0,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                IrExpr::ConstI64(0)
            }
            "list_pop" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lptr = self.lower_expr(&args[0], out);
                let l = self.alloc_local("__lpop_l", IrType::I64);
                let len = self.alloc_local("__lpop_len", IrType::I64);
                let res = self.alloc_local("__lpop_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lptr });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                let mut none_body = Vec::new();
                let none_val = self.alloc_none(&mut none_body);
                none_body.push(IrStmt::SetLocal {
                    local: res,
                    value: none_val,
                });

                let mut some_body = Vec::new();
                let new_len = self.alloc_local("__lpop_nlen", IrType::I64);
                some_body.push(IrStmt::SetLocal {
                    local: new_len,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Sub,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                some_body.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(l),
                    offset: 0,
                    value: IrExpr::LocalGet(new_len),
                });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(new_len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let popped = IrExpr::Builtin {
                    op: load_op,
                    args: vec![addr],
                };
                let some_val = self.alloc_tagged_1(0, &elem_ty, popped, &mut some_body);
                some_body.push(IrStmt::SetLocal {
                    local: res,
                    value: some_val,
                });

                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLe,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: none_body,
                    else_body: some_body,
                });
                IrExpr::LocalGet(res)
            }
            "list_get" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lptr = self.lower_expr(&args[0], out);
                let idx = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__lget_l", IrType::I64);
                let i = self.alloc_local("__lget_i", IrType::I64);
                let len = self.alloc_local("__lget_len", IrType::I64);
                let res = self.alloc_local("__lget_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: l, value: lptr });
                out.push(IrStmt::SetLocal { local: i, value: idx });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                let in_bounds = IrExpr::BinOp {
                    op: IrBinOp::BitAnd,
                    lhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    }),
                };
                let mut some_body = Vec::new();
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let sval = self.alloc_tagged_1(
                    0,
                    &elem_ty,
                    IrExpr::Builtin {
                        op: load_op,
                        args: vec![addr],
                    },
                    &mut some_body,
                );
                some_body.push(IrStmt::SetLocal {
                    local: res,
                    value: sval,
                });
                let mut none_body = Vec::new();
                let nval = self.alloc_none(&mut none_body);
                none_body.push(IrStmt::SetLocal {
                    local: res,
                    value: nval,
                });
                out.push(IrStmt::If {
                    cond: in_bounds,
                    then_body: some_body,
                    else_body: none_body,
                });
                IrExpr::LocalGet(res)
            }
            "list_set" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lptr = self.lower_expr(&args[0], out);
                let idx = self.lower_expr(&args[1], out);
                let val = self.lower_expr(&args[2], out);
                self.emit_list_set(lptr, idx, val, &elem_ty, out);
                IrExpr::ConstI64(0)
            }
            // === Map<K, V> ===
            // Header (32 bytes): len @ 0, cap @ 8, keys_ptr @ 16, vals_ptr @ 24
            "map_new" => {
                let hdr = self.alloc_local("__map_hdr", IrType::I64);
                let kp = self.alloc_local("__map_kp", IrType::I64);
                let vp = self.alloc_local("__map_vp", IrType::I64);
                // 32-byte entry header + hash index fields (table @32, slots @40, indexed @48).
                out.push(IrStmt::SetLocal {
                    local: hdr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(56)],
                    },
                });
                for off in [32, 40, 48] {
                    out.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(hdr),
                        offset: off,
                        value: IrExpr::ConstI64(0),
                    });
                }
                out.push(IrStmt::SetLocal {
                    local: kp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(32)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: vp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(32)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 0,
                    value: IrExpr::ConstI64(0),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 8,
                    value: IrExpr::ConstI64(4),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 16,
                    value: IrExpr::LocalGet(kp),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 24,
                    value: IrExpr::LocalGet(vp),
                });
                IrExpr::LocalGet(hdr)
            }
            "map_len" => {
                let m = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![m],
                }
            }
            "map_set" => {
                let (kt, vt) = match self.expr_ty(&args[0]) {
                    Ty::Map(k, v) => (*k, *v),
                    _ => (Ty::I64, Ty::I64),
                };
                let mptr = self.lower_expr(&args[0], out);
                let kval = self.lower_expr(&args[1], out);
                let vval = self.lower_expr(&args[2], out);
                let m = self.alloc_local("__ms_m", IrType::I64);
                let k = self.alloc_local("__ms_k", IrType::slot_type(&kt));
                let v = self.alloc_local("__ms_v", IrType::slot_type(&vt));
                let len = self.alloc_local("__ms_len", IrType::I64);
                let cap = self.alloc_local("__ms_cap", IrType::I64);
                let kp = self.alloc_local("__ms_kp", IrType::I64);
                let vp = self.alloc_local("__ms_vp", IrType::I64);
                let idx = self.alloc_local("__ms_i", IrType::I64);
                let found = self.alloc_local("__ms_found", IrType::I64);
                out.push(IrStmt::SetLocal { local: m, value: mptr });
                out.push(IrStmt::SetLocal { local: k, value: kval });
                out.push(IrStmt::SetLocal { local: v, value: vval });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: cap,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: kp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: vp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(24),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                let start = self.map_scan_start(&kt, m, k);
                out.push(IrStmt::SetLocal { local: idx, value: start });
                out.push(IrStmt::SetLocal {
                    local: found,
                    value: IrExpr::ConstI64(0),
                });

                let kload = if IrType::slot_type(&kt) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut scan_body = vec![IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                }];
                let kaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(kp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let vaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(vp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let keq = self.lower_structural_eq(
                    &kt,
                    IrExpr::Builtin {
                        op: kload,
                        args: vec![kaddr],
                    },
                    IrExpr::LocalGet(k),
                    &mut scan_body,
                );
                let store_v = if IrType::slot_type(&vt) == IrType::F64 {
                    IrStmt::StoreF64 {
                        ptr: vaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    }
                } else {
                    IrStmt::StoreI64 {
                        ptr: vaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    }
                };
                scan_body.push(IrStmt::If {
                    cond: keq,
                    then_body: vec![
                        store_v,
                        IrStmt::SetLocal {
                            local: found,
                            value: IrExpr::ConstI64(1),
                        },
                        IrStmt::Break,
                    ],
                    else_body: vec![],
                });
                scan_body.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                out.push(IrStmt::Loop(scan_body));

                // Insert new entry if not found
                let ncap = self.alloc_local("__ms_ncap", IrType::I64);
                let nkp = self.alloc_local("__ms_nkp", IrType::I64);
                let nvp = self.alloc_local("__ms_nvp", IrType::I64);
                let new_kaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(kp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let new_vaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(vp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let write_k = if IrType::slot_type(&kt) == IrType::F64 {
                    IrStmt::StoreF64 {
                        ptr: new_kaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(k),
                    }
                } else {
                    IrStmt::StoreI64 {
                        ptr: new_kaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(k),
                    }
                };
                let write_v = if IrType::slot_type(&vt) == IrType::F64 {
                    IrStmt::StoreF64 {
                        ptr: new_vaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    }
                } else {
                    IrStmt::StoreI64 {
                        ptr: new_vaddr,
                        offset: 0,
                        value: IrExpr::LocalGet(v),
                    }
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BoolNot(Box::new(IrExpr::LocalGet(found))),
                    then_body: vec![
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SGe,
                                lhs: Box::new(IrExpr::LocalGet(len)),
                                rhs: Box::new(IrExpr::LocalGet(cap)),
                            },
                            then_body: vec![
                                IrStmt::SetLocal {
                                    local: ncap,
                                    value: IrExpr::BinOp {
                                        op: IrBinOp::I64Mul,
                                        lhs: Box::new(IrExpr::LocalGet(cap)),
                                        rhs: Box::new(IrExpr::ConstI64(2)),
                                    },
                                },
                                IrStmt::SetLocal {
                                    local: nkp,
                                    value: IrExpr::Builtin {
                                        op: BuiltinOp::Alloc,
                                        args: vec![IrExpr::BinOp {
                                            op: IrBinOp::I64Mul,
                                            lhs: Box::new(IrExpr::LocalGet(ncap)),
                                            rhs: Box::new(IrExpr::ConstI64(8)),
                                        }],
                                    },
                                },
                                IrStmt::SetLocal {
                                    local: nvp,
                                    value: IrExpr::Builtin {
                                        op: BuiltinOp::Alloc,
                                        args: vec![IrExpr::BinOp {
                                            op: IrBinOp::I64Mul,
                                            lhs: Box::new(IrExpr::LocalGet(ncap)),
                                            rhs: Box::new(IrExpr::ConstI64(8)),
                                        }],
                                    },
                                },
                                IrStmt::MemCopy {
                                    dst: IrExpr::LocalGet(nkp),
                                    src: IrExpr::LocalGet(kp),
                                    len: IrExpr::BinOp {
                                        op: IrBinOp::I64Mul,
                                        lhs: Box::new(IrExpr::LocalGet(len)),
                                        rhs: Box::new(IrExpr::ConstI64(8)),
                                    },
                                },
                                IrStmt::MemCopy {
                                    dst: IrExpr::LocalGet(nvp),
                                    src: IrExpr::LocalGet(vp),
                                    len: IrExpr::BinOp {
                                        op: IrBinOp::I64Mul,
                                        lhs: Box::new(IrExpr::LocalGet(len)),
                                        rhs: Box::new(IrExpr::ConstI64(8)),
                                    },
                                },
                                IrStmt::Expr(IrExpr::Builtin {
                                    op: BuiltinOp::Free,
                                    args: vec![IrExpr::LocalGet(kp)],
                                }),
                                IrStmt::Expr(IrExpr::Builtin {
                                    op: BuiltinOp::Free,
                                    args: vec![IrExpr::LocalGet(vp)],
                                }),
                                IrStmt::StoreI64 {
                                    ptr: IrExpr::LocalGet(m),
                                    offset: 8,
                                    value: IrExpr::LocalGet(ncap),
                                },
                                IrStmt::StoreI64 {
                                    ptr: IrExpr::LocalGet(m),
                                    offset: 16,
                                    value: IrExpr::LocalGet(nkp),
                                },
                                IrStmt::StoreI64 {
                                    ptr: IrExpr::LocalGet(m),
                                    offset: 24,
                                    value: IrExpr::LocalGet(nvp),
                                },
                                IrStmt::SetLocal {
                                    local: kp,
                                    value: IrExpr::LocalGet(nkp),
                                },
                                IrStmt::SetLocal {
                                    local: vp,
                                    value: IrExpr::LocalGet(nvp),
                                },
                            ],
                            else_body: vec![],
                        },
                        write_k,
                        write_v,
                        IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(m),
                            offset: 0,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(len)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            },
                        },
                    ],
                    else_body: vec![],
                });
                IrExpr::ConstI64(0)
            }
            "map_get" | "map_has" | "map_remove" => {
                let (kt, vt) = match self.expr_ty(&args[0]) {
                    Ty::Map(k, v) => (*k, *v),
                    _ => (Ty::I64, Ty::I64),
                };
                let mptr = self.lower_expr(&args[0], out);
                let kval = self.lower_expr(&args[1], out);
                let m = self.alloc_local("__mg_m", IrType::I64);
                let k = self.alloc_local("__mg_k", IrType::slot_type(&kt));
                let len = self.alloc_local("__mg_len", IrType::I64);
                let kp = self.alloc_local("__mg_kp", IrType::I64);
                let vp = self.alloc_local("__mg_vp", IrType::I64);
                let idx = self.alloc_local("__mg_i", IrType::I64);
                let res = self.alloc_local("__mg_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: m, value: mptr });
                out.push(IrStmt::SetLocal { local: k, value: kval });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: kp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: vp,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(24),
                        args: vec![IrExpr::LocalGet(m)],
                    },
                });
                let start = self.map_scan_start(&kt, m, k);
                out.push(IrStmt::SetLocal { local: idx, value: start });
                if name == "map_has" {
                    out.push(IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(0),
                    });
                } else {
                    let nval = self.alloc_none(out);
                    out.push(IrStmt::SetLocal {
                        local: res,
                        value: nval,
                    });
                }
                let kload = if IrType::slot_type(&kt) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let vload = if IrType::slot_type(&vt) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut scan_body = vec![IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                }];
                let kaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(kp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let vaddr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(vp)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let keq = self.lower_structural_eq(
                    &kt,
                    IrExpr::Builtin {
                        op: kload,
                        args: vec![kaddr.clone()],
                    },
                    IrExpr::LocalGet(k),
                    &mut scan_body,
                );
                let mut on_hit = Vec::new();
                if name == "map_has" {
                    on_hit.push(IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(1),
                    });
                } else {
                    // Replace the pre-allocated `none` result.
                    emit_free(IrExpr::LocalGet(res), &mut on_hit);
                    let sval = self.alloc_tagged_1(
                        0,
                        &vt,
                        IrExpr::Builtin {
                            op: vload,
                            args: vec![vaddr.clone()],
                        },
                        &mut on_hit,
                    );
                    on_hit.push(IrStmt::SetLocal {
                        local: res,
                        value: sval,
                    });
                    if name == "map_remove" {
                        let last = self.alloc_local("__mr_last", IrType::I64);
                        on_hit.push(IrStmt::SetLocal {
                            local: last,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Sub,
                                lhs: Box::new(IrExpr::LocalGet(len)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            },
                        });
                        let last_kaddr = IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(kp)),
                            rhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(last)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                        };
                        let last_vaddr = IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(vp)),
                            rhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Mul,
                                lhs: Box::new(IrExpr::LocalGet(last)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                        };
                        if IrType::slot_type(&kt) == IrType::F64 {
                            on_hit.push(IrStmt::StoreF64 {
                                ptr: kaddr,
                                offset: 0,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadF64(0),
                                    args: vec![last_kaddr],
                                },
                            });
                        } else {
                            on_hit.push(IrStmt::StoreI64 {
                                ptr: kaddr,
                                offset: 0,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(0),
                                    args: vec![last_kaddr],
                                },
                            });
                        }
                        if IrType::slot_type(&vt) == IrType::F64 {
                            on_hit.push(IrStmt::StoreF64 {
                                ptr: vaddr,
                                offset: 0,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadF64(0),
                                    args: vec![last_vaddr],
                                },
                            });
                        } else {
                            on_hit.push(IrStmt::StoreI64 {
                                ptr: vaddr,
                                offset: 0,
                                value: IrExpr::Builtin {
                                    op: BuiltinOp::LoadI64(0),
                                    args: vec![last_vaddr],
                                },
                            });
                        }
                        on_hit.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(m),
                            offset: 0,
                            value: IrExpr::LocalGet(last),
                        });
                        // Swap-with-last moved an entry: force a hash index rebuild.
                        on_hit.push(IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(m),
                            offset: 40,
                            value: IrExpr::ConstI64(0),
                        });
                    }
                }
                on_hit.push(IrStmt::Break);
                scan_body.push(IrStmt::If {
                    cond: keq,
                    then_body: on_hit,
                    else_body: vec![],
                });
                scan_body.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                out.push(IrStmt::Loop(scan_body));
                IrExpr::LocalGet(res)
            }
            // === Deterministic Reference Counting Rc<T> ===
            // Cell (16 bytes): count @ 0, value @ 8
            "rc_new" => {
                let inner_ty = self.expr_ty(&args[0]);
                let val = self.lower_expr(&args[0], out);
                let ptr = self.alloc_local("__rc", IrType::I64);
                out.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(16)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(ptr),
                    offset: 0,
                    value: IrExpr::ConstI64(1),
                });
                if IrType::slot_type(&inner_ty) == IrType::F64 {
                    out.push(IrStmt::StoreF64 {
                        ptr: IrExpr::LocalGet(ptr),
                        offset: 8,
                        value: val,
                    });
                } else {
                    out.push(IrStmt::StoreI64 {
                        ptr: IrExpr::LocalGet(ptr),
                        offset: 8,
                        value: val,
                    });
                }
                IrExpr::LocalGet(ptr)
            }
            "rc_clone" => {
                let r = self.alloc_local("__rc_c", IrType::I64);
                let cnt = self.alloc_local("__rc_cnt", IrType::I64);
                let rv = self.lower_expr(&args[0], out);
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let msg = self.lowerer.intern_str("cannot clone dropped Rc");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::IsLivePtr,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    msg,
                });
                out.push(IrStmt::SetLocal {
                    local: cnt,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(r)],
                    },
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGt,
                        lhs: Box::new(IrExpr::LocalGet(cnt)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(r),
                    offset: 0,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(cnt)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                IrExpr::LocalGet(r)
            }
            "rc_get" => {
                let inner_ty = match self.expr_ty(&args[0]) {
                    Ty::Rc(t) => *t,
                    _ => Ty::I64,
                };
                let r = self.alloc_local("__rc_g", IrType::I64);
                let rv = self.lower_expr(&args[0], out);
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let msg = self.lowerer.intern_str("cannot read dropped Rc");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::IsLivePtr,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    msg,
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGt,
                        lhs: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(r)],
                        }),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                let load_op = if IrType::slot_type(&inner_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(8)
                } else {
                    BuiltinOp::LoadI64(8)
                };
                IrExpr::Builtin {
                    op: load_op,
                    args: vec![IrExpr::LocalGet(r)],
                }
            }
            "rc_count" => {
                let r = self.alloc_local("__rc_k", IrType::I64);
                let res = self.alloc_local("__rc_kr", IrType::I64);
                let rv = self.lower_expr(&args[0], out);
                out.push(IrStmt::SetLocal { local: r, value: rv });
                out.push(IrStmt::If {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::IsLivePtr,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(r)],
                        },
                    }],
                    else_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::ConstI64(0),
                    }],
                });
                IrExpr::LocalGet(res)
            }
            "rc_drop" => {
                let r = self.alloc_local("__rc_d", IrType::I64);
                let cnt = self.alloc_local("__rc_dc", IrType::I64);
                let next = self.alloc_local("__rc_dn", IrType::I64);
                let rv = self.lower_expr(&args[0], out);
                out.push(IrStmt::SetLocal { local: r, value: rv });
                let msg = self.lowerer.intern_str("double drop on Rc");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::Builtin {
                        op: BuiltinOp::IsLivePtr,
                        args: vec![IrExpr::LocalGet(r)],
                    },
                    msg,
                });
                out.push(IrStmt::SetLocal {
                    local: cnt,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(r)],
                    },
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGt,
                        lhs: Box::new(IrExpr::LocalGet(cnt)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::SetLocal {
                    local: next,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Sub,
                        lhs: Box::new(IrExpr::LocalGet(cnt)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(r),
                    offset: 0,
                    value: IrExpr::LocalGet(next),
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::LocalGet(next)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![
                        IrStmt::StoreI64 {
                            ptr: IrExpr::LocalGet(r),
                            offset: 8,
                            value: IrExpr::ConstI64(0),
                        },
                        IrStmt::Expr(IrExpr::Builtin {
                            op: BuiltinOp::Free,
                            args: vec![IrExpr::LocalGet(r)],
                        }),
                    ],
                    else_body: vec![],
                });
                IrExpr::LocalGet(next)
            }
            // === Zero-GC Arena ===
            // Header (24 bytes): base @ 0, cap @ 8, used @ 16
            "arena_new" => {
                let cap_v = self.lower_expr(&args[0], out);
                let cap = self.alloc_local("__ar_cap", IrType::I64);
                let hdr = self.alloc_local("__ar_hdr", IrType::I64);
                let base = self.alloc_local("__ar_base", IrType::I64);
                out.push(IrStmt::SetLocal { local: cap, value: cap_v });
                let msg = self.lowerer.intern_str("arena capacity must be non-negative");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(cap)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::SetLocal {
                    local: hdr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(24)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: base,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::Builtin {
                            op: BuiltinOp::MaxI64,
                            args: vec![IrExpr::LocalGet(cap), IrExpr::ConstI64(8)],
                        }],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 0,
                    value: IrExpr::LocalGet(base),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 8,
                    value: IrExpr::LocalGet(cap),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 16,
                    value: IrExpr::ConstI64(0),
                });
                IrExpr::LocalGet(hdr)
            }
            "arena_alloc" => {
                let av = self.lower_expr(&args[0], out);
                let sv = self.lower_expr(&args[1], out);
                let a = self.alloc_local("__aa_a", IrType::I64);
                let sz = self.alloc_local("__aa_sz", IrType::I64);
                let aligned = self.alloc_local("__aa_aln", IrType::I64);
                let used = self.alloc_local("__aa_used", IrType::I64);
                let cap = self.alloc_local("__aa_cap", IrType::I64);
                let next = self.alloc_local("__aa_next", IrType::I64);
                let ptr = self.alloc_local("__aa_ptr", IrType::I64);
                let buf = self.alloc_local("__aa_buf", IrType::I64);
                out.push(IrStmt::SetLocal { local: a, value: av });
                out.push(IrStmt::SetLocal { local: sz, value: sv });
                let neg_msg = self
                    .lowerer
                    .intern_str("arena allocation size must be non-negative");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(sz)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg: neg_msg,
                });
                out.push(IrStmt::SetLocal {
                    local: aligned,
                    value: IrExpr::BinOp {
                        op: IrBinOp::BitAnd,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(sz)),
                            rhs: Box::new(IrExpr::ConstI64(7)),
                        }),
                        rhs: Box::new(IrExpr::ConstI64(-8)),
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: used,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(a)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: cap,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(a)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: next,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(used)),
                        rhs: Box::new(IrExpr::LocalGet(aligned)),
                    },
                });
                let oom_msg = self.lowerer.intern_str("arena out of memory");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLe,
                        lhs: Box::new(IrExpr::LocalGet(next)),
                        rhs: Box::new(IrExpr::LocalGet(cap)),
                    },
                    msg: oom_msg,
                });
                out.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(0),
                            args: vec![IrExpr::LocalGet(a)],
                        }),
                        rhs: Box::new(IrExpr::LocalGet(used)),
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(a),
                    offset: 16,
                    value: IrExpr::LocalGet(next),
                });
                out.push(IrStmt::SetLocal {
                    local: buf,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(16)],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(buf),
                    offset: 0,
                    value: IrExpr::LocalGet(ptr),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(buf),
                    offset: 8,
                    value: IrExpr::LocalGet(sz),
                });
                IrExpr::LocalGet(buf)
            }
            "arena_used" => {
                let a = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(16),
                    args: vec![a],
                }
            }
            "arena_cap" => {
                let a = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(8),
                    args: vec![a],
                }
            }
            "arena_reset" => {
                let a = self.lower_expr(&args[0], out);
                out.push(IrStmt::StoreI64 {
                    ptr: a,
                    offset: 16,
                    value: IrExpr::ConstI64(0),
                });
                IrExpr::ConstI64(0)
            }
            // === Safe Buffer ===
            // Header (16 bytes): ptr @ 0, len @ 8
            "buf_new" => {
                let len_v = self.lower_expr(&args[0], out);
                let len = self.alloc_local("__bn_len", IrType::I64);
                let hdr = self.alloc_local("__bn_hdr", IrType::I64);
                let ptr = self.alloc_local("__bn_ptr", IrType::I64);
                out.push(IrStmt::SetLocal { local: len, value: len_v });
                let msg = self.lowerer.intern_str("buffer length must be non-negative");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::SetLocal {
                    local: hdr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(16)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: ptr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::Builtin {
                            op: BuiltinOp::MaxI64,
                            args: vec![IrExpr::LocalGet(len), IrExpr::ConstI64(8)],
                        }],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 0,
                    value: IrExpr::LocalGet(ptr),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(hdr),
                    offset: 8,
                    value: IrExpr::LocalGet(len),
                });
                IrExpr::LocalGet(hdr)
            }
            "buf_len" => {
                let b = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(8),
                    args: vec![b],
                }
            }
            "buf_get_u8" => {
                let bv = self.lower_expr(&args[0], out);
                let iv = self.lower_expr(&args[1], out);
                let b = self.alloc_local("__bg_b", IrType::I64);
                let i = self.alloc_local("__bg_i", IrType::I64);
                let len = self.alloc_local("__bg_len", IrType::I64);
                out.push(IrStmt::SetLocal { local: b, value: bv });
                out.push(IrStmt::SetLocal { local: i, value: iv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(b)],
                    },
                });
                let msg = self.lowerer.intern_str("buffer index out of bounds");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    msg,
                });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(b)],
                    }),
                    rhs: Box::new(IrExpr::LocalGet(i)),
                };
                IrExpr::Builtin {
                    op: BuiltinOp::LoadU8,
                    args: vec![addr],
                }
            }
            "buf_set_u8" => {
                let bv = self.lower_expr(&args[0], out);
                let iv = self.lower_expr(&args[1], out);
                let vv = self.lower_expr(&args[2], out);
                let b = self.alloc_local("__bs_b", IrType::I64);
                let i = self.alloc_local("__bs_i", IrType::I64);
                let len = self.alloc_local("__bs_len", IrType::I64);
                out.push(IrStmt::SetLocal { local: b, value: bv });
                out.push(IrStmt::SetLocal { local: i, value: iv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(b)],
                    },
                });
                let msg = self.lowerer.intern_str("buffer index out of bounds");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    msg,
                });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(b)],
                    }),
                    rhs: Box::new(IrExpr::LocalGet(i)),
                };
                out.push(IrStmt::StoreU8 {
                    ptr: addr,
                    value: vv,
                });
                IrExpr::ConstI64(0)
            }
            "buf_get_i64" => {
                let bv = self.lower_expr(&args[0], out);
                let ov = self.lower_expr(&args[1], out);
                let b = self.alloc_local("__bgi_b", IrType::I64);
                let off = self.alloc_local("__bgi_o", IrType::I64);
                let len = self.alloc_local("__bgi_len", IrType::I64);
                out.push(IrStmt::SetLocal { local: b, value: bv });
                out.push(IrStmt::SetLocal { local: off, value: ov });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(b)],
                    },
                });
                let msg = self.lowerer.intern_str("buffer i64 offset out of bounds");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(off)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLe,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(off)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    msg,
                });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(b)],
                    }),
                    rhs: Box::new(IrExpr::LocalGet(off)),
                };
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![addr],
                }
            }
            "buf_set_i64" => {
                let bv = self.lower_expr(&args[0], out);
                let ov = self.lower_expr(&args[1], out);
                let vv = self.lower_expr(&args[2], out);
                let b = self.alloc_local("__bsi_b", IrType::I64);
                let off = self.alloc_local("__bsi_o", IrType::I64);
                let len = self.alloc_local("__bsi_len", IrType::I64);
                out.push(IrStmt::SetLocal { local: b, value: bv });
                out.push(IrStmt::SetLocal { local: off, value: ov });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(8),
                        args: vec![IrExpr::LocalGet(b)],
                    },
                });
                let msg = self.lowerer.intern_str("buffer i64 offset out of bounds");
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(off)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    msg,
                });
                out.push(IrStmt::TrapIfFalse {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLe,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(off)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    msg,
                });
                let addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(b)],
                    }),
                    rhs: Box::new(IrExpr::LocalGet(off)),
                };
                out.push(IrStmt::StoreI64 {
                    ptr: addr,
                    offset: 0,
                    value: vv,
                });
                IrExpr::ConstI64(0)
            }
            // === [unsafe] low-level pointer builtins ===
            "buf_ptr" => {
                let b = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![b],
                }
            }
            "ptr_read_u8" => {
                let addr = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadU8,
                    args: vec![addr],
                }
            }
            "ptr_write_u8" => {
                let addr = self.lower_expr(&args[0], out);
                let val = self.lower_expr(&args[1], out);
                out.push(IrStmt::StoreU8 {
                    ptr: addr,
                    value: val,
                });
                IrExpr::ConstI64(0)
            }
            "ptr_read_i64" => {
                let addr = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![addr],
                }
            }
            "ptr_write_i64" => {
                let addr = self.lower_expr(&args[0], out);
                let val = self.lower_expr(&args[1], out);
                out.push(IrStmt::StoreI64 {
                    ptr: addr,
                    offset: 0,
                    value: val,
                });
                IrExpr::ConstI64(0)
            }
            "mem_copy" => {
                let dst = self.lower_expr(&args[0], out);
                let src = self.lower_expr(&args[1], out);
                let len = self.lower_expr(&args[2], out);
                out.push(IrStmt::MemCopy { dst, src, len });
                IrExpr::ConstI64(0)
            }
            "ptr_offset" => {
                let addr = self.lower_expr(&args[0], out);
                let off = self.lower_expr(&args[1], out);
                IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(addr),
                    rhs: Box::new(off),
                }
            }
            _ => IrExpr::ConstI64(0),
        }
    }

    fn emit_str_concat(&mut self, av: IrExpr, bv: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        let a = self.alloc_local("__sc_a", IrType::I64);
        let b = self.alloc_local("__sc_b", IrType::I64);
        let la = self.alloc_local("__sc_la", IrType::I64);
        let lb = self.alloc_local("__sc_lb", IrType::I64);
        let total = self.alloc_local("__sc_tot", IrType::I64);
        let dst = self.alloc_local("__sc_dst", IrType::I64);
        out.push(IrStmt::SetLocal { local: a, value: av });
        out.push(IrStmt::SetLocal { local: b, value: bv });
        out.push(IrStmt::SetLocal {
            local: la,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(a)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: lb,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(b)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: total,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(la)),
                rhs: Box::new(IrExpr::LocalGet(lb)),
            },
        });
        out.push(IrStmt::SetLocal {
            local: dst,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(total)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                }],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(dst),
            offset: 0,
            value: IrExpr::LocalGet(total),
        });
        out.push(IrStmt::MemCopy {
            dst: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(dst)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            },
            src: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(a)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            },
            len: IrExpr::LocalGet(la),
        });
        out.push(IrStmt::MemCopy {
            dst: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(dst)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                }),
                rhs: Box::new(IrExpr::LocalGet(la)),
            },
            src: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(b)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            },
            len: IrExpr::LocalGet(lb),
        });
        IrExpr::LocalGet(dst)
    }

    fn emit_int_to_str(&mut self, val: IrExpr, signed: bool, out: &mut Vec<IrStmt>) -> IrExpr {
        let v = self.alloc_local("__i2s_v", IrType::I64);
        let res = self.alloc_local("__i2s_res", IrType::I64);
        let neg = self.alloc_local("__i2s_neg", IrType::I64);
        let u = self.alloc_local("__i2s_u", IrType::I64);
        let tmp = self.alloc_local("__i2s_tmp", IrType::I64);
        let pos = self.alloc_local("__i2s_pos", IrType::I64);
        let total = self.alloc_local("__i2s_tot", IrType::I64);
        let widx = self.alloc_local("__i2s_w", IrType::I64);
        let k = self.alloc_local("__i2s_k", IrType::I64);

        let zero_sid = self.lowerer.intern_str("0");
        out.push(IrStmt::SetLocal { local: v, value: val });

        let mut nonzero_body = Vec::new();
        nonzero_body.push(IrStmt::SetLocal {
            local: neg,
            value: IrExpr::ConstI64(0),
        });
        nonzero_body.push(IrStmt::SetLocal {
            local: u,
            value: IrExpr::LocalGet(v),
        });
        if signed {
            nonzero_body.push(IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SLt,
                    lhs: Box::new(IrExpr::LocalGet(v)),
                    rhs: Box::new(IrExpr::ConstI64(0)),
                },
                then_body: vec![
                    IrStmt::SetLocal {
                        local: neg,
                        value: IrExpr::ConstI64(1),
                    },
                    IrStmt::SetLocal {
                        local: u,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Sub,
                            lhs: Box::new(IrExpr::ConstI64(0)),
                            rhs: Box::new(IrExpr::LocalGet(v)),
                        },
                    },
                ],
                else_body: vec![],
            });
        }
        nonzero_body.push(IrStmt::SetLocal {
            local: tmp,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::ConstI64(32)],
            },
        });
        nonzero_body.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::ConstI64(0),
        });
        nonzero_body.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64Eq,
                    lhs: Box::new(IrExpr::LocalGet(u)),
                    rhs: Box::new(IrExpr::ConstI64(0)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::StoreU8 {
                ptr: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(tmp)),
                    rhs: Box::new(IrExpr::LocalGet(pos)),
                },
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64URem,
                        lhs: Box::new(IrExpr::LocalGet(u)),
                        rhs: Box::new(IrExpr::ConstI64(10)),
                    }),
                    rhs: Box::new(IrExpr::ConstI64(48)),
                },
            },
            IrStmt::SetLocal {
                local: pos,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(pos)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
            IrStmt::SetLocal {
                local: u,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64UDiv,
                    lhs: Box::new(IrExpr::LocalGet(u)),
                    rhs: Box::new(IrExpr::ConstI64(10)),
                },
            },
        ]));

        nonzero_body.push(IrStmt::SetLocal {
            local: total,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::LocalGet(neg)),
            },
        });
        nonzero_body.push(IrStmt::SetLocal {
            local: res,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(total)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                }],
            },
        });
        nonzero_body.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(res),
            offset: 0,
            value: IrExpr::LocalGet(total),
        });
        nonzero_body.push(IrStmt::SetLocal {
            local: widx,
            value: IrExpr::ConstI64(0),
        });
        nonzero_body.push(IrStmt::If {
            cond: IrExpr::LocalGet(neg),
            then_body: vec![
                IrStmt::StoreU8 {
                    ptr: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(res)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    },
                    value: IrExpr::ConstI64(45), // '-'
                },
                IrStmt::SetLocal {
                    local: widx,
                    value: IrExpr::ConstI64(1),
                },
            ],
            else_body: vec![],
        });
        nonzero_body.push(IrStmt::SetLocal {
            local: k,
            value: IrExpr::ConstI64(0),
        });
        nonzero_body.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(k)),
                    rhs: Box::new(IrExpr::LocalGet(pos)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::StoreU8 {
                ptr: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(res)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(widx)),
                        rhs: Box::new(IrExpr::LocalGet(k)),
                    }),
                },
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadU8,
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(tmp)),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Sub,
                            lhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Sub,
                                lhs: Box::new(IrExpr::LocalGet(pos)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            }),
                            rhs: Box::new(IrExpr::LocalGet(k)),
                        }),
                    }],
                },
            },
            IrStmt::SetLocal {
                local: k,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(k)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
        ]));

        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::LocalGet(v)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: res,
                value: IrExpr::StrConst(zero_sid),
            }],
            else_body: nonzero_body,
        });

        IrExpr::LocalGet(res)
    }

    fn emit_html_escape(&mut self, sv: IrExpr, out: &mut Vec<IrStmt>) -> IrExpr {
        let s = self.alloc_local("__he_s", IrType::I64);
        let len = self.alloc_local("__he_len", IrType::I64);
        let i = self.alloc_local("__he_i", IrType::I64);
        let ch = self.alloc_local("__he_ch", IrType::I64);
        let out_len = self.alloc_local("__he_olen", IrType::I64);
        let dst = self.alloc_local("__he_dst", IrType::I64);
        let pos = self.alloc_local("__he_pos", IrType::I64);

        let amp_sid = self.lowerer.intern_str("&amp;");
        let lt_sid = self.lowerer.intern_str("&lt;");
        let gt_sid = self.lowerer.intern_str("&gt;");
        let quot_sid = self.lowerer.intern_str("&quot;");
        let apos_sid = self.lowerer.intern_str("&#39;");

        out.push(IrStmt::SetLocal { local: s, value: sv });
        out.push(IrStmt::SetLocal {
            local: len,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(s)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: out_len,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::SetLocal {
            local: i,
            value: IrExpr::ConstI64(0),
        });

        let add_olen = |n: i64| -> Vec<IrStmt> {
            vec![IrStmt::SetLocal {
                local: out_len,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(out_len)),
                    rhs: Box::new(IrExpr::ConstI64(n)),
                },
            }]
        };
        let eq_ch = |code: i64| IrExpr::BinOp {
            op: IrBinOp::I64Eq,
            lhs: Box::new(IrExpr::LocalGet(ch)),
            rhs: Box::new(IrExpr::ConstI64(code)),
        };

        // Pass 1: compute escaped byte length
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::LocalGet(len)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::SetLocal {
                local: ch,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadU8,
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(s)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                        rhs: Box::new(IrExpr::LocalGet(i)),
                    }],
                },
            },
            IrStmt::If {
                cond: eq_ch(38), // '&'
                then_body: add_olen(5),
                else_body: vec![IrStmt::If {
                    cond: eq_ch(60), // '<'
                    then_body: add_olen(4),
                    else_body: vec![IrStmt::If {
                        cond: eq_ch(62), // '>'
                        then_body: add_olen(4),
                        else_body: vec![IrStmt::If {
                            cond: eq_ch(34), // '"'
                            then_body: add_olen(6),
                            else_body: vec![IrStmt::If {
                                cond: eq_ch(39), // '\''
                                then_body: add_olen(5),
                                else_body: add_olen(1),
                            }],
                        }],
                    }],
                }],
            },
            IrStmt::SetLocal {
                local: i,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
        ]));

        // Fast path: if no characters needed escaping, return `s` directly
        let copy_entity = |sid: StrId, n: i64| -> Vec<IrStmt> {
            vec![
                IrStmt::MemCopy {
                    dst: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(dst)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                        rhs: Box::new(IrExpr::LocalGet(pos)),
                    },
                    src: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::StrConst(sid)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    },
                    len: IrExpr::ConstI64(n),
                },
                IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(n)),
                    },
                },
            ]
        };

        let escape_body = vec![
            IrStmt::SetLocal {
                local: dst,
                value: IrExpr::Builtin {
                    op: BuiltinOp::Alloc,
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(out_len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }],
                },
            },
            IrStmt::StoreI64 {
                ptr: IrExpr::LocalGet(dst),
                offset: 0,
                value: IrExpr::LocalGet(out_len),
            },
            IrStmt::SetLocal {
                local: i,
                value: IrExpr::ConstI64(0),
            },
            IrStmt::SetLocal {
                local: pos,
                value: IrExpr::ConstI64(0),
            },
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::LocalGet(len)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                IrStmt::SetLocal {
                    local: ch,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadU8,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(s)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                            rhs: Box::new(IrExpr::LocalGet(i)),
                        }],
                    },
                },
                IrStmt::If {
                    cond: eq_ch(38),
                    then_body: copy_entity(amp_sid, 5),
                    else_body: vec![IrStmt::If {
                        cond: eq_ch(60),
                        then_body: copy_entity(lt_sid, 4),
                        else_body: vec![IrStmt::If {
                            cond: eq_ch(62),
                            then_body: copy_entity(gt_sid, 4),
                            else_body: vec![IrStmt::If {
                                cond: eq_ch(34),
                                then_body: copy_entity(quot_sid, 6),
                                else_body: vec![IrStmt::If {
                                    cond: eq_ch(39),
                                    then_body: copy_entity(apos_sid, 5),
                                    else_body: vec![
                                        IrStmt::StoreU8 {
                                            ptr: IrExpr::BinOp {
                                                op: IrBinOp::I64Add,
                                                lhs: Box::new(IrExpr::BinOp {
                                                    op: IrBinOp::I64Add,
                                                    lhs: Box::new(IrExpr::LocalGet(dst)),
                                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                                }),
                                                rhs: Box::new(IrExpr::LocalGet(pos)),
                                            },
                                            value: IrExpr::LocalGet(ch),
                                        },
                                        IrStmt::SetLocal {
                                            local: pos,
                                            value: IrExpr::BinOp {
                                                op: IrBinOp::I64Add,
                                                lhs: Box::new(IrExpr::LocalGet(pos)),
                                                rhs: Box::new(IrExpr::ConstI64(1)),
                                            },
                                        },
                                    ],
                                }],
                            }],
                        }],
                    }],
                },
                IrStmt::SetLocal {
                    local: i,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(i)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                },
            ]),
        ];

        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::LocalGet(out_len)),
                rhs: Box::new(IrExpr::LocalGet(len)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: dst,
                value: IrExpr::LocalGet(s),
            }],
            else_body: escape_body,
        });

        IrExpr::LocalGet(dst)
    }

    fn emit_html_el(
        &mut self,
        tag_v: IrExpr,
        attrs_v: IrExpr,
        children_v: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let tag = self.alloc_local("__el_tag", IrType::I64);
        let attrs = self.alloc_local("__el_attrs", IrType::I64);
        let children = self.alloc_local("__el_ch", IrType::I64);
        let tlen = self.alloc_local("__el_tlen", IrType::I64);
        let alen = self.alloc_local("__el_alen", IrType::I64);
        let clen = self.alloc_local("__el_clen", IrType::I64);
        let cbytes = self.alloc_local("__el_cb", IrType::I64);
        let i = self.alloc_local("__el_i", IrType::I64);
        let child = self.alloc_local("__el_c", IrType::I64);
        let child_len = self.alloc_local("__el_cl", IrType::I64);
        let total = self.alloc_local("__el_tot", IrType::I64);
        let dst = self.alloc_local("__el_dst", IrType::I64);
        let pos = self.alloc_local("__el_pos", IrType::I64);

        out.push(IrStmt::SetLocal { local: tag, value: tag_v });
        out.push(IrStmt::SetLocal { local: attrs, value: attrs_v });
        out.push(IrStmt::SetLocal { local: children, value: children_v });
        out.push(IrStmt::SetLocal {
            local: tlen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(tag)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: alen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(attrs)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: clen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(children)],
            },
        });

        // Sum children byte lengths
        out.push(IrStmt::SetLocal {
            local: cbytes,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::SetLocal {
            local: i,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::LocalGet(clen)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::SetLocal {
                local: child,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(16),
                            args: vec![IrExpr::LocalGet(children)],
                        }),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(i)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                    }],
                },
            },
            IrStmt::SetLocal {
                local: cbytes,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(cbytes)),
                    rhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(child)],
                    }),
                },
            },
            IrStmt::SetLocal {
                local: i,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
        ]));

        // total = 5 + 2*tlen + cbytes + (if alen > 0 { 1 + alen } else { 0 })
        out.push(IrStmt::SetLocal {
            local: total,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::ConstI64(5)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(tlen)),
                        rhs: Box::new(IrExpr::ConstI64(2)),
                    }),
                }),
                rhs: Box::new(IrExpr::LocalGet(cbytes)),
            },
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGt,
                lhs: Box::new(IrExpr::LocalGet(alen)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: total,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(total)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(alen)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    }),
                },
            }],
            else_body: vec![],
        });

        out.push(IrStmt::SetLocal {
            local: dst,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(total)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                }],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(dst),
            offset: 0,
            value: IrExpr::LocalGet(total),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::ConstI64(0),
        });

        let dst_at_pos = || IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs: Box::new(IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(dst)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            }),
            rhs: Box::new(IrExpr::LocalGet(pos)),
        };

        // '<'
        out.push(IrStmt::StoreU8 {
            ptr: dst_at_pos(),
            value: IrExpr::ConstI64(60),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::ConstI64(1)),
            },
        });

        // tag
        out.push(IrStmt::MemCopy {
            dst: dst_at_pos(),
            src: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(tag)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            },
            len: IrExpr::LocalGet(tlen),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::LocalGet(tlen)),
            },
        });

        // optional ' ' + attrs
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGt,
                lhs: Box::new(IrExpr::LocalGet(alen)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![
                IrStmt::StoreU8 {
                    ptr: dst_at_pos(),
                    value: IrExpr::ConstI64(32), // ' '
                },
                IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                },
                IrStmt::MemCopy {
                    dst: dst_at_pos(),
                    src: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(attrs)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    },
                    len: IrExpr::LocalGet(alen),
                },
                IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::LocalGet(alen)),
                    },
                },
            ],
            else_body: vec![],
        });

        // '>'
        out.push(IrStmt::StoreU8 {
            ptr: dst_at_pos(),
            value: IrExpr::ConstI64(62),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::ConstI64(1)),
            },
        });

        // copy children
        out.push(IrStmt::SetLocal {
            local: i,
            value: IrExpr::ConstI64(0),
        });
        out.push(IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::LocalGet(clen)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::SetLocal {
                local: child,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::Builtin {
                            op: BuiltinOp::LoadI64(16),
                            args: vec![IrExpr::LocalGet(children)],
                        }),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(i)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                    }],
                },
            },
            IrStmt::SetLocal {
                local: child_len,
                value: IrExpr::Builtin {
                    op: BuiltinOp::LoadI64(0),
                    args: vec![IrExpr::LocalGet(child)],
                },
            },
            IrStmt::MemCopy {
                dst: dst_at_pos(),
                src: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(child)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                },
                len: IrExpr::LocalGet(child_len),
            },
            IrStmt::SetLocal {
                local: pos,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(pos)),
                    rhs: Box::new(IrExpr::LocalGet(child_len)),
                },
            },
            IrStmt::SetLocal {
                local: i,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(i)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
        ]));

        // "</" + tag + ">"
        out.push(IrStmt::StoreU8 {
            ptr: dst_at_pos(),
            value: IrExpr::ConstI64(60),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::ConstI64(1)),
            },
        });
        out.push(IrStmt::StoreU8 {
            ptr: dst_at_pos(),
            value: IrExpr::ConstI64(47), // '/'
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::ConstI64(1)),
            },
        });
        out.push(IrStmt::MemCopy {
            dst: dst_at_pos(),
            src: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(tag)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            },
            len: IrExpr::LocalGet(tlen),
        });
        out.push(IrStmt::SetLocal {
            local: pos,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(pos)),
                rhs: Box::new(IrExpr::LocalGet(tlen)),
            },
        });
        out.push(IrStmt::StoreU8 {
            ptr: dst_at_pos(),
            value: IrExpr::ConstI64(62),
        });

        IrExpr::LocalGet(dst)
    }

    fn emit_value_to_str(&mut self, val: IrExpr, ty: &Ty, out: &mut Vec<IrStmt>) -> IrExpr {
        match ty {
            Ty::Str | Ty::Html => val,
            Ty::I64 => self.emit_int_to_str(val, true, out),
            Ty::U64 => self.emit_int_to_str(val, false, out),
            Ty::F64 => IrExpr::Builtin {
                op: BuiltinOp::F64ToStr,
                args: vec![val],
            },
            Ty::Bool => {
                let res = self.alloc_local("__b2s", IrType::I64);
                let t_sid = self.lowerer.intern_str("true");
                let f_sid = self.lowerer.intern_str("false");
                out.push(IrStmt::If {
                    cond: val,
                    then_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::StrConst(t_sid),
                    }],
                    else_body: vec![IrStmt::SetLocal {
                        local: res,
                        value: IrExpr::StrConst(f_sid),
                    }],
                });
                IrExpr::LocalGet(res)
            }
            _ => self.emit_int_to_str(val, true, out),
        }
    }

    fn get_or_create_trampoline(&mut self, name: &str, target_fid: FnId) -> i64 {
        if let Some(&idx) = self.lowerer.trampolines.get(name) {
            return idx;
        }
        let tid = self.lowerer.alloc_extra_fn_id();
        let table_idx = self.lowerer.register_fn_table(tid);
        self.lowerer.trampolines.insert(name.to_string(), table_idx);

        let (param_tys, ret_ty) = self
            .lowerer
            .checked
            .functions
            .get(name)
            .map(|sig| (sig.params.clone(), sig.ret.clone()))
            .unwrap_or_else(|| (Vec::new(), Ty::I64));

        let mut params = vec![IrLocal {
            id: LocalId(0),
            name: "__env".to_string(),
            ty: IrType::I64,
        }];
        let mut call_args = Vec::with_capacity(param_tys.len());
        for (i, (pname, pty)) in param_tys.iter().enumerate() {
            let lid = LocalId((i + 1) as u32);
            params.push(IrLocal {
                id: lid,
                name: pname.clone(),
                ty: IrType::slot_type(pty),
            });
            call_args.push(IrExpr::LocalGet(lid));
        }

        let ir_ret = IrType::from_ty(&ret_ty);
        let call = IrExpr::Call {
            fn_id: target_fid,
            args: call_args,
            ret_ty: ir_ret,
        };
        let body = if ir_ret == IrType::Void {
            vec![IrStmt::Expr(call), IrStmt::Return(None)]
        } else {
            vec![IrStmt::Return(Some(call))]
        };
        self.lowerer.extra_functions.push(IrFunction {
            id: tid,
            name: format!("__ia_tramp_{name}"),
            exported: false,
            params,
            locals: Vec::new(),
            stack_slots: Vec::new(),
            source_file: String::new(),
            source_line: 0,
            source_col: 0,
            ret_ty: ir_ret,
            body,
        });
        table_idx
    }

    fn is_v2_builtin(&self, name: &str) -> bool {
        matches!(
            name,
            "heap_live_allocs"
                | "heap_live_bytes"
                | "buf_free"
                | "arena_free"
                | "mem_free"
                | "f64_to_str"
                | "i64_to_f64"
                | "f64_to_i64"
                | "fs_read"
                | "fs_write"
                | "fs_exists"
                | "fs_remove"
                | "fs_list_dir"
                | "net_http_get"
                | "net_http_post"
                | "net_http_put"
                | "net_http_patch"
                | "net_http_delete"
                | "net_http_request"
                | "http_listen"
                | "http_local_port"
                | "http_accept"
                | "http_req_method"
                | "http_req_path"
                | "http_req_body"
                | "http_req_header"
                | "http_req_query"
                | "http_req_query_param"
                | "http_respond"
                | "http_respond_headers"
                | "http_close"
                | "ws_connect"
                | "ws_send"
                | "ws_recv"
                | "ws_close"
                | "http_upgrade_ws"
                | "db_open"
                | "db_exec"
                | "db_exec_params"
                | "db_query"
                | "db_query_params"
                | "db_close"
                | "storage_set"
                | "storage_get"
                | "storage_remove"
                | "env_get"
                | "args_len"
                | "args_get"
                | "clock_ms"
                | "time_now_ms"
                | "time_local_offset_min"
                | "sleep_ms"
                | "list_map"
                | "list_filter"
                | "list_fold"
                | "list_find"
                | "list_any"
                | "list_all"
                | "chan_new"
                | "chan_send"
                | "chan_recv"
                | "chan_try_recv"
                | "chan_len"
                | "chan_close"
                | "chan_is_closed"
                | "spawn"
                | "join"
                | "task_is_done"
                | "yield_now"
                | "block_on"
                | "async_join"
                | "str_slice"
                | "str_contains"
                | "str_starts_with"
                | "str_ends_with"
                | "str_trim"
                | "str_split"
                | "str_replace"
                | "str_index_of"
                | "str_parse_i64"
                | "str_to_upper"
                | "str_to_lower"
                | "str_repeat"
                | "str_char_at"
                | "str_parse_f64"
                | "str_chars_len"
                | "str_char_nth"
                | "str_chars"
                | "str_graphemes_len"
                | "str_graphemes"
                | "str_slice_chars"
                | "regex_is_match"
                | "regex_find"
                | "regex_find_all"
                | "regex_replace"
                | "date_format_iso"
                | "date_parse_iso"
                | "date_from_ymd_hms"
                | "date_parts"
                | "date_weekday"
                | "date_add_days"
                | "url_encode"
                | "url_decode"
                | "url_query_get"
                | "hash_fnv64"
                | "hash_sha256"
                | "rand_next"
                | "json_escape"
                | "json_get_raw"
                | "json_get_str"
                | "json_get_i64"
                | "json_get_f64"
                | "json_get_bool"
                | "json_array_items"
                | "json_is_valid"
        )
    }

    fn emit_list_push_local(
        &mut self,
        list_loc: LocalId,
        val: IrExpr,
        elem_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) {
        let v = self.alloc_local("__lp_v", IrType::slot_type(elem_ty));
        let len = self.alloc_local("__lp_len", IrType::I64);
        let cap = self.alloc_local("__lp_cap", IrType::I64);
        let data = self.alloc_local("__lp_data", IrType::I64);
        let new_cap = self.alloc_local("__lp_ncap", IrType::I64);
        let new_data = self.alloc_local("__lp_ndata", IrType::I64);

        out.push(IrStmt::SetLocal { local: v, value: val });
        out.push(IrStmt::SetLocal {
            local: len,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(list_loc)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: cap,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(8),
                args: vec![IrExpr::LocalGet(list_loc)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: data,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(16),
                args: vec![IrExpr::LocalGet(list_loc)],
            },
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGe,
                lhs: Box::new(IrExpr::LocalGet(len)),
                rhs: Box::new(IrExpr::LocalGet(cap)),
            },
            then_body: vec![
                IrStmt::SetLocal {
                    local: new_cap,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(cap)),
                        rhs: Box::new(IrExpr::ConstI64(2)),
                    },
                },
                IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(new_cap)),
                        rhs: Box::new(IrExpr::ConstI64(4)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: new_cap,
                        value: IrExpr::ConstI64(4),
                    }],
                    else_body: vec![],
                },
                IrStmt::SetLocal {
                    local: new_data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(new_cap)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }],
                    },
                },
                IrStmt::MemCopy {
                    dst: IrExpr::LocalGet(new_data),
                    src: IrExpr::LocalGet(data),
                    len: IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(len)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    },
                },
                IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Ne,
                        lhs: Box::new(IrExpr::LocalGet(data)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::Free,
                        args: vec![IrExpr::LocalGet(data)],
                    })],
                    else_body: vec![],
                },
                IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(list_loc),
                    offset: 8,
                    value: IrExpr::LocalGet(new_cap),
                },
                IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(list_loc),
                    offset: 16,
                    value: IrExpr::LocalGet(new_data),
                },
                IrStmt::SetLocal {
                    local: data,
                    value: IrExpr::LocalGet(new_data),
                },
            ],
            else_body: vec![],
        });
        let slot_addr = IrExpr::BinOp {
            op: IrBinOp::I64Add,
            lhs: Box::new(IrExpr::LocalGet(data)),
            rhs: Box::new(IrExpr::BinOp {
                op: IrBinOp::I64Mul,
                lhs: Box::new(IrExpr::LocalGet(len)),
                rhs: Box::new(IrExpr::ConstI64(8)),
            }),
        };
        if IrType::slot_type(elem_ty) == IrType::F64 {
            out.push(IrStmt::StoreF64 {
                ptr: slot_addr,
                offset: 0,
                value: IrExpr::LocalGet(v),
            });
        } else {
            out.push(IrStmt::StoreI64 {
                ptr: slot_addr,
                offset: 0,
                value: IrExpr::LocalGet(v),
            });
        }
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(list_loc),
            offset: 0,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Add,
                lhs: Box::new(IrExpr::LocalGet(len)),
                rhs: Box::new(IrExpr::ConstI64(1)),
            },
        });
    }

    fn emit_str_slice_raw(
        &mut self,
        sp: LocalId,
        start_expr: IrExpr,
        end_expr: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        let slen = self.alloc_local("__sl_len", IrType::I64);
        let st = self.alloc_local("__sl_st", IrType::I64);
        let en = self.alloc_local("__sl_en", IrType::I64);
        let nlen = self.alloc_local("__sl_nl", IrType::I64);
        let dst = self.alloc_local("__sl_dst", IrType::I64);
        out.push(IrStmt::SetLocal {
            local: slen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(sp)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: st,
            value: start_expr,
        });
        out.push(IrStmt::SetLocal {
            local: en,
            value: end_expr,
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(st)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: st,
                value: IrExpr::ConstI64(0),
            }],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGt,
                lhs: Box::new(IrExpr::LocalGet(st)),
                rhs: Box::new(IrExpr::LocalGet(slen)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: st,
                value: IrExpr::LocalGet(slen),
            }],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(en)),
                rhs: Box::new(IrExpr::LocalGet(st)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: en,
                value: IrExpr::LocalGet(st),
            }],
            else_body: vec![],
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGt,
                lhs: Box::new(IrExpr::LocalGet(en)),
                rhs: Box::new(IrExpr::LocalGet(slen)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: en,
                value: IrExpr::LocalGet(slen),
            }],
            else_body: vec![],
        });
        out.push(IrStmt::SetLocal {
            local: nlen,
            value: IrExpr::BinOp {
                op: IrBinOp::I64Sub,
                lhs: Box::new(IrExpr::LocalGet(en)),
                rhs: Box::new(IrExpr::LocalGet(st)),
            },
        });
        out.push(IrStmt::SetLocal {
            local: dst,
            value: IrExpr::Builtin {
                op: BuiltinOp::Alloc,
                args: vec![IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(nlen)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                }],
            },
        });
        out.push(IrStmt::StoreI64 {
            ptr: IrExpr::LocalGet(dst),
            offset: 0,
            value: IrExpr::LocalGet(nlen),
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SGt,
                lhs: Box::new(IrExpr::LocalGet(nlen)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::MemCopy {
                dst: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(dst)),
                    rhs: Box::new(IrExpr::ConstI64(8)),
                },
                src: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(sp)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                    rhs: Box::new(IrExpr::LocalGet(st)),
                },
                len: IrExpr::LocalGet(nlen),
            }],
            else_body: vec![],
        });
        IrExpr::LocalGet(dst)
    }

    fn emit_str_find_from(
        &mut self,
        hay: LocalId,
        pat: LocalId,
        start_expr: IrExpr,
        out: &mut Vec<IrStmt>,
    ) -> LocalId {
        let hlen = self.alloc_local("__sf_hl", IrType::I64);
        let plen = self.alloc_local("__sf_pl", IrType::I64);
        let st = self.alloc_local("__sf_st", IrType::I64);
        let limit = self.alloc_local("__sf_lim", IrType::I64);
        let pos = self.alloc_local("__sf_pos", IrType::I64);
        let j = self.alloc_local("__sf_j", IrType::I64);
        let matched = self.alloc_local("__sf_ok", IrType::I64);
        let res = self.alloc_local("__sf_res", IrType::I64);

        out.push(IrStmt::SetLocal {
            local: hlen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(hay)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: plen,
            value: IrExpr::Builtin {
                op: BuiltinOp::LoadI64(0),
                args: vec![IrExpr::LocalGet(pat)],
            },
        });
        out.push(IrStmt::SetLocal {
            local: st,
            value: start_expr,
        });
        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64SLt,
                lhs: Box::new(IrExpr::LocalGet(st)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::SetLocal {
                local: st,
                value: IrExpr::ConstI64(0),
            }],
            else_body: vec![],
        });
        out.push(IrStmt::SetLocal {
            local: res,
            value: IrExpr::ConstI64(-1),
        });

        let inner_loop = IrStmt::Loop(vec![
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(j)),
                    rhs: Box::new(IrExpr::LocalGet(plen)),
                },
                then_body: vec![IrStmt::Break],
                else_body: vec![],
            },
            IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64Ne,
                    lhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadU8,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(hay)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                            rhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(pos)),
                                rhs: Box::new(IrExpr::LocalGet(j)),
                            }),
                        }],
                    }),
                    rhs: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadU8,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(pat)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }),
                            rhs: Box::new(IrExpr::LocalGet(j)),
                        }],
                    }),
                },
                then_body: vec![
                    IrStmt::SetLocal {
                        local: matched,
                        value: IrExpr::ConstI64(0),
                    },
                    IrStmt::Break,
                ],
                else_body: vec![],
            },
            IrStmt::SetLocal {
                local: j,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(j)),
                    rhs: Box::new(IrExpr::ConstI64(1)),
                },
            },
        ]);

        let search_body = vec![
            IrStmt::SetLocal {
                local: limit,
                value: IrExpr::BinOp {
                    op: IrBinOp::I64Sub,
                    lhs: Box::new(IrExpr::LocalGet(hlen)),
                    rhs: Box::new(IrExpr::LocalGet(plen)),
                },
            },
            IrStmt::SetLocal {
                local: pos,
                value: IrExpr::LocalGet(st),
            },
            IrStmt::Loop(vec![
                IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGt,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::LocalGet(limit)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                },
                IrStmt::SetLocal {
                    local: j,
                    value: IrExpr::ConstI64(0),
                },
                IrStmt::SetLocal {
                    local: matched,
                    value: IrExpr::ConstI64(1),
                },
                inner_loop,
                IrStmt::If {
                    cond: IrExpr::LocalGet(matched),
                    then_body: vec![
                        IrStmt::SetLocal {
                            local: res,
                            value: IrExpr::LocalGet(pos),
                        },
                        IrStmt::Break,
                    ],
                    else_body: vec![],
                },
                IrStmt::SetLocal {
                    local: pos,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                },
            ]),
        ];

        out.push(IrStmt::If {
            cond: IrExpr::BinOp {
                op: IrBinOp::I64Eq,
                lhs: Box::new(IrExpr::LocalGet(plen)),
                rhs: Box::new(IrExpr::ConstI64(0)),
            },
            then_body: vec![IrStmt::If {
                cond: IrExpr::BinOp {
                    op: IrBinOp::I64SLe,
                    lhs: Box::new(IrExpr::LocalGet(st)),
                    rhs: Box::new(IrExpr::LocalGet(hlen)),
                },
                then_body: vec![IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::LocalGet(st),
                }],
                else_body: vec![],
            }],
            else_body: search_body,
        });
        res
    }

    fn lower_v2_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        ret_ty: &Ty,
        out: &mut Vec<IrStmt>,
    ) -> IrExpr {
        match name {
            "heap_live_allocs" => IrExpr::Builtin {
                op: BuiltinOp::HeapLiveAllocs,
                args: vec![],
            },
            "heap_live_bytes" => IrExpr::Builtin {
                op: BuiltinOp::HeapLiveBytes,
                args: vec![],
            },
            "buf_free" => {
                let v = self.lower_expr(&args[0], out);
                let loc = self.alloc_local("__bfree", IrType::I64);
                out.push(IrStmt::SetLocal { local: loc, value: v });
                self.emit_single_drop(loc, DropAction::FreeBuffer, out);
                IrExpr::ConstI64(0)
            }
            "arena_free" => {
                let v = self.lower_expr(&args[0], out);
                let loc = self.alloc_local("__afree", IrType::I64);
                out.push(IrStmt::SetLocal { local: loc, value: v });
                self.emit_single_drop(loc, DropAction::FreeArena, out);
                IrExpr::ConstI64(0)
            }
            "mem_free" => {
                let ptr = self.lower_expr(&args[0], out);
                out.push(IrStmt::Expr(IrExpr::Builtin {
                    op: BuiltinOp::Free,
                    args: vec![ptr],
                }));
                IrExpr::ConstI64(0)
            }
            "f64_to_str" => IrExpr::Builtin {
                op: BuiltinOp::F64ToStr,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "i64_to_f64" => IrExpr::Builtin {
                op: BuiltinOp::I64ToF64,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "f64_to_i64" => IrExpr::Builtin {
                op: BuiltinOp::F64ToI64,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "fs_read" | "fs_write" | "fs_exists" | "fs_remove" | "fs_list_dir"
            | "net_http_get" | "net_http_post" | "net_http_put" | "net_http_patch"
            | "net_http_delete" | "net_http_request" | "http_listen" | "http_local_port"
            | "http_accept" | "http_req_method" | "http_req_path" | "http_req_body"
            | "http_req_header" | "http_req_query" | "http_req_query_param"
            | "http_respond" | "http_respond_headers" | "ws_connect" | "ws_send"
            | "ws_recv" | "http_upgrade_ws" | "db_open" | "db_exec" | "db_exec_params"
            | "db_query" | "db_query_params" | "storage_get" | "env_get" | "args_len"
            | "args_get" | "clock_ms" | "time_now_ms" | "time_local_offset_min" => {
                let op = match name {
                    "fs_read" => BuiltinOp::FsRead,
                    "fs_write" => BuiltinOp::FsWrite,
                    "fs_exists" => BuiltinOp::FsExists,
                    "fs_remove" => BuiltinOp::FsRemove,
                    "fs_list_dir" => BuiltinOp::FsListDir,
                    "net_http_get" => BuiltinOp::NetHttpGet,
                    "net_http_post" => BuiltinOp::NetHttpPost,
                    "net_http_put" => BuiltinOp::NetHttpPut,
                    "net_http_patch" => BuiltinOp::NetHttpPatch,
                    "net_http_delete" => BuiltinOp::NetHttpDelete,
                    "net_http_request" => BuiltinOp::NetHttpRequest,
                    "http_listen" => BuiltinOp::HttpListen,
                    "http_local_port" => BuiltinOp::HttpLocalPort,
                    "http_accept" => BuiltinOp::HttpAccept,
                    "http_req_method" => BuiltinOp::HttpReqMethod,
                    "http_req_path" => BuiltinOp::HttpReqPath,
                    "http_req_body" => BuiltinOp::HttpReqBody,
                    "http_req_header" => BuiltinOp::HttpReqHeader,
                    "http_req_query" => BuiltinOp::HttpReqQuery,
                    "http_req_query_param" => BuiltinOp::HttpReqQueryParam,
                    "http_respond" => BuiltinOp::HttpRespond,
                    "http_respond_headers" => BuiltinOp::HttpRespondHeaders,
                    "ws_connect" => BuiltinOp::WsConnect,
                    "ws_send" => BuiltinOp::WsSend,
                    "ws_recv" => BuiltinOp::WsRecv,
                    "http_upgrade_ws" => BuiltinOp::HttpUpgradeWs,
                    "db_open" => BuiltinOp::DbOpen,
                    "db_exec" => BuiltinOp::DbExec,
                    "db_exec_params" => BuiltinOp::DbExecParams,
                    "db_query" => BuiltinOp::DbQuery,
                    "db_query_params" => BuiltinOp::DbQueryParams,
                    "storage_get" => BuiltinOp::StorageGet,
                    "env_get" => BuiltinOp::EnvGet,
                    "args_len" => BuiltinOp::ArgsLen,
                    "args_get" => BuiltinOp::ArgsGet,
                    "time_local_offset_min" => BuiltinOp::TimeLocalOffsetMin,
                    _ => BuiltinOp::ClockMs,
                };
                let lowered: Vec<IrExpr> = args.iter().map(|a| self.lower_expr(a, out)).collect();
                IrExpr::Builtin { op, args: lowered }
            }
            "http_close" | "ws_close" | "db_close" | "storage_set" | "storage_remove"
            | "sleep_ms" => {
                let op = match name {
                    "http_close" => BuiltinOp::HttpClose,
                    "ws_close" => BuiltinOp::WsClose,
                    "db_close" => BuiltinOp::DbClose,
                    "storage_set" => BuiltinOp::StorageSet,
                    "storage_remove" => BuiltinOp::StorageRemove,
                    _ => BuiltinOp::SleepMs,
                };
                let lowered: Vec<IrExpr> = args.iter().map(|a| self.lower_expr(a, out)).collect();
                out.push(IrStmt::Expr(IrExpr::Builtin { op, args: lowered }));
                IrExpr::ConstI64(0)
            }
            "str_chars_len" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_str_chars_len();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "str_char_nth" => {
                let s = self.lower_expr(&args[0], out);
                let idx = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_str_char_nth();
                IrExpr::Call { fn_id: fid, args: vec![s, idx], ret_ty: IrType::I64 }
            }
            "str_chars" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_str_chars();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "str_graphemes_len" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_str_graphemes_len();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "str_graphemes" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_str_graphemes();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "str_slice_chars" => {
                let s = self.lower_expr(&args[0], out);
                let st = self.lower_expr(&args[1], out);
                let en = self.lower_expr(&args[2], out);
                let fid = self.get_or_build_str_slice_chars();
                IrExpr::Call { fn_id: fid, args: vec![s, st, en], ret_ty: IrType::I64 }
            }
            "regex_is_match" => {
                let p = self.lower_expr(&args[0], out);
                let t = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_regex_is_match();
                IrExpr::Call { fn_id: fid, args: vec![p, t], ret_ty: IrType::I64 }
            }
            "regex_find" => {
                let p = self.lower_expr(&args[0], out);
                let t = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_regex_find();
                IrExpr::Call { fn_id: fid, args: vec![p, t], ret_ty: IrType::I64 }
            }
            "regex_find_all" => {
                let p = self.lower_expr(&args[0], out);
                let t = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_regex_find_all();
                IrExpr::Call { fn_id: fid, args: vec![p, t], ret_ty: IrType::I64 }
            }
            "regex_replace" => {
                let p = self.lower_expr(&args[0], out);
                let t = self.lower_expr(&args[1], out);
                let r = self.lower_expr(&args[2], out);
                let fid = self.get_or_build_regex_replace();
                IrExpr::Call { fn_id: fid, args: vec![p, t, r], ret_ty: IrType::I64 }
            }
            "date_format_iso" => {
                let ms = self.lower_expr(&args[0], out);
                let tz = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_date_format_iso();
                IrExpr::Call { fn_id: fid, args: vec![ms, tz], ret_ty: IrType::I64 }
            }
            "date_parse_iso" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_date_parse_iso();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "date_from_ymd_hms" => {
                let lowered: Vec<IrExpr> = args.iter().map(|a| self.lower_expr(a, out)).collect();
                let fid = self.get_or_build_date_from_ymd_hms();
                IrExpr::Call { fn_id: fid, args: lowered, ret_ty: IrType::I64 }
            }
            "date_parts" => {
                let ms = self.lower_expr(&args[0], out);
                let tz = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_date_parts();
                IrExpr::Call { fn_id: fid, args: vec![ms, tz], ret_ty: IrType::I64 }
            }
            "date_weekday" => {
                let ms = self.lower_expr(&args[0], out);
                let tz = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_date_weekday();
                IrExpr::Call { fn_id: fid, args: vec![ms, tz], ret_ty: IrType::I64 }
            }
            "date_add_days" => {
                let ms = self.lower_expr(&args[0], out);
                let days = self.lower_expr(&args[1], out);
                IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(ms),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(days),
                        rhs: Box::new(IrExpr::ConstI64(86_400_000)),
                    }),
                }
            }
            "url_encode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_url_encode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "url_decode" => {
                let s = self.lower_expr(&args[0], out);
                let fid = self.get_or_build_url_decode();
                IrExpr::Call { fn_id: fid, args: vec![s], ret_ty: IrType::I64 }
            }
            "url_query_get" => {
                let u = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                let fid = self.get_or_build_url_query_get();
                IrExpr::Call { fn_id: fid, args: vec![u, k], ret_ty: IrType::I64 }
            }
            "yield_now" => self.emit_yield_now(out),
            "block_on" => self.emit_block_on(&args[0], ret_ty, out),
            "async_join" => {
                let (t1, t2) = match ret_ty {
                    Ty::Tuple(ts) if ts.len() == 2 => (ts[0].clone(), ts[1].clone()),
                    _ => (Ty::I64, Ty::I64),
                };
                self.emit_async_join(&args[0], &args[1], &t1, &t2, out)
            }
            "str_to_upper" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_str_case(s, true, out)
            }
            "str_to_lower" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_str_case(s, false, out)
            }
            "str_repeat" => {
                let s = self.lower_expr(&args[0], out);
                let n = self.lower_expr(&args[1], out);
                self.emit_str_repeat(s, n, out)
            }
            "str_char_at" => {
                let s = self.lower_expr(&args[0], out);
                let idx = self.lower_expr(&args[1], out);
                self.emit_str_char_at(s, idx, out)
            }
            "str_parse_f64" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_str_parse_f64(s)
            }
            "hash_fnv64" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_hash_fnv64(s, out)
            }
            "hash_sha256" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_hash_sha256(s)
            }
            "rand_next" => {
                let seed = self.lower_expr(&args[0], out);
                self.emit_rand_next(seed, out)
            }
            "json_escape" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_json_escape(s)
            }
            "json_get_raw" => {
                let j = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                self.emit_json_get_raw(j, k)
            }
            "json_get_str" => {
                let j = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                self.emit_json_get_str(j, k)
            }
            "json_get_i64" => {
                let j = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                self.emit_json_get_i64(j, k)
            }
            "json_get_f64" => {
                let j = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                self.emit_json_get_f64(j, k)
            }
            "json_get_bool" => {
                let j = self.lower_expr(&args[0], out);
                let k = self.lower_expr(&args[1], out);
                self.emit_json_get_bool(j, k)
            }
            "json_array_items" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_json_array_items(s)
            }
            "json_is_valid" => {
                let s = self.lower_expr(&args[0], out);
                self.emit_json_is_valid(s)
            }
            "list_find" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__lfn_l", IrType::I64);
                let fp = self.alloc_local("__lfn_f", IrType::I64);
                let len = self.alloc_local("__lfn_len", IrType::I64);
                let sdata = self.alloc_local("__lfn_d", IrType::I64);
                let idx = self.alloc_local("__lfn_i", IrType::I64);
                let item = self.alloc_local("__lfn_it", IrType::slot_type(&elem_ty));
                let res = self.alloc_local("__lfn_res", IrType::I64);

                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: sdata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                let none_v = self.alloc_none(out);
                out.push(IrStmt::SetLocal { local: res, value: none_v });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut found_b = Vec::new();
                let some_v = self.alloc_tagged_1(0, &elem_ty, IrExpr::LocalGet(item), &mut found_b);
                found_b.push(IrStmt::SetLocal { local: res, value: some_v });
                found_b.push(IrStmt::Break);
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(len)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: item,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(sdata)),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(idx)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }),
                            }],
                        },
                    },
                    IrStmt::If {
                        cond: IrExpr::CallIndirect {
                            fn_idx: Box::new(IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(fp)],
                            }),
                            args: vec![IrExpr::LocalGet(fp), IrExpr::LocalGet(item)],
                            param_tys: vec![IrType::I64, IrType::slot_type(&elem_ty)],
                            ret_ty: IrType::I64,
                        },
                        then_body: found_b,
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(res)
            }
            "list_any" | "list_all" => {
                let is_any = name == "list_any";
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__la_l", IrType::I64);
                let fp = self.alloc_local("__la_f", IrType::I64);
                let len = self.alloc_local("__la_len", IrType::I64);
                let sdata = self.alloc_local("__la_d", IrType::I64);
                let idx = self.alloc_local("__la_i", IrType::I64);
                let res = self.alloc_local("__la_res", IrType::I64);

                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: sdata,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: res,
                    value: IrExpr::ConstI64(i64::from(!is_any)),
                });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let pred = IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(fp)],
                    }),
                    args: vec![
                        IrExpr::LocalGet(fp),
                        IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(sdata)),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(idx)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }),
                            }],
                        },
                    ],
                    param_tys: vec![IrType::I64, IrType::slot_type(&elem_ty)],
                    ret_ty: IrType::I64,
                };
                let cond = if is_any { pred } else { IrExpr::BoolNot(Box::new(pred)) };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(len)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::If {
                        cond,
                        then_body: vec![
                            IrStmt::SetLocal {
                                local: res,
                                value: IrExpr::ConstI64(i64::from(is_any)),
                            },
                            IrStmt::Break,
                        ],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(res)
            }
            "chan_new" => IrExpr::Builtin {
                op: BuiltinOp::ChanNew,
                args: vec![],
            },
            "chan_send" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Channel(t) => *t,
                    _ => Ty::I64,
                };
                let cv = self.lower_expr(&args[0], out);
                let vv = self.lower_expr(&args[1], out);
                let op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::ChanSendF64
                } else {
                    BuiltinOp::ChanSend
                };
                IrExpr::Builtin { op, args: vec![cv, vv] }
            }
            "chan_recv" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Channel(t) => *t,
                    _ => Ty::I64,
                };
                let cv = self.lower_expr(&args[0], out);
                let op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::ChanRecvF64
                } else {
                    BuiltinOp::ChanRecv
                };
                IrExpr::Builtin { op, args: vec![cv] }
            }
            "chan_try_recv" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::Channel(t) => *t,
                    _ => Ty::I64,
                };
                let cv = self.lower_expr(&args[0], out);
                let op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::ChanTryRecvF64
                } else {
                    BuiltinOp::ChanTryRecv
                };
                IrExpr::Builtin { op, args: vec![cv] }
            }
            "chan_len" => IrExpr::Builtin {
                op: BuiltinOp::ChanLen,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "chan_close" => {
                let cv = self.lower_expr(&args[0], out);
                out.push(IrStmt::Expr(IrExpr::Builtin {
                    op: BuiltinOp::ChanClose,
                    args: vec![cv],
                }));
                IrExpr::ConstI64(0)
            }
            "chan_is_closed" => IrExpr::Builtin {
                op: BuiltinOp::ChanIsClosed,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "spawn" => {
                let res_ty = match ret_ty {
                    Ty::Task(t) => t.as_ref().clone(),
                    _ => Ty::I64,
                };
                let ret_kind = if res_ty == Ty::Unit {
                    0
                } else if IrType::slot_type(&res_ty) == IrType::F64 {
                    2
                } else {
                    1
                };
                let free_env = if matches!(args[0].kind, ExprKind::Closure { .. }) {
                    1
                } else {
                    0
                };
                let fv = self.lower_expr(&args[0], out);
                IrExpr::Builtin {
                    op: BuiltinOp::ThreadSpawn,
                    args: vec![fv, IrExpr::ConstI64(ret_kind), IrExpr::ConstI64(free_env)],
                }
            }
            "join" => {
                let ptr = self.lower_expr(&args[0], out);
                let op = if IrType::slot_type(ret_ty) == IrType::F64 {
                    BuiltinOp::ThreadJoinF64
                } else {
                    BuiltinOp::ThreadJoin
                };
                IrExpr::Builtin { op, args: vec![ptr] }
            }
            "task_is_done" => IrExpr::Builtin {
                op: BuiltinOp::ThreadIsDone,
                args: vec![self.lower_expr(&args[0], out)],
            },
            "list_map" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let out_elem_ty = match ret_ty {
                    Ty::List(e) => e.as_ref().clone(),
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__lm_l", IrType::I64);
                let fp = self.alloc_local("__lm_f", IrType::I64);
                let len = self.alloc_local("__lm_len", IrType::I64);
                let src_data = self.alloc_local("__lm_sdata", IrType::I64);
                let cap = self.alloc_local("__lm_cap", IrType::I64);
                let dst_hdr = self.alloc_local("__lm_dhdr", IrType::I64);
                let dst_data = self.alloc_local("__lm_ddata", IrType::I64);
                let idx = self.alloc_local("__lm_i", IrType::I64);

                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: src_data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: cap,
                    value: IrExpr::LocalGet(len),
                });
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(cap)),
                        rhs: Box::new(IrExpr::ConstI64(4)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: cap,
                        value: IrExpr::ConstI64(4),
                    }],
                    else_body: vec![],
                });
                out.push(IrStmt::SetLocal {
                    local: dst_hdr,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::ConstI64(24)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: dst_data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::Alloc,
                        args: vec![IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(cap)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }],
                    },
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst_hdr),
                    offset: 0,
                    value: IrExpr::LocalGet(len),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst_hdr),
                    offset: 8,
                    value: IrExpr::LocalGet(cap),
                });
                out.push(IrStmt::StoreI64 {
                    ptr: IrExpr::LocalGet(dst_hdr),
                    offset: 16,
                    value: IrExpr::LocalGet(dst_data),
                });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });

                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let src_slot = IrExpr::Builtin {
                    op: load_op,
                    args: vec![IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(src_data)),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Mul,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(8)),
                        }),
                    }],
                };
                let call_res = IrExpr::CallIndirect {
                    fn_idx: Box::new(IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(fp)],
                    }),
                    args: vec![IrExpr::LocalGet(fp), src_slot],
                    param_tys: vec![IrType::I64, IrType::slot_type(&elem_ty)],
                    ret_ty: IrType::from_ty(&out_elem_ty),
                };
                let dst_slot_addr = IrExpr::BinOp {
                    op: IrBinOp::I64Add,
                    lhs: Box::new(IrExpr::LocalGet(dst_data)),
                    rhs: Box::new(IrExpr::BinOp {
                        op: IrBinOp::I64Mul,
                        lhs: Box::new(IrExpr::LocalGet(idx)),
                        rhs: Box::new(IrExpr::ConstI64(8)),
                    }),
                };
                let store_stmt = if IrType::slot_type(&out_elem_ty) == IrType::F64 {
                    IrStmt::StoreF64 {
                        ptr: dst_slot_addr,
                        offset: 0,
                        value: call_res,
                    }
                } else {
                    IrStmt::StoreI64 {
                        ptr: dst_slot_addr,
                        offset: 0,
                        value: call_res,
                    }
                };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(len)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    store_stmt,
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(dst_hdr)
            }
            "list_filter" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let lv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let l = self.alloc_local("__lf_l", IrType::I64);
                let fp = self.alloc_local("__lf_f", IrType::I64);
                let len = self.alloc_local("__lf_len", IrType::I64);
                let src_data = self.alloc_local("__lf_sdata", IrType::I64);
                let idx = self.alloc_local("__lf_i", IrType::I64);
                let item = self.alloc_local("__lf_item", IrType::slot_type(&elem_ty));

                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: src_data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                let dst_hdr = self.emit_list_alloc(0, 4, out);
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                let mut push_body = Vec::new();
                self.emit_list_push_local(dst_hdr, IrExpr::LocalGet(item), &elem_ty, &mut push_body);
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(len)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: item,
                        value: IrExpr::Builtin {
                            op: load_op,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(src_data)),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(idx)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }),
                            }],
                        },
                    },
                    IrStmt::If {
                        cond: IrExpr::CallIndirect {
                            fn_idx: Box::new(IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(fp)],
                            }),
                            args: vec![IrExpr::LocalGet(fp), IrExpr::LocalGet(item)],
                            param_tys: vec![IrType::I64, IrType::slot_type(&elem_ty)],
                            ret_ty: IrType::I64,
                        },
                        then_body: push_body,
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(dst_hdr)
            }
            "list_fold" => {
                let elem_ty = match self.expr_ty(&args[0]) {
                    Ty::List(e) => *e,
                    _ => Ty::I64,
                };
                let acc_ty = self.expr_ty(&args[1]);
                let lv = self.lower_expr(&args[0], out);
                let init_v = self.lower_expr(&args[1], out);
                let fv = self.lower_expr(&args[2], out);
                let l = self.alloc_local("__lo_l", IrType::I64);
                let acc = self.alloc_local("__lo_acc", IrType::slot_type(&acc_ty));
                let fp = self.alloc_local("__lo_f", IrType::I64);
                let len = self.alloc_local("__lo_len", IrType::I64);
                let src_data = self.alloc_local("__lo_sdata", IrType::I64);
                let idx = self.alloc_local("__lo_i", IrType::I64);

                out.push(IrStmt::SetLocal { local: l, value: lv });
                out.push(IrStmt::SetLocal {
                    local: acc,
                    value: init_v,
                });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal {
                    local: len,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: src_data,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(16),
                        args: vec![IrExpr::LocalGet(l)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });
                let load_op = if IrType::slot_type(&elem_ty) == IrType::F64 {
                    BuiltinOp::LoadF64(0)
                } else {
                    BuiltinOp::LoadI64(0)
                };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(len)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: acc,
                        value: IrExpr::CallIndirect {
                            fn_idx: Box::new(IrExpr::Builtin {
                                op: BuiltinOp::LoadI64(0),
                                args: vec![IrExpr::LocalGet(fp)],
                            }),
                            args: vec![
                                IrExpr::LocalGet(fp),
                                IrExpr::LocalGet(acc),
                                IrExpr::Builtin {
                                    op: load_op,
                                    args: vec![IrExpr::BinOp {
                                        op: IrBinOp::I64Add,
                                        lhs: Box::new(IrExpr::LocalGet(src_data)),
                                        rhs: Box::new(IrExpr::BinOp {
                                            op: IrBinOp::I64Mul,
                                            lhs: Box::new(IrExpr::LocalGet(idx)),
                                            rhs: Box::new(IrExpr::ConstI64(8)),
                                        }),
                                    }],
                                },
                            ],
                            param_tys: vec![
                                IrType::I64,
                                IrType::slot_type(&acc_ty),
                                IrType::slot_type(&elem_ty),
                            ],
                            ret_ty: IrType::from_ty(&acc_ty),
                        },
                    },
                    IrStmt::SetLocal {
                        local: idx,
                        value: IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::ConstI64(1)),
                        },
                    },
                ]));
                IrExpr::LocalGet(acc)
            }
            "str_slice" => {
                let sv = self.lower_expr(&args[0], out);
                let st = self.lower_expr(&args[1], out);
                let en = self.lower_expr(&args[2], out);
                let sp = self.alloc_local("__ssl_s", IrType::I64);
                out.push(IrStmt::SetLocal { local: sp, value: sv });
                self.emit_str_slice_raw(sp, st, en, out)
            }
            "str_contains" => {
                let sv = self.lower_expr(&args[0], out);
                let pv = self.lower_expr(&args[1], out);
                let sp = self.alloc_local("__scn_s", IrType::I64);
                let pp = self.alloc_local("__scn_p", IrType::I64);
                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal { local: pp, value: pv });
                let pos = self.emit_str_find_from(sp, pp, IrExpr::ConstI64(0), out);
                IrExpr::BinOp {
                    op: IrBinOp::I64SGe,
                    lhs: Box::new(IrExpr::LocalGet(pos)),
                    rhs: Box::new(IrExpr::ConstI64(0)),
                }
            }
            "str_index_of" => {
                let sv = self.lower_expr(&args[0], out);
                let pv = self.lower_expr(&args[1], out);
                let sp = self.alloc_local("__sio_s", IrType::I64);
                let pp = self.alloc_local("__sio_p", IrType::I64);
                let res = self.alloc_local("__sio_res", IrType::I64);
                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal { local: pp, value: pv });
                let pos = self.emit_str_find_from(sp, pp, IrExpr::ConstI64(0), out);
                let mut some_b = Vec::new();
                let some_v = self.alloc_tagged_1(0, &Ty::I64, IrExpr::LocalGet(pos), &mut some_b);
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
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: some_b,
                    else_body: none_b,
                });
                IrExpr::LocalGet(res)
            }
            "str_starts_with" | "str_ends_with" => {
                let is_end = name == "str_ends_with";
                let sv = self.lower_expr(&args[0], out);
                let pv = self.lower_expr(&args[1], out);
                let sp = self.alloc_local("__spw_s", IrType::I64);
                let pp = self.alloc_local("__spw_p", IrType::I64);
                let slen = self.alloc_local("__spw_sl", IrType::I64);
                let plen = self.alloc_local("__spw_pl", IrType::I64);
                let off = self.alloc_local("__spw_off", IrType::I64);
                let j = self.alloc_local("__spw_j", IrType::I64);
                let ok = self.alloc_local("__spw_ok", IrType::I64);

                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal { local: pp, value: pv });
                out.push(IrStmt::SetLocal {
                    local: slen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: plen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(pp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: ok,
                    value: IrExpr::ConstI64(0),
                });
                let off_val = if is_end {
                    IrExpr::BinOp {
                        op: IrBinOp::I64Sub,
                        lhs: Box::new(IrExpr::LocalGet(slen)),
                        rhs: Box::new(IrExpr::LocalGet(plen)),
                    }
                } else {
                    IrExpr::ConstI64(0)
                };
                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(slen)),
                        rhs: Box::new(IrExpr::LocalGet(plen)),
                    },
                    then_body: vec![
                        IrStmt::SetLocal {
                            local: ok,
                            value: IrExpr::ConstI64(1),
                        },
                        IrStmt::SetLocal {
                            local: off,
                            value: off_val,
                        },
                        IrStmt::SetLocal {
                            local: j,
                            value: IrExpr::ConstI64(0),
                        },
                        IrStmt::Loop(vec![
                            IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64SGe,
                                    lhs: Box::new(IrExpr::LocalGet(j)),
                                    rhs: Box::new(IrExpr::LocalGet(plen)),
                                },
                                then_body: vec![IrStmt::Break],
                                else_body: vec![],
                            },
                            IrStmt::If {
                                cond: IrExpr::BinOp {
                                    op: IrBinOp::I64Ne,
                                    lhs: Box::new(IrExpr::Builtin {
                                        op: BuiltinOp::LoadU8,
                                        args: vec![IrExpr::BinOp {
                                            op: IrBinOp::I64Add,
                                            lhs: Box::new(IrExpr::BinOp {
                                                op: IrBinOp::I64Add,
                                                lhs: Box::new(IrExpr::LocalGet(sp)),
                                                rhs: Box::new(IrExpr::ConstI64(8)),
                                            }),
                                            rhs: Box::new(IrExpr::BinOp {
                                                op: IrBinOp::I64Add,
                                                lhs: Box::new(IrExpr::LocalGet(off)),
                                                rhs: Box::new(IrExpr::LocalGet(j)),
                                            }),
                                        }],
                                    }),
                                    rhs: Box::new(IrExpr::Builtin {
                                        op: BuiltinOp::LoadU8,
                                        args: vec![IrExpr::BinOp {
                                            op: IrBinOp::I64Add,
                                            lhs: Box::new(IrExpr::BinOp {
                                                op: IrBinOp::I64Add,
                                                lhs: Box::new(IrExpr::LocalGet(pp)),
                                                rhs: Box::new(IrExpr::ConstI64(8)),
                                            }),
                                            rhs: Box::new(IrExpr::LocalGet(j)),
                                        }],
                                    }),
                                },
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
                                local: j,
                                value: IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(j)),
                                    rhs: Box::new(IrExpr::ConstI64(1)),
                                },
                            },
                        ]),
                    ],
                    else_body: vec![],
                });
                IrExpr::LocalGet(ok)
            }
            "str_trim" => {
                let sv = self.lower_expr(&args[0], out);
                let sp = self.alloc_local("__tr_s", IrType::I64);
                let slen = self.alloc_local("__tr_len", IrType::I64);
                let st = self.alloc_local("__tr_st", IrType::I64);
                let en = self.alloc_local("__tr_en", IrType::I64);
                let ch = self.alloc_local("__tr_ch", IrType::I64);
                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal {
                    local: slen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: st,
                    value: IrExpr::ConstI64(0),
                });
                out.push(IrStmt::SetLocal {
                    local: en,
                    value: IrExpr::LocalGet(slen),
                });
                let is_ws = |ch_loc: LocalId| -> IrExpr {
                    let eq = |c: i64| {
                        Box::new(IrExpr::BinOp {
                            op: IrBinOp::I64Eq,
                            lhs: Box::new(IrExpr::LocalGet(ch_loc)),
                            rhs: Box::new(IrExpr::ConstI64(c)),
                        })
                    };
                    IrExpr::BinOp {
                        op: IrBinOp::BitOr,
                        lhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::BitOr,
                            lhs: eq(32),
                            rhs: eq(9),
                        }),
                        rhs: Box::new(IrExpr::BinOp {
                            op: IrBinOp::BitOr,
                            lhs: eq(10),
                            rhs: eq(13),
                        }),
                    }
                };
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(st)),
                            rhs: Box::new(IrExpr::LocalGet(en)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadU8,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(sp)),
                                    rhs: Box::new(IrExpr::ConstI64(8)),
                                }),
                                rhs: Box::new(IrExpr::LocalGet(st)),
                            }],
                        },
                    },
                    IrStmt::If {
                        cond: is_ws(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: st,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(st)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            },
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                out.push(IrStmt::Loop(vec![
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SLe,
                            lhs: Box::new(IrExpr::LocalGet(en)),
                            rhs: Box::new(IrExpr::LocalGet(st)),
                        },
                        then_body: vec![IrStmt::Break],
                        else_body: vec![],
                    },
                    IrStmt::SetLocal {
                        local: ch,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadU8,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::LocalGet(sp)),
                                    rhs: Box::new(IrExpr::ConstI64(7)),
                                }),
                                rhs: Box::new(IrExpr::LocalGet(en)),
                            }],
                        },
                    },
                    IrStmt::If {
                        cond: is_ws(ch),
                        then_body: vec![IrStmt::SetLocal {
                            local: en,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Sub,
                                lhs: Box::new(IrExpr::LocalGet(en)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            },
                        }],
                        else_body: vec![IrStmt::Break],
                    },
                ]));
                self.emit_str_slice_raw(sp, IrExpr::LocalGet(st), IrExpr::LocalGet(en), out)
            }
            "str_split" => {
                let sv = self.lower_expr(&args[0], out);
                let sepv = self.lower_expr(&args[1], out);
                let sp = self.alloc_local("__ssp_s", IrType::I64);
                let sepp = self.alloc_local("__ssp_sep", IrType::I64);
                let slen = self.alloc_local("__ssp_sl", IrType::I64);
                let seplen = self.alloc_local("__ssp_pl", IrType::I64);
                let cur = self.alloc_local("__ssp_cur", IrType::I64);
                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal {
                    local: sepp,
                    value: sepv,
                });
                out.push(IrStmt::SetLocal {
                    local: slen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: seplen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sepp)],
                    },
                });
                let list_loc = self.emit_list_alloc(0, 4, out);

                let mut empty_sep_body = vec![IrStmt::SetLocal {
                    local: cur,
                    value: IrExpr::ConstI64(0),
                }];
                let mut byte_loop = Vec::new();
                byte_loop.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SGe,
                        lhs: Box::new(IrExpr::LocalGet(cur)),
                        rhs: Box::new(IrExpr::LocalGet(slen)),
                    },
                    then_body: vec![IrStmt::Break],
                    else_body: vec![],
                });
                let ch_slice = self.emit_str_slice_raw(
                    sp,
                    IrExpr::LocalGet(cur),
                    IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(cur)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                    &mut byte_loop,
                );
                self.emit_list_push_local(list_loc, ch_slice, &Ty::Str, &mut byte_loop);
                byte_loop.push(IrStmt::SetLocal {
                    local: cur,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(cur)),
                        rhs: Box::new(IrExpr::ConstI64(1)),
                    },
                });
                empty_sep_body.push(IrStmt::Loop(byte_loop));

                let mut non_empty_sep_body = vec![IrStmt::SetLocal {
                    local: cur,
                    value: IrExpr::ConstI64(0),
                }];
                let mut split_loop = Vec::new();
                let pos = self.emit_str_find_from(sp, sepp, IrExpr::LocalGet(cur), &mut split_loop);
                let mut tail_b = Vec::new();
                let tail = self.emit_str_slice_raw(
                    sp,
                    IrExpr::LocalGet(cur),
                    IrExpr::LocalGet(slen),
                    &mut tail_b,
                );
                self.emit_list_push_local(list_loc, tail, &Ty::Str, &mut tail_b);
                tail_b.push(IrStmt::Break);

                let mut hit_b = Vec::new();
                let part = self.emit_str_slice_raw(
                    sp,
                    IrExpr::LocalGet(cur),
                    IrExpr::LocalGet(pos),
                    &mut hit_b,
                );
                self.emit_list_push_local(list_loc, part, &Ty::Str, &mut hit_b);
                hit_b.push(IrStmt::SetLocal {
                    local: cur,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::LocalGet(seplen)),
                    },
                });
                split_loop.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: tail_b,
                    else_body: hit_b,
                });
                non_empty_sep_body.push(IrStmt::Loop(split_loop));

                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::LocalGet(seplen)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: empty_sep_body,
                    else_body: non_empty_sep_body,
                });
                IrExpr::LocalGet(list_loc)
            }
            "str_replace" => {
                let sv = self.lower_expr(&args[0], out);
                let fv = self.lower_expr(&args[1], out);
                let tv = self.lower_expr(&args[2], out);
                let sp = self.alloc_local("__srp_s", IrType::I64);
                let fp = self.alloc_local("__srp_f", IrType::I64);
                let tp = self.alloc_local("__srp_t", IrType::I64);
                let slen = self.alloc_local("__srp_sl", IrType::I64);
                let flen = self.alloc_local("__srp_fl", IrType::I64);
                let cur = self.alloc_local("__srp_cur", IrType::I64);
                let acc = self.alloc_local("__srp_acc", IrType::I64);

                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal { local: fp, value: fv });
                out.push(IrStmt::SetLocal { local: tp, value: tv });
                out.push(IrStmt::SetLocal {
                    local: slen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: flen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(fp)],
                    },
                });

                let empty_sid = self.lowerer.intern_str("");
                let mut work_body = vec![
                    IrStmt::SetLocal {
                        local: acc,
                        value: IrExpr::StrConst(empty_sid),
                    },
                    IrStmt::SetLocal {
                        local: cur,
                        value: IrExpr::ConstI64(0),
                    },
                ];
                let mut rep_loop = Vec::new();
                let pos = self.emit_str_find_from(sp, fp, IrExpr::LocalGet(cur), &mut rep_loop);

                let mut tail_b = Vec::new();
                let tail = self.emit_str_slice_raw(
                    sp,
                    IrExpr::LocalGet(cur),
                    IrExpr::LocalGet(slen),
                    &mut tail_b,
                );
                let cat_tail = self.emit_str_concat(IrExpr::LocalGet(acc), tail, &mut tail_b);
                tail_b.push(IrStmt::SetLocal {
                    local: acc,
                    value: cat_tail,
                });
                tail_b.push(IrStmt::Break);

                let mut hit_b = Vec::new();
                let prefix = self.emit_str_slice_raw(
                    sp,
                    IrExpr::LocalGet(cur),
                    IrExpr::LocalGet(pos),
                    &mut hit_b,
                );
                let c1 = self.emit_str_concat(IrExpr::LocalGet(acc), prefix, &mut hit_b);
                let c2 = self.emit_str_concat(c1, IrExpr::LocalGet(tp), &mut hit_b);
                hit_b.push(IrStmt::SetLocal {
                    local: acc,
                    value: c2,
                });
                hit_b.push(IrStmt::SetLocal {
                    local: cur,
                    value: IrExpr::BinOp {
                        op: IrBinOp::I64Add,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::LocalGet(flen)),
                    },
                });

                rep_loop.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLt,
                        lhs: Box::new(IrExpr::LocalGet(pos)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: tail_b,
                    else_body: hit_b,
                });
                work_body.push(IrStmt::Loop(rep_loop));

                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64Eq,
                        lhs: Box::new(IrExpr::LocalGet(flen)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: acc,
                        value: IrExpr::LocalGet(sp),
                    }],
                    else_body: work_body,
                });
                IrExpr::LocalGet(acc)
            }
            "str_parse_i64" => {
                let sv = self.lower_expr(&args[0], out);
                let sp = self.alloc_local("__spi_s", IrType::I64);
                let slen = self.alloc_local("__spi_len", IrType::I64);
                let idx = self.alloc_local("__spi_i", IrType::I64);
                let neg = self.alloc_local("__spi_neg", IrType::I64);
                let ok = self.alloc_local("__spi_ok", IrType::I64);
                let acc = self.alloc_local("__spi_acc", IrType::I64);
                let ch = self.alloc_local("__spi_ch", IrType::I64);
                let res = self.alloc_local("__spi_res", IrType::I64);

                out.push(IrStmt::SetLocal { local: sp, value: sv });
                out.push(IrStmt::SetLocal {
                    local: slen,
                    value: IrExpr::Builtin {
                        op: BuiltinOp::LoadI64(0),
                        args: vec![IrExpr::LocalGet(sp)],
                    },
                });
                out.push(IrStmt::SetLocal {
                    local: ok,
                    value: IrExpr::ConstI64(1),
                });
                out.push(IrStmt::SetLocal {
                    local: idx,
                    value: IrExpr::ConstI64(0),
                });
                out.push(IrStmt::SetLocal {
                    local: neg,
                    value: IrExpr::ConstI64(0),
                });
                out.push(IrStmt::SetLocal {
                    local: acc,
                    value: IrExpr::ConstI64(0),
                });

                let parse_body = vec![
                    IrStmt::SetLocal {
                        local: ch,
                        value: IrExpr::Builtin {
                            op: BuiltinOp::LoadU8,
                            args: vec![IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(sp)),
                                rhs: Box::new(IrExpr::ConstI64(8)),
                            }],
                        },
                    },
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64Eq,
                            lhs: Box::new(IrExpr::LocalGet(ch)),
                            rhs: Box::new(IrExpr::ConstI64(45)),
                        },
                        then_body: vec![
                            IrStmt::SetLocal {
                                local: neg,
                                value: IrExpr::ConstI64(1),
                            },
                            IrStmt::SetLocal {
                                local: idx,
                                value: IrExpr::ConstI64(1),
                            },
                        ],
                        else_body: vec![IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64Eq,
                                lhs: Box::new(IrExpr::LocalGet(ch)),
                                rhs: Box::new(IrExpr::ConstI64(43)),
                            },
                            then_body: vec![IrStmt::SetLocal {
                                local: idx,
                                value: IrExpr::ConstI64(1),
                            }],
                            else_body: vec![],
                        }],
                    },
                    IrStmt::If {
                        cond: IrExpr::BinOp {
                            op: IrBinOp::I64SGe,
                            lhs: Box::new(IrExpr::LocalGet(idx)),
                            rhs: Box::new(IrExpr::LocalGet(slen)),
                        },
                        then_body: vec![IrStmt::SetLocal {
                            local: ok,
                            value: IrExpr::ConstI64(0),
                        }],
                        else_body: vec![],
                    },
                    IrStmt::Loop(vec![
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::I64SGe,
                                lhs: Box::new(IrExpr::LocalGet(idx)),
                                rhs: Box::new(IrExpr::LocalGet(slen)),
                            },
                            then_body: vec![IrStmt::Break],
                            else_body: vec![],
                        },
                        IrStmt::SetLocal {
                            local: ch,
                            value: IrExpr::Builtin {
                                op: BuiltinOp::LoadU8,
                                args: vec![IrExpr::BinOp {
                                    op: IrBinOp::I64Add,
                                    lhs: Box::new(IrExpr::BinOp {
                                        op: IrBinOp::I64Add,
                                        lhs: Box::new(IrExpr::LocalGet(sp)),
                                        rhs: Box::new(IrExpr::ConstI64(8)),
                                    }),
                                    rhs: Box::new(IrExpr::LocalGet(idx)),
                                }],
                            },
                        },
                        IrStmt::If {
                            cond: IrExpr::BinOp {
                                op: IrBinOp::BitOr,
                                lhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64SLt,
                                    lhs: Box::new(IrExpr::LocalGet(ch)),
                                    rhs: Box::new(IrExpr::ConstI64(48)),
                                }),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64SGt,
                                    lhs: Box::new(IrExpr::LocalGet(ch)),
                                    rhs: Box::new(IrExpr::ConstI64(57)),
                                }),
                            },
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
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Mul,
                                    lhs: Box::new(IrExpr::LocalGet(acc)),
                                    rhs: Box::new(IrExpr::ConstI64(10)),
                                }),
                                rhs: Box::new(IrExpr::BinOp {
                                    op: IrBinOp::I64Sub,
                                    lhs: Box::new(IrExpr::LocalGet(ch)),
                                    rhs: Box::new(IrExpr::ConstI64(48)),
                                }),
                            },
                        },
                        IrStmt::SetLocal {
                            local: idx,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(IrExpr::LocalGet(idx)),
                                rhs: Box::new(IrExpr::ConstI64(1)),
                            },
                        },
                    ]),
                    IrStmt::If {
                        cond: IrExpr::LocalGet(neg),
                        then_body: vec![IrStmt::SetLocal {
                            local: acc,
                            value: IrExpr::BinOp {
                                op: IrBinOp::I64Sub,
                                lhs: Box::new(IrExpr::ConstI64(0)),
                                rhs: Box::new(IrExpr::LocalGet(acc)),
                            },
                        }],
                        else_body: vec![],
                    },
                ];

                out.push(IrStmt::If {
                    cond: IrExpr::BinOp {
                        op: IrBinOp::I64SLe,
                        lhs: Box::new(IrExpr::LocalGet(slen)),
                        rhs: Box::new(IrExpr::ConstI64(0)),
                    },
                    then_body: vec![IrStmt::SetLocal {
                        local: ok,
                        value: IrExpr::ConstI64(0),
                    }],
                    else_body: parse_body,
                });

                let mut ok_b = Vec::new();
                let ok_v = self.alloc_tagged_1(0, &Ty::I64, IrExpr::LocalGet(acc), &mut ok_b);
                ok_b.push(IrStmt::SetLocal {
                    local: res,
                    value: ok_v,
                });
                let err_sid = self.lowerer.intern_str("invalid integer");
                let mut err_b = Vec::new();
                let err_v =
                    self.alloc_tagged_1(1, &Ty::Str, IrExpr::StrConst(err_sid), &mut err_b);
                err_b.push(IrStmt::SetLocal {
                    local: res,
                    value: err_v,
                });
                out.push(IrStmt::If {
                    cond: IrExpr::LocalGet(ok),
                    then_body: ok_b,
                    else_body: err_b,
                });
                IrExpr::LocalGet(res)
            }
            _ => IrExpr::ConstI64(0),
        }
    }

    fn struct_field_info(&self, sname: &str, field: &str) -> Option<(ia_typeck::FieldLayout, Ty)> {
        let def = self.lowerer.checked.structs.get(sname)?;
        let idx = def.fields.iter().position(|(n, _)| n == field)?;
        Some((def.field_layouts[idx].clone(), def.fields[idx].1.clone()))
    }

    fn emit_layout_load(&self, ptr: IrExpr, fl: &ia_typeck::FieldLayout, fty: &Ty) -> IrExpr {
        let off = fl.offset as i32;
        if fl.is_float {
            if fl.size == 4 {
                IrExpr::Builtin {
                    op: BuiltinOp::LoadF32(off),
                    args: vec![ptr],
                }
            } else {
                IrExpr::Builtin {
                    op: BuiltinOp::LoadF64(off),
                    args: vec![ptr],
                }
            }
        } else {
            match fl.size {
                1 => {
                    if fl.signed {
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadI8(off),
                            args: vec![ptr],
                        }
                    } else {
                        let addr = if off == 0 {
                            ptr
                        } else {
                            IrExpr::BinOp {
                                op: IrBinOp::I64Add,
                                lhs: Box::new(ptr),
                                rhs: Box::new(IrExpr::ConstI64(off as i64)),
                            }
                        };
                        IrExpr::Builtin {
                            op: BuiltinOp::LoadU8,
                            args: vec![addr],
                        }
                    }
                }
                2 => IrExpr::Builtin {
                    op: if fl.signed {
                        BuiltinOp::LoadI16(off)
                    } else {
                        BuiltinOp::LoadU16(off)
                    },
                    args: vec![ptr],
                },
                4 => IrExpr::Builtin {
                    op: if fl.signed {
                        BuiltinOp::LoadI32(off)
                    } else {
                        BuiltinOp::LoadU32(off)
                    },
                    args: vec![ptr],
                },
                _ => {
                    let op = if IrType::slot_type(fty) == IrType::F64 {
                        BuiltinOp::LoadF64(off)
                    } else {
                        BuiltinOp::LoadI64(off)
                    };
                    IrExpr::Builtin {
                        op,
                        args: vec![ptr],
                    }
                }
            }
        }
    }

    fn emit_layout_store(
        &self,
        ptr: IrExpr,
        fl: &ia_typeck::FieldLayout,
        fty: &Ty,
        value: IrExpr,
        out: &mut Vec<IrStmt>,
    ) {
        let off = fl.offset as i32;
        if fl.is_float {
            if fl.size == 4 {
                out.push(IrStmt::StoreF32 { ptr, offset: off, value });
            } else {
                out.push(IrStmt::StoreF64 { ptr, offset: off, value });
            }
        } else {
            match fl.size {
                1 => {
                    let addr = if off == 0 {
                        ptr
                    } else {
                        IrExpr::BinOp {
                            op: IrBinOp::I64Add,
                            lhs: Box::new(ptr),
                            rhs: Box::new(IrExpr::ConstI64(off as i64)),
                        }
                    };
                    out.push(IrStmt::StoreU8 { ptr: addr, value });
                }
                2 => out.push(IrStmt::StoreI16 { ptr, offset: off, value }),
                4 => out.push(IrStmt::StoreI32 { ptr, offset: off, value }),
                _ => {
                    if IrType::slot_type(fty) == IrType::F64 {
                        out.push(IrStmt::StoreF64 { ptr, offset: off, value });
                    } else {
                        out.push(IrStmt::StoreI64 { ptr, offset: off, value });
                    }
                }
            }
        }
    }
}

fn expr_may_trap_or_call(e: &IrExpr, me: FnId) -> bool {
    match e {
        // A direct self-call adds no trap source the body does not already show.
        IrExpr::Call { fn_id, args, .. } if *fn_id == me => args.iter().any(|a| expr_may_trap_or_call(a, me)),
        IrExpr::Call { .. } | IrExpr::CallIndirect { .. } | IrExpr::CallExtern { .. } => true,
        IrExpr::BinOp { op, lhs, rhs } => {
            matches!(
                op,
                IrBinOp::I64SDiv | IrBinOp::I64UDiv | IrBinOp::I64SRem | IrBinOp::I64URem
            ) || expr_may_trap_or_call(lhs, me)
                || expr_may_trap_or_call(rhs, me)
        }
        IrExpr::NegI64(x) | IrExpr::NegF64(x) | IrExpr::BoolNot(x) => expr_may_trap_or_call(x, me),
        IrExpr::Builtin { args, .. } => args.iter().any(|a| expr_may_trap_or_call(a, me)),
        _ => false,
    }
}

fn stmts_may_trap_or_call(stmts: &[IrStmt], me: FnId) -> bool {
    stmts.iter().any(|s| match s {
        IrStmt::TrapIfFalse { .. } => true,
        IrStmt::SetLocal { value, .. } | IrStmt::Expr(value) => expr_may_trap_or_call(value, me),
        IrStmt::StoreI64 { ptr, value, .. }
        | IrStmt::StoreF64 { ptr, value, .. }
        | IrStmt::StoreI32 { ptr, value, .. }
        | IrStmt::StoreI16 { ptr, value, .. }
        | IrStmt::StoreF32 { ptr, value, .. }
        | IrStmt::StoreU8 { ptr, value } => {
            expr_may_trap_or_call(ptr, me) || expr_may_trap_or_call(value, me)
        }
        IrStmt::MemCopy { dst, src, len } => {
            expr_may_trap_or_call(dst, me) || expr_may_trap_or_call(src, me) || expr_may_trap_or_call(len, me)
        }
        IrStmt::If {
            cond,
            then_body,
            else_body,
        } => {
            expr_may_trap_or_call(cond, me)
                || stmts_may_trap_or_call(then_body, me)
                || stmts_may_trap_or_call(else_body, me)
        }
        IrStmt::Loop(b) => stmts_may_trap_or_call(b, me),
        IrStmt::Return(Some(e)) => expr_may_trap_or_call(e, me),
        IrStmt::Return(None) | IrStmt::Break | IrStmt::Continue => false,
    })
}

fn inject_trace_pop_before_returns(
    stmts: Vec<IrStmt>,
    ret_ty: IrType,
    locals: &mut Vec<IrLocal>,
    next_loc: &mut u32,
) -> Vec<IrStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::Return(opt) => match opt {
                None => {
                    out.push(IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::TracePop,
                        args: vec![],
                    }));
                    out.push(IrStmt::Return(None));
                }
                Some(e)
                    if matches!(
                        e,
                        IrExpr::ConstI64(_)
                            | IrExpr::ConstF64(_)
                            | IrExpr::StrConst(_)
                            | IrExpr::LocalGet(_)
                    ) =>
                {
                    out.push(IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::TracePop,
                        args: vec![],
                    }));
                    out.push(IrStmt::Return(Some(e)));
                }
                Some(e) => {
                    let lid = LocalId(*next_loc);
                    *next_loc += 1;
                    let slot = if ret_ty == IrType::Void {
                        IrType::I64
                    } else {
                        ret_ty
                    };
                    locals.push(IrLocal {
                        id: lid,
                        name: "__tr_ret".into(),
                        ty: slot,
                    });
                    out.push(IrStmt::SetLocal { local: lid, value: e });
                    out.push(IrStmt::Expr(IrExpr::Builtin {
                        op: BuiltinOp::TracePop,
                        args: vec![],
                    }));
                    out.push(IrStmt::Return(Some(IrExpr::LocalGet(lid))));
                }
            },
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                out.push(IrStmt::If {
                    cond,
                    then_body: inject_trace_pop_before_returns(then_body, ret_ty, locals, next_loc),
                    else_body: inject_trace_pop_before_returns(else_body, ret_ty, locals, next_loc),
                });
            }
            IrStmt::Loop(b) => {
                out.push(IrStmt::Loop(inject_trace_pop_before_returns(
                    b, ret_ty, locals, next_loc,
                )));
            }
            other => out.push(other),
        }
    }
    out
}

fn inject_before_continue(stmts: Vec<IrStmt>, inc: &IrStmt) -> Vec<IrStmt> {
    let mut res = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            IrStmt::Continue => {
                res.push(inc.clone());
                res.push(IrStmt::Continue);
            }
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                res.push(IrStmt::If {
                    cond,
                    then_body: inject_before_continue(then_body, inc),
                    else_body: inject_before_continue(else_body, inc),
                });
            }
            // Do not rewrite `continue` inside nested loops!
            other => res.push(other),
        }
    }
    res
}

fn is_owned_buffer_init(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Ident(n) if n == "buf_new")
    )
}

fn is_owned_arena_init(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Ident(n) if n == "arena_new")
    )
}

fn is_owned_list_init(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::ListLit(_) => true,
        ExprKind::Call { callee, .. } => matches!(
            &callee.kind,
            ExprKind::Ident(n)
                if matches!(
                    n.as_str(),
                    "list_new" | "str_split" | "list_map" | "list_filter"
                )
        ),
        _ => false,
    }
}

fn is_owned_map_init(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Ident(n) if n == "map_new")
    )
}

fn is_owned_channel_init(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Ident(n) if n == "chan_new")
    )
}

fn is_owned_task_init(expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ExprKind::Ident(n) if n == "spawn")
    )
}

/// Expression types of the function being lowered, so reads of scalar values
/// (`p.x`, `xs[i]` on `List<i64>`) are known not to leak a heap reference.
struct EscCx<'a> {
    fn_types: Option<&'a HashMap<(usize, usize), Ty>>,
    global_types: &'a HashMap<(usize, usize), Ty>,
    /// Per user fn, params proven read-only: passing a value there does not make it escape.
    borrowed: Option<&'a HashMap<String, Vec<bool>>>,
}

impl EscCx<'_> {
    fn ty(&self, e: &Expr) -> Option<&Ty> {
        let key = (e.span.start, e.span.end);
        self.fn_types.and_then(|m| m.get(&key)).or_else(|| self.global_types.get(&key))
    }

    fn is_scalar(&self, e: &Expr) -> bool {
        let key = (e.span.start, e.span.end);
        // U64 is excluded: raw pointers (`buf_ptr`) are U64.
        matches!(
            self.fn_types.and_then(|m| m.get(&key)).or_else(|| self.global_types.get(&key)),
            Some(Ty::I64 | Ty::F64 | Ty::Bool)
        )
    }
}

fn local_escapes_block(cx: &EscCx, name: &str, block: &Block) -> bool {
    block_escapes(cx, name, block)
}

fn block_escapes(cx: &EscCx, name: &str, block: &Block) -> bool {
    for stmt in &block.stmts {
        if stmt_escapes(cx, name, stmt) {
            return true;
        }
    }
    if let Some(tail) = &block.tail_expr
        && expr_escapes(cx, name, tail)
    {
        return true;
    }
    false
}

fn stmt_escapes(cx: &EscCx, name: &str, stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Let {
            name: bind_name,
            value,
            ..
        } => {
            let _ = bind_name;
            expr_escapes(cx, name, value)
        }
        StmtKind::LetTuple { value, .. } => expr_escapes(cx, name, value),
        StmtKind::Assign { target, value } => {
            if expr_escapes(cx, name, value) {
                return true;
            }
            match &target.kind {
                ExprKind::Index { target: arr, index } => {
                    !matches!(&arr.kind, ExprKind::Ident(n) if n == name) && expr_escapes(cx, name, arr)
                        || expr_escapes(cx, name, index)
                }
                _ => expr_escapes(cx, name, target),
            }
        }
        StmtKind::Expr(e) | StmtKind::Assert { cond: e, .. } => expr_escapes(cx, name, e),
        StmtKind::Return(Some(e)) => expr_escapes(cx, name, e),
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => false,
        StmtKind::While { cond, body } => expr_escapes(cx, name, cond) || block_escapes(cx, name, body),
        StmtKind::WhileLet { value, body, .. } => {
            expr_escapes(cx, name, value) || block_escapes(cx, name, body)
        }
        StmtKind::For { iter, body, .. } => {
            let iter_esc = !matches!(&iter.kind, ExprKind::Ident(n) if n == name)
                && expr_escapes(cx, name, iter);
            iter_esc || block_escapes(cx, name, body)
        }
    }
}

/// `name`, `name.f`, `name.f.g`, `name.0`: a read path starting at the binding.
fn rooted_at(name: &str, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Ident(n) => n == name,
        ExprKind::Field { target, .. } | ExprKind::TupleIndex { target, .. } => rooted_at(name, target),
        _ => false,
    }
}

/// A value nobody reads: keep it only for its side effects (calls, traps).
fn keep_effects(v: IrExpr, out: &mut Vec<IrStmt>) {
    if !matches!(v, IrExpr::ConstI64(_) | IrExpr::ConstF64(_) | IrExpr::LocalGet(_) | IrExpr::StrConst(_)) {
        out.push(IrStmt::Expr(v));
    }
}

fn emit_free(ptr: IrExpr, out: &mut Vec<IrStmt>) {
    out.push(IrStmt::Expr(IrExpr::Builtin {
        op: BuiltinOp::Free,
        args: vec![ptr],
    }));
}

/// Builtins that only read their arguments and return a scalar or a fresh value.
fn borrows_all_args(fn_name: &str) -> bool {
    matches!(
        fn_name,
        "print" | "println" | "str_len" | "str_eq" | "str_contains" | "str_starts_with"
            | "str_ends_with" | "str_index_of" | "str_concat"
    )
}

/// Receiver methods that only read the receiver and return a scalar.
fn is_scalar_read_method(method: &str) -> bool {
    matches!(
        method,
        "len" | "is_empty" | "contains" | "starts_with" | "ends_with" | "index_of" | "chars_len"
            | "graphemes_len"
    ) || is_option_consuming_method(method)
}

/// Option/Result methods that read the tag or payload and never keep the wrapper itself.
fn is_option_consuming_method(method: &str) -> bool {
    matches!(method, "is_some" | "is_none" | "is_ok" | "is_err" | "unwrap" | "unwrap_or")
}

/// Builtin methods that call their closure argument during the call and never store it.
fn closure_not_retained(kind: &str, method: &str) -> bool {
    match kind {
        "list" => matches!(method, "map" | "filter" | "fold" | "find" | "any" | "all"),
        "option" => matches!(method, "map" | "and_then"),
        "result" => method == "map",
        _ => false,
    }
}

/// List methods that read the receiver and never keep a reference to it (results are scalars,
/// fresh values or elements, not the list itself).
fn is_list_consuming_method(method: &str) -> bool {
    matches!(
        method,
        "map" | "filter" | "fold" | "find" | "any" | "all" | "len" | "is_empty" | "join" | "contains"
    )
}

/// Builtins returning a newly allocated `Option`/`Result` wrapper.
fn is_fresh_wrapper_builtin(name: &str) -> bool {
    matches!(
        name,
        "map_get" | "map_remove" | "list_get" | "list_pop" | "list_find" | "str_parse_i64"
            | "str_parse_f64" | "str_char_at" | "str_index_of" | "chan_recv" | "chan_try_recv"
    )
}

/// Receiver methods of builtin types returning a newly allocated `Option`/`Result` wrapper.
fn is_fresh_wrapper_method(method: &str) -> bool {
    matches!(
        method,
        "get" | "pop" | "find" | "remove" | "parse_i64" | "parse_f64" | "char_at" | "index_of" | "map"
    )
}

/// A pattern that binds the whole matched value (aliasing it), not just its payloads.
fn pattern_binds_whole(p: &Pattern) -> bool {
    matches!(p.kind, PatternKind::Ident(_))
}

/// `xs.push(v)` / `m.set(k, v)` borrow the receiver exactly like `list_push(xs, v)` / `map_set(m, k, v)`.
fn is_borrowing_method(method: &str) -> bool {
    ["list_", "map_", "buf_", "arena_", "chan_"]
        .iter()
        .any(|prefix| is_borrowing_first_arg(&format!("{prefix}{method}")))
}

fn is_borrowing_first_arg(fn_name: &str) -> bool {
    matches!(
        fn_name,
        "buf_len"
            | "buf_get_u8"
            | "buf_set_u8"
            | "buf_get_i64"
            | "buf_set_i64"
            | "arena_used"
            | "arena_cap"
            | "arena_reset"
            | "list_len"
            | "list_push"
            | "list_pop"
            | "list_get"
            | "list_set"
            | "list_map"
            | "list_filter"
            | "list_fold"
            | "list_find"
            | "list_any"
            | "list_all"
            | "map_len"
            | "map_set"
            | "map_get"
            | "map_has"
            | "map_remove"
            | "chan_send"
            | "chan_recv"
            | "chan_try_recv"
            | "chan_len"
            | "chan_close"
            | "chan_is_closed"
            | "join"
            | "task_is_done"
    )
}

fn expr_escapes(cx: &EscCx, name: &str, expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StrLit(_)
        | ExprKind::UnitLit
        | ExprKind::None => false,
        ExprKind::Ident(n) => n == name,
        ExprKind::FormatStr(parts) => parts.iter().any(|p| match p {
            FormatPart::Literal(_) => false,
            FormatPart::Expr(e) => expr_escapes(cx, name, e),
        }),
        // No operator overloading: binary ops copy or compare, never keep a direct operand.
        ExprKind::Binary { left, right, .. }
        | ExprKind::Range {
            start: left,
            end: right,
            ..
        } => [left, right]
            .iter()
            .any(|e| !matches!(&e.kind, ExprKind::Ident(_)) && expr_escapes(cx, name, e)),
        ExprKind::Field { .. } | ExprKind::TupleIndex { .. } | ExprKind::Index { .. }
            if cx.is_scalar(expr) =>
        {
            false
        }
        ExprKind::Unary { operand, .. }
        | ExprKind::Ok(operand)
        | ExprKind::Err(operand)
        | ExprKind::Some(operand)
        | ExprKind::Try(operand)
        | ExprKind::Await(operand)
        | ExprKind::ArrayRepeat { value: operand, .. }
        | ExprKind::Field {
            target: operand, ..
        }
        | ExprKind::TupleIndex {
            target: operand, ..
        } => expr_escapes(cx, name, operand),
        ExprKind::Index { target, index } => {
            let t_esc = !matches!(&target.kind, ExprKind::Ident(n) if n == name)
                && expr_escapes(cx, name, target);
            t_esc || expr_escapes(cx, name, index)
        }
        ExprKind::Call { callee, args, .. } => {
            let direct = |a: &Expr| rooted_at(name, a);
            if let ExprKind::Ident(fn_name) = &callee.kind
                && borrows_all_args(fn_name)
            {
                return args.iter().any(|a| !direct(a) && expr_escapes(cx, name, a));
            }
            if let ExprKind::Ident(fn_name) = &callee.kind
                && let Some(flags) = cx.borrowed.and_then(|b| b.get(fn_name))
            {
                return args.iter().enumerate().any(|(i, a)| {
                    !(direct(a) && flags.get(i) == Some(&true)) && expr_escapes(cx, name, a)
                });
            }
            if let ExprKind::Field { target, field } = &callee.kind
                && direct(target)
                && (is_scalar_read_method(field) || is_borrowing_method(field))
            {
                return args.iter().any(|a| expr_escapes(cx, name, a));
            }
            if let ExprKind::Ident(fn_name) = &callee.kind
                && is_borrowing_first_arg(fn_name)
            {
                return args.iter().enumerate().any(|(idx, arg)| {
                    if idx == 0 && matches!(&arg.kind, ExprKind::Ident(n) if n == name) {
                        false
                    } else {
                        expr_escapes(cx, name, arg)
                    }
                });
            }
            expr_escapes(cx, name, callee) || args.iter().any(|a| expr_escapes(cx, name, a))
        }
        ExprKind::Closure { body, .. } => expr_escapes(cx, name, body),
        ExprKind::StructLit { fields, .. } => fields.iter().any(|(_, e)| expr_escapes(cx, name, e)),
        ExprKind::EnumLit { args, .. } | ExprKind::ListLit(args) | ExprKind::TupleLit(args) => {
            args.iter().any(|a| expr_escapes(cx, name, a))
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expr_escapes(cx, name, cond)
                || block_escapes(cx, name, then_branch)
                || else_branch
                    .as_ref()
                    .is_some_and(|e| expr_escapes(cx, name, e))
        }
        ExprKind::IfLet {
            pattern,
            value,
            then_branch,
            else_branch,
        } => {
            let scrutinee_kept = !rooted_at(name, value) || pattern_binds_whole(pattern);
            (scrutinee_kept && expr_escapes(cx, name, value))
                || block_escapes(cx, name, then_branch)
                || else_branch
                    .as_ref()
                    .is_some_and(|e| expr_escapes(cx, name, e))
        }
        ExprKind::Match { scrutinee, arms } => {
            let scrutinee_kept = !rooted_at(name, scrutinee)
                || arms.iter().any(|arm| pattern_binds_whole(&arm.pattern));
            (scrutinee_kept && expr_escapes(cx, name, scrutinee))
                || arms.iter().any(|arm| {
                    arm.guard
                        .as_ref()
                        .is_some_and(|g| expr_escapes(cx, name, g))
                        || expr_escapes(cx, name, &arm.body)
                })
        }
        ExprKind::Block(b) => block_escapes(cx, name, b),
    }
}
