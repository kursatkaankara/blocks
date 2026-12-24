use std::collections::BTreeSet;

use crate::ast::*;
use crate::checker::{check_program, CheckedProgram};
use crate::diag::Diagnostic;
use crate::fmt::{format_expr, format_fn_signature, format_item, format_program, semantic_hash_item};
use crate::interp::{Interpreter, TestOutcome};
use crate::json::Json;
use crate::parser::{parse_program, parse_single_item};

/// `blocks map`: Generates a token-compressed semantic skeleton of a `.blk` module
/// so AI agents can understand architecture, types, capabilities, contracts, and hashes
/// using ~75% fewer context tokens.
pub fn build_semantic_map_human(file: &str, source: &str, prog: &Program, checked: &CheckedProgram) -> String {
    let mut out = String::new();
    let mod_name = prog.module_name.as_deref().unwrap_or("<anonymous>");
    out.push_str(&format!("# Blocks Semantic Map: {file} (module: {mod_name})\n"));

    let mut skeleton_body = String::new();
    for item in &prog.items {
        let bid = item.block_id();
        let hash = &semantic_hash_item(item)[..12];
        match item {
            Item::Const(c) => {
                skeleton_body.push_str(&format!(
                    "[{bid} #{hash}] const {}: {}\n",
                    c.name,
                    c.ty.display()
                ));
            }
            Item::Type(t) => {
                let fields: Vec<String> = t
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, f.ty.display()))
                    .collect();
                skeleton_body.push_str(&format!(
                    "[{bid} #{hash}] type {}({})\n",
                    t.name,
                    fields.join(", ")
                ));
                if let Some(intent) = &t.intent {
                    skeleton_body.push_str(&format!("  intent: \"{intent}\"\n"));
                }
            }
            Item::Enum(e) => {
                let vars: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| {
                        if v.fields.is_empty() {
                            v.name.clone()
                        } else {
                            let fs: Vec<String> = v
                                .fields
                                .iter()
                                .map(|f| f.ty.display())
                                .collect();
                            format!("{}({})", v.name, fs.join(", "))
                        }
                    })
                    .collect();
                skeleton_body.push_str(&format!(
                    "[{bid} #{hash}] enum {} = {}\n",
                    e.name,
                    vars.join(" | ")
                ));
                if let Some(intent) = &e.intent {
                    skeleton_body.push_str(&format!("  intent: \"{intent}\"\n"));
                }
            }
            Item::Fn(f) => {
                let purity = if f.capabilities.is_empty() {
                    "pure"
                } else {
                    "effectful"
                };
                skeleton_body.push_str(&format!(
                    "[{bid} #{hash} {purity}] {}\n",
                    format_fn_signature(f)
                ));
                if let Some(intent) = &f.intent {
                    skeleton_body.push_str(&format!("  intent: \"{intent}\"\n"));
                }
                for r in &f.requires {
                    skeleton_body.push_str(&format!("  require: {}\n", format_expr(&r.cond, 0)));
                }
                for e in &f.ensures {
                    skeleton_body.push_str(&format!("  ensure:  {}\n", format_expr(&e.cond, 0)));
                }
                if let Some(deps) = checked.deps.get(&bid) {
                    if !deps.is_empty() {
                        let ds: Vec<&str> = deps.iter().map(|s| s.as_str()).collect();
                        skeleton_body.push_str(&format!("  deps:    [{}]\n", ds.join(", ")));
                    }
                }
            }
            Item::Test(t) => {
                let deps_str = checked
                    .deps
                    .get(&bid)
                    .map(|d| {
                        let v: Vec<&str> = d.iter().map(|s| s.as_str()).collect();
                        v.join(", ")
                    })
                    .unwrap_or_default();
                skeleton_body.push_str(&format!(
                    "[{bid} #{hash}] test \"{}\" -> covers [{}]\n",
                    t.name, deps_str
                ));
            }
        }
    }

    let src_bytes = source.len().max(1);
    let map_bytes = skeleton_body.len();
    let saved_pct = if map_bytes < src_bytes {
        ((src_bytes - map_bytes) * 100) / src_bytes
    } else {
        0
    };
    out.push_str(&format!(
        "# Blocks: {} | Source: {}B -> Skeleton: {}B ({}% context saved)\n\n",
        prog.items.len(),
        source.len(),
        map_bytes,
        saved_pct
    ));
    out.push_str(&skeleton_body);
    out
}

