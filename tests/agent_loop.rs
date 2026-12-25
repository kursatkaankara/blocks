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
    assert_eq!(codes(&r, Severity::Warning), ["W_UNCOVERED", "W_UNPINNED"]);
    assert_eq!(r.coverage[0].uncovered_lines, [9]);

    let r = verify(BANK, true);
    assert_eq!((r.ok, r.stage), (false, "strict"));

    // Every line runs now, but nobody says what happens at the limit of 1000.
    let covered = BANK.replace("ok 69)\n", "ok 69)\n    assert_eq(withdraw(3000, 2000), ok 990)\n");
    let r = verify(&covered, true);
    assert_eq!(codes(&r, Severity::Warning), ["W_UNPINNED"], "{}", r.to_human());
    assert!(r.diagnostics[0].message.contains("fee(1000)"), "{}", r.diagnostics[0].message);

    // The suggested tests settle it.
    let hint = r.diagnostics[0].fix_hint.clone().unwrap();
    let tests = &hint[hint.find("test \"").unwrap()..];
    let r = verify(&format!("{covered}\n{tests}\n"), true);
    assert!(r.ok, "{}", r.to_human());
}

#[test]
fn unnoticed_changes_come_with_a_witness() {
    let src = "fn grade(points: Int) -> Str\n    if points >= 50\n        return \"pass\"\n    end\n    \"fail\"\nend\n\ntest \"grade\"\n    assert_eq(grade(80), \"pass\")\n    assert_eq(grade(10), \"fail\")\nend\n";
    let r = verify(src, false);
    assert!(r.ok);
    let m = &r.diagnostics[0].message;
    assert!(m.contains("`>=` to `>`: `grade(50)` then returns \"fail\" instead of \"pass\""), "{m}");

    // An `ensure` or a property test that decides the case is as good as an example.
    let ensured = src.replace("-> Str\n", "-> Str\n    ensure (result == \"pass\") == (points >= 50)\n\n");
    assert!(verify(&ensured, true).ok, "{}", verify(&ensured, true).to_human());
    let property = format!("{src}\ntest \"limit\" for n: Int\n    assert (grade(n) == \"pass\") == (n > 49)\nend\n");
    assert!(verify(&property, true).ok, "{}", verify(&property, true).to_human());
}

#[test]
fn properties_are_tried_and_shrunk() {
    let src = "fn join_all(xs: List[Str]) -> Str\n    join(xs, \",\")\nend\n\ntest \"round trip\" for xs: List[Str]\n    assert_eq(split(join_all(xs), \",\"), xs)\nend\n";
    let r = verify(src, false);
    assert_eq!(r.stage, "test");
    // The smallest list that does not survive is the empty one.
    assert!(r.diagnostics[0].message.contains("for `xs = []`"), "{}", r.diagnostics[0].message);

    let r = verify("test \"never\" for n: Int\n    require n * 2 == 7\n    assert false\nend\n", false);
    assert_eq!(codes(&r, Severity::Error), ["T_NO_INPUT"]);
}

#[test]
fn invariants_hold_everywhere() {
    let range = "type Range\n    lo: Int\n    hi: Int\n\n    invariant lo <= hi\nend\n\n";
    // Generated ranges satisfy it, so nothing else has to be required.
    let good = format!("{range}fn width(r: Range) -> Int\n    ensure result >= 0\n\n    r.hi - r.lo\nend\n");
    let r = verify(&good, false);
    assert!(r.ok && r.fuzz[0].cases == 200, "{}", r.to_human());
    for body in [
        "Range(lo: a, hi: b)",
        "mut r = Range(lo: a, hi: a)\n    r.hi = b\n    r",
        "Range(lo: a, hi: a) with (hi: b)",
        "mut rs = [Range(lo: a, hi: a)]\n    rs[0].hi = b\n    rs[0]",
    ] {
        let r = verify(&format!("{range}fn make(a: Int, b: Int) -> Range\n    {body}\nend\n"), false);
        assert_eq!(codes(&r, Severity::Error), ["T_INVARIANT"], "{body}");
    }
}

