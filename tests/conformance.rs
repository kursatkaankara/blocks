//! The VM and the native backend must agree on output, failures, and locations.

mod common;

use std::path::Path;

use blocks_lang::agent::Module;
use common::{run_checked, Native};

fn open(name: &str) -> Module {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs").join(name);
    match Module::open(&path) {
        Ok(m) => m,
        Err(f) => panic!("{name}: {}", f.diagnostics[0].format_human(&f.sources)),
    }
}

fn expected(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs").join(name);
    std::fs::read_to_string(path).unwrap()
}

fn check_output(program: &str, output: &str) {
    let m = open(program);
    let want = expected(output);
    let vm = run_checked(m.program(), &m.checked, &[]).unwrap();
    assert_eq!(vm, want, "VM output of {program}");
    let (code, native, stderr) = Native::build(m.program(), &m.checked).run(&[]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(native, want, "native output of {program}");
}

#[test]
fn values_and_builtins() {
    check_output("values.blk", "values.expected");
}

#[test]
fn control_flow_mutation_and_pipelines() {
    check_output("control.blk", "control.expected");
}

#[test]
fn generics_invariants_and_nested_patterns() {
    check_output("features.blk", "features.expected");
}

#[test]
fn every_trap_is_reported_identically() {
    let m = open("traps.blk");
    let native = Native::build(m.program(), &m.checked);
    let mut seen = 0;
    for line in expected("traps.expected").lines() {
        let (case, want) = line.split_once(' ').unwrap();
        let vm = run_checked(m.program(), &m.checked, &[case]).expect_err(case);
        assert_eq!(vm.lines().next().unwrap(), want, "VM trap for `{case}`");

        let (code, stdout, stderr) = native.run(&[case]);
        assert_eq!((code, stdout.as_str()), (1, "start\n"), "native trap for `{case}`");
        let (trap, message) = vm.split_once(": ").unwrap();
        assert!(stderr.starts_with(&format!("runtime error[{trap}] in fn:")), "{stderr}");
        assert!(stderr.trim_end().ends_with(message), "`{case}`: {stderr}\nexpected: {message}");
        seen += 1;
    }
    assert!(seen > 20);
}
