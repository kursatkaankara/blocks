//! Read-only views of a module for agents and reviewers: `map`, `inspect`, `audit`.

use std::collections::BTreeSet;
use std::path::Path;

use crate::ast::*;
use crate::checker::{check_program, CheckedProgram};
use crate::diag::Diagnostic;
use crate::fmt::{format_expr_flat, format_fn_signature, format_item, semantic_hash_item};
use crate::json::Json;
use crate::loader::{self, LoadError, Loaded};
use crate::parser::parse_program_full;
use crate::span::SourceMap;

/// Diagnostics together with the sources their spans point into.
#[derive(Debug, Clone)]
pub struct Failure {
    pub diagnostics: Vec<Diagnostic>,
    pub sources: SourceMap,
}

impl From<LoadError> for Failure {
    fn from(e: LoadError) -> Self {
        Failure {
            diagnostics: e.diagnostics,
            sources: e.sources,
        }
    }
}

/// A linked and fully checked module.
#[derive(Debug, Clone)]
pub struct Module {
    pub loaded: Loaded,
    pub checked: CheckedProgram,
    /// The root file alone, with its comments.
    pub root: Program,
}

impl Module {
    pub fn open(path: &Path) -> Result<Module, Failure> {
        Self::from_loaded(loader::load(path)?)
    }

    /// Checks in-memory `source` as if it were stored at `path`.
    pub fn from_source(path: &Path, source: String) -> Result<Module, Failure> {
        Self::from_loaded(loader::link(path, source)?)
    }

    fn from_loaded(loaded: Loaded) -> Result<Module, Failure> {
        let root = parse_program_full(loaded.sources.text(0), 0);
        match (check_program(&loaded.program), root) {
            (Ok(checked), Ok(root)) => Ok(Module {
                loaded,
                checked,
                root,
            }),
            (Err(diagnostics), _) | (_, Err(diagnostics)) => Err(Failure {
                diagnostics,
                sources: loaded.sources,
            }),
        }
    }

    pub fn program(&self) -> &Program {
        &self.loaded.program
    }

    pub fn sources(&self) -> &SourceMap {
        &self.loaded.sources
    }

    pub fn source(&self) -> &str {
        self.sources().text(0)
    }

    pub fn path(&self) -> &str {
        self.sources().path(0)
    }

    /// Checker warnings about the root file (imported files are verified on their own).
    pub fn warnings(&self) -> Vec<Diagnostic> {
        let own = |d: &&Diagnostic| d.span.file == 0;
        self.checked.warnings.iter().filter(own).cloned().collect()
    }

    fn deps(&self, id: &str) -> Vec<String> {
        self.checked.deps.get(id).into_iter().flatten().cloned().collect()
    }

    /// `(directly, indirectly)` covering tests of a block.
    fn tests_of(&self, id: &str) -> (Vec<&TestDecl>, Vec<&TestDecl>) {
        let (mut direct, mut indirect) = (Vec::new(), Vec::new());
        for item in &self.root.items {
            let Item::Test(t) = item else { continue };
            let tid = item.block_id();
            if self.checked.deps.get(&tid).map_or(false, |d| d.contains(id)) {
                direct.push(t);
            } else if self.checked.transitive_deps(&tid).contains(id) {
                indirect.push(t);
            }
        }
        (direct, indirect)
    }
}

fn contracts(f: &FnDecl) -> (Vec<String>, Vec<String>) {
    let requires = f
        .requires
        .iter()
        .map(|r| match &r.else_err {
            Some(e) => format!("{} else {}", format_expr_flat(&r.cond), format_expr_flat(e)),
            None => format_expr_flat(&r.cond),
        })
        .collect();
    let ensures = f.ensures.iter().map(|e| format_expr_flat(&e.cond)).collect();
    (requires, ensures)
}

fn invariants(t: &TypeDecl) -> Vec<String> {
    t.invariants.iter().map(|i| format_expr_flat(&i.cond)).collect()
}

fn variant_text(v: &VariantDecl) -> String {
    if v.fields.is_empty() {
        return v.name.clone();
    }
    let fs: Vec<String> = v.fields.iter().map(|f| format!("{}: {}", f.name, f.ty.display())).collect();
    format!("{}({})", v.name, fs.join(", "))
}

