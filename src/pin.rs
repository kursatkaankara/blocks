//! Finds behaviour that no test pins down.
//!
//! Coverage only says that a line ran, not that anybody looked at the result. So this module makes
//! small changes to a function (`>=` to `>`, `+` to `-`, `5` to `6`, a dropped statement) and asks
//! whether the tests, the contracts, and the contracts of the callers notice. A change counts as
//! unnoticed only if a concrete input proves that it matters: every finding comes with a call, its
//! result, and the result after the change. There are no equivalent-mutant false alarms.

use std::collections::BTreeSet;

use crate::ast::*;
use crate::checker::{CheckedProgram, Ty};
use crate::fuzz::{test_text, Case, FuzzStatus, Fuzzer, Subject};
use crate::interp::{in_parallel, Interpreter, Trap, Value, VmConfig};
use crate::span::Span;

/// Generated inputs on which a function and its changed version are compared.
const CASES: u32 = 80;
/// Generated inputs for callers whose contracts may notice a change.
const CALLER_CASES: u32 = 40;
const MAX_MUTANTS: usize = 120;
const MAX_CALLERS: usize = 6;
const MAX_FINDINGS: usize = 5;
const MAX_TEXT: usize = 300;
/// A changed function may need more steps; far more means it no longer ends.
const FUEL_FACTOR: u64 = 20;

/// A change nobody notices, and the input that shows it.
#[derive(Debug, Clone)]
pub struct Finding {
    pub span: Span,
    /// E.g. "`>=` to `>`".
    pub change: String,
    /// The call, preceded by the world it needs.
    pub call: String,
    pub result: String,
    pub changed_result: String,
}

#[derive(Debug, Clone)]
pub struct PinOutcome {
    pub id: String,
    pub span: Span,
    /// Changes that make a difference for some input, and how many of them go unnoticed.
    pub changes: usize,
    pub unnoticed: usize,
    pub findings: Vec<Finding>,
    /// Ready-to-insert tests that notice all `findings`.
    pub tests: String,
}

/// Examines the functions of the root file accepted by `select`. All tests must pass.
pub fn pin_program(
    prog: &Program,
    checked: &CheckedProgram,
    select: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<PinOutcome> {
    let targets: Vec<&FnDecl> = prog
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Fn(f) if f.span.file == 0 && f.name != "main" && select(&i.block_id()) => Some(f),
            _ => None,
        })
        // Results that depend on the clock or on random numbers cannot be pinned.
        .filter(|f| !f.capabilities.iter().any(|c| matches!(c, Capability::Time | Capability::Rand)))
        .collect();
    in_parallel(targets.len(), |i| pin_fn(prog, checked, targets[i]))
}

/// Everything a caller can see of one call.
#[derive(Clone, PartialEq)]
struct Observed {
    result: String,
    inouts: Vec<String>,
    output: String,
    files: Vec<(String, String)>,
}

fn observe<'a>(fz: &mut Fuzzer<'a>, name: &str, case: &Case<'a>, fuel: u64) -> Result<Observed, Trap> {
    fz.enter(case);
    fz.vm.refuel(fuel);
    let (value, inouts) = fz.vm.call_observed(name, case.args.clone())?;
    let world = fz.vm.world.as_ref();
    Ok(Observed {
        result: value.to_source(),
        inouts: inouts.iter().map(Value::to_source).collect(),
        output: fz.vm.output.clone(),
        files: world
            .into_iter()
            .flat_map(|w| w.files().map(|(p, t)| (p.to_string(), t.to_string())))
            .collect(),
    })
}

/// Something that may notice a changed function.
enum Watcher<'a> {
    Test(&'a TestDecl, Interpreter<'a>, u64),
    /// A property test, or a caller whose contracts are checked, with the number of inputs.
    Generated(Fuzzer<'a>, u32),
}

