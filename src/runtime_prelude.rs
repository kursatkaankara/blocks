// ---- Blocks runtime (mirrors the VM's semantics exactly) ----

type __Loc = &'static str;

#[cold]
#[inline(never)]
fn __trap(code: &str, loc: __Loc, msg: String) -> ! {
    let _ = std::io::stdout().flush();
    eprintln!("runtime error[{code}] in {loc}: {msg}");
    std::process::exit(1)
}

#[cold]
#[inline(never)]
fn __overflow(op: &str, a: i64, b: i64, loc: __Loc) -> ! {
    __trap("T_OVERFLOW", loc, format!("integer overflow: {a} {op} {b} does not fit in `Int`"))
}

#[cold]
#[inline(never)]
fn __div_zero(op: &str, a: i64, loc: __Loc) -> ! {
    __trap("T_DIV_ZERO", loc, format!("division by zero: {a} {op} 0"))
}

#[cold]
#[inline(never)]
fn __index(i: i64, len: usize, loc: __Loc) -> ! {
    __trap("T_INDEX", loc, format!("index out of bounds: index {i}, list length {len}"))
}

#[inline(always)]
fn __add(a: i64, b: i64, loc: __Loc) -> i64 {
    match a.checked_add(b) { Some(v) => v, None => __overflow("+", a, b, loc) }
}
#[inline(always)]
fn __sub(a: i64, b: i64, loc: __Loc) -> i64 {
    match a.checked_sub(b) { Some(v) => v, None => __overflow("-", a, b, loc) }
}
#[inline(always)]
fn __mul(a: i64, b: i64, loc: __Loc) -> i64 {
    match a.checked_mul(b) { Some(v) => v, None => __overflow("*", a, b, loc) }
}
#[inline(always)]
fn __div(a: i64, b: i64, loc: __Loc) -> i64 {
    if b == 0 { __div_zero("/", a, loc) }
    match a.checked_div(b) { Some(v) => v, None => __overflow("/", a, b, loc) }
}
#[inline(always)]
fn __rem(a: i64, b: i64, loc: __Loc) -> i64 {
    if b == 0 { __div_zero("%", a, loc) }
    match a.checked_rem(b) { Some(v) => v, None => __overflow("%", a, b, loc) }
}
#[inline(always)]
fn __neg(a: i64, loc: __Loc) -> i64 {
    match a.checked_neg() { Some(v) => v, None => __overflow("-", 0, a, loc) }
}
#[inline(always)]
fn __at<'a, T>(xs: &'a [T], i: i64, loc: __Loc) -> &'a T {
    // A negative index becomes a huge unsigned one, so a single comparison covers both bounds.
    if (i as u64) < xs.len() as u64 { &xs[i as usize] } else { __index(i, xs.len(), loc) }
}
#[inline(always)]
fn __at_mut<'a, T>(xs: &'a mut [T], i: i64, loc: __Loc) -> &'a mut T {
    if (i as u64) < xs.len() as u64 { &mut xs[i as usize] } else { __index(i, xs.len(), loc) }
}

// ---- Display ----

trait __Show {
    /// Nested form (strings quoted).
    fn debug(&self, out: &mut String);
    /// Top-level form (strings raw).
    fn show(&self, out: &mut String) { self.debug(out) }
}
/// What a type parameter of a generic function can do.
trait __Val: Clone + PartialEq + __Show {}
impl<T: Clone + PartialEq + __Show> __Val for T {}
impl __Show for () { fn debug(&self, o: &mut String) { o.push_str("()") } }
impl __Show for i64 { fn debug(&self, o: &mut String) { let _ = write!(o, "{self}"); } }
impl __Show for f64 { fn debug(&self, o: &mut String) { let _ = write!(o, "{self:?}"); } }
impl __Show for bool { fn debug(&self, o: &mut String) { let _ = write!(o, "{self}"); } }
impl __Show for String {
    fn debug(&self, o: &mut String) { o.push_str(&__quote(self)) }
    fn show(&self, o: &mut String) { o.push_str(self) }
}
impl<T: __Show> __Show for Box<T> { fn debug(&self, o: &mut String) { (**self).debug(o) } }
impl<T: __Show> __Show for Vec<T> {
    fn debug(&self, o: &mut String) {
        o.push('[');
        for (i, v) in self.iter().enumerate() {
            if i > 0 { o.push_str(", ") }
            v.debug(o);
        }
        o.push(']');
    }
}
impl<K: __Show, V: __Show> __Show for BTreeMap<K, V> {
    fn debug(&self, o: &mut String) {
        o.push_str("#{");
        for (i, (k, v)) in self.iter().enumerate() {
            if i > 0 { o.push_str(", ") }
            k.debug(o);
            o.push_str(": ");
            v.debug(o);
        }
        o.push('}');
    }
}
impl<T: __Show> __Show for Option<T> {
    fn debug(&self, o: &mut String) {
        match self {
            Some(v) => { o.push_str("some("); v.debug(o); o.push(')') }
            None => o.push_str("none"),
        }
    }
}
impl<T: __Show, E: __Show> __Show for Result<T, E> {
    fn debug(&self, o: &mut String) {
        match self {
            Ok(v) => { o.push_str("ok("); v.debug(o) }
            Err(e) => { o.push_str("err("); e.debug(o) }
        }
        o.push(')');
    }
}

