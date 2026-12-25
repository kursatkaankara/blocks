//! `blocks patch`: replaces, inserts, or deletes whole blocks as one transaction.
//!
//! A patch either leaves the module verified (types, tests, generated inputs) or changes nothing.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::Path;

use crate::agent::{resolve_block, Failure, Module};
use crate::ast::*;
use crate::diag::Diagnostic;
use crate::fix::{repair, AppliedFix};
use crate::fmt::{format_expr_flat, format_program, semantic_hash_item};
use crate::parser::parse_program_full;
use crate::span::{SourceMap, Span};
use crate::verify::{check_failed, verify_module, Report, VerifyOptions};

#[derive(Debug, Clone, Default)]
pub struct PatchRequest<'a> {
    /// Block the caller means to change; must then be part of `snippet`.
    pub target: Option<&'a str>,
    /// One or more complete blocks. `None` deletes `target`.
    pub snippet: Option<&'a str>,
    /// Refuse unless the current semantic hash of `target` is this one.
    pub expect_hash: Option<&'a str>,
    /// Allow the snippet to give `target` a new name.
    pub rename: bool,
}

#[derive(Debug, Clone)]
pub struct Change {
    pub id: String,
    /// `replaced`, `inserted`, `deleted`, or `unchanged`.
    pub action: &'static str,
    pub new_hash: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PatchOutcome {
    pub report: Report,
    pub changes: Vec<Change>,
    /// Mechanical mistakes in the patch that were repaired before verifying it.
    pub fixes: Vec<AppliedFix>,
    /// Complete new file content; only present when the report is ok.
    pub new_source: Option<String>,
}

fn reject(code: &'static str, message: String, hint: &str, file: &str) -> Failure {
    Failure {
        diagnostics: vec![Diagnostic::error(code, message, Span::default()).with_hint(hint)],
        sources: SourceMap::single(file, ""),
    }
}

/// Computes and verifies the patched module without touching the disk.
pub fn plan(path: &Path, original: &str, req: &PatchRequest, opts: VerifyOptions) -> PatchOutcome {
    let mut fixes = Vec::new();
    let mut req = req.clone();
    let repaired = req.snippet.map(|text| repair(text, &mut |t| parse_program_full(t, 0).err().unwrap_or_default()));
    if let Some((text, done)) = &repaired {
        req.snippet = Some(text);
        fixes.extend(done.iter().cloned());
    }
    let (source, changes, notes) = match edit(path, original, &req) {
        Ok(v) => v,
        Err(f) => {
            return PatchOutcome {
                report: check_failed(f),
                changes: Vec::new(),
                fixes,
                new_source: None,
            }
        }
    };
    // Types tell more, but only the blocks of this patch are repaired.
    let sent = |d: &Diagnostic| changes.iter().any(|c| Some(&c.id) == d.block_id.as_ref());
    let (source, mut done) = repair(&source, &mut |t| match Module::from_source(path, t.to_string()) {
        Ok(_) => Vec::new(),
        Err(f) => f.diagnostics.into_iter().filter(sent).collect(),
    });
    let mut changes = changes;
    let mut source = source;
    if !done.is_empty() {
        if let Ok(prog) = parse_program_full(&source, 0) {
            source = format_program(&prog);
            for c in changes.iter_mut().filter(|c| c.new_hash.is_some()) {
                c.new_hash = prog.items.iter().find(|i| i.block_id() == c.id).map(semantic_hash_item);
            }
        }
        fixes.append(&mut done);
    }
    let report = match Module::from_source(path, source.clone()) {
        Err(f) => check_failed(f),
        Ok(m) => {
            let changed: BTreeSet<String> = changes
                .iter()
                .filter(|c| matches!(c.action, "replaced" | "inserted"))
                .map(|c| c.id.clone())
                .collect();
            // A changed test may no longer notice what it noticed before.
            let tested: BTreeSet<String> = changed
                .iter()
                .filter(|id| id.starts_with("test:"))
                .flat_map(|id| m.checked.transitive_deps(id))
                .collect();
            // Callers can break when a block they rely on changes, so they are examined as well.
            let affected = |id: &str| {
                changed.contains(id) || tested.contains(id) || !m.checked.transitive_deps(id).is_disjoint(&changed)
            };
            verify_module(&m, opts, &affected, notes)
        }
    };
    PatchOutcome {
        new_source: Some(source).filter(|_| report.ok),
        report,
        changes,
        fixes,
    }
}

type Edited = (String, Vec<Change>, Vec<Diagnostic>);

fn edit(path: &Path, original: &str, req: &PatchRequest) -> Result<Edited, Failure> {
    let file = path.display().to_string();
    let mut prog = parse_program_full(original, 0).map_err(|diagnostics| Failure {
        diagnostics,
        sources: SourceMap::single(file.clone(), original),
    })?;

    let target_pos = match req.target {
        Some(q) => resolve_block(&prog.items, q)
            .map(|item| (item.block_id(), item.span().start))
            .map(|(id, start)| {
                let pos = prog.items.iter().position(|i| i.span().start == start && i.block_id() == id);
                (id, pos)
            })
            .ok(),
        None => None,
    };
    if let Some(expected) = req.expect_hash {
        let current = match &target_pos {
            Some((_, Some(p))) => semantic_hash_item(&prog.items[*p]),
            _ => "<missing>".to_string(),
        };
        if current != expected {
            return Err(reject(
                "E_PATCH_STALE",
                format!(
                    "`{}` changed since it was read: expected hash {expected}, found {current}",
                    req.target.unwrap_or("?")
                ),
                "Run `blocks inspect` again and base the patch on the current source",
                &file,
            ));
        }
    }

    let mut changes = Vec::new();
    let mut notes = Vec::new();
    let Some(snippet) = req.snippet else {
        let Some((id, Some(pos))) = target_pos else {
            let q = req.target.unwrap_or("");
            let why = resolve_block(&prog.items, q).err().unwrap_or_default();
            return Err(reject("E_PATCH_NOT_FOUND", format!("cannot delete: {why}"), "Run `blocks map` to list block IDs", &file));
        };
        let old = prog.items.remove(pos);
        if matches!(old, Item::Test(_)) {
            notes.push(note(
                "W_TEST_REMOVED",
                format!("this patch deletes `{id}`"),
                "Delete a test only when the behaviour it describes is gone",
                &id,
            ));
        }
        changes.push(Change {
            id,
            action: "deleted",
            new_hash: None,
        });
        return Ok((format_program(&prog), changes, notes));
    };

    let patch = parse_program_full(snippet, 0).map_err(|diagnostics| Failure {
        diagnostics,
        sources: SourceMap::single("<patch>", snippet),
    })?;
    let ids: Vec<String> = patch.items.iter().map(|i| i.block_id()).collect();
    if ids.is_empty() {
        return Err(reject(
            "E_PATCH_EMPTY",
            "the patch contains no block".to_string(),
            "Send at least one complete `fn`, `type`, `enum`, `const`, or `test` block",
            "<patch>",
        ));
    }
    if let Some(dup) = ids.iter().enumerate().find(|(i, id)| ids[..*i].contains(id)) {
        return Err(reject(
            "E_PATCH_DUPLICATE",
            format!("the patch defines `{}` twice", dup.1),
            "Keep only the final version of each block",
            "<patch>",
        ));
    }
    if let (Some(new), old) = (&patch.module_name, &prog.module_name) {
        if old.as_ref().map_or(false, |o| o != new) {
            return Err(reject(
                "E_PATCH_MODULE",
                format!("the patch is for module `{new}`, but the file is `{}`", old.as_deref().unwrap_or("")),
                "Remove the `module` line from the patch, or patch the right file",
                "<patch>",
            ));
        }
        prog.module_name = Some(new.clone());
    }
    for imp in &patch.imports {
        if !prog.imports.iter().any(|i| i.path == imp.path) {
            prog.imports.push(imp.clone());
        }
    }

    let mut renamed_from = None;
    if let Some(q) = req.target {
        let canonical = target_pos.as_ref().map(|(id, _)| id.clone()).unwrap_or_else(|| q.to_string());
        let names_target = |i: &Item| i.block_id() == canonical || (target_pos.is_none() && i.name() == q);
        if !patch.items.iter().any(names_target) {
            let sent = ids.join(", ");
            match (&target_pos, req.rename, ids.len()) {
                (Some((id, _)), true, 1) => renamed_from = Some(id.clone()),
                (Some(_), true, _) => {
                    return Err(reject(
                        "E_PATCH_ID_MISMATCH",
                        format!("`--rename` needs exactly one block, but the patch defines {sent}"),
                        "Rename in one patch, then change other blocks in a second one",
                        "<patch>",
                    ))
                }
                _ => {
                    return Err(reject(
                        "E_PATCH_ID_MISMATCH",
                        format!("the patch targets `{canonical}` but defines {sent}"),
                        "Use the ID of the block you are sending, or pass `--rename` to replace the target by a block with a new name",
                        "<patch>",
                    ))
                }
            }
        }
    }

    // New blocks go right after the block that precedes them in the patch, else to the end.
    let mut after: Option<usize> = None;
    for mut item in patch.items {
        let id = item.block_id();
        let old_id = renamed_from.clone().unwrap_or_else(|| id.clone());
        let new_hash = Some(semantic_hash_item(&item));
        let pos = prog.items.iter().position(|i| i.block_id() == old_id);
        let action = match pos {
            Some(p) => {
                let old = &mut prog.items[p];
                notes.extend(weakened(old, &item));
                if item.leading_comments().is_empty() {
                    *item.leading_comments_mut() = std::mem::take(old.leading_comments_mut());
                }
                let same = Some(semantic_hash_item(old)) == new_hash;
                *old = item;
                after = Some(p);
                if same { "unchanged" } else { "replaced" }
            }
            None => {
                let p = after.map_or(prog.items.len(), |a| a + 1);
                prog.items.insert(p, item);
                after = Some(p);
                "inserted"
            }
        };
        changes.push(Change { id, action, new_hash });
    }
    Ok((format_program(&prog), changes, notes))
}

fn note(code: &'static str, message: String, hint: &str, id: &str) -> Diagnostic {
    Diagnostic::warning(code, message, Span::default())
        .with_block(id)
        .with_hint(hint)
}

/// Reports edits that make verification pass by asking for less.
fn weakened(old: &Item, new: &Item) -> Vec<Diagnostic> {
    let id = new.block_id();
    let mut out = Vec::new();
    match (old, new) {
        (Item::Fn(a), Item::Fn(b)) => {
            let kept: Vec<String> = b.ensures.iter().map(|e| format_expr_flat(&e.cond)).collect();
            for e in &a.ensures {
                let text = format_expr_flat(&e.cond);
                if !kept.contains(&text) {
                    out.push(note(
                        "W_CONTRACT_REMOVED",
                        format!("this patch drops or changes `ensure {text}`"),
                        "Keep the postcondition unless the specification itself changed",
                        &id,
                    ));
                }
            }
            for c in b.capabilities.iter().filter(|c| !a.capabilities.contains(c)) {
                out.push(note(
                    "W_CAPABILITY_ADDED",
                    format!("`{id}` now needs `uses {}`", c.as_str()),
                    "Prefer returning a value and doing the effect in the caller",
                    &id,
                ));
            }
        }
        (Item::Type(a), Item::Type(b)) => {
            let kept: Vec<String> = b.invariants.iter().map(|i| format_expr_flat(&i.cond)).collect();
            for text in a.invariants.iter().map(|i| format_expr_flat(&i.cond)).filter(|t| !kept.contains(t)) {
                out.push(note(
                    "W_CONTRACT_REMOVED",
                    format!("this patch drops or changes `invariant {text}`"),
                    "Keep the invariant unless the specification itself changed",
                    &id,
                ));
            }
        }
        (Item::Test(a), Item::Test(b)) => {
            let known: Vec<String> = a.requires.iter().map(|r| format_expr_flat(&r.cond)).collect();
            let narrowed = b.requires.iter().map(|r| format_expr_flat(&r.cond)).any(|r| !known.contains(&r));
            if (!a.params.is_empty() && b.params.is_empty()) || narrowed && !a.params.is_empty() {
                out.push(note(
                    "W_TEST_WEAKENED",
                    format!("`{id}` is now tried with fewer values"),
                    "Handle the excluded values in the code, unless the specification rules them out",
                    &id,
                ));
            }
            let (before, now) = (assertions(a), assertions(b));
            if now < before {
                out.push(note(
                    "W_TEST_WEAKENED",
                    format!("`{id}` had {before} assertion(s) and now has {now}"),
                    "Fix the code rather than the test, unless the expectation was wrong",
                    &id,
                ));
            }
        }
        _ => {}
    }
    out
}

fn assertions(t: &TestDecl) -> usize {
    let mut n = 0;
    walk_nested_stmts(&t.body, &mut |s| n += usize::from(matches!(s, Stmt::Assert { .. })));
    walk_stmts(&t.body, &mut |e| {
        n += usize::from(matches!(&e.kind, ExprKind::Call { callee, .. } if callee == "assert_eq"));
    });
    n
}

/// Replaces `path` atomically, unless it no longer contains `original`.
pub fn commit(path: &Path, original: &str, new_source: &str) -> Result<(), String> {
    let target = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if fs::read_to_string(&target).map_err(|e| e.to_string())? != original {
        return Err("the file changed on disk while the patch was being verified; run it again".to_string());
    }
    write_atomic(&target, new_source).map_err(|e| e.to_string())
}

/// Writes through a temporary file in the same directory, keeping the permissions.
pub fn write_atomic(target: &Path, text: &str) -> std::io::Result<()> {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("module.blk");
    let tmp = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| match fs::metadata(target) {
            Ok(meta) => fs::set_permissions(&tmp, meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| fs::rename(&tmp, target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
