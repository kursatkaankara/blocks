//! Contract-driven property testing.
//!
//! Every function is called with many small generated inputs. Functions with effects run in a
//! simulated world whose files, variables, arguments, and input are generated, too. Inputs that violate its own
//! `require` clauses are discarded; any other trap (a broken `ensure`, an index out of bounds, a
//! division by zero, a violated `require` of a callee) is a bug the author missed.
//! Integers stay small on purpose: otherwise every `a + b` would be reported as an overflow.
//! Runs are fully deterministic, so a reported counterexample always reproduces.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::ast::*;
use crate::checker::{CheckedProgram, Ty};
use crate::interp::{
    in_parallel, Coverage, EnumVal, Interpreter, MapKey, StructVal, Trap, Value, VmConfig, TEST_SEED,
};
use crate::world::{Wild, World};

pub const CASES: u32 = 200;
/// Attempts per wanted case before giving up on a restrictive `require`.
const ATTEMPTS_PER_CASE: u32 = 20;
/// Attempts per record to satisfy the invariant of its type.
const INVARIANT_TRIES: u32 = 50;
const FUEL_PER_CASE: u64 = 50_000;
const FUEL_PER_FN: u64 = 4_000_000;
const MAX_SHRINK_RUNS: u32 = 1_000;

#[derive(Debug, Clone)]
pub struct Counterexample {
    /// Failing call as Blocks source, e.g. `average([])`.
    pub call: String,
    pub trap: Trap,
    /// The function reads files, arguments, or input, so callers cannot rule this case out.
    pub from_outside: bool,
    /// Ready-to-insert `test` block that reproduces the failure.
    pub regression_test: String,
}

#[derive(Debug, Clone)]
pub enum FuzzStatus {
    Passed,
    Failed(Box<Counterexample>),
    /// Nothing was proven either way; the text says why.
    Inconclusive(String),
}

#[derive(Debug, Clone)]
pub struct FuzzOutcome {
    pub id: String,
    /// Inputs that satisfied `require` and ran to completion.
    pub cases: u32,
    pub status: FuzzStatus,
}

/// Fuzzes the functions written in the root file and accepted by `select`.
pub fn fuzz_program(
    prog: &Program,
    checked: &CheckedProgram,
    select: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<FuzzOutcome> {
    let targets: Vec<&FnDecl> = prog
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Fn(f) if f.span.file == 0 && select(&i.block_id()) => Some(f),
            _ => None,
        })
        .collect();
    in_parallel(targets.len(), |i| {
        Fuzzer::new(prog, checked, Subject::Fn(targets[i])).run_all()
    })
}

/// Runs a `test ... for ...` block on generated values. Returns the failure, the output of the
/// last case, and the coverage.
pub fn run_property(prog: &Program, checked: &CheckedProgram, t: &TestDecl) -> (Option<Trap>, String, Coverage) {
    let mut fz = Fuzzer::new(prog, checked, Subject::Test(t));
    let outcome = fz.run_all();
    let error = match outcome.status {
        FuzzStatus::Failed(ce) => {
            let mut trap = ce.trap;
            trap.message = format!("for {}: {}", ce.call, trap.message);
            Some(trap)
        }
        FuzzStatus::Inconclusive(why) if outcome.cases == 0 => Some(Trap {
            code: "T_NO_INPUT",
            message: format!("nothing was tested: {why}"),
            span: t.span,
            block_id: format!("test:{}", t.name),
            hint: Some("Loosen the `require`, or generate a simpler type and build the value from it in the body".to_string()),
            trace: Vec::new(),
            depth: 0,
        }),
        _ => None,
    };
    (error, std::mem::take(&mut fz.vm.output), std::mem::take(&mut fz.vm.coverage))
}

/// What is called with generated values.
#[derive(Clone, Copy)]
pub enum Subject<'a> {
    Fn(&'a FnDecl),
    Test(&'a TestDecl),
}

impl Subject<'_> {
    fn id(&self) -> String {
        match self {
            Subject::Fn(f) => format!("fn:{}", f.name),
            Subject::Test(t) => format!("test:{}", t.name),
        }
    }
}

