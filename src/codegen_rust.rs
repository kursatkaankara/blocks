use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::ast::*;
use crate::checker::{CheckedProgram, Ty};
use crate::fmt::quote_str;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarMode {
    OwnedCopy,
    OwnedVal,
    RefBorrow,
    MutBorrowCopy,
    MutBorrowVal,
}

pub fn emit_rust(prog: &Program, checked: &CheckedProgram) -> String {
    let mut cg = RustCodegen::new(checked);
    cg.generate(prog)
}

pub fn compile_native_binary(
    prog: &Program,
    checked: &CheckedProgram,
    output_bin: &Path,
    opt_level: u8,
) -> Result<String, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let rust_src = emit_rust(prog, checked);
    let tmp_rs = std::env::temp_dir().join(format!(
        "blocks_codegen_{}_{}.rs",
        std::process::id(),
        seq
    ));
    fs::write(&tmp_rs, &rust_src)
        .map_err(|e| format!("failed to write temporary codegen file `{}`: {e}", tmp_rs.display()))?;

    let status = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--crate-name=blocks_app")
        .arg(format!("-Copt-level={}", opt_level.min(3)))
        .arg(&tmp_rs)
        .arg("-o")
        .arg(output_bin)
        .output()
        .map_err(|e| format!("failed to invoke `rustc`: {e}"))?;

    let _ = fs::remove_file(&tmp_rs);

    if !status.status.success() {
        let stderr = String::from_utf8_lossy(&status.stderr);
        return Err(format!("native backend (`rustc`) error:\n{stderr}"));
    }
    Ok(rust_src)
}

struct RustCodegen<'a> {
    checked: &'a CheckedProgram,
    scopes: Vec<HashMap<String, (Ty, VarMode)>>,
    out: String,
}

impl<'a> RustCodegen<'a> {
    fn new(checked: &'a CheckedProgram) -> Self {
        Self {
            checked,
            scopes: Vec::new(),
            out: String::new(),
        }
    }

    fn is_copy_ty(ty: &Ty) -> bool {
        matches!(ty, Ty::Unit | Ty::Int | Ty::Float | Ty::Bool)
    }

    fn r_ident(name: &str) -> String {
        match name {
            "as" | "async" | "await" | "box" | "break" | "const" | "continue" | "crate"
            | "dyn" | "else" | "enum" | "extern" | "false" | "fn" | "for" | "if" | "impl"
            | "in" | "let" | "loop" | "match" | "mod" | "move" | "mut" | "priv" | "pub"
            | "ref" | "return" | "self" | "Self" | "static" | "struct" | "super" | "trait"
            | "true" | "type" | "unsafe" | "use" | "where" | "while" | "abstract" | "become"
            | "do" | "final" | "macro" | "override" | "typeof" | "unsized" | "virtual"
            | "yield" | "try" | "main" => format!("r_blk_{name}"),
            _ => name.to_string(),
        }
    }

