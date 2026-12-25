# Blocks in one page

Blocks end with `end`. No semicolons, no braces, no classes, no exceptions, no null, no `x.method()`.
Comments: `# text`. One statement per line; a line may continue inside brackets, after an operator, or before `|>`.

## Declarations
```
module shop.pricing
import "money.blk"

const MAX_ITEMS: Int = 50

type Item
    name: Str
    price: Int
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

test "total applies the discount"
    let items = [Item(name: "pen", price: 200)]
    assert total(items, 50) == ok 100
    assert is_err(total(items, 101))
end
```
Header order: signature, `uses` on the signature line, `intent`, `require`s, `ensure`s, body.

## Types
`Int` (64-bit, overflow traps), `Float`, `Bool`, `Str`, `Unit`, `List[T]`, `Map[K, V]` (K is Str/Int/Bool, ordered), `T?`, `T ! E`.
No implicit conversions: `to_float(n)`, `to_int(x)`, `to_str(v)`. `Int / Int` truncates towards zero.

## Statements
```
let x = 1                      # immutable
mut xs: List[Int] = []         # mutable; annotate when the type cannot be inferred
xs[0] = 5                      # also: rec.field = v, grid[i][j] += 1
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
`match` must be exhaustive. Patterns: `Enum.Variant(a, b)`, `some x`, `none`, `ok x`, `err e`, literals, a name, `_`. Patterns do not nest.

## Pipelines
`xs |> filter(|x| x > 0) |> map(|x| x * 2) |> fold(0, |acc, x| acc + x)`
Stages: `filter map fold any all find sort_by(|x| key)`, or any function: `v |> f(b)` is `f(v, b)`.
Lambdas are single expressions, exist only here, and cannot assign to outer variables.

## Mutation across calls
`fn add(inout xs: List[Int], v: Int)` is called as `add(inout xs, 1)`. The same variable may not appear in another argument of that call.

## Effects
Functions are pure unless the header lists capabilities: `fn save(p: Str) -> Unit ! Str uses fs.write`.
Capabilities: `io fs.read fs.write env time rand net`. Callers must list what their callees use. `test` blocks may use `io`, `time`, and `rand` freely and declare the others: `test "loads" uses fs.read`.
The entry point is `fn main()` or `fn main() -> Unit ! Str`, without parameters.

## Contracts
`require cond` must hold on entry; callers that break it are at fault. In a `T ! E` function, `require cond else e` returns `err e` instead.
`ensure cond` must hold on every normal or `ok` return; it may use `result` and `old(param)`.
Contracts are checked at run time and drive the generated inputs of `blocks verify`.

## The loop
1. `blocks map FILE --json` lists the blocks; `blocks inspect FILE fn:name --json` returns one block with its context and hash.
2. Write the change: complete blocks, together with their `test` blocks.
3. `blocks patch FILE --from - --json` applies them only if types, tests, and generated inputs all pass. New files: write them, then `blocks verify FILE --json`.
4. If `ok` is false, follow `next_action` and each `fix_hint`, then repeat step 3. Stop when `ok` is true.
