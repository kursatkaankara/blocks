//! The edit loop: verify, fuzz, and transactional patches.

mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use blocks_lang::agent::inspect;
use blocks_lang::diag::Severity;
use blocks_lang::fuzz::{fuzz_program, FuzzOutcome, FuzzStatus};
use blocks_lang::patch::{plan, PatchOutcome, PatchRequest};
use blocks_lang::verify::{verify_module, Report, VerifyOptions};
use common::{module, temp_path};

fn verify(src: &str, strict: bool) -> Report {
    verify_module(&module(src), VerifyOptions { fuzz: true, strict }, &|_| true, Vec::new())
}

fn fuzz(src: &str) -> Vec<FuzzOutcome> {
    let m = module(src);
    fuzz_program(m.program(), &m.checked, &|_| true)
}

fn failing_call(src: &str) -> (String, &'static str) {
    match &fuzz(src)[0].status {
        FuzzStatus::Failed(ce) => (ce.call.clone(), ce.trap.code),
        other => panic!("expected a counterexample, got {other:?}"),
    }
}

fn patch(src: &str, req: PatchRequest) -> PatchOutcome {
    plan(Path::new("m.blk"), src, &req, VerifyOptions::default())
}

fn codes(r: &Report, severity: Severity) -> Vec<&'static str> {
    r.diagnostics.iter().filter(|d| d.severity == severity).map(|d| d.code).collect()
}

// ---- Generated inputs ----

#[test]
fn fuzzing_finds_and_minimizes_missing_edge_cases() {
    let average = "fn average(xs: List[Int]) -> Int\n    return sum(xs) / len(xs)\nend";
    assert_eq!(failing_call(average), ("average([])".into(), "T_DIV_ZERO"));

    let last = "fn last(xs: List[Int]) -> Int\n    return xs[len(xs) - 1]\nend";
    assert_eq!(failing_call(last), ("last([])".into(), "T_INDEX"));

    let magnitude = "fn magnitude(n: Int) -> Int\n    ensure result >= 0\n    return n\nend";
    assert_eq!(failing_call(magnitude), ("magnitude(-1)".into(), "T_ENSURE"));

    // Literals in the code are tried on purpose: a blind generator would never hit 4711.
    let magic = "fn magic(n: Int) -> Int\n    if n == 4711\n        return 1 / (n - n)\n    end\n    return n\nend";
    assert_eq!(failing_call(magic), ("magic(4711)".into(), "T_DIV_ZERO"));

    let endless = "fn fact(n: Int) -> Int\n    if n == 0\n        return 1\n    end\n    return n * fact(n - 1)\nend";
    assert_eq!(failing_call(endless).1, "T_RECURSION");
}

#[test]
fn fuzzing_respects_require_and_builds_structured_values() {
    let src = r#"
enum Tree
    Leaf
    Node(left: Tree, value: Int, right: Tree)
end
type Entry
    key: Str
    tree: Tree
    notes: Map[Str, List[Int]]
end
fn depth(t: Tree) -> Int
    ensure result >= 0
    match t
        case Tree.Leaf => 0
        case Tree.Node(l, _, r) => 1 + max(depth(l), depth(r))
    end
end
fn touch(inout e: Entry, factor: Int) -> Int
    require factor != 0
    e.key += "!"
    return depth(e.tree) / factor
end
fn dot(a: List[Int], b: List[Int]) -> Int
    require len(a) == len(b)
    mut total = 0
    for i in 0..len(a)
        total += a[i] * b[i]
    end
    return total
end
"#;
    for o in fuzz(src) {
        assert!(matches!(o.status, FuzzStatus::Passed), "{o:?}");
        assert_eq!(o.cases, 200, "{o:?}");
    }
}

