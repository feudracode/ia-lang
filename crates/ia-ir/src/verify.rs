//! Static Contract & Bounds Prover (`ia verify`) for IA.
//!
//! Performs path-sensitive symbolic execution over Linear Integer Arithmetic (QF_LIA)
//! using interval domains, difference-bound constraints (`x - y <= c` with Floyd-Warshall
//! closure), exact affine expression substitution, concrete counterexample synthesis,
//! and standard SMT-LIB2 `(set-logic QF_LIA)` emission for optional external SMT solvers (e.g. Z3).

use ia_ast::*;
use ia_typeck::{CheckedProgram, Ty};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofStatus {
    Proved,
    Refuted,
    Unknown,
}

impl ProofStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProofStatus::Proved => "PROVED",
            ProofStatus::Refuted => "REFUTED",
            ProofStatus::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProofObligation {
    pub function: String,
    pub kind: String,
    pub line: usize,
    pub description: String,
    pub status: ProofStatus,
    pub counterexample: Option<BTreeMap<String, i64>>,
    pub smt2: String,
    /// Exact QF_LIA SMT-LIB2 scripts for unresolved (`Unknown`) paths, safe to pass to Z3.
    pub z3_queries: Vec<String>,
    /// True iff `z3_queries` covers EVERY unresolved path soundly (so all `unsat` => `Proved`).
    pub z3_complete: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub obligations: Vec<ProofObligation>,
    pub proved: usize,
    pub refuted: usize,
    pub unknown: usize,
}

impl VerifyReport {
    pub fn has_refuted(&self) -> bool {
        self.refuted > 0
    }
}

#[derive(Debug, Clone, Copy)]
struct Interval {
    lo: i128,
    hi: i128,
    non_zero: bool,
}

const MIN_INT: i128 = i64::MIN as i128;
const MAX_INT: i128 = i64::MAX as i128;

impl Interval {
    fn full() -> Self {
        Self {
            lo: MIN_INT,
            hi: MAX_INT,
            non_zero: false,
        }
    }
    fn u64_full() -> Self {
        Self {
            lo: 0,
            hi: MAX_INT,
            non_zero: false,
        }
    }
    fn bool_full() -> Self {
        Self {
            lo: 0,
            hi: 1,
            non_zero: false,
        }
    }
    fn is_empty(&self) -> bool {
        self.lo > self.hi || (self.non_zero && self.lo == 0 && self.hi == 0)
    }
    fn tighten_lo(&mut self, v: i128) {
        if v > self.lo {
            self.lo = v;
        }
        if self.lo == 0 && self.non_zero {
            self.lo = 1;
        }
        if self.lo > 0 {
            self.non_zero = true;
        }
    }
    fn tighten_hi(&mut self, v: i128) {
        if v < self.hi {
            self.hi = v;
        }
        if self.hi == 0 && self.non_zero {
            self.hi = -1;
        }
        if self.hi < 0 {
            self.non_zero = true;
        }
    }
    fn set_non_zero(&mut self) {
        self.non_zero = true;
        if self.lo == 0 {
            self.lo = 1;
        }
        if self.hi == 0 {
            self.hi = -1;
        }
    }
}

/// Linear affine expression `constant + sum(coeff * var)`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Affine {
    constant: i128,
    terms: BTreeMap<String, i128>,
}

impl Affine {
    fn constant(c: i128) -> Self {
        Self {
            constant: c,
            terms: BTreeMap::new(),
        }
    }
    fn var(name: &str) -> Self {
        let mut terms = BTreeMap::new();
        terms.insert(name.to_string(), 1);
        Self { constant: 0, terms }
    }
    fn add(&self, other: &Self) -> Self {
        let mut terms = self.terms.clone();
        for (k, &v) in &other.terms {
            let e = terms.entry(k.clone()).or_insert(0);
            *e = e.saturating_add(v);
            if *e == 0 {
                terms.remove(k);
            }
        }
        Self {
            constant: self.constant.saturating_add(other.constant),
            terms,
        }
    }
    fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }
    fn neg(&self) -> Self {
        let terms = self
            .terms
            .iter()
            .map(|(k, &v)| (k.clone(), v.saturating_neg()))
            .collect();
        Self {
            constant: self.constant.saturating_neg(),
            terms,
        }
    }
    fn scale(&self, k: i128) -> Self {
        if k == 0 {
            return Self::constant(0);
        }
        let terms = self
            .terms
            .iter()
            .filter_map(|(n, &v)| {
                let p = v.saturating_mul(k);
                if p == 0 { None } else { Some((n.clone(), p)) }
            })
            .collect();
        Self {
            constant: self.constant.saturating_mul(k),
            terms,
        }
    }
    fn as_const(&self) -> Option<i128> {
        if self.terms.is_empty() {
            Some(self.constant)
        } else {
            None
        }
    }
    /// If `self` is `1*a - 1*b + c`, returns `Some((a, b, c))`.
    fn as_diff(&self) -> Option<(String, String, i128)> {
        if self.terms.len() != 2 {
            return None;
        }
        let mut pos = None;
        let mut neg = None;
        for (k, &v) in &self.terms {
            if v == 1 {
                pos = Some(k.clone());
            } else if v == -1 {
                neg = Some(k.clone());
            } else {
                return None;
            }
        }
        Some((pos?, neg?, self.constant))
    }
    /// If `self` is `k*x + c` (`k != 0`), returns `Some((x, k, c))`.
    fn as_single_var(&self) -> Option<(String, i128, i128)> {
        if self.terms.len() != 1 {
            return None;
        }
        let (k, &coeff) = self.terms.iter().next()?;
        Some((k.clone(), coeff, self.constant))
    }
    fn eval(&self, model: &BTreeMap<String, i64>) -> i128 {
        let mut acc = self.constant;
        for (k, &c) in &self.terms {
            let v = *model.get(k).unwrap_or(&0) as i128;
            acc = acc.saturating_add(c.saturating_mul(v));
        }
        acc
    }
    fn to_smt2(&self) -> String {
        let mut parts = Vec::new();
        for (k, &c) in &self.terms {
            if c == 1 {
                parts.push(k.clone());
            } else if c == -1 {
                parts.push(format!("(- {k})"));
            } else if c < 0 {
                parts.push(format!("(* (- {}) {k})", -c));
            } else {
                parts.push(format!("(* {c} {k})"));
            }
        }
        if self.constant != 0 || parts.is_empty() {
            if self.constant < 0 {
                parts.push(format!("(- {})", -self.constant));
            } else {
                parts.push(self.constant.to_string());
            }
        }
        if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            format!("(+ {})", parts.join(" "))
        }
    }
}

#[derive(Debug, Clone)]
enum SymVal {
    Affine(Affine),
    Tagged {
        tag: &'static str,
        payload: Option<Box<SymVal>>,
    },
    Unknown(Interval),
}

impl SymVal {
    fn interval(&self, env: &SymEnv) -> Interval {
        match self {
            SymVal::Unknown(iv) => *iv,
            SymVal::Affine(af) => env.eval_affine_interval(af),
            SymVal::Tagged { .. } => Interval::full(),
        }
    }
}

