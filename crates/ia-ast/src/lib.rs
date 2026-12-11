//! Abstract Syntax Tree (AST) and canonical formatter for the IA programming language.

pub mod fmt_ast;

use ia_diagnostics::Span;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

/// A complete `.ia` source file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub items: Vec<Item>,
}

/// Top-level declaration in a `.ia` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Fn(Box<FnDecl>),
    Struct(StructDecl),
    Enum(EnumDecl),
    TypeAlias(TypeAlias),
    Trait(TraitDecl),
    Impl(ImplDecl),
    ExternFn(Box<ExternFnDecl>),
    Use(UseDecl),
    Test(TestDecl),
}

/// Attribute annotation such as `@hot_reload` or `@repr(C)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attr {
    pub name: String,
    pub args: Vec<String>,
    pub span: Span,
}

/// Explicit capability/effect tracked statically by the compiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Pure,
    Io,
    Fs,
    Net,
    Unsafe,
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Effect::Pure => write!(f, "pure"),
            Effect::Io => write!(f, "io"),
            Effect::Fs => write!(f, "fs"),
            Effect::Net => write!(f, "net"),
            Effect::Unsafe => write!(f, "unsafe"),
        }
    }
}

/// A normalized set of effects on a function signature.
///
/// An empty non-pure set is normalized to `[pure]`; any side-effect removes `pure`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct EffectSet {
    pub effects: BTreeSet<Effect>,
}

impl EffectSet {
    pub fn pure() -> Self {
        let mut effects = BTreeSet::new();
        effects.insert(Effect::Pure);
        Self { effects }
    }

    pub fn from_effects(iter: impl IntoIterator<Item = Effect>) -> Self {
        let mut effects: BTreeSet<Effect> = iter.into_iter().collect();
        if effects.len() > 1 {
            effects.remove(&Effect::Pure);
        }
        if effects.is_empty() {
            effects.insert(Effect::Pure);
        }
        Self { effects }
    }

    pub fn is_pure(&self) -> bool {
        self.effects.len() == 1 && self.effects.contains(&Effect::Pure)
    }

    /// Returns true if every effect required by `self` is permitted by `allowed`.
    pub fn is_subset_of(&self, allowed: &EffectSet) -> bool {
        if self.is_pure() {
            return true;
        }
        self.effects
            .iter()
            .filter(|e| **e != Effect::Pure)
            .all(|e| allowed.effects.contains(e))
    }

    /// Returns the effects present in `self` that are missing from `allowed`.
    pub fn missing_from(&self, allowed: &EffectSet) -> Vec<Effect> {
        if self.is_pure() {
            return Vec::new();
        }
        self.effects
            .iter()
            .filter(|e| **e != Effect::Pure && !allowed.effects.contains(e))
            .copied()
            .collect()
    }

    pub fn union(&self, other: &EffectSet) -> EffectSet {
        EffectSet::from_effects(
            self.effects
                .iter()
                .chain(other.effects.iter())
                .copied(),
        )
    }
}

impl fmt::Display for EffectSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.effects.iter().map(ToString::to_string).collect();
        write!(f, "[{}]", parts.join(", "))
    }
}

