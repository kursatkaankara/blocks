#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(start: usize, end: usize, line: usize, col: usize) -> Self {
        Self {
            start,
            end,
            line,
            col,
        }
    }

    pub fn merge(self, other: Span) -> Span {
        if self.start == 0 && self.end == 0 && self.line == 0 {
            return other;
        }
        if other.start == 0 && other.end == 0 && other.line == 0 {
            return self;
        }
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            line: self.line.min(other.line),
            col: if self.line <= other.line {
                self.col
            } else {
                other.col
            },
        }
    }
}

pub fn line_snippet(source: &str, line_1idx: usize) -> &str {
    if line_1idx == 0 {
        return "";
    }
    source.lines().nth(line_1idx - 1).unwrap_or("")
}
