use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{strip_comments, Item, Program};
use crate::diag::Diagnostic;
use crate::parser::parse_program_full;
use crate::span::{SourceFile, SourceMap, Span};

/// A program with all imports linked in. The root file always has file id 0; imported blocks come
/// before the root's own blocks.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub program: Program,
    pub sources: SourceMap,
}

impl Loaded {
    /// Blocks written in the root file itself.
    pub fn own_items(&self) -> impl Iterator<Item = &Item> {
        self.program.items.iter().filter(|i| i.span().file == 0)
    }
}

#[derive(Debug, Clone)]
pub struct LoadError {
    pub diagnostics: Vec<Diagnostic>,
    pub sources: SourceMap,
}

/// Loads a `.blk` entry file and recursively resolves its `import "relative.blk"` declarations.
pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    match fs::read_to_string(path) {
        Ok(text) => link(path, text),
        Err(e) => Err(LoadError {
            diagnostics: vec![Diagnostic::error(
                "E_IO_READ",
                format!("failed to read `{}`: {e}", path.display()),
                Span::default(),
            )
            .with_hint("Check the path; it is relative to the current directory")],
            sources: SourceMap::single(path.display().to_string(), ""),
        }),
    }
}

/// Links in-memory `source` as if it were stored at `path` (used to verify a patch before writing).
pub fn link(path: &Path, source: String) -> Result<Loaded, LoadError> {
    let mut linker = Linker::default();
    let root_key = canonical(path);
    match linker.add_file(path, root_key, source) {
        Ok(mut program) => {
            let mut items = std::mem::take(&mut linker.items);
            items.append(&mut program.items);
            program.items = items;
            program.files = linker.sources.files.iter().map(|f| f.path.clone()).collect();
            Ok(Loaded {
                program,
                sources: linker.sources,
            })
        }
        Err(diagnostics) => Err(LoadError {
            diagnostics,
            sources: linker.sources,
        }),
    }
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Default)]
struct Linker {
    sources: SourceMap,
    /// Canonical path -> `true` while the file's own imports are still being resolved.
    state: BTreeMap<PathBuf, bool>,
    items: Vec<Item>,
}

impl Linker {
    /// Parses one file, links its imports into `self.items`, and returns the file's own program.
    fn add_file(&mut self, path: &Path, key: PathBuf, text: String) -> Result<Program, Vec<Diagnostic>> {
        let file = self.sources.files.len() as u32;
        self.sources.files.push(SourceFile {
            path: path.display().to_string(),
            text: text.clone(),
        });
        self.state.insert(key.clone(), true);

        let mut program = parse_program_full(&text, file)?;
        strip_comments(&mut program);
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        for imp in &program.imports {
            self.add_import(dir, &imp.path, imp.span)?;
        }
        self.state.insert(key, false);
        Ok(program)
    }

    fn add_import(&mut self, dir: &Path, rel: &str, span: Span) -> Result<(), Vec<Diagnostic>> {
        let target = dir.join(rel);
        let key = canonical(&target);
        match self.state.get(&key) {
            Some(false) => return Ok(()),
            Some(true) => {
                return Err(vec![Diagnostic::error(
                    "E_CIRCULAR_IMPORT",
                    format!("circular import involving `{rel}`"),
                    span,
                )
                .with_hint("Move the shared blocks into a third file that both modules import")])
            }
            None => {}
        }
        let text = fs::read_to_string(&target).map_err(|e| {
            let hint = if rel.ends_with(".blk") {
                "Import paths are relative to the importing file".to_string()
            } else {
                format!("Import paths include the extension: `import \"{rel}.blk\"`")
            };
            vec![Diagnostic::error(
                "E_IMPORT_NOT_FOUND",
                format!("cannot read import `{rel}` ({}): {e}", target.display()),
                span,
            )
            .with_hint(hint)]
        })?;
        let program = self.add_file(&target, key, text)?;
        // A library exports its declarations; its `test` blocks and `main` stay private to it.
        self.items.extend(program.items.into_iter().filter(|item| {
            !matches!(item, Item::Test(_)) && !matches!(item, Item::Fn(f) if f.name == "main")
        }));
        Ok(())
    }
}