fn pin_fn(prog: &Program, checked: &CheckedProgram, f: &FnDecl) -> PinOutcome {
    let id = format!("fn:{}", f.name);
    let mut outcome = PinOutcome {
        id: id.clone(),
        span: f.span,
        changes: 0,
        unnoticed: 0,
        findings: Vec::new(),
        tests: String::new(),
    };
    let mutants = mutants(f, checked);
    if mutants.is_empty() {
        return outcome;
    }

    let mut fz = Fuzzer::new(prog, checked, Subject::Fn(f));
    let (_, cases) = fz.run(CASES, true);
    let mut known: Vec<(Case, Observed, u64)> = Vec::new();
    for case in cases {
        let budget = u64::MAX / 2;
        if let Ok(o) = observe(&mut fz, &f.name, &case, budget) {
            let used = fz.vm.fuel_used(budget);
            known.push((case, o, used * FUEL_FACTOR + 1_000));
        }
    }
    let mut watchers = watchers(prog, checked, &id);

    let mut unnoticed = Vec::new();
    for m in &mutants {
        fz.vm.define_fn(&m.decl);
        let mut witness = None;
        let mut caught = false;
        for (i, (case, before, fuel)) in known.iter().enumerate() {
            match observe(&mut fz, &f.name, case, *fuel) {
                Ok(after) if after == *before => {}
                Ok(_) => {
                    witness.get_or_insert(i);
                }
                // A crash, a broken contract, or an endless loop on a generated input.
                Err(_) => {
                    caught = true;
                    break;
                }
            }
        }
        let differs = caught || witness.is_some();
        outcome.changes += usize::from(differs);
        let Some(witness) = witness.filter(|_| !caught) else { continue };
        if watchers.iter_mut().any(|w| w.notices(&m.decl)) {
            continue;
        }
        unnoticed.push((m, witness));
    }
    outcome.unnoticed = unnoticed.len();

    // One input often shows several changes: report as few as possible.
    let mut tests: Vec<String> = Vec::new();
    let mut inline: Vec<String> = Vec::new();
    while let Some((m, w)) = unnoticed.first().copied() {
        unnoticed.remove(0);
        if outcome.findings.len() >= MAX_FINDINGS {
            break;
        }
        let case = known[w].0.clone();
        let name = f.name.as_str();
        let case = fz.shrink_case(case, 200, &mut |fz, c| difference(fz, f, &m.decl, c).is_some());
        let Some((before, after)) = difference(&mut fz, f, &m.decl, &case) else { continue };
        fz.vm.define_fn(f);
        let _ = observe(&mut fz, name, &case, u64::MAX / 2);
        let setup = fz.vm.world.as_ref().map(|w| w.setup.clone()).unwrap_or_default();
        let (vars, call) = fz.call_lines(&case.args);
        let (result, changed_result) = differing_part(&before, &after);
        let mut lines = setup;
        lines.extend(vars);
        let plain = lines.is_empty() && before.output.is_empty() && before.files.is_empty();
        let shown = lines.iter().chain([&call]).cloned().collect::<Vec<_>>().join("; ");
        lines.extend(assertions(f, &fz, &call, &before));
        if lines.iter().map(String::len).sum::<usize>() > MAX_TEXT || lines.iter().any(|l| not_a_number(l)) {
            continue;
        }
        if plain {
            inline.extend(lines);
        } else {
            tests.push(test_text(&test_name(prog, f, tests.len() + 2), &lines));
        }
        outcome.findings.push(Finding {
            span: m.span,
            change: m.change.clone(),
            call: shown,
            result,
            changed_result,
        });
        // The new assertion also notices these:
        unnoticed.retain(|(m, _)| difference(&mut fz, f, &m.decl, &case).is_none());
    }
    if !inline.is_empty() {
        tests.insert(0, test_text(&test_name(prog, f, 1), &inline));
    }
    outcome.tests = tests.join("\n");
    outcome
}

/// What the original and the changed function do with `case`, if both finish and it differs.
fn difference<'a>(fz: &mut Fuzzer<'a>, f: &'a FnDecl, changed: &'a FnDecl, case: &Case<'a>) -> Option<(Observed, Observed)> {
    const FUEL: u64 = 200_000;
    if !case.args.iter().all(|a| {
        fz.vm.refuel(FUEL);
        fz.vm.is_valid(a)
    }) {
        return None;
    }
    fz.vm.define_fn(f);
    let before = observe(fz, &f.name, case, FUEL).ok()?;
    fz.vm.define_fn(changed);
    let after = observe(fz, &f.name, case, FUEL).ok()?;
    (before != after).then_some((before, after))
}

