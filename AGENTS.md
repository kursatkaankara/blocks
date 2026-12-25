# AGENTS.md: Working with the Blocks (`.blk`) Language

Run `blocks guide` once before writing `.blk` code. It prints the whole language and every built-in function on one page, always in step with the compiler you are using.

## The Loop

1. **Find the block.** `map` lists every block with its ID (`fn:name`, `type:Name`, `enum:Name`, `const:NAME`, `test:name`), signature, contracts, hash, and dependencies. `inspect` returns one block with the types and signatures it needs, its callers, and its tests.
   ```bash
   blocks map path/to/module.blk --json
   blocks inspect path/to/module.blk fn:target_name --json
   ```

2. **Write complete blocks**, the change together with its tests, and apply them as one patch.
   ```bash
   blocks patch path/to/module.blk --from /tmp/patch.blk --json      # `--from -` reads stdin
   ```
   The file changes only if types, exclusivity, capabilities, all tests, and 200 generated inputs per pure function pass. Otherwise it stays byte for byte the same.

3. **If `ok` is false**, do what `next_action` says. Every entry in `errors` has the block, the source line, and usually a `fix_hint` with the exact replacement. A counterexample from generated inputs comes with a ready-made `test` block. Repeat step 2 until `ok` is true.

4. **Before handing off**, everything has to be tested and free of warnings:
   ```bash
   blocks verify path/to/module.blk --strict --json
   blocks audit path/to/module.blk
   ```

For a new file, write it, then run `blocks verify FILE --json` and continue with step 3.

Useful `patch` options: `--expect-hash <hash>` (refuse if the block changed since you inspected it), `--dry-run`, `--delete`, `--rename`, `--strict`. Exit codes: 0 success, 1 problems in the program or patch, 2 wrong command line.

Do not get to `ok` by weakening the specification. `patch` reports `W_CONTRACT_REMOVED`, `W_TEST_REMOVED`, `W_TEST_WEAKENED`, and `W_CAPABILITY_ADDED`, and `--strict` rejects them. If the specification itself is wrong, say so to the human.

## Rules That Differ From Other Languages

- **Blocks close with `end`.** No semicolons, no braces, no methods (`len(xs)`, not `xs.len()`). Map literals are `#{ "k": v }`.
- **Comments are `# text`.** `//` is not integer division: `Int / Int` already truncates.
- **Logic is `and`, `or`, `not`.** `!` appears only in fallible types: `T ! E`.
- **`let` is immutable, `mut` is mutable, and names never shadow.** To update an outer variable write `x = ...`, not `let x = ...`.
- **`inout` is written at both ends**: `fn add(inout xs: List[Int])` and `add(inout xs)`. The same variable may not appear in another argument of that call.
- **Struct fields are named**: `User(id: 1, name: "Ada")`.
- **Functions are pure** unless the header lists capabilities: `uses io`, `fs.read`, `fs.write`, `env`, `time`, `rand`, `net`.
- **No null and no exceptions**: `T?` (`some x`, `none`), `T ! E` (`ok x`, `err e`), and postfix `?`. A result may not be ignored: handle it or write `let _ = ...`.
- **Patterns name the enum** (`case Color.Red`), do not nest, and must cover every case.
- **`Int` overflow, division by zero, and bad indices stop the program** with an exact location. Use `get(xs, i)` when an index may be missing.
- **Contracts are real checks.** `require` is the caller's duty, `ensure` the function's; `ensure` can use `result` and `old(param)`. If a generated input breaks a function that is right for sensible inputs, state the assumption as a `require`.
