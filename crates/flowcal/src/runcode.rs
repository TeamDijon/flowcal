//! Run code, as Flow documents it (help: actions/run-code, read 11-19): ECMA2020 JavaScript, `export default
//! function(input)`, no imports, no fetch, no random or clock functions, console.log only; 5 s, 50,000 characters of
//! code, 5,000-character input query and output schema, 50 KB of output plus logs. Input: a GraphQL query over the
//! Flow environment, edges and nodes flattened. Output: checked against an SDL `type Output`.
//!
//! The engine is QuickJS through rquickjs (Node 0.1 used node:vm). Flow's real engine is not public: QuickJS is the
//! direction note's guess [I], measured by the kit against the store's step runs. How the limits are held:
//! - time: an interrupt handler stops the script at 5 s (Flow's documented limit);
//! - memory: QuickJS's allocator is capped at 64 MiB and the stack at 1 MiB. Flowcal's own guard [I]: Flow's help
//!   names no memory limit we have read;
//! - network, clock, random, imports: QuickJS has no network or module loader here; the clock is the epoch and
//!   Date works in UTC, as on the store [V stress 11-23, l7 c01-date]; Math.random throws;
//!   `import`/`require` are refused before the script runs;
//! - locale: the store's engine has no Intl; `toLocaleString()` on a number is String(n) and `localeCompare` the
//!   code-unit difference [V wave 6, runs/rc-engine]; with locale arguments, `toLocale*Case` and an array's
//!   `toLocaleString` stay "not covered";
//! - errors: a throw is `{ summary: "'Run Code' execution error", details }`, the time limit `{ summary: "'Run Code'
//!   execution timed out" }` [V wave 6, runs/rc-throw, rc-memory, rc-timeout] ([`error_value`]).
//! A fresh runtime per call: nothing leaks from one Run code step to the next.

use crate::graphql::{parse_run_code_input as parse_selection, Field};
use crate::{error, not_covered, FlowError, Result};
use rquickjs::{CatchResultExt, Context, Runtime};
use serde_json::{Map, Value};
use std::time::{Duration, Instant};

pub const LIMIT_CODE: usize = 50_000;
pub const LIMIT_QUERY: usize = 5_000;
pub const LIMIT_SCHEMA: usize = 5_000;
pub const LIMIT_OUTPUT: usize = 50 * 1024;
pub const LIMIT_TIME: Duration = Duration::from_secs(5);
pub const LIMIT_MEMORY: usize = 64 << 20;
pub const LIMIT_STACK: usize = 1 << 20;

/// What Run code gives: the resolved input, the function's return value, and the logs (each console.log call as
/// the JSON array of its arguments, as the store logs it: ["[\"checked 3, ...\"]"]).
#[derive(Debug, Clone)]
pub struct RunCodeOut {
    pub input: Value,
    pub output: Value,
    pub logs: Vec<String>,
}

fn flatten(v: Value) -> Value {
    if let Value::Object(m) = &v {
        if let Some(Value::Array(n)) = m.get("nodes") {
            return Value::Array(n.clone());
        }
        if let Some(Value::Array(e)) = m.get("edges") {
            return Value::Array(e.iter().map(|x| x.get("node").cloned().unwrap_or(Value::Null)).collect());
        }
    }
    v
}