    fn rust_ty(ty: &Ty) -> String {
        match ty {
            Ty::Unit => "()".to_string(),
            Ty::Int => "i64".to_string(),
            Ty::Float => "f64".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::Str => "String".to_string(),
            Ty::List(inner) => format!("Vec<{}>", Self::rust_ty(inner)),
            Ty::Map(k, v) => format!(
                "std::collections::BTreeMap<{}, {}>",
                Self::rust_ty(k),
                Self::rust_ty(v)
            ),
            Ty::Option(inner) => format!("Option<{}>", Self::rust_ty(inner)),
            Ty::Result(ok, err) => format!("Result<{}, {}>", Self::rust_ty(ok), Self::rust_ty(err)),
            Ty::Struct(s) | Ty::Enum(s) => Self::r_ident(s),
            Ty::Unknown => "()".to_string(),
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_var(&mut self, name: &str, ty: Ty, mode: VarMode) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string(), (ty, mode));
        }
    }

    fn lookup_var(&self, name: &str) -> Option<(Ty, VarMode)> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn expr_ty(&self, expr: &Expr) -> Ty {
        self.checked
            .ty_at(expr.span)
            .cloned()
            .unwrap_or(Ty::Unknown)
    }

    fn generate(&mut self, prog: &Program) -> String {
        self.out.push_str(
            "#![allow(unused_variables, unused_mut, unused_parens, dead_code, non_snake_case, non_camel_case_types, unreachable_patterns)]\n",
        );
        self.out.push_str("use std::collections::BTreeMap;\n");
        self.out.push_str("use std::io::Write;\n\n");

        // Runtime Display formatter helper (matches Blocks `Value::display` semantics!)
        self.out.push_str(RUNTIME_PRELUDE);
        self.out.push('\n');

        // Emit module-level constants as zero-overhead helper getters
        for item in &prog.items {
            if let Item::Const(c) = item {
                let cty = self
                    .checked
                    .consts
                    .get(&c.name)
                    .cloned()
                    .unwrap_or(Ty::Int);
                self.push_scope();
                let val_code = self.emit_owned(&c.value, &cty);
                self.pop_scope();
                self.out.push_str(&format!(
                    "#[inline]\nfn __blk_const_{}() -> {} {{ {} }}\n\n",
                    c.name,
                    Self::rust_ty(&cty),
                    val_code
                ));
            }
        }

        // Emit Structs (`type`) with custom `BlkDisplay`
        for item in &prog.items {
            if let Item::Type(t) = item {
                let rname = Self::r_ident(&t.name);
                self.out.push_str("#[derive(Clone, Debug, PartialEq)]\n");
                self.out.push_str(&format!("pub struct {rname} {{\n"));
                if let Some(sig) = self.checked.structs.get(&t.name) {
                    for (fname, fty) in &sig.fields {
                        self.out.push_str(&format!(
                            "    pub {}: {},\n",
                            Self::r_ident(fname),
                            Self::rust_ty(fty)
                        ));
                    }
                }
                self.out.push_str("}\n");

                // BlkDisplay impl
                self.out.push_str(&format!("impl BlkDisplay for {rname} {{\n"));
                self.out
                    .push_str("    fn blk_fmt(&self, _debug: bool) -> String {\n");
                self.out
                    .push_str("        let mut parts: Vec<String> = Vec::new();\n");
                if let Some(sig) = self.checked.structs.get(&t.name) {
                    let mut sorted_fields = sig.fields.clone();
                    sorted_fields.sort_by(|a, b| a.0.cmp(&b.0));
                    for (fname, _) in &sorted_fields {
                        self.out.push_str(&format!(
                            "        parts.push(format!(\"{}: {{}}\", self.{}.blk_fmt(true)));\n",
                            fname,
                            Self::r_ident(fname)
                        ));
                    }
                }
                self.out.push_str(&format!(
                    "        format!(\"{}({{}})\", parts.join(\", \"))\n",
                    t.name
                ));
                self.out.push_str("    }\n}\n\n");
            }
        }

        // Emit Enums (`enum`) with `BlkDisplay`
        for item in &prog.items {
            if let Item::Enum(e) = item {
                let rname = Self::r_ident(&e.name);
                self.out.push_str("#[derive(Clone, Debug, PartialEq)]\n");
                self.out.push_str(&format!("pub enum {rname} {{\n"));
                if let Some(esig) = self.checked.enums.get(&e.name) {
                    for (vname, vfields) in &esig.variants {
                        if vfields.is_empty() {
                            self.out
                                .push_str(&format!("    {},\n", Self::r_ident(vname)));
                        } else {
                            let ts: Vec<String> =
                                vfields.iter().map(|(_, ft)| Self::rust_ty(ft)).collect();
                            self.out.push_str(&format!(
                                "    {}({}),\n",
                                Self::r_ident(vname),
                                ts.join(", ")
                            ));
                        }
                    }
                }
                self.out.push_str("}\n");

                self.out.push_str(&format!("impl BlkDisplay for {rname} {{\n"));
                self.out
                    .push_str("    fn blk_fmt(&self, _debug: bool) -> String {\n");
                self.out.push_str("        match self {\n");
                if let Some(esig) = self.checked.enums.get(&e.name) {
                    for (vname, vfields) in &esig.variants {
                        let rv = Self::r_ident(vname);
                        if vfields.is_empty() {
                            self.out.push_str(&format!(
                                "            {rname}::{rv} => \"{}{}\".to_string(),\n",
                                e.name,
                                format!(".{vname}")
                            ));
                        } else {
                            let binds: Vec<String> =
                                (0..vfields.len()).map(|i| format!("f{i}")).collect();
                            let fmts: Vec<String> =
                                binds.iter().map(|b| format!("{b}.blk_fmt(true)")).collect();
                            self.out.push_str(&format!(
                                "            {rname}::{rv}({}) => format!(\"{}.{vname}({{}})\", vec![{}].join(\", \")),\n",
                                binds.join(", "),
                                e.name,
                                fmts.join(", ")
                            ));
                        }
                    }
                }
                self.out.push_str("        }\n    }\n}\n\n");
            }
        }

        // Emit Functions (`fn`)
        let mut has_user_main = false;
        let mut main_ret_ty = Ty::Unit;
        for item in &prog.items {
            if let Item::Fn(f) = item {
                if f.name == "main" {
                    has_user_main = true;
                    if let Some(sig) = self.checked.fns.get("main") {
                        main_ret_ty = sig.ret.clone();
                    }
                }
                let code = self.emit_fn(f);
                self.out.push_str(&code);
                self.out.push('\n');
            }
        }

        // Emit Rust `fn main()` entry wrapper
        if has_user_main {
            self.out.push_str("fn main() {\n");
            match main_ret_ty {
                Ty::Result(_, _) => {
                    self.out.push_str("    if let Err(e) = r_blk_main() {\n");
                    self.out
                        .push_str("        eprintln!(\"error: {}\", e.blk_fmt(false));\n");
                    self.out.push_str("        std::process::exit(1);\n");
                    self.out.push_str("    }\n");
                }
                _ => {
                    self.out.push_str("    let _ = r_blk_main();\n");
                }
            }
            self.out.push_str("}\n");
        }

        std::mem::take(&mut self.out)
    }

    fn emit_fn(&mut self, f: &FnDecl) -> String {
        let sig = self.checked.fns.get(&f.name).unwrap();
        let mut buf = String::new();
        self.scopes.clear();
        self.push_scope();

        let mut rust_params = Vec::new();
        for (pname, pty, is_inout) in &sig.params {
            let rp = Self::r_ident(pname);
            let rty = Self::rust_ty(pty);
            let is_copy = Self::is_copy_ty(pty);
            let (param_decl, mode) = if *is_inout {
                (
                    format!("{rp}: &mut {rty}"),
                    if is_copy {
                        VarMode::MutBorrowCopy
                    } else {
                        VarMode::MutBorrowVal
                    },
                )
            } else if is_copy {
                (format!("{rp}: {rty}"), VarMode::OwnedCopy)
            } else {
                (format!("{rp}: &{rty}"), VarMode::RefBorrow)
            };
            rust_params.push(param_decl);
            self.define_var(pname, pty.clone(), mode);
        }

        let ret_rty = Self::rust_ty(&sig.ret);
        buf.push_str(&format!(
            "pub fn {}({}) -> {} {{\n",
            Self::r_ident(&f.name),
            rust_params.join(", "),
            ret_rty
        ));

        // 1. Emit `require` preconditions
        for req in &f.requires {
            let cond = self.emit_owned(&req.cond, &Ty::Bool);
            buf.push_str(&format!("    if !({cond}) {{\n"));
            if let Some(else_err) = &req.else_err {
                match &sig.ret {
                    Ty::Result(_, err_ty) => {
                        let ecode = self.emit_owned(else_err, err_ty);
                        buf.push_str(&format!("        return Err({ecode});\n"));
                    }
                    _ => {
                        let mcode = self.emit_owned(else_err, &Ty::Str);
                        buf.push_str(&format!(
                            "        panic!(\"contract violation [require] in fn:{}: {{}}\", {mcode});\n",
                            f.name
                        ));
                    }
                }
            } else {
                buf.push_str(&format!(
                    "        panic!(\"contract violation [require] in fn:{} at line {}\");\n",
                    f.name, req.span.line
                ));
            }
            buf.push_str("    }\n");
        }

        // 2. Emit body (wrapped in inline closure if `ensure` postconditions exist)
        if f.ensures.is_empty() {
            buf.push_str(&self.emit_stmt_block(&f.body, Some(&sig.ret), 1));
        } else {
            buf.push_str(&format!(
                "    let __blk_ret: {ret_rty} = (|| -> {ret_rty} {{\n"
            ));
            buf.push_str(&self.emit_stmt_block(&f.body, Some(&sig.ret), 2));
            buf.push_str("    })();\n");

            self.push_scope();
            match &sig.ret {
                Ty::Result(ok_ty, _) => {
                    buf.push_str("    if let Ok(ref __blk_ok) = __blk_ret {\n");
                    if Self::is_copy_ty(ok_ty) {
                        buf.push_str("        let result = *__blk_ok;\n");
                        self.define_var("result", (**ok_ty).clone(), VarMode::OwnedCopy);
                    } else {
                        buf.push_str("        let result = __blk_ok;\n");
                        self.define_var("result", (**ok_ty).clone(), VarMode::RefBorrow);
                    }
                    for ens in &f.ensures {
                        let ec = self.emit_owned(&ens.cond, &Ty::Bool);
                        buf.push_str(&format!(
                            "        if !({ec}) {{ panic!(\"contract violation [ensure] in fn:{} at line {}\"); }}\n",
                            f.name, ens.span.line
                        ));
                    }
                    buf.push_str("    }\n");
                }
                other => {
                    if Self::is_copy_ty(other) {
                        buf.push_str("    let result = __blk_ret;\n");
                        self.define_var("result", other.clone(), VarMode::OwnedCopy);
                    } else {
                        buf.push_str("    let result = &__blk_ret;\n");
                        self.define_var("result", other.clone(), VarMode::RefBorrow);
                    }
                    for ens in &f.ensures {
                        let ec = self.emit_owned(&ens.cond, &Ty::Bool);
                        buf.push_str(&format!(
                            "    if !({ec}) {{ panic!(\"contract violation [ensure] in fn:{} at line {}\"); }}\n",
                            f.name, ens.span.line
                        ));
                    }
                }
            }
            self.pop_scope();
            buf.push_str("    return __blk_ret;\n");
        }

        buf.push_str("}\n");
        self.pop_scope();
        buf
    }

    fn emit_stmt_block(
        &mut self,
        stmts: &[Stmt],
        tail_ret: Option<&Ty>,
        indent: usize,
    ) -> String {
        let mut out = String::new();
        let pad = "    ".repeat(indent);
        if stmts.is_empty() {
            if tail_ret == Some(&Ty::Unit) {
                // empty unit block
            }
            return out;
        }
        for (idx, s) in stmts.iter().enumerate() {
            let is_last = idx + 1 == stmts.len();
            if is_last {
                if let (Some(ret_ty), Stmt::Expr(e)) = (tail_ret, s) {
                    if *ret_ty != Ty::Unit {
                        let code = self.emit_owned(e, ret_ty);
                        out.push_str(&format!("{pad}{code}\n"));
                        continue;
                    }
                }
            }
            out.push_str(&self.emit_stmt(s, indent));
        }
        out
    }

    fn emit_stmt(&mut self, stmt: &Stmt, indent: usize) -> String {
        let pad = "    ".repeat(indent);
        match stmt {
            Stmt::Let {
                name,
                value,
                is_mut,
                span,
                ..
            } => {
                let vty = self
                    .checked
                    .ty_at(*span)
                    .cloned()
                    .unwrap_or_else(|| self.expr_ty(value));
                let val_code = self.emit_owned(value, &vty);
                let rname = Self::r_ident(name);
                let rty = Self::rust_ty(&vty);
                let mode = if Self::is_copy_ty(&vty) {
                    VarMode::OwnedCopy
                } else {
                    VarMode::OwnedVal
                };
                self.define_var(name, vty, mode);
                let mut_kw = if *is_mut { "mut " } else { "" };
                format!("{pad}let {mut_kw}{rname}: {rty} = {val_code};\n")
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let rhs_ty = self.expr_ty(value);
                let rhs = self.emit_owned(value, &rhs_ty);
                let lhs = match target {
                    AssignTarget::Var(v) => {
                        let rv = Self::r_ident(v);
                        match self.lookup_var(v).map(|(_, m)| m) {
                            Some(VarMode::MutBorrowCopy) | Some(VarMode::MutBorrowVal) => {
                                format!("(*{rv})")
                            }
                            _ => rv,
                        }
                    }
                    AssignTarget::Field { base, field } => {
                        format!("{}.{}", Self::r_ident(base), Self::r_ident(field))
                    }
                    AssignTarget::Index { base, index } => {
                        let idx = self.emit_owned(index, &Ty::Int);
                        format!("{}[({idx}) as usize]", Self::r_ident(base))
                    }
                };
                if *op == AssignOp::AddAssign && rhs_ty == Ty::Str {
                    format!("{pad}{lhs}.push_str(&{rhs});\n")
                } else {
                    format!("{pad}{lhs} {} {rhs};\n", op.as_str())
                }
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                let mut s = String::new();
                for (i, (cond, body)) in branches.iter().enumerate() {
                    let kw = if i == 0 { "if" } else { "else if" };
                    let c = self.emit_owned(cond, &Ty::Bool);
                    s.push_str(&format!("{pad}{kw} {c} {{\n"));
                    self.push_scope();
                    s.push_str(&self.emit_stmt_block(body, None, indent + 1));
                    self.pop_scope();
                    s.push_str(&format!("{pad}}}\n"));
                }
                if let Some(eb) = else_body {
                    s.push_str(&format!("{pad}else {{\n"));
                    self.push_scope();
                    s.push_str(&self.emit_stmt_block(eb, None, indent + 1));
                    self.pop_scope();
                    s.push_str(&format!("{pad}}}\n"));
                }
                s
            }
            Stmt::While { cond, body, .. } => {
                let c = self.emit_owned(cond, &Ty::Bool);
                let mut s = format!("{pad}while {c} {{\n");
                self.push_scope();
                s.push_str(&self.emit_stmt_block(body, None, indent + 1));
                self.pop_scope();
                s.push_str(&format!("{pad}}}\n"));
                s
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                body,
                ..
            } => {
                let a = self.emit_owned(start, &Ty::Int);
                let b = self.emit_owned(end, &Ty::Int);
                let op = if *inclusive { "..=" } else { ".." };
                let rv = Self::r_ident(var);
                let mut s = format!("{pad}for {rv} in ({a}){op}({b}) {{\n");
                self.push_scope();
                self.define_var(var, Ty::Int, VarMode::OwnedCopy);
                s.push_str(&self.emit_stmt_block(body, None, indent + 1));
                self.pop_scope();
                s.push_str(&format!("{pad}}}\n"));
                s
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                let iter_ty = self.expr_ty(iter);
                let elem_ty = match &iter_ty {
                    Ty::List(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                let iter_ref = self.emit_as_ref(iter, &iter_ty);
                let rv = Self::r_ident(var);
                let mut s = String::new();
                self.push_scope();
                if Self::is_copy_ty(&elem_ty) {
                    s.push_str(&format!("{pad}for &{rv} in ({iter_ref}).iter() {{\n"));
                    self.define_var(var, elem_ty, VarMode::OwnedCopy);
                } else {
                    s.push_str(&format!("{pad}for {rv} in ({iter_ref}).iter() {{\n"));
                    self.define_var(var, elem_ty, VarMode::RefBorrow);
                }
                s.push_str(&self.emit_stmt_block(body, None, indent + 1));
                self.pop_scope();
                s.push_str(&format!("{pad}}}\n"));
                s
            }
            Stmt::Return { value, .. } => match value {
                Some(v) => {
                    let vty = self.expr_ty(v);
                    let vc = self.emit_owned(v, &vty);
                    format!("{pad}return {vc};\n")
                }
                None => format!("{pad}return;\n"),
            },
            Stmt::Assert {
                cond,
                message,
                span,
            } => {
                let c = self.emit_owned(cond, &Ty::Bool);
                if let Some(m) = message {
                    let mc = self.emit_owned(m, &Ty::Str);
                    format!("{pad}if !({c}) {{ panic!(\"{{}}\", {mc}); }}\n")
                } else {
                    format!(
                        "{pad}if !({c}) {{ panic!(\"assertion failed at line {}\"); }}\n",
                        span.line
                    )
                }
            }
            Stmt::Break(_) => format!("{pad}break;\n"),
            Stmt::Continue(_) => format!("{pad}continue;\n"),
            Stmt::Expr(e) => {
                let ety = self.expr_ty(e);
                let ec = self.emit_owned(e, &ety);
                format!("{pad}let _ = {ec};\n")
            }
        }
    }

    fn emit_as_ref(&mut self, expr: &Expr, ty: &Ty) -> String {
        if let ExprKind::Ident(name) = &expr.kind {
            if let Some((_, mode)) = self.lookup_var(name) {
                let rn = Self::r_ident(name);
                return match mode {
                    VarMode::RefBorrow => rn,
                    VarMode::MutBorrowVal => format!("(&*{rn})"),
                    VarMode::OwnedVal | VarMode::OwnedCopy => format!("(&{rn})"),
                    VarMode::MutBorrowCopy => format!("(&*{rn})"),
                };
            }
        }
        format!("(&{})", self.emit_owned(expr, ty))
    }

    fn emit_as_mut(&self, expr: &Expr) -> String {
        if let ExprKind::Ident(name) = &expr.kind {
            let rn = Self::r_ident(name);
            if let Some((_, mode)) = self.lookup_var(name) {
                return match mode {
                    VarMode::MutBorrowCopy | VarMode::MutBorrowVal => rn,
                    VarMode::OwnedCopy | VarMode::OwnedVal | VarMode::RefBorrow => {
                        format!("(&mut {rn})")
                    }
                };
            }
        }
        unreachable!("checker guarantees `inout` argument is a mutable variable")
    }

    fn emit_owned(&mut self, expr: &Expr, expected_ty: &Ty) -> String {
        let ty = {
            let recorded = self.expr_ty(expr);
            if recorded.is_concrete() {
                recorded
            } else {
                expected_ty.clone()
            }
        };

        match &expr.kind {
            ExprKind::UnitLit => "()".to_string(),
            ExprKind::IntLit(n) => format!("{n}i64"),
            ExprKind::FloatLit(f) => {
                let s = format!("{f}");
                if s.contains('.') {
                    format!("{s}f64")
                } else {
                    format!("{s}.0f64")
                }
            }
            ExprKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::StrLit(s) => format!("{}.to_string()", quote_str(s)),
            ExprKind::InterpStr(parts) => {
                let mut fmt_str = String::new();
                let mut fmt_args = Vec::new();
                for p in parts {
                    match p {
                        InterpPart::Literal(lit) => {
                            for ch in lit.chars() {
                                match ch {
                                    '{' => fmt_str.push_str("{{"),
                                    '}' => fmt_str.push_str("}}"),
                                    '\\' => fmt_str.push_str("\\\\"),
                                    '"' => fmt_str.push_str("\\\""),
                                    '\n' => fmt_str.push_str("\\n"),
                                    '\r' => fmt_str.push_str("\\r"),
                                    '\t' => fmt_str.push_str("\\t"),
                                    c => fmt_str.push(c),
                                }
                            }
                        }
                        InterpPart::Expr(sub) => {
                            fmt_str.push_str("{}");
                            let sty = self.expr_ty(sub);
                            let sref = self.emit_as_ref(sub, &sty);
                            fmt_args.push(format!("{sref}.blk_fmt(false)"));
                        }
                    }
                }
                if fmt_args.is_empty() {
                    format!("\"{fmt_str}\".to_string()")
                } else {
                    format!("format!(\"{fmt_str}\", {})", fmt_args.join(", "))
                }
            }
            ExprKind::NoneLit => {
                if let Ty::Option(inner) = &ty {
                    if inner.is_concrete() {
                        return format!("None::<{}>", Self::rust_ty(inner));
                    }
                }
                "None".to_string()
            }
            ExprKind::Ident(name) => {
                if let Some((vty, mode)) = self.lookup_var(name) {
                    let rn = Self::r_ident(name);
                    match mode {
                        VarMode::OwnedCopy => rn,
                        VarMode::MutBorrowCopy => format!("(*{rn})"),
                        VarMode::OwnedVal | VarMode::RefBorrow | VarMode::MutBorrowVal => {
                            if Self::is_copy_ty(&vty) {
                                format!("(*{rn})")
                            } else {
                                format!("{rn}.clone()")
                            }
                        }
                    }
                } else {
                    format!("__blk_const_{name}()")
                }
            }
            ExprKind::ListLit(elems) => {
                let elem_ty = match &ty {
                    Ty::List(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                if elems.is_empty() {
                    if elem_ty.is_concrete() {
                        format!("Vec::<{}>::new()", Self::rust_ty(&elem_ty))
                    } else {
                        "Vec::new()".to_string()
                    }
                } else {
                    let es: Vec<String> =
                        elems.iter().map(|e| self.emit_owned(e, &elem_ty)).collect();
                    format!("vec![{}]", es.join(", "))
                }
            }
            ExprKind::MapLit(entries) => {
                let (kty, vty) = match &ty {
                    Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
                    _ => (Ty::Unknown, Ty::Unknown),
                };
                if entries.is_empty() {
                    if kty.is_concrete() && vty.is_concrete() {
                        format!(
                            "BTreeMap::<{}, {}>::new()",
                            Self::rust_ty(&kty),
                            Self::rust_ty(&vty)
                        )
                    } else {
                        "BTreeMap::new()".to_string()
                    }
                } else {
                    let pairs: Vec<String> = entries
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "({}, {})",
                                self.emit_owned(k, &kty),
                                self.emit_owned(v, &vty)
                            )
                        })
                        .collect();
                    format!("BTreeMap::from([{}])", pairs.join(", "))
                }
            }
            ExprKind::OkWrap(inner) => match &ty {
                Ty::Result(ok_t, err_t) if ok_t.is_concrete() && err_t.is_concrete() => format!(
                    "Ok::<{}, {}>({})",
                    Self::rust_ty(ok_t),
                    Self::rust_ty(err_t),
                    self.emit_owned(inner, ok_t)
                ),
                _ => {
                    let it = self.expr_ty(inner);
                    format!("Ok({})", self.emit_owned(inner, &it))
                }
            },
            ExprKind::ErrWrap(inner) => match &ty {
                Ty::Result(ok_t, err_t) if ok_t.is_concrete() && err_t.is_concrete() => format!(
                    "Err::<{}, {}>({})",
                    Self::rust_ty(ok_t),
                    Self::rust_ty(err_t),
                    self.emit_owned(inner, err_t)
                ),
                _ => {
                    let it = self.expr_ty(inner);
                    format!("Err({})", self.emit_owned(inner, &it))
                }
            },
            ExprKind::SomeWrap(inner) => {
                let it = match &ty {
                    Ty::Option(t) => (**t).clone(),
                    _ => self.expr_ty(inner),
                };
                format!("Some({})", self.emit_owned(inner, &it))
            }
            ExprKind::Unary { op, expr: sub } => {
                let sc = self.emit_owned(sub, &ty);
                match op {
                    UnaryOp::Neg => format!("(-({sc}))"),
                    UnaryOp::Not => format!("(!({sc}))"),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lty = self.expr_ty(lhs);
                if *op == BinOp::Add && lty == Ty::Str {
                    let lref = self.emit_as_ref(lhs, &Ty::Str);
                    let rref = self.emit_as_ref(rhs, &Ty::Str);
                    return format!("format!(\"{{}}{{}}\", {lref}, {rref})");
                }
                if matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                ) && !Self::is_copy_ty(&lty)
                {
                    let lref = self.emit_as_ref(lhs, &lty);
                    let rref = self.emit_as_ref(rhs, &lty);
                    let rop = op.as_str();
                    return format!("({lref} {rop} {rref})");
                }
                let lc = self.emit_owned(lhs, &lty);
                let rc = self.emit_owned(rhs, &lty);
                let rop = match op {
                    BinOp::And => "&&",
                    BinOp::Or => "||",
                    BinOp::Add if lty == Ty::Int => return format!("({lc}).wrapping_add({rc})"),
                    BinOp::Sub if lty == Ty::Int => return format!("({lc}).wrapping_sub({rc})"),
                    BinOp::Mul if lty == Ty::Int => return format!("({lc}).wrapping_mul({rc})"),
                    other => other.as_str(),
                };
                format!("({lc} {rop} {rc})")
            }
            ExprKind::Try(inner) => {
                let it = self.expr_ty(inner);
                format!("({}?)", self.emit_owned(inner, &it))
            }
            ExprKind::Field { base, field } => {
                // Unit enum variant `EnumName.Variant`
                if let ExprKind::Ident(maybe_enum) = &base.kind {
                    if self.lookup_var(maybe_enum).is_none()
                        && !self.checked.consts.contains_key(maybe_enum)
                        && self.checked.enums.contains_key(maybe_enum)
                    {
                        return format!(
                            "{}::{}",
                            Self::r_ident(maybe_enum),
                            Self::r_ident(field)
                        );
                    }
                }
                let bty = self.expr_ty(base);
                let bref = self.emit_as_ref(base, &bty);
                let rf = Self::r_ident(field);
                if Self::is_copy_ty(&ty) {
                    format!("{bref}.{rf}")
                } else {
                    format!("{bref}.{rf}.clone()")
                }
            }
            ExprKind::Index { base, index } => {
                let bty = self.expr_ty(base);
                let bref = self.emit_as_ref(base, &bty);
                let ic = self.emit_owned(index, &Ty::Int);
                if Self::is_copy_ty(&ty) {
                    format!("{bref}[({ic}) as usize]")
                } else {
                    format!("{bref}[({ic}) as usize].clone()")
                }
            }
            ExprKind::StructInit { type_name, fields } => {
                let rname = Self::r_ident(type_name);
                let sig = self.checked.structs.get(type_name);
                let mut fs = Vec::new();
                for (fname, fexpr) in fields {
                    let fty = sig
                        .and_then(|s| s.fields.iter().find(|(n, _)| n == fname))
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unknown);
                    fs.push(format!(
                        "{}: {}",
                        Self::r_ident(fname),
                        self.emit_owned(fexpr, &fty)
                    ));
                }
                format!("{rname} {{ {} }}", fs.join(", "))
            }
            ExprKind::WithUpdate { base, updates } => {
                let bty = self.expr_ty(base);
                let base_owned = self.emit_owned(base, &bty);
                let sname = match &bty {
                    Ty::Struct(s) => s.clone(),
                    _ => String::new(),
                };
                let sig = self.checked.structs.get(&sname);
                let mut assigns = Vec::new();
                for (fname, fexpr) in updates {
                    let fty = sig
                        .and_then(|s| s.fields.iter().find(|(n, _)| n == fname))
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unknown);
                    assigns.push(format!(
                        "__u.{} = {};",
                        Self::r_ident(fname),
                        self.emit_owned(fexpr, &fty)
                    ));
                }
                format!("{{ let mut __u = {base_owned}; {} __u }}", assigns.join(" "))
            }
            ExprKind::EnumInit {
                enum_name,
                variant,
                args,
            } => {
                let vfields = self
                    .checked
                    .enums
                    .get(enum_name)
                    .and_then(|e| e.variants.iter().find(|(vn, _)| vn == variant))
                    .map(|(_, fs)| fs.clone())
                    .unwrap_or_default();
                let as_: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, (_, ae))| {
                        let fty = vfields
                            .get(i)
                            .map(|(_, t)| t.clone())
                            .unwrap_or(Ty::Unknown);
                        self.emit_owned(ae, &fty)
                    })
                    .collect();
                format!(
                    "{}::{}({})",
                    Self::r_ident(enum_name),
                    Self::r_ident(variant),
                    as_.join(", ")
                )
            }
            ExprKind::Call { callee, args } => {
                if args.is_empty() {
                    if let Some(ssig) = self.checked.structs.get(callee) {
                        if ssig.fields.is_empty() {
                            return format!("{} {{}}", Self::r_ident(callee));
                        }
                    }
                }
                self.emit_call(callee, args, &ty)
            }
            ExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => format!(
                "if {} {{ {} }} else {{ {} }}",
                self.emit_owned(cond, &Ty::Bool),
                self.emit_owned(then_expr, &ty),
                self.emit_owned(else_expr, &ty)
            ),
            ExprKind::Match { scrutinee, arms } => self.emit_match(scrutinee, arms, &ty),
            ExprKind::Pipe { lhs, stage } => self.emit_pipe(lhs, stage, &ty),
        }
    }

    fn emit_call(&mut self, callee: &str, args: &[CallArg], ret_ty: &Ty) -> String {
        if let Some(sig) = self.checked.fns.get(callee) {
            let mut rargs = Vec::with_capacity(args.len());
            for (i, arg) in args.iter().enumerate() {
                let (_, pty, is_inout) = &sig.params[i];
                if *is_inout {
                    rargs.push(self.emit_as_mut(&arg.expr));
                } else if Self::is_copy_ty(pty) {
                    rargs.push(self.emit_owned(&arg.expr, pty));
                } else {
                    rargs.push(self.emit_as_ref(&arg.expr, pty));
                }
            }
            return format!("{}({})", Self::r_ident(callee), rargs.join(", "));
        }

        // Built-in functions
        let t0 = args.first().map(|a| self.expr_ty(&a.expr)).unwrap_or(Ty::Unknown);
        match callee {
            "print" => format!("print!(\"{{}}\", {}.blk_fmt(false))", self.emit_as_ref(&args[0].expr, &t0)),
            "println" => format!("println!(\"{{}}\", {}.blk_fmt(false))", self.emit_as_ref(&args[0].expr, &t0)),
            "eprintln" => format!("eprintln!(\"{{}}\", {}.blk_fmt(false))", self.emit_as_ref(&args[0].expr, &t0)),
            "read_file" => format!(
                "std::fs::read_to_string({}.as_str()).map_err(|e| e.to_string())",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "file_exists" => format!(
                "std::path::Path::new({}.as_str()).exists()",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "write_file" => format!(
                "std::fs::write({}.as_str(), {}.as_bytes()).map_err(|e| e.to_string())",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "append_file" => format!(
                "__blk_append_file({}.as_str(), {}.as_str())",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "env_get" => format!(
                "std::env::var({}.as_str()).ok()",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "args" => "std::env::args().skip(1).collect::<Vec<String>>()".to_string(),
            "now_ms" => "__blk_now_ms()".to_string(),
            "now_ns" => "__blk_now_ns()".to_string(),
            "rand_int" => format!(
                "__blk_rand_int({}, {})",
                self.emit_owned(&args[0].expr, &Ty::Int),
                self.emit_owned(&args[1].expr, &Ty::Int)
            ),
            "assert_eq" => format!(
                "assert_eq!({}, {})",
                self.emit_as_ref(&args[0].expr, &t0),
                self.emit_as_ref(&args[1].expr, &t0)
            ),
            "abs" => format!("({}).abs()", self.emit_owned(&args[0].expr, &t0)),
            "min" => format!(
                "__blk_min({}, {})",
                self.emit_owned(&args[0].expr, &t0),
                self.emit_owned(&args[1].expr, &t0)
            ),
            "max" => format!(
                "__blk_max({}, {})",
                self.emit_owned(&args[0].expr, &t0),
                self.emit_owned(&args[1].expr, &t0)
            ),
            "clamp" => format!(
                "__blk_max(__blk_min({}, {}), {})",
                self.emit_owned(&args[0].expr, &t0),
                self.emit_owned(&args[2].expr, &t0),
                self.emit_owned(&args[1].expr, &t0)
            ),
            "to_float" => format!("({} as f64)", self.emit_owned(&args[0].expr, &t0)),
            "to_int" => format!("({} as i64)", self.emit_owned(&args[0].expr, &t0)),
            "to_str" => format!("{}.blk_fmt(false)", self.emit_as_ref(&args[0].expr, &t0)),
            "parse_int" => format!(
                "{}.trim().parse::<i64>().map_err(|e| e.to_string())",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "parse_float" => format!(
                "{}.trim().parse::<f64>().map_err(|e| e.to_string())",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "sqrt" => format!("({}).sqrt()", self.emit_owned(&args[0].expr, &Ty::Float)),
            "floor" => format!("({}).floor()", self.emit_owned(&args[0].expr, &Ty::Float)),
            "ceil" => format!("({}).ceil()", self.emit_owned(&args[0].expr, &Ty::Float)),
            "pow" => format!(
                "({}).powf({})",
                self.emit_owned(&args[0].expr, &Ty::Float),
                self.emit_owned(&args[1].expr, &Ty::Float)
            ),
            "trim" => format!("{}.trim().to_string()", self.emit_as_ref(&args[0].expr, &Ty::Str)),
            "upper" => format!("{}.to_uppercase()", self.emit_as_ref(&args[0].expr, &Ty::Str)),
            "lower" => format!("{}.to_lowercase()", self.emit_as_ref(&args[0].expr, &Ty::Str)),
            "contains" => {
                if t0 == Ty::Str {
                    format!(
                        "{}.contains({}.as_str())",
                        self.emit_as_ref(&args[0].expr, &Ty::Str),
                        self.emit_as_ref(&args[1].expr, &Ty::Str)
                    )
                } else {
                    let elem_ty = match &t0 {
                        Ty::List(e) => (**e).clone(),
                        _ => Ty::Unknown,
                    };
                    format!(
                        "{}.contains({})",
                        self.emit_as_ref(&args[0].expr, &t0),
                        self.emit_as_ref(&args[1].expr, &elem_ty)
                    )
                }
            }
            "starts_with" => format!(
                "{}.starts_with({}.as_str())",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "ends_with" => format!(
                "{}.ends_with({}.as_str())",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "replace" => format!(
                "{}.replace({}.as_str(), {}.as_str())",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str),
                self.emit_as_ref(&args[2].expr, &Ty::Str)
            ),
            "split" => format!(
                "{}.split({}.as_str()).map(|s| s.to_string()).collect::<Vec<String>>()",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "lines" => format!(
                "{}.lines().map(|s| s.to_string()).collect::<Vec<String>>()",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "chars" => format!(
                "{}.chars().map(|c| c.to_string()).collect::<Vec<String>>()",
                self.emit_as_ref(&args[0].expr, &Ty::Str)
            ),
            "join" => format!(
                "{}.join({}.as_str())",
                self.emit_as_ref(&args[0].expr, &t0),
                self.emit_as_ref(&args[1].expr, &Ty::Str)
            ),
            "slice_str" => format!(
                "__blk_slice_str({}.as_str(), {}, {})",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_owned(&args[1].expr, &Ty::Int),
                self.emit_owned(&args[2].expr, &Ty::Int)
            ),
            "char_at" => format!(
                "__blk_char_at({}.as_str(), {})",
                self.emit_as_ref(&args[0].expr, &Ty::Str),
                self.emit_owned(&args[1].expr, &Ty::Int)
            ),
            "len" | "count" => {
                if t0 == Ty::Str {
                    format!("({}.chars().count() as i64)", self.emit_as_ref(&args[0].expr, &t0))
                } else {
                    format!("({}.len() as i64)", self.emit_as_ref(&args[0].expr, &t0))
                }
            }
            "is_empty" => format!("{}.is_empty()", self.emit_as_ref(&args[0].expr, &t0)),
            "push" => {
                let elem_ty = match &t0 {
                    Ty::List(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                format!(
                    "{}.push({})",
                    self.emit_as_mut(&args[0].expr),
                    self.emit_owned(&args[1].expr, &elem_ty)
                )
            }
            "pop" => format!("{}.pop()", self.emit_as_mut(&args[0].expr)),
            "get" => {
                let idx = self.emit_owned(&args[1].expr, &Ty::Int);
                format!(
                    "{{ let __i = {idx}; if __i < 0 {{ None }} else {{ {}.get(__i as usize).cloned() }} }}",
                    self.emit_as_ref(&args[0].expr, &t0)
                )
            }
            "range" => format!(
                "(({})..({})).collect::<Vec<i64>>()",
                self.emit_owned(&args[0].expr, &Ty::Int),
                self.emit_owned(&args[1].expr, &Ty::Int)
            ),
            "repeat" => format!(
                "vec![{}; ({}).max(0) as usize]",
                self.emit_owned(&args[0].expr, &t0),
                self.emit_owned(&args[1].expr, &Ty::Int)
            ),
            "sum" => {
                if *ret_ty == Ty::Float {
                    format!(
                        "{}.iter().copied().sum::<f64>()",
                        self.emit_as_ref(&args[0].expr, &t0)
                    )
                } else {
                    format!(
                        "{}.iter().copied().fold(0i64, |a, b| a.wrapping_add(b))",
                        self.emit_as_ref(&args[0].expr, &t0)
                    )
                }
            }
            "sort" => format!(
                "{{ let mut __v = {}; __v.sort(); __v }}",
                self.emit_owned(&args[0].expr, &t0)
            ),
            "reverse" => format!(
                "{{ let mut __v = {}; __v.reverse(); __v }}",
                self.emit_owned(&args[0].expr, &t0)
            ),
            "concat" => format!(
                "{{ let mut __v = {}; __v.extend_from_slice({}); __v }}",
                self.emit_owned(&args[0].expr, &t0),
                self.emit_as_ref(&args[1].expr, &t0)
            ),
            "map_get" => {
                let kty = match &t0 {
                    Ty::Map(k, _) => (**k).clone(),
                    _ => Ty::Unknown,
                };
                format!(
                    "{}.get({}).cloned()",
                    self.emit_as_ref(&args[0].expr, &t0),
                    self.emit_as_ref(&args[1].expr, &kty)
                )
            }
            "map_has" => {
                let kty = match &t0 {
                    Ty::Map(k, _) => (**k).clone(),
                    _ => Ty::Unknown,
                };
                format!(
                    "{}.contains_key({})",
                    self.emit_as_ref(&args[0].expr, &t0),
                    self.emit_as_ref(&args[1].expr, &kty)
                )
            }
            "map_set" => {
                let (kty, vty) = match &t0 {
                    Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
                    _ => (Ty::Unknown, Ty::Unknown),
                };
                format!(
                    "{{ {}.insert({}, {}); }}",
                    self.emit_as_mut(&args[0].expr),
                    self.emit_owned(&args[1].expr, &kty),
                    self.emit_owned(&args[2].expr, &vty)
                )
            }
            "map_remove" => {
                let kty = match &t0 {
                    Ty::Map(k, _) => (**k).clone(),
                    _ => Ty::Unknown,
                };
                format!(
                    "{}.remove({})",
                    self.emit_as_mut(&args[0].expr),
                    self.emit_as_ref(&args[1].expr, &kty)
                )
            }
            "map_keys" => format!(
                "{}.keys().cloned().collect::<Vec<_>>()",
                self.emit_as_ref(&args[0].expr, &t0)
            ),
            "map_values" => format!(
                "{}.values().cloned().collect::<Vec<_>>()",
                self.emit_as_ref(&args[0].expr, &t0)
            ),
            "is_some" => format!("{}.is_some()", self.emit_as_ref(&args[0].expr, &t0)),
            "is_none" => format!("{}.is_none()", self.emit_as_ref(&args[0].expr, &t0)),
            "is_ok" => format!("{}.is_ok()", self.emit_as_ref(&args[0].expr, &t0)),
            "is_err" => format!("{}.is_err()", self.emit_as_ref(&args[0].expr, &t0)),
            "unwrap_or" => format!(
                "({}).unwrap_or_else(|_| {})",
                if matches!(t0, Ty::Option(_)) {
                    format!("{}.ok_or(())", self.emit_owned(&args[0].expr, &t0))
                } else {
                    self.emit_owned(&args[0].expr, &t0)
                },
                self.emit_owned(&args[1].expr, ret_ty)
            ),
            _ => "()".to_string(),
        }
    }

    fn emit_pipe(&mut self, lhs: &Expr, stage: &PipeStage, ret_ty: &Ty) -> String {
        if let PipeStage::Call { callee, extra_args } = stage {
            let mut full = Vec::with_capacity(1 + extra_args.len());
            full.push(CallArg {
                is_inout: false,
                expr: lhs.clone(),
                span: lhs.span,
            });
            full.extend(extra_args.iter().cloned());
            return self.emit_call(callee, &full, ret_ty);
        }

        let lty = self.expr_ty(lhs);
        let elem_ty = match &lty {
            Ty::List(e) => (**e).clone(),
            _ => Ty::Unknown,
        };
        let lref = self.emit_as_ref(lhs, &lty);
        let is_copy = Self::is_copy_ty(&elem_ty);

        match stage {
            PipeStage::Filter { param, body } => {
                let rp = Self::r_ident(param);
                self.push_scope();
                if is_copy {
                    self.define_var(param, elem_ty.clone(), VarMode::OwnedCopy);
                } else {
                    self.define_var(param, elem_ty.clone(), VarMode::RefBorrow);
                }
                let pred = self.emit_owned(body, &Ty::Bool);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().filter(|&{rp}| {pred}).collect::<Vec<_>>()")
                } else {
                    format!("{lref}.iter().filter(|&{rp}| {pred}).cloned().collect::<Vec<_>>()")
                }
            }
            PipeStage::Map { param, body } => {
                let rp = Self::r_ident(param);
                let out_elem = match ret_ty {
                    Ty::List(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                self.push_scope();
                if is_copy {
                    self.define_var(param, elem_ty.clone(), VarMode::OwnedCopy);
                } else {
                    self.define_var(param, elem_ty.clone(), VarMode::RefBorrow);
                }
                let mapped = self.emit_owned(body, &out_elem);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().map(|{rp}| {mapped}).collect::<Vec<_>>()")
                } else {
                    format!("{lref}.iter().map(|{rp}| {mapped}).collect::<Vec<_>>()")
                }
            }
            PipeStage::Fold {
                init,
                acc_param,
                item_param,
                body,
            } => {
                let init_code = self.emit_owned(init, ret_ty);
                let racc = Self::r_ident(acc_param);
                let ritem = Self::r_ident(item_param);
                let acc_mode = if Self::is_copy_ty(ret_ty) {
                    VarMode::OwnedCopy
                } else {
                    VarMode::OwnedVal
                };
                self.push_scope();
                self.define_var(acc_param, ret_ty.clone(), acc_mode);
                if is_copy {
                    self.define_var(item_param, elem_ty.clone(), VarMode::OwnedCopy);
                } else {
                    self.define_var(item_param, elem_ty.clone(), VarMode::RefBorrow);
                }
                let bcode = self.emit_owned(body, ret_ty);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().fold({init_code}, |{racc}, {ritem}| {bcode})")
                } else {
                    format!("{lref}.iter().fold({init_code}, |{racc}, {ritem}| {bcode})")
                }
            }
            PipeStage::Any { param, body } => {
                let rp = Self::r_ident(param);
                self.push_scope();
                self.define_var(
                    param,
                    elem_ty.clone(),
                    if is_copy {
                        VarMode::OwnedCopy
                    } else {
                        VarMode::RefBorrow
                    },
                );
                let pred = self.emit_owned(body, &Ty::Bool);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().any(|{rp}| {pred})")
                } else {
                    format!("{lref}.iter().any(|{rp}| {pred})")
                }
            }
            PipeStage::All { param, body } => {
                let rp = Self::r_ident(param);
                self.push_scope();
                self.define_var(
                    param,
                    elem_ty.clone(),
                    if is_copy {
                        VarMode::OwnedCopy
                    } else {
                        VarMode::RefBorrow
                    },
                );
                let pred = self.emit_owned(body, &Ty::Bool);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().all(|{rp}| {pred})")
                } else {
                    format!("{lref}.iter().all(|{rp}| {pred})")
                }
            }
            PipeStage::Find { param, body } => {
                let rp = Self::r_ident(param);
                self.push_scope();
                self.define_var(
                    param,
                    elem_ty.clone(),
                    if is_copy {
                        VarMode::OwnedCopy
                    } else {
                        VarMode::RefBorrow
                    },
                );
                let pred = self.emit_owned(body, &Ty::Bool);
                self.pop_scope();
                if is_copy {
                    format!("{lref}.iter().copied().find(|&{rp}| {pred})")
                } else {
                    format!("{lref}.iter().find(|&{rp}| {pred}).cloned()")
                }
            }
            PipeStage::Call { .. } => unreachable!(),
        }
    }

    fn emit_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], ret_ty: &Ty) -> String {
        let sty = self.expr_ty(scrutinee);
        let scode = if sty == Ty::Str {
            format!("{}.as_str()", self.emit_as_ref(scrutinee, &sty))
        } else {
            self.emit_owned(scrutinee, &sty)
        };

        let mut out = format!("match {scode} {{\n");
        for arm in arms {
            self.push_scope();
            let pat_code = match &arm.pattern {
                Pattern::Wildcard(_) => "_".to_string(),
                Pattern::Bind(name, _) => {
                    let rn = Self::r_ident(name);
                    if sty == Ty::Str {
                        // Scrutinee is `&str`, convert binding back or bind in guard
                        self.define_var(name, Ty::Str, VarMode::OwnedVal);
                        format!("{rn}_s")
                    } else {
                        let mode = if Self::is_copy_ty(&sty) {
                            VarMode::OwnedCopy
                        } else {
                            VarMode::OwnedVal
                        };
                        self.define_var(name, sty.clone(), mode);
                        rn
                    }
                }
                Pattern::IntLit(n, _) => format!("{n}i64"),
                Pattern::BoolLit(b, _) => if *b { "true" } else { "false" }.to_string(),
                Pattern::StrLit(s, _) => quote_str(s),
                Pattern::NoneLit(_) => "None".to_string(),
                Pattern::Some(bind, _) => {
                    let inner = match &sty {
                        Ty::Option(t) => (**t).clone(),
                        _ => Ty::Unknown,
                    };
                    if bind == "_" {
                        "Some(_)".to_string()
                    } else {
                        let rb = Self::r_ident(bind);
                        let mode = if Self::is_copy_ty(&inner) {
                            VarMode::OwnedCopy
                        } else {
                            VarMode::OwnedVal
                        };
                        self.define_var(bind, inner, mode);
                        format!("Some({rb})")
                    }
                }
                Pattern::Ok(bind, _) => {
                    let ok_t = match &sty {
                        Ty::Result(o, _) => (**o).clone(),
                        _ => Ty::Unknown,
                    };
                    if bind == "_" {
                        "Ok(_)".to_string()
                    } else {
                        let rb = Self::r_ident(bind);
                        let mode = if Self::is_copy_ty(&ok_t) {
                            VarMode::OwnedCopy
                        } else {
                            VarMode::OwnedVal
                        };
                        self.define_var(bind, ok_t, mode);
                        format!("Ok({rb})")
                    }
                }
                Pattern::Err(bind, _) => {
                    let err_t = match &sty {
                        Ty::Result(_, e) => (**e).clone(),
                        _ => Ty::Unknown,
                    };
                    if bind == "_" {
                        "Err(_)".to_string()
                    } else {
                        let rb = Self::r_ident(bind);
                        let mode = if Self::is_copy_ty(&err_t) {
                            VarMode::OwnedCopy
                        } else {
                            VarMode::OwnedVal
                        };
                        self.define_var(bind, err_t, mode);
                        format!("Err({rb})")
                    }
                }
                Pattern::EnumVariant {
                    enum_name,
                    variant,
                    bindings,
                    ..
                } => {
                    let vfields = self
                        .checked
                        .enums
                        .get(enum_name)
                        .and_then(|e| e.variants.iter().find(|(vn, _)| vn == variant))
                        .map(|(_, fs)| fs.clone())
                        .unwrap_or_default();
                    if bindings.is_empty() {
                        format!(
                            "{}::{}",
                            Self::r_ident(enum_name),
                            Self::r_ident(variant)
                        )
                    } else {
                        let mut rbs = Vec::new();
                        for (i, b) in bindings.iter().enumerate() {
                            if b == "_" {
                                rbs.push("_".to_string());
                            } else {
                                let fty = vfields
                                    .get(i)
                                    .map(|(_, t)| t.clone())
                                    .unwrap_or(Ty::Unknown);
                                let mode = if Self::is_copy_ty(&fty) {
                                    VarMode::OwnedCopy
                                } else {
                                    VarMode::OwnedVal
                                };
                                self.define_var(b, fty, mode);
                                rbs.push(Self::r_ident(b));
                            }
                        }
                        format!(
                            "{}::{}({})",
                            Self::r_ident(enum_name),
                            Self::r_ident(variant),
                            rbs.join(", ")
                        )
                    }
                }
            };

            out.push_str(&format!("        {pat_code} => {{\n"));
            if let Pattern::Bind(name, _) = &arm.pattern {
                if sty == Ty::Str {
                    let rn = Self::r_ident(name);
                    out.push_str(&format!("            let {rn}: String = {rn}_s.to_string();\n"));
                }
            }
            out.push_str(&self.emit_stmt_block(&arm.body, Some(ret_ty), 3));
            out.push_str("        }\n");
            self.pop_scope();
        }
        out.push_str("    }");
        out
    }
}

const RUNTIME_PRELUDE: &str = r##"trait BlkDisplay {
    fn blk_fmt(&self, debug: bool) -> String;
}
impl BlkDisplay for () {
    fn blk_fmt(&self, _: bool) -> String { "()".to_string() }
}
impl BlkDisplay for i64 {
    fn blk_fmt(&self, _: bool) -> String { self.to_string() }
}
impl BlkDisplay for f64 {
    fn blk_fmt(&self, _: bool) -> String { format!("{}", self) }
}
impl BlkDisplay for bool {
    fn blk_fmt(&self, _: bool) -> String { if *self { "true".to_string() } else { "false".to_string() } }
}
impl BlkDisplay for String {
    fn blk_fmt(&self, debug: bool) -> String {
        if debug { format!("\"{}\"", self) } else { self.clone() }
    }
}
impl<T: BlkDisplay> BlkDisplay for Vec<T> {
    fn blk_fmt(&self, _: bool) -> String {
        let items: Vec<String> = self.iter().map(|x| x.blk_fmt(true)).collect();
        format!("[{}]", items.join(", "))
    }
}
impl<K: BlkDisplay, V: BlkDisplay> BlkDisplay for BTreeMap<K, V> {
    fn blk_fmt(&self, _: bool) -> String {
        let items: Vec<String> = self.iter().map(|(k, v)| format!("{}: {}", k.blk_fmt(true), v.blk_fmt(true))).collect();
        format!("#{{{}}}", items.join(", "))
    }
}
impl<T: BlkDisplay> BlkDisplay for Option<T> {
    fn blk_fmt(&self, _: bool) -> String {
        match self {
            Some(v) => format!("some({})", v.blk_fmt(true)),
            None => "none".to_string(),
        }
    }
}
impl<T: BlkDisplay, E: BlkDisplay> BlkDisplay for Result<T, E> {
    fn blk_fmt(&self, _: bool) -> String {
        match self {
            Ok(v) => format!("ok({})", v.blk_fmt(true)),
            Err(e) => format!("err({})", e.blk_fmt(true)),
        }
    }
}

#[inline]
fn __blk_min<T: PartialOrd>(a: T, b: T) -> T { if a <= b { a } else { b } }
#[inline]
fn __blk_max<T: PartialOrd>(a: T, b: T) -> T { if a >= b { a } else { b } }

fn __blk_append_file(path: &str, content: &str) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(content.as_bytes()))
        .map_err(|e| e.to_string())
}

fn __blk_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn __blk_now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

fn __blk_rand_int(lo: i64, hi: i64) -> i64 {
    if hi <= lo { return lo; }
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0x9e3779b97f4a7c15);
    let mut x = STATE.load(Ordering::Relaxed) ^ (__blk_now_ns() as u64);
    if x == 0 { x = 1; }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    STATE.store(x, Ordering::Relaxed);
    lo + (x % ((hi - lo + 1) as u64)) as i64
}

fn __blk_slice_str(s: &str, a: i64, b: i64) -> String {
    let chars: Vec<char> = s.chars().collect();
    let lo = a.max(0) as usize;
    let hi = (b.max(0) as usize).min(chars.len());
    if lo <= hi && lo <= chars.len() {
        chars[lo..hi].iter().collect()
    } else {
        String::new()
    }
}

fn __blk_char_at(s: &str, idx: i64) -> Option<String> {
    if idx < 0 { None } else { s.chars().nth(idx as usize).map(|c| c.to_string()) }
}
"##;
