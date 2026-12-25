/// Zero-dependency deterministic JSON value builder for AI-agent machine output (`--json`).
#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn str(s: impl Into<String>) -> Self {
        Json::Str(s.into())
    }

    pub fn opt_str(s: Option<&str>) -> Self {
        s.map(Json::str).unwrap_or(Json::Null)
    }

    pub fn strs<S: Into<String>>(items: impl IntoIterator<Item = S>) -> Self {
        Json::Arr(items.into_iter().map(|s| Json::Str(s.into())).collect())
    }

    pub fn obj(entries: Vec<(&str, Json)>) -> Self {
        Json::Obj(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    pub fn to_string_pretty(&self) -> String {
        let mut out = String::new();
        self.write_pretty(&mut out, 0);
        out
    }

    /// Width of the value on one line, or more than `limit` if it does not fit.
    fn width(&self, limit: usize) -> usize {
        let mut out = String::new();
        self.write_inline(&mut out, limit);
        out.len()
    }

    fn write_inline(&self, out: &mut String, limit: usize) {
        let (open, close, len) = match self {
            Json::Arr(items) => ('[', ']', items.len()),
            Json::Obj(fields) => ('{', '}', fields.len()),
            leaf => return leaf.write_pretty(out, 0),
        };
        out.push(open);
        for i in 0..len {
            if out.len() > limit {
                return;
            }
            if i > 0 {
                out.push_str(", ");
            }
            match self {
                Json::Arr(items) => items[i].write_inline(out, limit),
                Json::Obj(fields) => {
                    write_escaped_str(out, &fields[i].0);
                    out.push_str(": ");
                    fields[i].1.write_inline(out, limit);
                }
                _ => {}
            }
        }
        out.push(close);
    }

    /// Nested values that fit stay on one line: less whitespace, still readable.
    fn write_nested(&self, out: &mut String, indent: usize) {
        if indent + self.width(LINE) <= LINE {
            self.write_inline(out, usize::MAX);
        } else {
            self.write_pretty(out, indent);
        }
    }

    fn write_pretty(&self, out: &mut String, indent: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(i) => out.push_str(&i.to_string()),
            Json::Float(f) => {
                if f.is_finite() {
                    out.push_str(&format!("{f}"));
                } else {
                    out.push_str("null");
                }
            }
            Json::Str(s) => write_escaped_str(out, s),
            Json::Arr(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    push_indent(out, indent + 1);
                    item.write_nested(out, indent + 1);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                push_indent(out, indent);
                out.push(']');
            }
            Json::Obj(fields) => {
                if fields.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push_str("{\n");
                for (i, (k, v)) in fields.iter().enumerate() {
                    push_indent(out, indent + 1);
                    write_escaped_str(out, k);
                    out.push_str(": ");
                    v.write_nested(out, indent + 1);
                    if i + 1 < fields.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                push_indent(out, indent);
                out.push('}');
            }
        }
    }
}

/// Nested values are kept on one line up to this width.
const LINE: usize = 120;

fn push_indent(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push(' ');
    }
}

pub fn write_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