fn __quote(s: &str) -> String {
    let mut out = String::from("\"");
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            c if c.is_control() => { let _ = write!(out, "\\u{{{:x}}}", c as u32); }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
fn __show<T: __Show>(v: &T) -> String { let mut s = String::new(); v.show(&mut s); s }
fn __clip(s: String, max: usize) -> String {
    if s.chars().count() <= max { return s }
    let cut: String = s.chars().take(max - 3).collect();
    format!("{cut}...")
}
fn __dbg<T: __Show>(v: &T, max: usize) -> String { let mut s = String::new(); v.debug(&mut s); __clip(s, max) }
fn __vars(vars: &[(&str, String)]) -> String {
    if vars.is_empty() { return String::new() }
    let parts: Vec<String> = vars.iter().map(|(n, v)| format!("{n} = {v}")).collect();
    format!(" ({})", parts.join(", "))
}

// ---- Effects ----

fn b_print(s: &str) { let _ = std::io::stdout().write_all(s.as_bytes()); }
fn b_println(s: &str) { b_print(&format!("{s}\n")); }
fn b_eprintln(s: &str) { let _ = writeln!(std::io::stderr(), "{s}"); }
fn b_read_line() -> Option<String> {
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(n) if n > 0 => Some(line.trim_end_matches(['\n', '\r']).to_string()),
        _ => None,
    }
}
fn b_read_file(p: &str) -> Result<String, String> { std::fs::read_to_string(p).map_err(|e| e.to_string()) }
fn b_file_exists(p: &str) -> bool { std::path::Path::new(p).exists() }
fn b_write_file(p: &str, t: &str) -> Result<(), String> { std::fs::write(p, t).map_err(|e| e.to_string()) }
fn b_append_file(p: &str, t: &str) -> Result<(), String> {
    std::fs::OpenOptions::new().create(true).append(true).open(p)
        .and_then(|mut f| f.write_all(t.as_bytes())).map_err(|e| e.to_string())
}
fn b_env_get(k: &str) -> Option<String> {
    if k.is_empty() || k.contains(['=', '\0']) { return None }
    std::env::var(k).ok()
}
fn b_args() -> Vec<String> { std::env::args().skip(1).collect() }
fn b_now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
fn b_now_ns() -> i64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as i64
}
fn b_rand_int(lo: i64, hi: i64, loc: __Loc) -> i64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0);
    if lo > hi { __trap("T_RANGE", loc, format!("rand_int: min {lo} is greater than max {hi}")) }
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64);
        x = (nanos.unwrap_or(0x9e3779b97f4a7c15) ^ 0x517cc1b727220a95).max(1);
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    STATE.store(x, Ordering::Relaxed);
    let width = (hi as i128 - lo as i128 + 1) as u128;
    (lo as i128 + (x.wrapping_mul(0x2545F4914F6CDD1D) as u128 % width) as i128) as i64
}

// ---- Math & conversions ----

#[inline(always)]
fn b_abs_int(x: i64, loc: __Loc) -> i64 { if x < 0 { __neg(x, loc) } else { x } }
fn b_pow_int(b: i64, e: i64, loc: __Loc) -> i64 {
    if e < 0 { __trap("T_RANGE", loc, format!("pow: negative exponent {e} for an `Int` base")) }
    let r = match b {
        0 | 1 => Some(if e == 0 { 1 } else { b }),
        -1 => Some(if e % 2 == 0 { 1 } else { -1 }),
        _ => u32::try_from(e).ok().and_then(|e| b.checked_pow(e)),
    };
    match r { Some(v) => v, None => __overflow("to the power of", b, e, loc) }
}
fn b_to_int(f: f64, loc: __Loc) -> i64 {
    if !(f >= -9.223372036854775808e18 && f < 9.223372036854775808e18) {
        __trap("T_RANGE", loc, format!("to_int: {f:?} does not fit in `Int`"))
    }
    f as i64
}
fn b_parse_int(s: &str) -> Result<i64, String> {
    s.trim().parse::<i64>().map_err(|_| format!("cannot parse {} as Int", __quote(s)))
}
fn b_parse_float(s: &str) -> Result<f64, String> {
    match s.trim().parse::<f64>() {
        Ok(n) if n.is_finite() => Ok(n),
        _ => Err(format!("cannot parse {} as Float", __quote(s))),
    }
}

// ---- Text ----

