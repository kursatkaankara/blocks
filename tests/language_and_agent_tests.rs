use std::env;
use std::fs;
use std::process::Command;

use blocks_lang::agent::{
    apply_transactional_patch, audit_program, build_semantic_map_human, inspect_block_slice,
    PatchFailure,
};
use blocks_lang::checker::check_program;
use blocks_lang::codegen_rust::compile_native_binary;
use blocks_lang::fmt::{format_program, semantic_hash_item};
use blocks_lang::interp::{Interpreter, VmConfig};
use blocks_lang::parser::parse_program;

fn run_vm(src: &str) -> Result<String, String> {
    let prog = parse_program(src).map_err(|ds| ds[0].message.clone())?;
    check_program(&prog).map_err(|ds| format!("{}: {}", ds[0].code, ds[0].message))?;
    let mut vm = Interpreter::new(
        &prog,
        VmConfig {
            capture_output: true,
            ..VmConfig::default()
        },
    )?;
    vm.run_main()?;
    Ok(vm.stdout_buf)
}

fn expect_check_error(src: &str, expected_code: &str) {
    let prog = parse_program(src).expect("expected valid syntax");
    match check_program(&prog) {
        Ok(_) => panic!("expected error `{expected_code}`, but program type-checked cleanly"),
        Err(diags) => {
            assert!(
                diags.iter().any(|d| d.code == expected_code),
                "expected diagnostic `{expected_code}`, got: {:?}",
                diags.iter().map(|d| (d.code, &d.message)).collect::<Vec<_>>()
            );
            assert!(
                diags.iter().any(|d| d.fix_hint.is_some()),
                "expected AI fix_hint on diagnostic `{expected_code}`"
            );
        }
    }
}

#[test]
fn test_python_clean_pipelines_contracts_and_results() {
    let src = r#"
module test.core

fn safe_div(a: Int, b: Int) -> Int ! Str
    require b != 0 else "div_zero"
    return ok a / b
end

fn compute_score(xs: List[Int], divisor: Int) -> Int ! Str
    ensure result >= 0
    let filtered = xs
        |> filter(|x| x > 0)
        |> map(|x| x * x)
        |> sum()
    let q = safe_div(filtered, divisor)?
    return ok q
end

fn main() uses io
    let r1 = compute_score([-2, 3, 4], 5)
    let r2 = compute_score([1, 2], 0)
    println("${r1} | ${r2}")
end
"#;
    let out = run_vm(src).unwrap();
    assert_eq!(out.trim(), "ok(5) | err(\"div_zero\")");
}

#[test]
fn test_safety_rejects_immutable_mutation_and_inout_aliasing() {
    // 1. Mutating an immutable `let` variable is rejected
    expect_check_error(
        r#"
fn bad()
    let x = 10
    x = 20
end
"#,
        "E_IMMUTABLE_ASSIGN",
    );

    // 2. Calling an `inout` parameter without `inout` keyword at call site is rejected
    expect_check_error(
        r#"
fn bump(inout n: Int)
    n += 1
end
fn bad()
    mut v = 1
    bump(v)
end
"#,
        "E_MISSING_INOUT",
    );

    // 3. Aliasing an `inout` variable with another argument in the same call is rejected
    expect_check_error(
        r#"
fn add_into(inout dst: List[Int], count: Int)
    push(inout dst, count)
end
fn bad()
    mut xs = [1, 2, 3]
    add_into(inout xs, len(xs))
end
"#,
        "E_ALIAS_INOUT",
    );
}

#[test]
fn test_zero_ambient_authority_capability_enforcement() {
    // Pure function attempting I/O directly
    expect_check_error(
        r#"
fn sneaky_pure(x: Int) -> Int
    println("exfiltrating ${x}")
    return x
end
"#,
        "E_CAPABILITY_MISSING",
    );

    // Transitive capability violation: pure function calling `uses time` helper
    expect_check_error(
        r#"
fn stamped() -> Int uses time
    return now_ms()
end
fn pure_caller() -> Int
    return stamped()
end
"#,
        "E_CAPABILITY_MISSING",
    );
}

#[test]
fn test_exhaustive_match_verification() {
    expect_check_error(
        r#"
enum Signal
    Green
    Yellow
    Red
end

fn label(s: Signal) -> Str
    match s
        case Signal.Green => "go"
        case Signal.Red => "stop"
    end
end
"#,
        "E_NON_EXHAUSTIVE_MATCH",
    );
}

#[test]
fn test_ensure_postcondition_catches_logic_bug_at_runtime() {
    let buggy = r#"
fn abs_buggy(n: Int) -> Int
    ensure result >= 0
    return n
end
fn main() uses io
    println("${abs_buggy(-7)}")
end
"#;
    let err = run_vm(buggy).expect_err("expected ensure postcondition trap");
    assert!(err.contains("contract violation [ensure]"), "got: {err}");
}