#[test]
fn counterexamples_reproduce_as_tests() {
    let src = "type Acc\n    total: Int\nend\n\nfn drain(inout a: Acc, by: List[Int])\n    ensure a.total >= 0\n\n    a.total -= sum(by)\nend\n";
    let FuzzStatus::Failed(ce) = &fuzz(src)[0].status else { panic!() };
    let r = verify(&format!("{src}\n{}", ce.regression_test), false);
    assert_eq!(r.stage, "test", "{}", r.to_human());
    assert_eq!(codes(&r, Severity::Error), [ce.trap.code]);
}

#[test]
fn runaway_code_is_stopped() {
    let r = verify("fn spin(n: Int) -> Int\n    mut i = 0\n    while i < 10\n        if n > 0\n            continue\n        end\n        i += 1\n    end\n    return i\nend\n\ntest \"spins\"\n    assert_eq(spin(1), 10)\nend\n", false);
    assert_eq!(codes(&r, Severity::Error), ["T_FUEL"]);

    let r = verify("fn down(n: Int) -> Int\n    return down(n - 1)\nend\n\ntest \"recursion\"\n    assert_eq(down(1), 0)\nend\n\ntest \"other tests still run\"\n    assert true\nend\n", false);
    assert_eq!(codes(&r, Severity::Error), ["T_RECURSION"]);
    assert!(r.tests[1].passed);
}

// ---- Verify ----

const BANK: &str = r#"module bank

# Money is counted in cents.
fn fee(amount: Int) -> Int
    require amount >= 0
    ensure result >= 0

    if amount > 1000
        return 10
    end
    return 1
end

# Checked withdrawal.
fn withdraw(balance: Int, amount: Int) -> Int ! Str
    require amount > 0 else "non-positive"
    require amount + fee(amount) <= balance else "overdraft"
    ensure result >= 0

    return ok balance - amount - fee(amount)
end

test "withdraw rules"
    assert_eq(withdraw(100, 30), ok 69)
    assert_eq(withdraw(50, 80), err "overdraft")
end
"#;

#[test]
fn verify_reports_coverage_and_strict_mode_enforces_it() {
    let r = verify(BANK, false);
    assert!(r.ok, "{}", r.to_human());
    assert_eq!(codes(&r, Severity::Warning), ["W_UNCOVERED"]);
    assert_eq!(r.coverage[0].uncovered_lines, [9]);

    let r = verify(BANK, true);
    assert_eq!((r.ok, r.stage), (false, "strict"));

    let complete = BANK.replace("ok 69)\n", "ok 69)\n    assert_eq(withdraw(3000, 2000), ok 990)\n");
    let r = verify(&complete, true);
    assert!(r.ok, "{}", r.to_human());
}

#[test]
fn failures_name_the_block_the_inputs_and_the_next_step() {
    let r = verify(&BANK.replace("ok balance - amount - fee(amount)", "ok balance - amount"), false);
    assert_eq!(r.stage, "test");
    let d = &r.diagnostics[0];
    assert!(d.message.contains("actual:   ok(70)") && d.message.contains("expected: ok(69)"), "{}", d.message);
    assert!(r.next_action.contains("test:withdraw rules"), "{}", r.next_action);

    let r = verify("fn half(n: Int) -> Int\n    ensure result * 2 == n\n\n    return n / 2\nend\n", false);
    assert_eq!(r.stage, "fuzz");
    assert!(r.next_action.contains("`half(1)`") || r.next_action.contains("`half(-1)`"), "{}", r.next_action);
    assert!(r.diagnostics[0].fix_hint.as_deref().unwrap().contains("test \"half regression: ensure\""));
}

// ---- Patch ----

