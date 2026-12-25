use crate::ast::*;
use crate::lexer::Comment;

/// Canonical Blocks Formatter & Semantic Block Hasher.
///
/// Two guarantees matter more than looks:
/// * `parse(format(p))` is the same program as `p` (parentheses, escapes and comments survive);
/// * formatting is idempotent, so agents and humans never fight over style.
pub fn format_program(prog: &Program) -> String {
    let mut out = String::new();
    push_comments(&mut out, &prog.header_comments, 0);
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
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format_item(item));
    }
    if !prog.footer_comments.is_empty() {
        if !prog.items.is_empty() {
            out.push('\n');
        }
        push_comments(&mut out, &prog.footer_comments, 0);
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// Formats one top-level block, including the comments attached to it.
pub fn format_item(item: &Item) -> String {
    let mut out = String::new();
    push_comments(&mut out, item.leading_comments(), 0);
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
            push_intent(&mut out, &t.intent);
            for f in &t.fields {
                let line = format!("{}: {}", f.name, f.ty.display());
                push_commented_line(&mut out, &line, &f.comments);
            }
            for i in &t.invariants {
                let line = format!("invariant {}", expr_at(&i.cond, P_PIPE, 1));
                push_commented_line(&mut out, &line, &i.comments);
            }
            push_comments(&mut out, &t.tail_comments, 1);
            out.push_str("end\n");
        }
        Item::Enum(e) => {
            out.push_str(&format!("enum {}\n", e.name));
            push_intent(&mut out, &e.intent);
            for v in &e.variants {
                let line = if v.fields.is_empty() {
                    v.name.clone()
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
                    format!("{}({})", v.name, fs.join(", "))
                };
                push_commented_line(&mut out, &line, &v.comments);
            }
            push_comments(&mut out, &e.tail_comments, 1);
            out.push_str("end\n");
        }
        Item::Fn(f) => {
            out.push_str(&format_fn_signature(f));
            out.push('\n');
            push_intent(&mut out, &f.intent);
            push_requires(&mut out, &f.requires);
            for e in &f.ensures {
                push_comments(&mut out, &e.comments, 1);
                out.push_str(&format!("    ensure {}\n", expr_at(&e.cond, P_PIPE, 1)));
            }
            let has_header = f.intent.is_some() || !f.requires.is_empty() || !f.ensures.is_empty();
            push_body(&mut out, &f.body, has_header);
        }
        Item::Test(t) => {
            out.push_str(&format!("test {}", quote_str(&t.name)));
            if !t.params.is_empty() {
                out.push_str(&format!(" for {}", params_text(&t.params)));
            }
            out.push('\n');
            push_requires(&mut out, &t.requires);
            push_body(&mut out, &t.body, !t.requires.is_empty());
        }
    }
    out
}

fn push_requires(out: &mut String, requires: &[RequireClause]) {
    for r in requires {
        push_comments(out, &r.comments, 1);
        out.push_str(&format!("    require {}", expr_at(&r.cond, P_PIPE, 1)));
        if let Some(err_e) = &r.else_err {
            out.push_str(&format!(" else {}", format_expr(err_e, 1)));
        }
        out.push('\n');
    }
}

/// The statements of a block and its `end`, set apart from the header lines if there are any.
fn push_body(out: &mut String, body: &[Stmt], has_header: bool) {
    // A comment trailing the last header line stays on that line.
    let trailing = body
        .iter()
        .take_while(|s| matches!(s, Stmt::Comment(c) if c.trailing))
        .count();
    format_stmts(out, &body[..trailing], 1);
    if has_header && body.len() > trailing {
        out.push('\n');
    }
    format_stmts(out, &body[trailing..], 1);
    out.push_str("end\n");
}

fn params_text(params: &[Param]) -> String {
    let texts: Vec<String> = params
        .iter()
        .map(|p| {
            let inout = if p.is_inout { "inout " } else { "" };
            format!("{inout}{}: {}", p.name, p.ty.display())
        })
        .collect();
    texts.join(", ")
}

