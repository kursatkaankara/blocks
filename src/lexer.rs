use crate::diag::Diagnostic;
use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub enum RawInterpPart {
    Lit(String),
    /// `${...}` already tokenized in place, so every nested span points at the real source.
    Expr { tokens: Vec<Token>, span: Span },
}

/// A source comment kept as trivia so `blocks fmt` / `blocks patch` never lose human notes.
#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub text: String,
    /// `true` when code precedes the comment on the same line.
    pub trailing: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals & Identifiers
    Int(i64),
    /// `9223372036854775808`: only valid directly after unary `-` (it is `Int`'s minimum).
    IntMinMagnitude,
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
    PercentEq,  // %=

    Eof,
}

const KEYWORDS: &[(&str, TokenKind)] = &[
    ("module", TokenKind::Module),
    ("import", TokenKind::Import),
    ("const", TokenKind::Const),
    ("type", TokenKind::Type),
    ("enum", TokenKind::Enum),
    ("fn", TokenKind::Fn),
    ("test", TokenKind::Test),
    ("end", TokenKind::End),
    ("intent", TokenKind::Intent),
    ("uses", TokenKind::Uses),
    ("require", TokenKind::Require),
    ("ensure", TokenKind::Ensure),
    ("let", TokenKind::Let),
    ("mut", TokenKind::Mut),
    ("inout", TokenKind::Inout),
    ("if", TokenKind::If),
    ("then", TokenKind::Then),
    ("elif", TokenKind::Elif),
    ("else", TokenKind::Else),
    ("while", TokenKind::While),
    ("for", TokenKind::For),
    ("in", TokenKind::In),
    ("match", TokenKind::Match),
    ("case", TokenKind::Case),
    ("with", TokenKind::With),
    ("return", TokenKind::Return),
    ("assert", TokenKind::Assert),
    ("break", TokenKind::Break),
    ("continue", TokenKind::Continue),
    ("true", TokenKind::True),
    ("false", TokenKind::False),
    ("none", TokenKind::NoneKw),
    ("some", TokenKind::SomeKw),
    ("ok", TokenKind::OkKw),
    ("err", TokenKind::ErrKw),
    ("and", TokenKind::And),
    ("or", TokenKind::Or),
    ("not", TokenKind::Not),
];

