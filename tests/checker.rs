//! Every class of mistake must be rejected with its own code, and valid programs must pass.

mod common;

use blocks_lang::checker::check_program;
use blocks_lang::parser::parse_program;
use common::{codes, compile, run_vm};

/// `(expected codes in order, program)`
fn check_all(cases: &[(&[&str], &str)]) {
    for (want, src) in cases {
        assert_eq!(&codes(src), want, "in:\n{src}");
    }
}

#[test]
fn silent_failures_of_the_first_version_are_errors() {
    check_all(&[
        // `n // 2` used to become `n`.
        (&["E_AMBIGUOUS_COMMENT"], "fn half(n: Int) -> Int\n    return n // 2\nend"),
        (&["E_AMBIGUOUS_COMMENT"], "fn f(a: Int, b: Int) -> Int\n    return a --b\nend"),
        // Shadowing inside a loop used to lose every update.
        (
            &["E_SHADOW"],
            "fn total(xs: List[Int]) -> Int\n    mut t = 0\n    for x in xs\n        let t = t + x\n    end\n    return t\nend",
        ),
        // A bare variant name used to match everything.
        (
            &["E_PATTERN_BIND_VARIANT"],
            "enum C\n    Red\nend\nfn f(c: C) -> Int\n    match c\n        case Red => 1\n    end\nend",
        ),
        // Errors used to vanish when a result was ignored.
        (
            &["E_UNUSED_RESULT"],
            "fn save(x: Int) -> Unit ! Str\n    require x > 0 else \"neg\"\n    return ok ()\nend\nfn f()\n    save(1)\nend",
        ),
        (&["E_UNUSED_VALUE"], "fn f(xs: List[Int]) -> Int\n    sort(xs)\n    return 1\nend"),
        (&["E_TYPE_MISMATCH"], "fn f() -> Int?\n    return map_get(5, \"a\")\nend"),
        (&["E_INTERP_TRAILING"], "fn f(x: Int) -> Str\n    return \"${x junk}\"\nend"),
        (&["E_MAP_KEY_TYPE"], "fn f(m: Map[Float, Int]) -> Int\n    return len(m)\nend"),
        (&["E_MAIN_SIGNATURE"], "fn main(x: Int)\nend"),
        (&["E_CONST_CYCLE"], "const A: Int = B\nconst B: Int = A"),
        (&["E_RECURSIVE_TYPE"], "type A\n    b: A\nend"),
    ]);
}

#[test]
fn names_and_structure() {
    check_all(&[
        (&["E_UNDEFINED_VAR"], "fn f() -> Int\n    return x\nend"),
        (&["E_UNDEFINED_FN"], "fn f() -> Int\n    return g()\nend"),
        (&["E_DUPLICATE_FN"], "fn f()\nend\nfn f()\nend"),
        (&["E_DUPLICATE_TEST"], "test \"a\"\n    assert true\nend\ntest \"a\"\n    assert true\nend"),
        (&["E_SHADOW_BUILTIN"], "fn len(x: Int) -> Int\n    return x\nend"),
        (&["E_MISSING_RETURN"], "fn f(x: Int) -> Int\n    if x > 0\n        return 1\n    end\nend"),
        (&["E_UNREACHABLE_CODE"], "fn f() -> Int\n    return 1\n    return 2\nend"),
        (&["E_MISSING_END"], "fn f()\n    if true\nend\nfn g()\nend"),
        (&["E_EXTRA_END"], "fn f()\nend\nend"),
        (&["E_CMP_CHAIN"], "fn f(x: Int) -> Bool\n    return 0 < x < 5\nend"),
        (&["E_METHOD_CALL"], "fn f(xs: List[Int]) -> Int\n    return xs.len()\nend"),
        (&["E_PARSE_GENERIC"], "fn f(x: Option[Int])\nend"),
        (&["E_PARSE_TERNARY"], "fn f(x: Bool) -> Int\n    return x ? 1 : 2\nend"),
    ]);
}

#[test]
fn exclusivity_and_effects() {
    check_all(&[
        (&["E_ALIAS_INOUT"], "fn f()\n    mut xs = [1]\n    push(inout xs, len(xs))\nend"),
        (
            &["E_ALIAS_INOUT"],
            "fn bump(inout n: Int) -> Int\n    n += 1\n    return n\nend\nfn f() -> Int\n    mut a = 1\n    return a + bump(inout a)\nend",
        ),
        (&["E_LAMBDA_MUTATION"], "fn f(xs: List[Int]) -> List[Int?]\n    mut ys = xs\n    return xs |> map(|x| pop(inout ys))\nend"),
        (&["E_IMMUTABLE_INOUT"], "fn f()\n    let xs = [1]\n    push(inout xs, 2)\nend"),
        (&["E_IMPURE_CONTRACT"], "fn f(x: Int) -> Int uses time\n    require now_ms() > 0\n    return x\nend"),
        (&["E_OLD_CONTEXT"], "fn f(x: Int) -> Int\n    return old(x)\nend"),
        (&["E_CAPABILITY_MISSING"], "fn f()\n    println(1)\nend"),
    ]);
}

#[test]
fn mixed_operands_give_one_error_with_the_exact_fix() {
    let hint = |src: &str| {
        let ds = compile(src).unwrap_err();
        assert_eq!(ds.len(), 1, "{ds:?}");
        ds[0].fix_hint.clone().unwrap()
    };
    assert_eq!(hint("fn f(x: Int) -> Float\n    return x * 1.5\nend"), "Write `to_float(x) * 1.5`");
    assert_eq!(hint("fn f(x: Float) -> Float\n    return x / 2\nend"), "Write `x / 2.0`");
    assert!(hint("fn f(x: Int) -> Str\n    return \"n\" + x\nend").contains("\"n\" + to_str(x)"));
    assert!(hint("fn f(x: Int?) -> Int\n    return x + 1\nend").contains("unwrap_or(x, fallback)"));
}

