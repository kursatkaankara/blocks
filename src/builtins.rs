//! The single source of truth for every built-in function: the checker derives types,
//! capabilities and `inout` rules from these signatures, and `blocks guide` prints them.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::ast::{Capability, FnDecl, Item};
use crate::fmt::format_fn_signature;
use crate::parser::parse_program;

/// `group | signature | doc`. Signatures are ordinary Blocks headers; single upper-case letters are
/// type variables. Overloads of one name always differ in the type of their first parameter.
const TABLE: &str = "
effects | fn print(value: T) uses io | write a value without a newline
effects | fn println(value: T) uses io | write a value and a newline
effects | fn eprintln(value: T) uses io | write a value and a newline to stderr
effects | fn read_line() -> Str? uses io | next stdin line without its newline, `none` at end of input
effects | fn read_file(path: Str) -> Str ! Str uses fs.read | whole file as text
effects | fn file_exists(path: Str) -> Bool uses fs.read | does the path exist
effects | fn write_file(path: Str, text: Str) -> Unit ! Str uses fs.write | create or replace a file
effects | fn append_file(path: Str, text: Str) -> Unit ! Str uses fs.write | append to a file, creating it if needed
effects | fn env_get(name: Str) -> Str? uses env | environment variable
effects | fn args() -> List[Str] uses env | command-line arguments after `--`
effects | fn now_ms() -> Int uses time | wall-clock milliseconds since the Unix epoch
effects | fn now_ns() -> Int uses time | monotonic nanoseconds, for measuring durations
effects | fn rand_int(min: Int, max: Int) -> Int uses rand | random integer in `min..=max`
testing | fn assert_eq(actual: T, expected: T) | fail with both values shown unless they are equal
world | fn given_args(values: List[Str]) | what `args()` returns
world | fn given_env(name: Str, value: Str) | set an environment variable
world | fn given_stdin(text: Str) | what `read_line()` reads, line by line
world | fn given_time(ms: Int) | set the clock that `now_ms()` reads
world | fn printed() -> Str | everything printed since the test started or since the last `printed()`
math | fn abs(x: Int) -> Int | absolute value
math | fn abs(x: Float) -> Float | absolute value
math | fn min(a: Int, b: Int) -> Int | smaller value
math | fn min(a: Float, b: Float) -> Float | smaller value
math | fn max(a: Int, b: Int) -> Int | larger value
math | fn max(a: Float, b: Float) -> Float | larger value
math | fn clamp(x: Int, low: Int, high: Int) -> Int | limit `x` to `low..=high`
math | fn clamp(x: Float, low: Float, high: Float) -> Float | limit `x` to `low..=high`
math | fn pow(base: Int, exponent: Int) -> Int | integer power, exponent must be >= 0
math | fn pow(base: Float, exponent: Float) -> Float | floating-point power
math | fn sqrt(x: Float) -> Float | square root
math | fn floor(x: Float) -> Float | round down
math | fn ceil(x: Float) -> Float | round up
math | fn round(x: Float) -> Float | round to nearest, halves away from zero
convert | fn to_float(x: Int) -> Float | exact widening
convert | fn to_float(x: Float) -> Float | identity
convert | fn to_int(x: Float) -> Int | drop the fraction; traps outside the `Int` range
convert | fn to_int(x: Int) -> Int | identity
convert | fn to_int(x: Bool) -> Int | `true` is 1, `false` is 0
convert | fn to_str(value: T) -> Str | same text as `\"${value}\"`
convert | fn parse_int(text: Str) -> Int ! Str | parse a decimal integer, ignoring outer whitespace
convert | fn parse_float(text: Str) -> Float ! Str | parse a number, ignoring outer whitespace
text | fn len(text: Str) -> Int | number of characters
text | fn count(text: Str) -> Int | alias of `len`
text | fn is_empty(text: Str) -> Bool | has no characters
text | fn trim(text: Str) -> Str | strip outer whitespace
text | fn upper(text: Str) -> Str | upper-case
text | fn lower(text: Str) -> Str | lower-case
text | fn contains(text: Str, part: Str) -> Bool | substring test
text | fn starts_with(text: Str, prefix: Str) -> Bool | prefix test
text | fn ends_with(text: Str, suffix: Str) -> Bool | suffix test
text | fn index_of(text: Str, part: Str) -> Int? | character index of the first occurrence
text | fn replace(text: Str, from: Str, to: Str) -> Str | replace every occurrence
text | fn split(text: Str, separator: Str) -> List[Str] | split on a separator; \"\" splits into characters
text | fn lines(text: Str) -> List[Str] | split into lines
text | fn chars(text: Str) -> List[Str] | one-character strings
text | fn join(parts: List[Str], separator: Str) -> Str | concatenate with a separator
text | fn slice(text: Str, start: Int, stop: Int) -> Str | characters `start..stop`, clamped to the text
text | fn slice_str(text: Str, start: Int, stop: Int) -> Str | alias of `slice`
text | fn char_at(text: Str, index: Int) -> Str? | one character
text | fn char_code(ch: Str) -> Int? | Unicode code point of the first character
text | fn char_from(code: Int) -> Str? | character for a Unicode code point
list | fn len(list: List[T]) -> Int | number of elements
list | fn count(list: List[T]) -> Int | alias of `len`
list | fn is_empty(list: List[T]) -> Bool | has no elements
list | fn push(inout list: List[T], value: T) | append in place
list | fn pop(inout list: List[T]) -> T? | remove and return the last element
list | fn insert(inout list: List[T], index: Int, value: T) | insert before `index` in place
list | fn remove_at(inout list: List[T], index: Int) -> T | remove and return the element at `index`
list | fn get(list: List[T], index: Int) -> T? | element, or `none` when out of range (`list[i]` traps)
list | fn contains(list: List[T], value: T) -> Bool | membership test
list | fn index_of(list: List[T], value: T) -> Int? | index of the first equal element
list | fn slice(list: List[T], start: Int, stop: Int) -> List[T] | elements `start..stop`, clamped to the list
list | fn concat(a: List[T], b: List[T]) -> List[T] | new list with both
list | fn range(start: Int, stop: Int) -> List[Int] | `start..stop`, `stop` excluded
list | fn repeat(value: T, count: Int) -> List[T] | list of `count` copies
list | fn sum(list: List[Int]) -> Int | total
list | fn sum(list: List[Float]) -> Float | total
list | fn sort(list: List[Int]) -> List[Int] | new ascending list
list | fn sort(list: List[Float]) -> List[Float] | new ascending list
list | fn sort(list: List[Str]) -> List[Str] | new ascending list
list | fn sort(list: List[Bool]) -> List[Bool] | new list, `false` first
list | fn reverse(list: List[T]) -> List[T] | new reversed list
map | fn len(map: Map[K, V]) -> Int | number of entries
map | fn count(map: Map[K, V]) -> Int | alias of `len`
map | fn is_empty(map: Map[K, V]) -> Bool | has no entries
map | fn map_get(map: Map[K, V], key: K) -> V? | value for a key
map | fn map_has(map: Map[K, V], key: K) -> Bool | key test
map | fn map_set(inout map: Map[K, V], key: K, value: V) | insert or replace in place
map | fn map_remove(inout map: Map[K, V], key: K) -> V? | remove in place, returning the old value
map | fn map_keys(map: Map[K, V]) -> List[K] | keys in ascending order
map | fn map_values(map: Map[K, V]) -> List[V] | values in key order
option | fn is_some(value: T?) -> Bool | holds a value
option | fn is_none(value: T?) -> Bool | holds nothing
option | fn is_ok(value: T ! E) -> Bool | succeeded
option | fn is_err(value: T ! E) -> Bool | failed
option | fn unwrap_or(value: T?, fallback: T) -> T | value or fallback
option | fn unwrap_or(value: T ! E, fallback: T) -> T | ok value or fallback
";

