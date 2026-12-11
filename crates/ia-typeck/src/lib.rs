//! Static type checker, effect checker, exhaustiveness checker, and contract validator for IA.

use ia_ast::*;
use ia_diagnostics::{closest_matches, Diagnostic, DiagnosticCategory, Span, SuggestedPatch};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Fully resolved static type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    I64,
    U64,
    F64,
    Bool,
    Str,
    Html,
    Unit,
    Struct(String),
    Enum(String),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    List(Box<Ty>),
    Set(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Rc(Box<Ty>),
    Channel(Box<Ty>),
    Task(Box<Ty>),
    Future(Box<Ty>),
    DynTrait(String),
    Array(Box<Ty>, usize),
    Slice(Box<Ty>),
    AssocType {
        base: Box<Ty>,
        name: String,
    },
    Tuple(Vec<Ty>),
    Arena,
    Buffer,
    Range,
    TypeParam(String),
    Fn {
        params: Vec<Ty>,
        ret: Box<Ty>,
        effects: EffectSet,
    },
    Unknown,
}

impl Ty {
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::I64 | Ty::U64)
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::I64 | Ty::U64 | Ty::F64)
    }

    pub fn mangle_segment(&self) -> String {
        match self {
            Ty::I64 => "i64".into(),
            Ty::U64 => "u64".into(),
            Ty::F64 => "f64".into(),
            Ty::Bool => "bool".into(),
            Ty::Str => "str".into(),
            Ty::Html => "Html".into(),
            Ty::Unit => "unit".into(),
            Ty::Struct(n) | Ty::Enum(n) | Ty::TypeParam(n) => n.clone(),
            Ty::Option(t) => format!("Option_{}", t.mangle_segment()),
            Ty::Result(ok, err) => format!("Result_{}_{}", ok.mangle_segment(), err.mangle_segment()),
            Ty::List(t) => format!("List_{}", t.mangle_segment()),
            Ty::Set(t) => format!("Set_{}", t.mangle_segment()),
            Ty::Map(k, v) => format!("Map_{}_{}", k.mangle_segment(), v.mangle_segment()),
            Ty::Rc(t) => format!("Rc_{}", t.mangle_segment()),
            Ty::Channel(t) => format!("Channel_{}", t.mangle_segment()),
            Ty::Task(t) => format!("Task_{}", t.mangle_segment()),
            Ty::Future(t) => format!("Future_{}", t.mangle_segment()),
            Ty::DynTrait(tr) => format!("Dyn_{tr}"),
            Ty::Array(t, n) => format!("Array_{}_{n}", t.mangle_segment()),
            Ty::Slice(t) => format!("Slice_{}", t.mangle_segment()),
            Ty::AssocType { base, name } => format!("{}_{name}", base.mangle_segment()),
            Ty::Tuple(ts) => {
                let segs: Vec<String> = ts.iter().map(Ty::mangle_segment).collect();
                format!("Tuple_{}", segs.join("_"))
            }
            Ty::Arena => "Arena".into(),
            Ty::Buffer => "Buffer".into(),
            Ty::Range => "Range".into(),
            Ty::Fn { params, ret, .. } => {
                let ps: Vec<String> = params.iter().map(Ty::mangle_segment).collect();
                format!("Fn_{}_to_{}", ps.join("_"), ret.mangle_segment())
            }
            Ty::Unknown => "unknown".into(),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::I64 => write!(f, "i64"),
            Ty::U64 => write!(f, "u64"),
            Ty::F64 => write!(f, "f64"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "str"),
            Ty::Html => write!(f, "Html"),
            Ty::Unit => write!(f, "unit"),
            Ty::Struct(n) | Ty::Enum(n) | Ty::TypeParam(n) => write!(f, "{n}"),
            Ty::Option(t) => write!(f, "Option<{t}>"),
            Ty::Result(ok, err) => write!(f, "Result<{ok}, {err}>"),
            Ty::List(t) => write!(f, "List<{t}>"),
            Ty::Set(t) => write!(f, "Set<{t}>"),
            Ty::Map(k, v) => write!(f, "Map<{k}, {v}>"),
            Ty::Rc(t) => write!(f, "Rc<{t}>"),
            Ty::Channel(t) => write!(f, "Channel<{t}>"),
            Ty::Task(t) => write!(f, "Task<{t}>"),
            Ty::Future(t) => write!(f, "Future<{t}>"),
            Ty::DynTrait(tr) => write!(f, "dyn {tr}"),
            Ty::Array(t, n) => write!(f, "[{t}; {n}]"),
            Ty::Slice(t) => write!(f, "[{t}]"),
            Ty::AssocType { base, name } => write!(f, "{base}::{name}"),
            Ty::Tuple(ts) => {
                let ps: Vec<String> = ts.iter().map(ToString::to_string).collect();
                write!(f, "({})", ps.join(", "))
            }
            Ty::Arena => write!(f, "Arena"),
            Ty::Buffer => write!(f, "Buffer"),
            Ty::Range => write!(f, "Range"),
            Ty::Fn {
                params,
                ret,
                effects,
            } => {
                let ps: Vec<String> = params.iter().map(ToString::to_string).collect();
                write!(f, "fn({}) -> {ret} {effects}", ps.join(", "))
            }
            Ty::Unknown => write!(f, "<unknown>"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldLayout {
    pub name: String,
    pub offset: usize,
    pub size: usize,
    pub align: usize,
    pub signed: bool,
    pub is_float: bool,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    pub is_repr_c: bool,
    pub is_packed: bool,
    pub field_layouts: Vec<FieldLayout>,
    pub total_size: usize,
    pub align: usize,
}

impl StructDef {
    pub fn default_slot_layout(name: String, fields: Vec<(String, Ty)>) -> Self {
        let field_layouts: Vec<FieldLayout> = fields
            .iter()
            .enumerate()
            .map(|(i, (fname, fty))| FieldLayout {
                name: fname.clone(),
                offset: i * 8,
                size: 8,
                align: 8,
                signed: matches!(fty, Ty::I64),
                is_float: matches!(fty, Ty::F64),
            })
            .collect();
        let total_size = (fields.len() * 8).max(8);
        Self {
            name,
            fields,
            is_repr_c: false,
            is_packed: false,
            field_layouts,
            total_size,
            align: 8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<(String, Vec<Ty>)>,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub effects: EffectSet,
}

#[derive(Debug, Clone)]
pub struct TraitMethodDef {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub effects: EffectSet,
    pub has_default: bool,
}

#[derive(Debug, Clone)]
pub struct TraitDef {
    pub name: String,
    pub assoc_types: Vec<String>,
    pub methods: Vec<TraitMethodDef>,
}

#[derive(Debug, Clone)]
pub struct ExternFnSig {
    pub name: String,
    pub link_name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub effects: EffectSet,
}

/// Resolved call-argument source after applying named arguments and parameter defaults.
#[derive(Debug, Clone)]
pub enum ResolvedCallArg {
    CallerArg(usize),
    DefaultExpr(Box<Expr>),
}

/// Output of type + effect + contract checking.
pub type SpanKey = (usize, usize);
pub type ClosureCaptures = Vec<(String, Ty)>;
pub type FnClosureCapturesMap = HashMap<String, HashMap<SpanKey, ClosureCaptures>>;

#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub structs: HashMap<String, StructDef>,
    pub enums: HashMap<String, EnumDef>,
    pub functions: HashMap<String, FnSig>,
    pub traits: HashMap<String, TraitDef>,
    pub trait_impls: HashSet<(String, String)>,
    pub impl_assoc_types: HashMap<(String, String), Ty>,
    pub drop_types: HashSet<String>,
    pub extern_fns: HashMap<String, ExternFnSig>,
    pub monomorphized_fns: Vec<FnDecl>,
    pub hot_reload_structs: HashSet<String>,
    pub derived_show: HashSet<String>,
    pub derived_json: HashSet<String>,
    /// Concrete-to-`dyn Trait` coercions `(concrete_type_name, trait_name)` keyed by expr span.
    pub dyn_coercions: HashMap<SpanKey, (String, String)>,
    pub fn_dyn_coercions: HashMap<String, HashMap<SpanKey, (String, String)>>,
    /// Compile-time `size_of::<T>()` / `align_of::<T>()` constants keyed by call span.
    pub const_eval_i64: HashMap<SpanKey, i64>,
    pub fn_const_eval_i64: HashMap<String, HashMap<SpanKey, i64>>,
    /// Resolved expression types keyed by `(span.start, span.end)`.
    pub expr_types: HashMap<(usize, usize), Ty>,
    /// Per-function expression types (prevents span collisions across monomorphizations).
    pub fn_expr_types: HashMap<String, HashMap<(usize, usize), Ty>>,
    /// Resolved callee function names (methods, associated fns, monomorphized generics) keyed by call/expr span.
    pub call_resolutions: HashMap<(usize, usize), String>,
    pub fn_call_resolutions: HashMap<String, HashMap<(usize, usize), String>>,
    /// Resolved concrete struct/enum names for generic struct/enum literals.
    pub nominal_resolutions: HashMap<(usize, usize), String>,
    pub fn_nominal_resolutions: HashMap<String, HashMap<(usize, usize), String>>,
    /// Captured outer variables `(name, Ty)` keyed by closure `(span.start, span.end)`.
    pub closure_captures: HashMap<SpanKey, ClosureCaptures>,
    pub fn_closure_captures: FnClosureCapturesMap,
    /// Parameter default expressions per function name.
    pub fn_defaults: HashMap<String, Vec<Option<Expr>>>,
    /// Resolved call-argument ordering/defaults keyed by call span (only when named or defaulted).
    pub resolved_call_args: HashMap<SpanKey, Vec<ResolvedCallArg>>,
    pub fn_resolved_call_args: HashMap<String, HashMap<SpanKey, Vec<ResolvedCallArg>>>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check(program: &Program, source: &str, file: &str) -> CheckedProgram {
    let mut checker = Checker::new(source, file);
    checker.check_program(program);
    CheckedProgram {
        structs: checker.structs,
        enums: checker.enums,
        functions: checker.functions,
        traits: checker.traits,
        trait_impls: checker.trait_impls,
        impl_assoc_types: checker.impl_assoc_types,
        drop_types: checker.drop_types,
        extern_fns: checker.extern_fns,
        monomorphized_fns: checker.monomorphized_fns,
        hot_reload_structs: checker.hot_reload_structs,
        derived_show: checker.derived_show,
        derived_json: checker.derived_json,
        dyn_coercions: checker.dyn_coercions,
        fn_dyn_coercions: checker.fn_dyn_coercions,
        const_eval_i64: checker.const_eval_i64,
        fn_const_eval_i64: checker.fn_const_eval_i64,
        expr_types: checker.expr_types,
        fn_expr_types: checker.fn_expr_types,
        call_resolutions: checker.call_resolutions,
        fn_call_resolutions: checker.fn_call_resolutions,
        nominal_resolutions: checker.nominal_resolutions,
        fn_nominal_resolutions: checker.fn_nominal_resolutions,
        closure_captures: checker.closure_captures,
        fn_closure_captures: checker.fn_closure_captures,
        fn_defaults: checker.fn_defaults,
        resolved_call_args: checker.resolved_call_args,
        fn_resolved_call_args: checker.fn_resolved_call_args,
        diagnostics: checker.diagnostics,
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Ty,
    is_mut: bool,
    decl_line: usize,
}

struct CaptureFrame {
    scope_start: usize,
    seen: HashSet<String>,
    captures: Vec<(String, Ty)>,
}

struct Checker<'a> {
    source: &'a str,
    file: String,
    type_aliases: HashMap<String, Ty>,
    structs: HashMap<String, StructDef>,
    enums: HashMap<String, EnumDef>,
    functions: HashMap<String, FnSig>,
    traits: HashMap<String, TraitDef>,
    trait_decls: HashMap<String, TraitDecl>,
    trait_impls: HashSet<(String, String)>,
    impl_assoc_types: HashMap<(String, String), Ty>,
    current_assoc_types: HashMap<String, Ty>,
    drop_types: HashSet<String>,
    extern_fns: HashMap<String, ExternFnSig>,
    generic_structs: HashMap<String, StructDecl>,
    generic_enums: HashMap<String, EnumDecl>,
    generic_fns: HashMap<String, FnDecl>,
    generic_impls: Vec<ImplDecl>,
    instantiated_fns: HashSet<String>,
    pending_instantiations: Vec<FnDecl>,
    monomorphized_fns: Vec<FnDecl>,
    hot_reload_structs: HashSet<String>,
    derived_show: HashSet<String>,
    derived_json: HashSet<String>,
    dyn_coercions: HashMap<SpanKey, (String, String)>,
    fn_dyn_coercions: HashMap<String, HashMap<SpanKey, (String, String)>>,
    const_eval_i64: HashMap<SpanKey, i64>,
    fn_const_eval_i64: HashMap<String, HashMap<SpanKey, i64>>,
    expr_types: HashMap<(usize, usize), Ty>,
    fn_expr_types: HashMap<String, HashMap<(usize, usize), Ty>>,
    call_resolutions: HashMap<(usize, usize), String>,
    fn_call_resolutions: HashMap<String, HashMap<(usize, usize), String>>,
    nominal_resolutions: HashMap<(usize, usize), String>,
    fn_nominal_resolutions: HashMap<String, HashMap<(usize, usize), String>>,
    closure_captures: HashMap<SpanKey, ClosureCaptures>,
    fn_closure_captures: FnClosureCapturesMap,
    fn_defaults: HashMap<String, Vec<Option<Expr>>>,
    resolved_call_args: HashMap<SpanKey, Vec<ResolvedCallArg>>,
    fn_resolved_call_args: HashMap<String, HashMap<SpanKey, Vec<ResolvedCallArg>>>,
    diagnostics: Vec<Diagnostic>,
    scopes: Vec<HashMap<String, VarInfo>>,
    capture_stack: Vec<CaptureFrame>,
    closure_effect_stack: Vec<EffectSet>,
    current_type_params: HashSet<String>,
    current_type_param_bounds: HashMap<String, Vec<String>>,
    current_self_ty: Option<Ty>,
    current_ret: Ty,
    /// `return`s inside closures whose return type is inferred from the body, checked once it is known.
    closure_returns: Vec<Vec<(Ty, Span)>>,
    current_effects: EffectSet,
    current_fn_name: String,
    current_fn_sig_line: usize,
    in_contract: bool,
    in_async_fn: bool,
    loop_depth: usize,
}

fn validate_format_spec(spec: &str, ty: &Ty) -> bool {
    if spec.is_empty() {
        return false;
    }
    let chars: Vec<char> = spec.chars().collect();
    let mut i = 0;
    // Optional [fill]<align>
    if i + 1 < chars.len() && matches!(chars[i + 1], '<' | '>' | '^') {
        i += 2;
    } else if i < chars.len() && matches!(chars[i], '<' | '>' | '^') {
        i += 1;
    }
    // Optional zero-padding flag
    let mut zero_pad = false;
    if i < chars.len() && chars[i] == '0' {
        zero_pad = true;
        i += 1;
    }
    // Optional width digits
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    // Optional precision `.N`
    let mut has_prec = false;
    if i < chars.len() && chars[i] == '.' {
        i += 1;
        let start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
        has_prec = true;
    }
    // Optional type char
    let mut type_char: Option<char> = None;
    if i < chars.len() && matches!(chars[i], 'f' | 'x' | 'X' | 'b' | 'd' | 's') {
        type_char = Some(chars[i]);
        i += 1;
    }
    if i != chars.len() {
        return false;
    }
    if *ty == Ty::Unknown || matches!(ty, Ty::TypeParam(_)) {
        return true;
    }
    match type_char {
        Some('f') => matches!(ty, Ty::F64),
        Some('x' | 'X' | 'b' | 'd') => ty.is_int(),
        Some('s') => !has_prec && !zero_pad && matches!(ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str),
        None => {
            if has_prec {
                matches!(ty, Ty::F64)
            } else if zero_pad {
                ty.is_int() || matches!(ty, Ty::F64)
            } else {
                matches!(ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str)
            }
        }
        _ => false,
    }
}

impl<'a> Checker<'a> {
    fn new(source: &'a str, file: &str) -> Self {
        let mut c = Self {
            source,
            file: file.to_string(),
            type_aliases: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            functions: HashMap::new(),
            traits: HashMap::new(),
            trait_decls: HashMap::new(),
            trait_impls: HashSet::new(),
            impl_assoc_types: HashMap::new(),
            current_assoc_types: HashMap::new(),
            drop_types: HashSet::new(),
            extern_fns: HashMap::new(),
            generic_structs: HashMap::new(),
            generic_enums: HashMap::new(),
            generic_fns: HashMap::new(),
            generic_impls: Vec::new(),
            instantiated_fns: HashSet::new(),
            pending_instantiations: Vec::new(),
            monomorphized_fns: Vec::new(),
            hot_reload_structs: HashSet::new(),
            derived_show: HashSet::new(),
            derived_json: HashSet::new(),
            dyn_coercions: HashMap::new(),
            fn_dyn_coercions: HashMap::new(),
            const_eval_i64: HashMap::new(),
            fn_const_eval_i64: HashMap::new(),
            expr_types: HashMap::new(),
            fn_expr_types: HashMap::new(),
            call_resolutions: HashMap::new(),
            fn_call_resolutions: HashMap::new(),
            nominal_resolutions: HashMap::new(),
            fn_nominal_resolutions: HashMap::new(),
            closure_captures: HashMap::new(),
            fn_closure_captures: HashMap::new(),
            fn_defaults: HashMap::new(),
            resolved_call_args: HashMap::new(),
            fn_resolved_call_args: HashMap::new(),
            diagnostics: Vec::new(),
            scopes: Vec::new(),
            capture_stack: Vec::new(),
            closure_effect_stack: Vec::new(),
            current_type_params: HashSet::new(),
            current_type_param_bounds: HashMap::new(),
            current_self_ty: None,
            current_ret: Ty::Unit,
            closure_returns: Vec::new(),
            current_effects: EffectSet::pure(),
            current_fn_name: String::new(),
            current_fn_sig_line: 1,
            in_contract: false,
            in_async_fn: false,
            loop_depth: 0,
        };
        c.register_builtins();
        c
    }

    fn register_builtins(&mut self) {
        // Builtins are polymorphic on print/println, handled specially in check_call,
        // while still registered for name resolution and effect tracking.
        self.functions.insert(
            "print".into(),
            FnSig {
                name: "print".into(),
                params: vec![("value".into(), Ty::Unknown)],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Io]),
            },
        );
        self.functions.insert(
            "println".into(),
            FnSig {
                name: "println".into(),
                params: vec![("value".into(), Ty::Unknown)],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Io]),
            },
        );
        self.functions.insert(
            "abs".into(),
            FnSig {
                name: "abs".into(),
                params: vec![("x".into(), Ty::I64)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "min".into(),
            FnSig {
                name: "min".into(),
                params: vec![("a".into(), Ty::I64), ("b".into(), Ty::I64)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "max".into(),
            FnSig {
                name: "max".into(),
                params: vec![("a".into(), Ty::I64), ("b".into(), Ty::I64)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "str_len".into(),
            FnSig {
                name: "str_len".into(),
                params: vec![("s".into(), Ty::Str)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "str_concat".into(),
            FnSig {
                name: "str_concat".into(),
                params: vec![("a".into(), Ty::Str), ("b".into(), Ty::Str)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "str_eq".into(),
            FnSig {
                name: "str_eq".into(),
                params: vec![("a".into(), Ty::Str), ("b".into(), Ty::Str)],
                ret: Ty::Bool,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "i64_to_str".into(),
            FnSig {
                name: "i64_to_str".into(),
                params: vec![("n".into(), Ty::I64)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "u64_to_str".into(),
            FnSig {
                name: "u64_to_str".into(),
                params: vec![("n".into(), Ty::U64)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "bool_to_str".into(),
            FnSig {
                name: "bool_to_str".into(),
                params: vec![("b".into(), Ty::Bool)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );

        // Pure Elm/MVU HTML DSL builtins ([pure])
        self.functions.insert(
            "text".into(),
            FnSig {
                name: "text".into(),
                params: vec![("content".into(), Ty::Str)],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "el".into(),
            FnSig {
                name: "el".into(),
                params: vec![
                    ("tag".into(), Ty::Str),
                    ("attrs".into(), Ty::Str),
                    ("children".into(), Ty::List(Box::new(Ty::Html))),
                ],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "div".into(),
            FnSig {
                name: "div".into(),
                params: vec![
                    ("attrs".into(), Ty::Str),
                    ("children".into(), Ty::List(Box::new(Ty::Html))),
                ],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "span".into(),
            FnSig {
                name: "span".into(),
                params: vec![
                    ("attrs".into(), Ty::Str),
                    ("children".into(), Ty::List(Box::new(Ty::Html))),
                ],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "h1".into(),
            FnSig {
                name: "h1".into(),
                params: vec![("content".into(), Ty::Str)],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "p".into(),
            FnSig {
                name: "p".into(),
                params: vec![("content".into(), Ty::Str)],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "btn".into(),
            FnSig {
                name: "btn".into(),
                params: vec![("label".into(), Ty::Str), ("action".into(), Ty::Str)],
                ret: Ty::Html,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "on_click".into(),
            FnSig {
                name: "on_click".into(),
                params: vec![("action".into(), Ty::Str)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "attr".into(),
            FnSig {
                name: "attr".into(),
                params: vec![("name".into(), Ty::Str), ("value".into(), Ty::Str)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "html_to_str".into(),
            FnSig {
                name: "html_to_str".into(),
                params: vec![("html".into(), Ty::Html)],
                ret: Ty::Str,
                effects: EffectSet::pure(),
            },
        );
        for (name, params, ret) in [
            (
                "btn_attrs",
                vec![("attrs", Ty::Str), ("label", Ty::Str), ("action", Ty::Str)],
                Ty::Html,
            ),
            (
                "input",
                vec![("attrs", Ty::Str), ("value", Ty::Str), ("action", Ty::Str)],
                Ty::Html,
            ),
            ("on_input", vec![("action", Ty::Str)], Ty::Str),
            ("on_submit", vec![("action", Ty::Str)], Ty::Str),
            ("attrs_join", vec![("attrs", Ty::List(Box::new(Ty::Str)))], Ty::Str),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: params.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                    ret,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Polymorphic List<T> builtins (refined in check_call)
        for (name, arity) in [
            ("list_new", 0),
            ("list_push", 2),
            ("list_pop", 1),
            ("list_len", 1),
            ("list_get", 2),
            ("list_set", 3),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: (0..arity).map(|i| (format!("arg{i}"), Ty::Unknown)).collect(),
                    ret: Ty::Unknown,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Polymorphic Map<K, V> builtins (refined in check_call)
        for (name, arity) in [
            ("map_new", 0),
            ("map_set", 3),
            ("map_get", 2),
            ("map_has", 2),
            ("map_len", 1),
            ("map_remove", 2),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: (0..arity).map(|i| (format!("arg{i}"), Ty::Unknown)).collect(),
                    ret: Ty::Unknown,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Deterministic Reference Counting Rc<T> builtins (refined in check_call)
        for (name, arity) in [
            ("rc_new", 1),
            ("rc_clone", 1),
            ("rc_get", 1),
            ("rc_count", 1),
            ("rc_drop", 1),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: (0..arity).map(|i| (format!("arg{i}"), Ty::Unknown)).collect(),
                    ret: Ty::Unknown,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Zero-GC Arena allocator builtins ([pure])
        self.functions.insert(
            "arena_new".into(),
            FnSig {
                name: "arena_new".into(),
                params: vec![("cap_bytes".into(), Ty::I64)],
                ret: Ty::Arena,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "arena_alloc".into(),
            FnSig {
                name: "arena_alloc".into(),
                params: vec![("arena".into(), Ty::Arena), ("size".into(), Ty::I64)],
                ret: Ty::Buffer,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "arena_used".into(),
            FnSig {
                name: "arena_used".into(),
                params: vec![("arena".into(), Ty::Arena)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "arena_cap".into(),
            FnSig {
                name: "arena_cap".into(),
                params: vec![("arena".into(), Ty::Arena)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "arena_reset".into(),
            FnSig {
                name: "arena_reset".into(),
                params: vec![("arena".into(), Ty::Arena)],
                ret: Ty::Unit,
                effects: EffectSet::pure(),
            },
        );

        // Safe bounds-checked Buffer builtins ([pure])
        self.functions.insert(
            "buf_new".into(),
            FnSig {
                name: "buf_new".into(),
                params: vec![("len".into(), Ty::I64)],
                ret: Ty::Buffer,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "buf_len".into(),
            FnSig {
                name: "buf_len".into(),
                params: vec![("buf".into(), Ty::Buffer)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "buf_get_u8".into(),
            FnSig {
                name: "buf_get_u8".into(),
                params: vec![("buf".into(), Ty::Buffer), ("idx".into(), Ty::I64)],
                ret: Ty::U64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "buf_set_u8".into(),
            FnSig {
                name: "buf_set_u8".into(),
                params: vec![
                    ("buf".into(), Ty::Buffer),
                    ("idx".into(), Ty::I64),
                    ("val".into(), Ty::U64),
                ],
                ret: Ty::Unit,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "buf_get_i64".into(),
            FnSig {
                name: "buf_get_i64".into(),
                params: vec![("buf".into(), Ty::Buffer), ("byte_offset".into(), Ty::I64)],
                ret: Ty::I64,
                effects: EffectSet::pure(),
            },
        );
        self.functions.insert(
            "buf_set_i64".into(),
            FnSig {
                name: "buf_set_i64".into(),
                params: vec![
                    ("buf".into(), Ty::Buffer),
                    ("byte_offset".into(), Ty::I64),
                    ("val".into(), Ty::I64),
                ],
                ret: Ty::Unit,
                effects: EffectSet::pure(),
            },
        );

        // Low-level [unsafe] raw pointer & memory builtins
        self.functions.insert(
            "buf_ptr".into(),
            FnSig {
                name: "buf_ptr".into(),
                params: vec![("buf".into(), Ty::Buffer)],
                ret: Ty::U64,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "ptr_read_u8".into(),
            FnSig {
                name: "ptr_read_u8".into(),
                params: vec![("addr".into(), Ty::U64)],
                ret: Ty::U64,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "ptr_write_u8".into(),
            FnSig {
                name: "ptr_write_u8".into(),
                params: vec![("addr".into(), Ty::U64), ("val".into(), Ty::U64)],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "ptr_read_i64".into(),
            FnSig {
                name: "ptr_read_i64".into(),
                params: vec![("addr".into(), Ty::U64)],
                ret: Ty::I64,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "ptr_write_i64".into(),
            FnSig {
                name: "ptr_write_i64".into(),
                params: vec![("addr".into(), Ty::U64), ("val".into(), Ty::I64)],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "mem_copy".into(),
            FnSig {
                name: "mem_copy".into(),
                params: vec![
                    ("dst".into(), Ty::U64),
                    ("src".into(), Ty::U64),
                    ("len".into(), Ty::U64),
                ],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "ptr_offset".into(),
            FnSig {
                name: "ptr_offset".into(),
                params: vec![("addr".into(), Ty::U64), ("offset".into(), Ty::I64)],
                ret: Ty::U64,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );
        self.functions.insert(
            "mem_free".into(),
            FnSig {
                name: "mem_free".into(),
                params: vec![("addr".into(), Ty::U64)],
                ret: Ty::Unit,
                effects: EffectSet::from_effects([Effect::Unsafe]),
            },
        );

        // v0.2 Pure String & Formatting Builtins ([pure])
        for (name, params, ret) in [
            ("f64_to_str", vec![("v", Ty::F64)], Ty::Str),
            (
                "str_slice",
                vec![("s", Ty::Str), ("start", Ty::I64), ("end", Ty::I64)],
                Ty::Str,
            ),
            (
                "str_contains",
                vec![("s", Ty::Str), ("pat", Ty::Str)],
                Ty::Bool,
            ),
            (
                "str_starts_with",
                vec![("s", Ty::Str), ("prefix", Ty::Str)],
                Ty::Bool,
            ),
            (
                "str_ends_with",
                vec![("s", Ty::Str), ("suffix", Ty::Str)],
                Ty::Bool,
            ),
            ("str_trim", vec![("s", Ty::Str)], Ty::Str),
            (
                "str_split",
                vec![("s", Ty::Str), ("sep", Ty::Str)],
                Ty::List(Box::new(Ty::Str)),
            ),
            (
                "str_replace",
                vec![("s", Ty::Str), ("from", Ty::Str), ("to", Ty::Str)],
                Ty::Str,
            ),
            (
                "str_index_of",
                vec![("s", Ty::Str), ("pat", Ty::Str)],
                Ty::Option(Box::new(Ty::I64)),
            ),
            (
                "str_parse_i64",
                vec![("s", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            ("heap_live_allocs", vec![], Ty::I64),
            ("heap_live_bytes", vec![], Ty::I64),
            ("buf_free", vec![("buf", Ty::Buffer)], Ty::Unit),
            ("arena_free", vec![("arena", Ty::Arena)], Ty::Unit),
            // v0.3 Pure Numeric, String, Crypto & JSON Stdlib
            ("i64_to_f64", vec![("v", Ty::I64)], Ty::F64),
            ("f64_to_i64", vec![("v", Ty::F64)], Ty::I64),
            ("str_to_upper", vec![("s", Ty::Str)], Ty::Str),
            ("str_to_lower", vec![("s", Ty::Str)], Ty::Str),
            (
                "str_repeat",
                vec![("s", Ty::Str), ("n", Ty::I64)],
                Ty::Str,
            ),
            (
                "str_char_at",
                vec![("s", Ty::Str), ("idx", Ty::I64)],
                Ty::Option(Box::new(Ty::I64)),
            ),
            (
                "str_parse_f64",
                vec![("s", Ty::Str)],
                Ty::Result(Box::new(Ty::F64), Box::new(Ty::Str)),
            ),
            ("hash_fnv64", vec![("s", Ty::Str)], Ty::U64),
            ("hash_sha256", vec![("s", Ty::Str)], Ty::Str),
            ("rand_next", vec![("seed", Ty::U64)], Ty::U64),
            ("json_escape", vec![("s", Ty::Str)], Ty::Str),
            (
                "json_get_raw",
                vec![("json", Ty::Str), ("key", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "json_get_str",
                vec![("json", Ty::Str), ("key", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "json_get_i64",
                vec![("json", Ty::Str), ("key", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "json_get_f64",
                vec![("json", Ty::Str), ("key", Ty::Str)],
                Ty::Result(Box::new(Ty::F64), Box::new(Ty::Str)),
            ),
            (
                "json_get_bool",
                vec![("json", Ty::Str), ("key", Ty::Str)],
                Ty::Result(Box::new(Ty::Bool), Box::new(Ty::Str)),
            ),
            (
                "json_array_items",
                vec![("json", Ty::Str)],
                Ty::Result(Box::new(Ty::List(Box::new(Ty::Str))), Box::new(Ty::Str)),
            ),
            ("json_is_valid", vec![("json", Ty::Str)], Ty::Bool),
            // UTF-8 Unicode scalar & grapheme cluster stdlib ([pure])
            ("str_chars_len", vec![("s", Ty::Str)], Ty::I64),
            (
                "str_char_nth",
                vec![("s", Ty::Str), ("idx", Ty::I64)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            (
                "str_chars",
                vec![("s", Ty::Str)],
                Ty::List(Box::new(Ty::Str)),
            ),
            ("str_graphemes_len", vec![("s", Ty::Str)], Ty::I64),
            (
                "str_graphemes",
                vec![("s", Ty::Str)],
                Ty::List(Box::new(Ty::Str)),
            ),
            (
                "str_slice_chars",
                vec![("s", Ty::Str), ("start", Ty::I64), ("end", Ty::I64)],
                Ty::Str,
            ),
            // Regex stdlib ([pure])
            (
                "regex_is_match",
                vec![("pattern", Ty::Str), ("text", Ty::Str)],
                Ty::Bool,
            ),
            (
                "regex_find",
                vec![("pattern", Ty::Str), ("text", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            (
                "regex_find_all",
                vec![("pattern", Ty::Str), ("text", Ty::Str)],
                Ty::List(Box::new(Ty::Str)),
            ),
            (
                "regex_replace",
                vec![("pattern", Ty::Str), ("text", Ty::Str), ("rep", Ty::Str)],
                Ty::Str,
            ),
            // Dates & Timezones stdlib ([pure])
            (
                "date_format_iso",
                vec![("epoch_ms", Ty::I64), ("tz_offset_min", Ty::I64)],
                Ty::Str,
            ),
            (
                "date_parse_iso",
                vec![("iso", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "date_from_ymd_hms",
                vec![
                    ("year", Ty::I64),
                    ("month", Ty::I64),
                    ("day", Ty::I64),
                    ("hour", Ty::I64),
                    ("min", Ty::I64),
                    ("sec", Ty::I64),
                    ("tz_offset_min", Ty::I64),
                ],
                Ty::I64,
            ),
            (
                "date_parts",
                vec![("epoch_ms", Ty::I64), ("tz_offset_min", Ty::I64)],
                Ty::Tuple(vec![
                    Ty::I64,
                    Ty::I64,
                    Ty::I64,
                    Ty::I64,
                    Ty::I64,
                    Ty::I64,
                ]),
            ),
            (
                "date_weekday",
                vec![("epoch_ms", Ty::I64), ("tz_offset_min", Ty::I64)],
                Ty::I64,
            ),
            (
                "date_add_days",
                vec![("epoch_ms", Ty::I64), ("days", Ty::I64)],
                Ty::I64,
            ),
            // URL encoding & query param helpers ([pure])
            (
                "url_query_get",
                vec![("url", Ty::Str), ("key", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            ("url_encode", vec![("s", Ty::Str)], Ty::Str),
            ("url_decode", vec![("s", Ty::Str)], Ty::Str),
            // Pure math stdlib ([pure])
            ("math_sqrt", vec![("x", Ty::F64)], Ty::F64),
            ("math_sin", vec![("x", Ty::F64)], Ty::F64),
            ("math_cos", vec![("x", Ty::F64)], Ty::F64),
            ("math_tan", vec![("x", Ty::F64)], Ty::F64),
            ("math_abs", vec![("x", Ty::F64)], Ty::F64),
            ("math_floor", vec![("x", Ty::F64)], Ty::F64),
            ("math_ceil", vec![("x", Ty::F64)], Ty::F64),
            ("math_round", vec![("x", Ty::F64)], Ty::F64),
            ("math_pow", vec![("base", Ty::F64), ("exp", Ty::F64)], Ty::F64),
            ("math_log", vec![("x", Ty::F64)], Ty::F64),
            ("math_exp", vec![("x", Ty::F64)], Ty::F64),
            ("math_min", vec![("a", Ty::F64), ("b", Ty::F64)], Ty::F64),
            ("math_max", vec![("a", Ty::F64), ("b", Ty::F64)], Ty::F64),
            ("math_clamp", vec![("x", Ty::F64), ("lo", Ty::F64), ("hi", Ty::F64)], Ty::F64),
            ("math_pi", vec![], Ty::F64),
            ("math_e", vec![], Ty::F64),
            // Base64, Hex & Gzip stdlib ([pure])
            ("base64_encode", vec![("s", Ty::Str)], Ty::Str),
            (
                "base64_decode",
                vec![("s", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            ("hex_encode", vec![("s", Ty::Str)], Ty::Str),
            (
                "hex_decode",
                vec![("s", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "gzip_compress",
                vec![("s", Ty::Str)],
                Ty::Result(Box::new(Ty::Buffer), Box::new(Ty::Str)),
            ),
            (
                "gzip_decompress",
                vec![("b", Ty::Buffer)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            // Async helper ([pure])
            (
                "yield_now",
                vec![],
                Ty::Future(Box::new(Ty::Unit)),
            ),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: params.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                    ret,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Higher-order List<T> & Concurrency builtins (refined in check_polymorphic_builtin)
        for (name, arity) in [
            ("list_map", 2),
            ("list_filter", 2),
            ("list_fold", 3),
            ("list_find", 2),
            ("list_any", 2),
            ("list_all", 2),
            ("list_sort", 1),
            ("list_sort_by", 2),
            ("list_reverse", 1),
            ("list_dedup", 1),
            ("list_take", 2),
            ("list_skip", 2),
            ("list_zip", 2),
            ("list_enumerate", 1),
            ("list_sum", 1),
            ("list_join", 2),
            ("set_new", 0),
            ("set_insert", 2),
            ("set_remove", 2),
            ("set_contains", 2),
            ("set_len", 1),
            ("set_to_list", 1),
            ("set_union", 2),
            ("set_intersect", 2),
            ("chan_new", 0),
            ("chan_send", 2),
            ("chan_recv", 1),
            ("chan_try_recv", 1),
            ("chan_len", 1),
            ("chan_close", 1),
            ("chan_is_closed", 1),
            ("spawn", 1),
            ("join", 1),
            ("task_is_done", 1),
            ("block_on", 1),
            ("async_join", 2),
            ("size_of", 0),
            ("align_of", 0),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: (0..arity).map(|i| (format!("arg{i}"), Ty::Unknown)).collect(),
                    ret: Ty::Unknown,
                    effects: EffectSet::pure(),
                },
            );
        }

        // Filesystem stdlib ([fs])
        for (name, params, ret) in [
            (
                "fs_read",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "fs_write",
                vec![("path", Ty::Str), ("content", Ty::Str)],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            ("fs_exists", vec![("path", Ty::Str)], Ty::Bool),
            (
                "fs_remove",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            (
                "fs_list_dir",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::List(Box::new(Ty::Str))), Box::new(Ty::Str)),
            ),
            (
                "fs_mkdir",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            (
                "fs_walk_dir",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::List(Box::new(Ty::Str))), Box::new(Ty::Str)),
            ),
            ("fs_is_dir", vec![("path", Ty::Str)], Ty::Bool),
            // SQLite structured storage ([fs])
            (
                "db_open",
                vec![("path", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "db_exec",
                vec![("db", Ty::I64), ("sql", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "db_exec_params",
                vec![
                    ("db", Ty::I64),
                    ("sql", Ty::Str),
                    ("params", Ty::List(Box::new(Ty::Str))),
                ],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "db_query",
                vec![("db", Ty::I64), ("sql", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "db_query_params",
                vec![
                    ("db", Ty::I64),
                    ("sql", Ty::Str),
                    ("params", Ty::List(Box::new(Ty::Str))),
                ],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            ("db_close", vec![("db", Ty::I64)], Ty::Unit),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: params.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                    ret,
                    effects: EffectSet::from_effects([Effect::Fs]),
                },
            );
        }

        // Network stdlib ([net])
        for (name, params, ret) in [
            (
                "net_http_get",
                vec![("url", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "net_http_post",
                vec![("url", Ty::Str), ("body", Ty::Str), ("content_type", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "net_http_put",
                vec![("url", Ty::Str), ("body", Ty::Str), ("content_type", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "net_http_patch",
                vec![("url", Ty::Str), ("body", Ty::Str), ("content_type", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "net_http_delete",
                vec![("url", Ty::Str)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "net_http_request",
                vec![
                    ("method", Ty::Str),
                    ("url", Ty::Str),
                    ("headers", Ty::Str),
                    ("body", Ty::Str),
                ],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "http_listen",
                vec![("addr", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            ("http_local_port", vec![("srv", Ty::I64)], Ty::I64),
            (
                "http_accept",
                vec![("srv", Ty::I64)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "http_try_accept",
                vec![("srv", Ty::I64)],
                Ty::Option(Box::new(Ty::I64)),
            ),
            ("http_req_method", vec![("req", Ty::I64)], Ty::Str),
            ("http_req_path", vec![("req", Ty::I64)], Ty::Str),
            ("http_req_body", vec![("req", Ty::I64)], Ty::Str),
            (
                "http_req_header",
                vec![("req", Ty::I64), ("name", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            ("http_req_query", vec![("req", Ty::I64)], Ty::Str),
            (
                "http_req_query_param",
                vec![("req", Ty::I64), ("key", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            (
                "http_respond",
                vec![
                    ("req", Ty::I64),
                    ("status", Ty::I64),
                    ("content_type", Ty::Str),
                    ("body", Ty::Str),
                ],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            (
                "http_respond_headers",
                vec![
                    ("req", Ty::I64),
                    ("status", Ty::I64),
                    ("headers", Ty::Str),
                    ("body", Ty::Str),
                ],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            ("http_close", vec![("srv", Ty::I64)], Ty::Unit),
            // WebSockets ([net])
            (
                "ws_connect",
                vec![("url", Ty::Str)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
            (
                "ws_send",
                vec![("ws", Ty::I64), ("msg", Ty::Str)],
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str)),
            ),
            (
                "ws_recv",
                vec![("ws", Ty::I64)],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            ("ws_close", vec![("ws", Ty::I64)], Ty::Unit),
            (
                "http_upgrade_ws",
                vec![("req", Ty::I64)],
                Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str)),
            ),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: params.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                    ret,
                    effects: EffectSet::from_effects([Effect::Net]),
                },
            );
        }

        // Process, Clock & Storage stdlib ([io])
        for (name, params, ret) in [
            (
                "env_get",
                vec![("name", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            ("args_len", vec![], Ty::I64),
            (
                "args_get",
                vec![("idx", Ty::I64)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            ("clock_ms", vec![], Ty::I64),
            ("time_now_ms", vec![], Ty::I64),
            ("time_local_offset_min", vec![], Ty::I64),
            ("sleep_ms", vec![("ms", Ty::I64)], Ty::Unit),
            (
                "stdin_read_line",
                vec![],
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str)),
            ),
            (
                "cmd_run",
                vec![("prog", Ty::Str), ("args", Ty::List(Box::new(Ty::Str)))],
                Ty::Result(
                    Box::new(Ty::Tuple(vec![Ty::I64, Ty::Str, Ty::Str])),
                    Box::new(Ty::Str),
                ),
            ),
            (
                "storage_set",
                vec![("key", Ty::Str), ("val", Ty::Str)],
                Ty::Unit,
            ),
            (
                "storage_get",
                vec![("key", Ty::Str)],
                Ty::Option(Box::new(Ty::Str)),
            ),
            ("storage_remove", vec![("key", Ty::Str)], Ty::Unit),
        ] {
            self.functions.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    params: params.into_iter().map(|(n, t)| (n.into(), t)).collect(),
                    ret,
                    effects: EffectSet::from_effects([Effect::Io]),
                },
            );
        }

        // Builtin Drop trait for deterministic RAII
        self.traits.insert(
            "Drop".into(),
            TraitDef {
                name: "Drop".into(),
                assoc_types: Vec::new(),
                methods: vec![TraitMethodDef {
                    name: "drop".into(),
                    params: vec![("self".into(), Ty::TypeParam("Self".into()))],
                    ret: Ty::Unit,
                    effects: EffectSet::pure(),
                    has_default: false,
                }],
            },
        );
    }

    fn record_dyn_coercion(&mut self, span: Span, concrete: String, tr: String) {
        let key = (span.start, span.end);
        self.dyn_coercions.insert(key, (concrete.clone(), tr.clone()));
        if !self.current_fn_name.is_empty() {
            self.fn_dyn_coercions
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, (concrete, tr));
        }
    }

    fn record_const_eval_i64(&mut self, span: Span, val: i64) {
        let key = (span.start, span.end);
        self.const_eval_i64.insert(key, val);
        if !self.current_fn_name.is_empty() {
            self.fn_const_eval_i64
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, val);
        }
    }

    fn size_and_align_of_type_expr(&self, te: &TypeExpr) -> (usize, usize, bool, bool) {
        match &te.kind {
            TypeExprKind::Named(n) => match n.as_str() {
                "i8" => (1, 1, true, false),
                "u8" | "bool" => (1, 1, false, false),
                "i16" => (2, 2, true, false),
                "u16" => (2, 2, false, false),
                "i32" => (4, 4, true, false),
                "u32" => (4, 4, false, false),
                "f32" => (4, 4, true, true),
                "i64" | "int" => (8, 8, true, false),
                "u64" => (8, 8, false, false),
                "f64" | "float" => (8, 8, true, true),
                "unit" => (0, 1, false, false),
                other => {
                    if let Some(sd) = self.structs.get(other)
                        && (sd.is_repr_c || sd.is_packed)
                    {
                        (sd.total_size, sd.align, false, false)
                    } else {
                        (8, 8, false, false)
                    }
                }
            },
            TypeExprKind::Array { elem, len } => {
                let (es, ea, _, _) = self.size_and_align_of_type_expr(elem);
                (es.max(1) * len, ea.max(1), false, false)
            }
            TypeExprKind::Slice(_) | TypeExprKind::DynTrait(_) => (16, 8, false, false),
            TypeExprKind::Unit => (0, 1, false, false),
            _ => (8, 8, false, false),
        }
    }

    fn compute_struct_def(&mut self, s: &StructDecl, name: String, field_te_pairs: &[(String, TypeExpr)]) -> StructDef {
        let is_repr_c = s
            .attrs
            .iter()
            .any(|a| a.name == "repr" && a.args.iter().any(|x| x == "C"));
        let is_packed = s
            .attrs
            .iter()
            .any(|a| a.name == "repr" && a.args.iter().any(|x| x == "packed"));
        let fields: Vec<(String, Ty)> = field_te_pairs
            .iter()
            .map(|(fname, fte)| (fname.clone(), self.resolve_type(fte)))
            .collect();
        if !is_repr_c && !is_packed {
            return StructDef::default_slot_layout(name, fields);
        }
        let mut offset = 0usize;
        let mut max_align = 1usize;
        let mut layouts = Vec::with_capacity(fields.len());
        for ((fname, fte), (_, fty)) in field_te_pairs.iter().zip(fields.iter()) {
            let (sz, raw_align, signed, is_float) = self.size_and_align_of_type_expr(fte);
            let f_align = if is_packed { 1 } else { raw_align.max(1) };
            let f_size = if sz == 0 { 0 } else { sz };
            if f_align > 1 {
                offset = (offset + f_align - 1) & !(f_align - 1);
            }
            layouts.push(FieldLayout {
                name: fname.clone(),
                offset,
                size: f_size,
                align: f_align,
                signed: signed || matches!(fty, Ty::I64),
                is_float: is_float || matches!(fty, Ty::F64),
            });
            offset += f_size;
            if f_align > max_align {
                max_align = f_align;
            }
        }
        let total_size = if is_packed {
            offset.max(1)
        } else {
            ((offset + max_align - 1) & !(max_align - 1)).max(1)
        };
        StructDef {
            name,
            fields,
            is_repr_c,
            is_packed,
            field_layouts: layouts,
            total_size,
            align: max_align,
        }
    }

    fn line_text(&self, line: usize) -> String {
        if line >= 1 {
            self.source.lines().nth(line - 1).unwrap_or("").to_string()
        } else {
            String::new()
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_var(&mut self, name: String, info: VarInfo) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, info);
        }
    }

    fn lookup_var(&self, name: &str) -> Option<(usize, &VarInfo)> {
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            if let Some(info) = scope.get(name) {
                return Some((idx, info));
            }
        }
        None
    }

    fn record_expr_type(&mut self, span: Span, ty: &Ty) {
        let key = (span.start, span.end);
        self.expr_types.insert(key, ty.clone());
        if !self.current_fn_name.is_empty() {
            self.fn_expr_types
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, ty.clone());
        }
    }

    fn record_call_resolution(&mut self, span: Span, resolved: String) {
        let key = (span.start, span.end);
        self.call_resolutions.insert(key, resolved.clone());
        if !self.current_fn_name.is_empty() {
            self.fn_call_resolutions
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, resolved);
        }
    }

    fn record_nominal_resolution(&mut self, span: Span, resolved: String) {
        let key = (span.start, span.end);
        self.nominal_resolutions.insert(key, resolved.clone());
        if !self.current_fn_name.is_empty() {
            self.fn_nominal_resolutions
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, resolved);
        }
    }

    fn record_closure_captures(&mut self, span: Span, caps: Vec<(String, Ty)>) {
        let key = (span.start, span.end);
        self.closure_captures.insert(key, caps.clone());
        if !self.current_fn_name.is_empty() {
            self.fn_closure_captures
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, caps);
        }
    }

    fn record_resolved_call_args(&mut self, span: Span, resolved: Vec<ResolvedCallArg>) {
        let key = (span.start, span.end);
        self.resolved_call_args.insert(key, resolved.clone());
        if !self.current_fn_name.is_empty() {
            self.fn_resolved_call_args
                .entry(self.current_fn_name.clone())
                .or_default()
                .insert(key, resolved);
        }
    }

    fn register_param_defaults(&mut self, fn_name: &str, params: &[Param]) {
        let mut seen_default = false;
        let mut defaults = Vec::with_capacity(params.len());
        for p in params {
            if p.default.is_some() {
                seen_default = true;
            } else if seen_default && p.name != "self" {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0106",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        p.span,
                        format!(
                            "required parameter `{}` cannot follow a parameter with a default value in `{fn_name}`",
                            p.name
                        ),
                    )
                    .with_spec_ref("SKILL.md#functions"),
                );
            }
            defaults.push(p.default.clone());
        }
        if defaults.iter().any(Option::is_some) {
            self.fn_defaults.insert(fn_name.to_string(), defaults);
        }
    }

    fn is_send_ty(&self, ty: &Ty, visited: &mut HashSet<String>) -> bool {
        match ty {
            Ty::Rc(_) | Ty::Arena | Ty::Buffer => false,
            Ty::Struct(name) => {
                if !visited.insert(format!("S:{name}")) {
                    return true;
                }
                self.structs
                    .get(name)
                    .is_none_or(|d| d.fields.iter().all(|(_, ft)| self.is_send_ty(ft, visited)))
            }
            Ty::Enum(name) => {
                if !visited.insert(format!("E:{name}")) {
                    return true;
                }
                self.enums.get(name).is_none_or(|d| {
                    d.variants
                        .iter()
                        .all(|(_, fts)| fts.iter().all(|ft| self.is_send_ty(ft, visited)))
                })
            }
            Ty::Option(t)
            | Ty::List(t)
            | Ty::Set(t)
            | Ty::Slice(t)
            | Ty::Array(t, _)
            | Ty::Channel(t)
            | Ty::Task(t)
            | Ty::Future(t) => self.is_send_ty(t, visited),
            Ty::Map(k, v) | Ty::Result(k, v) => {
                self.is_send_ty(k, visited) && self.is_send_ty(v, visited)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_send_ty(t, visited)),
            _ => true,
        }
    }

    fn all_in_scope_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for scope in &self.scopes {
            names.extend(scope.keys().cloned());
        }
        names.extend(self.functions.keys().cloned());
        names
    }

    fn check_program(&mut self, program: &Program) {
        // Pass 1: register struct / enum / trait names and generic templates
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if s.type_params.is_empty() {
                        self.structs.insert(
                            s.name.clone(),
                            StructDef::default_slot_layout(s.name.clone(), Vec::new()),
                        );
                    } else {
                        self.generic_structs.insert(s.name.clone(), s.clone());
                    }
                }
                Item::Enum(e) => {
                    if e.type_params.is_empty() {
                        self.enums.insert(
                            e.name.clone(),
                            EnumDef {
                                name: e.name.clone(),
                                variants: Vec::new(),
                            },
                        );
                    } else {
                        self.generic_enums.insert(e.name.clone(), e.clone());
                    }
                }
                Item::Trait(tr) => {
                    self.trait_decls.insert(tr.name.clone(), tr.clone());
                    self.traits.insert(
                        tr.name.clone(),
                        TraitDef {
                            name: tr.name.clone(),
                            assoc_types: tr.assoc_types.clone(),
                            methods: Vec::new(),
                        },
                    );
                }
                _ => {}
            }
        }

        // Pass 1b: resolve type aliases
        for item in &program.items {
            if let Item::TypeAlias(ta) = item
                && ta.type_params.is_empty()
            {
                let target = self.resolve_type(&ta.target);
                self.type_aliases.insert(ta.name.clone(), target);
            }
        }

        // Pass 2: resolve concrete structs, enums, traits, extern fns, functions, and impls
        for item in &program.items {
            match item {
                Item::Struct(s) if s.type_params.is_empty() => {
                    let pairs: Vec<(String, TypeExpr)> = s
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone()))
                        .collect();
                    let sdef = self.compute_struct_def(s, s.name.clone(), &pairs);
                    self.structs.insert(s.name.clone(), sdef);
                    if s.attrs
                        .iter()
                        .any(|a| a.name == "derive" && a.args.iter().any(|x| x == "Show"))
                    {
                        self.derived_show.insert(s.name.clone());
                        self.functions.insert(
                            format!("{}__to_str", s.name),
                            FnSig {
                                name: format!("{}__to_str", s.name),
                                params: vec![("self".into(), Ty::Struct(s.name.clone()))],
                                ret: Ty::Str,
                                effects: EffectSet::pure(),
                            },
                        );
                    }
                    if s.attrs
                        .iter()
                        .any(|a| a.name == "derive" && a.args.iter().any(|x| x == "Json"))
                    {
                        self.derived_json.insert(s.name.clone());
                        self.functions.insert(
                            format!("{}__to_json", s.name),
                            FnSig {
                                name: format!("{}__to_json", s.name),
                                params: vec![("self".into(), Ty::Struct(s.name.clone()))],
                                ret: Ty::Str,
                                effects: EffectSet::pure(),
                            },
                        );
                        self.functions.insert(
                            format!("{}__from_json", s.name),
                            FnSig {
                                name: format!("{}__from_json", s.name),
                                params: vec![("raw".into(), Ty::Str)],
                                ret: Ty::Result(
                                    Box::new(Ty::Struct(s.name.clone())),
                                    Box::new(Ty::Str),
                                ),
                                effects: EffectSet::pure(),
                            },
                        );
                    }
                }
                Item::Enum(e) if e.type_params.is_empty() => {
                    let variants = e
                        .variants
                        .iter()
                        .map(|v| {
                            let tys = v.fields.iter().map(|t| self.resolve_type(t)).collect();
                            (v.name.clone(), tys)
                        })
                        .collect();
                    self.enums.insert(
                        e.name.clone(),
                        EnumDef {
                            name: e.name.clone(),
                            variants,
                        },
                    );
                }
                Item::Trait(tr) => {
                    let saved_tp = std::mem::take(&mut self.current_type_params);
                    self.current_type_params.insert("Self".into());
                    for tp in &tr.type_params {
                        self.current_type_params.insert(tp.clone());
                    }
                    let methods = tr
                        .methods
                        .iter()
                        .map(|m| {
                            let params = m
                                .params
                                .iter()
                                .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
                                .collect();
                            let ret = m
                                .return_type
                                .as_ref()
                                .map(|t| self.resolve_type(t))
                                .unwrap_or(Ty::Unit);
                            TraitMethodDef {
                                name: m.name.clone(),
                                params,
                                ret,
                                effects: m.effects.clone(),
                                has_default: m.default_body.is_some(),
                            }
                        })
                        .collect();
                    self.current_type_params = saved_tp;
                    self.traits.insert(
                        tr.name.clone(),
                        TraitDef {
                            name: tr.name.clone(),
                            assoc_types: tr.assoc_types.clone(),
                            methods,
                        },
                    );
                }
                Item::ExternFn(ef) => {
                    if !ef.effects.effects.contains(&Effect::Unsafe) {
                        let sig_line = self.line_text(ef.span.line);
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0305",
                                DiagnosticCategory::EffectViolation,
                                &self.file,
                                ef.span,
                                format!("`extern \"{}\"` function `{}` must declare `[unsafe]`", ef.abi, ef.name),
                            )
                            .with_expected_found("[unsafe]", ef.effects.to_string())
                            .with_patch(SuggestedPatch {
                                description: format!("Add `[unsafe]` to extern `{}`", ef.name),
                                line: ef.span.line,
                                replace: sig_line.clone(),
                                with: format!("{} [unsafe]", sig_line.trim_end()),
                            })
                            .with_spec_ref("SKILL.md#ffi"),
                        );
                    }
                    let params: Vec<(String, Ty)> = ef
                        .params
                        .iter()
                        .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
                        .collect();
                    let ret = ef
                        .return_type
                        .as_ref()
                        .map(|t| self.resolve_type(t))
                        .unwrap_or(Ty::Unit);
                    let sig = FnSig {
                        name: ef.name.clone(),
                        params: params.clone(),
                        ret: ret.clone(),
                        effects: ef.effects.clone(),
                    };
                    self.functions.insert(ef.name.clone(), sig);
                    self.extern_fns.insert(
                        ef.name.clone(),
                        ExternFnSig {
                            name: ef.name.clone(),
                            link_name: ef.link_name.clone(),
                            params,
                            ret,
                            effects: ef.effects.clone(),
                        },
                    );
                }
                Item::Fn(f) => {
                    if f.type_params.is_empty() {
                        let params = f
                            .params
                            .iter()
                            .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
                            .collect();
                        let inner_ret = f
                            .return_type
                            .as_ref()
                            .map(|t| self.resolve_type(t))
                            .unwrap_or(Ty::Unit);
                        let ret = if f.is_async {
                            Ty::Future(Box::new(inner_ret))
                        } else {
                            inner_ret
                        };
                        self.functions.insert(
                            f.name.clone(),
                            FnSig {
                                name: f.name.clone(),
                                params,
                                ret,
                                effects: f.effects.clone(),
                            },
                        );
                        self.register_param_defaults(&f.name, &f.params);
                    } else {
                        self.generic_fns.insert(f.name.clone(), (**f).clone());
                    }
                }
                Item::Impl(imp) => {
                    if imp.type_params.is_empty() {
                        self.register_concrete_impl(imp);
                    } else {
                        self.generic_impls.push(imp.clone());
                    }
                }
                _ => {}
            }
        }

        // Validate @derive(Json) field types
        for item in &program.items {
            if let Item::Struct(s) = item
                && s.type_params.is_empty()
                && self.derived_json.contains(&s.name)
                && let Some(def) = self.structs.get(&s.name).cloned()
            {
                for (fdecl, (fname, fty)) in s.fields.iter().zip(def.fields.iter()) {
                    if !self.is_json_derivable(fty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                fdecl.span,
                                format!(
                                    "`@derive(Json)` struct `{}` field `{fname}` has unsupported type `{fty}`",
                                    s.name
                                ),
                            )
                            .with_spec_ref("SKILL.md#json"),
                        );
                    }
                }
            }
        }

        // Pass 3: check concrete function bodies, impl methods, generic templates, and tests
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if s.attrs.iter().any(|a| a.name == "hot_reload") {
                        self.hot_reload_structs.insert(s.name.clone());
                    }
                }
                Item::Fn(f) => {
                    if f.type_params.is_empty() {
                        self.check_fn(f);
                    } else {
                        self.check_generic_fn_template(f);
                    }
                }
                Item::Impl(imp) if imp.type_params.is_empty() => {
                    self.check_concrete_impl(imp);
                }
                Item::Test(t) => self.check_test(t),
                _ => {}
            }
        }

        // Pass 3b: drain monomorphization worklist
        let mut work_steps = 0usize;
        while let Some(mono_fn) = self.pending_instantiations.pop() {
            work_steps += 1;
            if work_steps > 256 {
                self.diagnostics.push(Diagnostic::error(
                    "E0212",
                    DiagnosticCategory::TypeError,
                    &self.file,
                    mono_fn.span,
                    "monomorphization instantiation limit exceeded (possible infinite generic recursion)",
                ));
                break;
            }
            self.check_fn(&mono_fn);
            self.monomorphized_fns.push(mono_fn);
        }

        // Pass 4: validate `@hot_reload` state serializability and pure MVU invariants
        self.check_hot_reload_invariants(program);
    }

    fn is_json_derivable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str | Ty::Unknown => true,
            Ty::Option(t) | Ty::List(t) => self.is_json_derivable(t),
            Ty::Struct(sname) => self.derived_json.contains(sname),
            _ => false,
        }
    }

    fn is_hot_reload_serializable(&self, ty: &Ty, visited: &mut HashSet<String>) -> bool {
        match ty {
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str | Ty::Html | Ty::Unit => true,
            Ty::Option(t) | Ty::List(t) | Ty::Set(t) | Ty::Array(t, _) => {
                self.is_hot_reload_serializable(t, visited)
            }
            Ty::Tuple(ts) => ts.iter().all(|t| self.is_hot_reload_serializable(t, visited)),
            Ty::Result(ok, err) => {
                self.is_hot_reload_serializable(ok, visited)
                    && self.is_hot_reload_serializable(err, visited)
            }
            Ty::Struct(name) => {
                if !visited.insert(format!("S:{name}")) {
                    return true;
                }
                self.structs.get(name).is_some_and(|d| {
                    d.fields
                        .iter()
                        .all(|(_, ft)| self.is_hot_reload_serializable(ft, visited))
                })
            }
            Ty::Enum(name) => {
                if !visited.insert(format!("E:{name}")) {
                    return true;
                }
                self.enums.get(name).is_some_and(|d| {
                    d.variants.iter().all(|(_, fts)| {
                        fts.iter()
                            .all(|ft| self.is_hot_reload_serializable(ft, visited))
                    })
                })
            }
            Ty::Arena
            | Ty::Buffer
            | Ty::Rc(_)
            | Ty::Channel(_)
            | Ty::Task(_)
            | Ty::Future(_)
            | Ty::DynTrait(_)
            | Ty::Slice(_)
            | Ty::Map(_, _)
            | Ty::Range
            | Ty::Fn { .. } => false,
            Ty::TypeParam(_) | Ty::AssocType { .. } | Ty::Unknown => true,
        }
    }

    fn check_hot_reload_invariants(&mut self, program: &Program) {
        for item in &program.items {
            match item {
                Item::Struct(s) if s.attrs.iter().any(|a| a.name == "hot_reload") => {
                    if let Some(def) = self.structs.get(&s.name).cloned() {
                        for (field_decl, (fname, fty)) in s.fields.iter().zip(def.fields.iter()) {
                            let mut visited = HashSet::new();
                            if !self.is_hot_reload_serializable(fty, &mut visited) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0402",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        field_decl.span,
                                        format!(
                                            "`@hot_reload` struct `{}` field `{fname}` has non-serializable type `{fty}` (use value types, `str`, `struct`, `enum`, `Option`, `Result`, or `List`)",
                                            s.name
                                        ),
                                    )
                                    .with_spec_ref("SKILL.md#web-mvu"),
                                );
                            }
                        }
                    }
                }
                Item::Fn(f)
                    if f.attrs.iter().any(|a| a.name == "hot_reload") && !f.effects.is_pure() =>
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0304",
                            DiagnosticCategory::EffectViolation,
                            &self.file,
                            f.sig_span,
                            format!(
                                "`@hot_reload` function `{}` must be `[pure]`, found {}",
                                f.name, f.effects
                            ),
                        )
                        .with_expected_found("[pure]", f.effects.to_string())
                        .with_spec_ref("SKILL.md#web-mvu"),
                    );
                }
                _ => {}
            }
        }

        // If a `@hot_reload` struct is present and MVU entrypoints exist, enforce `[pure]`
        if !self.hot_reload_structs.is_empty() {
            for item in &program.items {
                if let Item::Fn(f) = item {
                    let already_flagged = f.attrs.iter().any(|a| a.name == "hot_reload");
                    if !already_flagged
                        && matches!(f.name.as_str(), "init" | "update" | "view")
                        && !f.effects.is_pure()
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0304",
                                DiagnosticCategory::EffectViolation,
                                &self.file,
                                f.sig_span,
                                format!(
                                    "MVU function `{}` must be `[pure]` for deterministic `@hot_reload`, found {}",
                                    f.name, f.effects
                                ),
                            )
                            .with_expected_found("[pure]", f.effects.to_string())
                            .with_spec_ref("SKILL.md#web-mvu"),
                        );
                    }
                }
            }
        }
    }

    fn resolve_type(&mut self, te: &TypeExpr) -> Ty {
        match &te.kind {
            TypeExprKind::Unit => Ty::Unit,
            TypeExprKind::Tuple(elems) => {
                Ty::Tuple(elems.iter().map(|e| self.resolve_type(e)).collect())
            }
            TypeExprKind::DynTrait(tr) => {
                if !self.traits.contains_key(tr) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            te.span,
                            format!("unknown trait `{tr}` in `dyn {tr}`"),
                        )
                        .with_spec_ref("SKILL.md#traits"),
                    );
                    Ty::Unknown
                } else {
                    Ty::DynTrait(tr.clone())
                }
            }
            TypeExprKind::AssocType { base, name } => {
                if base == "Self" {
                    if let Some(resolved) = self.current_assoc_types.get(name) {
                        resolved.clone()
                    } else if let Some(ref st) = self.current_self_ty
                        && let Some(nom) = Self::nominal_type_name(st)
                        && let Some(resolved) =
                            self.impl_assoc_types.get(&(nom, name.clone()))
                    {
                        resolved.clone()
                    } else {
                        Ty::AssocType {
                            base: Box::new(Ty::TypeParam("Self".into())),
                            name: name.clone(),
                        }
                    }
                } else if self.current_type_params.contains(base) {
                    Ty::AssocType {
                        base: Box::new(Ty::TypeParam(base.clone())),
                        name: name.clone(),
                    }
                } else if let Some(resolved) =
                    self.impl_assoc_types.get(&(base.clone(), name.clone()))
                {
                    resolved.clone()
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E0201",
                        DiagnosticCategory::NameResolution,
                        &self.file,
                        te.span,
                        format!("unknown associated type `{base}::{name}`"),
                    ));
                    Ty::Unknown
                }
            }
            TypeExprKind::Array { elem, len } => {
                Ty::Array(Box::new(self.resolve_type(elem)), *len)
            }
            TypeExprKind::Slice(elem) => Ty::Slice(Box::new(self.resolve_type(elem))),
            TypeExprKind::Fn {
                params,
                ret,
                effects,
            } => Ty::Fn {
                params: params.iter().map(|p| self.resolve_type(p)).collect(),
                ret: Box::new(self.resolve_type(ret)),
                effects: effects.clone(),
            },
            TypeExprKind::Named(name) => match name.as_str() {
                "Self" => {
                    if let Some(ref st) = self.current_self_ty {
                        st.clone()
                    } else if self.current_type_params.contains("Self") {
                        Ty::TypeParam("Self".into())
                    } else {
                        Ty::Unknown
                    }
                }
                "i8" | "i16" | "i32" | "i64" | "int" => Ty::I64,
                "u8" | "u16" | "u32" | "u64" => Ty::U64,
                "f32" | "f64" | "float" => Ty::F64,
                "bool" => Ty::Bool,
                "str" => Ty::Str,
                "Html" => Ty::Html,
                "unit" => Ty::Unit,
                "Arena" => Ty::Arena,
                "Buffer" => Ty::Buffer,
                other => {
                    if self.current_type_params.contains(other) {
                        Ty::TypeParam(other.to_string())
                    } else if let Some(aliased) = self.type_aliases.get(other) {
                        aliased.clone()
                    } else if self.structs.contains_key(other) {
                        Ty::Struct(other.to_string())
                    } else if self.enums.contains_key(other) {
                        Ty::Enum(other.to_string())
                    } else {
                        let mut candidates: Vec<String> = vec![
                            "i64".into(),
                            "u64".into(),
                            "f64".into(),
                            "bool".into(),
                            "str".into(),
                            "Html".into(),
                            "unit".into(),
                            "Arena".into(),
                            "Buffer".into(),
                            "Option".into(),
                            "Result".into(),
                            "List".into(),
                            "Set".into(),
                            "Map".into(),
                            "Rc".into(),
                            "Channel".into(),
                            "Task".into(),
                        ];
                        candidates.extend(self.structs.keys().cloned());
                        candidates.extend(self.enums.keys().cloned());
                        let alts = closest_matches(
                            other,
                            candidates.iter().map(String::as_str),
                            3,
                        );
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0201",
                                DiagnosticCategory::NameResolution,
                                &self.file,
                                te.span,
                                format!("unknown type `{other}`"),
                            )
                            .with_alternatives(alts)
                            .with_spec_ref("SKILL.md#types"),
                        );
                        Ty::Unknown
                    }
                }
            },
            TypeExprKind::Generic { name, args } => match name.as_str() {
                "Option" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Option` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Option(Box::new(Ty::Unknown))
                    } else {
                        Ty::Option(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Result" => {
                    if args.len() != 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Result` expects 2 type arguments, found {}", args.len()),
                        ));
                        Ty::Result(Box::new(Ty::Unknown), Box::new(Ty::Unknown))
                    } else {
                        Ty::Result(
                            Box::new(self.resolve_type(&args[0])),
                            Box::new(self.resolve_type(&args[1])),
                        )
                    }
                }
                "List" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`List` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::List(Box::new(Ty::Unknown))
                    } else {
                        Ty::List(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Set" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Set` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Set(Box::new(Ty::Unknown))
                    } else {
                        Ty::Set(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Map" => {
                    if args.len() != 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Map` expects 2 type arguments, found {}", args.len()),
                        ));
                        Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown))
                    } else {
                        Ty::Map(
                            Box::new(self.resolve_type(&args[0])),
                            Box::new(self.resolve_type(&args[1])),
                        )
                    }
                }
                "Rc" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Rc` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Rc(Box::new(Ty::Unknown))
                    } else {
                        Ty::Rc(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Channel" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Channel` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Channel(Box::new(Ty::Unknown))
                    } else {
                        Ty::Channel(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Task" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Task` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Task(Box::new(Ty::Unknown))
                    } else {
                        Ty::Task(Box::new(self.resolve_type(&args[0])))
                    }
                }
                "Future" => {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            te.span,
                            format!("`Future` expects 1 type argument, found {}", args.len()),
                        ));
                        Ty::Future(Box::new(Ty::Unknown))
                    } else {
                        Ty::Future(Box::new(self.resolve_type(&args[0])))
                    }
                }
                other => {
                    let resolved_args: Vec<Ty> = args.iter().map(|a| self.resolve_type(a)).collect();
                    if self.generic_structs.contains_key(other) {
                        let mangled = self.instantiate_generic_struct(other, &resolved_args, te.span);
                        Ty::Struct(mangled)
                    } else if self.generic_enums.contains_key(other) {
                        let mangled = self.instantiate_generic_enum(other, &resolved_args, te.span);
                        Ty::Enum(mangled)
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E0201",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            te.span,
                            format!("unknown generic type `{other}`"),
                        ));
                        Ty::Unknown
                    }
                }
            },
        }
    }

    fn nominal_type_name(ty: &Ty) -> Option<String> {
        match ty {
            Ty::Struct(n) | Ty::Enum(n) => Some(n.clone()),
            _ => None,
        }
    }

    fn instantiate_generic_struct(&mut self, name: &str, type_args: &[Ty], span: Span) -> String {
        let Some(decl) = self.generic_structs.get(name).cloned() else {
            return name.to_string();
        };
        if decl.type_params.len() != type_args.len() {
            self.diagnostics.push(Diagnostic::error(
                "E0203",
                DiagnosticCategory::TypeError,
                &self.file,
                span,
                format!(
                    "generic struct `{name}` expects {} type argument(s), found {}",
                    decl.type_params.len(),
                    type_args.len()
                ),
            ));
            return name.to_string();
        }
        let segs: Vec<String> = type_args.iter().map(Ty::mangle_segment).collect();
        let mangled = format!("{name}__{}", segs.join("__"));
        if self.structs.contains_key(&mangled) {
            return mangled;
        }
        let has_type_param = type_args.iter().any(|t| matches!(t, Ty::TypeParam(_)));
        let subst_map: HashMap<String, TypeExpr> = decl
            .type_params
            .iter()
            .zip(type_args.iter())
            .map(|(tp, ty)| (tp.clone(), ty_to_type_expr(ty, span)))
            .collect();
        self.structs.insert(
            mangled.clone(),
            StructDef::default_slot_layout(mangled.clone(), Vec::new()),
        );
        let pairs: Vec<(String, TypeExpr)> = decl
            .fields
            .iter()
            .map(|f| (f.name.clone(), subst_type_expr(&f.ty, &subst_map)))
            .collect();
        let sdef = self.compute_struct_def(&decl, mangled.clone(), &pairs);
        self.structs.insert(mangled.clone(), sdef);
        if !has_type_param {
            self.instantiate_generic_impls_for(name, &mangled, type_args, span);
        }
        mangled
    }

    fn instantiate_generic_enum(&mut self, name: &str, type_args: &[Ty], span: Span) -> String {
        let Some(decl) = self.generic_enums.get(name).cloned() else {
            return name.to_string();
        };
        if decl.type_params.len() != type_args.len() {
            self.diagnostics.push(Diagnostic::error(
                "E0203",
                DiagnosticCategory::TypeError,
                &self.file,
                span,
                format!(
                    "generic enum `{name}` expects {} type argument(s), found {}",
                    decl.type_params.len(),
                    type_args.len()
                ),
            ));
            return name.to_string();
        }
        let segs: Vec<String> = type_args.iter().map(Ty::mangle_segment).collect();
        let mangled = format!("{name}__{}", segs.join("__"));
        if self.enums.contains_key(&mangled) {
            return mangled;
        }
        let has_type_param = type_args.iter().any(|t| matches!(t, Ty::TypeParam(_)));
        let subst_map: HashMap<String, TypeExpr> = decl
            .type_params
            .iter()
            .zip(type_args.iter())
            .map(|(tp, ty)| (tp.clone(), ty_to_type_expr(ty, span)))
            .collect();
        self.enums.insert(
            mangled.clone(),
            EnumDef {
                name: mangled.clone(),
                variants: Vec::new(),
            },
        );
        let variants = decl
            .variants
            .iter()
            .map(|v| {
                let tys = v
                    .fields
                    .iter()
                    .map(|ft| {
                        let sub = subst_type_expr(ft, &subst_map);
                        self.resolve_type(&sub)
                    })
                    .collect();
                (v.name.clone(), tys)
            })
            .collect();
        self.enums.insert(
            mangled.clone(),
            EnumDef {
                name: mangled.clone(),
                variants,
            },
        );
        if !has_type_param {
            self.instantiate_generic_impls_for(name, &mangled, type_args, span);
        }
        mangled
    }

    fn instantiate_generic_impls_for(
        &mut self,
        base_name: &str,
        mangled_target: &str,
        type_args: &[Ty],
        span: Span,
    ) {
        let impls = self.generic_impls.clone();
        for imp in impls {
            let imp_base = match &imp.target_type.kind {
                TypeExprKind::Generic { name, .. } | TypeExprKind::Named(name) => name.as_str(),
                _ => continue,
            };
            if imp_base != base_name || imp.type_params.len() != type_args.len() {
                continue;
            }
            for (tp, bounds) in &imp.type_param_bounds {
                if let Some(pos) = imp.type_params.iter().position(|p| p == tp) {
                    let arg_ty = &type_args[pos];
                    if let Some(arg_nom) = Self::nominal_type_name(arg_ty) {
                        for b in bounds {
                            if !self.trait_impls.contains(&(b.clone(), arg_nom.clone())) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0210",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    span,
                                    format!("type `{arg_ty}` does not implement trait `{b}`"),
                                ));
                            }
                        }
                    }
                }
            }
            let mut subst_map: HashMap<String, TypeExpr> = imp
                .type_params
                .iter()
                .zip(type_args.iter())
                .map(|(tp, ty)| (tp.clone(), ty_to_type_expr(ty, span)))
                .collect();
            let concrete_target_te = TypeExpr {
                kind: TypeExprKind::Named(mangled_target.to_string()),
                span,
            };
            subst_map.insert("Self".to_string(), concrete_target_te.clone());
            let mut concrete_imp = ImplDecl {
                type_params: Vec::new(),
                type_param_bounds: Vec::new(),
                trait_name: imp.trait_name.clone(),
                target_type: concrete_target_te,
                assoc_types: imp
                    .assoc_types
                    .iter()
                    .map(|(n, t)| (n.clone(), subst_type_expr(t, &subst_map)))
                    .collect(),
                methods: imp
                    .methods
                    .iter()
                    .map(|m| subst_fn_decl(m, &m.name, &subst_map))
                    .collect(),
                span: imp.span,
            };
            self.register_concrete_impl(&concrete_imp);
            for m in &mut concrete_imp.methods {
                let full_name = format!("{mangled_target}__{}", m.name);
                m.name = full_name.clone();
                if self.instantiated_fns.insert(full_name) {
                    self.pending_instantiations.push(m.clone());
                }
            }
        }
    }

    fn register_concrete_impl(&mut self, imp: &ImplDecl) {
        let target_ty = self.resolve_type(&imp.target_type);
        let Some(target_name) = Self::nominal_type_name(&target_ty) else {
            return;
        };
        let saved_self = self.current_self_ty.replace(target_ty.clone());
        let saved_assoc = std::mem::take(&mut self.current_assoc_types);
        for (aname, ate) in &imp.assoc_types {
            let resolved = self.resolve_type(ate);
            self.current_assoc_types.insert(aname.clone(), resolved.clone());
            self.impl_assoc_types
                .insert((target_name.clone(), aname.clone()), resolved);
        }
        let mut implemented_methods = HashSet::new();
        for m in &imp.methods {
            let full_name = format!("{target_name}__{}", m.name);
            implemented_methods.insert(m.name.clone());
            let params = m
                .params
                .iter()
                .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
                .collect();
            let inner_ret = m
                .return_type
                .as_ref()
                .map(|t| self.resolve_type(t))
                .unwrap_or(Ty::Unit);
            let ret = if m.is_async {
                Ty::Future(Box::new(inner_ret))
            } else {
                inner_ret
            };
            self.functions.insert(
                full_name.clone(),
                FnSig {
                    name: full_name.clone(),
                    params,
                    ret,
                    effects: m.effects.clone(),
                },
            );
            self.register_param_defaults(&full_name, &m.params);
        }

        if let Some(tr_name) = &imp.trait_name {
            if let Some(tr_def) = self.traits.get(tr_name).cloned() {
                for req in &tr_def.methods {
                    if !implemented_methods.contains(&req.name) {
                        if req.has_default {
                            if let Some(tr_decl) = self.trait_decls.get(tr_name).cloned()
                                && let Some(tm) = tr_decl.methods.iter().find(|x| x.name == req.name)
                                && let Some(ref body) = tm.default_body
                            {
                                let full_name = format!("{target_name}__{}", req.name);
                                let mut subst_map = HashMap::new();
                                subst_map.insert(
                                    "Self".to_string(),
                                    ty_to_type_expr(&target_ty, imp.span),
                                );
                                let default_fn = FnDecl {
                                    attrs: Vec::new(),
                                    is_pub: true,
                                    is_async: tm.is_async,
                                    name: full_name.clone(),
                                    type_params: Vec::new(),
                                    type_param_bounds: Vec::new(),
                                    params: tm
                                        .params
                                        .iter()
                                        .map(|p| Param {
                                            name: p.name.clone(),
                                            ty: subst_type_expr(&p.ty, &subst_map),
                                            default: p.default.as_ref().map(|d| subst_expr(d, &subst_map)),
                                            span: p.span,
                                        })
                                        .collect(),
                                    return_type: tm
                                        .return_type
                                        .as_ref()
                                        .map(|t| subst_type_expr(t, &subst_map)),
                                    effects: tm.effects.clone(),
                                    effects_explicit: tm.effects_explicit,
                                    contracts: tm.contracts.clone(),
                                    body: body.clone(),
                                    span: tm.span,
                                    sig_span: tm.span,
                                };
                                let params = default_fn
                                    .params
                                    .iter()
                                    .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
                                    .collect();
                                let ret = default_fn
                                    .return_type
                                    .as_ref()
                                    .map(|t| self.resolve_type(t))
                                    .unwrap_or(Ty::Unit);
                                self.functions.insert(
                                    full_name.clone(),
                                    FnSig {
                                        name: full_name.clone(),
                                        params,
                                        ret,
                                        effects: default_fn.effects.clone(),
                                    },
                                );
                                if self.instantiated_fns.insert(full_name) {
                                    self.pending_instantiations.push(default_fn);
                                }
                            }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0211",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    imp.span,
                                    format!(
                                        "missing method `{}` in `impl {tr_name} for {target_name}`",
                                        req.name
                                    ),
                                )
                                .with_spec_ref("SKILL.md#traits"),
                            );
                        }
                    } else if let Some(impl_sig) =
                        self.functions.get(&format!("{target_name}__{}", req.name)).cloned()
                    {
                        // Drop impls may carry [io]/[unsafe] for logging/cleanup in tests while checked at drop sites
                        if tr_name != "Drop" && !impl_sig.effects.is_subset_of(&req.effects) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0302",
                                    DiagnosticCategory::EffectViolation,
                                    &self.file,
                                    imp.span,
                                    format!(
                                        "impl method `{target_name}::{}` has effects {} which exceed trait `{tr_name}` requirement {}",
                                        req.name, impl_sig.effects, req.effects
                                    ),
                                )
                                .with_expected_found(req.effects.to_string(), impl_sig.effects.to_string()),
                            );
                        }
                    }
                }
                for req_assoc in &tr_def.assoc_types {
                    if !self.current_assoc_types.contains_key(req_assoc) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                imp.span,
                                format!(
                                    "missing associated type `{req_assoc}` in `impl {tr_name} for {target_name}`"
                                ),
                            )
                            .with_spec_ref("SKILL.md#traits"),
                        );
                    }
                }
                self.trait_impls.insert((tr_name.clone(), target_name.clone()));
                if tr_name == "Drop" {
                    self.drop_types.insert(target_name);
                }
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "E0201",
                    DiagnosticCategory::NameResolution,
                    &self.file,
                    imp.span,
                    format!("unknown trait `{tr_name}`"),
                ));
            }
        }
        self.current_assoc_types = saved_assoc;
        self.current_self_ty = saved_self;
    }

    fn check_concrete_impl(&mut self, imp: &ImplDecl) {
        let target_ty = self.resolve_type(&imp.target_type);
        let Some(target_name) = Self::nominal_type_name(&target_ty) else {
            return;
        };
        let saved_self = self.current_self_ty.replace(target_ty);
        let saved_assoc = std::mem::take(&mut self.current_assoc_types);
        for (aname, ate) in &imp.assoc_types {
            let resolved = self.resolve_type(ate);
            self.current_assoc_types.insert(aname.clone(), resolved);
        }
        for m in &imp.methods {
            let mut renamed = m.clone();
            renamed.name = format!("{target_name}__{}", m.name);
            self.check_fn(&renamed);
        }
        self.current_assoc_types = saved_assoc;
        self.current_self_ty = saved_self;
    }

    fn check_generic_fn_template(&mut self, f: &FnDecl) {
        let saved_tp = std::mem::take(&mut self.current_type_params);
        let saved_bounds = std::mem::take(&mut self.current_type_param_bounds);
        for tp in &f.type_params {
            self.current_type_params.insert(tp.clone());
        }
        for (tp, bs) in &f.type_param_bounds {
            self.current_type_param_bounds.insert(tp.clone(), bs.clone());
        }
        let params: Vec<(String, Ty)> = f
            .params
            .iter()
            .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
            .collect();
        let ret = f
            .return_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(Ty::Unit);
        self.functions.insert(
            f.name.clone(),
            FnSig {
                name: f.name.clone(),
                params,
                ret,
                effects: f.effects.clone(),
            },
        );
        self.register_param_defaults(&f.name, &f.params);
        self.check_fn(f);
        self.current_type_params = saved_tp;
        self.current_type_param_bounds = saved_bounds;
    }

    fn instantiate_generic_fn(&mut self, fn_name: &str, type_args: &[Ty], span: Span) -> Option<FnSig> {
        let decl = self.generic_fns.get(fn_name)?.clone();
        if decl.type_params.len() != type_args.len() {
            self.diagnostics.push(Diagnostic::error(
                "E0203",
                DiagnosticCategory::TypeError,
                &self.file,
                span,
                format!(
                    "generic function `{fn_name}` expects {} type argument(s), found {}",
                    decl.type_params.len(),
                    type_args.len()
                ),
            ));
            return None;
        }
        for (tp, bounds) in &decl.type_param_bounds {
            if let Some(pos) = decl.type_params.iter().position(|p| p == tp) {
                let arg_ty = &type_args[pos];
                if let Some(arg_nom) = Self::nominal_type_name(arg_ty) {
                    for b in bounds {
                        if !self.trait_impls.contains(&(b.clone(), arg_nom.clone())) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0210",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    span,
                                    format!("type `{arg_ty}` does not implement trait `{b}`"),
                                )
                                .with_spec_ref("SKILL.md#traits"),
                            );
                        }
                    }
                } else if *arg_ty != Ty::Unknown && !matches!(arg_ty, Ty::TypeParam(_)) {
                    for b in bounds {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0210",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                span,
                                format!("type `{arg_ty}` does not implement trait `{b}`"),
                            )
                            .with_spec_ref("SKILL.md#traits"),
                        );
                    }
                }
            }
        }
        let segs: Vec<String> = type_args.iter().map(Ty::mangle_segment).collect();
        let mangled = format!("{fn_name}__{}", segs.join("__"));
        if let Some(existing) = self.functions.get(&mangled) {
            return Some(existing.clone());
        }
        let subst_map: HashMap<String, TypeExpr> = decl
            .type_params
            .iter()
            .zip(type_args.iter())
            .map(|(tp, ty)| (tp.clone(), ty_to_type_expr(ty, span)))
            .collect();
        let concrete = subst_fn_decl(&decl, &mangled, &subst_map);
        let params: Vec<(String, Ty)> = concrete
            .params
            .iter()
            .map(|p| (p.name.clone(), self.resolve_type(&p.ty)))
            .collect();
        let inner_ret = concrete
            .return_type
            .as_ref()
            .map(|t| self.resolve_type(t))
            .unwrap_or(Ty::Unit);
        let ret = if concrete.is_async {
            Ty::Future(Box::new(inner_ret))
        } else {
            inner_ret
        };
        let sig = FnSig {
            name: mangled.clone(),
            params,
            ret,
            effects: concrete.effects.clone(),
        };
        self.functions.insert(mangled.clone(), sig.clone());
        self.register_param_defaults(&mangled, &concrete.params);
        if self.instantiated_fns.insert(mangled) {
            self.pending_instantiations.push(concrete);
        }
        Some(sig)
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let sig = self.functions.get(&f.name).cloned().unwrap();
        let body_expected_ret = if f.is_async {
            match &sig.ret {
                Ty::Future(inner) => inner.as_ref().clone(),
                other => other.clone(),
            }
        } else {
            sig.ret.clone()
        };
        let saved_async = self.in_async_fn;
        self.in_async_fn = f.is_async;
        self.current_ret = body_expected_ret.clone();
        self.current_effects = sig.effects.clone();
        self.current_fn_name = f.name.clone();
        self.current_fn_sig_line = f.sig_span.line;

        self.push_scope();
        for (p, (_, pty)) in f.params.iter().zip(sig.params.iter()) {
            if let Some(ref def_expr) = p.default {
                let saved_eff = std::mem::replace(&mut self.current_effects, EffectSet::pure());
                let saved_fn = std::mem::take(&mut self.current_fn_name);
                let def_ty = self.check_expr(def_expr, Some(pty));
                self.expect_type(
                    pty,
                    &def_ty,
                    def_expr.span,
                    &format!("default value for parameter `{}` type mismatch", p.name),
                );
                self.current_fn_name = saved_fn;
                self.current_effects = saved_eff;
            }
        }
        for (p, (_, pty)) in f.params.iter().zip(sig.params.iter()) {
            self.define_var(
                p.name.clone(),
                VarInfo {
                    ty: pty.clone(),
                    is_mut: false,
                    decl_line: p.span.line,
                },
            );
        }

        // Check contracts under strict [pure] context
        let saved_effects = self.current_effects.clone();
        self.current_effects = EffectSet::pure();
        self.in_contract = true;
        for contract in &f.contracts {
            match contract {
                Contract::Requires { expr, span } => {
                    let ty = self.check_expr(expr, Some(&Ty::Bool));
                    self.expect_type(&Ty::Bool, &ty, *span, "contract `requires` must be `bool`");
                }
                Contract::Ensures {
                    binding,
                    expr,
                    span,
                } => {
                    self.push_scope();
                    if let Some(b) = binding {
                        self.define_var(
                            b.clone(),
                            VarInfo {
                                ty: body_expected_ret.clone(),
                                is_mut: false,
                                decl_line: span.line,
                            },
                        );
                    }
                    let ty = self.check_expr(expr, Some(&Ty::Bool));
                    self.expect_type(&Ty::Bool, &ty, *span, "contract `ensures` must be `bool`");
                    self.pop_scope();
                }
            }
        }
        self.in_contract = false;
        self.current_effects = saved_effects;

        let body_ty = self.check_block(&f.body, Some(&body_expected_ret));
        if body_expected_ret != Ty::Unit && !Self::block_always_returns(&f.body) {
            let tail_span = f
                .body
                .tail_expr
                .as_ref()
                .map(|e| e.span)
                .unwrap_or(f.body.span);
            self.expect_type(
                &body_expected_ret,
                &body_ty,
                tail_span,
                &format!("return type mismatch in function `{}`", f.name),
            );
        }
        self.pop_scope();
        self.in_async_fn = saved_async;
    }

    fn check_test(&mut self, t: &TestDecl) {
        self.current_ret = Ty::Unit;
        // Tests are allowed to invoke functions with any effect for verification
        self.current_effects =
            EffectSet::from_effects([Effect::Io, Effect::Fs, Effect::Net, Effect::Unsafe]);
        self.current_fn_name = format!("test \"{}\"", t.name);
        self.current_fn_sig_line = t.span.line;

        self.push_scope();
        self.check_block(&t.body, Some(&Ty::Unit));
        self.pop_scope();
    }

    fn block_always_returns(block: &Block) -> bool {
        block
            .stmts
            .iter()
            .any(|s| matches!(s.kind, StmtKind::Return(_)))
    }

    fn check_block(&mut self, block: &Block, expected: Option<&Ty>) -> Ty {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        let ty = if let Some(tail) = &block.tail_expr {
            self.check_expr(tail, expected)
        } else {
            Ty::Unit
        };
        self.pop_scope();
        ty
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                is_mut,
                name,
                ty,
                value,
            } => {
                let annotated = ty.as_ref().map(|t| self.resolve_type(t));
                let val_ty = self.check_expr(value, annotated.as_ref());
                let final_ty = if let Some(ann) = annotated {
                    self.expect_type(&ann, &val_ty, value.span, "variable initializer type mismatch");
                    ann
                } else {
                    val_ty
                };
                self.define_var(
                    name.clone(),
                    VarInfo {
                        ty: final_ty,
                        is_mut: *is_mut,
                        decl_line: stmt.span.line,
                    },
                );
            }
            StmtKind::LetTuple {
                bindings,
                ty,
                value,
            } => {
                let annotated = ty.as_ref().map(|t| self.resolve_type(t));
                let val_ty = self.check_expr(value, annotated.as_ref());
                let final_ty = if let Some(ann) = annotated {
                    self.expect_type(&ann, &val_ty, value.span, "tuple initializer type mismatch");
                    ann
                } else {
                    val_ty
                };
                let elem_tys = match &final_ty {
                    Ty::Tuple(ts) => {
                        if ts.len() != bindings.len() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                stmt.span,
                                format!(
                                    "tuple pattern has {} binding(s), but value has {} element(s)",
                                    bindings.len(),
                                    ts.len()
                                ),
                            ));
                        }
                        ts.clone()
                    }
                    Ty::Unknown => vec![Ty::Unknown; bindings.len()],
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            stmt.span,
                            format!("cannot destructure non-tuple type `{other}`"),
                        ));
                        vec![Ty::Unknown; bindings.len()]
                    }
                };
                for (i, (is_mut, bname)) in bindings.iter().enumerate() {
                    if bname != "_" {
                        let bty = elem_tys.get(i).cloned().unwrap_or(Ty::Unknown);
                        self.define_var(
                            bname.clone(),
                            VarInfo {
                                ty: bty,
                                is_mut: *is_mut,
                                decl_line: stmt.span.line,
                            },
                        );
                    }
                }
            }
            StmtKind::Assign { target, value } => {
                if let ExprKind::Ident(var_name) = &target.kind {
                    if let Some((scope_idx, info_ref)) = self.lookup_var(var_name) {
                        let info = info_ref.clone();
                        if let Some(cap) = self.capture_stack.last()
                            && scope_idx < cap.scope_start
                        {
                            self.diagnostics.push(Diagnostic::error(
                                "E0205",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                target.span,
                                format!("cannot assign to captured outer variable `{var_name}` inside closure"),
                            ));
                        }
                        if !info.is_mut {
                            let decl_line = self.line_text(info.decl_line);
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0205",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    target.span,
                                    format!("cannot assign to immutable variable `{var_name}`"),
                                )
                                .with_patch(SuggestedPatch {
                                    description: format!("Mark `{var_name}` as mutable"),
                                    line: info.decl_line,
                                    replace: decl_line.clone(),
                                    with: decl_line.replacen(
                                        &format!("let {var_name}"),
                                        &format!("let mut {var_name}"),
                                        1,
                                    ),
                                })
                                .with_spec_ref("SKILL.md#variables"),
                            );
                        }
                        let val_ty = self.check_expr(value, Some(&info.ty));
                        self.expect_type(&info.ty, &val_ty, value.span, "assignment type mismatch");
                    } else {
                        self.report_unknown_ident(var_name, target.span);
                        self.check_expr(value, None);
                    }
                } else {
                    let target_ty = self.check_expr(target, None);
                    let val_ty = self.check_expr(value, Some(&target_ty));
                    self.expect_type(&target_ty, &val_ty, value.span, "assignment type mismatch");
                }
            }
            StmtKind::Return(opt_expr) => {
                let expected = self.current_ret.clone();
                let (found, err_span) = if let Some(e) = opt_expr {
                    (self.check_expr(e, Some(&expected)), e.span)
                } else {
                    (Ty::Unit, stmt.span)
                };
                if expected == Ty::Unknown
                    && let Some(rets) = self.closure_returns.last_mut()
                {
                    rets.push((found.clone(), err_span));
                }
                self.expect_type(&expected, &found, err_span, "return value type mismatch");
            }
            StmtKind::For { var, iter, body } => {
                let iter_ty = self.check_expr(iter, None);
                let elem_ty = match iter_ty {
                    Ty::Range => Ty::I64,
                    Ty::List(elem) | Ty::Array(elem, _) | Ty::Slice(elem) => *elem,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                iter.span,
                                format!(
                                    "`for` loop expects a range (`a..b`), `List<T>`, `[T; N]`, or `[T]`, found `{other}`"
                                ),
                            )
                            .with_expected_found("Range | List<T> | [T; N] | [T]", other.to_string()),
                        );
                        Ty::Unknown
                    }
                };
                self.push_scope();
                if var != "_" {
                    self.define_var(
                        var.clone(),
                        VarInfo {
                            ty: elem_ty,
                            is_mut: false,
                            decl_line: stmt.span.line,
                        },
                    );
                }
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                self.pop_scope();
            }
            StmtKind::While { cond, body } => {
                let cond_ty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cond_ty, cond.span, "`while` condition must be `bool`");
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
            }
            StmtKind::WhileLet {
                pattern,
                value,
                body,
            } => {
                let val_ty = self.check_expr(value, None);
                self.push_scope();
                self.bind_pattern(pattern, &val_ty);
                self.loop_depth += 1;
                self.check_block(body, None);
                self.loop_depth -= 1;
                self.pop_scope();
            }
            StmtKind::Break | StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        "E0207",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        stmt.span,
                        "`break`/`continue` used outside of a loop",
                    ));
                }
            }
            StmtKind::Assert { cond, .. } => {
                let cond_ty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cond_ty, cond.span, "`assert` condition must be `bool`");
            }
            StmtKind::Expr(e) => {
                self.check_expr(e, None);
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let ty = match &expr.kind {
            ExprKind::IntLit(_) => match expected {
                Some(Ty::U64) => Ty::U64,
                _ => Ty::I64,
            },
            ExprKind::FloatLit(_) => Ty::F64,
            ExprKind::BoolLit(_) => Ty::Bool,
            ExprKind::StrLit(_) => Ty::Str,
            ExprKind::FormatStr(parts) => {
                for p in parts {
                    match p {
                        FormatPart::Literal(_) => {}
                        FormatPart::Expr(e) => {
                            let pt = self.check_expr(e, None);
                            if !matches!(
                                pt,
                                Ty::I64
                                    | Ty::U64
                                    | Ty::F64
                                    | Ty::Bool
                                    | Ty::Str
                                    | Ty::Html
                                    | Ty::TypeParam(_)
                                    | Ty::Unknown
                            ) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0204",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        e.span,
                                        format!(
                                            "cannot interpolate value of type `{pt}` in `f\"...\"`"
                                        ),
                                    )
                                    .with_spec_ref("SKILL.md#syntax"),
                                );
                            }
                        }
                        FormatPart::FormattedExpr(e, spec) => {
                            let pt = self.check_expr(e, None);
                            if !matches!(
                                pt,
                                Ty::I64
                                    | Ty::U64
                                    | Ty::F64
                                    | Ty::Bool
                                    | Ty::Str
                                    | Ty::Html
                                    | Ty::TypeParam(_)
                                    | Ty::Unknown
                            ) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0204",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        e.span,
                                        format!(
                                            "cannot interpolate value of type `{pt}` in `f\"...\"`"
                                        ),
                                    )
                                    .with_spec_ref("SKILL.md#syntax"),
                                );
                            } else if !validate_format_spec(spec, &pt) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0204",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        e.span,
                                        format!(
                                            "invalid format specifier `:{spec}` for type `{pt}` (supported: `:.Nf`, `:x`, `:X`, `:0N`, `:<N`, `:>N`, `:^N`)"
                                        ),
                                    )
                                    .with_spec_ref("SKILL.md#syntax"),
                                );
                            }
                        }
                    }
                }
                Ty::Str
            }
            ExprKind::Closure { params, ret, body } => {
                let (exp_params, exp_ret) = match expected {
                    Some(Ty::Fn { params: ep, ret: er, .. }) => {
                        (Some(ep.clone()), Some(er.as_ref().clone()))
                    }
                    _ => (None, None),
                };
                let resolved_params: Vec<(String, Ty)> = params
                    .iter()
                    .enumerate()
                    .map(|(i, (pname, pte))| {
                        let pty = if let Some(te) = pte {
                            self.resolve_type(te)
                        } else if let Some(ref ep) = exp_params
                            && let Some(t) = ep.get(i)
                        {
                            t.clone()
                        } else {
                            Ty::Unknown
                        };
                        (pname.clone(), pty)
                    })
                    .collect();
                let ann_ret = ret.as_ref().map(|t| self.resolve_type(t)).or(exp_ret);

                let scope_start = self.scopes.len();
                self.push_scope();
                for (pname, pty) in &resolved_params {
                    self.define_var(
                        pname.clone(),
                        VarInfo {
                            ty: pty.clone(),
                            is_mut: false,
                            decl_line: expr.span.line,
                        },
                    );
                }
                self.capture_stack.push(CaptureFrame {
                    scope_start,
                    seen: HashSet::new(),
                    captures: Vec::new(),
                });
                let saved_effects = std::mem::replace(
                    &mut self.current_effects,
                    EffectSet::from_effects([
                        Effect::Io,
                        Effect::Fs,
                        Effect::Net,
                        Effect::Unsafe,
                    ]),
                );
                let saved_ret = std::mem::replace(
                    &mut self.current_ret,
                    ann_ret.clone().unwrap_or(Ty::Unknown),
                );
                let mut body_effects = EffectSet::pure();
                self.closure_returns.push(Vec::new());
                let body_ty = self.check_expr_tracking_effects(body, ann_ret.as_ref(), &mut body_effects);
                let early_returns = self.closure_returns.pop().unwrap_or_default();

                self.current_ret = saved_ret;
                self.current_effects = saved_effects;
                let frame = self.capture_stack.pop().unwrap();
                self.pop_scope();

                self.record_closure_captures(expr.span, frame.captures);

                let final_ret = if let Some(er) = ann_ret {
                    if er != Ty::Unknown {
                        self.expect_type(&er, &body_ty, body.span, "closure return type mismatch");
                        er
                    } else {
                        body_ty
                    }
                } else {
                    body_ty
                };
                for (found, span) in early_returns {
                    self.expect_type(&final_ret, &found, span, "return value type mismatch");
                }

                Ty::Fn {
                    params: resolved_params.into_iter().map(|(_, t)| t).collect(),
                    ret: Box::new(final_ret),
                    effects: body_effects,
                }
            }
            ExprKind::UnitLit => Ty::Unit,
            ExprKind::Ident(name) => {
                if let Some((scope_idx, info)) = self.lookup_var(name) {
                    let ty = info.ty.clone();
                    for cap in &mut self.capture_stack {
                        if scope_idx < cap.scope_start && !cap.seen.contains(name) {
                            cap.seen.insert(name.clone());
                            cap.captures.push((name.clone(), ty.clone()));
                        }
                    }
                    ty
                } else if let Some(sig) = self.functions.get(name) {
                    Ty::Fn {
                        params: sig.params.iter().map(|(_, t)| t.clone()).collect(),
                        ret: Box::new(sig.ret.clone()),
                        effects: sig.effects.clone(),
                    }
                } else {
                    self.report_unknown_ident(name, expr.span);
                    Ty::Unknown
                }
            }
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Neg => {
                    let t = self.check_expr(operand, expected);
                    if !t.is_numeric() && t != Ty::Unknown {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            expr.span,
                            format!("cannot negate value of type `{t}`"),
                        ));
                    }
                    t
                }
                UnaryOp::Not => {
                    let t = self.check_expr(operand, Some(&Ty::Bool));
                    self.expect_type(&Ty::Bool, &t, operand.span, "operand of `!` must be `bool`");
                    Ty::Bool
                }
            },
            ExprKind::Binary { op, left, right } => {
                let lt = self.check_expr(left, None);
                let rt = self.check_expr(right, if lt != Ty::Unknown { Some(&lt) } else { None });
                match op {
                    BinOp::Add if lt == Ty::Str => {
                        self.expect_type(&Ty::Str, &rt, right.span, "string concatenation `+` requires `str` operands");
                        Ty::Str
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if lt != Ty::Unknown && !lt.is_numeric() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                left.span,
                                format!("operator `{op}` requires numeric operands, found `{lt}`"),
                            ));
                        }
                        self.expect_type(&lt, &rt, right.span, &format!("mismatched operand types for `{op}`"));
                        lt
                    }
                    BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                        if lt != Ty::Unknown && !lt.is_int() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                left.span,
                                format!("bitwise operator `{op}` requires integer operands, found `{lt}`"),
                            ));
                        }
                        self.expect_type(&lt, &rt, right.span, &format!("mismatched operand types for `{op}`"));
                        lt
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if lt != Ty::Unknown && !lt.is_numeric() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                left.span,
                                format!("comparison `{op}` requires numeric operands, found `{lt}`"),
                            ));
                        }
                        self.expect_type(&lt, &rt, right.span, &format!("mismatched operand types for `{op}`"));
                        Ty::Bool
                    }
                    BinOp::Eq | BinOp::Ne => {
                        self.expect_type(&lt, &rt, right.span, &format!("mismatched operand types for `{op}`"));
                        Ty::Bool
                    }
                    BinOp::And | BinOp::Or => {
                        self.expect_type(&Ty::Bool, &lt, left.span, &format!("left operand of `{op}` must be `bool`"));
                        self.expect_type(&Ty::Bool, &rt, right.span, &format!("right operand of `{op}` must be `bool`"));
                        Ty::Bool
                    }
                }
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
                arg_names,
            } => self.check_call(callee, type_args, args, arg_names, expected, expr.span),
            ExprKind::Field { target, field } => {
                let target_ty = self.check_expr(target, None);
                match target_ty {
                    Ty::Struct(ref sname) => {
                        if let Some(def) = self.structs.get(sname).cloned() {
                            if let Some((_, fty)) = def.fields.iter().find(|(n, _)| n == field) {
                                fty.clone()
                            } else {
                                let alts = closest_matches(
                                    field,
                                    def.fields.iter().map(|(n, _)| n.as_str()),
                                    3,
                                );
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0202",
                                        DiagnosticCategory::NameResolution,
                                        &self.file,
                                        expr.span,
                                        format!("struct `{sname}` has no field `{field}`"),
                                    )
                                    .with_alternatives(alts),
                                );
                                Ty::Unknown
                            }
                        } else {
                            Ty::Unknown
                        }
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            expr.span,
                            format!("cannot access field `{field}` on non-struct type `{other}`"),
                        ));
                        Ty::Unknown
                    }
                }
            }
            ExprKind::TupleLit(items) => {
                let exp_elems = match expected {
                    Some(Ty::Tuple(ts)) => Some(ts.clone()),
                    _ => None,
                };
                let mut elem_tys = Vec::with_capacity(items.len());
                for (i, it) in items.iter().enumerate() {
                    let exp = exp_elems.as_ref().and_then(|ts| ts.get(i));
                    elem_tys.push(self.check_expr(it, exp));
                }
                Ty::Tuple(elem_tys)
            }
            ExprKind::TupleIndex { target, index } => {
                let target_ty = self.check_expr(target, None);
                match target_ty {
                    Ty::Tuple(ts) => {
                        if let Some(ft) = ts.get(*index) {
                            ft.clone()
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E0202",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                expr.span,
                                format!("tuple index `{index}` out of range for `{}`-element tuple", ts.len()),
                            ));
                            Ty::Unknown
                        }
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            expr.span,
                            format!("cannot access tuple index `.{index}` on non-tuple type `{other}`"),
                        ));
                        Ty::Unknown
                    }
                }
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => {
                let effective_name = if let Some(decl) = self.generic_structs.get(name).cloned() {
                    let resolved_targs: Vec<Ty> = if !type_args.is_empty() {
                        type_args.iter().map(|t| self.resolve_type(t)).collect()
                    } else if let Some(Ty::Struct(exp_name)) = expected
                        && let Some(rest) = exp_name.strip_prefix(&format!("{name}__"))
                    {
                        self.infer_type_args_from_mangled(&decl.type_params, rest)
                            .unwrap_or_else(|| self.infer_struct_type_args(&decl, fields))
                    } else {
                        self.infer_struct_type_args(&decl, fields)
                    };
                    let mangled = self.instantiate_generic_struct(name, &resolved_targs, expr.span);
                    self.record_nominal_resolution(expr.span, mangled.clone());
                    mangled
                } else {
                    name.clone()
                };

                if let Some(def) = self.structs.get(&effective_name).cloned() {
                    let mut provided = HashSet::new();
                    for (fname, fexpr) in fields {
                        provided.insert(fname.as_str());
                        if let Some((_, expected_fty)) = def.fields.iter().find(|(n, _)| n == fname) {
                            let actual = self.check_expr(fexpr, Some(expected_fty));
                            self.expect_type(
                                expected_fty,
                                &actual,
                                fexpr.span,
                                &format!("field `{fname}` of struct `{effective_name}` type mismatch"),
                            );
                        } else {
                            let alts = closest_matches(
                                fname,
                                def.fields.iter().map(|(n, _)| n.as_str()),
                                3,
                            );
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0202",
                                    DiagnosticCategory::NameResolution,
                                    &self.file,
                                    fexpr.span,
                                    format!("unknown field `{fname}` in struct `{effective_name}`"),
                                )
                                .with_alternatives(alts),
                            );
                            self.check_expr(fexpr, None);
                        }
                    }
                    for (req_name, _) in &def.fields {
                        if !provided.contains(req_name.as_str()) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0208",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                expr.span,
                                format!(
                                    "missing field `{req_name}` in struct literal `{effective_name}`"
                                ),
                            ));
                        }
                    }
                    Ty::Struct(effective_name)
                } else {
                    let alts = closest_matches(
                        name,
                        self.structs.keys().map(String::as_str),
                        3,
                    );
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            expr.span,
                            format!("unknown struct `{name}`"),
                        )
                        .with_alternatives(alts),
                    );
                    Ty::Unknown
                }
            }
            ExprKind::EnumLit {
                enum_name,
                type_args,
                variant,
                args,
            } => {
                // Check associated function call (e.g. `Point::new(1, 2)` or `Pair<i64, str>::new(1, "a")`)
                if !self.enums.contains_key(enum_name) && !self.generic_enums.contains_key(enum_name) {
                    let target_name = if !type_args.is_empty()
                        && self.generic_structs.contains_key(enum_name)
                    {
                        let targs: Vec<Ty> = type_args.iter().map(|t| self.resolve_type(t)).collect();
                        self.instantiate_generic_struct(enum_name, &targs, expr.span)
                    } else {
                        enum_name.clone()
                    };
                    let assoc_name = format!("{target_name}__{variant}");
                    if let Some(sig) = self.functions.get(&assoc_name).cloned() {
                        self.record_call_resolution(expr.span, assoc_name.clone());
                        return self.check_sig_call(&assoc_name, &sig, args, &[], expr.span);
                    }
                }

                let effective_enum = if let Some(decl) = self.generic_enums.get(enum_name).cloned() {
                    let resolved_targs: Vec<Ty> = if !type_args.is_empty() {
                        type_args.iter().map(|t| self.resolve_type(t)).collect()
                    } else if let Some(Ty::Enum(exp_name)) = expected
                        && let Some(rest) = exp_name.strip_prefix(&format!("{enum_name}__"))
                    {
                        self.infer_type_args_from_mangled(&decl.type_params, rest)
                            .unwrap_or_else(|| self.infer_enum_type_args(&decl, variant, args))
                    } else {
                        self.infer_enum_type_args(&decl, variant, args)
                    };
                    let mangled = self.instantiate_generic_enum(enum_name, &resolved_targs, expr.span);
                    self.record_nominal_resolution(expr.span, mangled.clone());
                    mangled
                } else {
                    enum_name.clone()
                };

                if let Some(def) = self.enums.get(&effective_enum).cloned() {
                    if let Some((_, field_tys)) = def.variants.iter().find(|(v, _)| v == variant) {
                        if args.len() != field_tys.len() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                expr.span,
                                format!(
                                    "variant `{effective_enum}::{variant}` expects {} argument(s), found {}",
                                    field_tys.len(),
                                    args.len()
                                ),
                            ));
                        }
                        for (arg, exp_ty) in args.iter().zip(field_tys.iter()) {
                            let actual = self.check_expr(arg, Some(exp_ty));
                            self.expect_type(
                                exp_ty,
                                &actual,
                                arg.span,
                                &format!("argument type mismatch in `{effective_enum}::{variant}`"),
                            );
                        }
                    } else {
                        let alts = closest_matches(
                            variant,
                            def.variants.iter().map(|(v, _)| v.as_str()),
                            3,
                        );
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0202",
                                DiagnosticCategory::NameResolution,
                                &self.file,
                                expr.span,
                                format!("enum `{effective_enum}` has no variant `{variant}`"),
                            )
                            .with_alternatives(alts),
                        );
                    }
                    Ty::Enum(effective_enum)
                } else {
                    let alts = closest_matches(
                        enum_name,
                        self.enums.keys().map(String::as_str),
                        3,
                    );
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            expr.span,
                            format!("unknown enum `{enum_name}`"),
                        )
                        .with_alternatives(alts),
                    );
                    Ty::Unknown
                }
            }
            ExprKind::Ok(inner) => {
                let (exp_ok, exp_err) = match expected {
                    Some(Ty::Result(ok, err)) => (Some(ok.as_ref()), err.as_ref().clone()),
                    _ => (None, Ty::Unknown),
                };
                let ok_ty = self.check_expr(inner, exp_ok);
                Ty::Result(Box::new(ok_ty), Box::new(exp_err))
            }
            ExprKind::Err(inner) => {
                let (exp_ok, exp_err) = match expected {
                    Some(Ty::Result(ok, err)) => (ok.as_ref().clone(), Some(err.as_ref())),
                    _ => (Ty::Unknown, None),
                };
                let err_ty = self.check_expr(inner, exp_err);
                Ty::Result(Box::new(exp_ok), Box::new(err_ty))
            }
            ExprKind::Some(inner) => {
                let exp_inner = match expected {
                    Some(Ty::Option(t)) => Some(t.as_ref()),
                    _ => None,
                };
                let t = self.check_expr(inner, exp_inner);
                Ty::Option(Box::new(t))
            }
            ExprKind::None => match expected {
                Some(Ty::Option(t)) => Ty::Option(t.clone()),
                _ => Ty::Option(Box::new(Ty::Unknown)),
            },
            ExprKind::Try(inner) => {
                let inner_ty = self.check_expr(inner, None);
                match inner_ty {
                    Ty::Result(ok_t, err_t) => {
                        match &self.current_ret {
                            Ty::Result(_, fn_err_t) => {
                                let fn_err_t = fn_err_t.clone();
                                self.expect_type(
                                    &fn_err_t,
                                    &err_t,
                                    expr.span,
                                    "`?` error type does not match enclosing function `Result` error type",
                                );
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0206",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        expr.span,
                                        format!(
                                            "`?` on `Result` requires enclosing function to return `Result<_, {err_t}>`, found `{other}`"
                                        ),
                                    )
                                    .with_spec_ref("SKILL.md#option-result"),
                                );
                            }
                        }
                        *ok_t
                    }
                    Ty::Option(some_t) => {
                        if !matches!(self.current_ret, Ty::Option(_)) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0206",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    expr.span,
                                    format!(
                                        "`?` on `Option` requires enclosing function to return `Option<_>`, found `{}`",
                                        self.current_ret
                                    ),
                                )
                                .with_spec_ref("SKILL.md#option-result"),
                            );
                        }
                        *some_t
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0206",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                expr.span,
                                format!("`?` can only be applied to `Result` or `Option`, found `{other}`"),
                            )
                            .with_spec_ref("SKILL.md#option-result"),
                        );
                        Ty::Unknown
                    }
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let cond_ty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cond_ty, cond.span, "`if` condition must be `bool`");
                let then_ty = self.check_block(then_branch, expected);
                if let Some(el) = else_branch {
                    let else_ty = self.check_expr(el, expected.or(Some(&then_ty)));
                    self.expect_type(&then_ty, &else_ty, el.span, "`if` and `else` branches have incompatible types");
                    if then_ty != Ty::Unknown { then_ty } else { else_ty }
                } else {
                    Ty::Unit
                }
            }
            ExprKind::IfLet {
                pattern,
                value,
                then_branch,
                else_branch,
            } => {
                let val_ty = self.check_expr(value, None);
                self.push_scope();
                self.bind_pattern(pattern, &val_ty);
                let then_ty = self.check_block(then_branch, expected);
                self.pop_scope();
                if let Some(el) = else_branch {
                    let else_ty = self.check_expr(el, expected.or(Some(&then_ty)));
                    self.expect_type(&then_ty, &else_ty, el.span, "`if let` and `else` branches have incompatible types");
                    if then_ty != Ty::Unknown { then_ty } else { else_ty }
                } else {
                    Ty::Unit
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr_ty = self.check_expr(scrutinee, None);
                let mut result_ty: Option<Ty> = expected.cloned();
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern, &scr_ty);
                    if let Some(ref g) = arm.guard {
                        let gt = self.check_expr(g, Some(&Ty::Bool));
                        self.expect_type(&Ty::Bool, &gt, g.span, "match guard must be `bool`");
                    }
                    let arm_ty = self.check_expr(&arm.body, result_ty.as_ref());
                    self.pop_scope();
                    if let Some(ref exp) = result_ty {
                        self.expect_type(exp, &arm_ty, arm.body.span, "match arm type mismatch");
                    } else if arm_ty != Ty::Unknown {
                        result_ty = Some(arm_ty);
                    }
                }
                self.check_match_exhaustiveness(&scr_ty, arms, expr.span, result_ty.as_ref());
                result_ty.unwrap_or(Ty::Unit)
            }
            ExprKind::Block(b) => self.check_block(b, expected),
            ExprKind::Range { start, end, .. } => {
                let st = self.check_expr(start, Some(&Ty::I64));
                let en = self.check_expr(end, Some(&Ty::I64));
                if !st.is_int() && st != Ty::Unknown {
                    self.expect_type(&Ty::I64, &st, start.span, "range start must be an integer");
                }
                if !en.is_int() && en != Ty::Unknown {
                    self.expect_type(&Ty::I64, &en, end.span, "range end must be an integer");
                }
                Ty::Range
            }
            ExprKind::Index { target, index } => {
                let target_ty = self.check_expr(target, None);
                let idx_ty = self.check_expr(index, None);
                if idx_ty == Ty::Range {
                    match target_ty {
                        Ty::List(elem) | Ty::Array(elem, _) | Ty::Slice(elem) => Ty::Slice(elem),
                        Ty::Str => Ty::Str,
                        Ty::Unknown => Ty::Unknown,
                        other => {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                target.span,
                                format!("cannot slice value of type `{other}`"),
                            ));
                            Ty::Unknown
                        }
                    }
                } else {
                    if !idx_ty.is_int() && idx_ty != Ty::Unknown {
                        self.expect_type(&Ty::I64, &idx_ty, index.span, "index must be an integer");
                    }
                    match target_ty {
                        Ty::List(elem) | Ty::Array(elem, _) | Ty::Slice(elem) => *elem,
                        Ty::Unknown => Ty::Unknown,
                        other => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0204",
                                    DiagnosticCategory::TypeError,
                                    &self.file,
                                    target.span,
                                    format!("cannot index into type `{other}` (expected `List<T>`, `[T; N]`, or `[T]`)"),
                                )
                                .with_expected_found("List<T> | [T; N] | [T]", other.to_string()),
                            );
                            Ty::Unknown
                        }
                    }
                }
            }
            ExprKind::ListLit(items) => {
                if let Some(Ty::Array(exp_elem, exp_len)) = expected {
                    if items.len() != *exp_len {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            expr.span,
                            format!(
                                "fixed array literal has {} element(s), expected [{exp_elem}; {exp_len}]",
                                items.len()
                            ),
                        ));
                    }
                    for it in items {
                        let it_ty = self.check_expr(it, Some(exp_elem));
                        self.expect_type(exp_elem, &it_ty, it.span, "array element type mismatch");
                    }
                    Ty::Array(exp_elem.clone(), *exp_len)
                } else {
                    let mut elem_ty: Option<Ty> = match expected {
                        Some(Ty::List(t)) => Some(t.as_ref().clone()),
                        _ => None,
                    };
                    for it in items {
                        let it_ty = self.check_expr(it, elem_ty.as_ref());
                        if let Some(ref exp) = elem_ty {
                            self.expect_type(exp, &it_ty, it.span, "list element type mismatch");
                        } else if it_ty != Ty::Unknown {
                            elem_ty = Some(it_ty);
                        }
                    }
                    Ty::List(Box::new(elem_ty.unwrap_or(Ty::Unknown)))
                }
            }
            ExprKind::ArrayRepeat { value, len } => {
                let exp_elem = match expected {
                    Some(Ty::Array(t, _)) => Some(t.as_ref()),
                    _ => None,
                };
                let vty = self.check_expr(value, exp_elem);
                let elem = if let Some(e) = exp_elem {
                    self.expect_type(e, &vty, value.span, "array repeat element type mismatch");
                    e.clone()
                } else {
                    vty
                };
                Ty::Array(Box::new(elem), *len)
            }
            ExprKind::Await(inner) => {
                if !self.in_async_fn {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0206",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            expr.span,
                            "`await` can only be used inside an `async fn` (use `block_on(...)` in synchronous functions)",
                        )
                        .with_spec_ref("SKILL.md#async"),
                    );
                }
                let exp_fut = expected.map(|e| Ty::Future(Box::new(e.clone())));
                let inner_ty = self.check_expr(inner, exp_fut.as_ref());
                match inner_ty {
                    Ty::Future(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            inner.span,
                            format!("`await` expects `Future<T>`, found `{other}`"),
                        ));
                        Ty::Unknown
                    }
                }
            }
        };

        self.record_expr_type(expr.span, &ty);
        ty
    }

    fn check_expr_tracking_effects(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
        effects_out: &mut EffectSet,
    ) -> Ty {
        self.closure_effect_stack.push(EffectSet::pure());
        let ty = self.check_expr(expr, expected);
        *effects_out = self.closure_effect_stack.pop().unwrap_or_else(EffectSet::pure);
        ty
    }

    fn infer_type_args_from_mangled(&self, type_params: &[String], rest: &str) -> Option<Vec<Ty>> {
        let parts: Vec<&str> = rest.split("__").collect();
        if parts.len() != type_params.len() {
            return None;
        }
        let mut out = Vec::with_capacity(parts.len());
        for p in parts {
            let ty = match p {
                "i64" => Ty::I64,
                "u64" => Ty::U64,
                "f64" => Ty::F64,
                "bool" => Ty::Bool,
                "str" => Ty::Str,
                "Html" => Ty::Html,
                "unit" => Ty::Unit,
                "Arena" => Ty::Arena,
                "Buffer" => Ty::Buffer,
                other => {
                    if self.structs.contains_key(other) {
                        Ty::Struct(other.to_string())
                    } else if self.enums.contains_key(other) {
                        Ty::Enum(other.to_string())
                    } else {
                        return None;
                    }
                }
            };
            out.push(ty);
        }
        Some(out)
    }

    fn infer_struct_type_args(&mut self, decl: &StructDecl, fields: &[(String, Expr)]) -> Vec<Ty> {
        let mut inferred: HashMap<String, Ty> = HashMap::new();
        for (fname, fexpr) in fields {
            let fty = self.check_expr(fexpr, None);
            if let Some(fdecl) = decl.fields.iter().find(|f| &f.name == fname) {
                unify_type_expr(&fdecl.ty, &fty, &mut inferred);
            }
        }
        decl.type_params
            .iter()
            .map(|tp| inferred.get(tp).cloned().unwrap_or(Ty::Unknown))
            .collect()
    }

    fn infer_enum_type_args(&mut self, decl: &EnumDecl, variant: &str, args: &[Expr]) -> Vec<Ty> {
        let mut inferred: HashMap<String, Ty> = HashMap::new();
        if let Some(vdecl) = decl.variants.iter().find(|v| v.name == variant) {
            for (ft, arg) in vdecl.fields.iter().zip(args.iter()) {
                let aty = self.check_expr(arg, None);
                unify_type_expr(ft, &aty, &mut inferred);
            }
        }
        decl.type_params
            .iter()
            .map(|tp| inferred.get(tp).cloned().unwrap_or(Ty::Unknown))
            .collect()
    }

    fn check_effect_subset(&mut self, callee_effects: &EffectSet, span: Span, callee_label: &str) {
        if let Some(top) = self.closure_effect_stack.last_mut() {
            *top = top.union(callee_effects);
            return;
        }
        if !callee_effects.is_subset_of(&self.current_effects) {
            let missing = callee_effects.missing_from(&self.current_effects);
            let missing_str: Vec<String> = missing.iter().map(ToString::to_string).collect();
            if self.in_contract {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0303",
                        DiagnosticCategory::EffectViolation,
                        &self.file,
                        span,
                        format!(
                            "contract expression must be [pure], cannot call `{callee_label}` which requires {callee_effects}"
                        ),
                    )
                    .with_expected_found("[pure]", callee_effects.to_string())
                    .with_spec_ref("SKILL.md#contracts"),
                );
            } else {
                let sig_line = self.line_text(self.current_fn_sig_line);
                let new_effects = self.current_effects.union(callee_effects);
                let patched_line = if sig_line.contains('[') {
                    if let (Some(l), Some(r)) = (sig_line.find('['), sig_line.find(']')) {
                        format!("{}{}{}", &sig_line[..l], new_effects, &sig_line[r + 1..])
                    } else {
                        sig_line.clone()
                    }
                } else if let Some(brace) = sig_line.rfind('{') {
                    format!(
                        "{} {} {}",
                        sig_line[..brace].trim_end(),
                        new_effects,
                        &sig_line[brace..]
                    )
                } else {
                    format!("{} {}", sig_line.trim_end(), new_effects)
                };

                self.diagnostics.push(
                    Diagnostic::error(
                        "E0302",
                        DiagnosticCategory::EffectViolation,
                        &self.file,
                        span,
                        format!(
                            "function `{}` with effects {} cannot call `{callee_label}` which requires {} (missing: {})",
                            self.current_fn_name,
                            self.current_effects,
                            callee_effects,
                            missing_str.join(", ")
                        ),
                    )
                    .with_expected_found(self.current_effects.to_string(), callee_effects.to_string())
                    .with_patch(SuggestedPatch {
                        description: format!(
                            "Add effect(s) [{}] to `{}`",
                            missing_str.join(", "),
                            self.current_fn_name
                        ),
                        line: self.current_fn_sig_line,
                        replace: sig_line,
                        with: patched_line,
                    })
                    .with_spec_ref("SKILL.md#effects"),
                );
            }
        }
    }

    fn check_params_with_defaults(
        &mut self,
        label: &str,
        sig_params: &[(String, Ty)],
        defaults: &[Option<Expr>],
        args: &[Expr],
        arg_names: &[Option<String>],
        span: Span,
    ) {
        let has_named = arg_names.iter().any(Option::is_some);
        if !has_named && args.len() == sig_params.len() {
            for (arg, (pname, pty)) in args.iter().zip(sig_params.iter()) {
                let actual = self.check_expr(arg, Some(pty));
                self.expect_type(
                    pty,
                    &actual,
                    arg.span,
                    &format!("argument `{pname}` of `{label}` type mismatch"),
                );
            }
            return;
        }

        let mut assigned: Vec<Option<usize>> = vec![None; sig_params.len()];
        let mut seen_named = false;
        let mut next_pos = 0usize;
        let mut error_reported = false;

        for (i, arg) in args.iter().enumerate() {
            if let Some(Some(aname)) = arg_names.get(i) {
                seen_named = true;
                if let Some(pos) = sig_params.iter().position(|(pn, _)| pn == aname) {
                    if assigned[pos].is_some() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            arg.span,
                            format!("duplicate argument `{aname}` in call to `{label}`"),
                        ));
                        error_reported = true;
                    } else {
                        assigned[pos] = Some(i);
                    }
                } else {
                    let alts = closest_matches(
                        aname,
                        sig_params.iter().map(|(n, _)| n.as_str()),
                        3,
                    );
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0201",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            arg.span,
                            format!("`{label}` has no parameter named `{aname}`"),
                        )
                        .with_alternatives(alts),
                    );
                    self.check_expr(arg, None);
                    error_reported = true;
                }
            } else {
                if seen_named {
                    self.diagnostics.push(Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        arg.span,
                        format!("positional argument cannot follow named argument in `{label}`"),
                    ));
                    error_reported = true;
                }
                while next_pos < sig_params.len() && assigned[next_pos].is_some() {
                    next_pos += 1;
                }
                if next_pos < sig_params.len() {
                    assigned[next_pos] = Some(i);
                    next_pos += 1;
                } else {
                    self.check_expr(arg, None);
                    error_reported = true;
                }
            }
        }

        let mut resolved = Vec::with_capacity(sig_params.len());
        let mut missing_count = 0usize;
        for (pidx, (pname, pty)) in sig_params.iter().enumerate() {
            if let Some(cidx) = assigned[pidx] {
                let arg = &args[cidx];
                let actual = self.check_expr(arg, Some(pty));
                self.expect_type(
                    pty,
                    &actual,
                    arg.span,
                    &format!("argument `{pname}` of `{label}` type mismatch"),
                );
                resolved.push(ResolvedCallArg::CallerArg(cidx));
            } else if let Some(Some(def_expr)) = defaults.get(pidx) {
                resolved.push(ResolvedCallArg::DefaultExpr(Box::new(def_expr.clone())));
            } else {
                missing_count += 1;
            }
        }

        if args.len() > sig_params.len() || (missing_count > 0 && !error_reported) {
            let min_required = sig_params
                .iter()
                .enumerate()
                .filter(|(i, _)| !defaults.get(*i).is_some_and(Option::is_some))
                .count();
            let expected_msg = if min_required == sig_params.len() {
                format!("{}", sig_params.len())
            } else {
                format!("{min_required}..={}", sig_params.len())
            };
            self.diagnostics.push(Diagnostic::error(
                "E0203",
                DiagnosticCategory::TypeError,
                &self.file,
                span,
                format!(
                    "function `{label}` expects {expected_msg} argument(s), found {}",
                    args.len()
                ),
            ));
        }

        if resolved.len() == sig_params.len() {
            self.record_resolved_call_args(span, resolved);
        }
    }

    fn check_sig_call(
        &mut self,
        fn_name: &str,
        sig: &FnSig,
        args: &[Expr],
        arg_names: &[Option<String>],
        span: Span,
    ) -> Ty {
        self.check_effect_subset(&sig.effects, span, fn_name);
        let defaults = self.fn_defaults.get(fn_name).cloned().unwrap_or_default();
        self.check_params_with_defaults(
            fn_name,
            &sig.params,
            &defaults,
            args,
            arg_names,
            span,
        );
        sig.ret.clone()
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[Expr],
        arg_names: &[Option<String>],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        // Method call: `target.method(args...)`
        if let ExprKind::Field { target, field } = &callee.kind {
            let target_ty = self.check_expr(target, None);
            if let Ty::TypeParam(ref tp) = target_ty {
                let bounds = self
                    .current_type_param_bounds
                    .get(tp)
                    .cloned()
                    .unwrap_or_default();
                for b in &bounds {
                    if let Some(tr) = self.traits.get(b).cloned()
                        && let Some(tm) = tr.methods.iter().find(|m| &m.name == field)
                    {
                        self.check_effect_subset(&tm.effects, span, &format!("{tp}.{field}"));
                        let expected_arg_count = tm.params.len().saturating_sub(1);
                        if args.len() != expected_arg_count {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                span,
                                format!(
                                    "method `{field}` expects {expected_arg_count} argument(s), found {}",
                                    args.len()
                                ),
                            ));
                        }
                        for (arg, (pname, pty)) in args.iter().zip(tm.params.iter().skip(1)) {
                            let actual = self.check_expr(arg, Some(pty));
                            self.expect_type(
                                pty,
                                &actual,
                                arg.span,
                                &format!("argument `{pname}` of `{field}` type mismatch"),
                            );
                        }
                        return tm.ret.clone();
                    }
                }
                self.diagnostics.push(Diagnostic::error(
                    "E0202",
                    DiagnosticCategory::NameResolution,
                    &self.file,
                    callee.span,
                    format!("no method `{field}` found on type parameter `{tp}`"),
                ));
                return Ty::Unknown;
            }
            if let Ty::DynTrait(ref tr_name) = target_ty {
                if let Some(tr) = self.traits.get(tr_name).cloned()
                    && let Some(tm) = tr.methods.iter().find(|m| &m.name == field)
                {
                    self.record_call_resolution(span, format!("__dyn__{tr_name}__{field}"));
                    self.check_effect_subset(&tm.effects, span, &format!("dyn {tr_name}.{field}"));
                    let expected_arg_count = tm.params.len().saturating_sub(1);
                    if args.len() != expected_arg_count {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            span,
                            format!(
                                "method `dyn {tr_name}.{field}` expects {expected_arg_count} argument(s), found {}",
                                args.len()
                            ),
                        ));
                    }
                    for (arg, (pname, pty)) in args.iter().zip(tm.params.iter().skip(1)) {
                        let actual = self.check_expr(arg, Some(pty));
                        self.expect_type(
                            pty,
                            &actual,
                            arg.span,
                            &format!("argument `{pname}` of `dyn {tr_name}.{field}` type mismatch"),
                        );
                    }
                    return tm.ret.clone();
                }
                self.diagnostics.push(Diagnostic::error(
                    "E0202",
                    DiagnosticCategory::NameResolution,
                    &self.file,
                    callee.span,
                    format!("trait `{tr_name}` has no method `{field}`"),
                ));
                for a in args {
                    self.check_expr(a, None);
                }
                return Ty::Unknown;
            }
            if let Some(nom) = Self::nominal_type_name(&target_ty) {
                let method_fn = format!("{nom}__{field}");
                if let Some(sig) = self.functions.get(&method_fn).cloned() {
                    self.record_call_resolution(span, method_fn.clone());
                    self.check_effect_subset(&sig.effects, span, &format!("{nom}.{field}"));
                    let all_defaults = self.fn_defaults.get(&method_fn).cloned().unwrap_or_default();
                    let param_slice = if sig.params.is_empty() {
                        &[][..]
                    } else {
                        &sig.params[1..]
                    };
                    let def_slice = if all_defaults.len() > 1 {
                        &all_defaults[1..]
                    } else {
                        &[][..]
                    };
                    self.check_params_with_defaults(
                        &format!("{nom}.{field}"),
                        param_slice,
                        def_slice,
                        args,
                        arg_names,
                        span,
                    );
                    return sig.ret;
                }
            }
            // Chainable stdlib receiver methods (`xs.filter(...).map(...)`, `s.trim().to_upper()`, `opt.unwrap_or(...)`, etc.)
            if let Some(ret) = self.check_builtin_method_call(&target_ty, field, args, expected, span) {
                return ret;
            }
            if target_ty != Ty::Unknown {
                self.diagnostics.push(Diagnostic::error(
                    "E0202",
                    DiagnosticCategory::NameResolution,
                    &self.file,
                    callee.span,
                    format!("type `{target_ty}` has no method `{field}`"),
                ));
            }
            for a in args {
                self.check_expr(a, None);
            }
            return Ty::Unknown;
        }

        let ExprKind::Ident(fn_name) = &callee.kind else {
            // Indirect expression call, e.g. `(|x| x + 1)(5)`
            let cty = self.check_expr(callee, None);
            return self.check_fn_value_call(&cty, "closure", args, span);
        };

        // Compile-time layout intrinsics `size_of::<T>()` and `align_of::<T>()`
        if matches!(fn_name.as_str(), "size_of" | "align_of") {
            if type_args.len() != 1 || !args.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E0203",
                    DiagnosticCategory::TypeError,
                    &self.file,
                    span,
                    format!("`{fn_name}` expects 1 type argument and 0 value arguments (e.g. `{fn_name}::<T>()`)"),
                ));
                return Ty::I64;
            }
            let _ = self.resolve_type(&type_args[0]);
            let (sz, al, _, _) = self.size_and_align_of_type_expr(&type_args[0]);
            let val = if fn_name == "size_of" { sz as i64 } else { al as i64 };
            self.record_const_eval_i64(span, val);
            return Ty::I64;
        }

        // Local variable / parameter of `fn(...) -> ...` type (closure / fn value)
        if let Some((scope_idx, info)) = self.lookup_var(fn_name) {
            let var_ty = info.ty.clone();
            for cap in &mut self.capture_stack {
                if scope_idx < cap.scope_start && !cap.seen.contains(fn_name) {
                    cap.seen.insert(fn_name.clone());
                    cap.captures.push((fn_name.clone(), var_ty.clone()));
                }
            }
            return self.check_fn_value_call(&var_ty, fn_name, args, span);
        }

        // Generic user function call (`foo::<T>(...)` or inferred `foo(x)`)
        if let Some(decl) = self.generic_fns.get(fn_name).cloned() {
            let resolved_targs: Vec<Ty> = if !type_args.is_empty() {
                type_args.iter().map(|t| self.resolve_type(t)).collect()
            } else {
                let mut inferred: HashMap<String, Ty> = HashMap::new();
                if let Some(exp_ret) = expected
                    && let Some(ref ret_te) = decl.return_type
                {
                    unify_type_expr(ret_te, exp_ret, &mut inferred);
                }
                for (i, arg) in args.iter().enumerate() {
                    let param = if let Some(Some(name)) = arg_names.get(i) {
                        decl.params.iter().find(|p| &p.name == name)
                    } else {
                        decl.params.get(i)
                    };
                    if let Some(param) = param {
                        let partial_subst: HashMap<String, TypeExpr> = inferred
                            .iter()
                            .map(|(k, v)| (k.clone(), ty_to_type_expr(v, span)))
                            .collect();
                        let exp_param = if !partial_subst.is_empty() {
                            let sub = subst_type_expr(&param.ty, &partial_subst);
                            Some(self.resolve_type(&sub))
                        } else {
                            None
                        };
                        let arg_ty = self.check_expr(arg, exp_param.as_ref());
                        unify_type_expr(&param.ty, &arg_ty, &mut inferred);
                    } else {
                        self.check_expr(arg, None);
                    }
                }
                decl.type_params
                    .iter()
                    .map(|tp| inferred.get(tp).cloned().unwrap_or(Ty::Unknown))
                    .collect()
            };
            if let Some(sig) = self.instantiate_generic_fn(fn_name, &resolved_targs, span) {
                self.record_call_resolution(span, sig.name.clone());
                return self.check_sig_call(&sig.name, &sig, args, arg_names, span);
            }
            return Ty::Unknown;
        }

        let Some(sig) = self.functions.get(fn_name).cloned() else {
            let alts = closest_matches(
                fn_name,
                self.functions.keys().map(String::as_str),
                3,
            );
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    DiagnosticCategory::NameResolution,
                    &self.file,
                    callee.span,
                    format!("unknown function `{fn_name}`"),
                )
                .with_alternatives(alts)
                .with_spec_ref("SKILL.md#functions"),
            );
            for arg in args {
                self.check_expr(arg, None);
            }
            return Ty::Unknown;
        };

        // Polymorphic builtins `print` / `println`
        if matches!(fn_name.as_str(), "print" | "println") {
            self.check_effect_subset(&sig.effects, span, fn_name);
            if args.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E0203",
                    DiagnosticCategory::TypeError,
                    &self.file,
                    span,
                    format!("`{fn_name}` expects 1 argument, found {}", args.len()),
                ));
            } else {
                let arg_ty = self.check_expr(&args[0], None);
                if !matches!(
                    arg_ty,
                    Ty::I64
                        | Ty::U64
                        | Ty::F64
                        | Ty::Bool
                        | Ty::Str
                        | Ty::Html
                        | Ty::TypeParam(_)
                        | Ty::Unknown
                ) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        args[0].span,
                        format!(
                            "`{fn_name}` supports primitives (`i64`, `u64`, `f64`, `bool`, `str`, `Html`), found `{arg_ty}`"
                        ),
                    ));
                }
            }
            return Ty::Unit;
        }

        // Polymorphic List<T>, Map<K, V>, and Rc<T> builtins
        if let Some(poly_ret) = self.check_polymorphic_builtin(fn_name, args, expected, span) {
            self.check_effect_subset(&sig.effects, span, fn_name);
            return poly_ret;
        }

        self.check_sig_call(fn_name, &sig, args, arg_names, span)
    }

    fn check_builtin_method_call(
        &mut self,
        target_ty: &Ty,
        method: &str,
        args: &[Expr],
        expected: Option<&Ty>,
        span: Span,
    ) -> Option<Ty> {
        let check_arity = |this: &mut Self, want: usize| -> bool {
            if args.len() != want {
                this.diagnostics.push(Diagnostic::error(
                    "E0203",
                    DiagnosticCategory::TypeError,
                    &this.file,
                    span,
                    format!("method `.{method}` expects {want} argument(s), found {}", args.len()),
                ));
                false
            } else {
                true
            }
        };

        match target_ty {
            Ty::Str => {
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "trim" | "to_upper" | "to_lower" => { check_arity(self, 0); Some(Ty::Str) }
                    "chars_len" | "graphemes_len" => { check_arity(self, 0); Some(Ty::I64) }
                    "chars" | "graphemes" => { check_arity(self, 0); Some(Ty::List(Box::new(Ty::Str))) }
                    "parse_i64" => { check_arity(self, 0); Some(Ty::Result(Box::new(Ty::I64), Box::new(Ty::Str))) }
                    "parse_f64" => { check_arity(self, 0); Some(Ty::Result(Box::new(Ty::F64), Box::new(Ty::Str))) }
                    "contains" | "starts_with" | "ends_with" | "regex_match" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &a, args[0].span, &format!("`.{method}` expects `str`"));
                        }
                        Some(Ty::Bool)
                    }
                    "split" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &a, args[0].span, "`.split` expects `str`");
                        }
                        Some(Ty::List(Box::new(Ty::Str)))
                    }
                    "index_of" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &a, args[0].span, "`.index_of` expects `str`");
                        }
                        Some(Ty::Option(Box::new(Ty::I64)))
                    }
                    "regex_find" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &a, args[0].span, "`.regex_find` expects `str`");
                        }
                        Some(Ty::Option(Box::new(Ty::Str)))
                    }
                    "repeat" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a, args[0].span, "`.repeat` expects `i64`");
                        }
                        Some(Ty::Str)
                    }
                    "char_at" => {
                        if check_arity(self, 1) {
                            let a = self.check_expr(&args[0], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a, args[0].span, "`.char_at` expects `i64`");
                        }
                        // Lowered to `str_char_at`: the byte value, like the free function.
                        Some(Ty::Option(Box::new(Ty::I64)))
                    }
                    "replace" | "regex_replace" => {
                        if check_arity(self, 2) {
                            let a0 = self.check_expr(&args[0], Some(&Ty::Str));
                            let a1 = self.check_expr(&args[1], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &a0, args[0].span, &format!("`.{method}` expects `str`"));
                            self.expect_type(&Ty::Str, &a1, args[1].span, &format!("`.{method}` expects `str`"));
                        }
                        Some(Ty::Str)
                    }
                    "slice" | "slice_chars" => {
                        if check_arity(self, 2) {
                            let a0 = self.check_expr(&args[0], Some(&Ty::I64));
                            let a1 = self.check_expr(&args[1], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a0, args[0].span, &format!("`.{method}` expects `i64`"));
                            self.expect_type(&Ty::I64, &a1, args[1].span, &format!("`.{method}` expects `i64`"));
                        }
                        Some(Ty::Str)
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__str__{method}"));
                }
                res
            }
            Ty::List(elem) => {
                let elem_ty = elem.as_ref().clone();
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "pop" => { check_arity(self, 0); Some(Ty::Option(Box::new(elem_ty))) }
                    "reverse" => { check_arity(self, 0); Some(Ty::List(Box::new(elem_ty))) }
                    "as_slice" => { check_arity(self, 0); Some(Ty::Slice(Box::new(elem_ty))) }
                    "push" => {
                        if check_arity(self, 1) {
                            let v = self.check_expr(&args[0], Some(&elem_ty));
                            self.expect_type(&elem_ty, &v, args[0].span, "`.push` value type mismatch");
                        }
                        Some(Ty::Unit)
                    }
                    "get" => {
                        if check_arity(self, 1) {
                            let i = self.check_expr(&args[0], Some(&Ty::I64));
                            if !i.is_int() && i != Ty::Unknown {
                                self.expect_type(&Ty::I64, &i, args[0].span, "`.get` index must be integer");
                            }
                        }
                        Some(Ty::Option(Box::new(elem_ty)))
                    }
                    "set" => {
                        if check_arity(self, 2) {
                            let i = self.check_expr(&args[0], Some(&Ty::I64));
                            if !i.is_int() && i != Ty::Unknown {
                                self.expect_type(&Ty::I64, &i, args[0].span, "`.set` index must be integer");
                            }
                            let v = self.check_expr(&args[1], Some(&elem_ty));
                            self.expect_type(&elem_ty, &v, args[1].span, "`.set` value type mismatch");
                        }
                        Some(Ty::Unit)
                    }
                    "contains" => {
                        if check_arity(self, 1) {
                            let v = self.check_expr(&args[0], Some(&elem_ty));
                            self.expect_type(&elem_ty, &v, args[0].span, "`.contains` value type mismatch");
                        }
                        Some(Ty::Bool)
                    }
                    "slice" => {
                        if check_arity(self, 2) {
                            let a0 = self.check_expr(&args[0], Some(&Ty::I64));
                            let a1 = self.check_expr(&args[1], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a0, args[0].span, "`.slice` start must be `i64`");
                            self.expect_type(&Ty::I64, &a1, args[1].span, "`.slice` end must be `i64`");
                        }
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "join" if elem_ty == Ty::Str || elem_ty == Ty::Unknown => {
                        if check_arity(self, 1) {
                            let sep = self.check_expr(&args[0], Some(&Ty::Str));
                            self.expect_type(&Ty::Str, &sep, args[0].span, "`.join` separator must be `str`");
                        }
                        Some(Ty::Str)
                    }
                    "map" => {
                        if !check_arity(self, 1) {
                            return Some(Ty::List(Box::new(Ty::Unknown)));
                        }
                        let exp_ret = match expected {
                            Some(Ty::List(t)) => t.as_ref().clone(),
                            _ => Ty::Unknown,
                        };
                        let exp_fn = Ty::Fn {
                            params: vec![elem_ty.clone()],
                            ret: Box::new(exp_ret),
                            effects: self.current_effects.clone(),
                        };
                        let fty = self.check_expr(&args[0], Some(&exp_fn));
                        let out_ty = match fty {
                            Ty::Fn { params, ret, effects } => {
                                self.check_effect_subset(&effects, span, ".map closure");
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &elem_ty, args[0].span, "`.map` parameter type mismatch");
                                }
                                *ret
                            }
                            _ => Ty::Unknown,
                        };
                        Some(Ty::List(Box::new(out_ty)))
                    }
                    "filter" => {
                        if check_arity(self, 1) {
                            let exp_fn = Ty::Fn {
                                params: vec![elem_ty.clone()],
                                ret: Box::new(Ty::Bool),
                                effects: self.current_effects.clone(),
                            };
                            let fty = self.check_expr(&args[0], Some(&exp_fn));
                            if let Ty::Fn { params, ret, effects } = fty {
                                self.check_effect_subset(&effects, span, ".filter closure");
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &elem_ty, args[0].span, "`.filter` parameter type mismatch");
                                }
                                self.expect_type(&Ty::Bool, &ret, args[0].span, "`.filter` predicate must return `bool`");
                            }
                        }
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "find" | "any" | "all" => {
                        let is_find = method == "find";
                        if check_arity(self, 1) {
                            let exp_fn = Ty::Fn {
                                params: vec![elem_ty.clone()],
                                ret: Box::new(Ty::Bool),
                                effects: self.current_effects.clone(),
                            };
                            let fty = self.check_expr(&args[0], Some(&exp_fn));
                            if let Ty::Fn { params, ret, effects } = fty {
                                self.check_effect_subset(&effects, span, &format!(".{method} closure"));
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &elem_ty, args[0].span, &format!("`.{method}` parameter type mismatch"));
                                }
                                self.expect_type(&Ty::Bool, &ret, args[0].span, &format!("`.{method}` predicate must return `bool`"));
                            }
                        }
                        Some(if is_find { Ty::Option(Box::new(elem_ty)) } else { Ty::Bool })
                    }
                    "fold" => {
                        if !check_arity(self, 2) {
                            return Some(Ty::Unknown);
                        }
                        let init_ty = self.check_expr(&args[0], expected);
                        let exp_fn = Ty::Fn {
                            params: vec![init_ty.clone(), elem_ty.clone()],
                            ret: Box::new(init_ty.clone()),
                            effects: self.current_effects.clone(),
                        };
                        let fty = self.check_expr(&args[1], Some(&exp_fn));
                        if let Ty::Fn { params, ret, effects } = fty {
                            self.check_effect_subset(&effects, span, ".fold closure");
                            if params.len() == 2 {
                                self.expect_type(&params[0], &init_ty, args[1].span, "`.fold` accumulator mismatch");
                                self.expect_type(&params[1], &elem_ty, args[1].span, "`.fold` element mismatch");
                            }
                            self.expect_type(&init_ty, &ret, args[1].span, "`.fold` return mismatch");
                            Some(*ret)
                        } else {
                            Some(init_ty)
                        }
                    }
                    "sort" => {
                        check_arity(self, 0);
                        if !matches!(elem_ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Str | Ty::Bool | Ty::Unknown) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                span,
                                format!("`.sort` requires comparable primitive elements (`i64`, `u64`, `f64`, `str`, `bool`), found `{elem_ty}`"),
                            ));
                        }
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "sort_by" => {
                        if check_arity(self, 1) {
                            let exp_fn = Ty::Fn {
                                params: vec![elem_ty.clone(), elem_ty.clone()],
                                ret: Box::new(Ty::I64),
                                effects: self.current_effects.clone(),
                            };
                            let fty = self.check_expr(&args[0], Some(&exp_fn));
                            if let Ty::Fn { params, ret, effects } = fty {
                                self.check_effect_subset(&effects, span, ".sort_by comparator");
                                if params.len() == 2 {
                                    self.expect_type(&params[0], &elem_ty, args[0].span, "`.sort_by` param 1 mismatch");
                                    self.expect_type(&params[1], &elem_ty, args[0].span, "`.sort_by` param 2 mismatch");
                                }
                                self.expect_type(&Ty::I64, &ret, args[0].span, "`.sort_by` comparator must return `i64`");
                            }
                        }
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "dedup" => {
                        check_arity(self, 0);
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "take" | "skip" => {
                        if check_arity(self, 1) {
                            let n = self.check_expr(&args[0], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &n, args[0].span, &format!("`.{method}` count must be `i64`"));
                        }
                        Some(Ty::List(Box::new(elem_ty)))
                    }
                    "zip" => {
                        if !check_arity(self, 1) {
                            return Some(Ty::List(Box::new(Ty::Tuple(vec![elem_ty, Ty::Unknown]))));
                        }
                        let other_ty = self.check_expr(&args[0], None);
                        let u_ty = match other_ty {
                            Ty::List(u) => *u,
                            Ty::Unknown => Ty::Unknown,
                            other => {
                                self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`.zip` argument must be `List<U>`");
                                Ty::Unknown
                            }
                        };
                        Some(Ty::List(Box::new(Ty::Tuple(vec![elem_ty, u_ty]))))
                    }
                    "enumerate" => {
                        check_arity(self, 0);
                        Some(Ty::List(Box::new(Ty::Tuple(vec![Ty::I64, elem_ty]))))
                    }
                    "sum" => {
                        check_arity(self, 0);
                        if !matches!(elem_ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Unknown) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                span,
                                format!("`.sum` requires numeric list (`i64`, `u64`, `f64`), found `List<{elem_ty}>`"),
                            ));
                        }
                        Some(elem_ty)
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__list__{method}"));
                }
                res
            }
            Ty::Option(inner) => {
                let inner_ty = inner.as_ref().clone();
                let res = match method {
                    "is_some" | "is_none" => { check_arity(self, 0); Some(Ty::Bool) }
                    "unwrap" => { check_arity(self, 0); Some(inner_ty) }
                    "unwrap_or" => {
                        if check_arity(self, 1) {
                            let def_ty = self.check_expr(&args[0], Some(&inner_ty));
                            self.expect_type(&inner_ty, &def_ty, args[0].span, "`.unwrap_or` default type mismatch");
                        }
                        Some(inner_ty)
                    }
                    "map" => {
                        if !check_arity(self, 1) {
                            return Some(Ty::Option(Box::new(Ty::Unknown)));
                        }
                        let exp_ret = match expected {
                            Some(Ty::Option(t)) => t.as_ref().clone(),
                            _ => Ty::Unknown,
                        };
                        let exp_fn = Ty::Fn {
                            params: vec![inner_ty.clone()],
                            ret: Box::new(exp_ret),
                            effects: self.current_effects.clone(),
                        };
                        let fty = self.check_expr(&args[0], Some(&exp_fn));
                        let out = match fty {
                            Ty::Fn { params, ret, effects } => {
                                self.check_effect_subset(&effects, span, "Option.map closure");
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &inner_ty, args[0].span, "`Option.map` param mismatch");
                                }
                                *ret
                            }
                            _ => Ty::Unknown,
                        };
                        Some(Ty::Option(Box::new(out)))
                    }
                    "and_then" => {
                        if !check_arity(self, 1) {
                            return Some(Ty::Option(Box::new(Ty::Unknown)));
                        }
                        let exp_fn = Ty::Fn {
                            params: vec![inner_ty.clone()],
                            ret: Box::new(expected.cloned().unwrap_or(Ty::Option(Box::new(Ty::Unknown)))),
                            effects: self.current_effects.clone(),
                        };
                        let fty = self.check_expr(&args[0], Some(&exp_fn));
                        let out = match fty {
                            Ty::Fn { params, ret, effects } => {
                                self.check_effect_subset(&effects, span, "Option.and_then closure");
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &inner_ty, args[0].span, "`Option.and_then` param mismatch");
                                }
                                *ret
                            }
                            _ => Ty::Option(Box::new(Ty::Unknown)),
                        };
                        Some(out)
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__option__{method}"));
                }
                res
            }
            Ty::Result(ok_t, err_t) => {
                let ok_ty = ok_t.as_ref().clone();
                let err_ty = err_t.as_ref().clone();
                let res = match method {
                    "is_ok" | "is_err" => { check_arity(self, 0); Some(Ty::Bool) }
                    "unwrap" => { check_arity(self, 0); Some(ok_ty) }
                    "unwrap_or" => {
                        if check_arity(self, 1) {
                            let def_ty = self.check_expr(&args[0], Some(&ok_ty));
                            self.expect_type(&ok_ty, &def_ty, args[0].span, "`Result.unwrap_or` default mismatch");
                        }
                        Some(ok_ty)
                    }
                    "map" => {
                        if !check_arity(self, 1) {
                            return Some(Ty::Result(Box::new(Ty::Unknown), Box::new(err_ty)));
                        }
                        let exp_ret = match expected {
                            Some(Ty::Result(t, _)) => t.as_ref().clone(),
                            _ => Ty::Unknown,
                        };
                        let exp_fn = Ty::Fn {
                            params: vec![ok_ty.clone()],
                            ret: Box::new(exp_ret),
                            effects: self.current_effects.clone(),
                        };
                        let fty = self.check_expr(&args[0], Some(&exp_fn));
                        let out = match fty {
                            Ty::Fn { params, ret, effects } => {
                                self.check_effect_subset(&effects, span, "Result.map closure");
                                if params.len() == 1 {
                                    self.expect_type(&params[0], &ok_ty, args[0].span, "`Result.map` param mismatch");
                                }
                                *ret
                            }
                            _ => Ty::Unknown,
                        };
                        Some(Ty::Result(Box::new(out), Box::new(err_ty)))
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__result__{method}"));
                }
                res
            }
            Ty::Map(k, v) => {
                let kt = k.as_ref().clone();
                let vt = v.as_ref().clone();
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "keys" => { check_arity(self, 0); Some(Ty::List(Box::new(kt))) }
                    "set" => {
                        if check_arity(self, 2) {
                            let ak = self.check_expr(&args[0], Some(&kt));
                            let av = self.check_expr(&args[1], Some(&vt));
                            self.expect_type(&kt, &ak, args[0].span, "`Map.set` key mismatch");
                            self.expect_type(&vt, &av, args[1].span, "`Map.set` value mismatch");
                        }
                        Some(Ty::Unit)
                    }
                    "get" | "remove" => {
                        if check_arity(self, 1) {
                            let ak = self.check_expr(&args[0], Some(&kt));
                            self.expect_type(&kt, &ak, args[0].span, &format!("`Map.{method}` key mismatch"));
                        }
                        Some(Ty::Option(Box::new(vt)))
                    }
                    "has" => {
                        if check_arity(self, 1) {
                            let ak = self.check_expr(&args[0], Some(&kt));
                            self.expect_type(&kt, &ak, args[0].span, "`Map.has` key mismatch");
                        }
                        Some(Ty::Bool)
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__map__{method}"));
                }
                res
            }
            Ty::Array(elem, _) => {
                let et = elem.as_ref().clone();
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "as_slice" => { check_arity(self, 0); Some(Ty::Slice(Box::new(et))) }
                    "get" => {
                        if check_arity(self, 1) {
                            let i = self.check_expr(&args[0], Some(&Ty::I64));
                            if !i.is_int() && i != Ty::Unknown {
                                self.expect_type(&Ty::I64, &i, args[0].span, "array `.get` index must be integer");
                            }
                        }
                        Some(Ty::Option(Box::new(et)))
                    }
                    "slice" => {
                        if check_arity(self, 2) {
                            let a0 = self.check_expr(&args[0], Some(&Ty::I64));
                            let a1 = self.check_expr(&args[1], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a0, args[0].span, "array `.slice` start must be `i64`");
                            self.expect_type(&Ty::I64, &a1, args[1].span, "array `.slice` end must be `i64`");
                        }
                        Some(Ty::Slice(Box::new(et)))
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__array__{method}"));
                }
                res
            }
            Ty::Slice(elem) => {
                let et = elem.as_ref().clone();
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "get" => {
                        if check_arity(self, 1) {
                            let i = self.check_expr(&args[0], Some(&Ty::I64));
                            if !i.is_int() && i != Ty::Unknown {
                                self.expect_type(&Ty::I64, &i, args[0].span, "slice `.get` index must be integer");
                            }
                        }
                        Some(Ty::Option(Box::new(et)))
                    }
                    "slice" => {
                        if check_arity(self, 2) {
                            let a0 = self.check_expr(&args[0], Some(&Ty::I64));
                            let a1 = self.check_expr(&args[1], Some(&Ty::I64));
                            self.expect_type(&Ty::I64, &a0, args[0].span, "slice `.slice` start must be `i64`");
                            self.expect_type(&Ty::I64, &a1, args[1].span, "slice `.slice` end must be `i64`");
                        }
                        Some(Ty::Slice(Box::new(et)))
                    }
                    "to_list" => { check_arity(self, 0); Some(Ty::List(Box::new(et))) }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__slice__{method}"));
                }
                res
            }
            Ty::Channel(elem) => {
                let et = elem.as_ref().clone();
                let res = match method {
                    "send" => {
                        if check_arity(self, 1) {
                            let v = self.check_expr(&args[0], Some(&et));
                            self.expect_type(&et, &v, args[0].span, "`Channel.send` value mismatch");
                        }
                        Some(Ty::Bool)
                    }
                    "recv" | "try_recv" => { check_arity(self, 0); Some(Ty::Option(Box::new(et))) }
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "close" => { check_arity(self, 0); Some(Ty::Unit) }
                    "is_closed" => { check_arity(self, 0); Some(Ty::Bool) }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__chan__{method}"));
                }
                res
            }
            Ty::Task(inner) => {
                let it = inner.as_ref().clone();
                let res = match method {
                    "join" => { check_arity(self, 0); Some(it) }
                    "is_done" => { check_arity(self, 0); Some(Ty::Bool) }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__task__{method}"));
                }
                res
            }
            Ty::Set(elem) => {
                let et = elem.as_ref().clone();
                let res = match method {
                    "len" => { check_arity(self, 0); Some(Ty::I64) }
                    "is_empty" => { check_arity(self, 0); Some(Ty::Bool) }
                    "insert" | "remove" | "contains" => {
                        if check_arity(self, 1) {
                            let v = self.check_expr(&args[0], Some(&et));
                            self.expect_type(&et, &v, args[0].span, &format!("`Set.{method}` element type mismatch"));
                        }
                        Some(Ty::Bool)
                    }
                    "to_list" => { check_arity(self, 0); Some(Ty::List(Box::new(et))) }
                    "union" | "intersect" => {
                        if check_arity(self, 1) {
                            let exp_other = Ty::Set(Box::new(et.clone()));
                            let other = self.check_expr(&args[0], Some(&exp_other));
                            self.expect_type(&exp_other, &other, args[0].span, &format!("`Set.{method}` expects `Set<{et}>`"));
                        }
                        Some(Ty::Set(Box::new(et)))
                    }
                    _ => None,
                };
                if res.is_some() {
                    self.record_call_resolution(span, format!("__method__set__{method}"));
                }
                res
            }
            _ => None,
        }
    }

    fn check_fn_value_call(&mut self, fn_ty: &Ty, label: &str, args: &[Expr], span: Span) -> Ty {
        match fn_ty {
            Ty::Fn {
                params,
                ret,
                effects,
            } => {
                self.check_effect_subset(effects, span, label);
                if args.len() != params.len() {
                    self.diagnostics.push(Diagnostic::error(
                        "E0203",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        span,
                        format!(
                            "`{label}` expects {} argument(s), found {}",
                            params.len(),
                            args.len()
                        ),
                    ));
                }
                for (arg, pty) in args.iter().zip(params.iter()) {
                    let actual = self.check_expr(arg, Some(pty));
                    self.expect_type(pty, &actual, arg.span, &format!("argument of `{label}` type mismatch"));
                }
                *ret.clone()
            }
            Ty::Unknown => {
                for a in args {
                    self.check_expr(a, None);
                }
                Ty::Unknown
            }
            other => {
                self.diagnostics.push(Diagnostic::error(
                    "E0204",
                    DiagnosticCategory::TypeError,
                    &self.file,
                    span,
                    format!("cannot call value `{label}` of non-function type `{other}`"),
                ));
                for a in args {
                    self.check_expr(a, None);
                }
                Ty::Unknown
            }
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern, ty: &Ty) {
        match &pat.kind {
            PatternKind::Wildcard => {}
            PatternKind::Ident(name) => {
                self.define_var(
                    name.clone(),
                    VarInfo {
                        ty: ty.clone(),
                        is_mut: false,
                        decl_line: pat.span.line,
                    },
                );
            }
            PatternKind::IntLit(_) | PatternKind::Range { .. } => {
                if !ty.is_int() && *ty != Ty::Unknown {
                    self.expect_type(ty, &Ty::I64, pat.span, "integer pattern mismatch");
                }
            }
            PatternKind::BoolLit(_) => {
                self.expect_type(ty, &Ty::Bool, pat.span, "boolean pattern mismatch");
            }
            PatternKind::StrLit(_) => {
                self.expect_type(ty, &Ty::Str, pat.span, "string pattern mismatch");
            }
            PatternKind::Ok(inner) => match ty {
                Ty::Result(ok_t, _) => self.bind_pattern(inner, ok_t),
                Ty::Unknown => self.bind_pattern(inner, &Ty::Unknown),
                other => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        pat.span,
                        format!("`ok(...)` pattern requires `Result`, found `{other}`"),
                    ));
                }
            },
            PatternKind::Err(inner) => match ty {
                Ty::Result(_, err_t) => self.bind_pattern(inner, err_t),
                Ty::Unknown => self.bind_pattern(inner, &Ty::Unknown),
                other => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        pat.span,
                        format!("`err(...)` pattern requires `Result`, found `{other}`"),
                    ));
                }
            },
            PatternKind::Some(inner) => match ty {
                Ty::Option(inner_t) => self.bind_pattern(inner, inner_t),
                Ty::Unknown => self.bind_pattern(inner, &Ty::Unknown),
                other => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        pat.span,
                        format!("`some(...)` pattern requires `Option`, found `{other}`"),
                    ));
                }
            },
            PatternKind::None => {
                if !matches!(ty, Ty::Option(_) | Ty::Unknown) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        pat.span,
                        format!("`none` pattern requires `Option`, found `{ty}`"),
                    ));
                }
            }
            PatternKind::EnumVariant {
                enum_name,
                variant,
                args,
            } => {
                let target_enum = if let Ty::Enum(expected_enum) = ty {
                    let matches_base = expected_enum == enum_name
                        || expected_enum.starts_with(&format!("{enum_name}__"));
                    if !matches_base {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            pat.span,
                            format!(
                                "pattern enum `{enum_name}` does not match scrutinee enum `{expected_enum}`"
                            ),
                        ));
                        return;
                    }
                    expected_enum.clone()
                } else {
                    enum_name.clone()
                };
                if let Some(def) = self.enums.get(&target_enum).cloned() {
                    if let Some((_, field_tys)) = def.variants.iter().find(|(v, _)| v == variant) {
                        if args.len() != field_tys.len() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                pat.span,
                                format!(
                                    "pattern `{enum_name}::{variant}` expects {} binding(s), found {}",
                                    field_tys.len(),
                                    args.len()
                                ),
                            ));
                        }
                        for (p, ft) in args.iter().zip(field_tys.iter()) {
                            self.bind_pattern(p, ft);
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E0202",
                            DiagnosticCategory::NameResolution,
                            &self.file,
                            pat.span,
                            format!("enum `{enum_name}` has no variant `{variant}`"),
                        ));
                    }
                }
            }
            PatternKind::Struct { name, fields } => {
                let target_name = match ty {
                    Ty::Struct(s) => s.clone(),
                    _ => name.clone(),
                };
                if let Some(def) = self.structs.get(&target_name).cloned() {
                    for (fname, fpat) in fields {
                        if let Some((_, fty)) = def.fields.iter().find(|(n, _)| n == fname) {
                            self.bind_pattern(fpat, fty);
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E0202",
                                DiagnosticCategory::NameResolution,
                                &self.file,
                                fpat.span,
                                format!("struct `{target_name}` has no field `{fname}`"),
                            ));
                        }
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E0201",
                        DiagnosticCategory::NameResolution,
                        &self.file,
                        pat.span,
                        format!("unknown struct `{name}` in pattern"),
                    ));
                }
            }
            PatternKind::Tuple(elems) => match ty {
                Ty::Tuple(ts) => {
                    if elems.len() != ts.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0204",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            pat.span,
                            format!(
                                "tuple pattern expects {} element(s), found {}",
                                elems.len(),
                                ts.len()
                            ),
                        ));
                    }
                    for (p, ft) in elems.iter().zip(ts.iter()) {
                        self.bind_pattern(p, ft);
                    }
                }
                Ty::Unknown => {
                    for p in elems {
                        self.bind_pattern(p, &Ty::Unknown);
                    }
                }
                other => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        pat.span,
                        format!("tuple pattern requires tuple type, found `{other}`"),
                    ));
                }
            },
            PatternKind::Or(alts) => {
                for (idx, alt) in alts.iter().enumerate() {
                    if idx == 0 {
                        self.bind_pattern(alt, ty);
                    } else {
                        self.push_scope();
                        self.bind_pattern(alt, ty);
                        self.pop_scope();
                    }
                }
            }
        }
    }

    fn pattern_is_irrefutable(pat: &Pattern) -> bool {
        match &pat.kind {
            PatternKind::Wildcard | PatternKind::Ident(_) => true,
            PatternKind::Struct { fields, .. } => {
                fields.iter().all(|(_, p)| Self::pattern_is_irrefutable(p))
            }
            PatternKind::Tuple(elems) => elems.iter().all(Self::pattern_is_irrefutable),
            PatternKind::Or(alts) => alts.iter().any(Self::pattern_is_irrefutable),
            _ => false,
        }
    }

    fn flatten_or_patterns<'p>(pat: &'p Pattern, out: &mut Vec<&'p Pattern>) {
        if let PatternKind::Or(alts) = &pat.kind {
            for a in alts {
                Self::flatten_or_patterns(a, out);
            }
        } else {
            out.push(pat);
        }
    }

    fn default_expr_for_ty(ret_ty: Option<&Ty>) -> &'static str {
        match ret_ty {
            Some(Ty::I64) | Some(Ty::U64) => "0",
            Some(Ty::F64) => "0.0",
            Some(Ty::Bool) => "false",
            Some(Ty::Str) => "\"\"",
            Some(Ty::Option(_)) => "none",
            _ => "()",
        }
    }

    fn build_match_arm_patch(
        &self,
        missing: &[String],
        span: Span,
        ret_ty: Option<&Ty>,
    ) -> Option<SuggestedPatch> {
        let close_line = span.end_line.max(span.line);
        let line_txt = self.line_text(close_line);
        let default_expr = Self::default_expr_for_ty(ret_ty);
        if line_txt.trim() == "}" {
            let indent_len = line_txt.len() - line_txt.trim_start().len();
            let indent = &line_txt[..indent_len];
            let arm_lines: Vec<String> = missing
                .iter()
                .map(|p| format!("{indent}    {p} => {default_expr},"))
                .collect();
            Some(SuggestedPatch {
                description: format!("Add missing match arm(s): {}", missing.join(", ")),
                line: close_line,
                replace: line_txt.clone(),
                with: format!("{}\n{line_txt}", arm_lines.join("\n")),
            })
        } else if let Some(brace_pos) = line_txt.rfind('}') {
            let before = line_txt[..brace_pos].trim_end();
            let sep = if before.ends_with(',') || before.ends_with('{') {
                " "
            } else {
                ", "
            };
            let inline_arms: Vec<String> = missing
                .iter()
                .map(|p| format!("{p} => {default_expr}"))
                .collect();
            Some(SuggestedPatch {
                description: format!("Add missing match arm(s): {}", missing.join(", ")),
                line: close_line,
                replace: line_txt.clone(),
                with: format!("{before}{sep}{}, {}", inline_arms.join(", "), &line_txt[brace_pos..]),
            })
        } else {
            None
        }
    }

    fn check_match_exhaustiveness(
        &mut self,
        scr_ty: &Ty,
        arms: &[MatchArm],
        span: Span,
        ret_ty: Option<&Ty>,
    ) {
        let has_wildcard = arms
            .iter()
            .any(|a| a.guard.is_none() && Self::pattern_is_irrefutable(&a.pattern));
        if has_wildcard {
            return;
        }
        let mut flat_pats: Vec<&Pattern> = Vec::new();
        for a in arms {
            if a.guard.is_none() {
                Self::flatten_or_patterns(&a.pattern, &mut flat_pats);
            }
        }
        match scr_ty {
            Ty::Bool => {
                let has_true = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::BoolLit(true)));
                let has_false = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::BoolLit(false)));
                let mut missing = Vec::new();
                if !has_true {
                    missing.push("true".to_string());
                }
                if !has_false {
                    missing.push("false".to_string());
                }
                if !missing.is_empty() {
                    let mut diag = Diagnostic::error(
                        "E0401",
                        DiagnosticCategory::Exhaustiveness,
                        &self.file,
                        span,
                        format!("non-exhaustive `match` on `bool`: missing {}", missing.join(", ")),
                    )
                    .with_spec_ref("SKILL.md#match");
                    if let Some(patch) = self.build_match_arm_patch(&missing, span, ret_ty) {
                        diag = diag.with_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
            Ty::Option(_) => {
                let has_some = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::Some(_)));
                let has_none = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::None));
                let mut missing = Vec::new();
                if !has_some {
                    missing.push("some(_)".to_string());
                }
                if !has_none {
                    missing.push("none".to_string());
                }
                if !missing.is_empty() {
                    let mut diag = Diagnostic::error(
                        "E0401",
                        DiagnosticCategory::Exhaustiveness,
                        &self.file,
                        span,
                        format!("non-exhaustive `match` on `Option`: missing {}", missing.join(", ")),
                    )
                    .with_spec_ref("SKILL.md#match");
                    if let Some(patch) = self.build_match_arm_patch(&missing, span, ret_ty) {
                        diag = diag.with_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
            Ty::Result(_, _) => {
                let has_ok = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::Ok(_)));
                let has_err = flat_pats
                    .iter()
                    .any(|p| matches!(p.kind, PatternKind::Err(_)));
                let mut missing = Vec::new();
                if !has_ok {
                    missing.push("ok(_)".to_string());
                }
                if !has_err {
                    missing.push("err(_)".to_string());
                }
                if !missing.is_empty() {
                    let mut diag = Diagnostic::error(
                        "E0401",
                        DiagnosticCategory::Exhaustiveness,
                        &self.file,
                        span,
                        format!("non-exhaustive `match` on `Result`: missing {}", missing.join(", ")),
                    )
                    .with_spec_ref("SKILL.md#match");
                    if let Some(patch) = self.build_match_arm_patch(&missing, span, ret_ty) {
                        diag = diag.with_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
            Ty::Enum(ename) => {
                if let Some(def) = self.enums.get(ename).cloned() {
                    let covered: HashSet<&str> = flat_pats
                        .iter()
                        .filter_map(|p| match &p.kind {
                            PatternKind::EnumVariant { variant, .. } => Some(variant.as_str()),
                            _ => None,
                        })
                        .collect();
                    let base_ename = ename.split("__").next().unwrap_or(ename);
                    let missing_names: Vec<String> = def
                        .variants
                        .iter()
                        .filter(|(v, _)| !covered.contains(v.as_str()))
                        .map(|(v, _)| format!("{base_ename}::{v}"))
                        .collect();
                    let missing_pats: Vec<String> = def
                        .variants
                        .iter()
                        .filter(|(v, _)| !covered.contains(v.as_str()))
                        .map(|(v, fts)| {
                            if fts.is_empty() {
                                format!("{base_ename}::{v}")
                            } else {
                                let args = vec!["_"; fts.len()].join(", ");
                                format!("{base_ename}::{v}({args})")
                            }
                        })
                        .collect();
                    if !missing_names.is_empty() {
                        let mut diag = Diagnostic::error(
                            "E0401",
                            DiagnosticCategory::Exhaustiveness,
                            &self.file,
                            span,
                            format!(
                                "non-exhaustive `match` on `{ename}`: missing {}",
                                missing_names.join(", ")
                            ),
                        )
                        .with_spec_ref("SKILL.md#match");
                        if let Some(patch) = self.build_match_arm_patch(&missing_pats, span, ret_ty)
                        {
                            diag = diag.with_patch(patch);
                        }
                        self.diagnostics.push(diag);
                    }
                }
            }
            Ty::Struct(sname) => {
                let has_unconditional_struct = arms.iter().any(|a| {
                    a.guard.is_none()
                        && matches!(&a.pattern.kind, PatternKind::Struct { name, .. } if name == sname)
                });
                if !has_unconditional_struct {
                    let mut diag = Diagnostic::error(
                        "E0401",
                        DiagnosticCategory::Exhaustiveness,
                        &self.file,
                        span,
                        format!("non-exhaustive `match` on `{sname}`: add a wildcard arm `_ => ...`"),
                    )
                    .with_spec_ref("SKILL.md#match");
                    if let Some(patch) =
                        self.build_match_arm_patch(&["_".to_string()], span, ret_ty)
                    {
                        diag = diag.with_patch(patch);
                    }
                    self.diagnostics.push(diag);
                }
            }
            Ty::Unknown => {}
            other => {
                let mut diag = Diagnostic::error(
                    "E0401",
                    DiagnosticCategory::Exhaustiveness,
                    &self.file,
                    span,
                    format!("non-exhaustive `match` on `{other}`: add a wildcard arm `_ => ...`"),
                )
                .with_spec_ref("SKILL.md#match");
                if let Some(patch) = self.build_match_arm_patch(&["_".to_string()], span, ret_ty) {
                    diag = diag.with_patch(patch);
                }
                self.diagnostics.push(diag);
            }
        }
    }

    fn check_polymorphic_builtin(
        &mut self,
        fn_name: &str,
        args: &[Expr],
        expected: Option<&Ty>,
        span: Span,
    ) -> Option<Ty> {
        let check_arity = |this: &mut Self, want: usize| -> bool {
            if args.len() != want {
                this.diagnostics.push(Diagnostic::error(
                    "E0203",
                    DiagnosticCategory::TypeError,
                    &this.file,
                    span,
                    format!("`{fn_name}` expects {want} argument(s), found {}", args.len()),
                ));
                false
            } else {
                true
            }
        };

        match fn_name {
            "list_new" => {
                check_arity(self, 0);
                let ty = match expected {
                    Some(Ty::List(t)) => Ty::List(t.clone()),
                    _ => Ty::List(Box::new(Ty::Unknown)),
                };
                Some(ty)
            }
            "list_push" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Unit);
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_push` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let val_ty = self.check_expr(&args[1], Some(&elem_ty));
                self.expect_type(&elem_ty, &val_ty, args[1].span, "`list_push` value type mismatch");
                Some(Ty::Unit)
            }
            "list_pop" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Option(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_pop` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                Some(Ty::Option(Box::new(elem_ty)))
            }
            "list_len" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let list_ty = self.check_expr(&args[0], None);
                if !matches!(list_ty, Ty::List(_) | Ty::Unknown) {
                    self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &list_ty, args[0].span, "`list_len` expects `List<T>`");
                }
                Some(Ty::I64)
            }
            "list_get" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Option(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], None);
                let idx_ty = self.check_expr(&args[1], Some(&Ty::I64));
                if !idx_ty.is_int() && idx_ty != Ty::Unknown {
                    self.expect_type(&Ty::I64, &idx_ty, args[1].span, "`list_get` index must be integer");
                }
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_get` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                Some(Ty::Option(Box::new(elem_ty)))
            }
            "list_set" => {
                if !check_arity(self, 3) {
                    return Some(Ty::Unit);
                }
                let list_ty = self.check_expr(&args[0], None);
                let idx_ty = self.check_expr(&args[1], Some(&Ty::I64));
                if !idx_ty.is_int() && idx_ty != Ty::Unknown {
                    self.expect_type(&Ty::I64, &idx_ty, args[1].span, "`list_set` index must be integer");
                }
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_set` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let val_ty = self.check_expr(&args[2], Some(&elem_ty));
                self.expect_type(&elem_ty, &val_ty, args[2].span, "`list_set` value type mismatch");
                Some(Ty::Unit)
            }
            "list_sort" | "list_reverse" | "list_dedup" => {
                if !check_arity(self, 1) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], expected);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, &format!("`{fn_name}` expects `List<T>`"));
                        Ty::Unknown
                    }
                };
                if fn_name == "list_sort"
                    && !matches!(elem_ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Str | Ty::Bool | Ty::Unknown)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        span,
                        format!("`list_sort` requires primitive comparable elements, found `{elem_ty}`"),
                    ));
                }
                Some(Ty::List(Box::new(elem_ty)))
            }
            "list_sort_by" => {
                if !check_arity(self, 2) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], expected);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_sort_by` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let exp_fn = Ty::Fn {
                    params: vec![elem_ty.clone(), elem_ty.clone()],
                    ret: Box::new(Ty::I64),
                    effects: self.current_effects.clone(),
                };
                let fty = self.check_expr(&args[1], Some(&exp_fn));
                if let Ty::Fn { params, ret, effects } = fty {
                    self.check_effect_subset(&effects, span, "list_sort_by comparator");
                    if params.len() == 2 {
                        self.expect_type(&params[0], &elem_ty, args[1].span, "`list_sort_by` param 1 mismatch");
                        self.expect_type(&params[1], &elem_ty, args[1].span, "`list_sort_by` param 2 mismatch");
                    }
                    self.expect_type(&Ty::I64, &ret, args[1].span, "`list_sort_by` comparator must return `i64`");
                }
                Some(Ty::List(Box::new(elem_ty)))
            }
            "list_take" | "list_skip" => {
                if !check_arity(self, 2) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], expected);
                let n_ty = self.check_expr(&args[1], Some(&Ty::I64));
                self.expect_type(&Ty::I64, &n_ty, args[1].span, &format!("`{fn_name}` count must be `i64`"));
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, &format!("`{fn_name}` expects `List<T>`"));
                        Ty::Unknown
                    }
                };
                Some(Ty::List(Box::new(elem_ty)))
            }
            "list_zip" => {
                if !check_arity(self, 2) {
                    return Some(Ty::List(Box::new(Ty::Tuple(vec![Ty::Unknown, Ty::Unknown]))));
                }
                let t1 = match self.check_expr(&args[0], None) {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_zip` arg 1 expects `List<A>`");
                        Ty::Unknown
                    }
                };
                let t2 = match self.check_expr(&args[1], None) {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[1].span, "`list_zip` arg 2 expects `List<B>`");
                        Ty::Unknown
                    }
                };
                Some(Ty::List(Box::new(Ty::Tuple(vec![t1, t2]))))
            }
            "list_enumerate" => {
                if !check_arity(self, 1) {
                    return Some(Ty::List(Box::new(Ty::Tuple(vec![Ty::I64, Ty::Unknown]))));
                }
                let elem_ty = match self.check_expr(&args[0], None) {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_enumerate` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                Some(Ty::List(Box::new(Ty::Tuple(vec![Ty::I64, elem_ty]))))
            }
            "list_sum" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let elem_ty = match self.check_expr(&args[0], None) {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_sum` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                if !matches!(elem_ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Unknown) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        span,
                        format!("`list_sum` requires numeric list, found `List<{elem_ty}>`"),
                    ));
                }
                Some(elem_ty)
            }
            "list_join" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Str);
                }
                let lt = self.check_expr(&args[0], Some(&Ty::List(Box::new(Ty::Str))));
                self.expect_type(&Ty::List(Box::new(Ty::Str)), &lt, args[0].span, "`list_join` arg 1 expects `List<str>`");
                let sep = self.check_expr(&args[1], Some(&Ty::Str));
                self.expect_type(&Ty::Str, &sep, args[1].span, "`list_join` arg 2 expects `str`");
                Some(Ty::Str)
            }
            "set_new" => {
                check_arity(self, 0);
                let ty = match expected {
                    Some(Ty::Set(t)) => Ty::Set(t.clone()),
                    _ => Ty::Set(Box::new(Ty::Unknown)),
                };
                Some(ty)
            }
            "set_insert" | "set_remove" | "set_contains" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Bool);
                }
                let elem_ty = match self.check_expr(&args[0], None) {
                    Ty::Set(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::Set(Box::new(Ty::Unknown)), &other, args[0].span, &format!("`{fn_name}` expects `Set<T>`"));
                        Ty::Unknown
                    }
                };
                let val_ty = self.check_expr(&args[1], Some(&elem_ty));
                self.expect_type(&elem_ty, &val_ty, args[1].span, &format!("`{fn_name}` element type mismatch"));
                Some(Ty::Bool)
            }
            "set_len" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let st = self.check_expr(&args[0], None);
                if !matches!(st, Ty::Set(_) | Ty::Unknown) {
                    self.expect_type(&Ty::Set(Box::new(Ty::Unknown)), &st, args[0].span, "`set_len` expects `Set<T>`");
                }
                Some(Ty::I64)
            }
            "set_to_list" => {
                if !check_arity(self, 1) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let elem_ty = match self.check_expr(&args[0], None) {
                    Ty::Set(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::Set(Box::new(Ty::Unknown)), &other, args[0].span, "`set_to_list` expects `Set<T>`");
                        Ty::Unknown
                    }
                };
                Some(Ty::List(Box::new(elem_ty)))
            }
            "set_union" | "set_intersect" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Set(Box::new(Ty::Unknown)));
                }
                let et1 = match self.check_expr(&args[0], expected) {
                    Ty::Set(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::Set(Box::new(Ty::Unknown)), &other, args[0].span, &format!("`{fn_name}` expects `Set<T>`"));
                        Ty::Unknown
                    }
                };
                let exp_set = Ty::Set(Box::new(et1.clone()));
                let s2 = self.check_expr(&args[1], Some(&exp_set));
                self.expect_type(&exp_set, &s2, args[1].span, &format!("`{fn_name}` arg 2 expects `Set<{et1}>`"));
                Some(exp_set)
            }
            "map_new" => {
                check_arity(self, 0);
                let ty = match expected {
                    Some(Ty::Map(k, v)) => Ty::Map(k.clone(), v.clone()),
                    _ => Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)),
                };
                Some(ty)
            }
            "map_set" => {
                if !check_arity(self, 3) {
                    return Some(Ty::Unit);
                }
                let map_ty = self.check_expr(&args[0], None);
                let (kt, vt) = match map_ty {
                    Ty::Map(k, v) => (*k, *v),
                    Ty::Unknown => (Ty::Unknown, Ty::Unknown),
                    other => {
                        self.expect_type(&Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)), &other, args[0].span, "`map_set` expects `Map<K, V>`");
                        (Ty::Unknown, Ty::Unknown)
                    }
                };
                let ak = self.check_expr(&args[1], Some(&kt));
                let av = self.check_expr(&args[2], Some(&vt));
                self.expect_type(&kt, &ak, args[1].span, "`map_set` key type mismatch");
                self.expect_type(&vt, &av, args[2].span, "`map_set` value type mismatch");
                Some(Ty::Unit)
            }
            "map_get" | "map_remove" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Option(Box::new(Ty::Unknown)));
                }
                let map_ty = self.check_expr(&args[0], None);
                let (kt, vt) = match map_ty {
                    Ty::Map(k, v) => (*k, *v),
                    Ty::Unknown => (Ty::Unknown, Ty::Unknown),
                    other => {
                        self.expect_type(&Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)), &other, args[0].span, &format!("`{fn_name}` expects `Map<K, V>`"));
                        (Ty::Unknown, Ty::Unknown)
                    }
                };
                let ak = self.check_expr(&args[1], Some(&kt));
                self.expect_type(&kt, &ak, args[1].span, &format!("`{fn_name}` key type mismatch"));
                Some(Ty::Option(Box::new(vt)))
            }
            "map_has" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Bool);
                }
                let map_ty = self.check_expr(&args[0], None);
                let kt = match map_ty {
                    Ty::Map(k, _) => *k,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)), &other, args[0].span, "`map_has` expects `Map<K, V>`");
                        Ty::Unknown
                    }
                };
                let ak = self.check_expr(&args[1], Some(&kt));
                self.expect_type(&kt, &ak, args[1].span, "`map_has` key type mismatch");
                Some(Ty::Bool)
            }
            "map_len" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let map_ty = self.check_expr(&args[0], None);
                if !matches!(map_ty, Ty::Map(_, _) | Ty::Unknown) {
                    self.expect_type(&Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)), &map_ty, args[0].span, "`map_len` expects `Map<K, V>`");
                }
                Some(Ty::I64)
            }
            "rc_new" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Rc(Box::new(Ty::Unknown)));
                }
                let exp_inner = match expected {
                    Some(Ty::Rc(t)) => Some(t.as_ref()),
                    _ => None,
                };
                let inner_ty = self.check_expr(&args[0], exp_inner);
                Some(Ty::Rc(Box::new(inner_ty)))
            }
            "rc_clone" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Rc(Box::new(Ty::Unknown)));
                }
                let rc_ty = self.check_expr(&args[0], expected);
                match rc_ty {
                    Ty::Rc(t) => Some(Ty::Rc(t)),
                    Ty::Unknown => Some(Ty::Rc(Box::new(Ty::Unknown))),
                    other => {
                        self.expect_type(&Ty::Rc(Box::new(Ty::Unknown)), &other, args[0].span, "`rc_clone` expects `Rc<T>`");
                        Some(Ty::Rc(Box::new(Ty::Unknown)))
                    }
                }
            }
            "rc_get" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Unknown);
                }
                let rc_ty = self.check_expr(&args[0], None);
                match rc_ty {
                    Ty::Rc(t) => Some(*t),
                    Ty::Unknown => Some(Ty::Unknown),
                    other => {
                        self.expect_type(&Ty::Rc(Box::new(Ty::Unknown)), &other, args[0].span, "`rc_get` expects `Rc<T>`");
                        Some(Ty::Unknown)
                    }
                }
            }
            "rc_count" | "rc_drop" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let rc_ty = self.check_expr(&args[0], None);
                if !matches!(rc_ty, Ty::Rc(_) | Ty::Unknown) {
                    self.expect_type(&Ty::Rc(Box::new(Ty::Unknown)), &rc_ty, args[0].span, &format!("`{fn_name}` expects `Rc<T>`"));
                }
                Some(Ty::I64)
            }
            "list_map" => {
                if !check_arity(self, 2) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_map` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let exp_ret = match expected {
                    Some(Ty::List(t)) => t.as_ref().clone(),
                    _ => Ty::Unknown,
                };
                let exp_fn = Ty::Fn {
                    params: vec![elem_ty.clone()],
                    ret: Box::new(exp_ret),
                    effects: self.current_effects.clone(),
                };
                let fn_ty = self.check_expr(&args[1], Some(&exp_fn));
                let out_ty = match fn_ty {
                    Ty::Fn { params, ret, effects } => {
                        self.check_effect_subset(&effects, span, "list_map closure");
                        if params.len() != 1 {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                args[1].span,
                                format!("`list_map` callback expects 1 parameter, found {}", params.len()),
                            ));
                        } else {
                            self.expect_type(&params[0], &elem_ty, args[1].span, "`list_map` callback parameter type mismatch");
                        }
                        *ret
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&exp_fn, &other, args[1].span, "`list_map` expects callback function");
                        Ty::Unknown
                    }
                };
                Some(Ty::List(Box::new(out_ty)))
            }
            "list_filter" => {
                if !check_arity(self, 2) {
                    return Some(Ty::List(Box::new(Ty::Unknown)));
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_filter` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let exp_fn = Ty::Fn {
                    params: vec![elem_ty.clone()],
                    ret: Box::new(Ty::Bool),
                    effects: self.current_effects.clone(),
                };
                let fn_ty = self.check_expr(&args[1], Some(&exp_fn));
                if let Ty::Fn { params, ret, effects } = fn_ty {
                    self.check_effect_subset(&effects, span, "list_filter closure");
                    if params.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            args[1].span,
                            format!("`list_filter` predicate expects 1 parameter, found {}", params.len()),
                        ));
                    } else {
                        self.expect_type(&params[0], &elem_ty, args[1].span, "`list_filter` predicate parameter type mismatch");
                    }
                    self.expect_type(&Ty::Bool, &ret, args[1].span, "`list_filter` predicate must return `bool`");
                } else if fn_ty != Ty::Unknown {
                    self.expect_type(&exp_fn, &fn_ty, args[1].span, "`list_filter` expects predicate function");
                }
                Some(Ty::List(Box::new(elem_ty)))
            }
            "list_fold" => {
                if !check_arity(self, 3) {
                    return Some(Ty::Unknown);
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(&Ty::List(Box::new(Ty::Unknown)), &other, args[0].span, "`list_fold` expects `List<T>`");
                        Ty::Unknown
                    }
                };
                let init_ty = self.check_expr(&args[1], expected);
                let exp_fn = Ty::Fn {
                    params: vec![init_ty.clone(), elem_ty.clone()],
                    ret: Box::new(init_ty.clone()),
                    effects: self.current_effects.clone(),
                };
                let fn_ty = self.check_expr(&args[2], Some(&exp_fn));
                if let Ty::Fn { params, ret, effects } = fn_ty {
                    self.check_effect_subset(&effects, span, "list_fold closure");
                    if params.len() != 2 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            args[2].span,
                            format!("`list_fold` folder expects 2 parameters, found {}", params.len()),
                        ));
                    } else {
                        self.expect_type(&params[0], &init_ty, args[2].span, "`list_fold` accumulator type mismatch");
                        self.expect_type(&params[1], &elem_ty, args[2].span, "`list_fold` element type mismatch");
                    }
                    self.expect_type(&init_ty, &ret, args[2].span, "`list_fold` return type mismatch");
                    Some(*ret)
                } else {
                    if fn_ty != Ty::Unknown {
                        self.expect_type(&exp_fn, &fn_ty, args[2].span, "`list_fold` expects folder function");
                    }
                    Some(init_ty)
                }
            }
            "list_find" | "list_any" | "list_all" => {
                let is_find = fn_name == "list_find";
                if !check_arity(self, 2) {
                    return Some(if is_find {
                        Ty::Option(Box::new(Ty::Unknown))
                    } else {
                        Ty::Bool
                    });
                }
                let list_ty = self.check_expr(&args[0], None);
                let elem_ty = match list_ty {
                    Ty::List(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(
                            &Ty::List(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            &format!("`{fn_name}` expects `List<T>`"),
                        );
                        Ty::Unknown
                    }
                };
                let exp_fn = Ty::Fn {
                    params: vec![elem_ty.clone()],
                    ret: Box::new(Ty::Bool),
                    effects: self.current_effects.clone(),
                };
                let fn_ty = self.check_expr(&args[1], Some(&exp_fn));
                if let Ty::Fn { params, ret, effects } = fn_ty {
                    self.check_effect_subset(&effects, span, &format!("{fn_name} predicate"));
                    if params.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E0203",
                            DiagnosticCategory::TypeError,
                            &self.file,
                            args[1].span,
                            format!("`{fn_name}` predicate expects 1 parameter, found {}", params.len()),
                        ));
                    } else {
                        self.expect_type(
                            &params[0],
                            &elem_ty,
                            args[1].span,
                            &format!("`{fn_name}` predicate parameter type mismatch"),
                        );
                    }
                    self.expect_type(
                        &Ty::Bool,
                        &ret,
                        args[1].span,
                        &format!("`{fn_name}` predicate must return `bool`"),
                    );
                } else if fn_ty != Ty::Unknown {
                    self.expect_type(
                        &exp_fn,
                        &fn_ty,
                        args[1].span,
                        &format!("`{fn_name}` expects predicate function"),
                    );
                }
                Some(if is_find {
                    Ty::Option(Box::new(elem_ty))
                } else {
                    Ty::Bool
                })
            }
            "chan_new" => {
                check_arity(self, 0);
                let ty = match expected {
                    Some(Ty::Channel(t)) => Ty::Channel(t.clone()),
                    _ => Ty::Channel(Box::new(Ty::Unknown)),
                };
                Some(ty)
            }
            "chan_send" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Bool);
                }
                let ch_ty = self.check_expr(&args[0], None);
                let elem_ty = match ch_ty {
                    Ty::Channel(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(
                            &Ty::Channel(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            "`chan_send` expects `Channel<T>`",
                        );
                        Ty::Unknown
                    }
                };
                let val_ty = self.check_expr(&args[1], Some(&elem_ty));
                self.expect_type(&elem_ty, &val_ty, args[1].span, "`chan_send` value type mismatch");
                Some(Ty::Bool)
            }
            "chan_recv" | "chan_try_recv" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Option(Box::new(Ty::Unknown)));
                }
                let ch_ty = self.check_expr(&args[0], None);
                let elem_ty = match ch_ty {
                    Ty::Channel(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(
                            &Ty::Channel(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            &format!("`{fn_name}` expects `Channel<T>`"),
                        );
                        Ty::Unknown
                    }
                };
                Some(Ty::Option(Box::new(elem_ty)))
            }
            "chan_len" => {
                if !check_arity(self, 1) {
                    return Some(Ty::I64);
                }
                let ch_ty = self.check_expr(&args[0], None);
                if !matches!(ch_ty, Ty::Channel(_) | Ty::Unknown) {
                    self.expect_type(
                        &Ty::Channel(Box::new(Ty::Unknown)),
                        &ch_ty,
                        args[0].span,
                        "`chan_len` expects `Channel<T>`",
                    );
                }
                Some(Ty::I64)
            }
            "chan_close" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Unit);
                }
                let ch_ty = self.check_expr(&args[0], None);
                if !matches!(ch_ty, Ty::Channel(_) | Ty::Unknown) {
                    self.expect_type(
                        &Ty::Channel(Box::new(Ty::Unknown)),
                        &ch_ty,
                        args[0].span,
                        "`chan_close` expects `Channel<T>`",
                    );
                }
                Some(Ty::Unit)
            }
            "chan_is_closed" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Bool);
                }
                let ch_ty = self.check_expr(&args[0], None);
                if !matches!(ch_ty, Ty::Channel(_) | Ty::Unknown) {
                    self.expect_type(
                        &Ty::Channel(Box::new(Ty::Unknown)),
                        &ch_ty,
                        args[0].span,
                        "`chan_is_closed` expects `Channel<T>`",
                    );
                }
                Some(Ty::Bool)
            }
            "spawn" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Task(Box::new(Ty::Unknown)));
                }
                let exp_ret = match expected {
                    Some(Ty::Task(t)) => t.as_ref().clone(),
                    _ => Ty::Unknown,
                };
                let exp_fn = Ty::Fn {
                    params: vec![],
                    ret: Box::new(exp_ret),
                    effects: self.current_effects.clone(),
                };
                let fn_ty = self.check_expr(&args[0], Some(&exp_fn));
                match fn_ty {
                    Ty::Fn { params, ret, effects } => {
                        self.check_effect_subset(&effects, span, "spawn closure");
                        if !params.is_empty() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                args[0].span,
                                format!("`spawn` closure expects 0 parameters, found {}", params.len()),
                            ));
                        }
                        if let Some(caps) = self.closure_captures.get(&(args[0].span.start, args[0].span.end)).cloned() {
                            for (cap_name, cap_ty) in caps {
                                if !self.is_send_ty(&cap_ty, &mut HashSet::new()) {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E0405",
                                        DiagnosticCategory::TypeError,
                                        &self.file,
                                        args[0].span,
                                        format!("cannot capture non-Send value `{cap_name}` of type `{cap_ty}` in `spawn` closure"),
                                    ));
                                }
                            }
                        }
                        Some(Ty::Task(ret))
                    }
                    Ty::Unknown => Some(Ty::Task(Box::new(Ty::Unknown))),
                    other => {
                        self.expect_type(&exp_fn, &other, args[0].span, "`spawn` expects `fn() -> T`");
                        Some(Ty::Task(Box::new(Ty::Unknown)))
                    }
                }
            }
            "join" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Unknown);
                }
                let t_ty = self.check_expr(&args[0], None);
                match t_ty {
                    Ty::Task(inner) => Some(*inner),
                    Ty::Unknown => Some(Ty::Unknown),
                    other => {
                        self.expect_type(
                            &Ty::Task(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            "`join` expects `Task<T>`",
                        );
                        Some(Ty::Unknown)
                    }
                }
            }
            "task_is_done" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Bool);
                }
                let t_ty = self.check_expr(&args[0], None);
                if !matches!(t_ty, Ty::Task(_) | Ty::Unknown) {
                    self.expect_type(
                        &Ty::Task(Box::new(Ty::Unknown)),
                        &t_ty,
                        args[0].span,
                        "`task_is_done` expects `Task<T>`",
                    );
                }
                Some(Ty::Bool)
            }
            "block_on" => {
                if !check_arity(self, 1) {
                    return Some(Ty::Unknown);
                }
                let exp_fut = expected.map(|e| Ty::Future(Box::new(e.clone())));
                let fty = self.check_expr(&args[0], exp_fut.as_ref());
                match fty {
                    Ty::Future(inner) => Some(*inner),
                    Ty::Unknown => Some(Ty::Unknown),
                    other => {
                        self.expect_type(
                            &Ty::Future(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            "`block_on` expects `Future<T>`",
                        );
                        Some(Ty::Unknown)
                    }
                }
            }
            "async_join" => {
                if !check_arity(self, 2) {
                    return Some(Ty::Tuple(vec![Ty::Unknown, Ty::Unknown]));
                }
                let t1 = match self.check_expr(&args[0], None) {
                    Ty::Future(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(
                            &Ty::Future(Box::new(Ty::Unknown)),
                            &other,
                            args[0].span,
                            "`async_join` arg 1 expects `Future<A>`",
                        );
                        Ty::Unknown
                    }
                };
                let t2 = match self.check_expr(&args[1], None) {
                    Ty::Future(t) => *t,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.expect_type(
                            &Ty::Future(Box::new(Ty::Unknown)),
                            &other,
                            args[1].span,
                            "`async_join` arg 2 expects `Future<B>`",
                        );
                        Ty::Unknown
                    }
                };
                Some(Ty::Tuple(vec![t1, t2]))
            }
            _ => None,
        }
    }

    fn types_compatible(expected: &Ty, found: &Ty) -> bool {
        if *expected == Ty::Unknown || *found == Ty::Unknown || expected == found {
            return true;
        }
        match (expected, found) {
            (Ty::Option(a), Ty::Option(b)) => Self::types_compatible(a, b),
            (Ty::Result(ok_a, err_a), Ty::Result(ok_b, err_b)) => {
                Self::types_compatible(ok_a, ok_b) && Self::types_compatible(err_a, err_b)
            }
            (Ty::List(a), Ty::List(b)) => Self::types_compatible(a, b),
            (Ty::Map(ka, va), Ty::Map(kb, vb)) => {
                Self::types_compatible(ka, kb) && Self::types_compatible(va, vb)
            }
            (Ty::Set(a), Ty::Set(b)) => Self::types_compatible(a, b),
            (Ty::Rc(a), Ty::Rc(b)) => Self::types_compatible(a, b),
            (Ty::Channel(a), Ty::Channel(b)) => Self::types_compatible(a, b),
            (Ty::Task(a), Ty::Task(b)) => Self::types_compatible(a, b),
            (Ty::Future(a), Ty::Future(b)) => Self::types_compatible(a, b),
            (Ty::Array(a, na), Ty::Array(b, nb)) => na == nb && Self::types_compatible(a, b),
            (Ty::Slice(a), Ty::Slice(b)) => Self::types_compatible(a, b),
            (Ty::DynTrait(ta), Ty::DynTrait(tb)) => ta == tb,
            (
                Ty::AssocType { base: ba, name: na },
                Ty::AssocType { base: bb, name: nb },
            ) => na == nb && (Self::types_compatible(ba, bb) || matches!(ba.as_ref(), Ty::TypeParam(_)) || matches!(bb.as_ref(), Ty::TypeParam(_))),
            (Ty::AssocType { .. }, _) | (_, Ty::AssocType { .. }) => true,
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| Self::types_compatible(x, y))
            }
            (
                Ty::Fn {
                    params: pa,
                    ret: ra,
                    effects: ea,
                },
                Ty::Fn {
                    params: pb,
                    ret: rb,
                    effects: eb,
                },
            ) => {
                pa.len() == pb.len()
                    && pa.iter().zip(pb.iter()).all(|(a, b)| Self::types_compatible(a, b))
                    && Self::types_compatible(ra, rb)
                    && eb.is_subset_of(ea)
            }
            _ => false,
        }
    }

    fn expect_type(&mut self, expected: &Ty, found: &Ty, span: Span, msg: &str) {
        if let Ty::DynTrait(tr) = expected
            && let Some(nom) = Self::nominal_type_name(found)
            && self.trait_impls.contains(&(tr.clone(), nom.clone()))
        {
            self.record_dyn_coercion(span, nom, tr.clone());
            return;
        }
        if !Self::types_compatible(expected, found) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0204",
                    DiagnosticCategory::TypeError,
                    &self.file,
                    span,
                    format!("{msg}: expected `{expected}`, found `{found}`"),
                )
                .with_expected_found(expected.to_string(), found.to_string())
                .with_spec_ref("SKILL.md#types"),
            );
        }
    }

    fn report_unknown_ident(&mut self, name: &str, span: Span) {
        let candidates = self.all_in_scope_names();
        let alts = closest_matches(name, candidates.iter().map(String::as_str), 3);
        self.diagnostics.push(
            Diagnostic::error(
                "E0201",
                DiagnosticCategory::NameResolution,
                &self.file,
                span,
                format!("unknown identifier `{name}`"),
            )
            .with_alternatives(alts),
        );
    }
}

