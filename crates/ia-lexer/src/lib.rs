//! Fast, zero-copy lexer for the IA programming language.
//!
//! Each token carries a `newline_before` flag so the parser can handle
//! semicolon-free syntax cleanly without explicit newline tokens polluting the grammar.

use ia_diagnostics::{Diagnostic, DiagnosticCategory, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords (all verified 1-token BPE words)
    Fn,
    Let,
    Mut,
    Type,
    Struct,
    Enum,
    Pub,
    Use,
    Trait,
    Impl,
    Extern,
    If,
    Else,
    Match,
    For,
    In,
    While,
    Return,
    Break,
    Continue,
    True,
    False,
    Ok,
    Err,
    Some,
    None,
    Requires,
    Ensures,
    Test,
    Assert,
    Async,
    Await,
    Dyn,

    // Literals & Identifiers
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StrLit(String),
    FStrLit(String),

    // Punctuation & Delimiters
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Semicolon,
    Dot,
    DotDot,
    DotDotEq,
    At,
    Question,
    /// `??`: `opt ?? default`.
    QuestionQuestion,
    Arrow,    // ->
    FatArrow, // =>
    Underscore,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    EqEq,
    Bang,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Shl,
    Shr,

    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub newline_before: bool,
}

pub struct LexResult {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lex(source: &str, file: &str) -> LexResult {
    let mut lexer = Lexer::new(source, file);
    lexer.lex_all();
    LexResult {
        tokens: lexer.tokens,
        diagnostics: lexer.diagnostics,
    }
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    file: String,
    pos: usize,
    line: usize,
    col: usize,
    saw_newline: bool,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, file: &str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            file: file.to_string(),
            pos: 0,
            line: 1,
            col: 1,
            saw_newline: false,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn advance_char(&mut self) -> Option<char> {
        let ch = self.src[self.pos..].chars().next()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(b' ') | Some(b'\t') | Some(b'\r') => {
                    self.advance_char();
                }
                Some(b'\n') => {
                    self.saw_newline = true;
                    self.advance_char();
                }
                Some(b'/') if self.peek_next() == Some(b'/') => {
                    while let Some(c) = self.peek() {
                        if c == b'\n' {
                            break;
                        }
                        self.advance_char();
                    }
                }
                Some(b'/') if self.peek_next() == Some(b'*') => {
                    let start = self.pos;
                    let start_line = self.line;
                    let start_col = self.col;
                    self.advance_char();
                    self.advance_char();
                    let mut depth = 1usize;
                    while depth > 0 {
                        match (self.peek(), self.peek_next()) {
                            (Some(b'/'), Some(b'*')) => {
                                self.advance_char();
                                self.advance_char();
                                depth += 1;
                            }
                            (Some(b'*'), Some(b'/')) => {
                                self.advance_char();
                                self.advance_char();
                                depth -= 1;
                            }
                            (Some(b'\n'), _) => {
                                self.saw_newline = true;
                                self.advance_char();
                            }
                            (Some(_), _) => {
                                self.advance_char();
                            }
                            (None, _) => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0002",
                                        DiagnosticCategory::Lexer,
                                        &self.file,
                                        Span::new(
                                            start,
                                            self.pos,
                                            start_line,
                                            start_col,
                                            self.line,
                                            self.col,
                                        ),
                                        "unterminated block comment",
                                    )
                                    .with_spec_ref("SKILL.md#comments"),
                                );
                                break;
                            }
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn lex_all(&mut self) {
        // Skip optional UTF-8 BOM (common on Windows editors/PowerShell)
        if self.src.starts_with('\u{feff}') {
            self.pos += 3;
        }
        // Skip optional Unix shebang line (`#!/usr/bin/env ia`) at start of file
        if self.peek() == Some(b'#') && self.peek_next() == Some(b'!') {
            while let Some(c) = self.peek() {
                if c == b'\n' {
                    self.saw_newline = true;
                    self.advance_char();
                    break;
                }
                self.advance_char();
            }
        }
        loop {
            self.skip_whitespace_and_comments();
            let newline_before = std::mem::take(&mut self.saw_newline);
            let start = self.pos;
            let start_line = self.line;
            let start_col = self.col;

            let Some(b) = self.peek() else {
                self.tokens.push(Token {
                    kind: TokenKind::Eof,
                    span: Span::new(start, start, start_line, start_col, start_line, start_col),
                    newline_before,
                });
                break;
            };

            let kind = match b {
                b'(' => {
                    self.advance_char();
                    TokenKind::LParen
                }
                b')' => {
                    self.advance_char();
                    TokenKind::RParen
                }
                b'{' => {
                    self.advance_char();
                    TokenKind::LBrace
                }
                b'}' => {
                    self.advance_char();
                    TokenKind::RBrace
                }
                b'[' => {
                    self.advance_char();
                    TokenKind::LBracket
                }
                b']' => {
                    self.advance_char();
                    TokenKind::RBracket
                }
                b',' => {
                    self.advance_char();
                    TokenKind::Comma
                }
                b';' => {
                    self.advance_char();
                    TokenKind::Semicolon
                }
                b'@' => {
                    self.advance_char();
                    TokenKind::At
                }
                b'?' => {
                    self.advance_char();
                    if self.peek() == Some(b'?') {
                        self.advance_char();
                        TokenKind::QuestionQuestion
                    } else {
                        TokenKind::Question
                    }
                }
                b'+' => {
                    self.advance_char();
                    TokenKind::Plus
                }
                b'*' => {
                    self.advance_char();
                    TokenKind::Star
                }
                b'/' => {
                    self.advance_char();
                    TokenKind::Slash
                }
                b'%' => {
                    self.advance_char();
                    TokenKind::Percent
                }
                b'^' => {
                    self.advance_char();
                    TokenKind::Caret
                }
                b'-' => {
                    self.advance_char();
                    if self.peek() == Some(b'>') {
                        self.advance_char();
                        TokenKind::Arrow
                    } else {
                        TokenKind::Minus
                    }
                }
                b':' => {
                    self.advance_char();
                    if self.peek() == Some(b':') {
                        self.advance_char();
                        TokenKind::ColonColon
                    } else {
                        TokenKind::Colon
                    }
                }
                b'.' => {
                    self.advance_char();
                    if self.peek() == Some(b'.') {
                        self.advance_char();
                        if self.peek() == Some(b'=') {
                            self.advance_char();
                            TokenKind::DotDotEq
                        } else {
                            TokenKind::DotDot
                        }
                    } else {
                        TokenKind::Dot
                    }
                }
                b'=' => {
                    self.advance_char();
                    match self.peek() {
                        Some(b'=') => {
                            self.advance_char();
                            TokenKind::EqEq
                        }
                        Some(b'>') => {
                            self.advance_char();
                            TokenKind::FatArrow
                        }
                        _ => TokenKind::Eq,
                    }
                }
                b'!' => {
                    self.advance_char();
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                b'<' => {
                    self.advance_char();
                    match self.peek() {
                        Some(b'=') => {
                            self.advance_char();
                            TokenKind::LtEq
                        }
                        Some(b'<') => {
                            self.advance_char();
                            TokenKind::Shl
                        }
                        _ => TokenKind::Lt,
                    }
                }
                b'>' => {
                    self.advance_char();
                    match self.peek() {
                        Some(b'=') => {
                            self.advance_char();
                            TokenKind::GtEq
                        }
                        Some(b'>') => {
                            self.advance_char();
                            TokenKind::Shr
                        }
                        _ => TokenKind::Gt,
                    }
                }
                b'&' => {
                    self.advance_char();
                    if self.peek() == Some(b'&') {
                        self.advance_char();
                        TokenKind::AmpAmp
                    } else {
                        TokenKind::Amp
                    }
                }
                b'|' => {
                    self.advance_char();
                    if self.peek() == Some(b'|') {
                        self.advance_char();
                        TokenKind::PipePipe
                    } else {
                        TokenKind::Pipe
                    }
                }
                b'"' => self.lex_string(start, start_line, start_col),
                b'f' if self.peek_next() == Some(b'"') => {
                    self.lex_fstring(start, start_line, start_col)
                }
                b'0'..=b'9' => self.lex_number(start, start_line, start_col),
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.lex_ident_or_keyword(start),
                _ => {
                    let ch = self.advance_char().unwrap_or('?');
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0001",
                            DiagnosticCategory::Lexer,
                            &self.file,
                            Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                            format!("unexpected character `{ch}`"),
                        )
                        .with_spec_ref("SKILL.md#syntax"),
                    );
                    continue;
                }
            };

            self.tokens.push(Token {
                kind,
                span: Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                newline_before,
            });
        }
    }