pub fn build_semantic_map_json(file: &str, source: &str, prog: &Program, checked: &CheckedProgram) -> Json {
    let mut blocks = Vec::new();
    for item in &prog.items {
        let bid = item.block_id();
        let hash = semantic_hash_item(item);
        let deps: Vec<Json> = checked
            .deps
            .get(&bid)
            .map(|d| d.iter().cloned().map(Json::Str).collect())
            .unwrap_or_default();

        match item {
            Item::Const(c) => {
                blocks.push(Json::obj(vec![
                    ("id", Json::str(bid)),
                    ("kind", Json::str("const")),
                    ("name", Json::str(c.name.clone())),
                    ("hash", Json::str(hash)),
                    ("type", Json::str(c.ty.display())),
                    ("line", Json::Int(c.span.line as i64)),
                    ("deps", Json::Arr(deps)),
                ]));
            }
            Item::Type(t) => {
                let fields: Vec<Json> = t
                    .fields
                    .iter()
                    .map(|f| {
                        Json::obj(vec![
                            ("name", Json::str(f.name.clone())),
                            ("type", Json::str(f.ty.display())),
                        ])
                    })
                    .collect();
                blocks.push(Json::obj(vec![
                    ("id", Json::str(bid)),
                    ("kind", Json::str("type")),
                    ("name", Json::str(t.name.clone())),
                    ("hash", Json::str(hash)),
                    (
                        "intent",
                        t.intent
                            .as_ref()
                            .map(|s| Json::str(s.clone()))
                            .unwrap_or(Json::Null),
                    ),
                    ("fields", Json::Arr(fields)),
                    ("line", Json::Int(t.span.line as i64)),
                    ("deps", Json::Arr(deps)),
                ]));
            }
            Item::Enum(e) => {
                let variants: Vec<Json> = e
                    .variants
                    .iter()
                    .map(|v| Json::str(v.name.clone()))
                    .collect();
                blocks.push(Json::obj(vec![
                    ("id", Json::str(bid)),
                    ("kind", Json::str("enum")),
                    ("name", Json::str(e.name.clone())),
                    ("hash", Json::str(hash)),
                    (
                        "intent",
                        e.intent
                            .as_ref()
                            .map(|s| Json::str(s.clone()))
                            .unwrap_or(Json::Null),
                    ),
                    ("variants", Json::Arr(variants)),
                    ("line", Json::Int(e.span.line as i64)),
                    ("deps", Json::Arr(deps)),
                ]));
            }
            Item::Fn(f) => {
                let caps: Vec<Json> = f
                    .capabilities
                    .iter()
                    .map(|c| Json::str(c.as_str()))
                    .collect();
                let reqs: Vec<Json> = f
                    .requires
                    .iter()
                    .map(|r| Json::str(format_expr(&r.cond, 0)))
                    .collect();
                let enss: Vec<Json> = f
                    .ensures
                    .iter()
                    .map(|e| Json::str(format_expr(&e.cond, 0)))
                    .collect();
                blocks.push(Json::obj(vec![
                    ("id", Json::str(bid)),
                    ("kind", Json::str("fn")),
                    ("name", Json::str(f.name.clone())),
                    ("hash", Json::str(hash)),
                    ("signature", Json::str(format_fn_signature(f))),
                    ("pure", Json::Bool(f.capabilities.is_empty())),
                    ("capabilities", Json::Arr(caps)),
                    (
                        "intent",
                        f.intent
                            .as_ref()
                            .map(|s| Json::str(s.clone()))
                            .unwrap_or(Json::Null),
                    ),
                    ("requires", Json::Arr(reqs)),
                    ("ensures", Json::Arr(enss)),
                    ("line", Json::Int(f.span.line as i64)),
                    ("deps", Json::Arr(deps)),
                ]));
            }
            Item::Test(t) => {
                blocks.push(Json::obj(vec![
                    ("id", Json::str(bid)),
                    ("kind", Json::str("test")),
                    ("name", Json::str(t.name.clone())),
                    ("hash", Json::str(hash)),
                    ("line", Json::Int(t.span.line as i64)),
                    ("deps", Json::Arr(deps)),
                ]));
            }
        }
    }

    Json::obj(vec![
        ("file", Json::str(file)),
        (
            "module",
            prog.module_name
                .as_ref()
                .map(|m| Json::str(m.clone()))
                .unwrap_or(Json::Null),
        ),
        ("source_bytes", Json::Int(source.len() as i64)),
        ("block_count", Json::Int(prog.items.len() as i64)),
        ("blocks", Json::Arr(blocks)),
    ])
}

