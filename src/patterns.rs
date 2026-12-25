//! Exhaustiveness and reachability of `match`, by the usefulness algorithm of Maranget
//! ("Warnings for pattern matching", 2007). Works for nested patterns and alternatives.

use std::cell::Cell;
use std::collections::BTreeMap;

use crate::ast::Pattern;
use crate::checker::{variant_form, EnumSig, Ty};
use crate::fmt::quote_str;
use crate::span::Span;

static ANY: Pattern = Pattern::Wildcard(Span {
    start: 0,
    end: 0,
    line: 0,
    col: 0,
    file: 0,
});

/// Outermost shape of a value.
#[derive(Debug, Clone, PartialEq)]
enum Ctor<'a> {
    Bool(bool),
    Int(i64),
    Str(&'a str),
    None,
    Some,
    Ok,
    Err,
    Variant(&'a str),
}

type Row<'a> = Vec<&'a Pattern>;

pub struct Space<'a> {
    enums: &'a BTreeMap<String, EnumSig>,
    /// Remaining work; the problem is exponential for contrived patterns.
    budget: Cell<u32>,
}

impl<'a> Space<'a> {
    pub fn new(enums: &'a BTreeMap<String, EnumSig>) -> Self {
        Self {
            enums,
            budget: Cell::new(200_000),
        }
    }