#[test]
fn a_patch_replaces_blocks_and_keeps_everything_else() {
    let snippet = "fn fee(amount: Int) -> Int\n    require amount >= 0\n    ensure result >= 0\n\n    return amount / 100\nend\n\ntest \"fee is one percent\"\n    assert_eq(fee(250), 2)\nend\n\ntest \"withdraw rules\"\n    assert_eq(withdraw(100, 30), ok 70)\n    assert_eq(withdraw(50, 80), err \"overdraft\")\nend\n";
    let p = patch(BANK, PatchRequest { target: Some("fee"), snippet: Some(snippet), ..Default::default() });
    assert!(p.report.ok, "{}", p.report.to_human());
    let got: Vec<_> = p.changes.iter().map(|c| (c.id.as_str(), c.action)).collect();
    assert_eq!(got, [("fn:fee", "replaced"), ("test:fee is one percent", "inserted"), ("test:withdraw rules", "replaced")]);
    let new = p.new_source.unwrap();
    assert!(new.contains("# Money is counted in cents.\nfn fee") && new.contains("# Checked withdrawal."), "{new}");
    assert!(new.contains("module bank"));
}

#[test]
fn a_rejected_patch_changes_nothing_and_explains_why() {
    let cases: &[(PatchRequest, &str)] = &[
        (PatchRequest { target: Some("fn:fee"), snippet: Some("fn fees(a: Int) -> Int\n    return a\nend"), ..Default::default() }, "E_PATCH_ID_MISMATCH"),
        (PatchRequest { target: Some("fn:fee"), snippet: Some("fn fee(amount: Int) -> Int\n    return amoun\nend"), ..Default::default() }, "E_UNDEFINED_VAR"),
        (PatchRequest { target: Some("fn:fee"), snippet: Some("fn fee(amount: Int) -> Int\n    return (\nend"), ..Default::default() }, "E_PARSE_EXPR"),
        (PatchRequest { target: Some("fn:fee"), snippet: Some("fn fee(amount: Int) -> Int\n    return 100 / (amount - 30)\nend"), ..Default::default() }, "T_DIV_ZERO"),
        (PatchRequest { target: Some("fn:fee"), expect_hash: Some("0000000000000000"), ..Default::default() }, "E_PATCH_STALE"),
        (PatchRequest { target: Some("fn:fee"), ..Default::default() }, "E_UNDEFINED_FN"),
        (PatchRequest { target: Some("fn:nope"), ..Default::default() }, "E_PATCH_NOT_FOUND"),
        (PatchRequest { snippet: Some("# nothing"), ..Default::default() }, "E_PATCH_EMPTY"),
        (PatchRequest { snippet: Some("const A: Int = 1\nconst A: Int = 2"), ..Default::default() }, "E_PATCH_DUPLICATE"),
    ];
    for (req, want) in cases {
        let p = patch(BANK, req.clone());
        assert!(!p.report.ok && p.new_source.is_none(), "{want}");
        assert_eq!(codes(&p.report, Severity::Error)[0], *want, "{}", p.report.to_human());
    }
}

#[test]
fn a_patch_cannot_quietly_lower_the_bar() {
    let weaker = "fn fee(amount: Int) -> Int uses io\n    return 1\nend";
    let p = patch(BANK, PatchRequest { snippet: Some(weaker), ..Default::default() });
    assert!(!p.report.ok); // `withdraw` is pure, so it may not call an effectful `fee`
    let weaker = "fn fee(amount: Int) -> Int\n    require amount >= 0\n\n    return 1\nend\n\ntest \"withdraw rules\"\n    assert is_ok(withdraw(100, 30))\nend";
    let p = patch(BANK, PatchRequest { snippet: Some(weaker), ..Default::default() });
    assert!(p.report.ok, "{}", p.report.to_human());
    assert_eq!(codes(&p.report, Severity::Warning)[..2], ["W_CONTRACT_REMOVED", "W_TEST_WEAKENED"]);
}

#[test]
fn renaming_needs_the_flag_and_updates_in_place() {
    let snippet = "fn cost(amount: Int) -> Int\n    return amount\nend";
    let src = "fn price(amount: Int) -> Int\n    return amount\nend\n\nfn after() -> Int\n    return 1\nend\n";
    let req = PatchRequest { target: Some("fn:price"), snippet: Some(snippet), rename: true, ..Default::default() };
    let new = patch(src, req).new_source.unwrap();
    assert!(new.starts_with("fn cost") && !new.contains("price"), "{new}");
}