/// `blocks inspect`: Extracts a minimal dependency-sliced context window around `<block_id>`:
/// 1. Full canonical source of `<block_id>`
/// 2. Signatures/definitions of blocks it directly depends on
/// 3. Inline `test` blocks that directly exercise `<block_id>`
#[derive(Debug)]
pub struct InspectSlice {
    pub target_id: String,
    pub target_hash: String,
    pub target_source: String,
    pub upstream_context: Vec<(String, String)>,
    pub covering_tests: Vec<(String, String)>,
}

pub fn inspect_block_slice(
    prog: &Program,
    checked: &CheckedProgram,
    query_id: &str,
) -> Result<InspectSlice, String> {
    let target_item = prog
        .items
        .iter()
        .find(|it| it.block_id() == query_id || it.name() == query_id)
        .ok_or_else(|| {
            let available: Vec<String> = prog.items.iter().map(|i| i.block_id()).collect();
            format!(
                "block `{query_id}` not found. Available blocks: {}",
                available.join(", ")
            )
        })?;

    let canonical_id = target_item.block_id();
    let direct_deps = checked
        .deps
        .get(&canonical_id)
        .cloned()
        .unwrap_or_default();

    let mut upstream_context = Vec::new();
    for dep_id in &direct_deps {
        if dep_id == &canonical_id {
            continue;
        }
        if let Some(dep_item) = prog.items.iter().find(|i| &i.block_id() == dep_id) {
            let summary = match dep_item {
                Item::Fn(f) => {
                    let mut s = format_fn_signature(f);
                    if let Some(intent) = &f.intent {
                        s.push_str(&format!("  # intent: \"{intent}\""));
                    }
                    s
                }
                other => format_item(other).trim_end().to_string(),
            };
            upstream_context.push((dep_id.clone(), summary));
        }
    }

    let mut covering_tests = Vec::new();
    for item in &prog.items {
        if let Item::Test(_) = item {
            let tid = item.block_id();
            if checked
                .deps
                .get(&tid)
                .map_or(false, |d| d.contains(&canonical_id))
            {
                covering_tests.push((tid, format_item(item)));
            }
        }
    }

    Ok(InspectSlice {
        target_id: canonical_id,
        target_hash: semantic_hash_item(target_item),
        target_source: format_item(target_item),
        upstream_context,
        covering_tests,
    })
}

/// Result of `blocks patch`: Transactional block-level replacement/insertion/deletion
/// gated on static checking AND inline test execution.
#[derive(Debug)]
pub struct PatchReport {
    pub action: &'static str, // "replaced", "inserted", "deleted"
    pub block_id: String,
    pub new_hash: Option<String>,
    pub formatted_program: String,
    pub tests: Vec<TestOutcome>,
}

