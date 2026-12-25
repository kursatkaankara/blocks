//! Native backend: translates a checked program to a single dependency-free Rust file.
//!
//! Blocks has value semantics; the generated code keeps them without needless copies by treating
//! variables, fields and elements as Rust *places* that are borrowed for reads and cloned only when
//! an owned value is required. The exclusivity rules of the checker guarantee the borrows are legal.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ast::*;
use crate::checker::{is_true_literal, CheckedProgram, FnSig, Ty};
use crate::fmt::format_expr_flat;
use crate::interp::MAX_LIST_LEN;
use crate::span::{Span, SpanKey};

const PRELUDE: &str = include_str!("runtime_prelude.rs");

pub fn emit_rust(prog: &Program, checked: &CheckedProgram) -> String {
    let mut cg = Codegen {
        prog,
        checked,
        boxed: boxed_fields(checked),
        scopes: Vec::new(),
        olds: HashMap::new(),
        moved: BTreeSet::new(),
        hoisted: HashMap::new(),
        loops: Vec::new(),
        block: String::new(),
        temps: 0,
    };
    cg.program()
}

pub fn compile_native_binary(
    prog: &Program,
    checked: &CheckedProgram,
    output_bin: &Path,
    opt_level: u8,
) -> Result<String, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let rust_src = emit_rust(prog, checked);
    let tmp_rs = std::env::temp_dir().join(format!(
        "blocks_codegen_{}_{}.rs",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&tmp_rs, &rust_src)
        .map_err(|e| format!("failed to write temporary codegen file `{}`: {e}", tmp_rs.display()))?;

    let result = Command::new(find_rustc())
        .arg("--edition=2021")
        .arg("--crate-name=blocks_app")
        .arg(format!("-Copt-level={}", opt_level.min(3)))
        .arg("-Cpanic=abort")
        .arg(&tmp_rs)
        .arg("-o")
        .arg(output_bin)
        .output();
    let _ = fs::remove_file(&tmp_rs);
    let output = result.map_err(|e| {
        format!("failed to run `rustc`: {e} (native builds need a Rust toolchain, see https://rustup.rs; `blocks run` and `blocks test` do not)")
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("xcrun: error") || stderr.contains("linker `cc` not found") {
            let install = if cfg!(target_os = "macos") { "run `xcode-select --install`" } else { "install a C compiler" };
            return Err(format!("native builds need a linker: {install}, then try again (`blocks run` works without it)"));
        }
        return Err(format!(
            "internal error: the native backend produced code `rustc` rejects (please report it; `blocks run` is unaffected):\n{stderr}"
        ));
    }
    Ok(rust_src)
}

/// `rustc` from the `PATH`, or from where it is usually installed: programs that are not started
/// from a terminal, such as editors and agents, often have a shorter `PATH`.
fn find_rustc() -> PathBuf {
    let on_path = std::env::var_os("PATH")
        .map_or(false, |p| std::env::split_paths(&p).any(|dir| dir.join("rustc").is_file()));
    if on_path {
        return PathBuf::from("rustc");
    }
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo/bin/rustc"));
    let usual = ["/opt/homebrew/bin/rustc", "/usr/local/bin/rustc"].map(PathBuf::from);
    home.into_iter()
        .chain(usual)
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rustc"))
}

/// Fields that must be boxed because their type contains the owner by value.
/// Keys are `(type, field)` for records and `(enum, "variant.index")` for payloads.
fn boxed_fields(checked: &CheckedProgram) -> BTreeSet<(String, String)> {
    fn direct(t: &Ty, out: &mut BTreeSet<String>) {
        match t {
            Ty::Struct(n) | Ty::Enum(n) => {
                out.insert(n.clone());
            }
            Ty::Option(a) => direct(a, out),
            Ty::Result(a, b) => {
                direct(a, out);
                direct(b, out);
            }
            _ => {}
        }
    }
    let mut fields: Vec<(String, String, BTreeSet<String>)> = Vec::new();
    let mut push = |owner: &str, field: String, t: &Ty| {
        let mut d = BTreeSet::new();
        direct(t, &mut d);
        fields.push((owner.to_string(), field, d));
    };
    for s in checked.structs.values() {
        for (n, t) in &s.fields {
            push(&s.name, n.clone(), t);
        }
    }
    for e in checked.enums.values() {
        for (v, payload) in &e.variants {
            for (i, (_, t)) in payload.iter().enumerate() {
                push(&e.name, format!("{v}.{i}"), t);
            }
        }
    }
    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (owner, _, d) in &fields {
        edges.entry(owner).or_default().extend(d.iter().map(String::as_str));
    }
    let reaches = |from: &str, to: &str| {
        let mut seen = BTreeSet::new();
        let mut queue = vec![from];
        while let Some(cur) = queue.pop() {
            if cur == to {
                return true;
            }
            if seen.insert(cur) {
                queue.extend(edges.get(cur).into_iter().flatten());
            }
        }
        false
    };
    fields
        .iter()
        .filter(|(owner, _, d)| d.iter().any(|t| reaches(t, owner)))
        .map(|(owner, field, _)| (owner.clone(), field.clone()))
        .collect()
}

#[derive(Clone)]
struct Var {
    /// Rust place expression naming the value itself, e.g. `v_x` or `(*v_x)`.
    place: String,
    /// The variable owns its value and may be moved out of when the function returns.
    owned: bool,
}

struct Codegen<'a> {
    prog: &'a Program,
    checked: &'a CheckedProgram,
    boxed: BTreeSet<(String, String)>,
    scopes: Vec<HashMap<String, Var>>,
    /// Places holding `old(...)` values, by argument span.
    olds: HashMap<SpanKey, String>,
    /// The variable reads in `x = ...x...` that may take the old value instead of copying it.
    moved: BTreeSet<SpanKey>,
    /// Temporaries holding the index expressions of the place being changed.
    hoisted: HashMap<SpanKey, String>,
    /// Labels of the enclosing loops, innermost last.
    loops: Vec<String>,
    block: String,
    temps: usize,
}

fn is_copy(t: &Ty) -> bool {
    matches!(t, Ty::Unit | Ty::Int | Ty::Float | Ty::Bool | Ty::Var(_) | Ty::Unknown)
}

fn rust_ty(t: &Ty) -> String {
    match t {
        Ty::Unit | Ty::Var(_) | Ty::Unknown => "()".to_string(),
        Ty::Int => "i64".to_string(),
        Ty::Float => "f64".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Str => "String".to_string(),
        Ty::List(a) => format!("Vec<{}>", rust_ty(a)),
        Ty::Map(k, v) => format!("BTreeMap<{}, {}>", rust_ty(k), rust_ty(v)),
        Ty::Option(a) => format!("Option<{}>", rust_ty(a)),
        Ty::Result(o, e) => format!("Result<{}, {}>", rust_ty(o), rust_ty(e)),
        Ty::Struct(n) | Ty::Enum(n) => format!("T_{n}"),
        Ty::Param(n) => format!("G_{n}"),
    }
}

/// `<G_T: __Val, G_K: __Val + Ord>` for a generic function.
fn rust_generics(sig: &FnSig) -> String {
    if sig.type_params.is_empty() {
        return String::new();
    }
    let bounds: Vec<String> = sig
        .type_params
        .iter()
        .map(|p| format!("G_{p}: __Val{}", if sig.key_params.contains(p) { " + Ord" } else { "" }))
        .collect();
    format!("<{}>", bounds.join(", "))
}

/// Rust source for a string literal with exactly these characters.
fn lit(s: &str) -> String {
    format!("{s:?}")
}

/// Escapes text for use inside a `format!` template that is itself a string literal.
fn template(s: &str) -> String {
    let quoted = lit(&s.replace('{', "{{").replace('}', "}}"));
    quoted[1..quoted.len() - 1].to_string()
}

fn pad(n: usize) -> String {
    "    ".repeat(n)
}

impl<'a> Codegen<'a> {
    fn ty(&self, e: &Expr) -> Ty {
        self.checked.ty_at(e.span).cloned().unwrap_or(Ty::Unknown)
    }

    /// Location literal such as `"fn:half at math.blk:3:5"`.
    fn loc(&self, span: Span) -> String {
        let file = self
            .prog
            .files
            .get(span.file as usize)
            .map(String::as_str)
            .unwrap_or("<memory>");
        lit(&format!("{} at {file}:{}:{}", self.block, span.line, span.col))
    }

