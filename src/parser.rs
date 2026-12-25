use std::collections::VecDeque;

use crate::ast::*;
use crate::diag::Diagnostic;
use crate::lexer::{lex_recovering, Comment, RawInterpPart, Token, TokenKind};
use crate::span::Span;

/// Deepest allowed nesting of expressions / types / statements.
const MAX_NESTING: usize = 120;

/// Parses an executable program (comments are dropped).
pub fn parse_program(source: &str) -> Result<Program, Vec<Diagnostic>> {
    let mut prog = parse_program_full(source, 0)?;
    strip_comments(&mut prog);
    Ok(prog)
}

/// Parses a program keeping comments (for `fmt` and `patch`). `file` tags every span.
pub fn parse_program_full(source: &str, file: u32) -> Result<Program, Vec<Diagnostic>> {
    let (lexed, lex_errors) = lex_recovering(source, file);
    let starts = if lex_errors.is_empty() {
        Vec::new()
    } else {
        block_starts(&lexed.tokens)
    };
    let mut parser = Parser::new(lexed.tokens, lexed.comments);
    let program = parser.parse_program();
    if lex_errors.is_empty() && parser.errors.is_empty() {
        return Ok(program);
    }

    // Invalid characters make the syntax errors of their own block meaningless; those of other
    // blocks are still worth reporting in the same round.
    let block_of = |span: Span| starts.partition_point(|(start, _)| *start <= span.start);
    let bad: Vec<usize> = lex_errors.iter().map(|d| block_of(d.span)).collect();
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut repeats: Vec<(usize, usize)> = Vec::new(); // (block, further occurrences) per error
    let mut derailed: Option<usize> = None;
    for (mut d, block) in lex_errors.into_iter().zip(bad.iter().copied()) {
        // After an unclosed string or interpolation the rest of the block is misread.
        if derailed == Some(block) {
            continue;
        }
        if matches!(d.code, "E_LEX_UNTERMINATED_STR" | "E_LEX_INTERP") {
            derailed = Some(block);
        }
        let same = |(e, (b, _)): (&Diagnostic, &(usize, usize))| *b == block && e.message == d.message;
        match errors.iter().zip(&repeats).position(same) {
            Some(i) => repeats[i].1 += 1,
            None => {
                d.block_id = block.checked_sub(1).and_then(|i| starts[i].1.clone());
                errors.push(d);
                repeats.push((block, 0));
            }
        }
    }
    for (d, (_, more)) in errors.iter_mut().zip(repeats) {
        if more > 0 {
            d.message.push_str(&format!(" ({more} more in this block)"));
        }
    }
    errors.extend(parser.errors.into_iter().filter(|d| !bad.contains(&block_of(d.span))));
    errors.sort_by_key(|d| d.span.start);
    Err(errors)
}

/// Byte offset and ID of every top-level block, in source order.
fn block_starts(tokens: &[Token]) -> Vec<(usize, Option<String>)> {
    let next = tokens.iter().skip(1).map(Some).chain([None]);
    tokens
        .iter()
        .zip(next)
        .filter(|(t, _)| t.span.col == 1)
        .filter_map(|(t, next)| {
            let kind = match t.kind {
                TokenKind::Const => "const",
                TokenKind::Type => "type",
                TokenKind::Enum => "enum",
                TokenKind::Fn => "fn",
                TokenKind::Test => "test",
                _ => return None,
            };
            let id = match next.map(|n| &n.kind) {
                Some(TokenKind::Ident(n) | TokenKind::Str(n)) => Some(format!("{kind}:{n}")),
                _ => None,
            };
            Some((t.span.start, id))
        })
        .collect()
}

#[derive(Debug, Clone)]
struct OpenBlock {
    what: &'static str,
    line: usize,
    /// Column of the first token on the opener's line.
    indent: usize,
    span: Span,
}

struct Parser {
    tokens: Vec<Token>,
    comments: VecDeque<Comment>,
    pos: usize,
    errors: Vec<Diagnostic>,
    depth: usize,
    /// Semantic ID of the block being parsed, attached to every syntax error.
    block_id: Option<String>,
    /// Blocks still waiting for their `end`, innermost last.
    open: Vec<OpenBlock>,
    /// Parsing the inside of `${...}`.
    in_interp: bool,
    /// First block whose `end` was indented as if it belonged to an outer block.
    suspect: Option<OpenBlock>,
}