pub fn format_fn_signature(f: &FnDecl) -> String {
    let generics = match f.type_params.as_slice() {
        [] => String::new(),
        names => format!("[{}]", names.join(", ")),
    };
    let mut sig = format!("fn {}{generics}({})", f.name, params_text(&f.params));
    if f.ret_ty != TypeExpr::Unit {
        sig.push_str(&format!(" -> {}", f.ret_ty.display()));
    }
    push_uses(&mut sig, &f.capabilities);
    sig
}

/// What stands before the value of an argument: its name and `inout`.
fn arg_prefix(a: &CallArg) -> String {
    let name = a.name.as_ref().map_or(String::new(), |n| format!("{n}: "));
    let inout = if a.is_inout { "inout " } else { "" };
    name + inout
}

/// Whitespace- and comment-invariant 64-bit FNV-1a hash of a block.
pub fn semantic_hash_item(item: &Item) -> String {
    let mut bare = item.clone();
    strip_item_comments(&mut bare);
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in format_item(&bare).as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn push_uses(out: &mut String, caps: &[Capability]) {
    if !caps.is_empty() {
        let names: Vec<&str> = caps.iter().map(|c| c.as_str()).collect();
        out.push_str(&format!(" uses {}", names.join(", ")));
    }
}

fn push_intent(out: &mut String, intent: &Option<String>) {
    if let Some(intent) = intent {
        out.push_str(&format!("    intent {}\n", quote_str(intent)));
    }
}

fn comment_line(c: &Comment) -> String {
    let text = c.text.trim();
    if text.is_empty() {
        "#".to_string()
    } else {
        format!("# {text}")
    }
}

fn push_comments(out: &mut String, comments: &[Comment], indent: usize) {
    for c in comments {
        out.push_str(&format!("{}{}\n", indent_str(indent), comment_line(c)));
    }
}

fn push_commented_line(out: &mut String, line: &str, comments: &[Comment]) {
    let (trailing, leading): (Vec<Comment>, Vec<Comment>) =
        comments.iter().cloned().partition(|c| c.trailing);
    push_comments(out, &leading, 1);
    out.push_str(&format!("    {line}\n"));
    trailing.iter().for_each(|c| push_trailing(out, c));
}

/// Puts a comment at the end of the line written last.
fn push_trailing(out: &mut String, c: &Comment) {
    if out.ends_with('\n') {
        out.pop();
    }
    out.push_str(&format!("  {}\n", comment_line(c)));
}

fn indent_str(level: usize) -> String {
    "    ".repeat(level)
}

fn format_stmts(out: &mut String, stmts: &[Stmt], indent: usize) {
    for s in stmts {
        format_stmt(out, s, indent);
    }
}

fn format_stmt(out: &mut String, stmt: &Stmt, indent: usize) {
    if let Stmt::Comment(c) = stmt {
        if c.trailing {
            push_trailing(out, c);
        } else {
            push_comments(out, std::slice::from_ref(c), indent);
        }
        return;
    }

    let pad = indent_str(indent);
    out.push_str(&pad);
    match stmt {
        Stmt::Comment(_) => {}
        Stmt::Let {
            name,
            ty,
            value,
            is_mut,
            ..
        } => {
            let kw = if *is_mut { "mut" } else { "let" };
            let ann = ty
                .as_ref()
                .map(|t| format!(": {}", t.display()))
                .unwrap_or_default();
            out.push_str(&format!("{kw} {name}{ann} = {}\n", format_expr(value, indent)));
        }
        Stmt::Assign {
            target, op, value, ..
        } => {
            out.push_str(&format!(
                "{} {} {}\n",
                format_expr(target, indent),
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
                if idx > 0 {
                    out.push_str(&format!("{pad}el"));
                }
                out.push_str(&format!("if {}\n", expr_at(cond, P_PIPE, indent)));
                format_stmts(out, body, indent + 1);
            }
            if let Some(eb) = else_body {
                out.push_str(&format!("{pad}else\n"));
                format_stmts(out, eb, indent + 1);
            }
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::While { cond, body, .. } => {
            out.push_str(&format!("while {}\n", expr_at(cond, P_PIPE, indent)));
            format_stmts(out, body, indent + 1);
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
                "for {var} in {}{op}{}\n",
                expr_at(start, P_PIPE, indent),
                expr_at(end, P_PIPE, indent)
            ));
            format_stmts(out, body, indent + 1);
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::ForIn {
            var, iter, body, ..
        } => {
            out.push_str(&format!("for {var} in {}\n", expr_at(iter, P_PIPE, indent)));
            format_stmts(out, body, indent + 1);
            out.push_str(&format!("{pad}end\n"));
        }
        Stmt::Return { value, .. } => match value {
            Some(v) => out.push_str(&format!("return {}\n", format_expr(v, indent))),
            None => out.push_str("return\n"),
        },
        Stmt::Assert { cond, message, .. } => {
            out.push_str(&format!("assert {}", expr_at(cond, P_PIPE, indent)));
            if let Some(m) = message {
                out.push_str(&format!(" else {}", format_expr(m, indent)));
            }
            out.push('\n');
        }
        Stmt::Break(_) => out.push_str("break\n"),
        Stmt::Continue(_) => out.push_str("continue\n"),
        Stmt::Expr(e) => out.push_str(&format!("{}\n", format_expr(e, indent))),
    }
}

// ---- Expressions ----
//
// Every expression has a binding strength; an operand is parenthesized exactly when it binds weaker
// than its position requires. The levels mirror the parser's recursive-descent chain.

const P_IF: u8 = 0;
const P_PIPE: u8 = 1;
const P_OR: u8 = 2;
const P_AND: u8 = 3;
const P_NOT: u8 = 4;
const P_CMP: u8 = 5;
const P_WRAP: u8 = 6;
const P_ADD: u8 = 7;
const P_MUL: u8 = 8;
const P_NEG: u8 = 9;
const P_POSTFIX: u8 = 10;
const P_PRIMARY: u8 = 11;

/// Lines wider than this are broken at list/argument/pipeline/`and`/`or` boundaries.
const MAX_WIDTH: usize = 100;

fn bin_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => P_OR,
        BinOp::And => P_AND,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => P_CMP,
        BinOp::Add | BinOp::Sub => P_ADD,
        BinOp::Mul | BinOp::Div | BinOp::Mod => P_MUL,
    }
}