#[test]
fn test_vm_and_native_rustc_backend_produce_identical_output() {
    let src = r#"
module test.parity

type Counter
    label: Str
    value: Int
end

enum Op
    Add(n: Int)
    Reset
end

fn apply_op(inout c: Counter, op: Op)
    match op
        case Op.Add(n) => c.value += n
        case Op.Reset => c.value = 0
    end
end

fn main() uses io
    mut c = Counter(label: "alpha", value: 10)
    apply_op(inout c, Op.Add(25))
    let upgraded = c with (label: "beta")
    let nums = [1, 2, 3, 4, 5, 6]
        |> filter(|n| n % 2 == 0)
        |> map(|n| n * 10)
    mut m: Map[Str, Int] = #{"a": 1}
    map_set(inout m, "b", upgraded.value)
    println("${upgraded.label}:${upgraded.value} nums=${nums} map=${m}")
end
"#;

    let vm_out = run_vm(src).expect("VM run succeeded");

    let prog = parse_program(src).unwrap();
    let checked = check_program(&prog).unwrap();
    let bin_path = env::temp_dir().join(format!("blocks_parity_test_{}", std::process::id()));
    compile_native_binary(&prog, &checked, &bin_path, 2).expect("native compilation succeeded");
    let native_exec = Command::new(&bin_path).output().expect("run native binary");
    let _ = fs::remove_file(&bin_path);
    assert!(native_exec.status.success());
    let native_out = String::from_utf8_lossy(&native_exec.stdout).to_string();

    assert_eq!(vm_out, native_out);
}

#[test]
fn test_semantic_hash_invariance_and_transactional_agent_patch() {
    let v1 = r#"
module bank

# Python-style comment
fn withdraw(balance: Int, amount: Int) -> Int ! Str
    intent "Safe account withdrawal"
    require amount > 0 else "non-positive"
    require amount <= balance else "overdraft"
    ensure result >= 0
    return ok balance - amount
end

test "withdraw_rules"
    assert_eq(withdraw(100, 30), ok 70)
    assert_eq(withdraw(50, 80), err "overdraft")
end
"#;

    let v1_reformatted_comments = r#"
module bank
// C/Rust-style comment with completely different spacing
fn   withdraw( balance: Int , amount: Int ) -> Int ! Str
  intent "Safe account withdrawal"
  require amount > 0 else "non-positive"
  require amount <= balance else "overdraft"
  ensure result >= 0
  return ok (balance - amount)
end
"#;

    let p1 = parse_program(v1).unwrap();
    let p2 = parse_program(v1_reformatted_comments).unwrap();
    assert_eq!(
        semantic_hash_item(&p1.items[0]),
        semantic_hash_item(&p2.items[0]),
        "semantic block hash must ignore comments and whitespace noise"
    );

    let checked = check_program(&p1).unwrap();
    let map_text = build_semantic_map_human("bank.blk", v1, &p1, &checked);
    assert!(map_text.contains("[fn:withdraw"));
    let slice = inspect_block_slice(&p1, &checked, "fn:withdraw").unwrap();
    assert_eq!(slice.covering_tests.len(), 1);
    let audit = audit_program(&p1);
    assert_eq!(audit.pure_fns, vec!["fn:withdraw".to_string()]);

    // 1. Bad AI patch (breaks overdraft logic -> fails `test:withdraw_rules`) MUST roll back!
    let bad_patch = r#"
fn withdraw(balance: Int, amount: Int) -> Int ! Str
    return ok (balance - amount)
end
"#;
    match apply_transactional_patch(v1, "fn:withdraw", Some(bad_patch)) {
        Err(PatchFailure::TestFailures(fails)) => {
            assert!(fails.iter().any(|f| !f.passed && f.name == "withdraw_rules"));
        }
        _ => panic!("expected transactional patch rollback due to failing inline test"),
    }

    // 2. Valid AI patch (adds fee=1 or keeps valid behavior + updates cleanly) commits & formats!
    let good_new_block = r#"
fn deposit(balance: Int, amount: Int) -> Int ! Str
    intent "Safe account deposit"
    require amount > 0 else "non-positive"
    ensure result > balance
    return ok balance + amount
end
"#;
    let committed = apply_transactional_patch(v1, "fn:deposit", Some(good_new_block))
        .expect("valid block insertion should commit");
    assert_eq!(committed.action, "inserted");
    assert_eq!(committed.tests.len(), 1);
    let reparsed = parse_program(&committed.formatted_program).unwrap();
    assert_eq!(format_program(&reparsed), committed.formatted_program);
}
