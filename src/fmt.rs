use crate::ast::*;

/// Canonical Blocks Formatter & Semantic Block Hasher.
/// Guarantees 100% deterministic formatting (eliminating LLM style drift)
/// and computes a whitespace/comment-invariant 64-bit FNV-1a semantic hash per block.
pub fn format_program(prog: &Program) -> String {
    let mut out = String::new();
    if let Some(m) = &prog.module_name {
        out.push_str(&format!("module {m}\n\n"));
    }
    if !prog.imports.is_empty() {
        for imp in &prog.imports {
            out.push_str(&format!("import {}\n", quote_str(&imp.path)));
        }
        out.push('\n');
    }

    for (idx, item) in prog.items.iter().enumerate() {
        out.push_str(&format_item(item));
        if idx + 1 < prog.items.len() {
            out.push('\n');
        }
    }
    out
}

pub fn format_item(item: &Item) -> String {
    let mut out = String::new();
    match item {
        Item::Const(c) => {
            out.push_str(&format!(
                "const {}: {} = {}\n",
                c.name,
                c.ty.display(),
                format_expr(&c.value, 0)
            ));
        }
        Item::Type(t) => {
            out.push_str(&format!("type {}\n", t.name));
            if let Some(intent) = &t.intent {
                out.push_str(&format!("    intent {}\n", quote_str(intent)));
            }
            for f in &t.fields {
                out.push_str(&format!("    {}: {}\n", f.name, f.ty.display()));
            }
            out.push_str("end\n");
        }
        Item::Enum(e) => {
            out.push_str(&format!("enum {}\n", e.name));
            if let Some(intent) = &e.intent {
                out.push_str(&format!("    intent {}\n", quote_str(intent)));
            }
            for v in &e.variants {
                if v.fields.is_empty() {
                    out.push_str(&format!("    {}\n", v.name));
                } else {
                    let fs: Vec<String> = v
                        .fields
                        .iter()
                        .map(|f| {
                            if f.name.starts_with('_') {
                                f.ty.display()
                            } else {
                                format!("{}: {}", f.name, f.ty.display())
                            }
                        })
                        .collect();
                    out.push_str(&format!("    {}({})\n", v.name, fs.join(", ")));
                }
            }
            out.push_str("end\n");
        }
        Item::Fn(f) => {
            out.push_str(&format_fn_signature(f));
            out.push('\n');
            if let Some(intent) = &f.intent {
                out.push_str(&format!("    intent {}\n", quote_str(intent)));
            }
            for r in &f.requires {
                if let Some(err_e) = &r.else_err {
                    out.push_str(&format!(
                        "    require {} else {}\n",
                        format_expr(&r.cond, 1),
                        format_expr(err_e, 1)
                    ));
                } else {
                    out.push_str(&format!("    require {}\n", format_expr(&r.cond, 1)));
                }
            }
            for e in &f.ensures {
                out.push_str(&format!("    ensure {}\n", format_expr(&e.cond, 1)));
            }
            if (f.intent.is_some() || !f.requires.is_empty() || !f.ensures.is_empty())
                && !f.body.is_empty()
            {
                out.push('\n');
            }
            for s in &f.body {
                format_stmt(&mut out, s, 1);
            }
            out.push_str("end\n");
        }
        Item::Test(t) => {
            out.push_str(&format!("test {}\n", quote_str(&t.name)));
            for s in &t.body {
                format_stmt(&mut out, s, 1);
            }
            out.push_str("end\n");
        }
    }
    out
}

pub fn format_fn_signature(f: &FnDecl) -> String {
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            if p.is_inout {
                format!("inout {}: {}", p.name, p.ty.display())
            } else {
                format!("{}: {}", p.name, p.ty.display())
            }
        })
        .collect();

    let mut sig = format!("fn {}({})", f.name, params.join(", "));
    if f.ret_ty != TypeExpr::Unit {
        sig.push_str(&format!(" -> {}", f.ret_ty.display()));
    }
    if !f.capabilities.is_empty() {
        let caps: Vec<&str> = f.capabilities.iter().map(|c| c.as_str()).collect();
        sig.push_str(&format!(" uses {}", caps.join(", ")));
    }
    sig
}