fn field(obj: &Value, f: &Field) -> Result<Value> {
    if obj.is_null() {
        return Ok(Value::Null);
    }
    // Flow's environment has no `metafield(namespace:, key:)` on Customer: the store refuses it
    // (CONFIG_FIELD_GRAPHQL_QUERY_ERROR, oracle day 2026-11-22). It serves `metafields`, a list.
    if f.name == "metafield" {
        return error("Run code input: Field 'metafield' doesn't exist (Flow serves `metafields`)");
    }
    let mut v = obj.get(&f.name).cloned().unwrap_or(Value::Null);
    if f.name == "metafields" {
        if let Some(Value::Object(m)) = obj.get("metafields") {
            v = Value::Array(
                m.iter()
                    .map(|(k, mf)| {
                        let (ns, key) = k.split_once('.').unwrap_or((k.as_str(), ""));
                        let ty = mf.get("type").filter(|t| !t.is_null()).cloned().unwrap_or_else(|| Value::String("single_line_text_field".into()));
                        serde_json::json!({ "namespace": ns, "key": key, "value": mf.get("value").cloned().unwrap_or(Value::Null), "type": ty })
                    })
                    .collect(),
            );
        }
    }
    // Arguments, the Admin's meaning [I: Flow's input query is read on the trigger's data, the store not probed]:
    // `first`/`last` cut a list; `namespace`/`keys` filter metafields. Any other argument is not covered.
    for (name, a) in &f.args {
        let n = a.as_f64().map(|x| x as usize);
        match (name.as_str(), &mut v) {
            ("first", Value::Array(l)) => l.truncate(n.unwrap_or(l.len())),
            ("last", Value::Array(l)) => {
                let keep = n.unwrap_or(l.len()).min(l.len());
                l.drain(..l.len() - keep);
            }
            ("namespace", Value::Array(l)) if f.name == "metafields" => l.retain(|m| m.get("namespace") == Some(a)),
            ("keys", Value::Array(l)) if f.name == "metafields" => {
                let keys: Vec<String> = match a {
                    Value::String(k) => vec![k.clone()],
                    _ => a.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
                };
                l.retain(|m| {
                    let full = format!("{}.{}", m.get("namespace").and_then(Value::as_str).unwrap_or(""), m.get("key").and_then(Value::as_str).unwrap_or(""));
                    keys.iter().any(|k| *k == full || Some(k.as_str()) == m.get("key").and_then(Value::as_str))
                });
            }
            ("first" | "last", Value::Null) => {}
            _ => return not_covered(format!("Run code input: argument {name} on {}", f.name)),
        }
    }
    Ok(v)
}

/// The input query resolved over the environment, aliases kept, lists mapped.
pub fn resolve_selection(obj: &Value, fields: &[Field]) -> Result<Value> {
    let mut out = Map::new();
    for f in fields {
        let v = flatten(field(obj, f)?);
        let v = match (&f.sub, v) {
            (None, v) => v,
            (Some(sub), Value::Array(items)) => Value::Array(items.iter().map(|x| resolve_selection(x, sub)).collect::<Result<_>>()?),
            (Some(_), Value::Null) => Value::Null,
            (Some(sub), v) => resolve_selection(&v, sub)?,
        };
        out.insert(f.alias.clone(), v);
    }
    Ok(Value::Object(out))
}

/// The SDL subset: `type X { f: T }`, lists, non-null, the five scalars. Fields keep their declaration order.
pub fn parse_sdl(src: &str) -> Result<Vec<(String, Vec<(String, String)>)>> {
    let ty = regex::Regex::new(r"type\s+(\w+)\s*\{([^}]*)\}").expect("a valid pattern");
    let fd = regex::Regex::new(r"(\w+)\s*:\s*([\w\[\]!]+)").expect("a valid pattern");
    let mut types: Vec<(String, Vec<(String, String)>)> = ty
        .captures_iter(src)
        .map(|m| (m[1].to_string(), fd.captures_iter(&m[2]).map(|f| (f[1].to_string(), f[2].to_string())).collect()))
        .collect();
    // `enum X { … }`: a value outside it is kept [V stress 11-23, l7 c05b step 5].
    let en = regex::Regex::new(r"enum\s+(\w+)\s*\{").expect("a valid pattern");
    types.extend(en.captures_iter(src).map(|m| (m[1].to_string(), vec![(ENUM.to_string(), String::new())])));
    if !types.iter().any(|(n, _)| n == "Output") {
        return error("Run code output schema: no `type Output` (Flow's Run code requires it [doc .../actions/run-code])");
    }
    Ok(types)
}

