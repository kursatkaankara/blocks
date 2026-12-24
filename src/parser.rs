use crate::ast::*;
use crate::diag::Diagnostic;
use crate::lexer::{tokenize, RawInterpPart, Token, TokenKind};
use crate::span::Span;

pub fn parse_program(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let tokens = tokenize(source)?;
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program();
    if parser.errors.is_empty() {
        Ok(program)
    } else {
        Err(parser.errors)
    }
}

pub fn parse_single_item(source: &str) -> Result<Item, Vec<Diagnostic>> {
    let tokens = tokenize(source)?;
    let mut parser = Parser::new(tokens);
    let item = parser.parse_item();
    if !matches!(parser.peek().kind, TokenKind::Eof) && parser.errors.is_empty() {
        let sp = parser.peek().span;
        parser.errors.push(
            Diagnostic::error(
                "E_PARSE_TRAILING",
                format!(
                    "unexpected trailing token {} after block item",
                    parser.peek().kind.describe()
                ),
                sp,
            )
            .with_hint("`blocks patch` expects a single self-contained block declaration"),
        );
    }
    match (item, parser.errors.is_empty()) {
        (Some(it), true) => Ok(it),
        (_, _) => Err(parser.errors),
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    errors: Vec<Diagnostic>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: Vec::new(),
        }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_n(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            self.peek().span
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, hint: Option<&str>) -> Option<Token> {
        if std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(expected) {
            Some(self.advance())
        } else {
            let found = self.peek();
            let mut d = Diagnostic::error(
                "E_PARSE_EXPECTED",
                format!(
                    "expected `{}`, found {}",
                     Self::token_name(expected),
                    found.kind.describe()
                ),
                found.span,
            );
            if let Some(h) = hint {
                d = d.with_hint(h);
            }
            self.errors.push(d);
            None
        }
    }

    fn token_name(kind: &TokenKind) -> &'static str {
        match kind {
            TokenKind::End => "end",
            TokenKind::LParen => "(",
            TokenKind::RParen => ")",
            TokenKind::LBracket => "[",
            TokenKind::RBracket => "]",
            TokenKind::RBrace => "}",
            TokenKind::Colon => ":",
            TokenKind::Comma => ",",
            TokenKind::Eq => "=",
            TokenKind::FatArrow => "=>",
            TokenKind::Then => "then",
            TokenKind::Else => "else",
            TokenKind::In => "in",
            TokenKind::Pipe => "|",
            _ => "token",
        }
    }

    fn expect_ident(&mut self, context: &str) -> Option<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(s) => {
                self.advance();
                Some((s, tok.span))
            }
            _ => {
                self.errors.push(Diagnostic::error(
                    "E_PARSE_IDENT",
                    format!("expected {context}, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    fn expect_str(&mut self, context: &str) -> Option<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Str(s) => {
                self.advance();
                Some((s, tok.span))
            }
            _ => {
                self.errors.push(Diagnostic::error(
                    "E_PARSE_STR",
                    format!("expected string literal for {context}, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    fn sync_top_level(&mut self) {
        while !matches!(
            self.peek().kind,
            TokenKind::Eof
                | TokenKind::Const
                | TokenKind::Type
                | TokenKind::Enum
                | TokenKind::Fn
                | TokenKind::Test
        ) {
            self.advance();
        }
    }

    fn expect_module_segment(&mut self) -> Option<String> {
        let tok = self.peek().clone();
        let seg = match &tok.kind {
            TokenKind::Ident(s) => Some(s.clone()),
            TokenKind::Test => Some("test".to_string()),
            TokenKind::Type => Some("type".to_string()),
            TokenKind::Match => Some("match".to_string()),
            TokenKind::Module => Some("module".to_string()),
            _ => None,
        };
        if let Some(s) = seg {
            self.advance();
            Some(s)
        } else {
            self.expect_ident("module path segment").map(|(s, _)| s)
        }
    }

    fn parse_program(&mut self) -> Program {
        let mut module_name = None;
        if self.eat(&TokenKind::Module) {
            if let Some(first) = self.expect_module_segment() {
                let mut full = first;
                while self.eat(&TokenKind::Dot) {
                    if let Some(seg) = self.expect_module_segment() {
                        full.push('.');
                        full.push_str(&seg);
                    } else {
                        break;
                    }
                }
                module_name = Some(full);
            }
        }

        let mut imports = Vec::new();
        while matches!(self.peek().kind, TokenKind::Import) {
            let start = self.advance().span;
            if let Some((path, end)) = self.expect_str("import path") {
                imports.push(ImportDecl {
                    path,
                    span: start.merge(end),
                });
            }
        }

        let mut items = Vec::new();
        while !matches!(self.peek().kind, TokenKind::Eof) {
            if let Some(item) = self.parse_item() {
                items.push(item);
            } else {
                self.advance();
                self.sync_top_level();
            }
        }

        Program {
            module_name,
            imports,
            items,
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
        match self.peek().kind {
            TokenKind::Const => self.parse_const().map(Item::Const),
            TokenKind::Type => self.parse_type_decl().map(Item::Type),
            TokenKind::Enum => self.parse_enum_decl().map(Item::Enum),
            TokenKind::Fn => self.parse_fn_decl().map(Item::Fn),
            TokenKind::Test => self.parse_test_decl().map(Item::Test),
            _ => {
                let tok = self.peek().clone();
                self.errors.push(
                    Diagnostic::error(
                        "E_PARSE_TOP_LEVEL",
                        format!("unexpected {} at top level", tok.kind.describe()),
                        tok.span,
                    )
                    .with_hint(
                        "Top-level blocks must start with `type`, `enum`, `const`, `fn`, or `test`",
                    ),
                );
                None
            }
        }
    }

    fn parse_const(&mut self) -> Option<ConstDecl> {
        let start = self.advance().span; // const
        let (name, _) = self.expect_ident("constant name")?;
        self.expect(&TokenKind::Colon, Some("Constants require an explicit type: `const NAME: Int = 10`"))?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, None)?;
        let value = self.parse_expr()?;
        let span = start.merge(value.span);
        Some(ConstDecl {
            name,
            ty,
            value,
            span,
        })
    }

    fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let start = self.advance().span; // type
        let (name, _) = self.expect_ident("type name")?;
        let mut intent = None;
        if self.eat(&TokenKind::Intent) {
            if let Some((s, _)) = self.expect_str("type intent summary") {
                intent = Some(s);
            }
        }

        let mut fields = Vec::new();
        while !matches!(self.peek().kind, TokenKind::End | TokenKind::Eof) {
            let (fname, fstart) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, Some("Fields use `name: Type` syntax"))?;
            let fty = self.parse_type()?;
            let fend = self.prev_span();
            let _ = self.eat(&TokenKind::Comma);
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                span: fstart.merge(fend),
            });
        }
        let end_tok = self.expect(
            &TokenKind::End,
            Some("Close `type` block with `end`"),
        )?;
        Some(TypeDecl {
            name,
            intent,
            fields,
            span: start.merge(end_tok.span),
        })
    }

    fn parse_enum_decl(&mut self) -> Option<EnumDecl> {
        let start = self.advance().span; // enum
        let (name, _) = self.expect_ident("enum name")?;
        let mut intent = None;
        if self.eat(&TokenKind::Intent) {
            if let Some((s, _)) = self.expect_str("enum intent summary") {
                intent = Some(s);
            }
        }

        let mut variants = Vec::new();
        while !matches!(self.peek().kind, TokenKind::End | TokenKind::Eof) {
            let (vname, vstart) = self.expect_ident("enum variant name")?;
            let mut fields = Vec::new();
            if self.eat(&TokenKind::LParen) {
                let mut idx = 0usize;
                while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                    let fstart = self.peek().span;
                    // Support both `Variant(dx: Int, dy: Int)` and `Variant(Int, Int)`
                    let (fname, fty) = if matches!(self.peek().kind, TokenKind::Ident(_))
                        && matches!(self.peek_n(1).kind, TokenKind::Colon)
                    {
                        let (n, _) = self.expect_ident("variant field name")?;
                        self.advance(); // :
                        let ty = self.parse_type()?;
                        (n, ty)
                    } else {
                        let ty = self.parse_type()?;
                        let n = format!("_{idx}");
                        (n, ty)
                    };
                    idx += 1;
                    let fend = self.prev_span();
                    fields.push(FieldDecl {
                        name: fname,
                        ty: fty,
                        span: fstart.merge(fend),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, None)?;
            }
            let _ = self.eat(&TokenKind::Comma);
            let vend = self.prev_span();
            variants.push(VariantDecl {
                name: vname,
                fields,
                span: vstart.merge(vend),
            });
        }

        let end_tok = self.expect(&TokenKind::End, Some("Close `enum` block with `end`"))?;
        Some(EnumDecl {
            name,
            intent,
            variants,
            span: start.merge(end_tok.span),
        })
    }

    fn parse_fn_decl(&mut self) -> Option<FnDecl> {
        let start = self.advance().span; // fn
        let (name, _) = self.expect_ident("function name")?;
        self.expect(&TokenKind::LParen, None)?;

        let mut params = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
            let pstart = self.peek().span;
            let is_inout = self.eat(&TokenKind::Inout);
            let (pname, _) = self.expect_ident("parameter name")?;
            self.expect(
                &TokenKind::Colon,
                Some("Function parameters require explicit types, e.g. `x: Int`"),
            )?;
            let pty = self.parse_type()?;
            let pend = self.prev_span();
            params.push(Param {
                name: pname,
                ty: pty,
                is_inout,
                span: pstart.merge(pend),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, None)?;

        let ret_ty = if self.eat(&TokenKind::Arrow) {
            self.parse_type()?
        } else {
            TypeExpr::Unit
        };

        let mut capabilities = Vec::new();
        if self.eat(&TokenKind::Uses) {
            loop {
                let (mut cap_name, cstart) = self.expect_ident("capability name (e.g. `io`, `fs.read`)")?;
                if self.eat(&TokenKind::Dot) {
                    let (sub, _) = self.expect_ident("capability sub-permission")?;
                    cap_name.push('.');
                    cap_name.push_str(&sub);
                }
                let cend = self.prev_span();
                match Capability::from_name(&cap_name) {
                    Some(cap) => {
                        if !capabilities.contains(&cap) {
                            capabilities.push(cap);
                        }
                    }
                    None => {
                        self.errors.push(
                            Diagnostic::error(
                                "E_UNKNOWN_CAPABILITY",
                                format!("unknown capability `{cap_name}`"),
                                cstart.merge(cend),
                            )
                            .with_block(format!("fn:{name}"))
                            .with_hint(
                                "Valid capabilities are: `io`, `fs.read`, `fs.write`, `env`, `time`, `rand`, `net`",
                            ),
                        );
                    }
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }

        // Parse block specification header: `intent`, `require`, `ensure`
        let mut intent = None;
        let mut requires = Vec::new();
        let mut ensures = Vec::new();

        loop {
            match self.peek().kind {
                TokenKind::Intent => {
                    self.advance();
                    if let Some((s, _)) = self.expect_str("function intent summary") {
                        intent = Some(s);
                    }
                }
                TokenKind::Require => {
                    let rstart = self.advance().span;
                    let cond = self.parse_expr()?;
                    let else_err = if self.eat(&TokenKind::Else) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    let rend = self.prev_span();
                    requires.push(RequireClause {
                        cond,
                        else_err,
                        span: rstart.merge(rend),
                    });
                }
                TokenKind::Ensure => {
                    let estart = self.advance().span;
                    let cond = self.parse_expr()?;
                    let eend = self.prev_span();
                    ensures.push(EnsureClause {
                        cond,
                        span: estart.merge(eend),
                    });
                }
                _ => break,
            }
        }

        let body = self.parse_stmt_list(&[TokenKind::End]);
        let end_tok = self.expect(
            &TokenKind::End,
            Some("Close `fn` block with `end`"),
        )?;

        Some(FnDecl {
            name,
            params,
            ret_ty,
            capabilities,
            intent,
            requires,
            ensures,
            body,
            span: start.merge(end_tok.span),
        })
    }

    fn parse_test_decl(&mut self) -> Option<TestDecl> {
        let start = self.advance().span; // test
        let (name, _) = match self.peek().kind.clone() {
            TokenKind::Str(s) => {
                let sp = self.advance().span;
                (s, sp)
            }
            TokenKind::Ident(s) => {
                let sp = self.advance().span;
                (s, sp)
            }
            _ => self.expect_str("test name")?,
        };
        let body = self.parse_stmt_list(&[TokenKind::End]);
        let end_tok = self.expect(&TokenKind::End, Some("Close `test` block with `end`"))?;
        Some(TestDecl {
            name,
            body,
            span: start.merge(end_tok.span),
        })
    }

    fn parse_type(&mut self) -> Option<TypeExpr> {
        let mut base = self.parse_primary_type()?;
        while self.eat(&TokenKind::Question) {
            base = TypeExpr::Option(Box::new(base));
        }
        if self.eat(&TokenKind::Bang) {
            let err_ty = self.parse_primary_type()?;
            base = TypeExpr::Result(Box::new(base), Box::new(err_ty));
        }
        Some(base)
    }

    fn parse_primary_type(&mut self) -> Option<TypeExpr> {
        if self.eat(&TokenKind::LParen) {
            let inner = self.parse_type()?;
            self.expect(&TokenKind::RParen, None)?;
            return Some(inner);
        }
        let (name, _) = self.expect_ident("type name")?;
        match name.as_str() {
            "Unit" => Some(TypeExpr::Unit),
            "List" => {
                self.expect(&TokenKind::LBracket, Some("Use `List[ElemType]`"))?;
                let elem = self.parse_type()?;
                self.expect(&TokenKind::RBracket, None)?;
                Some(TypeExpr::List(Box::new(elem)))
            }
            "Map" => {
                self.expect(&TokenKind::LBracket, Some("Use `Map[KeyType, ValType]`"))?;
                let k = self.parse_type()?;
                self.expect(&TokenKind::Comma, None)?;
                let v = self.parse_type()?;
                self.expect(&TokenKind::RBracket, None)?;
                Some(TypeExpr::Map(Box::new(k), Box::new(v)))
            }
            _ => Some(TypeExpr::Named(name)),
        }
    }

    fn is_block_terminator(&self, stop_tokens: &[TokenKind]) -> bool {
        if matches!(self.peek().kind, TokenKind::Eof) {
            return true;
        }
        stop_tokens
            .iter()
            .any(|t| std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(t))
    }

    fn parse_stmt_list(&mut self, stop_tokens: &[TokenKind]) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while !self.is_block_terminator(stop_tokens) {
            let before = self.pos;
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
            } else if self.pos == before {
                // Guarantee progress on error recovery
                self.advance();
            }
        }
        stmts
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        match self.peek().kind {
            TokenKind::Let => self.parse_let_or_mut(false),
            TokenKind::Mut => self.parse_let_or_mut(true),
            TokenKind::If => {
                // Distinguish statement `if cond ... end` from inline expression `if cond then a else b`
                let saved = self.pos;
                self.advance(); // if
                let cond = self.parse_expr()?;
                if matches!(self.peek().kind, TokenKind::Then) {
                    self.pos = saved;
                    let expr = self.parse_expr()?;
                    Some(Stmt::Expr(expr))
                } else {
                    self.parse_if_stmt_after_cond(self.tokens[saved].span, cond)
                }
            }
            TokenKind::While => {
                let start = self.advance().span;
                let cond = self.parse_expr()?;
                let body = self.parse_stmt_list(&[TokenKind::End]);
                let end_tok = self.expect(&TokenKind::End, Some("Close `while` loop with `end`"))?;
                Some(Stmt::While {
                    cond,
                    body,
                    span: start.merge(end_tok.span),
                })
            }
            TokenKind::For => {
                let start = self.advance().span;
                let (var, _) = self.expect_ident("loop variable")?;
                self.expect(&TokenKind::In, Some("Use `for item in collection` or `for i in 0..n`"))?;
                let first = self.parse_expr()?;
                if self.eat(&TokenKind::DotDot) {
                    let end_expr = self.parse_expr()?;
                    let body = self.parse_stmt_list(&[TokenKind::End]);
                    let end_tok = self.expect(&TokenKind::End, Some("Close `for` loop with `end`"))?;
                    Some(Stmt::ForRange {
                        var,
                        start: first,
                        end: end_expr,
                        inclusive: false,
                        body,
                        span: start.merge(end_tok.span),
                    })
                } else if self.eat(&TokenKind::DotDotEq) {
                    let end_expr = self.parse_expr()?;
                    let body = self.parse_stmt_list(&[TokenKind::End]);
                    let end_tok = self.expect(&TokenKind::End, Some("Close `for` loop with `end`"))?;
                    Some(Stmt::ForRange {
                        var,
                        start: first,
                        end: end_expr,
                        inclusive: true,
                        body,
                        span: start.merge(end_tok.span),
                    })
                } else {
                    let body = self.parse_stmt_list(&[TokenKind::End]);
                    let end_tok = self.expect(&TokenKind::End, Some("Close `for` loop with `end`"))?;
                    Some(Stmt::ForIn {
                        var,
                        iter: first,
                        body,
                        span: start.merge(end_tok.span),
                    })
                }
            }
            TokenKind::Return => {
                let ret_tok = self.advance();
                let next = self.peek();
                let has_val = next.span.line == ret_tok.span.line
                    && !matches!(
                        next.kind,
                        TokenKind::End
                            | TokenKind::Elif
                            | TokenKind::Else
                            | TokenKind::Case
                            | TokenKind::Eof
                    );
                if has_val {
                    let val = self.parse_expr()?;
                    let span = ret_tok.span.merge(val.span);
                    Some(Stmt::Return {
                        value: Some(val),
                        span,
                    })
                } else {
                    Some(Stmt::Return {
                        value: None,
                        span: ret_tok.span,
                    })
                }
            }
            TokenKind::Assert => {
                let start = self.advance().span;
                let cond = self.parse_expr()?;
                let message = if self.eat(&TokenKind::Else) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                let span = start.merge(self.prev_span());
                Some(Stmt::Assert {
                    cond,
                    message,
                    span,
                })
            }
            TokenKind::Break => Some(Stmt::Break(self.advance().span)),
            TokenKind::Continue => Some(Stmt::Continue(self.advance().span)),
            _ => {
                let lhs = self.parse_expr()?;
                let assign_op = match self.peek().kind {
                    TokenKind::Eq => Some(AssignOp::Assign),
                    TokenKind::PlusEq => Some(AssignOp::AddAssign),
                    TokenKind::MinusEq => Some(AssignOp::SubAssign),
                    TokenKind::StarEq => Some(AssignOp::MulAssign),
                    TokenKind::SlashEq => Some(AssignOp::DivAssign),
                    _ => None,
                };

                if let Some(op) = assign_op {
                    self.advance();
                    let rhs = self.parse_expr()?;
                    let full_span = lhs.span.merge(rhs.span);
                    let target = match lhs.kind {
                        ExprKind::Ident(name) => AssignTarget::Var(name),
                        ExprKind::Field { base, field } => match base.kind {
                            ExprKind::Ident(b) => AssignTarget::Field { base: b, field },
                            _ => {
                                self.errors.push(
                                    Diagnostic::error(
                                        "E_INVALID_ASSIGN_TARGET",
                                        "nested field expression cannot be assigned directly",
                                        lhs.span,
                                    )
                                    .with_hint("Assign to a mutable local variable's field, e.g. `record.field = val`"),
                                );
                                return None;
                            }
                        },
                        ExprKind::Index { base, index } => match base.kind {
                            ExprKind::Ident(b) => AssignTarget::Index {
                                base: b,
                                index: *index,
                            },
                            _ => {
                                self.errors.push(Diagnostic::error(
                                    "E_INVALID_ASSIGN_TARGET",
                                    "only indexed variables `list[i] = val` can be assigned",
                                    lhs.span,
                                ));
                                return None;
                            }
                        },
                        _ => {
                            self.errors.push(Diagnostic::error(
                                "E_INVALID_ASSIGN_TARGET",
                                "invalid left-hand side of assignment",
                                lhs.span,
                            ));
                            return None;
                        }
                    };
                    Some(Stmt::Assign {
                        target,
                        op,
                        value: rhs,
                        span: full_span,
                    })
                } else {
                    Some(Stmt::Expr(lhs))
                }
            }
        }
    }

    fn parse_let_or_mut(&mut self, is_mut: bool) -> Option<Stmt> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, Some("Initialize binding with `= <expr>`"))?;
        let value = self.parse_expr()?;
        let span = start.merge(value.span);
        Some(Stmt::Let {
            name,
            ty,
            value,
            is_mut,
            span,
        })
    }

    fn parse_if_stmt_after_cond(&mut self, start: Span, first_cond: Expr) -> Option<Stmt> {
        let first_body =
            self.parse_stmt_list(&[TokenKind::Elif, TokenKind::Else, TokenKind::End]);
        let mut branches = vec![(first_cond, first_body)];

        while self.eat(&TokenKind::Elif) {
            let cond = self.parse_expr()?;
            let body = self.parse_stmt_list(&[TokenKind::Elif, TokenKind::Else, TokenKind::End]);
            branches.push((cond, body));
        }

        let else_body = if self.eat(&TokenKind::Else) {
            Some(self.parse_stmt_list(&[TokenKind::End]))
        } else {
            None
        };

        let end_tok = self.expect(&TokenKind::End, Some("Close `if` block with `end`"))?;
        Some(Stmt::If {
            branches,
            else_body,
            span: start.merge(end_tok.span),
        })
    }

    // ---- Expressions ----

    fn parse_expr(&mut self) -> Option<Expr> {
        if matches!(self.peek().kind, TokenKind::If) {
            let start = self.advance().span;
            let cond = self.parse_expr()?;
            self.expect(
                &TokenKind::Then,
                Some("Inline `if` expressions require `if <cond> then <a_expr> else <b_expr>`"),
            )?;
            let then_expr = self.parse_expr()?;
            self.expect(
                &TokenKind::Else,
                Some("Inline `if` expressions must have an `else` branch"),
            )?;
            let else_expr = self.parse_expr()?;
            let span = start.merge(else_expr.span);
            return Some(Expr::new(
                ExprKind::IfExpr {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span,
            ));
        }
        self.parse_pipe()
    }

    fn parse_pipe(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_or()?;
        while self.eat(&TokenKind::PipeGt) {
            let (stage, end_span) = self.parse_pipe_stage()?;
            let span = lhs.span.merge(end_span);
            lhs = Expr::new(
                ExprKind::Pipe {
                    lhs: Box::new(lhs),
                    stage,
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_lambda_1(&mut self) -> Option<(String, Expr)> {
        self.expect(
            &TokenKind::Pipe,
            Some("Combinators expect a lambda like `|x| x > 0`"),
        )?;
        let (param, _) = self.expect_ident("lambda parameter")?;
        self.expect(&TokenKind::Pipe, None)?;
        let body = self.parse_expr()?;
        Some((param, body))
    }

    fn parse_pipe_stage(&mut self) -> Option<(PipeStage, Span)> {
        let (name, start) = self.expect_ident("pipeline stage function or combinator")?;
        match name.as_str() {
            "filter" | "map" | "any" | "all" | "find"
                if matches!(self.peek().kind, TokenKind::LParen)
                    && matches!(self.peek_n(1).kind, TokenKind::Pipe) =>
            {
                self.advance(); // (
                let (param, body) = self.parse_lambda_1()?;
                let end = self.expect(&TokenKind::RParen, None)?.span;
                let stage = match name.as_str() {
                    "filter" => PipeStage::Filter {
                        param,
                        body: Box::new(body),
                    },
                    "map" => PipeStage::Map {
                        param,
                        body: Box::new(body),
                    },
                    "any" => PipeStage::Any {
                        param,
                        body: Box::new(body),
                    },
                    "all" => PipeStage::All {
                        param,
                        body: Box::new(body),
                    },
                    _ => PipeStage::Find {
                        param,
                        body: Box::new(body),
                    },
                };
                Some((stage, start.merge(end)))
            }
            "fold" if matches!(self.peek().kind, TokenKind::LParen) => {
                self.advance(); // (
                let init = self.parse_expr()?;
                self.expect(&TokenKind::Comma, None)?;
                self.expect(
                    &TokenKind::Pipe,
                    Some("`fold` expects `fold(init, |acc, item| expr)`"),
                )?;
                let (acc_param, _) = self.expect_ident("accumulator parameter")?;
                self.expect(&TokenKind::Comma, None)?;
                let (item_param, _) = self.expect_ident("item parameter")?;
                self.expect(&TokenKind::Pipe, None)?;
                let body = self.parse_expr()?;
                let end = self.expect(&TokenKind::RParen, None)?.span;
                Some((
                    PipeStage::Fold {
                        init: Box::new(init),
                        acc_param,
                        item_param,
                        body: Box::new(body),
                    },
                    start.merge(end),
                ))
            }
            _ => {
                let mut extra_args = Vec::new();
                let mut end = start;
                if self.eat(&TokenKind::LParen) {
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        extra_args.push(self.parse_call_arg()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    end = self.expect(&TokenKind::RParen, None)?.span;
                }
                Some((
                    PipeStage::Call {
                        callee: name,
                        extra_args,
                    },
                    start.merge(end),
                ))
            }
        }
    }

    fn parse_or(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_and()?;
        while self.eat(&TokenKind::Or) {
            let rhs = self.parse_and()?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op: BinOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_cmp()?;
        while self.eat(&TokenKind::And) {
            let rhs = self.parse_cmp()?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op: BinOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_cmp(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_wrap()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_wrap()?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_wrap(&mut self) -> Option<Expr> {
        match self.peek().kind {
            TokenKind::OkKw => {
                let start = self.advance().span;
                let inner = self.parse_wrap()?;
                let span = start.merge(inner.span);
                Some(Expr::new(ExprKind::OkWrap(Box::new(inner)), span))
            }
            TokenKind::ErrKw => {
                let start = self.advance().span;
                let inner = self.parse_wrap()?;
                let span = start.merge(inner.span);
                Some(Expr::new(ExprKind::ErrWrap(Box::new(inner)), span))
            }
            TokenKind::SomeKw => {
                let start = self.advance().span;
                let inner = self.parse_wrap()?;
                let span = start.merge(inner.span);
                Some(Expr::new(ExprKind::SomeWrap(Box::new(inner)), span))
            }
            _ => self.parse_add(),
        }
    }

    fn parse_add(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            // Avoid treating `-x` on a new line as binary subtraction when `lhs` ended on an earlier line
            if matches!(op, BinOp::Sub) && self.peek().span.line > self.prev_span().line {
                break;
            }
            self.advance();
            let rhs = self.parse_mul()?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_unary()?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            );
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        match self.peek().kind {
            TokenKind::Minus => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Some(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Not => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Some(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_call_arg(&mut self) -> Option<CallArg> {
        let start = self.peek().span;
        let is_inout = self.eat(&TokenKind::Inout);
        let expr = self.parse_expr()?;
        let span = start.merge(expr.span);
        Some(CallArg {
            is_inout,
            expr,
            span,
        })
    }

    fn parse_postfix(&mut self) -> Option<Expr> {
        let mut expr = self.parse_primary()?;

        loop {
            match self.peek().kind {
                TokenKind::Dot => {
                    self.advance();
                    let (member, mspan) = self.expect_ident("field or variant name")?;
                    // Check if `EnumName.Variant(...)` with payload arguments on same line
                    if matches!(self.peek().kind, TokenKind::LParen)
                        && self.peek().span.line == mspan.line
                    {
                        if let ExprKind::Ident(enum_name) = expr.kind {
                            self.advance(); // (
                            let mut args = Vec::new();
                            while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                                if matches!(self.peek().kind, TokenKind::Ident(_))
                                    && matches!(self.peek_n(1).kind, TokenKind::Colon)
                                {
                                    let (aname, _) = self.expect_ident("argument name")?;
                                    self.advance(); // :
                                    let val = self.parse_expr()?;
                                    args.push((Some(aname), val));
                                } else {
                                    let val = self.parse_expr()?;
                                    args.push((None, val));
                                }
                                if !self.eat(&TokenKind::Comma) {
                                    break;
                                }
                            }
                            let end = self.expect(&TokenKind::RParen, None)?.span;
                            let span = expr.span.merge(end);
                            expr = Expr::new(
                                ExprKind::EnumInit {
                                    enum_name,
                                    variant: member,
                                    args,
                                },
                                span,
                            );
                            continue;
                        }
                    }

                    let span = expr.span.merge(mspan);
                    expr = Expr::new(
                        ExprKind::Field {
                            base: Box::new(expr),
                            field: member,
                        },
                        span,
                    );
                }
                TokenKind::LBracket if self.peek().span.line == self.prev_span().line => {
                    self.advance();
                    let index = self.parse_expr()?;
                    let end = self.expect(&TokenKind::RBracket, None)?.span;
                    let span = expr.span.merge(end);
                    expr = Expr::new(
                        ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    );
                }
                TokenKind::Question if self.peek().span.line == self.prev_span().line => {
                    let q = self.advance().span;
                    let span = expr.span.merge(q);
                    expr = Expr::new(ExprKind::Try(Box::new(expr)), span);
                }
                TokenKind::With => {
                    self.advance();
                    self.expect(
                        &TokenKind::LParen,
                        Some("Record update syntax is `record with (field: new_value)`"),
                    )?;
                    let mut updates = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        let (fname, _) = self.expect_ident("field name in `with` update")?;
                        self.expect(&TokenKind::Colon, None)?;
                        let fval = self.parse_expr()?;
                        updates.push((fname, fval));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, None)?.span;
                    let span = expr.span.merge(end);
                    expr = Expr::new(
                        ExprKind::WithUpdate {
                            base: Box::new(expr),
                            updates,
                        },
                        span,
                    );
                }
                _ => break,
            }
        }

        Some(expr)
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int(n) => {
                self.advance();
                Some(Expr::new(ExprKind::IntLit(n), tok.span))
            }
            TokenKind::Float(f) => {
                self.advance();
                Some(Expr::new(ExprKind::FloatLit(f), tok.span))
            }
            TokenKind::True => {
                self.advance();
                Some(Expr::new(ExprKind::BoolLit(true), tok.span))
            }
            TokenKind::False => {
                self.advance();
                Some(Expr::new(ExprKind::BoolLit(false), tok.span))
            }
            TokenKind::NoneKw => {
                self.advance();
                Some(Expr::new(ExprKind::NoneLit, tok.span))
            }
            TokenKind::Str(s) => {
                self.advance();
                Some(Expr::new(ExprKind::StrLit(s), tok.span))
            }
            TokenKind::InterpStr(raw_parts) => {
                self.advance();
                let mut parts = Vec::new();
                for rp in raw_parts {
                    match rp {
                        RawInterpPart::Lit(s) => parts.push(InterpPart::Literal(s)),
                        RawInterpPart::ExprSource { code, span } => {
                            match tokenize(&code) {
                                Ok(sub_tokens) => {
                                    let mut sub_parser = Parser::new(sub_tokens);
                                    if let Some(mut sub_expr) = sub_parser.parse_expr() {
                                        sub_expr.span = span;
                                        if sub_parser.errors.is_empty() {
                                            parts.push(InterpPart::Expr(sub_expr));
                                        } else {
                                            self.errors.extend(sub_parser.errors);
                                        }
                                    } else {
                                        self.errors.extend(sub_parser.errors);
                                    }
                                }
                                Err(errs) => self.errors.extend(errs),
                            }
                        }
                    }
                }
                Some(Expr::new(ExprKind::InterpStr(parts), tok.span))
            }
            TokenKind::LParen => {
                let start = self.advance().span;
                if matches!(self.peek().kind, TokenKind::RParen) {
                    let end = self.advance().span;
                    return Some(Expr::new(ExprKind::UnitLit, start.merge(end)));
                }
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen, None)?;
                Some(inner)
            }
            TokenKind::LBracket => {
                let start = self.advance().span;
                let mut elems = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBracket | TokenKind::Eof) {
                    elems.push(self.parse_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RBracket, None)?.span;
                Some(Expr::new(ExprKind::ListLit(elems), start.merge(end)))
            }
            TokenKind::HashLBrace => {
                let start = self.advance().span;
                let mut entries = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                    let k = self.parse_expr()?;
                    self.expect(&TokenKind::Colon, Some("Map entries use `key: value`"))?;
                    let v = self.parse_expr()?;
                    entries.push((k, v));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.expect(&TokenKind::RBrace, None)?.span;
                Some(Expr::new(ExprKind::MapLit(entries), start.merge(end)))
            }
            TokenKind::Match => self.parse_match_expr(),
            TokenKind::Ident(name) => {
                self.advance();
                // Same-line `(` means either StructInit `Type(field: val, ...)` or function Call `fn(a, b)`
                if matches!(self.peek().kind, TokenKind::LParen)
                    && self.peek().span.line == tok.span.line
                {
                    self.advance(); // (
                    // Named field initialization: `TypeName(field: expr, ...)`
                    let is_named_struct = matches!(self.peek().kind, TokenKind::Ident(_))
                        && matches!(self.peek_n(1).kind, TokenKind::Colon);
                    if is_named_struct {
                        let mut fields = Vec::new();
                        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                            let (fname, _) = self.expect_ident("struct field name")?;
                            self.expect(
                                &TokenKind::Colon,
                                Some("Struct initialization requires named fields: `Type(field: value)`"),
                            )?;
                            let fval = self.parse_expr()?;
                            fields.push((fname, fval));
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        let end = self.expect(&TokenKind::RParen, None)?.span;
                        return Some(Expr::new(
                            ExprKind::StructInit {
                                type_name: name,
                                fields,
                            },
                            tok.span.merge(end),
                        ));
                    }

                    let mut args = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_call_arg()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, None)?.span;
                    Some(Expr::new(
                        ExprKind::Call { callee: name, args },
                        tok.span.merge(end),
                    ))
                } else {
                    Some(Expr::new(ExprKind::Ident(name), tok.span))
                }
            }
            _ => {
                self.errors.push(Diagnostic::error(
                    "E_PARSE_EXPR",
                    format!("expected expression, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }

    fn parse_match_expr(&mut self) -> Option<Expr> {
        let start = self.advance().span; // match
        let scrutinee = self.parse_expr()?;
        let mut arms = Vec::new();

        while self.eat(&TokenKind::Case) {
            let pat = self.parse_pattern()?;
            self.expect(
                &TokenKind::FatArrow,
                Some("Match arms use `case <pattern> => <body_or_expr>`"),
            )?;
            let body = self.parse_stmt_list(&[TokenKind::Case, TokenKind::End]);
            let arm_end = self.prev_span();
            arms.push(MatchArm {
                span: pat.span().merge(arm_end),
                pattern: pat,
                body,
            });
        }

        let end = self
            .expect(&TokenKind::End, Some("Close `match` expression with `end`"))?
            .span;
        Some(Expr::new(
            ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            start.merge(end),
        ))
    }

    fn parse_pattern(&mut self) -> Option<Pattern> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::True => {
                self.advance();
                Some(Pattern::BoolLit(true, tok.span))
            }
            TokenKind::False => {
                self.advance();
                Some(Pattern::BoolLit(false, tok.span))
            }
            TokenKind::NoneKw => {
                self.advance();
                Some(Pattern::NoneLit(tok.span))
            }
            TokenKind::SomeKw => {
                self.advance();
                let has_paren = self.eat(&TokenKind::LParen);
                let (bind, bspan) = self.expect_ident("pattern binding inside `some(...)`")?;
                let end = if has_paren {
                    self.expect(&TokenKind::RParen, None)?.span
                } else {
                    bspan
                };
                Some(Pattern::Some(bind, tok.span.merge(end)))
            }
            TokenKind::OkKw => {
                self.advance();
                let has_paren = self.eat(&TokenKind::LParen);
                let (bind, bspan) = self.expect_ident("pattern binding inside `ok(...)`")?;
                let end = if has_paren {
                    self.expect(&TokenKind::RParen, None)?.span
                } else {
                    bspan
                };
                Some(Pattern::Ok(bind, tok.span.merge(end)))
            }
            TokenKind::ErrKw => {
                self.advance();
                let has_paren = self.eat(&TokenKind::LParen);
                let (bind, bspan) = self.expect_ident("pattern binding inside `err(...)`")?;
                let end = if has_paren {
                    self.expect(&TokenKind::RParen, None)?.span
                } else {
                    bspan
                };
                Some(Pattern::Err(bind, tok.span.merge(end)))
            }
            TokenKind::Int(n) => {
                self.advance();
                Some(Pattern::IntLit(n, tok.span))
            }
            TokenKind::Minus if matches!(self.peek_n(1).kind, TokenKind::Int(_)) => {
                self.advance();
                if let TokenKind::Int(n) = self.peek().kind {
                    let end = self.advance().span;
                    Some(Pattern::IntLit(-n, tok.span.merge(end)))
                } else {
                    None
                }
            }
            TokenKind::Str(s) => {
                self.advance();
                Some(Pattern::StrLit(s, tok.span))
            }
            TokenKind::Ident(s) if s == "_" => {
                self.advance();
                Some(Pattern::Wildcard(tok.span))
            }
            TokenKind::Ident(first) => {
                self.advance();
                if self.eat(&TokenKind::Dot) {
                    let (variant, vspan) = self.expect_ident("enum variant name in pattern")?;
                    let mut bindings = Vec::new();
                    let mut end = vspan;
                    if self.eat(&TokenKind::LParen) {
                        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                            let (b, _) = self.expect_ident("variant payload binding")?;
                            bindings.push(b);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        end = self.expect(&TokenKind::RParen, None)?.span;
                    }
                    Some(Pattern::EnumVariant {
                        enum_name: first,
                        variant,
                        bindings,
                        span: tok.span.merge(end),
                    })
                } else {
                    Some(Pattern::Bind(first, tok.span))
                }
            }
            _ => {
                self.errors.push(Diagnostic::error(
                    "E_PARSE_PATTERN",
                    format!("expected match pattern, found {}", tok.kind.describe()),
                    tok.span,
                ));
                None
            }
        }
    }
}