fn b_index_of_str(s: &str, p: &str) -> Option<i64> { s.find(p).map(|b| s[..b].chars().count() as i64) }
fn b_split(s: &str, sep: &str) -> Vec<String> {
    if sep.is_empty() { return b_chars(s) }
    s.split(sep).map(str::to_string).collect()
}
fn b_lines(s: &str) -> Vec<String> { s.lines().map(str::to_string).collect() }
fn b_chars(s: &str) -> Vec<String> { s.chars().map(String::from).collect() }
fn __bounds(a: i64, b: i64, len: usize) -> (usize, usize) {
    let clamp = |i: i64| (i.max(0) as u64).min(len as u64) as usize;
    let (lo, hi) = (clamp(a), clamp(b));
    (lo, hi.max(lo))
}
fn b_slice_str(s: &str, a: i64, b: i64) -> String {
    let (lo, hi) = __bounds(a, b, s.chars().count());
    s.chars().skip(lo).take(hi - lo).collect()
}
fn b_char_at(s: &str, i: i64) -> Option<String> {
    usize::try_from(i).ok().and_then(|i| s.chars().nth(i)).map(String::from)
}
fn b_char_code(s: &str) -> Option<i64> { s.chars().next().map(|c| c as i64) }
fn b_char_from(i: i64) -> Option<String> { u32::try_from(i).ok().and_then(char::from_u32).map(String::from) }

// ---- Lists & maps ----

fn __check_len(op: &str, n: i128, loc: __Loc) {
    if n > __MAX_LIST_LEN as i128 {
        __trap("T_LIMIT", loc, format!("{op}: a list of {n} elements exceeds the limit of {__MAX_LIST_LEN}"))
    }
}
fn b_get<T: Clone>(xs: &[T], i: i64) -> Option<T> { usize::try_from(i).ok().and_then(|i| xs.get(i)).cloned() }
fn b_index_of<T: PartialEq>(xs: &[T], v: &T) -> Option<i64> { xs.iter().position(|x| x == v).map(|i| i as i64) }
fn b_slice<T: Clone>(xs: &[T], a: i64, b: i64) -> Vec<T> {
    let (lo, hi) = __bounds(a, b, xs.len());
    xs[lo..hi].to_vec()
}
fn b_concat<T: Clone>(a: &[T], b: &[T]) -> Vec<T> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    out.extend_from_slice(a);
    out.extend_from_slice(b);
    out
}
fn b_insert<T>(xs: &mut Vec<T>, i: i64, v: T, loc: __Loc) {
    if i < 0 || i as usize > xs.len() { __index(i, xs.len(), loc) }
    xs.insert(i as usize, v)
}
fn b_remove_at<T>(xs: &mut Vec<T>, i: i64, loc: __Loc) -> T {
    if i < 0 || i as usize >= xs.len() { __index(i, xs.len(), loc) }
    xs.remove(i as usize)
}
fn b_range(a: i64, b: i64, loc: __Loc) -> Vec<i64> {
    __check_len("range", (b as i128 - a as i128).max(0), loc);
    (a..b).collect()
}
fn b_repeat<T: Clone>(v: T, n: i64, loc: __Loc) -> Vec<T> {
    __check_len("repeat", n as i128, loc);
    vec![v; n.max(0) as usize]
}
fn b_sum_int(xs: &[i64], loc: __Loc) -> i64 { xs.iter().fold(0, |a, x| __add(a, *x, loc)) }
fn b_sum_float(xs: &[f64]) -> f64 { xs.iter().fold(0.0, |a, x| a + x) }
trait __Order { fn order(&self, other: &Self) -> std::cmp::Ordering; }
impl __Order for i64 { fn order(&self, o: &Self) -> std::cmp::Ordering { self.cmp(o) } }
impl __Order for bool { fn order(&self, o: &Self) -> std::cmp::Ordering { self.cmp(o) } }
impl __Order for String { fn order(&self, o: &Self) -> std::cmp::Ordering { self.cmp(o) } }
impl __Order for f64 { fn order(&self, o: &Self) -> std::cmp::Ordering { self.total_cmp(o) } }
fn b_sort<T: Clone + __Order>(xs: &[T]) -> Vec<T> {
    let mut out = xs.to_vec();
    out.sort_by(|a, b| a.order(b));
    out
}
fn b_reverse<T: Clone>(xs: &[T]) -> Vec<T> { xs.iter().rev().cloned().collect() }
fn b_map_keys<K: Clone, V>(m: &BTreeMap<K, V>) -> Vec<K> { m.keys().cloned().collect() }
fn b_map_values<K, V: Clone>(m: &BTreeMap<K, V>) -> Vec<V> { m.values().cloned().collect() }
fn b_unwrap_opt<T>(v: Option<T>, fallback: T) -> T { match v { Some(x) => x, None => fallback } }
fn b_unwrap_res<T, E>(v: Result<T, E>, fallback: T) -> T { match v { Ok(x) => x, Err(_) => fallback } }
