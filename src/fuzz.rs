//! Contract-driven property testing.
//!
//! Every pure function is called with many small generated inputs. Inputs that violate its own
//! `require` clauses are discarded; any other trap (a broken `ensure`, an index out of bounds, a
//! division by zero, a violated `require` of a callee) is a bug the author missed.
//! Integers stay small on purpose: otherwise every `a + b` would be reported as an overflow.
//! Runs are fully deterministic, so a reported counterexample always reproduces.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::ast::*;
use crate::checker::{CheckedProgram, Ty};
use crate::interp::{on_big_stack, EnumVal, Interpreter, MapKey, StructVal, Trap, Value, VmConfig};

const CASES: u32 = 200;
/// Attempts per wanted case before giving up on a restrictive `require`.
const MAX_ATTEMPTS: u32 = CASES * 20;
const FUEL_PER_CASE: u64 = 50_000;
const FUEL_PER_FN: u64 = 4_000_000;
const MAX_SHRINK_RUNS: u32 = 1_000;

#[derive(Debug, Clone)]
pub struct Counterexample {
    /// Failing call as Blocks source, e.g. `average([])`.
    pub call: String,
    pub trap: Trap,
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

/// Fuzzes the pure functions written in the root file and accepted by `select`.
pub fn fuzz_program(
    prog: &Program,
    checked: &CheckedProgram,
    select: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<FuzzOutcome> {
    let targets: Vec<&FnDecl> = prog
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Fn(f) if f.span.file == 0 && f.capabilities.is_empty() && f.name != "main" => Some(f),
            _ => None,
        })
        .filter(|f| select(&format!("fn:{}", f.name)))
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    on_big_stack(|| {
        targets
            .iter()
            .map(|f| Fuzzer::new(prog, checked, f).run())
            .collect()
    })
}

struct Fuzzer<'a> {
    checked: &'a CheckedProgram,
    f: &'a FnDecl,
    params: &'a [(String, Ty, bool)],
    vm: Interpreter<'a>,
    rng: u64,
    ints: Vec<i64>,
    floats: Vec<f64>,
    strs: Vec<String>,
    /// Smallest nesting needed to build a value of each user type.
    heights: HashMap<&'a str, u32>,
    /// Preferred collection length of the current case; shared so that `len(a) == len(b)` happens.
    size: u64,
    fuel_used: u64,
}

enum Verdict {
    Pass,
    Rejected,
    TooSlow,
    Fail(Trap),
}

