//! The simulated world of tests: files, environment, arguments, input, and a clock that exist only
//! in memory. Verification can therefore run any effect without touching the real machine.

use std::collections::{BTreeMap, VecDeque};

use crate::fmt::quote_str;

const NOT_FOUND: &str = "No such file or directory (os error 2)";
const IS_DIRECTORY: &str = "Is a directory (os error 21)";
/// 2023-11-14T22:13:20Z: a plausible "now" that never changes between runs.
const START_MS: i64 = 1_700_000_000_000;

/// What an unprepared world contains for generated inputs: each file, variable, line, and argument
/// is decided when the program first looks at it, always the same way for one `seed`.
#[derive(Debug, Clone)]
pub struct Wild {
    pub seed: u64,
    pub texts: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct World {
    /// `None`: looked up before and found missing.
    files: BTreeMap<String, Option<String>>,
    env: BTreeMap<String, Option<String>>,
    stdin: Option<VecDeque<String>>,
    args: Option<Vec<String>>,
    clock_ms: i64,
    ticks: i64,
    wild: Option<Wild>,
    /// Statements that prepare an ordinary test with everything the wild world came up with.
    pub setup: Vec<String>,
}

impl World {
    pub fn empty() -> Self {
        Self {
            files: BTreeMap::new(),
            env: BTreeMap::new(),
            stdin: None,
            args: None,
            clock_ms: START_MS,
            ticks: 0,
            wild: None,
            setup: Vec::new(),
        }
    }

    pub fn wild(wild: Wild) -> Self {
        Self {
            wild: Some(wild),
            ..Self::empty()
        }
    }

    // ---- Files ----

    pub fn read_file(&mut self, path: &str) -> Result<String, String> {
        let p = normalize(path);
        if self.is_dir(&p) {
            return Err(IS_DIRECTORY.to_string());
        }
        self.look_at_file(&p, path).ok_or_else(|| NOT_FOUND.to_string())
    }

    pub fn file_exists(&mut self, path: &str) -> bool {
        let p = normalize(path);
        self.is_dir(&p) || self.look_at_file(&p, path).is_some()
    }

    pub fn write_file(&mut self, path: &str, text: &str, append: bool) -> Result<(), String> {
        let p = normalize(path);
        if p.is_empty() {
            return Err(NOT_FOUND.to_string());
        }
        if path.ends_with('/') || self.is_dir(&p) {
            return Err(IS_DIRECTORY.to_string());
        }
        let mut content = if append {
            self.look_at_file(&p, path).unwrap_or_default()
        } else {
            String::new()
        };
        content.push_str(text);
        self.files.insert(p, Some(content));
        Ok(())
    }

    fn is_dir(&self, p: &str) -> bool {
        p == "/" || p == "." || {
            let prefix = format!("{p}/");
            !p.is_empty() && self.files.iter().any(|(f, text)| text.is_some() && f.starts_with(&prefix))
        }
    }

    fn look_at_file(&mut self, p: &str, path: &str) -> Option<String> {
        if p.is_empty() {
            return None;
        }
        if let Some(known) = self.files.get(p) {
            return known.clone();
        }
        let text = self.dream("file", p, 3).map(|lines| lines.join("\n"));
        if let Some(t) = &text {
            self.setup.push(format!("let _ = write_file({}, {})", quote_str(path), quote_str(t)));
        }
        self.files.insert(p.to_string(), text.clone());
        text
    }

    /// All files and their contents, for comparing two runs.
    pub fn files(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files.iter().filter_map(|(p, t)| Some((p.as_str(), t.as_deref()?)))
    }

    // ---- Environment ----

    pub fn env_get(&mut self, name: &str) -> Option<String> {
        if name.is_empty() || name.contains(['=', '\0']) {
            return None;
        }
        if let Some(known) = self.env.get(name) {
            return known.clone();
        }
        let value = self.dream("env", name, 1).map(|t| t.concat());
        if let Some(v) = &value {
            self.setup.push(format!("given_env({}, {})", quote_str(name), quote_str(v)));
        }
        self.env.insert(name.to_string(), value.clone());
        value
    }

