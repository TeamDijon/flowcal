//! Flow conditions in the readable form the Admin API returns, e.g.
//!   (order.tags any? |tags_item| (tags_item == 'fbe-a'))
//! Semantics (Flow's help, conditions; the oracle day): strings compare case-insensitively; AND/OR short-circuit; on
//! an empty list `any?` is false, `none?` true and `all?` true (the oracle day, 2026-11-22: a store match, domains
//! `shopify/flowcal-fidelity.md`); a null left side makes a comparison false, and a quantifier over a null list is
//! false (stout-fjord-q4m1, l1-conditions P1/P2). The store's operators: == != > < >= <= include? not_include? start_with?
//! not_start_with? end_with? not_end_with? in? not_in? (`includes?` is not one: the store refuses it); the postfix
//! tests nil? not_nil? empty_or_nil? not_empty_and_not_nil? take no value, and the store writes them with an empty one
//! (`(o.note empty_or_nil? '')`), which is dropped (a sample flow).
//! A `.flow` export holds the condition as a UUID-linked tree; `tree_to_expression` converts it to the readable form.

use crate::{js_string, not_covered, FlowError, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
enum Operand {
    Lit(Value),
    Empty,
    Path(String),
}

#[derive(Debug, Clone)]
enum Node {
    Or(Box<Node>, Box<Node>),
    And(Box<Node>, Box<Node>),
    Not(Box<Node>),
    Truthy(Operand),
    Cmp { op: String, lhs: Operand, rhs: Operand },
    Quant { q: String, list: Operand, var: String, body: Box<Node> },
}

const FIXED: [&str; 28] = [
    "(", ")", "||", "&&", "==", "!=", ">=", "<=", ">", "<", "!", "|", "any?", "all_and_list_not_empty?", "all?", "none?",
    "not_empty_and_not_nil?", "empty_or_nil?", "not_nil?", "nil?", "not_include?", "include?",
    "not_start_with?", "start_with?", "not_end_with?", "end_with?", "not_in?", "in?",
];
/// The postfix tests Flow's templates write (`x nil?`, `x empty_or_nil?`, `x not_empty_and_not_nil?`) [V Flow's
/// templates, read 2026-11-22; their exact semantics I: nil is null, empty is null, "" or [] ].
const POSTFIX: [&str; 4] = ["nil?", "not_nil?", "empty_or_nil?", "not_empty_and_not_nil?"];
const CMP: [&str; 14] = [
    "==", "!=", ">", "<", ">=", "<=", "include?", "not_include?", "start_with?", "not_start_with?", "end_with?",
    "not_end_with?", "in?", "not_in?",
];

fn tokenize(src: &str) -> Result<Vec<String>> {
    let s: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let rest = |i: usize| s[i..].iter().collect::<String>();
    while i < s.len() {
        while i < s.len() && s[i].is_whitespace() {
            i += 1;
        }
        if i >= s.len() {
            break;
        }
        let r = rest(i);
        if let Some(f) = FIXED.iter().find(|f| r.starts_with(**f)) {
            out.push(f.to_string());
            i += f.chars().count();
            continue;
        }
        let c = s[i];
        if c == '\'' || c == '"' {
            let mut j = i + 1;
            while j < s.len() && s[j] != c {
                if s[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            if j >= s.len() {
                return not_covered(format!("condition syntax at \"{}\"", r.chars().take(20).collect::<String>()));
            }
            out.push(s[i..=j].iter().collect());
            i = j + 1;
            continue;
        }
        let digit_at = |k: usize| k < s.len() && s[k].is_ascii_digit();
        if digit_at(i) || (c == '-' && digit_at(i + 1)) {
            let mut j = i + 1;
            while digit_at(j) {
                j += 1;
            }
            if j < s.len() && s[j] == '.' && digit_at(j + 1) {
                j += 1;
                while digit_at(j) {
                    j += 1;
                }
            }
            out.push(s[i..j].iter().collect());
            i = j;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let mut j = i + 1;
            while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == '_' || s[j] == '.') {
                j += 1;
            }
            out.push(s[i..j].iter().collect());
            i = j;
            continue;
        }
        return not_covered(format!("condition syntax at \"{}\"", r.chars().take(20).collect::<String>()));
    }
    Ok(out)
}

struct Parser {
    t: Vec<String>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<&str> {
        self.t.get(self.i).map(String::as_str)
    }
    fn take(&mut self, want: Option<&str>) -> Result<String> {
        let got = self.t.get(self.i).cloned();
        if let Some(w) = want {
            if got.as_deref() != Some(w) {
                return not_covered(format!("condition: expected {w}, got {}", got.unwrap_or_else(|| "undefined".into())));
            }
        }
        self.i += 1;
        got.map_or_else(|| not_covered("condition: unexpected end"), Ok)
    }
    fn or(&mut self) -> Result<Node> {
        let mut n = self.and()?;
        while matches!(self.peek(), Some("||") | Some("or")) {
            self.take(None)?;
            n = Node::Or(Box::new(n), Box::new(self.and()?));
        }
        Ok(n)
    }
    fn and(&mut self) -> Result<Node> {
        let mut n = self.unary()?;
        while matches!(self.peek(), Some("&&") | Some("and")) {
            self.take(None)?;
            n = Node::And(Box::new(n), Box::new(self.unary()?));
        }
        Ok(n)
    }
    fn unary(&mut self) -> Result<Node> {
        if matches!(self.peek(), Some("!") | Some("not")) {
            self.take(None)?;
            return Ok(Node::Not(Box::new(self.unary()?)));
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<Node> {
        if self.peek() == Some("(") {
            self.take(Some("("))?;
            let n = self.or()?;
            self.take(Some(")"))?;
            return Ok(n);
        }
        let lhs = self.operand()?;
        let op = self.peek().map(str::to_string);
        match op.as_deref() {
            Some(op) if POSTFIX.contains(&op) => {
                let op = op.to_string();
                self.take(None)?;
                // The store's readable form keeps the editor's empty right side: `(o.note empty_or_nil? '')`, saved and
                // run by Shopify [V]; dropped as in the export's tree. A non-empty one stays a syntax error [I].
                if matches!(self.peek(), Some("''" | "\"\"")) {
                    self.take(None)?;
                }
                Ok(Node::Cmp { op, lhs, rhs: Operand::Empty })
            }
            Some(q @ ("any?" | "all?" | "none?" | "all_and_list_not_empty?")) => {
                let q = q.trim_end_matches('?').to_string();
                self.take(None)?;
                self.take(Some("|"))?;
                let var = self.take(None)?;
                self.take(Some("|"))?;
                Ok(Node::Quant { q, list: lhs, var, body: Box::new(self.primary()?) })
            }
            Some(op) if CMP.contains(&op) => {
                let op = op.to_string();
                self.take(None)?;
                Ok(Node::Cmp { op, lhs, rhs: self.operand()? })
            }
            _ => Ok(Node::Truthy(lhs)),
        }
    }
    fn operand(&mut self) -> Result<Operand> {
        let x = self.take(None)?;
        if x.starts_with('\'') || x.starts_with('"') {
            let inner: Vec<char> = x[1..x.len() - 1].chars().collect();
            let mut s = String::new();
            let mut k = 0;
            while k < inner.len() {
                if inner[k] == '\\' && k + 1 < inner.len() {
                    k += 1;
                }
                s.push(inner[k]);
                k += 1;
            }
            return Ok(Operand::Lit(Value::String(s)));
        }
        if x.starts_with('-') || x.starts_with(|c: char| c.is_ascii_digit()) {
            let n: f64 = x.parse().map_err(|_| FlowError::NotCovered(format!("condition: number {x}")))?;
            return Ok(Operand::Lit(json_number(n)));
        }
        Ok(match x.as_str() {
            "true" => Operand::Lit(Value::Bool(true)),
            "false" => Operand::Lit(Value::Bool(false)),
            "nil" | "null" => Operand::Lit(Value::Null),
            "empty" | "blank" => Operand::Empty,
            _ => Operand::Path(x),
        })
    }
}

fn json_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

fn parse_condition(src: &str) -> Result<Node> {
    let mut p = Parser { t: tokenize(src)?, i: 0 };
    let n = p.or()?;
    if p.i != p.t.len() {
        return not_covered(format!("condition: trailing \"{}\"", p.t[p.i..].join(" ")));
    }
    Ok(n)
}

/// One comparison of a condition as the save judges it (validate.rs): the operator, the left path when it starts at
/// a name the condition does not bind itself (a loop variable's paths are None), the right literal when it is one.
pub struct Comparison {
    pub op: String,
    pub lhs: Option<String>,
    pub rhs: Option<Value>,
}

/// The comparisons of a condition, and whether it negates (`!`, `not`), which the store does not parse.
pub fn comparisons(src: &str) -> Result<(Vec<Comparison>, bool)> {
    fn walk(n: &Node, bound: &mut Vec<String>, out: &mut Vec<Comparison>, not: &mut bool) {
        match n {
            Node::Or(a, b) | Node::And(a, b) => {
                walk(a, bound, out, not);
                walk(b, bound, out, not);
            }
            Node::Not(a) => {
                *not = true;
                walk(a, bound, out, not);
            }
            Node::Truthy(_) => {}
            Node::Cmp { op, lhs, rhs } => {
                let lhs = match lhs {
                    Operand::Path(p) if !bound.iter().any(|b| p.split('.').next() == Some(b.as_str())) => Some(p.clone()),
                    _ => None,
                };
                let rhs = if let Operand::Lit(v) = rhs { Some(v.clone()) } else { None };
                out.push(Comparison { op: op.clone(), lhs, rhs });
            }
            Node::Quant { var, body, .. } => {
                bound.push(var.clone());
                walk(body, bound, out, not);
                bound.pop();
            }
        }
    }
    let (mut out, mut not) = (vec![], false);
    walk(&parse_condition(src)?, &mut vec![], &mut out, &mut not);
    Ok((out, not))
}

/// A path into the environment ("order.tags"); undefined is null.
pub fn resolve(env: &Value, path: &str) -> Value {
    let mut v = env;
    for k in path.split('.') {
        v = match v {
            Value::Object(m) => match m.get(k) {
                Some(x) => x,
                None => return Value::Null,
            },
            Value::Array(a) if k == "length" => return json!(a.len()),
            Value::Array(a) => match k.parse::<usize>().ok().and_then(|i| a.get(i)) {
                Some(x) => x,
                None => return Value::Null,
            },
            Value::String(s) if k == "length" => return json!(s.encode_utf16().count()),
            _ => return Value::Null,
        };
    }
    v.clone()
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn ci(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.to_lowercase()),
        x => x.clone(),
    }
}

/// JavaScript's `===` on JSON values (objects and lists are never equal: they are references there).
fn strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) => x == y,
        _ => false,
    }
}