pub fn semantic_hash_item(item: &Item) -> String {
    let canonical = format_item(item);
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in canonical.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn indent_str(level: usize) -> String {
    "    ".repeat(level)
}

fn format_stmt(out: &mut String, stmt: &Stmt, indent: usize) {
    let pad = indent_str(indent);
    match stmt {
        Stmt::Let {
            name,
            ty,
            value,
            is_mut,
            ..
        } => {
            let kw = if *is_mut { "mut" } else { "let" };
            if let Some(t) = ty {
                out.push_str(&format!(
                    "{pad}{kw} {name}: {} = {}\n",
                    t.display(),
                    format_expr(value, indent)
                ));
            } else {
                out.push_str(&format!(
                    "{pad}{kw} {name} = {}\n",
                    format_expr(value, indent)
                ));
            }
        }
        Stmt::Assign {
            target, op, value, ..
        } => {
            let tgt = match target {
                AssignTarget::Var(v) => v.clone(),
                AssignTarget::Field { base, field } => format!("{base}.{field}"),
                AssignTarget::Index { base, index } => {
                    format!("{base}[{}]", format_expr(index, indent))
                }
            };
            out.push_str(&format!(
                "{pad}{tgt} {} {}\n",
                op.as_str(),
                format_expr(value, indent)
            ));
        }
        Stmt::If {
            branches,
            else_body,
            ..
        } => {
            for (idx, (cond, body)) in branches.iter().enumerate() {
                let kw = if idx == 0 { "if" } else { "elif" };
                out.push_str(&format!("{pad}{kw} {}\n", format_expr(cond, indent)));
                for s in body {
                    format_stmt(out, s, indent + 1);
                }
            }
            if let Some(eb) = else_body {
                out.push_str(&format!("{pad}else\n"));
                for s in eb {
                    format_stmt(out, s, indent + 1);
                }
            }
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::While { cond, body, .. } => {
            out.push_str(&format!("{pad}while {}\n", format_expr(cond, indent)));
            for s in body {
                format_stmt(out, s, indent + 1);
            }
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::ForRange {
            var,
            start,
            end,
            inclusive,
            body,
            ..
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            out.push_str(&format!(
                "{pad}for {var} in {}{op}{}\n",
                format_expr(start, indent),
                format_expr(end, indent)
            ));
            for s in body {
                format_stmt(out, s, indent + 1);
            }
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::ForIn {
            var, iter, body, ..
        } => {
            out.push_str(&format!(
                "{pad}for {var} in {}\n",
                format_expr(iter, indent)
            ));
            for s in body {
                format_stmt(out, s, indent + 1);
            }
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::Return { value, .. } => match value {
            Some(v) => out.push_str(&format!("{pad}return {}\n", format_expr(v, indent))),
            None => out.push_str(&format!("{pad}return\n")),
        },
        Stmt::Assert { cond, message, .. } => {
            if let Some(m) = message {
                out.push_str(&format!(
                    "{pad}assert {} else {}\n",
                    format_expr(cond, indent),
                    format_expr(m, indent)
                ));
            } else {
                out.push_str(&format!("{pad}assert {}\n", format_expr(cond, indent)));
            }
        }
        Stmt::Break(_) => out.push_str(&format!("{pad}break\n")),
        Stmt::Continue(_) => out.push_str(&format!("{pad}continue\n")),
        Stmt::Expr(e) => out.push_str(&format!("{pad}{}\n", format_expr(e, indent))),
    }
}

pub fn format_expr(expr: &Expr, indent: usize) -> String {
    match &expr.kind {
        ExprKind::UnitLit => "()".to_string(),
        ExprKind::IntLit(n) => n.to_string(),
        ExprKind::FloatLit(f) => {
            let s = format!("{f}");
            if s.contains('.') {
                s
            } else {
                format!("{s}.0")
            }
        }
        ExprKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
        ExprKind::StrLit(s) => quote_str(s),
        ExprKind::InterpStr(parts) => {
            let mut out = String::from("\"");
            for p in parts {
                match p {
                    InterpPart::Literal(lit) => out.push_str(&escape_str_body(lit, true)),
                    InterpPart::Expr(e) => {
                        out.push_str("${");
                        out.push_str(&format_expr(e, indent));
                        out.push('}');
                    }
                }
            }
            out.push('"');
            out
        }
        ExprKind::NoneLit => "none".to_string(),
        ExprKind::Ident(s) => s.clone(),
        ExprKind::ListLit(items) => {
            let inner: Vec<String> = items.iter().map(|e| format_expr(e, indent)).collect();
            format!("[{}]", inner.join(", "))
        }
        ExprKind::MapLit(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", format_expr(k, indent), format_expr(v, indent)))
                .collect();
            format!("#{{{}}}", inner.join(", "))
        }
        ExprKind::OkWrap(e) => format!("ok {}", wrap_if_needed(e, indent)),
        ExprKind::ErrWrap(e) => format!("err {}", wrap_if_needed(e, indent)),
        ExprKind::SomeWrap(e) => format!("some {}", wrap_if_needed(e, indent)),
        ExprKind::Unary { op, expr: inner } => {
            let inner_s = match inner.kind {
                ExprKind::Binary { .. } | ExprKind::IfExpr { .. } | ExprKind::Pipe { .. } => {
                    format!("({})", format_expr(inner, indent))
                }
                _ => format_expr(inner, indent),
            };
            match op {
                UnaryOp::Neg => format!("-{inner_s}"),
                UnaryOp::Not => format!("not {inner_s}"),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let ls = format_operand(lhs, *op, false, indent);
            let rs = format_operand(rhs, *op, true, indent);
            format!("{ls} {} {rs}", op.as_str())
        }
        ExprKind::Try(inner) => format!("{}?", format_expr(inner, indent)),
        ExprKind::Field { base, field } => format!("{}.{field}", format_expr(base, indent)),
        ExprKind::Index { base, index } => {
            format!("{}[{}]", format_expr(base, indent), format_expr(index, indent))
        }
        ExprKind::StructInit { type_name, fields } => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(n, v)| format!("{n}: {}", format_expr(v, indent)))
                .collect();
            format!("{type_name}({})", fs.join(", "))
        }
        ExprKind::WithUpdate { base, updates } => {
            let us: Vec<String> = updates
                .iter()
                .map(|(n, v)| format!("{n}: {}", format_expr(v, indent)))
                .collect();
            format!("{} with ({})", format_expr(base, indent), us.join(", "))
        }
        ExprKind::EnumInit {
            enum_name,
            variant,
            args,
        } => {
            let as_: Vec<String> = args
                .iter()
                .map(|(label, v)| match label {
                    Some(l) => format!("{l}: {}", format_expr(v, indent)),
                    None => format_expr(v, indent),
                })
                .collect();
            format!("{enum_name}.{variant}({})", as_.join(", "))
        }
        ExprKind::Call { callee, args } => {
            let as_: Vec<String> = args
                .iter()
                .map(|a| {
                    if a.is_inout {
                        format!("inout {}", format_expr(&a.expr, indent))
                    } else {
                        format_expr(&a.expr, indent)
                    }
                })
                .collect();
            format!("{callee}({})", as_.join(", "))
        }
        ExprKind::IfExpr {
            cond,
            then_expr,
            else_expr,
        } => format!(
            "if {} then {} else {}",
            format_expr(cond, indent),
            format_expr(then_expr, indent),
            format_expr(else_expr, indent)
        ),
        ExprKind::Match { scrutinee, arms } => {
            let mut out = format!("match {}\n", format_expr(scrutinee, indent));
            let arm_pad = indent_str(indent + 1);
            for arm in arms {
                let pat = format_pattern(&arm.pattern);
                if arm.body.len() == 1 {
                    if let Stmt::Expr(e) = &arm.body[0] {
                        out.push_str(&format!(
                            "{arm_pad}case {pat} => {}\n",
                            format_expr(e, indent + 1)
                        ));
                        continue;
                    }
                }
                out.push_str(&format!("{arm_pad}case {pat} =>\n"));
                for s in &arm.body {
                    format_stmt(&mut out, s, indent + 2);
                }
            }
            out.push_str(&format!("{}end", indent_str(indent)));
            out
        }
        ExprKind::Pipe { lhs, stage } => {
            let ls = format_expr(lhs, indent);
            let ss = match stage {
                PipeStage::Filter { param, body } => {
                    format!("filter(|{param}| {})", format_expr(body, indent))
                }
                PipeStage::Map { param, body } => {
                    format!("map(|{param}| {})", format_expr(body, indent))
                }
                PipeStage::Fold {
                    init,
                    acc_param,
                    item_param,
                    body,
                } => format!(
                    "fold({}, |{acc_param}, {item_param}| {})",
                    format_expr(init, indent),
                    format_expr(body, indent)
                ),
                PipeStage::Any { param, body } => {
                    format!("any(|{param}| {})", format_expr(body, indent))
                }
                PipeStage::All { param, body } => {
                    format!("all(|{param}| {})", format_expr(body, indent))
                }
                PipeStage::Find { param, body } => {
                    format!("find(|{param}| {})", format_expr(body, indent))
                }
                PipeStage::Call { callee, extra_args } => {
                    let as_: Vec<String> = extra_args
                        .iter()
                        .map(|a| {
                            if a.is_inout {
                                format!("inout {}", format_expr(&a.expr, indent))
                            } else {
                                format_expr(&a.expr, indent)
                            }
                        })
                        .collect();
                    format!("{callee}({})", as_.join(", "))
                }
            };
            format!("{ls} |> {ss}")
        }
    }
}

fn bin_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 3,
        BinOp::Add | BinOp::Sub => 4,
        BinOp::Mul | BinOp::Div | BinOp::Mod => 5,
    }
}

fn format_operand(expr: &Expr, parent: BinOp, is_rhs: bool, indent: usize) -> String {
    if let ExprKind::Binary { op: child, .. } = expr.kind {
        let p = bin_prec(parent);
        let c = bin_prec(child);
        if c < p || (is_rhs && c == p && matches!(parent, BinOp::Sub | BinOp::Div | BinOp::Mod)) {
            return format!("({})", format_expr(expr, indent));
        }
    }
    format_expr(expr, indent)
}

fn wrap_if_needed(expr: &Expr, indent: usize) -> String {
    match expr.kind {
        ExprKind::Binary { op, .. } if bin_prec(op) <= 3 => {
            format!("({})", format_expr(expr, indent))
        }
        ExprKind::Pipe { .. } | ExprKind::IfExpr { .. } => {
            format!("({})", format_expr(expr, indent))
        }
        _ => format_expr(expr, indent),
    }
}

fn format_pattern(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard(_) => "_".to_string(),
        Pattern::Bind(s, _) => s.clone(),
        Pattern::IntLit(n, _) => n.to_string(),
        Pattern::BoolLit(b, _) => if *b { "true" } else { "false" }.to_string(),
        Pattern::StrLit(s, _) => quote_str(s),
        Pattern::NoneLit(_) => "none".to_string(),
        Pattern::Some(b, _) => format!("some({b})"),
        Pattern::Ok(b, _) => format!("ok({b})"),
        Pattern::Err(b, _) => format!("err({b})"),
        Pattern::EnumVariant {
            enum_name,
            variant,
            bindings,
            ..
        } => {
            if bindings.is_empty() {
                format!("{enum_name}.{variant}")
            } else {
                format!("{enum_name}.{variant}({})", bindings.join(", "))
            }
        }
    }
}

fn escape_str_body(s: &str, escape_dollar: bool) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if escape_dollar && chars.peek() == Some(&'{') => out.push_str("\\$"),
            c => out.push(c),
        }
    }
    out
}

pub fn quote_str(s: &str) -> String {
    format!("\"{}\"", escape_str_body(s, false))
}
