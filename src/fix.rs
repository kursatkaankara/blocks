//! Applies the repairs that diagnostics carry (`Diagnostic::edits`).
//!
//! Only mistakes with a single sensible correction have one: `&&` for `and`, `xs.len()` for
//! `len(xs)`, a missing `inout`. Nothing here ever adds a capability, ignores a result, or touches
//! what a contract or test demands.

use std::collections::BTreeSet;

use crate::diag::{Diagnostic, Edit};
use crate::json::Json;
use crate::span::line_snippet;

/// Repairs can uncover further mistakes; more rounds than this mean they do not converge.
const MAX_ROUNDS: usize = 25;

#[derive(Debug, Clone, PartialEq)]
pub struct AppliedFix {
    pub code: &'static str,
    pub block_id: Option<String>,
    /// The line as written, and as it is now.
    pub before: String,
    pub after: String,
}

impl AppliedFix {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("code", Json::str(self.code)),
            ("block_id", Json::opt_str(self.block_id.as_deref())),
            ("before", Json::str(self.before.clone())),
            ("after", Json::str(self.after.clone())),
        ])
    }
}

/// Repairs `text` as long as `problems` names mistakes that can be repaired.
pub fn repair(text: &str, problems: &mut dyn FnMut(&str) -> Vec<Diagnostic>) -> (String, Vec<AppliedFix>) {
    let mut text = text.to_string();
    let mut seen = BTreeSet::from([text.clone()]);
    let mut all = Vec::new();
    for _ in 0..MAX_ROUNDS {
        let Some((next, mut fixes)) = apply(&text, &problems(&text)) else { break };
        if !seen.insert(next.clone()) {
            break;
        }
        text = next;
        all.append(&mut fixes);
    }
    (text, all)
}

/// One round: all repairs that do not get in each other's way.
fn apply(text: &str, diagnostics: &[Diagnostic]) -> Option<(String, Vec<AppliedFix>)> {
    let mut chosen: Vec<Edit> = Vec::new();
    let mut fixed: Vec<&Diagnostic> = Vec::new();
    for d in diagnostics {
        if !is_fixable(d, text) {
            continue;
        }
        let new: Vec<&Edit> = d.edits.iter().filter(|e| !chosen.contains(e)).collect();
        if new.iter().any(|e| chosen.iter().any(|c| touches(e, c))) {
            continue; // next round
        }
        if !new.is_empty() {
            fixed.push(d);
        }
        for e in new {
            if !chosen.contains(e) {
                chosen.push(e.clone());
            }
        }
    }
    if chosen.is_empty() {
        return None;
    }
    chosen.sort_by_key(|e| (e.start, e.end));
    let mut out = String::with_capacity(text.len() + 64);
    let mut at = 0;
    for e in &chosen {
        out.push_str(&text[at..e.start]);
        out.push_str(&e.text);
        at = e.end;
    }
    out.push_str(&text[at..]);

    // Lines only move when an edit adds or removes a line break.
    let new_line = |line: usize| {
        let start: usize = text.split_inclusive('\n').take(line.saturating_sub(1)).map(str::len).sum();
        let earlier = chosen.iter().filter(|e| e.end <= start);
        let breaks = |s: &str| s.matches('\n').count();
        let (mut added, mut removed) = (0, 0);
        for e in earlier {
            added += breaks(&e.text);
            removed += breaks(&text[e.start..e.end]);
        }
        line + added - removed
    };
    let fixes = fixed
        .iter()
        .map(|d| {
            let first = d.edits.iter().map(|e| e.start).min().unwrap_or(0);
            let line = text[..first].matches('\n').count() + 1;
            AppliedFix {
                code: d.code,
                block_id: d.block_id.clone(),
                before: line_snippet(text, line).trim().to_string(),
                after: line_snippet(&out, new_line(line)).trim().to_string(),
            }
        })
        .collect();
    Some((out, fixes))
}

/// `true` if the edits of `d` fit the text they are meant for.
pub fn is_fixable(d: &Diagnostic, text: &str) -> bool {
    !d.edits.is_empty()
        && d.edits.iter().all(|e| {
            e.file == 0
                && text.get(e.start..e.end).map_or(false, |now| e.old.as_ref().map_or(true, |old| old == now))
        })
        && (d.edits.iter().enumerate()).all(|(i, a)| d.edits[..i].iter().all(|b| a == b || !touches(a, b)))
}

/// Overlapping, or two insertions at one place, whose order would be arbitrary.
fn touches(a: &Edit, b: &Edit) -> bool {
    (a.start < b.end && b.start < a.end) || a.start == b.start || (a.start == a.end && a.start == b.end && b.start == b.end)
}