/// The output checked as the store checks it: values are kept as returned (2.5 for Int, "5" for Int, "true" for
/// Boolean, an extra key, a scalar for a list, a missing non-null in a list item, an enum value outside its enum)
/// [V stress 11-23, fixtures/stress/l7-runcode/runs/c05*-output-schema]; an object (or a list) where a scalar is
/// expected fails [V c05 step 7]. A null for a non-null outside a list item still fails [I: not read]. Each error is
/// `(path, expected type, what came)`; an unknown type is `(path, type, "unknown")`.
pub fn check_output(types: &[(String, Vec<(String, String)>)], value: &Value) -> Vec<(String, String, String)> {
    fn check(types: &[(String, Vec<(String, String)>)], t: &str, v: &Value, p: &str, in_item: bool, errors: &mut Vec<(String, String, String)>) {
        let non_null = t.ends_with('!');
        let base = if non_null { &t[..t.len() - 1] } else { t };
        if v.is_null() {
            if non_null && !in_item {
                errors.push((p.into(), t.into(), "Nil".into()));
            }
            return;
        }
        if base.starts_with('[') {
            if let Value::Array(items) = v {
                for (i, x) in items.iter().enumerate() {
                    check(types, &base[1..base.len() - 1], x, &format!("{p}[{i}]"), true, errors);
                }
            }
            return;
        }
        if matches!(base, "String" | "ID" | "Int" | "Float" | "Boolean") {
            match v {
                Value::Object(_) => errors.push((p.into(), base.into(), "Object".into())),
                Value::Array(_) => errors.push((p.into(), base.into(), "Array".into())),
                _ => {}
            }
            return;
        }
        let Some((_, fields)) = types.iter().find(|(n, _)| n == base) else {
            errors.push((p.into(), base.into(), "unknown".into()));
            return;
        };
        if fields.first().is_some_and(|(n, _)| n == ENUM) {
            return;
        }
        for (k, ft) in fields {
            let path = if p.is_empty() { k.clone() } else { format!("{p}.{k}") };
            check(types, ft, v.get(k).unwrap_or(&Value::Null), &path, in_item, errors);
        }
    }
    let mut errors = vec![];
    check(types, "Output", value, "", false, &mut errors);
    errors
}

/// The marker an enum's entry in [`parse_sdl`]'s types carries: any value is kept.
const ENUM: &str = "__enum__";

/// The store's failure for a type mismatch: `"<field>" has an unexpected type. …` and its details [V c05 step 7:
/// "Type mismatches (1):\n  • s: expected String, got Object\n\nExpected schema:\n{\n  s: String ❌ Type mismatch\n}\n\n
/// Value received:\n<the value, JSON with 2 spaces>"]. With several fields, the schema block's other lines [I].
fn mismatch_message(types: &[(String, Vec<(String, String)>)], errors: &[(String, String, String)], value: &Value) -> String {
    let first = &errors[0].0;
    let mut d = format!("Type mismatches ({}):\n", errors.len());
    for (p, t, got) in errors {
        d += &format!("  \u{2022} {p}: expected {t}, got {got}\n");
    }
    d += "\nExpected schema:\n";
    match types.iter().find(|(n, _)| n == "Output") {
        Some((_, fields)) => {
            d += "{\n";
            // The fields the value carries (c05 step 7's schema has n, f, b, s, items; the store lists only s, the
            // one returned: whether it lists returned or mismatched fields is [I]).
            for (k, t) in fields.iter().filter(|(k, _)| value.get(k).is_some()) {
                let bad = if errors.iter().any(|(p, _, _)| p == k) { " \u{274c} Type mismatch" } else { "" };
                d += &format!("  {k}: {t}{bad}\n");
            }
            d += "}";
        }
        None => d += "Nil",
    }
    d += &format!("\n\nValue received:\n{}", serde_json::to_string_pretty(value).expect("JSON"));
    format!("\"{first}\"{MISMATCH}\n{d}")
}

