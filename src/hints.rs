//! Turns "unknown name" errors into the exact spelling the author most likely meant.

/// Names from other languages that agents reach for by habit.
const FN_IDIOMS: &[(&[&str], &str)] = &[
    (&["append", "add", "push_back"], "Append in place with `push(inout list, value)`"),
    (&["extend", "add_all"], "Use `concat(a, b)`, which returns a new list"),
    (&["length", "size", "strlen"], "Use `len(value)`"),
    (&["str", "string", "String", "toString", "to_string", "format", "sprintf", "repr"], "Use `to_str(value)` or an interpolated string `\"${value}\"`"),
    (&["int", "Int", "parseInt", "atoi"], "Use `to_int(x)` for a `Float`/`Bool`, or `parse_int(text)` (returns `Int ! Str`) for text"),
    (&["float", "Float", "parseFloat"], "Use `to_float(x)` for an `Int`, or `parse_float(text)` (returns `Float ! Str`) for text"),
    (&["printf", "puts", "echo", "log", "console_log"], "Use `println(value)` in a function that declares `uses io`"),
    (&["input", "readline", "read_input"], "Use `read_line()` (returns `Str?`) in a function that declares `uses io`"),
    (&["substring", "substr", "sub"], "Use `slice(text, start, end)`"),
    (&["indexOf", "find_index", "position"], "Use `index_of(value, part)`, which returns `Int?`"),
    (&["has_key", "contains_key", "has", "map_contains"], "Use `map_has(map, key)`"),
    (&["put", "map_put", "map_insert", "set"], "Use `map_set(inout map, key, value)`"),
    (&["delete", "del", "map_delete"], "Use `map_remove(inout map, key)` or `remove_at(inout list, index)`"),
    (&["remove"], "Use `remove_at(inout list, index)` or `map_remove(inout map, key)`"),
    (&["keys"], "Use `map_keys(map)`"),
    (&["values"], "Use `map_values(map)`"),
    (&["toUpperCase", "to_upper", "uppercase"], "Use `upper(text)`"),
    (&["toLowerCase", "to_lower", "lowercase"], "Use `lower(text)`"),
    (&["strip"], "Use `trim(text)`"),
    (&["sorted"], "Use `sort(list)`, or `list |> sort_by(|x| x.key)` for records"),
    (&["reversed"], "Use `reverse(list)`"),
    (&["filter", "map", "fold", "any", "all", "find", "sort_by", "reduce"], "Use a pipeline stage: `list |> filter(|x| x > 0)`, `|> map(|x| ...)`, `|> fold(init, |acc, x| ...)`, `|> any/all/find/sort_by(|x| ...)`"),
    (&["unwrap", "expect"], "Use `match`, `unwrap_or(value, fallback)`, or `?` in a function returning `T ! E` / `T?`"),
    (&["panic", "throw", "raise", "error", "fail"], "Return `err <value>` from a function typed `T ! E`; for programming errors use `require`, `ensure`, or `assert`"),
    (&["assert", "assertEquals", "assertEqual", "expect_eq"], "Write `assert <condition>` or `assert_eq(actual, expected)`"),
    (&["enumerate", "zip"], "Loop over indices: `for i in 0..len(list)` and read `list[i]`"),
    (&["ord", "charCodeAt"], "Use `char_code(ch)`, which returns `Int?`"),
    (&["chr", "fromCharCode"], "Use `char_from(code)`, which returns `Str?`"),
    (&["random", "randint", "rand"], "Use `rand_int(min, max)` in a function that declares `uses rand`"),
    (&["Ok", "Some", "Err"], "Constructors are lower-case keywords: `ok x`, `err e`, `some x`"),
];

const VAR_IDIOMS: &[(&[&str], &str)] = &[
    (&["null", "nil", "None", "undefined", "NULL"], "There is no null; use `none` with an optional type `T?`"),
    (&["True", "TRUE"], "Write `true`"),
    (&["False", "FALSE"], "Write `false`"),
    (&["self", "this"], "There are no methods; pass the record as an ordinary parameter"),
    (&["result"], "`result` is only available inside `ensure` clauses"),
];

const TYPE_IDIOMS: &[(&[&str], &str)] = &[
    (&["String", "string", "str", "Char", "char", "Text"], "Use `Str`"),
    (&["int", "Integer", "i64", "i32", "u32", "u64", "usize", "Long", "Number", "number"], "Use `Int` (64-bit signed)"),
    (&["float", "f64", "f32", "Double", "double"], "Use `Float` (64-bit)"),
    (&["bool", "Boolean", "boolean"], "Use `Bool`"),
    (&["void", "Void", "None", "Null", "null"], "Use `Unit`, or leave the return type out"),
    (&["Array", "Vec", "list", "Set", "Tuple", "Seq"], "Use `List[T]`"),
    (&["Dict", "dict", "HashMap", "Hash", "Object", "map"], "Use `Map[K, V]` with a `Str`, `Int`, or `Bool` key"),
    (&["Option", "Optional", "Maybe"], "Write optional types as `T?`"),
    (&["Result", "Either"], "Write fallible types as `T ! E`"),
    (&["Any", "any", "Object", "auto", "var"], "Every value has one concrete type; use an `enum` to combine several"),
];