impl<'a> Fuzzer<'a> {
    fn new(prog: &'a Program, checked: &'a CheckedProgram, f: &'a FnDecl) -> Self {
        let id = format!("fn:{}", f.name);
        // FNV-1a of the name: every function gets its own reproducible sequence.
        let rng = id
            .bytes()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));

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
        Self {
            checked,
            f,
            params: checked.fns.get(&f.name).map(|s| s.params.as_slice()).unwrap_or(&[]),
            vm: Interpreter::new(prog, checked, VmConfig::sandboxed()),
            rng: rng.max(1),
            ints: ints.into_iter().collect(),
            floats,
            strs,
            heights: type_heights(checked),
            size: 0,
            fuel_used: 0,
        }
    }

    fn run(mut self) -> FuzzOutcome {
        let outcome = |cases, status| FuzzOutcome {
            id: format!("fn:{}", self.f.name),
            cases,
            status,
        };
        let wanted = if self.params.is_empty() { 1 } else { CASES };
        let (mut cases, mut attempts) = (0, 0);
        let mut slow: Option<String> = None;
        while cases < wanted && attempts < MAX_ATTEMPTS && self.fuel_used < FUEL_PER_FN {
            attempts += 1;
            self.size = self.below(6);
            let params = self.params;
            let args: Vec<Value<'a>> = params.iter().map(|(_, t, _)| self.value(t, 3)).collect();
            match self.try_args(&args) {
                Verdict::Pass => cases += 1,
                Verdict::Rejected => {}
                Verdict::TooSlow => {
                    slow.get_or_insert_with(|| self.call_text(&args));
                }
                Verdict::Fail(trap) => {
                    let (args, trap) = self.minimize(args, trap);
                    let ce = Counterexample {
                        call: self.call_text(&args),
                        regression_test: self.regression_test(&args, &trap),
                        trap,
                    };
                    return outcome(cases, FuzzStatus::Failed(Box::new(ce)));
                }
            }
        }
        if cases >= wanted.min(20) {
            return outcome(cases, FuzzStatus::Passed);
        }
        let why = match slow {
            Some(call) => format!("`{call}` did not finish within {FUEL_PER_CASE} steps (slow algorithm or endless loop)"),
            None => format!("only {cases} of {attempts} generated inputs satisfied `require`; cover it with `test` blocks"),
        };
        outcome(cases, FuzzStatus::Inconclusive(why))
    }

    fn try_args(&mut self, args: &[Value<'a>]) -> Verdict {
        self.vm.refuel(FUEL_PER_CASE);
        let result = self.vm.call_named(&self.f.name, args.to_vec());
        self.fuel_used += self.vm.fuel_used(FUEL_PER_CASE);
        match result {
            Ok(_) => Verdict::Pass,
            Err(t) if t.code == "T_REQUIRE" && t.depth == 1 => Verdict::Rejected,
            Err(t) if t.code == "T_FUEL" => Verdict::TooSlow,
            Err(t) => Verdict::Fail(t),
        }
    }

    /// Greedily simplifies the arguments while the same failure persists.
    fn minimize(&mut self, mut args: Vec<Value<'a>>, mut trap: Trap) -> (Vec<Value<'a>>, Trap) {
        let mut budget = MAX_SHRINK_RUNS;
        'again: loop {
            for i in 0..args.len() {
                for candidate in shrink(&args[i]) {
                    if budget == 0 {
                        return (args, trap);
                    }
                    budget -= 1;
                    let old = std::mem::replace(&mut args[i], candidate);
                    match self.try_args(&args) {
                        Verdict::Fail(t) if t.code == trap.code && t.block_id == trap.block_id => {
                            trap = t;
                            continue 'again;
                        }
                        _ => args[i] = old,
                    }
                }
            }
            return (args, trap);
        }
    }

    fn call_text(&self, args: &[Value<'a>]) -> String {
        let parts: Vec<String> = args
            .iter()
            .zip(self.params)
            .map(|(v, (_, _, inout))| {
                let prefix = if *inout { "inout " } else { "" };
                format!("{prefix}{}", v.to_source())
            })
            .collect();
        format!("{}({})", self.f.name, parts.join(", "))
    }

    fn regression_test(&self, args: &[Value<'a>], trap: &Trap) -> String {
        let mut setup = String::new();
        let mut parts = Vec::new();
        for (v, (name, ty, inout)) in args.iter().zip(self.params) {
            if *inout {
                setup.push_str(&format!("    mut {name}: {} = {}\n", ty.display(), v.to_source()));
                parts.push(format!("inout {name}"));
            } else {
                parts.push(v.to_source());
            }
        }
        let call = format!("{}({})", self.f.name, parts.join(", "));
        let unit = self.checked.fns.get(&self.f.name).map_or(false, |s| s.ret == Ty::Unit);
        let call = if unit { call } else { format!("let _ = {call}") };
        let what = trap.code.trim_start_matches("T_").to_lowercase().replace('_', " ");
        format!("test \"{} regression: {what}\"\n{setup}    {call}\nend\n", self.f.name)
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

    fn value(&mut self, t: &'a Ty, depth: u32) -> Value<'a> {
        match t {
            Ty::Unit | Ty::Var(_) | Ty::Unknown => Value::Unit,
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
                let fields = sig.fields.iter().map(|(n, t)| (n.as_str(), self.value(t, d))).collect();
                Value::Struct(Rc::new(StructVal {
                    name: &sig.name,
                    fields,
                }))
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
            walk_nested_stmts(&f.body, &mut |s| {
                if let Stmt::Expr(Expr {
                    kind: ExprKind::Match { arms, .. },
                    ..
                }) = s
                {
                    for a in arms {
                        match &a.pattern {
                            Pattern::IntLit(n, _) => {
                                ints.insert(*n);
                            }
                            Pattern::StrLit(s, _) => {
                                strs.insert(s.clone());
                            }
                            _ => {}
                        }
                    }
                }
            });
        }
        _ => {}
    }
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
