//! Structured diagnostics designed for both humans and AI coding agents.
//!
//! Every diagnostic carries a stable error code, exact source span, optional
//! expected/found metadata, in-scope alternatives (to prevent LLM hallucination),
//! concrete suggested patches, and a specification reference.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Source span with byte offsets and 1-indexed line/column coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

impl Span {
    pub const fn new(
        start: usize,
        end: usize,
        line: usize,
        col: usize,
        end_line: usize,
        end_col: usize,
    ) -> Self {
        Self {
            start,
            end,
            line,
            col,
            end_line,
            end_col,
        }
    }

    pub const fn merge(self, other: Self) -> Self {
        Self {
            start: self.start,
            end: other.end,
            line: self.line,
            col: self.col,
            end_line: other.end_line,
            end_col: other.end_col,
        }
    }
}

/// High-level diagnostic category for machine consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCategory {
    Lexer,
    Syntax,
    TypeError,
    NameResolution,
    EffectViolation,
    ContractError,
    Exhaustiveness,
    Codegen,
    Runtime,
}

/// Severity level of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

/// Actionable text replacement patch an AI agent or IDE can apply directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedPatch {
    pub description: String,
    pub line: usize,
    pub replace: String,
    pub with: String,
}

/// A single structured compiler diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub category: DiagnosticCategory,
    pub file: String,
    pub span: Span,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_scope_alternatives: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_patches: Vec<SuggestedPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_ref: Option<String>,
}

impl Diagnostic {
    pub fn error(
        code: impl Into<String>,
        category: DiagnosticCategory,
        file: impl Into<String>,
        span: Span,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            category,
            file: file.into(),
            span,
            message: message.into(),
            expected: None,
            found: None,
            in_scope_alternatives: Vec::new(),
            suggested_patches: Vec::new(),
            spec_ref: None,
        }
    }

    pub fn with_expected_found(
        mut self,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) -> Self {
        self.expected = Some(expected.into());
        self.found = Some(found.into());
        self
    }

    pub fn with_alternatives(mut self, alternatives: Vec<String>) -> Self {
        self.in_scope_alternatives = alternatives;
        self
    }

    pub fn with_patch(mut self, patch: SuggestedPatch) -> Self {
        self.suggested_patches.push(patch);
        self
    }

    pub fn with_spec_ref(mut self, spec_ref: impl Into<String>) -> Self {
        self.spec_ref = Some(spec_ref.into());
        self
    }

    /// Render a readable terminal report with source excerpt and caret highlight.
    pub fn render_human(&self, source: &str) -> String {
        let mut out = String::new();
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        out.push_str(&format!("{}[{}]: {}\n", sev, self.code, self.message));
        out.push_str(&format!(
            "  --> {}:{}:{}\n",
            self.file, self.span.line, self.span.col
        ));

        if self.span.line >= 1 {
            if let Some(line_str) = source.lines().nth(self.span.line - 1) {
                let line_num = self.span.line.to_string();
                let pad = " ".repeat(line_num.len());
                out.push_str(&format!(" {} |\n", pad));
                out.push_str(&format!(" {} | {}\n", line_num, line_str));
                let col_offset = self.span.col.saturating_sub(1);
                let caret_len = if self.span.end_line == self.span.line
                    && self.span.end_col > self.span.col
                {
                    self.span.end_col - self.span.col
                } else {
                    1
                };
                out.push_str(&format!(
                    " {} | {}{}\n",
                    pad,
                    " ".repeat(col_offset),
                    "^".repeat(caret_len.max(1))
                ));
            }
        }

        if let (Some(exp), Some(fnd)) = (&self.expected, &self.found) {
            out.push_str(&format!("   = expected: {}\n   = found:    {}\n", exp, fnd));
        }
        if !self.in_scope_alternatives.is_empty() {
            out.push_str(&format!(
                "   = did you mean: {}\n",
                self.in_scope_alternatives.join(", ")
            ));
        }
        for patch in &self.suggested_patches {
            out.push_str(&format!(
                "   = help (line {}): {} -> `{}`\n",
                patch.line, patch.description, patch.with
            ));
        }
        if let Some(spec) = &self.spec_ref {
            out.push_str(&format!("   = spec: {}\n", spec));
        }
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: [{}] {}",
            self.file, self.span.line, self.span.col, self.code, self.message
        )
    }
}

/// Top-level JSON report emitted by `ia check --json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub ok: bool,
    pub diagnostics: Vec<Diagnostic>,
}

impl DiagnosticReport {
    pub fn from_diagnostics(diagnostics: Vec<Diagnostic>) -> Self {
        let ok = !diagnostics.iter().any(|d| d.severity == Severity::Error);
        Self { ok, diagnostics }
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{\"ok\":false}".to_string())
    }
}

/// Compute Levenshtein edit distance to suggest valid in-scope identifiers.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let (m, n) = (a_chars.len(), b_chars.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1)
                .min(curr[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Return up to `max_results` closest candidate names from `candidates`.
pub fn closest_matches<'a, I>(target: &str, candidates: I, max_results: usize) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let max_dist = (target.len() / 2).max(2);
    let mut scored: Vec<(usize, String)> = candidates
        .into_iter()
        .filter(|c| *c != target)
        .filter_map(|c| {
            let d = levenshtein(target, c);
            if d <= max_dist || c.starts_with(target) || target.starts_with(c) {
                Some((d, c.to_string()))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.dedup_by(|a, b| a.1 == b.1);
    scored.into_iter().take(max_results).map(|(_, s)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_closest_in_scope_names() {
        let matches = closest_matches("balnce", ["balance", "amount", "transfer", "ban"], 3);
        assert_eq!(matches.first().map(String::as_str), Some("balance"));
    }

    #[test]
    fn renders_json_and_human() {
        let diag = Diagnostic::error(
            "E0302",
            DiagnosticCategory::EffectViolation,
            "app.ia",
            Span::new(0, 5, 1, 1, 1, 6),
            "pure function cannot call [io] function",
        )
        .with_expected_found("[pure]", "[io]")
        .with_spec_ref("SKILL.md#effects");

        let report = DiagnosticReport::from_diagnostics(vec![diag.clone()]);
        assert!(!report.ok);
        let json = report.to_json_pretty();
        assert!(json.contains("E0302"));
        assert!(json.contains("effect_violation"));

        let human = diag.render_human("print(42)\n");
        assert!(human.contains("error[E0302]"));
        assert!(human.contains("^^^^^"));
    }
}
