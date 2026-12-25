use crate::json::Json;
use crate::span::{line_snippet, SourceMap, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// Replaces the bytes `start..end` of one source file with `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub file: u32,
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// The edit only applies if this is what it replaces.
    pub old: Option<String>,
}

/// AI-Agent & Human Dual Diagnostic:
/// Carries an actionable error code, exact semantic block ID (`fn:foo`, `type:Bar`),
/// source span, human explanation, and deterministic `fix_hint` for single-shot LLM repair.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub block_id: Option<String>,
    pub fix_hint: Option<String>,
    /// The repair itself, given only when there is a single sensible one.
    pub edits: Vec<Edit>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            block_id: None,
            fix_hint: None,
            edits: Vec::new(),
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(code, message, span)
        }
    }

    pub fn with_block(mut self, block_id: impl Into<String>) -> Self {
        self.block_id = Some(block_id.into());
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.fix_hint = Some(hint.into());
        self
    }

    pub fn with_edit(mut self, span: Span, text: impl Into<String>) -> Self {
        self.edit(span, text);
        self
    }

    /// The problem disappears when the source at `span` is replaced with `text`.
    pub fn edit(&mut self, span: Span, text: impl Into<String>) -> &mut Self {
        self.edits.push(Edit {
            file: span.file,
            start: span.start,
            end: span.end,
            text: text.into(),
            old: None,
        });
        self
    }

    /// Replaces the word `old` at the very start of `span`.
    pub fn edit_word(&mut self, span: Span, old: &str, text: impl Into<String>) -> &mut Self {
        self.edit(Span { end: span.start + old.len(), ..span }, text);
        if let Some(e) = self.edits.last_mut() {
            e.old = Some(old.to_string());
        }
        self
    }

    pub fn insert_before(&mut self, span: Span, text: impl Into<String>) -> &mut Self {
        self.edit(Span { end: span.start, ..span }, text)
    }

    pub fn insert_after(&mut self, span: Span, text: impl Into<String>) -> &mut Self {
        self.edit(Span { start: span.end, ..span }, text)
    }

    pub fn to_json(&self, sources: &SourceMap) -> Json {
        let snippet = line_snippet(sources.text(self.span.file), self.span.line).trim();
        let mut entries = vec![
            ("severity", Json::str(self.severity.as_str())),
            ("code", Json::str(self.code)),
            ("file", Json::str(sources.path(self.span.file))),
            ("block_id", Json::opt_str(self.block_id.as_deref())),
            ("line", Json::Int(self.span.line as i64)),
            ("col", Json::Int(self.span.col as i64)),
            // The offending source line itself, so an agent never needs a second read to repair it.
            (
                "source",
                Json::opt_str(Some(snippet).filter(|s| !s.is_empty())),
            ),
            ("message", Json::str(self.message.clone())),
            ("fix_hint", Json::opt_str(self.fix_hint.as_deref())),
        ];
        if crate::fix::is_fixable(self, sources.text(0)) {
            entries.push(("auto_fix", Json::Bool(true)));
        }
        Json::obj(entries)
    }

    pub fn format_human(&self, sources: &SourceMap) -> String {
        let mut out = String::new();
        let block_tag = self
            .block_id
            .as_deref()
            .map(|b| format!(" [in {b}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}[{}]{}: {}\n",
            self.severity.as_str(),
            self.code,
            block_tag,
            self.message
        ));
        if self.span.line > 0 {
            out.push_str(&format!(
                "  --> {}:{}:{}\n",
                sources.path(self.span.file),
                self.span.line,
                self.span.col
            ));
            let snippet = line_snippet(sources.text(self.span.file), self.span.line);
            if !snippet.is_empty() {
                out.push_str(&format!("   |\n{:>3} | {}\n", self.span.line, snippet));
                let caret_pad = self.span.col.saturating_sub(1);
                let width = (self.span.end.saturating_sub(self.span.start)).clamp(1, 40);
                out.push_str(&format!(
                    "   | {}{}\n",
                    " ".repeat(caret_pad),
                    "^".repeat(width)
                ));
            }
        }
        if let Some(hint) = &self.fix_hint {
            out.push_str(&format!("  = fix_hint: {hint}\n"));
        }
        out
    }
}

/// "Fix the 2 error(s)", with a pointer to the hints only if there are any.
pub fn fix_request(errors: &[Diagnostic], place: &str) -> String {
    let hints = errors.iter().filter(|d| d.fix_hint.is_some()).count();
    let advice = match hints {
        0 => "",
        n if n == errors.len() => ": each has a `fix_hint`",
        _ => ": most have a `fix_hint`",
    };
    format!("{} error(s){place}{advice}", errors.len())
}