fn order(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64()?.partial_cmp(&y.as_f64()?),
        (Value::String(x), Value::String(y)) => Some(x.encode_utf16().cmp(y.encode_utf16())),
        _ => None,
    }
}

/// An ISO date or date-time text as ms; anything else (a number, a plain text) is not an instant.
fn instant(v: &Value) -> Option<i64> {
    let s = v.as_str()?.trim();
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    crate::time::parse(s)
}

fn compare(op: &str, a: &Value, b: Option<&Value>) -> Result<bool> {
    use std::cmp::Ordering::*;
    let Some(b) = b else {
        // `empty`
        return Ok(match op {
            "==" | "empty_or_nil?" => is_empty(a),
            "!=" | "not_empty_and_not_nil?" => !is_empty(a),
            "nil?" => a.is_null(),
            "not_nil?" => !a.is_null(),
            _ => false,
        });
    };
    // A null left side makes a binary comparison null, and null counts as false: `!=`, `not_include?`, `not_in?` and
    // `not_start_with?` included; the store's conditionalOutput gives it "" [V stress 11-23,
    // fixtures/stress/l1-conditions/runs: P1 step 11, P2 steps 23-29]. A `nil` literal on the right is as written.
    if a.is_null() && !b.is_null() {
        return Ok(false);
    }
    // Two instants (DateTime fields, a date typed in the editor) compare as times, not as texts: `2026-11-22` and
    // `2026-11-22T10:00:00+01:00` order by when they are [I: the editor offers Date; ISO texts are what the API gives].
    if let (Some(p), Some(q)) = (instant(a), instant(b)) {
        if matches!(op, "==" | "!=" | ">" | "<" | ">=" | "<=") {
            return Ok(match op {
                "==" => p == q,
                "!=" => p != q,
                ">" => p > q,
                "<" => p < q,
                ">=" => p >= q,
                _ => p <= q,
            });
        }
    }
    // A Decimal field (MoneyV2 `amount`, `totalPrice`...) comes from the Admin as text ("249.00"); compared with a
    // number it compares as a number [doc: Flow help, conditions: Decimal is a number type; the text form, I].
    let num = |v: &Value| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()).filter(|f| f.is_finite());
    let mixed = match (a, b) {
        (Value::String(_), Value::Number(n)) => num(a).zip(n.as_f64()),
        (Value::Number(n), Value::String(_)) => n.as_f64().zip(num(b)),
        _ => None,
    };
    if let (Some((p, q)), true) = (mixed, matches!(op, "==" | "!=" | ">" | "<" | ">=" | "<=")) {
        return Ok(match op {
            "==" => p == q,
            "!=" => p != q,
            ">" => p > q,
            "<" => p < q,
            ">=" => p >= q,
            _ => p <= q,
        });
    }
    let (x, y) = (ci(a), ci(b));
    Ok(match op {
        "==" => strict_eq(&x, &y),
        "!=" => !strict_eq(&x, &y),
        ">" => order(&x, &y) == Some(Greater),
        "<" => order(&x, &y) == Some(Less),
        ">=" => matches!(order(&x, &y), Some(Greater | Equal)),
        "<=" => matches!(order(&x, &y), Some(Less | Equal)),
        "include?" => match (&x, a) {
            (Value::String(s), _) => s.contains(&js_string(&y)),
            (_, Value::Array(items)) => items.iter().any(|e| strict_eq(&ci(e), &y)),
            _ => false,
        },
        "not_include?" => !compare("include?", a, Some(b))?,
        "start_with?" => matches!(&x, Value::String(s) if s.starts_with(&js_string(&y))),
        "not_start_with?" => !compare("start_with?", a, Some(b))?,
        "end_with?" => matches!(&x, Value::String(s) if s.ends_with(&js_string(&y))),
        "not_end_with?" => !compare("end_with?", a, Some(b))?,
        "in?" => {
            // A JSON list ('["a","b"]'), or a comma-separated text ('CA, NV', '4,5'): Flow's templates write both
            // [V templates]; a number matches its text ('4' and 4) [I].
            let list = match b {
                Value::Array(l) => l.clone(),
                _ => match b.as_str().map(str::trim) {
                    Some(t) if t.starts_with('[') => match serde_json::from_str::<Value>(t) {
                        Ok(Value::Array(l)) => l,
                        _ => return not_covered(format!("in? list {t}")),
                    },
                    Some(t) => t.split(',').map(str::trim).filter(|e| !e.is_empty()).map(|e| Value::String(e.into())).collect(),
                    None => return not_covered(format!("in? needs a list, got {}", js_string(b))),
                },
            };
            let num_text = |p: &Value, q: &Value| matches!((p, q), (Value::Number(_), Value::String(_)) | (Value::String(_), Value::Number(_))) && js_string(p) == js_string(q);
            list.iter().map(ci).any(|e| strict_eq(&e, &x) || num_text(&e, &x))
        }
        "not_in?" => !compare("in?", a, Some(b))?,
        _ => return not_covered(format!("operator {op}")),
    })
}