impl TokenKind {
    /// Source spelling of a reserved word, if this token is one.
    pub fn keyword(&self) -> Option<&'static str> {
        KEYWORDS.iter().find(|(_, k)| k == self).map(|(s, _)| *s)
    }

    pub fn symbol(&self) -> Option<&'static str> {
        Some(match self {
            TokenKind::LParen => "(",
            TokenKind::RParen => ")",
            TokenKind::LBracket => "[",
            TokenKind::RBracket => "]",
            TokenKind::HashLBrace => "#{",
            TokenKind::RBrace => "}",
            TokenKind::Comma => ",",
            TokenKind::Colon => ":",
            TokenKind::Dot => ".",
            TokenKind::DotDot => "..",
            TokenKind::DotDotEq => "..=",
            TokenKind::Arrow => "->",
            TokenKind::FatArrow => "=>",
            TokenKind::PipeGt => "|>",
            TokenKind::Pipe => "|",
            TokenKind::Question => "?",
            TokenKind::Bang => "!",
            TokenKind::Eq => "=",
            TokenKind::EqEq => "==",
            TokenKind::BangEq => "!=",
            TokenKind::Lt => "<",
            TokenKind::Le => "<=",
            TokenKind::Gt => ">",
            TokenKind::Ge => ">=",
            TokenKind::Plus => "+",
            TokenKind::Minus => "-",
            TokenKind::Star => "*",
            TokenKind::Slash => "/",
            TokenKind::Percent => "%",
            TokenKind::PlusEq => "+=",
            TokenKind::MinusEq => "-=",
            TokenKind::StarEq => "*=",
            TokenKind::SlashEq => "/=",
            TokenKind::PercentEq => "%=",
            _ => return None,
        })
    }

    /// Exact spelling of fixed tokens (keywords, operators, punctuation).
    pub fn spelling(&self) -> &'static str {
        self.keyword().or_else(|| self.symbol()).unwrap_or("token")
    }

    pub fn describe(&self) -> String {
        match self {
            TokenKind::Int(n) => format!("integer `{n}`"),
            TokenKind::IntMinMagnitude => "integer `9223372036854775808`".to_string(),
            TokenKind::Float(f) => format!("float `{f}`"),
            TokenKind::Str(s) => format!("string \"{s}\""),
            TokenKind::InterpStr(_) => "interpolated string".to_string(),
            TokenKind::Ident(s) => format!("identifier `{s}`"),
            TokenKind::Eof => "end of file".to_string(),
            other => format!("`{}`", other.spelling()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(source: &str) -> Result<LexOutput, Vec<Diagnostic>> {
    tokenize_file(source, 0)
}

pub fn tokenize_file(source: &str, file: u32) -> Result<LexOutput, Vec<Diagnostic>> {
    let (out, errors) = lex_recovering(source, file);
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// Lexes the whole file even if some characters are invalid; those are skipped and reported.
pub fn lex_recovering(source: &str, file: u32) -> (LexOutput, Vec<Diagnostic>) {
    let mut lexer = Lexer::new(source, file);
    let tokens = lexer.lex_all(source.len());
    let out = LexOutput {
        tokens,
        comments: lexer.comments,
    };
    (out, lexer.errors)
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
    file: u32,
    /// Line of the most recently produced token (0 = none): tells trailing comments apart.
    last_code_line: usize,
    in_interp: bool,
    /// Open braces: `true` for `{` around a block, as in C, `false` for `#{`.
    braces: Vec<bool>,
    comments: Vec<Comment>,
    errors: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, file: u32) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            // Skip a UTF-8 byte order mark if an editor added one
            pos: if src.starts_with('\u{feff}') { 3 } else { 0 },
            line: 1,
            col: 1,
            braces: Vec::new(),
            file,
            last_code_line: 0,
            in_interp: false,
            comments: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn span_from(&self, start: usize, line: usize, col: usize) -> Span {
        Span::new(start, self.pos, line, col).in_file(self.file)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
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

    /// Consumes a comment through end of line and records it as trivia.
    fn lex_line_comment(&mut self, marker_len: usize) {
        let (start, line, col) = (self.pos, self.line, self.col);
        while self.peek().map_or(false, |b| b != b'\n') {
            self.advance_char();
        }
        let text = self.src[start + marker_len..self.pos].trim().to_string();
        self.comments.push(Comment {
            text,
            trailing: self.last_code_line == line,
            span: self.span_from(start, line, col),
        });
    }

    /// Lexes tokens until byte offset `limit` (end of file, or the closing `}` of an interpolation).
    fn lex_all(&mut self, limit: usize) -> Vec<Token> {
        let mut tokens: Vec<Token> = Vec::new();

        while let Some(b) = self.peek().filter(|_| self.pos < limit) {
            if let Some(t) = tokens.last() {
                self.last_code_line = t.span.line;
            }

            // Skip whitespace
            if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                self.advance_char();
                continue;
            }

            if self.in_interp && b == b'#' && self.peek_next() != Some(b'{') {
                let (start, line, col) = (self.pos, self.line, self.col);
                while self.pos < limit {
                    self.advance_char();
                }
                let span = self.span_from(start, line, col);
                self.errors.push(
                    Diagnostic::error("E_LEX_INTERP", "comments are not allowed inside `${...}`", span)
                        .with_hint("Move the comment outside of the string"),
                );
                continue;
            }
            // Comments: `# ...` anywhere (except `#{` map literal)
            if b == b'#' && self.peek_next() != Some(b'{') {
                self.lex_line_comment(1);
                continue;
            }
            // `// ...` and `-- ...` are comments only on their own line. After code they would silently
            // swallow Python's floor division (`n // 2`) or a double minus (`a --b`), so they are errors.
            let slashes = b == b'/' && self.peek_next() == Some(b'/');
            let dashes = b == b'-' && self.peek_next() == Some(b'-');
            if slashes || dashes {
                if self.last_code_line == self.line {
                    let (start, line, col) = (self.pos, self.line, self.col);
                    self.advance_char();
                    self.advance_char();
                    let span = self.span_from(start, line, col);
                    if dashes && self.at_code_end() {
                        self.push_step(span, "--", TokenKind::MinusEq, &mut tokens);
                        continue;
                    }
                    let (sym, hint) = if slashes {
                        ("//", "For integer division write `a / b` (`Int / Int` already truncates); for a trailing comment use `#`")
                    } else {
                        ("--", "To subtract a negative write `a - (-b)`, to decrement write `x -= 1`; for a trailing comment use `#`")
                    };
                    self.errors.push(
                        Diagnostic::error(
                            "E_AMBIGUOUS_COMMENT",
                            format!("`{sym}` after code is not allowed because it would silently comment out the rest of the line"),
                            span,
                        )
                        .with_hint(hint),
                    );
                    while self.peek().map_or(false, |b| b != b'\n') {
                        self.advance_char();
                    }
                } else {
                    self.lex_line_comment(2);
                }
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

            // `'text'`, `f"{x}"`, and `` `${x}` `` from other languages
            let foreign_quote = b == b'\'' || b == b'`' || (b == b'f' && self.peek_next() == Some(b'"'));
            if foreign_quote {
                if let Some((len, text)) = foreign_string(&self.src[start..]) {
                    for _ in self.src[start..start + len].chars() {
                        self.advance_char();
                    }
                    let span = self.span_from(start, line, col);
                    self.errors.push(
                        Diagnostic::error("E_LEX_QUOTES", "strings are written in double quotes", span)
                            .with_hint(format!("Write `{text}`; `${{expr}}` inserts a value into any string"))
                            .with_edit(span, text),
                    );
                    tokens.push(Token { kind: TokenKind::Str(String::new()), span });
                    continue;
                }
            }

            // Numbers
            if b.is_ascii_digit() {
                if let Some(tok) = self.lex_number(start, line, col) {
                    tokens.push(tok);
                }
                continue;
            }

            // Identifiers & Keywords
            if b.is_ascii_alphabetic() || b == b'_' {
                tokens.push(self.lex_ident_or_kw(start, line, col));
                continue;
            }

            // Operators from other languages: one precise error instead of a confusing cascade
            // `List<List<Int>>`: two closing brackets, which the parser reports.
            let line_so_far = self.src[..start].rsplit('\n').next().unwrap_or("");
            let in_type = ["List<", "Map<", "Vec<", "Array<", "Option<", "Optional<", "Dict<", "HashMap<"]
                .iter()
                .any(|t| line_so_far.contains(t));
            if let Some((sym, hint)) = self.foreign_operator().filter(|(s, _)| *s != ">>" || !in_type) {
                for _ in 0..sym.len() {
                    self.advance_char();
                }
                let span = self.span_from(start, line, col);
                if sym == "++" && self.at_code_end() {
                    self.push_step(span, sym, TokenKind::PlusEq, &mut tokens);
                    continue;
                }
                let mut d = Diagnostic::error("E_LEX_CHAR", format!("`{sym}` is not a Blocks operator"), span)
                    .with_hint(hint);
                let same = match sym {
                    "===" => Some((TokenKind::EqEq, "==")),
                    "!==" => Some((TokenKind::BangEq, "!=")),
                    "&&" => Some((TokenKind::And, "and")),
                    // `||` may also be a lambda without parameters.
                    "||" if self.last_code_line == line => Some((TokenKind::Or, "or")),
                    _ => None,
                };
                if let Some((kind, text)) = same {
                    let spaced = |c: Option<&u8>| c.map_or(true, |c| c.is_ascii_whitespace());
                    let before = if spaced(start.checked_sub(1).and_then(|i| self.bytes.get(i))) { "" } else { " " };
                    let after = if spaced(self.bytes.get(self.pos)) { "" } else { " " };
                    d.edit(span, format!("{before}{text}{after}"));
                    tokens.push(Token { kind, span });
                }
                self.errors.push(d);
                continue;
            }

            // Operators & Punctuation
            self.advance_char();
            let kind = match b {
                b'(' => TokenKind::LParen,
                b')' => TokenKind::RParen,
                b'[' => TokenKind::LBracket,
                b']' => TokenKind::RBracket,
                b'}' if self.braces.pop() == Some(true) => {
                    let span = self.span_from(start, line, col);
                    let goes_on = ["else", "elif"].iter().any(|w| self.src[self.pos..].trim_start().starts_with(w));
                    let mut d = Diagnostic::error("E_LEX_CHAR", "blocks end with `end`, not with `}`", span)
                        .with_hint("Write `end`; before `else` and `elif` write nothing");
                    d.edit(span, if goes_on { "" } else { "end" });
                    self.errors.push(d);
                    if goes_on {
                        continue;
                    }
                    TokenKind::End
                }
                b'}' => TokenKind::RBrace,
                b',' => TokenKind::Comma,
                b':' => TokenKind::Colon,
                b'?' => TokenKind::Question,
                b'%' => {
                    if self.peek() == Some(b'=') {
                        self.advance_char();
                        TokenKind::PercentEq
                    } else {
                        TokenKind::Percent
                    }
                }
                b'#' if self.peek() == Some(b'{') => {
                    self.advance_char();
                    self.braces.push(false);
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
                    let hint = match bad {
                        ";" => Some("Blocks does not use semicolons `;` — remove `;`"),
                        "{" => Some("Blocks uses `end` instead of `{ ... }` braces (use `#{` for Map literals)"),
                        "&" => Some("Use `and` for logical AND, or `inout` for mutable parameter borrowing"),
                        "'" => Some("Strings use double quotes: \"text\""),
                        "`" => Some("Strings use double quotes with `${expr}` interpolation: \"n = ${n}\""),
                        "@" => Some("Blocks has no decorators or attributes — remove `@`"),
                        _ if bad.chars().all(char::is_alphabetic) => {
                            Some("Identifiers use ASCII letters, digits, and `_`; any language is fine inside strings and comments")
                        }
                        _ => None,
                    };
                    let span = self.span_from(start, line, col);
                    let mut diag =
                        Diagnostic::error("E_LEX_CHAR", format!("unexpected character `{bad}`"), span);
                    if let Some(h) = hint {
                        diag = diag.with_hint(h);
                    }
                    if bad == "{" && self.at_code_end() {
                        self.braces.push(true);
                        diag.edit(span, "");
                    }
                    if bad == ";" {
                        diag.edit(span, if self.at_code_end() { "" } else { "\n" });
                    }
                    self.errors.push(diag);
                    continue;
                }
            };

            tokens.push(Token {
                kind,
                span: self.span_from(start, line, col),
            });
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: self.span_from(self.pos, self.line, self.col),
        });
        tokens
    }

    /// Only blanks or a comment follow on this line.
    fn at_code_end(&self) -> bool {
        let rest = self.src[self.pos..].lines().next().unwrap_or("").trim_start();
        rest.is_empty() || rest.starts_with([';', '#'])
    }

    /// `x++` and `x--` as statements: read on as if it were `x += 1`.
    fn push_step(&mut self, span: Span, sym: &str, op: TokenKind, tokens: &mut Vec<Token>) {
        let text = if sym == "++" { " += 1" } else { " -= 1" };
        self.errors.push(
            Diagnostic::error("E_LEX_CHAR", format!("`{sym}` is not a Blocks operator"), span)
                .with_hint(format!("Write `x{text}`"))
                .with_edit(span, text),
        );
        tokens.push(Token { kind: op, span });
        tokens.push(Token { kind: TokenKind::Int(1), span });
    }

    fn foreign_operator(&self) -> Option<(&'static str, &'static str)> {
        const FOREIGN: &[(&str, &str)] = &[
            ("===", "Use `==` for equality"),
            ("!==", "Use `!=` for inequality"),
            ("&&", "Use `and` for logical AND"),
            ("||", "Use `or` for logical OR"),
            ("++", "Use `x += 1` to increment"),
            ("**", "Use `pow(a, b)` with `Float` arguments for exponentiation"),
            ("<<", "Bit shifts are not supported; multiply by a power of two"),
            (">>", "Bit shifts are not supported; divide by a power of two"),
        ];
        let rest = &self.bytes[self.pos..];
        FOREIGN
            .iter()
            .find(|(sym, _)| rest.starts_with(sym.as_bytes()))
            .copied()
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
                    let span = self.span_from(start, line, col);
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
                    let esc = (self.pos, self.line, self.col);
                    self.advance_char();
                    match self.advance_char() {
                        Some('n') => current_lit.push('\n'),
                        Some('r') => current_lit.push('\r'),
                        Some('t') => current_lit.push('\t'),
                        Some('\\') => current_lit.push('\\'),
                        Some('"') => current_lit.push('"'),
                        Some('$') => current_lit.push('$'),
                        Some('0') => current_lit.push('\0'),
                        Some('u') => match self.lex_unicode_escape() {
                            Some(c) => current_lit.push(c),
                            None => {
                                self.push_escape_error(esc, "malformed `\\u{...}` escape".to_string());
                            }
                        },
                        Some(other) => {
                            self.push_escape_error(esc, format!("unknown escape sequence `\\{other}`"));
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
                    let (expr_start, expr_line, expr_col) = (self.pos, self.line, self.col);
                    let Some(expr_end) = self.find_interp_end() else {
                        while self.peek().map_or(false, |b| b != b'\n') {
                            self.advance_char();
                        }
                        let span = self.span_from(expr_start, expr_line, expr_col);
                        self.errors.push(
                            Diagnostic::error(
                                "E_LEX_INTERP",
                                "unclosed `${...}` interpolation inside string",
                                span,
                            )
                            .with_hint("Close the interpolated expression with `}` on the same line; move longer expressions into a `let` (write `\\${` for a literal `${`)"),
                        );
                        return None;
                    };
                    self.in_interp = true;
                    let tokens = self.lex_all(expr_end);
                    self.in_interp = false;
                    let span = self.span_from(expr_start, expr_line, expr_col);
                    self.advance_char(); // closing `}`
                    parts.push(RawInterpPart::Expr { tokens, span });
                }
                Some(_) => {
                    if let Some(ch) = self.advance_char() {
                        current_lit.push(ch);
                    }
                }
            }
        }

        let span = self.span_from(start, line, col);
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

    fn push_escape_error(&mut self, (start, line, col): (usize, usize, usize), msg: String) {
        let span = self.span_from(start, line, col);
        self.errors.push(
            Diagnostic::error("E_LEX_ESCAPE", msg, span).with_hint(
                "Valid escapes are `\\n`, `\\r`, `\\t`, `\\0`, `\\\\`, `\\\"`, `\\$`, and `\\u{1F600}`; write `\\\\` for a literal backslash",
            ),
        );
    }

    /// Parses `{HEX}` after `\u`.
    fn lex_unicode_escape(&mut self) -> Option<char> {
        if self.peek() != Some(b'{') {
            return None;
        }
        self.advance_char();
        let start = self.pos;
        while self.peek().map_or(false, |b| b.is_ascii_hexdigit()) {
            self.advance_char();
        }
        let code = u32::from_str_radix(&self.src[start..self.pos], 16).ok()?;
        if self.peek() != Some(b'}') {
            return None;
        }
        self.advance_char();
        char::from_u32(code)
    }

    /// Byte offset of the `}` closing the interpolation that starts at `self.pos` (same line only).
    fn find_interp_end(&self) -> Option<usize> {
        self.scan_interp(self.pos)
    }

    /// From just after `${` to its `}`; nested strings may contain interpolations themselves.
    fn scan_interp(&self, mut i: usize) -> Option<usize> {
        let mut depth = 1usize;
        loop {
            match *self.bytes.get(i)? {
                b'\n' => return None,
                b'"' => i = self.scan_string(i + 1)?,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// From just after an opening quote to the closing one.
    fn scan_string(&self, mut i: usize) -> Option<usize> {
        loop {
            match *self.bytes.get(i)? {
                b'\n' => return None,
                b'"' => return Some(i),
                b'\\' => i += 1,
                b'$' if self.bytes.get(i + 1) == Some(&b'{') => i = self.scan_interp(i + 2)?,
                _ => {}
            }
            i += 1;
        }
    }

    fn eat_digits(&mut self, raw: &mut String, radix: u32) {
        while let Some(b) = self.peek() {
            if (b as char).is_digit(radix) {
                raw.push(b as char);
            } else if b != b'_' {
                break;
            }
            self.advance_char();
        }
    }

    fn lex_number(&mut self, start: usize, line: usize, col: usize) -> Option<Token> {
        let mut is_float = false;
        let mut raw = String::new();
        let radix = match (self.peek(), self.peek_next()) {
            (Some(b'0'), Some(b'x')) => 16,
            (Some(b'0'), Some(b'b')) => 2,
            _ => 10,
        };

        if radix != 10 {
            self.advance_char();
            self.advance_char();
            self.eat_digits(&mut raw, radix);
        } else {
            self.eat_digits(&mut raw, 10);
            // Fractional part (never consumes the `..` range operator)
            if self.peek() == Some(b'.') && self.peek_next().map_or(false, |d| d.is_ascii_digit()) {
                is_float = true;
                raw.push('.');
                self.advance_char();
                self.eat_digits(&mut raw, 10);
            }
            // Exponent: `1e9`, `2.5e-3`
            if matches!(self.peek(), Some(b'e' | b'E')) {
                let sign = matches!(self.peek_next(), Some(b'+' | b'-')) as usize;
                if self.bytes.get(self.pos + 1 + sign).map_or(false, |d| d.is_ascii_digit()) {
                    is_float = true;
                    raw.push('e');
                    self.advance_char();
                    if sign == 1 {
                        raw.push(self.peek().unwrap_or(b'+') as char);
                        self.advance_char();
                    }
                    self.eat_digits(&mut raw, 10);
                }
            }
        }

        // `10px`, `1i64`, `0x`: never silently split a literal into two tokens
        let bad_suffix = self.peek().map_or(false, |b| b.is_ascii_alphanumeric());
        if raw.is_empty() || bad_suffix {
            while self.peek().map_or(false, |b| b.is_ascii_alphanumeric() || b == b'_') {
                self.advance_char();
            }
            let span = self.span_from(start, line, col);
            let text = &self.src[start..self.pos];
            self.errors.push(
                Diagnostic::error("E_LEX_NUMBER", format!("invalid numeric literal `{text}`"), span)
                    .with_hint("Write integers as `42`, `1_000`, `0xFF`, `0b101` and floats as `3.5`, `1e-9` without type suffixes"),
            );
            return None;
        }

        let span = self.span_from(start, line, col);
        let kind = if is_float {
            let val = raw.parse::<f64>().unwrap_or(f64::INFINITY);
            if !val.is_finite() {
                self.errors.push(Diagnostic::error(
                    "E_LEX_FLOAT_OVERFLOW",
                    format!("float literal `{raw}` is out of range for 64-bit Float"),
                    span,
                ));
            }
            TokenKind::Float(val)
        } else if radix == 10 && raw.trim_start_matches('0') == "9223372036854775808" {
            TokenKind::IntMinMagnitude
        } else {
            match i64::from_str_radix(&raw, radix) {
                Ok(val) => TokenKind::Int(val),
                Err(_) => {
                    self.errors.push(
                        Diagnostic::error(
                            "E_LEX_INT_OVERFLOW",
                            format!("integer literal `{raw}` overflows 64-bit signed Int"),
                            span,
                        )
                        .with_hint("`Int` ranges from -9223372036854775808 to 9223372036854775807"),
                    );
                    TokenKind::Int(0)
                }
            }
        };
        Some(Token { kind, span })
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
        let kind = KEYWORDS
            .iter()
            .find(|(kw, _)| *kw == text)
            .map(|(_, k)| k.clone())
            .unwrap_or_else(|| TokenKind::Ident(text.to_string()));
        Token {
            kind,
            span: self.span_from(start, line, col),
        }
    }
}

/// Reads a string literal of another language at the start of `src`. Returns its length and the
/// same text as a Blocks literal, or `None` when the translation is not certain.
fn foreign_string(src: &str) -> Option<(usize, String)> {
    let is_f = src.starts_with('f');
    let body = &src[usize::from(is_f)..];
    let quote = body.chars().next()?;
    let mut out = String::from("\"");
    let mut chars = body.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\n' => return None,
            '\\' => {
                let (_, e) = chars.next()?;
                if e != quote || quote == '"' {
                    out.push('\\');
                }
                out.push(e);
            }
            c if c == quote => {
                out.push('"');
                return Some((usize::from(is_f) + i + c.len_utf8(), out));
            }
            '"' => out.push_str("\\\""),
            '$' if quote == '\'' => out.push_str("\\$"),
            '{' | '}' if is_f && chars.peek().map_or(false, |(_, n)| *n == c) => {
                chars.next();
                out.push(c);
            }
            '{' if is_f => {
                out.push_str("${");
                loop {
                    let (_, e) = chars.next()?;
                    match e {
                        '}' => break,
                        // Format specifiers, conversions, and nested quotes need a decision.
                        ':' | '!' | '=' | '\'' | '"' | '{' | '\n' => return None,
                        _ => out.push(e),
                    }
                }
                out.push('}');
            }
            _ => out.push(c),
        }
    }
    None
}