const PRELUDE: &str = r#"
  'use strict';
  const __no = (what) => function () { throw new Error(what + ' is not available in Run code'); };
  // Date as the store's engine has it [V stress 11-23, fixtures/stress/l7-runcode/runs/c01-date.stepruns.json]: the
  // clock is the epoch (`new Date()` 1970-01-01T00:00:00.000Z, `Date.now()` 0); `new Date(x)` works, in UTC
  // (getTimezoneOffset 0, a date-time without a zone read as UTC, getters UTC, toString "Thu Jan 01 1970 00:00:00
  // GMT+0000", toLocaleDateString "01/01/1970", toLocaleString "11/22/2026, 03:04:05 PM"), whatever the machine's zone.
  globalThis.Date = (() => {
    const D = Date, DP = D.prototype;
    const zoned = /(Z|[+-]\d\d:?\d\d|GMT|UTC)\s*$/i, dateOnly = /^\s*\d{4}-\d\d(-\d\d)?\s*$/;
    const fromString = (s) => { const d = new D(s); const t = d.getTime(); if (isNaN(t) || zoned.test(s) || dateOnly.test(s)) return t; return t - d.getTimezoneOffset() * 60000; };
    function FDate(...a) {
      if (!new.target) return new FDate().toString();
      let t;
      if (a.length === 0) t = 0;
      else if (a.length === 1) t = typeof a[0] === 'string' ? fromString(a[0]) : new D(a[0] instanceof D ? DP.getTime.call(a[0]) : a[0]).getTime();
      else t = D.UTC(...a);
      const d = new D(t);
      Object.setPrototypeOf(d, new.target.prototype);
      return d;
    }
    const P = Object.create(DP);
    Object.defineProperty(P, 'constructor', { value: FDate, writable: true, configurable: true });
    for (const n of ['FullYear', 'Month', 'Date', 'Day', 'Hours', 'Minutes', 'Seconds', 'Milliseconds']) {
      P['get' + n] = DP['getUTC' + n];
      if (n !== 'Day') P['set' + n] = DP['setUTC' + n];
    }
    P.getTimezoneOffset = function () { return isNaN(this.getTime()) ? NaN : 0; };
    const days = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'], mons = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    const p2 = (n) => String(n).padStart(2, '0');
    const valid = (d) => !isNaN(d.getTime());
    P.toDateString = function () { return valid(this) ? `${days[this.getUTCDay()]} ${mons[this.getUTCMonth()]} ${p2(this.getUTCDate())} ${this.getUTCFullYear()}` : 'Invalid Date'; };
    P.toTimeString = function () { return valid(this) ? `${p2(this.getUTCHours())}:${p2(this.getUTCMinutes())}:${p2(this.getUTCSeconds())} GMT+0000` : 'Invalid Date'; };
    P.toString = function () { return valid(this) ? this.toDateString() + ' ' + this.toTimeString() : 'Invalid Date'; };
    P.toLocaleDateString = function () { return valid(this) ? `${p2(this.getUTCMonth() + 1)}/${p2(this.getUTCDate())}/${this.getUTCFullYear()}` : 'Invalid Date'; };
    P.toLocaleTimeString = function () { if (!valid(this)) return 'Invalid Date'; const h = this.getUTCHours(); return `${p2(h % 12 || 12)}:${p2(this.getUTCMinutes())}:${p2(this.getUTCSeconds())} ${h < 12 ? 'AM' : 'PM'}`; };
    P.toLocaleString = function () { return valid(this) ? this.toLocaleDateString() + ', ' + this.toLocaleTimeString() : 'Invalid Date'; };
    FDate.prototype = P;
    FDate.UTC = D.UTC;
    FDate.parse = (s) => fromString(String(s));
    FDate.now = () => 0;
    return FDate;
  })();
  // toFixed and toPrecision round an exact binary tie half to even on the store [V stress 11-23,
  // runs/c02b-engine-more: (2.5).toFixed(0) "2", (0.5) "0", (-2.5) "-2", (1.25).toFixed(1) "1.2", (0.125).toFixed(2)
  // "0.12", (0.375).toFixed(2) "0.38", (2.5).toPrecision(1) "2"]; every other value as QuickJS gives it (the same
  // texts as the store's for the rest of that list). A tie is exact: x * 10^f * 2 an odd integer, computed on the
  // double's bits; when the kept digit would be odd QuickJS already rounds to even, else the double just below in
  // magnitude is formatted.
  {
    const f64 = new Float64Array(1), u64 = new BigUint64Array(f64.buffer);
    const tieToEven = (x, f) => {
      f64[0] = Math.abs(x);
      const b = u64[0], ex = Number((b >> 52n) & 0x7ffn);
      let m = b & ((1n << 52n) - 1n), e = -1074;
      if (ex !== 0) { m |= 1n << 52n; e = ex - 1075; }
      if (m === 0n) return false;
      let v = 0;
      while ((m & 1n) === 0n) { m >>= 1n; v++; }
      if (v + f + e + 1 !== 0) return false;
      return ((m * 5n ** BigInt(f) - 1n) / 2n) % 2n === 0n;
    };
    const down = (x) => { f64[0] = x; u64[0] -= 1n; return f64[0]; };
    const toFixed = Number.prototype.toFixed, toPrecision = Number.prototype.toPrecision;
    Number.prototype.toFixed = function (d) {
      const x = Number.prototype.valueOf.call(this), f = d === undefined ? 0 : Math.trunc(Number(d));
      if (Number.isFinite(x) && x !== 0 && Math.abs(x) < 1e21 && f >= 0 && f <= 100 && tieToEven(x, f)) return toFixed.call(down(x), f);
      return toFixed.call(this, d);
    };
    Number.prototype.toPrecision = function (p) {
      const x = Number.prototype.valueOf.call(this);
      if (p !== undefined && Number.isFinite(x) && x !== 0) {
        const n = Math.trunc(Number(p)), f = n - 1 - Math.floor(Math.log10(Math.abs(x)));
        if (n >= 1 && n <= 100 && f >= 0 && f <= 400 && tieToEven(x, f)) return toPrecision.call(down(x), p);
      }
      return toPrecision.call(this, p);
    };
  }
  // Globals the store's engine lacks [V stress 11-23, runs/c02-engine: typeof btoa, atob, WeakRef, queueMicrotask,
  // FinalizationRegistry "undefined"; runs/c02b-engine-more: typeof String.prototype.normalize "undefined"].
  delete String.prototype.normalize;
  for (const k of ['btoa', 'atob', 'WeakRef', 'queueMicrotask', 'FinalizationRegistry']) delete globalThis[k];
  // TextEncoder and TextDecoder, which the store has [V c02b: typeof both "function"]: UTF-8 only; a lone surrogate
  // or a malformed byte sequence throws here where the Web API replaces it with U+FFFD (not read on the store).
  globalThis.TextEncoder = class TextEncoder { get encoding() { return 'utf-8'; } encode(s = '') { return Uint8Array.from(unescape(encodeURIComponent(String(s))), (c) => c.charCodeAt(0)); } };
  globalThis.TextDecoder = class TextDecoder {
    get encoding() { return 'utf-8'; }
    decode(a) { if (a === undefined) return ''; const u = a instanceof ArrayBuffer ? new Uint8Array(a) : new Uint8Array(a.buffer, a.byteOffset, a.byteLength); let s = ''; for (const x of u) s += String.fromCharCode(x); return decodeURIComponent(escape(s)); }
  };
  Math.random = __no('Math.random');
  const __nc = (what) => function () { throw new Error('__NOT_COVERED__' + what + ': locale-dependent, and the store was not read on it'); };
  // [V wave 6, runs/rc-engine]: (1234567.891).toLocaleString() is "1234567.891" (String(n), no grouping); with
  // locales or options, not read.
  const __nts = Number.prototype.toString;
  Number.prototype.toLocaleString = function (...a) { if (a.length) return __nc('Number.prototype.toLocaleString with arguments')(); return __nts.call(this); };
  Array.prototype.toLocaleString = __nc('Array.prototype.toLocaleString');
  // [V wave 6, runs/rc-engine]: "a".localeCompare("B") is 31: the first differing code units' difference, else the
  // lengths' [I: the length rule].
  String.prototype.localeCompare = function (that, ...a) {
    if (a.length) return __nc('String.prototype.localeCompare with locales')();
    const x = String(this), y = String(that);
    for (let i = 0; i < Math.min(x.length, y.length); i++) { const d = x.charCodeAt(i) - y.charCodeAt(i); if (d !== 0) return d; }
    return x.length - y.length;
  };
  String.prototype.toLocaleLowerCase = __nc('String.prototype.toLocaleLowerCase');
  String.prototype.toLocaleUpperCase = __nc('String.prototype.toLocaleUpperCase');
  globalThis.__logs = [];
  globalThis.console = { log: (...a) => { __logs.push(JSON.stringify(a)); } };
  delete globalThis.eval; delete globalThis.WebAssembly; delete globalThis.SharedArrayBuffer;
  // Globals the store's engine lacks [V wave 6, runs/rc-engine: typeof Intl, Iterator, structuredClone "undefined"].
  delete globalThis.Intl; delete globalThis.Iterator; delete globalThis.structuredClone;
