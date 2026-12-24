use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{Item, Program};
use crate::diag::Diagnostic;
use crate::parser::parse_program;
use crate::span::Span;

/// Loads a `.blk` entry file and recursively resolves any `import "relative.blk"` declarations.
pub fn load_program_from_path(path: &Path) -> Result<(Program, String), Vec<Diagnostic>> {
    let source = fs::read_to_string(path).map_err(|e| {
        vec![Diagnostic::error(
            "E_IO_READ",
            format!("failed to read `{}`: {e}", path.display()),
            Span::default(),
        )]
    })?;

    let root_prog = parse_program(&source)?;
    if root_prog.imports.is_empty() {
        return Ok((root_prog, source));
    }

    let canonical_root = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut visited = BTreeSet::new();
    let mut active_stack = BTreeSet::new();
    visited.insert(canonical_root.clone());
    active_stack.insert(canonical_root);

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut imported_items = Vec::new();

    for imp in &root_prog.imports {
        load_imported_recursive(
            base_dir,
            &imp.path,
            imp.span,
            &mut visited,
            &mut active_stack,
            &mut imported_items,
        )?;
    }

    imported_items.extend(root_prog.items);
    Ok((
        Program {
            module_name: root_prog.module_name,
            imports: Vec::new(),
            items: imported_items,
        },
        source,
    ))
}

fn load_imported_recursive(
    base_dir: &Path,
    rel_path: &str,
    import_span: Span,
    visited: &mut BTreeSet<PathBuf>,
    active_stack: &mut BTreeSet<PathBuf>,
    out_items: &mut Vec<Item>,
) -> Result<(), Vec<Diagnostic>> {
    let target = base_dir.join(rel_path);
    let canonical = fs::canonicalize(&target).map_err(|e| {
        vec![Diagnostic::error(
            "E_IMPORT_NOT_FOUND",
            format!("cannot resolve import `{rel_path}` ({}): {e}", target.display()),
            import_span,
        )]
    })?;

    if active_stack.contains(&canonical) {
        return Err(vec![Diagnostic::error(
            "E_CIRCULAR_IMPORT",
            format!("circular import detected involving `{rel_path}`"),
            import_span,
        )]);
    }
    if visited.contains(&canonical) {
        return Ok(());
    }

    visited.insert(canonical.clone());
    active_stack.insert(canonical.clone());

    let src = fs::read_to_string(&canonical).map_err(|e| {
        vec![Diagnostic::error(
            "E_IO_READ",
            format!("failed to read imported module `{rel_path}`: {e}"),
            import_span,
        )]
    })?;
    let sub_prog = parse_program(&src)?;
    let sub_dir = canonical.parent().unwrap_or_else(|| Path::new("."));

    for sub_imp in &sub_prog.imports {
        load_imported_recursive(
            sub_dir,
            &sub_imp.path,
            sub_imp.span,
            visited,
            active_stack,
            out_items,
        )?;
    }

    // Export declarations from library module (skipping library's standalone `test` blocks and `fn main`)
    for item in sub_prog.items {
        match &item {
            Item::Test(_) => {}
            Item::Fn(f) if f.name == "main" => {}
            _ => out_items.push(item),
        }
    }

    active_stack.remove(&canonical);
    Ok(())
}