impl Parser {
    fn new(tokens: Vec<Token>, comments: Vec<Comment>) -> Self {
        Self {
            tokens,
            comments: comments.into(),
            pos: 0,
            errors: Vec::new(),
            in_interp: false,
            depth: 0,
            block_id: None,
            open: Vec::new(),
            suspect: None,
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

    fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        let hit = self.at(expected);
        if hit {
            self.advance();
        }
        hit
    }

    fn report(&mut self, mut d: Diagnostic) {
        if d.block_id.is_none() {
            d.block_id = self.block_id.clone();
        }
        self.errors.push(d);
    }

    fn expect(&mut self, expected: &TokenKind, hint: Option<&str>) -> Option<Token> {
        if self.at(expected) {
            return Some(self.advance());
        }
        let found = self.peek();
        let mut d = Diagnostic::error(
            "E_PARSE_EXPECTED",
            format!(
                "expected `{}`, found {}",
                expected.spelling(),
                found.kind.describe()
            ),
            found.span,
        );
        if let Some(h) = hint {
            d = d.with_hint(h);
        }
        self.report(d);
        None
    }

    fn enter(&mut self) -> Option<()> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            let span = self.peek().span;
            self.report(
                Diagnostic::error("E_NESTING_TOO_DEEP", "code is nested too deeply", span)
                    .with_hint("Split the expression into `let` bindings or helper functions"),
            );
            return None;
        }
        Some(())
    }

    // ---- Block structure (`... end`) ----

    fn first_on_line(&self, idx: usize) -> bool {
        idx == 0 || self.tokens[idx - 1].span.line != self.tokens[idx].span.line
    }

    fn open_block(&mut self, what: &'static str, opener: usize) {
        let mut first = opener;
        while !self.first_on_line(first) {
            first -= 1;
        }
        let span = self.tokens[opener].span;
        self.open.push(OpenBlock {
            what,
            line: span.line,
            indent: self.tokens[first].span.col,
            span,
        });
    }

    /// Consumes the `end` of the innermost open block, or explains precisely which block lacks one.
    fn close_block(&mut self) -> Option<Span> {
        if self.at(&TokenKind::End) {
            let span = self.peek().span;
            if self.suspect.is_none() && self.first_on_line(self.pos) {
                self.suspect = self.open.last().filter(|o| span.col < o.indent).cloned();
            }
            self.advance();
            self.open.pop();
            return Some(span);
        }
        let culprit = self.suspect.take().or_else(|| self.open.last().cloned());
        if let Some(o) = culprit {
            let found = self.peek().kind.describe();
            let found_line = self.peek().span.line;
            let nested_fn = matches!(self.peek().kind, TokenKind::Fn) && self.peek().span.col > 1;
            let mut hint = format!(
                "Add `end` after the body of the `{}` that starts at line {}",
                o.what, o.line
            );
            if nested_fn {
                hint.push_str("; functions cannot be nested, so move the inner `fn` to the top level");
            } else if o.what == "if" {
                hint.push_str("; for multi-way conditions use `elif`, which shares one `end`");
            }
            self.report(
                Diagnostic::error(
                    "E_MISSING_END",
                    format!(
                        "`{}` block opened at line {} is never closed (reached {found} at line {found_line})",
                        o.what, o.line
                    ),
                    o.span,
                )
                .with_hint(hint),
            );
        }
        None
    }

    fn at_top_level_keyword(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Const
                | TokenKind::Type
                | TokenKind::Enum
                | TokenKind::Fn
                | TokenKind::Test
                | TokenKind::Import
                | TokenKind::Module
        )
    }

    // ---- Comments ----

    /// Comments located before the current token.
    fn take_comments(&mut self) -> Vec<Comment> {
        let limit = match self.peek().kind {
            TokenKind::Eof => usize::MAX,
            _ => self.peek().span.start,
        };
        let mut out = Vec::new();
        while self.comments.front().map_or(false, |c| c.span.start < limit) {
            out.extend(self.comments.pop_front());
        }
        out
    }

    /// Splits pending comments: trailing ones document the previous element, the rest the next one.
    fn take_element_comments(&mut self, prev: Option<&mut Vec<Comment>>) -> Vec<Comment> {
        let mut pending = self.take_comments();
        if let Some(prev) = prev {
            let split = pending.iter().take_while(|c| c.trailing).count();
            prev.extend(pending.drain(..split));
        }
        pending.iter_mut().for_each(|c| c.trailing = false);
        pending
    }

    fn expect_ident(&mut self, context: &str) -> Option<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(s) => {
                self.advance();
                Some((s, tok.span))
            }
            _ => {
                let mut d = Diagnostic::error(
                    "E_PARSE_IDENT",
                    format!("expected {context}, found {}", tok.kind.describe()),
                    tok.span,
                );
                if let Some(kw) = tok.kind.keyword() {
                    d = d.with_hint(format!(
                        "`{kw}` is a reserved keyword; pick another name, e.g. `{kw}_value`"
                    ));
                }
                self.report(d);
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
                let mut d = Diagnostic::error(
                    "E_PARSE_STR",
                    format!("expected string literal for {context}, found {}", tok.kind.describe()),
                    tok.span,
                );
                if matches!(tok.kind, TokenKind::InterpStr(_)) {
                    d = d.with_hint("This string must be constant; write `\\${` for a literal `${`");
                }
                self.report(d);
                None
            }
        }
    }

    /// Skips to the next line that starts a top-level block. Because those keywords can never appear
    /// at the start of a line inside a body, one broken block never corrupts the diagnostics of others.
    fn sync_top_level(&mut self) {
        while !matches!(self.peek().kind, TokenKind::Eof)
            && !(self.at_top_level_keyword() && self.first_on_line(self.pos))
        {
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
        let mut header_comments = Vec::new();
        if matches!(self.peek().kind, TokenKind::Module | TokenKind::Import) {
            header_comments = self.take_element_comments(None);
        }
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
        let mut comments = self.take_comments();
        while !matches!(self.peek().kind, TokenKind::Eof) {
            let start = self.pos;
            match self.parse_item() {
                Some(mut item) => {
                    let mut own = std::mem::take(&mut comments);
                    // `const LIMIT: Int = 5  # why` documents that block, not the next one.
                    let mut after = self.take_element_comments(Some(&mut own));
                    own.iter_mut().for_each(|c| c.trailing = false);
                    comments.append(&mut after);
                    *item.leading_comments_mut() = own;
                    items.push(item);
                }
                None => {
                    if self.pos == start {
                        self.advance();
                    }
                    self.sync_top_level();
                }
            }
            self.block_id = None;
            self.depth = 0;
            self.open.clear();
            self.suspect = None;
            comments.extend(self.take_element_comments(None));
        }

        Program {
            module_name,
            imports,
            items,
            header_comments,
            footer_comments: comments,
            files: Vec::new(),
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
                let (code, hint) = match &tok.kind {
                    TokenKind::End => (
                        "E_EXTRA_END",
                        "Every block is already closed here: remove this `end`, or check that an earlier `end` did not close its `fn` too soon",
                    ),
                    TokenKind::Import => (
                        "E_PARSE_TOP_LEVEL",
                        "Move `import` lines to the top of the file, directly after `module`",
                    ),
                    TokenKind::Module => (
                        "E_PARSE_TOP_LEVEL",
                        "`module <name>` must be the first line of the file and may appear only once",
                    ),
                    TokenKind::Let | TokenKind::Mut => (
                        "E_PARSE_TOP_LEVEL",
                        "There are no global variables; use `const NAME: Type = value` or move the binding into a `fn`",
                    ),
                    TokenKind::Ident(s) if matches!(s.as_str(), "def" | "func" | "function" | "pub") => {
                        ("E_PARSE_TOP_LEVEL", "Declare functions with `fn name(param: Type) -> Type ... end`")
                    }
                    TokenKind::Ident(s) if matches!(s.as_str(), "struct" | "class" | "interface") => {
                        ("E_PARSE_TOP_LEVEL", "Declare records with `type Name ... end` and variants with `enum Name ... end`")
                    }
                    _ => (
                        "E_PARSE_TOP_LEVEL",
                        "Top-level blocks must start with `type`, `enum`, `const`, `fn`, or `test`",
                    ),
                };
                self.report(
                    Diagnostic::error(
                        code,
                        format!("unexpected {} at top level", tok.kind.describe()),
                        tok.span,
                    )
                    .with_hint(hint),
                );
                None
            }
        }
    }

    fn parse_const(&mut self) -> Option<ConstDecl> {
        let start = self.advance().span; // const
        let (name, _) = self.expect_ident("constant name")?;
        self.block_id = Some(format!("const:{name}"));
        self.expect(&TokenKind::Colon, Some("Constants require an explicit type: `const NAME: Int = 10`"))?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, None)?;
        let value = self.parse_expr()?;
        let span = start.merge(value.span);
        Some(ConstDecl {
            name,
            ty,
            value,
            comments: Vec::new(),
            span,
        })
    }

    fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let opener = self.pos;
        let start = self.advance().span; // type
        let (name, _) = self.expect_ident("type name")?;
        self.block_id = Some(format!("type:{name}"));
        self.open_block("type", opener);
        let mut intent = None;
        if self.eat(&TokenKind::Intent) {
            intent = Some(self.expect_str("type intent summary")?.0);
        }

        let mut fields: Vec<FieldDecl> = Vec::new();
        loop {
            let comments = self.take_element_comments(fields.last_mut().map(|f| &mut f.comments));
            if matches!(self.peek().kind, TokenKind::End | TokenKind::Eof) || self.at_top_level_keyword() {
                let end = self.close_block()?;
                return Some(TypeDecl {
                    name,
                    intent,
                    fields,
                    comments: Vec::new(),
                    tail_comments: comments,
                    span: start.merge(end),
                });
            }
            let (fname, fstart) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, Some("Fields use `name: Type` syntax"))?;
            let fty = self.parse_type()?;
            let fend = self.prev_span();
            if self.at(&TokenKind::Eq) {
                let sp = self.peek().span;
                self.report(
                    Diagnostic::error("E_PARSE_FIELD_DEFAULT", "fields cannot have default values", sp)
                        .with_hint("Declare `name: Type` only and add a constructor `fn new_...()` that fills in the defaults"),
                );
                return None;
            }
            self.eat(&TokenKind::Comma);
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
                comments,
                span: fstart.merge(fend),
            });
        }
    }

    fn parse_enum_decl(&mut self) -> Option<EnumDecl> {
        let opener = self.pos;
        let start = self.advance().span; // enum
        let (name, _) = self.expect_ident("enum name")?;
        self.block_id = Some(format!("enum:{name}"));
        self.open_block("enum", opener);
        let mut intent = None;
        if self.eat(&TokenKind::Intent) {
            intent = Some(self.expect_str("enum intent summary")?.0);
        }

        let mut variants: Vec<VariantDecl> = Vec::new();
        loop {
            let comments = self.take_element_comments(variants.last_mut().map(|v| &mut v.comments));
            if matches!(self.peek().kind, TokenKind::End | TokenKind::Eof) || self.at_top_level_keyword() {
                let end = self.close_block()?;
                return Some(EnumDecl {
                    name,
                    intent,
                    variants,
                    comments: Vec::new(),
                    tail_comments: comments,
                    span: start.merge(end),
                });
            }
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
                        comments: Vec::new(),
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
                comments,
                span: vstart.merge(vend),
            });
        }
    }

    fn parse_fn_decl(&mut self) -> Option<FnDecl> {
        let opener = self.pos;
        let start = self.advance().span; // fn
        let (name, _) = self.expect_ident("function name")?;
        self.block_id = Some(format!("fn:{name}"));
        self.open_block("fn", opener);
        self.expect(&TokenKind::LParen, Some("Declare functions as `fn name(param: Type) -> Type`"))?;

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

        let capabilities = self.parse_uses_clause()?;

        // Parse block specification header: `intent`, `require`, `ensure`
        let mut intent = None;
        let mut requires = Vec::new();
        let mut ensures = Vec::new();

        loop {
            match self.peek().kind {
                TokenKind::Intent => {
                    self.advance();
                    intent = Some(self.expect_str("function intent summary")?.0);
                }
                TokenKind::Require => {
                    let comments = self.take_comments();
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
                        comments,
                        span: rstart.merge(rend),
                    });
                }
                TokenKind::Ensure => {
                    let comments = self.take_comments();
                    let estart = self.advance().span;
                    let cond = self.parse_expr()?;
                    let eend = self.prev_span();
                    ensures.push(EnsureClause {
                        cond,
                        comments,
                        span: estart.merge(eend),
                    });
                }
                _ => break,
            }
        }

        let body = self.parse_stmt_list(&[TokenKind::End])?;
        let end = self.close_block()?;

        Some(FnDecl {
            name,
            params,
            ret_ty,
            capabilities,
            intent,
            requires,
            ensures,
            body,
            comments: Vec::new(),
            span: start.merge(end),
        })
    }

    fn parse_uses_clause(&mut self) -> Option<Vec<Capability>> {
        let mut capabilities = Vec::new();
        if !self.eat(&TokenKind::Uses) {
            return Some(capabilities);
        }
        loop {
            let (mut cap_name, cstart) =
                self.expect_ident("capability name (e.g. `io`, `fs.read`)")?;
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
                    self.report(
                        Diagnostic::error(
                            "E_UNKNOWN_CAPABILITY",
                            format!("unknown capability `{cap_name}`"),
                            cstart.merge(cend),
                        )
                        .with_hint(
                            "Valid capabilities are: `io`, `fs.read`, `fs.write`, `env`, `time`, `rand`, `net`",
                        ),
                    );
                }
            }
            if !self.eat(&TokenKind::Comma) {
                return Some(capabilities);
            }
        }
    }

    fn parse_test_decl(&mut self) -> Option<TestDecl> {
        let opener = self.pos;
        let start = self.advance().span; // test
        let name = match self.peek().kind.clone() {
            TokenKind::Str(s) | TokenKind::Ident(s) => {
                self.advance();
                s
            }
            _ => self.expect_str("test name")?.0,
        };
        self.block_id = Some(format!("test:{name}"));
        self.open_block("test", opener);
        let capabilities = self.parse_uses_clause()?;
        let body = self.parse_stmt_list(&[TokenKind::End])?;
        let end = self.close_block()?;
        Some(TestDecl {
            name,
            capabilities,
            body,
            comments: Vec::new(),
            span: start.merge(end),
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
        self.enter()?;
        let ty = self.parse_primary_type_inner()?;
        self.depth -= 1;
        Some(ty)
    }

    fn parse_primary_type_inner(&mut self) -> Option<TypeExpr> {
        if self.eat(&TokenKind::LParen) {
            let inner = self.parse_type()?;
            self.expect(&TokenKind::RParen, None)?;
            return Some(inner);
        }
        let (name, name_span) = self.expect_ident("type name")?;
        match name.as_str() {
            "Unit" => Some(TypeExpr::Unit),
            "List" => {
                self.expect(&TokenKind::LBracket, Some("Generic types use square brackets: `List[ElemType]`"))?;
                let elem = self.parse_type()?;
                self.expect(&TokenKind::RBracket, None)?;
                Some(TypeExpr::List(Box::new(elem)))
            }
            "Map" => {
                self.expect(&TokenKind::LBracket, Some("Generic types use square brackets: `Map[KeyType, ValType]`"))?;
                let k = self.parse_type()?;
                self.expect(&TokenKind::Comma, None)?;
                let v = self.parse_type()?;
                self.expect(&TokenKind::RBracket, None)?;
                Some(TypeExpr::Map(Box::new(k), Box::new(v)))
            }
            _ => {
                if self.at(&TokenKind::LBracket) || self.at(&TokenKind::Lt) {
                    let hint = match name.as_str() {
                        "Option" | "Optional" | "Maybe" => "Write an optional value as `T?`".to_string(),
                        "Result" => "Write a fallible result as `T ! E`".to_string(),
                        "Array" | "Vec" | "Set" | "Seq" => {
                            "Use `List[T]`, or `Map[K, Bool]` for a set".to_string()
                        }
                        "Dict" | "HashMap" => "Use `Map[K, V]`".to_string(),
                        _ => "Only `List[T]` and `Map[K, V]` take type arguments; declare a concrete `type` instead"
                            .to_string(),
                    };
                    self.report(
                        Diagnostic::error("E_PARSE_GENERIC", format!("`{name}` is not a generic type"), name_span)
                            .with_hint(hint),
                    );
                    return None;
                }
                Some(TypeExpr::Named(name))
            }
        }
    }

    /// Parses statements up to (not including) a stop token. `None` means a syntax error was already
    /// reported for this top-level block; parsing resumes at the next block.
    fn parse_stmt_list(&mut self, stop_tokens: &[TokenKind]) -> Option<Vec<Stmt>> {
        let mut stmts = Vec::new();
        loop {
            stmts.extend(self.take_comments().into_iter().map(Stmt::Comment));
            if matches!(self.peek().kind, TokenKind::Eof)
                || self.at_top_level_keyword()
                || stop_tokens.iter().any(|t| self.at(t))
            {
                return Some(stmts);
            }
            self.enter()?;
            let stmt = self.parse_stmt()?;
            self.depth -= 1;
            stmts.push(stmt);
        }
    }

    /// `if cond`, `elif cond`, or `else if cond`; an optional trailing `then` is tolerated.
    fn eat_block_then(&mut self) {
        let then_ends_line = matches!(self.peek().kind, TokenKind::Then)
            && self.peek_n(1).span.line != self.peek().span.line;
        if then_ends_line {
            self.advance();
        }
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
                self.eat_block_then();
                if matches!(self.peek().kind, TokenKind::Then) {
                    self.pos = saved;
                    let expr = self.parse_expr()?;
                    Some(Stmt::Expr(expr))
                } else {
                    self.open_block("if", saved);
                    self.parse_if_stmt_after_cond(self.tokens[saved].span, cond)
                }
            }
            TokenKind::While => {
                self.open_block("while", self.pos);
                let start = self.advance().span;
                let cond = self.parse_expr()?;
                let body = self.parse_stmt_list(&[TokenKind::End])?;
                let end = self.close_block()?;
                Some(Stmt::While {
                    cond,
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::For => {
                self.open_block("for", self.pos);
                let start = self.advance().span;
                let (var, _) = self.expect_ident("loop variable")?;
                self.expect(&TokenKind::In, Some("Use `for item in collection` or `for i in 0..n`"))?;
                let first = self.parse_expr()?;
                let range = match self.peek().kind {
                    TokenKind::DotDot => Some(false),
                    TokenKind::DotDotEq => Some(true),
                    _ => None,
                };
                let range_end = match range {
                    Some(inclusive) => {
                        self.advance();
                        Some((self.parse_expr()?, inclusive))
                    }
                    None => None,
                };
                let body = self.parse_stmt_list(&[TokenKind::End])?;
                let span = start.merge(self.close_block()?);
                Some(match range_end {
                    Some((end, inclusive)) => Stmt::ForRange {
                        var,
                        start: first,
                        end,
                        inclusive,
                        body,
                        span,
                    },
                    None => Stmt::ForIn {
                        var,
                        iter: first,
                        body,
                        span,
                    },
                })
            }
            TokenKind::Else | TokenKind::Elif | TokenKind::Case | TokenKind::Then => {
                let tok = self.peek().clone();
                let kw = tok.kind.spelling();
                let owner = if kw == "case" { "match" } else { "if" };
                self.report(
                    Diagnostic::error(
                        "E_PARSE_STRAY",
                        format!("`{kw}` does not belong to an open `{owner}` block"),
                        tok.span,
                    )
                    .with_hint(format!(
                        "An `end` above probably closed the `{owner}` too early, or a nested block is missing its own `end`"
                    )),
                );
                None
            }
            TokenKind::Require | TokenKind::Ensure | TokenKind::Intent | TokenKind::Uses => {
                let tok = self.peek().clone();
                let kw = tok.kind.spelling();
                self.report(
                    Diagnostic::error(
                        "E_PARSE_CONTRACT_POSITION",
                        format!("`{kw}` must appear in the function header, before the first statement"),
                        tok.span,
                    )
                    .with_hint(format!(
                        "Move `{kw}` directly below the `fn` line, or use `assert <cond>` inside the body"
                    )),
                );
                None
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
                // Python's `assert cond, "message"` is accepted; `fmt` writes the canonical `else`.
                // On a new line, `else` belongs to the enclosing `if`.
                let same_line = self.peek().span.line == self.prev_span().line;
                let message = if same_line && (self.eat(&TokenKind::Else) || self.eat(&TokenKind::Comma)) {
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
                    TokenKind::PercentEq => Some(AssignOp::ModAssign),
                    _ => None,
                };

                let Some(op) = assign_op else {
                    if matches!(self.peek().kind, TokenKind::Colon) {
                        let span = self.peek().span;
                        self.report(
                            Diagnostic::error("E_PARSE_DECL", "unexpected `:` after an expression", span)
                                .with_hint("Declare variables with `let name: Type = value` (or `mut` if it changes)"),
                        );
                        return None;
                    }
                    return Some(Stmt::Expr(lhs));
                };
                self.advance();
                if lhs.place_root().is_none() {
                    self.report(
                        Diagnostic::error(
                            "E_INVALID_ASSIGN_TARGET",
                            "invalid left-hand side of assignment",
                            lhs.span,
                        )
                        .with_hint(
                            "Assign to a variable, field, or element: `x = v`, `rec.field = v`, `grid[i][j] = v` (compare with `==`)",
                        ),
                    );
                    return None;
                }
                let rhs = self.parse_expr()?;
                let span = lhs.span.merge(rhs.span);
                Some(Stmt::Assign {
                    target: lhs,
                    op,
                    value: rhs,
                    span,
                })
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
        self.expect(&TokenKind::Eq, Some("Every binding needs an initial value: `let name = <expr>`"))?;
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
        const STOPS: &[TokenKind] = &[TokenKind::Elif, TokenKind::Else, TokenKind::End];
        let first_body = self.parse_stmt_list(STOPS)?;
        let mut branches = vec![(first_cond, first_body)];
        let mut else_body = None;

        loop {
            if self.eat(&TokenKind::Elif) {
                let cond = self.parse_expr()?;
                self.eat_block_then();
                branches.push((cond, self.parse_stmt_list(STOPS)?));
                continue;
            }
            if !self.at(&TokenKind::Else) {
                break;
            }
            let else_line = self.advance().span.line;
            // `else if cond` on one line is `elif` (unless it is an inline `if c then a else b`)
            if matches!(self.peek().kind, TokenKind::If) && self.peek().span.line == else_line {
                let saved = self.pos;
                self.advance();
                let cond = self.parse_expr()?;
                self.eat_block_then();
                if !matches!(self.peek().kind, TokenKind::Then) {
                    branches.push((cond, self.parse_stmt_list(STOPS)?));
                    continue;
                }
                self.pos = saved;
            }
            else_body = Some(self.parse_stmt_list(&[TokenKind::End])?);
            break;
        }

        let end = self.close_block()?;
        Some(Stmt::If {
            branches,
            else_body,
            span: start.merge(end),
        })
    }

    // ---- Expressions ----

    fn parse_expr(&mut self) -> Option<Expr> {
        self.enter()?;
        let e = self.parse_expr_inner()?;
        self.depth -= 1;
        Some(e)
    }

    fn parse_expr_inner(&mut self) -> Option<Expr> {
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
            Some("This stage takes a lambda, e.g. `|x| x > 0` (wrap a named function as `|x| my_fn(x)`)"),
        )?;
        let (param, _) = self.expect_ident("lambda parameter")?;
        self.expect(
            &TokenKind::Pipe,
            Some("Lambda parameter types are inferred: write `|x| expr` with a single name"),
        )?;
        let body = self.parse_expr()?;
        Some((param, body))
    }

    fn parse_pipe_stage(&mut self) -> Option<(PipeStage, Span)> {
        let (name, start) = self.expect_ident("pipeline stage function or combinator")?;
        match name.as_str() {
            "filter" | "map" | "any" | "all" | "find" | "sort_by"
                if matches!(self.peek().kind, TokenKind::LParen) =>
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
                    "sort_by" => PipeStage::SortBy {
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
        let mut lhs = self.parse_not()?;
        while self.eat(&TokenKind::And) {
            let rhs = self.parse_not()?;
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

    /// `not` binds looser than comparisons, as in Python: `not a == b` is `not (a == b)`.
    fn parse_not(&mut self) -> Option<Expr> {
        if !self.at(&TokenKind::Not) {
            return self.parse_cmp();
        }
        self.enter()?;
        let start = self.advance().span;
        let inner = self.parse_not()?;
        self.depth -= 1;
        let span = start.merge(inner.span);
        Some(Expr::new(
            ExprKind::Unary {
                op: UnaryOp::Not,
                expr: Box::new(inner),
            },
            span,
        ))
    }

    fn cmp_op(&self) -> Option<BinOp> {
        Some(match self.peek().kind {
            TokenKind::EqEq => BinOp::Eq,
            TokenKind::BangEq => BinOp::Ne,
            TokenKind::Lt => BinOp::Lt,
            TokenKind::Le => BinOp::Le,
            TokenKind::Gt => BinOp::Gt,
            TokenKind::Ge => BinOp::Ge,
            _ => return None,
        })
    }

    fn parse_cmp(&mut self) -> Option<Expr> {
        let lhs = self.parse_wrap()?;
        let Some(op) = self.cmp_op() else {
            return Some(lhs);
        };
        self.advance();
        let rhs = self.parse_wrap()?;
        if let Some(op2) = self.cmp_op() {
            let sp = self.peek().span;
            let (a, b) = (op.as_str(), op2.as_str());
            self.report(
                Diagnostic::error("E_CMP_CHAIN", "comparisons cannot be chained", sp).with_hint(format!(
                    "Write `x {a} y and y {b} z`, or add parentheses to compare a `Bool` result"
                )),
            );
            return None;
        }
        let span = lhs.span.merge(rhs.span);
        Some(Expr::new(
            ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            span,
        ))
    }

    fn parse_wrap(&mut self) -> Option<Expr> {
        let make: fn(Box<Expr>) -> ExprKind = match self.peek().kind {
            TokenKind::OkKw => ExprKind::OkWrap,
            TokenKind::ErrKw => ExprKind::ErrWrap,
            TokenKind::SomeKw => ExprKind::SomeWrap,
            _ => return self.parse_add(),
        };
        self.enter()?;
        let start = self.advance().span;
        let inner = self.parse_wrap()?;
        self.depth -= 1;
        let span = start.merge(inner.span);
        Some(Expr::new(make(Box::new(inner)), span))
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
        let op = match self.peek().kind {
            TokenKind::Minus if matches!(self.peek_n(1).kind, TokenKind::IntMinMagnitude) => {
                let start = self.advance().span;
                let end = self.advance().span;
                return Some(Expr::new(ExprKind::IntLit(i64::MIN), start.merge(end)));
            }
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Not => UnaryOp::Not,
            _ => return self.parse_postfix(),
        };
        self.enter()?;
        let start = self.advance().span;
        let expr = self.parse_unary()?;
        self.depth -= 1;
        let span = start.merge(expr.span);
        Some(Expr::new(
            ExprKind::Unary {
                op,
                expr: Box::new(expr),
            },
            span,
        ))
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
                        self.report(
                            Diagnostic::error(
                                "E_METHOD_CALL",
                                format!("Blocks has no method calls (`.{member}(...)`)"),
                                mspan,
                            )
                            .with_hint(format!(
                                "Call a function or use a pipeline: `{member}(value)` or `value |> {member}()`"
                            )),
                        );
                        return None;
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
                    let next = self.peek();
                    let ternary = next.span.line == q.line
                        && matches!(
                            next.kind,
                            TokenKind::Ident(_)
                                | TokenKind::Str(_)
                                | TokenKind::InterpStr(_)
                                | TokenKind::Int(_)
                                | TokenKind::Float(_)
                                | TokenKind::True
                                | TokenKind::False
                                | TokenKind::NoneKw
                                | TokenKind::SomeKw
                                | TokenKind::LParen
                        );
                    if ternary {
                        self.report(
                            Diagnostic::error("E_PARSE_TERNARY", "there is no `cond ? a : b` operator", q)
                                .with_hint("Write `if cond then a else b`"),
                        );
                        return None;
                    }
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
                        RawInterpPart::Expr { tokens, span } => {
                            let mut sub = Parser::new(tokens, Vec::new());
                            sub.depth = self.depth;
                            sub.block_id = self.block_id.clone();
                            sub.in_interp = true;
                            let parsed = sub.parse_expr();
                            if sub.errors.is_empty() && !matches!(sub.peek().kind, TokenKind::Eof) {
                                let extra = sub.peek().clone();
                                sub.report(
                                    Diagnostic::error(
                                        "E_INTERP_TRAILING",
                                        format!("unexpected {} inside `${{...}}`", extra.kind.describe()),
                                        extra.span,
                                    )
                                    .with_hint("Each `${...}` holds exactly one expression (there are no format specifiers)"),
                                );
                            }
                            match parsed {
                                Some(e) if sub.errors.is_empty() => parts.push(InterpPart::Expr(e)),
                                _ => {
                                    for d in sub.errors.iter_mut().filter(|d| d.span.is_synthetic()) {
                                        d.span = span;
                                    }
                                    self.errors.append(&mut sub.errors);
                                    return None;
                                }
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
            TokenKind::IntMinMagnitude => {
                self.report(
                    Diagnostic::error(
                        "E_LEX_INT_OVERFLOW",
                        "integer literal `9223372036854775808` overflows 64-bit signed Int",
                        tok.span,
                    )
                    .with_hint("`Int` ranges from -9223372036854775808 to 9223372036854775807"),
                );
                None
            }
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
                let hint = match tok.kind {
                    TokenKind::Bang => Some("Logical negation is `not x` (`!` only appears in types: `T ! E`)"),
                    TokenKind::Pipe => Some("Only `filter`, `map`, `fold`, `any`, `all`, `find`, and `sort_by` pipeline stages accept `|x| ...` lambdas"),
                    TokenKind::If => Some("Wrap an inline `if` used as an operand in parentheses: `a + (if c then x else y)`"),
                    TokenKind::DotDot | TokenKind::DotDotEq => Some("`a..b` is only valid in `for i in a..b`; use `range(a, b)` for a list"),
                    TokenKind::RParen | TokenKind::RBracket => Some("An operand is missing before this closing bracket"),
                    TokenKind::HashLBrace | TokenKind::RBrace => Some("Map literals are written `#{\"key\": value}`"),
                    TokenKind::Inout => Some("`inout` is only valid directly in front of a call argument: `push(inout xs, v)`"),
                    TokenKind::OkKw | TokenKind::ErrKw | TokenKind::SomeKw | TokenKind::Not => {
                        Some("Wrap this operand in parentheses")
                    }
                    _ => None,
                };
                let mut d = Diagnostic::error(
                    "E_PARSE_EXPR",
                    format!("expected expression, found {}", tok.kind.describe()),
                    tok.span,
                );
                if let Some(h) = hint {
                    d = d.with_hint(h);
                } else if let Some(kw) = tok.kind.keyword() {
                    d = d.with_hint(format!("`{kw}` is a reserved keyword and cannot be used as a value or name here"));
                }
                self.report(d);
                None
            }
        }
    }

    fn parse_match_expr(&mut self) -> Option<Expr> {
        if self.in_interp {
            let at = self.peek().span;
            self.report(
                Diagnostic::error("E_INTERP_MATCH", "`match` is not allowed inside `${...}`", at)
                    .with_hint("Compute it first: `let text = match ... end`, then write `${text}`"),
            );
            return None;
        }
        self.open_block("match", self.pos);
        let start = self.advance().span; // match
        let scrutinee = self.parse_expr()?;
        let mut arms = Vec::new();

        while self.eat(&TokenKind::Case) {
            let pat = self.parse_pattern()?;
            let same_line = self.peek().span.line == self.prev_span().line;
            self.expect(
                &TokenKind::FatArrow,
                Some(if !same_line { "Write `=>` after the pattern, also when the arm's statements start on the next line" } else { "Match arms use `case <pattern> => <value or statements>` with exactly one pattern (no guards, no `|` alternatives; use `if` inside the arm)" }),
            )?;
            let body = self.parse_stmt_list(&[TokenKind::Case, TokenKind::End])?;
            let arm_end = self.prev_span();
            arms.push(MatchArm {
                span: pat.span().merge(arm_end),
                pattern: pat,
                body,
            });
        }

        if !matches!(self.peek().kind, TokenKind::End | TokenKind::Eof) && !self.at_top_level_keyword() {
            self.expect(&TokenKind::Case, Some("Write each arm as `case <pattern> => <value or statements>`"))?;
        }
        let end = self.close_block()?;
        Some(Expr::new(
            ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            start.merge(end),
        ))
    }

    /// A variable inside a pattern. Patterns do not nest, which deserves a better answer than
    /// "expected identifier".
    fn expect_binding(&mut self, what: &str) -> Option<(String, Span)> {
        let tok = self.peek().clone();
        let nested = match tok.kind {
            TokenKind::Ident(_) => matches!(self.peek_n(1).kind, TokenKind::Dot | TokenKind::LParen),
            TokenKind::SomeKw
            | TokenKind::NoneKw
            | TokenKind::OkKw
            | TokenKind::ErrKw
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Minus
            | TokenKind::Int(_)
            | TokenKind::Str(_) => true,
            _ => false,
        };
        if nested {
            self.report(
                Diagnostic::error("E_PATTERN_NESTED", "patterns do not nest: only a variable name fits here", tok.span)
                    .with_hint("Bind a name, then use a second `match` or an `if` on it inside the arm: `case some x => match x ... end`"),
            );
            return None;
        }
        self.expect_ident(what)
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
                let (bind, bspan) = self.expect_binding("pattern binding inside `some(...)`")?;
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
                let (bind, bspan) = self.expect_binding("pattern binding inside `ok(...)`")?;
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
                let (bind, bspan) = self.expect_binding("pattern binding inside `err(...)`")?;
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
                            let (b, _) = self.expect_binding("variant payload binding")?;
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
                self.report(
                    Diagnostic::error(
                        "E_PARSE_PATTERN",
                        format!("expected match pattern, found {}", tok.kind.describe()),
                        tok.span,
                    )
                    .with_hint(
                        "Patterns: `_`, a name, `42`, `\"text\"`, `true`, `none`, `some(x)`, `ok(x)`, `err(e)`, `Enum.Variant(a, b)`",
                    ),
                );
                None
            }
        }
    }
}