fn prec(expr: &Expr) -> u8 {
    match &expr.kind {
        ExprKind::IfExpr { .. } => P_IF,
        ExprKind::Pipe { .. } => P_PIPE,
        ExprKind::Binary { op, .. } => bin_prec(*op),
        ExprKind::Unary { op: UnaryOp::Not, .. } => P_NOT,
        ExprKind::Unary { op: UnaryOp::Neg, .. } => P_NEG,
        ExprKind::OkWrap(_) | ExprKind::ErrWrap(_) | ExprKind::SomeWrap(_) => P_WRAP,
        ExprKind::IntLit(n) if *n < 0 => P_NEG,
        ExprKind::FloatLit(f) if f.is_sign_negative() => P_NEG,
        ExprKind::Try(_)
        | ExprKind::Field { .. }
        | ExprKind::Index { .. }
        | ExprKind::WithUpdate { .. } => P_POSTFIX,
        _ => P_PRIMARY,
    }
}

pub fn format_expr(expr: &Expr, indent: usize) -> String {
    expr_at(expr, P_IF, indent)
}

/// One-line rendering (only `match` ever spans lines), used in messages and interface listings.
pub fn format_expr_flat(expr: &Expr) -> String {
    render(expr, 0, false)
}

fn expr_at(expr: &Expr, min_prec: u8, indent: usize) -> String {
    let flat = operand(expr, min_prec, indent, false);
    if flat.contains('\n') || indent * 4 + flat.chars().count() <= MAX_WIDTH {
        return flat;
    }
    operand(expr, min_prec, indent, true)
}

