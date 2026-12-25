# Blocks in one page

Blocks end with `end`. No semicolons, no braces, no classes, no exceptions, no null, no `x.method()`,
no tuples, no function values, no list comprehensions, no default parameters.
Comments: `# text`. One statement per line; a line may continue inside brackets, after an operator, or before `|>`.

## Declarations
```
module shop.pricing
import "money.blk"

const MAX_ITEMS: Int = 50

type Item
    name: Str
    price: Int
    invariant price >= 0        # holds for every Item, always
end

enum Shape
    Circle(radius: Float)
    Rect(w: Float, h: Float)
    Empty
end

fn total(items: List[Item], discount: Int) -> Int ! Str
    intent "Sum of prices minus a percentage discount"
    require discount >= 0 and discount <= 100 else "discount must be 0..100"
    ensure result >= 0 or len(items) > 0

    mut sum = 0
    for it in items
        sum += it.price
    end
    return ok sum * (100 - discount) / 100
end

fn last[T](xs: List[T]) -> T?       # works for every type
    get(xs, len(xs) - 1)            # the last expression is the result
end

test "total applies the discount"
    let items = [Item(name: "pen", price: 200)]
    assert_eq(total(items, 50), ok 100)
    assert_eq(total(items, 101), err "discount must be 0..100")
end

test "a full discount costs nothing" for items: List[Item]
    assert_eq(total(items, 100), ok 0)
end
```
Header order: signature, `uses` on the signature line, `intent`, `require`s, `ensure`s, body.
Types and enums start with an upper-case letter, functions with a lower-case one.
`T` in a generic function can only be compared with `==`, shown, stored, and passed on. Types themselves have no parameters.

## Types
`Int` (64-bit, overflow traps), `Float`, `Bool`, `Str`, `Unit`, `List[T]`, `Map[K, V]` (K is Str/Int/Bool, ordered), `T?`, `T ! E`.
No implicit conversions: `to_float(n)`, `to_int(x)`, `to_str(v)`. `Int / Int` truncates towards zero.

## Statements
```
let x = 1                      # immutable
mut xs: List[Int] = []         # mutable; annotate when the type cannot be inferred
xs[0] = 5                      # also: rec.field = v, grid[i][j] += 1
xs[len(xs) - 1]                # the last element; -1 is an error. Parts: slice(xs, from, to)
if a and not b ... elif c ... else ... end
while cond ... end             # `while true` + `break`
for i in 0..n ... end          # n excluded; 0..=n included
for x in xs ... end            # iterates over a snapshot
let _ = f()                    # results may not be ignored silently
assert cond else "message"
```
Names never shadow: a second `let x` in an inner scope is an error; use `x = ...` or a new name.

## Expressions
```
if cond then a else b
"total: ${sum}, first: ${xs[0]}"          # write \${ for a literal ${
point with (x: 1)                          # copy with changed fields
Item(name: "pen", price: 2)                # fields are always named
Shape.Circle(2.0)    Shape.Empty
[1, 2]    #{ "k": 1 }    some x    none    ok x    err e
risky()?                                   # returns the `err` / `none` to the caller
match shape
    case Shape.Circle(r) => 3.14 * r * r
    case Shape.Rect(w, h) => w * h
    case Shape.Empty => 0.0
end
```
`match` must be exhaustive. Patterns: `Enum.Variant(a, b)`, `some(p)`, `none`, `ok(p)`, `err(p)`, literals, a name, `_`.
They nest, `|` separates alternatives without names, and `if` adds a condition:
`case some(Token.Num(n)) if n > 0 => n`, `case some(Token.Op("+" | "-")) => 1`.

## Pipelines
`xs |> filter(|x| x > 0) |> map(|x| x * 2) |> fold(0, |acc, x| acc + x)`
Stages: `filter map fold any all find sort_by(|x| key)`, or any function: `v |> f(b)` is `f(v, b)`.
Lambdas are single expressions, exist only here, and cannot assign to outer variables.

## Mutation across calls
`fn add(inout xs: List[Int], v: Int)` is called as `add(inout xs, 1)`. The same variable may not appear in another argument of that call.
Arguments may be named, in declared order: `move(from: a, to: b)`. `move(to, from)` for `fn move(from, to)` is an error; name the arguments if the swap is meant.

## Effects
Functions are pure unless the header lists capabilities: `fn save(p: Str) -> Unit ! Str uses fs.write`.
Capabilities: `io fs.read fs.write env time rand net`. Callers must list what their callees use.
The entry point is `fn main()` or `fn main() -> Unit ! Str`, without parameters.

## Contracts
`require cond` must hold on entry; callers that break it are at fault. In a `T ! E` function, `require cond else e` returns `err e` instead.
`ensure cond` must hold on every normal or `ok` return; it may use `result` and `old(param)`.
`invariant cond` in a `type` must hold whenever a value is built or changed. Change dependent fields together: `r with (lo: 1, hi: 2)`.
Contracts are checked at run time and drive the generated inputs of `blocks verify`.

## Tests
A test never touches the real world: files, environment, arguments, input, and the clock are simulated and start out empty. So tests declare no capabilities.
```
test "greets everyone in the file"
    write_file("names.txt", "Ada\nBo\n")?      # `?` fails the test
    given_args(["names.txt"])                 # also: given_env, given_stdin, given_time
    main()
    assert_eq(printed(), "hi Ada\nhi Bo\n")
end
```
`test "..." for a: Int, xs: List[Str]` runs on 200 generated values; `require cond` lines below the header skip unsuitable ones. Use it for rules: round trips, symmetry, comparison with a simple version.

## The loop
1. `blocks map FILE --json` lists the blocks; `blocks inspect FILE fn:name --json` returns one block with its context and hash.
2. Write the change: complete blocks, together with their `test` blocks.
3. `blocks patch FILE --from - --json` applies them only if types, tests, and generated inputs all pass. New files: write them, then `blocks verify FILE --json`.
4. If `ok` is false, follow `next_action` and each `fix_hint`, then repeat step 3 until `ok` is true.
5. `W_UNPINNED` names a small change to the code that no test would notice, with an input that shows it. Decide from the task which result is right: if the code is, add the suggested test, else fix the code.
   Finish with `blocks verify FILE --strict --json`.

Slips such as `&&`, `xs.len()`, `None`, a missing `inout`, or `String` are repaired by `patch` (see `applied_fixes`) and by `blocks fix FILE`.