/// The comparisons left without a value (`(order.totalPriceSet.shopMoney.amount > )`): Flow's templates leave the
/// value for the merchant [V templates, 2026-11-23].
fn blank_value_re() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"(==|!=|>=|<=|>|<|not_include\?|include\?|not_start_with\?|start_with\?|not_end_with\?|end_with\?|not_in\?|in\?)\s*\)").expect("a valid pattern"))
}

pub fn blank_values(src: &str) -> usize {
    blank_value_re().find_iter(src).count()
}

/// The condition with each blank value given `v` (a literal: a number as is, a text quoted).
pub fn fill_blank_values(src: &str, v: &str) -> String {
    let lit = if v.parse::<f64>().is_ok() { v.to_string() } else { format!("'{}'", v.replace('\'', "\\'")) };
    blank_value_re().replace_all(src, |c: &regex::Captures| format!("{} {lit})", &c[1])).into_owned()
}

/// The environment names a condition reads (the first segment of each path), without its quantifiers' item
/// variables: what the save-time pass checks against the trigger's and the earlier steps' names.
pub fn roots(src: &str) -> Result<Vec<String>> {
    fn walk(n: &Node, bound: &mut Vec<String>, out: &mut Vec<String>) {
        let op = |o: &Operand, bound: &Vec<String>, out: &mut Vec<String>| {
            if let Operand::Path(p) = o {
                let r = p.split('.').next().unwrap_or("").to_string();
                if !r.is_empty() && !bound.contains(&r) && !out.contains(&r) {
                    out.push(r);
                }
            }
        };
        match n {
            Node::Or(a, b) | Node::And(a, b) => {
                walk(a, bound, out);
                walk(b, bound, out);
            }
            Node::Not(a) => walk(a, bound, out),
            Node::Truthy(o) => op(o, bound, out),
            Node::Cmp { lhs, rhs, .. } => {
                op(lhs, bound, out);
                op(rhs, bound, out);
            }
            Node::Quant { list, var, body, .. } => {
                op(list, bound, out);
                bound.push(var.clone());
                walk(body, bound, out);
                bound.pop();
            }
        }
    }
    let mut out = vec![];
    walk(&parse_condition(src)?, &mut vec![], &mut out);
    Ok(out)
}

