# Blocks (`.blk`) Language Specification (v0.2)

`blocks guide` prints a shorter version of this document together with the signature of every built-in function.

## 1. Design Goals

1. **A mistake is never silent.** Whatever the compiler cannot prove harmless is an error with a fix, and whatever only shows up at run time stops with a precise report. Nothing is guessed.
2. **One way to write it.** There is one canonical format, one loop syntax per purpose, and no shadowing, overloading by users, implicit conversion, or hidden effects.
3. **Programs carry their specification.** `require`, `ensure`, and `test` sit next to the code, and the tools use them to look for counterexamples.
4. **Edits address blocks, not lines.** Every top-level item has a stable ID and a content hash, and a patch is applied completely or not at all.

## 2. Structure

A file consists of an optional `module` line, `import`s, and blocks. Each block has an ID:

| Block | ID |
| :--- | :--- |
| `const MAX: Int = 100` | `const:MAX` |
| `type Account ... end` | `type:Account` |
| `enum Status ... end` | `enum:Status` |
| `fn transfer(...) ... end` | `fn:transfer` |
| `test "moves money" ... end` | `test:moves money` |

- `import "currency.blk"` makes the blocks of another file visible. Paths are relative to the importing file. A file is loaded once, cycles are errors (`E_CIRCULAR_IMPORT`), and names must be unique across all loaded files.
- Statements end at the end of the line. A line continues inside brackets, after a binary operator, and before `|>`.
- Indentation has no meaning. When an `end` is missing, it is used to point at the block that was probably left open.
- `# text` is a comment. `// text` and `-- text` are accepted on lines of their own and formatted as `#`. After code they are rejected (`E_AMBIGUOUS_COMMENT`), because `n // 2` and `a --b` look like arithmetic.
- The semantic hash covers the meaning of a block and ignores comments and layout.

## 3. Types

| Type | Values | Native representation |
| :--- | :--- | :--- |
| `Int` | 64-bit signed integer; overflow traps | `i64` |
| `Float` | IEEE-754 double; shown with a decimal point (`1.0`) | `f64` |
| `Bool` | `true`, `false` | `bool` |
| `Str` | UTF-8 text; lengths and indices count characters | `String` |
| `Unit` | `()` | `()` |
| `List[T]` | `[a, b]` | `Vec<T>` |
| `Map[K, V]` | `#{ k: v }`, ordered by key; `K` is `Str`, `Int`, or `Bool` | `BTreeMap<K, V>` |
| `T?` | `some x`, `none` | `Option<T>` |
| `T ! E` | `ok x`, `err e` | `Result<T, E>` |

- Conversions are explicit: `to_float`, `to_int`, `to_str`, `parse_int`, `parse_float`.
- Types of locals are inferred. When nothing determines a type (`let xs = []` that is never filled), an annotation is required (`E_TYPE_ANNOTATION_NEEDED`).
- Types may be recursive through `T?`, `List`, `Map`, or an enum variant. A type that could never be built is an error (`E_RECURSIVE_TYPE`).
- `==` compares by value. `<` and the like work on `Int`, `Float`, and `Str`.

## 4. Variables and Mutation

- `let x = e` is immutable. `mut x = e` can be reassigned and changed in place: `x = e`, `x += e`, `x.field = e`, `xs[i] = e`, `grid[i][j] += e`.
- **Values, not references.** Assigning or passing a list, map, or struct never lets a later change of one be seen through the other.
- **No shadowing** (`E_SHADOW`). A name cannot be declared again while it is visible, and built-in functions cannot be redefined (`E_SHADOW_BUILTIN`).
- **`inout` parameters** change the caller's variable and are marked in the declaration and at the call: `push(inout xs, 3)`.
- **Exclusivity** (`E_ALIAS_INOUT`). A variable passed `inout` cannot be used anywhere else in the same expression, so evaluation order never matters.
- **Unused values are errors.** A discarded `T ! E` is `E_UNUSED_RESULT`, any other discarded value `E_UNUSED_VALUE`. `let _ = e` discards on purpose.

## 5. Control Flow

- `if` / `elif` / `else`, `while`, `for i in a..b` (`b` excluded) or `a..=b`, `for x in list`, `break`, `continue`, `return`.
- `for x in xs` walks over the list as it was when the loop started, even if the body changes `xs`.
- `if c then a else b` is an expression.
- `match` works on enums, options, results, `Int`, `Str`, and `Bool`, as a statement or a value. It must be exhaustive (`E_NON_EXHAUSTIVE_MATCH`). Patterns are `Enum.Variant(a, b)`, `some x`, `none`, `ok x`, `err e`, literals, a variable, and `_`; they do not nest. A variable named like a variant is an error (`E_PATTERN_BIND_VARIANT`), so `case Red` cannot match everything by accident.
- Every path of a function with a return type must return (`E_MISSING_RETURN`), and code that can never run is an error (`E_UNREACHABLE_CODE`).
- Comparisons do not chain: write `0 < x and x < 5` (`E_CMP_CHAIN`).
- `e?` unwraps `some` and `ok`; `none` and `err` return from the enclosing function, also from inside a pipeline.

