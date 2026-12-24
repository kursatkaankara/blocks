# Blocks (`.blk`) Language Specification (v0.1)

## 1. Design Philosophy

**Blocks** bridges three worlds that previously pulled in opposite directions:
1. **Python's Visual Readability**: Keyword-delimited blocks (`end`), clean left-to-right `|>` data pipelines, `and`/`or`/`not` boolean logic, and zero sigil noise (`<'a>`, `::<>`, `&mut`, semicolons, and nested braces are eliminated).
2. **Rust's Native Speed & Memory Safety**: Static bidirectional type checking, zero garbage collection, value semantics with compile-time exclusive `inout` borrowing, algebraic `enum` types with exhaustive `match`, `T?` optionals, `T ! E` results with `?` propagation, and compilation to optimized native machine code (`rustc -C opt-level=3`).
3. **AI-Agent Native Semantics**: Indentation-resilient grammar, addressable semantic blocks (`fn:name`, `type:Name`), content-invariant semantic hashes, first-class `intent` / `require` / `ensure` specifications, zero-ambient-authority capability security (`uses`), and transactional block-level patching (`blocks patch`).

---

## 2. Lexical & Structural Grammar

- **Comments**: `# Python style`, `-- Ada/SQL style`, and `// C/Rust style` single-line comments are all accepted (`#{` starts a `Map` literal).
- **Module & Imports**:
  ```blocks
  module domain.payments

  import "currency.blk"
  ```
- **Addressable Top-Level Blocks**:
  Every top-level item has a deterministic semantic ID:
  - `const MAX_LIMIT: Int = 100` -> `const:MAX_LIMIT`
  - `type Account ... end` -> `type:Account`
  - `enum Status ... end` -> `enum:Status`
  - `fn transfer(...) ... end` -> `fn:transfer`
  - `test "transfer_atomic" ... end` -> `test:transfer_atomic`

---

## 3. Type System

| Type Syntax | Description | Compiled Rust Representation |
| :--- | :--- | :--- |
| `Int` | 64-bit signed integer | `i64` |
| `Float` | 64-bit IEEE-754 float | `f64` |
| `Bool` | `true` or `false` | `bool` |
| `Str` | UTF-8 string with `"${expr}"` interpolation | `String` |
| `Unit` | Empty value `()` | `()` |
| `List[T]` | Growable contiguous array `[a, b]` | `Vec<T>` |
| `Map[K, V]` | Deterministic ordered map `#{k: v}` | `BTreeMap<K, V>` |
| `T?` | Optional value (`some v` or `none`) | `Option<T>` |
| `T ! E` | Fallible result (`ok v` or `err e`, `?`) | `Result<T, E>` |

No implicit numeric widening (`Int` -> `Float`) is performed; use `to_float(x)` and `to_int(x)` explicitly so generated code never hides precision loss.

---

## 4. Memory & Mutation Model: Law of Exclusivity (`let`, `mut`, `inout`)

Blocks achieves Rust's memory safety and zero-GC performance **without lifetime annotations**:

1. **Read-Only Borrow by Default**: Parameters `fn analyze(xs: List[Int])` pass compound types by immutable reference (`&Vec<i64>`) under the hood without copying, and statically forbid mutation.
2. **Explicit Local Mutability**: `let` bindings are immutable; `mut` bindings allow local reassignment, field mutation (`rec.field = v`), and index mutation (`xs[i] = v`).
3. **Explicit Call-Site `inout` & Anti-Aliasing**:
   - In-place mutation requires `inout` in **both** the declaration and the call site:
     ```blocks
     fn append_clamped(inout xs: List[Int], v: Int, hi: Int)
         push(inout xs, min(v, hi))
     end
     ```
   - **Compile-Time Exclusivity (`E_ALIAS_INOUT`)**: A variable passed as `inout` cannot appear in any other argument of the same function call (`foo(inout xs, len(xs))` is statically rejected with a concrete `fix_hint`).

---

## 5. Zero-Ambient-Authority Capabilities (`uses`)

All functions in Blocks are **pure and deterministic by default**. Side effects require explicit capabilities checked transitively across the call graph:

| Capability | Built-in Operations Enabled |
| :--- | :--- |
| `io` | `print(v)`, `println(v)`, `eprintln(v)` |
| `fs.read` | `read_file(path) -> Str ! Str`, `file_exists(path) -> Bool` |
| `fs.write` | `write_file(path, data) -> Unit ! Str`, `append_file(path, data) -> Unit ! Str` |
| `env` | `env_get(key) -> Str?`, `args() -> List[Str]` |
| `time` | `now_ms() -> Int`, `now_ns() -> Int` |
| `rand` | `rand_int(lo, hi) -> Int` |
| `net` | Reserved network capability gate |

Runtime sandboxing can further restrict declared capabilities via `blocks run app.blk --deny fs.write`.

---

## 6. Executable Specifications (`intent`, `require`, `ensure`, `test`)

```blocks
fn safe_withdraw(balance: Int, amount: Int) -> Int ! Str
    intent "Withdraw a positive amount without overdrawing the account"
    require amount > 0 else "amount must be positive"
    require amount <= balance else "insufficient funds"
    ensure result >= 0
    ensure result == balance - amount

    return ok balance - amount
end
```
- On `T ! E` functions, `require <cond> else <err_expr>` automatically returns `err(<err_expr>)` when `<cond>` is false.
- On every `ok` return path (or normal return path for infallible functions), `ensure <cond>` binds `result` and verifies the postcondition before returning to the caller.

---

## 7. Data Pipelines (`|>`)

Pipelines flatten deeply nested calls into token-linear left-to-right stages:
- `xs |> filter(|x| pred)`
- `xs |> map(|x| expr)`
- `xs |> fold(init, |acc, x| expr)`
- `xs |> any(|x| pred)` / `xs |> all(|x| pred)` / `xs |> find(|x| pred)`
- `val |> user_fn(extra_arg1, extra_arg2)` (desugars to `user_fn(val, extra_arg1, extra_arg2)`)