#[test]
fn effects_are_tried_in_a_simulated_world() {
    let src = "fn first_line(path: Str) -> Str ! Str uses fs.read\n    ok lines(read_file(path)?)[0]\nend\n\ntest \"first line\"\n    write_file(\"/etc/notes.txt\", \"a\\nb\")?\n    assert_eq(first_line(\"/etc/notes.txt\"), ok \"a\")\nend\n";
    let r = verify(src, false);
    assert!(!Path::new("/etc/notes.txt").exists());
    assert_eq!(r.stage, "fuzz", "{}", r.to_human());
    let hint = r.diagnostics[0].fix_hint.clone().unwrap();
    assert!(hint.starts_with("Handle this case in `fn:first_line`: files"), "{hint}");
    assert!(hint.contains("write_file("), "the test recreates the file: {hint}");
    // The suggested test fails for the same reason.
    let test = &hint[hint.find("test \"").unwrap()..];
    let r = verify(&format!("{src}\n{test}\n"), false);
    assert_eq!((r.stage, r.diagnostics[0].code), ("test", "T_INDEX"), "{}", r.to_human());
}

const SLIPS: &str = "def total(prices: List<int>, name: string) -> string:
    let sum = 0;
    for p in prices:
        if (p > 0 && !(p === 3)) {
            sum += p;
        }
    end
    let xs: List[Int] = []
    xs.append(sum)
    push(xs, prices.length())
    return f\"{name}: \" + sum + ' ' + len(xs)
end
";

#[test]
fn mechanical_mistakes_are_repaired() {
    let expected = "fn total(prices: List[Int], name: Str) -> Str
    mut sum = 0
    for p in prices
        if p > 0 and not (p == 3)
            sum += p
        end
    end
    mut xs: List[Int] = []
    push(inout xs, sum)
    push(inout xs, len(prices))
    return \"${name}: \" + to_str(sum) + \" \" + to_str(len(xs))
end
";
    let o = patch("module m\n", PatchRequest { snippet: Some(SLIPS), ..Default::default() });
    assert!(o.report.ok, "{}", o.report.to_human());
    assert_eq!(o.new_source.unwrap(), format!("module m\n\n{expected}"));
    let codes: Vec<&str> = o.fixes.iter().map(|f| f.code).collect();
    assert!(codes.contains(&"E_METHOD_CALL") && codes.contains(&"E_MISSING_INOUT"), "{codes:?}");
    assert!(o.fixes.iter().all(|f| f.before != f.after), "{:?}", o.fixes);
}

#[test]
fn decisions_are_left_to_the_author() {
    for (src, code) in [
        ("fn f(n: Int) -> Int\n    return n // 2\nend\n", "E_AMBIGUOUS_COMMENT"),
        ("fn f(n: Int)\n    println(n)\nend\n", "E_CAPABILITY_MISSING"),
        ("fn f(a: Int, b: Int) -> Float\n    return a / b\nend\n", "E_TYPE_MISMATCH"),
        ("fn f(total: Int) -> Int\n    return totl\nend\n", "E_UNDEFINED_VAR"),
        ("fn f(n: Int) -> Int\n    n += 1\n    return n\nend\n", "E_IMMUTABLE_ASSIGN"),
        ("fn g() -> Int ! Str\n    ok 1\nend\nfn f()\n    g()\nend\n", "E_UNUSED_RESULT"),
    ] {
        let o = patch("", PatchRequest { snippet: Some(src), ..Default::default() });
        assert_eq!(codes(&o.report, Severity::Error), [code], "{src}");
        assert!(o.fixes.is_empty() && o.new_source.is_none());
    }
}