/// One generated input: the arguments, and for effectful functions the world they run in.
#[derive(Clone)]
pub struct Case<'a> {
    pub args: Vec<Value<'a>>,
    pub world: Option<u64>,
}

pub struct Fuzzer<'a> {
    checked: &'a CheckedProgram,
    subject: Subject<'a>,
    /// Name, type (with `Int` for type parameters), and `inout`.
    pub params: Vec<(String, Ty, bool)>,
    /// The arguments' types do not follow from the call alone.
    generic: bool,
    effectful: bool,
    pub vm: Interpreter<'a>,
    first_rng: u64,
    rng: u64,
    ints: Vec<i64>,
    floats: Vec<f64>,
    strs: Vec<String>,
    /// Smallest nesting needed to build a value of each user type.
    heights: HashMap<&'a str, u32>,
    /// Preferred collection length of the current case; shared so that `len(a) == len(b)` happens.
    size: u64,
    /// Type whose invariant no generated value satisfied.
    unbuildable: Option<&'a str>,
    fuel_used: u64,
}

pub enum Verdict {
    Pass,
    Rejected,
    TooSlow,
    Fail(Trap),
}

impl<'a> Fuzzer<'a> {
    pub fn new(prog: &'a Program, checked: &'a CheckedProgram, subject: Subject<'a>) -> Self {
        let id = subject.id();
        // FNV-1a of the name: every function gets its own reproducible sequence.
        let rng = id
            .bytes()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
            .max(1);

        let mut related = checked.transitive_deps(&id);
        related.insert(id);
        let mut ints = BTreeSet::new();
        let mut floats: Vec<f64> = vec![0.0, 1.0, -1.0, 0.5, -2.5, 3.0, 100.0];
        let mut strs: BTreeSet<String> = BTreeSet::new();
        for item in prog.items.iter().filter(|i| related.contains(&i.block_id())) {
            harvest(item, &mut ints, &mut floats, &mut strs);
        }
        let mut strs: Vec<String> = strs.into_iter().take(40).collect();
        for s in ["", "a", " ", "abc", "Hello World", "42", "-7", "a,b", "é", "aba"] {
            strs.push(s.to_string());
        }
        let (params, generic, effectful) = match subject {
            Subject::Fn(f) => {
                let sig = checked.fns.get(&f.name);
                let params = sig.map(|s| s.params.as_slice()).unwrap_or(&[]);
                let params = params.iter().map(|(n, t, i)| (n.clone(), t.with_int_params(), *i)).collect();
                (params, !f.type_params.is_empty(), !f.capabilities.is_empty())
            }
            Subject::Test(t) => {
                let params = t.params.iter().map(|p| (p.name.clone(), checked.resolve(&p.ty), false)).collect();
                (params, false, false)
            }
        };
        Self {
            checked,
            subject,
            params,
            generic,
            effectful,
            vm: Interpreter::new(prog, checked, VmConfig::sandboxed()),
            first_rng: rng,
            rng,
            ints: ints.into_iter().collect(),
            floats,
            strs,
            heights: type_heights(checked),
            size: 0,
            unbuildable: None,
            fuel_used: 0,
        }
    }

    pub fn run_all(&mut self) -> FuzzOutcome {
        let (outcome, _) = self.run(CASES, false);
        outcome
    }