#[derive(Debug)]
pub enum PatchFailure {
    Diagnostics(Vec<Diagnostic>),
    TestFailures(Vec<TestOutcome>),
    Message(String),
}

pub fn apply_transactional_patch(
    original_source: &str,
    target_block_id: &str,
    replacement_snippet: Option<&str>,
) -> Result<PatchReport, PatchFailure> {
    let mut prog = parse_program(original_source).map_err(PatchFailure::Diagnostics)?;

    let action;
    let final_id;
    let new_hash;

    if let Some(snippet) = replacement_snippet {
        let new_item = parse_single_item(snippet).map_err(PatchFailure::Diagnostics)?;
        final_id = new_item.block_id();
        new_hash = Some(semantic_hash_item(&new_item));

        if let Some(existing_slot) = prog
            .items
            .iter_mut()
            .find(|it| it.block_id() == target_block_id || it.name() == target_block_id || it.block_id() == final_id)
        {
            *existing_slot = new_item;
            action = "replaced";
        } else {
            prog.items.push(new_item);
            action = "inserted";
        }
    } else {
        let before = prog.items.len();
        prog.items
            .retain(|it| it.block_id() != target_block_id && it.name() != target_block_id);
        if prog.items.len() == before {
            return Err(PatchFailure::Message(format!(
                "cannot delete `{target_block_id}`: block not found"
            )));
        }
        final_id = target_block_id.to_string();
        new_hash = None;
        action = "deleted";
    }

    // Gate 1: Canonical format & re-parse so spans reflect the patched document accurately
    let formatted = format_program(&prog);
    let reparsed = parse_program(&formatted).map_err(PatchFailure::Diagnostics)?;

    // Gate 2: Full static type, `inout` ownership, exhaustiveness, and `uses` capability verification
    let _checked = check_program(&reparsed).map_err(PatchFailure::Diagnostics)?;

    // Gate 3: Run all inline `test` blocks & `require`/`ensure` contracts
    let outcomes = Interpreter::run_tests(&reparsed).map_err(PatchFailure::Message)?;
    if outcomes.iter().any(|o| !o.passed) {
        return Err(PatchFailure::TestFailures(outcomes));
    }

    Ok(PatchReport {
        action,
        block_id: final_id,
        new_hash,
        formatted_program: formatted,
        tests: outcomes,
    })
}

/// `blocks audit`: Human trust & zero-ambient-authority capability report over AI-written code.
pub struct AuditSummary {
    pub total_fns: usize,
    pub pure_fns: Vec<String>,
    pub effectful_fns: Vec<(String, Vec<String>)>,
    pub total_contracts: usize,
    pub total_tests: usize,
    pub capability_footprint: BTreeSet<String>,
}

pub fn audit_program(prog: &Program) -> AuditSummary {
    let mut total_fns = 0;
    let mut pure_fns = Vec::new();
    let mut effectful_fns = Vec::new();
    let mut total_contracts = 0;
    let mut total_tests = 0;
    let mut capability_footprint = BTreeSet::new();

    for item in &prog.items {
        match item {
            Item::Fn(f) => {
                total_fns += 1;
                total_contracts += f.requires.len() + f.ensures.len();
                let bid = item.block_id();
                if f.capabilities.is_empty() {
                    pure_fns.push(bid);
                } else {
                    let caps: Vec<String> = f
                        .capabilities
                        .iter()
                        .map(|c| {
                            let s = c.as_str().to_string();
                            capability_footprint.insert(s.clone());
                            s
                        })
                        .collect();
                    effectful_fns.push((bid, caps));
                }
            }
            Item::Test(_) => {
                total_tests += 1;
            }
            _ => {}
        }
    }

    AuditSummary {
        total_fns,
        pure_fns,
        effectful_fns,
        total_contracts,
        total_tests,
        capability_footprint,
    }
}