pub struct Builtin {
    pub group: &'static str,
    pub decl: FnDecl,
    pub doc: &'static str,
}

impl Builtin {
    pub fn capability(&self) -> Option<Capability> {
        self.decl.capabilities.first().copied()
    }

    /// The header without type-checker noise, e.g. `fn push(inout list: List[T], value: T)`.
    pub fn signature(&self) -> String {
        format_fn_signature(&self.decl)
    }
}

/// Every built-in in table order (overloads are separate entries).
pub fn all() -> &'static [Builtin] {
    static ALL: OnceLock<Vec<Builtin>> = OnceLock::new();
    ALL.get_or_init(|| {
        TABLE
            .lines()
            .filter(|l| !l.is_empty())
            .map(|line| {
                let mut cols = line.splitn(3, " | ");
                let (group, sig, doc) = match (cols.next(), cols.next(), cols.next()) {
                    (Some(g), Some(s), Some(d)) => (g, s, d),
                    _ => unreachable!("malformed built-in table row: {line}"),
                };
                let decl = parse_program(&format!("{sig}\nend\n"))
                    .ok()
                    .and_then(|p| p.items.into_iter().next());
                match decl {
                    Some(Item::Fn(decl)) => Builtin { group, decl, doc },
                    _ => unreachable!("malformed built-in signature: {sig}"),
                }
            })
            .collect()
    })
}

/// All overloads of `name` (empty when it is not a built-in).
pub fn lookup(name: &str) -> &'static [&'static Builtin] {
    static INDEX: OnceLock<BTreeMap<&'static str, Vec<&'static Builtin>>> = OnceLock::new();
    INDEX
        .get_or_init(|| {
            let mut index: BTreeMap<&'static str, Vec<&'static Builtin>> = BTreeMap::new();
            for b in all() {
                index.entry(b.decl.name.as_str()).or_default().push(b);
            }
            index
        })
        .get(name)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub fn is_builtin(name: &str) -> bool {
    !lookup(name).is_empty()
}

/// `true` for type variables in signatures (`T`, `K`, `V`, `E`).
pub fn is_type_var(name: &str) -> bool {
    name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase()
}
