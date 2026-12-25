/// Byte range + human position of a token/node. `file` indexes into the program's source list so
/// that nodes coming from different imported modules never collide (types are keyed by span).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
    pub file: u32,
}

/// Hashable identity of a source node.
pub type SpanKey = (u32, usize, usize);

impl Span {
    pub fn new(start: usize, end: usize, line: usize, col: usize) -> Self {
        Self {
            start,
            end,
            line,
            col,
            file: 0,
        }
    }

    pub fn in_file(mut self, file: u32) -> Self {
        self.file = file;
        self
    }

    pub fn key(self) -> SpanKey {
        (self.file, self.start, self.end)
    }

    /// `true` for spans that do not point at real source text.
    pub fn is_synthetic(self) -> bool {
        self.line == 0
    }

    pub fn merge(self, other: Span) -> Span {
        if self.is_synthetic() {
            return other;
        }
        if other.is_synthetic() {
            return self;
        }
        let first = if self.start <= other.start { self } else { other };
        Span {
            start: first.start,
            end: self.end.max(other.end),
            line: first.line,
            col: first.col,
            file: self.file,
        }
    }
}

/// One loaded source file (display path + full text).
#[derive(Debug, Clone, Default)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
}

/// All source files that make up a linked program, indexed by `Span::file`.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn single(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            files: vec![SourceFile {
                path: path.into(),
                text: text.into(),
            }],
        }
    }

    pub fn path(&self, file: u32) -> &str {
        self.files
            .get(file as usize)
            .map(|f| f.path.as_str())
            .unwrap_or("<unknown>")
    }

    pub fn text(&self, file: u32) -> &str {
        self.files
            .get(file as usize)
            .map(|f| f.text.as_str())
            .unwrap_or("")
    }
}

pub fn line_snippet(source: &str, line_1idx: usize) -> &str {
    if line_1idx == 0 {
        return "";
    }
    source.lines().nth(line_1idx - 1).unwrap_or("")
}