#[test]
fn repairs_stay_inside_the_patch() {
    let src = "fn add(xs: List[Int], n: Int) -> Int\n    len(xs) + n\nend\n\nfn use_it(n: Int) -> Int\n    mut xs: List[Int] = [n]\n    add(xs, 1)\nend\n";
    let code = "fn add(inout xs: List[Int], n: Int) -> Int\n    xs.push(n)\n    xs.len()\nend\n";
    let o = patch(src, PatchRequest { snippet: Some(code), ..Default::default() });
    // The caller is not part of the patch: it is reported, not rewritten.
    assert_eq!(codes(&o.report, Severity::Error), ["E_MISSING_INOUT"]);
    assert_eq!(o.report.diagnostics[0].block_id.as_deref(), Some("fn:use_it"));
    assert_eq!(o.fixes.len(), 2);
}

#[test]
fn the_file_command_and_the_tool_server_work() {
    let path = temp_path("fix.blk");
    let file = path.to_str().unwrap();
    std::fs::write(&path, SLIPS).unwrap();
    let r = blocks(&["verify", file, "--json"], "");
    assert!(String::from_utf8_lossy(&r.stdout).contains("Run `blocks fix "));
    assert_eq!(blocks(&["fix", file, "--dry-run"], "").status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SLIPS);
    assert_eq!(blocks(&["fix", file], "").status.code(), Some(0));
    assert_eq!(blocks(&["fmt", file, "--check"], "").status.code(), Some(0));

    let call = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"patch\",\"arguments\":{{\"file\":\"{file}\",\"code\":\"fn one() -> Int\\n    1\\nend\"}}}}}}\n"
    );
    let r = blocks(&["mcp"], &call);
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(text.contains("\\\"applied\\\": true") && text.contains("\"isError\": false"), "{text}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("fn one()"));
    std::fs::remove_file(&path).unwrap();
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

    let src = "type Range\n    lo: Int\n    hi: Int\n    invariant lo <= hi\nend\n\nfn width(r: Range) -> Int\n    r.hi - r.lo\nend\n\ntest \"never negative\" for r: Range\n    assert width(r) >= 0\nend\n";
    let weaker = "type Range\n    lo: Int\n    hi: Int\nend\n\ntest \"never negative\" for r: Range\n    require r.lo <= r.hi\n\n    assert width(r) >= 0\nend\n";
    let p = patch(src, PatchRequest { snippet: Some(weaker), ..Default::default() });
    assert!(p.report.ok, "{}", p.report.to_human());
    let warnings = codes(&p.report, Severity::Warning);
    assert!(warnings.starts_with(&["W_CONTRACT_REMOVED", "W_TEST_WEAKENED"]), "{warnings:?}");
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
fn editors_can_work_on_unsaved_text() {
    let dir = temp_path("unsaved");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("lib.blk"), "fn one() -> Int\n    return 1\nend\n").unwrap();
    let path = dir.join("yeni ş.blk");
    let file = path.to_str().unwrap();
    let text = "import \"lib.blk\"\n\nfn f() -> Bool\n  return one()==1 && true\nend\n";
    let fixed = "import \"lib.blk\"\n\nfn f() -> Bool\n    return one() == 1 and true\nend\n";

    let bad = blocks(&["check", file, "--stdin", "--json"], text);
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("\"line\": 4"));
    assert_eq!(blocks(&["check", file, "--stdin"], fixed).status.code(), Some(0));

    let plain = blocks(&["fix", file, "--stdin"], text);
    assert_eq!(String::from_utf8_lossy(&plain.stdout), fixed);
    let json = blocks(&["fix", file, "--stdin", "--json"], text);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"text\": \"import \\\"lib.blk\\\"\\n"));
    assert_eq!(blocks(&["fmt", file, "--stdin"], fixed).stdout, fixed.as_bytes());

    // On disk nothing changes.
    assert_eq!(blocks(&["fmt", file, "--stdin", "--write"], fixed).status.code(), Some(2));
    assert!(!path.exists());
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