    /// Tries up to `wanted` acceptable cases, stopping at the first failure. `keep` returns the
    /// cases that passed.
    pub fn run(&mut self, wanted: u32, keep: bool) -> (FuzzOutcome, Vec<Case<'a>>) {
        self.rng = self.first_rng;
        self.fuel_used = 0;
        let id = self.subject.id();
        let outcome = |cases, status| FuzzOutcome { id, cases, status };
        let wanted = if self.params.is_empty() && !self.effectful { 1 } else { wanted };
        let (mut cases, mut attempts) = (0, 0);
        let mut slow: Option<String> = None;
        let mut passed = Vec::new();
        while cases < wanted && attempts < wanted * ATTEMPTS_PER_CASE && self.fuel_used < FUEL_PER_FN {
            attempts += 1;
            let case = self.next_case();
            match self.try_case(&case) {
                Verdict::Pass => {
                    cases += 1;
                    if keep {
                        passed.push(case);
                    }
                }
                Verdict::Rejected => {}
                Verdict::TooSlow => {
                    slow.get_or_insert_with(|| self.call_text(&case.args));
                }
                Verdict::Fail(trap) => {
                    let (case, trap) = self.minimize(case, trap);
                    let ce = Counterexample {
                        call: self.describe(&case),
                        regression_test: self.regression_test(&case, &trap),
                        from_outside: self.effectful,
                        trap,
                    };
                    return (outcome(cases, FuzzStatus::Failed(Box::new(ce))), passed);
                }
            }
        }
        if cases >= wanted.min(20) {
            return (outcome(cases, FuzzStatus::Passed), passed);
        }
        let why = match (slow, self.unbuildable) {
            (Some(call), _) => format!("`{call}` did not finish within {FUEL_PER_CASE} steps (slow algorithm or endless loop)"),
            (None, Some(t)) if cases == 0 => format!("no generated `{t}` satisfies the invariant of its type; cover it with `test` blocks"),
            _ => format!("only {cases} of {attempts} generated inputs satisfied `require`; cover it with `test` blocks"),
        };
        (outcome(cases, FuzzStatus::Inconclusive(why)), passed)
    }