#[derive(Debug, Clone)]
struct SymEnv {
    params: Vec<String>,
    intervals: BTreeMap<String, Interval>,
    /// Difference constraints `a - b <= bound`.
    diffs: BTreeMap<(String, String), i128>,
    /// Variable bindings (locals / params mapped to symbolic values).
    bindings: HashMap<String, SymVal>,
    /// Extra symbolic boolean/linear path conditions recorded as `(lhs_minus_rhs <= 0)` or `!= 0`
    /// plus raw SMT2 assertions for exact export.
    smt_asserts: Vec<String>,
    /// Uninterpreted / imprecise operations occurred on this path (prevents false REFUTED).
    imprecise: bool,
    unsat: bool,
    next_fresh: usize,
}

impl SymEnv {
    fn new() -> Self {
        Self {
            params: Vec::new(),
            intervals: BTreeMap::new(),
            diffs: BTreeMap::new(),
            bindings: HashMap::new(),
            smt_asserts: Vec::new(),
            imprecise: false,
            unsat: false,
            next_fresh: 0,
        }
    }

    fn declare_param(&mut self, name: &str, ty: &Ty) {
        let iv = match ty {
            Ty::U64 => Interval::u64_full(),
            Ty::Bool => Interval::bool_full(),
            _ => Interval::full(),
        };
        self.params.push(name.to_string());
        self.intervals.insert(name.to_string(), iv);
        self.bindings
            .insert(name.to_string(), SymVal::Affine(Affine::var(name)));
        if *ty == Ty::U64 {
            self.smt_asserts.push(format!("(>= {name} 0)"));
        } else if *ty == Ty::Bool {
            self.smt_asserts
                .push(format!("(and (>= {name} 0) (<= {name} 1))"));
        }
    }

    fn fresh_var(&mut self, prefix: &str, iv: Interval) -> String {
        let name = format!("__{prefix}_{}", self.next_fresh);
        self.next_fresh += 1;
        self.intervals.insert(name.clone(), iv);
        name
    }

    fn eval_affine_interval(&self, af: &Affine) -> Interval {
        let mut lo = af.constant;
        let mut hi = af.constant;
        for (k, &c) in &af.terms {
            let iv = self
                .intervals
                .get(k)
                .copied()
                .unwrap_or_else(Interval::full);
            if c > 0 {
                lo = lo.saturating_add(c.saturating_mul(iv.lo));
                hi = hi.saturating_add(c.saturating_mul(iv.hi));
            } else {
                lo = lo.saturating_add(c.saturating_mul(iv.hi));
                hi = hi.saturating_add(c.saturating_mul(iv.lo));
            }
        }
        // Tighten using direct difference constraint if `af == a - b + c`!
        if let Some((a, b, c)) = af.as_diff() {
            if let Some(&ub) = self.diffs.get(&(a.clone(), b.clone())) {
                let d_hi = ub.saturating_add(c);
                if d_hi < hi {
                    hi = d_hi;
                }
            }
            if let Some(&ub_rev) = self.diffs.get(&(b, a)) {
                let d_lo = c.saturating_sub(ub_rev);
                if d_lo > lo {
                    lo = d_lo;
                }
            }
        }
        let non_zero = if let Some((v, k, c)) = af.as_single_var() {
            if c == 0 && k != 0 {
                self.intervals.get(&v).is_some_and(|iv| iv.non_zero)
            } else {
                lo > 0 || hi < 0
            }
        } else {
            lo > 0 || hi < 0
        };
        Interval { lo, hi, non_zero }
    }

    /// Add constraint `a - b <= c` and propagate via shortest-path closure.
    fn add_diff(&mut self, a: &str, b: &str, bound: i128) {
        if self.unsat {
            return;
        }
        if a == b {
            if bound < 0 {
                self.unsat = true;
            }
            return;
        }
        let key = (a.to_string(), b.to_string());
        if let Some(&prev) = self.diffs.get(&key)
            && prev <= bound
        {
            return;
        }
        self.diffs.insert(key, bound);
        self.propagate_closure();
    }

