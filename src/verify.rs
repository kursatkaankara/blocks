//! The single gate of the edit loop: static checks, `test` blocks, generated inputs, coverage.
//!
//! Every problem of every stage is reported as a [`Diagnostic`] in one list, together with one
//! `next_action`, so an agent needs no stage-specific handling to converge.

use std::path::Path;

use crate::agent::{Failure, Module};
use crate::ast::Item;
use crate::diag::{Diagnostic, Severity};
use crate::fuzz::{fuzz_program, Counterexample, FuzzOutcome, FuzzStatus};
use crate::interp::{coverage_points, run_tests, TestOutcome};
use crate::json::Json;
use crate::pin::{pin_program, PinOutcome};
use crate::span::{SourceMap, Span};

#[derive(Debug, Clone, Copy)]
pub struct VerifyOptions {
    /// Call functions with generated inputs, and look for behaviour that no test pins down.
    pub fuzz: bool,
    /// Treat warnings and untested code as failures.
    pub strict: bool,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            fuzz: true,
            strict: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FnCoverage {
    pub id: String,
    pub covered: usize,
    pub total: usize,
    pub uncovered_lines: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub ok: bool,
    /// First stage that failed, or `done`: `check`, `test`, `fuzz`, `strict`.
    pub stage: &'static str,
    /// Errors first, then warnings.
    pub diagnostics: Vec<Diagnostic>,
    pub tests: Vec<TestOutcome>,
    pub fuzz: Vec<FuzzOutcome>,
    pub coverage: Vec<FnCoverage>,
    pub pins: Vec<PinOutcome>,
    pub next_action: String,
    pub sources: SourceMap,
}

pub fn verify_path(path: &Path, opts: VerifyOptions) -> Report {
    match Module::open(path) {
        Ok(m) => verify_module(&m, opts, &|_| true, Vec::new()),
        Err(f) => {
            let text = f.sources.text(0);
            let fixable = f.diagnostics.iter().filter(|d| crate::fix::is_fixable(d, text)).count();
            let all = f.diagnostics.len();
            let mut r = check_failed(f);
            if fixable > 0 {
                r.next_action = format!(
                    "Run `blocks fix {}`: it repairs {fixable} of the {all} error(s) itself and reports what is left.",
                    path.display()
                );
            }
            r
        }
    }
}

pub fn check_failed(f: Failure) -> Report {
    let mut ids: Vec<&str> = f.diagnostics.iter().filter_map(|d| d.block_id.as_deref()).collect();
    ids.dedup();
    let place = if ids.is_empty() {
        String::new()
    } else {
        format!(" in {}", ids.join(", "))
    };
    Report {
        ok: false,
        stage: "check",
        next_action: format!(
            "Fix the {} error(s){place}: each has a `fix_hint`. Then verify again.",
            f.diagnostics.len()
        ),
        diagnostics: f.diagnostics,
        tests: Vec::new(),
        fuzz: Vec::new(),
        coverage: Vec::new(),
        pins: Vec::new(),
        sources: f.sources,
    }
}

/// Runs tests and generated inputs on a checked module. `fuzz_only` limits which blocks are fuzzed;
/// `extra` holds findings of the caller (such as `patch`) that belong in the same report.
pub fn verify_module(
    m: &Module,
    opts: VerifyOptions,
    fuzz_only: &(dyn Fn(&str) -> bool + Sync),
    extra: Vec<Diagnostic>,
) -> Report {
    let prog = m.program();
    let run = run_tests(prog, &m.checked, &|_| true);
    let mut errors = Vec::new();
    let mut warnings = extra;
    warnings.extend(m.warnings());

    let mut next_action = String::new();
    for t in &run.outcomes {
        let Some(trap) = &t.error else { continue };
        let mut d = trap.to_diagnostic();
        d.message = format!("test \"{}\" failed: {}", t.name, d.message);
        if next_action.is_empty() {
            let inside = &trap.block_id;
            next_action = if trap.code == "T_ASSERT" || inside.starts_with("test:") {
                format!("`test:{}` failed: fix the function it exercises (or the test, if its expectation is wrong). Then verify again.", t.name)
            } else {
                format!("`{inside}` failed while running `test:{}`: fix it. Then verify again.", t.name)
            };
        }
        errors.push(d);
    }
    let tests_ok = errors.is_empty();

    let fuzz = if opts.fuzz && tests_ok {
        fuzz_program(prog, &m.checked, fuzz_only)
    } else {
        Vec::new()
    };
    let mut broken: Vec<(&FuzzOutcome, &Counterexample)> = fuzz
        .iter()
        .filter_map(|f| match &f.status {
            FuzzStatus::Failed(ce) => Some((f, &**ce)),
            _ => None,
        })
        .collect();
    // A fault reached through several functions is reported once, at the function that owns it.
    broken.sort_by_key(|(f, ce)| ce.trap.block_id != f.id);
    let mut reported = Vec::new();
    for (f, ce) in broken {
        let fault = (ce.trap.code, ce.trap.span.key());
        if reported.contains(&fault) {
            continue;
        }
        reported.push(fault);
        let mut d = ce.trap.to_diagnostic();
        d.message = format!("generated input breaks `{}`: `{}` -> {}", f.id, ce.call, d.message);
        // Whoever broke an `ensure` is at fault; every other trap is up to the called function.
        let owner = if ce.trap.code == "T_ENSURE" { &ce.trap.block_id } else { &f.id };
        let (either, advice) = if ce.from_outside {
            ("H", format!("andle this case in `{owner}`: files, arguments, and input can contain anything"))
        } else {
            ("Either h", format!("andle this input in `{owner}`, or rule it out with a `require` there"))
        };
        d.fix_hint = Some(format!(
            "{either}{advice}. If you handle it, keep this test:\n{}",
            ce.regression_test.trim_end()
        ));
        if next_action.is_empty() {
            next_action = format!("`{}` fails: h{advice}. Then verify again.", ce.call);
        }
        errors.push(d);
    }
    let fuzz_ok = tests_ok && errors.is_empty();

    let mut coverage = Vec::new();
    let mut untested = Vec::new();
    for item in &prog.items {
        let Item::Fn(f) = item else { continue };
        if f.span.file != 0 || f.name == "main" {
            continue;
        }
        let id = item.block_id();
        let points = coverage_points(f);
        let missed: Vec<Span> = points.iter().copied().filter(|p| !run.coverage.is_hit(*p)).collect();
        let mut lines: Vec<usize> = missed.iter().map(|p| p.line).collect();
        lines.sort_unstable();
        lines.dedup();
        if !points.is_empty() && missed.len() == points.len() {
            untested.push(id.clone());
            warnings.push(
                Diagnostic::warning("W_UNTESTED", format!("no test executes `{id}`"), f.span)
                    .with_block(id.clone())
                    .with_hint(format!("Add a `test` block that calls `{}` and checks its result", f.name)),
            );
        } else if let Some(first) = missed.first() {
            let nums: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            warnings.push(
                Diagnostic::warning(
                    "W_UNCOVERED",
                    format!("no test executes line(s) {} of `{id}`", nums.join(", ")),
                    *first,
                )
                .with_block(id.clone())
                .with_hint("Add a `test` block whose input reaches this line"),
            );
        }
        coverage.push(FnCoverage {
            id,
            covered: points.len() - missed.len(),
            total: points.len(),
            uncovered_lines: lines,
        });
    }

    let pins = if opts.fuzz && fuzz_ok {
        pin_program(prog, &m.checked, &|id| fuzz_only(id) && !untested.iter().any(|u| u == id))
    } else {
        Vec::new()
    };
    warnings.extend(pins.iter().filter_map(unpinned));

    let strict_ok = !opts.strict || warnings.is_empty();
    let stage = match (tests_ok, fuzz_ok, strict_ok) {
        (false, _, _) => "test",
        (_, false, _) => "fuzz",
        (_, _, false) => "strict",
        _ => "done",
    };
    if next_action.is_empty() {
        next_action = match warnings.first() {
            Some(w) if opts.strict => format!(
                "Resolve the {} warning(s), starting with {} in `{}`. Then verify again.",
                warnings.len(),
                w.code,
                w.block_id.as_deref().unwrap_or("this file")
            ),
            Some(_) => "All checks pass. Optional: resolve the warnings.".to_string(),
            None => "All checks pass. Nothing left to do.".to_string(),
        };
    }
    errors.extend(warnings);
    Report {
        ok: stage == "done",
        stage,
        diagnostics: errors,
        tests: run.outcomes,
        fuzz,
        coverage,
        pins,
        next_action,
        sources: m.sources().clone(),
    }
}

/// A test suite that would accept a slightly different function does not say what is right.
fn unpinned(p: &PinOutcome) -> Option<Diagnostic> {
    let first = p.findings.first()?;
    let name = p.id.trim_start_matches("fn:");
    let changes: Vec<String> = p
        .findings
        .iter()
        .map(|f| format!("line {}, {}: `{}` then {} instead of {}", f.span.line, f.change, f.call, f.changed_result, f.result.split_once(' ').map_or("", |(_, r)| r)))
        .collect();
    let d = Diagnostic::warning(
        "W_UNPINNED",
        format!("no test or contract would notice these changes to `{}`:\n  {}", p.id, changes.join("\n  ")),
        first.span,
    );
    Some(d.with_block(p.id.clone()).with_hint(format!(
        "Decide from the specification which result is right. Where the code is right, pin it (or state the rule as an `ensure`); where it is not, fix `{name}`:\n{}",
        p.tests.trim_end()
    )))
}

impl Report {
    pub fn count(&self, severity: Severity) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == severity).count()
    }

    fn diags_json(&self, severity: Severity) -> Json {
        let of_kind = self.diagnostics.iter().filter(|d| d.severity == severity);
        Json::Arr(of_kind.map(|d| d.to_json(&self.sources)).collect())
    }

    pub fn tests_json(&self) -> Json {
        let one = |t: &TestOutcome| {
            let mut entries = vec![
                ("id", Json::str(format!("test:{}", t.name))),
                ("name", Json::str(t.name.clone())),
                ("passed", Json::Bool(t.passed)),
                ("duration_us", Json::Int(t.duration_us as i64)),
                (
                    "error",
                    match &t.error {
                        Some(trap) => trap.to_diagnostic().to_json(&self.sources),
                        None => Json::Null,
                    },
                ),
            ];
            if !t.passed && !t.output.is_empty() {
                entries.push(("output", Json::str(t.output.clone())));
            }
            Json::obj(entries)
        };
        Json::Arr(self.tests.iter().map(one).collect())
    }

    pub fn coverage_json(&self, gaps_only: bool) -> Json {
        let one = |c: &FnCoverage| {
            Json::obj(vec![
                ("id", Json::str(c.id.clone())),
                ("covered", Json::Int(c.covered as i64)),
                ("total", Json::Int(c.total as i64)),
                (
                    "uncovered_lines",
                    Json::Arr(c.uncovered_lines.iter().map(|l| Json::Int(*l as i64)).collect()),
                ),
            ])
        };
        Json::Arr(self.coverage.iter().filter(|c| !gaps_only || c.covered < c.total).map(one).collect())
    }

    /// `fn:name: reason` for functions the generator could not exercise.
    pub fn fuzz_inconclusive(&self) -> Json {
        Json::strs(self.fuzz.iter().filter_map(|f| match &f.status {
            FuzzStatus::Inconclusive(why) => Some(format!("{}: {why}", f.id)),
            _ => None,
        }))
    }

    /// Entries shared by `verify --json` and `patch --json`.
    pub fn entries(&self) -> Vec<(&'static str, Json)> {
        let failed: Vec<String> = self
            .tests
            .iter()
            .filter(|t| !t.passed)
            .map(|t| format!("test:{}", t.name))
            .collect();
        vec![
            ("ok", Json::Bool(self.ok)),
            ("stage", Json::str(self.stage)),
            ("next_action", Json::str(self.next_action.clone())),
            ("errors", self.diags_json(Severity::Error)),
            ("warnings", self.diags_json(Severity::Warning)),
            ("tests_passed", Json::Int((self.tests.len() - failed.len()) as i64)),
            ("tests_failed", Json::strs(failed)),
            ("functions_fuzzed", Json::Int(self.fuzz.len() as i64)),
            ("changes_noticed", Json::str(self.noticed())),
        ]
    }

    /// How many small changes to the code some test or contract notices, e.g. `41/44`.
    fn noticed(&self) -> String {
        let all: usize = self.pins.iter().map(|p| p.changes).sum();
        let missed: usize = self.pins.iter().map(|p| p.unnoticed).sum();
        format!("{}/{all}", all - missed)
    }

    pub fn to_human(&self) -> String {
        let mut out = String::new();
        for d in &self.diagnostics {
            out.push_str(&d.format_human(&self.sources));
        }
        if self.stage != "check" {
            let passed = self.tests.iter().filter(|t| t.passed).count();
            out.push_str(&format!("tests:    {passed} passed, {} failed\n", self.tests.len() - passed));
            if !self.fuzz.is_empty() {
                let cases: u32 = self.fuzz.iter().map(|f| f.cases).sum();
                out.push_str(&format!("fuzz:     {} function(s), {cases} generated inputs\n", self.fuzz.len()));
                for f in &self.fuzz {
                    if let FuzzStatus::Inconclusive(why) = &f.status {
                        out.push_str(&format!("          {} inconclusive: {why}\n", f.id));
                    }
                }
            }
            let (hit, all) = self
                .coverage
                .iter()
                .fold((0, 0), |(h, t), c| (h + c.covered, t + c.total));
            if all > 0 {
                out.push_str(&format!("coverage: {}% of statements ({hit}/{all})\n", hit * 100 / all));
            }
            if !self.pins.is_empty() {
                out.push_str(&format!("pinned:   {} small changes to the code would be noticed\n", self.noticed()));
            }
        }
        out.push_str(&format!(
            "{}: {}\n",
            if self.ok { "ok" } else { "failed" },
            self.next_action
        ));
        out
    }
}

pub fn fuzz_json(outcomes: &[FuzzOutcome], sources: &SourceMap) -> Json {
    let one = |f: &FuzzOutcome| {
        let mut entries = vec![("id", Json::str(f.id.clone())), ("cases", Json::Int(f.cases as i64))];
        match &f.status {
            FuzzStatus::Passed => entries.push(("status", Json::str("passed"))),
            FuzzStatus::Inconclusive(why) => {
                entries.push(("status", Json::str("inconclusive")));
                entries.push(("reason", Json::str(why.clone())));
            }
            FuzzStatus::Failed(ce) => {
                entries.push(("status", Json::str("failed")));
                entries.push(("call", Json::str(ce.call.clone())));
                entries.push(("error", ce.trap.to_diagnostic().to_json(sources)));
                entries.push(("regression_test", Json::str(ce.regression_test.clone())));
            }
        }
        Json::obj(entries)
    };
    Json::Arr(outcomes.iter().map(one).collect())
}
