//! Recursive-descent + Pratt expression parser for the IA programming language.
//!
//! Includes AI-first syntax mistake recovery (e.g., detecting `function`/`def`/`null`
//! and emitting concrete suggested patches with `SKILL.md` references).

use ia_ast::*;
use ia_diagnostics::{Diagnostic, DiagnosticCategory, Span, SuggestedPatch};
use ia_lexer::{Token, TokenKind};

type TypeParamParseResult = Result<(Vec<String>, Vec<(String, Vec<String>)>), ()>;
type ParsedCallArgs = Result<(Vec<Expr>, Vec<Option<String>>, Span), ()>;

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
                    | TokenKind::Async
                    | TokenKind::Struct
                    | TokenKind::Enum
                    | TokenKind::Type
                    | TokenKind::Trait
                    | TokenKind::Impl
                    | TokenKind::Extern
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
                    match &self.cur().kind {
                        TokenKind::Ident(arg) => {
                            args.push(arg.clone());
                            self.advance();
                        }
                        TokenKind::StrLit(arg) => {
                            args.push(arg.clone());
                            self.advance();
                        }
                        _ => {
                            self.expect_ident("attribute argument")?;
                        }
                    }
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
                .parse_fn_after_kw(attrs, is_pub, false, tok.span, false)
                .map(|f| Item::Fn(Box::new(f)));
        }

        match &self.cur().kind {
            TokenKind::Async => {
                let start = self.advance().span;
                self.expect(&TokenKind::Fn, "`fn`")?;
                Ok(Item::Fn(Box::new(
                    self.parse_fn_after_kw(attrs, is_pub, true, start, false)?,
                )))
            }
            TokenKind::Fn => {
                let start = self.advance().span;
                Ok(Item::Fn(Box::new(
                    self.parse_fn_after_kw(attrs, is_pub, false, start, false)?,
                )))
            }
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct(attrs, is_pub)?)),
            TokenKind::Enum => Ok(Item::Enum(self.parse_enum(attrs, is_pub)?)),
            TokenKind::Type => Ok(Item::TypeAlias(self.parse_type_alias(is_pub)?)),
            TokenKind::Trait => Ok(Item::Trait(self.parse_trait(attrs, is_pub)?)),
            TokenKind::Impl => Ok(Item::Impl(self.parse_impl()?)),
            TokenKind::Extern => Ok(Item::ExternFn(Box::new(self.parse_extern_fn(attrs, is_pub)?))),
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
                            "expected top-level item (`fn`, `struct`, `enum`, `trait`, `impl`, `extern`, `type`, `use`, `test`), found `{:?}`",
                            tok.kind
                        ),
                    )
                    .with_spec_ref("SKILL.md#syntax"),
                );
                Err(())
            }
        }
    }

    fn eat_closing_gt(&mut self) -> Result<Span, ()> {
        if matches!(self.cur().kind, TokenKind::Gt) {
            return Ok(self.advance().span);
        }
        if matches!(self.cur().kind, TokenKind::Shr) {
            let span = self.cur().span;
            self.tokens[self.pos].kind = TokenKind::Gt;
            return Ok(span);
        }
        let tok = self.cur().clone();
        self.diagnostics.push(
            Diagnostic::error(
                "E0100",
                DiagnosticCategory::Syntax,
                &self.file,
                tok.span,
                format!("expected `>`, found `{:?}`", tok.kind),
            )
            .with_expected_found(">", format!("{:?}", tok.kind))
            .with_spec_ref("SKILL.md#syntax"),
        );
        Err(())
    }

    fn parse_type_params(&mut self) -> TypeParamParseResult {
        let mut params = Vec::new();
        let mut bounds = Vec::new();
        if self.eat(&TokenKind::Lt) {
            while !matches!(self.cur().kind, TokenKind::Gt | TokenKind::Shr | TokenKind::Eof) {
                let (p, _) = self.expect_ident("type parameter")?;
                let mut p_bounds = Vec::new();
                if self.eat(&TokenKind::Colon) {
                    loop {
                        let (b, _) = self.expect_ident("trait bound")?;
                        p_bounds.push(b);
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                    }
                }
                if !p_bounds.is_empty() {
                    bounds.push((p.clone(), p_bounds));
                }
                params.push(p);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.eat_closing_gt()?;
        }
        Ok((params, bounds))
    }

    fn try_parse_type_args(&mut self) -> Option<Vec<TypeExpr>> {
        if !matches!(self.cur().kind, TokenKind::Lt) {
            return None;
        }
        let save_pos = self.pos;
        let save_diag_len = self.diagnostics.len();
        self.advance(); // `<`
        let mut args = Vec::new();
        while !matches!(self.cur().kind, TokenKind::Gt | TokenKind::Shr | TokenKind::Eof) {
            let Ok(ty) = self.parse_type_expr() else {
                self.pos = save_pos;
                self.diagnostics.truncate(save_diag_len);
                return None;
            };
            args.push(ty);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if args.is_empty() || self.eat_closing_gt().is_err() {
            self.pos = save_pos;
            self.diagnostics.truncate(save_diag_len);
            return None;
        }
        Some(args)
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
        let (type_params, _) = self.parse_type_params()?;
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
        let (type_params, type_param_bounds) = self.parse_type_params()?;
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
            type_param_bounds,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_enum(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<EnumDecl, ()> {
        let start = self.advance().span; // `enum`
        let (name, _) = self.expect_ident("enum name")?;
        let (type_params, type_param_bounds) = self.parse_type_params()?;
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
            type_param_bounds,
            variants,
            span: start.merge(end),
        })
    }

    fn parse_fn_params(&mut self, allow_self: bool) -> Result<(Vec<Param>, Span), ()> {
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut params = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
            let (pname, pstart) = self.expect_ident("parameter name")?;
            if allow_self
                && params.is_empty()
                && pname == "self"
                && !matches!(self.cur().kind, TokenKind::Colon)
            {
                params.push(Param {
                    name: "self".to_string(),
                    ty: TypeExpr {
                        kind: TypeExprKind::Named("Self".to_string()),
                        span: pstart,
                    },
                    default: None,
                    span: pstart,
                });
            } else {
                self.expect(&TokenKind::Colon, "`:`")?;
                let pty = self.parse_type_expr()?;
                let mut pspan = pstart.merge(pty.span);
                let default = if self.eat(&TokenKind::Eq) {
                    let dexpr = self.parse_expr(true)?;
                    pspan = pspan.merge(dexpr.span);
                    Some(dexpr)
                } else {
                    None
                };
                params.push(Param {
                    name: pname,
                    ty: pty,
                    default,
                    span: pspan,
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RParen, "`)`")?.span;
        Ok((params, end))
    }

    fn parse_effects(&mut self, sig_end: &mut Span) -> Result<(EffectSet, bool), ()> {
        if self.eat(&TokenKind::LBracket) {
            let mut effs = Vec::new();
            while !matches!(self.cur().kind, TokenKind::RBracket | TokenKind::Eof) {
                let (eff_name, esp) =
                    self.expect_ident("effect name (`pure`, `io`, `fs`, `net`, `unsafe`)")?;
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
            *sig_end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            Ok((EffectSet::from_effects(effs), true))
        } else {
            Ok((EffectSet::pure(), false))
        }
    }

    fn parse_contracts(&mut self) -> Result<Vec<Contract>, ()> {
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
        Ok(contracts)
    }

    fn parse_fn_after_kw(
        &mut self,
        attrs: Vec<Attr>,
        is_pub: bool,
        is_async: bool,
        start: Span,
        allow_self: bool,
    ) -> Result<FnDecl, ()> {
        let (name, _) = self.expect_ident("function name")?;
        let (type_params, type_param_bounds) = self.parse_type_params()?;
        let (params, mut sig_end) = self.parse_fn_params(allow_self)?;

        let return_type = if self.eat(&TokenKind::Arrow) {
            let rt = self.parse_type_expr()?;
            sig_end = rt.span;
            Some(rt)
        } else {
            None
        };

        let (effects, effects_explicit) = self.parse_effects(&mut sig_end)?;
        let contracts = self.parse_contracts()?;

        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(FnDecl {
            attrs,
            is_pub,
            is_async,
            name,
            type_params,
            type_param_bounds,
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

    fn parse_trait(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<TraitDecl, ()> {
        let start = self.advance().span; // `trait`
        let (name, _) = self.expect_ident("trait name")?;
        let (type_params, _) = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut assoc_types = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semis();
            if matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            if self.eat(&TokenKind::Type) {
                let (aname, _) = self.expect_ident("associated type name")?;
                assoc_types.push(aname);
                self.eat_semis();
                continue;
            }
            let is_async = self.eat(&TokenKind::Async);
            let mstart = self.expect(&TokenKind::Fn, "`fn`")?.span;
            let (mname, _) = self.expect_ident("method name")?;
            let (params, mut sig_end) = self.parse_fn_params(true)?;
            let return_type = if self.eat(&TokenKind::Arrow) {
                let rt = self.parse_type_expr()?;
                sig_end = rt.span;
                Some(rt)
            } else {
                None
            };
            let (effects, effects_explicit) = self.parse_effects(&mut sig_end)?;
            let contracts = self.parse_contracts()?;
            let default_body = if matches!(self.cur().kind, TokenKind::LBrace) {
                let b = self.parse_block()?;
                sig_end = b.span;
                Some(b)
            } else {
                None
            };
            methods.push(TraitMethod {
                is_async,
                name: mname,
                params,
                return_type,
                effects,
                effects_explicit,
                contracts,
                default_body,
                span: mstart.merge(sig_end),
            });
            self.eat_semis();
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(TraitDecl {
            attrs,
            is_pub,
            name,
            type_params,
            assoc_types,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_impl(&mut self) -> Result<ImplDecl, ()> {
        let start = self.advance().span; // `impl`
        let (type_params, type_param_bounds) = self.parse_type_params()?;
        let first = self.parse_type_expr()?;
        let (trait_name, target_type) = if self.eat(&TokenKind::For) {
            let tname = match first.kind {
                TypeExprKind::Named(n) => n,
                TypeExprKind::Generic { name, .. } => name,
                _ => "InvalidTrait".to_string(),
            };
            let target = self.parse_type_expr()?;
            (Some(tname), target)
        } else {
            (None, first)
        };
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut assoc_types = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_semis();
            if matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            if self.eat(&TokenKind::Type) {
                let (aname, _) = self.expect_ident("associated type name")?;
                self.expect(&TokenKind::Eq, "`=`")?;
                let aty = self.parse_type_expr()?;
                assoc_types.push((aname, aty));
                self.eat_semis();
                continue;
            }
            let mattrs = self.parse_attrs()?;
            let mis_pub = self.eat(&TokenKind::Pub);
            let mis_async = self.eat(&TokenKind::Async);
            let fn_start = self.expect(&TokenKind::Fn, "`fn`")?.span;
            methods.push(self.parse_fn_after_kw(mattrs, mis_pub, mis_async, fn_start, true)?);
            self.eat_semis();
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(ImplDecl {
            type_params,
            type_param_bounds,
            trait_name,
            target_type,
            assoc_types,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_extern_fn(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Result<ExternFnDecl, ()> {
        let start = self.advance().span; // `extern`
        let abi = match &self.cur().kind {
            TokenKind::StrLit(s) => {
                let s = s.clone();
                self.advance();
                s
            }
            _ => {
                let tok = self.cur().clone();
                self.diagnostics.push(Diagnostic::error(
                    "E0100",
                    DiagnosticCategory::Syntax,
                    &self.file,
                    tok.span,
                    "expected ABI string literal (e.g. `\"C\"`) after `extern`",
                ));
                return Err(());
            }
        };
        self.expect(&TokenKind::Fn, "`fn`")?;
        let (name, _) = self.expect_ident("extern function name")?;
        let (params, mut sig_end) = self.parse_fn_params(false)?;
        let return_type = if self.eat(&TokenKind::Arrow) {
            let rt = self.parse_type_expr()?;
            sig_end = rt.span;
            Some(rt)
        } else {
            None
        };
        let (effects, effects_explicit) = self.parse_effects(&mut sig_end)?;
        let link_name = attrs
            .iter()
            .find(|a| a.name == "link_name")
            .and_then(|a| a.args.first().cloned())
            .unwrap_or_else(|| name.clone());
        Ok(ExternFnDecl {
            attrs,
            is_pub,
            abi,
            name,
            link_name,
            params,
            return_type,
            effects,
            effects_explicit,
            span: start.merge(sig_end),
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
        if self.eat(&TokenKind::Dyn) {
            let start = self.tokens[self.pos - 1].span;
            let (trait_name, end) = self.expect_ident("trait name after `dyn`")?;
            return Ok(TypeExpr {
                kind: TypeExprKind::DynTrait(trait_name),
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::LBracket) {
            let start = self.tokens[self.pos - 1].span;
            let elem = self.parse_type_expr()?;
            if self.eat(&TokenKind::Semicolon) {
                let len = match self.cur().kind {
                    TokenKind::IntLit(n) if n >= 0 => {
                        self.advance();
                        n as usize
                    }
                    _ => {
                        let tok = self.cur().clone();
                        self.diagnostics.push(Diagnostic::error(
                            "E0100",
                            DiagnosticCategory::Syntax,
                            &self.file,
                            tok.span,
                            "expected non-negative integer array length in `[T; N]`",
                        ));
                        return Err(());
                    }
                };
                let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                return Ok(TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(elem),
                        len,
                    },
                    span: start.merge(end),
                });
            }
            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            return Ok(TypeExpr {
                kind: TypeExprKind::Slice(Box::new(elem)),
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::Fn) {
            let start = self.tokens[self.pos - 1].span;
            self.expect(&TokenKind::LParen, "`(`")?;
            let mut params = Vec::new();
            while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                params.push(self.parse_type_expr()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            let mut end = self.expect(&TokenKind::RParen, "`)`")?.span;
            let ret = if self.eat(&TokenKind::Arrow) {
                let r = self.parse_type_expr()?;
                end = r.span;
                r
            } else {
                TypeExpr {
                    kind: TypeExprKind::Unit,
                    span: end,
                }
            };
            let (effects, _) = self.parse_effects(&mut end)?;
            return Ok(TypeExpr {
                kind: TypeExprKind::Fn {
                    params,
                    ret: Box::new(ret),
                    effects,
                },
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::LParen) {
            let start = self.tokens[self.pos - 1].span;
            if self.eat(&TokenKind::RParen) {
                let end = self.tokens[self.pos - 1].span;
                return Ok(TypeExpr {
                    kind: TypeExprKind::Unit,
                    span: start.merge(end),
                });
            }
            let first = self.parse_type_expr()?;
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                    elems.push(self.parse_type_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                return Ok(TypeExpr {
                    kind: TypeExprKind::Tuple(elems),
                    span: start.merge(end),
                });
            }
            self.expect(&TokenKind::RParen, "`)`")?;
            return Ok(first);
        }
        let (name, start) = self.expect_ident("type name")?;
        if name == "unit" {
            return Ok(TypeExpr {
                kind: TypeExprKind::Unit,
                span: start,
            });
        }
        if self.eat(&TokenKind::ColonColon) {
            let (assoc, end) = self.expect_ident("associated type name")?;
            return Ok(TypeExpr {
                kind: TypeExprKind::AssocType {
                    base: name,
                    name: assoc,
                },
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::Lt) {
            let mut args = Vec::new();
            while !matches!(self.cur().kind, TokenKind::Gt | TokenKind::Shr | TokenKind::Eof) {
                args.push(self.parse_type_expr()?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            let end = self.eat_closing_gt()?;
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
                let outer_mut = self.eat(&TokenKind::Mut);
                if self.eat(&TokenKind::LParen) {
                    let mut bindings = Vec::new();
                    while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                        let b_mut = self.eat(&TokenKind::Mut) || outer_mut;
                        let b_name = if self.eat(&TokenKind::Underscore) {
                            "_".to_string()
                        } else {
                            self.expect_ident("tuple binding name")?.0
                        };
                        bindings.push((b_mut && b_name != "_", b_name));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)`")?;
                    let ty = if self.eat(&TokenKind::Colon) {
                        Some(self.parse_type_expr()?)
                    } else {
                        None
                    };
                    self.expect(&TokenKind::Eq, "`=`")?;
                    let value = self.parse_expr(true)?;
                    let span = start.merge(value.span);
                    return Ok(Stmt {
                        kind: StmtKind::LetTuple {
                            bindings,
                            ty,
                            value,
                        },
                        span,
                    });
                }
                let is_mut = outer_mut;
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
                let var = if self.eat(&TokenKind::Underscore) {
                    "_".to_string()
                } else {
                    self.expect_ident("loop variable")?.0
                };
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
                if self.eat(&TokenKind::Let) {
                    let pattern = self.parse_pattern()?;
                    self.expect(&TokenKind::Eq, "`=`")?;
                    let value = self.parse_expr(false)?;
                    let body = self.parse_block()?;
                    let span = start.merge(body.span);
                    return Ok(Stmt {
                        kind: StmtKind::WhileLet {
                            pattern,
                            value,
                            body,
                        },
                        span,
                    });
                }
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

        // Range `start..end` or inclusive `start..=end`
        if min_prec <= 1
            && !self.cur().newline_before
            && matches!(self.cur().kind, TokenKind::DotDot | TokenKind::DotDotEq)
        {
            let inclusive = matches!(self.advance().kind, TokenKind::DotDotEq);
            let rhs = self.parse_prec(2, allow_struct_lit)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Range {
                    start: Box::new(lhs),
                    end: Box::new(rhs),
                    inclusive,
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
            TokenKind::Await => {
                let start = self.advance().span;
                let operand = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Await(Box::new(operand)),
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
                TokenKind::ColonColon if matches!(self.peek(1).kind, TokenKind::Lt) => {
                    let save_pos = self.pos;
                    let save_diag_len = self.diagnostics.len();
                    self.advance(); // `::`
                    if let Some(type_args) = self.try_parse_type_args()
                        && self.eat(&TokenKind::LParen)
                    {
                        let (args, arg_names, end) = self.parse_call_args()?;
                        let span = expr.span.merge(end);
                        expr = Expr {
                            kind: ExprKind::Call {
                                callee: Box::new(expr),
                                type_args,
                                args,
                                arg_names,
                            },
                            span,
                        };
                    } else {
                        self.pos = save_pos;
                        self.diagnostics.truncate(save_diag_len);
                        break;
                    }
                }
                TokenKind::LParen => {
                    self.advance();
                    let (args, arg_names, end) = self.parse_call_args()?;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            type_args: Vec::new(),
                            args,
                            arg_names,
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.advance();
                    if self.eat(&TokenKind::Await) {
                        let aspan = self.tokens[self.pos - 1].span;
                        let span = expr.span.merge(aspan);
                        expr = Expr {
                            kind: ExprKind::Await(Box::new(expr)),
                            span,
                        };
                    } else if let TokenKind::IntLit(idx) = self.cur().kind
                        && idx >= 0
                    {
                        let ispan = self.advance().span;
                        let span = expr.span.merge(ispan);
                        expr = Expr {
                            kind: ExprKind::TupleIndex {
                                target: Box::new(expr),
                                index: idx as usize,
                            },
                            span,
                        };
                    } else {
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
            TokenKind::FStrLit(raw) => {
                self.advance();
                let parts = self.parse_fstring_parts(&raw, tok.span)?;
                Ok(Expr {
                    kind: ExprKind::FormatStr(parts),
                    span: tok.span,
                })
            }
            TokenKind::Pipe => self.parse_closure(false, allow_struct_lit),
            TokenKind::PipePipe => self.parse_closure(true, allow_struct_lit),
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
                let first = self.parse_expr(true)?;
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                        elems.push(self.parse_expr(true)?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    return Ok(Expr {
                        kind: ExprKind::TupleLit(elems),
                        span: start.merge(end),
                    });
                }
                self.expect(&TokenKind::RParen, "`)`")?;
                Ok(first)
            }
            TokenKind::LBracket => {
                let start = self.advance().span;
                let mut items = Vec::new();
                if !matches!(self.cur().kind, TokenKind::RBracket | TokenKind::Eof) {
                    let first = self.parse_expr(true)?;
                    if self.eat(&TokenKind::Semicolon) {
                        let len = match self.cur().kind {
                            TokenKind::IntLit(n) if n >= 0 => {
                                self.advance();
                                n as usize
                            }
                            _ => {
                                let t = self.cur().clone();
                                self.diagnostics.push(Diagnostic::error(
                                    "E0100",
                                    DiagnosticCategory::Syntax,
                                    &self.file,
                                    t.span,
                                    "expected non-negative integer repeat count in `[val; N]`",
                                ));
                                return Err(());
                            }
                        };
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        return Ok(Expr {
                            kind: ExprKind::ArrayRepeat {
                                value: Box::new(first),
                                len,
                            },
                            span: start.merge(end),
                        });
                    }
                    items.push(first);
                    while self.eat(&TokenKind::Comma) {
                        if matches!(self.cur().kind, TokenKind::RBracket | TokenKind::Eof) {
                            break;
                        }
                        items.push(self.parse_expr(true)?);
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
                // Generic type args on EnumLit (`Either<i64, str>::Left(1)`), EnumLit (`Either::<i64, str>::Left(1)`),
                // or StructLit (`Pair<i64, str> { first: 1, second: "a" }`).
                let mut explicit_type_args = Vec::new();
                if matches!(self.cur().kind, TokenKind::ColonColon)
                    && matches!(self.peek(1).kind, TokenKind::Lt)
                {
                    let save_pos = self.pos;
                    let save_diag = self.diagnostics.len();
                    self.advance(); // `::`
                    if let Some(targs) = self.try_parse_type_args()
                        && matches!(self.cur().kind, TokenKind::ColonColon)
                    {
                        explicit_type_args = targs;
                    } else {
                        self.pos = save_pos;
                        self.diagnostics.truncate(save_diag);
                    }
                } else if matches!(self.cur().kind, TokenKind::Lt) {
                    let save_pos = self.pos;
                    let save_diag = self.diagnostics.len();
                    if let Some(targs) = self.try_parse_type_args()
                        && (matches!(self.cur().kind, TokenKind::ColonColon)
                            || (allow_struct_lit
                                && matches!(self.cur().kind, TokenKind::LBrace)
                                && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())))
                    {
                        explicit_type_args = targs;
                    } else {
                        self.pos = save_pos;
                        self.diagnostics.truncate(save_diag);
                    }
                }

                // Enum variant literal: `Enum::Variant` or `Enum::Variant(args...)`
                if matches!(self.cur().kind, TokenKind::ColonColon)
                    && !matches!(self.peek(1).kind, TokenKind::Lt)
                {
                    self.advance();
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
                            type_args: explicit_type_args,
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
                        kind: ExprKind::StructLit {
                            name,
                            type_args: explicit_type_args,
                            fields,
                        },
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
        if self.eat(&TokenKind::Let) {
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::Eq, "`=`")?;
            let value = self.parse_expr(false)?;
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
            return Ok(Expr {
                kind: ExprKind::IfLet {
                    pattern,
                    value: Box::new(value),
                    then_branch,
                    else_branch,
                },
                span: start.merge(end),
            });
        }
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
            let guard = if self.eat(&TokenKind::If) {
                Some(self.parse_expr(false)?)
            } else {
                None
            };
            self.expect(&TokenKind::FatArrow, "`=>`")?;
            let body = self.parse_expr(true)?;
            let span = pattern.span.merge(body.span);
            arms.push(MatchArm {
                pattern,
                guard,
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
        let _ = self.eat(&TokenKind::Pipe);
        let first = self.parse_single_pattern()?;
        if !matches!(self.cur().kind, TokenKind::Pipe) {
            return Ok(first);
        }
        let mut span = first.span;
        let mut alts = vec![first];
        while self.eat(&TokenKind::Pipe) {
            let next = self.parse_single_pattern()?;
            span = span.merge(next.span);
            alts.push(next);
        }
        Ok(Pattern {
            kind: PatternKind::Or(alts),
            span,
        })
    }

    fn parse_signed_int_in_pattern(&mut self) -> Result<(i64, Span), ()> {
        if self.eat(&TokenKind::Minus) {
            let start = self.tokens[self.pos - 1].span;
            if let TokenKind::IntLit(v) = self.cur().kind {
                let end = self.advance().span;
                return Ok((-v, start.merge(end)));
            }
            self.diagnostics.push(Diagnostic::error(
                "E0100",
                DiagnosticCategory::Syntax,
                &self.file,
                self.cur().span,
                "expected integer literal after `-` in pattern",
            ));
            return Err(());
        }
        if let TokenKind::IntLit(v) = self.cur().kind {
            let sp = self.advance().span;
            return Ok((v, sp));
        }
        self.diagnostics.push(Diagnostic::error(
            "E0100",
            DiagnosticCategory::Syntax,
            &self.file,
            self.cur().span,
            "expected integer literal in range pattern",
        ));
        Err(())
    }

    fn parse_single_pattern(&mut self) -> Result<Pattern, ()> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Underscore => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::Wildcard,
                    span: tok.span,
                })
            }
            TokenKind::IntLit(_) | TokenKind::Minus => {
                let (v, start) = self.parse_signed_int_in_pattern()?;
                if matches!(self.cur().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
                    let inclusive = matches!(self.advance().kind, TokenKind::DotDotEq);
                    let (end_v, end_sp) = self.parse_signed_int_in_pattern()?;
                    return Ok(Pattern {
                        kind: PatternKind::Range {
                            start: v,
                            end: end_v,
                            inclusive,
                        },
                        span: start.merge(end_sp),
                    });
                }
                Ok(Pattern {
                    kind: PatternKind::IntLit(v),
                    span: start,
                })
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
            TokenKind::LParen => {
                let start = self.advance().span;
                let mut elems = Vec::new();
                while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
                    elems.push(self.parse_pattern()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                Ok(Pattern {
                    kind: PatternKind::Tuple(elems),
                    span: start.merge(end),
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
                } else if self.eat(&TokenKind::LBrace) {
                    let mut fields = Vec::new();
                    while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
                        let (fname, fspan) = self.expect_ident("field name")?;
                        let pat = if self.eat(&TokenKind::Colon) {
                            self.parse_pattern()?
                        } else {
                            Pattern {
                                kind: PatternKind::Ident(fname.clone()),
                                span: fspan,
                            }
                        };
                        fields.push((fname, pat));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
                    Ok(Pattern {
                        kind: PatternKind::Struct { name, fields },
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

    fn parse_closure(&mut self, zero_args: bool, allow_struct_lit: bool) -> Result<Expr, ()> {
        let start = self.advance().span; // `|` or `||`
        let mut params = Vec::new();
        if !zero_args {
            while !matches!(self.cur().kind, TokenKind::Pipe | TokenKind::Eof) {
                let pname = if self.eat(&TokenKind::Underscore) {
                    "_".to_string()
                } else {
                    self.expect_ident("closure parameter")?.0
                };
                let pty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                params.push((pname, pty));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Pipe, "`|`")?;
        }
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let body = if matches!(self.cur().kind, TokenKind::LBrace) {
            let b = self.parse_block()?;
            let sp = b.span;
            Expr {
                kind: ExprKind::Block(b),
                span: sp,
            }
        } else {
            self.parse_expr(allow_struct_lit)?
        };
        let span = start.merge(body.span);
        Ok(Expr {
            kind: ExprKind::Closure {
                params,
                ret,
                body: Box::new(body),
            },
            span,
        })
    }

    fn parse_call_args(&mut self) -> ParsedCallArgs {
        let mut args = Vec::new();
        let mut arg_names = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RParen | TokenKind::Eof) {
            if matches!(self.cur().kind, TokenKind::Ident(_))
                && matches!(self.peek(1).kind, TokenKind::Colon)
            {
                let (aname, _) = self.expect_ident("argument name")?;
                self.expect(&TokenKind::Colon, "`:`")?;
                arg_names.push(Some(aname));
            } else {
                arg_names.push(None);
            }
            args.push(self.parse_expr(true)?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RParen, "`)`")?.span;
        Ok((args, arg_names, end))
    }

    fn parse_fstring_parts(&mut self, raw: &str, span: Span) -> Result<Vec<FormatPart>, ()> {
        let mut parts = Vec::new();
        let mut lit = String::new();
        let chars: Vec<char> = raw.chars().collect();
        let mut i = 0;
        let mut cur_byte = 0usize;
        while i < chars.len() {
            if chars[i] == '{' {
                if i + 1 < chars.len() && chars[i + 1] == '{' {
                    lit.push('{');
                    cur_byte += chars[i].len_utf8() + chars[i + 1].len_utf8();
                    i += 2;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(FormatPart::Literal(std::mem::take(&mut lit)));
                }
                cur_byte += chars[i].len_utf8();
                i += 1;
                let expr_start_byte = cur_byte;
                let expr_start_char = i;
                let mut expr_src = String::new();
                let mut fmt_spec: Option<String> = None;
                let mut depth = 1usize;
                let mut paren_depth = 0usize;
                let mut bracket_depth = 0usize;
                let mut in_str = false;
                while i < chars.len() && depth > 0 {
                    let ch = chars[i];
                    if ch == '"' {
                        in_str = !in_str;
                        if let Some(ref mut spec) = fmt_spec {
                            spec.push(ch);
                        } else {
                            expr_src.push(ch);
                        }
                    } else if ch == '\\' && in_str {
                        if let Some(ref mut spec) = fmt_spec {
                            spec.push(ch);
                        } else {
                            expr_src.push(ch);
                        }
                        if i + 1 < chars.len() {
                            cur_byte += ch.len_utf8();
                            i += 1;
                            if let Some(ref mut spec) = fmt_spec {
                                spec.push(chars[i]);
                            } else {
                                expr_src.push(chars[i]);
                            }
                        }
                    } else if ch == '{' && !in_str {
                        depth += 1;
                        if fmt_spec.is_none() {
                            expr_src.push(ch);
                        }
                    } else if ch == '}' && !in_str {
                        depth -= 1;
                        if depth > 0 && fmt_spec.is_none() {
                            expr_src.push(ch);
                        }
                    } else if ch == '(' && !in_str {
                        paren_depth += 1;
                        if let Some(ref mut spec) = fmt_spec { spec.push(ch); } else { expr_src.push(ch); }
                    } else if ch == ')' && !in_str {
                        paren_depth = paren_depth.saturating_sub(1);
                        if let Some(ref mut spec) = fmt_spec { spec.push(ch); } else { expr_src.push(ch); }
                    } else if ch == '[' && !in_str {
                        bracket_depth += 1;
                        if let Some(ref mut spec) = fmt_spec { spec.push(ch); } else { expr_src.push(ch); }
                    } else if ch == ']' && !in_str {
                        bracket_depth = bracket_depth.saturating_sub(1);
                        if let Some(ref mut spec) = fmt_spec { spec.push(ch); } else { expr_src.push(ch); }
                    } else if ch == ':'
                        && !in_str
                        && fmt_spec.is_none()
                        && depth == 1
                        && paren_depth == 0
                        && bracket_depth == 0
                        && !(i + 1 < chars.len() && chars[i + 1] == ':')
                        && !(i > expr_start_char && chars[i - 1] == ':')
                    {
                        fmt_spec = Some(String::new());
                    } else if let Some(ref mut spec) = fmt_spec {
                        spec.push(ch);
                    } else {
                        expr_src.push(ch);
                    }
                    cur_byte += chars[i].len_utf8();
                    i += 1;
                }
                if depth != 0 || expr_src.trim().is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0100",
                            DiagnosticCategory::Syntax,
                            &self.file,
                            span,
                            "unclosed or empty `{...}` interpolation in format string",
                        )
                        .with_spec_ref("SKILL.md#syntax"),
                    );
                    return Err(());
                }
                let mut lexed = ia_lexer::lex(&expr_src, &self.file);
                let base_offset = span.start + 2 + expr_start_byte;
                for tok in &mut lexed.tokens {
                    tok.span.start += base_offset;
                    tok.span.end += base_offset;
                    let first_line = tok.span.line == 1;
                    let end_first_line = tok.span.end_line == 1;
                    tok.span.line = span.line + tok.span.line.saturating_sub(1);
                    tok.span.end_line = span.line + tok.span.end_line.saturating_sub(1);
                    if first_line {
                        tok.span.col += span.col + 1 + expr_start_char;
                    }
                    if end_first_line {
                        tok.span.end_col += span.col + 1 + expr_start_char;
                    }
                }
                let mut sub_parser = Parser {
                    source: &expr_src,
                    file: self.file.clone(),
                    tokens: lexed.tokens,
                    pos: 0,
                    diagnostics: lexed.diagnostics,
                };
                let expr_res = sub_parser.parse_expr(true);
                if !sub_parser.is_eof() && expr_res.is_ok() {
                    self.diagnostics.push(Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        span,
                        format!("unexpected trailing tokens inside format interpolation `{{{expr_src}}}`"),
                    ));
                    return Err(());
                }
                for mut d in sub_parser.diagnostics {
                    d.span = span;
                    self.diagnostics.push(d);
                }
                let expr = expr_res?;
                if let Some(spec) = fmt_spec {
                    parts.push(FormatPart::FormattedExpr(expr, spec.trim().to_string()));
                } else {
                    parts.push(FormatPart::Expr(expr));
                }
            } else if chars[i] == '}' {
                if i + 1 < chars.len() && chars[i + 1] == '}' {
                    lit.push('}');
                    cur_byte += chars[i].len_utf8() + chars[i + 1].len_utf8();
                    i += 2;
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E0100",
                        DiagnosticCategory::Syntax,
                        &self.file,
                        span,
                        "single `}` in format string must be escaped as `}}`",
                    ));
                    return Err(());
                }
            } else {
                lit.push(chars[i]);
                cur_byte += chars[i].len_utf8();
                i += 1;
            }
        }
        if !lit.is_empty() || parts.is_empty() {
            parts.push(FormatPart::Literal(lit));
        }
        Ok(parts)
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
