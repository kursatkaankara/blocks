use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::ast::*;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MapKey {
    Int(i64),
    Bool(bool),
    Str(String),
}

impl MapKey {
    fn from_val(v: &Value) -> Result<Self, String> {
        match v {
            Value::Int(i) => Ok(MapKey::Int(*i)),
            Value::Bool(b) => Ok(MapKey::Bool(*b)),
            Value::Str(s) => Ok(MapKey::Str(s.clone())),
            other => Err(format!("invalid Map key: {}", other.display())),
        }
    }

    fn to_val(&self) -> Value {
        match self {
            MapKey::Int(i) => Value::Int(*i),
            MapKey::Bool(b) => Value::Bool(*b),
            MapKey::Str(s) => Value::Str(s.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    List(Vec<Value>),
    Map(BTreeMap<MapKey, Value>),
    Option(Option<Box<Value>>),
    Result(Result<Box<Value>, Box<Value>>),
    Struct {
        type_name: String,
        fields: BTreeMap<String, Value>,
    },
    Enum {
        enum_name: String,
        variant: String,
        payload: Vec<Value>,
    },
}

impl Value {
    pub fn display(&self) -> String {
        match self {
            Value::Unit => "()".to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format!("{f}"),
            Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Value::Str(s) => s.clone(),
            Value::List(xs) => {
                let inner: Vec<String> = xs.iter().map(|v| v.debug_repr()).collect();
                format!("[{}]", inner.join(", "))
            }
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
            Value::Struct { type_name, fields } => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.debug_repr()))
                    .collect();
                format!("{type_name}({})", fs.join(", "))
            }
            Value::Enum {
                enum_name,
                variant,
                payload,
            } => {
                if payload.is_empty() {
                    format!("{enum_name}.{variant}")
                } else {
                    let ps: Vec<String> = payload.iter().map(|v| v.debug_repr()).collect();
                    format!("{enum_name}.{variant}({})", ps.join(", "))
                }
            }
        }
    }