/// A condition's canonical form: parsed, re-printed fully parenthesised, each quantifier's item variable renamed by
/// its depth (`$1`, `$2`...). Two conditions with the same canonical form test the same thing: the readable form and
/// an export's tree, spacing, redundant parentheses and the item variable's name aside (sidekick.rs). The `and`/`or`
/// spellings and `&&`/`||` come out alike; a string literal and a number are kept apart.
pub fn canonical(src: &str) -> Result<String> {
    fn operand(o: &Operand, names: &[(String, String)]) -> String {
        match o {
            Operand::Lit(v) => v.to_string(),
            Operand::Empty => "empty".into(),
            Operand::Path(p) => {
                let (head, rest) = p.split_once('.').map_or((p.as_str(), ""), |(h, r)| (h, r));
                match names.iter().rev().find(|(n, _)| n == head) {
                    Some((_, k)) if rest.is_empty() => k.clone(),
                    Some((_, k)) => format!("{k}.{rest}"),
                    None => p.clone(),
                }
            }
        }
    }
    fn walk(n: &Node, names: &mut Vec<(String, String)>) -> String {
        match n {
            Node::Or(a, b) => format!("({} || {})", walk(a, names), walk(b, names)),
            Node::And(a, b) => format!("({} && {})", walk(a, names), walk(b, names)),
            Node::Not(a) => format!("!{}", walk(a, names)),
            Node::Truthy(o) => operand(o, names),
            Node::Cmp { op, lhs, rhs: Operand::Empty } if POSTFIX.contains(&op.as_str()) => format!("({} {op})", operand(lhs, names)),
            Node::Cmp { op, lhs, rhs } => format!("({} {op} {})", operand(lhs, names), operand(rhs, names)),
            Node::Quant { q, list, var, body } => {
                let l = operand(list, names);
                names.push((var.clone(), format!("${}", names.len() + 1)));
                let b = walk(body, names);
                let k = names.pop().map(|(_, k)| k).unwrap_or_default();
                format!("({l} {q}? |{k}| {b})")
            }
        }
    }
    Ok(walk(&parse_condition(src)?, &mut vec![]))
}