## 6. Pipelines

`xs |> stage` works from left to right. The stages `filter`, `map`, `fold`, `any`, `all`, `find`, and `sort_by` take a lambda; any other function gets the value as its first argument, so `v |> f(b)` is `f(v, b)`. Lambdas are single expressions that exist only in these stages. They may read outer variables but not change them (`E_LAMBDA_MUTATION`).

## 7. Capabilities

Functions are pure and deterministic unless the header lists what they use. A caller needs every capability of its callees.

| Capability | Built-in functions |
| :--- | :--- |
| `io` | `print`, `println`, `eprintln`, `read_line` |
| `fs.read` | `read_file`, `file_exists` |
| `fs.write` | `write_file`, `append_file` |
| `env` | `env_get`, `args` |
| `time` | `now_ms`, `now_ns` |
| `rand` | `rand_int` |
| `net` | reserved |

`test` blocks may use `io`, `time`, and `rand` freely; files and the environment have to be declared: `test "loads" uses fs.read`. Contracts must be pure (`E_IMPURE_CONTRACT`). `blocks run app.blk --deny fs.write` also blocks a declared capability in the VM (`T_DENIED`).

The entry point is `fn main()` or `fn main() -> Unit ! Str`, without parameters. A returned `err` is printed and gives exit code 1.

## 8. Contracts

```blocks
type Account
    owner: Str
    cents: Int
end

fn withdraw(inout account: Account, amount: Int) -> Int ! Str
    intent "Take a positive amount without overdrawing the account"
    require amount > 0 else "amount must be positive"
    require amount <= account.cents else "insufficient funds"
    ensure account.cents == old(account.cents) - amount
    ensure result == account.cents or account.cents < 0

    account.cents -= amount
    return ok account.cents
end

test "withdraw changes the balance only on success"
    mut a = Account(owner: "Ada", cents: 100)
    assert_eq(withdraw(inout a, 30), ok 70)
    assert_eq(withdraw(inout a, 500), err "insufficient funds")
    assert_eq(a.cents, 70)
end
```

- `require c` must hold on entry; if not, the caller is at fault and the program traps (`T_REQUIRE`). In a `T ! E` function, `require c else e` returns `err e` instead.
- `ensure c` must hold on every normal return, or on every `ok` return of a `T ! E` function (`T_ENSURE`). It can use `result` and the parameters. `old(e)` is the value of `e` on entry.
- Contracts are checked by the VM and in native builds.

## 9. Traps

A trap stops the program, prints `runtime error[CODE] in fn:name at file:line:col`, and gives exit code 1. The VM adds the calls with their arguments that led there.

| Code | Cause |
| :--- | :--- |
| `T_OVERFLOW` | `Int` result outside 64 bits |
| `T_DIV_ZERO` | `Int` division or remainder by zero |
| `T_INDEX` | list index out of range |
| `T_RANGE`, `T_LIMIT` | invalid argument of a built-in function, or a result that would be unreasonably large |
| `T_REQUIRE`, `T_ENSURE`, `T_ASSERT` | broken contract or assertion |
| `T_FUEL` | a test ran for more than 50 million steps |
| `T_RECURSION` | more than 10,000 nested calls |
| `T_DENIED` | capability blocked with `--deny` |

`T_FUEL`, `T_RECURSION`, and `T_DENIED` exist only in the VM. A native program recurses until its 1 GiB stack is full, which aborts it.

## 10. Verification

`blocks verify` runs these stages and stops at the first that fails:

1. **check**: syntax and types. Errors of all blocks are reported in one round, each with its block ID and usually a `fix_hint`.
2. **test**: every `test` block of the file, with step and depth limits.
3. **fuzz**: every pure function of the file with 200 generated inputs that satisfy its `require`s. Inputs include edge cases and the literals found in the code, are the same in every run, and are shrunk to a small counterexample with a ready-made regression test. Traps and broken `ensure`s count as failures. Generated integers are small unless the code itself contains large ones, so `a + b` is not flagged; overflow near the 64-bit limit is caught when it happens. Functions whose `require`s are hardly ever satisfied are reported as inconclusive.
4. **strict** (with `--strict`): warnings such as `W_UNTESTED` and `W_UNCOVERED` fail too.

The report has one `next_action`. It says `ok` when no stage found a problem. That is strong evidence, not a proof: behaviour that no test or contract describes is not checked.

## 11. Patches

`blocks patch FILE [ID] --from SOURCE` replaces or inserts all blocks in the source in one step.

- The result is formatted and verified as above, including imports, before the file is replaced atomically. If anything fails, the file is not touched.
- With an ID, the source has to contain that block (`E_PATCH_ID_MISMATCH`); `--rename` allows a new name. `--expect-hash` rejects the patch if the block has changed since it was read (`E_PATCH_STALE`).
- Comments above a replaced block are kept unless the patch brings its own.
- Removed or weakened contracts and tests and new capabilities are reported as warnings.
