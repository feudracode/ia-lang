//! Recursive-descent + Pratt expression parser for the IA programming language.
//!
//! Includes AI-first syntax mistake recovery (e.g., detecting `function`/`def`/`null`
//! and emitting concrete suggested patches with `SKILL.md` references).

use ia_ast::*;
use ia_diagnostics::{Diagnostic, DiagnosticCategory, Span, SuggestedPatch};
use ia_lexer::{Token, TokenKind};

pub struct ParseResult {
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(source: &str, file: &str) -> ParseResult {
    let lexed = ia_lexer::lex(source, file);
    let mut parser = Parser {
        source,
        file: file.to_string(),
        tokens: lexed.tokens,
        pos: 0,
        diagnostics: lexed.diagnostics,
    };
    let program = parser.parse_program();
    ParseResult {
        program,
        diagnostics: parser.diagnostics,
    }
}

struct Parser<'a> {
    source: &'a str,
    file: String,
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn is_eof(&self) -> bool {
        matches!(self.cur().kind, TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if &self.cur().kind == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_semis(&mut self) {
        while matches!(self.cur().kind, TokenKind::Semicolon) {
            self.advance();
        }
    }

    fn line_text(&self, line: usize) -> String {
        if line >= 1 {
            self.source.lines().nth(line - 1).unwrap_or("").to_string()
        } else {
            String::new()
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> Result<Token, ()> {
        if &self.cur().kind == expected {
            Ok(self.advance())
        } else {
            let tok = self.cur().clone();
            self.diagnostics.push(
                Diagnostic::error(
                    "E0100",
                    DiagnosticCategory::Syntax,
                    &self.file,
                    tok.span,
                    format!("expected {label}, found `{:?}`", tok.kind),
                )
                .with_expected_found(label, format!("{:?}", tok.kind))
                .with_spec_ref("SKILL.md#syntax"),
            );
            Err(())
        }
    }

    fn expect_ident(&mut self, label: &str) -> Result<(String, Span), ()> {
        match &self.cur().kind {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.advance().span;
                Ok((name, span))
            }
            _ => {
                let tok = self.cur().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        tok.span,
                        format!("expected {label}, found `{:?}`", tok.kind),
                    )
                    .with_spec_ref("SKILL.md#syntax"),
                );
                Err(())
            }
        }
    }

    fn synchronize_item(&mut self) {
        while !self.is_eof() {
            if matches!(
                self.cur().kind,
                TokenKind::Pub
                    | TokenKind::Fn
                    | TokenKind::Struct
                    | TokenKind::Enum
                    | TokenKind::Type
                    | TokenKind::Use
                    | TokenKind::Test
                    | TokenKind::At
            ) {
                break;
            }
            self.advance();
        }
    }

    fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        while !self.is_eof() {
            self.eat_semis();
            if self.is_eof() {
                break;
            }
            match self.parse_item() {
                Ok(item) => items.push(item),
                Err(()) => {
                    self.advance();
                    self.synchronize_item();
                }
            }
        }
        Program { items }
    }

    fn parse_attrs(&mut self) -> Result<Vec<Attr>, ()> {
        let mut attrs = Vec::new();
        while self.eat(&TokenKind::At) {
            let start = self.tokens[self.pos - 1].span;
            let (name, mut end_span) = self.expect_ident("attribute name")?;
            let mut args = Vec::new();
            if self.eat(&TokenKind::LParen) {
                while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                    let (arg, _) = self.expect_ident("attribute argument")?;
                    args.push(arg);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                end_span = self.expect(&TokenKind::RParen, "`)`")?.span;
            }
            attrs.push(Attr {
                name,
                args,
                span: start.merge(end_span),
            });
        }
        Ok(attrs)
    }