/// Renders `expr` as an operand that must bind at least as tightly as `min_prec`.
fn operand(expr: &Expr, min_prec: u8, indent: usize, wrap: bool) -> String {
    let s = render(expr, indent, wrap);
    if prec(expr) < min_prec {
        format!("({s})")
    } else {
        s
    }
}

fn delimited(open: &str, items: &[&dyn Fn(usize) -> String], close: &str, indent: usize, wrap: bool) -> String {
    if !wrap || items.is_empty() {
        let inner: Vec<String> = items.iter().map(|f| f(indent)).collect();
        return format!("{open}{}{close}", inner.join(", "));
    }
    let pad = indent_str(indent + 1);
    let mut out = format!("{open}\n");
    for f in items {
        out.push_str(&format!("{pad}{},\n", f(indent + 1)));
    }
    out.push_str(&format!("{}{close}", indent_str(indent)));
    out
}

fn render(expr: &Expr, indent: usize, wrap: bool) -> String {
    // Nested value: re-measured on its own when the parent is being broken over several lines.
    let sub = |e: &Expr, ind: usize| {
        if wrap {
            format_expr(e, ind)
        } else {
            operand(e, P_IF, ind, false)
        }
    };
    let named = |fields: &[(String, Expr)], open: &str| {
        let fs: Vec<Box<dyn Fn(usize) -> String>> = fields
            .iter()
            .map(|(n, v)| -> Box<dyn Fn(usize) -> String> {
                let (n, v) = (n.clone(), v.clone());
                Box::new(move |ind| {
                    let vs = if wrap { format_expr(&v, ind) } else { operand(&v, P_IF, ind, false) };
                    format!("{n}: {vs}")
                })
            })
            .collect();
        let refs: Vec<&dyn Fn(usize) -> String> = fs.iter().map(|b| b.as_ref()).collect();
        delimited(open, &refs, ")", indent, wrap)
    };
    let call_args = |args: &[CallArg], open: &str| {
        let fs: Vec<_> = args
            .iter()
            .map(|a| {
                let sub = &sub;
                move |ind: usize| {
                    format!("{}{}", arg_prefix(a), sub(&a.expr, ind))
                }
            })
            .collect();
        let refs: Vec<&dyn Fn(usize) -> String> =
            fs.iter().map(|f| f as &dyn Fn(usize) -> String).collect();
        delimited(open, &refs, ")", indent, wrap)
    };

    match &expr.kind {
        ExprKind::UnitLit => "()".to_string(),
        ExprKind::IntLit(n) => n.to_string(),
        ExprKind::FloatLit(f) => format_float_literal(*f),
        ExprKind::BoolLit(b) => b.to_string(),
        ExprKind::StrLit(s) => quote_str(s),
        ExprKind::InterpStr(parts) => {
            let mut out = String::from("\"");
            for p in parts {
                match p {
                    InterpPart::Literal(lit) => out.push_str(&escape_str_body(lit)),
                    InterpPart::Expr(e) => {
                        out.push_str(&format!("${{{}}}", operand(e, P_IF, indent, false)));
                    }
                }
            }
            out.push('"');
            out
        }
        ExprKind::NoneLit => "none".to_string(),
        ExprKind::Ident(s) => s.clone(),
        ExprKind::ListLit(items) => {
            let fs: Vec<_> = items
                .iter()
                .map(|e| {
                    let sub = &sub;
                    move |ind: usize| sub(e, ind)
                })
                .collect();
            let refs: Vec<&dyn Fn(usize) -> String> =
                fs.iter().map(|f| f as &dyn Fn(usize) -> String).collect();
            delimited("[", &refs, "]", indent, wrap)
        }
        ExprKind::MapLit(entries) => {
            let fs: Vec<_> = entries
                .iter()
                .map(|(k, v)| {
                    let sub = &sub;
                    move |ind: usize| format!("{}: {}", sub(k, ind), sub(v, ind))
                })
                .collect();
            let refs: Vec<&dyn Fn(usize) -> String> =
                fs.iter().map(|f| f as &dyn Fn(usize) -> String).collect();
            delimited("#{", &refs, "}", indent, wrap)
        }
        ExprKind::OkWrap(e) => format!("ok {}", operand(e, P_WRAP, indent, wrap)),
        ExprKind::ErrWrap(e) => format!("err {}", operand(e, P_WRAP, indent, wrap)),
        ExprKind::SomeWrap(e) => format!("some {}", operand(e, P_WRAP, indent, wrap)),
        ExprKind::Unary { op, expr: inner } => match op {
            UnaryOp::Neg => format!("-{}", operand(inner, P_POSTFIX, indent, wrap)),
            // `not (a == b)` keeps its parentheses purely for the human reader.
            UnaryOp::Not => {
                let min = if prec(inner) == P_CMP { P_WRAP } else { P_NOT };
                format!("not {}", operand(inner, min, indent, wrap))
            }
        },
        ExprKind::Binary { op, lhs, rhs } => {
            let p = bin_prec(*op);
            // Comparisons do not chain; every other operator is left-associative.
            let lhs_min = if p == P_CMP { P_CMP + 1 } else { p };
            let ls = operand(lhs, lhs_min, indent, wrap);
            let rs = operand(rhs, p + 1, indent, wrap);
            let sep = if wrap && matches!(op, BinOp::And | BinOp::Or) {
                format!("\n{}", indent_str(indent + 1))
            } else {
                " ".to_string()
            };
            format!("{ls}{sep}{} {rs}", op.as_str())
        }
        ExprKind::Try(inner) => format!("{}?", operand(inner, P_POSTFIX, indent, wrap)),
        ExprKind::Field { base, field } => {
            format!("{}.{field}", operand(base, P_POSTFIX, indent, wrap))
        }
        ExprKind::Index { base, index } => format!(
            "{}[{}]",
            operand(base, P_POSTFIX, indent, wrap),
            operand(index, P_IF, indent, false)
        ),
        ExprKind::StructInit { type_name, fields } => named(fields, &format!("{type_name}(")),
        ExprKind::WithUpdate { base, updates } => {
            let bs = operand(base, P_POSTFIX, indent, false);
            named(updates, &format!("{bs} with ("))
        }
        ExprKind::EnumInit {
            enum_name,
            variant,
            args,
        } => {
            let fs: Vec<_> = args
                .iter()
                .map(|(label, v)| {
                    let sub = &sub;
                    move |ind: usize| match label {
                        Some(l) => format!("{l}: {}", sub(v, ind)),
                        None => sub(v, ind),
                    }
                })
                .collect();
            let refs: Vec<&dyn Fn(usize) -> String> =
                fs.iter().map(|f| f as &dyn Fn(usize) -> String).collect();
            delimited(&format!("{enum_name}.{variant}("), &refs, ")", indent, wrap)
        }
        ExprKind::Call { callee, args } => call_args(args, &format!("{callee}(")),
        ExprKind::IfExpr {
            cond,
            then_expr,
            else_expr,
        } => {
            let sep = if wrap {
                format!("\n{}", indent_str(indent + 1))
            } else {
                " ".to_string()
            };
            format!(
                "if {}{sep}then {}{sep}else {}",
                operand(cond, P_PIPE, indent, false),
                operand(then_expr, P_PIPE, indent + 1, false),
                operand(else_expr, P_IF, indent + 1, false)
            )
        }
        ExprKind::Match { scrutinee, arms } => {
            let mut out = format!("match {}\n", operand(scrutinee, P_PIPE, indent, false));
            let arm_pad = indent_str(indent + 1);
            for arm in arms {
                out.push_str(&format!("{arm_pad}case {}", format_pattern(&arm.pattern)));
                if let Some(g) = &arm.guard {
                    out.push_str(&format!(" if {}", expr_at(g, P_PIPE, indent + 1)));
                }
                out.push_str(" =>");
                match arm.body.as_slice() {
                    [Stmt::Expr(e)] => {
                        out.push_str(&format!(" {}\n", format_expr(e, indent + 1)));
                    }
                    [Stmt::Expr(e), Stmt::Comment(c)] if c.trailing => {
                        out.push_str(&format!(" {}\n", format_expr(e, indent + 1)));
                        push_trailing(&mut out, c);
                    }
                    body => {
                        out.push('\n');
                        format_stmts(&mut out, body, indent + 2);
                    }
                }
            }
            out.push_str(&format!("{}end", indent_str(indent)));
            out
        }
        ExprKind::Pipe { lhs, stage } => {
            // A broken pipeline puts every stage on its own line.
            let ls = operand(lhs, P_PIPE, indent, wrap && matches!(lhs.kind, ExprKind::Pipe { .. }));
            let stage_indent = if wrap { indent + 1 } else { indent };
            let lambda = |name: &str, params: String, body: &Expr| {
                format!("{name}(|{params}| {})", operand(body, P_IF, stage_indent, false))
            };
            let ss = match stage {
                PipeStage::Filter { param, body } => lambda("filter", param.clone(), body),
                PipeStage::Map { param, body } => lambda("map", param.clone(), body),
                PipeStage::Any { param, body } => lambda("any", param.clone(), body),
                PipeStage::All { param, body } => lambda("all", param.clone(), body),
                PipeStage::Find { param, body } => lambda("find", param.clone(), body),
                PipeStage::SortBy { param, body } => lambda("sort_by", param.clone(), body),
                PipeStage::Fold {
                    init,
                    acc_param,
                    item_param,
                    body,
                } => format!(
                    "fold({}, |{acc_param}, {item_param}| {})",
                    operand(init, P_IF, stage_indent, false),
                    operand(body, P_IF, stage_indent, false)
                ),
                PipeStage::Call { callee, extra_args } => {
                    let args: Vec<String> = extra_args
                        .iter()
                        .map(|a| {
                            format!("{}{}", arg_prefix(a), operand(&a.expr, P_IF, stage_indent, false))
                        })
                        .collect();
                    format!("{callee}({})", args.join(", "))
                }
            };
            if wrap {
                format!("{ls}\n{}|> {ss}", indent_str(indent + 1))
            } else {
                format!("{ls} |> {ss}")
            }
        }
    }
}

