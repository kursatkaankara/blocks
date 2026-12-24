use crate::json::Json;
use crate::span::{line_snippet, Span};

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

    pub fn to_json(&self, file: &str) -> Json {
        Json::obj(vec![
            ("severity", Json::str(self.severity.as_str())),
            ("code", Json::str(self.code)),
            ("file", Json::str(file)),
            (
                "block_id",
                match &self.block_id {
                    Some(b) => Json::str(b.clone()),
                    None => Json::Null,
                },
            ),
            ("line", Json::Int(self.span.line as i64)),
            ("col", Json::Int(self.span.col as i64)),
            ("message", Json::str(self.message.clone())),
            (
                "fix_hint",
                match &self.fix_hint {
                    Some(h) => Json::str(h.clone()),
                    None => Json::Null,
                },
            ),
        ])
    }

    pub fn format_human(&self, file: &str, source: &str) -> String {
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
                file, self.span.line, self.span.col
            ));
            let snippet = line_snippet(source, self.span.line);
            if !snippet.is_empty() {
                out.push_str(&format!("   |\n{:>3} | {}\n", self.span.line, snippet));
                let caret_pad = self.span.col.saturating_sub(1);
                let width = (self.span.end.saturating_sub(self.span.start))
                    .max(1)
                    .min(40);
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