fn ty_to_type_expr(ty: &Ty, span: Span) -> TypeExpr {
    let kind = match ty {
        Ty::I64 => TypeExprKind::Named("i64".into()),
        Ty::U64 => TypeExprKind::Named("u64".into()),
        Ty::F64 => TypeExprKind::Named("f64".into()),
        Ty::Bool => TypeExprKind::Named("bool".into()),
        Ty::Str => TypeExprKind::Named("str".into()),
        Ty::Html => TypeExprKind::Named("Html".into()),
        Ty::Unit => TypeExprKind::Unit,
        Ty::Arena => TypeExprKind::Named("Arena".into()),
        Ty::Buffer => TypeExprKind::Named("Buffer".into()),
        Ty::Struct(n) | Ty::Enum(n) | Ty::TypeParam(n) => TypeExprKind::Named(n.clone()),
        Ty::Option(inner) => TypeExprKind::Generic {
            name: "Option".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Result(ok, err) => TypeExprKind::Generic {
            name: "Result".into(),
            args: vec![ty_to_type_expr(ok, span), ty_to_type_expr(err, span)],
        },
        Ty::List(inner) => TypeExprKind::Generic {
            name: "List".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Map(k, v) => TypeExprKind::Generic {
            name: "Map".into(),
            args: vec![ty_to_type_expr(k, span), ty_to_type_expr(v, span)],
        },
        Ty::Set(inner) => TypeExprKind::Generic {
            name: "Set".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Rc(inner) => TypeExprKind::Generic {
            name: "Rc".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Channel(inner) => TypeExprKind::Generic {
            name: "Channel".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Task(inner) => TypeExprKind::Generic {
            name: "Task".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::Future(inner) => TypeExprKind::Generic {
            name: "Future".into(),
            args: vec![ty_to_type_expr(inner, span)],
        },
        Ty::DynTrait(tr) => TypeExprKind::DynTrait(tr.clone()),
        Ty::Array(elem, len) => TypeExprKind::Array {
            elem: Box::new(ty_to_type_expr(elem, span)),
            len: *len,
        },
        Ty::Slice(elem) => TypeExprKind::Slice(Box::new(ty_to_type_expr(elem, span))),
        Ty::AssocType { base, name } => TypeExprKind::AssocType {
            base: base.to_string(),
            name: name.clone(),
        },
        Ty::Tuple(elems) => TypeExprKind::Tuple(elems.iter().map(|e| ty_to_type_expr(e, span)).collect()),
        Ty::Fn {
            params,
            ret,
            effects,
        } => TypeExprKind::Fn {
            params: params.iter().map(|p| ty_to_type_expr(p, span)).collect(),
            ret: Box::new(ty_to_type_expr(ret, span)),
            effects: effects.clone(),
        },
        Ty::Range | Ty::Unknown => TypeExprKind::Named("i64".into()),
    };
    TypeExpr { kind, span }
}

fn subst_type_expr(te: &TypeExpr, map: &HashMap<String, TypeExpr>) -> TypeExpr {
    match &te.kind {
        TypeExprKind::Named(n) => {
            if let Some(rep) = map.get(n) {
                TypeExpr {
                    kind: rep.kind.clone(),
                    span: te.span,
                }
            } else {
                te.clone()
            }
        }
        TypeExprKind::Generic { name, args } => TypeExpr {
            kind: TypeExprKind::Generic {
                name: name.clone(),
                args: args.iter().map(|a| subst_type_expr(a, map)).collect(),
            },
            span: te.span,
        },
        TypeExprKind::Fn {
            params,
            ret,
            effects,
        } => TypeExpr {
            kind: TypeExprKind::Fn {
                params: params.iter().map(|p| subst_type_expr(p, map)).collect(),
                ret: Box::new(subst_type_expr(ret, map)),
                effects: effects.clone(),
            },
            span: te.span,
        },
        TypeExprKind::Tuple(elems) => TypeExpr {
            kind: TypeExprKind::Tuple(elems.iter().map(|e| subst_type_expr(e, map)).collect()),
            span: te.span,
        },
        TypeExprKind::DynTrait(_) | TypeExprKind::Unit => te.clone(),
        TypeExprKind::AssocType { base, name } => {
            if let Some(rep) = map.get(base)
                && let TypeExprKind::Named(new_base) = &rep.kind
            {
                TypeExpr {
                    kind: TypeExprKind::AssocType {
                        base: new_base.clone(),
                        name: name.clone(),
                    },
                    span: te.span,
                }
            } else {
                te.clone()
            }
        }
        TypeExprKind::Array { elem, len } => TypeExpr {
            kind: TypeExprKind::Array {
                elem: Box::new(subst_type_expr(elem, map)),
                len: *len,
            },
            span: te.span,
        },
        TypeExprKind::Slice(elem) => TypeExpr {
            kind: TypeExprKind::Slice(Box::new(subst_type_expr(elem, map))),
            span: te.span,
        },
    }
}

fn subst_block(block: &Block, map: &HashMap<String, TypeExpr>) -> Block {
    Block {
        stmts: block
            .stmts
            .iter()
            .map(|s| Stmt {
                kind: match &s.kind {
                    StmtKind::Let {
                        is_mut,
                        name,
                        ty,
                        value,
                    } => StmtKind::Let {
                        is_mut: *is_mut,
                        name: name.clone(),
                        ty: ty.as_ref().map(|t| subst_type_expr(t, map)),
                        value: subst_expr(value, map),
                    },
                    StmtKind::LetTuple {
                        bindings,
                        ty,
                        value,
                    } => StmtKind::LetTuple {
                        bindings: bindings.clone(),
                        ty: ty.as_ref().map(|t| subst_type_expr(t, map)),
                        value: subst_expr(value, map),
                    },
                    StmtKind::Assign { target, value } => StmtKind::Assign {
                        target: subst_expr(target, map),
                        value: subst_expr(value, map),
                    },
                    StmtKind::Return(e) => {
                        StmtKind::Return(e.as_ref().map(|x| subst_expr(x, map)))
                    }
                    StmtKind::For { var, iter, body } => StmtKind::For {
                        var: var.clone(),
                        iter: subst_expr(iter, map),
                        body: subst_block(body, map),
                    },
                    StmtKind::While { cond, body } => StmtKind::While {
                        cond: subst_expr(cond, map),
                        body: subst_block(body, map),
                    },
                    StmtKind::WhileLet {
                        pattern,
                        value,
                        body,
                    } => StmtKind::WhileLet {
                        pattern: pattern.clone(),
                        value: subst_expr(value, map),
                        body: subst_block(body, map),
                    },
                    StmtKind::Break => StmtKind::Break,
                    StmtKind::Continue => StmtKind::Continue,
                    StmtKind::Assert { cond, message } => StmtKind::Assert {
                        cond: subst_expr(cond, map),
                        message: message.clone(),
                    },
                    StmtKind::Expr(e) => StmtKind::Expr(subst_expr(e, map)),
                },
                span: s.span,
            })
            .collect(),
        tail_expr: block.tail_expr.as_ref().map(|e| Box::new(subst_expr(e, map))),
        span: block.span,
    }
}

fn subst_expr(expr: &Expr, map: &HashMap<String, TypeExpr>) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr(left, map)),
            right: Box::new(subst_expr(right, map)),
        },
        ExprKind::Unary { op, operand } => ExprKind::Unary {
            op: *op,
            operand: Box::new(subst_expr(operand, map)),
        },
        ExprKind::Call {
            callee,
            type_args,
            args,
            arg_names,
        } => ExprKind::Call {
            callee: Box::new(subst_expr(callee, map)),
            type_args: type_args.iter().map(|t| subst_type_expr(t, map)).collect(),
            args: args.iter().map(|a| subst_expr(a, map)).collect(),
            arg_names: arg_names.clone(),
        },
        ExprKind::Closure { params, ret, body } => ExprKind::Closure {
            params: params
                .iter()
                .map(|(n, t)| (n.clone(), t.as_ref().map(|x| subst_type_expr(x, map))))
                .collect(),
            ret: ret.as_ref().map(|r| subst_type_expr(r, map)),
            body: Box::new(subst_expr(body, map)),
        },
        ExprKind::Field { target, field } => ExprKind::Field {
            target: Box::new(subst_expr(target, map)),
            field: field.clone(),
        },
        ExprKind::TupleLit(items) => {
            ExprKind::TupleLit(items.iter().map(|i| subst_expr(i, map)).collect())
        }
        ExprKind::TupleIndex { target, index } => ExprKind::TupleIndex {
            target: Box::new(subst_expr(target, map)),
            index: *index,
        },
        ExprKind::Index { target, index } => ExprKind::Index {
            target: Box::new(subst_expr(target, map)),
            index: Box::new(subst_expr(index, map)),
        },
        ExprKind::StructLit {
            name,
            type_args,
            fields,
        } => ExprKind::StructLit {
            name: name.clone(),
            type_args: type_args.iter().map(|t| subst_type_expr(t, map)).collect(),
            fields: fields
                .iter()
                .map(|(n, e)| (n.clone(), subst_expr(e, map)))
                .collect(),
        },
        ExprKind::EnumLit {
            enum_name,
            type_args,
            variant,
            args,
        } => ExprKind::EnumLit {
            enum_name: enum_name.clone(),
            type_args: type_args.iter().map(|t| subst_type_expr(t, map)).collect(),
            variant: variant.clone(),
            args: args.iter().map(|a| subst_expr(a, map)).collect(),
        },
        ExprKind::Ok(x) => ExprKind::Ok(Box::new(subst_expr(x, map))),
        ExprKind::Err(x) => ExprKind::Err(Box::new(subst_expr(x, map))),
        ExprKind::Some(x) => ExprKind::Some(Box::new(subst_expr(x, map))),
        ExprKind::Try(x) => ExprKind::Try(Box::new(subst_expr(x, map))),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => ExprKind::If {
            cond: Box::new(subst_expr(cond, map)),
            then_branch: subst_block(then_branch, map),
            else_branch: else_branch.as_ref().map(|e| Box::new(subst_expr(e, map))),
        },
        ExprKind::IfLet {
            pattern,
            value,
            then_branch,
            else_branch,
        } => ExprKind::IfLet {
            pattern: pattern.clone(),
            value: Box::new(subst_expr(value, map)),
            then_branch: subst_block(then_branch, map),
            else_branch: else_branch.as_ref().map(|e| Box::new(subst_expr(e, map))),
        },
        ExprKind::Match { scrutinee, arms } => ExprKind::Match {
            scrutinee: Box::new(subst_expr(scrutinee, map)),
            arms: arms
                .iter()
                .map(|a| MatchArm {
                    pattern: a.pattern.clone(),
                    guard: a.guard.as_ref().map(|g| subst_expr(g, map)),
                    body: subst_expr(&a.body, map),
                    span: a.span,
                })
                .collect(),
        },
        ExprKind::Block(b) => ExprKind::Block(subst_block(b, map)),
        ExprKind::Range {
            start,
            end,
            inclusive,
        } => ExprKind::Range {
            start: Box::new(subst_expr(start, map)),
            end: Box::new(subst_expr(end, map)),
            inclusive: *inclusive,
        },
        ExprKind::ListLit(items) => {
            ExprKind::ListLit(items.iter().map(|i| subst_expr(i, map)).collect())
        }
        ExprKind::ArrayRepeat { value, len } => ExprKind::ArrayRepeat {
            value: Box::new(subst_expr(value, map)),
            len: *len,
        },
        ExprKind::Await(inner) => ExprKind::Await(Box::new(subst_expr(inner, map))),
        ExprKind::FormatStr(parts) => ExprKind::FormatStr(
            parts
                .iter()
                .map(|p| match p {
                    FormatPart::Literal(s) => FormatPart::Literal(s.clone()),
                    FormatPart::Expr(e) => FormatPart::Expr(subst_expr(e, map)),
                    FormatPart::FormattedExpr(e, spec) => {
                        FormatPart::FormattedExpr(subst_expr(e, map), spec.clone())
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    };
    Expr {
        kind,
        span: expr.span,
    }
}

fn subst_fn_decl(f: &FnDecl, new_name: &str, map: &HashMap<String, TypeExpr>) -> FnDecl {
    FnDecl {
        attrs: f.attrs.clone(),
        is_pub: f.is_pub,
        is_async: f.is_async,
        name: new_name.to_string(),
        type_params: Vec::new(),
        type_param_bounds: Vec::new(),
        params: f
            .params
            .iter()
            .map(|p| Param {
                name: p.name.clone(),
                ty: subst_type_expr(&p.ty, map),
                default: p.default.as_ref().map(|d| subst_expr(d, map)),
                span: p.span,
            })
            .collect(),
        return_type: f.return_type.as_ref().map(|t| subst_type_expr(t, map)),
        effects: f.effects.clone(),
        effects_explicit: f.effects_explicit,
        contracts: f
            .contracts
            .iter()
            .map(|c| match c {
                Contract::Requires { expr, span } => Contract::Requires {
                    expr: subst_expr(expr, map),
                    span: *span,
                },
                Contract::Ensures {
                    binding,
                    expr,
                    span,
                } => Contract::Ensures {
                    binding: binding.clone(),
                    expr: subst_expr(expr, map),
                    span: *span,
                },
            })
            .collect(),
        body: subst_block(&f.body, map),
        span: f.span,
        sig_span: f.sig_span,
    }
}

fn unify_type_expr(pattern: &TypeExpr, actual: &Ty, out: &mut HashMap<String, Ty>) {
    if *actual == Ty::Unknown {
        return;
    }
    match &pattern.kind {
        TypeExprKind::Named(name) => {
            if !matches!(
                name.as_str(),
                "i8" | "i16"
                    | "i32"
                    | "i64"
                    | "int"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "f32"
                    | "f64"
                    | "float"
                    | "bool"
                    | "str"
                    | "Html"
                    | "unit"
                    | "Arena"
                    | "Buffer"
                    | "Self"
            ) {
                out.entry(name.clone()).or_insert_with(|| actual.clone());
            }
        }
        TypeExprKind::Generic { name, args } => match (name.as_str(), actual) {
            ("Option", Ty::Option(inner)) if args.len() == 1 => {
                unify_type_expr(&args[0], inner, out);
            }
            ("List", Ty::List(inner)) if args.len() == 1 => {
                unify_type_expr(&args[0], inner, out);
            }
            ("Rc", Ty::Rc(inner)) if args.len() == 1 => {
                unify_type_expr(&args[0], inner, out);
            }
            ("Result", Ty::Result(ok, err)) if args.len() == 2 => {
                unify_type_expr(&args[0], ok, out);
                unify_type_expr(&args[1], err, out);
            }
            ("Map", Ty::Map(k, v)) if args.len() == 2 => {
                unify_type_expr(&args[0], k, out);
                unify_type_expr(&args[1], v, out);
            }
            ("Set", Ty::Set(inner)) if args.len() == 1 => {
                unify_type_expr(&args[0], inner, out);
            }
            (base, Ty::Struct(s)) | (base, Ty::Enum(s)) => {
                if let Some(rest) = s.strip_prefix(&format!("{base}__")) {
                    let segs: Vec<&str> = rest.split("__").collect();
                    if segs.len() == args.len() {
                        for (a, seg) in args.iter().zip(segs.iter()) {
                            let seg_ty = match *seg {
                                "i64" => Some(Ty::I64),
                                "u64" => Some(Ty::U64),
                                "f64" => Some(Ty::F64),
                                "bool" => Some(Ty::Bool),
                                "str" => Some(Ty::Str),
                                "Html" => Some(Ty::Html),
                                "unit" => Some(Ty::Unit),
                                "Arena" => Some(Ty::Arena),
                                "Buffer" => Some(Ty::Buffer),
                                _ => None,
                            };
                            if let Some(st) = seg_ty {
                                unify_type_expr(a, &st, out);
                            }
                        }
                    }
                }
            }
            _ => {}
        },
        TypeExprKind::Fn {
            params,
            ret,
            ..
        } => {
            if let Ty::Fn {
                params: ap,
                ret: ar,
                ..
            } = actual
            {
                for (p, a) in params.iter().zip(ap.iter()) {
                    unify_type_expr(p, a, out);
                }
                unify_type_expr(ret, ar, out);
            }
        }
        TypeExprKind::Unit => {}
        TypeExprKind::Tuple(elems) => {
            if let Ty::Tuple(ae) = actual {
                for (p, a) in elems.iter().zip(ae.iter()) {
                    unify_type_expr(p, a, out);
                }
            }
        }
        TypeExprKind::Array { elem, .. } => {
            if let Ty::Array(ae, _) = actual {
                unify_type_expr(elem, ae, out);
            }
        }
        TypeExprKind::Slice(elem) => {
            if let Ty::Slice(ae) = actual {
                unify_type_expr(elem, ae, out);
            }
        }
        TypeExprKind::DynTrait(_) | TypeExprKind::AssocType { .. } => {}
    }
}
