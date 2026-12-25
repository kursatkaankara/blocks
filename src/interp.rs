use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::ast::*;
use crate::checker::{CheckedProgram, Ty};
use crate::diag::Diagnostic;
use crate::fmt::{format_expr_flat, quote_str};
use crate::span::{Span, SpanKey};
use crate::world::World;

/// Largest list `repeat` / `range` may build; beyond that the program is almost certainly wrong.
pub const MAX_LIST_LEN: i64 = 1 << 28;
const DEFAULT_TEST_FUEL: u64 = 50_000_000;
/// Random numbers in tests are always the same.
pub const TEST_SEED: u64 = 0x5eed_b10c;
const MAX_CALL_DEPTH: usize = 10_000;
const VM_STACK_BYTES: usize = 1 << 30;

// ---- Values ----

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MapKey {
    Int(i64),
    Bool(bool),
    Str(Rc<String>),
}

impl MapKey {
    fn from_val(v: Value) -> Self {
        match v {
            Value::Int(i) => MapKey::Int(i),
            Value::Bool(b) => MapKey::Bool(b),
            Value::Str(s) => MapKey::Str(s),
            other => unreachable!("checker admits only Str/Int/Bool keys, got {}", other.display()),
        }
    }

    fn to_val<'a>(&self) -> Value<'a> {
        match self {
            MapKey::Int(i) => Value::Int(*i),
            MapKey::Bool(b) => Value::Bool(*b),
            MapKey::Str(s) => Value::Str(s.clone()),
        }
    }
}

/// Runtime value. Heap data is reference-counted and copied only when a shared value is mutated,
/// which gives value semantics without paying for copies.
#[derive(Debug, Clone, PartialEq)]
pub enum Value<'a> {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<String>),
    List(Rc<Vec<Value<'a>>>),
    Map(Rc<BTreeMap<MapKey, Value<'a>>>),
    Option(Option<Rc<Value<'a>>>),
    Result(Result<Rc<Value<'a>>, Rc<Value<'a>>>),
    /// Fields in declaration order.
    Struct(Rc<StructVal<'a>>),
    Enum(Rc<EnumVal<'a>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructVal<'a> {
    pub name: &'a str,
    pub fields: Vec<(&'a str, Value<'a>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVal<'a> {
    pub name: &'a str,
    pub variant: &'a str,
    pub payload: Vec<Value<'a>>,
}

impl<'a> Value<'a> {
    pub fn str(s: impl Into<String>) -> Self {
        Value::Str(Rc::new(s.into()))
    }

    pub fn list(xs: Vec<Value<'a>>) -> Self {
        Value::List(Rc::new(xs))
    }

    pub fn some(v: Value<'a>) -> Self {
        Value::Option(Some(Rc::new(v)))
    }

    pub fn ok(v: Value<'a>) -> Self {
        Value::Result(Ok(Rc::new(v)))
    }

    pub fn err(v: Value<'a>) -> Self {
        Value::Result(Err(Rc::new(v)))
    }

    /// Text produced by `"${v}"`, `to_str(v)` and `print(v)`.
    pub fn display(&self) -> String {
        match self {
            Value::Str(s) => s.to_string(),
            other => other.debug_repr(),
        }
    }

    /// Text of a value nested in another value: strings are quoted.
    pub fn debug_repr(&self) -> String {
        let list = |vs: &[Value]| {
            let parts: Vec<String> = vs.iter().map(|v| v.debug_repr()).collect();
            parts.join(", ")
        };
        match self {
            Value::Unit => "()".to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format!("{f:?}"),
            Value::Bool(b) => b.to_string(),
            Value::Str(s) => quote_str(s),
            Value::List(xs) => format!("[{}]", list(xs)),
            Value::Map(m) => {
                let inner: Vec<String> = m
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.to_val().debug_repr(), v.debug_repr()))
                    .collect();
                format!("#{{{}}}", inner.join(", "))
            }
            Value::Option(Some(v)) => format!("some({})", v.debug_repr()),
            Value::Option(None) => "none".to_string(),
            Value::Result(Ok(v)) => format!("ok({})", v.debug_repr()),
            Value::Result(Err(e)) => format!("err({})", e.debug_repr()),
            Value::Struct(s) => {
                let fs: Vec<String> = s
                    .fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.debug_repr()))
                    .collect();
                format!("{}({})", s.name, fs.join(", "))
            }
            Value::Enum(e) if e.payload.is_empty() => format!("{}.{}", e.name, e.variant),
            Value::Enum(e) => format!("{}.{}({})", e.name, e.variant, list(&e.payload)),
        }
    }

    /// `debug_repr` doubles as valid Blocks source (`some(x)`, `ok(x)` parse as `some x`, `ok x`).
    pub fn to_source(&self) -> String {
        self.debug_repr()
    }
}

fn clip(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let cut: String = s.chars().take(max.saturating_sub(3)).collect();
    format!("{cut}...")
}

// ---- Traps ----

#[derive(Debug, Clone)]
pub struct TraceFrame {
    /// The call as Blocks source, e.g. `average([])`.
    pub call: String,
    /// Where the call was made.
    pub span: Span,
}

/// A runtime failure, described precisely enough to repair the program without re-running it.
#[derive(Debug, Clone)]
pub struct Trap {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    /// Block that was executing.
    pub block_id: String,
    pub hint: Option<String>,
    /// Active calls, innermost first.
    pub trace: Vec<TraceFrame>,
    /// Call depth at which the trap happened (1 = the function called from outside the VM).
    pub depth: usize,
}

impl Trap {
    pub fn to_diagnostic(&self) -> Diagnostic {
        let mut d = Diagnostic::error(self.code, self.full_message(), self.span);
        d.block_id = Some(self.block_id.clone()).filter(|b| !b.is_empty());
        d.fix_hint = self.hint.clone();
        d
    }

    /// Message plus the chain of calls that led to it.
    pub fn full_message(&self) -> String {
        let mut out = self.message.clone();
        for f in self.trace.iter().take(6) {
            let at = if f.span.is_synthetic() {
                String::new()
            } else {
                format!(" called at line {}", f.span.line)
            };
            out.push_str(&format!("\n  in `{}`{at}", f.call));
        }
        if self.trace.len() > 6 {
            out.push_str(&format!("\n  ... {} more calls", self.trace.len() - 6));
        }
        out
    }
}

enum Ctl<'a> {
    Return(Value<'a>),
    Break,
    Continue,
    Trap(Box<Trap>),
}

type R<'a, T = Value<'a>> = Result<T, Ctl<'a>>;

// ---- Configuration & results ----

#[derive(Debug, Clone)]
pub struct VmConfig {
    /// Run in a simulated world: output is captured, and files, environment, arguments, input, and
    /// clock exist only in memory.
    pub simulated: bool,
    pub denied_caps: BTreeSet<Capability>,
    pub cli_args: Vec<String>,
    /// Maximum number of evaluation steps (`None` = unlimited).
    pub fuel: Option<u64>,
    /// Fixed random seed (`None` = seeded from the clock).
    pub seed: Option<u64>,
}

impl Default for VmConfig {
    fn default() -> Self {
        Self {
            simulated: false,
            denied_caps: BTreeSet::new(),
            cli_args: Vec::new(),
            fuel: None,
            seed: None,
        }
    }
}

impl VmConfig {
    /// Deterministic, bounded settings used for tests and fuzzing.
    pub fn sandboxed() -> Self {
        Self {
            simulated: true,
            fuel: Some(DEFAULT_TEST_FUEL),
            seed: Some(TEST_SEED),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    pub duration_us: u128,
    pub error: Option<Trap>,
    pub output: String,
}

/// Source positions (file, byte offset) of statements and branches that were executed.
#[derive(Debug, Clone, Default)]
pub struct Coverage {
    hits: Vec<Vec<bool>>,
}

impl Coverage {
    #[inline]
    fn mark(&mut self, span: Span) {
        let f = span.file as usize;
        if f >= self.hits.len() {
            self.hits.resize(f + 1, Vec::new());
        }
        let file = &mut self.hits[f];
        if span.start >= file.len() {
            file.resize((span.start + 1).next_power_of_two(), false);
        }
        file[span.start] = true;
    }

    pub fn is_hit(&self, span: Span) -> bool {
        self.hits
            .get(span.file as usize)
            .and_then(|f| f.get(span.start))
            .copied()
            .unwrap_or(false)
    }

    pub fn merge(&mut self, other: &Coverage) {
        if self.hits.len() < other.hits.len() {
            self.hits.resize(other.hits.len(), Vec::new());
        }
        for (mine, theirs) in self.hits.iter_mut().zip(&other.hits) {
            if mine.len() < theirs.len() {
                mine.resize(theirs.len(), false);
            }
            for (m, t) in mine.iter_mut().zip(theirs) {
                *m |= t;
            }
        }
    }
}

/// Every statement and inline branch of a function body: the units of coverage.
pub fn coverage_points(f: &FnDecl) -> Vec<Span> {
    let mut points = Vec::new();
    walk_nested_stmts(&f.body, &mut |s| points.push(s.span()));
    walk_stmts(&f.body, &mut |e| {
        if let ExprKind::IfExpr {
            then_expr,
            else_expr,
            ..
        } = &e.kind
        {
            points.push(then_expr.span);
            points.push(else_expr.span);
        }
    });
    points.sort_by_key(|s| s.key());
    points.dedup_by_key(|s| (s.file, s.start));
    points
}

#[derive(Debug, Clone, Default)]
pub struct TestRun {
    pub outcomes: Vec<TestOutcome>,
    pub coverage: Coverage,
}

/// Runs `f` on a thread with a stack large enough for deep recursion in user programs.
pub fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let worker = std::thread::Builder::new()
            .stack_size(VM_STACK_BYTES)
            .spawn_scoped(s, f)
            .expect("failed to start the evaluation thread");
        match worker.join() {
            Ok(v) => v,
            Err(p) => std::panic::resume_unwind(p),
        }
    })
}

/// `f(0), f(1), ... f(n - 1)`, computed on all cores, each worker with a large stack.
pub fn in_parallel<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(1, |c| c.get()).min(n);
    let next = AtomicUsize::new(0);
    let (next, f) = (&next, &f);
    let mut done: Vec<(usize, T)> = std::thread::scope(|s| {
        let start = |_| {
            std::thread::Builder::new()
                .stack_size(VM_STACK_BYTES)
                .spawn_scoped(s, move || {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            return out;
                        }
                        out.push((i, f(i)));
                    }
                })
                .expect("failed to start an evaluation thread")
        };
        let handles: Vec<_> = (0..workers).map(start).collect();
        let join = |h: std::thread::ScopedJoinHandle<'_, _>| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p));
        handles.into_iter().flat_map(join).collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, v)| v).collect()
}