    pub fn set_env(&mut self, name: &str, value: &str) {
        self.env.insert(name.to_string(), Some(value.to_string()));
    }

    pub fn args(&mut self) -> Vec<String> {
        if self.args.is_none() {
            let args = self.dream("args", "", 3).unwrap_or_default();
            if !args.is_empty() {
                let texts: Vec<String> = args.iter().map(|a| quote_str(a)).collect();
                self.setup.push(format!("given_args([{}])", texts.join(", ")));
            }
            self.args = Some(args);
        }
        self.args.clone().unwrap_or_default()
    }

    pub fn set_args(&mut self, args: Vec<String>) {
        self.args = Some(args);
    }

    // ---- Input and time ----

    pub fn read_line(&mut self) -> Option<String> {
        if self.stdin.is_none() {
            let lines = self.dream("stdin", "", 4).unwrap_or_default();
            if !lines.is_empty() {
                let text = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
                self.setup.push(format!("given_stdin({})", quote_str(&text)));
            }
            self.stdin = Some(lines.into());
        }
        self.stdin.as_mut().and_then(VecDeque::pop_front)
    }

    pub fn set_stdin(&mut self, text: &str) {
        self.stdin = Some(text.lines().map(str::to_string).collect());
    }

    /// Every look at the clock takes one millisecond, so elapsed times are never zero.
    pub fn now_ms(&mut self) -> i64 {
        self.ticks += 1;
        self.clock_ms = self.clock_ms.saturating_add(1);
        self.clock_ms - 1
    }

    pub fn now_ns(&mut self) -> i64 {
        self.now_ms();
        self.ticks * 1_000_000
    }

    pub fn set_time(&mut self, ms: i64) {
        self.clock_ms = ms;
    }

    /// Up to `max` lines of text for the thing called `key`, or `None` if it does not exist.
    fn dream(&self, kind: &str, key: &str, max: u64) -> Option<Vec<String>> {
        let wild = self.wild.as_ref()?;
        let mut state = kind.bytes().chain(key.bytes()).fold(wild.seed ^ 0xcbf29ce484222325, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
        let mut next = |n: u64| {
            // splitmix64
            state = state.wrapping_add(0x9e3779b97f4a7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            (z ^ (z >> 31)) % n.max(1)
        };
        if next(4) == 0 {
            return None;
        }
        let n = if max == 1 { 1 } else { next(max + 1) };
        let line = |i: u64| wild.texts.get(i as usize).cloned().unwrap_or_default().replace(['\n', '\r'], " ");
        Some((0..n).map(|_| line(next(wild.texts.len() as u64))).collect())
    }
}

/// `./a//b/../c` and `a/c` are the same file.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." if parts.last().map_or(false, |l| *l != "..") => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    match (path.starts_with('/'), joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) if !path.is_empty() => ".".to_string(),
        _ => joined,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_live_in_memory() {
        let mut w = World::empty();
        assert!(w.read_file("a/b.txt").is_err());
        w.write_file("./a//b.txt", "one", false).unwrap();
        w.write_file("a/c/../b.txt", " two", true).unwrap();
        assert_eq!(w.read_file("a/b.txt").unwrap(), "one two");
        assert!(w.file_exists("a") && !w.file_exists("a/c"));
        assert!(w.write_file("a", "x", false).is_err());
        assert!(w.write_file("", "x", false).is_err());
    }

    #[test]
    fn a_wild_world_is_consistent_and_describes_itself() {
        let wild = |seed| Wild {
            seed,
            texts: vec!["x".into(), "7".into()],
        };
        let mut seen = [false; 2];
        for seed in 0..40 {
            let (mut a, mut b) = (World::wild(wild(seed)), World::wild(wild(seed)));
            let first = a.env_get("HOME");
            assert_eq!(first, a.env_get("HOME"));
            b.read_line();
            assert_eq!(first, b.env_get("HOME"), "order of access must not matter");
            assert_eq!(a.setup.len(), usize::from(first.is_some()));
            seen[usize::from(first.is_some())] = true;
        }
        assert_eq!(seen, [true, true]);
    }
}