    /// Tighten intervals and difference graph transitively (Floyd-Warshall over active variables).
    fn propagate_closure(&mut self) {
        if self.unsat {
            return;
        }
        let vars: Vec<String> = self.intervals.keys().cloned().collect();
        // 1. Propagate difference bounds <-> intervals (fixed point, max 4 rounds)
        for _ in 0..4 {
            let mut changed = false;
            let diff_entries: Vec<((String, String), i128)> =
                self.diffs.iter().map(|(k, &v)| (k.clone(), v)).collect();
            for ((a, b), c) in diff_entries {
                // a <= b + c  &&  b >= a - c
                let iv_a = self.intervals.get(&a).copied().unwrap_or_else(Interval::full);
                let iv_b = self.intervals.get(&b).copied().unwrap_or_else(Interval::full);
                let new_a_hi = iv_b.hi.saturating_add(c);
                let new_b_lo = iv_a.lo.saturating_sub(c);
                if let Some(ea) = self.intervals.get_mut(&a)
                    && new_a_hi < ea.hi
                {
                    ea.tighten_hi(new_a_hi);
                    changed = true;
                }
                if let Some(eb) = self.intervals.get_mut(&b)
                    && new_b_lo > eb.lo
                {
                    eb.tighten_lo(new_b_lo);
                    changed = true;
                }
                if self.intervals.get(&a).is_some_and(Interval::is_empty)
                    || self.intervals.get(&b).is_some_and(Interval::is_empty)
                {
                    self.unsat = true;
                    return;
                }
            }
            // Transitive difference closure: (a - k <= c1) && (k - b <= c2) => a - b <= c1 + c2
            if vars.len() <= 24 {
                for k in &vars {
                    for a in &vars {
                        let Some(&c1) = self.diffs.get(&(a.clone(), k.clone())) else {
                            continue;
                        };
                        for b in &vars {
                            let Some(&c2) = self.diffs.get(&(k.clone(), b.clone())) else {
                                continue;
                            };
                            let sum = c1.saturating_add(c2);
                            if a == b {
                                if sum < 0 {
                                    self.unsat = true;
                                    return;
                                }
                            } else {
                                let key = (a.clone(), b.clone());
                                let better = self.diffs.get(&key).is_none_or(|&old| sum < old);
                                if better {
                                    self.diffs.insert(key, sum);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Assume linear inequality `af <= 0`.
    fn assume_le_zero(&mut self, af: &Affine) {
        if self.unsat {
            return;
        }
        self.smt_asserts
            .push(format!("(<= {} 0)", af.to_smt2()));
        if let Some(c) = af.as_const() {
            if c > 0 {
                self.unsat = true;
            }
            return;
        }
        // Check against current interval evaluation first
        let iv = self.eval_affine_interval(af);
        if iv.lo > 0 {
            self.unsat = true;
            return;
        }
        if let Some((var, coeff, c)) = af.as_single_var() {
            // coeff * var + c <= 0
            let entry = self
                .intervals
                .entry(var.clone())
                .or_insert_with(Interval::full);
            if coeff > 0 {
                // var <= floor(-c / coeff)
                let bound = div_floor(-c, coeff);
                entry.tighten_hi(bound);
            } else {
                // (-coeff) * var >= c  => var >= ceil(c / -coeff)
                let bound = div_ceil(c, -coeff);
                entry.tighten_lo(bound);
            }
            if entry.is_empty() {
                self.unsat = true;
                return;
            }
            self.propagate_closure();
            return;
        }
        if let Some((a, b, c)) = af.as_diff() {
            // a - b + c <= 0  =>  a - b <= -c
            self.add_diff(&a, &b, c.saturating_neg());
        }
    }

    fn assume_ne_zero(&mut self, af: &Affine) {
        if self.unsat {
            return;
        }
        self.smt_asserts
            .push(format!("(not (= {} 0))", af.to_smt2()));
        if let Some(c) = af.as_const() {
            if c == 0 {
                self.unsat = true;
            }
            return;
        }
        let iv = self.eval_affine_interval(af);
        if iv.lo == 0 && iv.hi == 0 {
            self.unsat = true;
            return;
        }
        if let Some((var, coeff, c)) = af.as_single_var()
            && c == 0
            && coeff != 0
        {
            let entry = self
                .intervals
                .entry(var)
                .or_insert_with(Interval::full);
            entry.set_non_zero();
            if entry.is_empty() {
                self.unsat = true;
            }
            self.propagate_closure();
        }
    }

    /// Synthesize a concrete assignment to parameters satisfying current intervals & difference bounds.
    fn synthesize_model(&self) -> Option<BTreeMap<String, i64>> {
        if self.unsat {
            return None;
        }
        let mut vals: BTreeMap<String, i128> = BTreeMap::new();
        for (name, iv) in &self.intervals {
            let pick = if iv.lo <= 0 && iv.hi >= 0 && !iv.non_zero {
                0
            } else if iv.lo > 0 {
                iv.lo
            } else if iv.hi < 0 {
                iv.hi
            } else if iv.hi >= 1 {
                1
            } else {
                iv.lo
            };
            vals.insert(name.clone(), pick.clamp(MIN_INT, MAX_INT));
        }
        // Relax assignments to satisfy difference constraints `a - b <= c`
        for _ in 0..16 {
            let mut ok = true;
            for ((a, b), &c) in &self.diffs {
                let va = *vals.get(a).unwrap_or(&0);
                let vb = *vals.get(b).unwrap_or(&0);
                if va - vb > c {
                    ok = false;
                    // Try increasing b or decreasing a within their intervals
                    let iv_b = self.intervals.get(b).copied().unwrap_or_else(Interval::full);
                    let target_b = va.saturating_sub(c);
                    if target_b <= iv_b.hi && !(iv_b.non_zero && target_b == 0) {
                        vals.insert(b.clone(), target_b);
                    } else {
                        let iv_a = self.intervals.get(a).copied().unwrap_or_else(Interval::full);
                        let target_a = vb.saturating_add(c);
                        if target_a >= iv_a.lo && !(iv_a.non_zero && target_a == 0) {
                            vals.insert(a.clone(), target_a);
                        }
                    }
                }
            }
            if ok {
                break;
            }
        }
        // Validate every interval & diff constraint
        for (name, iv) in &self.intervals {
            let v = *vals.get(name).unwrap_or(&0);
            if v < iv.lo || v > iv.hi || (iv.non_zero && v == 0) {
                return None;
            }
        }
        for ((a, b), &c) in &self.diffs {
            let va = *vals.get(a).unwrap_or(&0);
            let vb = *vals.get(b).unwrap_or(&0);
            if va - vb > c {
                return None;
            }
        }
        let mut model = BTreeMap::new();
        for p in &self.params {
            if let Some(&v) = vals.get(p) {
                model.insert(p.clone(), v as i64);
            }
        }
        // Include any auxiliary vars if no params
        if model.is_empty() {
            for (k, v) in vals {
                model.insert(k, v as i64);
            }
        }
        Some(model)
    }

    fn build_smt2_script(&self, negated_goal_smt: &str) -> String {
        let mut out = String::from("(set-logic QF_LIA)\n");
        for name in self.intervals.keys() {
            out.push_str(&format!("(declare-const {name} Int)\n"));
        }
        for a in &self.smt_asserts {
            out.push_str(&format!("(assert {a})\n"));
        }
        if !negated_goal_smt.is_empty() {
            out.push_str(&format!("(assert {negated_goal_smt})\n"));
        }
        out.push_str("(check-sat)\n(get-model)\n");
        out
    }
}

fn div_floor(a: i128, b: i128) -> i128 {
    let q = a / b;
    let r = a % b;
    if r != 0 && ((r > 0) != (b > 0)) { q - 1 } else { q }
}

fn div_ceil(a: i128, b: i128) -> i128 {
    let q = a / b;
    let r = a % b;
    if r != 0 && ((r > 0) == (b > 0)) { q + 1 } else { q }
}

/// Evaluate an AST expression symbolically in `env`.
fn eval_sym(expr: &Expr, env: &mut SymEnv) -> SymVal {
    match &expr.kind {
        ExprKind::IntLit(v) => SymVal::Affine(Affine::constant(*v as i128)),
        ExprKind::BoolLit(b) => SymVal::Affine(Affine::constant(i128::from(*b))),
        ExprKind::Ident(n) => env
            .bindings
            .get(n)
            .cloned()
            .unwrap_or_else(|| SymVal::Unknown(Interval::full())),
        ExprKind::Unary { op, operand } => {
            let v = eval_sym(operand, env);
            match op {
                UnaryOp::Neg => match v {
                    SymVal::Affine(a) => SymVal::Affine(a.neg()),
                    SymVal::Unknown(iv) => SymVal::Unknown(Interval {
                        lo: iv.hi.saturating_neg(),
                        hi: iv.lo.saturating_neg(),
                        non_zero: iv.non_zero,
                    }),
                    SymVal::Tagged { .. } => SymVal::Unknown(Interval::full()),
                },
                UnaryOp::Not => {
                    let iv = v.interval(env);
                    if iv.lo == 0 && iv.hi == 0 {
                        SymVal::Affine(Affine::constant(1))
                    } else if iv.lo >= 1 {
                        SymVal::Affine(Affine::constant(0))
                    } else {
                        SymVal::Unknown(Interval::bool_full())
                    }
                }
            }
        }
        ExprKind::Binary { op, left, right } => {
            let l = eval_sym(left, env);
            let r = eval_sym(right, env);
            match op {
                BinOp::Add => match (l, r) {
                    (SymVal::Affine(a), SymVal::Affine(b)) => SymVal::Affine(a.add(&b)),
                    (a, b) => {
                        let ia = a.interval(env);
                        let ib = b.interval(env);
                        env.imprecise = true;
                        SymVal::Unknown(Interval {
                            lo: ia.lo.saturating_add(ib.lo),
                            hi: ia.hi.saturating_add(ib.hi),
                            non_zero: false,
                        })
                    }
                },
                BinOp::Sub => match (l, r) {
                    (SymVal::Affine(a), SymVal::Affine(b)) => SymVal::Affine(a.sub(&b)),
                    (a, b) => {
                        let ia = a.interval(env);
                        let ib = b.interval(env);
                        env.imprecise = true;
                        SymVal::Unknown(Interval {
                            lo: ia.lo.saturating_sub(ib.hi),
                            hi: ia.hi.saturating_sub(ib.lo),
                            non_zero: false,
                        })
                    }
                },
                BinOp::Mul => match (l, r) {
                    (SymVal::Affine(a), SymVal::Affine(b)) => {
                        if let Some(c) = a.as_const() {
                            SymVal::Affine(b.scale(c))
                        } else if let Some(c) = b.as_const() {
                            SymVal::Affine(a.scale(c))
                        } else {
                            env.imprecise = true;
                            SymVal::Unknown(Interval::full())
                        }
                    }
                    _ => {
                        env.imprecise = true;
                        SymVal::Unknown(Interval::full())
                    }
                },
                BinOp::Div | BinOp::Rem => {
                    if let (SymVal::Affine(a), SymVal::Affine(b)) = (&l, &r)
                        && let (Some(ca), Some(cb)) = (a.as_const(), b.as_const())
                        && cb != 0
                    {
                        let res = if *op == BinOp::Div { ca / cb } else { ca % cb };
                        return SymVal::Affine(Affine::constant(res));
                    }
                    env.imprecise = true;
                    SymVal::Unknown(Interval::full())
                }
                _ => SymVal::Unknown(Interval::bool_full()),
            }
        }
        ExprKind::Call { callee, args, .. } => {
            if let ExprKind::Ident(fname) = &callee.kind {
                match fname.as_str() {
                    "abs" if args.len() == 1 => {
                        let v = eval_sym(&args[0], env);
                        let iv = v.interval(env);
                        let hi = iv.lo.saturating_abs().max(iv.hi.saturating_abs());
                        let lo = if iv.lo >= 0 {
                            iv.lo
                        } else if iv.hi <= 0 {
                            iv.hi.saturating_neg()
                        } else {
                            0
                        };
                        let fresh = env.fresh_var(
                            "abs",
                            Interval {
                                lo,
                                hi,
                                non_zero: lo > 0,
                            },
                        );
                        if let SymVal::Affine(af_v) = v {
                            let vs = af_v.to_smt2();
                            env.smt_asserts
                                .push(format!("(= {fresh} (ite (>= {vs} 0) {vs} (- {vs})))"));
                        } else {
                            env.smt_asserts.push(format!("(>= {fresh} 0)"));
                        }
                        return SymVal::Affine(Affine::var(&fresh));
                    }
                    "min" if args.len() == 2 => {
                        let a = eval_sym(&args[0], env);
                        let b = eval_sym(&args[1], env);
                        let ia = a.interval(env);
                        let ib = b.interval(env);
                        let fresh = env.fresh_var(
                            "min",
                            Interval {
                                lo: ia.lo.min(ib.lo),
                                hi: ia.hi.min(ib.hi),
                                non_zero: ia.lo.min(ib.lo) > 0 || ia.hi.min(ib.hi) < 0,
                            },
                        );
                        if let (SymVal::Affine(af_a), SymVal::Affine(af_b)) = (&a, &b) {
                            let sa = af_a.to_smt2();
                            let sb = af_b.to_smt2();
                            env.smt_asserts
                                .push(format!("(= {fresh} (ite (<= {sa} {sb}) {sa} {sb}))"));
                        }
                        if let SymVal::Affine(af_a) = a
                            && let Some((va, 1, 0)) = af_a.as_single_var()
                        {
                            env.add_diff(&fresh, &va, 0);
                        }
                        if let SymVal::Affine(af_b) = b
                            && let Some((vb, 1, 0)) = af_b.as_single_var()
                        {
                            env.add_diff(&fresh, &vb, 0);
                        }
                        return SymVal::Affine(Affine::var(&fresh));
                    }
                    "max" if args.len() == 2 => {
                        let a = eval_sym(&args[0], env);
                        let b = eval_sym(&args[1], env);
                        let ia = a.interval(env);
                        let ib = b.interval(env);
                        let fresh = env.fresh_var(
                            "max",
                            Interval {
                                lo: ia.lo.max(ib.lo),
                                hi: ia.hi.max(ib.hi),
                                non_zero: ia.lo.max(ib.lo) > 0 || ia.hi.max(ib.hi) < 0,
                            },
                        );
                        if let (SymVal::Affine(af_a), SymVal::Affine(af_b)) = (&a, &b) {
                            let sa = af_a.to_smt2();
                            let sb = af_b.to_smt2();
                            env.smt_asserts
                                .push(format!("(= {fresh} (ite (>= {sa} {sb}) {sa} {sb}))"));
                        }
                        if let SymVal::Affine(af_a) = a
                            && let Some((va, 1, 0)) = af_a.as_single_var()
                        {
                            env.add_diff(&va, &fresh, 0);
                        }
                        if let SymVal::Affine(af_b) = b
                            && let Some((vb, 1, 0)) = af_b.as_single_var()
                        {
                            env.add_diff(&vb, &fresh, 0);
                        }
                        return SymVal::Affine(Affine::var(&fresh));
                    }
                    _ => {}
                }
            }
            env.imprecise = true;
            SymVal::Unknown(Interval::full())
        }
        ExprKind::Field { target, field } => {
            if let ExprKind::Ident(base) = &target.kind
                && let Some(v) = env.bindings.get(&format!("{base}.{field}"))
            {
                return v.clone();
            }
            env.imprecise = true;
            SymVal::Unknown(Interval::full())
        }
        ExprKind::Ok(inner) => SymVal::Tagged {
            tag: "ok",
            payload: Some(Box::new(eval_sym(inner, env))),
        },
        ExprKind::Err(inner) => SymVal::Tagged {
            tag: "err",
            payload: Some(Box::new(eval_sym(inner, env))),
        },
        ExprKind::Some(inner) => SymVal::Tagged {
            tag: "some",
            payload: Some(Box::new(eval_sym(inner, env))),
        },
        ExprKind::None => SymVal::Tagged {
            tag: "none",
            payload: None,
        },
        _ => {
            env.imprecise = true;
            SymVal::Unknown(Interval::full())
        }
    }
}

/// Evaluate a boolean AST expression concretely under a parameter assignment `model`.
fn eval_concrete_bool(expr: &Expr, env: &SymEnv, model: &BTreeMap<String, i64>) -> Option<bool> {
    match &expr.kind {
        ExprKind::BoolLit(b) => Some(*b),
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => Some(!eval_concrete_bool(operand, env, model)?),
        ExprKind::Binary { op, left, right } => match op {
            BinOp::And => Some(
                eval_concrete_bool(left, env, model)? && eval_concrete_bool(right, env, model)?,
            ),
            BinOp::Or => Some(
                eval_concrete_bool(left, env, model)? || eval_concrete_bool(right, env, model)?,
            ),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let mut e_clone = env.clone();
                let SymVal::Affine(la) = eval_sym(left, &mut e_clone) else {
                    return None;
                };
                let SymVal::Affine(ra) = eval_sym(right, &mut e_clone) else {
                    return None;
                };
                let lv = la.eval(model);
                let rv = ra.eval(model);
                Some(match op {
                    BinOp::Eq => lv == rv,
                    BinOp::Ne => lv != rv,
                    BinOp::Lt => lv < rv,
                    BinOp::Le => lv <= rv,
                    BinOp::Gt => lv > rv,
                    BinOp::Ge => lv >= rv,
                    _ => unreachable!(),
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// Faithfully translate a boolean condition into QF_LIA SMT-LIB2.
/// Returns `None` if ANY sub-expression is non-affine or unsupported so we never
/// hand Z3 an unsound dummy `(assert true)` or `(assert (not true))`.
fn cond_to_smt2(expr: &Expr, env: &SymEnv, negated: bool) -> Option<String> {
    let raw = match &expr.kind {
        ExprKind::BoolLit(b) => if *b { "true".into() } else { "false".into() },
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => return cond_to_smt2(operand, env, !negated),
        ExprKind::Binary { op, left, right } => match op {
            BinOp::And => format!(
                "(and {} {})",
                cond_to_smt2(left, env, false)?,
                cond_to_smt2(right, env, false)?
            ),
            BinOp::Or => format!(
                "(or {} {})",
                cond_to_smt2(left, env, false)?,
                cond_to_smt2(right, env, false)?
            ),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let mut e = env.clone();
                let (SymVal::Affine(la), SymVal::Affine(ra)) =
                    (eval_sym(left, &mut e), eval_sym(right, &mut e))
                else {
                    return None;
                };
                if e.imprecise && !env.imprecise {
                    return None;
                }
                let ls = la.to_smt2();
                let rs = ra.to_smt2();
                match op {
                    BinOp::Eq => format!("(= {ls} {rs})"),
                    BinOp::Ne => format!("(not (= {ls} {rs}))"),
                    BinOp::Lt => format!("(< {ls} {rs})"),
                    BinOp::Le => format!("(<= {ls} {rs})"),
                    BinOp::Gt => format!("(> {ls} {rs})"),
                    BinOp::Ge => format!("(>= {ls} {rs})"),
                    _ => return None,
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    if negated {
        Some(format!("(not {raw})"))
    } else {
        Some(raw)
    }
}

/// Assume boolean expression `expr` (or `!expr` if `negated == true`), splitting on disjunctions.
fn assume_cond(env: &SymEnv, expr: &Expr, negated: bool) -> Vec<SymEnv> {
    if env.unsat {
        return Vec::new();
    }
    match &expr.kind {
        ExprKind::BoolLit(b) => {
            let val = if negated { !*b } else { *b };
            if val { vec![env.clone()] } else { Vec::new() }
        }
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => assume_cond(env, operand, !negated),
        ExprKind::Binary {
            op: BinOp::And,
            left,
            right,
        } => {
            if !negated {
                let mut out = Vec::new();
                for e1 in assume_cond(env, left, false) {
                    out.extend(assume_cond(&e1, right, false));
                }
                out
            } else {
                // !(A && B) <=> !A || !B
                let mut out = assume_cond(env, left, true);
                out.extend(assume_cond(env, right, true));
                out
            }
        }
        ExprKind::Binary {
            op: BinOp::Or,
            left,
            right,
        } => {
            if !negated {
                let mut out = assume_cond(env, left, false);
                out.extend(assume_cond(env, right, false));
                out
            } else {
                // !(A || B) <=> !A && !B
                let mut out = Vec::new();
                for e1 in assume_cond(env, left, true) {
                    out.extend(assume_cond(&e1, right, true));
                }
                out
            }
        }
        ExprKind::Binary { op, left, right }
            if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) =>
        {
            let eff_op = if !negated {
                *op
            } else {
                match op {
                    BinOp::Eq => BinOp::Ne,
                    BinOp::Ne => BinOp::Eq,
                    BinOp::Lt => BinOp::Ge,
                    BinOp::Le => BinOp::Gt,
                    BinOp::Gt => BinOp::Le,
                    BinOp::Ge => BinOp::Lt,
                    _ => unreachable!(),
                }
            };
            let mut next = env.clone();
            let lv = eval_sym(left, &mut next);
            let rv = eval_sym(right, &mut next);
            let (SymVal::Affine(la), SymVal::Affine(ra)) = (lv, rv) else {
                next.imprecise = true;
                return vec![next];
            };
            let diff = la.sub(&ra); // la - ra
            match eff_op {
                BinOp::Le => {
                    // la - ra <= 0
                    next.assume_le_zero(&diff);
                    if next.unsat { vec![] } else { vec![next] }
                }
                BinOp::Lt => {
                    // la - ra + 1 <= 0
                    next.assume_le_zero(&diff.add(&Affine::constant(1)));
                    if next.unsat { vec![] } else { vec![next] }
                }
                BinOp::Ge => {
                    // ra - la <= 0
                    next.assume_le_zero(&diff.neg());
                    if next.unsat { vec![] } else { vec![next] }
                }
                BinOp::Gt => {
                    // ra - la + 1 <= 0
                    next.assume_le_zero(&diff.neg().add(&Affine::constant(1)));
                    if next.unsat { vec![] } else { vec![next] }
                }
                BinOp::Eq => {
                    next.assume_le_zero(&diff);
                    next.assume_le_zero(&diff.neg());
                    if next.unsat { vec![] } else { vec![next] }
                }
                BinOp::Ne => {
                    // Split into `(la - ra + 1 <= 0)` OR `(ra - la + 1 <= 0)` for exact completeness,
                    // while also marking non-zero when comparing single var with 0.
                    let mut e_single = next.clone();
                    e_single.assume_ne_zero(&diff);
                    if e_single.unsat {
                        return Vec::new();
                    }
                    let mut out = Vec::new();
                    let mut e_lt = next.clone();
                    e_lt.assume_le_zero(&diff.add(&Affine::constant(1)));
                    if !e_lt.unsat {
                        out.push(e_lt);
                    }
                    let mut e_gt = next;
                    e_gt.assume_le_zero(&diff.neg().add(&Affine::constant(1)));
                    if !e_gt.unsat {
                        out.push(e_gt);
                    }
                    out
                }
                _ => vec![next],
            }
        }
        _ => {
            let mut next = env.clone();
            next.imprecise = true;
            vec![next]
        }
    }
}

/// Check if condition `cond` holds on `env` (i.e. `!cond` is UNSAT on `env`).
/// Returns `(status, counterexample, optional_faithful_smt2)`.
fn check_obligation_on_env(
    env: &SymEnv,
    cond: &Expr,
) -> (ProofStatus, Option<BTreeMap<String, i64>>, String) {
    if let ExprKind::Match { scrutinee, arms } = &cond.kind {
        let mut e_scr = env.clone();
        if let SymVal::Tagged { tag, payload } = eval_sym(scrutinee, &mut e_scr) {
            for arm in arms {
                if arm.guard.is_some() {
                    continue;
                }
                let matched_pat = match (&arm.pattern.kind, tag) {
                    (PatternKind::Ok(p), "ok")
                    | (PatternKind::Err(p), "err")
                    | (PatternKind::Some(p), "some") => Some(Some(p.as_ref())),
                    (PatternKind::None, "none") | (PatternKind::Wildcard, _) => Some(None),
                    (PatternKind::Ident(name), _) => {
                        let mut arm_env = env.clone();
                        arm_env.bindings.insert(
                            name.clone(),
                            SymVal::Tagged {
                                tag,
                                payload: payload.clone(),
                            },
                        );
                        return check_obligation_on_env(&arm_env, &arm.body);
                    }
                    _ => None,
                };
                if let Some(opt_inner) = matched_pat {
                    let mut arm_env = env.clone();
                    if let (Some(inner_pat), Some(pl)) = (opt_inner, &payload) {
                        if let PatternKind::Ident(bname) = &inner_pat.kind {
                            arm_env.bindings.insert(bname.clone(), (**pl).clone());
                        } else if !matches!(inner_pat.kind, PatternKind::Wildcard) {
                            continue;
                        }
                    }
                    return check_obligation_on_env(&arm_env, &arm.body);
                }
            }
        }
    }
    let smt2 = if !env.imprecise
        && let Some(neg_smt) = cond_to_smt2(cond, env, true)
    {
        env.build_smt2_script(&neg_smt)
    } else {
        String::new()
    };
    let violated_states = assume_cond(env, cond, true);
    if violated_states.is_empty() {
        return (ProofStatus::Proved, None, smt2);
    }
    // Try to synthesize a concrete counterexample from any violated state
    for vs in &violated_states {
        if !vs.imprecise
            && let Some(model) = vs.synthesize_model()
            && eval_concrete_bool(cond, env, &model) == Some(false)
        {
            return (ProofStatus::Refuted, Some(model), smt2);
        }
    }
    (ProofStatus::Unknown, None, smt2)
}

fn check_affine_obligation(
    env: &SymEnv,
    check_fn: impl FnOnce(&mut SymEnv),
    neg_smt: &str,
    concrete_violated: impl Fn(&BTreeMap<String, i64>) -> bool,
) -> (ProofStatus, Option<BTreeMap<String, i64>>, String) {
    let smt2 = if !env.imprecise {
        env.build_smt2_script(neg_smt)
    } else {
        String::new()
    };
    let mut neg = env.clone();
    check_fn(&mut neg);
    if neg.unsat {
        return (ProofStatus::Proved, None, smt2);
    }
    if !neg.imprecise
        && let Some(model) = neg.synthesize_model()
        && concrete_violated(&model)
    {
        return (ProofStatus::Refuted, Some(model), smt2);
    }
    (ProofStatus::Unknown, None, smt2)
}

fn collect_assigned_vars_in_block(block: &Block, out: &mut HashSet<String>) {
    for stmt in &block.stmts {
        collect_assigned_vars_in_stmt(stmt, out);
    }
    if let Some(tail) = &block.tail_expr {
        collect_assigned_vars_in_expr(tail, out);
    }
}

fn collect_assigned_vars_in_stmt(stmt: &Stmt, out: &mut HashSet<String>) {
    match &stmt.kind {
        StmtKind::Assign { target, value } => {
            if let ExprKind::Ident(n) = &target.kind {
                out.insert(n.clone());
            }
            collect_assigned_vars_in_expr(value, out);
        }
        StmtKind::Let { value, .. }
        | StmtKind::LetTuple { value, .. }
        | StmtKind::Expr(value)
        | StmtKind::Assert { cond: value, .. } => collect_assigned_vars_in_expr(value, out),
        StmtKind::Return(Some(v)) => collect_assigned_vars_in_expr(v, out),
        StmtKind::While { cond, body } => {
            collect_assigned_vars_in_expr(cond, out);
            collect_assigned_vars_in_block(body, out);
        }
        StmtKind::WhileLet { value, body, .. } => {
            collect_assigned_vars_in_expr(value, out);
            collect_assigned_vars_in_block(body, out);
        }
        StmtKind::For { iter, body, .. } => {
            collect_assigned_vars_in_expr(iter, out);
            collect_assigned_vars_in_block(body, out);
        }
        _ => {}
    }
}

fn block_contains_return(block: &Block) -> bool {
    for stmt in &block.stmts {
        let has = match &stmt.kind {
            StmtKind::Return(_) => true,
            StmtKind::While { body, .. }
            | StmtKind::WhileLet { body, .. }
            | StmtKind::For { body, .. } => block_contains_return(body),
            StmtKind::Expr(e)
            | StmtKind::Let { value: e, .. }
            | StmtKind::Assign { value: e, .. } => expr_contains_return(e),
            _ => false,
        };
        if has {
            return true;
        }
    }
    block
        .tail_expr
        .as_deref()
        .is_some_and(expr_contains_return)
}

fn expr_contains_return(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Block(b) => block_contains_return(b),
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        }
        | ExprKind::IfLet {
            then_branch,
            else_branch,
            ..
        } => {
            block_contains_return(then_branch)
                || else_branch
                    .as_deref()
                    .is_some_and(expr_contains_return)
        }
        ExprKind::Match { arms, .. } => arms.iter().any(|a| expr_contains_return(&a.body)),
        _ => false,
    }
}

fn collect_assigned_vars_in_expr(expr: &Expr, out: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Block(b) => collect_assigned_vars_in_block(b, out),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_assigned_vars_in_expr(cond, out);
            collect_assigned_vars_in_block(then_branch, out);
            if let Some(el) = else_branch {
                collect_assigned_vars_in_expr(el, out);
            }
        }
        ExprKind::IfLet {
            value: inner,
            then_branch,
            else_branch,
            ..
        } => {
            collect_assigned_vars_in_expr(inner, out);
            collect_assigned_vars_in_block(then_branch, out);
            if let Some(el) = else_branch {
                collect_assigned_vars_in_expr(el, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_assigned_vars_in_expr(scrutinee, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_assigned_vars_in_expr(g, out);
                }
                collect_assigned_vars_in_expr(&arm.body, out);
            }
        }
        _ => {}
    }
}

fn merge_status(a: ProofStatus, b: ProofStatus) -> ProofStatus {
    match (a, b) {
        (ProofStatus::Refuted, _) | (_, ProofStatus::Refuted) => ProofStatus::Refuted,
        (ProofStatus::Unknown, _) | (_, ProofStatus::Unknown) => ProofStatus::Unknown,
        (ProofStatus::Proved, ProofStatus::Proved) => ProofStatus::Proved,
    }
}

struct FnVerifier<'a> {
    fn_name: String,
    checked: &'a CheckedProgram,
    obligations: Vec<ProofObligation>,
    returns: Vec<(SymEnv, Option<SymVal>)>,
    max_paths: usize,
    paths_truncated: bool,
}

impl<'a> FnVerifier<'a> {
    fn expr_ty(&self, e: &Expr) -> Ty {
        let key = (e.span.start, e.span.end);
        self.checked
            .fn_expr_types
            .get(&self.fn_name)
            .and_then(|m| m.get(&key))
            .or_else(|| self.checked.expr_types.get(&key))
            .cloned()
            .unwrap_or(Ty::I64)
    }

    fn verify_expr_safety(&mut self, expr: &Expr, env: &mut SymEnv) {
        match &expr.kind {
            ExprKind::Binary { op, left, right } => {
                self.verify_expr_safety(left, env);
                self.verify_expr_safety(right, env);
                if matches!(op, BinOp::Div | BinOp::Rem)
                    && matches!(self.expr_ty(left), Ty::I64 | Ty::U64)
                {
                    let rv = eval_sym(right, env);
                    let (status, cex, smt2) = match rv {
                        SymVal::Affine(af) => {
                            let af_c = af.clone();
                            check_affine_obligation(
                                env,
                                |neg| {
                                    neg.assume_le_zero(&af);
                                    neg.assume_le_zero(&af.neg());
                                },
                                &format!("(= {} 0)", af.to_smt2()),
                                |m| af_c.eval(m) == 0,
                            )
                        }
                        SymVal::Unknown(iv) => {
                            if iv.lo > 0 || iv.hi < 0 || iv.non_zero {
                                (ProofStatus::Proved, None, String::new())
                            } else {
                                (ProofStatus::Unknown, None, String::new())
                            }
                        }
                        SymVal::Tagged { .. } => (ProofStatus::Unknown, None, String::new()),
                    };
                    let z3_queries = if status == ProofStatus::Unknown && !smt2.is_empty() {
                        vec![smt2.clone()]
                    } else {
                        Vec::new()
                    };
                    let z3_complete = !z3_queries.is_empty();
                    self.obligations.push(ProofObligation {
                        function: self.fn_name.clone(),
                        kind: "div_by_zero".into(),
                        line: expr.span.line,
                        description: "divisor must be non-zero".into(),
                        status,
                        counterexample: cex,
                        smt2,
                        z3_queries,
                        z3_complete,
                        note: None,
                    });
                }
            }
            ExprKind::Index { target, index } => {
                self.verify_expr_safety(target, env);
                self.verify_expr_safety(index, env);
                if let Ty::Array(_, arr_len) = self.expr_ty(target)
                    && !matches!(index.kind, ExprKind::Range { .. })
                {
                    let iv = eval_sym(index, env);
                    let len_i = arr_len as i128;
                    let (status, cex, smt2) = match iv {
                        SymVal::Affine(af) => {
                            let af1 = af.clone();
                            let af2 = af.clone();
                            let combined_smt = if !env.imprecise {
                                env.build_smt2_script(&format!(
                                    "(or (< {} 0) (>= {} {}))",
                                    af.to_smt2(),
                                    af.to_smt2(),
                                    len_i
                                ))
                            } else {
                                String::new()
                            };
                            // Check `af >= 0`
                            let (s1, c1, _) = check_affine_obligation(
                                env,
                                |neg| neg.assume_le_zero(&af.add(&Affine::constant(1))),
                                &format!("(< {} 0)", af.to_smt2()),
                                |m| af1.eval(m) < 0,
                            );
                            if s1 == ProofStatus::Refuted {
                                (s1, c1, combined_smt)
                            } else {
                                // Check `af < arr_len`
                                let (s2, c2, _) = check_affine_obligation(
                                    env,
                                    |neg| {
                                        neg.assume_le_zero(
                                            &Affine::constant(len_i).sub(&af),
                                        )
                                    },
                                    &format!("(>= {} {})", af.to_smt2(), len_i),
                                    |m| af2.eval(m) >= len_i,
                                );
                                (merge_status(s1, s2), c2.or(c1), combined_smt)
                            }
                        }
                        SymVal::Unknown(rng) => {
                            if rng.lo >= 0 && rng.hi < len_i {
                                (ProofStatus::Proved, None, String::new())
                            } else {
                                (ProofStatus::Unknown, None, String::new())
                            }
                        }
                        SymVal::Tagged { .. } => (ProofStatus::Unknown, None, String::new()),
                    };
                    let z3_queries = if status == ProofStatus::Unknown && !smt2.is_empty() {
                        vec![smt2.clone()]
                    } else {
                        Vec::new()
                    };
                    let z3_complete = !z3_queries.is_empty();
                    self.obligations.push(ProofObligation {
                        function: self.fn_name.clone(),
                        kind: "bounds".into(),
                        line: expr.span.line,
                        description: format!("array index must satisfy 0 <= idx < {arr_len}"),
                        status,
                        counterexample: cex,
                        smt2,
                        z3_queries,
                        z3_complete,
                        note: None,
                    });
                }
            }
            ExprKind::Unary { operand, .. }
            | ExprKind::Ok(operand)
            | ExprKind::Err(operand)
            | ExprKind::Some(operand)
            | ExprKind::Try(operand)
            | ExprKind::Await(operand) => self.verify_expr_safety(operand, env),
            ExprKind::Call { callee, args, .. } => {
                self.verify_expr_safety(callee, env);
                for a in args {
                    self.verify_expr_safety(a, env);
                }
            }
            _ => {}
        }
    }

    fn exec_block(&mut self, block: &Block, envs: Vec<SymEnv>) -> Vec<(SymEnv, Option<SymVal>)> {
        let mut active = envs;
        for stmt in &block.stmts {
            if active.is_empty() {
                break;
            }
            active = self.exec_stmt(stmt, active);
            if active.len() > self.max_paths {
                active.truncate(self.max_paths);
                self.paths_truncated = true;
                for e in &mut active {
                    e.imprecise = true;
                }
            }
        }
        let mut out = Vec::new();
        if let Some(tail) = &block.tail_expr {
            for e in active {
                out.extend(self.exec_expr_paths(tail, e));
            }
        } else {
            for e in active {
                out.push((e, None));
            }
        }
        out
    }

    fn exec_stmt(&mut self, stmt: &Stmt, envs: Vec<SymEnv>) -> Vec<SymEnv> {
        let mut next_envs = Vec::new();
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                for e in envs {
                    for (mut e2, val) in self.exec_expr_paths(value, e) {
                        if let Some(v) = val {
                            e2.bindings.insert(name.clone(), v);
                        }
                        if let ExprKind::StructLit { fields, .. } = &value.kind {
                            for (fname, fexpr) in fields {
                                let fv = eval_sym(fexpr, &mut e2);
                                e2.bindings.insert(format!("{name}.{fname}"), fv);
                            }
                        }
                        next_envs.push(e2);
                    }
                }
            }
            StmtKind::Assign { target, value } => {
                for e in envs {
                    for (mut e2, val) in self.exec_expr_paths(value, e) {
                        if let ExprKind::Ident(n) = &target.kind
                            && let Some(v) = val
                        {
                            e2.bindings.insert(n.clone(), v);
                        }
                        next_envs.push(e2);
                    }
                }
            }
            StmtKind::Return(opt) => {
                for e in envs {
                    if let Some(rv) = opt {
                        for (e2, val) in self.exec_expr_paths(rv, e) {
                            self.returns.push((e2, val));
                        }
                    } else {
                        self.returns.push((e, None));
                    }
                }
            }
            StmtKind::Expr(ex) => {
                for e in envs {
                    for (e2, _) in self.exec_expr_paths(ex, e) {
                        next_envs.push(e2);
                    }
                }
            }
            StmtKind::While { cond, body } => {
                let mut mutated = HashSet::new();
                collect_assigned_vars_in_block(body, &mut mutated);
                if block_contains_return(body) {
                    self.paths_truncated = true;
                }
                for mut e in envs {
                    self.verify_expr_safety(cond, &mut e);
                    for v in &mutated {
                        e.bindings.insert(v.clone(), SymVal::Unknown(Interval::full()));
                    }
                    e.imprecise = true;
                    next_envs.push(e);
                }
            }
            StmtKind::WhileLet { value, body, .. } => {
                let mut mutated = HashSet::new();
                collect_assigned_vars_in_block(body, &mut mutated);
                if block_contains_return(body) {
                    self.paths_truncated = true;
                }
                for mut e in envs {
                    self.verify_expr_safety(value, &mut e);
                    for v in &mutated {
                        e.bindings.insert(v.clone(), SymVal::Unknown(Interval::full()));
                    }
                    e.imprecise = true;
                    next_envs.push(e);
                }
            }
            StmtKind::For { var, iter, body, .. } => {
                if let ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } = &iter.kind
                    && let Some(first_env) = envs.first()
                {
                    let mut tmp_s = first_env.clone();
                    let mut tmp_e = first_env.clone();
                    if let (SymVal::Affine(sa), SymVal::Affine(ea)) =
                        (eval_sym(start, &mut tmp_s), eval_sym(end, &mut tmp_e))
                        && let (Some(sv), Some(ev)) = (sa.as_const(), ea.as_const())
                    {
                        let hi = if *inclusive { ev + 1 } else { ev };
                        let count = hi - sv;
                        if (0..=16).contains(&count) {
                            let mut cur = envs;
                            for i in sv..hi {
                                let mut iter_envs = Vec::new();
                                for mut e in cur {
                                    self.verify_expr_safety(iter, &mut e);
                                    e.bindings.insert(var.clone(), SymVal::Affine(Affine::constant(i)));
                                    iter_envs.push(e);
                                }
                                let step_out = self.exec_block(body, iter_envs);
                                cur = step_out.into_iter().map(|(env, _)| env).collect();
                            }
                            next_envs.extend(cur);
                            return next_envs;
                        }
                    }
                }
                let mut mutated = HashSet::new();
                collect_assigned_vars_in_block(body, &mut mutated);
                if block_contains_return(body) {
                    self.paths_truncated = true;
                }
                for mut e in envs {
                    self.verify_expr_safety(iter, &mut e);
                    for v in &mutated {
                        e.bindings.insert(v.clone(), SymVal::Unknown(Interval::full()));
                    }
                    e.imprecise = true;
                    next_envs.push(e);
                }
            }
            StmtKind::Assert { cond, .. } => {
                for mut e in envs {
                    self.verify_expr_safety(cond, &mut e);
                    next_envs.extend(assume_cond(&e, cond, false));
                }
            }
            _ => {
                next_envs = envs;
            }
        }
        next_envs
    }

    fn exec_expr_paths(&mut self, expr: &Expr, mut env: SymEnv) -> Vec<(SymEnv, Option<SymVal>)> {
        match &expr.kind {
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.verify_expr_safety(cond, &mut env);
                let mut results = Vec::new();
                let then_envs = assume_cond(&env, cond, false);
                if !then_envs.is_empty() {
                    results.extend(self.exec_block(then_branch, then_envs));
                }
                let else_envs = assume_cond(&env, cond, true);
                if !else_envs.is_empty() {
                    if let Some(el) = else_branch {
                        for ee in else_envs {
                            results.extend(self.exec_expr_paths(el, ee));
                        }
                    } else {
                        for ee in else_envs {
                            results.push((ee, None));
                        }
                    }
                }
                results
            }
            ExprKind::Block(b) => self.exec_block(b, vec![env]),
            _ => {
                self.verify_expr_safety(expr, &mut env);
                let v = eval_sym(expr, &mut env);
                vec![(env, Some(v))]
            }
        }
    }
}

/// Statically verify contracts (`requires`/`ensures`), division safety, and fixed-array bounds
/// across all functions in `program`.
pub fn verify_program(program: &Program, checked: &CheckedProgram) -> VerifyReport {
    let mut all_obligations = Vec::new();

    for item in &program.items {
        let Item::Fn(f) = item else { continue };
        if !f.type_params.is_empty() || f.is_async {
            continue;
        }
        let Some(sig) = checked.functions.get(&f.name) else {
            continue;
        };

        let mut base = SymEnv::new();
        for (pname, pty) in &sig.params {
            if matches!(pty, Ty::I64 | Ty::U64 | Ty::Bool) {
                base.declare_param(pname, pty);
            } else if let Ty::Struct(sname) = pty
                && let Some(sdef) = checked.structs.get(sname)
            {
                for (fname, fty) in &sdef.fields {
                    if matches!(fty, Ty::I64 | Ty::U64 | Ty::Bool) {
                        base.declare_param(&format!("{pname}.{fname}"), fty);
                    }
                }
            }
        }

        // Assume all `requires` clauses
        let mut entry_envs = vec![base];
        for c in &f.contracts {
            if let Contract::Requires { expr, .. } = c {
                let mut next = Vec::new();
                for e in &entry_envs {
                    next.extend(assume_cond(e, expr, false));
                }
                entry_envs = next;
            }
        }

        let mut verifier = FnVerifier {
            fn_name: f.name.clone(),
            checked,
            obligations: Vec::new(),
            returns: Vec::new(),
            max_paths: 32,
            paths_truncated: false,
        };

        let tail_paths = verifier.exec_block(&f.body, entry_envs);
        let mut all_returns = verifier.returns;
        all_returns.extend(tail_paths);

        // Verify all `ensures` postconditions across every reachable return path
        for c in &f.contracts {
            let Contract::Ensures {
                binding,
                expr,
                span,
            } = c
            else {
                continue;
            };
            let mut overall = ProofStatus::Proved;
            let mut found_cex = None;
            let mut repr_smt2 = String::new();
            let mut z3_queries = Vec::new();
            let mut all_unknown_have_smt2 = !verifier.paths_truncated;
            for (ret_env, ret_val) in &all_returns {
                let mut check_env = ret_env.clone();
                if let Some(bname) = binding {
                    let v = ret_val
                        .clone()
                        .unwrap_or_else(|| SymVal::Unknown(Interval::full()));
                    check_env.bindings.insert(bname.clone(), v);
                }
                let (st, cex, smt2) = check_obligation_on_env(&check_env, expr);
                if !smt2.is_empty() && (st == ProofStatus::Unknown || repr_smt2.is_empty()) {
                    repr_smt2 = smt2.clone();
                }
                if st == ProofStatus::Unknown {
                    if smt2.is_empty() {
                        all_unknown_have_smt2 = false;
                    } else {
                        z3_queries.push(smt2);
                    }
                }
                overall = merge_status(overall, st);
                if cex.is_some() && found_cex.is_none() {
                    found_cex = cex;
                }
            }
            if verifier.paths_truncated && overall == ProofStatus::Proved {
                overall = ProofStatus::Unknown;
                all_unknown_have_smt2 = false;
            }
            let z3_complete = overall == ProofStatus::Unknown
                && all_unknown_have_smt2
                && !z3_queries.is_empty();
            let note = if overall == ProofStatus::Unknown {
                if z3_complete {
                    Some("unresolved by built-in interval/diff prover; try `--z3`".into())
                } else {
                    Some("uses non-linear arithmetic, loops, or match/struct expressions outside QF_LIA".into())
                }
            } else {
                None
            };
            verifier.obligations.push(ProofObligation {
                function: f.name.clone(),
                kind: "ensures".into(),
                line: span.line,
                description: format!("postcondition `ensures` at line {}", span.line),
                status: overall,
                counterexample: found_cex,
                smt2: repr_smt2,
                z3_queries,
                z3_complete,
                note,
            });
        }

        all_obligations.extend(verifier.obligations);
    }

    let proved = all_obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Proved)
        .count();
    let refuted = all_obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Refuted)
        .count();
    let unknown = all_obligations
        .iter()
        .filter(|o| o.status == ProofStatus::Unknown)
        .count();

    VerifyReport {
        obligations: all_obligations,
        proved,
        refuted,
        unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proves_transfer_struct_match_and_small_loop() {
        let src = r#"
pub struct Transfer {
    from: u64,
    to: u64,
    amount: u64,
}

pub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, str> [pure]
    requires(tx.amount > 0)
    ensures(res => match res {
        ok(next) => next == balance - tx.amount,
        err(_) => tx.amount > balance,
    })
{
    if tx.amount > balance {
        return err("insufficient_funds")
    }
    ok(balance - tx.amount)
}

pub fn loop_sum_4(x: i64) -> i64 [pure]
    requires(x >= 0)
    ensures(r => r == x + 6)
{
    let mut acc = x
    for i in 0..4 {
        acc = acc + i
    }
    acc
}
"#;
        let parsed = ia_parser::parse(src, "verify_test.ia");
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let checked = ia_typeck::check(&parsed.program, src, "verify_test.ia");
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        let report = verify_program(&parsed.program, &checked);
        assert_eq!(report.refuted, 0, "{report:#?}");
        assert_eq!(report.unknown, 0, "expected all obligations proved: {report:#?}");
        assert!(report.proved >= 2, "{report:#?}");
    }
}