/// A condition in plain words, for a person or an assistant to build it from (the Sidekick prompt): "any item of
/// `runCode.baseline` (call it `baseline_item`) has `baseline_item.id` equal to `getCustomerDataForeachitem.id`".
pub fn describe(src: &str) -> Result<String> {
    fn operand(o: &Operand) -> String {
        match o {
            Operand::Lit(Value::String(s)) => format!("the text \"{s}\""),
            Operand::Lit(v) => v.to_string(),
            Operand::Empty => "empty".into(),
            Operand::Path(p) => format!("`{p}`"),
        }
    }
    fn walk(n: &Node) -> String {
        match n {
            Node::Or(a, b) => format!("({} OR {})", walk(a), walk(b)),
            Node::And(a, b) => format!("({} AND {})", walk(a), walk(b)),
            Node::Not(a) => format!("NOT ({})", walk(a)),
            Node::Truthy(o) => format!("{} is true", operand(o)),
            Node::Cmp { op, lhs, rhs } => {
                let words = match op.as_str() {
                    "==" => "is equal to",
                    "!=" => "is not equal to",
                    ">" => "is greater than",
                    "<" => "is less than",
                    ">=" => "is greater than or equal to",
                    "<=" => "is less than or equal to",
                    "include?" => "includes",
                    "not_include?" => "does not include",
                    "start_with?" => "starts with",
                    "not_start_with?" => "does not start with",
                    "end_with?" => "ends with",
                    "not_end_with?" => "does not end with",
                    "in?" => "is one of",
                    "not_in?" => "is not one of",
                    "nil?" => return format!("{} is not set", operand(lhs)),
                    "not_nil?" => return format!("{} is set", operand(lhs)),
                    "empty_or_nil?" => return format!("{} is empty or not set", operand(lhs)),
                    "not_empty_and_not_nil?" => return format!("{} is set and not empty", operand(lhs)),
                    o => o,
                };
                format!("{} {words} {}", operand(lhs), operand(rhs))
            }
            Node::Quant { q, list, var, body } => {
                let which = match q.as_str() {
                    "any" => "at least one item",
                    "all" => "every item",
                    "none" => "no item",
                    _ => "every item (and the list is not empty)",
                };
                format!("{which} of {} (each item called `{var}`) satisfies: {}", operand(list), walk(body))
            }
        }
    }
    Ok(walk(&parse_condition(src)?))
}