#[test]
fn inspect_gives_contracts_types_and_callers() {
    let m = module(BANK);
    let s = inspect(&m, "fn:withdraw").unwrap();
    assert_eq!(s.upstream[0].0, "fn:fee");
    assert!(s.upstream[0].1.contains("require amount >= 0"));
    assert!(s.source.starts_with("# Checked withdrawal."));
    let s = inspect(&m, "fee").unwrap();
    assert_eq!(s.callers, ["fn:withdraw"]);
    assert_eq!(s.indirect_tests, ["test:withdraw rules"]);
    assert!(inspect(&m, "fn:withdrow").unwrap_err().contains("Did you mean `fn:withdraw`"));
}

// ---- Command line ----

fn blocks(args: &[&str], stdin: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_blocks"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_command_line_patches_files_atomically() {
    let dir = temp_path("cli");
    std::fs::create_dir(&dir).unwrap();
    let lib = dir.join("money.blk");
    let app = dir.join("app.blk");
    std::fs::write(&lib, "fn cents(euros: Int) -> Int\n    require euros >= 0 and euros < 1000000\n\n    return euros * 100\nend\n").unwrap();
    std::fs::write(&app, "import \"money.blk\"\n\nfn price() -> Int\n    return cents(3)\nend\n\ntest \"price\"\n    assert_eq(price(), 300)\nend\n").unwrap();
    let file = app.to_str().unwrap();
    let before = std::fs::read_to_string(&app).unwrap();

    // Patching a module with imports used to fail with "undefined function".
    let bad = blocks(&["patch", file, "fn:price", "--from", "-", "--json"], "fn price() -> Int\n    return cents(4)\nend\n");
    let text = String::from_utf8_lossy(&bad.stdout).into_owned();
    assert_eq!(bad.status.code(), Some(1), "{text}");
    assert!(text.contains("\"rolled_back\": true") && text.contains("\"stage\": \"test\""), "{text}");
    assert_eq!(std::fs::read_to_string(&app).unwrap(), before);

    let good = "fn price() -> Int\n    return cents(4)\nend\n\ntest \"price\"\n    assert_eq(price(), 400)\nend\n";
    let dry = blocks(&["patch", file, "--from", "-", "--dry-run"], good);
    assert_eq!(dry.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&app).unwrap(), before);

    let done = blocks(&["patch", file, "--from", "-", "--json"], good);
    assert_eq!(done.status.code(), Some(0), "{}", String::from_utf8_lossy(&done.stdout));
    assert!(std::fs::read_to_string(&app).unwrap().contains("cents(4)"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temporary file is left behind");

    assert_eq!(blocks(&["verify", file, "--strict"], "").status.code(), Some(0));
    assert_eq!(blocks(&["verify", file, "--bogus"], "").status.code(), Some(2));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_guide_is_complete_and_its_examples_compile() {
    let guide = String::from_utf8(blocks(&["guide"], "").stdout).unwrap();
    for b in blocks_lang::builtins::all() {
        assert!(guide.contains(&b.signature()), "{}", b.signature());
    }
    let declarations = guide.split("```").nth(1).unwrap().replace("import \"money.blk\"\n", "");
    let r = verify(&declarations, false);
    assert!(r.ok, "{}", r.to_human());
}

#[test]
fn the_documentation_examples_verify() {
    let mut seen = 0;
    for name in ["README.md", "docs/SPEC.md"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
        let text = std::fs::read_to_string(path).unwrap();
        for part in text.split("```blocks\n").skip(1) {
            let r = verify(part.split("```").next().unwrap(), true);
            assert!(r.ok, "{name}: {}", r.to_human());
            seen += 1;
        }
    }
    assert!(seen >= 2);
}