fn format_float_literal(f: f64) -> String {
    let s = format!("{f:?}");
    // `{:?}` picks the shortest round-tripping form (`1e300`, `0.1`); Blocks floats need digits
    // around the point, so `1e300` becomes `1.0e300`.
    match s.split_once('e') {
        Some((mantissa, exp)) if !mantissa.contains('.') => format!("{mantissa}.0e{exp}"),
        _ => s,
    }
}

pub fn format_pattern(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard(_) => "_".to_string(),
        Pattern::Bind(s, _) => s.clone(),
        Pattern::IntLit(n, _) => n.to_string(),
        Pattern::BoolLit(b, _) => b.to_string(),
        Pattern::StrLit(s, _) => quote_str(s),
        Pattern::NoneLit(_) => "none".to_string(),
        Pattern::Some(p, _) => format!("some({})", format_pattern(p)),
        Pattern::Ok(p, _) => format!("ok({})", format_pattern(p)),
        Pattern::Err(p, _) => format!("err({})", format_pattern(p)),
        Pattern::Or(ps, _) => pattern_list(ps, " | "),
        Pattern::EnumVariant {
            enum_name,
            variant,
            args,
            ..
        } => {
            if args.is_empty() {
                format!("{enum_name}.{variant}")
            } else {
                format!("{enum_name}.{variant}({})", pattern_list(args, ", "))
            }
        }
    }
}

fn pattern_list(patterns: &[Pattern], sep: &str) -> String {
    let texts: Vec<String> = patterns.iter().map(format_pattern).collect();
    texts.join(sep)
}

fn escape_str_body(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Quotes `s` as a Blocks string literal.
pub fn quote_str(s: &str) -> String {
    format!("\"{}\"", escape_str_body(s))
}