/// `blocks map`: every block of the file as one or a few lines, without bodies.
pub fn map_human(m: &Module) -> String {
    let mut body = String::new();
    for item in &m.root.items {
        let id = item.block_id();
        let tag = format!("{id} #{}", semantic_hash_item(item));
        let (head, intent) = match item {
            Item::Const(c) => (format!("[{tag}] const {}: {}", c.name, c.ty.display()), None),
            Item::Type(t) => {
                let fs: Vec<String> = t.fields.iter().map(|f| format!("{}: {}", f.name, f.ty.display())).collect();
                (format!("[{tag}] type {}({})", t.name, fs.join(", ")), t.intent.as_ref())
            }
            Item::Enum(e) => {
                let vs: Vec<String> = e.variants.iter().map(variant_text).collect();
                (format!("[{tag}] enum {} = {}", e.name, vs.join(" | ")), e.intent.as_ref())
            }
            Item::Fn(f) => {
                let purity = if f.capabilities.is_empty() { "pure" } else { "effectful" };
                (format!("[{tag} {purity}] {}", format_fn_signature(f)), f.intent.as_ref())
            }
            Item::Test(t) => (
                format!("[{tag}] test \"{}\" -> covers [{}]", t.name, m.deps(&id).join(", ")),
                None,
            ),
        };
        body.push_str(&head);
        body.push('\n');
        if let Some(intent) = intent {
            body.push_str(&format!("  intent: \"{intent}\"\n"));
        }
        if let Item::Type(t) = item {
            for i in invariants(t) {
                body.push_str(&format!("  invariant: {i}\n"));
            }
        }
        if let Item::Fn(f) = item {
            let (requires, ensures) = contracts(f);
            for r in requires {
                body.push_str(&format!("  require: {r}\n"));
            }
            for e in ensures {
                body.push_str(&format!("  ensure:  {e}\n"));
            }
            let deps = m.deps(&id);
            if !deps.is_empty() {
                body.push_str(&format!("  deps:    [{}]\n", deps.join(", ")));
            }
        }
    }

    let (src, map) = (m.source().len(), body.len());
    let saved = src.saturating_sub(map) * 100 / src.max(1);
    let imports: Vec<&str> = m.root.imports.iter().map(|i| i.path.as_str()).collect();
    let imports = if imports.is_empty() {
        String::new()
    } else {
        format!("# Imports: {}\n", imports.join(", "))
    };
    format!(
        "# Blocks Semantic Map: {} (module: {})\n# Blocks: {} | Source: {src}B -> Skeleton: {map}B ({saved}% context saved)\n{imports}\n{body}",
        m.path(),
        m.root.module_name.as_deref().unwrap_or("<anonymous>"),
        m.root.items.len(),
    )
}

pub fn map_json(m: &Module) -> Json {
    let blocks = m.root.items.iter().map(|item| {
        let id = item.block_id();
        let deps = Json::strs(m.deps(&id));
        let mut entries = vec![
            ("id", Json::str(id.clone())),
            ("hash", Json::str(semantic_hash_item(item))),
            ("line", Json::Int(item.span().line as i64)),
        ];
        match item {
            Item::Const(c) => entries.push(("type", Json::str(c.ty.display()))),
            Item::Type(t) => {
                let field = |f: &FieldDecl| format!("{}: {}", f.name, f.ty.display());
                entries.push(("intent", Json::opt_str(t.intent.as_deref())));
                entries.push(("fields", Json::strs(t.fields.iter().map(field))));
                if !t.invariants.is_empty() {
                    entries.push(("invariants", Json::strs(invariants(t))));
                }
            }
            Item::Enum(e) => {
                entries.push(("intent", Json::opt_str(e.intent.as_deref())));
                entries.push(("variants", Json::strs(e.variants.iter().map(variant_text))));
            }
            Item::Fn(f) => {
                let (requires, ensures) = contracts(f);
                let (direct, indirect) = m.tests_of(&id);
                let tests = direct.iter().chain(&indirect).map(|t| format!("test:{}", t.name));
                entries.push(("signature", Json::str(format_fn_signature(f))));
                entries.push(("intent", Json::opt_str(f.intent.as_deref())));
                entries.push(("requires", Json::strs(requires)));
                entries.push(("ensures", Json::strs(ensures)));
                entries.push(("tests", Json::strs(tests)));
            }
            Item::Test(_) => {}
        }
        entries.push(("deps", deps));
        // Absent means none: an agent pays for every byte of this document.
        entries.retain(|(_, v)| !matches!(v, Json::Null) && !matches!(v, Json::Arr(a) if a.is_empty()));
        Json::obj(entries)
    });
    Json::obj(vec![
        ("ok", Json::Bool(true)),
        ("file", Json::str(m.path())),
        ("module", Json::opt_str(m.root.module_name.as_deref())),
        ("imports", Json::strs(m.root.imports.iter().map(|i| i.path.clone()))),
        ("source_bytes", Json::Int(m.source().len() as i64)),
        ("block_count", Json::Int(m.root.items.len() as i64)),
        ("blocks", Json::Arr(blocks.collect())),
    ])
}