    fn next_case(&mut self) -> Case<'a> {
        self.size = self.below(6);
        let types: Vec<Ty> = self.params.iter().map(|(_, t, _)| t.clone()).collect();
        Case {
            args: types.iter().map(|t| self.value(t, 3)).collect(),
            world: self.effectful.then(|| self.below(u64::MAX)),
        }
    }

    /// Prepares the VM for one case.
    pub fn enter(&mut self, case: &Case<'a>) {
        let world = match case.world {
            Some(seed) => World::wild(Wild {
                seed,
                texts: self.strs.clone(),
            }),
            None => World::empty(),
        };
        self.vm.enter_world(world, TEST_SEED);
        self.vm.refuel(FUEL_PER_CASE);
    }

    pub fn try_case(&mut self, case: &Case<'a>) -> Verdict {
        self.enter(case);
        if !case.args.iter().all(|a| self.vm.is_valid(a)) {
            return Verdict::Rejected;
        }
        let result = match self.subject {
            Subject::Fn(f) => self.vm.call_named(&f.name, case.args.clone()).map(|_| true),
            Subject::Test(t) => self.vm.run_test(t, &case.args),
        };
        self.fuel_used += self.vm.fuel_used(FUEL_PER_CASE);
        let is_fn = matches!(self.subject, Subject::Fn(_));
        match result {
            Ok(true) => Verdict::Pass,
            Ok(false) => Verdict::Rejected,
            Err(t) if is_fn && t.code == "T_REQUIRE" && t.depth == 1 => Verdict::Rejected,
            Err(t) if t.code == "T_FUEL" => Verdict::TooSlow,
            Err(t) => Verdict::Fail(t),
        }
    }

    /// Greedily simplifies the case while the same failure persists.
    fn minimize(&mut self, case: Case<'a>, trap: Trap) -> (Case<'a>, Trap) {
        let mut trap = trap;
        let case = self.shrink_case(case, MAX_SHRINK_RUNS, &mut |fz, c| match fz.try_case(c) {
            Verdict::Fail(t) if t.code == trap.code && t.block_id == trap.block_id => {
                trap = t;
                true
            }
            _ => false,
        });
        (case, trap)
    }

    /// The simplest case found within `budget` attempts for which `holds` is still true.
    pub fn shrink_case(
        &mut self,
        mut case: Case<'a>,
        mut budget: u32,
        holds: &mut dyn FnMut(&mut Self, &Case<'a>) -> bool,
    ) -> Case<'a> {
        if case.world.is_some() {
            let tame = Case {
                world: None,
                ..case.clone()
            };
            if holds(self, &tame) {
                case = tame;
            }
        }
        'again: loop {
            for i in 0..case.args.len() {
                for candidate in shrink(&case.args[i]) {
                    if budget == 0 {
                        return case;
                    }
                    budget -= 1;
                    let old = std::mem::replace(&mut case.args[i], candidate);
                    if holds(self, &case) {
                        continue 'again;
                    }
                    case.args[i] = old;
                }
            }
            return case;
        }
    }

    // ---- Cases as source text ----

    fn call_text(&self, args: &[Value<'a>]) -> String {
        let args = args.iter().zip(&self.params);
        match self.subject {
            Subject::Fn(f) => {
                let parts: Vec<String> = args
                    .map(|(v, (_, _, inout))| {
                        let prefix = if *inout { "inout " } else { "" };
                        format!("{prefix}{}", v.to_source())
                    })
                    .collect();
                format!("{}({})", f.name, parts.join(", "))
            }
            Subject::Test(_) => {
                let parts: Vec<String> = args.map(|(v, (n, _, _))| format!("{n} = {}", v.to_source())).collect();
                format!("`{}`", parts.join(", "))
            }
        }
    }

    /// The call, with the world it needs. Runs the case again to find out.
    fn describe(&mut self, case: &Case<'a>) -> String {
        let call = self.call_text(&case.args);
        let setup = self.setup_of(case);
        if setup.is_empty() {
            call
        } else {
            format!("{}; {call}", setup.join("; "))
        }
    }

    fn setup_of(&mut self, case: &Case<'a>) -> Vec<String> {
        self.try_case(case);
        self.vm.world.as_ref().map(|w| w.setup.clone()).unwrap_or_default()
    }

    /// Statements that define variables for arguments that cannot be written inline, and the call.
    pub fn call_lines(&self, args: &[Value<'a>]) -> (Vec<String>, String) {
        let Subject::Fn(f) = self.subject else {
            return (Vec::new(), String::new());
        };
        let mut lines = Vec::new();
        let mut parts = Vec::new();
        for (v, (name, ty, inout)) in args.iter().zip(&self.params) {
            let text = v.to_source();
            if *inout {
                lines.push(format!("mut {name}: {} = {text}", ty.display()));
                parts.push(format!("inout {name}"));
            } else if self.generic {
                lines.push(format!("let {name}: {} = {text}", ty.display()));
                parts.push(name.clone());
            } else {
                parts.push(text);
            }
        }
        (lines, format!("{}({})", f.name, parts.join(", ")))
    }

    fn regression_test(&mut self, case: &Case<'a>, trap: &Trap) -> String {
        let Subject::Fn(f) = self.subject else {
            return String::new();
        };
        let mut lines = self.setup_of(case);
        let (vars, call) = self.call_lines(&case.args);
        lines.extend(vars);
        lines.push(if f.ret_ty == TypeExpr::Unit { call } else { format!("let _ = {call}") });
        let what = trap.code.trim_start_matches("T_").to_lowercase().replace('_', " ");
        test_text(&format!("{} regression: {what}", f.name), &lines)
    }

    // ---- Generators ----

    fn below(&mut self, n: u64) -> u64 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        (x.wrapping_mul(0x2545F4914F6CDD1D) >> 11) % n.max(1)
    }

    fn pick<T: Clone>(&mut self, xs: &[T]) -> Option<T> {
        let i = self.below(xs.len() as u64) as usize;
        xs.get(i).cloned()
    }

    fn int(&mut self) -> i64 {
        match self.below(10) {
            0..=2 if !self.ints.is_empty() => {
                let known = self.ints.clone();
                self.pick(&known).unwrap_or(0)
            }
            0..=5 => self.below(7) as i64 - 2,
            6..=8 => self.below(41) as i64 - 20,
            _ => self.below(401) as i64 - 200,
        }
    }

    fn len(&mut self) -> u64 {
        if self.below(3) == 0 {
            self.below(6)
        } else {
            self.size
        }
    }

    fn text(&mut self) -> String {
        let known = self.strs.clone();
        let mut s = self.pick(&known).unwrap_or_default();
        if self.below(4) == 0 {
            s.push_str(&self.pick(&known).unwrap_or_default());
        }
        s
    }

    fn value(&mut self, t: &Ty, depth: u32) -> Value<'a> {
        match t {
            Ty::Unit | Ty::Var(_) | Ty::Param(_) | Ty::Unknown => Value::Unit,
            Ty::Int => Value::Int(self.int()),
            Ty::Bool => Value::Bool(self.below(2) == 0),
            Ty::Float => {
                let known = self.floats.clone();
                match self.below(3) {
                    0 => Value::Float(self.pick(&known).unwrap_or(0.0)),
                    _ => Value::Float(self.int() as f64 / [1.0, 2.0, 4.0][self.below(3) as usize]),
                }
            }
            Ty::Str => Value::str(self.text()),
            Ty::List(inner) => {
                let n = if depth == 0 { 0 } else { self.len() };
                let mut xs: Vec<Value<'a>> = (0..n).map(|_| self.value(inner, depth - 1)).collect();
                // Sorted input is a common precondition that random data almost never meets.
                if matches!(**inner, Ty::Int) && self.below(3) == 0 {
                    xs.sort_by_key(|v| if let Value::Int(i) = v { *i } else { 0 });
                }
                Value::list(xs)
            }
            Ty::Map(k, v) => {
                let n = if depth == 0 { 0 } else { self.len() };
                let mut m = BTreeMap::new();
                for _ in 0..n {
                    let key = match self.value(k, 0) {
                        Value::Int(i) => MapKey::Int(i),
                        Value::Bool(b) => MapKey::Bool(b),
                        Value::Str(s) => MapKey::Str(s),
                        _ => continue,
                    };
                    m.insert(key, self.value(v, depth - 1));
                }
                Value::Map(Rc::new(m))
            }
            Ty::Option(inner) => {
                if depth == 0 || self.below(4) == 0 {
                    Value::Option(None)
                } else {
                    Value::some(self.value(inner, depth - 1))
                }
            }
            Ty::Result(ok, err) => {
                let use_ok = if depth == 0 {
                    self.height(ok) <= self.height(err)
                } else {
                    self.below(4) != 0
                };
                if use_ok {
                    Value::ok(self.value(ok, depth.saturating_sub(1)))
                } else {
                    Value::err(self.value(err, depth.saturating_sub(1)))
                }
            }
            Ty::Struct(name) => {
                let checked = self.checked;
                let Some(sig) = checked.structs.get(name) else {
                    return Value::Unit;
                };
                let d = depth.saturating_sub(1);
                let mut tries = if sig.has_invariant { INVARIANT_TRIES } else { 1 };
                loop {
                    let fields = sig.fields.iter().map(|(n, t)| (n.as_str(), self.value(t, d))).collect();
                    let v = Value::Struct(Rc::new(StructVal {
                        name: &sig.name,
                        fields,
                    }));
                    if !sig.has_invariant || self.vm.is_valid(&v) {
                        return v;
                    }
                    tries -= 1;
                    if tries == 0 {
                        self.unbuildable = Some(&sig.name);
                        return v; // rejected before the call
                    }
                }
            }
            Ty::Enum(name) => {
                let checked = self.checked;
                let Some(sig) = checked.enums.get(name) else {
                    return Value::Unit;
                };
                let cost = |s: &Self, p: &[(String, Ty)]| p.iter().map(|(_, t)| s.height(t)).max().unwrap_or(0);
                let least = sig.variants.iter().map(|(_, p)| cost(self, p)).min().unwrap_or(0);
                let usable: Vec<&'a (String, Vec<(String, Ty)>)> = sig
                    .variants
                    .iter()
                    .filter(|(_, p)| depth > 0 || cost(self, p) == least)
                    .collect();
                let Some((variant, payload)) = self.pick(&usable) else {
                    return Value::Unit;
                };
                let d = depth.saturating_sub(1);
                let payload = payload.iter().map(|(_, t)| self.value(t, d)).collect();
                Value::Enum(Rc::new(EnumVal {
                    name: &sig.name,
                    variant,
                    payload,
                }))
            }
        }
    }

    fn height(&self, t: &Ty) -> u32 {
        height(t, &self.heights)
    }
}