/// Evaluates a readable condition: (value, seen). `seen` is Flowcal's conditionalOutput, one entry per operation.
pub fn evaluate(src: &str, env: &Value) -> Result<(bool, Vec<Value>)> {
    let node = parse_condition(src)?;
    let mut seen = Vec::new();
    let v = ev(&node, env, &mut seen)?;
    Ok((v, seen))
}

fn val(o: &Operand, env: &Value) -> Option<Value> {
    match o {
        Operand::Lit(v) => Some(v.clone()),
        Operand::Path(p) => Some(resolve(env, p)),
        Operand::Empty => None,
    }
}

fn path_of(o: &Operand) -> Value {
    match o {
        Operand::Path(p) => Value::String(p.clone()),
        _ => Value::Null,
    }
}

fn ev(n: &Node, env: &Value, seen: &mut Vec<Value>) -> Result<bool> {
    Ok(match n {
        Node::Or(a, b) => ev(a, env, seen)? || ev(b, env, seen)?,
        Node::And(a, b) => ev(a, env, seen)? && ev(b, env, seen)?,
        Node::Not(a) => !ev(a, env, seen)?,
        Node::Truthy(o) => {
            let v = val(o, env).unwrap_or(Value::Null);
            let r = !is_empty(&v) && v != Value::Bool(false);
            seen.push(json!({ "operand": path_of(o), "value": v, "result": r }));
            r
        }
        Node::Cmp { op, lhs, rhs } => {
            let a = val(lhs, env).unwrap_or(Value::Null);
            let b = val(rhs, env);
            let r = compare(op, &a, b.as_ref())?;
            seen.push(json!({ "lhs": path_of(lhs), "operator": op, "lhsValue": a, "rhs": b.unwrap_or_else(|| json!("empty")), "result": r }));
            r
        }
        Node::Quant { q, list, var, body } => {
            let l = val(list, env).unwrap_or(Value::Null);
            // A list reached through a null object (`order.customer.tags` on a guest order) is null: none? and any?
            // are false there [V stress 11-23, fixtures/stress/l1-conditions/runs: P2 step 43]; all? is not probed.
            if l.is_null() {
                if q == "all" {
                    return not_covered(format!("all? over a null list ({})", js_string(&path_of(list))));
                }
                seen.push(json!({ "list": path_of(list), "quantifier": q, "items": null, "result": false }));
                return Ok(false);
            }
            let items = match l {
                Value::Array(a) => a,
                Value::Null => vec![],
                x => vec![x],
            };
            // all_and_list_not_empty?: all, and false on an empty list [I: from its name].
            if q == "all_and_list_not_empty" && items.is_empty() {
                seen.push(json!({ "list": path_of(list), "quantifier": q, "items": 0, "result": false }));
                return Ok(false);
            }
            let q = &if q == "all_and_list_not_empty" { "all".to_string() } else { q.clone() };
            if q == "all" && items.is_empty() {
                seen.push(json!({ "list": path_of(list), "quantifier": "all", "items": 0, "result": true }));
                return Ok(true);
            }
            let each = |it: &Value, seen: &mut Vec<Value>| -> Result<bool> {
                let mut e = env.clone();
                if let Value::Object(m) = &mut e {
                    m.insert(var.clone(), it.clone());
                }
                ev(body, &e, seen)
            };
            let mut r = q == "all";
            for it in &items {
                let hit = each(it, seen)?;
                match q.as_str() {
                    "any" | "none" if hit => {
                        r = true;
                        break;
                    }
                    "all" if !hit => {
                        r = false;
                        break;
                    }
                    _ => {}
                }
            }
            if q == "none" {
                r = !r;
            }
            seen.push(json!({ "list": path_of(list), "quantifier": q, "items": items.len(), "result": r }));
            r
        }
    })
}