/// The first thing that is not the same, as text.
fn differing_part(before: &Observed, after: &Observed) -> (String, String) {
    if before.result != after.result {
        return (format!("returns {}", before.result), format!("returns {}", after.result));
    }
    if let Some((b, a)) = before.inouts.iter().zip(&after.inouts).find(|(b, a)| b != a) {
        return (format!("leaves {b}"), format!("leaves {a}"));
    }
    if before.output != after.output {
        let q = crate::fmt::quote_str;
        return (format!("prints {}", q(&before.output)), format!("prints {}", q(&after.output)));
    }
    ("writes one thing".to_string(), "writes another".to_string())
}

/// Statements that check everything about one call.
fn assertions(f: &FnDecl, fz: &Fuzzer, call: &str, before: &Observed) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(if f.ret_ty == TypeExpr::Unit {
        call.to_string()
    } else {
        format!("assert_eq({call}, {})", before.result)
    });
    let inouts = fz.params.iter().filter(|(_, _, inout)| *inout);
    for ((name, _, _), v) in inouts.zip(&before.inouts) {
        lines.push(format!("assert_eq({name}, {v})"));
    }
    let q = crate::fmt::quote_str;
    if !before.output.is_empty() {
        lines.push(format!("assert_eq(printed(), {})", q(&before.output)));
    }
    if f.capabilities.contains(&Capability::FsWrite) {
        for (path, text) in &before.files {
            lines.push(format!("assert_eq(read_file({}), ok {})", q(path), q(text)));
        }
    }
    lines
}

/// `NaN` is unequal to itself and has, like infinity, no literal.
fn not_a_number(line: &str) -> bool {
    ["NaN", "inf"].iter().any(|w| {
        line.match_indices(w).any(|(i, _)| {
            let word = |c: Option<char>| c.map_or(false, |c| c.is_alphanumeric() || c == '_');
            !word(line[..i].chars().next_back()) && !word(line[i + w.len()..].chars().next())
        })
    })
}

fn test_name(prog: &Program, f: &FnDecl, n: usize) -> String {
    let taken: BTreeSet<&str> = prog.items.iter().filter(|i| matches!(i, Item::Test(_))).map(Item::name).collect();
    (n..)
        .map(|n| match n {
            1 => format!("{} pinned", f.name),
            n => format!("{} pinned {n}", f.name),
        })
        .find(|name| !taken.contains(name.as_str()))
        .unwrap_or_default()
}

fn watchers<'a>(prog: &'a Program, checked: &'a CheckedProgram, id: &str) -> Vec<Watcher<'a>> {
    let reaches = |from: &str| checked.transitive_deps(from).contains(id);
    let mut out = Vec::new();
    for item in &prog.items {
        let Item::Test(t) = item else { continue };
        if !reaches(&item.block_id()) {
            continue;
        }
        if t.params.is_empty() {
            let mut vm = Interpreter::new(prog, checked, VmConfig::sandboxed());
            let budget = u64::MAX / 2;
            vm.refuel(budget);
            let _ = vm.run_test(t, &[]);
            let fuel = vm.fuel_used(budget) * FUEL_FACTOR + 1_000;
            out.push(Watcher::Test(t, vm, fuel));
        } else {
            out.push(Watcher::Generated(Fuzzer::new(prog, checked, Subject::Test(t)), crate::fuzz::CASES));
        }
    }
    out.sort_by_key(|w| match w {
        Watcher::Test(_, _, fuel) => *fuel,
        Watcher::Generated(..) => u64::MAX,
    });
    let callers = prog.items.iter().filter_map(|i| match i {
        Item::Fn(g) if !g.ensures.is_empty() && i.block_id() != id && reaches(&i.block_id()) => Some(g),
        _ => None,
    });
    for g in callers.take(MAX_CALLERS) {
        out.push(Watcher::Generated(Fuzzer::new(prog, checked, Subject::Fn(g)), CALLER_CASES));
    }
    out
}

impl<'a> Watcher<'a> {
    fn notices(&mut self, changed: &'a FnDecl) -> bool {
        match self {
            Watcher::Test(t, vm, fuel) => {
                vm.define_fn(changed);
                vm.enter_world(crate::world::World::empty(), crate::interp::TEST_SEED);
                vm.refuel(*fuel);
                vm.run_test(t, &[]).is_err()
            }
            Watcher::Generated(fz, cases) => {
                fz.vm.define_fn(changed);
                let (outcome, _) = fz.run(*cases, false);
                matches!(outcome.status, FuzzStatus::Failed(_))
            }
        }
    }
}

// ---- Changes ----

struct Mutant {
    decl: FnDecl,
    span: Span,
    change: String,
}