"#;

/// The call: the function's answer and logs, or the error it threw as `{ name, message, stack }` (an uncatchable
/// interrupt, the time limit, escapes).
const CALL: &str = r#"(() => { let r;
  try { r = __main(__input); } catch (e) {
    const o = (e !== null && typeof e === 'object') ? e : { message: String(e) };
    return JSON.stringify({ error: { name: String(o.name || 'Error'), message: String(o.message), stack: String(o.stack || '') } });
  }
  if (r && typeof r.then === 'function') throw new Error('async Run code is not covered in Flowcal');
  if (r === undefined) return JSON.stringify({ missing: true });
  return JSON.stringify([r, __logs]); })()"#;

/// An undefined return fails the step [V stress 11-23, fixtures/stress/l7-runcode/runs/c05d-output-schema step 8].
const MISSING: &str = "Missing return value in response. Check that your specified output type matches your code's return value.";
const MISMATCH: &str = " has an unexpected type. Check that your specified output type matches your code's return value.";

const EXEC_ERROR: &str = "'Run Code' execution error";
const TIMED_OUT: &str = "'Run Code' execution timed out";

/// A Run code error as the store renders it [V wave 6]: `{ summary: "'Run Code' execution error", details:
/// "<Name>: <message>\nat <the script's line, trimmed> (flow.js:<line>)" }` (runs/rc-throw, runs/rc-memory),
/// `{ summary: "'Run Code' execution timed out" }` (runs/rc-timeout). None: another message.
pub fn error_value(message: &str) -> Option<Value> {
    if message == TIMED_OUT {
        return Some(serde_json::json!({ "summary": TIMED_OUT }));
    }
    // The output's failures [V stress 11-23, l7 c05 step 7, c05d step 8]: the summary line, then the details.
    if let Some((summary, details)) = message.split_once('\n') {
        if summary == MISSING || (summary.starts_with('"') && summary.ends_with(MISMATCH)) {
            return Some(serde_json::json!({ "summary": summary, "details": details }));
        }
    }
    let details = message.strip_prefix(EXEC_ERROR)?.strip_prefix('\n')?;
    Some(serde_json::json!({ "summary": EXEC_ERROR, "details": details }))
}