/// Runs every `test` block accepted by `select`, each in a fresh deterministic VM.
pub fn run_tests(
    prog: &Program,
    checked: &CheckedProgram,
    select: &(dyn Fn(&TestDecl) -> bool + Sync),
) -> TestRun {
    let tests: Vec<&TestDecl> = prog
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Test(t) if select(t) => Some(t),
            _ => None,
        })
        .collect();
    let results = in_parallel(tests.len(), |i| {
        let t = tests[i];
        let t0 = Instant::now();
        let (error, output, coverage) = if t.params.is_empty() {
            let mut vm = Interpreter::new(prog, checked, VmConfig::sandboxed());
            (vm.run_test(t, &[]).err(), vm.output, vm.coverage)
        } else {
            crate::fuzz::run_property(prog, checked, t)
        };
        let outcome = TestOutcome {
            name: t.name.clone(),
            passed: error.is_none(),
            duration_us: t0.elapsed().as_micros(),
            error,
            output,
        };
        (outcome, coverage)
    });
    let mut run = TestRun::default();
    for (outcome, coverage) in results {
        run.outcomes.push(outcome);
        run.coverage.merge(&coverage);
    }
    run
}

// ---- Interpreter ----

struct FnInfo<'a> {
    decl: &'a FnDecl,
    /// `old(...)` arguments used by the `ensure` clauses.
    olds: Vec<&'a Expr>,
}

enum Step<'a> {
    Field(&'a str),
    Index(i64, Span),
}

pub struct Interpreter<'a> {
    checked: &'a CheckedProgram,
    fns: HashMap<&'a str, Rc<FnInfo<'a>>>,
    types: HashMap<&'a str, &'a TypeDecl>,
    enums: HashMap<&'a str, &'a EnumDecl>,
    const_decls: HashMap<&'a str, &'a ConstDecl>,
    consts: HashMap<&'a str, Value<'a>>,
    config: VmConfig,
    /// Everything printed (only in a simulated world).
    pub output: String,
    /// How much of `output` the test has already looked at with `printed()`.
    printed_upto: usize,
    pub world: Option<World>,
    /// Some type of the program has an `invariant`.
    has_invariants: bool,
    pub coverage: Coverage,
    rng_state: u64,
    start_instant: Instant,

    /// All live variables; the current function sees those from `base` upwards.
    stack: Vec<(&'a str, Value<'a>)>,
    base: usize,
    depth: usize,
    fuel_left: u64,
    block: String,
    olds: Vec<(SpanKey, Value<'a>)>,
}

