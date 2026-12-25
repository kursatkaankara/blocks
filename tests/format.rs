//! `fmt` must never change meaning, lose a comment, or disagree with itself.

mod common;

use std::path::Path;

use blocks_lang::fmt::{format_program, semantic_hash_item};
use blocks_lang::parser::parse_program_full;
use common::run_vm;

fn fmt(src: &str) -> String {
    match parse_program_full(src, 0) {
        Ok(p) => format_program(&p),
        Err(ds) => panic!("{}: {}\nin:\n{src}", ds[0].code, ds[0].message),
    }
}

#[test]
fn formatting_all_shipped_programs_is_stable_and_keeps_hashes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for dir in ["examples", "examples/modular", "tests/programs"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().map_or(true, |e| e != "blk") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let once = fmt(&src);
            assert_eq!(fmt(&once), once, "{}", path.display());
            let hashes = |s: &str| -> Vec<String> {
                parse_program_full(s, 0).unwrap().items.iter().map(semantic_hash_item).collect()
            };
            assert_eq!(hashes(&src), hashes(&once), "{}", path.display());
            assert_eq!(src.matches('#').count(), once.matches('#').count(), "{}", path.display());
            seen += 1;
        }
    }
    assert!(seen >= 8);
}

#[test]
fn formatting_preserves_meaning() {
    let src = r#"
fn f(a: Int, b: Int, c: Int) -> Int
    return a * (b / c) - (a - (b - c)) + -(a + b) % (c + 1)
end
fn g(c: Bool, d: Bool) -> Str
    let n = (if c then 1 else 2) + 10
    return "${n} ${not (c and d) or (c == d)} ${(not c) == d} \${n} \"q\" \\ \t|"
end
fn h(x: Int?) -> Int
    return unwrap_or(x, 0) + ([1, 2, 3] |> map(|v| v * 2) |> sum()) * 2
end
fn main() uses io
    println(f(3, 5, 2))
    println(g(true, false) + g(false, false))
    println(h(some (1 + 2)))
end
"#;
    let formatted = fmt(src);
    assert_eq!(run_vm(src).unwrap(), run_vm(&formatted).unwrap(), "{formatted}");
    assert_eq!(fmt(&formatted), formatted);
}

#[test]
fn comments_survive_in_place() {
    let src = r#"# file header
module m

# about LIMIT
const LIMIT: Int = 3 # trailing

# about the type
type P
    # about x
    x: Int
    y: Int # about y
end

fn f(p: P) -> Int
    # before require
    require p.x > 0
    # first
    let a = p.x # why

    if a > LIMIT
        # inside if
        return 1
    end
    # last
    return a
end
# the end
"#;
    let out = fmt(src);
    for c in [
        "# file header", "# about LIMIT", "# trailing", "# about the type", "# about x", "# about y",
        "# before require", "# first", "# why", "# inside if", "# last", "# the end",
    ] {
        assert_eq!(out.matches(c).count(), 1, "{c} in:\n{out}");
    }
    assert!(out.find("# first").unwrap() < out.find("let a").unwrap());
    assert_eq!(fmt(&out), out);
}

#[test]
fn canonical_text_stays_as_it_is() {
    let src = r#"type Range
    intent "From lo to hi"
    lo: Int
    hi: Int
    invariant lo <= hi  # never empty
end

fn move_all[T](inout from: List[T], to: List[T], limit: Int) -> List[T] uses io, rand
    require limit > 0
    require limit < 9 else "too many"
    ensure len(result) >= 0

    let _ = 1 |> max(b: 2)
    move_all(from: inout from, to: to, limit: 1)
end

fn kind(x: Range? ! Str, n: Int) -> Int
    match x
        case ok(some(_)) if n > 0 and n < 5 => 1
        case ok(none) | err("a" | "b") => 2
        case ok(some(r)) =>
            let w = r.hi - r.lo
            w
        case err(_) => -1
    end
end

test "rule" for r: Range, xs: List[Int]
    require r.lo > 0 and len(xs) > 1

    assert r.hi > 0
end
"#;
    assert_eq!(fmt(src), src);
}