    /// Patterns for values of type `ty` that no row matches, one per outermost shape.
    pub fn missing(&self, rows: &[&'a Pattern], ty: &'a Ty) -> Vec<String> {
        let rows: Vec<Row<'a>> = rows.iter().map(|p| vec![*p]).collect();
        match self.shapes(ty) {
            Some(shapes) => shapes
                .iter()
                .filter_map(|(ctor, args)| {
                    let inner = self.witness(&specialize(&rows, ctor, args.len()), args)?;
                    Some(self.text(ctor, ty, &inner))
                })
                .collect(),
            None => self.witness(&rows, &[ty]).into_iter().flatten().collect(),
        }
    }

    /// Does `pattern` match some value of type `ty` that no row matches?
    pub fn is_useful(&self, rows: &[&'a Pattern], pattern: &'a Pattern, ty: &'a Ty) -> bool {
        let rows: Vec<Row<'a>> = rows.iter().map(|p| vec![*p]).collect();
        self.useful(&rows, &[pattern], &[ty])
    }

    /// Every shape a value of type `t` can have, or `None` if there is no finite list.
    fn shapes(&self, t: &'a Ty) -> Option<Vec<(Ctor<'a>, Vec<&'a Ty>)>> {
        Some(match t {
            Ty::Bool => vec![(Ctor::Bool(true), vec![]), (Ctor::Bool(false), vec![])],
            Ty::Option(a) => vec![(Ctor::Some, vec![a]), (Ctor::None, vec![])],
            Ty::Result(a, b) => vec![(Ctor::Ok, vec![a]), (Ctor::Err, vec![b])],
            Ty::Enum(name) => {
                let variants = &self.enums.get(name)?.variants;
                let shape = |(v, fields): &'a (String, Vec<(String, Ty)>)| {
                    (Ctor::Variant(v), fields.iter().map(|(_, t)| t).collect())
                };
                variants.iter().map(shape).collect()
            }
            _ => return None,
        })
    }

    fn spend(&self) -> bool {
        let left = self.budget.get();
        self.budget.set(left.saturating_sub(1));
        left > 0
    }

    /// An example of a value vector that no row matches, one text per column.
    fn witness(&self, rows: &[Row<'a>], tys: &[&'a Ty]) -> Option<Vec<String>> {
        let Some((ty, rest_tys)) = tys.split_first() else {
            return rows.is_empty().then(Vec::new);
        };
        if !self.spend() {
            return Some(vec!["_".to_string(); tys.len()]);
        }
        let used = column_ctors(rows);
        let shapes = self.shapes(ty);
        let complete = shapes.is_some() && !used.is_empty();
        if !complete {
            if let Some(mut w) = self.witness(&default_rows(rows), rest_tys) {
                w.insert(0, "_".to_string());
                return Some(w);
            }
        }
        let shapes = match shapes {
            Some(s) if complete => s,
            _ => used.into_iter().map(|c| (c, Vec::new())).collect(),
        };
        for (ctor, args) in shapes {
            let inner: Vec<&Ty> = args.iter().chain(rest_tys).copied().collect();
            if let Some(mut w) = self.witness(&specialize(rows, &ctor, args.len()), &inner) {
                let rest = w.split_off(args.len());
                let mut out = vec![self.text(&ctor, ty, &w)];
                out.extend(rest);
                return Some(out);
            }
        }
        None
    }

    fn useful(&self, rows: &[Row<'a>], q: &[&'a Pattern], tys: &[&'a Ty]) -> bool {
        let (Some((head, rest)), Some((ty, rest_tys))) = (q.split_first(), tys.split_first()) else {
            return rows.is_empty();
        };
        if !self.spend() {
            return true;
        }
        if let Pattern::Or(ps, _) = head {
            return ps.iter().any(|p| {
                let q: Row = std::iter::once(p).chain(rest.iter().copied()).collect();
                self.useful(rows, &q, tys)
            });
        }
        let via = |ctor: &Ctor<'a>, args: Vec<&'a Pattern>, arg_tys: &[&'a Ty]| {
            let n = arg_tys.len();
            let q: Row = args
                .into_iter()
                .chain(std::iter::repeat(&ANY))
                .take(n)
                .chain(rest.iter().copied())
                .collect();
            let tys: Vec<&Ty> = arg_tys.iter().chain(rest_tys).copied().collect();
            self.useful(&specialize(rows, ctor, n), &q, &tys)
        };
        let shapes = self.shapes(ty);
        match (ctor_of(head), shapes) {
            (Some((c, args)), shapes) => {
                let arg_tys = shapes
                    .into_iter()
                    .flatten()
                    .find(|(s, _)| *s == c)
                    .map(|(_, t)| t)
                    .unwrap_or_default();
                via(&c, args, &arg_tys)
            }
            (None, Some(shapes)) => {
                let used = column_ctors(rows);
                if shapes.iter().any(|(s, _)| !used.contains(s)) {
                    return self.useful(&default_rows(rows), rest, rest_tys);
                }
                shapes.iter().any(|(s, arg_tys)| via(s, Vec::new(), arg_tys))
            }
            (None, None) => self.useful(&default_rows(rows), rest, rest_tys),
        }
    }

    fn text(&self, ctor: &Ctor, ty: &Ty, args: &[String]) -> String {
        let plain = args.iter().all(|a| a == "_");
        let wrap = |name: &str, var: &str| format!("{name}({})", if plain { var } else { &args[0] });
        match ctor {
            Ctor::Bool(b) => b.to_string(),
            Ctor::Int(n) => n.to_string(),
            Ctor::Str(s) => quote_str(s),
            Ctor::None => "none".to_string(),
            Ctor::Some => wrap("some", "value"),
            Ctor::Ok => wrap("ok", "value"),
            Ctor::Err => wrap("err", "error"),
            Ctor::Variant(v) => {
                let Ty::Enum(name) = ty else { return v.to_string() };
                if !plain {
                    return format!("{name}.{v}({})", args.join(", "));
                }
                let variants = self.enums.get(name).map(|e| e.variants.as_slice()).unwrap_or(&[]);
                let fields = variants.iter().find(|(n, _)| n == v).map(|(_, f)| f.as_slice());
                variant_form(name, v, fields.unwrap_or(&[]))
            }
        }
    }
}

fn ctor_of(p: &Pattern) -> Option<(Ctor<'_>, Vec<&Pattern>)> {
    Some(match p {
        Pattern::Wildcard(_) | Pattern::Bind(_, _) | Pattern::Or(_, _) => return None,
        Pattern::BoolLit(b, _) => (Ctor::Bool(*b), vec![]),
        Pattern::IntLit(n, _) => (Ctor::Int(*n), vec![]),
        Pattern::StrLit(s, _) => (Ctor::Str(s), vec![]),
        Pattern::NoneLit(_) => (Ctor::None, vec![]),
        Pattern::Some(a, _) => (Ctor::Some, vec![a]),
        Pattern::Ok(a, _) => (Ctor::Ok, vec![a]),
        Pattern::Err(a, _) => (Ctor::Err, vec![a]),
        Pattern::EnumVariant { variant, args, .. } => (Ctor::Variant(variant), args.iter().collect()),
    })
}

/// The alternatives of a pattern; a plain pattern is its own only alternative.
fn alternatives<'a>(p: &'a Pattern, out: &mut Vec<&'a Pattern>) {
    match p {
        Pattern::Or(ps, _) => ps.iter().for_each(|p| alternatives(p, out)),
        p => out.push(p),
    }
}

fn heads<'a>(row: &Row<'a>) -> Vec<&'a Pattern> {
    let mut out = Vec::new();
    alternatives(row[0], &mut out);
    out
}

/// Distinct shapes named in the first column.
fn column_ctors<'a>(rows: &[Row<'a>]) -> Vec<Ctor<'a>> {
    let mut out = Vec::new();
    for (c, _) in rows.iter().flat_map(heads).filter_map(ctor_of) {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Rows that can match a value of shape `ctor`, with its `arity` parts as new first columns.
fn specialize<'a>(rows: &[Row<'a>], ctor: &Ctor<'a>, arity: usize) -> Vec<Row<'a>> {
    let mut out = Vec::new();
    for row in rows {
        for head in heads(row) {
            let args = match ctor_of(head) {
                None => Vec::new(),
                Some((c, args)) if c == *ctor => args,
                Some(_) => continue,
            };
            let padded = args.into_iter().chain(std::iter::repeat(&ANY)).take(arity);
            out.push(padded.chain(row[1..].iter().copied()).collect());
        }
    }
    out
}

/// Rows that match whatever the first column holds.
fn default_rows<'a>(rows: &[Row<'a>]) -> Vec<Row<'a>> {
    let mut out = Vec::new();
    for row in rows {
        for _ in heads(row).iter().filter(|h| h.is_catch_all()) {
            out.push(row[1..].to_vec());
        }
    }
    out
}