/// Precondition or postcondition contract attached to a function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Contract {
    Requires {
        expr: Expr,
        span: Span,
    },
    Ensures {
        binding: Option<String>,
        expr: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    #[serde(default)]
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FnDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub is_async: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub type_param_bounds: Vec<(String, Vec<String>)>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    pub effects: EffectSet,
    pub effects_explicit: bool,
    pub contracts: Vec<Contract>,
    pub body: Block,
    pub span: Span,
    pub sig_span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraitMethod {
    pub is_async: bool,
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    pub effects: EffectSet,
    pub effects_explicit: bool,
    pub contracts: Vec<Contract>,
    pub default_body: Option<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraitDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub assoc_types: Vec<String>,
    pub methods: Vec<TraitMethod>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImplDecl {
    pub type_params: Vec<String>,
    pub type_param_bounds: Vec<(String, Vec<String>)>,
    pub trait_name: Option<String>,
    pub target_type: TypeExpr,
    pub assoc_types: Vec<(String, TypeExpr)>,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternFnDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub abi: String,
    pub name: String,
    pub link_name: String,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    pub effects: EffectSet,
    pub effects_explicit: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub type_param_bounds: Vec<(String, Vec<String>)>,
    pub fields: Vec<FieldDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantDecl {
    pub name: String,
    pub fields: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnumDecl {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub type_param_bounds: Vec<(String, Vec<String>)>,
    pub variants: Vec<VariantDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeAlias {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub target: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub items: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestDecl {
    pub name: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypeExprKind {
    Named(String),
    Generic {
        name: String,
        args: Vec<TypeExpr>,
    },
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
        effects: EffectSet,
    },
    Tuple(Vec<TypeExpr>),
    DynTrait(String),
    AssocType {
        base: String,
        name: String,
    },
    Array {
        elem: Box<TypeExpr>,
        len: usize,
    },
    Slice(Box<TypeExpr>),
    Unit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail_expr: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StmtKind {
    Let {
        is_mut: bool,
        name: String,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    LetTuple {
        bindings: Vec<(bool, String)>,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    Assign {
        target: Expr,
        value: Expr,
    },
    Return(Option<Expr>),
    For {
        var: String,
        iter: Expr,
        body: Block,
    },
    While {
        cond: Expr,
        body: Block,
    },
    WhileLet {
        pattern: Pattern,
        value: Expr,
        body: Block,
    },
    Break,
    Continue,
    Assert {
        cond: Expr,
        message: Option<String>,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        };
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Neg,
    Not,
}

impl fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnaryOp::Neg => write!(f, "-"),
            UnaryOp::Not => write!(f, "!"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PatternKind {
    Wildcard,
    Ident(String),
    IntLit(i64),
    BoolLit(bool),
    StrLit(String),
    Ok(Box<Pattern>),
    Err(Box<Pattern>),
    Some(Box<Pattern>),
    None,
    EnumVariant {
        enum_name: String,
        variant: String,
        args: Vec<Pattern>,
    },
    Struct {
        name: String,
        fields: Vec<(String, Pattern)>,
    },
    Tuple(Vec<Pattern>),
    Or(Vec<Pattern>),
    Range {
        start: i64,
        end: i64,
        inclusive: bool,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FormatPart {
    Literal(String),
    Expr(Expr),
    FormattedExpr(Expr, String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExprKind {
    IntLit(i64),
    FloatLit(f64),
    BoolLit(bool),
    StrLit(String),
    FormatStr(Vec<FormatPart>),
    UnitLit,
    Ident(String),
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
        #[serde(default)]
        arg_names: Vec<Option<String>>,
    },
    Closure {
        params: Vec<(String, Option<TypeExpr>)>,
        ret: Option<TypeExpr>,
        body: Box<Expr>,
    },
    Field {
        target: Box<Expr>,
        field: String,
    },
    TupleLit(Vec<Expr>),
    TupleIndex {
        target: Box<Expr>,
        index: usize,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    StructLit {
        name: String,
        type_args: Vec<TypeExpr>,
        fields: Vec<(String, Expr)>,
    },
    EnumLit {
        enum_name: String,
        type_args: Vec<TypeExpr>,
        variant: String,
        args: Vec<Expr>,
    },
    Ok(Box<Expr>),
    Err(Box<Expr>),
    Some(Box<Expr>),
    None,
    Try(Box<Expr>),
    If {
        cond: Box<Expr>,
        then_branch: Block,
        else_branch: Option<Box<Expr>>,
    },
    IfLet {
        pattern: Pattern,
        value: Box<Expr>,
        then_branch: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Block(Block),
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
    },
    ListLit(Vec<Expr>),
    ArrayRepeat {
        value: Box<Expr>,
        len: usize,
    },
    Await(Box<Expr>),
}