/// The `condition` field as the readable form: a readable string is kept; a tree (JSON text or object) is converted.
pub fn condition_source(field: &Value) -> Result<String> {
    match field {
        Value::String(s) => {
            let t = s.trim();
            if t.starts_with('{') {
                let tree: Value = serde_json::from_str(t).map_err(|e| FlowError::Error(format!("condition tree: {e}")))?;
                tree_to_expression(&tree)
            } else {
                Ok(t.to_string())
            }
        }
        Value::Object(_) => tree_to_expression(field),
        // A condition step saved with nothing in it: Flowcal's validate names it; a run refuses the step [I].
        _ => Err(FlowError::Error("condition: the condition is empty".into())),
    }
}

/// A `.flow` condition tree to the readable form. Seen: LogicalExpression (operator AND, one child in `lhs`),
/// ArrayExpression (ANY over array_path with array_item_key), Comparison (`==`, EnvironmentValue lhs, LiteralValue
/// rhs). A second child (`rhs`) and the ALL/NONE spellings are [I], read by analogy until an export shows them.
pub fn tree_to_expression(node: &Value) -> Result<String> {
    let value = |v: Option<&Value>| -> Result<String> {
        let Some(v) = v.filter(|v| !v.is_null()) else { return not_covered("condition tree: missing operand") };
        match v.get("comparison_value_type").and_then(Value::as_str) {
            Some("EnvironmentValue") => Ok(v.get("value").map(js_string).unwrap_or_default()),
            Some("LiteralValue") => match v.get("value") {
                Some(x @ (Value::Number(_) | Value::Bool(_))) => Ok(js_string(x)),
                Some(x) => Ok(format!("'{}'", js_string(x).replace('\'', "\\'"))),
                None => Ok("'undefined'".into()),
            },
            other => not_covered(format!("condition tree: value type {}", other.unwrap_or("undefined"))),
        }
    };
    let s = |k: &str| node.get(k).and_then(Value::as_str).unwrap_or("undefined").to_string();
    match node.get("operation_type").and_then(Value::as_str) {
        Some("LogicalExpression") => {
            let mut kids: Vec<&Value> = [node.get("lhs"), node.get("rhs")].into_iter().flatten().filter(|v| !v.is_null()).collect();
            kids.extend(node.get("operands").and_then(Value::as_array).into_iter().flatten().filter(|v| !v.is_null()));
            let parts = kids.into_iter().map(tree_to_expression).collect::<Result<Vec<_>>>()?;
            // With no operand, AND holds and OR does not [doc help.shopify.com .../reference/conditions].
            if parts.is_empty() {
                return Ok(if s("operator") == "OR" { "false".into() } else { "true".into() });
            }
            let op = match s("operator").as_str() {
                "AND" => " && ",
                "OR" => " || ",
                o => return not_covered(format!("condition tree: logical {o}")),
            };
            Ok(if parts.len() == 1 { parts[0].clone() } else { format!("({})", parts.join(op)) })
        }
        Some("ArrayExpression") => {
            let q = match s("operator").as_str() {
                "ANY" => "any?",
                "ALL" => "all?",
                "NONE" => "none?",
                o => return not_covered(format!("condition tree: array {o}")),
            };
            let ap = node.get("array_path").unwrap_or(&Value::Null);
            let path = ap.get("full_environment_path").filter(|v| !v.is_null()).or_else(|| ap.get("value")).map(js_string).unwrap_or_default();
            let key = node.pointer("/array_item_key/value").map(js_string).unwrap_or_default();
            let op = tree_to_expression(node.get("operation").unwrap_or(&Value::Null))?;
            Ok(format!("({path} {q} |{key}| {op})"))
        }
        // A postfix test (`empty_or_nil?`...) takes no right side; the export still carries one, an empty literal
        // [V three real exports on GitHub, read 2026-11-24 (fresh-gecko-tfcn): `rhs` LiteralValue "" under
        // `empty_or_nil?` and `not_empty_and_not_nil?`]. Written as `(x op '')`, the readable form did not parse.
        Some("Comparison") if POSTFIX.contains(&s("operator").as_str()) => Ok(format!("({} {})", value(node.get("lhs"))?, s("operator"))),
        Some("Comparison") => Ok(format!("({} {} {})", value(node.get("lhs"))?, s("operator"), value(node.get("rhs"))?)),
        other => not_covered(format!("condition tree: {}", other.unwrap_or("undefined"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_postfix_test_in_an_exports_tree_drops_its_empty_right_side_and_parses() {
        let tree = json!({ "operator": "AND", "operation_type": "LogicalExpression", "lhs": {
            "operator": "empty_or_nil?", "operation_type": "Comparison",
            "lhs": { "value": "productVariant.barcode", "comparison_value_type": "EnvironmentValue" },
            "rhs": { "value": "", "comparison_value_type": "LiteralValue" } } });
        let src = tree_to_expression(&tree).unwrap();
        assert_eq!(src, "(productVariant.barcode empty_or_nil?)");
        assert_eq!(canonical(&src).unwrap(), "(productVariant.barcode empty_or_nil?)");
        assert!(evaluate(&src, &json!({ "productVariant": { "barcode": null } })).unwrap().0);
    }

    #[test]
    fn the_canonical_form_ignores_spacing_parentheses_and_the_item_name_not_the_test() {
        let a = canonical("(order.tags any? |tags_item| (tags_item == 'vip'))").unwrap();
        assert_eq!(a, canonical("order.tags any? |t| t == 'vip'").unwrap());
        assert_ne!(a, canonical("(order.tags any? |t| (t == 'VIP2'))").unwrap());
        assert_ne!(canonical("(x == 1)").unwrap(), canonical("(x == '1')").unwrap());
    }

    #[test]
    fn a_postfix_test_keeps_the_stores_empty_right_side_out_of_its_meaning() {
        // a sample flow: Shopify saves `(o.note empty_or_nil? '')` (the readable form keeps the editor's empty value).
        let src = "(getOrderData any? |o| (o.note empty_or_nil? ''))";
        assert_eq!(canonical(src).unwrap(), canonical("(getOrderData any? |o| (o.note empty_or_nil?))").unwrap());
        assert_eq!(roots(src).unwrap(), vec!["getOrderData".to_string()]);
        let env = |note: Value| json!({ "getOrderData": [{ "note": note }] });
        for (op, null, blank, text) in [
            ("empty_or_nil?", true, true, false),
            ("not_empty_and_not_nil?", false, false, true),
            ("nil?", true, false, false),
            ("not_nil?", false, true, true),
        ] {
            for quote in ["''", "\"\"", ""] {
                let c = format!("(getOrderData any? |o| (o.note {op} {quote}))");
                assert_eq!(evaluate(&c, &env(Value::Null)).unwrap().0, null, "{c} on null");
                assert_eq!(evaluate(&c, &env(json!(""))).unwrap().0, blank, "{c} on ''");
                assert_eq!(evaluate(&c, &env(json!("GEOrderId 1"))).unwrap().0, text, "{c} on a text");
            }
        }
        let c = "(getOrderData any? |o| ((o.note empty_or_nil? '') || (o.note not_include? 'GEOrderId')))";
        assert!(evaluate(c, &env(json!("gift"))).unwrap().0);
        assert!(!evaluate(c, &env(json!("GEOrderId 1"))).unwrap().0);
        assert!(parse_condition("(o.note empty_or_nil? 'x')").is_err(), "a non-empty right side is not the store's form [I]");
    }
}
