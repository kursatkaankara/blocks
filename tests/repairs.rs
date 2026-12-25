//! Mistakes that programs written by language models typically contain, listed in `slips.txt`:
//! each is either repaired in the one sensible way or reported with advice.

mod common;

use std::path::Path;

use blocks_lang::agent::Module;
use blocks_lang::diag::Diagnostic;
use blocks_lang::fix::repair;
use blocks_lang::fmt::format_program;
use blocks_lang::parser::parse_program;

fn problems(text: &str) -> Vec<Diagnostic> {
    match Module::from_source(Path::new("test.blk"), text.to_string()) {
        Ok(_) => Vec::new(),
        Err(f) => f.diagnostics,
    }
}

#[test]
fn typical_slips_are_repaired_or_explained() {
    let list = include_str!("slips.txt");
    let (mut repaired, mut explained) = (0, 0);
    for case in list.split("\n### ").skip(1) {
        let (name, rest) = case.split_once('\n').unwrap();
        let (source, wanted) = rest.split_once("---").unwrap();
        let (code, wanted) = wanted.split_once('\n').unwrap_or((wanted, ""));
        assert!(!problems(source).is_empty(), "{name}: there is nothing to repair");
        let (text, fixes) = repair(source, &mut |t| problems(t));
        let left = problems(&text);
        if code.trim().is_empty() {
            assert!(left.is_empty(), "{name}: {:?}\n{text}", left[0]);
            let text = format_program(&parse_program(&text).unwrap());
            assert_eq!(text.trim(), wanted.trim(), "{name}");
            assert!(fixes.iter().all(|f| f.before != f.after), "{name}: {fixes:?}");
            repaired += 1;
        } else {
            assert_eq!(left.first().map(|d| d.code), Some(code.trim()), "{name}\n{text}");
            assert!(left.iter().all(|d| d.fix_hint.is_some()), "{name}: {left:?}");
            explained += 1;
        }
    }
    assert!(repaired >= 55 && explained >= 30, "{repaired} {explained}");
}