    pub fn debug_repr(&self) -> String {
        match self {
            Value::Str(s) => format!("\"{s}\""),
            other => other.display(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VmConfig {
    pub capture_output: bool,
    pub denied_caps: BTreeSet<Capability>,
    pub cli_args: Vec<String>,
}

impl Default for VmConfig {
    fn default() -> Self {
        Self {
            capture_output: false,
            denied_caps: BTreeSet::new(),
            cli_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    pub duration_us: u128,
    pub error: Option<String>,
    pub output: String,
}

enum Flow {
    Next(Value),
    Return(Value),
    Break,
    Continue,
    Trap(String),
}

pub struct Interpreter<'a> {
    fns: HashMap<String, &'a FnDecl>,
    enums: HashMap<String, &'a EnumDecl>,
    consts: HashMap<String, Value>,
    config: VmConfig,
    pub stdout_buf: String,
    rng_state: u64,
    start_instant: Instant,
}

impl<'a> Interpreter<'a> {
    pub fn new(prog: &'a Program, config: VmConfig) -> Result<Self, String> {
        let mut fns = HashMap::new();
        let mut enums = HashMap::new();
        for item in &prog.items {
            match item {
                Item::Fn(f) => {
                    fns.insert(f.name.clone(), f);
                }
                Item::Enum(e) => {
                    enums.insert(e.name.clone(), e);
                }
                _ => {}
            }
        }

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e3779b97f4a7c15)
            ^ 0x517cc1b727220a95;

        let mut vm = Self {
            fns,
            enums,
            consts: HashMap::new(),
            config,
            stdout_buf: String::new(),
            rng_state: if seed == 0 { 1 } else { seed },
            start_instant: Instant::now(),
        };

        let mut env = Vec::new();
        for item in &prog.items {
            if let Item::Const(c) = item {
                let val = vm.eval_expr(&c.value, &mut env)?;
                vm.consts.insert(c.name.clone(), val);
            }
        }
        Ok(vm)
    }

    pub fn run_main(&mut self) -> Result<Value, String> {
        let main_fn = self
            .fns
            .get("main")
            .copied()
            .ok_or_else(|| "no `fn main()` entry point found in module".to_string())?;
        let (ret, _) = self.call_user_fn(main_fn, Vec::new())?;
        if let Value::Result(Err(e)) = &ret {
            return Err(format!("`main` returned unhandled error: {}", e.display()));
        }
        Ok(ret)
    }

    pub fn run_tests(prog: &'a Program) -> Result<Vec<TestOutcome>, String> {
        let mut outcomes = Vec::new();
        for item in &prog.items {
            if let Item::Test(t) = item {
                let cfg = VmConfig {
                    capture_output: true,
                    ..VmConfig::default()
                };
                let mut vm = Interpreter::new(prog, cfg)?;
                let t0 = Instant::now();
                let mut env = vec![HashMap::new()];
                let flow = vm.exec_stmts(&t.body, &mut env);
                let elapsed = t0.elapsed().as_micros();
                match flow {
                    Flow::Next(_) | Flow::Return(_) => outcomes.push(TestOutcome {
                        name: t.name.clone(),
                        passed: true,
                        duration_us: elapsed,
                        error: None,
                        output: vm.stdout_buf,
                    }),
                    Flow::Trap(err) => outcomes.push(TestOutcome {
                        name: t.name.clone(),
                        passed: false,
                        duration_us: elapsed,
                        error: Some(err),
                        output: vm.stdout_buf,
                    }),
                    Flow::Break | Flow::Continue => outcomes.push(TestOutcome {
                        name: t.name.clone(),
                        passed: false,
                        duration_us: elapsed,
                        error: Some("unexpected loop control flow".to_string()),
                        output: vm.stdout_buf,
                    }),
                }
            }
        }
        Ok(outcomes)
    }

    fn check_runtime_cap(&self, cap: Capability, op: &str) -> Result<(), String> {
        if self.config.denied_caps.contains(&cap) {
            return Err(format!(
                "sandbox capability denied: `{op}` attempted to use `{}` which is blocked by runtime policy",
                cap.as_str()
            ));
        }
        Ok(())
    }

    fn lookup_var(env: &[HashMap<String, Value>], name: &str) -> Option<Value> {
        for scope in env.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn update_var(env: &mut [HashMap<String, Value>], name: &str, val: Value) -> Result<(), String> {
        for scope in env.iter_mut().rev() {
            if let Some(slot) = scope.get_mut(name) {
                *slot = val;
                return Ok(());
            }
        }
        Err(format!("undefined variable `{name}`"))
    }

    fn call_user_fn(
        &mut self,
        f: &'a FnDecl,
        args: Vec<Value>,
    ) -> Result<(Value, Vec<(usize, Value)>), String> {
        for cap in &f.capabilities {
            self.check_runtime_cap(*cap, &f.name)?;
        }

        let mut env: Vec<HashMap<String, Value>> = vec![HashMap::new()];
        for (i, param) in f.params.iter().enumerate() {
            env[0].insert(param.name.clone(), args[i].clone());
        }

        // Check `require` preconditions
        for req in &f.requires {
            let ok = match self.eval_expr(&req.cond, &mut env)? {
                Value::Bool(b) => b,
                _ => false,
            };
            if !ok {
                if let Some(else_expr) = &req.else_err {
                    let err_val = self.eval_expr(else_expr, &mut env)?;
                    if matches!(f.ret_ty, TypeExpr::Result(_, _)) {
                        let wb = self.collect_writebacks(f, &env);
                        return Ok((Value::Result(Err(Box::new(err_val))), wb));
                    } else {
                        return Err(format!(
                            "contract violation [require] in `fn:{}`: {}",
                            f.name,
                            err_val.display()
                        ));
                    }
                } else {
                    return Err(format!(
                        "contract violation [require] in `fn:{}` at line {}",
                        f.name, req.span.line
                    ));
                }
            }
        }

        let ret_val = match self.exec_stmts(&f.body, &mut env) {
            Flow::Next(v) => {
                if f.ret_ty == TypeExpr::Unit {
                    Value::Unit
                } else {
                    v
                }
            }
            Flow::Return(v) => v,
            Flow::Trap(e) => return Err(e),
            Flow::Break | Flow::Continue => {
                return Err("invalid loop control outside loop".to_string())
            }
        };

        // Check `ensure` postconditions
        if !f.ensures.is_empty() {
            let maybe_check_val = match (&f.ret_ty, &ret_val) {
                (TypeExpr::Result(_, _), Value::Result(Ok(inner))) => Some((**inner).clone()),
                (TypeExpr::Result(_, _), Value::Result(Err(_))) => None,
                _ => Some(ret_val.clone()),
            };
            if let Some(res_binding) = maybe_check_val {
                env.push(HashMap::new());
                env.last_mut()
                    .unwrap()
                    .insert("result".to_string(), res_binding);
                for ens in &f.ensures {
                    let ok = match self.eval_expr(&ens.cond, &mut env)? {
                        Value::Bool(b) => b,
                        _ => false,
                    };
                    if !ok {
                        return Err(format!(
                            "contract violation [ensure] in `fn:{}` at line {} (returned `{}`)",
                            f.name,
                            ens.span.line,
                            ret_val.display()
                        ));
                    }
                }
                env.pop();
            }
        }

        let writebacks = self.collect_writebacks(f, &env);
        Ok((ret_val, writebacks))
    }

    fn collect_writebacks(
        &self,
        f: &FnDecl,
        env: &[HashMap<String, Value>],
    ) -> Vec<(usize, Value)> {
        let mut out = Vec::new();
        for (idx, p) in f.params.iter().enumerate() {
            if p.is_inout {
                if let Some(v) = env[0].get(&p.name) {
                    out.push((idx, v.clone()));
                }
            }
        }
        out
    }

    fn exec_stmts(&mut self, stmts: &[Stmt], env: &mut Vec<HashMap<String, Value>>) -> Flow {
        let mut last = Value::Unit;
        for stmt in stmts {
            match self.exec_stmt(stmt, env) {
                Flow::Next(v) => last = v,
                other => return other,
            }
        }
        Flow::Next(last)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, env: &mut Vec<HashMap<String, Value>>) -> Flow {
        match stmt {
            Stmt::Let { name, value, .. } => match self.eval_expr_flow(value, env) {
                Flow::Next(v) => {
                    env.last_mut().unwrap().insert(name.clone(), v);
                    Flow::Next(Value::Unit)
                }
                other => other,
            },
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => {
                let rhs = match self.eval_expr_flow(value, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                match target {
                    AssignTarget::Var(vname) => {
                        let cur = match Self::lookup_var(env, vname) {
                            Some(v) => v,
                            None => return Flow::Trap(format!("undefined variable `{vname}`")),
                        };
                        let updated = match Self::apply_assign_op(*op, cur, rhs) {
                            Ok(v) => v,
                            Err(e) => return Flow::Trap(e),
                        };
                        if let Err(e) = Self::update_var(env, vname, updated) {
                            return Flow::Trap(e);
                        }
                    }
                    AssignTarget::Field { base, field } => {
                        let cur = match Self::lookup_var(env, base) {
                            Some(v) => v,
                            None => return Flow::Trap(format!("undefined variable `{base}`")),
                        };
                        if let Value::Struct {
                            type_name,
                            mut fields,
                        } = cur
                        {
                            let old_f = fields.get(field).cloned().unwrap_or(Value::Unit);
                            let new_f = match Self::apply_assign_op(*op, old_f, rhs) {
                                Ok(v) => v,
                                Err(e) => return Flow::Trap(e),
                            };
                            fields.insert(field.clone(), new_f);
                            let _ = Self::update_var(
                                env,
                                base,
                                Value::Struct { type_name, fields },
                            );
                        }
                    }
                    AssignTarget::Index { base, index } => {
                        let idx_val = match self.eval_expr_flow(index, env) {
                            Flow::Next(Value::Int(i)) => i,
                            Flow::Next(_) => return Flow::Trap("index must be Int".to_string()),
                            other => return other,
                        };
                        let cur = match Self::lookup_var(env, base) {
                            Some(v) => v,
                            None => return Flow::Trap(format!("undefined variable `{base}`")),
                        };
                        if let Value::List(mut xs) = cur {
                            if idx_val < 0 || (idx_val as usize) >= xs.len() {
                                return Flow::Trap(format!(
                                    "index out of bounds at line {}: index {idx_val}, len {}",
                                    span.line,
                                    xs.len()
                                ));
                            }
                            let i = idx_val as usize;
                            let new_elem = match Self::apply_assign_op(*op, xs[i].clone(), rhs) {
                                Ok(v) => v,
                                Err(e) => return Flow::Trap(e),
                            };
                            xs[i] = new_elem;
                            let _ = Self::update_var(env, base, Value::List(xs));
                        }
                    }
                }
                Flow::Next(Value::Unit)
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    let c = match self.eval_expr_flow(cond, env) {
                        Flow::Next(Value::Bool(b)) => b,
                        Flow::Next(_) => false,
                        other => return other,
                    };
                    if c {
                        env.push(HashMap::new());
                        let res = self.exec_stmts(body, env);
                        env.pop();
                        return res;
                    }
                }
                if let Some(eb) = else_body {
                    env.push(HashMap::new());
                    let res = self.exec_stmts(eb, env);
                    env.pop();
                    return res;
                }
                Flow::Next(Value::Unit)
            }
            Stmt::While { cond, body, .. } => {
                loop {
                    let c = match self.eval_expr_flow(cond, env) {
                        Flow::Next(Value::Bool(b)) => b,
                        Flow::Next(_) => false,
                        other => return other,
                    };
                    if !c {
                        break;
                    }
                    env.push(HashMap::new());
                    let flow = self.exec_stmts(body, env);
                    env.pop();
                    match flow {
                        Flow::Next(_) | Flow::Continue => continue,
                        Flow::Break => break,
                        Flow::Return(v) => return Flow::Return(v),
                        Flow::Trap(e) => return Flow::Trap(e),
                    }
                }
                Flow::Next(Value::Unit)
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                body,
                ..
            } => {
                let s = match self.eval_expr_flow(start, env) {
                    Flow::Next(Value::Int(i)) => i,
                    Flow::Next(_) => 0,
                    other => return other,
                };
                let e = match self.eval_expr_flow(end, env) {
                    Flow::Next(Value::Int(i)) => i,
                    Flow::Next(_) => 0,
                    other => return other,
                };
                let mut cur = s;
                loop {
                    let cont = if *inclusive { cur <= e } else { cur < e };
                    if !cont {
                        break;
                    }
                    env.push(HashMap::new());
                    env.last_mut().unwrap().insert(var.clone(), Value::Int(cur));
                    let flow = self.exec_stmts(body, env);
                    env.pop();
                    cur += 1;
                    match flow {
                        Flow::Next(_) | Flow::Continue => continue,
                        Flow::Break => break,
                        Flow::Return(v) => return Flow::Return(v),
                        Flow::Trap(err) => return Flow::Trap(err),
                    }
                }
                Flow::Next(Value::Unit)
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                let items = match self.eval_expr_flow(iter, env) {
                    Flow::Next(Value::List(xs)) => xs,
                    Flow::Next(_) => Vec::new(),
                    other => return other,
                };
                for item in items {
                    env.push(HashMap::new());
                    env.last_mut().unwrap().insert(var.clone(), item);
                    let flow = self.exec_stmts(body, env);
                    env.pop();
                    match flow {
                        Flow::Next(_) | Flow::Continue => continue,
                        Flow::Break => break,
                        Flow::Return(v) => return Flow::Return(v),
                        Flow::Trap(err) => return Flow::Trap(err),
                    }
                }
                Flow::Next(Value::Unit)
            }
            Stmt::Return { value, .. } => match value {
                Some(e) => match self.eval_expr_flow(e, env) {
                    Flow::Next(v) => Flow::Return(v),
                    other => other,
                },
                None => Flow::Return(Value::Unit),
            },
            Stmt::Assert {
                cond,
                message,
                span,
            } => {
                let ok = match self.eval_expr_flow(cond, env) {
                    Flow::Next(Value::Bool(b)) => b,
                    Flow::Next(_) => false,
                    other => return other,
                };
                if !ok {
                    let msg = if let Some(m) = message {
                        match self.eval_expr_flow(m, env) {
                            Flow::Next(v) => v.display(),
                            other => return other,
                        }
                    } else {
                        format!("assertion failed at line {}", span.line)
                    };
                    return Flow::Trap(msg);
                }
                Flow::Next(Value::Unit)
            }
            Stmt::Break(_) => Flow::Break,
            Stmt::Continue(_) => Flow::Continue,
            Stmt::Expr(e) => self.eval_expr_flow(e, env),
        }
    }

    fn apply_assign_op(op: AssignOp, lhs: Value, rhs: Value) -> Result<Value, String> {
        match op {
            AssignOp::Assign => Ok(rhs),
            AssignOp::AddAssign => Self::eval_bin(BinOp::Add, lhs, rhs),
            AssignOp::SubAssign => Self::eval_bin(BinOp::Sub, lhs, rhs),
            AssignOp::MulAssign => Self::eval_bin(BinOp::Mul, lhs, rhs),
            AssignOp::DivAssign => Self::eval_bin(BinOp::Div, lhs, rhs),
        }
    }

    fn eval_expr(&mut self, expr: &Expr, env: &mut Vec<HashMap<String, Value>>) -> Result<Value, String> {
        match self.eval_expr_flow(expr, env) {
            Flow::Next(v) | Flow::Return(v) => Ok(v),
            Flow::Trap(e) => Err(e),
            Flow::Break | Flow::Continue => Err("unexpected break/continue in expression".to_string()),
        }
    }

    fn eval_expr_flow(&mut self, expr: &Expr, env: &mut Vec<HashMap<String, Value>>) -> Flow {
        match &expr.kind {
            ExprKind::UnitLit => Flow::Next(Value::Unit),
            ExprKind::IntLit(n) => Flow::Next(Value::Int(*n)),
            ExprKind::FloatLit(f) => Flow::Next(Value::Float(*f)),
            ExprKind::BoolLit(b) => Flow::Next(Value::Bool(*b)),
            ExprKind::StrLit(s) => Flow::Next(Value::Str(s.clone())),
            ExprKind::InterpStr(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        InterpPart::Literal(lit) => out.push_str(lit),
                        InterpPart::Expr(sub) => match self.eval_expr_flow(sub, env) {
                            Flow::Next(v) => out.push_str(&v.display()),
                            other => return other,
                        },
                    }
                }
                Flow::Next(Value::Str(out))
            }
            ExprKind::NoneLit => Flow::Next(Value::Option(None)),
            ExprKind::Ident(name) => {
                if let Some(v) = Self::lookup_var(env, name) {
                    Flow::Next(v)
                } else if let Some(v) = self.consts.get(name) {
                    Flow::Next(v.clone())
                } else {
                    Flow::Trap(format!("undefined variable `{name}`"))
                }
            }
            ExprKind::ListLit(elems) => {
                let mut out = Vec::with_capacity(elems.len());
                for e in elems {
                    match self.eval_expr_flow(e, env) {
                        Flow::Next(v) => out.push(v),
                        other => return other,
                    }
                }
                Flow::Next(Value::List(out))
            }
            ExprKind::MapLit(entries) => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let kv = match self.eval_expr_flow(k, env) {
                        Flow::Next(val) => val,
                        other => return other,
                    };
                    let vv = match self.eval_expr_flow(v, env) {
                        Flow::Next(val) => val,
                        other => return other,
                    };
                    match MapKey::from_val(&kv) {
                        Ok(mk) => {
                            map.insert(mk, vv);
                        }
                        Err(e) => return Flow::Trap(e),
                    }
                }
                Flow::Next(Value::Map(map))
            }
            ExprKind::OkWrap(inner) => match self.eval_expr_flow(inner, env) {
                Flow::Next(v) => Flow::Next(Value::Result(Ok(Box::new(v)))),
                other => other,
            },
            ExprKind::ErrWrap(inner) => match self.eval_expr_flow(inner, env) {
                Flow::Next(v) => Flow::Next(Value::Result(Err(Box::new(v)))),
                other => other,
            },
            ExprKind::SomeWrap(inner) => match self.eval_expr_flow(inner, env) {
                Flow::Next(v) => Flow::Next(Value::Option(Some(Box::new(v)))),
                other => other,
            },
            ExprKind::Unary { op, expr: sub } => {
                let v = match self.eval_expr_flow(sub, env) {
                    Flow::Next(val) => val,
                    other => return other,
                };
                match (op, v) {
                    (UnaryOp::Neg, Value::Int(i)) => Flow::Next(Value::Int(-i)),
                    (UnaryOp::Neg, Value::Float(f)) => Flow::Next(Value::Float(-f)),
                    (UnaryOp::Not, Value::Bool(b)) => Flow::Next(Value::Bool(!b)),
                    _ => Flow::Trap("invalid unary operation".to_string()),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                // Short-circuit `and` / `or`
                if *op == BinOp::And {
                    return match self.eval_expr_flow(lhs, env) {
                        Flow::Next(Value::Bool(false)) => Flow::Next(Value::Bool(false)),
                        Flow::Next(Value::Bool(true)) => self.eval_expr_flow(rhs, env),
                        Flow::Next(_) => Flow::Trap("`and` requires Bool".to_string()),
                        other => other,
                    };
                }
                if *op == BinOp::Or {
                    return match self.eval_expr_flow(lhs, env) {
                        Flow::Next(Value::Bool(true)) => Flow::Next(Value::Bool(true)),
                        Flow::Next(Value::Bool(false)) => self.eval_expr_flow(rhs, env),
                        Flow::Next(_) => Flow::Trap("`or` requires Bool".to_string()),
                        other => other,
                    };
                }

                let lv = match self.eval_expr_flow(lhs, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                let rv = match self.eval_expr_flow(rhs, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                match Self::eval_bin(*op, lv, rv) {
                    Ok(v) => Flow::Next(v),
                    Err(e) => Flow::Trap(e),
                }
            }
            ExprKind::Try(inner) => match self.eval_expr_flow(inner, env) {
                Flow::Next(Value::Result(Ok(v))) => Flow::Next(*v),
                Flow::Next(Value::Result(Err(e))) => Flow::Return(Value::Result(Err(e))),
                Flow::Next(Value::Option(Some(v))) => Flow::Next(*v),
                Flow::Next(Value::Option(None)) => Flow::Return(Value::Option(None)),
                Flow::Next(other) => {
                    Flow::Trap(format!("`?` applied to non-fallible value `{}`", other.display()))
                }
                other => other,
            },
            ExprKind::Field { base, field } => {
                // Unit enum variant `EnumName.Variant`
                if let ExprKind::Ident(maybe_enum) = &base.kind {
                    if Self::lookup_var(env, maybe_enum).is_none()
                        && !self.consts.contains_key(maybe_enum)
                        && self.enums.contains_key(maybe_enum)
                    {
                        return Flow::Next(Value::Enum {
                            enum_name: maybe_enum.clone(),
                            variant: field.clone(),
                            payload: Vec::new(),
                        });
                    }
                }
                let bv = match self.eval_expr_flow(base, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                match bv {
                    Value::Struct { fields, .. } => match fields.get(field) {
                        Some(v) => Flow::Next(v.clone()),
                        None => Flow::Trap(format!("missing field `{field}`")),
                    },
                    other => Flow::Trap(format!(
                        "cannot access `.{field}` on `{}`",
                        other.display()
                    )),
                }
            }
            ExprKind::Index { base, index } => {
                let bv = match self.eval_expr_flow(base, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                let iv = match self.eval_expr_flow(index, env) {
                    Flow::Next(Value::Int(i)) => i,
                    Flow::Next(_) => return Flow::Trap("list index must be Int".to_string()),
                    other => return other,
                };
                match bv {
                    Value::List(xs) => {
                        if iv < 0 || (iv as usize) >= xs.len() {
                            Flow::Trap(format!(
                                "index out of bounds at line {}: index {iv}, len {}",
                                expr.span.line,
                                xs.len()
                            ))
                        } else {
                            Flow::Next(xs[iv as usize].clone())
                        }
                    }
                    other => Flow::Trap(format!("cannot index into `{}`", other.display())),
                }
            }
            ExprKind::StructInit { type_name, fields } => {
                let mut map = BTreeMap::new();
                for (fname, fexpr) in fields {
                    match self.eval_expr_flow(fexpr, env) {
                        Flow::Next(v) => {
                            map.insert(fname.clone(), v);
                        }
                        other => return other,
                    }
                }
                Flow::Next(Value::Struct {
                    type_name: type_name.clone(),
                    fields: map,
                })
            }
            ExprKind::WithUpdate { base, updates } => {
                let bv = match self.eval_expr_flow(base, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                if let Value::Struct {
                    type_name,
                    mut fields,
                } = bv
                {
                    for (fname, fexpr) in updates {
                        match self.eval_expr_flow(fexpr, env) {
                            Flow::Next(v) => {
                                fields.insert(fname.clone(), v);
                            }
                            other => return other,
                        }
                    }
                    Flow::Next(Value::Struct { type_name, fields })
                } else {
                    Flow::Trap("`with` update requires struct value".to_string())
                }
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => {
                let mut payload = Vec::with_capacity(args.len());
                for (_, aexpr) in args {
                    match self.eval_expr_flow(aexpr, env) {
                        Flow::Next(v) => payload.push(v),
                        other => return other,
                    }
                }
                Flow::Next(Value::Enum {
                    enum_name: enum_name.clone(),
                    variant: variant.clone(),
                    payload,
                })
            }
            ExprKind::Call { callee, args } => self.eval_call(callee, args, expr.span.line, env),
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => match self.eval_expr_flow(cond, env) {
                Flow::Next(Value::Bool(true)) => self.eval_expr_flow(then_expr, env),
                Flow::Next(Value::Bool(false)) => self.eval_expr_flow(else_expr, env),
                Flow::Next(_) => Flow::Trap("`if` condition must be Bool".to_string()),
                other => other,
            },
            ExprKind::Match { scrutinee, arms } => {
                let sv = match self.eval_expr_flow(scrutinee, env) {
                    Flow::Next(v) => v,
                    other => return other,
                };
                for arm in arms {
                    if let Some(bindings) = Self::match_pattern(&arm.pattern, &sv) {
                        env.push(bindings);
                        let res = self.exec_stmts(&arm.body, env);
                        env.pop();
                        return res;
                    }
                }
                Flow::Trap(format!(
                    "non-exhaustive match fell through for `{}`",
                    sv.display()
                ))
            }
            ExprKind::Pipe { lhs, stage } => self.eval_pipe(lhs, stage, expr.span.line, env),
        }
    }

    fn match_pattern(pat: &Pattern, val: &Value) -> Option<HashMap<String, Value>> {
        let mut binds = HashMap::new();
        match (pat, val) {
            (Pattern::Wildcard(_), _) => Some(binds),
            (Pattern::Bind(name, _), v) => {
                binds.insert(name.clone(), v.clone());
                Some(binds)
            }
            (Pattern::IntLit(a, _), Value::Int(b)) if a == b => Some(binds),
            (Pattern::BoolLit(a, _), Value::Bool(b)) if a == b => Some(binds),
            (Pattern::StrLit(a, _), Value::Str(b)) if a == b => Some(binds),
            (Pattern::NoneLit(_), Value::Option(None)) => Some(binds),
            (Pattern::Some(name, _), Value::Option(Some(inner))) => {
                if name != "_" {
                    binds.insert(name.clone(), (**inner).clone());
                }
                Some(binds)
            }
            (Pattern::Ok(name, _), Value::Result(Ok(inner))) => {
                if name != "_" {
                    binds.insert(name.clone(), (**inner).clone());
                }
                Some(binds)
            }
            (Pattern::Err(name, _), Value::Result(Err(inner))) => {
                if name != "_" {
                    binds.insert(name.clone(), (**inner).clone());
                }
                Some(binds)
            }
            (
                Pattern::EnumVariant {
                    enum_name,
                    variant,
                    bindings,
                    ..
                },
                Value::Enum {
                    enum_name: ve,
                    variant: vv,
                    payload,
                },
            ) if enum_name == ve && variant == vv && bindings.len() == payload.len() => {
                for (b, pv) in bindings.iter().zip(payload.iter()) {
                    if b != "_" {
                        binds.insert(b.clone(), pv.clone());
                    }
                }
                Some(binds)
            }
            _ => None,
        }
    }

    fn eval_bin(op: BinOp, lv: Value, rv: Value) -> Result<Value, String> {
        match op {
            BinOp::Add => match (lv, rv) {
                (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a.wrapping_add(b))),
                (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a + b)),
                (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{a}{b}"))),
                _ => Err("invalid operands for `+`".to_string()),
            },
            BinOp::Sub => match (lv, rv) {
                (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a.wrapping_sub(b))),
                (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a - b)),
                _ => Err("invalid operands for `-`".to_string()),
            },
            BinOp::Mul => match (lv, rv) {
                (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a.wrapping_mul(b))),
                (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a * b)),
                _ => Err("invalid operands for `*`".to_string()),
            },
            BinOp::Div => match (lv, rv) {
                (Value::Int(_), Value::Int(0)) => Err("integer division by zero".to_string()),
                (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a / b)),
                (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a / b)),
                _ => Err("invalid operands for `/`".to_string()),
            },
            BinOp::Mod => match (lv, rv) {
                (Value::Int(_), Value::Int(0)) => Err("integer modulo by zero".to_string()),
                (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a % b)),
                _ => Err("invalid operands for `%`".to_string()),
            },
            BinOp::Eq => Ok(Value::Bool(lv == rv)),
            BinOp::Ne => Ok(Value::Bool(lv != rv)),
            BinOp::Lt => Self::eval_cmp(&lv, &rv, |o| o.is_lt()),
            BinOp::Le => Self::eval_cmp(&lv, &rv, |o| o.is_le()),
            BinOp::Gt => Self::eval_cmp(&lv, &rv, |o| o.is_gt()),
            BinOp::Ge => Self::eval_cmp(&lv, &rv, |o| o.is_ge()),
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }

    fn eval_cmp(
        lv: &Value,
        rv: &Value,
        pred: impl FnOnce(std::cmp::Ordering) -> bool,
    ) -> Result<Value, String> {
        let ord = match (lv, rv) {
            (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
            (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
            (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
            _ => return Err("ordering comparison requires Int, Float, or Str".to_string()),
        };
        Ok(Value::Bool(ord.map(pred).unwrap_or(false)))
    }

    fn eval_pipe(
        &mut self,
        lhs: &Expr,
        stage: &PipeStage,
        line: usize,
        env: &mut Vec<HashMap<String, Value>>,
    ) -> Flow {
        match stage {
            PipeStage::Call { callee, extra_args } => {
                let mut all_args = Vec::with_capacity(1 + extra_args.len());
                all_args.push(CallArg {
                    is_inout: false,
                    expr: lhs.clone(),
                    span: lhs.span,
                });
                all_args.extend(extra_args.iter().cloned());
                self.eval_call(callee, &all_args, line, env)
            }
            _ => {
                let items = match self.eval_expr_flow(lhs, env) {
                    Flow::Next(Value::List(xs)) => xs,
                    Flow::Next(_) => return Flow::Trap("pipeline expects List".to_string()),
                    other => return other,
                };
                match stage {
                    PipeStage::Filter { param, body } => {
                        let mut out = Vec::new();
                        for it in items {
                            env.push(HashMap::new());
                            env.last_mut().unwrap().insert(param.clone(), it.clone());
                            let keep = self.eval_expr_flow(body, env);
                            env.pop();
                            match keep {
                                Flow::Next(Value::Bool(true)) => out.push(it),
                                Flow::Next(Value::Bool(false)) => {}
                                Flow::Next(_) => return Flow::Trap("filter predicate must return Bool".to_string()),
                                other => return other,
                            }
                        }
                        Flow::Next(Value::List(out))
                    }
                    PipeStage::Map { param, body } => {
                        let mut out = Vec::with_capacity(items.len());
                        for it in items {
                            env.push(HashMap::new());
                            env.last_mut().unwrap().insert(param.clone(), it);
                            let mapped = self.eval_expr_flow(body, env);
                            env.pop();
                            match mapped {
                                Flow::Next(v) => out.push(v),
                                other => return other,
                            }
                        }
                        Flow::Next(Value::List(out))
                    }
                    PipeStage::Fold {
                        init,
                        acc_param,
                        item_param,
                        body,
                    } => {
                        let mut acc = match self.eval_expr_flow(init, env) {
                            Flow::Next(v) => v,
                            other => return other,
                        };
                        for it in items {
                            env.push(HashMap::new());
                            let scope = env.last_mut().unwrap();
                            scope.insert(acc_param.clone(), acc);
                            scope.insert(item_param.clone(), it);
                            let next = self.eval_expr_flow(body, env);
                            env.pop();
                            match next {
                                Flow::Next(v) => acc = v,
                                other => return other,
                            }
                        }
                        Flow::Next(acc)
                    }
                    PipeStage::Any { param, body } => {
                        for it in items {
                            env.push(HashMap::new());
                            env.last_mut().unwrap().insert(param.clone(), it);
                            let r = self.eval_expr_flow(body, env);
                            env.pop();
                            match r {
                                Flow::Next(Value::Bool(true)) => return Flow::Next(Value::Bool(true)),
                                Flow::Next(Value::Bool(false)) => {}
                                other => return other,
                            }
                        }
                        Flow::Next(Value::Bool(false))
                    }
                    PipeStage::All { param, body } => {
                        for it in items {
                            env.push(HashMap::new());
                            env.last_mut().unwrap().insert(param.clone(), it);
                            let r = self.eval_expr_flow(body, env);
                            env.pop();
                            match r {
                                Flow::Next(Value::Bool(true)) => {}
                                Flow::Next(Value::Bool(false)) => return Flow::Next(Value::Bool(false)),
                                other => return other,
                            }
                        }
                        Flow::Next(Value::Bool(true))
                    }
                    PipeStage::Find { param, body } => {
                        for it in items {
                            env.push(HashMap::new());
                            env.last_mut().unwrap().insert(param.clone(), it.clone());
                            let r = self.eval_expr_flow(body, env);
                            env.pop();
                            match r {
                                Flow::Next(Value::Bool(true)) => {
                                    return Flow::Next(Value::Option(Some(Box::new(it))))
                                }
                                Flow::Next(Value::Bool(false)) => {}
                                other => return other,
                            }
                        }
                        Flow::Next(Value::Option(None))
                    }
                    PipeStage::Call { .. } => unreachable!(),
                }
            }
        }
    }

    fn eval_call(
        &mut self,
        callee: &str,
        args: &[CallArg],
        line: usize,
        env: &mut Vec<HashMap<String, Value>>,
    ) -> Flow {
        let mut vals = Vec::with_capacity(args.len());
        let mut inout_names: Vec<Option<String>> = Vec::with_capacity(args.len());

        for arg in args {
            if arg.is_inout {
                if let ExprKind::Ident(vname) = &arg.expr.kind {
                    inout_names.push(Some(vname.clone()));
                } else {
                    inout_names.push(None);
                }
            } else {
                inout_names.push(None);
            }
            match self.eval_expr_flow(&arg.expr, env) {
                Flow::Next(v) => vals.push(v),
                other => return other,
            }
        }

        if let Some(user_fn) = self.fns.get(callee).copied() {
            match self.call_user_fn(user_fn, vals) {
                Ok((ret, writebacks)) => {
                    for (idx, new_val) in writebacks {
                        if let Some(Some(vname)) = inout_names.get(idx) {
                            let _ = Self::update_var(env, vname, new_val);
                        }
                    }
                    return Flow::Next(ret);
                }
                Err(e) => return Flow::Trap(e),
            }
        }

        // Empty struct fallback `EmptyStruct()`
        if vals.is_empty()
            && callee
                .chars()
                .next()
                .map_or(false, |c| c.is_ascii_uppercase())
        {
            return Flow::Next(Value::Struct {
                type_name: callee.to_string(),
                fields: BTreeMap::new(),
            });
        }

        match self.eval_builtin(callee, &mut vals, line) {
            Ok((ret, mutated_idx_0)) => {
                if mutated_idx_0 {
                    if let Some(Some(vname)) = inout_names.first() {
                        let _ = Self::update_var(env, vname, vals.remove(0));
                    }
                }
                Flow::Next(ret)
            }
            Err(e) => Flow::Trap(e),
        }
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn eval_builtin(
        &mut self,
        callee: &str,
        vals: &mut Vec<Value>,
        line: usize,
    ) -> Result<(Value, bool), String> {
        match callee {
            "print" => {
                self.check_runtime_cap(Capability::Io, "print")?;
                let s = vals[0].display();
                if self.config.capture_output {
                    self.stdout_buf.push_str(&s);
                } else {
                    print!("{s}");
                }
                Ok((Value::Unit, false))
            }
            "println" => {
                self.check_runtime_cap(Capability::Io, "println")?;
                let s = vals[0].display();
                if self.config.capture_output {
                    self.stdout_buf.push_str(&s);
                    self.stdout_buf.push('\n');
                } else {
                    println!("{s}");
                }
                Ok((Value::Unit, false))
            }
            "eprintln" => {
                self.check_runtime_cap(Capability::Io, "eprintln")?;
                let s = vals[0].display();
                if self.config.capture_output {
                    self.stdout_buf.push_str(&s);
                    self.stdout_buf.push('\n');
                } else {
                    eprintln!("{s}");
                }
                Ok((Value::Unit, false))
            }
            "read_file" => {
                self.check_runtime_cap(Capability::FsRead, "read_file")?;
                let path = vals[0].display();
                let res = match fs::read_to_string(&path) {
                    Ok(c) => Value::Result(Ok(Box::new(Value::Str(c)))),
                    Err(e) => Value::Result(Err(Box::new(Value::Str(e.to_string())))),
                };
                Ok((res, false))
            }
            "file_exists" => {
                self.check_runtime_cap(Capability::FsRead, "file_exists")?;
                let path = vals[0].display();
                Ok((Value::Bool(std::path::Path::new(&path).exists()), false))
            }
            "write_file" => {
                self.check_runtime_cap(Capability::FsWrite, "write_file")?;
                let path = vals[0].display();
                let content = vals[1].display();
                let res = match fs::write(&path, content) {
                    Ok(()) => Value::Result(Ok(Box::new(Value::Unit))),
                    Err(e) => Value::Result(Err(Box::new(Value::Str(e.to_string())))),
                };
                Ok((res, false))
            }
            "append_file" => {
                self.check_runtime_cap(Capability::FsWrite, "append_file")?;
                let path = vals[0].display();
                let content = vals[1].display();
                let res = match OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| f.write_all(content.as_bytes()))
                {
                    Ok(()) => Value::Result(Ok(Box::new(Value::Unit))),
                    Err(e) => Value::Result(Err(Box::new(Value::Str(e.to_string())))),
                };
                Ok((res, false))
            }
            "env_get" => {
                self.check_runtime_cap(Capability::Env, "env_get")?;
                let key = vals[0].display();
                let opt = std::env::var(&key)
                    .ok()
                    .map(|v| Box::new(Value::Str(v)));
                Ok((Value::Option(opt), false))
            }
            "args" => {
                self.check_runtime_cap(Capability::Env, "args")?;
                let list = self
                    .config
                    .cli_args
                    .iter()
                    .cloned()
                    .map(Value::Str)
                    .collect();
                Ok((Value::List(list), false))
            }
            "now_ms" => {
                self.check_runtime_cap(Capability::Time, "now_ms")?;
                let ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                Ok((Value::Int(ms), false))
            }
            "now_ns" => {
                self.check_runtime_cap(Capability::Time, "now_ns")?;
                let ns = self.start_instant.elapsed().as_nanos() as i64;
                Ok((Value::Int(ns), false))
            }
            "rand_int" => {
                self.check_runtime_cap(Capability::Rand, "rand_int")?;
                if let (Value::Int(lo), Value::Int(hi)) = (&vals[0], &vals[1]) {
                    if hi <= lo {
                        return Ok((Value::Int(*lo), false));
                    }
                    let span = (*hi - *lo + 1) as u64;
                    let r = *lo + (self.next_rand() % span) as i64;
                    Ok((Value::Int(r), false))
                } else {
                    Err("rand_int expects Int bounds".to_string())
                }
            }
            "assert_eq" => {
                if vals[0] != vals[1] {
                    Err(format!(
                        "assert_eq failed at line {line}:\n  left:  {}\n  right: {}",
                        vals[0].debug_repr(),
                        vals[1].debug_repr()
                    ))
                } else {
                    Ok((Value::Unit, false))
                }
            }
            "abs" => match &vals[0] {
                Value::Int(i) => Ok((Value::Int(i.abs()), false)),
                Value::Float(f) => Ok((Value::Float(f.abs()), false)),
                _ => Err("abs expects numeric".to_string()),
            },
            "min" => match (&vals[0], &vals[1]) {
                (Value::Int(a), Value::Int(b)) => Ok((Value::Int(*a.min(b)), false)),
                (Value::Float(a), Value::Float(b)) => Ok((Value::Float(a.min(*b)), false)),
                _ => Err("min expects numeric".to_string()),
            },
            "max" => match (&vals[0], &vals[1]) {
                (Value::Int(a), Value::Int(b)) => Ok((Value::Int(*a.max(b)), false)),
                (Value::Float(a), Value::Float(b)) => Ok((Value::Float(a.max(*b)), false)),
                _ => Err("max expects numeric".to_string()),
            },
            "clamp" => match (&vals[0], &vals[1], &vals[2]) {
                (Value::Int(x), Value::Int(lo), Value::Int(hi)) => {
                    Ok((Value::Int((*x).max(*lo).min(*hi)), false))
                }
                (Value::Float(x), Value::Float(lo), Value::Float(hi)) => {
                    Ok((Value::Float(x.max(*lo).min(*hi)), false))
                }
                _ => Err("clamp expects numeric".to_string()),
            },
            "to_float" => match &vals[0] {
                Value::Int(i) => Ok((Value::Float(*i as f64), false)),
                Value::Float(f) => Ok((Value::Float(*f), false)),
                _ => Err("to_float expects Int or Float".to_string()),
            },
            "to_int" => match &vals[0] {
                Value::Float(f) => Ok((Value::Int(*f as i64), false)),
                Value::Int(i) => Ok((Value::Int(*i), false)),
                Value::Bool(b) => Ok((Value::Int(if *b { 1 } else { 0 }), false)),
                _ => Err("to_int expects Float, Int, or Bool".to_string()),
            },
            "to_str" => Ok((Value::Str(vals[0].display()), false)),
            "parse_int" => {
                let s = vals[0].display();
                match s.trim().parse::<i64>() {
                    Ok(n) => Ok((Value::Result(Ok(Box::new(Value::Int(n)))), false)),
                    Err(e) => Ok((
                        Value::Result(Err(Box::new(Value::Str(e.to_string())))),
                        false,
                    )),
                }
            }
            "parse_float" => {
                let s = vals[0].display();
                match s.trim().parse::<f64>() {
                    Ok(n) => Ok((Value::Result(Ok(Box::new(Value::Float(n)))), false)),
                    Err(e) => Ok((
                        Value::Result(Err(Box::new(Value::Str(e.to_string())))),
                        false,
                    )),
                }
            }
            "sqrt" => match &vals[0] {
                Value::Float(f) => Ok((Value::Float(f.sqrt()), false)),
                _ => Err("sqrt expects Float".to_string()),
            },
            "floor" => match &vals[0] {
                Value::Float(f) => Ok((Value::Float(f.floor()), false)),
                _ => Err("floor expects Float".to_string()),
            },
            "ceil" => match &vals[0] {
                Value::Float(f) => Ok((Value::Float(f.ceil()), false)),
                _ => Err("ceil expects Float".to_string()),
            },
            "pow" => match (&vals[0], &vals[1]) {
                (Value::Float(a), Value::Float(b)) => Ok((Value::Float(a.powf(*b)), false)),
                _ => Err("pow expects Float".to_string()),
            },
            "trim" => Ok((Value::Str(vals[0].display().trim().to_string()), false)),
            "upper" => Ok((Value::Str(vals[0].display().to_uppercase()), false)),
            "lower" => Ok((Value::Str(vals[0].display().to_lowercase()), false)),
            "contains" => match &vals[0] {
                Value::Str(s) => Ok((Value::Bool(s.contains(&vals[1].display())), false)),
                Value::List(xs) => Ok((Value::Bool(xs.contains(&vals[1])), false)),
                _ => Err("contains expects Str or List".to_string()),
            },
            "starts_with" => Ok((
                Value::Bool(vals[0].display().starts_with(&vals[1].display())),
                false,
            )),
            "ends_with" => Ok((
                Value::Bool(vals[0].display().ends_with(&vals[1].display())),
                false,
            )),
            "replace" => Ok((
                Value::Str(
                    vals[0]
                        .display()
                        .replace(&vals[1].display(), &vals[2].display()),
                ),
                false,
            )),
            "split" => {
                let s = vals[0].display();
                let sep = vals[1].display();
                let parts: Vec<Value> = s.split(&sep).map(|p| Value::Str(p.to_string())).collect();
                Ok((Value::List(parts), false))
            }
            "lines" => {
                let s = vals[0].display();
                let parts: Vec<Value> = s.lines().map(|p| Value::Str(p.to_string())).collect();
                Ok((Value::List(parts), false))
            }
            "chars" => {
                let s = vals[0].display();
                let parts: Vec<Value> = s.chars().map(|c| Value::Str(c.to_string())).collect();
                Ok((Value::List(parts), false))
            }
            "join" => {
                let sep = vals[1].display();
                if let Value::List(xs) = &vals[0] {
                    let ss: Vec<String> = xs.iter().map(|v| v.display()).collect();
                    Ok((Value::Str(ss.join(&sep)), false))
                } else {
                    Err("join expects List[Str]".to_string())
                }
            }
            "slice_str" => {
                let s = vals[0].display();
                if let (Value::Int(a), Value::Int(b)) = (&vals[1], &vals[2]) {
                    let chars: Vec<char> = s.chars().collect();
                    let lo = (*a).max(0) as usize;
                    let hi = ((*b).max(0) as usize).min(chars.len());
                    let out: String = if lo <= hi && lo <= chars.len() {
                        chars[lo..hi].iter().collect()
                    } else {
                        String::new()
                    };
                    Ok((Value::Str(out), false))
                } else {
                    Err("slice_str bounds must be Int".to_string())
                }
            }
            "char_at" => {
                let s = vals[0].display();
                if let Value::Int(idx) = vals[1] {
                    if idx < 0 {
                        return Ok((Value::Option(None), false));
                    }
                    let opt = s
                        .chars()
                        .nth(idx as usize)
                        .map(|c| Box::new(Value::Str(c.to_string())));
                    Ok((Value::Option(opt), false))
                } else {
                    Err("char_at index must be Int".to_string())
                }
            }
            "len" | "count" => {
                let n = match &vals[0] {
                    Value::Str(s) => s.chars().count() as i64,
                    Value::List(xs) => xs.len() as i64,
                    Value::Map(m) => m.len() as i64,
                    _ => 0,
                };
                Ok((Value::Int(n), false))
            }
            "is_empty" => {
                let e = match &vals[0] {
                    Value::Str(s) => s.is_empty(),
                    Value::List(xs) => xs.is_empty(),
                    Value::Map(m) => m.is_empty(),
                    _ => true,
                };
                Ok((Value::Bool(e), false))
            }
            "push" => {
                let elem = vals[1].clone();
                if let Value::List(xs) = &mut vals[0] {
                    xs.push(elem);
                    Ok((Value::Unit, true))
                } else {
                    Err("push expects List".to_string())
                }
            }
            "pop" => {
                if let Value::List(xs) = &mut vals[0] {
                    let popped = xs.pop().map(Box::new);
                    Ok((Value::Option(popped), true))
                } else {
                    Err("pop expects List".to_string())
                }
            }
            "get" => {
                if let (Value::List(xs), Value::Int(idx)) = (&vals[0], &vals[1]) {
                    if *idx < 0 || (*idx as usize) >= xs.len() {
                        Ok((Value::Option(None), false))
                    } else {
                        Ok((
                            Value::Option(Some(Box::new(xs[*idx as usize].clone()))),
                            false,
                        ))
                    }
                } else {
                    Err("get expects (List, Int)".to_string())
                }
            }
            "range" => {
                if let (Value::Int(a), Value::Int(b)) = (&vals[0], &vals[1]) {
                    let list: Vec<Value> = (*a..*b).map(Value::Int).collect();
                    Ok((Value::List(list), false))
                } else {
                    Err("range expects (Int, Int)".to_string())
                }
            }
            "repeat" => {
                if let Value::Int(n) = vals[1] {
                    let count = n.max(0) as usize;
                    Ok((Value::List(vec![vals[0].clone(); count]), false))
                } else {
                    Err("repeat count must be Int".to_string())
                }
            }
            "sum" => {
                if let Value::List(xs) = &vals[0] {
                    if xs.iter().any(|v| matches!(v, Value::Float(_))) {
                        let mut acc = 0.0;
                        for v in xs {
                            if let Value::Float(f) = v {
                                acc += *f;
                            }
                        }
                        Ok((Value::Float(acc), false))
                    } else {
                        let mut acc: i64 = 0;
                        for v in xs {
                            if let Value::Int(i) = v {
                                acc = acc.wrapping_add(*i);
                            }
                        }
                        Ok((Value::Int(acc), false))
                    }
                } else {
                    Err("sum expects List".to_string())
                }
            }
            "sort" => {
                if let Value::List(xs) = &vals[0] {
                    let mut out = xs.clone();
                    out.sort_by(|a, b| match (a, b) {
                        (Value::Int(x), Value::Int(y)) => x.cmp(y),
                        (Value::Str(x), Value::Str(y)) => x.cmp(y),
                        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
                        _ => std::cmp::Ordering::Equal,
                    });
                    Ok((Value::List(out), false))
                } else {
                    Err("sort expects List".to_string())
                }
            }
            "reverse" => {
                if let Value::List(xs) = &vals[0] {
                    let mut out = xs.clone();
                    out.reverse();
                    Ok((Value::List(out), false))
                } else {
                    Err("reverse expects List".to_string())
                }
            }
            "concat" => {
                if let (Value::List(a), Value::List(b)) = (&vals[0], &vals[1]) {
                    let mut out = Vec::with_capacity(a.len() + b.len());
                    out.extend_from_slice(a);
                    out.extend_from_slice(b);
                    Ok((Value::List(out), false))
                } else {
                    Err("concat expects two Lists".to_string())
                }
            }
            "map_get" => {
                let k = MapKey::from_val(&vals[1])?;
                if let Value::Map(m) = &vals[0] {
                    Ok((Value::Option(m.get(&k).cloned().map(Box::new)), false))
                } else {
                    Err("map_get expects Map".to_string())
                }
            }
            "map_has" => {
                let k = MapKey::from_val(&vals[1])?;
                if let Value::Map(m) = &vals[0] {
                    Ok((Value::Bool(m.contains_key(&k)), false))
                } else {
                    Err("map_has expects Map".to_string())
                }
            }
            "map_set" => {
                let k = MapKey::from_val(&vals[1])?;
                let v = vals[2].clone();
                if let Value::Map(m) = &mut vals[0] {
                    m.insert(k, v);
                    Ok((Value::Unit, true))
                } else {
                    Err("map_set expects Map".to_string())
                }
            }
            "map_remove" => {
                let k = MapKey::from_val(&vals[1])?;
                if let Value::Map(m) = &mut vals[0] {
                    Ok((Value::Option(m.remove(&k).map(Box::new)), true))
                } else {
                    Err("map_remove expects Map".to_string())
                }
            }
            "map_keys" => {
                if let Value::Map(m) = &vals[0] {
                    Ok((Value::List(m.keys().map(|k| k.to_val()).collect()), false))
                } else {
                    Err("map_keys expects Map".to_string())
                }
            }
            "map_values" => {
                if let Value::Map(m) = &vals[0] {
                    Ok((Value::List(m.values().cloned().collect()), false))
                } else {
                    Err("map_values expects Map".to_string())
                }
            }
            "is_some" => match &vals[0] {
                Value::Option(o) => Ok((Value::Bool(o.is_some()), false)),
                _ => Err("is_some expects Option".to_string()),
            },
            "is_none" => match &vals[0] {
                Value::Option(o) => Ok((Value::Bool(o.is_none()), false)),
                _ => Err("is_none expects Option".to_string()),
            },
            "is_ok" => match &vals[0] {
                Value::Result(r) => Ok((Value::Bool(r.is_ok()), false)),
                _ => Err("is_ok expects Result".to_string()),
            },
            "is_err" => match &vals[0] {
                Value::Result(r) => Ok((Value::Bool(r.is_err()), false)),
                _ => Err("is_err expects Result".to_string()),
            },
            "unwrap_or" => {
                let fallback = vals[1].clone();
                match &vals[0] {
                    Value::Option(Some(v)) | Value::Result(Ok(v)) => Ok(((**v).clone(), false)),
                    Value::Option(None) | Value::Result(Err(_)) => Ok((fallback, false)),
                    _ => Err("unwrap_or expects Option or Result".to_string()),
                }
            }
            other => Err(format!("unknown built-in `{other}`")),
        }
    }
}