pub fn test_text(name: &str, lines: &[String]) -> String {
    let body: String = lines.iter().map(|l| format!("    {l}\n")).collect();
    format!("test {}\n{body}end\n", crate::fmt::quote_str(name))
}

fn height(t: &Ty, known: &HashMap<&str, u32>) -> u32 {
    const UNKNOWN: u32 = 1_000;
    match t {
        Ty::Struct(n) | Ty::Enum(n) => known.get(n.as_str()).copied().unwrap_or(UNKNOWN),
        Ty::Result(a, b) => height(a, known).min(height(b, known)),
        _ => 0,
    }
}

fn type_heights(checked: &CheckedProgram) -> HashMap<&str, u32> {
    let mut known: HashMap<&str, u32> = HashMap::new();
    for _ in 0..=checked.structs.len() + checked.enums.len() {
        for s in checked.structs.values() {
            let h = s.fields.iter().map(|(_, t)| height(t, &known)).max().unwrap_or(0);
            known.insert(&s.name, (h + 1).min(1_000));
        }
        for e in checked.enums.values() {
            let h = e
                .variants
                .iter()
                .map(|(_, p)| p.iter().map(|(_, t)| height(t, &known)).max().unwrap_or(0))
                .min()
                .unwrap_or(0);
            known.insert(&e.name, (h + 1).min(1_000));
        }
    }
    known
}