/// `blocks inspect`: everything needed to rewrite one block, and nothing else.
#[derive(Debug, Clone)]
pub struct InspectSlice {
    pub id: String,
    pub hash: String,
    /// File that defines the block.
    pub file: String,
    /// Canonical source including comments.
    pub source: String,
    /// `(id, context)`: signatures and contracts of called functions, full definitions of types.
    pub upstream: Vec<(String, String)>,
    /// Blocks that use this one and must keep working.
    pub callers: Vec<String>,
    /// `(id, source)` of the tests that call the block directly.
    pub tests: Vec<(String, String)>,
    pub indirect_tests: Vec<String>,
}

/// Resolves a block ID, or a bare name if it is unambiguous.
pub fn resolve_block<'a>(items: &'a [Item], query: &str) -> Result<&'a Item, String> {
    if let Some(item) = items.iter().find(|i| i.block_id() == query) {
        return Ok(item);
    }
    let named: Vec<&Item> = items.iter().filter(|i| i.name() == query).collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => {
            let ids: Vec<String> = items.iter().map(|i| i.block_id()).collect();
            let guess = crate::hints::closest(query, ids.iter().map(String::as_str))
                .map(|g| format!("Did you mean `{g}`? "))
                .unwrap_or_default();
            Err(format!("block `{query}` not found. {guess}Available blocks: {}", ids.join(", ")))
        }
        many => {
            let ids: Vec<String> = many.iter().map(|i| i.block_id()).collect();
            Err(format!("`{query}` is ambiguous; use one of: {}", ids.join(", ")))
        }
    }
}

fn type_names(t: &TypeExpr, out: &mut BTreeSet<String>) {
    match t {
        TypeExpr::Unit => {}
        TypeExpr::Named(n) => {
            out.insert(n.clone());
        }
        TypeExpr::List(a) | TypeExpr::Option(a) => type_names(a, out),
        TypeExpr::Map(a, b) | TypeExpr::Result(a, b) => {
            type_names(a, out);
            type_names(b, out);
        }
    }
}

pub fn inspect(m: &Module, query: &str) -> Result<InspectSlice, String> {
    let items = &m.program().items;
    let target = resolve_block(items, query)?;
    let id = target.block_id();
    let with_comments = m.root.items.iter().find(|i| i.block_id() == id && target.span().file == 0);
    let source_of = |i: &Item| format_item(i);

    // Direct dependencies, plus the types needed to understand them.
    let mut upstream = Vec::new();
    let mut seen: BTreeSet<String> = [id.clone()].into();
    let mut queue: Vec<String> = m.deps(&id);
    queue.reverse();
    while let Some(dep) = queue.pop() {
        if !seen.insert(dep.clone()) {
            continue;
        }
        let Some(item) = items.iter().find(|i| i.block_id() == dep) else {
            continue;
        };
        let context = match item {
            Item::Fn(f) => {
                let mut names = BTreeSet::new();
                f.params.iter().for_each(|p| type_names(&p.ty, &mut names));
                type_names(&f.ret_ty, &mut names);
                for n in names {
                    queue.push(format!("type:{n}"));
                    queue.push(format!("enum:{n}"));
                }
                let mut s = format_fn_signature(f);
                if let Some(intent) = &f.intent {
                    s.push_str(&format!("\n    intent \"{intent}\""));
                }
                let (requires, ensures) = contracts(f);
                requires.iter().for_each(|r| s.push_str(&format!("\n    require {r}")));
                ensures.iter().for_each(|e| s.push_str(&format!("\n    ensure {e}")));
                s
            }
            other => {
                queue.extend(m.deps(&dep));
                source_of(other).trim_end().to_string()
            }
        };
        upstream.push((dep, context));
    }

    let callers = m
        .checked
        .deps
        .iter()
        .filter(|(from, to)| **from != id && !from.starts_with("test:") && to.contains(&id))
        .map(|(from, _)| from.clone())
        .collect();
    let (direct, indirect) = m.tests_of(&id);
    Ok(InspectSlice {
        hash: semantic_hash_item(target),
        file: m.sources().path(target.span().file).to_string(),
        source: source_of(with_comments.unwrap_or(target)),
        upstream,
        callers,
        tests: direct
            .iter()
            .map(|t| (format!("test:{}", t.name), source_of(&Item::Test((*t).clone()))))
            .collect(),
        indirect_tests: indirect.iter().map(|t| format!("test:{}", t.name)).collect(),
        id,
    })
}