#[test]
fn one_round_reports_the_problems_of_every_block() {
    let src = "fn a(x: Int) -> Bool\n    return x > 0 && x < 9 && x != 3\nend\n\nfn b(x: Int) -> Int\n    return (x\nend\n\nfn c() -> Int\n    return 1\nend\n";
    let ds = parse_program(src).unwrap_err();
    let got: Vec<_> = ds.iter().map(|d| (d.code, d.block_id.as_deref())).collect();
    assert_eq!(got[0], ("E_LEX_CHAR", Some("fn:a")));
    assert_eq!(got.len(), 2, "{ds:?}");
    assert_eq!(got[1].1, Some("fn:b"));
    assert!(ds[0].message.contains("1 more"));
}

#[test]
fn every_error_names_its_block_and_most_carry_a_fix() {
    let src = "fn f(p: Int) -> Str\n    let q = p\n    return q\nend";
    let ds = check_program(&parse_program(src).unwrap()).unwrap_err();
    assert_eq!(ds[0].block_id.as_deref(), Some("fn:f"));
    assert!(ds[0].fix_hint.as_deref().unwrap().contains("to_str"));
}

#[test]
fn inference_accepts_ordinary_code_without_annotations() {
    let out = run_vm(
        r#"
fn main() uses io
    mut xs = []
    push(inout xs, 1)
    mut m = #{}
    map_set(inout m, "k", xs)
    let first = none
    let picked = if len(xs) > 5 then first else some 2
    let nested = [[], [1]]
    println("${m} ${picked} ${nested} ${unwrap_or(pop(inout xs), 0)}")
end
"#,
    );
    assert_eq!(out.unwrap(), "#{\"k\": [1]} some(2) [[], [1]] 1\n");
    assert_eq!(codes("fn f() -> Int\n    let xs = []\n    return len(xs)\nend"), ["E_TYPE_ANNOTATION_NEEDED"]);
}

#[test]
fn matches_are_checked_through_nested_patterns() {
    let with = |arms: &str| {
        format!(
            "enum Tok\n    Num(n: Int)\n    Op(s: Str)\nend\nfn f(t: Tok?) -> Int\n    match t\n{arms}    end\nend"
        )
    };
    let missing = |arms: &str| {
        let errors = compile(&with(arms)).expect_err(arms);
        assert_eq!(errors[0].code, "E_NON_EXHAUSTIVE_MATCH", "{arms}");
        errors[0].message.clone()
    };
    compile(&with("        case some(Tok.Num(0 | 1)) => 1\n        case some(Tok.Num(n)) => n\n        case some(Tok.Op(_)) | none => 2\n")).unwrap();
    let m = missing("        case some(Tok.Num(n)) => n\n        case none => 2\n");
    assert!(m.contains("some(Tok.Op(s))"), "{m}");
    // A guard may fail, so its arm does not count.
    let m = missing("        case some(Tok.Num(n)) if n > 0 => n\n        case some(Tok.Op(_)) => 1\n        case none => 2\n");
    assert!(m.contains("some(Tok.Num(n))"), "{m}");
    check_all(&[
        (&["E_UNREACHABLE_ARM"], &with("        case none => 1\n        case some(_) => 2\n        case some(Tok.Num(3)) => 3\n")),
        (&["E_PATTERN_OR_BIND"], &with("        case some(Tok.Num(n)) | none => 1\n        case _ => 2\n")),
    ]);
}

#[test]
fn generic_functions_know_nothing_about_their_types() {
    compile("fn first[T](xs: List[T]) -> T?\n    get(xs, 0)\nend\nfn f() -> Int\n    unwrap_or(first([1]), 0) + len(unwrap_or(first([\"a\"]), \"\"))\nend").unwrap();
    check_all(&[
        (&["E_BIN_OP"], "fn f[T](a: T) -> T\n    a + a\nend"),
        (&["E_TYPE_PARAM"], "fn f[T](a: Int) -> List[T]\n    []\nend"),
        (&["E_TYPE_MISMATCH"], "fn same[T](a: T, b: T) -> Bool\n    a == b\nend\nfn f() -> Bool\n    same(1, \"a\")\nend"),
        (&["E_MAP_KEY_TYPE"], "fn ks[K, V](m: Map[K, V]) -> List[K]\n    map_keys(m)\nend\nfn f(m: Map[Float, Int]) -> Int\n    len(ks(m))\nend"),
    ]);
}

#[test]
fn arguments_in_the_wrong_order_are_noticed() {
    let area = "fn sub(width: Int, height: Int) -> Int\n    width - height\nend\n";
    let with = |body: &str| format!("{area}fn f(width: Int, height: Int) -> Int\n    {body}\nend");
    check_all(&[
        (&[], &with("sub(width, height)")),
        (&["E_SWAPPED_ARGS"], &with("sub(height, width)")),
        (&[], &with("sub(width: height, height: width)")),
        (&["E_NAMED_ARGS", "E_NAMED_ARGS"], &with("sub(height: height, width: width)")),
        (&["E_NAMED_ARGS"], &with("sub(width, depth: height)")),
    ]);
}

#[test]
fn the_simulated_world_belongs_to_tests() {
    check_all(&[
        (&["E_TEST_ONLY"], "fn f()\n    given_time(5)\nend"),
        (&["E_TEST_USES"], "test \"t\" uses io\n    println(1)\nend"),
        (&["E_TEST_REQUIRE"], "test \"t\"\n    require 1 > 0\n    assert true\nend"),
        (&["E_NAME_CASE"], "type point\n    x: Int\nend"),
    ]);
}