/// Collects literals (and their neighbours) that the code compares against: the likely edge cases.
fn harvest(item: &Item, ints: &mut BTreeSet<i64>, floats: &mut Vec<f64>, strs: &mut BTreeSet<String>) {
    let mut visit = |e: &Expr| match &e.kind {
        ExprKind::IntLit(n) if n.unsigned_abs() <= 1 << 31 => {
            ints.extend([*n, n - 1, n + 1, -n]);
        }
        ExprKind::FloatLit(x) if floats.len() < 60 && x.abs() < 1e9 => {
            floats.extend([*x, -x, x + 0.5, x - 0.5]);
        }
        ExprKind::StrLit(s) if s.len() <= 40 => {
            strs.insert(s.clone());
        }
        _ => {}
    };
    match item {
        Item::Const(c) => walk_expr(&c.value, &mut visit),
        Item::Fn(f) => {
            for r in &f.requires {
                walk_expr(&r.cond, &mut visit);
            }
            for e in &f.ensures {
                walk_expr(&e.cond, &mut visit);
            }
            walk_stmts(&f.body, &mut visit);
            pattern_literals(&f.body, ints, strs);
        }
        Item::Type(t) => {
            for i in &t.invariants {
                walk_expr(&i.cond, &mut visit);
            }
        }
        Item::Test(t) if !t.params.is_empty() => {
            for r in &t.requires {
                walk_expr(&r.cond, &mut visit);
            }
            walk_stmts(&t.body, &mut visit);
        }
        _ => {}
    }
}

fn pattern_literals(stmts: &[Stmt], ints: &mut BTreeSet<i64>, strs: &mut BTreeSet<String>) {
    walk_stmts(stmts, &mut |e| {
        let ExprKind::Match { arms, .. } = &e.kind else { return };
        for a in arms {
            a.pattern.walk(&mut |p| match p {
                Pattern::IntLit(n, _) => {
                    ints.insert(*n);
                }
                Pattern::StrLit(s, _) => {
                    strs.insert(s.clone());
                }
                _ => {}
            });
        }
    });
}