    fn parse_item(&mut self) -> Result<Item, ()> {
        let attrs = self.parse_attrs()?;
        let is_pub = self.eat(&TokenKind::Pub);

        // AI-First helpful error for `function` or `def`
        if let TokenKind::Ident(word) = &self.cur().kind
            && matches!(word.as_str(), "function" | "func" | "def")
        {
            let tok = self.cur().clone();
            let line = self.line_text(tok.span.line);
            self.diagnostics.push(
                Diagnostic::error(
                    "E0101",
                    DiagnosticCategory::Syntax,
                    &self.file,
                    tok.span,
                    format!("IA uses `fn` to declare functions, not `{word}`"),
                )
                .with_expected_found("fn", word.clone())
                .with_patch(SuggestedPatch {
                    description: format!("Replace `{word}` with `fn`"),
                    line: tok.span.line,
                    replace: line.clone(),
                    with: line.replacen(word, "fn", 1),
                })
                .with_spec_ref("SKILL.md#functions"),
            );
            self.advance();
            return self
                .parse_fn_after_kw(attrs, is_pub, tok.span)
                .map(|f| Item::Fn(Box::new(f)));
        }

        match &self.cur().kind {
            TokenKind::Fn => {
                let start = self.advance().span;
                Ok(Item::Fn(Box::new(
                    self.parse_fn_after_kw(attrs, is_pub, start)?,
                )))
            }
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct(attrs, is_pub)?)),
            TokenKind::Enum => Ok(Item::Enum(self.parse_enum(attrs, is_pub)?)),
            TokenKind::Type => Ok(Item::TypeAlias(self.parse_type_alias(is_pub)?)),
            TokenKind::Use => Ok(Item::Use(self.parse_use()?)),
            TokenKind::Test => Ok(Item::Test(self.parse_test()?)),
            _ => {
                let tok = self.cur().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        tok.span,
                        format!(
                            "expected top-level item (`fn`, `struct`, `enum`, `type`, `use`, `test`), found `{:?}`",
                            tok.kind
                        ),
                    )
                    .with_spec_ref("SKILL.md#syntax"),
                );
                Err(())
            }
        }
    }

    fn parse_type_params(&mut self) -> Result<Vec<String>, ()> {
        let mut params = Vec::new();
        if self.eat(&TokenKind::Lt) {
            while !matches!(self.cur().kind, TokenKind::Gt | TokenKind::Eof) {
                let (p, _) = self.expect_ident("type parameter")?;
                params.push(p);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Gt, "`>`")?;
        }
        Ok(params)
    }

    fn parse_use(&mut self) -> Result<UseDecl, ()> {
        let start = self.advance().span; // `use`
        let mut path = Vec::new();
        let (first, mut end_span) = self.expect_ident("module path")?;
        path.push(first);
        let mut items = Vec::new();
        while self.eat(&TokenKind::ColonColon) {
            if self.eat(&TokenKind::LBrace) {
                while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                    let (it, _) = self.expect_ident("imported symbol")?;
                    items.push(it);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                end_span = self.expect(&TokenKind::RBrace, "`}`")?.span;
                break;
            } else {
                let (seg, sp) = self.expect_ident("path segment")?;
                path.push(seg);
                end_span = sp;
            }
        }
        Ok(UseDecl {
            path,
            items,
            span: start.merge(end_span),
        })
    }

    fn parse_type_alias(&mut self, is_pub: bool) -> Result<TypeAlias, ()> {
        let start = self.advance().span; // `type`
        let (name, _) = self.expect_ident("type alias name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::Eq, "`=`")?;
        let target = self.parse_type_expr()?;
        let span = start.merge(target.span);
        Ok(TypeAlias {
            is_pub,
            name,
            type_params,
            target,
            span,
        })
    }

    fn parse_struct(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<StructDecl, ()> {
        let start = self.advance().span; // `struct`
        let (name, _) = self.expect_ident("struct name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut fields = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (fname, fstart) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let fty = self.parse_type_expr()?;
            let fspan = fstart.merge(fty.span);
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                span: fspan,
            });
            self.eat(&TokenKind::Comma);
            self.eat_semis();
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(StructDecl {
            attrs,
            is_pub,
            name,
            type_params,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_enum(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<EnumDecl, ()> {
        let start = self.advance().span; // `enum`
        let (name, _) = self.expect_ident("enum name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut variants = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (vname, vstart) = self.expect_ident("variant name")?;
            let mut fields = Vec::new();
            let mut vend = vstart;
            if self.eat(&TokenKind::LParen) {
                while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                    fields.push(self.parse_type_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                vend = self.expect(&TokenKind::RParen, "`)`")?.span;
            }
            variants.push(VariantDecl {
                name: vname,
                fields,
                span: vstart.merge(vend),
            });
            self.eat(&TokenKind::Comma);
            self.eat_semis();
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(EnumDecl {
            attrs,
            is_pub,
            name,
            type_params,
            variants,
            span: start.merge(end),
        })
    }

    fn parse_fn_after_kw(
        &mut self,
        attrs: Vec<Attr>,
        is_pub: bool,
        start: Span,
    ) -> Result<FnDecl, ()> {
        let (name, _) = self.expect_ident("function name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut params = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
            let (pname, pstart) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let pty = self.parse_type_expr()?;
            let pspan = pstart.merge(pty.span);
            params.push(Param {
                name: pname,
                ty: pty,
                span: pspan,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let mut sig_end = self.expect(&TokenKind::RParen, "`)`")?.span;

        let return_type = if self.eat(&TokenKind::Arrow) {
            let rt = self.parse_type_expr()?;
            sig_end = rt.span;
            Some(rt)
        } else {
            None
        };

        let (effects, effects_explicit) = if self.eat(&TokenKind::LBracket) {
            let mut effs = Vec::new();
            while !matches!(self.cur().kind, TokenKind::RBracket | TokenKind::Eof) {
                let (eff_name, esp) = self.expect_ident("effect name (`pure`, `io`, `fs`, `net`, `unsafe`)")?;
                match eff_name.as_str() {
                    "pure" => effs.push(Effect::Pure),
                    "io" => effs.push(Effect::Io),
                    "fs" => effs.push(Effect::Fs),
                    "net" => effs.push(Effect::Net),
                    "unsafe" => effs.push(Effect::Unsafe),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0301",
                                DiagnosticCategory::EffectViolation,
                                &self.file,
                                esp,
                                format!("unknown effect `{other}`"),
                            )
                            .with_alternatives(vec![
                                "pure".into(),
                                "io".into(),
                                "fs".into(),
                                "net".into(),
                                "unsafe".into(),
                            ])
                            .with_spec_ref("SKILL.md#effects"),
                        );
                    }
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            sig_end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            (EffectSet::from_effects(effs), true)
        } else {
            (EffectSet::pure(), false)
        };

        let mut contracts = Vec::new();
        loop {
            match self.cur().kind {
                TokenKind::Requires => {
                    let cstart = self.advance().span;
                    self.expect(&TokenKind::LParen, "`(`")?;
                    let expr = self.parse_expr(true)?;
                    let cend = self.expect(&TokenKind::RParen, "`)`")?.span;
                    contracts.push(Contract::Requires {
                        expr,
                        span: cstart.merge(cend),
                    });
                }
                TokenKind::Ensures => {
                    let cstart = self.advance().span;
                    self.expect(&TokenKind::LParen, "`(`")?;
                    let binding = if let (TokenKind::Ident(b), TokenKind::FatArrow) =
                        (&self.cur().kind, &self.peek(1).kind)
                    {
                        let b = b.clone();
                        self.advance();
                        self.advance();
                        Some(b)
                    } else {
                        None
                    };
                    let expr = self.parse_expr(true)?;
                    let cend = self.expect(&TokenKind::RParen, "`)`")?.span;
                    contracts.push(Contract::Ensures {
                        binding,
                        expr,
                        span: cstart.merge(cend),
                    });
                }
                _ => break,
            }
        }

        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(FnDecl {
            attrs,
            is_pub,
            name,
            type_params,
            params,
            return_type,
            effects,
            effects_explicit,
            contracts,
            body,
            span,
            sig_span: start.merge(sig_end),
        })
    }

    fn parse_test(&mut self) -> Result<TestDecl, ()> {
        let start = self.advance().span; // `test`
        let name = match &self.cur().kind {
            TokenKind::StrLit(s) => {
                let s = s.clone();
                self.advance();
                s
            }
            _ => {
                let tok = self.cur().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        tok.span,
                        "expected test name string literal after `test`",
                    )
                    .with_spec_ref("SKILL.md#tests"),
                );
                return Err(());
            }
        };
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(TestDecl { name, body, span })
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, ()> {
        if self.eat(&TokenKind::LParen) {
            let start = self.tokens[self.pos - 1].span;
            let end = self.expect(&TokenKind::RParen, "`)`")?.span;
            return Ok(TypeExpr {
                kind: TypeExprKind::Unit,
                span: start.merge(end),
            });
        }
        let (name, start) = self.expect_ident("type name")?;
        if name == "unit" {
            return Ok(TypeExpr {
                kind: TypeExprKind::Unit,
                span: start,
            });
        }
        if self.eat(&TokenKind::Lt) {
            let mut args = Vec::new();
            while !matches!(self.cur().kind, TokenKind::Gt | TokenKind::Eof) {
                args.push(self.parse_type_expr()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            let end = self.expect(&TokenKind::Gt, "`>`")?.span;
            Ok(TypeExpr {
                kind: TypeExprKind::Generic { name, args },
                span: start.merge(end),
            })
        } else {
            Ok(TypeExpr {
                kind: TypeExprKind::Named(name),
                span: start,
            })
        }
    }

    fn parse_block(&mut self) -> Result<Block, ()> {
        let start = self.expect(&TokenKind::LBrace, "`{`")?.span;
        let mut stmts = Vec::new();
        let mut tail_expr: Option<Box<Expr>> = None;

        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semis();
            if matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            match self.cur().kind {
                TokenKind::Let
                | TokenKind::Return
                | TokenKind::For
                | TokenKind::While
                | TokenKind::Break
                | TokenKind::Continue
                | TokenKind::Assert => {
                    let stmt = self.parse_stmt()?;
                    stmts.push(stmt);
                }
                _ => {
                    let expr = self.parse_expr(true)?;
                    if self.eat(&TokenKind::Eq) {
                        let value = self.parse_expr(true)?;
                        let span = expr.span.merge(value.span);
                        stmts.push(Stmt {
                            kind: StmtKind::Assign {
                                target: expr,
                                value,
                            },
                            span,
                        });
                    } else {
                        let had_semi = self.eat(&TokenKind::Semicolon);
                        if !had_semi && matches!(self.cur().kind, TokenKind::RBrace) {
                            tail_expr = Some(Box::new(expr));
                        } else {
                            let span = expr.span;
                            stmts.push(Stmt {
                                kind: StmtKind::Expr(expr),
                                span,
                            });
                        }
                    }
                }
            }
            self.eat_semis();
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(Block {
            stmts,
            tail_expr,
            span: start.merge(end),
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        match self.cur().kind {
            TokenKind::Let => {
                let start = self.advance().span;
                let is_mut = self.eat(&TokenKind::Mut);
                let name = if self.eat(&TokenKind::Underscore) {
                    "_".to_string()
                } else {
                    self.expect_ident("variable name")?.0
                };
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                self.expect(&TokenKind::Eq, "`=`")?;
                let value = self.parse_expr(true)?;
                let span = start.merge(value.span);
                Ok(Stmt {
                    kind: StmtKind::Let {
                        is_mut,
                        name,
                        ty,
                        value,
                    },
                    span,
                })
            }
            TokenKind::Return => {
                let start = self.advance().span;
                if matches!(
                    self.cur().kind,
                    TokenKind::RBrace | TokenKind::Semicolon | TokenKind::Eof
                ) || self.cur().newline_before
                {
                    Ok(Stmt {
                        kind: StmtKind::Return(None),
                        span: start,
                    })
                } else {
                    let expr = self.parse_expr(true)?;
                    let span = start.merge(expr.span);
                    Ok(Stmt {
                        kind: StmtKind::Return(Some(expr)),
                        span,
                    })
                }
            }
            TokenKind::For => {
                let start = self.advance().span;
                let (var, _) = self.expect_ident("loop variable")?;
                self.expect(&TokenKind::In, "`in`")?;
                let iter = self.parse_expr(false)?;
                let body = self.parse_block()?;
                let span = start.merge(body.span);
                Ok(Stmt {
                    kind: StmtKind::For { var, iter, body },
                    span,
                })
            }
            TokenKind::While => {
                let start = self.advance().span;
                let cond = self.parse_expr(false)?;
                let body = self.parse_block()?;
                let span = start.merge(body.span);
                Ok(Stmt {
                    kind: StmtKind::While { cond, body },
                    span,
                })
            }
            TokenKind::Break => {
                let span = self.advance().span;
                Ok(Stmt {
                    kind: StmtKind::Break,
                    span,
                })
            }
            TokenKind::Continue => {
                let span = self.advance().span;
                Ok(Stmt {
                    kind: StmtKind::Continue,
                    span,
                })
            }
            TokenKind::Assert => {
                let start = self.advance().span;
                let cond = self.parse_expr(true)?;
                let mut end = cond.span;
                let message = if self.eat(&TokenKind::Comma) {
                    if let TokenKind::StrLit(msg) = &self.cur().kind {
                        let m = msg.clone();
                        end = self.advance().span;
                        Some(m)
                    } else {
                        None
                    }
                } else {
                    None
                };
                Ok(Stmt {
                    kind: StmtKind::Assert { cond, message },
                    span: start.merge(end),
                })
            }
            _ => {
                let expr = self.parse_expr(true)?;
                let span = expr.span;
                Ok(Stmt {
                    kind: StmtKind::Expr(expr),
                    span,
                })
            }
        }
    }

    fn parse_expr(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        self.parse_prec(1, allow_struct_lit)
    }

    fn parse_prec(&mut self, min_prec: u8, allow_struct_lit: bool) -> Result<Expr, ()> {
        let mut lhs = self.parse_unary(allow_struct_lit)?;

        // Range `start..end`
        if min_prec <= 1 && self.eat(&TokenKind::DotDot) {
            let rhs = self.parse_prec(2, allow_struct_lit)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Range {
                    start: Box::new(lhs),
                    end: Box::new(rhs),
                },
                span,
            };
        }

        while let Some((op, prec)) = Self::infix_op(&self.cur().kind) {
            if prec < min_prec || self.cur().newline_before {
                break;
            }
            self.advance();
            let rhs = self.parse_prec(prec + 1, allow_struct_lit)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }

        Ok(lhs)
    }

    fn infix_op(kind: &TokenKind) -> Option<(BinOp, u8)> {
        match kind {
            TokenKind::PipePipe => Some((BinOp::Or, 2)),
            TokenKind::AmpAmp => Some((BinOp::And, 3)),
            TokenKind::Pipe => Some((BinOp::BitOr, 4)),
            TokenKind::Caret => Some((BinOp::BitXor, 5)),
            TokenKind::Amp => Some((BinOp::BitAnd, 6)),
            TokenKind::EqEq => Some((BinOp::Eq, 7)),
            TokenKind::BangEq => Some((BinOp::Ne, 7)),
            TokenKind::Lt => Some((BinOp::Lt, 8)),
            TokenKind::LtEq => Some((BinOp::Le, 8)),
            TokenKind::Gt => Some((BinOp::Gt, 8)),
            TokenKind::GtEq => Some((BinOp::Ge, 8)),
            TokenKind::Shl => Some((BinOp::Shl, 9)),
            TokenKind::Shr => Some((BinOp::Shr, 9)),
            TokenKind::Plus => Some((BinOp::Add, 10)),
            TokenKind::Minus => Some((BinOp::Sub, 10)),
            TokenKind::Star => Some((BinOp::Mul, 11)),
            TokenKind::Slash => Some((BinOp::Div, 11)),
            TokenKind::Percent => Some((BinOp::Rem, 11)),
            _ => None,
        }
    }

    fn parse_unary(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        match self.cur().kind {
            TokenKind::Minus => {
                let start = self.advance().span;
                let operand = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                let start = self.advance().span;
                let operand = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            _ => self.parse_postfix(allow_struct_lit),
        }
    }

    fn parse_postfix(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        let mut expr = self.parse_primary(allow_struct_lit)?;
        loop {
            if self.cur().newline_before {
                break;
            }
            match self.cur().kind {
                TokenKind::LParen => {
                    self.advance();
                    let mut args = Vec::new();
                    while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_expr(true)?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.advance();
                    let (field, fspan) = self.expect_ident("field name")?;
                    let span = expr.span.merge(fspan);
                    expr = Expr {
                        kind: ExprKind::Field {
                            target: Box::new(expr),
                            field,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.advance();
                    let index = self.parse_expr(true)?;
                    let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::Index {
                            target: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                TokenKind::Question => {
                    let qspan = self.advance().span;
                    let span = expr.span.merge(qspan);
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self, allow_struct_lit: bool) -> Result<Expr, ()> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::IntLit(v),
                    span: tok.span,
                })
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::FloatLit(v),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(false),
                    span: tok.span,
                })
            }
            TokenKind::StrLit(s) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::StrLit(s),
                    span: tok.span,
                })
            }
            TokenKind::Ok => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Expr {
                    kind: ExprKind::Ok(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::Err => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Expr {
                    kind: ExprKind::Err(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::Some => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Expr {
                    kind: ExprKind::Some(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::None => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::None,
                    span: tok.span,
                })
            }
            TokenKind::If => self.parse_if(),
            TokenKind::Match => self.parse_match(),
            TokenKind::LBrace => {
                let b = self.parse_block()?;
                let span = b.span;
                Ok(Expr {
                    kind: ExprKind::Block(b),
                    span,
                })
            }
            TokenKind::LParen => {
                let start = self.advance().span;
                if self.eat(&TokenKind::RParen) {
                    let end = self.tokens[self.pos - 1].span;
                    return Ok(Expr {
                        kind: ExprKind::UnitLit,
                        span: start.merge(end),
                    });
                }
                let expr = self.parse_expr(true)?;
                self.expect(&TokenKind::RParen, "`)`")?;
                Ok(expr)
            }
            TokenKind::LBracket => {
                let start = self.advance().span;
                let mut items = Vec::new();
                while !matches!(self.cur().kind, TokenKind::RBracket | TokenKind::Eof) {
                    items.push(self.parse_expr(true)?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                Ok(Expr {
                    kind: ExprKind::ListLit(items),
                    span: start.merge(end),
                })
            }
            TokenKind::Ident(name) => {
                // AI-First helpful error for `null` / `nil` / `undefined`
                if matches!(name.as_str(), "null" | "nil" | "undefined" | "None") {
                    let line = self.line_text(tok.span.line);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0102",
                            DiagnosticCategory::Syntax,
                            &self.file,
                            tok.span,
                            format!("IA has no `{name}`; use `none` with `Option<T>` instead"),
                        )
                        .with_expected_found("none", name.clone())
                        .with_patch(SuggestedPatch {
                            description: format!("Replace `{name}` with `none`"),
                            line: tok.span.line,
                            replace: line.clone(),
                            with: line.replacen(&name, "none", 1),
                        })
                        .with_spec_ref("SKILL.md#option-result"),
                    );
                    self.advance();
                    return Ok(Expr {
                        kind: ExprKind::None,
                        span: tok.span,
                    });
                }

                self.advance();
                // Enum variant literal: `Enum::Variant` or `Enum::Variant(args...)`
                if self.eat(&TokenKind::ColonColon) {
                    let (variant, mut end) = self.expect_ident("enum variant")?;
                    let mut args = Vec::new();
                    if !self.cur().newline_before && self.eat(&TokenKind::LParen) {
                        while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                            args.push(self.parse_expr(true)?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    }
                    return Ok(Expr {
                        kind: ExprKind::EnumLit {
                            enum_name: name,
                            variant,
                            args,
                        },
                        span: tok.span.merge(end),
                    });
                }

                // Struct literal: `Name { field: expr, ... }`
                if allow_struct_lit
                    && matches!(self.cur().kind, TokenKind::LBrace)
                    && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                {
                    self.advance(); // {
                    let mut fields = Vec::new();
                    while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                        let (fname, _) = self.expect_ident("field name")?;
                        self.expect(&TokenKind::Colon, "`:`")?;
                        let fval = self.parse_expr(true)?;
                        fields.push((fname, fval));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
                    return Ok(Expr {
                        kind: ExprKind::StructLit { name, fields },
                        span: tok.span.merge(end),
                    });
                }

                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                })
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        tok.span,
                        format!("expected expression, found `{:?}`", tok.kind),
                    )
                    .with_spec_ref("SKILL.md#expressions"),
                );
                Err(())
            }
        }
    }

    fn parse_if(&mut self) -> Result<Expr, ()> {
        let start = self.advance().span; // `if`
        let cond = self.parse_expr(false)?;
        let then_branch = self.parse_block()?;
        let mut end = then_branch.span;
        let else_branch = if self.eat(&TokenKind::Else) {
            let eb = if matches!(self.cur().kind, TokenKind::If) {
                self.parse_if()?
            } else {
                let b = self.parse_block()?;
                let sp = b.span;
                Expr {
                    kind: ExprKind::Block(b),
                    span: sp,
                }
            };
            end = eb.span;
            Some(Box::new(eb))
        } else {
            None
        };
        Ok(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_branch,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_match(&mut self) -> Result<Expr, ()> {
        let start = self.advance().span; // `match`
        let scrutinee = self.parse_expr(false)?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut arms = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::FatArrow, "`=>`")?;
            let body = self.parse_expr(true)?;
            let span = pattern.span.merge(body.span);
            arms.push(MatchArm {
                pattern,
                body,
                span,
            });
            self.eat(&TokenKind::Comma);
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(end),
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ()> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Underscore => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::Wildcard,
                    span: tok.span,
                })
            }
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::IntLit(v),
                    span: tok.span,
                })
            }
            TokenKind::Minus => {
                let start = self.advance().span;
                if let TokenKind::IntLit(v) = self.cur().kind {
                    let end = self.advance().span;
                    Ok(Pattern {
                        kind: PatternKind::IntLit(-v),
                        span: start.merge(end),
                    })
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        self.cur().span,
                        "expected integer literal after `-` in pattern",
                    ));
                    Err(())
                }
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(false),
                    span: tok.span,
                })
            }
            TokenKind::StrLit(s) => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::StrLit(s),
                    span: tok.span,
                })
            }
            TokenKind::Ok => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_pattern()?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Pattern {
                    kind: PatternKind::Ok(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::Err => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_pattern()?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Pattern {
                    kind: PatternKind::Err(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::Some => {
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "`(`")?;
                let inner = self.parse_pattern()?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Pattern {
                    kind: PatternKind::Some(Box::new(inner)),
                    span: start.merge(end),
                })
            }
            TokenKind::None => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::None,
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                if self.eat(&TokenKind::ColonColon) {
                    let (variant, mut end) = self.expect_ident("enum variant")?;
                    let mut args = Vec::new();
                    if self.eat(&TokenKind::LParen) {
                        while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                            args.push(self.parse_pattern()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    }
                    Ok(Pattern {
                        kind: PatternKind::EnumVariant {
                            enum_name: name,
                            variant,
                            args,
                        },
                        span: tok.span.merge(end),
                    })
                } else {
                    Ok(Pattern {
                        kind: PatternKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E0100",
                    DiagnosticCategory::Syntax,
                    &self.file,
                    tok.span,
                    format!("expected pattern, found `{:?}`", tok.kind),
                ));
                Err(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_transfer_example_cleanly() {
        let src = r#"
struct Transfer {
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

test "refuse solde insuffisant" {
    let tx = Transfer { from: 1, to: 2, amount: 500 }
    assert apply_transfer(100, tx) == err("insufficient_funds")
}
"#;
        let res = parse(src, "transfer.ia");
        assert!(res.diagnostics.is_empty(), "diagnostics: {:?}", res.diagnostics);
        assert_eq!(res.program.items.len(), 3);
    }

    #[test]
    fn emits_ai_patch_for_function_and_null() {
        let src = "function f() -> Option<i64> { null }";
        let res = parse(src, "ai_mistake.ia");
        assert_eq!(res.diagnostics.len(), 2);
        assert_eq!(res.diagnostics[0].code, "E0101");
        assert_eq!(res.diagnostics[1].code, "E0102");
        assert!(!res.diagnostics[0].suggested_patches.is_empty());
    }
}
