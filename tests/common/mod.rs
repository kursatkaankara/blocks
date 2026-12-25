#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use blocks_lang::agent::Module;
use blocks_lang::ast::Program;
use blocks_lang::checker::{check_program, CheckedProgram};
use blocks_lang::codegen_rust::compile_native_binary;
use blocks_lang::interp::{on_big_stack, Interpreter, VmConfig};
use blocks_lang::parser::parse_program;

pub fn compile(src: &str) -> Result<(Program, CheckedProgram), Vec<blocks_lang::diag::Diagnostic>> {
    let prog = parse_program(src)?;
    let checked = check_program(&prog)?;
    Ok((prog, checked))
}

/// Runs `main` in the VM: its output, or `CODE: message` of the first problem.
pub fn run_vm(src: &str) -> Result<String, String> {
    let (prog, checked) = compile(src).map_err(|ds| format!("{}: {}", ds[0].code, ds[0].message))?;
    run_checked(&prog, &checked, &[])
}

pub fn run_checked(prog: &Program, checked: &CheckedProgram, args: &[&str]) -> Result<String, String> {
    let cli_args = args.iter().map(|a| a.to_string()).collect();
    on_big_stack(|| {
        let config = VmConfig {
            cli_args,
            ..VmConfig::sandboxed()
        };
        let mut vm = Interpreter::new(prog, checked, config);
        vm.run_main().map_err(|t| format!("{}: {}", t.code, t.message))?;
        Ok(std::mem::take(&mut vm.output))
    })
}

/// Every error code reported for `src`, in order.
pub fn codes(src: &str) -> Vec<&'static str> {
    match compile(src) {
        Ok(_) => Vec::new(),
        Err(ds) => ds.iter().map(|d| d.code).collect(),
    }
}

pub fn temp_path(name: &str) -> PathBuf {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("blocks_test_{}_{n}_{name}", std::process::id()))
}

/// A native binary that is deleted when the test ends.
pub struct Native(PathBuf);

impl Native {
    pub fn build(prog: &Program, checked: &CheckedProgram) -> Native {
        let bin = temp_path("bin");
        compile_native_binary(prog, checked, &bin, 0).expect("native build");
        Native(bin)
    }

    /// `(exit code, stdout, stderr)`
    pub fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(&self.0).args(args).output().expect("run native binary");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn module(src: &str) -> Module {
    match Module::from_source(Path::new("test.blk"), src.to_string()) {
        Ok(m) => m,
        Err(f) => {
            let text: Vec<String> = f.diagnostics.iter().map(|d| d.format_human(&f.sources)).collect();
            panic!("expected a valid module:\n{}", text.join("\n"))
        }
    }
}
