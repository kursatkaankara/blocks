use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::*;
use crate::builtins::{self, Builtin};
use crate::diag::Diagnostic;
use crate::fmt::{format_expr_flat, format_fn_signature, format_pattern};
use crate::hints;
use crate::patterns::Space;
use crate::span::{Span, SpanKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Unit,
    Int,
    Float,
    Bool,
    Str,
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Struct(String),
    Enum(String),
    /// Type parameter of the enclosing function: some type the function knows nothing about.
    Param(String),
    /// Inference variable; never survives a successful check.
    Var(usize),
    /// Error recovery: compatible with everything, so one mistake yields one diagnostic.
    Unknown,
}

impl Ty {
    pub fn list(t: Ty) -> Ty {
        Ty::List(Box::new(t))
    }

    pub fn option(t: Ty) -> Ty {
        Ty::Option(Box::new(t))
    }

    pub fn result(ok: Ty, err: Ty) -> Ty {
        Ty::Result(Box::new(ok), Box::new(err))
    }

    pub fn display(&self) -> String {
        let paren = |t: &Ty, needs: bool| {
            if needs {
                format!("({})", t.display())
            } else {
                t.display()
            }
        };
        match self {
            Ty::Unit => "Unit".to_string(),
            Ty::Int => "Int".to_string(),
            Ty::Float => "Float".to_string(),
            Ty::Bool => "Bool".to_string(),
            Ty::Str => "Str".to_string(),
            Ty::List(t) => format!("List[{}]", t.display()),
            Ty::Map(k, v) => format!("Map[{}, {}]", k.display(), v.display()),
            Ty::Option(t) => format!("{}?", paren(t, matches!(**t, Ty::Result(_, _)))),
            Ty::Result(o, e) => format!(
                "{} ! {}",
                paren(o, matches!(**o, Ty::Result(_, _))),
                paren(e, matches!(**e, Ty::Result(_, _) | Ty::Option(_)))
            ),
            Ty::Struct(s) | Ty::Enum(s) | Ty::Param(s) => s.clone(),
            Ty::Var(_) | Ty::Unknown => "_".to_string(),
        }
    }

    fn any(&self, pred: &mut dyn FnMut(&Ty) -> bool) -> bool {
        pred(self)
            || match self {
                Ty::List(t) | Ty::Option(t) => t.any(pred),
                Ty::Map(k, v) | Ty::Result(k, v) => k.any(pred) || v.any(pred),
                _ => false,
            }
    }

    /// The type a generic function is tried out with.
    pub fn with_int_params(&self) -> Ty {
        let mut names = BTreeSet::new();
        self.collect_params(&mut names);
        self.substitute(&names.into_iter().map(|n| (n, Ty::Int)).collect())
    }

    fn collect_params(&self, out: &mut BTreeSet<String>) {
        match self {
            Ty::Param(n) => {
                out.insert(n.clone());
            }
            Ty::List(t) | Ty::Option(t) => t.collect_params(out),
            Ty::Map(k, v) | Ty::Result(k, v) => {
                k.collect_params(out);
                v.collect_params(out);
            }
            _ => {}
        }
    }

    /// Replaces type parameters.
    fn substitute(&self, vars: &HashMap<String, Ty>) -> Ty {
        match self {
            Ty::Param(n) => vars.get(n).cloned().unwrap_or_else(|| self.clone()),
            Ty::List(t) => Ty::list(t.substitute(vars)),
            Ty::Option(t) => Ty::option(t.substitute(vars)),
            Ty::Map(k, v) => Ty::Map(Box::new(k.substitute(vars)), Box::new(v.substitute(vars))),
            Ty::Result(o, e) => Ty::result(o.substitute(vars), e.substitute(vars)),
            _ => self.clone(),
        }
    }

    fn has_var(&self) -> bool {
        self.any(&mut |t| matches!(t, Ty::Var(_)))
    }

    fn has_unknown(&self) -> bool {
        self.any(&mut |t| matches!(t, Ty::Unknown))
    }
}

#[derive(Debug, Clone)]
pub struct StructSig {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    pub has_invariant: bool,
}

#[derive(Debug, Clone)]
pub struct EnumSig {
    pub name: String,
    pub variants: Vec<(String, Vec<(String, Ty)>)>,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub type_params: Vec<String>,
    /// Type parameters used as map keys, which only `Str`, `Int`, and `Bool` can stand for.
    pub key_params: BTreeSet<String>,
    pub params: Vec<(String, Ty, bool)>, // (name, ty, is_inout)
    pub ret: Ty,
    pub capabilities: BTreeSet<Capability>,
    /// Canonical header, quoted in diagnostics.
    pub signature: String,
}

#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub structs: BTreeMap<String, StructSig>,
    pub enums: BTreeMap<String, EnumSig>,
    pub consts: BTreeMap<String, Ty>,
    pub fns: BTreeMap<String, FnSig>,
    pub span_types: HashMap<SpanKey, Ty>,
    /// Direct call graph edges: `caller_block_id -> BTreeSet<target_block_id>`
    pub deps: BTreeMap<String, BTreeSet<String>>,
    pub warnings: Vec<Diagnostic>,
}

impl CheckedProgram {
    pub fn ty_at(&self, span: Span) -> Option<&Ty> {
        self.span_types.get(&span.key())
    }

    /// The type written as `te` in a checked program (outside of generic functions).
    pub fn resolve(&self, te: &TypeExpr) -> Ty {
        match te {
            TypeExpr::Unit => Ty::Unit,
            TypeExpr::List(a) => Ty::list(self.resolve(a)),
            TypeExpr::Option(a) => Ty::option(self.resolve(a)),
            TypeExpr::Map(k, v) => Ty::Map(Box::new(self.resolve(k)), Box::new(self.resolve(v))),
            TypeExpr::Result(o, e) => Ty::result(self.resolve(o), self.resolve(e)),
            TypeExpr::Named(n) => match n.as_str() {
                "Int" => Ty::Int,
                "Float" => Ty::Float,
                "Bool" => Ty::Bool,
                "Str" => Ty::Str,
                "Unit" => Ty::Unit,
                n if self.structs.contains_key(n) => Ty::Struct(n.to_string()),
                n if self.enums.contains_key(n) => Ty::Enum(n.to_string()),
                _ => Ty::Unknown,
            },
        }
    }

    /// Every block reachable from `id` through calls and type references (excluding `id` itself
    /// unless it is recursive).
    pub fn transitive_deps(&self, id: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![id.to_string()];
        while let Some(cur) = queue.pop() {
            for d in self.deps.get(&cur).into_iter().flatten() {
                if seen.insert(d.clone()) {
                    queue.push(d.clone());
                }
            }
        }
        seen
    }
}

pub fn check_program(prog: &Program) -> Result<CheckedProgram, Vec<Diagnostic>> {
    let mut checker = Checker {
        type_refs: prog.type_refs.clone(),
        ..Checker::default()
    };
    checker.register_declarations(prog);
    checker.check_type_sizes(prog);
    for item in &prog.items {
        checker.check_item(item);
    }
    checker.check_const_cycles(prog);

    if checker.errors.is_empty() {
        checker.warnings.sort_by_key(|d| d.span.key());
        Ok(CheckedProgram {
            structs: checker.structs,
            enums: checker.enums,
            consts: checker.consts,
            fns: checker.fns,
            span_types: checker.span_types,
            deps: checker.deps,
            warnings: checker.warnings,
        })
    } else {
        let mut errors = checker.errors;
        errors.sort_by_key(|d| d.span.key());
        errors.dedup_by(|a, b| a.code == b.code && a.span == b.span && a.message == b.message);
        Err(errors)
    }
}

/// `Some(Some(n))` is the literal `n`, `Some(None)` another operand that is no calculation.
fn to_float_edit(d: &mut Diagnostic, span: Span, atom: Option<Option<i64>>) {
    match atom {
        Some(Some(n)) => {
            d.edit(span, format!("{n}.0"));
        }
        Some(None) => {
            d.insert_before(span, "to_float(").insert_after(span, ")");
        }
        None => {}
    }
}

/// Suggests how to make both operands of a binary operator the same type.
fn operand_hint(op: BinOp, (lhs, l): (&Expr, &Ty), (rhs, r): (&Expr, &Ty)) -> String {
    let (lt, rt) = (format_expr_flat(lhs), format_expr_flat(rhs));
    let o = op.as_str();
    let float = |e: &Expr, text: &str| match &e.kind {
        ExprKind::IntLit(n) => format!("{n}.0"),
        _ => format!("to_float({text})"),
    };
    match (l, r) {
        (Ty::Int, Ty::Float) => format!("Write `{} {o} {rt}`", float(lhs, &lt)),
        (Ty::Float, Ty::Int) => format!("Write `{lt} {o} {}`", float(rhs, &rt)),
        (Ty::Option(a), b) if **a == *b && matches!(op, BinOp::Eq | BinOp::Ne) => {
            format!("Write `{lt} {o} some {rt}`")
        }
        (Ty::Result(a, _), b) if **a == *b && matches!(op, BinOp::Eq | BinOp::Ne) => {
            format!("Write `{lt} {o} ok {rt}`")
        }
        (Ty::Option(_) | Ty::Result(_, _), _) => {
            format!("Unwrap `{lt}` first with `unwrap_or({lt}, fallback)`, `?`, or `match`")
        }
        (_, Ty::Option(_) | Ty::Result(_, _)) => {
            format!("Unwrap `{rt}` first with `unwrap_or({rt}, fallback)`, `?`, or `match`")
        }
        (Ty::Str, _) if op == BinOp::Add => format!("Write `{lt} + to_str({rt})`, or interpolate with `\"${{...}}\"`"),
        (_, Ty::Str) if op == BinOp::Add => format!("Write `to_str({lt}) + {rt}`, or interpolate with `\"${{...}}\"`"),
        (Ty::Str, Ty::Int) => format!("Write `{lt} {o} to_str({rt})`, or parse the text with `parse_int`"),
        (Ty::Int, Ty::Str) => format!("Write `to_str({lt}) {o} {rt}`, or parse the text with `parse_int`"),
        _ => "Convert one side explicitly".to_string(),
    }
}

/// `true` when control can never continue past the end of `stmts`.
pub fn diverges(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_diverges)
}

pub fn stmt_diverges(s: &Stmt) -> bool {
    match s {
        Stmt::Return { .. } | Stmt::Break(_) | Stmt::Continue(_) => true,
        Stmt::If {
            branches,
            else_body: Some(eb),
            ..
        } => branches.iter().all(|(_, b)| diverges(b)) && diverges(eb),
        Stmt::Expr(Expr {
            kind: ExprKind::Match { arms, .. },
            ..
        }) => !arms.is_empty() && arms.iter().all(|a| diverges(&a.body)),
        Stmt::While { cond, body, .. } => is_true_literal(cond) && !has_own_break(body),
        _ => false,
    }
}

pub fn is_true_literal(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::BoolLit(true))
}

/// Does a `break` in `stmts` belong to the loop directly around them?
fn has_own_break(stmts: &[Stmt]) -> bool {
    let in_expr = |e: &Expr| {
        let mut bodies = Vec::new();
        collect_arm_bodies(e, &mut bodies);
        bodies.iter().any(|b| has_own_break(b))
    };
    stmts.iter().any(|s| match s {
        Stmt::Break(_) => true,
        Stmt::If {
            branches,
            else_body,
            ..
        } => {
            branches.iter().any(|(c, b)| in_expr(c) || has_own_break(b))
                || else_body.as_ref().map_or(false, |b| has_own_break(b))
        }
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => in_expr(value),
        Stmt::Return { value: Some(e), .. } | Stmt::Expr(e) => in_expr(e),
        _ => false,
    })
}