    fn temp(&mut self) -> String {
        self.temps += 1;
        format!("__t{}", self.temps)
    }

    fn var(&self, name: &str) -> Option<&Var> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn define(&mut self, name: &str, place: String, owned: bool) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string(), Var { place, owned });
        }
    }

    fn is_boxed(&self, owner: &str, field: &str) -> bool {
        self.boxed.contains(&(owner.to_string(), field.to_string()))
    }

    // ---- Items ----

    fn program(&mut self) -> String {
        let mut out = String::from(
            "// Generated by the Blocks compiler.\n#![allow(warnings)]\nuse std::collections::BTreeMap;\nuse std::fmt::Write as _;\nuse std::io::{BufRead, Write};\nuse std::sync::OnceLock;\n\n",
        );
        out.push_str(&format!("const __MAX_LIST_LEN: i64 = {MAX_LIST_LEN};\n\n"));
        out.push_str(PRELUDE);
        out.push_str("\n// ---- Program ----\n\n");

        let structs: Vec<_> = self.checked.structs.values().cloned().collect();
        for s in &structs {
            let n = &s.name;
            out.push_str(&format!("#[derive(Clone, PartialEq)]\nstruct T_{n} {{\n"));
            for (f, t) in &s.fields {
                out.push_str(&format!("    v_{f}: {},\n", self.field_ty(n, f, t)));
            }
            out.push_str("}\n");
            let mut body = format!("o.push_str({});", lit(&format!("{n}(")));
            for (i, (f, _)) in s.fields.iter().enumerate() {
                let sep = if i > 0 { ", " } else { "" };
                body.push_str(&format!(
                    " o.push_str({}); self.v_{f}.debug(o);",
                    lit(&format!("{sep}{f}: "))
                ));
            }
            out.push_str(&format!(
                "impl __Show for T_{n} {{ fn debug(&self, o: &mut String) {{ {body} o.push(')'); }} }}\n\n"
            ));
        }
        for item in &self.prog.items {
            if let Item::Type(t) = item {
                self.block = item.block_id();
                out.push_str(&self.invariant_check(t));
            }
        }

        let enums: Vec<_> = self.checked.enums.values().cloned().collect();
        for e in &enums {
            let n = &e.name;
            out.push_str(&format!("#[derive(Clone, PartialEq)]\nenum T_{n} {{\n"));
            let mut arms = String::new();
            for (v, payload) in &e.variants {
                if payload.is_empty() {
                    out.push_str(&format!("    V_{v},\n"));
                    arms.push_str(&format!(
                        "        T_{n}::V_{v} => o.push_str({}),\n",
                        lit(&format!("{n}.{v}"))
                    ));
                    continue;
                }
                let tys: Vec<String> = payload
                    .iter()
                    .enumerate()
                    .map(|(i, (_, t))| self.field_ty(n, &format!("{v}.{i}"), t))
                    .collect();
                out.push_str(&format!("    V_{v}({}),\n", tys.join(", ")));
                let binds: Vec<String> = (0..payload.len()).map(|i| format!("p{i}")).collect();
                let shows: Vec<String> = binds.iter().map(|b| format!("{b}.debug(o);")).collect();
                arms.push_str(&format!(
                    "        T_{n}::V_{v}({}) => {{ o.push_str({}); {} o.push(')') }}\n",
                    binds.join(", "),
                    lit(&format!("{n}.{v}(")),
                    shows.join(" o.push_str(\", \"); ")
                ));
            }
            out.push_str("}\n");
            out.push_str(&format!(
                "impl __Show for T_{n} {{\n    fn debug(&self, o: &mut String) {{ match self {{\n{arms}    }} }}\n}}\n\n"
            ));
        }

        for item in &self.prog.items {
            self.block = item.block_id();
            match item {
                Item::Const(c) => out.push_str(&self.constant(c)),
                Item::Fn(f) => out.push_str(&self.function(f)),
                _ => {}
            }
        }

        if let Some(sig) = self.checked.fns.get("main") {
            let body = if matches!(sig.ret, Ty::Result(_, _)) {
                "if let Err(e) = f_main() { let _ = std::io::stdout().flush(); eprintln!(\"runtime error[T_MAIN_ERR] in fn:main: `main` returned `err`: {}\", __show(&e)); std::process::exit(1) }"
            } else {
                "f_main()"
            };
            out.push_str(&format!(
                "fn main() {{\n    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {{ {body} }});\n    if worker.expect(\"failed to start\").join().is_err() {{ std::process::exit(1) }}\n}}\n"
            ));
        } else {
            out.push_str("fn main() {}\n");
        }
        out
    }

    /// `i_Name(&value, location)` stops the program if an invariant of the type does not hold.
    fn invariant_check(&mut self, t: &TypeDecl) -> String {
        if t.invariants.is_empty() {
            return String::new();
        }
        let owner = Ty::Struct(t.name.clone());
        self.scopes = vec![HashMap::new()];
        for f in &t.fields {
            let place = self.field_place("__v", &owner, &f.name);
            self.define(&f.name, place, false);
        }
        let mut out = format!("fn i_{0}(__v: &T_{0}, __loc: __Loc) {{\n", t.name);
        for i in &t.invariants {
            let cond = self.owned(&i.cond, 1);
            let vars = self.explain_vars(&i.cond);
            out.push_str(&format!(
                "    if !({cond}) {{ __trap(\"T_INVARIANT\", __loc, format!(\"invariant of `{}` broken: `{}` is false{{}}\", {vars})) }}\n",
                t.name,
                template(&format_expr_flat(&i.cond))
            ));
        }
        out.push_str("}\n\n");
        out
    }

    fn has_invariant(&self, t: &Ty) -> bool {
        matches!(t, Ty::Struct(n) if self.checked.structs.get(n).map_or(false, |s| s.has_invariant))
    }

    fn field_ty(&self, owner: &str, field: &str, t: &Ty) -> String {
        if self.is_boxed(owner, field) {
            format!("Box<{}>", rust_ty(t))
        } else {
            rust_ty(t)
        }
    }

    fn constant(&mut self, c: &ConstDecl) -> String {
        let t = self.checked.consts.get(&c.name).cloned().unwrap_or(Ty::Unknown);
        self.scopes = vec![HashMap::new()];
        let value = self.owned(&c.value, 1);
        let rt = rust_ty(&t);
        if matches!(
            c.value.kind,
            ExprKind::IntLit(_) | ExprKind::FloatLit(_) | ExprKind::BoolLit(_)
        ) {
            return format!("const c_{}: {rt} = {value};\n\n", c.name);
        }
        format!(
            "fn c_{}() -> &'static {rt} {{\n    static VALUE: OnceLock<{rt}> = OnceLock::new();\n    VALUE.get_or_init(|| {value})\n}}\n\n",
            c.name
        )
    }

    fn function(&mut self, f: &FnDecl) -> String {
        let Some(sig) = self.checked.fns.get(&f.name).cloned() else {
            return String::new();
        };
        self.scopes = vec![HashMap::new()];
        self.olds.clear();
        self.temps = 0;

        let mut params = Vec::new();
        let mut forward = Vec::new();
        for (n, t, inout) in &sig.params {
            let v = if n == "_" { "_".to_string() } else { format!("v_{n}") };
            let rt = rust_ty(t);
            let (decl, place, fwd) = if *inout {
                (format!("&mut {rt}"), format!("(*{v})"), format!("&mut *{v}"))
            } else if is_copy(t) {
                (rt, v.clone(), v.clone())
            } else {
                (format!("&{rt}"), format!("(*{v})"), v.clone())
            };
            params.push(format!("{v}: {decl}"));
            forward.push(fwd);
            self.define(n, place, false);
        }
        let params = params.join(", ");
        let ret = rust_ty(&sig.ret);
        let generics = rust_generics(&sig);
        let mut out = format!("fn f_{}{generics}({params}) -> {ret} {{\n", f.name);

        for r in &f.requires {
            let cond = self.owned(&r.cond, 1);
            let fail = match (&r.else_err, &sig.ret) {
                (Some(e), Ty::Result(_, _)) => format!("return Err({});", self.owned(e, 2)),
                (other, _) => {
                    let vars = self.explain_vars(&r.cond);
                    let note = match other {
                        Some(e) => format!("format!(\": {{}}\", {})", self.owned(e, 2)),
                        None => "\"\"".to_string(),
                    };
                    format!(
                        "__trap(\"T_REQUIRE\", {}, format!(\"contract violation [require] in `fn:{}`{{}}: `{}` is false{{}}\", {note}, {vars}));",
                        self.loc(r.span),
                        f.name,
                        template(&format_expr_flat(&r.cond))
                    )
                }
            };
            out.push_str(&format!("    if !({cond}) {{ {fail} }}\n"));
        }

        if f.ensures.is_empty() {
            self.scopes.push(HashMap::new());
            out.push_str(&self.fn_body(f, &sig.ret));
            self.scopes.pop();
            out.push_str("}\n\n");
            return out;
        }

        // `ensure` wraps the body in its own function so that every `return` and `?` is covered.
        let mut old_exprs: Vec<&Expr> = Vec::new();
        for ens in &f.ensures {
            walk_expr(&ens.cond, &mut |e| {
                if let ExprKind::Call { callee, args } = &e.kind {
                    if callee == "old" && args.len() == 1 {
                        old_exprs.push(&args[0].expr);
                    }
                }
            });
        }
        for e in old_exprs {
            let t = self.temp();
            let value = self.owned(e, 1);
            out.push_str(&format!("    let {t}: {} = {value};\n", rust_ty(&self.ty(e))));
            self.olds.insert(e.span.key(), t);
        }
        out.push_str(&format!(
            "    let __ret: {ret} = f_{}__body({});\n",
            f.name,
            forward.join(", ")
        ));
        self.scopes.push(HashMap::new());
        self.define("result", "(*v_result)".to_string(), false);
        let (open, close) = if matches!(sig.ret, Ty::Result(_, _)) {
            ("if let Ok(v_result) = &__ret {", "}")
        } else {
            ("{ let v_result = &__ret;", "}")
        };
        out.push_str(&format!("    {open}\n"));
        for ens in &f.ensures {
            let cond = self.owned(&ens.cond, 2);
            let vars = self.explain_vars(&ens.cond);
            out.push_str(&format!(
                "        if !({cond}) {{ __trap(\"T_ENSURE\", {}, format!(\"contract violation [ensure] in `fn:{}`: `{}` is false{{}}\", {vars})); }}\n",
                self.loc(ens.span),
                f.name,
                template(&format_expr_flat(&ens.cond))
            ));
        }
        self.scopes.pop();
        out.push_str(&format!("    {close}\n    __ret\n}}\n\n"));

        out.push_str(&format!("fn f_{}__body{generics}({params}) -> {ret} {{\n", f.name));
        self.scopes.push(HashMap::new());
        out.push_str(&self.fn_body(f, &sig.ret));
        self.scopes.pop();
        out.push_str("}\n\n");
        out
    }

    fn fn_body(&mut self, f: &FnDecl, ret: &Ty) -> String {
        if *ret == Ty::Unit {
            self.stmts(&f.body, 1)
        } else {
            self.value_block(&f.body, 1, true)
        }
    }

    /// `__vars(&[("n", __dbg(&v_n, 120)), ...])` for the variables a condition mentions.
    fn explain_vars(&self, e: &Expr) -> String {
        let mut names: Vec<String> = Vec::new();
        walk_expr(e, &mut |x| {
            if let ExprKind::Ident(n) = &x.kind {
                if !names.contains(n) && self.var(n).is_some() {
                    names.push(n.clone());
                }
            }
        });
        let parts: Vec<String> = names
            .iter()
            .filter_map(|n| self.var(n).map(|v| format!("({}, __dbg(&{}, 120))", lit(n), v.place)))
            .collect();
        format!("__vars(&[{}])", parts.join(", "))
    }

    // ---- Statements ----

    fn scoped(&mut self, f: impl FnOnce(&mut Self) -> String) -> String {
        self.scopes.push(HashMap::new());
        let s = f(self);
        self.scopes.pop();
        s
    }

    /// The label of a new loop and its body, in which `break` and `continue` refer to that label.
    fn loop_body(&mut self, f: impl FnOnce(&mut Self) -> String) -> (String, String) {
        let label = self.label("l");
        self.loops.push(label.clone());
        let b = self.scoped(f);
        self.loops.pop();
        (label, b)
    }

    fn loop_label(&self) -> &str {
        self.loops.last().map(String::as_str).unwrap_or("")
    }

    fn label(&mut self, prefix: &str) -> String {
        self.temps += 1;
        format!("'{prefix}{}", self.temps)
    }

    fn stmts(&mut self, stmts: &[Stmt], ind: usize) -> String {
        stmts.iter().map(|s| self.stmt(s, ind)).collect()
    }

    /// Statements followed by the block's value. `fn_tail`: the value leaves the function, so owned
    /// locals can be moved instead of cloned.
    fn value_block(&mut self, stmts: &[Stmt], ind: usize, fn_tail: bool) -> String {
        let Some((last, init)) = stmts.split_last() else {
            return String::new();
        };
        let mut out = self.stmts(init, ind);
        match last {
            Stmt::Expr(e) => {
                let v = if fn_tail { self.returned(e, ind) } else { self.owned(e, ind) };
                out.push_str(&format!("{}{v}\n", pad(ind)));
            }
            Stmt::If {
                branches,
                else_body: Some(eb),
                ..
            } => {
                let p = pad(ind);
                out.push_str(&p);
                for (cond, body) in branches {
                    let c = self.owned(cond, ind);
                    let b = self.scoped(|s| s.value_block(body, ind + 1, fn_tail));
                    out.push_str(&format!("if {c} {{\n{b}{p}}} else "));
                }
                let b = self.scoped(|s| s.value_block(eb, ind + 1, fn_tail));
                out.push_str(&format!("{{\n{b}{p}}}\n"));
            }
            other => out.push_str(&self.stmt(other, ind)),
        }
        out
    }

    /// An expression whose value leaves the current function.
    fn returned(&mut self, e: &Expr, ind: usize) -> String {
        match &e.kind {
            ExprKind::Ident(n) => match self.var(n) {
                Some(v) if v.owned => v.place.clone(),
                _ => self.owned(e, ind),
            },
            ExprKind::OkWrap(x) | ExprKind::ErrWrap(x) | ExprKind::SomeWrap(x) => {
                let v = self.returned(x, ind);
                self.wrap(e, v)
            }
            _ => self.owned(e, ind),
        }
    }

    fn wrap(&self, e: &Expr, value: String) -> String {
        let ctor = match (&e.kind, self.ty(e)) {
            (ExprKind::OkWrap(_), Ty::Result(o, x)) => {
                format!("Ok::<{}, {}>", rust_ty(&o), rust_ty(&x))
            }
            (ExprKind::ErrWrap(_), Ty::Result(o, x)) => {
                format!("Err::<{}, {}>", rust_ty(&o), rust_ty(&x))
            }
            _ => "Some".to_string(),
        };
        format!("{ctor}({value})")
    }

    fn stmt(&mut self, s: &Stmt, ind: usize) -> String {
        let p = pad(ind);
        match s {
            Stmt::Comment(_) => String::new(),
            Stmt::Let { name, value, .. } => {
                let t = rust_ty(&self.ty(value));
                let v = self.owned(value, ind);
                if name == "_" {
                    return format!("{p}let _: {t} = {v};\n");
                }
                self.define(name, format!("v_{name}"), true);
                format!("{p}let mut v_{name}: {t} = {v};\n")
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => self.assign(target, *op, value, *span, ind),
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                let mut out = p.clone();
                for (i, (cond, body)) in branches.iter().enumerate() {
                    let c = self.owned(cond, ind);
                    let b = self.scoped(|s| s.stmts(body, ind + 1));
                    let kw = if i > 0 { " else " } else { "" };
                    out.push_str(&format!("{kw}if {c} {{\n{b}{p}}}"));
                }
                if let Some(eb) = else_body {
                    let b = self.scoped(|s| s.stmts(eb, ind + 1));
                    out.push_str(&format!(" else {{\n{b}{p}}}"));
                }
                out.push('\n');
                out
            }
            Stmt::While { cond, body, .. } => {
                let head = if is_true_literal(cond) {
                    "loop".to_string()
                } else {
                    format!("while {}", self.owned(cond, ind))
                };
                let (l, b) = self.loop_body(|s| s.stmts(body, ind + 1));
                format!("{p}{l}: {head} {{\n{b}{p}}}\n")
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                body,
                ..
            } => {
                let a = self.owned(start, ind);
                let z = self.owned(end, ind);
                let op = if *inclusive { "..=" } else { ".." };
                let v = local_name(var);
                let (l, b) = self.loop_body(|s| {
                    s.define(var, v.clone(), true);
                    s.stmts(body, ind + 1)
                });
                format!("{p}{l}: for {v} in {a}{op}{z} {{\n{b}{p}}}\n")
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                let elem = match self.ty(iter) {
                    Ty::List(t) => *t,
                    _ => Ty::Unknown,
                };
                // The loop sees a snapshot: copy the list only if the body changes it.
                let changed = iter.place_root().map_or(false, |r| mutates_var(body, r));
                let src = if changed { self.owned(iter, ind) } else { self.operand(iter, ind) };
                let v = local_name(var);
                let (bind, place) = ref_binding(&v, &elem);
                let (l, b) = self.loop_body(|s| {
                    s.define(var, place, false);
                    s.stmts(body, ind + 1)
                });
                format!("{p}{l}: for {v} in ({src}).iter() {{{bind}\n{b}{p}}}\n")
            }
            Stmt::Return { value, .. } => match value {
                Some(e) => format!("{p}return {};\n", self.returned(e, ind)),
                None => format!("{p}return;\n"),
            },
            Stmt::Assert {
                cond,
                message,
                span,
            } => self.assert(cond, message.as_ref(), *span, ind),
            Stmt::Break(_) => format!("{p}break {};\n", self.loop_label()),
            Stmt::Continue(_) => format!("{p}continue {};\n", self.loop_label()),
            Stmt::Expr(Expr {
                kind: ExprKind::Match { scrutinee, arms },
                ..
            }) => format!("{p}{}\n", self.match_expr(scrutinee, arms, ind, false)),
            Stmt::Expr(e) => {
                let v = self.owned(e, ind);
                if self.ty(e) == Ty::Unit {
                    format!("{p}{v};\n")
                } else {
                    format!("{p}let _ = {v};\n")
                }
            }
        }
    }

    fn assign(&mut self, target: &Expr, op: AssignOp, value: &Expr, span: Span, ind: usize) -> String {
        let p = pad(ind);
        if let (AssignOp::Assign, ExprKind::Ident(n)) = (op, &target.kind) {
            if self.var(n).map_or(false, |v| v.owned) {
                self.moved.extend(last_read(value, n));
            }
        }
        let rhs = self.owned(value, ind);
        let t = self.ty(target);
        let mut pre = String::new();
        let place = self.place_mut(target, ind, &mut pre);
        let checks = self.checks_around(target, span);
        let simple = pre.is_empty();
        let Some(bin) = op.bin_op() else {
            return if simple {
                format!("{p}{place} = {rhs};{checks}\n")
            } else {
                format!("{p}{{ let __r = {rhs}; {pre}{place} = __r;{checks} }}\n")
            };
        };
        if t == Ty::Str {
            return format!("{p}{{ let __r = {rhs}; {pre}{place}.push_str(&__r);{checks} }}\n");
        }
        if simple && matches!(target.kind, ExprKind::Ident(_)) {
            let next = self.arith(bin, &t, &place, &rhs, span);
            return format!("{p}{place} = {next};\n");
        }
        let next = self.arith(bin, &t, "*__p", "__r", span);
        format!("{p}{{ let __r = {rhs}; {pre}let __p = &mut {place}; *__p = {next};{checks} }}\n")
    }

    fn assert(&mut self, cond: &Expr, message: Option<&Expr>, span: Span, ind: usize) -> String {
        let p = pad(ind);
        let loc = self.loc(span);
        let vars = self.explain_vars(cond);
        let note = match message {
            Some(m) => format!("format!(\"{{}}: \", {})", self.owned(m, ind)),
            None => "\"\"".to_string(),
        };
        let text = template(&format_expr_flat(cond));
        if let ExprKind::Binary { op, lhs, rhs } = &cond.kind {
            if !matches!(op, BinOp::And | BinOp::Or) {
                let l = self.operand(lhs, ind);
                let r = self.operand(rhs, ind);
                let o = op.as_str();
                return format!(
                    "{p}match (&{l}, &{r}) {{ (__l, __r) => if !(*__l {o} *__r) {{ __trap(\"T_ASSERT\", {loc}, format!(\"assertion failed: {{}}`{text}` is false{{}}\\n  left:  {{}}\\n  right: {{}}\", {note}, {vars}, __dbg(__l, 400), __dbg(__r, 400))) }} }}\n"
                );
            }
        }
        let c = self.owned(cond, ind);
        format!("{p}if !({c}) {{ __trap(\"T_ASSERT\", {loc}, format!(\"assertion failed: {{}}`{text}` is false{{}}\", {note}, {vars})) }}\n")
    }

    // ---- Places ----

    /// Rust place for a variable, constant, field, or element (`None` for computed values).
    fn place(&mut self, e: &Expr, ind: usize) -> Option<String> {
        match &e.kind {
            ExprKind::Ident(n) => match self.var(n) {
                Some(v) => Some(v.place.clone()),
                None => Some(self.const_place(n)),
            },
            ExprKind::Field { base, field } => {
                if self.is_enum_name(base) {
                    return None;
                }
                let b = self.operand(base, ind);
                Some(self.field_place(&b, &self.ty(base), field))
            }
            ExprKind::Index { base, index } => {
                let b = self.operand(base, ind);
                let i = self.owned(index, ind);
                Some(format!("(*__at(&{b}, {i}, {}))", self.loc(e.span)))
            }
            ExprKind::Call { callee, args } if callee == "old" && args.len() == 1 => {
                self.olds.get(&args[0].expr.span.key()).cloned()
            }
            _ => None,
        }
    }

    fn const_place(&self, name: &str) -> String {
        let literal = self.prog.items.iter().any(|i| {
            matches!(i, Item::Const(c) if c.name == name
                && matches!(c.value.kind, ExprKind::IntLit(_) | ExprKind::FloatLit(_) | ExprKind::BoolLit(_)))
        });
        if literal {
            format!("c_{name}")
        } else {
            format!("(*c_{name}())")
        }
    }

    fn is_enum_name(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Ident(n)
            if self.var(n).is_none()
                && !self.checked.consts.contains_key(n)
                && self.checked.enums.contains_key(n))
    }

    fn field_place(&self, base: &str, base_ty: &Ty, field: &str) -> String {
        match base_ty {
            Ty::Struct(s) if self.is_boxed(s, field) => format!("(*{base}.v_{field})"),
            _ => format!("{base}.v_{field}"),
        }
    }

    /// Place that will be written to. Index expressions are hoisted into `pre`, because they may
    /// read the very container that is being modified (`xs[xs[0]] = 1`).
    fn place_mut(&mut self, e: &Expr, ind: usize, pre: &mut String) -> String {
        match &e.kind {
            ExprKind::Field { base, field } => {
                let b = self.place_mut(base, ind, pre);
                self.field_place(&b, &self.ty(base), field)
            }
            ExprKind::Index { base, index } => {
                let b = self.place_mut(base, ind, pre);
                let i = self.owned(index, ind);
                let simple = matches!(index.kind, ExprKind::Ident(_) | ExprKind::IntLit(_));
                let i = if simple {
                    i
                } else {
                    let t = self.temp();
                    pre.push_str(&format!("let {t} = {i}; "));
                    self.hoisted.insert(index.span.key(), t.clone());
                    t
                };
                format!("(*__at_mut(&mut {b}, {i}, {}))", self.loc(e.span))
            }
            _ => self.place(e, ind).unwrap_or_else(|| "()".to_string()),
        }
    }

    /// Statements that check the records around a place that has just been changed, innermost
    /// first. Relies on `place_mut` having hoisted the index expressions of the same place.
    fn checks_around(&mut self, e: &Expr, span: Span) -> String {
        let mut out = String::new();
        let mut cur = e;
        while let ExprKind::Field { base, .. } | ExprKind::Index { base, .. } = &cur.kind {
            let t = self.ty(base);
            if let (Ty::Struct(n), true) = (&t, self.has_invariant(&t)) {
                out.push_str(&format!(" i_{n}(&{}, {});", self.place_again(base), self.loc(span)));
            }
            cur = base;
        }
        out
    }

    /// The place text for an expression whose indices `place_mut` has already evaluated.
    fn place_again(&mut self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Field { base, field } => {
                let b = self.place_again(base);
                self.field_place(&b, &self.ty(base), field)
            }
            ExprKind::Index { base, index } => {
                let b = self.place_again(base);
                let i = match self.hoisted.get(&index.span.key()) {
                    Some(t) => t.clone(),
                    None => self.owned(index, 0),
                };
                format!("(*__at(&{b}, {i}, {}))", self.loc(e.span))
            }
            _ => self.place(e, 0).unwrap_or_else(|| "()".to_string()),
        }
    }

    // ---- Expressions ----

    /// A value that is only looked at: a place when possible, else a computed temporary.
    fn operand(&mut self, e: &Expr, ind: usize) -> String {
        match self.place(e, ind) {
            Some(p) => p,
            None => format!("({})", self.owned(e, ind)),
        }
    }

    /// Text argument as `&str` without allocating for literals.
    fn str_ref(&mut self, e: &Expr, ind: usize) -> String {
        match &e.kind {
            ExprKind::StrLit(s) => lit(s),
            _ => format!("&{}", self.operand(e, ind)),
        }
    }

    fn arith(&self, op: BinOp, t: &Ty, l: &str, r: &str, span: Span) -> String {
        if *t == Ty::Int {
            let f = match op {
                BinOp::Add => "__add",
                BinOp::Sub => "__sub",
                BinOp::Mul => "__mul",
                BinOp::Div => "__div",
                _ => "__rem",
            };
            return format!("{f}({l}, {r}, {})", self.loc(span));
        }
        format!("({l} {} {r})", op.as_str())
    }

    /// An owned value of the expression's type.
    fn owned(&mut self, e: &Expr, ind: usize) -> String {
        if let Some(p) = self.place(e, ind) {
            let direct = is_copy(&self.ty(e)) || self.moved.contains(&e.span.key());
            return if direct { p } else { format!("{p}.clone()") };
        }
        match &e.kind {
            ExprKind::UnitLit => "()".to_string(),
            ExprKind::IntLit(i64::MIN) => "i64::MIN".to_string(),
            ExprKind::IntLit(n) if *n < 0 => format!("({n}i64)"),
            ExprKind::IntLit(n) => format!("{n}i64"),
            ExprKind::FloatLit(f) => format!("({f:?}f64)"),
            ExprKind::BoolLit(b) => b.to_string(),
            ExprKind::StrLit(s) => format!("String::from({})", lit(s)),
            ExprKind::InterpStr(parts) => self.interp_string(parts, ind),
            ExprKind::NoneLit => match self.ty(e) {
                Ty::Option(t) => format!("None::<{}>", rust_ty(&t)),
                _ => "None".to_string(),
            },
            ExprKind::ListLit(items) => {
                if items.is_empty() {
                    return match self.ty(e) {
                        Ty::List(t) => format!("Vec::<{}>::new()", rust_ty(&t)),
                        _ => "Vec::new()".to_string(),
                    };
                }
                let vs: Vec<String> = items.iter().map(|x| self.owned(x, ind)).collect();
                format!("vec![{}]", vs.join(", "))
            }
            ExprKind::MapLit(entries) => {
                let (k, v) = match self.ty(e) {
                    Ty::Map(k, v) => (rust_ty(&k), rust_ty(&v)),
                    _ => ("()".into(), "()".into()),
                };
                if entries.is_empty() {
                    return format!("BTreeMap::<{k}, {v}>::new()");
                }
                let mut out = format!("{{ let mut __m = BTreeMap::<{k}, {v}>::new(); ");
                for (k, v) in entries {
                    let (k, v) = (self.owned(k, ind), self.owned(v, ind));
                    out.push_str(&format!("__m.insert({k}, {v}); "));
                }
                out.push_str("__m }");
                out
            }
            ExprKind::OkWrap(x) | ExprKind::ErrWrap(x) | ExprKind::SomeWrap(x) => {
                let v = self.owned(x, ind);
                self.wrap(e, v)
            }
            ExprKind::Unary { op: UnaryOp::Not, expr } => format!("(!{})", self.owned(expr, ind)),
            ExprKind::Unary { op: UnaryOp::Neg, expr } => {
                let v = self.owned(expr, ind);
                match (&expr.kind, self.ty(e)) {
                    (ExprKind::IntLit(n), _) if *n > 0 => format!("(-{n}i64)"),
                    (_, Ty::Int) => format!("__neg({v}, {})", self.loc(e.span)),
                    _ => format!("(-{v})"),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span, ind),
            ExprKind::Try(x) => format!("{}?", self.owned(x, ind)),
            ExprKind::Field { base, field } => match &base.kind {
                ExprKind::Ident(n) => format!("T_{n}::V_{field}"),
                _ => String::new(),
            },
            ExprKind::StructInit { type_name, fields } => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(n, v)| {
                        let v = self.owned(v, ind);
                        format!("v_{n}: {}", self.boxed_value(type_name, n, v))
                    })
                    .collect();
                let value = format!("T_{type_name} {{ {} }}", fs.join(", "));
                if self.has_invariant(&Ty::Struct(type_name.clone())) {
                    format!("{{ let __v = {value}; i_{type_name}(&__v, {}); __v }}", self.loc(e.span))
                } else {
                    value
                }
            }
            ExprKind::WithUpdate { base, updates } => {
                let t = self.ty(e);
                let mut out = format!("{{ let mut __b: {} = {}; ", rust_ty(&t), self.owned(base, ind));
                for (n, v) in updates {
                    let v = self.owned(v, ind);
                    let place = self.field_place("__b", &t, n);
                    out.push_str(&format!("{place} = {v}; "));
                }
                if let (Ty::Struct(n), true) = (&t, self.has_invariant(&t)) {
                    out.push_str(&format!("i_{n}(&__b, {}); ", self.loc(e.span)));
                }
                out.push_str("__b }");
                out
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => {
                let vs: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, (_, a))| {
                        let v = self.owned(a, ind);
                        self.boxed_value(enum_name, &format!("{variant}.{i}"), v)
                    })
                    .collect();
                format!("T_{enum_name}::V_{variant}({})", vs.join(", "))
            }
            ExprKind::Call { callee, args } => {
                let refs: Vec<&CallArg> = args.iter().collect();
                self.call(callee, &refs, e.span, ind)
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => format!(
                "(if {} {{ {} }} else {{ {} }})",
                self.owned(cond, ind),
                self.owned(then_expr, ind),
                self.owned(else_expr, ind)
            ),
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, ind, true),
            ExprKind::Pipe { lhs, stage } => self.pipe(lhs, stage, e, ind),
            ExprKind::Ident(_) | ExprKind::Index { .. } => unreachable!("handled as places"),
        }
    }

    fn boxed_value(&self, owner: &str, field: &str, value: String) -> String {
        if self.is_boxed(owner, field) {
            format!("Box::new({value})")
        } else {
            value
        }
    }

    fn interp_string(&mut self, parts: &[InterpPart], ind: usize) -> String {
        let mut out = String::from("{ let mut __s = String::new(); ");
        for part in parts {
            match part {
                InterpPart::Literal(s) => out.push_str(&format!("__s.push_str({}); ", lit(s))),
                InterpPart::Expr(e) => {
                    let v = self.operand(e, ind);
                    out.push_str(&format!("(&{v}).show(&mut __s); "));
                }
            }
        }
        out.push_str("__s }");
        out
    }

    fn binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, span: Span, ind: usize) -> String {
        let t = self.ty(lhs);
        match op {
            BinOp::And => format!("({} && {})", self.owned(lhs, ind), self.owned(rhs, ind)),
            BinOp::Or => format!("({} || {})", self.owned(lhs, ind), self.owned(rhs, ind)),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let o = op.as_str();
                if t == Ty::Str {
                    // Compare as `str` so literals need no allocation.
                    let l = self.str_ref(lhs, ind);
                    let r = self.str_ref(rhs, ind);
                    return format!("(*AsRef::<str>::as_ref({l}) {o} *AsRef::<str>::as_ref({r}))");
                }
                format!("({} {o} {})", self.operand(lhs, ind), self.operand(rhs, ind))
            }
            BinOp::Add if t == Ty::Str => {
                let l = self.owned(lhs, ind);
                let r = self.str_ref(rhs, ind);
                format!("({l} + {r})")
            }
            _ => {
                let l = self.owned(lhs, ind);
                let r = self.owned(rhs, ind);
                self.arith(op, &t, &l, &r, span)
            }
        }
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[MatchArm], ind: usize, value: bool) -> String {
        let t = self.ty(scrutinee);
        // Pattern variables borrow from the scrutinee, so copy it if an arm changes it.
        let changed = scrutinee.place_root().map_or(false, |r| {
            arms.iter().any(|a| {
                mutates_var(&a.body, r)
                    || a.guard.as_ref().map_or(false, |g| mutates_var(&[Stmt::Expr(g.clone())], r))
            })
        });
        let src = if changed || is_copy(&t) {
            self.owned(scrutinee, ind)
        } else {
            self.operand(scrutinee, ind)
        };
        // Nested patterns may look through boxes and into text, which Rust patterns cannot.
        let native = |p: &Pattern| match p {
            Pattern::Or(ps, _) => ps.iter().all(Pattern::is_flat),
            p => p.is_flat(),
        };
        if !arms.iter().all(|a| native(&a.pattern)) {
            return self.match_steps(&src, &t, arms, ind, value);
        }
        let head = match &t {
            Ty::Str => format!("({src}).as_str()"),
            t if is_copy(t) => src,
            _ => format!("&{src}"),
        };
        let p = pad(ind + 1);
        let mut out = format!("match {head} {{\n");
        for arm in arms {
            self.scopes.push(HashMap::new());
            let (pat, binds) = self.pattern(&arm.pattern, &t);
            let guard = match &arm.guard {
                Some(g) => format!(" if {{{binds} {} }}", self.owned(g, ind + 1)),
                None => String::new(),
            };
            let body = self.arm_body(arm, ind + 2, value);
            self.scopes.pop();
            out.push_str(&format!("{p}{pat}{guard} => {{{binds}\n{body}{p}}}\n"));
        }
        // Str/Int matches always end in a catch-all arm; the checker guarantees the rest.
        out.push_str(&format!("{}}}", pad(ind)));
        out
    }

    fn arm_body(&mut self, arm: &MatchArm, ind: usize, value: bool) -> String {
        if value {
            self.value_block(&arm.body, ind, false)
        } else {
            self.stmts(&arm.body, ind)
        }
    }

    /// A match as a sequence of tests: each arm is a labelled block that is left on a mismatch.
    fn match_steps(&mut self, src: &str, t: &Ty, arms: &[MatchArm], ind: usize, value: bool) -> String {
        let whole = self.label("m");
        let root = self.temp();
        let (p, q) = (pad(ind + 1), pad(ind + 2));
        let mut out = format!("{whole}: {{\n{p}let {root} = &{src};\n");
        for arm in arms {
            let this = self.label("a");
            self.scopes.push(HashMap::new());
            let mut steps = String::new();
            self.pattern_steps(&arm.pattern, &root, t, &this, &q, &mut steps);
            if let Some(g) = &arm.guard {
                steps.push_str(&format!("{q}if !({}) {{ break {this} }}\n", self.owned(g, ind + 2)));
            }
            let body = self.arm_body(arm, ind + 3, value);
            self.scopes.pop();
            out.push_str(&format!("{p}{this}: {{\n{steps}{q}break {whole} {{\n{body}{q}}};\n{p}}}\n"));
        }
        out.push_str(&format!("{p}unreachable!()\n{}}}", pad(ind)));
        out
    }

    /// Statements that leave block `miss` unless the value behind reference `r` matches, and that
    /// define the variables of the pattern.
    fn pattern_steps(&mut self, pat: &Pattern, r: &str, t: &Ty, miss: &str, p: &str, out: &mut String) {
        match pat {
            Pattern::Wildcard(_) => {}
            Pattern::Bind(n, _) => {
                let v = local_name(n);
                let (deref, place) = if is_copy(t) { ("*", v.clone()) } else { ("", format!("(*{v})")) };
                out.push_str(&format!("{p}let {v} = {deref}{r};\n"));
                self.define(n, place, false);
            }
            _ if pat.children().iter().any(|c| !matches!(c, Pattern::Wildcard(_))) && !matches!(pat, Pattern::Or(_, _)) => {
                let (text, parts) = self.open_pattern(pat, t);
                out.push_str(&format!("{p}let {text} = {r} else {{ break {miss} }};\n"));
                for (child, r, t) in parts {
                    self.pattern_steps(child, &r, &t, miss, p, out);
                }
            }
            _ => {
                let test = self.pattern_test(pat, r, t);
                out.push_str(&format!("{p}if !({test}) {{ break {miss} }}\n"));
            }
        }
    }

    /// Condition: does the value behind reference `r` match a pattern without variables?
    fn pattern_test(&mut self, pat: &Pattern, r: &str, t: &Ty) -> String {
        match pat {
            Pattern::Wildcard(_) | Pattern::Bind(_, _) => "true".to_string(),
            Pattern::IntLit(n, _) => format!("*{r} == ({n}i64)"),
            Pattern::BoolLit(b, _) => format!("*{r} == {b}"),
            Pattern::StrLit(s, _) => format!("{r}.as_str() == {}", lit(s)),
            Pattern::Or(ps, _) => {
                let tests: Vec<String> = ps.iter().map(|p| self.pattern_test(p, r, t)).collect();
                format!("({})", tests.join(" || "))
            }
            _ => {
                let (text, parts) = self.open_pattern(pat, t);
                let tests: Vec<String> = parts
                    .iter()
                    .filter(|(p, _, _)| !p.is_catch_all())
                    .map(|(p, r, t)| self.pattern_test(p, r, t))
                    .collect();
                let inner = if tests.is_empty() { "true".to_string() } else { tests.join(" && ") };
                format!("(match {r} {{ {text} => {inner}, _ => false }})")
            }
        }
    }

    /// Rust pattern for the outermost constructor, and its non-trivial parts as
    /// `(pattern, reference to the part, type)`.
    fn open_pattern<'p>(&mut self, pat: &'p Pattern, t: &Ty) -> (String, Vec<(&'p Pattern, String, Ty)>) {
        let (ctor, tys): (String, Vec<(Ty, bool)>) = match (pat, t) {
            (Pattern::NoneLit(_), _) => ("None".to_string(), Vec::new()),
            (Pattern::Some(_, _), Ty::Option(a)) => ("Some".to_string(), vec![((**a).clone(), false)]),
            (Pattern::Ok(_, _), Ty::Result(a, _)) => ("Ok".to_string(), vec![((**a).clone(), false)]),
            (Pattern::Err(_, _), Ty::Result(_, b)) => ("Err".to_string(), vec![((**b).clone(), false)]),
            (Pattern::EnumVariant { enum_name, variant, .. }, _) => {
                let payload = self.payload(enum_name, variant);
                let tys = payload
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| (t, self.is_boxed(enum_name, &format!("{variant}.{i}"))))
                    .collect();
                (format!("T_{enum_name}::V_{variant}"), tys)
            }
            _ => unreachable!("checked pattern"),
        };
        if tys.is_empty() {
            return (ctor, Vec::new());
        }
        let mut names = Vec::new();
        let mut parts = Vec::new();
        for (child, (t, boxed)) in pat.children().iter().zip(tys) {
            if matches!(child, Pattern::Wildcard(_)) {
                names.push("_".to_string());
                continue;
            }
            let v = self.temp();
            parts.push((child, if boxed { format!("(&**{v})") } else { v.clone() }, t));
            names.push(v);
        }
        (format!("{ctor}({})", names.join(", ")), parts)
    }

    fn payload(&self, enum_name: &str, variant: &str) -> Vec<Ty> {
        let variants = self.checked.enums.get(enum_name).map(|e| e.variants.as_slice()).unwrap_or(&[]);
        let fields = variants.iter().find(|(v, _)| v == variant).map(|(_, p)| p.as_slice());
        fields.unwrap_or(&[]).iter().map(|(_, t)| t.clone()).collect()
    }

    /// For a pattern one constructor deep: the Rust pattern, and the statements that turn
    /// references to copyable values into plain variables.
    fn pattern(&mut self, pat: &Pattern, t: &Ty) -> (String, String) {
        match pat {
            Pattern::Wildcard(_) => ("_".to_string(), String::new()),
            Pattern::Bind(n, _) => {
                let v = local_name(n);
                match t {
                    // Text is matched as `&str`; re-own it so the variable is an ordinary `String`.
                    Ty::Str => {
                        self.define(n, v.clone(), true);
                        (v.clone(), format!(" let {v} = {v}.to_string();"))
                    }
                    t if is_copy(t) => {
                        self.define(n, v.clone(), true);
                        (v, String::new())
                    }
                    _ => {
                        self.define(n, format!("(*{v})"), false);
                        (v, String::new())
                    }
                }
            }
            Pattern::IntLit(n, _) => (format!("{n}i64"), String::new()),
            Pattern::BoolLit(b, _) => (b.to_string(), String::new()),
            Pattern::StrLit(s, _) => (lit(s), String::new()),
            Pattern::Or(ps, _) => {
                let texts: Vec<String> = ps.iter().map(|p| self.pattern(p, t).0).collect();
                (texts.join(" | "), String::new())
            }
            _ => {
                let (text, parts) = self.open_pattern(pat, t);
                let mut binds = String::new();
                for (child, r, t) in parts {
                    if let Pattern::Bind(n, _) = child {
                        let v = local_name(n);
                        let (deref, place) = if is_copy(&t) { ("*", v.clone()) } else { ("", format!("(*{v})")) };
                        binds.push_str(&format!(" let {v} = {deref}{r};"));
                        self.define(n, place, false);
                    }
                }
                (text, binds)
            }
        }
    }

    // ---- Pipelines ----

    fn pipe(&mut self, lhs: &Expr, stage: &PipeStage, e: &Expr, ind: usize) -> String {
        if let PipeStage::Call { callee, extra_args } = stage {
            let first = CallArg {
                name: None,
                is_inout: false,
                expr: lhs.clone(),
                span: lhs.span,
            };
            let mut args: Vec<&CallArg> = vec![&first];
            args.extend(extra_args);
            return self.call(callee, &args, e.span, ind);
        }
        let elem = match self.ty(lhs) {
            Ty::List(t) => *t,
            _ => Ty::Unknown,
        };
        let src = self.operand(lhs, ind);
        let (init, body, param, acc) = match stage {
            PipeStage::Filter { param, body }
            | PipeStage::Map { param, body }
            | PipeStage::Any { param, body }
            | PipeStage::All { param, body }
            | PipeStage::Find { param, body }
            | PipeStage::SortBy { param, body } => (None, body, param, None),
            PipeStage::Fold {
                init,
                acc_param,
                item_param,
                body,
            } => {
                let i = self.owned(init, ind);
                (Some((i, rust_ty(&self.ty(init)))), body, item_param, Some(acc_param))
            }
            PipeStage::Call { .. } => unreachable!("handled above"),
        };

        // Lambdas are inlined into plain loops, so `?` leaves the enclosing function as specified.
        let x = local_name(param);
        let x = if x == "_" { "__x".to_string() } else { x };
        let (bind, place) = ref_binding("__x", &elem);
        let bind = if is_copy(&elem) {
            bind.replace("let __x = *__x", &format!("let {x} = *__x"))
        } else {
            format!(" let {x} = __x;")
        };
        let place = place.replace("__x", &x);
        self.scopes.push(HashMap::new());
        self.define(param, place, false);
        if let Some(a) = acc {
            self.define(a, "__acc".to_string(), false);
            // `v_acc` is moved in and out of `__acc` on every step.
            let v = local_name(a);
            if v != "_" {
                self.define(a, v, false);
            }
        }
        let b = self.owned(body, ind);
        let out_ty = rust_ty(&self.ty(body));
        self.scopes.pop();

        let elem_ty = rust_ty(&elem);
        let each = format!("for __x in __src.iter() {{{bind}");
        let code = match stage {
            PipeStage::Filter { .. } => format!(
                "let mut __out: Vec<{elem_ty}> = Vec::new(); {each} if {b} {{ __out.push(__x.clone()); }} }} __out"
            ),
            PipeStage::Map { .. } => format!(
                "let mut __out: Vec<{out_ty}> = Vec::with_capacity(__src.len()); {each} __out.push({b}); }} __out"
            ),
            PipeStage::Any { .. } => {
                format!("let mut __hit = false; {each} if {b} {{ __hit = true; break; }} }} __hit")
            }
            PipeStage::All { .. } => {
                format!("let mut __all = true; {each} if !{b} {{ __all = false; break; }} }} __all")
            }
            PipeStage::Find { .. } => format!(
                "let mut __hit: Option<{elem_ty}> = None; {each} if {b} {{ __hit = Some(__x.clone()); break; }} }} __hit"
            ),
            PipeStage::SortBy { .. } => format!(
                "let mut __keyed: Vec<({out_ty}, {elem_ty})> = Vec::with_capacity(__src.len()); {each} __keyed.push(({b}, __x.clone())); }} __keyed.sort_by(|a, b| a.0.order(&b.0)); __keyed.into_iter().map(|p| p.1).collect::<Vec<_>>()"
            ),
            PipeStage::Fold { .. } => {
                let (i, t) = init.unwrap_or_default();
                let a = acc.map(|a| local_name(a)).unwrap_or_default();
                let take = if a == "_" { String::new() } else { format!(" let {a}: {t} = __acc;") };
                format!("let mut __acc: {t} = {i}; {each}{take} __acc = {b}; }} __acc")
            }
            PipeStage::Call { .. } => unreachable!("handled above"),
        };
        format!("(match &{src} {{ __src => {{ {code} }} }})")
    }

    // ---- Calls ----

    fn call(&mut self, callee: &str, args: &[&CallArg], span: Span, ind: usize) -> String {
        if let Some(sig) = self.checked.fns.get(callee).cloned() {
            let mut pre = String::new();
            let mut checks = String::new();
            let vs: Vec<String> = args
                .iter()
                .zip(&sig.params)
                .map(|(a, (_, t, inout))| {
                    if *inout {
                        let place = self.place_mut(&a.expr, ind, &mut pre);
                        checks.push_str(&self.checks_around(&a.expr, span));
                        format!("&mut {place}")
                    } else if is_copy(t) {
                        self.owned(&a.expr, ind)
                    } else {
                        format!("&{}", self.operand(&a.expr, ind))
                    }
                })
                .collect();
            let call = format!("f_{callee}({})", vs.join(", "));
            return match (pre.is_empty(), checks.is_empty()) {
                (true, true) => call,
                (false, true) => format!("{{ {pre}{call} }}"),
                _ => format!("{{ {pre}let __res = {call};{checks} __res }}"),
            };
        }
        if args.is_empty() && self.checked.structs.contains_key(callee) {
            return format!("T_{callee} {{}}");
        }
        if args.first().map_or(false, |a| a.is_inout) {
            return self.mutating_builtin(callee, args, span, ind);
        }
        self.builtin(callee, args, span, ind)
    }

    fn mutating_builtin(&mut self, name: &str, args: &[&CallArg], span: Span, ind: usize) -> String {
        let mut pre = String::new();
        let place = self.place_mut(&args[0].expr, ind, &mut pre);
        let key_is_str = matches!(self.ty(&args[0].expr), Ty::Map(k, _) if *k == Ty::Str);
        let mut vals = Vec::new();
        for (i, a) in args[1..].iter().enumerate() {
            let v = self.owned(&a.expr, ind);
            pre.push_str(&format!("let __a{i} = {v}; "));
            vals.push(format!("__a{i}"));
        }
        let loc = self.loc(span);
        let checks = self.checks_around(&args[0].expr, span);
        let op = match name {
            "push" => format!("{place}.push(__a0);"),
            "pop" => format!("{place}.pop()"),
            "insert" => format!("b_insert(&mut {place}, __a0, __a1, {loc});"),
            "remove_at" => format!("b_remove_at(&mut {place}, __a0, {loc})"),
            "map_set" => format!("{place}.insert(__a0, __a1);"),
            "map_remove" if key_is_str => format!("{place}.remove(__a0.as_str())"),
            _ => format!("{place}.remove(&__a0)"),
        };
        if checks.is_empty() {
            format!("{{ {pre}{op} }}")
        } else if op.ends_with(';') {
            format!("{{ {pre}{op}{checks} }}")
        } else {
            format!("{{ {pre}let __res = {op};{checks} __res }}")
        }
    }

    fn builtin(&mut self, name: &str, args: &[&CallArg], span: Span, ind: usize) -> String {
        let loc = self.loc(span);
        let t0 = args.first().map(|a| self.ty(&a.expr)).unwrap_or(Ty::Unknown);
        // Lazily rendered argument forms: owned value, read-only operand, `&str`.
        macro_rules! own {
            ($i:expr) => {
                self.owned(&args[$i].expr, ind)
            };
        }
        macro_rules! look {
            ($i:expr) => {
                self.operand(&args[$i].expr, ind)
            };
        }
        macro_rules! text {
            ($i:expr) => {
                self.str_ref(&args[$i].expr, ind)
            };
        }
        match name {
            "print" | "println" | "eprintln" => {
                if t0 == Ty::Str {
                    format!("b_{name}({})", text!(0))
                } else {
                    format!("b_{name}(&__show(&{}))", look!(0))
                }
            }
            "read_line" | "args" | "now_ms" | "now_ns" => format!("b_{name}()"),
            "read_file" | "file_exists" | "env_get" | "parse_int" | "parse_float" | "lines" | "chars"
            | "char_code" => format!("b_{name}({})", text!(0)),
            "write_file" | "append_file" | "split" => format!("b_{name}({}, {})", text!(0), text!(1)),
            "rand_int" => format!("b_rand_int({}, {}, {loc})", own!(0), own!(1)),
            "assert_eq" => {
                let (l, r) = (look!(0), look!(1));
                format!("(match (&{l}, &{r}) {{ (__l, __r) => if *__l != *__r {{ __trap(\"T_ASSERT\", {loc}, format!(\"assert_eq failed:\\n  actual:   {{}}\\n  expected: {{}}\", __dbg(__l, 400), __dbg(__r, 400))) }} }})")
            }
            "abs" if t0 == Ty::Int => format!("b_abs_int({}, {loc})", own!(0)),
            "abs" | "sqrt" | "floor" | "ceil" | "round" => format!("f64::{name}({})", own!(0)),
            "min" | "max" => {
                let ty = if t0 == Ty::Int { "i64" } else { "f64" };
                format!("{ty}::{name}({}, {})", own!(0), own!(1))
            }
            "clamp" => {
                let ty = if t0 == Ty::Int { "i64" } else { "f64" };
                format!("{ty}::min({ty}::max({}, {}), {})", own!(0), own!(1), own!(2))
            }
            "pow" if t0 == Ty::Int => format!("b_pow_int({}, {}, {loc})", own!(0), own!(1)),
            "pow" => format!("f64::powf({}, {})", own!(0), own!(1)),
            "to_float" => format!("({} as f64)", own!(0)),
            "to_int" if t0 == Ty::Float => format!("b_to_int({}, {loc})", own!(0)),
            "to_int" => format!("({} as i64)", own!(0)),
            "to_str" => format!("__show(&{})", look!(0)),
            "trim" => format!("{}.trim().to_string()", look!(0)),
            "upper" => format!("{}.to_uppercase()", look!(0)),
            "lower" => format!("{}.to_lowercase()", look!(0)),
            "len" | "count" if t0 == Ty::Str => format!("({}.chars().count() as i64)", look!(0)),
            "len" | "count" => format!("({}.len() as i64)", look!(0)),
            "is_empty" => format!("{}.is_empty()", look!(0)),
            "contains" if t0 == Ty::Str => format!("str::contains({}, AsRef::<str>::as_ref({}))", text!(0), text!(1)),
            "contains" => format!("{}.contains(&{})", look!(0), look!(1)),
            "starts_with" | "ends_with" => {
                format!("str::{name}({}, AsRef::<str>::as_ref({}))", text!(0), text!(1))
            }
            "replace" => format!(
                "str::replace({}, AsRef::<str>::as_ref({}), {})",
                text!(0),
                text!(1),
                text!(2)
            ),
            "join" => format!("{}.join(AsRef::<str>::as_ref({}))", look!(0), text!(1)),
            "index_of" if t0 == Ty::Str => format!("b_index_of_str({}, {})", text!(0), text!(1)),
            "index_of" => format!("b_index_of(&{}, &{})", look!(0), look!(1)),
            "slice" | "slice_str" if t0 == Ty::Str => {
                format!("b_slice_str({}, {}, {})", text!(0), own!(1), own!(2))
            }
            "slice" => format!("b_slice(&{}, {}, {})", look!(0), own!(1), own!(2)),
            "char_at" => format!("b_char_at({}, {})", text!(0), own!(1)),
            "char_from" => format!("b_char_from({})", own!(0)),
            "get" => format!("b_get(&{}, {})", look!(0), own!(1)),
            "concat" => format!("b_concat(&{}, &{})", look!(0), look!(1)),
            "range" => format!("b_range({}, {}, {loc})", own!(0), own!(1)),
            "repeat" => format!("b_repeat({}, {}, {loc})", own!(0), own!(1)),
            "sum" if t0 == Ty::list(Ty::Float) => format!("b_sum_float(&{})", look!(0)),
            "sum" => format!("b_sum_int(&{}, {loc})", look!(0)),
            "sort" | "reverse" | "map_keys" | "map_values" => format!("b_{name}(&{})", look!(0)),
            "map_get" | "map_has" => {
                let key = match &t0 {
                    Ty::Map(k, _) if **k == Ty::Str => format!("AsRef::<str>::as_ref({})", text!(1)),
                    _ => format!("&{}", look!(1)),
                };
                if name == "map_get" {
                    format!("{}.get({key}).cloned()", look!(0))
                } else {
                    format!("{}.contains_key({key})", look!(0))
                }
            }
            "is_some" | "is_none" | "is_ok" | "is_err" => format!("{}.{name}()", look!(0)),
            "unwrap_or" => {
                let f = if matches!(t0, Ty::Result(_, _)) { "b_unwrap_res" } else { "b_unwrap_opt" };
                format!("{f}({}, {})", own!(0), own!(1))
            }
            other => unreachable!("built-in `{other}` has no native implementation"),
        }
    }
}

