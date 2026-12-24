use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::*;
use crate::diag::Diagnostic;
use crate::span::Span;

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
    Unknown,
}

impl Ty {
    pub fn display(&self) -> String {
        match self {
            Ty::Unit => "Unit".to_string(),
            Ty::Int => "Int".to_string(),
            Ty::Float => "Float".to_string(),
            Ty::Bool => "Bool".to_string(),
            Ty::Str => "Str".to_string(),
            Ty::List(t) => format!("List[{}]", t.display()),
            Ty::Map(k, v) => format!("Map[{}, {}]", k.display(), v.display()),
            Ty::Option(t) => format!("{}?", t.display()),
            Ty::Result(o, e) => format!("{} ! {}", o.display(), e.display()),
            Ty::Struct(s) | Ty::Enum(s) => s.clone(),
            Ty::Unknown => "_".to_string(),
        }
    }

    pub fn is_concrete(&self) -> bool {
        match self {
            Ty::Unknown => false,
            Ty::List(t) | Ty::Option(t) => t.is_concrete(),
            Ty::Map(k, v) | Ty::Result(k, v) => k.is_concrete() && v.is_concrete(),
            _ => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StructSig {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

#[derive(Debug, Clone)]
pub struct EnumSig {
    pub name: String,
    pub variants: Vec<(String, Vec<(String, Ty)>)>,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<(String, Ty, bool)>, // (name, ty, is_inout)
    pub ret: Ty,
    pub capabilities: BTreeSet<Capability>,
}

#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub structs: BTreeMap<String, StructSig>,
    pub enums: BTreeMap<String, EnumSig>,
    pub consts: BTreeMap<String, Ty>,
    pub fns: BTreeMap<String, FnSig>,
    pub span_types: HashMap<(usize, usize), Ty>,
    /// Direct call graph edges: `caller_block_id -> BTreeSet<target_block_id>`
    pub deps: BTreeMap<String, BTreeSet<String>>,
}

impl CheckedProgram {
    pub fn ty_at(&self, span: Span) -> Option<&Ty> {
        self.span_types.get(&(span.start, span.end))
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Ty,
    is_mut: bool,
}

pub fn check_program(prog: &Program) -> Result<CheckedProgram, Vec<Diagnostic>> {
    let mut checker = Checker::new();
    checker.register_declarations(prog);
    checker.check_all_items(prog);

    if checker.errors.is_empty() {
        Ok(CheckedProgram {
            structs: checker.structs,
            enums: checker.enums,
            consts: checker.consts,
            fns: checker.fns,
            span_types: checker.span_types,
            deps: checker.deps,
        })
    } else {
        Err(checker.errors)
    }
}

struct Checker {
    structs: BTreeMap<String, StructSig>,
    enums: BTreeMap<String, EnumSig>,
    consts: BTreeMap<String, Ty>,
    fns: BTreeMap<String, FnSig>,
    span_types: HashMap<(usize, usize), Ty>,
    deps: BTreeMap<String, BTreeSet<String>>,
    errors: Vec<Diagnostic>,

    // Current block context
    current_block_id: String,
    current_ret_ty: Ty,
    current_caps: BTreeSet<Capability>,
    is_test_context: bool,
    loop_depth: usize,
    scopes: Vec<HashMap<String, VarInfo>>,
}

impl Checker {
    fn new() -> Self {
        Self {
            structs: BTreeMap::new(),
            enums: BTreeMap::new(),
            consts: BTreeMap::new(),
            fns: BTreeMap::new(),
            span_types: HashMap::new(),
            deps: BTreeMap::new(),
            errors: Vec::new(),
            current_block_id: String::new(),
            current_ret_ty: Ty::Unit,
            current_caps: BTreeSet::new(),
            is_test_context: false,
            loop_depth: 0,
            scopes: Vec::new(),
        }
    }

    fn err(&self, code: &'static str, msg: impl Into<String>, span: Span) -> Diagnostic {
        let mut d = Diagnostic::error(code, msg, span);
        if !self.current_block_id.is_empty() {
            d = d.with_block(self.current_block_id.clone());
        }
        d
    }

    fn push_err(&mut self, diag: Diagnostic) {
        self.errors.push(diag);
    }

    fn record_ty(&mut self, span: Span, ty: &Ty) {
        self.span_types.insert((span.start, span.end), ty.clone());
    }

    fn record_dep(&mut self, dep_id: impl Into<String>) {
        if !self.current_block_id.is_empty() {
            self.deps
                .entry(self.current_block_id.clone())
                .or_default()
                .insert(dep_id.into());
        }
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
                other => {
                    if self.structs.contains_key(other) {
                        self.record_dep(format!("type:{other}"));
                        Ty::Struct(other.to_string())
                    } else if self.enums.contains_key(other) {
                        self.record_dep(format!("enum:{other}"));
                        Ty::Enum(other.to_string())
                    } else {
                        let d = self
                            .err("E_UNKNOWN_TYPE", format!("unknown type `{other}`"), span)
                            .with_hint(
                                "Built-in types are `Int`, `Float`, `Bool`, `Str`, `Unit`, `List[T]`, `Map[K, V]`, `T?`, and `T ! E`",
                            );
                        self.push_err(d);
                        Ty::Unknown
                    }
                }
            },
            TypeExpr::List(inner) => Ty::List(Box::new(self.resolve_type(inner, span))),
            TypeExpr::Map(k, v) => Ty::Map(
                Box::new(self.resolve_type(k, span)),
                Box::new(self.resolve_type(v, span)),
            ),
            TypeExpr::Option(inner) => Ty::Option(Box::new(self.resolve_type(inner, span))),
            TypeExpr::Result(ok, err) => Ty::Result(
                Box::new(self.resolve_type(ok, span)),
                Box::new(self.resolve_type(err, span)),
            ),
        }
    }

    fn register_declarations(&mut self, prog: &Program) {
        // First pass: register type & enum names so recursive / out-of-order references resolve
        for item in &prog.items {
            match item {
                Item::Type(t) => {
                    if self.structs.contains_key(&t.name) || self.enums.contains_key(&t.name) {
                        let d = Diagnostic::error(
                            "E_DUPLICATE_TYPE",
                            format!("duplicate type definition `{}`", t.name),
                            t.span,
                        )
                        .with_block(item.block_id());
                        self.push_err(d);
                    } else {
                        self.structs.insert(
                            t.name.clone(),
                            StructSig {
                                name: t.name.clone(),
                                fields: Vec::new(),
                            },
                        );
                    }
                }
                Item::Enum(e) => {
                    if self.structs.contains_key(&e.name) || self.enums.contains_key(&e.name) {
                        let d = Diagnostic::error(
                            "E_DUPLICATE_TYPE",
                            format!("duplicate enum definition `{}`", e.name),
                            e.span,
                        )
                        .with_block(item.block_id());
                        self.push_err(d);
                    } else {
                        self.enums.insert(
                            e.name.clone(),
                            EnumSig {
                                name: e.name.clone(),
                                variants: Vec::new(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }

        // Second pass: resolve struct fields, enum variants, consts, and function signatures
        for item in &prog.items {
            self.current_block_id = item.block_id();
            self.deps.entry(self.current_block_id.clone()).or_default();
            match item {
                Item::Type(t) => {
                    let mut fields = Vec::new();
                    for f in &t.fields {
                        let fty = self.resolve_type(&f.ty, f.span);
                        fields.push((f.name.clone(), fty));
                    }
                    if let Some(sig) = self.structs.get_mut(&t.name) {
                        sig.fields = fields;
                    }
                }
                Item::Enum(e) => {
                    let mut variants = Vec::new();
                    for v in &e.variants {
                        let mut vfields = Vec::new();
                        for f in &v.fields {
                            let fty = self.resolve_type(&f.ty, f.span);
                            vfields.push((f.name.clone(), fty));
                        }
                        variants.push((v.name.clone(), vfields));
                    }
                    if let Some(sig) = self.enums.get_mut(&e.name) {
                        sig.variants = variants;
                    }
                }
                Item::Const(c) => {
                    let cty = self.resolve_type(&c.ty, c.span);
                    self.consts.insert(c.name.clone(), cty);
                }
                Item::Fn(f) => {
                    if self.fns.contains_key(&f.name) {
                        let d = self.err(
                            "E_DUPLICATE_FN",
                            format!("duplicate function `{}`", f.name),
                            f.span,
                        );
                        self.push_err(d);
                        continue;
                    }
                    let mut params = Vec::new();
                    for p in &f.params {
                        let pty = self.resolve_type(&p.ty, p.span);
                        params.push((p.name.clone(), pty, p.is_inout));
                    }
                    let ret = self.resolve_type(&f.ret_ty, f.span);
                    let capabilities: BTreeSet<Capability> =
                        f.capabilities.iter().copied().collect();
                    self.fns.insert(
                        f.name.clone(),
                        FnSig {
                            name: f.name.clone(),
                            params,
                            ret,
                            capabilities,
                        },
                    );
                }
                Item::Test(_) => {}
            }
        }
        self.current_block_id.clear();
    }

    fn check_all_items(&mut self, prog: &Program) {
        for item in &prog.items {
            self.current_block_id = item.block_id();
            match item {
                Item::Const(c) => {
                    let expected = self.consts.get(&c.name).cloned().unwrap_or(Ty::Unknown);
                    self.scopes.clear();
                    self.push_scope();
                    self.is_test_context = false;
                    self.current_caps.clear();
                    let found = self.check_expr(&c.value, Some(&expected));
                    self.expect_type(&expected, &found, c.value.span);
                    self.record_ty(c.span, &expected);
                    self.pop_scope();
                }
                Item::Fn(f) => self.check_fn(f),
                Item::Test(t) => self.check_test(t),
                Item::Type(_) | Item::Enum(_) => {}
            }
        }
        self.current_block_id.clear();
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let sig = match self.fns.get(&f.name).cloned() {
            Some(s) => s,
            None => return,
        };
        self.current_ret_ty = sig.ret.clone();
        self.current_caps = sig.capabilities.clone();
        self.is_test_context = false;
        self.loop_depth = 0;
        self.scopes.clear();
        self.push_scope();

        for (pname, pty, is_inout) in &sig.params {
            self.define_var(pname.clone(), pty.clone(), *is_inout);
        }

        // Check `require` preconditions
        for req in &f.requires {
            let cty = self.check_expr(&req.cond, Some(&Ty::Bool));
            self.expect_type(&Ty::Bool, &cty, req.cond.span);
            if let Some(err_e) = &req.else_err {
                match &sig.ret {
                    Ty::Result(_, err_ty) => {
                        let et = self.check_expr(err_e, Some(err_ty));
                        self.expect_type(err_ty, &et, err_e.span);
                    }
                    _ => {
                        let et = self.check_expr(err_e, Some(&Ty::Str));
                        self.expect_type(&Ty::Str, &et, err_e.span);
                    }
                }
            }
        }

        // Check `ensure` postconditions (`result` bound to unwrapped `T` for `T ! E`, else `ret_ty`)
        if !f.ensures.is_empty() {
            self.push_scope();
            let result_ty = match &sig.ret {
                Ty::Result(ok_ty, _) => (**ok_ty).clone(),
                other => other.clone(),
            };
            self.define_var("result".to_string(), result_ty, false);
            for ens in &f.ensures {
                let ety = self.check_expr(&ens.cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &ety, ens.cond.span);
            }
            self.pop_scope();
        }

        // Check body statements (supporting both explicit `return` and tail expression)
        let tail_ty = self.check_block_stmts(&f.body, Some(&sig.ret));
        if sig.ret != Ty::Unit && !Self::block_definitely_returns(&f.body) {
            if tail_ty != Ty::Unit {
                let ret_expected = sig.ret.clone();
                let span = f.body.last().map(|s| s.span()).unwrap_or(f.span);
                self.expect_type(&ret_expected, &tail_ty, span);
            } else {
                let d = self
                    .err(
                        "E_MISSING_RETURN",
                        format!(
                            "function `{}` must return a value of type `{}` on all paths",
                            f.name,
                            sig.ret.display()
                        ),
                        f.span,
                    )
                    .with_hint(format!(
                        "Add `return <expr>` returning `{}` before `end`",
                        sig.ret.display()
                    ));
                self.push_err(d);
            }
        }

        self.pop_scope();
    }

    fn check_test(&mut self, t: &TestDecl) {
        self.current_ret_ty = Ty::Unit;
        self.current_caps = [Capability::Io, Capability::Time, Capability::Rand]
            .into_iter()
            .collect();
        self.is_test_context = true;
        self.loop_depth = 0;
        self.scopes.clear();
        self.push_scope();
        self.check_block_stmts(&t.body, None);
        self.pop_scope();
    }

    fn block_definitely_returns(stmts: &[Stmt]) -> bool {
        for s in stmts {
            match s {
                Stmt::Return { .. } => return true,
                Stmt::If {
                    branches,
                    else_body: Some(eb),
                    ..
                } => {
                    if branches
                        .iter()
                        .all(|(_, b)| Self::block_definitely_returns(b))
                        && Self::block_definitely_returns(eb)
                    {
                        return true;
                    }
                }
                Stmt::Expr(Expr {
                    kind: ExprKind::Match { arms, .. },
                    ..
                }) => {
                    if !arms.is_empty()
                        && arms.iter().all(|a| Self::block_definitely_returns(&a.body))
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_var(&mut self, name: String, ty: Ty, is_mut: bool) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, VarInfo { ty, is_mut });
        }
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn unify_types(expected: &Ty, found: &Ty) -> Option<Ty> {
        if expected == &Ty::Unknown {
            return Some(found.clone());
        }
        if found == &Ty::Unknown {
            return Some(expected.clone());
        }
        match (expected, found) {
            (Ty::List(a), Ty::List(b)) => Some(Ty::List(Box::new(Self::unify_types(a, b)?))),
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => Some(Ty::Map(
                Box::new(Self::unify_types(ak, bk)?),
                Box::new(Self::unify_types(av, bv)?),
            )),
            (Ty::Option(a), Ty::Option(b)) => {
                Some(Ty::Option(Box::new(Self::unify_types(a, b)?)))
            }
            (Ty::Result(ao, ae), Ty::Result(bo, be)) => Some(Ty::Result(
                Box::new(Self::unify_types(ao, bo)?),
                Box::new(Self::unify_types(ae, be)?),
            )),
            (a, b) if a == b => Some(a.clone()),
            _ => None,
        }
    }

    fn expect_type(&mut self, expected: &Ty, found: &Ty, span: Span) -> Ty {
        if let Some(unified) = Self::unify_types(expected, found) {
            self.record_ty(span, &unified);
            unified
        } else {
            let mut d = self.err(
                "E_TYPE_MISMATCH",
                format!(
                    "type mismatch: expected `{}`, found `{}`",
                    expected.display(),
                    found.display()
                ),
                span,
            );
            if matches!(expected, Ty::Result(ok, _) if **ok == *found) {
                d = d.with_hint("Wrap the return value with `ok <expr>` to match fallible return type");
            } else if matches!(expected, Ty::Option(inner) if **inner == *found) {
                d = d.with_hint("Wrap the value with `some <expr>` to match optional type");
            } else if expected == &Ty::Float && found == &Ty::Int {
                d = d.with_hint("Blocks does not implicitly widen `Int` to `Float`; call `to_float(x)`");
            } else if expected == &Ty::Str && found != &Ty::Str {
                d = d.with_hint("Convert values to string explicitly with `to_str(x)` or `\"${x}\"`");
            }
            self.push_err(d);
            expected.clone()
        }
    }

    fn require_capability(&mut self, cap: Capability, callee: &str, span: Span) {
        if self.is_test_context && self.current_caps.contains(&cap) {
            return;
        }
        if !self.current_caps.contains(&cap) {
            let fn_label = self
                .current_block_id
                .strip_prefix("fn:")
                .unwrap_or(&self.current_block_id)
                .to_string();
            let d = self
                .err(
                    "E_CAPABILITY_MISSING",
                    format!(
                        "calling `{callee}` requires capability `{}`, which is not declared on `{}`",
                        cap.as_str(),
                        self.current_block_id
                    ),
                    span,
                )
                .with_hint(format!(
                    "Add `uses {}` to the header of `fn {fn_label}`, or keep `{fn_label}` pure",
                    cap.as_str()
                ));
            self.push_err(d);
        }
    }

    fn check_block_stmts(&mut self, stmts: &[Stmt], tail_expected: Option<&Ty>) -> Ty {
        let mut last_ty = Ty::Unit;
        for (idx, stmt) in stmts.iter().enumerate() {
            let is_last = idx + 1 == stmts.len();
            let exp = if is_last { tail_expected } else { None };
            last_ty = self.check_stmt(stmt, exp);
        }
        last_ty
    }

    fn check_stmt(&mut self, stmt: &Stmt, tail_expected: Option<&Ty>) -> Ty {
        match stmt {
            Stmt::Let {
                name,
                ty,
                value,
                is_mut,
                span,
            } => {
                let declared = ty.as_ref().map(|te| self.resolve_type(te, *span));
                let val_ty = self.check_expr(value, declared.as_ref());
                let final_ty = if let Some(decl) = declared {
                    self.expect_type(&decl, &val_ty, value.span)
                } else {
                    if !val_ty.is_concrete() {
                        let d = self
                            .err(
                                "E_TYPE_ANNOTATION_NEEDED",
                                format!(
                                    "cannot infer full concrete type for `{name}` (inferred `{}`)",
                                    val_ty.display()
                                ),
                                *span,
                            )
                            .with_hint(format!(
                                "Add an explicit type annotation, e.g. `let {name}: List[Int] = []`"
                            ));
                        self.push_err(d);
                    }
                    val_ty
                };
                self.record_ty(*span, &final_ty);
                self.record_ty(value.span, &final_ty);
                self.define_var(name.clone(), final_ty, *is_mut);
                Ty::Unit
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => {
                let root_name = match target {
                    AssignTarget::Var(v) => v,
                    AssignTarget::Field { base, .. } => base,
                    AssignTarget::Index { base, .. } => base,
                };
                let root_info = match self.lookup_var(root_name).cloned() {
                    Some(info) => info,
                    None => {
                        let d = self.err(
                            "E_UNDEFINED_VAR",
                            format!("undefined variable `{root_name}`"),
                            *span,
                        );
                        self.push_err(d);
                        return Ty::Unit;
                    }
                };
                if !root_info.is_mut {
                    let d = self
                        .err(
                            "E_IMMUTABLE_ASSIGN",
                            format!("cannot mutate immutable binding `{root_name}`"),
                            *span,
                        )
                        .with_hint(format!(
                            "Declare `{root_name}` as mutable (`mut {root_name} = ...`) or pass it as `inout {root_name}: ...`"
                        ));
                    self.push_err(d);
                }

                let target_ty = match target {
                    AssignTarget::Var(_) => root_info.ty.clone(),
                    AssignTarget::Field { field, .. } => {
                        self.resolve_field_type(&root_info.ty, field, *span)
                    }
                    AssignTarget::Index { index, .. } => {
                        let idx_ty = self.check_expr(index, Some(&Ty::Int));
                        self.expect_type(&Ty::Int, &idx_ty, index.span);
                        match &root_info.ty {
                            Ty::List(elem) => (**elem).clone(),
                            other => {
                                let d = self.err(
                                    "E_INDEX_ASSIGN",
                                    format!("cannot index-assign into `{}`", other.display()),
                                    *span,
                                );
                                self.push_err(d);
                                Ty::Unknown
                            }
                        }
                    }
                };

                let rhs_ty = self.check_expr(value, Some(&target_ty));
                if *op != AssignOp::Assign {
                    let allowed = match op {
                        AssignOp::AddAssign => {
                            matches!(target_ty, Ty::Int | Ty::Float | Ty::Str)
                        }
                        _ => matches!(target_ty, Ty::Int | Ty::Float),
                    };
                    if !allowed && target_ty != Ty::Unknown {
                        let d = self.err(
                            "E_BAD_COMPOUND_ASSIGN",
                            format!(
                                "operator `{}` cannot be applied to `{}`",
                                op.as_str(),
                                target_ty.display()
                            ),
                            *span,
                        );
                        self.push_err(d);
                    }
                }
                self.expect_type(&target_ty, &rhs_ty, value.span);
                Ty::Unit
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    let cty = self.check_expr(cond, Some(&Ty::Bool));
                    self.expect_type(&Ty::Bool, &cty, cond.span);
                    self.push_scope();
                    self.check_block_stmts(body, None);
                    self.pop_scope();
                }
                if let Some(eb) = else_body {
                    self.push_scope();
                    self.check_block_stmts(eb, None);
                    self.pop_scope();
                }
                Ty::Unit
            }
            Stmt::While { cond, body, .. } => {
                let cty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cty, cond.span);
                self.loop_depth += 1;
                self.push_scope();
                self.check_block_stmts(body, None);
                self.pop_scope();
                self.loop_depth -= 1;
                Ty::Unit
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
                ..
            } => {
                let st = self.check_expr(start, Some(&Ty::Int));
                self.expect_type(&Ty::Int, &st, start.span);
                let et = self.check_expr(end, Some(&Ty::Int));
                self.expect_type(&Ty::Int, &et, end.span);
                self.loop_depth += 1;
                self.push_scope();
                self.define_var(var.clone(), Ty::Int, false);
                self.check_block_stmts(body, None);
                self.pop_scope();
                self.loop_depth -= 1;
                Ty::Unit
            }
            Stmt::ForIn {
                var,
                iter,
                body,
                span,
            } => {
                let ity = self.check_expr(iter, None);
                let elem_ty = match ity {
                    Ty::List(elem) => *elem,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        let d = self
                            .err(
                                "E_NOT_ITERABLE",
                                format!("cannot iterate over `{}` in `for` loop", other.display()),
                                *span,
                            )
                            .with_hint("`for x in items` iterates over `List[T]` (for maps, use `map_keys(m)`)");
                        self.push_err(d);
                        Ty::Unknown
                    }
                };
                self.loop_depth += 1;
                self.push_scope();
                self.define_var(var.clone(), elem_ty, false);
                self.check_block_stmts(body, None);
                self.pop_scope();
                self.loop_depth -= 1;
                Ty::Unit
            }
            Stmt::Return { value, span } => {
                let expected = self.current_ret_ty.clone();
                match value {
                    Some(v) => {
                        let found = self.check_expr(v, Some(&expected));
                        self.expect_type(&expected, &found, v.span);
                    }
                    None => {
                        if expected != Ty::Unit {
                            let d = self.err(
                                "E_RETURN_VALUE_REQUIRED",
                                format!(
                                    "bare `return` in function returning `{}`",
                                    expected.display()
                                ),
                                *span,
                            );
                            self.push_err(d);
                        }
                    }
                }
                Ty::Unit
            }
            Stmt::Assert { cond, message, .. } => {
                let cty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cty, cond.span);
                if let Some(m) = message {
                    let mty = self.check_expr(m, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &mty, m.span);
                }
                Ty::Unit
            }
            Stmt::Break(span) | Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    let d = self.err(
                        "E_LOOP_CONTROL",
                        "`break` or `continue` used outside of a loop",
                        *span,
                    );
                    self.push_err(d);
                }
                Ty::Unit
            }
            Stmt::Expr(e) => self.check_expr(e, tail_expected),
        }
    }

    fn resolve_field_type(&mut self, base_ty: &Ty, field: &str, span: Span) -> Ty {
        match base_ty {
            Ty::Struct(sname) => {
                if let Some(sig) = self.structs.get(sname) {
                    if let Some((_, fty)) = sig.fields.iter().find(|(n, _)| n == field) {
                        return fty.clone();
                    }
                    let known: Vec<&str> = sig.fields.iter().map(|(n, _)| n.as_str()).collect();
                    let d = self
                        .err(
                            "E_UNKNOWN_FIELD",
                            format!("type `{sname}` has no field `{field}`"),
                            span,
                        )
                        .with_hint(format!("Available fields on `{sname}`: {}", known.join(", ")));
                    self.push_err(d);
                }
                Ty::Unknown
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                let d = self.err(
                    "E_FIELD_ON_NON_STRUCT",
                    format!(
                        "cannot access field `.{field}` on non-struct type `{}`",
                        other.display()
                    ),
                    span,
                );
                self.push_err(d);
                Ty::Unknown
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        let ty = match &expr.kind {
            ExprKind::UnitLit => Ty::Unit,
            ExprKind::IntLit(_) => Ty::Int,
            ExprKind::FloatLit(_) => Ty::Float,
            ExprKind::BoolLit(_) => Ty::Bool,
            ExprKind::StrLit(_) => Ty::Str,
            ExprKind::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(sub) = p {
                        let sub_ty = self.check_expr(sub, None);
                        if sub_ty == Ty::Unit {
                            let d = self.err(
                                "E_INTERP_UNIT",
                                "cannot interpolate `Unit` expression inside string",
                                sub.span,
                            );
                            self.push_err(d);
                        }
                    }
                }
                Ty::Str
            }
            ExprKind::NoneLit => match expected {
                Some(Ty::Option(inner)) => Ty::Option(inner.clone()),
                _ => Ty::Option(Box::new(Ty::Unknown)),
            },
            ExprKind::Ident(name) => {
                if let Some(v) = self.lookup_var(name) {
                    v.ty.clone()
                } else if let Some(cty) = self.consts.get(name).cloned() {
                    self.record_dep(format!("const:{name}"));
                    cty
                } else {
                    let d = self.err(
                        "E_UNDEFINED_VAR",
                        format!("undefined identifier `{name}`"),
                        expr.span,
                    );
                    self.push_err(d);
                    Ty::Unknown
                }
            }
            ExprKind::ListLit(elems) => {
                let elem_hint = match expected {
                    Some(Ty::List(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                if elems.is_empty() {
                    Ty::List(Box::new(elem_hint.cloned().unwrap_or(Ty::Unknown)))
                } else {
                    let mut elem_ty = self.check_expr(&elems[0], elem_hint);
                    for e in &elems[1..] {
                        let next_ty = self.check_expr(e, Some(&elem_ty));
                        elem_ty = self.expect_type(&elem_ty, &next_ty, e.span);
                    }
                    Ty::List(Box::new(elem_ty))
                }
            }
            ExprKind::MapLit(entries) => {
                let (khint, vhint) = match expected {
                    Some(Ty::Map(k, v)) => (Some(k.as_ref()), Some(v.as_ref())),
                    _ => (None, None),
                };
                if entries.is_empty() {
                    Ty::Map(
                        Box::new(khint.cloned().unwrap_or(Ty::Unknown)),
                        Box::new(vhint.cloned().unwrap_or(Ty::Unknown)),
                    )
                } else {
                    let mut k_ty = self.check_expr(&entries[0].0, khint);
                    if !matches!(k_ty, Ty::Str | Ty::Int | Ty::Bool | Ty::Unknown) {
                        let d = self.err(
                            "E_MAP_KEY_TYPE",
                            format!(
                                "Map keys must be `Str`, `Int`, or `Bool`, found `{}`",
                                k_ty.display()
                            ),
                            entries[0].0.span,
                        );
                        self.push_err(d);
                    }
                    let mut v_ty = self.check_expr(&entries[0].1, vhint);
                    for (k, v) in &entries[1..] {
                        let kt = self.check_expr(k, Some(&k_ty));
                        k_ty = self.expect_type(&k_ty, &kt, k.span);
                        let vt = self.check_expr(v, Some(&v_ty));
                        v_ty = self.expect_type(&v_ty, &vt, v.span);
                    }
                    Ty::Map(Box::new(k_ty), Box::new(v_ty))
                }
            }
            ExprKind::OkWrap(inner) => {
                let (ok_hint, err_ty) = match expected {
                    Some(Ty::Result(o, e)) => (Some(o.as_ref()), (**e).clone()),
                    _ => (None, Ty::Unknown),
                };
                let ok_ty = self.check_expr(inner, ok_hint);
                Ty::Result(Box::new(ok_ty), Box::new(err_ty))
            }
            ExprKind::ErrWrap(inner) => {
                let (ok_ty, err_hint) = match expected {
                    Some(Ty::Result(o, e)) => ((**o).clone(), Some(e.as_ref())),
                    _ => (Ty::Unknown, None),
                };
                let err_ty = self.check_expr(inner, err_hint);
                Ty::Result(Box::new(ok_ty), Box::new(err_ty))
            }
            ExprKind::SomeWrap(inner) => {
                let inner_hint = match expected {
                    Some(Ty::Option(t)) => Some(t.as_ref()),
                    _ => None,
                };
                let t = self.check_expr(inner, inner_hint);
                Ty::Option(Box::new(t))
            }
            ExprKind::Unary { op, expr: sub } => match op {
                UnaryOp::Neg => {
                    let t = self.check_expr(sub, expected);
                    if !matches!(t, Ty::Int | Ty::Float | Ty::Unknown) {
                        let d = self.err(
                            "E_UNARY_NEG",
                            format!("unary `-` cannot be applied to `{}`", t.display()),
                            expr.span,
                        );
                        self.push_err(d);
                    }
                    t
                }
                UnaryOp::Not => {
                    let t = self.check_expr(sub, Some(&Ty::Bool));
                    self.expect_type(&Ty::Bool, &t, sub.span);
                    Ty::Bool
                }
            },
            ExprKind::Binary { op, lhs, rhs } => {
                let lt = self.check_expr(lhs, None);
                let rt = self.check_expr(rhs, Some(&lt));
                match op {
                    BinOp::Add => {
                        let unified = self.expect_type(&lt, &rt, rhs.span);
                        if !matches!(unified, Ty::Int | Ty::Float | Ty::Str | Ty::Unknown) {
                            let d = self.err(
                                "E_BIN_OP",
                                format!("`+` requires `Int`, `Float`, or `Str`, found `{}`", unified.display()),
                                expr.span,
                            );
                            self.push_err(d);
                        }
                        unified
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        let unified = self.expect_type(&lt, &rt, rhs.span);
                        let valid = if *op == BinOp::Mod {
                            matches!(unified, Ty::Int | Ty::Unknown)
                        } else {
                            matches!(unified, Ty::Int | Ty::Float | Ty::Unknown)
                        };
                        if !valid {
                            let d = self.err(
                                "E_BIN_OP",
                                format!(
                                    "`{}` cannot be applied to `{}`",
                                    op.as_str(),
                                    unified.display()
                                ),
                                expr.span,
                            );
                            self.push_err(d);
                        }
                        unified
                    }
                    BinOp::Eq | BinOp::Ne => {
                        self.expect_type(&lt, &rt, rhs.span);
                        Ty::Bool
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let unified = self.expect_type(&lt, &rt, rhs.span);
                        if !matches!(unified, Ty::Int | Ty::Float | Ty::Str | Ty::Unknown) {
                            let d = self.err(
                                "E_CMP_OP",
                                format!(
                                    "ordering operator `{}` requires `Int`, `Float`, or `Str`, found `{}`",
                                    op.as_str(),
                                    unified.display()
                                ),
                                expr.span,
                            );
                            self.push_err(d);
                        }
                        Ty::Bool
                    }
                    BinOp::And | BinOp::Or => {
                        self.expect_type(&Ty::Bool, &lt, lhs.span);
                        self.expect_type(&Ty::Bool, &rt, rhs.span);
                        Ty::Bool
                    }
                }
            }
            ExprKind::Try(inner) => {
                let ity = self.check_expr(inner, None);
                match ity {
                    Ty::Result(ok_ty, err_ty) => match &self.current_ret_ty.clone() {
                        Ty::Result(_, fn_err) => {
                            self.expect_type(fn_err, &err_ty, expr.span);
                            *ok_ty
                        }
                        other => {
                            let d = self
                                .err(
                                    "E_TRY_INCOMPATIBLE",
                                    format!(
                                        "`?` cannot propagate `{}` error inside block returning `{}`",
                                        err_ty.display(),
                                        other.display()
                                    ),
                                    expr.span,
                                )
                                .with_hint(format!(
                                    "Change the function return type to `<T> ! {}` or handle the error with `match`",
                                    err_ty.display()
                                ));
                            self.push_err(d);
                            *ok_ty
                        }
                    },
                    Ty::Option(some_ty) => match &self.current_ret_ty {
                        Ty::Option(_) => *some_ty,
                        other => {
                            let d = self
                                .err(
                                    "E_TRY_INCOMPATIBLE",
                                    format!(
                                        "`?` on optional value requires enclosing function to return `T?`, found `{}`",
                                        other.display()
                                    ),
                                    expr.span,
                                )
                                .with_hint("Use `unwrap_or(opt, fallback)` or `match` on optional values");
                            self.push_err(d);
                            *some_ty
                        }
                    },
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        let d = self.err(
                            "E_TRY_NON_FALLIBLE",
                            format!("`?` requires `T ! E` or `T?`, found `{}`", other.display()),
                            expr.span,
                        );
                        self.push_err(d);
                        Ty::Unknown
                    }
                }
            }
            ExprKind::Field { base, field } => {
                // Support unit enum variant `EnumName.Variant`!
                if let ExprKind::Ident(maybe_enum) = &base.kind {
                    if self.lookup_var(maybe_enum).is_none()
                        && !self.consts.contains_key(maybe_enum)
                    {
                        if let Some(esig) = self.enums.get(maybe_enum).cloned() {
                            self.record_dep(format!("enum:{maybe_enum}"));
                            if let Some((_, vfields)) =
                                esig.variants.iter().find(|(vn, _)| vn == field)
                            {
                                if !vfields.is_empty() {
                                    let d = self.err(
                                        "E_ENUM_ARGS_MISSING",
                                        format!(
                                            "variant `{maybe_enum}.{field}` expects {} payload argument(s)",
                                            vfields.len()
                                        ),
                                        expr.span,
                                    );
                                    self.push_err(d);
                                }
                                let et = Ty::Enum(maybe_enum.clone());
                                self.record_ty(expr.span, &et);
                                return et;
                            } else {
                                let known: Vec<&str> =
                                    esig.variants.iter().map(|(vn, _)| vn.as_str()).collect();
                                let d = self
                                    .err(
                                        "E_UNKNOWN_VARIANT",
                                        format!("enum `{maybe_enum}` has no variant `{field}`"),
                                        expr.span,
                                    )
                                    .with_hint(format!(
                                        "Variants of `{maybe_enum}`: {}",
                                        known.join(", ")
                                    ));
                                self.push_err(d);
                                return Ty::Enum(maybe_enum.clone());
                            }
                        }
                    }
                }
                let bty = self.check_expr(base, None);
                self.resolve_field_type(&bty, field, expr.span)
            }
            ExprKind::Index { base, index } => {
                let bty = self.check_expr(base, None);
                let ity = self.check_expr(index, Some(&Ty::Int));
                self.expect_type(&Ty::Int, &ity, index.span);
                match bty {
                    Ty::List(elem) => *elem,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        let d = self
                            .err(
                                "E_INDEX_TYPE",
                                format!("cannot index into `{}` with `[i]`", other.display()),
                                expr.span,
                            )
                            .with_hint("For `Map[K, V]`, use `map_get(m, key)` returning `V?`");
                        self.push_err(d);
                        Ty::Unknown
                    }
                }
            }
            ExprKind::StructInit { type_name, fields } => {
                if let Some(sig) = self.structs.get(type_name).cloned() {
                    self.record_dep(format!("type:{type_name}"));
                    let mut provided = BTreeSet::new();
                    for (fname, fexpr) in fields {
                        if !provided.insert(fname.clone()) {
                            let d = self.err(
                                "E_DUPLICATE_FIELD",
                                format!("duplicate field `{fname}` in `{type_name}` initializer"),
                                fexpr.span,
                            );
                            self.push_err(d);
                        }
                        if let Some((_, expected_fty)) =
                            sig.fields.iter().find(|(n, _)| n == fname)
                        {
                            let found = self.check_expr(fexpr, Some(expected_fty));
                            self.expect_type(expected_fty, &found, fexpr.span);
                        } else {
                            self.check_expr(fexpr, None);
                            let d = self.err(
                                "E_UNKNOWN_FIELD",
                                format!("type `{type_name}` has no field `{fname}`"),
                                fexpr.span,
                            );
                            self.push_err(d);
                        }
                    }
                    for (req_name, _) in &sig.fields {
                        if !provided.contains(req_name) {
                            let d = self.err(
                                "E_MISSING_FIELD",
                                format!(
                                    "missing required field `{req_name}` in `{type_name}` initializer"
                                ),
                                expr.span,
                            );
                            self.push_err(d);
                        }
                    }
                    Ty::Struct(type_name.clone())
                } else {
                    let d = self.err(
                        "E_UNKNOWN_TYPE",
                        format!("unknown struct type `{type_name}`"),
                        expr.span,
                    );
                    self.push_err(d);
                    Ty::Unknown
                }
            }
            ExprKind::WithUpdate { base, updates } => {
                let bty = self.check_expr(base, expected);
                match &bty {
                    Ty::Struct(sname) => {
                        if let Some(sig) = self.structs.get(sname).cloned() {
                            for (fname, fexpr) in updates {
                                if let Some((_, fty)) =
                                    sig.fields.iter().find(|(n, _)| n == fname)
                                {
                                    let found = self.check_expr(fexpr, Some(fty));
                                    self.expect_type(fty, &found, fexpr.span);
                                } else {
                                    self.check_expr(fexpr, None);
                                    let d = self.err(
                                        "E_UNKNOWN_FIELD",
                                        format!("type `{sname}` has no field `{fname}`"),
                                        fexpr.span,
                                    );
                                    self.push_err(d);
                                }
                            }
                        }
                    }
                    Ty::Unknown => {}
                    other => {
                        let d = self.err(
                            "E_WITH_NON_STRUCT",
                            format!(
                                "`with (...)` record update requires a struct type, found `{}`",
                                other.display()
                            ),
                            expr.span,
                        );
                        self.push_err(d);
                    }
                }
                bty
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => {
                if let Some(esig) = self.enums.get(enum_name).cloned() {
                    self.record_dep(format!("enum:{enum_name}"));
                    if let Some((_, vfields)) =
                        esig.variants.iter().find(|(vn, _)| vn == variant)
                    {
                        if args.len() != vfields.len() {
                            let d = self.err(
                                "E_ENUM_ARITY",
                                format!(
                                    "variant `{enum_name}.{variant}` expects {} argument(s), found {}",
                                    vfields.len(),
                                    args.len()
                                ),
                                expr.span,
                            );
                            self.push_err(d);
                        }
                        for (idx, (label, aexpr)) in args.iter().enumerate() {
                            if let Some((expected_name, expected_ty)) = vfields.get(idx) {
                                if let Some(lbl) = label {
                                    if !expected_name.starts_with('_') && lbl != expected_name {
                                        let d = self.err(
                                            "E_ENUM_FIELD_LABEL",
                                            format!(
                                                "expected argument label `{expected_name}`, found `{lbl}`"
                                            ),
                                            aexpr.span,
                                        );
                                        self.push_err(d);
                                    }
                                }
                                let found = self.check_expr(aexpr, Some(expected_ty));
                                self.expect_type(expected_ty, &found, aexpr.span);
                            } else {
                                self.check_expr(aexpr, None);
                            }
                        }
                    } else {
                        let d = self.err(
                            "E_UNKNOWN_VARIANT",
                            format!("enum `{enum_name}` has no variant `{variant}`"),
                            expr.span,
                        );
                        self.push_err(d);
                    }
                    Ty::Enum(enum_name.clone())
                } else {
                    let d = self.err(
                        "E_UNKNOWN_TYPE",
                        format!("unknown enum `{enum_name}`"),
                        expr.span,
                    );
                    self.push_err(d);
                    Ty::Unknown
                }
            }
            ExprKind::Call { callee, args } => {
                // Handle empty struct init `EmptyStruct()`
                if args.is_empty() {
                    if let Some(ssig) = self.structs.get(callee) {
                        if ssig.fields.is_empty() {
                            self.record_dep(format!("type:{callee}"));
                            let t = Ty::Struct(callee.clone());
                            self.record_ty(expr.span, &t);
                            return t;
                        }
                    }
                }
                self.check_call(callee, args, expected, expr.span)
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let cty = self.check_expr(cond, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &cty, cond.span);
                let tty = self.check_expr(then_expr, expected);
                let ety = self.check_expr(else_expr, Some(&tty));
                self.expect_type(&tty, &ety, else_expr.span)
            }
            ExprKind::Match { scrutinee, arms } => {
                let sty = self.check_expr(scrutinee, None);
                self.check_match_arms(&sty, arms, expected, expr.span)
            }
            ExprKind::Pipe { lhs, stage } => self.check_pipe(lhs, stage, expected, expr.span),
        };

        self.record_ty(expr.span, &ty);
        ty
    }

    fn collect_expr_vars(expr: &Expr, out: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::Ident(s) => out.push(s.clone()),
            ExprKind::ListLit(es) => {
                for e in es {
                    Self::collect_expr_vars(e, out);
                }
            }
            ExprKind::MapLit(kvs) => {
                for (k, v) in kvs {
                    Self::collect_expr_vars(k, out);
                    Self::collect_expr_vars(v, out);
                }
            }
            ExprKind::InterpStr(ps) => {
                for p in ps {
                    if let InterpPart::Expr(e) = p {
                        Self::collect_expr_vars(e, out);
                    }
                }
            }
            ExprKind::OkWrap(e)
            | ExprKind::ErrWrap(e)
            | ExprKind::SomeWrap(e)
            | ExprKind::Unary { expr: e, .. }
            | ExprKind::Try(e)
            | ExprKind::Field { base: e, .. } => Self::collect_expr_vars(e, out),
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Index { base: lhs, index: rhs } => {
                Self::collect_expr_vars(lhs, out);
                Self::collect_expr_vars(rhs, out);
            }
            ExprKind::StructInit { fields, .. } => {
                for (_, e) in fields {
                    Self::collect_expr_vars(e, out);
                }
            }
            ExprKind::WithUpdate { base, updates } => {
                Self::collect_expr_vars(base, out);
                for (_, e) in updates {
                    Self::collect_expr_vars(e, out);
                }
            }
            ExprKind::EnumInit { args, .. } => {
                for (_, e) in args {
                    Self::collect_expr_vars(e, out);
                }
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    Self::collect_expr_vars(&a.expr, out);
                }
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                Self::collect_expr_vars(cond, out);
                Self::collect_expr_vars(then_expr, out);
                Self::collect_expr_vars(else_expr, out);
            }
            ExprKind::Match { scrutinee, .. } => Self::collect_expr_vars(scrutinee, out),
            ExprKind::Pipe { lhs, .. } => Self::collect_expr_vars(lhs, out),
            _ => {}
        }
    }

    /// Enforce Blocks' Law of Exclusivity (`inout` safety without Rust borrow-checker noise):
    /// 1. `inout` args must refer to a `mut` or `inout` variable.
    /// 2. No variable passed as `inout` may appear in any other argument of the same call.
    fn verify_inout_exclusivity(&mut self, args: &[CallArg], param_inout: &[bool], callee: &str) {
        let mut inout_vars: Vec<(usize, String, Span)> = Vec::new();
        let mut per_arg_vars: Vec<Vec<String>> = Vec::with_capacity(args.len());

        for (i, arg) in args.iter().enumerate() {
            let mut vars = Vec::new();
            Self::collect_expr_vars(&arg.expr, &mut vars);
            per_arg_vars.push(vars);

            let expected_inout = param_inout.get(i).copied().unwrap_or(false);
            if expected_inout && !arg.is_inout {
                let d = self
                    .err(
                        "E_MISSING_INOUT",
                        format!(
                            "parameter #{} of `{callee}` mutates in place and requires `inout` at call site",
                            i + 1
                        ),
                        arg.span,
                    )
                    .with_hint("Prefix the argument with `inout`, e.g. `inout items`");
                self.push_err(d);
            } else if !expected_inout && arg.is_inout {
                let d = self
                    .err(
                        "E_UNEXPECTED_INOUT",
                        format!("parameter #{} of `{callee}` is read-only, remove `inout`", i + 1),
                        arg.span,
                    )
                    .with_hint("Remove `inout` from this call argument");
                self.push_err(d);
            }

            if expected_inout || arg.is_inout {
                match &arg.expr.kind {
                    ExprKind::Ident(vname) => {
                        if let Some(vinfo) = self.lookup_var(vname) {
                            if !vinfo.is_mut {
                                let d = self
                                    .err(
                                        "E_IMMUTABLE_INOUT",
                                        format!(
                                            "cannot pass immutable binding `{vname}` as `inout`"
                                        ),
                                        arg.span,
                                    )
                                    .with_hint(format!(
                                        "Declare `{vname}` with `mut {vname} = ...` or `inout {vname}`"
                                    ));
                                self.push_err(d);
                            }
                        }
                        inout_vars.push((i, vname.clone(), arg.span));
                    }
                    _ => {
                        let d = self
                            .err(
                                "E_INOUT_MUST_BE_VAR",
                                "`inout` argument must be a direct mutable variable name",
                                arg.span,
                            )
                            .with_hint("Bind the value to a `mut` variable before passing `inout`");
                        self.push_err(d);
                    }
                }
            }
        }

        // Check aliasing across distinct arguments
        for (inout_idx, vname, span) in &inout_vars {
            for (other_idx, other_vars) in per_arg_vars.iter().enumerate() {
                if other_idx != *inout_idx && other_vars.iter().any(|v| v == vname) {
                    let d = self
                        .err(
                            "E_ALIAS_INOUT",
                            format!(
                                "exclusive `inout` borrow of `{vname}` conflicts with another access to `{vname}` in call to `{callee}`"
                            ),
                            *span,
                        )
                        .with_hint(format!(
                            "Evaluate read expressions of `{vname}` into a `let tmp = ...` binding before calling `{callee}`"
                        ));
                    self.push_err(d);
                    break;
                }
            }
        }
    }

    fn check_call(
        &mut self,
        callee: &str,
        args: &[CallArg],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        // User-defined function
        if let Some(sig) = self.fns.get(callee).cloned() {
            self.record_dep(format!("fn:{callee}"));
            for cap in &sig.capabilities {
                self.require_capability(*cap, callee, span);
            }
            if args.len() != sig.params.len() {
                let d = self.err(
                    "E_ARITY",
                    format!(
                        "function `{callee}` expects {} argument(s), found {}",
                        sig.params.len(),
                        args.len()
                    ),
                    span,
                );
                self.push_err(d);
            }
            let param_inouts: Vec<bool> = sig.params.iter().map(|(_, _, io)| *io).collect();
            self.verify_inout_exclusivity(args, &param_inouts, callee);
            for (i, arg) in args.iter().enumerate() {
                if let Some((_, pty, _)) = sig.params.get(i) {
                    let aty = self.check_expr(&arg.expr, Some(pty));
                    self.expect_type(pty, &aty, arg.expr.span);
                } else {
                    self.check_expr(&arg.expr, None);
                }
            }
            return sig.ret;
        }

        // Built-in standard library functions
        self.check_builtin_call(callee, args, expected, span)
    }

    fn check_arity(&mut self, callee: &str, args: &[CallArg], expected_n: usize, span: Span) -> bool {
        if args.len() != expected_n {
            let d = self.err(
                "E_ARITY",
                format!(
                    "built-in `{callee}` expects {expected_n} argument(s), found {}",
                    args.len()
                ),
                span,
            );
            self.push_err(d);
            false
        } else {
            true
        }
    }

    fn check_builtin_call(
        &mut self,
        callee: &str,
        args: &[CallArg],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        match callee {
            // ---- Capability-Gated Effects ----
            "print" | "println" | "eprintln" => {
                self.require_capability(Capability::Io, callee, span);
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if t == Ty::Unit {
                        let d = self.err("E_PRINT_UNIT", "cannot print `Unit` value", args[0].span);
                        self.push_err(d);
                    }
                }
                Ty::Unit
            }
            "read_file" => {
                self.require_capability(Capability::FsRead, callee, span);
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Result(Box::new(Ty::Str), Box::new(Ty::Str))
            }
            "file_exists" => {
                self.require_capability(Capability::FsRead, callee, span);
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Bool
            }
            "write_file" | "append_file" => {
                self.require_capability(Capability::FsWrite, callee, span);
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t1, args[1].span);
                }
                Ty::Result(Box::new(Ty::Unit), Box::new(Ty::Str))
            }
            "env_get" => {
                self.require_capability(Capability::Env, callee, span);
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Option(Box::new(Ty::Str))
            }
            "args" => {
                self.require_capability(Capability::Env, callee, span);
                self.check_arity(callee, args, 0, span);
                Ty::List(Box::new(Ty::Str))
            }
            "now_ms" | "now_ns" => {
                self.require_capability(Capability::Time, callee, span);
                self.check_arity(callee, args, 0, span);
                Ty::Int
            }
            "rand_int" => {
                self.require_capability(Capability::Rand, callee, span);
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t1, args[1].span);
                }
                Ty::Int
            }

            // ---- Pure Testing & Assertions ----
            "assert_eq" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, None);
                    let t1 = self.check_expr(&args[1].expr, Some(&t0));
                    self.expect_type(&t0, &t1, args[1].span);
                }
                Ty::Unit
            }

            // ---- Pure Math & Conversions ----
            "abs" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, expected);
                    if !matches!(t, Ty::Int | Ty::Float | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", "`abs` requires `Int` or `Float`", args[0].span);
                        self.push_err(d);
                    }
                    return t;
                }
                Ty::Int
            }
            "min" | "max" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, expected);
                    let t1 = self.check_expr(&args[1].expr, Some(&t0));
                    let u = self.expect_type(&t0, &t1, args[1].span);
                    if !matches!(u, Ty::Int | Ty::Float | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", format!("`{callee}` requires `Int` or `Float`"), span);
                        self.push_err(d);
                    }
                    return u;
                }
                Ty::Int
            }
            "clamp" => {
                self.verify_inout_exclusivity(args, &[false, false, false], callee);
                if self.check_arity(callee, args, 3, span) {
                    let t0 = self.check_expr(&args[0].expr, expected);
                    let t1 = self.check_expr(&args[1].expr, Some(&t0));
                    let t2 = self.check_expr(&args[2].expr, Some(&t0));
                    self.expect_type(&t0, &t1, args[1].span);
                    return self.expect_type(&t0, &t2, args[2].span);
                }
                Ty::Int
            }
            "to_float" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Int | Ty::Float | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", "`to_float` expects `Int` or `Float`", args[0].span);
                        self.push_err(d);
                    }
                }
                Ty::Float
            }
            "to_int" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Float | Ty::Int | Ty::Bool | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", "`to_int` expects `Float`, `Int`, or `Bool`", args[0].span);
                        self.push_err(d);
                    }
                }
                Ty::Int
            }
            "to_str" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    self.check_expr(&args[0].expr, None);
                }
                Ty::Str
            }
            "parse_int" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Result(Box::new(Ty::Int), Box::new(Ty::Str))
            }
            "parse_float" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Result(Box::new(Ty::Float), Box::new(Ty::Str))
            }
            "sqrt" | "floor" | "ceil" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Float));
                    self.expect_type(&Ty::Float, &t, args[0].span);
                }
                Ty::Float
            }
            "pow" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Float));
                    self.expect_type(&Ty::Float, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Float));
                    self.expect_type(&Ty::Float, &t1, args[1].span);
                }
                Ty::Float
            }

            // ---- Pure String Operations ----
            "trim" | "upper" | "lower" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t, args[0].span);
                }
                Ty::Str
            }
            "contains" | "starts_with" | "ends_with" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, None);
                    if callee == "contains" {
                        match t0 {
                            Ty::Str => {
                                let t1 = self.check_expr(&args[1].expr, Some(&Ty::Str));
                                self.expect_type(&Ty::Str, &t1, args[1].span);
                            }
                            Ty::List(elem) => {
                                let t1 = self.check_expr(&args[1].expr, Some(&elem));
                                self.expect_type(&elem, &t1, args[1].span);
                            }
                            Ty::Unknown => {
                                self.check_expr(&args[1].expr, None);
                            }
                            other => {
                                let d = self.err(
                                    "E_TYPE_MISMATCH",
                                    format!("`contains` expects `Str` or `List[T]`, found `{}`", other.display()),
                                    args[0].span,
                                );
                                self.push_err(d);
                            }
                        }
                    } else {
                        self.expect_type(&Ty::Str, &t0, args[0].span);
                        let t1 = self.check_expr(&args[1].expr, Some(&Ty::Str));
                        self.expect_type(&Ty::Str, &t1, args[1].span);
                    }
                }
                Ty::Bool
            }
            "replace" => {
                self.verify_inout_exclusivity(args, &[false, false, false], callee);
                if self.check_arity(callee, args, 3, span) {
                    for a in args {
                        let t = self.check_expr(&a.expr, Some(&Ty::Str));
                        self.expect_type(&Ty::Str, &t, a.span);
                    }
                }
                Ty::Str
            }
            "split" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t1, args[1].span);
                }
                Ty::List(Box::new(Ty::Str))
            }
            "lines" | "chars" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t0, args[0].span);
                }
                Ty::List(Box::new(Ty::Str))
            }
            "join" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let list_str = Ty::List(Box::new(Ty::Str));
                    let t0 = self.check_expr(&args[0].expr, Some(&list_str));
                    self.expect_type(&list_str, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t1, args[1].span);
                }
                Ty::Str
            }
            "slice_str" => {
                self.verify_inout_exclusivity(args, &[false, false, false], callee);
                if self.check_arity(callee, args, 3, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t1, args[1].span);
                    let t2 = self.check_expr(&args[2].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t2, args[2].span);
                }
                Ty::Str
            }
            "char_at" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Str));
                    self.expect_type(&Ty::Str, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t1, args[1].span);
                }
                Ty::Option(Box::new(Ty::Str))
            }

            // ---- Pure Collection Operations ----
            "len" | "count" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Str | Ty::List(_) | Ty::Map(_, _) | Ty::Unknown) {
                        let d = self.err(
                            "E_TYPE_MISMATCH",
                            format!("`{callee}` requires `Str`, `List[T]`, or `Map[K, V]`, found `{}`", t.display()),
                            args[0].span,
                        );
                        self.push_err(d);
                    }
                }
                Ty::Int
            }
            "is_empty" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Str | Ty::List(_) | Ty::Map(_, _) | Ty::Unknown) {
                        let d = self.err(
                            "E_TYPE_MISMATCH",
                            format!("`is_empty` requires `Str`, `List[T]`, or `Map[K, V]`, found `{}`", t.display()),
                            args[0].span,
                        );
                        self.push_err(d);
                    }
                }
                Ty::Bool
            }
            "push" => {
                self.verify_inout_exclusivity(args, &[true, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let lt = self.check_expr(&args[0].expr, None);
                    match lt {
                        Ty::List(elem) => {
                            let vt = self.check_expr(&args[1].expr, Some(&elem));
                            self.expect_type(&elem, &vt, args[1].span);
                        }
                        Ty::Unknown => {
                            self.check_expr(&args[1].expr, None);
                        }
                        other => {
                            let d = self.err(
                                "E_TYPE_MISMATCH",
                                format!("`push` requires `inout List[T]`, found `{}`", other.display()),
                                args[0].span,
                            );
                            self.push_err(d);
                        }
                    }
                }
                Ty::Unit
            }
            "pop" => {
                self.verify_inout_exclusivity(args, &[true], callee);
                if self.check_arity(callee, args, 1, span) {
                    let lt = self.check_expr(&args[0].expr, None);
                    if let Ty::List(elem) = lt {
                        return Ty::Option(elem);
                    }
                }
                Ty::Option(Box::new(Ty::Unknown))
            }
            "get" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let lt = self.check_expr(&args[0].expr, None);
                    let it = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &it, args[1].span);
                    if let Ty::List(elem) = lt {
                        return Ty::Option(elem);
                    }
                }
                Ty::Option(Box::new(Ty::Unknown))
            }
            "range" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t0, args[0].span);
                    let t1 = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &t1, args[1].span);
                }
                Ty::List(Box::new(Ty::Int))
            }
            "repeat" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let elem = self.check_expr(&args[0].expr, None);
                    let cnt = self.check_expr(&args[1].expr, Some(&Ty::Int));
                    self.expect_type(&Ty::Int, &cnt, args[1].span);
                    return Ty::List(Box::new(elem));
                }
                Ty::List(Box::new(Ty::Unknown))
            }
            "sum" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let lt = self.check_expr(&args[0].expr, None);
                    match lt {
                        Ty::List(elem) if matches!(*elem, Ty::Int | Ty::Float) => return *elem,
                        Ty::Unknown => return Ty::Unknown,
                        other => {
                            let d = self.err(
                                "E_TYPE_MISMATCH",
                                format!("`sum` expects `List[Int]` or `List[Float]`, found `{}`", other.display()),
                                args[0].span,
                            );
                            self.push_err(d);
                        }
                    }
                }
                Ty::Int
            }
            "sort" | "reverse" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let lt = self.check_expr(&args[0].expr, None);
                    if let Ty::List(ref elem) = lt {
                        if callee == "sort"
                            && !matches!(**elem, Ty::Int | Ty::Str | Ty::Bool | Ty::Unknown)
                        {
                            let d = self.err(
                                "E_TYPE_MISMATCH",
                                format!("`sort` requires `List[Int]` or `List[Str]`, found `{}`", lt.display()),
                                args[0].span,
                            );
                            self.push_err(d);
                        }
                        return lt;
                    }
                }
                Ty::List(Box::new(Ty::Unknown))
            }
            "concat" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, None);
                    let t1 = self.check_expr(&args[1].expr, Some(&t0));
                    return self.expect_type(&t0, &t1, args[1].span);
                }
                Ty::List(Box::new(Ty::Unknown))
            }

            // ---- Pure Map Operations ----
            "map_get" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(k, v) = mt {
                        let kt = self.check_expr(&args[1].expr, Some(&k));
                        self.expect_type(&k, &kt, args[1].span);
                        return Ty::Option(v);
                    }
                }
                Ty::Option(Box::new(Ty::Unknown))
            }
            "map_has" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(k, _) = mt {
                        let kt = self.check_expr(&args[1].expr, Some(&k));
                        self.expect_type(&k, &kt, args[1].span);
                    }
                }
                Ty::Bool
            }
            "map_set" => {
                self.verify_inout_exclusivity(args, &[true, false, false], callee);
                if self.check_arity(callee, args, 3, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(k, v) = mt {
                        let kt = self.check_expr(&args[1].expr, Some(&k));
                        self.expect_type(&k, &kt, args[1].span);
                        let vt = self.check_expr(&args[2].expr, Some(&v));
                        self.expect_type(&v, &vt, args[2].span);
                    }
                }
                Ty::Unit
            }
            "map_remove" => {
                self.verify_inout_exclusivity(args, &[true, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(k, v) = mt {
                        let kt = self.check_expr(&args[1].expr, Some(&k));
                        self.expect_type(&k, &kt, args[1].span);
                        return Ty::Option(v);
                    }
                }
                Ty::Option(Box::new(Ty::Unknown))
            }
            "map_keys" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(k, _) = mt {
                        return Ty::List(k);
                    }
                }
                Ty::List(Box::new(Ty::Unknown))
            }
            "map_values" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let mt = self.check_expr(&args[0].expr, None);
                    if let Ty::Map(_, v) = mt {
                        return Ty::List(v);
                    }
                }
                Ty::List(Box::new(Ty::Unknown))
            }

            // ---- Option & Result Helpers ----
            "is_some" | "is_none" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Option(_) | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", format!("`{callee}` expects `T?`"), args[0].span);
                        self.push_err(d);
                    }
                }
                Ty::Bool
            }
            "is_ok" | "is_err" => {
                self.verify_inout_exclusivity(args, &[false], callee);
                if self.check_arity(callee, args, 1, span) {
                    let t = self.check_expr(&args[0].expr, None);
                    if !matches!(t, Ty::Result(_, _) | Ty::Unknown) {
                        let d = self.err("E_TYPE_MISMATCH", format!("`{callee}` expects `T ! E`"), args[0].span);
                        self.push_err(d);
                    }
                }
                Ty::Bool
            }
            "unwrap_or" => {
                self.verify_inout_exclusivity(args, &[false, false], callee);
                if self.check_arity(callee, args, 2, span) {
                    let t0 = self.check_expr(&args[0].expr, None);
                    match t0 {
                        Ty::Option(inner) | Ty::Result(inner, _) => {
                            let t1 = self.check_expr(&args[1].expr, Some(&inner));
                            return self.expect_type(&inner, &t1, args[1].span);
                        }
                        Ty::Unknown => return self.check_expr(&args[1].expr, expected),
                        other => {
                            let d = self.err(
                                "E_TYPE_MISMATCH",
                                format!("`unwrap_or` expects `T?` or `T ! E`, found `{}`", other.display()),
                                args[0].span,
                            );
                            self.push_err(d);
                        }
                    }
                }
                Ty::Unknown
            }

            _ => {
                for a in args {
                    self.check_expr(&a.expr, None);
                }
                let d = self.err(
                    "E_UNDEFINED_FN",
                    format!("undefined function `{callee}`"),
                    span,
                );
                self.push_err(d);
                Ty::Unknown
            }
        }
    }

    fn check_pipe(
        &mut self,
        lhs: &Expr,
        stage: &PipeStage,
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let lty = self.check_expr(lhs, None);
        match stage {
            PipeStage::Filter { param, body } => {
                let elem = self.expect_list_for_pipe(&lty, "filter", lhs.span);
                self.push_scope();
                self.define_var(param.clone(), elem.clone(), false);
                let bty = self.check_expr(body, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &bty, body.span);
                self.pop_scope();
                Ty::List(Box::new(elem))
            }
            PipeStage::Map { param, body } => {
                let elem = self.expect_list_for_pipe(&lty, "map", lhs.span);
                let out_hint = match expected {
                    Some(Ty::List(o)) => Some(o.as_ref()),
                    _ => None,
                };
                self.push_scope();
                self.define_var(param.clone(), elem, false);
                let out_ty = self.check_expr(body, out_hint);
                self.pop_scope();
                Ty::List(Box::new(out_ty))
            }
            PipeStage::Fold {
                init,
                acc_param,
                item_param,
                body,
            } => {
                let elem = self.expect_list_for_pipe(&lty, "fold", lhs.span);
                let acc_ty = self.check_expr(init, expected);
                self.push_scope();
                self.define_var(acc_param.clone(), acc_ty.clone(), false);
                self.define_var(item_param.clone(), elem, false);
                let bty = self.check_expr(body, Some(&acc_ty));
                let res = self.expect_type(&acc_ty, &bty, body.span);
                self.pop_scope();
                res
            }
            PipeStage::Any { param, body } | PipeStage::All { param, body } => {
                let elem = self.expect_list_for_pipe(&lty, "any/all", lhs.span);
                self.push_scope();
                self.define_var(param.clone(), elem, false);
                let bty = self.check_expr(body, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &bty, body.span);
                self.pop_scope();
                Ty::Bool
            }
            PipeStage::Find { param, body } => {
                let elem = self.expect_list_for_pipe(&lty, "find", lhs.span);
                self.push_scope();
                self.define_var(param.clone(), elem.clone(), false);
                let bty = self.check_expr(body, Some(&Ty::Bool));
                self.expect_type(&Ty::Bool, &bty, body.span);
                self.pop_scope();
                Ty::Option(Box::new(elem))
            }
            PipeStage::Call { callee, extra_args } => {
                let mut full_args = Vec::with_capacity(1 + extra_args.len());
                full_args.push(CallArg {
                    is_inout: false,
                    expr: lhs.clone(),
                    span: lhs.span,
                });
                full_args.extend(extra_args.iter().cloned());
                self.check_call(callee, &full_args, expected, span)
            }
        }
    }

    fn expect_list_for_pipe(&mut self, lty: &Ty, op: &str, span: Span) -> Ty {
        match lty {
            Ty::List(elem) => (**elem).clone(),
            Ty::Unknown => Ty::Unknown,
            other => {
                let d = self.err(
                    "E_PIPE_NOT_LIST",
                    format!("pipeline `{op}` expects `List[T]` input, found `{}`", other.display()),
                    span,
                );
                self.push_err(d);
                Ty::Unknown
            }
        }
    }

    fn check_match_arms(
        &mut self,
        scrutinee_ty: &Ty,
        arms: &[MatchArm],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        if arms.is_empty() {
            let d = self.err("E_EMPTY_MATCH", "`match` expression must have at least one `case` arm", span);
            self.push_err(d);
            return Ty::Unknown;
        }

        let mut has_wildcard = false;
        let mut covered_bool = BTreeSet::new();
        let mut covered_opt = BTreeSet::new();
        let mut covered_res = BTreeSet::new();
        let mut covered_variants = BTreeSet::new();

        let mut result_ty: Option<Ty> = expected.cloned();

        for arm in arms {
            self.push_scope();
            match &arm.pattern {
                Pattern::Wildcard(_) => {
                    has_wildcard = true;
                }
                Pattern::Bind(name, _) => {
                    has_wildcard = true;
                    self.define_var(name.clone(), scrutinee_ty.clone(), false);
                }
                Pattern::IntLit(_, pspan) => {
                    self.expect_type(scrutinee_ty, &Ty::Int, *pspan);
                }
                Pattern::BoolLit(b, pspan) => {
                    self.expect_type(scrutinee_ty, &Ty::Bool, *pspan);
                    covered_bool.insert(*b);
                }
                Pattern::StrLit(_, pspan) => {
                    self.expect_type(scrutinee_ty, &Ty::Str, *pspan);
                }
                Pattern::NoneLit(pspan) => match scrutinee_ty {
                    Ty::Option(_) => {
                        covered_opt.insert("none");
                    }
                    Ty::Unknown => {}
                    other => {
                        let d = self.err(
                            "E_PATTERN_TYPE",
                            format!("`none` pattern cannot match `{}`", other.display()),
                            *pspan,
                        );
                        self.push_err(d);
                    }
                },
                Pattern::Some(bind, pspan) => match scrutinee_ty {
                    Ty::Option(inner) => {
                        covered_opt.insert("some");
                        self.define_var(bind.clone(), (**inner).clone(), false);
                    }
                    Ty::Unknown => {
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                    other => {
                        let d = self.err(
                            "E_PATTERN_TYPE",
                            format!("`some(...)` pattern cannot match `{}`", other.display()),
                            *pspan,
                        );
                        self.push_err(d);
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                },
                Pattern::Ok(bind, pspan) => match scrutinee_ty {
                    Ty::Result(ok_t, _) => {
                        covered_res.insert("ok");
                        self.define_var(bind.clone(), (**ok_t).clone(), false);
                    }
                    Ty::Unknown => {
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                    other => {
                        let d = self.err(
                            "E_PATTERN_TYPE",
                            format!("`ok(...)` pattern cannot match `{}`", other.display()),
                            *pspan,
                        );
                        self.push_err(d);
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                },
                Pattern::Err(bind, pspan) => match scrutinee_ty {
                    Ty::Result(_, err_t) => {
                        covered_res.insert("err");
                        self.define_var(bind.clone(), (**err_t).clone(), false);
                    }
                    Ty::Unknown => {
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                    other => {
                        let d = self.err(
                            "E_PATTERN_TYPE",
                            format!("`err(...)` pattern cannot match `{}`", other.display()),
                            *pspan,
                        );
                        self.push_err(d);
                        self.define_var(bind.clone(), Ty::Unknown, false);
                    }
                },
                Pattern::EnumVariant {
                    enum_name,
                    variant,
                    bindings,
                    span: pspan,
                } => {
                    self.record_dep(format!("enum:{enum_name}"));
                    self.expect_type(scrutinee_ty, &Ty::Enum(enum_name.clone()), *pspan);
                    if let Some(esig) = self.enums.get(enum_name).cloned() {
                        if let Some((_, vfields)) =
                            esig.variants.iter().find(|(vn, _)| vn == variant)
                        {
                            covered_variants.insert(variant.clone());
                            if bindings.len() != vfields.len() {
                                let d = self.err(
                                    "E_PATTERN_ARITY",
                                    format!(
                                        "pattern `{enum_name}.{variant}` expects {} binding(s), found {}",
                                        vfields.len(),
                                        bindings.len()
                                    ),
                                    *pspan,
                                );
                                self.push_err(d);
                            }
                            for (i, b) in bindings.iter().enumerate() {
                                let bty = vfields
                                    .get(i)
                                    .map(|(_, t)| t.clone())
                                    .unwrap_or(Ty::Unknown);
                                if b != "_" {
                                    self.define_var(b.clone(), bty, false);
                                }
                            }
                        } else {
                            let d = self.err(
                                "E_UNKNOWN_VARIANT",
                                format!("enum `{enum_name}` has no variant `{variant}`"),
                                *pspan,
                            );
                            self.push_err(d);
                        }
                    }
                }
            }

            let arm_ty = self.check_block_stmts(&arm.body, result_ty.as_ref());
            if !Self::block_definitely_returns(&arm.body) {
                match &result_ty {
                    Some(exp_ty) => {
                        let u = self.expect_type(exp_ty, &arm_ty, arm.span);
                        result_ty = Some(u);
                    }
                    None => {
                        result_ty = Some(arm_ty);
                    }
                }
            }
            self.pop_scope();
        }

        // Exhaustiveness verification
        if !has_wildcard {
            match scrutinee_ty {
                Ty::Bool => {
                    if covered_bool.len() < 2 {
                        let missing = if !covered_bool.contains(&true) {
                            "true"
                        } else {
                            "false"
                        };
                        let d = self
                            .err(
                                "E_NON_EXHAUSTIVE_MATCH",
                                format!("non-exhaustive `match` on `Bool`: missing `{missing}`"),
                                span,
                            )
                            .with_hint(format!("Add `case {missing} => ...` or `case _ => ...`"));
                        self.push_err(d);
                    }
                }
                Ty::Option(_) => {
                    if !covered_opt.contains("some") || !covered_opt.contains("none") {
                        let missing = if !covered_opt.contains("some") {
                            "some(val)"
                        } else {
                            "none"
                        };
                        let d = self
                            .err(
                                "E_NON_EXHAUSTIVE_MATCH",
                                format!(
                                    "non-exhaustive `match` on `{}`: missing `{missing}`",
                                    scrutinee_ty.display()
                                ),
                                span,
                            )
                            .with_hint(format!("Add `case {missing} => ...`"));
                        self.push_err(d);
                    }
                }
                Ty::Result(_, _) => {
                    if !covered_res.contains("ok") || !covered_res.contains("err") {
                        let missing = if !covered_res.contains("ok") {
                            "ok(val)"
                        } else {
                            "err(e)"
                        };
                        let d = self
                            .err(
                                "E_NON_EXHAUSTIVE_MATCH",
                                format!(
                                    "non-exhaustive `match` on `{}`: missing `{missing}`",
                                    scrutinee_ty.display()
                                ),
                                span,
                            )
                            .with_hint(format!("Add `case {missing} => ...`"));
                        self.push_err(d);
                    }
                }
                Ty::Enum(ename) => {
                    if let Some(esig) = self.enums.get(ename) {
                        let missing: Vec<String> = esig
                            .variants
                            .iter()
                            .filter(|(vn, _)| !covered_variants.contains(vn))
                            .map(|(vn, fs)| {
                                if fs.is_empty() {
                                    format!("{ename}.{vn}")
                                } else {
                                    let args: Vec<&str> =
                                        fs.iter().map(|(n, _)| n.as_str()).collect();
                                    format!("{ename}.{vn}({})", args.join(", "))
                                }
                            })
                            .collect();
                        if !missing.is_empty() {
                            let d = self
                                .err(
                                    "E_NON_EXHAUSTIVE_MATCH",
                                    format!(
                                        "non-exhaustive `match` on `{ename}`: missing variant(s) {}",
                                        missing.join(", ")
                                    ),
                                    span,
                                )
                                .with_hint(format!(
                                    "Add match arm(s) for: {} (or `case _ => ...`)",
                                    missing.join(", ")
                                ));
                            self.push_err(d);
                        }
                    }
                }
                Ty::Int | Ty::Str => {
                    let d = self
                        .err(
                            "E_NON_EXHAUSTIVE_MATCH",
                            format!(
                                "non-exhaustive `match` on `{}` requires a fallback `case _ => ...` arm",
                                scrutinee_ty.display()
                            ),
                            span,
                        )
                        .with_hint("Add a wildcard fallback arm `case _ => ...`");
                    self.push_err(d);
                }
                _ => {}
            }
        }

        result_ty.unwrap_or(Ty::Unit)
    }
}