/// A block's last statement can be its value: an expression or an `if` with an `else`.
pub fn is_value_stmt(s: &Stmt) -> bool {
    matches!(s, Stmt::Expr(_) | Stmt::If { else_body: Some(_), .. })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarKind {
    Local,
    Param,
    InoutParam,
    /// Loop variable, pattern binding, or lambda parameter.
    Binding,
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Ty,
    is_mut: bool,
    kind: VarKind,
    span: Span,
    read: bool,
    mutated: bool,
}

/// What `return` and `?` mean at the current position.
#[derive(Debug, Clone, Default)]
enum RetCtx {
    Fn(Ty),
    #[default]
    None,
    Test,
    Contract,
    Const,
}

#[derive(Default)]
struct Checker {
    structs: BTreeMap<String, StructSig>,
    enums: BTreeMap<String, EnumSig>,
    consts: BTreeMap<String, Ty>,
    fns: BTreeMap<String, FnSig>,
    span_types: HashMap<SpanKey, Ty>,
    deps: BTreeMap<String, BTreeSet<String>>,
    errors: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,

    // ---- Per-item state ----
    block_id: String,
    ret: RetCtx,
    declared_caps: BTreeSet<Capability>,
    used_caps: BTreeSet<Capability>,
    loop_depth: usize,
    /// Scope index where the innermost pipeline lambda starts.
    lambda_base: Option<usize>,
    in_ensure: bool,
    /// Type parameters in scope, and those of them that may be map keys.
    type_params: Vec<String>,
    key_params: BTreeSet<String>,
    scopes: Vec<HashMap<String, VarInfo>>,
    subst: Vec<Option<Ty>>,
    item_types: Vec<(Span, Ty)>,
    /// `let` bindings whose type must be fully known, with the name for the hint.
    let_sites: Vec<(Ty, Span, String)>,
    /// Constraints that can only be judged once inference has finished.
    key_sites: Vec<(Ty, Span)>,
    show_sites: Vec<(Ty, Span)>,
    /// Types chosen for the type parameters of generic calls, with their names.
    type_arg_sites: Vec<(Ty, Span, String)>,
    /// Operands that a conversion can be wrapped around, with the value of integer literals.
    atoms: HashMap<SpanKey, Option<i64>>,
    type_refs: Vec<(String, Span)>,
}

impl Checker {
    // ---- Diagnostics ----

    fn err(&mut self, code: &'static str, msg: impl Into<String>, span: Span) -> &mut Diagnostic {
        let mut d = Diagnostic::error(code, msg, span);
        if !self.block_id.is_empty() {
            d = d.with_block(self.block_id.clone());
        }
        self.errors.push(d);
        self.errors.last_mut().unwrap()
    }

    fn last_error(&mut self) -> Option<&mut Diagnostic> {
        self.errors.last_mut()
    }

    fn err_hint(
        &mut self,
        code: &'static str,
        msg: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
    ) -> &mut Diagnostic {
        let d = self.err(code, msg, span);
        d.fix_hint = Some(hint.into());
        d
    }

    fn warn(
        &mut self,
        code: &'static str,
        msg: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
    ) {
        let d = Diagnostic::warning(code, msg, span)
            .with_block(self.block_id.clone())
            .with_hint(hint);
        self.warnings.push(d);
    }

    fn record_dep(&mut self, dep_id: impl Into<String>) {
        if !self.block_id.is_empty() {
            self.deps
                .entry(self.block_id.clone())
                .or_default()
                .insert(dep_id.into());
        }
    }

    // ---- Inference ----

    fn fresh(&mut self) -> Ty {
        self.subst.push(None);
        Ty::Var(self.subst.len() - 1)
    }

    /// Replaces every solved inference variable.
    fn zonk(&self, t: &Ty) -> Ty {
        match t {
            Ty::Var(v) => match self.subst.get(*v) {
                Some(Some(t)) => self.zonk(t),
                _ => t.clone(),
            },
            Ty::List(a) => Ty::list(self.zonk(a)),
            Ty::Option(a) => Ty::option(self.zonk(a)),
            Ty::Map(k, v) => Ty::Map(Box::new(self.zonk(k)), Box::new(self.zonk(v))),
            Ty::Result(o, e) => Ty::result(self.zonk(o), self.zonk(e)),
            _ => t.clone(),
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.zonk(a), self.zonk(b));
        match (&a, &b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => true,
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(v), t) | (t, Ty::Var(v)) => {
                if t.any(&mut |x| x == &Ty::Var(*v)) {
                    return false; // infinite type such as `xs = [xs]`
                }
                self.subst[*v] = Some(t.clone());
                true
            }
            (Ty::List(x), Ty::List(y)) | (Ty::Option(x), Ty::Option(y)) => self.unify(x, y),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) | (Ty::Result(k1, v1), Ty::Result(k2, v2)) => {
                self.unify(k1, k2) && self.unify(v1, v2)
            }
            _ => a == b,
        }
    }

    fn expect(&mut self, expected: &Ty, found: &Ty, span: Span) -> Ty {
        self.expect_with(expected, found, span, None)
    }

    fn expect_with(&mut self, expected: &Ty, found: &Ty, span: Span, ctx: Option<String>) -> Ty {
        if self.unify(expected, found) {
            return self.zonk(expected);
        }
        let (e, f) = (self.zonk(expected), self.zonk(found));
        let conversion = match (&e, &f) {
            (Ty::Result(ok, _), _) if **ok == f => {
                Some("Wrap the value: `ok <expr>`".to_string())
            }
            (Ty::Option(inner), _) if **inner == f => {
                Some("Wrap the value: `some <expr>`".to_string())
            }
            (_, Ty::Option(inner)) if **inner == e => Some(
                "This value is optional: use `unwrap_or(value, fallback)`, `match`, or `?` in a function returning `T?`".to_string(),
            ),
            (_, Ty::Result(inner, _)) if **inner == e => Some(
                "This value is fallible: use `?` in a function returning `T ! E`, `unwrap_or(value, fallback)`, or `match`".to_string(),
            ),
            (Ty::Float, Ty::Int) => Some(
                "`Int` never widens implicitly: write the literal with a fraction (`2.0`) or call `to_float(x)`".to_string(),
            ),
            (Ty::Int, Ty::Float) => Some("Convert explicitly with `to_int(x)` (drops the fraction)".to_string()),
            (Ty::Int, Ty::Str) => Some("Parse text with `parse_int(text)`, which returns `Int ! Str`".to_string()),
            (Ty::Float, Ty::Str) => Some("Parse text with `parse_float(text)`, which returns `Float ! Str`".to_string()),
            (Ty::Str, t) if *t != Ty::Unit => {
                Some("Convert explicitly with `to_str(x)` or `\"${x}\"`".to_string())
            }
            _ => None,
        };
        let hint = match (conversion, ctx) {
            (Some(c), Some(ctx)) => Some(format!("{c}. {ctx}")),
            (c, ctx) => c.or(ctx),
        };
        let atom = self.atoms.get(&span.key()).copied();
        let d = self.err(
            "E_TYPE_MISMATCH",
            format!(
                "type mismatch: expected `{}`, found `{}`",
                e.display(),
                f.display()
            ),
            span,
        );
        d.fix_hint = hint;
        match (&e, &f) {
            // Not for `a / b`: there the conversion belongs inside.
            (Ty::Float, Ty::Int) => to_float_edit(d, span, atom),
            (Ty::Option(inner), t) if **inner == *t => {
                d.insert_before(span, "some (").insert_after(span, ")");
            }
            (Ty::Result(o, r), t) if **o == *t && o != r => {
                d.insert_before(span, "ok (").insert_after(span, ")");
            }
            _ => {}
        }
        e
    }

    // ---- Declarations ----

    fn type_names(&self) -> Vec<String> {
        ["Int", "Float", "Bool", "Str", "Unit", "List", "Map"]
            .iter()
            .map(|s| s.to_string())
            .chain(self.structs.keys().cloned())
            .chain(self.enums.keys().cloned())
            .collect()
    }

    fn resolve_type(&mut self, te: &TypeExpr, span: Span) -> Ty {
        match te {
            TypeExpr::Unit => Ty::Unit,
            TypeExpr::Named(name) => match name.as_str() {
                "Int" => Ty::Int,
                "Float" => Ty::Float,
                "Bool" => Ty::Bool,
                "Str" => Ty::Str,
                "Unit" => Ty::Unit,
                other if self.type_params.iter().any(|p| p == other) => Ty::Param(other.to_string()),
                other if self.structs.contains_key(other) => {
                    self.record_dep(format!("type:{other}"));
                    Ty::Struct(other.to_string())
                }
                other if self.enums.contains_key(other) => {
                    self.record_dep(format!("enum:{other}"));
                    Ty::Enum(other.to_string())
                }
                other => {
                    let names = self.type_names();
                    let hint = hints::unknown_type(other, names.iter().map(String::as_str))
                        .unwrap_or_else(|| {
                            "Built-in types are `Int`, `Float`, `Bool`, `Str`, `Unit`, `List[T]`, `Map[K, V]`, `T?`, and `T ! E`; declare others with `type` or `enum`".to_string()
                        });
                    let places: Vec<Span> = self
                        .type_refs
                        .iter()
                        .filter(|(n, at)| n == other && at.file == span.file && span.start <= at.start && at.end <= span.end)
                        .map(|(_, at)| *at)
                        .collect();
                    let d = self.err_hint("E_UNKNOWN_TYPE", format!("unknown type `{other}`"), span, hint);
                    if let Some(new) = hints::renamed_type(other) {
                        for at in places {
                            d.edit(at, new);
                        }
                    }
                    Ty::Unknown
                }
            },
            TypeExpr::List(inner) => Ty::list(self.resolve_type(inner, span)),
            TypeExpr::Map(k, v) => {
                let mut kt = self.resolve_type(k, span);
                if !self.check_key_type(&kt, span) {
                    kt = Ty::Unknown; // already reported: stay quiet at every use
                }
                Ty::Map(Box::new(kt), Box::new(self.resolve_type(v, span)))
            }
            TypeExpr::Option(inner) => Ty::option(self.resolve_type(inner, span)),
            TypeExpr::Result(ok, err) => {
                Ty::result(self.resolve_type(ok, span), self.resolve_type(err, span))
            }
        }
    }

    fn check_key_type(&mut self, k: &Ty, span: Span) -> bool {
        if let Ty::Param(p) = k {
            if !self.key_params.contains(p) {
                self.err_hint(
                    "E_MAP_KEY_TYPE",
                    format!("not every type can be a map key, so `{p}` cannot be one here"),
                    span,
                    format!("A type parameter can be a key only if the function's header says so, e.g. `m: Map[{p}, Int]`; otherwise take `List[Str]` keys as a parameter"),
                );
                return false;
            }
            return true;
        }
        let ok = matches!(k, Ty::Str | Ty::Int | Ty::Bool | Ty::Unknown | Ty::Var(_));
        if !ok {
            self.err_hint(
                "E_MAP_KEY_TYPE",
                format!("map keys must be `Str`, `Int`, or `Bool`, found `{}`", k.display()),
                span,
                "Use a stable identifier as the key, e.g. `to_str(value)` or an `id` field",
            );
        }
        ok
    }

    fn register_declarations(&mut self, prog: &Program) {
        // First pass: claim names so recursive / out-of-order references resolve.
        let mut names: BTreeMap<String, &'static str> = BTreeMap::new();
        let mut tests = BTreeSet::new();
        for item in &prog.items {
            let (name, span, kind) = (item.name(), item.span(), item.kind_name());
            self.block_id = item.block_id();
            if let Item::Test(_) = item {
                if !tests.insert(name.to_string()) {
                    self.err_hint(
                        "E_DUPLICATE_TEST",
                        format!("duplicate test name \"{name}\""),
                        span,
                        "Block IDs must be unique: rename one of the tests",
                    );
                }
                continue;
            }
            let is_type = matches!(item, Item::Type(_) | Item::Enum(_));
            if (is_type && self.type_names().iter().any(|t| t == name)) || names.contains_key(name) {
                let other = names.get(name).copied().unwrap_or("built-in type");
                let code = match kind {
                    "fn" => "E_DUPLICATE_FN",
                    "const" => "E_DUPLICATE_CONST",
                    _ => "E_DUPLICATE_TYPE",
                };
                self.err_hint(
                    code,
                    format!("`{name}` is already defined as a {other}"),
                    span,
                    "Top-level names must be unique across the file and its imports: rename or remove one",
                );
                continue;
            }
            if matches!(item, Item::Fn(_)) && (builtins::is_builtin(name) || name == "old") {
                let sigs: Vec<String> = builtins::lookup(name)
                    .iter()
                    .map(|b| format!("`{}`", b.signature()))
                    .collect();
                let hint = if sigs.is_empty() {
                    "`old(expr)` is reserved for `ensure` clauses; pick another name".to_string()
                } else {
                    format!("Call the built-in directly ({}) or pick another name", sigs.join(" / "))
                };
                self.err_hint(
                    "E_SHADOW_BUILTIN",
                    format!("`{name}` is a built-in function and cannot be redefined"),
                    span,
                    hint,
                );
                continue;
            }
            names.insert(name.to_string(), kind);
            self.check_name_case(item);
            match item {
                Item::Type(t) => {
                    let sig = StructSig {
                        name: t.name.clone(),
                        fields: Vec::new(),
                        has_invariant: !t.invariants.is_empty(),
                    };
                    self.structs.insert(t.name.clone(), sig);
                }
                Item::Enum(e) => {
                    let sig = EnumSig {
                        name: e.name.clone(),
                        variants: Vec::new(),
                    };
                    self.enums.insert(e.name.clone(), sig);
                }
                _ => {}
            }
        }

        // Second pass: resolve struct fields, enum variants, consts, and function signatures.
        for item in &prog.items {
            self.block_id = item.block_id();
            self.deps.entry(self.block_id.clone()).or_default();
            match item {
                Item::Type(t) => {
                    let fields = self.resolve_fields(&t.fields, "field");
                    if let Some(sig) = self.structs.get_mut(&t.name) {
                        sig.fields = fields;
                    }
                }
                Item::Enum(e) => {
                    let mut variants: Vec<(String, Vec<(String, Ty)>)> = Vec::new();
                    for v in &e.variants {
                        if variants.iter().any(|(n, _)| n == &v.name) {
                            self.err(
                                "E_DUPLICATE_VARIANT",
                                format!("duplicate variant `{}` in enum `{}`", v.name, e.name),
                                v.span,
                            );
                        }
                        let fields = self.resolve_fields(&v.fields, "payload field");
                        variants.push((v.name.clone(), fields));
                    }
                    if variants.is_empty() {
                        self.err_hint(
                            "E_EMPTY_ENUM",
                            format!("enum `{}` has no variants, so no value of it can exist", e.name),
                            e.span,
                            "Add at least one variant",
                        );
                    }
                    if let Some(sig) = self.enums.get_mut(&e.name) {
                        sig.variants = variants;
                    }
                }
                Item::Const(c) => {
                    let cty = self.resolve_type(&c.ty, c.span);
                    self.consts.entry(c.name.clone()).or_insert(cty);
                }
                Item::Fn(f) => {
                    self.type_params = f.type_params.clone();
                    self.key_params = f.type_params.iter().cloned().collect();
                    let mut params: Vec<(String, Ty, bool)> = Vec::new();
                    for p in &f.params {
                        if p.name != "_" && params.iter().any(|(n, _, _)| n == &p.name) {
                            self.err(
                                "E_DUPLICATE_PARAM",
                                format!("duplicate parameter `{}`", p.name),
                                p.span,
                            );
                        }
                        let pty = self.resolve_type(&p.ty, p.span);
                        params.push((p.name.clone(), pty, p.is_inout));
                    }
                    let ret = self.resolve_type(&f.ret_ty, f.span);
                    let mut key_params = BTreeSet::new();
                    for t in params.iter().map(|(_, t, _)| t).chain([&ret]) {
                        t.any(&mut |t| {
                            if let Ty::Map(k, _) = t {
                                k.collect_params(&mut key_params);
                            }
                            false
                        });
                    }
                    self.check_type_params(f, &params);
                    self.type_params.clear();
                    if f.name == "main" {
                        let ret_ok = matches!(&ret, Ty::Unit | Ty::Unknown)
                            || matches!(&ret, Ty::Result(ok, _) if **ok == Ty::Unit);
                        if !params.is_empty() || !ret_ok || !f.type_params.is_empty() {
                            self.err_hint(
                                "E_MAIN_SIGNATURE",
                                "`main` takes no parameters and returns `Unit` or `Unit ! E`",
                                f.span,
                                "Write `fn main() uses io` or `fn main() -> Unit ! Str uses io`; read command-line arguments with `args()` (`uses env`)",
                            );
                        }
                    }
                    self.fns.entry(f.name.clone()).or_insert(FnSig {
                        name: f.name.clone(),
                        type_params: f.type_params.clone(),
                        key_params,
                        params,
                        ret,
                        capabilities: f.capabilities.iter().copied().collect(),
                        signature: format_fn_signature(f),
                    });
                }
                Item::Test(_) => {}
            }
        }
        self.block_id.clear();
    }

    /// `T(x: 1)` builds a record and `f(x: 1)` calls a function, so the first letter must tell
    /// them apart.
    fn check_name_case(&mut self, item: &Item) {
        let name = item.name();
        let upper = name.starts_with(|c: char| c.is_ascii_uppercase());
        let (wants_upper, what) = match item {
            Item::Type(_) | Item::Enum(_) => (true, "type"),
            Item::Fn(_) => (false, "function"),
            Item::Const(_) | Item::Test(_) => return,
        };
        if upper != wants_upper {
            let (first, rest) = name.split_at(1);
            let (case, first) = if wants_upper {
                ("an upper-case", first.to_uppercase())
            } else {
                ("a lower-case", first.to_lowercase())
            };
            let hint = match rest.trim_start_matches('_') {
                "" => "Pick a descriptive name".to_string(),
                rest if first == "_" => format!("Rename it, e.g. `{rest}`"),
                _ => format!("Rename it to `{first}{rest}`"),
            };
            if !name.starts_with('_') || wants_upper {
                self.err_hint("E_NAME_CASE", format!("{what} `{name}` must start with {case} letter"), item.span(), hint);
            }
        }
    }

    fn check_type_params(&mut self, f: &FnDecl, params: &[(String, Ty, bool)]) {
        let mut used = BTreeSet::new();
        params.iter().for_each(|(_, t, _)| t.collect_params(&mut used));
        for p in &f.type_params {
            if self.type_names().contains(p) {
                self.err_hint(
                    "E_TYPE_PARAM",
                    format!("type parameter `{p}` has the name of an existing type"),
                    f.span,
                    "Use a short name of its own, such as `T`",
                );
            } else if !used.contains(p) {
                self.err_hint(
                    "E_TYPE_PARAM",
                    format!("type parameter `{p}` does not appear in any parameter of `{}`", f.name),
                    f.span,
                    format!("Calls find `{p}` from their arguments: use it in a parameter type or remove it"),
                );
            }
        }
    }

    fn resolve_fields(&mut self, fields: &[FieldDecl], what: &str) -> Vec<(String, Ty)> {
        let mut out: Vec<(String, Ty)> = Vec::new();
        for f in fields {
            if out.iter().any(|(n, _)| n == &f.name) {
                self.err(
                    "E_DUPLICATE_FIELD",
                    format!("duplicate {what} `{}`", f.name),
                    f.span,
                );
            }
            let fty = self.resolve_type(&f.ty, f.span);
            out.push((f.name.clone(), fty));
        }
        out
    }

    /// Rejects types no finite value can inhabit, such as `type Node` with a field `next: Node`.
    fn check_type_sizes(&mut self, prog: &Program) {
        fn inhabited(t: &Ty, ok: &BTreeSet<String>) -> bool {
            match t {
                Ty::Struct(n) | Ty::Enum(n) => ok.contains(n),
                Ty::Result(a, b) => inhabited(a, ok) || inhabited(b, ok),
                _ => true,
            }
        }
        let mut ok = BTreeSet::new();
        loop {
            let before = ok.len();
            for (n, s) in &self.structs {
                if s.fields.iter().all(|(_, t)| inhabited(t, &ok)) {
                    ok.insert(n.clone());
                }
            }
            for (n, e) in &self.enums {
                let any = e
                    .variants
                    .iter()
                    .any(|(_, fs)| fs.iter().all(|(_, t)| inhabited(t, &ok)));
                if any || e.variants.is_empty() {
                    ok.insert(n.clone());
                }
            }
            if ok.len() == before {
                break;
            }
        }
        for item in &prog.items {
            if matches!(item, Item::Type(_) | Item::Enum(_)) && !ok.contains(item.name()) {
                self.block_id = item.block_id();
                self.err_hint(
                    "E_RECURSIVE_TYPE",
                    format!("`{}` always contains another `{}`, so no value of it can ever be built", item.name(), item.name()),
                    item.span(),
                    "Make the recursive field optional (`next: Node?`), a list (`children: List[Node]`), or add a non-recursive enum variant",
                );
            }
        }
        self.block_id.clear();
    }

    fn check_const_cycles(&mut self, prog: &Program) {
        // Each cycle is reported once, at its first constant.
        let mut cycles: Vec<(String, BTreeSet<String>)> = Vec::new();
        for item in &prog.items {
            let Item::Const(c) = item else { continue };
            let id = item.block_id();
            let mut seen = BTreeSet::new();
            let mut queue = vec![id.clone()];
            while let Some(cur) = queue.pop() {
                for d in self.deps.get(&cur).into_iter().flatten() {
                    if (d.starts_with("const:") || d.starts_with("fn:")) && seen.insert(d.clone()) {
                        queue.push(d.clone());
                    }
                }
            }
            let known = cycles.iter().any(|(root, reach)| reach.contains(&id) && seen.contains(root));
            if seen.contains(&id) && !known {
                cycles.push((id.clone(), seen));
                self.block_id = id;
                self.err_hint(
                    "E_CONST_CYCLE",
                    format!("the value of `{}` depends on itself", c.name),
                    c.span,
                    "Break the cycle by giving one of the constants a literal value",
                );
            }
        }
        self.block_id.clear();
    }

    // ---- Items ----

    fn check_item(&mut self, item: &Item) {
        self.block_id = item.block_id();
        self.ret = RetCtx::None;
        self.declared_caps.clear();
        self.used_caps.clear();
        self.loop_depth = 0;
        self.lambda_base = None;
        self.in_ensure = false;
        self.type_params.clear();
        self.key_params.clear();
        self.scopes = vec![HashMap::new()];
        self.subst.clear();
        self.item_types.clear();
        self.let_sites.clear();
        self.key_sites.clear();
        self.show_sites.clear();
        self.type_arg_sites.clear();
        let errors_before = self.errors.len();

        match item {
            Item::Const(c) => {
                self.ret = RetCtx::Const;
                let expected = self.consts.get(&c.name).cloned().unwrap_or(Ty::Unknown);
                let found = self.check_expr(&c.value, Some(&expected));
                self.expect(&expected, &found, c.value.span);
            }
            Item::Fn(f) => self.check_fn(f),
            Item::Test(t) => {
                // Tests run in a simulated world, so every effect is harmless.
                self.declared_caps = Capability::ALL.iter().copied().collect();
                for p in &t.params {
                    let ty = self.resolve_type(&p.ty, p.span);
                    self.define_var(&p.name, ty, false, VarKind::Param, p.span);
                }
                self.ret = RetCtx::Contract;
                for r in &t.requires {
                    self.check_contract(&r.cond);
                }
                self.ret = RetCtx::Test;
                self.push_scope();
                self.check_stmts(&t.body);
                self.pop_scope();
            }
            Item::Type(t) if !t.invariants.is_empty() => {
                self.ret = RetCtx::Contract;
                let fields = self.structs.get(&t.name).map(|s| s.fields.clone()).unwrap_or_default();
                for (name, ty) in fields {
                    // Not `define_var`: a field may share its name with a constant.
                    let info = VarInfo {
                        ty,
                        is_mut: false,
                        kind: VarKind::Binding,
                        span: Span::default(),
                        read: true,
                        mutated: false,
                    };
                    self.scopes[0].insert(name, info);
                }
                for i in &t.invariants {
                    self.check_contract(&i.cond);
                }
            }
            Item::Type(_) | Item::Enum(_) => {}
        }
        while !self.scopes.is_empty() {
            self.pop_scope();
        }
        let in_signature = self.errors.iter().any(|e| e.block_id.as_ref() == Some(&self.block_id));
        self.finish_inference(in_signature || self.errors.len() > errors_before);
        self.block_id.clear();
    }

    /// Solves the item: evaluates postponed constraints and stores final node types.
    fn finish_inference(&mut self, had_errors: bool) {
        for (k, span) in std::mem::take(&mut self.key_sites) {
            let k = self.zonk(&k);
            self.check_key_type(&k, span);
        }
        for (t, span) in std::mem::take(&mut self.show_sites) {
            if self.zonk(&t) == Ty::Unit {
                self.err_hint(
                    "E_UNIT_VALUE",
                    "this expression produces no value (`Unit`), so it cannot be displayed or compared",
                    span,
                    "Call it as its own statement and use a value here",
                );
            }
        }
        let mut reported = had_errors;
        for (t, span, name) in std::mem::take(&mut self.let_sites) {
            let t = self.zonk(&t);
            if t.has_var() && !reported {
                reported = true;
                let example = match &t {
                    Ty::List(_) => "List[Int]",
                    Ty::Map(_, _) => "Map[Str, Int]",
                    Ty::Option(_) => "Int?",
                    Ty::Result(_, _) => "Int ! Str",
                    _ => "Int",
                };
                self.err_hint(
                    "E_TYPE_ANNOTATION_NEEDED",
                    format!("cannot infer the full type of `{name}` (known so far: `{}`)", t.display()),
                    span,
                    format!("Annotate the binding, e.g. `{name}: {example} = ...`"),
                );
            }
        }
        for (t, span, what) in std::mem::take(&mut self.type_arg_sites) {
            if self.zonk(&t).has_var() && !reported {
                reported = true;
                self.err_hint(
                    "E_TYPE_ANNOTATION_NEEDED",
                    format!("cannot tell which type {what} stands for in this call"),
                    span,
                    "Bind the argument first with an explicit type: `let items: List[Int] = []`",
                );
            }
        }
        for (span, t) in std::mem::take(&mut self.item_types) {
            let t = self.zonk(&t);
            if t.has_var() && !reported {
                reported = true;
                self.err_hint(
                    "E_TYPE_ANNOTATION_NEEDED",
                    format!("cannot infer the type of this expression (known so far: `{}`)", t.display()),
                    span,
                    "Bind it first with an explicit type: `let value: <Type> = ...`",
                );
            }
            self.span_types.insert(span.key(), t);
        }
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let Some(sig) = self.fns.get(&f.name).cloned() else {
            return;
        };
        if sig.signature != format_fn_signature(f) {
            return; // duplicate definition, already reported
        }
        self.type_params = sig.type_params.clone();
        self.key_params = sig.key_params.clone();
        self.declared_caps = sig.capabilities.clone();
        for ((pname, pty, is_inout), p) in sig.params.iter().zip(&f.params) {
            let kind = if *is_inout { VarKind::InoutParam } else { VarKind::Param };
            self.define_var(pname, pty.clone(), *is_inout, kind, p.span);
        }

        self.ret = RetCtx::Contract;
        for req in &f.requires {
            self.check_contract(&req.cond);
            if let Some(err_e) = &req.else_err {
                let (want, ctx) = match &sig.ret {
                    Ty::Result(_, err_ty) => ((**err_ty).clone(), "`require ... else <value>` returns `err <value>` from this function"),
                    _ => (Ty::Str, "`require ... else <message>` needs a `Str` message in a function that cannot fail"),
                };
                let et = self.check_expr(err_e, Some(&want));
                self.expect_with(&want, &et, err_e.span, Some(ctx.to_string()));
            }
        }
        if !f.ensures.is_empty() {
            self.push_scope();
            // `result` is the unwrapped `T` for `T ! E` (failed calls skip `ensure`).
            let result_ty = match &sig.ret {
                Ty::Result(ok_ty, _) => (**ok_ty).clone(),
                other => other.clone(),
            };
            self.define_var("result", result_ty, false, VarKind::Binding, Span::default());
            self.in_ensure = true;
            for ens in &f.ensures {
                self.check_contract(&ens.cond);
            }
            self.in_ensure = false;
            self.pop_scope();
        }

        self.ret = RetCtx::Fn(sig.ret.clone());
        // Parameters share the function's scope; locals of the body live in a nested one.
        self.push_scope();
        if sig.ret == Ty::Unit {
            self.check_stmts(&f.body);
        } else {
            let end = f.body.last().map(|s| s.span()).unwrap_or(f.span);
            self.check_value_block(&f.body, &sig.ret, end, true);
        }
        self.pop_scope();
        self.warn_unused_caps(&f.capabilities, f.span);
    }

    fn check_contract(&mut self, cond: &Expr) {
        let t = self.check_expr(cond, Some(&Ty::Bool));
        self.expect(&Ty::Bool, &t, cond.span);
    }

    fn warn_unused_caps(&mut self, declared: &[Capability], span: Span) {
        for cap in declared {
            if !self.used_caps.contains(cap) {
                self.warn(
                    "W_UNUSED_CAPABILITY",
                    format!("capability `{}` is declared but never used", cap.as_str()),
                    span,
                    format!("Remove `{}` from the `uses` clause", cap.as_str()),
                );
            }
        }
    }

    // ---- Scopes ----

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        let Some(scope) = self.scopes.pop() else { return };
        let mut vars: Vec<(String, VarInfo)> = scope.into_iter().collect();
        vars.sort_by_key(|(_, v)| v.span.key());
        for (name, v) in vars {
            if name.starts_with('_') || v.span.is_synthetic() {
                continue;
            }
            if !v.read && !(v.kind == VarKind::InoutParam && v.mutated) {
                let msg = if v.mutated {
                    format!("`{name}` is assigned but its value is never read")
                } else {
                    format!("`{name}` is never used")
                };
                self.warn(
                    "W_UNUSED_VAR",
                    msg,
                    v.span,
                    format!("Remove it, use it, or rename it to `_{name}` if that is intended"),
                );
            } else if v.is_mut && !v.mutated {
                let hint = match v.kind {
                    VarKind::InoutParam => format!("Remove `inout` from `{name}`"),
                    _ => format!("Declare it with `let {name} = ...`"),
                };
                self.warn(
                    "W_UNUSED_MUT",
                    format!("`{name}` is mutable but never changed"),
                    v.span,
                    hint,
                );
            }
        }
    }

    fn define_var(&mut self, name: &str, ty: Ty, is_mut: bool, kind: VarKind, span: Span) {
        if name == "_" {
            return;
        }
        if let Some(old) = self.peek_var(name) {
            let at = if old.span.is_synthetic() {
                String::new()
            } else {
                format!(" (line {})", old.span.line)
            };
            let hint = match (old.is_mut, kind) {
                (true, VarKind::Local) => format!(
                    "To change the existing variable write `{name} = ...` without `let`/`mut`; for a new value pick another name"
                ),
                (false, VarKind::Local) => format!(
                    "Pick a new name, or declare the first `{name}` with `mut` and assign `{name} = ...`"
                ),
                _ => "Pick a new name: inside one function a name always means one thing".to_string(),
            };
            self.err_hint(
                "E_SHADOW",
                format!("`{name}` is already defined in this function{at}"),
                span,
                hint,
            );
        } else if self.consts.contains_key(name)
            || self.enums.contains_key(name)
            || self.structs.contains_key(name)
        {
            self.err_hint(
                "E_SHADOW",
                format!("`{name}` is already the name of a top-level block"),
                span,
                "Pick a different local name",
            );
        }
        let info = VarInfo {
            ty,
            is_mut,
            kind,
            span,
            read: false,
            mutated: false,
        };
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), info);
        }
    }

    fn peek_var(&self, name: &str) -> Option<&VarInfo> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn read_var(&mut self, name: &str) -> Option<Ty> {
        let v = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name))?;
        v.read = true;
        let t = v.ty.clone();
        Some(self.zonk(&t))
    }

    fn visible_names(&self) -> Vec<String> {
        self.scopes
            .iter()
            .flat_map(|s| s.keys().cloned())
            .chain(self.consts.keys().cloned())
            .collect()
    }

    fn undefined_var(&mut self, name: &str, span: Span) {
        let variant_of = self.enum_with(name);
        let rename = match &variant_of {
            Some((en, true)) => Some(format!("{en}.{name}")),
            Some(_) => None,
            None => hints::renamed_var(name).map(str::to_string),
        };
        let variant_of = variant_of.map(|(en, _)| en);
        let hint = if name == "_" {
            Some("`_` discards a value and cannot be read".to_string())
        } else if let Some(en) = variant_of {
            Some(format!("Enum variants are always qualified: `{en}.{name}`"))
        } else if self.fns.contains_key(name) || builtins::is_builtin(name) {
            Some(format!("`{name}` is a function: call it as `{name}(...)`, or wrap it in a pipeline lambda `|x| {name}(x)`"))
        } else if self.structs.contains_key(name) || self.enums.contains_key(name) {
            Some(format!("`{name}` is a type: build a value with `{name}(field: value)` or `{name}.Variant`"))
        } else {
            let names = self.visible_names();
            hints::unknown_var(name, names.iter().map(String::as_str))
        };
        let hint = hint.unwrap_or_else(|| {
            let mut vars: Vec<String> = self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
            vars.sort();
            if vars.is_empty() {
                format!("Declare it first: `let {name} = ...`")
            } else {
                format!("Declare it first: `let {name} = ...`. Visible here: `{}`", vars.join("`, `"))
            }
        });
        let d = self.err("E_UNDEFINED_VAR", format!("undefined variable `{name}`"), span);
        d.fix_hint = Some(hint);
        if let Some(new) = rename {
            d.edit_word(span, name, new);
        }
    }

    /// An enum with this variant, and whether it is the only one.
    fn enum_with(&self, variant: &str) -> Option<(String, bool)> {
        let mut all = self.enums.values().filter(|e| e.variants.iter().any(|(v, _)| v == variant));
        let first = all.next()?.name.clone();
        Some((first, all.next().is_none()))
    }

    /// Checks that the variable under `place` may be modified here, and marks it as modified.
    fn mutate_place_root(&mut self, place: &Expr, span: Span, how: &str) {
        let Some(name) = place.place_root().map(str::to_string) else {
            return;
        };
        let lambda_base = self.lambda_base;
        let found = self
            .scopes
            .iter_mut()
            .enumerate()
            .rev()
            .find_map(|(depth, s)| s.get_mut(&name).map(|v| (depth, v)));
        let Some((depth, v)) = found else {
            if self.consts.contains_key(&name) {
                self.err_hint(
                    "E_IMMUTABLE_ASSIGN",
                    format!("cannot {how} constant `{name}`"),
                    span,
                    format!("Copy it into a local first: `mut local = {name}`"),
                );
            }
            return;
        };
        v.mutated = true;
        let (is_mut, kind, declared) = (v.is_mut, v.kind, v.span);
        if !is_mut {
            v.mutated = false;
            let hint = match kind {
                VarKind::Param => format!(
                    "Declare the parameter as `inout {name}: ...` to change the caller's value, or copy it: `mut local = {name}`"
                ),
                VarKind::Binding => format!("Loop, pattern and lambda variables are read-only; copy it: `mut local = {name}`"),
                _ => format!("Declare it as mutable: `mut {name} = ...`"),
            };
            let code = if how == "assign to" { "E_IMMUTABLE_ASSIGN" } else { "E_IMMUTABLE_INOUT" };
            let d = self.err_hint(code, format!("cannot {how} immutable binding `{name}`"), span, hint);
            if kind == VarKind::Local {
                d.edit_word(declared, "let", "mut");
            }
        } else if lambda_base.map_or(false, |base| depth < base) {
            self.err_hint(
                "E_LAMBDA_MUTATION",
                format!("a pipeline lambda cannot modify the outer variable `{name}`"),
                span,
                "Pipelines only transform values: use `fold`, or a `for` loop when you need to update variables",
            );
        }
    }

    // ---- Capabilities ----

    fn require_capability(&mut self, cap: Capability, callee: &str, span: Span) {
        self.used_caps.insert(cap);
        if matches!(self.ret, RetCtx::Contract) {
            self.err_hint(
                "E_IMPURE_CONTRACT",
                format!("`{callee}` needs capability `{}`, but contracts must be pure", cap.as_str()),
                span,
                "Contracts may only read parameters, constants and `result`; move the effect into the body",
            );
        } else if matches!(self.ret, RetCtx::Const) {
            self.err_hint(
                "E_CAPABILITY_MISSING",
                format!("`{callee}` needs capability `{}`, but constants must be pure", cap.as_str()),
                span,
                "Compute this value inside a function that declares the capability",
            );
        } else if !self.declared_caps.contains(&cap) {
            let id = self.block_id.clone();
            let name = id.trim_start_matches("fn:");
            let hint = format!(
                "Add `uses {}` to the header of `fn {name}`, or keep `{name}` pure and move this call to its caller",
                cap.as_str()
            );
            self.err_hint(
                "E_CAPABILITY_MISSING",
                format!(
                    "calling `{callee}` requires capability `{}`, which is not declared on `{id}`",
                    cap.as_str()
                ),
                span,
                hint,
            );
        }
    }

    // ---- Statements ----

    fn report_unreachable(&mut self, prev: &Stmt, stmt: &Stmt) {
        self.err_hint(
            "E_UNREACHABLE_CODE",
            format!("this code can never run: line {} always leaves the block first", prev.span().line),
            stmt.span(),
            "Remove it, or move it above the `return`/`break`/`continue`",
        );
    }

    /// Checks statements whose values are not used.
    fn check_stmts(&mut self, stmts: &[Stmt]) {
        for (i, s) in stmts.iter().enumerate() {
            if i > 0 && stmt_diverges(&stmts[i - 1]) {
                self.report_unreachable(&stmts[i - 1], s);
            }
            self.check_stmt(s);
        }
    }

    fn check_scoped_stmts(&mut self, stmts: &[Stmt]) {
        self.push_scope();
        self.check_stmts(stmts);
        self.pop_scope();
    }

    /// Checks a block whose last statement provides a value of type `expected`.
    fn check_value_block(&mut self, stmts: &[Stmt], expected: &Ty, span: Span, fn_tail: bool) {
        let Some((last, init)) = stmts.split_last() else {
            return self.missing_value(expected, span, fn_tail);
        };
        self.check_stmts(init);
        if let Some(prev) = init.last() {
            if stmt_diverges(prev) {
                self.report_unreachable(prev, last);
            }
        }
        match last {
            Stmt::Expr(e) => {
                let found = self.check_expr(e, Some(expected));
                if !stmt_diverges(last) {
                    let exp = self.zonk(expected);
                    if fn_tail && found == Ty::Unit && !matches!(exp, Ty::Unit | Ty::Unknown | Ty::Var(_)) {
                        return self.missing_value(expected, e.span, fn_tail);
                    }
                    self.expect(expected, &found, e.span);
                }
            }
            Stmt::If {
                branches,
                else_body: Some(eb),
                ..
            } => {
                for (cond, body) in branches {
                    self.check_cond(cond);
                    self.push_scope();
                    self.check_value_block(body, expected, last.span(), fn_tail);
                    self.pop_scope();
                }
                self.push_scope();
                self.check_value_block(eb, expected, last.span(), fn_tail);
                self.pop_scope();
            }
            other => {
                self.check_stmt(other);
                if !stmt_diverges(other) {
                    self.missing_value(expected, other.span(), fn_tail);
                }
            }
        }
    }

    fn missing_value(&mut self, expected: &Ty, span: Span, fn_tail: bool) {
        let exp = self.zonk(expected);
        if matches!(exp, Ty::Unknown) || (!fn_tail && self.unify(&exp, &Ty::Unit)) {
            return;
        }
        let hint = match &exp {
            Ty::Result(ok, _) if **ok == Ty::Unit => "End the block with `ok ()`".to_string(),
            _ => format!("End every path with a value of type `{0}`, e.g. `return <{0}>`", exp.display()),
        };
        let (code, msg) = if fn_tail {
            let name = self.block_id.trim_start_matches("fn:").to_string();
            (
                "E_MISSING_RETURN",
                format!("function `{name}` must return `{}`, but this path ends without a value", exp.display()),
            )
        } else {
            (
                "E_MISSING_VALUE",
                format!("this arm must produce `{}`, but ends without a value", exp.display()),
            )
        };
        self.err_hint(code, msg, span, hint);
    }

    fn check_cond(&mut self, cond: &Expr) {
        let cty = self.check_expr(cond, Some(&Ty::Bool));
        self.expect_with(
            &Ty::Bool,
            &cty,
            cond.span,
            Some("Conditions must be `Bool`; compare explicitly, e.g. `x != 0`, `not is_empty(list)`, `is_some(opt)`".to_string()),
        );
    }

    fn check_loop_body(&mut self, body: &[Stmt], var: Option<(&str, Ty, Span)>) {
        self.loop_depth += 1;
        self.push_scope();
        if let Some((name, ty, span)) = var {
            self.define_var(name, ty, false, VarKind::Binding, span);
        }
        self.check_stmts(body);
        self.pop_scope();
        self.loop_depth -= 1;
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Comment(_) => {}
            Stmt::Let {
                name,
                ty,
                value,
                is_mut,
                span,
            } => {
                let declared = ty.as_ref().map(|te| self.resolve_type(te, *span));
                let found = self.check_expr(value, declared.as_ref());
                let final_ty = match declared {
                    Some(d) => self.expect(&d, &found, value.span),
                    None => found,
                };
                if final_ty == Ty::Unit && name != "_" {
                    self.err_hint(
                        "E_UNIT_VALUE",
                        format!("`{name}` would hold `Unit`: the right-hand side produces no value"),
                        value.span,
                        "Call it as its own statement, without `let`",
                    );
                }
                if name != "_" {
                    self.let_sites.push((final_ty.clone(), *span, name.clone()));
                }
                self.define_var(name, final_ty, *is_mut, VarKind::Local, *span);
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => {
                let target_ty = self.check_place(target, *op != AssignOp::Assign);
                self.mutate_place_root(target, *span, "assign to");
                let rhs_ty = self.check_expr(value, Some(&target_ty));
                let t = self.expect(&target_ty, &rhs_ty, value.span);
                if let Some(bin) = op.bin_op() {
                    self.check_arith(bin, &t, *span);
                }
                self.check_exclusive(&[target, value], *span);
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    self.check_cond(cond);
                    self.check_scoped_stmts(body);
                }
                if let Some(eb) = else_body {
                    self.check_scoped_stmts(eb);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.check_cond(cond);
                self.check_loop_body(body, None);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                span,
                ..
            } => {
                for e in [start, end] {
                    let t = self.check_expr(e, Some(&Ty::Int));
                    self.expect(&Ty::Int, &t, e.span);
                }
                self.check_exclusive(&[start, end], *span);
                self.check_loop_body(body, Some((var, Ty::Int, *span)));
            }
            Stmt::ForIn {
                var,
                iter,
                body,
                span,
            } => {
                let ity = self.check_expr(iter, None);
                let elem = self.fresh();
                let elem_ty = if self.unify(&Ty::list(elem.clone()), &ity) {
                    self.zonk(&elem)
                } else {
                    let hint = match ity {
                        Ty::Map(_, _) => "Iterate over the keys: `for key in map_keys(m)`",
                        Ty::Str => "Iterate over characters or lines: `for ch in chars(text)`, `for line in lines(text)`",
                        Ty::Int => "Count with a range: `for i in 0..n`",
                        _ => "`for x in items` needs a `List[T]`",
                    };
                    self.err_hint(
                        "E_NOT_ITERABLE",
                        format!("cannot iterate over `{}`", ity.display()),
                        iter.span,
                        hint,
                    );
                    Ty::Unknown
                };
                self.check_loop_body(body, Some((var, elem_ty, *span)));
            }
            Stmt::Return { value, span } => self.check_return(value.as_ref(), *span),
            Stmt::Assert { cond, message, .. } => {
                self.check_cond(cond);
                if let Some(m) = message {
                    let mty = self.check_expr(m, Some(&Ty::Str));
                    self.expect(&Ty::Str, &mty, m.span);
                }
            }
            Stmt::Break(span) | Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.err_hint(
                        "E_LOOP_CONTROL",
                        "`break` or `continue` used outside of a loop",
                        *span,
                        "Use `return` to leave a function; pipeline lambdas have no loop to control",
                    );
                }
            }
            Stmt::Expr(Expr {
                kind: ExprKind::Match { scrutinee, arms },
                span,
            }) => {
                let sty = self.check_expr(scrutinee, None);
                self.check_match_arms(&sty, arms, None, *span);
                self.item_types.push((*span, Ty::Unit));
            }
            Stmt::Expr(e) => {
                let t = self.check_expr(e, None);
                self.check_discarded(e, &t);
            }
        }
    }

    fn check_return(&mut self, value: Option<&Expr>, span: Span) {
        if self.lambda_base.is_some() {
            self.err_hint(
                "E_RETURN_IN_LAMBDA",
                "`return` is not allowed inside a pipeline lambda",
                span,
                "The lambda's value is its expression: drop `return`; to leave the function early use a `for` loop",
            );
        }
        let expected = match &self.ret {
            RetCtx::Fn(t) => t.clone(),
            RetCtx::Test | RetCtx::None => Ty::Unit,
            RetCtx::Contract | RetCtx::Const => {
                self.err("E_RETURN_CONTEXT", "`return` is not allowed in contracts or constants", span);
                Ty::Unknown
            }
        };
        match value {
            Some(v) => {
                let found = self.check_expr(v, Some(&expected));
                self.expect(&expected, &found, v.span);
            }
            None if !matches!(expected, Ty::Unit | Ty::Unknown) => {
                let hint = match &expected {
                    Ty::Result(ok, _) if **ok == Ty::Unit => "Write `return ok ()`".to_string(),
                    t => format!("Write `return <{}>`", t.display()),
                };
                self.err_hint(
                    "E_RETURN_VALUE_REQUIRED",
                    format!("bare `return` in a function returning `{}`", expected.display()),
                    span,
                    hint,
                );
            }
            None => {}
        }
    }

    /// A value that is computed and silently dropped is almost always a mistake.
    fn check_discarded(&mut self, e: &Expr, ty: &Ty) {
        if matches!(ty, Ty::Unit | Ty::Unknown) {
            return;
        }
        let text = shorten(&format_expr_flat(e));
        if matches!(ty, Ty::Result(_, _)) {
            self.err_hint(
                "E_UNUSED_RESULT",
                format!("`{text}` can fail (`{}`), but its result is ignored", ty.display()),
                e.span,
                format!("Propagate with `{text}?`, handle it with `match`, or discard it on purpose with `let _ = {text}`"),
            );
            return;
        }
        if self.has_effects(e) {
            return;
        }
        let hint = match &e.kind {
            ExprKind::Binary { op: BinOp::Eq, .. } => {
                "`==` compares; use `=` to assign, or `assert` to check".to_string()
            }
            ExprKind::Unary { op: UnaryOp::Neg, .. } | ExprKind::ListLit(_) => {
                "A new line starts a new statement: to continue an expression, end the previous line with the operator".to_string()
            }
            ExprKind::Call { callee, args }
                if args.len() == 2 && matches!(callee.as_str(), "concat") =>
            {
                "`concat` returns a new list: assign it, e.g. `list = concat(list, more)`".to_string()
            }
            _ => "Return it, assign it, or remove it (only the last expression of a block is its value)".to_string(),
        };
        self.err_hint(
            "E_UNUSED_VALUE",
            format!("the value of `{text}` (`{}`) is computed but never used", ty.display()),
            e.span,
            hint,
        );
    }

    /// Does evaluating `e` do something beyond producing a value?
    fn has_effects(&self, e: &Expr) -> bool {
        let mut hit = false;
        walk_expr(e, &mut |x| {
            let (callee, args) = match &x.kind {
                ExprKind::Call { callee, args } => (callee, args),
                ExprKind::Pipe {
                    stage: PipeStage::Call { callee, extra_args },
                    ..
                } => (callee, extra_args),
                _ => return,
            };
            hit |= args.iter().any(|a| a.is_inout)
                || self.fns.get(callee).map_or(false, |f| !f.capabilities.is_empty())
                || builtins::lookup(callee).iter().any(|b| b.capability().is_some());
        });
        hit
    }

    /// Type of an assignable place; a plain variable being overwritten does not count as read.
    fn check_place(&mut self, place: &Expr, reads: bool) -> Ty {
        let ty = match &place.kind {
            ExprKind::Ident(name) if !reads => match self.peek_var(name).map(|v| v.ty.clone()) {
                Some(t) => self.zonk(&t),
                None => match self.consts.get(name).cloned() {
                    Some(t) => t,
                    None => {
                        let names = self.visible_names();
                        let similar = hints::closest(name, names.iter().map(String::as_str))
                            .map(|n| format!(" (or did you mean `{n}`?)"))
                            .unwrap_or_default();
                        self.err_hint(
                            "E_UNDEFINED_VAR",
                            format!("cannot assign to undefined variable `{name}`"),
                            place.span,
                            format!("Declare it first: `mut {name} = ...`{similar}"),
                        );
                        Ty::Unknown
                    }
                },
            },
            ExprKind::Field { base, field } => {
                let bty = self.check_place(base, false);
                self.field_type(&bty, field, place.span)
            }
            ExprKind::Index { base, index } => {
                let bty = self.check_place(base, false);
                self.check_not_negative(base, index);
                self.index_type(&bty, index, place.span, true)
            }
            _ => self.check_expr(place, None),
        };
        self.item_types.push((place.span, ty.clone()));
        ty
    }

    fn field_type(&mut self, base_ty: &Ty, field: &str, span: Span) -> Ty {
        match base_ty {
            Ty::Struct(sname) => {
                let Some(sig) = self.structs.get(sname).cloned() else {
                    return Ty::Unknown;
                };
                if let Some((_, fty)) = sig.fields.iter().find(|(n, _)| n == field) {
                    return fty.clone();
                }
                self.unknown_field(&sig, field, span);
                Ty::Unknown
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                let hint = match other {
                    Ty::Option(_) => "Unwrap it first with `match` or `unwrap_or(value, fallback)`".to_string(),
                    Ty::Result(_, _) => "Unwrap it first with `?` or `match`".to_string(),
                    Ty::Enum(e) => format!("Read an enum payload with `match value case {e}.Variant(x) => ... end`"),
                    Ty::List(_) | Ty::Str | Ty::Map(_, _) if matches!(field, "len" | "length" | "size") => {
                        "Use `len(value)`".to_string()
                    }
                    Ty::Var(_) => "Annotate the binding's type so its fields are known".to_string(),
                    _ => "Only `type` records have fields".to_string(),
                };
                self.err_hint(
                    "E_FIELD_ON_NON_STRUCT",
                    format!("cannot access field `.{field}` on `{}`", other.display()),
                    span,
                    hint,
                );
                Ty::Unknown
            }
        }
    }

    fn unknown_field(&mut self, sig: &StructSig, field: &str, span: Span) {
        let known: Vec<&str> = sig.fields.iter().map(|(n, _)| n.as_str()).collect();
        let guess = hints::did_you_mean(field, known.iter().copied())
            .map(|h| format!("{h} "))
            .unwrap_or_default();
        self.err_hint(
            "E_UNKNOWN_FIELD",
            format!("type `{}` has no field `{field}`", sig.name),
            span,
            format!("{guess}Fields of `{}`: {}", sig.name, known.join(", ")),
        );
    }

    /// `xs[-1]`, `get(xs, -1)`, `slice(xs, -3, len(xs))`: positions never count from the end.
    fn check_not_negative(&mut self, list: &Expr, position: &Expr) {
        let ExprKind::Unary { op: UnaryOp::Neg, expr } = &position.kind else {
            return;
        };
        let ExprKind::IntLit(n) = expr.kind else {
            return;
        };
        let simple = list.place_root().is_some();
        let from_end = format!("len({}) - {n}", if simple { crate::fmt::format_expr_flat(list) } else { "xs".to_string() });
        let d = self.err_hint(
            "E_NEGATIVE_INDEX",
            format!("position {} is before the first element; positions do not count from the end", -n),
            position.span,
            format!("Write `{from_end}`"),
        );
        if simple {
            d.edit(position.span, from_end);
        }
    }

    fn index_type(&mut self, base_ty: &Ty, index: &Expr, span: Span, assigning: bool) -> Ty {
        if let Ty::Map(_, _) = base_ty {
            self.check_expr(index, None);
            let hint = if assigning {
                "Insert or replace with `map_set(inout m, key, value)`"
            } else {
                "Look up with `map_get(m, key)`, which returns `V?`"
            };
            self.err_hint("E_INDEX_TYPE", "maps are not indexed with `[...]`", span, hint);
            return Ty::Unknown;
        }
        let ity = self.check_expr(index, Some(&Ty::Int));
        self.expect(&Ty::Int, &ity, index.span);
        match base_ty {
            Ty::List(elem) => (**elem).clone(),
            Ty::Unknown => Ty::Unknown,
            other => {
                let hint = match other {
                    Ty::Str => "Use `char_at(text, i)` (returns `Str?`) or `slice(text, start, end)`",
                    Ty::Option(_) | Ty::Result(_, _) => "Unwrap it first with `match`, `unwrap_or`, or `?`",
                    _ => "Only `List[T]` is indexed with `[i]`",
                };
                self.err_hint(
                    "E_INDEX_TYPE",
                    format!("cannot index into `{}` with `[i]`", other.display()),
                    span,
                    hint,
                );
                Ty::Unknown
            }
        }
    }

    // ---- Exclusivity ----

    /// Law of exclusivity: a variable passed `inout` in one operand may not appear in any sibling
    /// operand, so results never depend on evaluation order.
    fn check_exclusive(&mut self, operands: &[&Expr], span: Span) {
        self.check_exclusive_from(Vec::new(), operands, span);
    }

    /// `inout_roots` holds the operands that are themselves passed `inout`, by index.
    fn check_exclusive_from(&mut self, mut inout_roots: Vec<(usize, String)>, operands: &[&Expr], span: Span) {
        for (i, e) in operands.iter().enumerate() {
            walk_expr(e, &mut |x| {
                let args = match &x.kind {
                    ExprKind::Call { args, .. } => args,
                    ExprKind::Pipe {
                        stage: PipeStage::Call { extra_args, .. },
                        ..
                    } => extra_args,
                    _ => return,
                };
                for a in args.iter().filter(|a| a.is_inout) {
                    if let Some(r) = a.expr.place_root() {
                        inout_roots.push((i, r.to_string()));
                    }
                }
            });
        }
        for (i, name) in inout_roots {
            let conflict = operands
                .iter()
                .enumerate()
                .any(|(j, e)| i != j && mentions(e, &name));
            if conflict {
                self.alias_error(&name, span);
                return;
            }
        }
    }

    fn alias_error(&mut self, name: &str, span: Span) {
        self.err_hint(
            "E_ALIAS_INOUT",
            format!("`{name}` is passed `inout` and also accessed elsewhere in the same expression"),
            span,
            format!("Split it into two statements: read `{name}` into a `let` first, then make the `inout` call"),
        );
    }

    // ---- Expressions ----

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let expected = expected.map(|t| self.zonk(t));
        let ty = self.infer_expr(expr, expected.as_ref());
        let ty = self.zonk(&ty);
        self.item_types.push((expr.span, ty.clone()));
        let literal = |e: &Expr| match e.kind {
            ExprKind::IntLit(n) => Some(n),
            _ => None,
        };
        let atom = match &expr.kind {
            ExprKind::IntLit(n) => Some(Some(*n)),
            ExprKind::Unary { op: UnaryOp::Neg, expr } => literal(expr).and_then(i64::checked_neg).map(Some),
            ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Call { .. } => Some(None),
            _ => None,
        };
        if let Some(a) = atom {
            self.atoms.insert(expr.span.key(), a);
        }
        ty
    }

    /// Checks `e` against `want` and reports a mismatch at `e`.
    fn check_against(&mut self, e: &Expr, want: &Ty) -> Ty {
        let t = self.check_expr(e, Some(want));
        self.expect(want, &t, e.span)
    }

    fn infer_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match &expr.kind {
            ExprKind::UnitLit => Ty::Unit,
            ExprKind::IntLit(_) => Ty::Int,
            ExprKind::FloatLit(_) => Ty::Float,
            ExprKind::BoolLit(_) => Ty::Bool,
            ExprKind::StrLit(_) => Ty::Str,
            ExprKind::InterpStr(parts) => {
                let mut operands = Vec::new();
                for p in parts {
                    if let InterpPart::Expr(sub) = p {
                        let t = self.check_expr(sub, None);
                        self.show_sites.push((t, sub.span));
                        operands.push(sub);
                    }
                }
                self.check_exclusive(&operands, expr.span);
                Ty::Str
            }
            ExprKind::NoneLit => match expected {
                Some(Ty::Option(inner)) => Ty::Option(inner.clone()),
                _ => Ty::option(self.fresh()),
            },
            ExprKind::Ident(name) => {
                if let Some(t) = self.read_var(name) {
                    t
                } else if let Some(cty) = self.consts.get(name).cloned() {
                    self.record_dep(format!("const:{name}"));
                    cty
                } else {
                    self.undefined_var(name, expr.span);
                    Ty::Unknown
                }
            }
            ExprKind::ListLit(elems) => {
                let elem_ty = match expected {
                    Some(Ty::List(inner)) => (**inner).clone(),
                    _ => self.fresh(),
                };
                for e in elems {
                    self.check_against(e, &elem_ty);
                }
                self.check_exclusive(&elems.iter().collect::<Vec<_>>(), expr.span);
                Ty::list(elem_ty)
            }
            ExprKind::MapLit(entries) => {
                let (kt, vt) = match expected {
                    Some(Ty::Map(k, v)) => ((**k).clone(), (**v).clone()),
                    _ => (self.fresh(), self.fresh()),
                };
                let mut seen: Vec<&ExprKind> = Vec::new();
                for (k, v) in entries {
                    self.check_against(k, &kt);
                    self.check_against(v, &vt);
                    if matches!(k.kind, ExprKind::StrLit(_) | ExprKind::IntLit(_) | ExprKind::BoolLit(_)) {
                        if seen.contains(&&k.kind) {
                            self.err_hint(
                                "E_DUPLICATE_KEY",
                                format!("key `{}` appears twice in this map", format_expr_flat(k)),
                                k.span,
                                "Remove one of the entries",
                            );
                        }
                        seen.push(&k.kind);
                    }
                }
                if let Some((k, _)) = entries.first() {
                    self.key_sites.push((kt.clone(), k.span));
                }
                let operands: Vec<&Expr> = entries.iter().flat_map(|(k, v)| [k, v]).collect();
                self.check_exclusive(&operands, expr.span);
                Ty::Map(Box::new(kt), Box::new(vt))
            }
            ExprKind::OkWrap(inner) => {
                let (ok, err) = match expected {
                    Some(Ty::Result(o, e)) => (Some((**o).clone()), (**e).clone()),
                    _ => (None, self.fresh()),
                };
                let t = self.check_expr(inner, ok.as_ref());
                Ty::result(t, err)
            }
            ExprKind::ErrWrap(inner) => {
                let (ok, err) = match expected {
                    Some(Ty::Result(o, e)) => ((**o).clone(), Some((**e).clone())),
                    _ => (self.fresh(), None),
                };
                let t = self.check_expr(inner, err.as_ref());
                Ty::result(ok, t)
            }
            ExprKind::SomeWrap(inner) => {
                let hint = match expected {
                    Some(Ty::Option(t)) => Some((**t).clone()),
                    _ => None,
                };
                let t = self.check_expr(inner, hint.as_ref());
                Ty::option(t)
            }
            ExprKind::Unary { op: UnaryOp::Neg, expr: sub } => {
                let t = self.check_expr(sub, expected);
                match t {
                    Ty::Int | Ty::Float | Ty::Unknown => t,
                    Ty::Var(_) => self.need_annotation(sub.span),
                    other => {
                        self.err(
                            "E_UNARY_NEG",
                            format!("unary `-` cannot be applied to `{}`", other.display()),
                            expr.span,
                        );
                        Ty::Unknown
                    }
                }
            }
            ExprKind::Unary { op: UnaryOp::Not, expr: sub } => {
                self.check_cond(sub);
                Ty::Bool
            }
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(*op, lhs, rhs, expr.span),
            ExprKind::Try(inner) => self.check_try(inner, expr.span),
            ExprKind::Field { base, field } => {
                if let ExprKind::Ident(name) = &base.kind {
                    if self.peek_var(name).is_none() && !self.consts.contains_key(name) {
                        if let Some(esig) = self.enums.get(name).cloned() {
                            return self.check_unit_variant(&esig, field, expr.span);
                        }
                    }
                }
                let bty = self.check_expr(base, None);
                self.field_type(&bty, field, expr.span)
            }
            ExprKind::Index { base, index } => {
                let bty = self.check_expr(base, None);
                let t = self.index_type(&bty, index, expr.span, false);
                self.check_not_negative(base, index);
                self.check_exclusive(&[base, index], expr.span);
                t
            }
            ExprKind::StructInit { type_name, fields } => {
                self.check_struct_init(type_name, fields, expr.span)
            }
            ExprKind::WithUpdate { base, updates } => {
                let bty = self.check_expr(base, expected);
                match &bty {
                    Ty::Struct(sname) => {
                        if let Some(sig) = self.structs.get(sname).cloned() {
                            self.check_named_fields(&sig, updates);
                        }
                    }
                    Ty::Unknown => {}
                    other => {
                        self.err_hint(
                            "E_WITH_NON_STRUCT",
                            format!("`with (...)` updates a record, found `{}`", other.display()),
                            expr.span,
                            "Unwrap or bind the record first",
                        );
                    }
                }
                let mut operands: Vec<&Expr> = vec![base];
                operands.extend(updates.iter().map(|(_, e)| e));
                self.check_exclusive(&operands, expr.span);
                bty
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => self.check_enum_init(enum_name, variant, args, expr.span),
            ExprKind::Call { callee, args } => {
                if args.is_empty() {
                    if let Some(s) = self.structs.get(callee) {
                        if s.fields.is_empty() {
                            self.record_dep(format!("type:{callee}"));
                            return Ty::Struct(callee.clone());
                        }
                    }
                }
                let refs: Vec<&CallArg> = args.iter().collect();
                self.check_call(callee, &refs, expected, expr.span)
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                self.check_cond(cond);
                let want = expected.cloned().unwrap_or_else(|| self.fresh());
                self.check_against(then_expr, &want);
                self.check_against(else_expr, &want)
            }
            ExprKind::Match { scrutinee, arms } => {
                let sty = self.check_expr(scrutinee, None);
                let want = expected.cloned().unwrap_or_else(|| self.fresh());
                self.check_match_arms(&sty, arms, Some(&want), expr.span);
                if arms.iter().all(|a| diverges(&a.body)) && self.zonk(&want).has_var() {
                    return Ty::Unit;
                }
                want
            }
            ExprKind::Pipe { lhs, stage } => self.check_pipe(lhs, stage, expected, expr.span),
        }
    }

    fn need_annotation(&mut self, span: Span) -> Ty {
        self.err_hint(
            "E_TYPE_ANNOTATION_NEEDED",
            "the type of this value is not known yet",
            span,
            "Annotate the binding it comes from, e.g. `let xs: List[Int] = []`",
        );
        Ty::Unknown
    }

    /// `+ - * / %` on two operands of type `t`.
    fn check_arith(&mut self, op: BinOp, t: &Ty, span: Span) -> Ty {
        let ok = match op {
            BinOp::Add => matches!(t, Ty::Int | Ty::Float | Ty::Str),
            BinOp::Mod => matches!(t, Ty::Int),
            _ => matches!(t, Ty::Int | Ty::Float),
        };
        if ok || *t == Ty::Unknown {
            return t.clone();
        }
        if let Ty::Var(_) = t {
            return self.need_annotation(span);
        }
        let hint = match (op, t) {
            (BinOp::Add, Ty::List(_)) => "Join lists with `concat(a, b)`, or append one element with `push(inout list, value)`",
            (_, Ty::Option(_) | Ty::Result(_, _)) => "Unwrap both operands first with `?`, `match`, or `unwrap_or`",
            (_, Ty::Param(_)) => PARAM_HINT,
            (BinOp::Mul, Ty::Str) => "Repeat text with `join(repeat(text, n), \"\")`",
            _ => "Arithmetic works on `Int` and `Float`; `+` also joins `Str`",
        };
        self.err_hint(
            "E_BIN_OP",
            format!("`{}` cannot be applied to `{}`", op.as_str(), t.display()),
            span,
            hint,
        );
        Ty::Unknown
    }

    fn check_binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, span: Span) -> Ty {
        if matches!(op, BinOp::And | BinOp::Or) {
            self.check_cond(lhs);
            self.check_cond(rhs);
            return Ty::Bool;
        }
        let lt = self.check_expr(lhs, None);
        let rt = self.check_expr(rhs, Some(&lt));
        self.check_exclusive(&[lhs, rhs], span);
        if !self.unify(&lt, &rt) {
            // One error about the pair; blaming a single side would suggest contradictory fixes.
            let (l, r) = (self.zonk(&lt), self.zonk(&rt));
            let hint = operand_hint(op, (lhs, &l), (rhs, &r));
            let (la, ra) = (self.atoms.get(&lhs.span.key()).copied(), self.atoms.get(&rhs.span.key()).copied());
            let d = self.err_hint(
                "E_BIN_OP",
                format!(
                    "`{}` needs two operands of the same type, found `{}` and `{}`",
                    op.as_str(),
                    l.display(),
                    r.display()
                ),
                span,
                hint,
            );
            let plain = |t: &Ty| matches!(t, Ty::Int | Ty::Float | Ty::Bool);
            let equality = matches!(op, BinOp::Eq | BinOp::Ne);
            match (&l, &r) {
                (Ty::Int, Ty::Float) => to_float_edit(d, lhs.span, la),
                (Ty::Float, Ty::Int) => to_float_edit(d, rhs.span, ra),
                (Ty::Str, t) if op == BinOp::Add && plain(t) => {
                    d.insert_before(rhs.span, "to_str(").insert_after(rhs.span, ")");
                }
                (t, Ty::Str) if op == BinOp::Add && plain(t) => {
                    d.insert_before(lhs.span, "to_str(").insert_after(lhs.span, ")");
                }
                (Ty::Option(a), b) if equality && **a == *b => {
                    d.insert_before(rhs.span, "some (").insert_after(rhs.span, ")");
                }
                (Ty::Result(a, _), b) if equality && **a == *b => {
                    d.insert_before(rhs.span, "ok (").insert_after(rhs.span, ")");
                }
                _ => {}
            }
            return match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => Ty::Unknown,
                _ => Ty::Bool,
            };
        }
        let t = self.zonk(&lt);
        match op {
            BinOp::Eq | BinOp::Ne => {
                self.show_sites.push((t, span));
                Ty::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                match t {
                    Ty::Int | Ty::Float | Ty::Str | Ty::Unknown => {}
                    Ty::Var(_) => {
                        self.need_annotation(span);
                    }
                    other => {
                        self.err_hint(
                            "E_CMP_OP",
                            format!("`{}` cannot order `{}`", op.as_str(), other.display()),
                            span,
                            match other {
                                Ty::Param(_) => PARAM_HINT,
                                _ => "Only `Int`, `Float`, and `Str` are ordered; compare a field instead",
                            },
                        );
                    }
                }
                Ty::Bool
            }
            _ => self.check_arith(op, &t, span),
        }
    }

    fn check_try(&mut self, inner: &Expr, span: Span) -> Ty {
        let ity = self.check_expr(inner, None);
        let (value, err) = match &ity {
            Ty::Result(ok, err) => ((**ok).clone(), Some((**err).clone())),
            Ty::Option(some) => ((**some).clone(), None),
            Ty::Unknown => return Ty::Unknown,
            other => {
                self.err_hint(
                    "E_TRY_NON_FALLIBLE",
                    format!("`?` needs `T ! E` or `T?`, found `{}`", other.display()),
                    span,
                    "This value cannot fail: remove the `?`",
                );
                return other.clone();
            }
        };
        let ret = match &self.ret {
            RetCtx::Fn(t) => t.clone(),
            RetCtx::Test => return value, // the test fails
            ctx => {
                let (place, hint) = match ctx {
                    RetCtx::Const => ("a constant", "Use `unwrap_or(value, fallback)`"),
                    _ => ("a contract", "Use `is_ok(...)`, `is_some(...)`, or `unwrap_or(value, fallback)`"),
                };
                self.err_hint(
                    "E_TRY_INCOMPATIBLE",
                    format!("`?` cannot be used in {place}: there is no caller to return to"),
                    span,
                    hint,
                );
                return value;
            }
        };
        match (&err, &ret) {
            (Some(e), Ty::Result(_, fn_err)) => {
                let ctx = format!(
                    "`?` returns the error as is, but this function fails with `{}`; convert it with `match`",
                    fn_err.display()
                );
                self.expect_with(fn_err, e, span, Some(ctx));
            }
            (None, Ty::Option(_)) | (_, Ty::Unknown) => {}
            (Some(e), other) => {
                let hint = format!(
                    "Change the return type to `{} ! {}`, or handle the error with `match` / `unwrap_or`",
                    if matches!(other, Ty::Option(_) | Ty::Result(_, _)) { "T".to_string() } else { other.display() },
                    e.display()
                );
                self.err_hint(
                    "E_TRY_INCOMPATIBLE",
                    format!("`?` would return `err` from a function that returns `{}`", other.display()),
                    span,
                    hint,
                );
            }
            (None, other) => {
                self.err_hint(
                    "E_TRY_INCOMPATIBLE",
                    format!("`?` on an optional would return `none` from a function that returns `{}`", other.display()),
                    span,
                    "Use `unwrap_or(value, fallback)` or `match value case some(x) => ... case none => ... end`",
                );
            }
        }
        value
    }

    fn check_unit_variant(&mut self, esig: &EnumSig, variant: &str, span: Span) -> Ty {
        self.record_dep(format!("enum:{}", esig.name));
        match esig.variants.iter().find(|(n, _)| n == variant) {
            Some((_, fields)) if !fields.is_empty() => {
                self.err_hint(
                    "E_ENUM_ARGS_MISSING",
                    format!("variant `{}.{variant}` carries {} value(s)", esig.name, fields.len()),
                    span,
                    format!("Write `{}`", variant_form(&esig.name, variant, fields)),
                );
            }
            Some(_) => {}
            None => self.unknown_variant(esig, variant, span),
        }
        Ty::Enum(esig.name.clone())
    }

    fn unknown_variant(&mut self, esig: &EnumSig, variant: &str, span: Span) {
        let forms: Vec<String> = esig
            .variants
            .iter()
            .map(|(n, fs)| variant_form(&esig.name, n, fs))
            .collect();
        self.err_hint(
            "E_UNKNOWN_VARIANT",
            format!("enum `{}` has no variant `{variant}`", esig.name),
            span,
            format!("Variants: {}", forms.join(", ")),
        );
    }

    fn check_enum_init(
        &mut self,
        enum_name: &str,
        variant: &str,
        args: &[(Option<String>, Expr)],
        span: Span,
    ) -> Ty {
        let Some(esig) = self.enums.get(enum_name).cloned() else {
            for (_, a) in args {
                self.check_expr(a, None);
            }
            if self.peek_var(enum_name).is_some() || self.consts.contains_key(enum_name) {
                self.err_hint(
                    "E_METHOD_CALL",
                    format!("Blocks has no method calls (`{enum_name}.{variant}(...)`)"),
                    span,
                    hints::unknown_fn(variant, std::iter::empty())
                        .unwrap_or_else(|| format!("Call a function instead: `{variant}({enum_name}, ...)`")),
                );
            } else {
                let names = self.type_names();
                self.err("E_UNKNOWN_TYPE", format!("unknown enum `{enum_name}`"), span)
                    .fix_hint = hints::did_you_mean(enum_name, names.iter().map(String::as_str))
                    .or_else(|| Some("There are no namespaces: call imported functions directly by name".to_string()));
            }
            return Ty::Unknown;
        };
        self.record_dep(format!("enum:{enum_name}"));
        let Some((_, fields)) = esig.variants.iter().find(|(n, _)| n == variant) else {
            for (_, a) in args {
                self.check_expr(a, None);
            }
            self.unknown_variant(&esig, variant, span);
            return Ty::Enum(enum_name.to_string());
        };
        if args.len() != fields.len() {
            let hint = if fields.is_empty() {
                format!("Write `{enum_name}.{variant}` without parentheses")
            } else {
                format!("Write `{}`", variant_form(enum_name, variant, fields))
            };
            self.err_hint(
                "E_ENUM_ARITY",
                format!(
                    "variant `{enum_name}.{variant}` takes {} value(s), found {}",
                    fields.len(),
                    args.len()
                ),
                span,
                hint,
            );
        }
        for (i, (label, a)) in args.iter().enumerate() {
            let Some((fname, fty)) = fields.get(i) else {
                self.check_expr(a, None);
                continue;
            };
            if let Some(l) = label {
                if l != fname {
                    self.err_hint(
                        "E_ENUM_FIELD_LABEL",
                        format!("argument {} of `{enum_name}.{variant}` is not called `{l}`", i + 1),
                        a.span,
                        format!("Write `{}`", variant_form(enum_name, variant, fields)),
                    );
                }
            }
            self.check_against(a, fty);
        }
        self.check_exclusive(&args.iter().map(|(_, e)| e).collect::<Vec<_>>(), span);
        Ty::Enum(enum_name.to_string())
    }

    fn check_named_fields(&mut self, sig: &StructSig, fields: &[(String, Expr)]) -> BTreeSet<String> {
        let mut provided = BTreeSet::new();
        for (fname, fexpr) in fields {
            if !provided.insert(fname.clone()) {
                self.err(
                    "E_DUPLICATE_FIELD",
                    format!("field `{fname}` of `{}` is given twice", sig.name),
                    fexpr.span,
                );
            }
            match sig.fields.iter().find(|(n, _)| n == fname) {
                Some((_, fty)) => {
                    let t = self.check_expr(fexpr, Some(fty));
                    let ctx = format!("Field `{}.{fname}` has type `{}`", sig.name, fty.display());
                    self.expect_with(fty, &t, fexpr.span, Some(ctx));
                }
                None => {
                    self.check_expr(fexpr, None);
                    self.unknown_field(sig, fname, fexpr.span);
                }
            }
        }
        provided
    }

    fn check_struct_init(&mut self, type_name: &str, fields: &[(String, Expr)], span: Span) -> Ty {
        let Some(sig) = self.structs.get(type_name).cloned() else {
            for (_, e) in fields {
                self.check_expr(e, None);
            }
            let names = self.type_names();
            self.err("E_UNKNOWN_TYPE", format!("unknown type `{type_name}`"), span)
                .fix_hint = hints::unknown_type(type_name, names.iter().map(String::as_str));
            return Ty::Unknown;
        };
        self.record_dep(format!("type:{type_name}"));
        let provided = self.check_named_fields(&sig, fields);
        let missing: Vec<String> = sig
            .fields
            .iter()
            .filter(|(n, _)| !provided.contains(n))
            .map(|(n, t)| format!("{n}: <{}>", t.display()))
            .collect();
        if !missing.is_empty() {
            self.err_hint(
                "E_MISSING_FIELD",
                format!("`{type_name}(...)` is missing {} field(s)", missing.len()),
                span,
                format!("Add `{}`", missing.join(", ")),
            );
        }
        self.check_exclusive(&fields.iter().map(|(_, e)| e).collect::<Vec<_>>(), span);
        Ty::Struct(type_name.to_string())
    }

    // ---- Calls ----

    fn check_call(
        &mut self,
        callee: &str,
        args: &[&CallArg],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let own = args
            .iter()
            .enumerate()
            .filter(|(_, a)| a.is_inout)
            .filter_map(|(i, a)| a.expr.place_root().map(|r| (i, r.to_string())))
            .collect();
        self.check_exclusive_from(own, &args.iter().map(|a| &a.expr).collect::<Vec<_>>(), span);
        if let Some(sig) = self.fns.get(callee).cloned() {
            self.record_dep(format!("fn:{callee}"));
            for cap in &sig.capabilities {
                self.require_capability(*cap, callee, span);
            }
            self.check_swapped(callee, &sig, args, span);
            if sig.type_params.is_empty() {
                self.check_args(callee, &sig.signature, &sig.params, args, None, span);
                return sig.ret;
            }
            let vars: HashMap<String, Ty> =
                sig.type_params.iter().map(|p| (p.clone(), self.fresh())).collect();
            let params: Vec<(String, Ty, bool)> =
                sig.params.iter().map(|(n, t, i)| (n.clone(), t.substitute(&vars), *i)).collect();
            let ret = sig.ret.substitute(&vars);
            if let Some(e) = expected {
                if !e.has_unknown() && self.could_unify(&ret, e) {
                    self.unify(&ret, e);
                }
            }
            self.check_args(callee, &sig.signature, &params, args, None, span);
            for p in &sig.type_params {
                let t = vars[p].clone();
                if sig.key_params.contains(p) {
                    self.key_sites.push((t.clone(), span));
                }
                self.type_arg_sites.push((t, span, format!("`{p}` of `{callee}`")));
            }
            return ret;
        }
        if callee == "old" {
            return self.check_old(args, span);
        }
        let overloads = builtins::lookup(callee);
        if overloads.is_empty() {
            self.undefined_fn(callee, args, span);
            return Ty::Unknown;
        }
        self.check_builtin(callee, overloads, args, expected, span)
    }

    /// `transfer(to, from)` for `fn transfer(from, to)`: the names say that two arguments are swapped.
    fn check_swapped(&mut self, callee: &str, sig: &FnSig, args: &[&CallArg], span: Span) {
        // Tests and recursive calls swap on purpose often enough (symmetry, Euclid, Hanoi).
        if !matches!(self.ret, RetCtx::Fn(_)) || self.block_id == format!("fn:{callee}") {
            return;
        }
        let name_of = |i: usize| match args.get(i).map(|a| (&a.name, &a.expr.kind)) {
            Some((None, ExprKind::Ident(n) | ExprKind::Field { field: n, .. })) if n.len() > 1 => Some(n),
            _ => None,
        };
        for (i, (pi, _, _)) in sig.params.iter().enumerate() {
            for (j, (pj, _, _)) in sig.params.iter().enumerate().skip(i + 1) {
                if name_of(i) == Some(pj) && name_of(j) == Some(pi) {
                    self.err_hint(
                        "E_SWAPPED_ARGS",
                        format!("arguments `{pj}` and `{pi}` are swapped: `{callee}` takes `{pi}` before `{pj}`"),
                        span,
                        format!(
                            "Swap them; if the swap is intended, say so with names: `{callee}({pi}: {pj}, {pj}: {pi})`. Signature: `{}`",
                            sig.signature
                        ),
                    );
                }
            }
        }
    }

    fn check_args(
        &mut self,
        callee: &str,
        signature: &str,
        params: &[(String, Ty, bool)],
        args: &[&CallArg],
        first_ty: Option<Ty>,
        span: Span,
    ) {
        if args.len() != params.len() {
            self.err_hint(
                "E_ARITY",
                format!("`{callee}` takes {} argument(s), found {}", params.len(), args.len()),
                span,
                format!("Signature: `{signature}`"),
            );
            if let (true, [only], Some(d)) = (callee == "range", args, self.last_error()) {
                d.insert_before(only.span, "0, ");
            }
        }
        for (i, arg) in args.iter().enumerate() {
            let Some((pname, pty, inout)) = params.get(i) else {
                self.check_expr(&arg.expr, None);
                continue;
            };
            if let Some(name) = arg.name.as_ref().filter(|n| *n != pname) {
                let known = params.iter().any(|(n, _, _)| n == name);
                self.err_hint(
                    "E_NAMED_ARGS",
                    if known {
                        format!("named argument `{name}` is out of order: `{callee}` expects `{pname}` here")
                    } else {
                        format!("`{callee}` has no parameter `{name}`; `{pname}` is expected here")
                    },
                    arg.span,
                    format!("Give the arguments in the order of `{signature}`"),
                );
            }
            if *inout && !arg.is_inout {
                self.err_hint(
                    "E_MISSING_INOUT",
                    format!("`{callee}` changes its argument `{pname}` in place, so the call must say `inout`"),
                    arg.span,
                    format!("Write `{callee}({}inout {}{})`",
                        if i > 0 { "..., " } else { "" },
                        shorten(&format_expr_flat(&arg.expr)),
                        if args.len() > i + 1 { ", ..." } else { "" }),
                );
                if arg.expr.place_root().is_some() {
                    if let Some(d) = self.last_error() {
                        d.insert_before(arg.expr.span, "inout ");
                    }
                }
            } else if arg.is_inout && !*inout {
                self.err_hint(
                    "E_UNEXPECTED_INOUT",
                    format!("parameter `{pname}` of `{callee}` is read-only"),
                    arg.span,
                    "Remove `inout` from this argument",
                );
                if let Some(d) = self.last_error().filter(|_| arg.name.is_none()) {
                    d.edit(Span { end: arg.expr.span.start, ..arg.span }, "");
                }
            }
            let aty = match (i, &first_ty) {
                (0, Some(t)) => t.clone(),
                _ if arg.is_inout && arg.expr.place_root().is_some() => self.check_place(&arg.expr, true),
                _ => self.check_expr(&arg.expr, Some(pty)),
            };
            let ctx = format!("`{pname}` in `{signature}`");
            self.expect_with(pty, &aty, arg.expr.span, Some(ctx));
            if arg.is_inout {
                if matches!(self.ret, RetCtx::Contract) {
                    self.err_hint(
                        "E_IMPURE_CONTRACT",
                        "contracts cannot modify variables",
                        arg.span,
                        "Contracts may only read; compute the changed value in the body",
                    );
                }
                if arg.expr.place_root().is_some() {
                    self.mutate_place_root(&arg.expr, arg.span, "pass as `inout`");
                } else {
                    self.err_hint(
                        "E_INOUT_MUST_BE_VAR",
                        "an `inout` argument must be a mutable variable, field, or element",
                        arg.span,
                        "Bind the value to a `mut` variable first",
                    );
                }
            }
        }
    }

    fn check_old(&mut self, args: &[&CallArg], span: Span) -> Ty {
        if !self.in_ensure {
            self.err_hint(
                "E_OLD_CONTEXT",
                "`old(...)` is only available inside `ensure`",
                span,
                "To compare with an earlier value in a body, save it first: `let before = ...`",
            );
        }
        let [arg] = args else {
            self.err_hint("E_ARITY", "`old` takes exactly one expression", span, "Write `old(len(items))`");
            return Ty::Unknown;
        };
        // Evaluated at function entry: only parameters exist there.
        let inner = self.scopes.split_off(1);
        let was = std::mem::replace(&mut self.in_ensure, false);
        let t = self.check_expr(&arg.expr, None);
        self.in_ensure = was;
        self.scopes.extend(inner);
        t
    }

    fn undefined_fn(&mut self, callee: &str, args: &[&CallArg], span: Span) {
        for a in args {
            self.check_expr(&a.expr, None);
        }
        if let Some(s) = self.structs.get(callee).cloned() {
            let form: Vec<String> = s.fields.iter().map(|(n, _)| format!("{n}: ...")).collect();
            self.err_hint(
                "E_STRUCT_POSITIONAL",
                format!("record `{callee}` must be built with named fields"),
                span,
                format!("Write `{callee}({})`", form.join(", ")),
            );
            if args.len() == s.fields.len() && args.iter().all(|a| a.name.is_none() && !a.is_inout) {
                if let Some(d) = self.last_error() {
                    for (a, (field, _)) in args.iter().zip(&s.fields) {
                        d.insert_before(a.span, format!("{field}: "));
                    }
                }
            }
            return;
        }
        let variant_of = self.enum_with(callee);
        let rename = match &variant_of {
            Some((en, true)) => Some(format!("{en}.{callee}")),
            Some(_) => None,
            None if self.peek_var(callee).is_some() => None,
            None => hints::renamed_fn(callee).map(str::to_string),
        };
        let hint = match variant_of.map(|(en, _)| en) {
            Some(en) => Some(format!("Enum variants are always qualified: `{en}.{callee}(...)`")),
            None if self.peek_var(callee).is_some() => {
                Some(format!("`{callee}` is a variable; functions are not values in Blocks"))
            }
            None => {
                let known: Vec<String> = self
                    .fns
                    .keys()
                    .cloned()
                    .chain(builtins::all().iter().map(|b| b.decl.name.clone()))
                    .collect();
                hints::unknown_fn(callee, known.iter().map(String::as_str)).or_else(|| {
                    Some(format!("Define `fn {callee}(...)`, import it, or see `blocks guide` for built-ins"))
                })
            }
        };
        let d = self.err("E_UNDEFINED_FN", format!("undefined function `{callee}`"), span);
        d.fix_hint = hint;
        if let Some(new) = rename {
            d.edit_word(span, callee, new);
        }
    }

    fn check_builtin(
        &mut self,
        callee: &str,
        overloads: &'static [&'static Builtin],
        args: &[&CallArg],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        if let Some(cap) = overloads[0].capability() {
            self.require_capability(cap, callee, span);
        }
        if overloads[0].group == "world" && !matches!(self.ret, RetCtx::Test) {
            self.err_hint(
                "E_TEST_ONLY",
                format!("`{callee}` controls the simulated world of a test and does not exist outside of `test` blocks"),
                span,
                "Call it in the `test` block, before the function under test",
            );
        }
        // Overloads of one name differ only in the type of their first parameter.
        let mut first_ty = None;
        let mut chosen = overloads[0];
        if overloads.len() > 1 || hints::for_map(callee).is_some() {
            if let Some(a) = args.first() {
                let same_ret = overloads.iter().all(|b| b.decl.ret_ty == b.decl.params[0].ty);
                let hint = if same_ret { expected } else { None };
                let t = if a.is_inout && a.expr.place_root().is_some() {
                    self.check_place(&a.expr, true)
                } else {
                    self.check_expr(&a.expr, hint)
                };
                let found = overloads.iter().find(|b| {
                    let mut vars = HashMap::new();
                    let p = self.instantiate(&b.decl.params[0].ty, &mut vars);
                    let saved = self.subst.clone();
                    let ok = !matches!(t, Ty::Var(_)) && self.unify(&p, &t);
                    self.subst = saved;
                    ok
                });
                match found {
                    Some(b) => chosen = b,
                    None => {
                        for a in args.iter().skip(1) {
                            self.check_expr(&a.expr, None);
                        }
                        if let Ty::Var(_) = t {
                            return self.need_annotation(a.expr.span);
                        }
                        let sigs: Vec<String> =
                            overloads.iter().map(|b| format!("`{}`", b.signature())).collect();
                        let mut hint = format!("Accepted: {}", sigs.join(", "));
                        match &t {
                            Ty::Option(_) => hint = format!("Unwrap the optional first (`match`, `unwrap_or`, `?`). {hint}"),
                            Ty::Result(_, _) => hint = format!("Unwrap the result first (`?`, `match`, `unwrap_or`). {hint}"),
                            Ty::List(_) if callee == "sort" => {
                                hint = "Sort records by a key: `list |> sort_by(|x| x.field)`".to_string()
                            }
                            _ => {}
                        }
                        // `get(map, key)`
                        let for_map = hints::for_map(callee).filter(|_| matches!(t, Ty::Map(..)));
                        if let Some(name) = for_map {
                            hint = format!("For maps use `{name}`");
                        }
                        let d = self.err_hint(
                            "E_TYPE_MISMATCH",
                            format!("`{callee}` does not accept `{}`", t.display()),
                            a.expr.span,
                            hint,
                        );
                        if let Some(name) = for_map {
                            d.edit_word(span, callee, name);
                        }
                        return Ty::Unknown;
                    }
                }
                first_ty = Some(t);
            }
        }

        if matches!(callee, "get" | "slice" | "char_at" | "remove_at") {
            for position in args.iter().skip(1) {
                self.check_not_negative(&args[0].expr, &position.expr);
            }
        }
        let mut vars = HashMap::new();
        let params: Vec<(String, Ty, bool)> = chosen
            .decl
            .params
            .iter()
            .map(|p| (p.name.clone(), self.instantiate(&p.ty, &mut vars), p.is_inout))
            .collect();
        let ret = self.instantiate(&chosen.decl.ret_ty, &mut vars);
        if let Some(e) = expected {
            // Best effort: lets `let xs: List[Float] = repeat(x, n)` report the argument, not the call.
            if ret.has_var() && !e.has_unknown() && self.could_unify(&ret, e) {
                self.unify(&ret, e);
            }
        }
        self.check_args(callee, &chosen.signature(), &params, args, first_ty, span);
        for name in ["T", "K"] {
            if let (Some(t), Some(a)) = (vars.get(name), args.first()) {
                if name == "K" {
                    self.key_sites.push((t.clone(), a.span));
                } else if matches!(chosen.group, "effects" | "testing" | "convert" | "list") {
                    self.show_sites.push((t.clone(), a.span));
                }
            }
        }
        ret
    }

    fn could_unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let saved = self.subst.clone();
        let ok = self.unify(a, b);
        self.subst = saved;
        ok
    }

    /// Turns a built-in's signature type into a checker type, with fresh variables for `T`, `K`, ...
    fn instantiate(&mut self, te: &TypeExpr, vars: &mut HashMap<String, Ty>) -> Ty {
        match te {
            TypeExpr::Named(n) if builtins::is_type_var(n) => {
                if let Some(t) = vars.get(n) {
                    return t.clone();
                }
                let t = self.fresh();
                vars.insert(n.clone(), t.clone());
                t
            }
            TypeExpr::List(a) => Ty::list(self.instantiate(a, vars)),
            TypeExpr::Option(a) => Ty::option(self.instantiate(a, vars)),
            TypeExpr::Map(k, v) => Ty::Map(
                Box::new(self.instantiate(k, vars)),
                Box::new(self.instantiate(v, vars)),
            ),
            TypeExpr::Result(o, e) => {
                Ty::result(self.instantiate(o, vars), self.instantiate(e, vars))
            }
            other => self.resolve_type(other, Span::default()),
        }
    }

    // ---- Pipelines ----

    fn check_lambda(&mut self, params: &[(&str, Ty)], body: &Expr, want: Option<&Ty>) -> Ty {
        let saved_loop = std::mem::replace(&mut self.loop_depth, 0);
        let saved_base = self.lambda_base.replace(self.scopes.len());
        self.push_scope();
        for (name, ty) in params {
            self.define_var(name, ty.clone(), false, VarKind::Binding, body.span);
        }
        let t = match want {
            Some(w) => self.check_against(body, w),
            None => self.check_expr(body, None),
        };
        self.pop_scope();
        self.lambda_base = saved_base;
        self.loop_depth = saved_loop;
        t
    }

    fn check_pipe(&mut self, lhs: &Expr, stage: &PipeStage, expected: Option<&Ty>, span: Span) -> Ty {
        if let PipeStage::Call { callee, extra_args } = stage {
            let first = CallArg {
                name: None,
                is_inout: false,
                expr: lhs.clone(),
                span: lhs.span,
            };
            let mut args: Vec<&CallArg> = vec![&first];
            args.extend(extra_args);
            return self.check_call(callee, &args, expected, span);
        }

        let lty = self.check_expr(lhs, None);
        let elem = self.fresh();
        let elem = if self.unify(&Ty::list(elem.clone()), &lty) {
            self.zonk(&elem)
        } else {
            let hint = match &lty {
                Ty::Map(_, _) => "Start from `map_keys(m)` or `map_values(m)`",
                Ty::Str => "Start from `chars(text)`, `lines(text)`, or `split(text, sep)`",
                Ty::Option(_) | Ty::Result(_, _) => "Unwrap the list first with `?`, `match`, or `unwrap_or(value, [])`",
                _ => "Pipeline stages with lambdas work on `List[T]`",
            };
            self.err_hint(
                "E_PIPE_NOT_LIST",
                format!("this pipeline stage needs a `List[T]`, found `{}`", lty.display()),
                lhs.span,
                hint,
            );
            Ty::Unknown
        };

        match stage {
            PipeStage::Filter { param, body } => {
                self.check_lambda(&[(param, elem.clone())], body, Some(&Ty::Bool));
                Ty::list(elem)
            }
            PipeStage::Map { param, body } => {
                let want = match expected {
                    Some(Ty::List(o)) => (**o).clone(),
                    _ => self.fresh(),
                };
                let t = self.check_lambda(&[(param, elem)], body, Some(&want));
                self.show_sites.push((t.clone(), body.span));
                Ty::list(t)
            }
            PipeStage::Fold {
                init,
                acc_param,
                item_param,
                body,
            } => {
                let acc = self.check_expr(init, expected);
                self.check_exclusive(&[lhs, init], span);
                self.check_lambda(&[(acc_param, acc.clone()), (item_param, elem)], body, Some(&acc))
            }
            PipeStage::Any { param, body } | PipeStage::All { param, body } => {
                self.check_lambda(&[(param, elem)], body, Some(&Ty::Bool));
                Ty::Bool
            }
            PipeStage::Find { param, body } => {
                self.check_lambda(&[(param, elem.clone())], body, Some(&Ty::Bool));
                Ty::option(elem)
            }
            PipeStage::SortBy { param, body } => {
                let key = self.check_lambda(&[(param, elem.clone())], body, None);
                match key {
                    Ty::Int | Ty::Float | Ty::Str | Ty::Bool | Ty::Unknown => {}
                    Ty::Var(_) => {
                        self.need_annotation(body.span);
                    }
                    other => {
                        self.err_hint(
                            "E_CMP_OP",
                            format!("`sort_by` keys must be `Int`, `Float`, `Str`, or `Bool`, found `{}`", other.display()),
                            body.span,
                            "Return a single field; for several keys, sort by the least important key first (the sort is stable)",
                        );
                    }
                }
                Ty::list(elem)
            }
            PipeStage::Call { .. } => Ty::Unknown,
        }
    }

    // ---- Match ----

    /// `want: None` checks the arms as statements, `Some(t)` as values of type `t`.
    fn check_match_arms(&mut self, scrutinee: &Ty, arms: &[MatchArm], want: Option<&Ty>, span: Span) {
        if arms.is_empty() {
            self.err_hint(
                "E_EMPTY_MATCH",
                "`match` needs at least one `case` arm",
                span,
                "Add `case <pattern> => ...`",
            );
            return;
        }
        let errors_before = self.errors.len();
        for arm in arms {
            self.push_scope();
            self.check_pattern(&arm.pattern, scrutinee, false);
            if let Some(g) = &arm.guard {
                self.check_cond(g);
            }
            match want {
                Some(w) => self.check_value_block(&arm.body, w, arm.span, false),
                None => self.check_stmts(&arm.body),
            }
            self.pop_scope();
        }
        let scrutinee = self.zonk(scrutinee);
        let broken = self.errors[errors_before..].iter().any(|e| {
            arms.iter().any(|a| {
                let (p, at) = (a.pattern.span(), e.span);
                at.file == p.file && p.start <= at.start && at.end <= p.end
            })
        });
        if !broken && scrutinee != Ty::Unknown {
            self.check_coverage(&scrutinee, arms, span);
        }
    }

    /// Every value must have an arm, and every arm a value.
    fn check_coverage(&mut self, scrutinee: &Ty, arms: &[MatchArm], span: Span) {
        let enums = self.enums.clone();
        let space = Space::new(&enums);
        let mut handled: Vec<&Pattern> = Vec::new();
        for arm in arms {
            let alternatives = match &arm.pattern {
                Pattern::Or(ps, _) => ps.as_slice(),
                p => std::slice::from_ref(p),
            };
            for p in alternatives {
                let text = format_pattern(p);
                if !space.is_useful(&handled, p, scrutinee) {
                    let earlier = handled.iter().find(|h| h.is_catch_all());
                    match earlier {
                        Some(h) => self.err_hint(
                            "E_UNREACHABLE_ARM",
                            format!("this arm can never match: line {} already catches everything", h.span().line),
                            p.span(),
                            "Move the catch-all arm to the end, or remove this arm",
                        ),
                        None if p.is_catch_all() => {
                            self.warn(
                                "W_UNREACHABLE_ARM",
                                "every case is already handled, so this catch-all arm never runs",
                                p.span(),
                                "Remove it: then adding a new variant later becomes a compile error instead of a silent fallback",
                            );
                            continue;
                        }
                        None => self.err_hint(
                            "E_UNREACHABLE_ARM",
                            format!("`{text}` is already handled by an earlier arm"),
                            p.span(),
                            "Remove this arm, or put the more specific pattern first",
                        ),
                    };
                }
                if arm.guard.is_none() {
                    handled.push(p);
                }
            }
        }
        let missing = space.missing(&handled, scrutinee);
        if missing.is_empty() {
            return;
        }
        let forms: Vec<String> = missing.iter().map(|m| format!("`case {m} => ...`")).collect();
        let guarded = arms.iter().any(|a| a.guard.is_some());
        let note = if guarded { " (an arm with an `if` condition does not count, since the condition may be false)" } else { "" };
        self.err_hint(
            "E_NON_EXHAUSTIVE_MATCH",
            format!("`match` on `{}` does not handle: {}{note}", scrutinee.display(), missing.join(", ")),
            span,
            if missing == ["_"] {
                "Add a fallback arm: `case _ => ...`".to_string()
            } else {
                format!("Add {}", forms.join(", "))
            },
        );
    }

    /// Checks one pattern and defines its variables. Alternatives (`a | b`) cannot have any.
    fn check_pattern(&mut self, pat: &Pattern, scrutinee: &Ty, in_or: bool) {
        let span = pat.span();
        match pat {
            Pattern::Wildcard(_) => {}
            Pattern::Bind(name, _) => {
                let variant_of = match scrutinee {
                    Ty::Enum(e) => self
                        .enums
                        .get(e)
                        .and_then(|s| s.variants.iter().find(|(v, _)| v == name))
                        .map(|(v, fs)| variant_form(scrutinee_name(scrutinee), v, fs)),
                    _ => None,
                };
                if variant_of.is_some() || name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    let hint = match &variant_of {
                        Some(form) => format!("Write `case {form} => ...`"),
                        None => "Enum patterns are qualified (`case Enum.Variant => ...`); constants cannot be patterns, compare them with `if`".to_string(),
                    };
                    let d = self.err_hint(
                        "E_PATTERN_BIND_VARIANT",
                        format!("`case {name}` would match everything and bind it to a new variable `{name}`"),
                        span,
                        hint,
                    );
                    if let Some(form) = variant_of.filter(|f| !f.contains('(')) {
                        d.edit(span, form);
                    }
                    return;
                }
                if in_or {
                    self.err_hint(
                        "E_PATTERN_OR_BIND",
                        format!("`{name}` cannot be bound inside alternatives (`a | b`)"),
                        span,
                        "Use `_` for the value, or write one arm per alternative",
                    );
                }
                self.define_var(name, scrutinee.clone(), false, VarKind::Binding, span);
            }
            Pattern::IntLit(_, _) => {
                self.expect(scrutinee, &Ty::Int, span);
            }
            Pattern::BoolLit(_, _) => {
                self.expect(scrutinee, &Ty::Bool, span);
            }
            Pattern::StrLit(_, _) => {
                self.expect(scrutinee, &Ty::Str, span);
            }
            Pattern::NoneLit(_) => {
                let any = self.fresh();
                self.expect_pattern(scrutinee, &Ty::option(any), "none", span);
            }
            Pattern::Some(inner, _) => {
                let t = self.fresh();
                let hit = self.expect_pattern(scrutinee, &Ty::option(t.clone()), "some(...)", span);
                let t = if hit { self.zonk(&t) } else { Ty::Unknown };
                self.check_pattern(inner, &t, in_or);
            }
            Pattern::Ok(inner, _) | Pattern::Err(inner, _) => {
                let (o, e) = (self.fresh(), self.fresh());
                let is_ok = matches!(pat, Pattern::Ok(_, _));
                let form = if is_ok { "ok(...)" } else { "err(...)" };
                let hit = self.expect_pattern(scrutinee, &Ty::result(o.clone(), e.clone()), form, span);
                let t = if hit { self.zonk(if is_ok { &o } else { &e }) } else { Ty::Unknown };
                self.check_pattern(inner, &t, in_or);
            }
            Pattern::EnumVariant {
                enum_name,
                variant,
                args,
                ..
            } => {
                let fields = self.variant_fields(enum_name, variant, scrutinee, span);
                if let Some(fields) = &fields {
                    if args.len() != fields.len() {
                        self.err_hint(
                            "E_PATTERN_ARITY",
                            format!(
                                "`{enum_name}.{variant}` carries {} value(s), but the pattern has {}",
                                fields.len(),
                                args.len()
                            ),
                            span,
                            format!("Write `case {} => ...` (use `_` for values you do not need)", variant_form(enum_name, variant, fields)),
                        );
                    }
                }
                for (i, a) in args.iter().enumerate() {
                    let t = fields.as_ref().and_then(|f| f.get(i)).map(|(_, t)| t.clone());
                    self.check_pattern(a, &t.unwrap_or(Ty::Unknown), in_or);
                }
            }
            Pattern::Or(ps, _) => ps.iter().for_each(|p| self.check_pattern(p, scrutinee, true)),
        }
    }

    /// Payload of `Enum.Variant` in a pattern, or `None` after reporting why there is none.
    fn variant_fields(&mut self, enum_name: &str, variant: &str, scrutinee: &Ty, span: Span) -> Option<Vec<(String, Ty)>> {
        if enum_name.is_empty() {
            let owner = match self.zonk(scrutinee) {
                Ty::Enum(e) => self.enums.get(&e).cloned().filter(|s| s.variants.iter().any(|(v, _)| v == variant)),
                _ => None,
            };
            let hint = match &owner {
                Some(e) => format!("Write `case {}.{variant}(...) => ...`", e.name),
                None => "Enum patterns are qualified (`case Enum.Variant(x) => ...`)".to_string(),
            };
            let d = self.err_hint("E_PATTERN_BIND_VARIANT", format!("`{variant}(...)` does not say which enum it belongs to"), span, hint);
            let owner = owner?;
            d.insert_before(span, format!("{}.", owner.name));
            return owner.variants.into_iter().find(|(v, _)| v == variant).map(|(_, f)| f);
        }
        let Some(esig) = self.enums.get(enum_name).cloned() else {
            let names = self.type_names();
            self.err("E_UNKNOWN_TYPE", format!("unknown enum `{enum_name}`"), span)
                .fix_hint = hints::did_you_mean(enum_name, names.iter().map(String::as_str));
            return None;
        };
        self.record_dep(format!("enum:{enum_name}"));
        self.expect(scrutinee, &Ty::Enum(enum_name.to_string()), span);
        let fields = esig.variants.iter().find(|(v, _)| v == variant).map(|(_, f)| f.clone());
        if fields.is_none() {
            self.unknown_variant(&esig, variant, span);
        }
        fields
    }

    fn expect_pattern(&mut self, scrutinee: &Ty, shape: &Ty, form: &str, span: Span) -> bool {
        if self.unify(scrutinee, shape) {
            return true;
        }
        self.err_hint(
            "E_PATTERN_TYPE",
            format!("pattern `{form}` cannot match a value of type `{}`", scrutinee.display()),
            span,
            match scrutinee {
                Ty::Option(_) => "Optional values match `some(x)` and `none`".to_string(),
                Ty::Result(_, _) => "Fallible values match `ok(x)` and `err(e)`".to_string(),
                t => format!("Use patterns for `{}`", t.display()),
            },
        );
        false
    }
}