/// The input a Run code step resolves (kept on a failed step's trace); null when the query does not resolve.
pub fn step_input(input_query: &str, env: &Value) -> Value {
    parse_selection(input_query).and_then(|q| resolve_selection(env, &q)).unwrap_or(Value::Null)
}

/// The store's details for a thrown error: its name and message, and the script line it was thrown at.
fn exec_details(code: &str, name: &str, message: &str, stack: &str) -> String {
    let mut d = format!("{name}: {message}");
    let line = regex::Regex::new(r"flow\.js:(\d+)").expect("a valid pattern").captures(stack).and_then(|c| c[1].parse::<usize>().ok());
    if let Some(n) = line {
        if let Some(src) = code.lines().nth(n.saturating_sub(1)) {
            d.push_str(&format!("\nat {} (flow.js:{n})", src.trim()));
        }
    }
    d
}

/// Runs a Run code step: `code`, the input query, the output schema, over the environment.
pub fn run_code(code: &str, input_query: &str, output_schema: &str, env: &Value) -> Result<RunCodeOut> {
    let chars = code.chars().count();
    if chars > LIMIT_CODE {
        return error(format!("Run code: {chars} characters of code, limit {LIMIT_CODE}"));
    }
    if input_query.chars().count() > LIMIT_QUERY {
        return error(format!("Run code: input query over {LIMIT_QUERY} characters"));
    }
    if output_schema.chars().count() > LIMIT_SCHEMA {
        return error(format!("Run code: output schema over {LIMIT_SCHEMA} characters"));
    }
    let imports = regex::Regex::new(r"(?m)^\s*import\s|\brequire\s*\(").expect("a valid pattern");
    if imports.is_match(code) {
        return error("Run code: imports are not available");
    }
    let input = resolve_selection(env, &parse_selection(input_query)?)?;
    // A schema with no `type Output` fails after the run, "expected Nil" [V stress 11-23, l7 c05c step 7].
    let types = parse_sdl(output_schema).unwrap_or_default();
    // `export default` of any function: a declaration, a function expression or an arrow [V stress 11-23, l7 c05b
    // step 4: `export default (input) => …` ran].
    let main = regex::Regex::new(r"export\s+default\s+").expect("a valid pattern");
    if !main.is_match(code) {
        return error("Run code: no `export default function`");
    }
    let body = main.replace(code, "globalThis.__main = ").into_owned();

    let rt = Runtime::new().map_err(|e| FlowError::Error(format!("Run code: QuickJS: {e}")))?;
    rt.set_memory_limit(LIMIT_MEMORY);
    rt.set_max_stack_size(LIMIT_STACK);
    let deadline = Instant::now() + LIMIT_TIME;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let ctx = Context::full(&rt).map_err(|e| FlowError::Error(format!("Run code: QuickJS: {e}")))?;
    let input_json = serde_json::to_string(&input).expect("JSON");
    let answer: std::result::Result<String, String> = ctx.with(|ctx| {
        let run = |src: String| -> std::result::Result<rquickjs::Value<'_>, String> {
            ctx.eval::<rquickjs::Value, _>(src).catch(&ctx).map_err(|e| e.to_string())
        };
        run(PRELUDE.to_string())?;
        let mut opts = rquickjs::context::EvalOptions::default();
        opts.filename = Some("flow.js".into());
        ctx.eval_with_options::<rquickjs::Value, _>(body, opts).catch(&ctx).map_err(|e| e.to_string())?;
        run(format!("globalThis.__input = JSON.parse({});", serde_json::to_string(&input_json).expect("JSON")))?;
        let v = run(CALL.to_string())?;
        v.as_string().and_then(|s| s.to_string().ok()).ok_or_else(|| "Run code: no answer".to_string())
    });
    let text = answer.map_err(|e| {
        if Instant::now() > deadline {
            FlowError::Error(TIMED_OUT.to_string())
        } else if e.contains("out of memory") {
            // QuickJS out of memory escapes the call [V wave 6 runs/rc-memory: "InternalError: out of memory"; the
            // line Flowcal cannot give: not kept].
            FlowError::Error(format!("{EXEC_ERROR}\nInternalError: out of memory"))
        } else {
            let line = e.lines().next().unwrap_or("Run code failed").trim_start_matches("Error: ").to_string();
            match line.find("__NOT_COVERED__") {
                Some(i) => FlowError::NotCovered(format!("Run code: {}", &line[i + "__NOT_COVERED__".len()..])),
                None => FlowError::Error(line),
            }
        }
    })?;
    let pair: Value = serde_json::from_str(&text).map_err(|e| FlowError::Error(format!("Run code: {e}")))?;
    if let Some(e) = pair.get("error") {
        let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(i) = s("message").find("__NOT_COVERED__") {
            return Err(FlowError::NotCovered(format!("Run code: {}", &s("message")[i + "__NOT_COVERED__".len()..])));
        }
        return Err(FlowError::Error(format!("{EXEC_ERROR}\n{}", exec_details(code, &s("name"), &s("message"), &s("stack")))));
    }
    if pair.get("missing").is_some() {
        return error(format!("{MISSING}\nMissing return value in response"));
    }
    let output = pair[0].clone();
    let logs: Vec<String> = pair[1].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let size = serde_json::to_string(&output).expect("JSON").len() + logs.join("\n").len();
    if size > LIMIT_OUTPUT {
        return error(format!("Run code: {size} bytes of output and logs, limit {LIMIT_OUTPUT}"));
    }
    if !types.iter().any(|(n, _)| n == "Output") {
        let got = match &output {
            Value::Object(_) => "Object",
            Value::Array(_) => "Array",
            Value::Null => "Nil",
            _ => "a scalar",
        };
        return error(mismatch_message(&types, &[(String::new(), "Nil".into(), got.into())], &output));
    }
    let errors = check_output(&types, &output);
    if let Some((p, t, _)) = errors.iter().find(|(_, _, got)| got == "unknown") {
        return error(format!("Run code output does not match its schema: {p}: unknown type {t}"));
    }
    if !errors.is_empty() {
        return error(mismatch_message(&types, &errors, &output));
    }
    Ok(RunCodeOut { input, output, logs })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run1(body: &str) -> Result<RunCodeOut> {
        run_code(&format!("export default function main(input) {{ {body} }}"), "query { a }", "type Output { x: Int }", &json!({ "a": 1 }))
    }

    #[test]
    fn limits_and_refusals() {
        assert_eq!(run1("console.log('hi', 2); return { x: input.a + 1 };").unwrap().output, json!({ "x": 2 }));
        assert_eq!(run1("console.log('hi', 2); return { x: 1 };").unwrap().logs, vec![r#"["hi",2]"#.to_string()]);
        assert_eq!(run1("return { x: Date.now() + new Date().getTime() };").unwrap().output, json!({ "x": 0 }));
        assert_eq!(run1("return { x: new Date('2026-11-22T10:30:00').getHours() };").unwrap().output, json!({ "x": 10 }));
        assert_eq!(run1("return { x: 'nope', y: 2 };").unwrap().output, json!({ "x": "nope", "y": 2 }));
        for (body, want) in [
            ("return { x: Math.random() };", "Math.random is not available"),
            ("return { x: { a: 1 } };", "\"x\" has an unexpected type"),
            ("return;", "Missing return value in response"),
            ("while (true) {}", "timed out"),
            ("throw new Error('boom');", "Error: boom\nat export default function main(input) { throw new Error('boom'); } (flow.js:1)"),
            ("const a = []; while (true) a.push(new Array(1e6).fill(1));", ""),
        ] {
            let e = run1(body).unwrap_err();
            assert!(e.message().contains(want), "{body}: {e}");
        }
        assert_eq!(run1("return { x: (1234567.891).toLocaleString().length };").unwrap().output, json!({ "x": 11 }));
        assert_eq!(run1("return { x: 'a'.localeCompare('B') };").unwrap().output, json!({ "x": 31 }));
        let e = run1("return { x: (1).toLocaleString('en-US').length };").unwrap_err();
        assert!(e.is_not_covered() && e.message().contains("toLocaleString"), "{e}");
        assert!(run_code("import x from 'y';\nexport default function(){}", "query { a }", "type Output { x: Int }", &json!({})).is_err());
    }
}
