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

    pub fn to_string_compact(&self) -> String {
        let mut out = String::new();
        self.write_inline(&mut out, usize::MAX);
        out
    }

    pub fn parse(text: &str) -> Result<Json, String> {
        let mut r = Reader { rest: text, depth: 0 };
        let v = r.value()?;
        r.skip_blanks();
        if r.rest.is_empty() {
            Ok(v)
        } else {
            Err("unexpected text after the JSON value".to_string())
        }
    }

    /// The field `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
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

struct Reader<'a> {
    rest: &'a str,
    depth: usize,
}

impl Reader<'_> {
    fn skip_blanks(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\n', '\r']);
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_blanks();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        if self.eat(token) {
            return Ok(());
        }
        let found: String = self.rest.chars().take(10).collect();
        Err(format!("expected `{token}`, found `{found}`"))
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip_blanks();
        self.depth += 1;
        if self.depth > 100 {
            return Err("nested too deeply".to_string());
        }
        let v = match self.rest.chars().next() {
            Some('"') => Json::Str(self.string()?),
            Some('[') => {
                self.expect("[")?;
                let mut items = Vec::new();
                while !self.eat("]") {
                    if !items.is_empty() {
                        self.expect(",")?;
                    }
                    items.push(self.value()?);
                }
                Json::Arr(items)
            }
            Some('{') => {
                self.expect("{")?;
                let mut fields = Vec::new();
                while !self.eat("}") {
                    if !fields.is_empty() {
                        self.expect(",")?;
                        self.skip_blanks();
                    }
                    let key = self.string()?;
                    self.expect(":")?;
                    fields.push((key, self.value()?));
                }
                Json::Obj(fields)
            }
            _ if self.eat("null") => Json::Null,
            _ if self.eat("true") => Json::Bool(true),
            _ if self.eat("false") => Json::Bool(false),
            _ => self.number()?,
        };
        self.depth -= 1;
        Ok(v)
    }

    fn number(&mut self) -> Result<Json, String> {
        let is_part = |c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E');
        let len = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (text, rest) = self.rest.split_at(len);
        self.rest = rest;
        match (text.parse::<i64>(), text.parse::<f64>()) {
            (Ok(i), _) => Ok(Json::Int(i)),
            (_, Ok(f)) => Ok(Json::Float(f)),
            _ => Err(format!("`{text}` is not a number")),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect("\"")?;
        let mut out = String::new();
        let mut chars = self.rest.chars();
        loop {
            match chars.next().ok_or("unterminated string")? {
                '"' => break,
                '\\' => match chars.next().ok_or("unterminated string")? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let unit = |chars: &mut std::str::Chars| {
                            let hex = chars.as_str().get(..4).ok_or("bad `\\u` escape")?;
                            *chars = chars.as_str()[4..].chars();
                            u16::from_str_radix(hex, 16).map_err(|_| "bad `\\u` escape")
                        };
                        let mut units = vec![unit(&mut chars)?];
                        if (0xd800..0xdc00).contains(&units[0]) && chars.as_str().starts_with("\\u") {
                            chars = chars.as_str()[2..].chars();
                            units.push(unit(&mut chars)?);
                        }
                        out.push_str(&String::from_utf16_lossy(&units));
                    }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        self.rest = chars.as_str();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn what_is_written_can_be_read() {
        let text = r#"{"a": [1, -2.5, true, null, "x\n\"\u00e9\ud83d\ude00"], "b": {}, "c": []}"#;
        let v = Json::parse(text).unwrap();
        assert_eq!(v.get("a").and_then(|a| match a {
            Json::Arr(xs) => xs[4].as_str().map(str::to_string),
            _ => None,
        }), Some("x\n\"é😀".to_string()));
        let again = Json::parse(&v.to_string_pretty()).unwrap();
        assert_eq!(again.to_string_compact(), v.to_string_compact());
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "1 2", "\"abc", "\"\\u12\"", "tru"] {
            assert!(Json::parse(bad).is_err(), "{bad}");
        }
    }
}