const PARAM_HINT: &str = "A type parameter stands for any type: values can only be compared with `==`, turned into text, and passed on. Use a concrete type, or compute this in the caller";

fn scrutinee_name(t: &Ty) -> &str {
    match t {
        Ty::Enum(n) | Ty::Struct(n) => n,
        _ => "",
    }
}

/// `Enum.Variant` or `Enum.Variant(a, b)`, ready to paste.
pub fn variant_form(enum_name: &str, variant: &str, fields: &[(String, Ty)]) -> String {
    if fields.is_empty() {
        return format!("{enum_name}.{variant}");
    }
    let names: Vec<String> = fields
        .iter()
        .enumerate()
        .map(|(i, (n, _))| {
            if n.starts_with('_') {
                format!("value{}", i + 1)
            } else {
                n.clone()
            }
        })
        .collect();
    format!("{enum_name}.{variant}({})", names.join(", "))
}

fn mentions(e: &Expr, name: &str) -> bool {
    let mut hit = false;
    walk_expr(e, &mut |x| hit |= matches!(&x.kind, ExprKind::Ident(n) if n == name));
    hit
}

fn shorten(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > 60 || text.contains('\n') {
        let cut: String = line.chars().take(57).collect();
        format!("{cut}...")
    } else {
        line.to_string()
    }
}
