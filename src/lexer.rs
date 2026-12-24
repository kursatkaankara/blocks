use crate::diag::Diagnostic;
use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub enum RawInterpPart {
    Lit(String),
    ExprSource { code: String, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals & Identifiers
    Int(i64),
    Float(f64),
    Str(String),
    InterpStr(Vec<RawInterpPart>),
    Ident(String),

    // Keywords
    Module,
    Import,
    Const,
    Type,
    Enum,
    Fn,
    Test,
    End,
    Intent,
    Uses,
    Require,
    Ensure,
    Let,
    Mut,
    Inout,
    If,
    Then,
    Elif,
    Else,
    While,
    For,
    In,
    Match,
    Case,
    With,
    Return,
    Assert,
    Break,
    Continue,
    True,
    False,
    NoneKw,
    SomeKw,
    OkKw,
    ErrKw,
    And,
    Or,
    Not,

    // Punctuation & Operators
    LParen,     // (
    RParen,     // )
    LBracket,   // [
    RBracket,   // ]
    HashLBrace, // #{
    RBrace,     // }
    Comma,      // ,
    Colon,      // :
    Dot,        // .
    DotDot,     // ..
    DotDotEq,   // ..=
    Arrow,      // ->
    FatArrow,   // =>
    PipeGt,     // |>
    Pipe,       // |
    Question,   // ?
    Bang,       // !
    Eq,         // =
    EqEq,       // ==
    BangEq,     // !=
    Lt,         // <
    Le,         // <=
    Gt,         // >
    Ge,         // >=
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    Percent,    // %
    PlusEq,     // +=
    MinusEq,    // -=
    StarEq,     // *=
    SlashEq,    // /=

    Eof,
}

impl TokenKind {
    pub fn describe(&self) -> String {
        match self {
            TokenKind::Int(n) => format!("integer `{n}`"),
            TokenKind::Float(f) => format!("float `{f}`"),
            TokenKind::Str(s) => format!("string \"{s}\""),
            TokenKind::InterpStr(_) => "interpolated string".to_string(),
            TokenKind::Ident(s) => format!("identifier `{s}`"),
            TokenKind::Eof => "end of file".to_string(),
            other => format!("`{other:?}`"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(source: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let mut lexer = Lexer::new(source);
    lexer.lex_all()
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
    errors: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
            errors: Vec::new(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn advance_char(&mut self) -> Option<char> {
        if self.pos >= self.bytes.len() {
            return None;
        }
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

    fn skip_line_comment(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'\n' {
                break;
            }
            self.advance_char();
        }
    }

    fn lex_all(&mut self) -> Result<Vec<Token>, Vec<Diagnostic>> {
        let mut tokens = Vec::new();

        while let Some(b) = self.peek() {
            // Skip whitespace
            if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                self.advance_char();
                continue;
            }

            // Comments: `# ...` (except `#{` map literal), `-- ...`, or `// ...`
            if b == b'#' && self.peek_next() != Some(b'{') {
                self.skip_line_comment();
                continue;
            }
            if (b == b'-' && self.peek_next() == Some(b'-'))
                || (b == b'/' && self.peek_next() == Some(b'/'))
            {
                self.skip_line_comment();
                continue;
            }

            let start = self.pos;
            let line = self.line;
            let col = self.col;

            // Strings (with `${...}` interpolation support)
            if b == b'"' {
                if let Some(tok) = self.lex_string(start, line, col) {
                    tokens.push(tok);
                }
                continue;
            }

            // Numbers
            if b.is_ascii_digit() {
                tokens.push(self.lex_number(start, line, col));
                continue;
            }

            // Identifiers & Keywords
            if b.is_ascii_alphabetic() || b == b'_' {
                tokens.push(self.lex_ident_or_kw(start, line, col));
                continue;
            }

            // Operators & Punctuation
            self.advance_char();
            let kind = match b {
                b'(' => TokenKind::LParen,
                b')' => TokenKind::RParen,
                b'[' => TokenKind::LBracket,
                b']' => TokenKind::RBracket,
                b'}' => TokenKind::RBrace,
                b',' => TokenKind::Comma,
                b':' => TokenKind::Colon,
                b'?' => TokenKind::Question,
                b'%' => TokenKind::Percent,
                b'#' if self.peek() == Some(b'{') => {
                    self.advance_char();
                    TokenKind::HashLBrace
                }
                b'.' => {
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
                b'-' => {
                    if self.peek() == Some(b'>') {
                        self.advance_char();
                        TokenKind::Arrow
                    } else if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::MinusEq
                    } else {
                        TokenKind::Minus
                    }
                }
                b'+' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::PlusEq
                    } else {
                        TokenKind::Plus
                    }
                }
                b'*' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::StarEq
                    } else {
                        TokenKind::Star
                    }
                }
                b'/' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                b'=' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::EqEq
                    } else if self.peek() == Some(b'>') {
                        self.advance_char();
                        TokenKind::FatArrow
                    } else {
                        TokenKind::Eq
                    }
                }
                b'!' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                b'<' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::Le
                    } else {
                        TokenKind::Lt
                    }
                }
                b'>' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::Ge
                    } else {
                        TokenKind::Gt
                    }
                }
                b'|' => {
                    if self.peek() == Some(b'>') {
                        self.advance_char();
                        TokenKind::PipeGt
                    } else {
                        TokenKind::Pipe
                    }
                }
                _ => {
                    let bad = &self.src[start..self.pos];
                    let span = Span::new(start, self.pos, line, col);
                    let mut diag =
                        Diagnostic::error("E_LEX_CHAR", format!("unexpected character `{bad}`"), span);
                    if bad == ";" {
                        diag = diag.with_hint("Blocks does not use semicolons `;` — remove `;`");
                    } else if bad == "{" {
                        diag = diag.with_hint(
                            "Blocks uses `end` instead of `{ ... }` braces (use `#{` for Map literals)",
                        );
                    } else if bad == "&" {
                        diag = diag.with_hint(
                            "Use `and` for logical AND, or `inout` for mutable parameter borrowing",
                        );
                    }
                    self.errors.push(diag);
                    continue;
                }
            };

            tokens.push(Token {
                kind,
                span: Span::new(start, self.pos, line, col),
            });
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.pos, self.pos, self.line, self.col),
        });

        if self.errors.is_empty() {
            Ok(tokens)
        } else {
            Err(std::mem::take(&mut self.errors))
        }
    }

    fn lex_string(&mut self, start: usize, line: usize, col: usize) -> Option<Token> {
        // Consume opening quote
        self.advance_char();
        let mut current_lit = String::new();
        let mut parts: Vec<RawInterpPart> = Vec::new();
        let mut has_interp = false;

        loop {
            match self.peek() {
                None | Some(b'\n') => {
                    let span = Span::new(start, self.pos, line, col);
                    self.errors.push(
                        Diagnostic::error("E_LEX_UNTERMINATED_STR", "unterminated string literal", span)
                            .with_hint("Close the string literal with a matching `\"` on the same line"),
                    );
                    return None;
                }
                Some(b'"') => {
                    self.advance_char();
                    break;
                }
                Some(b'\\') => {
                    self.advance_char();
                    match self.advance_char() {
                        Some('n') => current_lit.push('\n'),
                        Some('r') => current_lit.push('\r'),
                        Some('t') => current_lit.push('\t'),
                        Some('\\') => current_lit.push('\\'),
                        Some('"') => current_lit.push('"'),
                        Some('$') => current_lit.push('$'),
                        Some(other) => {
                            current_lit.push('\\');
                            current_lit.push(other);
                        }
                        None => {}
                    }
                }
                Some(b'$') if self.peek_next() == Some(b'{') => {
                    has_interp = true;
                    if !current_lit.is_empty() {
                        parts.push(RawInterpPart::Lit(std::mem::take(&mut current_lit)));
                    }
                    self.advance_char(); // $
                    self.advance_char(); // {
                    let expr_start = self.pos;
                    let expr_line = self.line;
                    let expr_col = self.col;
                    let mut depth = 1usize;
                    let mut in_inner_str = false;

                    while let Some(c_byte) = self.peek() {
                        if in_inner_str {
                            if c_byte == b'\\' {
                                self.advance_char();
                                self.advance_char();
                                continue;
                            }
                            if c_byte == b'"' {
                                in_inner_str = false;
                            }
                            self.advance_char();
                            continue;
                        }
                        if c_byte == b'"' {
                            in_inner_str = true;
                            self.advance_char();
                            continue;
                        }
                        if c_byte == b'{' {
                            depth += 1;
                            self.advance_char();
                            continue;
                        }
                        if c_byte == b'}' {
                            depth -= 1;
                            if depth == 0 {
                                let expr_end = self.pos;
                                let code = self.src[expr_start..expr_end].to_string();
                                self.advance_char(); // consume closing `}`
                                parts.push(RawInterpPart::ExprSource {
                                    code,
                                    span: Span::new(expr_start, expr_end, expr_line, expr_col),
                                });
                                break;
                            }
                            self.advance_char();
                            continue;
                        }
                        self.advance_char();
                    }

                    if depth != 0 {
                        let span = Span::new(expr_start, self.pos, expr_line, expr_col);
                        self.errors.push(
                            Diagnostic::error(
                                "E_LEX_INTERP",
                                "unclosed `${...}` interpolation inside string",
                                span,
                            )
                            .with_hint("Close the interpolated expression with `}`"),
                        );
                        return None;
                    }
                }
                Some(_) => {
                    if let Some(ch) = self.advance_char() {
                        current_lit.push(ch);
                    }
                }
            }
        }

        let span = Span::new(start, self.pos, line, col);
        if has_interp {
            if !current_lit.is_empty() {
                parts.push(RawInterpPart::Lit(current_lit));
            }
            Some(Token {
                kind: TokenKind::InterpStr(parts),
                span,
            })
        } else {
            Some(Token {
                kind: TokenKind::Str(current_lit),
                span,
            })
        }
    }

    fn lex_number(&mut self, start: usize, line: usize, col: usize) -> Token {
        let mut is_float = false;
        let mut raw = String::new();

        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                raw.push(b as char);
                self.advance_char();
            } else if b == b'_' {
                self.advance_char();
            } else {
                break;
            }
        }

        // Check fractional part (avoid consuming `..` range operator as decimal point!)
        if self.peek() == Some(b'.')
            && self.peek_next() != Some(b'.')
            && self.peek_at(1).map_or(false, |d| d.is_ascii_digit())
        {
            is_float = true;
            raw.push('.');
            self.advance_char();
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    raw.push(b as char);
                    self.advance_char();
                } else if b == b'_' {
                    self.advance_char();
                } else {
                    break;
                }
            }
        }

        let span = Span::new(start, self.pos, line, col);
        if is_float {
            let val = raw.parse::<f64>().unwrap_or(0.0);
            Token {
                kind: TokenKind::Float(val),
                span,
            }
        } else {
            match raw.parse::<i64>() {
                Ok(val) => Token {
                    kind: TokenKind::Int(val),
                    span,
                },
                Err(_) => {
                    self.errors.push(Diagnostic::error(
                        "E_LEX_INT_OVERFLOW",
                        format!("integer literal `{raw}` overflows 64-bit signed Int"),
                        span,
                    ));
                    Token {
                        kind: TokenKind::Int(0),
                        span,
                    }
                }
            }
        }
    }

    fn lex_ident_or_kw(&mut self, start: usize, line: usize, col: usize) -> Token {
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.advance_char();
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match text {
            "module" => TokenKind::Module,
            "import" => TokenKind::Import,
            "const" => TokenKind::Const,
            "type" => TokenKind::Type,
            "enum" => TokenKind::Enum,
            "fn" => TokenKind::Fn,
            "test" => TokenKind::Test,
            "end" => TokenKind::End,
            "intent" => TokenKind::Intent,
            "uses" => TokenKind::Uses,
            "require" => TokenKind::Require,
            "ensure" => TokenKind::Ensure,
            "let" => TokenKind::Let,
            "mut" => TokenKind::Mut,
            "inout" => TokenKind::Inout,
            "if" => TokenKind::If,
            "then" => TokenKind::Then,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "while" => TokenKind::While,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "match" => TokenKind::Match,
            "case" => TokenKind::Case,
            "with" => TokenKind::With,
            "return" => TokenKind::Return,
            "assert" => TokenKind::Assert,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "none" => TokenKind::NoneKw,
            "some" => TokenKind::SomeKw,
            "ok" => TokenKind::OkKw,
            "err" => TokenKind::ErrKw,
            "and" => TokenKind::And,
            "or" => TokenKind::Or,
            "not" => TokenKind::Not,
            _ => TokenKind::Ident(text.to_string()),
        };
        Token {
            kind,
            span: Span::new(start, self.pos, line, col),
        }
    }
}