/// Strictly simpler variants of a value, most aggressive first.
fn shrink<'a>(v: &Value<'a>) -> Vec<Value<'a>> {
    match v {
        Value::Int(n) => {
            let mut out = Vec::new();
            if *n != 0 {
                out.push(0);
                if *n < 0 {
                    out.push(-n);
                }
                out.push(n / 2);
                out.push(n - n.signum());
            }
            out.retain(|c| c != n);
            out.into_iter().map(Value::Int).collect()
        }
        // Integral values only move towards zero and fractions only become integral, so this ends.
        Value::Float(x) if *x != 0.0 => [0.0, 1.0, -1.0, x.trunc(), (x / 2.0).trunc()]
            .into_iter()
            .filter(|c| c.abs() < x.abs() || (x.fract() != 0.0 && c.signum() == x.signum()))
            .map(Value::Float)
            .collect(),
        Value::Bool(true) => vec![Value::Bool(false)],
        Value::Str(s) if !s.is_empty() => {
            let cs: Vec<char> = s.chars().collect();
            let mut out = vec![Value::str(""), Value::str(cs[..cs.len() / 2].iter().collect::<String>())];
            for i in 0..cs.len() {
                let kept: String = cs.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, c)| c).collect();
                out.push(Value::str(kept));
            }
            out
        }
        Value::List(xs) if !xs.is_empty() => {
            let mut out = vec![Value::list(Vec::new()), Value::list(xs[..xs.len() / 2].to_vec())];
            for i in 0..xs.len() {
                let mut fewer = xs.to_vec();
                fewer.remove(i);
                out.push(Value::list(fewer));
            }
            for (i, x) in xs.iter().enumerate() {
                for smaller in shrink(x) {
                    let mut simpler = xs.to_vec();
                    simpler[i] = smaller;
                    out.push(Value::list(simpler));
                }
            }
            out
        }
        Value::Map(m) if !m.is_empty() => {
            let mut out = vec![Value::Map(Rc::default())];
            for k in m.keys() {
                let mut fewer = (**m).clone();
                fewer.remove(k);
                out.push(Value::Map(Rc::new(fewer)));
            }
            for (k, x) in m.iter() {
                for smaller in shrink(x) {
                    let mut simpler = (**m).clone();
                    simpler.insert(k.clone(), smaller);
                    out.push(Value::Map(Rc::new(simpler)));
                }
            }
            out
        }
        Value::Option(Some(x)) => {
            let mut out = vec![Value::Option(None)];
            out.extend(shrink(x).into_iter().map(Value::some));
            out
        }
        Value::Result(Ok(x)) => shrink(x).into_iter().map(Value::ok).collect(),
        Value::Result(Err(x)) => shrink(x).into_iter().map(Value::err).collect(),
        Value::Struct(s) => {
            let mut out = Vec::new();
            for (i, (n, x)) in s.fields.iter().enumerate() {
                for smaller in shrink(x) {
                    let mut fields = s.fields.clone();
                    fields[i] = (n, smaller);
                    out.push(Value::Struct(Rc::new(StructVal { name: s.name, fields })));
                }
            }
            out
        }
        Value::Enum(e) => {
            // A recursive value may fail just as well without its outer layers.
            let mut out: Vec<Value<'a>> = e
                .payload
                .iter()
                .filter(|p| matches!(p, Value::Enum(inner) if inner.name == e.name))
                .cloned()
                .collect();
            for (i, x) in e.payload.iter().enumerate() {
                for smaller in shrink(x) {
                    let mut payload = e.payload.clone();
                    payload[i] = smaller;
                    out.push(Value::Enum(Rc::new(EnumVal {
                        name: e.name,
                        variant: e.variant,
                        payload,
                    })));
                }
            }
            out
        }
        _ => Vec::new(),
    }
}