/// Every version of `f` with one small change in its body.
fn mutants(f: &FnDecl, checked: &CheckedProgram) -> Vec<Mutant> {
    let mut out = Vec::new();
    for target in 0.. {
        let mut decl = f.clone();
        match change_nth(&mut decl.body, target, checked) {
            Some((span, change)) => out.push(Mutant { decl, span, change }),
            None => break,
        }
    }
    // Long functions: an even selection.
    let step = out.len().div_ceil(MAX_MUTANTS).max(1);
    out.into_iter().step_by(step).collect()
}

/// Applies the change number `target` (in source order), or returns `None` if there are fewer.
fn change_nth(body: &mut Vec<Stmt>, target: usize, checked: &CheckedProgram) -> Option<(Span, String)> {
    let mut left = target;
    let mut done: Option<(Span, String)> = None;
    edit_stmts(body, &mut |node| {
        if done.is_some() {
            return;
        }
        let mut hit = || {
            let now = left == 0;
            left = left.wrapping_sub(1);
            now
        };
        match node {
            Node::Expr(e) => {
                let numeric = |e: &Expr| matches!(checked.ty_at(e.span), Some(Ty::Int | Ty::Float));
                let span = e.span;
                if let ExprKind::Binary { op, lhs, .. } = &mut e.kind {
                    let arithmetic = matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod);
                    if (!arithmetic || numeric(lhs)) && hit() {
                        let new = other_op(*op);
                        done = Some((span, format!("`{}` to `{}`", op.as_str(), new.as_str())));
                        *op = new;
                    }
                    return;
                }
                if let ExprKind::IntLit(n) = &mut e.kind {
                    if *n < i64::MAX && hit() {
                        done = Some((span, format!("`{n}` to `{}`", *n + 1)));
                        *n += 1;
                    }
                } else if let ExprKind::FloatLit(x) = &mut e.kind {
                    if hit() {
                        done = Some((span, format!("`{x:?}` to `{:?}`", *x + 1.0)));
                        *x += 1.0;
                    }
                } else if let ExprKind::BoolLit(b) = &mut e.kind {
                    if hit() {
                        done = Some((span, format!("`{b}` to `{}`", !*b)));
                        *b = !*b;
                    }
                }
            }
            Node::Stmts(stmts) => {
                for i in 0..stmts.len() {
                    let (span, what) = match &mut stmts[i] {
                        Stmt::Assign { op, target, span, .. } => {
                            if matches!(op, AssignOp::AddAssign | AssignOp::SubAssign)
                                && matches!(checked.ty_at(target.span), Some(Ty::Int | Ty::Float))
                                && hit()
                            {
                                let new = if *op == AssignOp::AddAssign { AssignOp::SubAssign } else { AssignOp::AddAssign };
                                done = Some((*span, format!("`{}` to `{}`", op.as_str(), new.as_str())));
                                *op = new;
                                return;
                            }
                            (*span, "this assignment")
                        }
                        Stmt::ForRange { inclusive, span, .. } => {
                            if hit() {
                                let (from, to) = if *inclusive { ("..=", "..") } else { ("..", "..=") };
                                done = Some((*span, format!("`{from}` to `{to}`")));
                                *inclusive = !*inclusive;
                                return;
                            }
                            continue;
                        }
                        Stmt::Expr(e)
                            if matches!(e.kind, ExprKind::Call { .. }) && checked.ty_at(e.span) == Some(&Ty::Unit) =>
                        {
                            (e.span, "this call")
                        }
                        Stmt::Break(span) | Stmt::Continue(span) => (*span, "this statement"),
                        _ => continue,
                    };
                    if hit() {
                        done = Some((span, format!("{what} to nothing")));
                        stmts.remove(i);
                        return;
                    }
                }
            }
        }
    });
    done
}

fn other_op(op: BinOp) -> BinOp {
    match op {
        BinOp::Add => BinOp::Sub,
        BinOp::Sub => BinOp::Add,
        BinOp::Mul => BinOp::Add,
        BinOp::Div => BinOp::Mul,
        BinOp::Mod => BinOp::Div,
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        BinOp::Lt => BinOp::Le,
        BinOp::Le => BinOp::Lt,
        BinOp::Gt => BinOp::Ge,
        BinOp::Ge => BinOp::Gt,
        BinOp::And => BinOp::Or,
        BinOp::Or => BinOp::And,
    }
}