impl<'a> Interpreter<'a> {
    /// `checked` must be the result of checking `prog`; the VM relies on its guarantees.
    pub fn new(prog: &'a Program, checked: &'a CheckedProgram, config: VmConfig) -> Self {
        let seed = config.seed.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9e3779b97f4a7c15)
                ^ 0x517cc1b727220a95
        });
        let mut vm = Self {
            checked,
            fns: HashMap::new(),
            types: HashMap::new(),
            enums: HashMap::new(),
            const_decls: HashMap::new(),
            consts: HashMap::new(),
            fuel_left: config.fuel.unwrap_or(u64::MAX),
            world: config.simulated.then(|| {
                let mut w = World::empty();
                w.set_args(config.cli_args.clone());
                w
            }),
            has_invariants: checked.structs.values().any(|s| s.has_invariant),
            config,
            output: String::new(),
            printed_upto: 0,
            coverage: Coverage::default(),
            rng_state: seed.max(1),
            start_instant: Instant::now(),
            stack: Vec::new(),
            base: 0,
            depth: 0,
            block: String::new(),
            olds: Vec::new(),
        };
        for item in &prog.items {
            match item {
                Item::Fn(f) => vm.define_fn(f),
                Item::Type(t) => {
                    vm.types.insert(&t.name, t);
                }
                Item::Enum(e) => {
                    vm.enums.insert(&e.name, e);
                }
                Item::Const(c) => {
                    vm.const_decls.insert(&c.name, c);
                }
                Item::Test(_) => {}
            }
        }
        vm
    }

    /// Adds a function, or replaces the one of the same name (which must have the same header).
    pub fn define_fn(&mut self, f: &'a FnDecl) {
        let mut olds = Vec::new();
        for ens in &f.ensures {
            walk_expr(&ens.cond, &mut |e| {
                if let ExprKind::Call { callee, args } = &e.kind {
                    if callee == "old" && args.len() == 1 {
                        olds.push(&args[0].expr);
                    }
                }
            });
        }
        self.fns.insert(&f.name, Rc::new(FnInfo { decl: f, olds }));
        self.consts.clear(); // may have been computed with the old function
    }

    /// Starts over in the given world, as if the VM were new.
    pub fn enter_world(&mut self, world: World, rng_seed: u64) {
        self.world = Some(world);
        self.output.clear();
        self.printed_upto = 0;
        self.rng_state = rng_seed.max(1);
    }

    /// Resets the step budget (each fuzz case gets its own).
    pub fn refuel(&mut self, fuel: u64) {
        self.fuel_left = fuel;
    }

    /// Steps spent since `refuel(budget)`.
    pub fn fuel_used(&self, budget: u64) -> u64 {
        budget - self.fuel_left.min(budget)
    }

    pub fn run_main(&mut self) -> Result<(), Trap> {
        if !self.fns.contains_key("main") {
            return Err(Trap {
                code: "T_NO_MAIN",
                message: "this file has no `fn main()`".to_string(),
                span: Span::default(),
                block_id: String::new(),
                hint: Some("Add `fn main() uses io ... end`, or run its tests with `blocks test`".to_string()),
                trace: Vec::new(),
                depth: 0,
            });
        }
        match self.call_named("main", Vec::new())? {
            Value::Result(Err(e)) => Err(Trap {
                code: "T_MAIN_ERR",
                message: format!("`main` returned `err`: {}", e.display()),
                span: Span::default(),
                block_id: "fn:main".to_string(),
                hint: None,
                trace: Vec::new(),
                depth: 1,
            }),
            _ => Ok(()),
        }
    }

    /// Runs a test with values for its parameters; `false` means they break its `require`.
    pub fn run_test(&mut self, t: &'a TestDecl, args: &[Value<'a>]) -> Result<bool, Trap> {
        self.block = format!("test:{}", t.name);
        self.reset_stack();
        for (p, v) in t.params.iter().zip(args) {
            self.stack.push((&p.name, v.clone()));
        }
        let result = (|| {
            for r in &t.requires {
                if !self.eval_bool(&r.cond)? {
                    return Ok(false);
                }
            }
            match self.exec_block(&t.body) {
                Err(Ctl::Trap(trap)) => Err(Ctl::Trap(trap)),
                _ => Ok(true),
            }
        })();
        match result {
            Ok(ran) => Ok(ran),
            Err(Ctl::Trap(trap)) => Err(*trap),
            Err(_) => Ok(true),
        }
    }

    /// Calls a user function from outside the VM (entry point of the fuzzer).
    pub fn call_named(&mut self, name: &str, args: Vec<Value<'a>>) -> Result<Value<'a>, Trap> {
        self.call_observed(name, args).map(|(v, _)| v)
    }

    /// Like `call_named`, but also returns the final values of `inout` parameters.
    pub fn call_observed(
        &mut self,
        name: &str,
        args: Vec<Value<'a>>,
    ) -> Result<(Value<'a>, Vec<Value<'a>>), Trap> {
        self.reset_stack();
        self.block.clear();
        let info = match self.fns.get(name) {
            Some(f) => f.clone(),
            None => unreachable!("unknown function `{name}`"),
        };
        match self.call_fn(&info, args, Span::default()) {
            Ok(out) => Ok(out),
            Err(Ctl::Trap(t)) => Err(*t),
            Err(_) => Ok((Value::Unit, Vec::new())),
        }
    }

    // ---- Invariants ----

    /// Do all records inside `v` satisfy the invariants of their types?
    pub fn is_valid(&mut self, v: &Value<'a>) -> bool {
        if !self.has_invariants {
            return true;
        }
        match v {
            Value::List(xs) => xs.iter().all(|x| self.is_valid(x)),
            Value::Map(m) => m.values().all(|x| self.is_valid(x)),
            Value::Option(Some(x)) | Value::Result(Ok(x) | Err(x)) => self.is_valid(x),
            Value::Enum(e) => e.payload.iter().all(|x| self.is_valid(x)),
            Value::Struct(s) => {
                s.fields.iter().all(|(_, x)| self.is_valid(x)) && self.check_invariant(s, Span::default()).is_ok()
            }
            _ => true,
        }
    }

    fn check_invariant(&mut self, s: &Rc<StructVal<'a>>, span: Span) -> R<'a, ()> {
        if !self.has_invariants {
            return Ok(());
        }
        let Some(decl) = self.types.get(s.name).copied().filter(|t| !t.invariants.is_empty()) else {
            return Ok(());
        };
        self.charge(1, span)?;
        let locals = self.stack.len();
        let saved_base = std::mem::replace(&mut self.base, locals);
        self.stack.extend(s.fields.iter().cloned());
        let mut result = Ok(());
        for i in &decl.invariants {
            result = match self.eval_bool(&i.cond) {
                Ok(true) => continue,
                Ok(false) => {
                    let vars = self.explain_vars(&i.cond);
                    let name = &decl.name;
                    Err(self.trap_hint(
                        "T_INVARIANT",
                        format!("invariant of `{name}` broken: `{}` is false{vars}", format_expr_flat(&i.cond)),
                        span,
                        Some(format!("Rule such values out before building or changing a `{name}` (`if`, `require`, or `err`); change dependent fields together with `value with (a: ..., b: ...)`")),
                    ))
                }
                Err(e) => Err(e),
            };
            break;
        }
        self.stack.truncate(locals);
        self.base = saved_base;
        result
    }

    /// After the place `root` + `steps` has changed: checks the records around it, innermost first.
    fn check_around(&mut self, root: &str, steps: &[Step<'a>], span: Span) -> R<'a, ()> {
        if !self.has_invariants {
            return Ok(());
        }
        for n in (0..steps.len()).rev() {
            let around = match self.place_mut(root, &steps[..n])? {
                Value::Struct(s) => s.clone(),
                _ => continue,
            };
            self.check_invariant(&around, span)?;
        }
        Ok(())
    }

    fn reset_stack(&mut self) {
        self.stack.clear();
        self.base = 0;
        self.depth = 0;
        self.olds.clear();
    }

    // ---- Failures & budgets ----

    fn trap(&self, code: &'static str, msg: impl Into<String>, span: Span) -> Ctl<'a> {
        self.trap_hint(code, msg, span, None)
    }

    #[cold]
    fn trap_hint(
        &self,
        code: &'static str,
        msg: impl Into<String>,
        span: Span,
        hint: Option<String>,
    ) -> Ctl<'a> {
        Ctl::Trap(Box::new(Trap {
            code,
            message: msg.into(),
            span,
            block_id: self.block.clone(),
            hint,
            trace: Vec::new(),
            depth: self.depth,
        }))
    }

    #[inline]
    fn charge(&mut self, steps: u64, span: Span) -> R<'a, ()> {
        if self.fuel_left >= steps {
            if self.config.fuel.is_some() {
                self.fuel_left -= steps;
            }
            return Ok(());
        }
        Err(self.trap_hint(
            "T_FUEL",
            "step limit exceeded: this looks like an infinite loop or far too much work for a test",
            span,
            Some("Make sure the loop variable changes on every path (check `continue`), or test with smaller input".to_string()),
        ))
    }

    fn overflow(&self, op: &str, a: i64, b: i64, span: Span) -> Ctl<'a> {
        self.trap_hint(
            "T_OVERFLOW",
            format!("integer overflow: {a} {op} {b} does not fit in `Int`"),
            span,
            Some("Check the range before the operation, or add a `require` that bounds the inputs".to_string()),
        )
    }

    fn check_cap(&self, cap: Capability, op: &str, span: Span) -> R<'a, ()> {
        if self.config.denied_caps.contains(&cap) {
            return Err(self.trap(
                "T_DENIED",
                format!("`{op}` needs capability `{}`, which is denied by the sandbox policy", cap.as_str()),
                span,
            ));
        }
        Ok(())
    }

    /// Values of the variables mentioned in `e`, e.g. ` (n = -4, limit = 10)`.
    fn explain_vars(&self, e: &Expr) -> String {
        let mut seen: Vec<String> = Vec::new();
        walk_expr(e, &mut |x| {
            if let ExprKind::Ident(name) = &x.kind {
                if let Some(v) = self.lookup(name) {
                    let text = format!("{name} = {}", clip(v.debug_repr(), 120));
                    if !seen.contains(&text) {
                        seen.push(text);
                    }
                }
            }
        });
        if seen.is_empty() {
            String::new()
        } else {
            format!(" ({})", seen.join(", "))
        }
    }

    // ---- Variables & places ----

    #[inline]
    fn lookup(&self, name: &str) -> Option<&Value<'a>> {
        self.stack[self.base..]
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    /// Evaluates the index expressions of a place, outermost variable first.
    fn resolve_place(&mut self, place: &'a Expr, steps: &mut Vec<Step<'a>>) -> R<'a, &'a str> {
        match &place.kind {
            ExprKind::Ident(name) => Ok(name),
            ExprKind::Field { base, field } => {
                let root = self.resolve_place(base, steps)?;
                steps.push(Step::Field(field));
                Ok(root)
            }
            ExprKind::Index { base, index } => {
                let root = self.resolve_place(base, steps)?;
                let i = self.eval_int(index)?;
                steps.push(Step::Index(i, place.span));
                Ok(root)
            }
            _ => unreachable!("checker admits only places here"),
        }
    }

    /// Mutable access to a resolved place (copies shared containers on the way down).
    fn place_mut(&mut self, root: &str, steps: &[Step<'a>]) -> R<'a, &mut Value<'a>> {
        // Bounds are validated first so that the error path can borrow `self` freely.
        let mut oob = None;
        {
            let mut cur = self.lookup(root).expect("checked variable");
            for s in steps {
                cur = match (s, cur) {
                    (Step::Field(f), Value::Struct(sv)) => {
                        &sv.fields.iter().find(|(n, _)| n == f).expect("checked field").1
                    }
                    (Step::Index(i, span), Value::List(xs)) => match usize::try_from(*i).ok().and_then(|i| xs.get(i)) {
                        Some(v) => v,
                        None => {
                            oob = Some((*i, xs.len(), *span));
                            break;
                        }
                    },
                    _ => unreachable!("checked place"),
                };
            }
        }
        if let Some((i, len, span)) = oob {
            return Err(self.index_error(i, len, span));
        }
        let base = self.base;
        let mut cur = self.stack[base..]
            .iter_mut()
            .rev()
            .find(|(n, _)| *n == root)
            .map(|(_, v)| v)
            .expect("checked variable");
        for s in steps {
            cur = match (s, cur) {
                (Step::Field(f), Value::Struct(sv)) => {
                    &mut Rc::make_mut(sv)
                        .fields
                        .iter_mut()
                        .find(|(n, _)| n == f)
                        .expect("checked field")
                        .1
                }
                (Step::Index(i, _), Value::List(xs)) => &mut Rc::make_mut(xs)[*i as usize],
                _ => unreachable!("checked place"),
            };
        }
        Ok(cur)
    }

    #[cold]
    fn index_error(&self, i: i64, len: usize, span: Span) -> Ctl<'a> {
        let hint = if i == len as i64 && len > 0 {
            "Valid indices end at `len(list) - 1`; loop with `for i in 0..len(list)`"
        } else {
            "Check `i >= 0 and i < len(list)` first, or use `get(list, i)`, which returns `T?`"
        };
        self.trap_hint(
            "T_INDEX",
            format!("index out of bounds: index {i}, list length {len}"),
            span,
            Some(hint.to_string()),
        )
    }

    // ---- Calls ----

    /// Returns the result and the final values of `inout` parameters, in order.
    fn call_fn(
        &mut self,
        info: &Rc<FnInfo<'a>>,
        args: Vec<Value<'a>>,
        span: Span,
    ) -> R<'a, (Value<'a>, Vec<Value<'a>>)> {
        let f = info.decl;
        self.charge(1, span)?;
        if self.depth >= MAX_CALL_DEPTH {
            return Err(self.trap_hint(
                "T_RECURSION",
                format!("recursion deeper than {MAX_CALL_DEPTH} calls while calling `{}`", f.name),
                span,
                Some("Make sure every recursive call moves towards a base case, or use a loop".to_string()),
            ));
        }
        for cap in &f.capabilities {
            self.check_cap(*cap, &f.name, span)?;
        }

        let saved_base = std::mem::replace(&mut self.base, self.stack.len());
        let saved_block = std::mem::replace(&mut self.block, format!("fn:{}", f.name));
        self.depth += 1;
        for (p, v) in f.params.iter().zip(args) {
            self.stack.push((&p.name, v));
        }

        let mut result = self.run_fn_body(info);
        if let Err(Ctl::Trap(t)) = &mut result {
            // Later reassignments are impossible for plain parameters, so these are the inputs.
            if t.trace.len() < 64 {
                let args: Vec<String> = f
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let v = self.stack.get(self.base + i).map(|(_, v)| v.to_source());
                        let inout = if p.is_inout { "inout " } else { "" };
                        format!("{inout}{}", clip(v.unwrap_or_default(), 200))
                    })
                    .collect();
                t.trace.push(TraceFrame {
                    call: format!("{}({})", f.name, args.join(", ")),
                    span,
                });
            }
        }

        let mut finals = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            if p.is_inout {
                let slot = &mut self.stack[self.base + i].1;
                finals.push(std::mem::replace(slot, Value::Unit));
            }
        }
        self.stack.truncate(self.base);
        self.base = saved_base;
        self.block = saved_block;
        self.depth -= 1;
        result.map(|v| (v, finals))
    }

    fn run_fn_body(&mut self, info: &FnInfo<'a>) -> R<'a> {
        let f = info.decl;
        let fallible = matches!(f.ret_ty, TypeExpr::Result(_, _));
        for req in &f.requires {
            if self.eval_bool(&req.cond)? {
                continue;
            }
            match &req.else_err {
                Some(e) if fallible => {
                    let v = self.eval(e)?;
                    return Ok(Value::err(v));
                }
                other => {
                    let vars = self.explain_vars(&req.cond);
                    let note = match other {
                        Some(m) => format!(": {}", self.eval(m)?.display()),
                        None => String::new(),
                    };
                    return Err(self.trap_hint(
                        "T_REQUIRE",
                        format!(
                            "contract violation [require] in `fn:{}`{note}: `{}` is false{vars}",
                            f.name,
                            format_expr_flat(&req.cond)
                        ),
                        req.span,
                        Some(format!("Fix the caller: it must guarantee this before calling `{}`", f.name)),
                    ));
                }
            }
        }

        let saved_olds = if info.olds.is_empty() {
            None
        } else {
            let mut olds = Vec::with_capacity(info.olds.len());
            for e in &info.olds {
                olds.push((e.span.key(), self.eval(e)?));
            }
            Some(std::mem::replace(&mut self.olds, olds))
        };

        let locals = self.stack.len();
        let value = if f.ret_ty == TypeExpr::Unit {
            self.exec_block(&f.body).map(|()| Value::Unit)
        } else {
            self.eval_block(&f.body)
        };
        let value = match value {
            Ok(v) | Err(Ctl::Return(v)) => v,
            Err(other) => return Err(other),
        };
        self.stack.truncate(locals);

        let checked = match &value {
            Value::Result(Err(_)) if fallible => None,
            Value::Result(Ok(v)) if fallible => Some((**v).clone()),
            v => Some(v.clone()),
        };
        if let Some(result) = checked.filter(|_| !f.ensures.is_empty()) {
            self.stack.push(("result", result));
            for ens in &f.ensures {
                if !self.eval_bool(&ens.cond)? {
                    let vars = self.explain_vars(&ens.cond);
                    return Err(self.trap_hint(
                        "T_ENSURE",
                        format!(
                            "contract violation [ensure] in `fn:{}`: `{}` is false{vars}",
                            f.name,
                            format_expr_flat(&ens.cond)
                        ),
                        ens.span,
                        Some(format!("Fix the body of `{}` (or the contract, if it is wrong)", f.name)),
                    ));
                }
            }
            self.stack.pop();
        }
        if let Some(olds) = saved_olds {
            self.olds = olds;
        }
        Ok(value)
    }

    fn eval_call(&mut self, callee: &'a str, args: &[&'a CallArg], first: Option<Value<'a>>, span: Span) -> R<'a> {
        if let Some(info) = self.fns.get(callee).cloned() {
            let mut vals = Vec::with_capacity(args.len() + 1);
            vals.extend(first);
            let mut places = Vec::new();
            for a in args {
                if a.is_inout {
                    let mut steps = Vec::new();
                    let root = self.resolve_place(&a.expr, &mut steps)?;
                    let slot = self.place_mut(root, &steps)?;
                    vals.push(std::mem::replace(slot, Value::Unit));
                    places.push((root, steps));
                } else {
                    vals.push(self.eval(&a.expr)?);
                }
            }
            let (ret, finals) = self.call_fn(&info, vals, span)?;
            for ((root, steps), v) in places.iter().zip(finals) {
                *self.place_mut(root, steps)? = v;
            }
            for (root, steps) in &places {
                self.check_around(root, steps, span)?;
            }
            return Ok(ret);
        }
        if callee == "old" {
            let key = args[0].expr.span.key();
            let saved = self.olds.iter().find(|(k, _)| *k == key);
            return Ok(saved.map(|(_, v)| v.clone()).unwrap_or(Value::Unit));
        }
        if args.is_empty() && first.is_none() {
            if let Some(t) = self.types.get(callee) {
                return Ok(Value::Struct(Rc::new(StructVal {
                    name: &t.name,
                    fields: Vec::new(),
                })));
            }
        }
        if let Some(a) = args.first().filter(|a| a.is_inout) {
            return self.eval_mutating_builtin(callee, a, &args[1..], span);
        }
        let mut vals = Vec::with_capacity(args.len() + 1);
        vals.extend(first);
        for a in args {
            vals.push(self.eval(&a.expr)?);
        }
        self.eval_builtin(callee, vals, span)
    }

    // ---- Statements ----

    /// Runs a block as statements in its own scope.
    fn exec_block(&mut self, stmts: &'a [Stmt]) -> R<'a, ()> {
        let locals = self.stack.len();
        for s in stmts {
            self.exec_stmt(s)?;
        }
        self.stack.truncate(locals);
        Ok(())
    }

    /// Runs a block whose last statement provides its value.
    fn eval_block(&mut self, stmts: &'a [Stmt]) -> R<'a> {
        let Some((last, init)) = stmts.split_last() else {
            return Ok(Value::Unit);
        };
        let locals = self.stack.len();
        for s in init {
            self.exec_stmt(s)?;
        }
        let v = match last {
            Stmt::Expr(e) => {
                self.charge(1, e.span)?;
                self.coverage.mark(e.span);
                self.eval(e)?
            }
            Stmt::If {
                branches,
                else_body: Some(eb),
                span,
            } => {
                self.charge(1, *span)?;
                self.coverage.mark(*span);
                let mut chosen = eb;
                for (cond, body) in branches {
                    if self.eval_bool(cond)? {
                        chosen = body;
                        break;
                    }
                }
                self.eval_block(chosen)?
            }
            other => {
                self.exec_stmt(other)?;
                Value::Unit
            }
        };
        self.stack.truncate(locals);
        Ok(v)
    }

    /// Runs one loop iteration; `false` means `break`.
    fn exec_iteration(&mut self, locals: usize, body: &'a [Stmt]) -> R<'a, bool> {
        let flow = self.exec_block(body);
        match flow {
            Ok(()) => {
                self.stack.truncate(locals);
                Ok(true)
            }
            Err(Ctl::Continue) => {
                self.stack.truncate(locals);
                Ok(true)
            }
            Err(Ctl::Break) => {
                self.stack.truncate(locals);
                Ok(false)
            }
            Err(other) => Err(other),
        }
    }

    fn exec_stmt(&mut self, stmt: &'a Stmt) -> R<'a, ()> {
        let span = stmt.span();
        self.charge(1, span)?;
        self.coverage.mark(span);
        match stmt {
            Stmt::Comment(_) => Ok(()),
            Stmt::Let { name, value, .. } => {
                let v = self.eval(value)?;
                self.stack.push((name, v));
                Ok(())
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let rhs = self.eval(value)?;
                let mut steps = Vec::new();
                let root = self.resolve_place(target, &mut steps)?;
                let Some(bin) = op.bin_op() else {
                    *self.place_mut(root, &steps)? = rhs;
                    return self.check_around(root, &steps, span);
                };
                if let (BinOp::Add, Value::Str(tail)) = (bin, &rhs) {
                    self.charge(tail.len() as u64 / 16, span)?;
                    if let Value::Str(s) = self.place_mut(root, &steps)? {
                        Rc::make_mut(s).push_str(tail);
                    }
                    return self.check_around(root, &steps, span);
                }
                let cur = self.place_mut(root, &steps)?.clone();
                let next = self.eval_bin(bin, cur, rhs, span)?;
                *self.place_mut(root, &steps)? = next;
                self.check_around(root, &steps, span)
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    if self.eval_bool(cond)? {
                        return self.exec_block(body);
                    }
                }
                match else_body {
                    Some(eb) => self.exec_block(eb),
                    None => Ok(()),
                }
            }
            Stmt::While { cond, body, .. } => {
                let locals = self.stack.len();
                while self.eval_bool(cond)? {
                    self.charge(1, span)?;
                    if !self.exec_iteration(locals, body)? {
                        break;
                    }
                }
                Ok(())
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                body,
                ..
            } => {
                let first = self.eval_int(start)?;
                let end = self.eval_int(end)?;
                let locals = self.stack.len();
                let mut next = Some(first).filter(|i| if *inclusive { *i <= end } else { *i < end });
                while let Some(i) = next {
                    self.charge(1, span)?;
                    self.stack.push((var, Value::Int(i)));
                    if !self.exec_iteration(locals, body)? {
                        break;
                    }
                    next = i
                        .checked_add(1)
                        .filter(|i| if *inclusive { *i <= end } else { *i < end });
                }
                Ok(())
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                let items = self.eval_list(iter)?;
                let locals = self.stack.len();
                for item in items.iter() {
                    self.charge(1, span)?;
                    self.stack.push((var, item.clone()));
                    if !self.exec_iteration(locals, body)? {
                        break;
                    }
                }
                Ok(())
            }
            Stmt::Return { value, .. } => {
                let v = match value {
                    Some(e) => self.eval(e)?,
                    None => Value::Unit,
                };
                Err(Ctl::Return(v))
            }
            Stmt::Assert { cond, message, .. } => self.exec_assert(cond, message.as_ref(), span),
            Stmt::Break(_) => Err(Ctl::Break),
            Stmt::Continue(_) => Err(Ctl::Continue),
            Stmt::Expr(Expr {
                kind: ExprKind::Match { scrutinee, arms },
                ..
            }) => {
                let v = self.eval(scrutinee)?;
                let locals = self.stack.len();
                let body = self.select_arm(arms, &v)?;
                self.exec_block(body)?;
                self.stack.truncate(locals);
                Ok(())
            }
            Stmt::Expr(e) => self.eval(e).map(|_| ()),
        }
    }

    fn exec_assert(&mut self, cond: &'a Expr, message: Option<&'a Expr>, span: Span) -> R<'a, ()> {
        // Comparisons evaluate each side once and report both values.
        let mut sides = String::new();
        let ok = match &cond.kind {
            ExprKind::Binary { op, lhs, rhs } if !matches!(op, BinOp::And | BinOp::Or) => {
                let l = self.eval(lhs)?;
                let r = self.eval(rhs)?;
                let v = self.eval_bin(*op, l.clone(), r.clone(), cond.span)?;
                sides = format!(
                    "\n  left:  {}\n  right: {}",
                    clip(l.debug_repr(), 400),
                    clip(r.debug_repr(), 400)
                );
                v == Value::Bool(true)
            }
            _ => self.eval_bool(cond)?,
        };
        if ok {
            return Ok(());
        }
        let note = match message {
            Some(m) => format!("{}: ", self.eval(m)?.display()),
            None => String::new(),
        };
        let vars = self.explain_vars(cond);
        Err(self.trap(
            "T_ASSERT",
            format!(
                "assertion failed: {note}`{}` is false{vars}{sides}",
                format_expr_flat(cond)
            ),
            span,
        ))
    }

    /// Finds the first matching arm and binds its variables.
    fn select_arm(&mut self, arms: &'a [MatchArm], v: &Value<'a>) -> R<'a, &'a [Stmt]> {
        let locals = self.stack.len();
        for arm in arms {
            if self.matches(&arm.pattern, v) {
                match &arm.guard {
                    Some(g) if !self.eval_bool(g)? => {}
                    _ => return Ok(&arm.body),
                }
            }
            self.stack.truncate(locals);
        }
        unreachable!("checker guarantees exhaustive matches")
    }

    /// Tests a pattern, pushing its variables on the way (also when it fails in the end).
    fn matches(&mut self, p: &'a Pattern, v: &Value<'a>) -> bool {
        match (p, v) {
            (Pattern::Wildcard(_), _) | (Pattern::NoneLit(_), Value::Option(None)) => true,
            (Pattern::Bind(n, _), v) => {
                self.stack.push((n, v.clone()));
                true
            }
            (Pattern::IntLit(a, _), Value::Int(b)) => a == b,
            (Pattern::BoolLit(a, _), Value::Bool(b)) => a == b,
            (Pattern::StrLit(a, _), Value::Str(b)) => *a == **b,
            (Pattern::Some(p, _), Value::Option(Some(x)))
            | (Pattern::Ok(p, _), Value::Result(Ok(x)))
            | (Pattern::Err(p, _), Value::Result(Err(x))) => self.matches(p, x),
            (Pattern::EnumVariant { variant, args, .. }, Value::Enum(e)) => {
                variant == e.variant && args.iter().zip(&e.payload).all(|(p, x)| self.matches(p, x))
            }
            (Pattern::Or(ps, _), v) => ps.iter().any(|p| self.matches(p, v)),
            _ => false,
        }
    }

    // ---- Expressions ----

    fn eval_bool(&mut self, e: &'a Expr) -> R<'a, bool> {
        match self.eval(e)? {
            Value::Bool(b) => Ok(b),
            other => unreachable!("checked Bool, got {}", other.display()),
        }
    }

    fn eval_int(&mut self, e: &'a Expr) -> R<'a, i64> {
        match self.eval(e)? {
            Value::Int(i) => Ok(i),
            other => unreachable!("checked Int, got {}", other.display()),
        }
    }

    fn eval_list(&mut self, e: &'a Expr) -> R<'a, Rc<Vec<Value<'a>>>> {
        match self.eval(e)? {
            Value::List(xs) => Ok(xs),
            other => unreachable!("checked List, got {}", other.display()),
        }
    }

    fn eval(&mut self, expr: &'a Expr) -> R<'a> {
        Ok(match &expr.kind {
            ExprKind::UnitLit => Value::Unit,
            ExprKind::IntLit(n) => Value::Int(*n),
            ExprKind::FloatLit(f) => Value::Float(*f),
            ExprKind::BoolLit(b) => Value::Bool(*b),
            ExprKind::StrLit(s) => Value::str(s.as_str()),
            ExprKind::NoneLit => Value::Option(None),
            ExprKind::Ident(name) => match self.lookup(name) {
                Some(v) => v.clone(),
                None => return self.eval_const(name),
            },
            ExprKind::OkWrap(e) => Value::ok(self.eval(e)?),
            ExprKind::ErrWrap(e) => Value::err(self.eval(e)?),
            ExprKind::SomeWrap(e) => Value::some(self.eval(e)?),
            ExprKind::Unary { op, expr: sub } => match (op, self.eval(sub)?) {
                (UnaryOp::Neg, Value::Int(i)) => match i.checked_neg() {
                    Some(n) => Value::Int(n),
                    None => return Err(self.overflow("-", 0, i, expr.span)),
                },
                (UnaryOp::Neg, Value::Float(f)) => Value::Float(-f),
                (UnaryOp::Not, Value::Bool(b)) => Value::Bool(!b),
                (_, v) => unreachable!("checked unary operand, got {}", v.display()),
            },
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Value::Bool(self.eval_bool(lhs)? && self.eval_bool(rhs)?),
                BinOp::Or => Value::Bool(self.eval_bool(lhs)? || self.eval_bool(rhs)?),
                _ => {
                    let l = self.eval(lhs)?;
                    let r = self.eval(rhs)?;
                    return self.eval_bin(*op, l, r, expr.span);
                }
            },
            ExprKind::Try(inner) => match self.eval(inner)? {
                Value::Result(Ok(v)) | Value::Option(Some(v)) => unwrap_rc(v),
                // `?` in a test has nobody to return to: the test fails.
                fail if self.depth == 0 => {
                    return Err(self.trap(
                        "T_ASSERT",
                        format!("`{}` is `{}`", format_expr_flat(inner), clip(fail.debug_repr(), 400)),
                        expr.span,
                    ))
                }
                fail => return Err(Ctl::Return(fail)),
            },
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(name) = &base.kind {
                    if self.lookup(name).is_none() {
                        if let Some(e) = self.enums.get(name.as_str()) {
                            return Ok(Value::Enum(Rc::new(EnumVal {
                                name: &e.name,
                                variant: field,
                                payload: Vec::new(),
                            })));
                        }
                    }
                }
                match self.eval(base)? {
                    Value::Struct(s) => s
                        .fields
                        .iter()
                        .find(|(n, _)| n == field)
                        .map(|(_, v)| v.clone())
                        .expect("checked field"),
                    v => unreachable!("checked record, got {}", v.display()),
                }
            }
            ExprKind::Index { base, index } => {
                let xs = self.eval_list(base)?;
                let i = self.eval_int(index)?;
                match usize::try_from(i).ok().and_then(|i| xs.get(i)) {
                    Some(v) => v.clone(),
                    None => return Err(self.index_error(i, xs.len(), expr.span)),
                }
            }
            ExprKind::Call { callee, args } => {
                let refs: Vec<&'a CallArg> = args.iter().collect();
                return self.eval_call(callee, &refs, None, expr.span);
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let branch = if self.eval_bool(cond)? { then_expr } else { else_expr };
                self.coverage.mark(branch.span);
                return self.eval(branch);
            }
            ExprKind::Match { scrutinee, arms } => {
                let v = self.eval(scrutinee)?;
                let locals = self.stack.len();
                let body = self.select_arm(arms, &v)?;
                let out = self.eval_block(body)?;
                self.stack.truncate(locals);
                out
            }
            ExprKind::Pipe { lhs, stage } => return self.eval_pipe(lhs, stage, expr.span),
            _ => return self.eval_aggregate(expr),
        })
    }

    /// Literals and constructors with many parts (kept apart so `eval`'s stack frame stays small).
    #[inline(never)]
    fn eval_aggregate(&mut self, expr: &'a Expr) -> R<'a> {
        Ok(match &expr.kind {
            ExprKind::InterpStr(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        InterpPart::Literal(lit) => out.push_str(lit),
                        InterpPart::Expr(sub) => out.push_str(&self.eval(sub)?.display()),
                    }
                }
                self.charge(out.len() as u64 / 16, expr.span)?;
                Value::str(out)
            }
            ExprKind::ListLit(elems) => {
                let mut out = Vec::with_capacity(elems.len());
                for e in elems {
                    out.push(self.eval(e)?);
                }
                Value::list(out)
            }
            ExprKind::MapLit(entries) => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let k = MapKey::from_val(self.eval(k)?);
                    map.insert(k, self.eval(v)?);
                }
                Value::Map(Rc::new(map))
            }
            ExprKind::StructInit { type_name, fields } => {
                let mut vals = Vec::with_capacity(fields.len());
                for (n, e) in fields {
                    vals.push((n.as_str(), self.eval(e)?));
                }
                if let Some(decl) = self.types.get(type_name.as_str()) {
                    vals.sort_by_key(|(n, _)| decl.fields.iter().position(|f| f.name == *n));
                }
                let s = Rc::new(StructVal {
                    name: type_name,
                    fields: vals,
                });
                self.check_invariant(&s, expr.span)?;
                Value::Struct(s)
            }
            ExprKind::WithUpdate { base, updates } => {
                let mut v = self.eval(base)?;
                for (n, e) in updates {
                    let x = self.eval(e)?;
                    if let Value::Struct(s) = &mut v {
                        let slot = Rc::make_mut(s).fields.iter_mut().find(|(f, _)| f == n);
                        slot.expect("checked field").1 = x;
                    }
                }
                if let Value::Struct(s) = &v {
                    self.check_invariant(s, expr.span)?;
                }
                v
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => {
                let mut payload = Vec::with_capacity(args.len());
                for (_, e) in args {
                    payload.push(self.eval(e)?);
                }
                Value::Enum(Rc::new(EnumVal {
                    name: enum_name,
                    variant,
                    payload,
                }))
            }
            _ => unreachable!("handled by `eval`"),
        })
    }

    #[inline(never)]
    fn eval_const(&mut self, name: &str) -> R<'a> {
        if let Some(v) = self.consts.get(name) {
            return Ok(v.clone());
        }
        let decl = *self.const_decls.get(name).expect("checked constant");
        // Constants are evaluated on first use, in a frame of their own.
        let saved_base = std::mem::replace(&mut self.base, self.stack.len());
        let saved_block = std::mem::replace(&mut self.block, format!("const:{name}"));
        let v = self.eval(&decl.value);
        self.stack.truncate(self.base);
        self.base = saved_base;
        self.block = saved_block;
        let v = v?;
        self.consts.insert(&decl.name, v.clone());
        Ok(v)
    }

    fn eval_bin(&self, op: BinOp, l: Value<'a>, r: Value<'a>, span: Span) -> R<'a> {
        use BinOp::*;
        if let (Value::Int(a), Value::Int(b)) = (&l, &r) {
            let (a, b) = (*a, *b);
            let arith = match op {
                Add => a.checked_add(b),
                Sub => a.checked_sub(b),
                Mul => a.checked_mul(b),
                Div | Mod if b == 0 => {
                    return Err(self.trap_hint(
                        "T_DIV_ZERO",
                        format!("division by zero: {a} {} 0", op.as_str()),
                        span,
                        Some("Handle a zero divisor first (`if`), or declare `require divisor != 0`".to_string()),
                    ))
                }
                Div => a.checked_div(b),
                Mod => a.checked_rem(b),
                Eq => return Ok(Value::Bool(a == b)),
                Ne => return Ok(Value::Bool(a != b)),
                Lt => return Ok(Value::Bool(a < b)),
                Le => return Ok(Value::Bool(a <= b)),
                Gt => return Ok(Value::Bool(a > b)),
                Ge => return Ok(Value::Bool(a >= b)),
                And | Or => unreachable!("short-circuited"),
            };
            return match arith {
                Some(n) => Ok(Value::Int(n)),
                None => Err(self.overflow(op.as_str(), a, b, span)),
            };
        }
        Ok(match (op, &l, &r) {
            (Eq, a, b) => Value::Bool(a == b),
            (Ne, a, b) => Value::Bool(a != b),
            (_, Value::Float(a), Value::Float(b)) => match op {
                Add => Value::Float(a + b),
                Sub => Value::Float(a - b),
                Mul => Value::Float(a * b),
                Div => Value::Float(a / b),
                Lt => Value::Bool(a < b),
                Le => Value::Bool(a <= b),
                Gt => Value::Bool(a > b),
                Ge => Value::Bool(a >= b),
                _ => unreachable!("checked float operator"),
            },
            (_, Value::Str(a), Value::Str(b)) => match op {
                Add => Value::str(format!("{a}{b}")),
                Lt => Value::Bool(a < b),
                Le => Value::Bool(a <= b),
                Gt => Value::Bool(a > b),
                Ge => Value::Bool(a >= b),
                _ => unreachable!("checked text operator"),
            },
            _ => unreachable!("checked operands for `{}`", op.as_str()),
        })
    }

    /// Evaluates a lambda body with its parameters bound.
    fn apply(&mut self, params: &[(&'a str, Value<'a>)], body: &'a Expr) -> R<'a> {
        self.charge(1, body.span)?;
        let locals = self.stack.len();
        self.stack.extend(params.iter().cloned());
        let v = self.eval(body)?;
        self.stack.truncate(locals);
        Ok(v)
    }

    #[inline(never)]
    fn eval_pipe(&mut self, lhs: &'a Expr, stage: &'a PipeStage, span: Span) -> R<'a> {
        if let PipeStage::Call { callee, extra_args } = stage {
            let first = self.eval(lhs)?;
            let refs: Vec<&'a CallArg> = extra_args.iter().collect();
            return self.eval_call(callee, &refs, Some(first), span);
        }
        let items = self.eval_list(lhs)?;
        let yes = Value::Bool(true);
        Ok(match stage {
            PipeStage::Filter { param, body } => {
                let mut out = Vec::new();
                for x in items.iter() {
                    if self.apply(&[(param, x.clone())], body)? == yes {
                        out.push(x.clone());
                    }
                }
                Value::list(out)
            }
            PipeStage::Map { param, body } => {
                let mut out = Vec::with_capacity(items.len());
                for x in items.iter() {
                    out.push(self.apply(&[(param, x.clone())], body)?);
                }
                Value::list(out)
            }
            PipeStage::Fold {
                init,
                acc_param,
                item_param,
                body,
            } => {
                let mut acc = self.eval(init)?;
                for x in items.iter() {
                    acc = self.apply(&[(acc_param, acc), (item_param, x.clone())], body)?;
                }
                acc
            }
            PipeStage::Any { param, body } => {
                for x in items.iter() {
                    if self.apply(&[(param, x.clone())], body)? == yes {
                        return Ok(yes);
                    }
                }
                Value::Bool(false)
            }
            PipeStage::All { param, body } => {
                for x in items.iter() {
                    if self.apply(&[(param, x.clone())], body)? != yes {
                        return Ok(Value::Bool(false));
                    }
                }
                yes
            }
            PipeStage::Find { param, body } => {
                for x in items.iter() {
                    if self.apply(&[(param, x.clone())], body)? == yes {
                        return Ok(Value::some(x.clone()));
                    }
                }
                Value::Option(None)
            }
            PipeStage::SortBy { param, body } => {
                let mut keyed = Vec::with_capacity(items.len());
                for x in items.iter() {
                    keyed.push((self.apply(&[(param, x.clone())], body)?, x.clone()));
                }
                keyed.sort_by(|(a, _), (b, _)| cmp_values(a, b));
                Value::list(keyed.into_iter().map(|(_, x)| x).collect())
            }
            PipeStage::Call { .. } => unreachable!("handled above"),
        })
    }

    // ---- Built-ins ----

    #[inline(never)]
    fn eval_mutating_builtin(
        &mut self,
        name: &str,
        target: &'a CallArg,
        rest: &[&'a CallArg],
        span: Span,
    ) -> R<'a> {
        let mut steps = Vec::new();
        let root = self.resolve_place(&target.expr, &mut steps)?;
        let mut vals = Vec::with_capacity(rest.len());
        for a in rest {
            vals.push(self.eval(&a.expr)?);
        }
        let mut vals = vals.into_iter();
        let mut next = || vals.next().expect("checked arity");
        let slot = self.place_mut(root, &steps)?;
        let mut bad_index = None;
        let out = match (name, slot) {
            ("push", Value::List(xs)) => {
                Rc::make_mut(xs).push(next());
                Value::Unit
            }
            ("pop", Value::List(xs)) => Value::Option(Rc::make_mut(xs).pop().map(Rc::new)),
            ("insert", Value::List(xs)) => {
                let (i, v) = (as_int(&next()), next());
                if i < 0 || i as usize > xs.len() {
                    bad_index = Some((i, xs.len()));
                } else {
                    Rc::make_mut(xs).insert(i as usize, v);
                }
                Value::Unit
            }
            ("remove_at", Value::List(xs)) => {
                let i = as_int(&next());
                if i < 0 || i as usize >= xs.len() {
                    bad_index = Some((i, xs.len()));
                    Value::Unit
                } else {
                    Rc::make_mut(xs).remove(i as usize)
                }
            }
            ("map_set", Value::Map(m)) => {
                let k = MapKey::from_val(next());
                Rc::make_mut(m).insert(k, next());
                Value::Unit
            }
            ("map_remove", Value::Map(m)) => {
                let k = MapKey::from_val(next());
                Value::Option(Rc::make_mut(m).remove(&k).map(Rc::new))
            }
            (other, _) => unreachable!("unknown mutating built-in `{other}`"),
        };
        match bad_index {
            Some((i, len)) => Err(self.index_error(i, len, span)),
            None => {
                self.check_around(root, &steps, span)?;
                Ok(out)
            }
        }
    }

    fn write_out(&mut self, text: &str) {
        if self.world.is_some() {
            self.output.push_str(text);
        } else {
            // A closed pipe (`blocks run x | head`) is not the program's fault.
            let _ = std::io::stdout().write_all(text.as_bytes());
        }
    }

    #[inline(never)]
    fn eval_builtin(&mut self, name: &str, vals: Vec<Value<'a>>, span: Span) -> R<'a> {
        use Value::*;
        if let Some(cap) = crate::builtins::lookup(name).first().and_then(|b| b.capability()) {
            self.check_cap(cap, name, span)?;
        }
        Ok(match (name, vals.as_slice()) {
            // ---- Effects ----
            ("print", [v]) => {
                self.write_out(&v.display());
                Unit
            }
            ("println", [v]) => {
                self.write_out(&format!("{}\n", v.display()));
                Unit
            }
            ("eprintln", [v]) => {
                if self.world.is_some() {
                    self.write_out(&format!("{}\n", v.display()));
                } else {
                    let _ = writeln!(std::io::stderr(), "{}", v.display());
                }
                Unit
            }
            ("read_line", []) => {
                let line = match &mut self.world {
                    Some(w) => w.read_line(),
                    None => {
                        let _ = std::io::stdout().flush();
                        let mut line = String::new();
                        let n = std::io::stdin().lock().read_line(&mut line).unwrap_or(0);
                        (n > 0).then(|| line.trim_end_matches(['\n', '\r']).to_string())
                    }
                };
                Option(line.map(|l| Rc::new(Value::str(l))))
            }
            ("read_file", [Str(p)]) => {
                let text = match &mut self.world {
                    Some(w) => w.read_file(p),
                    None => fs::read_to_string(p.as_str()).map_err(|e| e.to_string()),
                };
                match text {
                    Ok(s) => Value::ok(Value::str(s)),
                    Err(e) => Value::err(Value::str(e)),
                }
            }
            ("file_exists", [Str(p)]) => Bool(match &mut self.world {
                Some(w) => w.file_exists(p),
                None => std::path::Path::new(p.as_str()).exists(),
            }),
            ("write_file" | "append_file", [Str(p), Str(t)]) => {
                let append = name == "append_file";
                let done = match &mut self.world {
                    Some(w) => w.write_file(p, t, append),
                    None if append => OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(p.as_str())
                        .and_then(|mut f| f.write_all(t.as_bytes()))
                        .map_err(|e| e.to_string()),
                    None => fs::write(p.as_str(), t.as_bytes()).map_err(|e| e.to_string()),
                };
                match done {
                    Ok(()) => Value::ok(Unit),
                    Err(e) => Value::err(Value::str(e)),
                }
            }
            ("env_get", [Str(k)]) => {
                // `std::env::var` panics on names that cannot exist, such as "" or "A=B".
                let valid = !k.is_empty() && !k.contains(['=', '\0']);
                let v = match &mut self.world {
                    Some(w) => w.env_get(k),
                    None if valid => std::env::var(k.as_str()).ok(),
                    None => None,
                };
                Option(v.map(|v| Rc::new(Value::str(v))))
            }
            ("args", []) => {
                let args = match &mut self.world {
                    Some(w) => w.args(),
                    None => self.config.cli_args.clone(),
                };
                Value::list(args.into_iter().map(Value::str).collect())
            }
            ("now_ms", []) => Int(match &mut self.world {
                Some(w) => w.now_ms(),
                None => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
            }),
            ("now_ns", []) => Int(match &mut self.world {
                Some(w) => w.now_ns(),
                None => self.start_instant.elapsed().as_nanos() as i64,
            }),
            ("rand_int", [Int(lo), Int(hi)]) => {
                if lo > hi {
                    return Err(self.trap(
                        "T_RANGE",
                        format!("rand_int: min {lo} is greater than max {hi}"),
                        span,
                    ));
                }
                let width = (*hi as i128 - *lo as i128 + 1) as u128;
                Int((*lo as i128 + (self.next_rand() as u128 % width) as i128) as i64)
            }

            // ---- Testing ----
            ("printed", []) => {
                let from = std::mem::replace(&mut self.printed_upto, self.output.len());
                Value::str(&self.output[from..])
            }
            ("given_args" | "given_env" | "given_stdin" | "given_time", _) => {
                let text = |v: &Value| match v {
                    Str(s) => s.to_string(),
                    v => v.display(),
                };
                if let Some(w) = &mut self.world {
                    match (name, vals.as_slice()) {
                        ("given_args", [List(xs)]) => w.set_args(xs.iter().map(text).collect()),
                        ("given_env", [k, v]) => w.set_env(&text(k), &text(v)),
                        ("given_time", [Int(ms)]) => w.set_time(*ms),
                        (_, [t]) => w.set_stdin(&text(t)),
                        _ => {}
                    }
                }
                Unit
            }
            ("assert_eq", [a, b]) => {
                if a != b {
                    return Err(self.trap(
                        "T_ASSERT",
                        format!(
                            "assert_eq failed:\n  actual:   {}\n  expected: {}",
                            clip(a.debug_repr(), 400),
                            clip(b.debug_repr(), 400)
                        ),
                        span,
                    ));
                }
                Unit
            }

            // ---- Math & conversions ----
            ("abs", [Int(i)]) => match i.checked_abs() {
                Some(n) => Int(n),
                None => return Err(self.overflow("-", 0, *i, span)),
            },
            ("abs", [Float(f)]) => Float(f.abs()),
            ("min", [Int(a), Int(b)]) => Int(*a.min(b)),
            ("min", [Float(a), Float(b)]) => Float(a.min(*b)),
            ("max", [Int(a), Int(b)]) => Int(*a.max(b)),
            ("max", [Float(a), Float(b)]) => Float(a.max(*b)),
            ("clamp", [Int(x), Int(lo), Int(hi)]) => Int((*x).max(*lo).min(*hi)),
            ("clamp", [Float(x), Float(lo), Float(hi)]) => Float(x.max(*lo).min(*hi)),
            ("pow", [Int(b), Int(e)]) => {
                if *e < 0 {
                    return Err(self.trap_hint(
                        "T_RANGE",
                        format!("pow: negative exponent {e} for an `Int` base"),
                        span,
                        Some("Use `pow(to_float(base), to_float(exponent))` for fractions".to_string()),
                    ));
                }
                match int_pow(*b, *e) {
                    Some(n) => Int(n),
                    None => return Err(self.overflow("to the power of", *b, *e, span)),
                }
            }
            ("pow", [Float(a), Float(b)]) => Float(a.powf(*b)),
            ("sqrt", [Float(f)]) => Float(f.sqrt()),
            ("floor", [Float(f)]) => Float(f.floor()),
            ("ceil", [Float(f)]) => Float(f.ceil()),
            ("round", [Float(f)]) => Float(f.round()),
            ("to_float", [Int(i)]) => Float(*i as f64),
            ("to_float", [Float(f)]) => Float(*f),
            ("to_int", [Float(f)]) => {
                if !(*f >= -9.223372036854775808e18 && *f < 9.223372036854775808e18) {
                    return Err(self.trap("T_RANGE", format!("to_int: {f:?} does not fit in `Int`"), span));
                }
                Int(*f as i64)
            }
            ("to_int", [Int(i)]) => Int(*i),
            ("to_int", [Bool(b)]) => Int(i64::from(*b)),
            ("to_str", [v]) => Value::str(v.display()),
            ("parse_int", [Str(s)]) => match s.trim().parse::<i64>() {
                Ok(n) => Value::ok(Int(n)),
                Err(_) => Value::err(Value::str(format!("cannot parse {} as Int", quote_str(s)))),
            },
            ("parse_float", [Str(s)]) => match s.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => Value::ok(Float(n)),
                _ => Value::err(Value::str(format!("cannot parse {} as Float", quote_str(s)))),
            },

            // ---- Text ----
            ("len" | "count", [Str(s)]) => Int(s.chars().count() as i64),
            ("is_empty", [Str(s)]) => Bool(s.is_empty()),
            ("trim", [Str(s)]) => Value::str(s.trim()),
            ("upper", [Str(s)]) => Value::str(s.to_uppercase()),
            ("lower", [Str(s)]) => Value::str(s.to_lowercase()),
            ("contains", [Str(s), Str(p)]) => Bool(s.contains(p.as_str())),
            ("starts_with", [Str(s), Str(p)]) => Bool(s.starts_with(p.as_str())),
            ("ends_with", [Str(s), Str(p)]) => Bool(s.ends_with(p.as_str())),
            ("index_of", [Str(s), Str(p)]) => Option(
                s.find(p.as_str())
                    .map(|b| Rc::new(Int(s[..b].chars().count() as i64))),
            ),
            ("replace", [Str(s), Str(a), Str(b)]) => Value::str(s.replace(a.as_str(), b)),
            ("split", [Str(s), Str(sep)]) if sep.is_empty() => {
                Value::list(s.chars().map(|c| Value::str(c)).collect())
            }
            ("split", [Str(s), Str(sep)]) => Value::list(s.split(sep.as_str()).map(Value::str).collect()),
            ("lines", [Str(s)]) => Value::list(s.lines().map(Value::str).collect()),
            ("chars", [Str(s)]) => Value::list(s.chars().map(|c| Value::str(c)).collect()),
            ("join", [List(xs), Str(sep)]) => {
                let parts: Vec<String> = xs.iter().map(|v| v.display()).collect();
                Value::str(parts.join(sep))
            }
            ("slice" | "slice_str", [Str(s), Int(a), Int(b)]) => {
                let (lo, hi) = slice_bounds(*a, *b, s.chars().count());
                Value::str(s.chars().skip(lo).take(hi - lo).collect::<String>())
            }
            ("char_at", [Str(s), Int(i)]) => Option(
                usize::try_from(*i)
                    .ok()
                    .and_then(|i| s.chars().nth(i))
                    .map(|c| Rc::new(Value::str(c))),
            ),
            ("char_code", [Str(s)]) => Option(s.chars().next().map(|c| Rc::new(Int(c as i64)))),
            ("char_from", [Int(i)]) => Option(
                u32::try_from(*i)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| Rc::new(Value::str(c))),
            ),

            // ---- Lists ----
            ("len" | "count", [List(xs)]) => Int(xs.len() as i64),
            ("is_empty", [List(xs)]) => Bool(xs.is_empty()),
            ("get", [List(xs), Int(i)]) => Option(
                usize::try_from(*i)
                    .ok()
                    .and_then(|i| xs.get(i))
                    .map(|v| Rc::new(v.clone())),
            ),
            ("contains", [List(xs), v]) => Bool(xs.contains(v)),
            ("index_of", [List(xs), v]) => {
                Option(xs.iter().position(|x| x == v).map(|i| Rc::new(Int(i as i64))))
            }
            ("slice", [List(xs), Int(a), Int(b)]) => {
                let (lo, hi) = slice_bounds(*a, *b, xs.len());
                Value::list(xs[lo..hi].to_vec())
            }
            ("concat", [List(a), List(b)]) => {
                self.charge(b.len() as u64 / 16, span)?;
                let mut out = Vec::with_capacity(a.len() + b.len());
                out.extend(a.iter().cloned());
                out.extend(b.iter().cloned());
                Value::list(out)
            }
            ("range", [Int(a), Int(b)]) => {
                let n = (*b as i128 - *a as i128).max(0);
                self.check_len("range", n, span)?;
                Value::list((*a..*b).map(Int).collect())
            }
            ("repeat", [v, Int(n)]) => {
                self.check_len("repeat", *n as i128, span)?;
                Value::list(vec![v.clone(); (*n).max(0) as usize])
            }
            ("sum", [List(xs)]) => {
                // The element type of an empty list is only known statically.
                if self.checked.ty_at(span) == Some(&Ty::Float) {
                    Float(xs.iter().fold(0.0, |a, x| match x {
                        Float(f) => a + f,
                        _ => a,
                    }))
                } else {
                    let mut total = Int(0);
                    for x in xs.iter() {
                        total = self.eval_bin(BinOp::Add, total, x.clone(), span)?;
                    }
                    total
                }
            }
            ("sort", [List(xs)]) => {
                let mut out = xs.to_vec();
                out.sort_by(cmp_values);
                Value::list(out)
            }
            ("reverse", [List(xs)]) => Value::list(xs.iter().rev().cloned().collect()),

            // ---- Maps ----
            ("len" | "count", [Map(m)]) => Int(m.len() as i64),
            ("is_empty", [Map(m)]) => Bool(m.is_empty()),
            ("map_get", [Map(m), k]) => {
                Option(m.get(&MapKey::from_val(k.clone())).map(|v| Rc::new(v.clone())))
            }
            ("map_has", [Map(m), k]) => Bool(m.contains_key(&MapKey::from_val(k.clone()))),
            ("map_keys", [Map(m)]) => Value::list(m.keys().map(|k| k.to_val()).collect()),
            ("map_values", [Map(m)]) => Value::list(m.values().cloned().collect()),

            // ---- Optional & fallible values ----
            ("is_some", [Option(o)]) => Bool(o.is_some()),
            ("is_none", [Option(o)]) => Bool(o.is_none()),
            ("is_ok", [Result(r)]) => Bool(r.is_ok()),
            ("is_err", [Result(r)]) => Bool(r.is_err()),
            ("unwrap_or", [Option(Some(v)), _]) | ("unwrap_or", [Result(Ok(v)), _]) => (**v).clone(),
            ("unwrap_or", [_, fallback]) => fallback.clone(),
            (other, _) => unreachable!("built-in `{other}` is declared but not implemented"),
        })
    }

    fn check_len(&mut self, op: &str, n: i128, span: Span) -> R<'a, ()> {
        if n > MAX_LIST_LEN as i128 {
            return Err(self.trap(
                "T_LIMIT",
                format!("{op}: a list of {n} elements exceeds the limit of {MAX_LIST_LEN}"),
                span,
            ));
        }
        self.charge(n.max(0) as u64 / 4, span)
    }

    fn next_rand(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
}

fn unwrap_rc<'a>(v: Rc<Value<'a>>) -> Value<'a> {
    Rc::try_unwrap(v).unwrap_or_else(|rc| (*rc).clone())
}

fn as_int(v: &Value) -> i64 {
    match v {
        Value::Int(i) => *i,
        other => unreachable!("checked Int, got {}", other.display()),
    }
}

/// `start..end` clamped to `0..=len`; never inverted.
fn slice_bounds(start: i64, end: i64, len: usize) -> (usize, usize) {
    let clamp = |i: i64| (i.max(0) as u64).min(len as u64) as usize;
    let (lo, hi) = (clamp(start), clamp(end));
    (lo, hi.max(lo))
}

fn int_pow(base: i64, exp: i64) -> Option<i64> {
    match base {
        0 | 1 => Some(if exp == 0 { 1 } else { base }),
        -1 => Some(if exp % 2 == 0 { 1 } else { -1 }),
        _ => u32::try_from(exp).ok().and_then(|e| base.checked_pow(e)),
    }
}

/// Ascending order of `Int`, `Float` (IEEE total order), `Str` and `Bool` values.
fn cmp_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => x.total_cmp(y),
        (Value::Str(x), Value::Str(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => std::cmp::Ordering::Equal,
    }
}