/// Functions of other languages that differ only in their name.
const FN_RENAMES: &[(&[&str], &str)] = &[
    (&["length", "size", "strlen"], "len"),
    (&["str", "string", "String", "toString", "to_string", "repr"], "to_str"),
    (&["substring", "substr"], "slice"),
    (&["indexOf"], "index_of"),
    (&["has_key", "contains_key", "map_contains", "containsKey"], "map_has"),
    (&["map_put", "map_insert"], "map_set"),
    (&["map_delete"], "map_remove"),
    (&["keys"], "map_keys"),
    (&["values"], "map_values"),
    (&["toUpperCase", "to_upper", "uppercase", "to_uppercase"], "upper"),
    (&["toLowerCase", "to_lower", "lowercase", "to_lowercase"], "lower"),
    (&["strip"], "trim"),
    (&["startswith", "startsWith"], "starts_with"),
    (&["endswith", "endsWith"], "ends_with"),
    (&["includes"], "contains"),
    (&["isEmpty"], "is_empty"),
    (&["sorted"], "sort"),
    (&["reversed"], "reverse"),
    (&["puts", "echo"], "println"),
    (&["assertEquals", "assertEqual", "assert_equal", "assert_equals", "expect_eq"], "assert_eq"),
    (&["Some"], "some"),
    (&["Ok"], "ok"),
    (&["Err"], "err"),
];

const TYPE_RENAMES: &[(&[&str], &str)] = &[
    (&["String", "string", "str", "Text"], "Str"),
    (&["int", "Integer", "integer", "i64", "i32", "u32", "u64", "usize", "Long", "long"], "Int"),
    (&["float", "f64", "f32", "Double", "double"], "Float"),
    (&["bool", "Boolean", "boolean"], "Bool"),
    (&["void", "Void", "unit"], "Unit"),
];

const VAR_RENAMES: &[(&[&str], &str)] = &[
    (&["null", "nil", "None", "undefined", "NULL"], "none"),
    (&["True", "TRUE"], "true"),
    (&["False", "FALSE"], "false"),
];

fn renamed(table: &[(&[&str], &'static str)], name: &str) -> Option<&'static str> {
    table.iter().find(|(names, _)| names.contains(&name)).map(|(_, new)| *new)
}

pub fn renamed_fn(name: &str) -> Option<&'static str> {
    renamed(FN_RENAMES, name)
}

pub fn renamed_type(name: &str) -> Option<&'static str> {
    renamed(TYPE_RENAMES, name)
}

pub fn renamed_var(name: &str) -> Option<&'static str> {
    renamed(VAR_RENAMES, name)
}

/// The built-in that does what the method `name` does elsewhere, and whether it changes its first
/// argument.
pub fn method(name: &str) -> Option<(&'static str, bool)> {
    if matches!(name, "append" | "push_back" | "add") {
        return Some(("push", true));
    }
    let b = crate::builtins::lookup(renamed_fn(name).unwrap_or(name)).first()?;
    let first = b.decl.params.first()?;
    Some((b.decl.name.as_str(), first.is_inout))
}

/// The map built-in for a list built-in of the same meaning.
pub fn for_map(name: &str) -> Option<&'static str> {
    Some(match name {
        "get" => "map_get",
        "contains" => "map_has",
        "insert" => "map_set",
        "remove_at" => "map_remove",
        _ => return None,
    })
}

fn idiom(table: &[(&[&str], &'static str)], name: &str) -> Option<String> {
    table
        .iter()
        .find(|(names, _)| names.contains(&name))
        .map(|(_, hint)| hint.to_string())
}

pub fn unknown_fn<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    idiom(FN_IDIOMS, name).or_else(|| did_you_mean(name, known))
}

pub fn unknown_var<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    idiom(VAR_IDIOMS, name).or_else(|| did_you_mean(name, known))
}

pub fn unknown_type<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    idiom(TYPE_IDIOMS, name).or_else(|| did_you_mean(name, known))
}

pub fn did_you_mean<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    closest(name, known).map(|k| format!("Did you mean `{k}`?"))
}

/// Closest candidate by edit distance, if it is close enough to be a plausible typo.
pub fn closest<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let limit = match name.chars().count() {
        0..=2 => 1,
        3..=5 => 2,
        _ => 3,
    };
    known
        .filter(|k| *k != name)
        .map(|k| (edit_distance(name, k), k))
        .filter(|(d, k)| *d <= limit && *d < k.chars().count())
        .min_by_key(|(d, k)| (*d, k.len()))
        .map(|(_, k)| k)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = diag + usize::from(ca != cb);
            diag = row[j + 1];
            row[j + 1] = cost.min(row[j] + 1).min(diag + 1);
        }
    }
    row[b.len()]
}
