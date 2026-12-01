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
    Map(Box<Ty>, Box<Ty>),
    Rc(Box<Ty>),
    Arena,
    Buffer,
    Range,
    Unknown,
}

impl Ty {
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::I64 | Ty::U64)
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::I64 | Ty::U64 | Ty::F64)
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
            Ty::Struct(n) | Ty::Enum(n) => write!(f, "{n}"),
            Ty::Option(t) => write!(f, "Option<{t}>"),
            Ty::Result(ok, err) => write!(f, "Result<{ok}, {err}>"),
            Ty::List(t) => write!(f, "List<{t}>"),
            Ty::Map(k, v) => write!(f, "Map<{k}, {v}>"),
            Ty::Rc(t) => write!(f, "Rc<{t}>"),
            Ty::Arena => write!(f, "Arena"),
            Ty::Buffer => write!(f, "Buffer"),
            Ty::Range => write!(f, "Range"),
            Ty::Unknown => write!(f, "<unknown>"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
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

/// Output of type + effect + contract checking.
#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub structs: HashMap<String, StructDef>,
    pub enums: HashMap<String, EnumDef>,
    pub functions: HashMap<String, FnSig>,
    pub hot_reload_structs: HashSet<String>,
    /// Resolved expression types keyed by `(span.start, span.end)`.
    pub expr_types: HashMap<(usize, usize), Ty>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check(program: &Program, source: &str, file: &str) -> CheckedProgram {
    let mut checker = Checker::new(source, file);
    checker.check_program(program);
    CheckedProgram {
        structs: checker.structs,
        enums: checker.enums,
        functions: checker.functions,
        hot_reload_structs: checker.hot_reload_structs,
        expr_types: checker.expr_types,
        diagnostics: checker.diagnostics,
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Ty,
    is_mut: bool,
    decl_line: usize,
}

struct Checker<'a> {
    source: &'a str,
    file: String,
    type_aliases: HashMap<String, Ty>,
    structs: HashMap<String, StructDef>,
    enums: HashMap<String, EnumDef>,
    functions: HashMap<String, FnSig>,
    hot_reload_structs: HashSet<String>,
    expr_types: HashMap<(usize, usize), Ty>,
    diagnostics: Vec<Diagnostic>,
    scopes: Vec<HashMap<String, VarInfo>>,
    current_ret: Ty,
    current_effects: EffectSet,
    current_fn_name: String,
    current_fn_sig_line: usize,
    in_contract: bool,
    loop_depth: usize,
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
            hot_reload_structs: HashSet::new(),
            expr_types: HashMap::new(),
            diagnostics: Vec::new(),
            scopes: Vec::new(),
            current_ret: Ty::Unit,
            current_effects: EffectSet::pure(),
            current_fn_name: String::new(),
            current_fn_sig_line: 1,
            in_contract: false,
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

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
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
        // Pass 1: register struct / enum names so mutual references resolve cleanly
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    self.structs.insert(
                        s.name.clone(),
                        StructDef {
                            name: s.name.clone(),
                            fields: Vec::new(),
                        },
                    );
                }
                Item::Enum(e) => {
                    self.enums.insert(
                        e.name.clone(),
                        EnumDef {
                            name: e.name.clone(),
                            variants: Vec::new(),
                        },
                    );
                }
                _ => {}
            }
        }

        // Pass 1b: resolve type aliases
        for item in &program.items {
            if let Item::TypeAlias(ta) = item {
                let target = self.resolve_type(&ta.target);
                self.type_aliases.insert(ta.name.clone(), target);
            }
        }

        // Pass 2: resolve struct fields, enum variants, and function signatures
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    let fields = s
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), self.resolve_type(&f.ty)))
                        .collect();
                    self.structs.insert(
                        s.name.clone(),
                        StructDef {
                            name: s.name.clone(),
                            fields,
                        },
                    );
                }
                Item::Enum(e) => {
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
                Item::Fn(f) => {
                    let params = f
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
                }
                _ => {}
            }
        }

        // Pass 3: check function bodies, contracts, and tests
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if s.attrs.iter().any(|a| a.name == "hot_reload") {
                        self.hot_reload_structs.insert(s.name.clone());
                    }
                }
                Item::Fn(f) => self.check_fn(f),
                Item::Test(t) => self.check_test(t),
                _ => {}
            }
        }

        // Pass 4: validate `@hot_reload` state serializability and pure MVU invariants
        self.check_hot_reload_invariants(program);
    }

    fn is_hot_reload_serializable(&self, ty: &Ty, visited: &mut HashSet<String>) -> bool {
        match ty {
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str | Ty::Html | Ty::Unit => true,
            Ty::Option(t) | Ty::List(t) => self.is_hot_reload_serializable(t, visited),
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
            Ty::Arena | Ty::Buffer | Ty::Rc(_) | Ty::Map(_, _) | Ty::Range => false,
            Ty::Unknown => true,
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
                Item::Fn(f) if f.attrs.iter().any(|a| a.name == "hot_reload") => {
                    if !f.effects.is_pure() {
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
            TypeExprKind::Named(name) => match name.as_str() {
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
                    if let Some(aliased) = self.type_aliases.get(other) {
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
                            "Map".into(),
                            "Rc".into(),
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
                other => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0201",
                        DiagnosticCategory::NameResolution,
                        &self.file,
                        te.span,
                        format!("unknown generic type `{other}`"),
                    ));
                    Ty::Unknown
                }
            },
        }
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let sig = self.functions.get(&f.name).cloned().unwrap();
        self.current_ret = sig.ret.clone();
        self.current_effects = sig.effects.clone();
        self.current_fn_name = f.name.clone();
        self.current_fn_sig_line = f.sig_span.line;

        self.push_scope();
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
                                ty: sig.ret.clone(),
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

        let body_ty = self.check_block(&f.body, Some(&sig.ret));
        if sig.ret != Ty::Unit && !Self::block_always_returns(&f.body) {
            self.expect_type(
                &sig.ret,
                &body_ty,
                f.body.span,
                &format!("return type mismatch in function `{}`", f.name),
            );
        }
        self.pop_scope();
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
            StmtKind::Assign { target, value } => {
                if let ExprKind::Ident(var_name) = &target.kind {
                    if let Some(info) = self.lookup_var(var_name).cloned() {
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
                let found = if let Some(e) = opt_expr {
                    self.check_expr(e, Some(&expected))
                } else {
                    Ty::Unit
                };
                self.expect_type(&expected, &found, stmt.span, "return value type mismatch");
            }
            StmtKind::For { var, iter, body } => {
                let iter_ty = self.check_expr(iter, None);
                let elem_ty = match iter_ty {
                    Ty::Range => Ty::I64,
                    Ty::List(elem) => *elem,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                iter.span,
                                format!(
                                    "`for` loop expects a range (`a..b`) or `List<T>`, found `{other}`"
                                ),
                            )
                            .with_expected_found("Range | List<T>", other.to_string()),
                        );
                        Ty::Unknown
                    }
                };
                self.push_scope();
                self.define_var(
                    var.clone(),
                    VarInfo {
                        ty: elem_ty,
                        is_mut: false,
                        decl_line: stmt.span.line,
                    },
                );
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
            ExprKind::UnitLit => Ty::Unit,
            ExprKind::Ident(name) => {
                if let Some(info) = self.lookup_var(name) {
                    info.ty.clone()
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
            ExprKind::Call { callee, args } => self.check_call(callee, args, expected, expr.span),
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
            ExprKind::StructLit { name, fields } => {
                if let Some(def) = self.structs.get(name).cloned() {
                    let mut provided = HashSet::new();
                    for (fname, fexpr) in fields {
                        provided.insert(fname.as_str());
                        if let Some((_, expected_fty)) = def.fields.iter().find(|(n, _)| n == fname) {
                            let actual = self.check_expr(fexpr, Some(expected_fty));
                            self.expect_type(
                                expected_fty,
                                &actual,
                                fexpr.span,
                                &format!("field `{fname}` of struct `{name}` type mismatch"),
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
                                    format!("unknown field `{fname}` in struct `{name}`"),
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
                                format!("missing field `{req_name}` in struct literal `{name}`"),
                            ));
                        }
                    }
                    Ty::Struct(name.clone())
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
                variant,
                args,
            } => {
                if let Some(def) = self.enums.get(enum_name).cloned() {
                    if let Some((_, field_tys)) = def.variants.iter().find(|(v, _)| v == variant) {
                        if args.len() != field_tys.len() {
                            self.diagnostics.push(Diagnostic::error(
                                "E0203",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                expr.span,
                                format!(
                                    "variant `{enum_name}::{variant}` expects {} argument(s), found {}",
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
                                &format!("argument type mismatch in `{enum_name}::{variant}`"),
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
                                format!("enum `{enum_name}` has no variant `{variant}`"),
                            )
                            .with_alternatives(alts),
                        );
                    }
                    Ty::Enum(enum_name.clone())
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
            ExprKind::Match { scrutinee, arms } => {
                let scr_ty = self.check_expr(scrutinee, None);
                self.check_match_exhaustiveness(&scr_ty, arms, expr.span);
                let mut result_ty: Option<Ty> = expected.cloned();
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern, &scr_ty);
                    let arm_ty = self.check_expr(&arm.body, result_ty.as_ref());
                    self.pop_scope();
                    if let Some(ref exp) = result_ty {
                        self.expect_type(exp, &arm_ty, arm.body.span, "match arm type mismatch");
                    } else if arm_ty != Ty::Unknown {
                        result_ty = Some(arm_ty);
                    }
                }
                result_ty.unwrap_or(Ty::Unit)
            }
            ExprKind::Block(b) => self.check_block(b, expected),
            ExprKind::Range { start, end } => {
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
                let idx_ty = self.check_expr(index, Some(&Ty::I64));
                if !idx_ty.is_int() && idx_ty != Ty::Unknown {
                    self.expect_type(&Ty::I64, &idx_ty, index.span, "index must be an integer");
                }
                match target_ty {
                    Ty::List(elem) => *elem,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0204",
                                DiagnosticCategory::TypeError,
                                &self.file,
                                target.span,
                                format!("cannot index into type `{other}` (expected `List<T>`)"),
                            )
                            .with_expected_found("List<T>", other.to_string()),
                        );
                        Ty::Unknown
                    }
                }
            }
            ExprKind::ListLit(items) => {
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
        };

        self.expr_types.insert((expr.span.start, expr.span.end), ty.clone());
        ty
    }

    fn check_call(&mut self, callee: &Expr, args: &[Expr], expected: Option<&Ty>, span: Span) -> Ty {
        let ExprKind::Ident(fn_name) = &callee.kind else {
            self.diagnostics.push(Diagnostic::error(
                "E0204",
                DiagnosticCategory::TypeError,
                &self.file,
                callee.span,
                "indirect function calls are not supported in IA v0.1",
            ));
            return Ty::Unknown;
        };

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

        // Effect verification!
        if !sig.effects.is_subset_of(&self.current_effects) {
            let missing = sig.effects.missing_from(&self.current_effects);
            let missing_str: Vec<String> = missing.iter().map(ToString::to_string).collect();
            if self.in_contract {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0303",
                        DiagnosticCategory::EffectViolation,
                        &self.file,
                        span,
                        format!(
                            "contract expression must be [pure], cannot call `{fn_name}` which requires {}",
                            sig.effects
                        ),
                    )
                    .with_expected_found("[pure]", sig.effects.to_string())
                    .with_spec_ref("SKILL.md#contracts"),
                );
            } else {
                let sig_line = self.line_text(self.current_fn_sig_line);
                let new_effects = self.current_effects.union(&sig.effects);
                let patched_line = if sig_line.contains('[') {
                    // Replace existing effect bracket
                    if let (Some(l), Some(r)) = (sig_line.find('['), sig_line.find(']')) {
                        format!("{}{}{}", &sig_line[..l], new_effects, &sig_line[r + 1..])
                    } else {
                        sig_line.clone()
                    }
                } else if let Some(brace) = sig_line.rfind('{') {
                    format!("{} {} {}", sig_line[..brace].trim_end(), new_effects, &sig_line[brace..])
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
                            "function `{}` with effects {} cannot call `{fn_name}` which requires {} (missing: {})",
                            self.current_fn_name,
                            self.current_effects,
                            sig.effects,
                            missing_str.join(", ")
                        ),
                    )
                    .with_expected_found(self.current_effects.to_string(), sig.effects.to_string())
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

        // Polymorphic builtins `print` / `println`
        if matches!(fn_name.as_str(), "print" | "println") {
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
                if !matches!(arg_ty, Ty::I64 | Ty::U64 | Ty::F64 | Ty::Bool | Ty::Str | Ty::Html | Ty::Unknown)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        DiagnosticCategory::TypeError,
                        &self.file,
                        args[0].span,
                        format!("`{fn_name}` supports primitives (`i64`, `u64`, `f64`, `bool`, `str`, `Html`), found `{arg_ty}`"),
                    ));
                }
            }
            return Ty::Unit;
        }

        // Polymorphic List<T>, Map<K, V>, and Rc<T> builtins
        if let Some(poly_ret) = self.check_polymorphic_builtin(fn_name, args, expected, span) {
            return poly_ret;
        }

        if args.len() != sig.params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E0203",
                DiagnosticCategory::TypeError,
                &self.file,
                span,
                format!(
                    "function `{fn_name}` expects {} argument(s), found {}",
                    sig.params.len(),
                    args.len()
                ),
            ));
        }

        for (arg, (pname, pty)) in args.iter().zip(sig.params.iter()) {
            let actual = self.check_expr(arg, Some(pty));
            self.expect_type(
                pty,
                &actual,
                arg.span,
                &format!("argument `{pname}` of `{fn_name}` type mismatch"),
            );
        }

        sig.ret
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
            PatternKind::IntLit(_) => {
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
                if let Ty::Enum(expected_enum) = ty {
                    if expected_enum != enum_name {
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
                }
                if let Some(def) = self.enums.get(enum_name).cloned() {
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
        }
    }

    fn check_match_exhaustiveness(&mut self, scr_ty: &Ty, arms: &[MatchArm], span: Span) {
        let has_wildcard = arms
            .iter()
            .any(|a| matches!(a.pattern.kind, PatternKind::Wildcard | PatternKind::Ident(_)));
        if has_wildcard {
            return;
        }
        match scr_ty {
            Ty::Bool => {
                let has_true = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::BoolLit(true)));
                let has_false = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::BoolLit(false)));
                let mut missing = Vec::new();
                if !has_true {
                    missing.push("true");
                }
                if !has_false {
                    missing.push("false");
                }
                if !missing.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0401",
                            DiagnosticCategory::Exhaustiveness,
                            &self.file,
                            span,
                            format!("non-exhaustive `match` on `bool`: missing {}", missing.join(", ")),
                        )
                        .with_spec_ref("SKILL.md#match"),
                    );
                }
            }
            Ty::Option(_) => {
                let has_some = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::Some(_)));
                let has_none = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::None));
                let mut missing = Vec::new();
                if !has_some {
                    missing.push("some(_)");
                }
                if !has_none {
                    missing.push("none");
                }
                if !missing.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0401",
                            DiagnosticCategory::Exhaustiveness,
                            &self.file,
                            span,
                            format!("non-exhaustive `match` on `Option`: missing {}", missing.join(", ")),
                        )
                        .with_spec_ref("SKILL.md#match"),
                    );
                }
            }
            Ty::Result(_, _) => {
                let has_ok = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::Ok(_)));
                let has_err = arms
                    .iter()
                    .any(|a| matches!(a.pattern.kind, PatternKind::Err(_)));
                let mut missing = Vec::new();
                if !has_ok {
                    missing.push("ok(_)");
                }
                if !has_err {
                    missing.push("err(_)");
                }
                if !missing.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0401",
                            DiagnosticCategory::Exhaustiveness,
                            &self.file,
                            span,
                            format!("non-exhaustive `match` on `Result`: missing {}", missing.join(", ")),
                        )
                        .with_spec_ref("SKILL.md#match"),
                    );
                }
            }
            Ty::Enum(ename) => {
                if let Some(def) = self.enums.get(ename).cloned() {
                    let covered: HashSet<&str> = arms
                        .iter()
                        .filter_map(|a| match &a.pattern.kind {
                            PatternKind::EnumVariant { variant, .. } => Some(variant.as_str()),
                            _ => None,
                        })
                        .collect();
                    let missing: Vec<String> = def
                        .variants
                        .iter()
                        .filter(|(v, _)| !covered.contains(v.as_str()))
                        .map(|(v, _)| format!("{ename}::{v}"))
                        .collect();
                    if !missing.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0401",
                                DiagnosticCategory::Exhaustiveness,
                                &self.file,
                                span,
                                format!(
                                    "non-exhaustive `match` on `{ename}`: missing {}",
                                    missing.join(", ")
                                ),
                            )
                            .with_spec_ref("SKILL.md#match"),
                        );
                    }
                }
            }
            Ty::Unknown => {}
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0401",
                        DiagnosticCategory::Exhaustiveness,
                        &self.file,
                        span,
                        format!("non-exhaustive `match` on `{other}`: add a wildcard arm `_ => ...`"),
                    )
                    .with_spec_ref("SKILL.md#match"),
                );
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
            (Ty::Rc(a), Ty::Rc(b)) => Self::types_compatible(a, b),
            _ => false,
        }
    }

    fn expect_type(&mut self, expected: &Ty, found: &Ty, span: Span, msg: &str) {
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
