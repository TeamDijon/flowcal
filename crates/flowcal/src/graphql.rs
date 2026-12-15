//! The GraphQL subset Flow's step fields use (Run code's input query): selection sets, aliases, scalar arguments.
//! Inline fragments and `__typename` are dropped and directives ignored, as the store does at run time [V stress
//! 11-23, l7 c07b]; no named fragments or variables. Get data reads it to know which fields a workflow asks of its list
//! (Node 0.1's parseSelection, in git history since R4).

use crate::{not_covered, Result};
use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub alias: String,
    pub args: Map<String, Value>,
    pub sub: Option<Vec<Field>>,
}

fn tokens(src: &str) -> Vec<String> {
    let c: Vec<char> = src.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        // A comment, `# ...` to the end of the line (Flow's Run code templates open their input with one [V]).
        if ch == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '"' {
            let mut j = i + 1;
            while j < c.len() && c[j] != '"' {
                if c[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            if j < c.len() {
                out.push(c[i..=j].iter().collect());
                i = j + 1;
            } else {
                i += 1;
            }
        } else if ch.is_ascii_alphabetic() || ch == '_' || (ch == '$' && c.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic() || *x == '_')) {
            let mut j = i + 1;
            while j < c.len() && (c[j].is_ascii_alphanumeric() || c[j] == '_') {
                j += 1;
            }
            out.push(c[i..j].iter().collect());
            i = j;
        } else if ch.is_ascii_digit() || (ch == '-' && c.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let mut j = i + 1;
            while j < c.len() && c[j].is_ascii_digit() {
                j += 1;
            }
            if j + 1 < c.len() && c[j] == '.' && c[j + 1].is_ascii_digit() {
                j += 1;
                while j < c.len() && c[j].is_ascii_digit() {
                    j += 1;
                }
            }
            out.push(c[i..j].iter().collect());
            i = j;
        } else if ch == '.' && c.get(i + 1) == Some(&'.') && c.get(i + 2) == Some(&'.') {
            out.push("...".into());
            i += 3;
        } else {
            if "{}():,@".contains(ch) {
                out.push(ch.to_string());
            }
            i += 1;
        }
    }
    out
}

/// A selection as a query reads it (the stores, the loader): an inline fragment's fields merged into its parent,
/// `__typename` kept, directives ignored.
pub fn parse_selection(src: &str) -> Result<Vec<Field>> {
    parse(src, false)
}

/// Run code's input query as the store resolves it at run time: inline fragments dropped with their fields,
/// `__typename` dropped, directives ignored [V stress 11-23, fixtures/stress/l7-runcode/runs/c07b-input-run.stepruns.json].
pub fn parse_run_code_input(src: &str) -> Result<Vec<Field>> {
    parse(src, true)
}

fn parse(src: &str, run_code: bool) -> Result<Vec<Field>> {
    let t = tokens(src);
    let mut i = 0;
    if t.first().map(String::as_str) == Some("query") {
        i += 1;
        if t.get(i).is_some_and(|x| x != "{" && x != "(") {
            i += 1;
        }
        // Variable definitions, `($id: ID!)`: skipped (a `$var` argument names one).
        if t.get(i).map(String::as_str) == Some("(") {
            while t.get(i).is_some_and(|x| x != ")") {
                i += 1;
            }
            i += 1;
        }
    }
    set(&t, &mut i, run_code)
}

fn set(t: &[String], i: &mut usize, run_code: bool) -> Result<Vec<Field>> {
    let at = |k: usize| t.get(k).map(String::as_str);
    if at(*i) != Some("{") {
        return not_covered("Run code input: expected {");
    }
    *i += 1;
    let mut fields = vec![];
    while at(*i) != Some("}") {
        match at(*i) {
            None => return not_covered("Run code input: unclosed {"),
            Some(",") => {
                *i += 1;
                continue;
            }
            // An inline fragment, `... on X { … }`: Run code's input drops it, its fields with it [V stress 11-23,
            // fixtures/stress/l7-runcode/runs/c07b-input-run.stepruns.json]; a query's reader merges its fields into
            // the parent. A named fragment's spread: not covered.
            Some("...") => {
                if at(*i + 1) != Some("on") {
                    return not_covered("Run code input: a named fragment spread");
                }
                *i += 3;
                skip_directives(t, i);
                if at(*i) == Some("{") {
                    let sub = set(t, i, run_code)?;
                    if !run_code {
                        fields.extend(sub);
                    }
                }
                continue;
            }
            _ => {}
        }
        let mut name = t[*i].clone();
        *i += 1;
        let alias = name.clone();
        if at(*i) == Some(":") {
            *i += 1;
            name = t.get(*i).cloned().unwrap_or_default();
            *i += 1;
        }
        let mut args = Map::new();
        if at(*i) == Some("(") {
            *i += 1;
            while at(*i) != Some(")") {
                match at(*i) {
                    None => return not_covered("Run code input: unclosed ("),
                    Some(",") => {
                        *i += 1;
                        continue;
                    }
                    _ => {}
                }
                let k = t[*i].clone();
                *i += 1;
                if at(*i) != Some(":") {
                    return not_covered("Run code input: argument");
                }
                *i += 1;
                let v = t.get(*i).cloned().unwrap_or_default();
                *i += 1;
                let value = if v.starts_with('"') {
                    serde_json::from_str(&v).unwrap_or(Value::String(v.trim_matches('"').to_string()))
                } else if v.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
                    v.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or(Value::String(v.clone()), Value::Number)
                } else if v == "true" || v == "false" {
                    Value::Bool(v == "true")
                } else {
                    Value::String(v)
                };
                args.insert(k, value);
            }
            *i += 1;
        }
        // Directives (`@include(if: false)`, `@skip(if: true)`): the store ignores them, the field is kept [V c07b].
        skip_directives(t, i);
        let sub = if at(*i) == Some("{") { Some(set(t, i, run_code)?) } else { None };
        // `__typename`: dropped from Run code's input at run time [V c07b].
        if run_code && name == "__typename" {
            continue;
        }
        fields.push(Field { name, alias, args, sub });
    }
    *i += 1;
    Ok(fields)
}

/// Skips `@name` and `@name(args)` after a field or a fragment's type.
fn skip_directives(t: &[String], i: &mut usize) {
    while t.get(*i).map(String::as_str) == Some("@") {
        *i += 2;
        if t.get(*i).map(String::as_str) == Some("(") {
            while t.get(*i).is_some_and(|x| x != ")") {
                *i += 1;
            }
            *i += 1;
        }
    }
}