impl InspectSlice {
    pub fn to_json(&self) -> Json {
        let pairs = |xs: &[(String, String)], key: &str| {
            let one = |(id, text): &(String, String)| {
                Json::obj(vec![("id", Json::str(id.clone())), (key, Json::str(text.clone()))])
            };
            Json::Arr(xs.iter().map(one).collect())
        };
        Json::obj(vec![
            ("ok", Json::Bool(true)),
            ("block_id", Json::str(self.id.clone())),
            ("hash", Json::str(self.hash.clone())),
            ("file", Json::str(self.file.clone())),
            ("source", Json::str(self.source.clone())),
            ("upstream_dependencies", pairs(&self.upstream, "context")),
            ("callers", Json::strs(self.callers.clone())),
            ("covering_tests", pairs(&self.tests, "source")),
            ("indirect_tests", Json::strs(self.indirect_tests.clone())),
        ])
    }

    pub fn to_human(&self) -> String {
        let mut out = format!("# Inspect Block: {} (hash: {}, file: {})\n\n", self.id, self.hash, self.file);
        if !self.upstream.is_empty() {
            out.push_str(&format!("## Upstream Dependencies ({})\n", self.upstream.len()));
            for (id, ctx) in &self.upstream {
                out.push_str(&format!("# [{id}]\n{ctx}\n"));
            }
            out.push('\n');
        }
        out.push_str(&format!("## Target Block Source\n{}", self.source));
        if !self.callers.is_empty() {
            out.push_str(&format!("\n## Used By\n{}\n", self.callers.join(", ")));
        }
        if !self.tests.is_empty() {
            out.push_str(&format!("\n## Covering Inline Tests ({})\n", self.tests.len()));
            self.tests.iter().for_each(|(_, src)| out.push_str(src));
        }
        if !self.indirect_tests.is_empty() {
            out.push_str(&format!("\n## Indirectly Covering Tests\n{}\n", self.indirect_tests.join(", ")));
        }
        out
    }
}

/// `blocks audit`: what the code may do to the outside world, and how well it is specified.
#[derive(Debug, Clone, Default)]
pub struct AuditSummary {
    pub pure_fns: Vec<String>,
    pub effectful_fns: Vec<(String, Vec<String>)>,
    pub capability_footprint: BTreeSet<String>,
    pub total_contracts: usize,
    pub total_tests: usize,
    /// Functions of this file that no test reaches.
    pub untested_fns: Vec<String>,
    /// Functions of this file without any `require` / `ensure`.
    pub uncontracted_fns: Vec<String>,
}

impl AuditSummary {
    pub fn total_fns(&self) -> usize {
        self.pure_fns.len() + self.effectful_fns.len()
    }
}

pub fn audit(m: &Module) -> AuditSummary {
    let mut s = AuditSummary::default();
    for item in &m.program().items {
        let id = item.block_id();
        match item {
            Item::Fn(f) => {
                s.total_contracts += f.requires.len() + f.ensures.len();
                if f.span.file == 0 && f.name != "main" {
                    let (direct, indirect) = m.tests_of(&id);
                    if direct.is_empty() && indirect.is_empty() {
                        s.untested_fns.push(id.clone());
                    }
                    if f.requires.is_empty() && f.ensures.is_empty() {
                        s.uncontracted_fns.push(id.clone());
                    }
                }
                if f.capabilities.is_empty() {
                    s.pure_fns.push(id);
                } else {
                    let caps: Vec<String> = f.capabilities.iter().map(|c| c.as_str().to_string()).collect();
                    s.capability_footprint.extend(caps.iter().cloned());
                    s.effectful_fns.push((id, caps));
                }
            }
            Item::Test(_) => s.total_tests += 1,
            Item::Type(t) => s.total_contracts += t.invariants.len(),
            _ => {}
        }
    }
    s
}