    fn lex_string(&mut self, start: usize, start_line: usize, start_col: usize) -> TokenKind {
        self.advance_char(); // opening "
        let mut out = String::new();
        loop {
            match self.advance_char() {
                Some('"') => break,
                Some('\\') => match self.advance_char() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('0') => out.push('\0'),
                    Some(other) => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0003",
                            DiagnosticCategory::Lexer,
                            &self.file,
                            Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                            format!("unknown escape sequence `\\{other}`"),
                        ));
                        out.push(other);
                    }
                    None => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0004",
                            DiagnosticCategory::Lexer,
                            &self.file,
                            Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                            "unterminated string literal",
                        ));
                        break;
                    }
                },
                Some(ch) => out.push(ch),
                None => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0004",
                        DiagnosticCategory::Lexer,
                        &self.file,
                        Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                        "unterminated string literal",
                    ));
                    break;
                }
            }
        }
        TokenKind::StrLit(out)
    }

    fn lex_fstring(&mut self, start: usize, start_line: usize, start_col: usize) -> TokenKind {
        self.advance_char(); // `f`
        self.advance_char(); // opening `"`
        let mut out = String::new();
        let mut brace_depth = 0usize;
        let mut in_inner_str = false;
        loop {
            match self.advance_char() {
                Some('"') if brace_depth == 0 => break,
                Some('"') => {
                    in_inner_str = !in_inner_str;
                    out.push('"');
                }
                Some('\\') if brace_depth == 0 => match self.advance_char() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('0') => out.push('\0'),
                    Some(other) => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0003",
                            DiagnosticCategory::Lexer,
                            &self.file,
                            Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                            format!("unknown escape sequence `\\{other}`"),
                        ));
                        out.push(other);
                    }
                    None => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0004",
                            DiagnosticCategory::Lexer,
                            &self.file,
                            Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                            "unterminated format string literal",
                        ));
                        break;
                    }
                },
                Some('\\') => {
                    out.push('\\');
                    if let Some(next_ch) = self.advance_char() {
                        out.push(next_ch);
                    }
                }
                Some('{') if !in_inner_str => {
                    if brace_depth == 0 && self.peek() == Some(b'{') {
                        self.advance_char();
                        out.push_str("{{");
                    } else {
                        brace_depth += 1;
                        out.push('{');
                    }
                }
                Some('}') if !in_inner_str => {
                    if brace_depth == 0 && self.peek() == Some(b'}') {
                        self.advance_char();
                        out.push_str("}}");
                    } else {
                        brace_depth = brace_depth.saturating_sub(1);
                        out.push('}');
                    }
                }
                Some(ch) => out.push(ch),
                None => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0004",
                        DiagnosticCategory::Lexer,
                        &self.file,
                        Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                        "unterminated format string literal",
                    ));
                    break;
                }
            }
        }
        TokenKind::FStrLit(out)
    }

    fn lex_number(&mut self, start: usize, start_line: usize, start_col: usize) -> TokenKind {
        if self.peek() == Some(b'0') && matches!(self.peek_next(), Some(b'x') | Some(b'X')) {
            self.advance_char();
            self.advance_char();
            let hex_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_hexdigit() || b == b'_' {
                    self.advance_char();
                } else {
                    break;
                }
            }
            let cleaned: String = self.src[hex_start..self.pos]
                .chars()
                .filter(|c| *c != '_')
                .collect();
            return match i64::from_str_radix(&cleaned, 16) {
                Ok(v) => TokenKind::IntLit(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0005",
                        DiagnosticCategory::Lexer,
                        &self.file,
                        Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                        format!("invalid hexadecimal literal `0x{cleaned}`"),
                    ));
                    TokenKind::IntLit(0)
                }
            };
        }

        let after_dot = self
            .tokens
            .last()
            .is_some_and(|t| matches!(t.kind, TokenKind::Dot));
        let mut is_float = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'_' {
                self.advance_char();
            } else if b == b'.'
                && !after_dot
                && !is_float
                && self.peek_next().is_some_and(|n| n.is_ascii_digit())
            {
                is_float = true;
                self.advance_char();
            } else {
                break;
            }
        }

        let cleaned: String = self.src[start..self.pos]
            .chars()
            .filter(|c| *c != '_')
            .collect();

        if is_float {
            match cleaned.parse::<f64>() {
                Ok(v) => TokenKind::FloatLit(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0006",
                        DiagnosticCategory::Lexer,
                        &self.file,
                        Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                        format!("invalid float literal `{cleaned}`"),
                    ));
                    TokenKind::FloatLit(0.0)
                }
            }
        } else {
            match cleaned.parse::<i64>() {
                Ok(v) => TokenKind::IntLit(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0005",
                        DiagnosticCategory::Lexer,
                        &self.file,
                        Span::new(start, self.pos, start_line, start_col, self.line, self.col),
                        format!("integer literal `{cleaned}` out of i64 range"),
                    ));
                    TokenKind::IntLit(0)
                }
            }
        }
    }

    fn lex_ident_or_keyword(&mut self, start: usize) -> TokenKind {
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.advance_char();
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        match text {
            "_" => TokenKind::Underscore,
            "fn" => TokenKind::Fn,
            "let" => TokenKind::Let,
            "mut" => TokenKind::Mut,
            "type" => TokenKind::Type,
            "struct" => TokenKind::Struct,
            "enum" => TokenKind::Enum,
            "pub" => TokenKind::Pub,
            "use" => TokenKind::Use,
            "trait" => TokenKind::Trait,
            "impl" => TokenKind::Impl,
            "extern" => TokenKind::Extern,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "match" => TokenKind::Match,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "while" => TokenKind::While,
            "return" => TokenKind::Return,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "ok" => TokenKind::Ok,
            "err" => TokenKind::Err,
            "some" => TokenKind::Some,
            "none" => TokenKind::None,
            "requires" => TokenKind::Requires,
            "ensures" => TokenKind::Ensures,
            "test" => TokenKind::Test,
            "assert" => TokenKind::Assert,
            "async" => TokenKind::Async,
            "await" => TokenKind::Await,
            "dyn" => TokenKind::Dyn,
            _ => TokenKind::Ident(text.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_function_with_effects_and_contracts() {
        let src = r#"
pub fn add(a: i64, b: i64) -> i64 [pure]
    requires(a >= 0)
{
    a + b
}
"#;
        let res = lex(src, "test.ia");
        assert!(res.diagnostics.is_empty());
        assert!(matches!(res.tokens[0].kind, TokenKind::Pub));
        assert!(matches!(res.tokens[1].kind, TokenKind::Fn));
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn distinguishes_range_from_float() {
        let res = lex("0..10 3.14", "range.ia");
        assert!(res.diagnostics.is_empty());
        assert_eq!(res.tokens[0].kind, TokenKind::IntLit(0));
        assert_eq!(res.tokens[1].kind, TokenKind::DotDot);
        assert_eq!(res.tokens[2].kind, TokenKind::IntLit(10));
        assert_eq!(res.tokens[3].kind, TokenKind::FloatLit(3.14));
    }

    #[test]
    fn lexes_fstring_and_v2_keywords() {
        let res = lex("trait impl extern f\"hi {name} {{ok}}\"", "v2.ia");
        assert!(res.diagnostics.is_empty());
        assert_eq!(res.tokens[0].kind, TokenKind::Trait);
        assert_eq!(res.tokens[1].kind, TokenKind::Impl);
        assert_eq!(res.tokens[2].kind, TokenKind::Extern);
        assert_eq!(
            res.tokens[3].kind,
            TokenKind::FStrLit("hi {name} {{ok}}".to_string())
        );
    }

    #[test]
    fn skips_utf8_bom_and_shebang() {
        let res = lex("\u{feff}#!/usr/bin/env ia\npub fn main() [io] {}\n", "win.ia");
        assert!(res.diagnostics.is_empty(), "diags: {:?}", res.diagnostics);
        assert_eq!(res.tokens[0].kind, TokenKind::Pub);
        assert_eq!(res.tokens[1].kind, TokenKind::Fn);
    }
}