/// The only read of `name` in `value`, if it runs at most once and nothing can leave the
/// statement for a place where the variable is still needed.
fn last_read(value: &Expr, name: &str) -> Option<SpanKey> {
    let (mut reads, mut has_match) = (0, false);
    walk_expr(value, &mut |e| {
        reads += usize::from(matches!(&e.kind, ExprKind::Ident(n) if n == name));
        has_match |= matches!(e.kind, ExprKind::Match { .. });
    });
    // Arms may hold loops, `break`, or `continue`.
    if reads != 1 || has_match {
        return None;
    }
    fn find(e: &Expr, name: &str) -> Option<SpanKey> {
        let all = |xs: &mut dyn Iterator<Item = &Expr>| xs.filter_map(|x| find(x, name)).next();
        match &e.kind {
            ExprKind::Ident(n) if n == name => Some(e.span.key()),
            ExprKind::OkWrap(x) | ExprKind::ErrWrap(x) | ExprKind::SomeWrap(x) => find(x, name),
            ExprKind::ListLit(xs) => all(&mut xs.iter()),
            ExprKind::MapLit(xs) => all(&mut xs.iter().flat_map(|(k, v)| [k, v])),
            ExprKind::StructInit { fields, .. } => all(&mut fields.iter().map(|(_, x)| x)),
            ExprKind::EnumInit { args, .. } => all(&mut args.iter().map(|(_, x)| x)),
            ExprKind::WithUpdate { base, updates } => {
                all(&mut std::iter::once(&**base).chain(updates.iter().map(|(_, x)| x)))
            }
            ExprKind::Binary { lhs, rhs, .. } => find(lhs, name).or_else(|| find(rhs, name)),
            ExprKind::IfExpr { then_expr, else_expr, .. } => {
                find(then_expr, name).or_else(|| find(else_expr, name))
            }
            _ => None,
        }
    }
    find(value, name)
}

fn local_name(name: &str) -> String {
    if name == "_" {
        "_".to_string()
    } else {
        format!("v_{name}")
    }
}

/// For a variable bound to a `&T`: copyable values are dereferenced once into a plain variable,
/// others are accessed through the reference.
fn ref_binding(v: &str, t: &Ty) -> (String, String) {
    if v == "_" {
        (String::new(), "()".to_string())
    } else if is_copy(t) {
        (format!(" let {v} = *{v};"), v.to_string())
    } else {
        (String::new(), format!("(*{v})"))
    }
}
