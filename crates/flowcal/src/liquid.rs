//! Flow Liquid, the subset Flowcal covers (Node 0.1's src/liquid.js, in git history since R4): output tags
//! `{{ path | filter: arg, ... }}` over the Flow environment, and `{% assign name = expression %}`. Flow's documented
//! limits are enforced, not emulated away: camelCase names, no `[0]`, no `.size`. Any other tag, an unknown filter
//! or a filter Flow names that is not written here (`blake3`) is "not covered": an error, a fidelity row, never a
//! silent pass. Dates are UTC (a scheduled flow: Flow wrote `scheduledAt` in UTC).
//!
//! Written rather than taken from the `liquid` crate: Flow's dialect is small, its limits would have to be put back
//! on top of a general Liquid, its filters (`date_minus`, the digests) added, and the crate's fidelity to Shopify's
//! Liquid is unmeasured; this subset is measured by the conformance kit, case for case with Node.

use crate::hash;
use crate::{error, js_string, not_covered, time, FlowError, Result};
use serde_json::{json, Value};
use std::cell::Cell;

thread_local! {
    /// The run's clock (ms since the epoch): `now` and `today` render from it, so a run is reproducible.
    static NOW: Cell<i64> = const { Cell::new(0) };
}

pub fn set_now(ms: i64) {
    NOW.with(|n| n.set(ms));
}

fn now() -> i64 {
    NOW.with(Cell::get)
}

/// Renders a template against the environment. A non-string value is returned as it is.
pub fn render(template: &Value, env: &Value) -> Result<Value> {
    let Value::String(t) = template else { return Ok(template.clone()) };
    let nodes = parse(t)?;
    let mut scope = match env {
        Value::Object(_) => env.clone(),
        _ => json!({}),
    };
    let mut out = String::new();
    REGISTERS.with(|r| *r.borrow_mut() = Default::default());
    // A break or continue outside a loop ends the template there [I: Shopify's Liquid stops the block].
    eval(&nodes, &mut scope, &mut out, &mut 0)?;
    Ok(Value::String(out))
}

// ---- The template as a tree ----

/// One piece of a template: `Text`, `Output` (`{{ }}`), or a tag.
#[derive(Debug, Clone)]
enum Node {
    Text(String),
    Output(String),
    Assign(String, String),
    /// `if`/`unless` and their `elsif` branches: (condition, negated, body); the `else` body last.
    If(Vec<(String, bool, Vec<Node>)>, Vec<Node>),
    /// `case`: the subject, the `when` branches (their values, a body), the `else` body.
    Case(String, Vec<(Vec<String>, Vec<Node>)>, Vec<Node>),
    /// `for var in list [limit: n] [offset: n] [reversed]`, its body and its `else` body (an empty list).
    For { var: String, list: String, limit: Option<String>, offset: Option<String>, reversed: bool, body: Vec<Node>, empty: Vec<Node> },
    Capture(String, Vec<Node>),
    Break,
    Continue,
    /// `cycle [group:] a, b, ...`: the group's key and the values.
    Cycle(String, Vec<String>),
    /// `increment name` (+1, prints the value before) / `decrement name` (-1, prints the value after).
    Counter(String, i64),
    /// `tablerow var in list [cols: n] [limit: n] [offset: n]`.
    Tablerow { var: String, list: String, cols: Option<String>, limit: Option<String>, offset: Option<String>, body: Vec<Node> },
    /// A tag Flow saves and fails at run (`render`), with the step's error.
    Fail(String),
}

thread_local! {
    /// The template's registers, as Ruby's Liquid keeps them apart from the variables: `cycle`'s positions and
    /// `increment`/`decrement`'s counters (`{% assign k = 10 %}{% increment k %}` prints 0).
    static REGISTERS: std::cell::RefCell<(std::collections::HashMap<String, usize>, std::collections::HashMap<String, i64>)> = std::cell::RefCell::default();
}

/// A token: text, an output, or a tag (its inner text, trimmed).
enum Tok {
    Text(String),
    Output(String),
    Tag(String),
}

/// Splits a template into tokens; `{{-`/`-}}`/`{%-`/`-%}` strip the whitespace beside them (Shopify's Liquid). An
/// unclosed `{{` or `{%` is text, as Flowcal 0.1 left it.
fn tokens(t: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = vec![];
    let mut rest = t;
    let mut trim_next = false;
    loop {
        let (o, g) = (rest.find("{{"), rest.find("{%"));
        let (start, is_output) = match (o, g) {
            (Some(o), Some(g)) => if o < g { (o, true) } else { (g, false) },
            (Some(o), None) => (o, true),
            (None, Some(g)) => (g, false),
            (None, None) => break,
        };
        let close = if is_output { "}}" } else { "%}" };
        let Some(end) = rest[start + 2..].find(close) else { break };
        let mut text = &rest[..start];
        if trim_next {
            text = text.trim_start();
        }
        let raw_inner = &rest[start + 2..start + 2 + end];
        if raw_inner.starts_with('-') {
            text = text.trim_end();
        }
        trim_next = raw_inner.ends_with('-');
        if !text.is_empty() {
            out.push(Tok::Text(text.to_string()));
        }
        let inner = raw_inner.strip_prefix('-').unwrap_or(raw_inner);
        let inner = inner.strip_suffix('-').unwrap_or(inner);
        rest = &rest[start + 2 + end + 2..];
        if is_output {
            out.push(Tok::Output(inner.to_string()));
            continue;
        }
        let tag = inner.trim();
        // `raw` and `comment` take everything up to their end tag as it is.
        let word = tag.split_whitespace().next().unwrap_or("");
        // `{% liquid %}`: one tag per line, `#` lines and `comment` ... `endcomment` lines left out [V stress 11-23,
        // fixtures/stress/l2-liquid/runs/s1c.stepruns.json step 12].
        if word == "liquid" {
            let mut in_comment = false;
            for line in tag["liquid".len()..].lines().map(str::trim).filter(|l| !l.is_empty()) {
                let w = line.split_whitespace().next().unwrap_or("");
                match w {
                    "comment" => in_comment = true,
                    "endcomment" => in_comment = false,
                    _ if in_comment || w.starts_with('#') => {}
                    _ => out.push(Tok::Tag(line.to_string())),
                }
            }
            continue;
        }
        if word == "raw" || word == "comment" {
            let end_tag = format!("end{word}");
            let mut search = 0;
            let found = loop {
                let Some(i) = rest[search..].find("{%") else { break None };
                let at = search + i;
                let Some(j) = rest[at + 2..].find("%}") else { break None };
                let inner = rest[at + 2..at + 2 + j].trim_matches(|c: char| c == '-' || c.is_whitespace());
                if inner == end_tag {
                    break Some((at, at + 2 + j + 2, rest[at + 2..at + 2 + j].ends_with('-')));
                }
                search = at + 2;
            };
            match found {
                Some((a, b, trim)) => {
                    if word == "raw" && a > 0 {
                        out.push(Tok::Text(rest[..a].to_string()));
                    }
                    rest = &rest[b..];
                    trim_next = trim;
                }
                None => {
                    out.push(Tok::Tag(tag.to_string()));
                    rest = "";
                }
            }
            continue;
        }
        out.push(Tok::Tag(tag.to_string()));
    }
    let mut text = rest;
    if trim_next {
        text = text.trim_start();
    }
    if !text.is_empty() {
        out.push(Tok::Text(text.to_string()));
    }
    out
}

fn parse(t: &str) -> Result<Vec<Node>> {
    let toks = tokens(t);
    let mut i = 0;
    let (nodes, end) = block(&toks, &mut i, &[])?;
    if let Some(e) = end {
        return error(format!("Liquid: unexpected {{% {e} %}}"));
    }
    Ok(nodes)
}

fn split_word(tag: &str) -> (&str, &str) {
    let tag = tag.trim();
    match tag.find(char::is_whitespace) {
        Some(i) => (&tag[..i], tag[i..].trim()),
        None => (tag, ""),
    }
}

/// Parses nodes until one of `ends` (a tag word); returns the nodes and the end tag met (its full text), or None at
/// the end of the template.
fn block(toks: &[Tok], i: &mut usize, ends: &[&str]) -> Result<(Vec<Node>, Option<String>)> {
    let mut nodes = vec![];
    while *i < toks.len() {
        let tok = &toks[*i];
        *i += 1;
        let tag = match tok {
            Tok::Text(t) => {
                nodes.push(Node::Text(t.clone()));
                continue;
            }
            Tok::Output(e) => {
                nodes.push(Node::Output(e.clone()));
                continue;
            }
            Tok::Tag(t) => t.as_str(),
        };
        let (word, rest) = split_word(tag);
        if ends.contains(&word) {
            return Ok((nodes, Some(tag.to_string())));
        }
        match word {
            "assign" => {
                let Some((name, expr)) = rest.split_once('=').map(|(n, e)| (n.trim(), e)).filter(|(n, e)| is_name(n) && !e.trim().is_empty()) else {
                    return error(format!("Liquid: {{% {tag} %}} (assign name = value)"));
                };
                nodes.push(Node::Assign(name.to_string(), expr.to_string()));
            }
            "if" | "unless" => {
                let mut branches = vec![(rest.to_string(), word == "unless", vec![])];
                let end = if word == "if" { "endif" } else { "endunless" };
                let mut otherwise = vec![];
                loop {
                    let (body, met) = block(toks, i, &["elsif", "else", end])?;
                    let Some(met) = met else { return error(format!("Liquid: {{% {word} %}} without {{% {end} %}}")) };
                    branches.last_mut().expect("one branch").2 = body;
                    let (w, r) = split_word(&met);
                    match w {
                        "elsif" => branches.push((r.to_string(), false, vec![])),
                        "else" => {
                            let (body, met) = block(toks, i, &[end])?;
                            if met.is_none() {
                                return error(format!("Liquid: {{% {word} %}} without {{% {end} %}}"));
                            }
                            otherwise = body;
                            break;
                        }
                        _ => break,
                    }
                }
                nodes.push(Node::If(branches, otherwise));
            }
            "case" => {
                // Text between `case` and the first `when` is dropped, as Shopify's Liquid does.
                let (_, mut met) = block(toks, i, &["when", "else", "endcase"])?;
                let mut whens = vec![];
                let mut otherwise = vec![];
                loop {
                    let Some(m) = met.clone() else { return error("Liquid: {% case %} without {% endcase %}") };
                    let (w, r) = split_word(&m);
                    match w {
                        "when" => {
                            let values = split_outside(&r.replace(" or ", ","), ',').into_iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
                            let (body, m2) = block(toks, i, &["when", "else", "endcase"])?;
                            whens.push((values, body));
                            met = m2;
                        }
                        "else" => {
                            let (body, m2) = block(toks, i, &["endcase"])?;
                            if m2.is_none() {
                                return error("Liquid: {% case %} without {% endcase %}");
                            }
                            otherwise = body;
                            break;
                        }
                        _ => break,
                    }
                }
                nodes.push(Node::Case(rest.to_string(), whens, otherwise));
            }
            "for" | "tablerow" => {
                let mut words = rest.split_whitespace();
                let (Some(var), Some("in")) = (words.next(), words.next()) else {
                    return error(format!("Liquid: {{% {tag} %}} ({word} item in list)"));
                };
                if !is_name(var) {
                    return error(format!("Liquid: {{% {tag} %}} ({word} item in list)"));
                }
                let after_in = rest.splitn(2, " in ").nth(1).unwrap_or("").trim();
                // The list runs to the first parameter: `limit:`, `offset:`, `reversed` (`cols:` for tablerow).
                let (list, params) = match after_in.find(|c: char| c.is_whitespace()) {
                    Some(k) if !after_in.starts_with('(') => (after_in[..k].to_string(), after_in[k..].to_string()),
                    _ if after_in.starts_with('(') => match after_in.find(')') {
                        Some(k) => (after_in[..=k].to_string(), after_in[k + 1..].to_string()),
                        None => return error(format!("Liquid: {{% {tag} %}}")),
                    },
                    _ => (after_in.to_string(), String::new()),
                };
                let (mut limit, mut offset, mut reversed, mut cols) = (None, None, false, None);
                let params = params.replace(',', " ");
                let mut ps = params.split_whitespace().peekable();
                while let Some(p) = ps.next() {
                    let (key, val) = match p.split_once(':') {
                        Some((k, v)) if v.is_empty() => (k.to_string(), ps.next().unwrap_or("").to_string()),
                        Some((k, v)) => (k.to_string(), v.to_string()),
                        None => (p.to_string(), String::new()),
                    };
                    match key.as_str() {
                        "reversed" if word == "for" => reversed = true,
                        "cols" if word == "tablerow" => cols = Some(val),
                        "limit" => limit = Some(val),
                        "offset" => offset = Some(val),
                        other => return not_covered(format!("Liquid: {word} parameter {other}")),
                    }
                }
                if word == "tablerow" {
                    let (body, met) = block(toks, i, &["endtablerow"])?;
                    if met.is_none() {
                        return error("Liquid: {% tablerow %} without {% endtablerow %}");
                    }
                    nodes.push(Node::Tablerow { var: var.to_string(), list, cols, limit, offset, body });
                    continue;
                }
                let (body, met) = block(toks, i, &["else", "endfor"])?;
                let Some(met) = met else { return error("Liquid: {% for %} without {% endfor %}") };
                let empty = if split_word(&met).0 == "else" {
                    let (e, m2) = block(toks, i, &["endfor"])?;
                    if m2.is_none() {
                        return error("Liquid: {% for %} without {% endfor %}");
                    }
                    e
                } else {
                    vec![]
                };
                nodes.push(Node::For { var: var.to_string(), list, limit, offset, reversed, body, empty });
            }
            "capture" => {
                if !is_name(rest) {
                    return error(format!("Liquid: {{% {tag} %}} (capture name)"));
                }
                let (body, met) = block(toks, i, &["endcapture"])?;
                if met.is_none() {
                    return error("Liquid: {% capture %} without {% endcapture %}");
                }
                nodes.push(Node::Capture(rest.to_string(), body));
            }
            "break" => nodes.push(Node::Break),
            "continue" => nodes.push(Node::Continue),
            // An inline comment `{% # ... %}` [V stress 11-23, fixtures/stress/l2-liquid/runs/s1c.stepruns.json step 9].
            w if w.starts_with('#') => {}
            // `echo expr` is `{{ expr }}` [V s1c step 12].
            "echo" => nodes.push(Node::Output(rest.to_string())),
            // `cycle "a", "b"` and `cycle "group": "a", "b"` [V s1c step 10].
            "cycle" => {
                let parts = split_outside(rest, ':');
                let (key, values) = if parts.len() > 1 { (parts[0].trim().to_string(), parts[1..].join(":")) } else { (rest.to_string(), rest.to_string()) };
                let values: Vec<String> = split_outside(&values, ',').into_iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
                if values.is_empty() {
                    return error(format!("Liquid: {{% {tag} %}} (cycle values)"));
                }
                nodes.push(Node::Cycle(key, values));
            }
            // Counters apart from `assign` [V s1c step 11: `012|-1-2|10-0-10`].
            "increment" | "decrement" if is_name(rest) => nodes.push(Node::Counter(rest.to_string(), if word == "increment" { 1 } else { -1 })),
            // Flow saves `render`, then the run fails [V stress 11-23, runs/s1e.stepruns.json step 2].
            "render" => nodes.push(Node::Fail("Liquid error: This liquid context does not allow includes.".into())),
            // A comment or raw whose end tag is missing, an end tag with no opening, or any other tag (include...):
            // not covered, never a silent pass.
            "comment" | "raw" => return error(format!("Liquid: {{% {word} %}} without {{% end{word} %}}")),
            w if w.starts_with("end") || w == "else" || w == "elsif" || w == "when" => return error(format!("Liquid: unexpected {{% {tag} %}}")),
            _ => return not_covered(format!("Liquid tag {{% {word} %}} in Flowcal")),
        }
    }
    Ok((nodes, None))
}

// ---- Evaluation ----

enum Flow {
    Normal,
    Break,
    Continue,
}

/// A template gives at most this many loop iterations in all [I: Flow's limit not read]; a runaway is an error.
const MAX_ITERATIONS: usize = 100_000;

fn eval(nodes: &[Node], scope: &mut Value, out: &mut String, iterations: &mut usize) -> Result<Flow> {
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Output(e) => {
                let v = expression(e, scope)?;
                match &v {
                    // A list of texts prints its items glued (`{{ order.tags }}` -> `agent-teststable-cove-k0xg`)
                    // [V stress 11-23, fixtures/stress/l2-liquid/runs/s3.stepruns.json step 9]. Other lists were not
                    // seen printed: the store refuses a list of objects at save (NON_PRIMITIVE [V l2 s4b step 8]).
                    Value::Array(a) if a.iter().all(Value::is_string) => out.push_str(&a.iter().map(s).collect::<String>()),
                    Value::Array(_) => return error("a list in an output: Flow Liquid can't output a list of objects or numbers (loop over it, or `| join`) [doc .../reference/variables]"),
                    // An object is refused at save (CONFIG_FIELD_NON_PRIMITIVE_ERROR [V stress 11-23, l2 s4 save]).
                    Value::Object(_) => return error("an object in an output: Flow refuses it at save (CONFIG_FIELD_NON_PRIMITIVE_ERROR); output one of its fields [doc .../reference/variables]"),
                    Value::Null => {}
                    _ => out.push_str(&s(&v)),
                }
            }
            Node::Assign(name, e) => {
                let v = expression(e, scope)?;
                scope[name.as_str()] = v;
            }
            Node::Capture(name, body) => {
                let mut inner = String::new();
                let f = eval(body, scope, &mut inner, iterations)?;
                scope[name.as_str()] = Value::String(inner);
                if !matches!(f, Flow::Normal) {
                    return Ok(f);
                }
            }
            Node::If(branches, otherwise) => {
                let mut body = otherwise;
                for (cond, negated, b) in branches {
                    if condition(cond, scope)? != *negated {
                        body = b;
                        break;
                    }
                }
                let f = eval(body, scope, out, iterations)?;
                if !matches!(f, Flow::Normal) {
                    return Ok(f);
                }
            }
            Node::Case(subject, whens, otherwise) => {
                let v = expression(subject, scope)?;
                let mut matched = false;
                for (values, body) in whens {
                    let mut hit = false;
                    for w in values {
                        if equal(&v, &literal(w, scope)?) {
                            hit = true;
                        }
                    }
                    if hit {
                        matched = true;
                        let f = eval(body, scope, out, iterations)?;
                        if !matches!(f, Flow::Normal) {
                            return Ok(f);
                        }
                    }
                }
                if !matched {
                    let f = eval(otherwise, scope, out, iterations)?;
                    if !matches!(f, Flow::Normal) {
                        return Ok(f);
                    }
                }
            }
            Node::For { var, list, limit, offset, reversed, body, empty } => {
                let mut items = match list_value(list, scope)? {
                    Value::Array(a) => a,
                    Value::Null => vec![],
                    // A hash iterates as [key, value] pairs, a string as itself, in Shopify's Liquid [I].
                    Value::Object(m) => m.into_iter().map(|(k, v)| json!([k, v])).collect(),
                    v => vec![v],
                };
                let off = match offset {
                    Some(o) => to_number(&literal(o, scope)?).max(0.0) as usize,
                    None => 0,
                };
                items = items.into_iter().skip(off).collect();
                if let Some(l) = limit {
                    let l = to_number(&literal(l, scope)?).max(0.0) as usize;
                    items.truncate(l);
                }
                if *reversed {
                    items.reverse();
                }
                if items.is_empty() {
                    let f = eval(empty, scope, out, iterations)?;
                    if !matches!(f, Flow::Normal) {
                        return Ok(f);
                    }
                    continue;
                }
                let saved_var = scope.get(var.as_str()).cloned();
                let saved_loop = scope.get("forloop").cloned();
                let n = items.len();
                for (k, item) in items.into_iter().enumerate() {
                    *iterations += 1;
                    if *iterations > MAX_ITERATIONS {
                        return error(format!("Liquid: more than {MAX_ITERATIONS} loop iterations"));
                    }
                    scope[var.as_str()] = item;
                    // `parentloop`: the enclosing loop's forloop, nil at the top [V stress 11-23,
                    // fixtures/stress/l2-liquid/runs/s2.stepruns.json step 6].
                    let parent = saved_loop.clone().unwrap_or(Value::Null);
                    scope["forloop"] = json!({ "index": k + 1, "index0": k, "rindex": n - k, "rindex0": n - k - 1, "first": k == 0, "last": k + 1 == n, "length": n, "parentloop": parent });
                    match eval(body, scope, out, iterations)? {
                        Flow::Break => break,
                        Flow::Continue | Flow::Normal => {}
                    }
                }
                // The loop variable and forloop are the loop's; an assign inside the loop stays (Shopify's Liquid).
                restore(scope, var, saved_var);
                restore(scope, "forloop", saved_loop);
            }
            Node::Break => return Ok(Flow::Break),
            Node::Continue => return Ok(Flow::Continue),
            Node::Fail(e) => return error(e.clone()),
            Node::Cycle(key, values) => {
                let at = REGISTERS.with(|r| {
                    let mut r = r.borrow_mut();
                    let p = r.0.entry(key.clone()).or_insert(0);
                    let at = *p % values.len();
                    *p = (at + 1) % values.len();
                    at
                });
                let v = expression(&values[at], scope)?;
                out.push_str(&match &v {
                    Value::Array(a) => a.iter().map(s).collect::<String>(),
                    x => s(x),
                });
            }
            Node::Counter(name, delta) => {
                let shown = REGISTERS.with(|r| {
                    let mut r = r.borrow_mut();
                    let c = r.1.entry(name.clone()).or_insert(0);
                    if *delta > 0 {
                        *c += 1;
                        *c - 1
                    } else {
                        *c -= 1;
                        *c
                    }
                });
                out.push_str(&shown.to_string());
            }
            // Ruby's Liquid TableRow: `<tr class="rowN">` rows of `cols` cells `<td class="colN">`, `tablerowloop`
            // [doc github.com/Shopify/liquid lib/liquid/tags/table_row.rb]. Flow's save refuses a body that names the
            // loop variable [V stress 11-23, runs s1b step 18, s4c steps 2-3]; validate sees it as an unknown name.
            Node::Tablerow { var, list, cols, limit, offset, body } => {
                let items = match list_value(list, scope)? {
                    Value::Array(a) => a,
                    Value::Null => vec![],
                    v => vec![v],
                };
                let off = match offset {
                    Some(o) => to_number(&literal(o, scope)?).max(0.0) as usize,
                    None => 0,
                };
                let mut items: Vec<Value> = items.into_iter().skip(off).collect();
                if let Some(l) = limit {
                    items.truncate(to_number(&literal(l, scope)?).max(0.0) as usize);
                }
                let n = items.len();
                let cols = match cols {
                    Some(c) => to_number(&literal(c, scope)?).max(0.0) as usize,
                    None => n,
                };
                let saved_var = scope.get(var.as_str()).cloned();
                let saved_loop = scope.get("tablerowloop").cloned();
                out.push_str("<tr class=\"row1\">\n");
                let (mut col, mut row) = (1usize, 1usize);
                for (k, item) in items.into_iter().enumerate() {
                    *iterations += 1;
                    if *iterations > MAX_ITERATIONS {
                        return error(format!("Liquid: more than {MAX_ITERATIONS} loop iterations"));
                    }
                    scope[var.as_str()] = item;
                    let col_last = col == cols;
                    scope["tablerowloop"] = json!({ "col": col, "col0": col - 1, "col_first": col == 1, "col_last": col_last, "row": row, "index": k + 1, "index0": k, "rindex": n - k, "rindex0": n - k - 1, "first": k == 0, "last": k + 1 == n, "length": n });
                    out.push_str(&format!("<td class=\"col{col}\">"));
                    let f = eval(body, scope, out, iterations)?;
                    out.push_str("</td>");
                    if matches!(f, Flow::Break) {
                        break;
                    }
                    if col_last && k + 1 != n {
                        out.push_str(&format!("</tr>\n<tr class=\"row{}\">", row + 1));
                    }
                    if col_last {
                        col = 1;
                        row += 1;
                    } else {
                        col += 1;
                    }
                }
                out.push_str("</tr>\n");
                restore(scope, var, saved_var);
                restore(scope, "tablerowloop", saved_loop);
            }
        }
    }
    Ok(Flow::Normal)
}

fn restore(scope: &mut Value, key: &str, saved: Option<Value>) {
    if let Value::Object(m) = scope {
        match saved {
            Some(v) => {
                m.insert(key.to_string(), v);
            }
            None => {
                m.remove(key);
            }
        }
    }
}

/// A for loop's list: a path, or a range `(a..b)` of integers.
fn list_value(list: &str, scope: &Value) -> Result<Value> {
    let t = list.trim();
    if let Some(inner) = t.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        let Some((a, b)) = inner.split_once("..") else { return error(format!("Liquid: range {t}")) };
        let (a, b) = (to_number(&literal(a, scope)?), to_number(&literal(b, scope)?));
        if !a.is_finite() || !b.is_finite() {
            return error(format!("Liquid: range {t}"));
        }
        let (a, b) = (a.trunc() as i64, b.trunc() as i64);
        if b - a > MAX_ITERATIONS as i64 {
            return error(format!("Liquid: range {t} is too long"));
        }
        return Ok(Value::Array((a..=b).map(|x| json!(x)).collect()));
    }
    expression(t, scope)
}

/// A condition: comparisons joined by `and`/`or`, evaluated right to left as Shopify's Liquid does (`a or b and c`
/// is `a or (b and c)`); no parentheses. Truthy is anything but nil and false.
fn condition(cond: &str, scope: &Value) -> Result<bool> {
    let words = split_words(cond);
    // Find the first `and`/`or` outside quotes; the rest is evaluated first (right to left).
    for (k, w) in words.iter().enumerate() {
        if w == "and" || w == "or" {
            // Left first, short-circuit (Ruby's Condition#evaluate): a comparison that would fail is not reached.
            let left = comparison(&words[..k].join(" "), scope)?;
            if (w == "and" && !left) || (w == "or" && left) {
                return Ok(left);
            }
            return condition(&words[k + 1..].join(" "), scope);
        }
    }
    comparison(cond, scope)
}

/// Words outside quotes (a quoted text stays one word with its quotes).
fn split_words(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut q: Option<char> = None;
    for ch in s.chars() {
        if let Some(qc) = q {
            cur.push(ch);
            if ch == qc {
                q = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            q = Some(ch);
            cur.push(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(ch);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

const OPERATORS: [&str; 8] = ["==", "!=", "<>", "<=", ">=", "<", ">", "contains"];

fn comparison(c: &str, scope: &Value) -> Result<bool> {
    let words = split_words(c);
    if words.is_empty() {
        return error("Liquid: an empty condition");
    }
    // `a==b` without spaces: split on the operator.
    let words = if words.len() == 1 {
        match OPERATORS.iter().filter(|o| **o != "contains").find_map(|o| words[0].find(o).map(|i| (i, *o))) {
            Some((i, o)) if i > 0 => vec![words[0][..i].to_string(), o.to_string(), words[0][i + o.len()..].to_string()],
            _ => words,
        }
    } else {
        words
    };
    match words.len() {
        1 => Ok(truthy(&operand(&words[0], scope)?)),
        3 if OPERATORS.contains(&words[1].as_str()) => {
            let (op, lw, rw) = (words[1].as_str(), &words[0], &words[2]);
            // `x == empty` / `x == blank`: Shopify's Liquid compares with emptiness.
            for (w, other) in [(rw, lw), (lw, rw)] {
                if w == "empty" || w == "blank" {
                    let v = operand(other, scope)?;
                    let is = if w == "empty" { is_empty(&v) } else { is_blank(&v) };
                    return match op {
                        "==" => Ok(is),
                        "!=" | "<>" => Ok(!is),
                        _ => Ok(false),
                    };
                }
            }
            let (l, r) = (operand(lw, scope)?, operand(rw, scope)?);
            compare(op, &l, &r)
        }
        _ => not_covered(format!("Liquid condition \"{c}\"")),
    }
}

/// A condition's operand: a literal or a path, no filters (Liquid allows none in a condition).
fn operand(w: &str, scope: &Value) -> Result<Value> {
    if w.contains('|') {
        return error(format!("a filter in a condition: \"{w}\": Liquid takes none there (assign it first)"));
    }
    literal(w, scope)
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.trim().is_empty(),
        _ => is_empty(v),
    }
}

/// Equality as Liquid's: numbers by value (1 == 1.0), everything else as JSON.
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

fn compare(op: &str, l: &Value, r: &Value) -> Result<bool> {
    Ok(match op {
        "==" => equal(l, r),
        "!=" | "<>" => !equal(l, r),
        "contains" => match (l, r) {
            (Value::String(s), _) if !r.is_null() => s.contains(&js_string(r)),
            (Value::Array(a), _) => a.iter().any(|x| equal(x, r)),
            _ => false,
        },
        _ => {
            let ord = match (l, r) {
                // Numbers by value, an Integer against a Float too (a Money amount, a count) [V stress 11-23,
                // fixtures/stress/l2-liquid/runs/s3.stepruns.json step 10, s6.stepruns.json step 2].
                (Value::Number(x), Value::Number(y)) => num_cmp(x, y),
                (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
                // A text against a number fails the step with Ruby's ArgumentError [V stress 11-23,
                // runs/s1c.stepruns.json step 16: "comparison of String with 100 failed"; s6 step 3: "comparison of
                // Float with String failed"].
                (Value::String(_), Value::Number(_)) | (Value::Number(_), Value::String(_)) => {
                    return error(format!("Liquid error: comparison of {} with {} failed", ruby_class(l), ruby_inspect_or_class(r)));
                }
                // nil, true/false, a list or an object: Ruby's Liquid compares nothing, so false.
                _ => None,
            };
            match (op, ord) {
                ("<", Some(o)) => o.is_lt(),
                (">", Some(o)) => o.is_gt(),
                ("<=", Some(o)) => o.is_le(),
                (">=", Some(o)) => o.is_ge(),
                _ => false,
            }
        }
    })
}

/// Two JSON numbers in order: as integers when both are (a u64 id beyond f64's precision included), else as floats.
fn num_cmp(x: &serde_json::Number, y: &serde_json::Number) -> Option<std::cmp::Ordering> {
    match (x.as_i64().map(i128::from).or(x.as_u64().map(i128::from)), y.as_i64().map(i128::from).or(y.as_u64().map(i128::from))) {
        (Some(a), Some(b)) if !x.is_f64() && !y.is_f64() => Some(a.cmp(&b)),
        _ => x.as_f64().partial_cmp(&y.as_f64()),
    }
}

/// A value's Ruby class name in Liquid (`String`, `Integer`, `Float`).
fn ruby_class(v: &Value) -> &'static str {
    match v {
        Value::Number(n) if n.is_f64() => "Float",
        Value::Number(_) => "Integer",
        Value::String(_) => "String",
        Value::Null => "NilClass",
        Value::Bool(true) => "TrueClass",
        Value::Bool(false) => "FalseClass",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

/// Ruby's `rb_cmperr`: an immediate value (an Integer, a Float) is shown as it prints, anything else by its class.
fn ruby_inspect_or_class(v: &Value) -> String {
    match v {
        Value::Number(_) => s(v),
        _ => ruby_class(v).to_string(),
    }
}

/// The for loops of a template: (item name, the list's path), outer loops first. The trigger's loader reads
/// `item.field` as `list.field` (tasks/load.rs). A template that does not parse gives none.
pub fn for_aliases(t: &str) -> Vec<(String, String)> {
    fn walk(nodes: &[Node], out: &mut Vec<(String, String)>) {
        for n in nodes {
            match n {
                Node::For { var, list, body, empty, .. } => {
                    let list = list.split('|').next().unwrap_or("").trim().to_string();
                    // An inner loop over an outer item: its path through the outer list.
                    let resolved = match list.split_once('.') {
                        Some((head, tail)) => match out.iter().rev().find(|(v, _)| v == head) {
                            Some((_, p)) => format!("{p}.{tail}"),
                            None => list.clone(),
                        },
                        None => out.iter().rev().find(|(v, _)| *v == list).map_or(list.clone(), |(_, p)| p.clone()),
                    };
                    out.push((var.clone(), resolved));
                    walk(body, out);
                    walk(empty, out);
                }
                Node::If(bs, e) => {
                    bs.iter().for_each(|(_, _, b)| walk(b, out));
                    walk(e, out);
                }
                Node::Case(_, ws, e) => {
                    ws.iter().for_each(|(_, b)| walk(b, out));
                    walk(e, out);
                }
                Node::Capture(_, b) => walk(b, out),
                // `assign f = order.lineItems | first` (or `| sort: "x" | last`, `| where: "k", v`): `f` is an item of
                // the list, so `f.field` reads `order.lineItems.field` [V stress 11-23, l2-liquid runs/s3.stepruns.json
                // step 1 loads `variantTitle`].
                Node::Assign(var, e) => {
                    let mut parts = e.split('|').map(str::trim);
                    let list = parts.next().unwrap_or("");
                    let keeps_items = |f: &str| {
                        let name = f.split(':').next().unwrap_or("").trim();
                        matches!(name, "first" | "last" | "sort" | "sort_natural" | "where" | "reject" | "reverse" | "uniq" | "compact")
                    };
                    let path_like = !list.is_empty() && list.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                    if path_like && e.contains('|') && parts.all(keeps_items) {
                        let resolved = match list.split_once('.') {
                            Some((head, tail)) => out.iter().rev().find(|(v, _)| v == head).map_or(list.to_string(), |(_, p)| format!("{p}.{tail}")),
                            None => out.iter().rev().find(|(v, _)| v == list).map_or(list.to_string(), |(_, p)| p.clone()),
                        };
                        out.push((var.clone(), resolved));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    if let Ok(nodes) = parse(t) {
        walk(&nodes, &mut out);
    }
    out
}

/// The variable roots a template reads that it does not define itself (assign, capture, a for loop's item and
/// `forloop` inside it), for the save-time pass (validate.rs). Literals and quoted texts are not names.
pub fn free_names(t: &str) -> Result<Vec<String>> {
    fn add(expr: &str, known: &[String], out: &mut Vec<String>) {
        for r in expr_roots(expr) {
            if !known.contains(&r) && !out.contains(&r) {
                out.push(r);
            }
        }
    }
    fn cond_roots(c: &str, known: &[String], out: &mut Vec<String>) {
        for w in split_words(c) {
            if w == "and" || w == "or" || OPERATORS.contains(&w.as_str()) {
                continue;
            }
            add(&w, known, out);
        }
    }
    fn walk(nodes: &[Node], known: &mut Vec<String>, out: &mut Vec<String>) {
        for n in nodes {
            match n {
                Node::Text(_) | Node::Break | Node::Continue | Node::Counter(..) | Node::Fail(_) => {}
                Node::Cycle(_, vals) => vals.iter().for_each(|v| add(v, known, out)),
                // The store refuses a tablerow body that names its loop variable (`"i" is invalid` [V stress 11-23,
                // l2-liquid s1b step 18]): the variable stays unknown inside it.
                Node::Tablerow { list, cols, limit, offset, body, .. } => {
                    let l = list.trim();
                    match l.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
                        Some(range) => range.split("..").for_each(|x| add(x, known, out)),
                        None => add(l, known, out),
                    }
                    cols.iter().chain(limit.iter()).chain(offset.iter()).for_each(|x| add(x, known, out));
                    walk(body, known, out);
                }
                Node::Output(e) => add(e, known, out),
                Node::Assign(name, e) => {
                    add(e, known, out);
                    known.push(name.clone());
                }
                Node::Capture(name, b) => {
                    walk(b, known, out);
                    known.push(name.clone());
                }
                Node::If(bs, e) => {
                    for (c, _, b) in bs {
                        cond_roots(c, known, out);
                        walk(b, known, out);
                    }
                    walk(e, known, out);
                }
                Node::Case(s, ws, e) => {
                    add(s, known, out);
                    for (vals, b) in ws {
                        vals.iter().for_each(|v| add(v, known, out));
                        walk(b, known, out);
                    }
                    walk(e, known, out);
                }
                Node::For { var, list, limit, offset, body, empty, .. } => {
                    let l = list.trim();
                    match l.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
                        Some(range) => range.split("..").for_each(|x| add(x, known, out)),
                        None => add(l, known, out),
                    }
                    limit.iter().chain(offset.iter()).for_each(|x| add(x, known, out));
                    let mut inner = known.clone();
                    inner.push(var.clone());
                    inner.push("forloop".into());
                    walk(body, &mut inner, out);
                    // Names assigned inside the loop are known after it.
                    for k in inner {
                        if !known.contains(&k) && k != *var && k != "forloop" {
                            known.push(k);
                        }
                    }
                    walk(empty, known, out);
                }
            }
        }
    }
    let nodes = parse(t)?;
    let mut out = vec![];
    walk(&nodes, &mut vec![], &mut out);
    Ok(out)
}

const LITERALS: [&str; 6] = ["true", "false", "nil", "null", "empty", "blank"];

/// The variable roots an expression reads: its first operand and the filters' arguments; not quoted texts, numbers
/// or literals.
fn expr_roots(expr: &str) -> Vec<String> {
    let parts = split_outside(expr, '|');
    let mut operands: Vec<String> = vec![parts[0].trim().to_string()];
    for f in &parts[1..] {
        if let Some((_, args)) = f.split_once(':') {
            // A keyword argument (`allow_false: true`) reads only its value.
            operands.extend(split_outside(args, ',').iter().map(|a| match split_outside(a, ':').as_slice() {
                [k, v] if is_name(k.trim()) => v.trim().to_string(),
                _ => a.trim().to_string(),
            }));
        }
    }
    let mut out = vec![];
    for o in operands {
        let first = o.chars().next().unwrap_or(' ');
        let root: String = o.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if root.is_empty() || !(first.is_ascii_alphabetic() || first == '_') || LITERALS.contains(&root.as_str()) {
            continue;
        }
        out.push(root);
    }
    out
}

fn is_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_') && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// Splits on a separator outside quotes.
fn split_outside(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut q: Option<char> = None;
    for ch in s.chars() {
        if let Some(qc) = q {
            cur.push(ch);
            if ch == qc {
                q = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            q = Some(ch);
            cur.push(ch);
            continue;
        }
        if ch == sep {
            out.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(ch);
    }
    out.push(cur);
    out
}

pub fn expression(expr: &str, env: &Value) -> Result<Value> {
    let parts = split_outside(expr, '|');
    let mut v = literal(&parts[0], env)?;
    for f in &parts[1..] {
        let (name, raw) = match f.find(':') {
            Some(i) => (f[..i].trim(), split_outside(&f[i + 1..], ',')),
            None => (f.trim(), vec![]),
        };
        // A keyword argument `name: value` (`default: "d", allow_false: true` [V stress 11-23,
        // fixtures/stress/l2-liquid/runs/s1c.stepruns.json step 4]).
        let mut args = vec![];
        let mut keywords = vec![];
        for a in &raw {
            match split_outside(a, ':').as_slice() {
                [k, val] if is_name(k.trim()) => keywords.push((k.trim().to_string(), literal(val, env)?)),
                _ => args.push(literal(a, env)?),
            }
        }
        let mut keep_false = false;
        for (k, kv) in &keywords {
            match (name, k.as_str()) {
                ("default", "allow_false") => keep_false = truthy(kv),
                _ => return not_covered(format!("filter {name} with the keyword argument {k}")),
            }
        }
        if keep_false && v == Value::Bool(false) {
            continue;
        }
        v = filter(name, v, &args)?;
    }
    Ok(v)
}

fn literal(tok: &str, env: &Value) -> Result<Value> {
    let t = tok.trim();
    if t.len() >= 2 && ((t.starts_with('\'') && t.ends_with('\'')) || (t.starts_with('"') && t.ends_with('"'))) {
        return Ok(Value::String(t[1..t.len() - 1].to_string()));
    }
    let numeric = {
        let body = t.strip_prefix('-').unwrap_or(t);
        let (int, frac) = body.split_once('.').map_or((body, None), |(a, b)| (a, Some(b)));
        !int.is_empty() && int.chars().all(|c| c.is_ascii_digit()) && frac.is_none_or(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit()))
    };
    // Ruby's Liquid: `7` is an Integer, `7.0` a Float, and a Float stays one (`{{ 1.0 | plus: 1 }}` is "2.0")
    // [V wave 6, runs/liq-numbers.stepruns.json].
    if numeric {
        if !t.contains('.') {
            if let Ok(i) = t.parse::<i64>() {
                return Ok(json!(i));
            }
        }
        return Ok(float(t.parse::<f64>().unwrap_or(f64::NAN)));
    }
    Ok(match t {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "nil" | "null" => Value::Null,
        _ => lookup(env, t)?,
    })
}

fn lookup(env: &Value, path: &str) -> Result<Value> {
    // Both refused by Flow Liquid [doc help.shopify.com .../reference/variables: no list indexes; `| size`, not
    // `.size`]: Flow's refusals, so errors, not Flowcal's edge.
    if path.contains('[') {
        return error(format!("index access in \"{path}\": Flow Liquid has no list indexes"));
    }
    let parts: Vec<&str> = path.split('.').collect();
    if parts.last() == Some(&"size") {
        return error(format!("\".size\" in \"{path}\": Flow Liquid takes `| size`"));
    }
    let mut v = env.clone();
    for p in parts {
        if v.is_null() {
            return Ok(Value::Null);
        }
        let has = matches!(&v, Value::Object(m) if m.contains_key(p));
        if p.contains('_') && !has {
            return not_covered(format!("snake_case name \"{p}\" (Flow uses the GraphQL camelCase names)"));
        }
        v = match &v {
            Value::Object(m) => m.get(p).cloned().unwrap_or(Value::Null),
            // Refused at save on the store (`"first" is invalid`, `"order.tags.first" is invalid` [V stress 11-23,
            // l2-liquid s4 save steps 2, 3, 9]): Flow's refusal, so an error, never an empty text.
            Value::Array(_) if p == "first" || p == "last" => {
                return error(format!("\".{p}\" in \"{path}\": Flow refuses it at save (\"{p}\" is invalid); use `| {p}`"));
            }
            Value::Array(a) if p == "length" => json!(a.len()),
            Value::Array(a) => p.parse::<usize>().ok().and_then(|i| a.get(i).cloned()).unwrap_or(Value::Null),
            Value::String(s) if p == "length" => json!(s.encode_utf16().count()),
            _ => Value::Null,
        };
    }
    Ok(v)
}

/// JavaScript's `Number(v)` (slice, truncate and loop bounds; the math filters take Ruby's `Num`).
fn to_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { 0.0 } else { t.parse().unwrap_or(f64::NAN) }
        }
        Value::Array(a) if a.is_empty() => 0.0,
        Value::Array(a) if a.len() == 1 => to_number(&Value::String(js_string(&a[0]))),
        _ => f64::NAN,
    }
}

/// A value as Liquid prints it: nil as nothing, a Float as Ruby's `Float#to_s` (`50.0`, `3.5`, `1.0e+20`)
/// [V wave 6, runs/liq-numbers.stepruns.json, runs/agg.stepruns.json: Sum's 50 prints "50.0"], the rest as text.
fn s(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Number(n) if n.is_f64() => ruby_float(n.as_f64().unwrap_or(f64::NAN)),
        Value::Array(a) => a.iter().map(s).collect::<Vec<_>>().join(","),
        _ => js_string(v),
    }
}

/// Ruby's `Float#to_s`: the shortest digits that read back, ".0" on an integral value, and the exponent form
/// (`1.0e+16`, `1.0e-05`) outside 1e-4 <= |x| < 1e16 [doc ruby-doc.org Float#to_s].
fn ruby_float(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return (if x > 0.0 { "Infinity" } else { "-Infinity" }).into();
    }
    let a = x.abs();
    if a == 0.0 || (1e-4..1e16).contains(&a) {
        let t = format!("{x}");
        return if t.contains('.') { t } else { t + ".0" };
    }
    let t = format!("{x:e}");
    let (m, e) = t.split_once('e').unwrap_or((&t, "0"));
    let m = if m.contains('.') { m.to_string() } else { format!("{m}.0") };
    let (sign, digits) = e.strip_prefix('-').map_or(("+", e), |d| ("-", d));
    format!("{m}e{sign}{digits:0>2}")
}

// ---- Ruby's Liquid numbers: Integer or Float (Liquid::Utils.to_number), the math filters' types ----

#[derive(Clone, Copy, Debug)]
enum Num {
    I(i64),
    F(f64),
}

/// Liquid's `Utils.to_number`: an Integer stays one, a Float stays one, a text `-?\d+\.\d+` is a decimal, any other
/// text Ruby's `String#to_i` (`"3"` is 3 [V wave 6, runs/liq-numbers.stepruns.json], `"abc"` is 0), anything else 0
/// [doc github.com/Shopify/liquid lib/liquid/utils.rb].
fn rnum(v: &Value) -> Num {
    match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => Num::I(i),
            None => Num::F(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(t) => {
            let t = t.trim_matches(&RUBY_SPACE[..]);
            let body = t.strip_prefix('-').unwrap_or(t);
            let decimal = body.split_once('.').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()));
            if decimal {
                return Num::F(t.parse().unwrap_or(0.0));
            }
            let (neg, rest) = match t.as_bytes().first() {
                Some(b'-') => (true, &t[1..]),
                Some(b'+') => (false, &t[1..]),
                _ => (false, t),
            };
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let i = digits.parse::<i64>().unwrap_or(0);
            Num::I(if neg { -i } else { i })
        }
        _ => Num::I(0),
    }
}

impl Num {
    fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(x) => x,
        }
    }
    fn value(self) -> Value {
        match self {
            Num::I(i) => json!(i),
            Num::F(x) => float(x),
        }
    }
}

/// A finite float as a decimal (mantissa, scale) from its shortest digits: Ruby's Liquid computes a Float through
/// BigDecimal (`0.1 | plus: 0.2` is 0.3) [doc lib/liquid/standardfilters.rb apply_operation].
fn dec(x: f64) -> Option<(i128, u32)> {
    if !x.is_finite() {
        return None;
    }
    let t = format!("{x}");
    let (int, frac) = t.split_once('.').unwrap_or((&t, ""));
    let m: i128 = format!("{int}{frac}").parse().ok()?;
    Some((m, frac.len() as u32))
}

fn undec(m: i128, scale: u32) -> f64 {
    format!("{m}e-{scale}").parse().unwrap_or(f64::NAN)
}

/// `plus`, `minus`, `times` (op '+', '-', '*'): Integer with Integer is an Integer, anything with a Float a Float.
fn arith(a: Num, b: Num, op: char) -> Num {
    if let (Num::I(x), Num::I(y)) = (a, b) {
        let r = match op {
            '+' => x.checked_add(y),
            '-' => x.checked_sub(y),
            _ => x.checked_mul(y),
        };
        if let Some(r) = r {
            return Num::I(r);
        }
    }
    let (x, y) = (a.f(), b.f());
    let exact = (|| {
        let ((p, s), (q, t)) = (dec(x)?, dec(y)?);
        if op == '*' {
            return Some(undec(p.checked_mul(q)?, s + t));
        }
        let k = s.max(t);
        let p = p.checked_mul(10i128.checked_pow(k - s)?)?;
        let q = q.checked_mul(10i128.checked_pow(k - t)?)?;
        Some(undec(if op == '+' { p.checked_add(q)? } else { p.checked_sub(q)? }, k))
    })();
    Num::F(exact.unwrap_or(match op {
        '+' => x + y,
        '-' => x - y,
        _ => x * y,
    }))
}

/// Ruby's ZeroDivisionError, which Liquid renders as "Liquid error: divided by 0" [I: the store's text not read].
fn zero_division<T>() -> Result<T> {
    error("Liquid error: divided by 0")
}

/// `divided_by`: Integer by Integer floors (`7 | divided_by: 2` is 3), a Float divides (`7.0 | divided_by: 2` is
/// 3.5) [V wave 6, runs/liq-numbers.stepruns.json].
fn divide(a: Num, b: Num) -> Result<Num> {
    match (a, b) {
        (_, Num::I(0)) => zero_division(),
        (_, Num::F(y)) if y == 0.0 => zero_division(),
        (Num::I(x), Num::I(y)) => {
            let q = x.wrapping_div(y);
            Ok(Num::I(if x.wrapping_rem(y) != 0 && ((x < 0) != (y < 0)) { q - 1 } else { q }))
        }
        _ => Ok(Num::F(a.f() / b.f())),
    }
}

/// `modulo`: Ruby's `%`, the sign of the divisor.
fn modulo(a: Num, b: Num) -> Result<Num> {
    match (a, b) {
        (_, Num::I(0)) => zero_division(),
        (_, Num::F(y)) if y == 0.0 => zero_division(),
        (Num::I(x), Num::I(y)) => {
            let r = x % y;
            Ok(Num::I(if r != 0 && (r < 0) != (y < 0) { r + y } else { r }))
        }
        _ => {
            let (x, m) = (a.f(), b.f());
            Ok(Num::F(x - m * (x / m).floor()))
        }
    }
}

/// `round`: no digits (or 0) gives an Integer (`-3.7 | round` is -4); digits keep a Float (`3.14159 | round: 2`
/// is 3.14) [V wave 6, runs/liq-numbers.stepruns.json], half away from zero on the decimal digits (BigDecimal's
/// ROUND_HALF_UP) [doc]; an Integer stays an Integer.
fn round_num(a: Num, n: i64) -> Num {
    match a {
        Num::I(i) if n >= 0 => Num::I(i),
        Num::I(i) => {
            let p = 10i64.saturating_pow((-n).min(18) as u32);
            let r = (i.abs() + p / 2) / p * p;
            Num::I(if i < 0 { -r } else { r })
        }
        Num::F(x) if n == 0 => Num::I(x.round() as i64),
        Num::F(x) => {
            let decimal = (|| {
                let (m, s) = dec(x)?;
                let keep = n.clamp(-30, 30);
                if i64::from(s) <= keep {
                    return Some(x);
                }
                let drop = (i64::from(s) - keep) as u32;
                let p = 10i128.checked_pow(drop)?;
                let r = (m.abs() + p / 2) / p;
                let r = if m < 0 { -r } else { r };
                Some(if keep >= 0 { undec(r, keep as u32) } else { undec(r.checked_mul(10i128.checked_pow((-keep) as u32)?)?, 0) })
            })();
            Num::F(decimal.unwrap_or_else(|| round_to(x, n)))
        }
    }
}

/// An f64 as Ruby's `Float#to_i` would give it (saturating here).
fn to_int(x: f64) -> Num {
    Num::I(x as i64)
}

fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::Null)
}

const RUBY_SPACE: [char; 7] = ['\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\0'];

/// Filter names the store refused as unknown [V stress 11-23, l2-liquid s1b; nosuchfilter: l7-runcode/runs/v04-fields.save.json]; other names Flowcal lacks stay "not
/// covered" until the store's answer is read.
pub(crate) const UNKNOWN_TO_FLOW: [&str; 5] = ["pluralize", "handleize", "money", "camelize", "nosuchfilter"];

fn filter(name: &str, v: Value, args: &[Value]) -> Result<Value> {
    let a0 = || arg(args, 0);
    Ok(match name {
        // Ruby's String#strip: ASCII whitespace and NUL only (a no-break space is kept, unlike JS trim()).
        "strip" => json!(s(&v).trim_matches(&RUBY_SPACE[..])),
        "lstrip" => json!(s(&v).trim_start_matches(&RUBY_SPACE[..])),
        "rstrip" => json!(s(&v).trim_end_matches(&RUBY_SPACE[..])),
        "downcase" => json!(s(&v).to_lowercase()),
        "upcase" => json!(s(&v).to_uppercase()),
        "capitalize" => {
            let t = s(&v);
            let mut c = t.chars();
            json!(c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default())
        }
        "append" => json!(s(&v) + &s(&a0())),
        "prepend" => json!(s(&a0()) + &s(&v)),
        "replace" => json!(replace_all(&s(&v), &s(&a0()), &s(&arg(args, 1)))),
        "remove" => json!(replace_all(&s(&v), &s(&a0()), "")),
        "default" => {
            let empty = matches!(&v, Value::Null | Value::Bool(false)) || v == json!("") || v.as_array().is_some_and(Vec::is_empty);
            if empty { a0() } else { v }
        }
        // Ruby's Liquid math: Integer or Float by the operands' types [V wave 6, runs/liq-numbers.stepruns.json:
        // `"3" | plus: 2` is 5, `2 | times: 1.5` is "3.0", `5 | minus: 7.5` is "-2.5", `1.0 | plus: 1` is "2.0"].
        "plus" => arith(rnum(&v), rnum(&a0()), '+').value(),
        "minus" => arith(rnum(&v), rnum(&a0()), '-').value(),
        "times" => arith(rnum(&v), rnum(&a0()), '*').value(),
        "divided_by" => divide(rnum(&v), rnum(&a0()))?.value(),
        "join" => match &v {
            Value::Array(items) => {
                let sep = if args.is_empty() { " ".to_string() } else { s(&a0()) };
                json!(items.iter().map(s).collect::<Vec<_>>().join(&sep))
            }
            x => json!(s(x)),
        },
        // Shopify Liquid's split, Ruby's String#split (trailing empty parts dropped): "en-US" | split: "-" -> ["en", "US"].
        // Seen on the store [V wave 2 control-outbox.stepruns.json step 2: `customer.id | split: "/" | last`]; a sample flow
        // reads a locale's region with it.
        "split" => json!(ruby_split(&s(&v), &s(&a0()))),
        "first" => v.as_array().and_then(|a| a.first().cloned()).unwrap_or(Value::Null),
        "last" => v.as_array().and_then(|a| a.last().cloned()).unwrap_or(Value::Null),
        "json" => json!(serde_json::to_string(&v).map_err(|e| FlowError::Error(e.to_string()))?),
        "date" => match ruby_to_date(&v) {
            Some(ms) if !s(&a0()).is_empty() => json!(strftime(ms, &s(&a0()))?),
            _ => v,
        },
        "date_minus" => shift_date(v, &a0(), -1, name)?,
        "date_plus" => shift_date(v, &a0(), 1, name)?,
        "sha256" => json!(hash::hex(&hash::sha256(s(&v).as_bytes()))),
        "sha1" => json!(hash::hex(&hash::sha1(s(&v).as_bytes()))),
        "md5" => json!(hash::hex(&hash::md5(s(&v).as_bytes()))),
        "hmac_sha256" => json!(hash::hex(&hash::hmac(hash::sha256, s(&a0()).as_bytes(), s(&v).as_bytes()))),
        "hmac_sha1" => json!(hash::hex(&hash::hmac(hash::sha1, s(&a0()).as_bytes(), s(&v).as_bytes()))),
        // The rest of Shopify Liquid's standard filters, and Flow's date_in_timezone.
        _ => match more_filter(name, v, args) {
            Some(r) => r?,
            // Shopify theme filters Flow does not have: the store refuses them at save with this text [V stress 11-23,
            // fixtures/stress/l2-liquid probes s1b save, steps 3, 6, 13, 16].
            None if UNKNOWN_TO_FLOW.contains(&name) => return error(format!("Liquid error: unknown filter '{name}'")),
            // Named by Flow's docs, not written here (`blake3`), or unknown: a row "not covered", never a pass-through.
            None => return not_covered(format!("filter {name}")),
        },
    })
}

/// Liquid's `split` (Ruby's `String#split` with a text): `" "` splits on runs of whitespace (leading ones ignored),
/// `""` into characters, another text on each occurrence; trailing empty items are dropped [doc: Shopify's Liquid
/// reference; Ruby's String#split].
fn ruby_split(text: &str, sep: &str) -> Vec<String> {
    let mut parts: Vec<String> = if sep == " " {
        text.split(&RUBY_SPACE[..]).filter(|p| !p.is_empty()).map(str::to_string).collect()
    } else if sep.is_empty() {
        text.chars().map(String::from).collect()
    } else {
        text.split(sep).map(str::to_string).collect()
    };
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// Ruby's `Float#round(n)` for the values Liquid sees: half away from zero.
fn round_to(x: f64, n: i64) -> f64 {
    let p = 10f64.powi(n as i32);
    (x * p).round() / p
}

/// A float as Ruby's Liquid prints a Float result (`13.0`): kept a float in JSON when integral.
fn float(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
}

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

/// Ruby's `String#[offset, length]` / `Array#[offset, length]` with a negative offset counted from the end.
fn slice_range(len: usize, off: i64, n: i64) -> Option<(usize, usize)> {
    let start = if off < 0 { len as i64 + off } else { off };
    if start < 0 || start > len as i64 || n < 0 {
        return None;
    }
    let end = (start + n).min(len as i64);
    Some((start as usize, end as usize))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(b: &[u8]) -> String {
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut buf = 0u32;
    let mut bits = 0;
    for ch in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = B64.iter().position(|x| *x == ch)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8 & 0xff);
        }
    }
    Some(out)
}

/// Ruby's `CGI.escape` (what Liquid's url_encode calls): unreserved bytes kept, space as `+`.
fn url_encode(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => (b as char).to_string(),
        b' ' => "+".into(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// BLAKE3's default 32-byte hash of an input of one chunk (up to 1024 bytes), from the specification's reference
/// [doc github.com/BLAKE3-team/BLAKE3-specs]; `"x"` gives the store's 3ae7d805... [V stress 11-23,
/// fixtures/stress/l2-liquid/runs/s1c.stepruns.json step 8]. A longer input (the chunk tree) is None.
fn blake3_one_chunk(input: &[u8]) -> Option<String> {
    const IV: [u32; 8] = [0x6A09_E667, 0xBB67_AE85, 0x3C6E_F372, 0xA54F_F53A, 0x510E_527F, 0x9B05_688C, 0x1F83_D9AB, 0x5BE0_CD19];
    const PERM: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
    if input.len() > 1024 {
        return None;
    }
    fn g(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, x: u32, y: u32) {
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(x);
        s[d] = (s[d] ^ s[a]).rotate_right(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(12);
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(y);
        s[d] = (s[d] ^ s[a]).rotate_right(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(7);
    }
    let compress = |cv: &[u32; 8], block: &[u8], flags: u32| -> [u32; 8] {
        let mut m = [0u32; 16];
        for (k, w) in m.iter_mut().enumerate() {
            let mut b = [0u8; 4];
            for (j, x) in b.iter_mut().enumerate() {
                *x = *block.get(4 * k + j).unwrap_or(&0);
            }
            *w = u32::from_le_bytes(b);
        }
        let mut s = [cv[0], cv[1], cv[2], cv[3], cv[4], cv[5], cv[6], cv[7], IV[0], IV[1], IV[2], IV[3], 0, 0, block.len() as u32, flags];
        for r in 0..7 {
            g(&mut s, 0, 4, 8, 12, m[0], m[1]);
            g(&mut s, 1, 5, 9, 13, m[2], m[3]);
            g(&mut s, 2, 6, 10, 14, m[4], m[5]);
            g(&mut s, 3, 7, 11, 15, m[6], m[7]);
            g(&mut s, 0, 5, 10, 15, m[8], m[9]);
            g(&mut s, 1, 6, 11, 12, m[10], m[11]);
            g(&mut s, 2, 7, 8, 13, m[12], m[13]);
            g(&mut s, 3, 4, 9, 14, m[14], m[15]);
            if r < 6 {
                m = std::array::from_fn(|k| m[PERM[k]]);
            }
        }
        std::array::from_fn(|k| s[k] ^ s[k + 8])
    };
    // Flags: CHUNK_START 1, CHUNK_END 2, ROOT 8; the chunk counter is 0.
    let blocks: Vec<&[u8]> = if input.is_empty() { vec![&[][..]] } else { input.chunks(64).collect() };
    let mut cv = IV;
    for (k, b) in blocks.iter().enumerate() {
        let flags = u32::from(k == 0) | if k + 1 == blocks.len() { 2 | 8 } else { 0 };
        cv = compress(&cv, b, flags);
    }
    Some(cv.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect())
}

/// Ruby's `item[property]` as Liquid 5's find/reject/has call it: a hash's value (by a dotted path), a text's
/// substring (`"b"["b"]` is "b"), nothing otherwise.
fn ruby_index(item: &Value, key: &str) -> Value {
    match item {
        Value::Object(_) => prop(item, key),
        Value::String(t) if t.contains(key) => json!(key),
        _ => Value::Null,
    }
}

/// A property of each item (`map`, `where`), by a dotted path.
fn prop(item: &Value, path: &str) -> Value {
    crate::condition::resolve(item, path)
}

/// Shopify Liquid's standard filters beyond the first set, and Flow's `date_in_timezone` (format, IANA zone; the
/// batch action's default name uses it [doc help.shopify.com .../find-or-create-fulfillment-order-batch]). Ruby
/// semantics [doc shopify.github.io/liquid/filters]. None: not a filter Flowcal knows.
fn more_filter(name: &str, v: Value, args: &[Value]) -> Option<Result<Value>> {
    let a0 = || arg(args, 0);
    let list = |v: &Value| -> Vec<Value> {
        match v {
            Value::Array(a) => a.clone(),
            Value::Null => vec![],
            x => vec![x.clone()],
        }
    };
    let int = |x: &Value, default: i64| if x.is_null() { default } else { to_number(x) as i64 };
    Some(Ok(match name {
        // `{{ order.lineItems | size }}` [doc help.shopify.com .../reference/variables].
        "size" => match &v {
            Value::Array(a) => json!(a.len()),
            Value::Object(o) => json!(o.len()),
            Value::Null => json!(0),
            x => json!(s(x).chars().count()),
        },
        // `{{ sum | floor }}` [doc help.shopify.com .../actions/sum].
        // Ruby's Liquid: floor and ceil give an Integer (`{{ sum | floor }}` of Sum's 50.0 is "50" [V wave 6,
        // runs/agg.stepruns.json]; `4.8 | floor` 4, `4.2 | ceil` 5 [V wave 6, runs/liq-numbers.stepruns.json]).
        "floor" => match rnum(&v) {
            Num::I(i) => Num::I(i),
            Num::F(x) => to_int(x.floor()),
        }
        .value(),
        "ceil" => match rnum(&v) {
            Num::I(i) => Num::I(i),
            Num::F(x) => to_int(x.ceil()),
        }
        .value(),
        "round" => {
            let n = match rnum(&a0()) {
                Num::I(i) => i,
                Num::F(x) => x as i64,
            };
            round_num(rnum(&v), n).value()
        }
        "abs" => match rnum(&v) {
            Num::I(i) => Num::I(i.saturating_abs()),
            Num::F(x) => Num::F(x.abs()),
        }
        .value(),
        // `[input, n].max` / `.min`: the winner keeps its type (`3 | at_least: 5` is 5) [V wave 6,
        // runs/liq-numbers.stepruns.json].
        "at_least" => {
            let (x, n) = (rnum(&v), rnum(&a0()));
            (if n.f() > x.f() { n } else { x }).value()
        }
        "at_most" => {
            let (x, n) = (rnum(&v), rnum(&a0()));
            (if n.f() < x.f() { n } else { x }).value()
        }
        "modulo" => match modulo(rnum(&v), rnum(&a0())) {
            Ok(n) => n.value(),
            Err(e) => return Some(Err(e)),
        },
        "slice" => {
            let (off, n) = (int(&a0(), 0), int(&arg(args, 1), 1));
            match &v {
                Value::Array(a) => slice_range(a.len(), off, n).map_or(Value::Null, |(x, y)| json!(a[x..y].to_vec())),
                x => {
                    let c = chars(&s(x));
                    slice_range(c.len(), off, n).map_or(json!(""), |(x, y)| json!(c[x..y].iter().collect::<String>()))
                }
            }
        }
        "truncate" => {
            let c = chars(&s(&v));
            let n = int(&a0(), 50).max(0) as usize;
            let ell = if args.len() > 1 { s(&arg(args, 1)) } else { "...".into() };
            if c.len() <= n {
                json!(c.iter().collect::<String>())
            } else {
                let keep = n.saturating_sub(ell.chars().count());
                json!(c[..keep].iter().collect::<String>() + &ell)
            }
        }
        "truncatewords" => {
            let t = s(&v);
            let w: Vec<&str> = t.split_whitespace().collect();
            let n = int(&a0(), 15).max(1) as usize;
            let ell = if args.len() > 1 { s(&arg(args, 1)) } else { "...".into() };
            if w.len() <= n { json!(t) } else { json!(w[..n].join(" ") + &ell) }
        }
        "escape" | "h" => json!(s(&v).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")),
        "escape_once" => {
            let unescaped = s(&v).replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
            json!(unescaped.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;"))
        }
        "url_encode" => json!(url_encode(&s(&v))),
        "url_decode" => json!(url_decode(&s(&v))),
        "newline_to_br" => json!(s(&v).replace("\r\n", "\n").replace('\n', "<br />\n")),
        "strip_newlines" => json!(s(&v).replace(['\r', '\n'], "")),
        "strip_html" => {
            let re = regex::Regex::new(r"(?s)<[sS][cC][rR][iI][pP][tT].*?</[sS][cC][rR][iI][pP][tT]>|<!--.*?-->|<[sS][tT][yY][lL][eE].*?</[sS][tT][yY][lL][eE]>|<.*?>").expect("a valid pattern");
            json!(re.replace_all(&s(&v), "").into_owned())
        }
        "replace_first" => json!(s(&v).replacen(&s(&a0()), &s(&arg(args, 1)), 1)),
        "remove_first" => json!(s(&v).replacen(&s(&a0()), "", 1)),
        "uniq" => {
            let mut out: Vec<Value> = vec![];
            for x in list(&v) {
                if !out.contains(&x) {
                    out.push(x);
                }
            }
            json!(out)
        }
        "sort" | "sort_natural" => {
            let mut l = list(&v);
            let key = a0();
            let natural = name == "sort_natural";
            l.sort_by(|a, b| {
                let (x, y) = if key.is_null() { (a.clone(), b.clone()) } else { (prop(a, &s(&key)), prop(b, &s(&key))) };
                match (x.as_f64(), y.as_f64()) {
                    (Some(p), Some(q)) => p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal),
                    _ if natural => s(&x).to_lowercase().cmp(&s(&y).to_lowercase()),
                    _ => s(&x).cmp(&s(&y)),
                }
            });
            json!(l)
        }
        "reverse" => {
            let mut l = list(&v);
            l.reverse();
            json!(l)
        }
        "compact" => json!(list(&v).into_iter().filter(|x| !x.is_null()).collect::<Vec<_>>()),
        "map" => json!(list(&v).iter().map(|x| prop(x, &s(&a0()))).collect::<Vec<_>>()),
        "where" => {
            let (k, want) = (s(&a0()), arg(args, 1));
            json!(list(&v).into_iter().filter(|x| {
                let got = prop(x, &k);
                if args.len() > 1 { s(&got) == s(&want) } else { !matches!(got, Value::Null | Value::Bool(false)) }
            }).collect::<Vec<_>>())
        }
        // A text (not a list) as the argument fails the step [V wave 6, runs/liq-arrays.stepruns.json: `"a,b" |
        // split: "," | concat: "c"` -> "Liquid error: concat filter requires an array argument"].
        "concat" => match a0() {
            Value::Array(b) => json!(list(&v).into_iter().chain(b).collect::<Vec<_>>()),
            _ => return Some(error("Liquid error: concat filter requires an array argument")),
        },
        // The last occurrence [V stress 11-23, fixtures/stress/l2-liquid/runs/s1c.stepruns.json step 2: `a-b-|a-b-z`].
        "remove_last" | "replace_last" => {
            let (t, a) = (s(&v), s(&a0()));
            let b = if name == "replace_last" { s(&arg(args, 1)) } else { String::new() };
            json!(match t.rfind(&a) {
                Some(i) => format!("{}{b}{}", &t[..i], &t[i + a.len()..]),
                None => t,
            })
        }
        // Liquid's sum: the items (or their property) as numbers, an Integer when all are [V stress 11-23, s1c step 3:
        // `"1,2,3" | split: "," | sum` is 6; runs/s3.stepruns.json step 7: `lineItems | sum: "quantity"`]. A decimal
        // text goes through Ruby's BigDecimal, whose printing was not read: not covered.
        "sum" => {
            let mut total = Num::I(0);
            for item in list(&v) {
                let x = if args.is_empty() { item } else { ruby_index(&item, &s(&a0())) };
                if matches!(&x, Value::String(t) if matches!(rnum(&json!(t)), Num::F(_))) {
                    return Some(not_covered(format!("sum of a decimal text (\"{}\")", s(&x))));
                }
                total = arith(total, if x.is_number() || x.is_string() { rnum(&x) } else { Num::I(0) }, '+');
            }
            total.value()
        }
        // Liquid 5's find / reject / has: an item whose property (Ruby's `item[property]`: a hash's value, a text's
        // substring) equals the target, or is truthy without one [V stress 11-23, s1c steps 5, 6, 14; s3 step 7].
        "find" | "reject" | "has" => {
            let (k, want) = (s(&a0()), arg(args, 1));
            let hit = |x: &Value| {
                let got = ruby_index(x, &k);
                if args.len() > 1 { equal(&got, &want) } else { truthy(&got) }
            };
            let items = list(&v);
            match name {
                "find" => items.into_iter().find(|x| hit(x)).unwrap_or(Value::Null),
                "reject" => json!(items.into_iter().filter(|x| !hit(x)).collect::<Vec<_>>()),
                _ => json!(items.iter().any(hit)),
            }
        }
        // Ruby's Base64.urlsafe_encode64, padding kept (`"x"` is "eA==" [V stress 11-23, s1c step 7]).
        "base64_url_safe_encode" => json!(base64_encode(s(&v).as_bytes()).replace('+', "-").replace('/', "_")),
        "base64_url_safe_decode" => match base64_decode(&s(&v).replace('-', "+").replace('_', "/")) {
            Some(b) => json!(String::from_utf8_lossy(&b).into_owned()),
            None => return Some(error("base64_url_safe_decode: invalid base64")),
        },
        "blake3" => match blake3_one_chunk(s(&v).as_bytes()) {
            Some(h) => json!(h),
            None => return Some(not_covered("blake3 of a text longer than 1024 bytes (BLAKE3's chunk tree)")),
        },
        "base64_encode" => json!(base64_encode(s(&v).as_bytes())),
        "base64_decode" => match base64_decode(&s(&v)) {
            Some(b) => json!(String::from_utf8_lossy(&b).into_owned()),
            None => return Some(error("base64_decode: invalid base64")),
        },
        "date_in_timezone" => {
            let Some(ms) = to_date(&v) else { return Some(Ok(v)) };
            let zone = match crate::tz::zone(&s(&arg(args, 1))) {
                Ok(z) => z,
                Err(e) => return Some(Err(e)),
            };
            let name = s(&arg(args, 1));
            let off = zone.offset_at(ms);
            let abbr = zone_abbr(name.trim(), off, &zone, ms);
            match strftime_in(zone.to_local(ms), &s(&a0()), Some((off, &abbr))) {
                Ok(t) => json!(t),
                Err(e) => return Some(Err(e)),
            }
        }
        _ => return None,
    }))
}

/// JavaScript's `s.split(a).join(b)`.
fn replace_all(s: &str, a: &str, b: &str) -> String {
    if a.is_empty() {
        let units: Vec<String> = s.chars().map(String::from).collect();
        return units.join(b);
    }
    s.replace(a, b)
}

/// A value as an instant: `now`/`today` (the run's clock), a number (seconds), an ISO text.
fn to_date(v: &Value) -> Option<i64> {
    match v {
        Value::String(t) if t == "now" || t == "today" => Some(now()),
        Value::Number(n) => n.as_f64().map(|x| (x * 1000.0) as i64),
        Value::String(t) if !t.is_empty() => time::parse(t),
        _ => None,
    }
}

/// The `date` filter's input, as Ruby's Liquid `Utils.to_date` reads it [doc lib/liquid/utils.rb]: `now`/`today`
/// (any case; the run's clock), a text of digits only or an Integer as Unix seconds (`"42"` is 1970 [V wave 6,
/// runs/liq-nondates.stepruns.json]), another text as a date (`"2026-11-19"` is its midnight UTC [V same]); what
/// does not read as one (`"-3.5"`, `"nonsense"` [V same]) and a Float [I] give nothing, so the input is printed
/// unchanged. Ruby's `Time.parse` reads more shapes than Flowcal's ISO reader [I] (not-covered.md).
fn ruby_to_date(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().map(|i| i.saturating_mul(1000)),
        Value::String(t) if t.is_empty() => None,
        Value::String(t) if t.eq_ignore_ascii_case("now") || t.eq_ignore_ascii_case("today") => Some(now()),
        Value::String(t) if t.bytes().all(|c| c.is_ascii_digit()) => t.parse::<i64>().ok().map(|i| i.saturating_mul(1000)),
        Value::String(t) => time::parse(t),
        _ => None,
    }
}

/// A zone's `%Z` as tzdata names it (`Europe/Madrid` in winter is "CET" [V wave 6, runs/liq-zones.stepruns.json];
/// the other names [I], from tzdata): the standard name when the offset is the zone's lower one of the year, else
/// the daylight one; a zone tzdata gives no letters (`Asia/Dubai`), a fixed offset or `Etc/GMT±N`: the numeric form
/// tzdata uses ("+04", "+0530") [I].
fn zone_abbr(name: &str, off: i64, zone: &crate::tz::Zone, ms: i64) -> String {
    const ABBR: &[(&str, &str, &str)] = &[
        ("UTC", "UTC", "UTC"),
        ("Etc/UTC", "UTC", "UTC"),
        ("Etc/GMT", "GMT", "GMT"),
        ("GMT", "GMT", "GMT"),
        ("Europe/London", "GMT", "BST"),
        ("Europe/Dublin", "GMT", "IST"),
        ("Europe/Lisbon", "WET", "WEST"),
        ("Atlantic/Canary", "WET", "WEST"),
        ("Europe/Paris", "CET", "CEST"),
        ("Europe/Madrid", "CET", "CEST"),
        ("Europe/Berlin", "CET", "CEST"),
        ("Europe/Rome", "CET", "CEST"),
        ("Europe/Amsterdam", "CET", "CEST"),
        ("Europe/Brussels", "CET", "CEST"),
        ("Europe/Luxembourg", "CET", "CEST"),
        ("Europe/Monaco", "CET", "CEST"),
        ("Europe/Andorra", "CET", "CEST"),
        ("Europe/Vienna", "CET", "CEST"),
        ("Europe/Zurich", "CET", "CEST"),
        ("Europe/Stockholm", "CET", "CEST"),
        ("Europe/Oslo", "CET", "CEST"),
        ("Europe/Copenhagen", "CET", "CEST"),
        ("Europe/Warsaw", "CET", "CEST"),
        ("Europe/Prague", "CET", "CEST"),
        ("Europe/Budapest", "CET", "CEST"),
        ("Africa/Ceuta", "CET", "CEST"),
        ("Europe/Athens", "EET", "EEST"),
        ("Europe/Helsinki", "EET", "EEST"),
        ("Europe/Bucharest", "EET", "EEST"),
        ("Europe/Sofia", "EET", "EEST"),
        ("Europe/Kyiv", "EET", "EEST"),
        ("Europe/Kiev", "EET", "EEST"),
        ("Europe/Riga", "EET", "EEST"),
        ("Europe/Tallinn", "EET", "EEST"),
        ("Europe/Vilnius", "EET", "EEST"),
        ("Europe/Moscow", "MSK", "MSK"),
        ("America/New_York", "EST", "EDT"),
        ("America/Toronto", "EST", "EDT"),
        ("America/Detroit", "EST", "EDT"),
        ("America/Chicago", "CST", "CDT"),
        ("America/Winnipeg", "CST", "CDT"),
        ("America/Mexico_City", "CST", "CST"),
        ("America/Denver", "MST", "MDT"),
        ("America/Edmonton", "MST", "MDT"),
        ("America/Phoenix", "MST", "MST"),
        ("America/Los_Angeles", "PST", "PDT"),
        ("America/Vancouver", "PST", "PDT"),
        ("America/Anchorage", "AKST", "AKDT"),
        ("Pacific/Honolulu", "HST", "HST"),
        ("America/Halifax", "AST", "ADT"),
        ("Africa/Johannesburg", "SAST", "SAST"),
        ("Africa/Cairo", "EET", "EET"),
        ("Africa/Lagos", "WAT", "WAT"),
        ("Asia/Kolkata", "IST", "IST"),
        ("Asia/Jakarta", "WIB", "WIB"),
        ("Asia/Hong_Kong", "HKT", "HKT"),
        ("Asia/Shanghai", "CST", "CST"),
        ("Asia/Taipei", "CST", "CST"),
        ("Australia/Perth", "AWST", "AWST"),
        ("Asia/Tokyo", "JST", "JST"),
        ("Asia/Seoul", "KST", "KST"),
        ("Australia/Brisbane", "AEST", "AEST"),
        ("Australia/Sydney", "AEST", "AEDT"),
        ("Australia/Melbourne", "AEST", "AEDT"),
        ("Australia/Hobart", "AEST", "AEDT"),
        ("Pacific/Auckland", "NZST", "NZDT"),
    ];
    if let Some((_, std, dst)) = ABBR.iter().find(|(n, _, _)| *n == name) {
        let y = time::fields(ms).0;
        let jan = time::parse(&format!("{y:04}-01-01")).unwrap_or(ms);
        let jul = time::parse(&format!("{y:04}-07-01")).unwrap_or(ms);
        let standard = zone.offset_at(jan).min(zone.offset_at(jul));
        return (if off == standard { std } else { dst }).to_string();
    }
    let sign = if off < 0 { '-' } else { '+' };
    if off % 60 == 0 { format!("{sign}{:02}", off.abs() / 60) } else { format!("{sign}{:02}{:02}", off.abs() / 60, off.abs() % 60) }
}

/// `date_minus`/`date_plus`: "<n> <unit>[s]", units second to year, an ISO 8601 duration or integer seconds. Months
/// and years clamp the day (Jan 31 + 1 month = Feb 28), an amount may be a decimal (`"1.5 hours"`), the unit is
/// read from its first letters (`"3 dayz"` adds 3 days), a duration Flow cannot read fails the step with Flow's text
/// [V stress 11-23, fixtures/stress/l2-liquid/runs/s1d.stepruns.json steps 2-3, s2.stepruns.json steps 7, 9]. A
/// date-only input prints its result with `+00:00` [V s2 step 7]. An input that is not a date is returned as it is.
fn shift_date(input: Value, spec: &Value, sign: i64, name: &str) -> Result<Value> {
    let Some(ms) = to_date(&input) else { return Ok(input) };
    let date_only = matches!(&input, Value::String(t) if t.trim().len() == 10 && time::parse(t).is_some());
    let done = |out: i64| -> Result<Value> {
        let t = time::format(out);
        Ok(json!(if date_only { t.strip_suffix('Z').map_or(t.clone(), |b| format!("{b}+00:00")) } else { t }))
    };
    let invalid = || error(format!("Liquid error: invalid duration provided to {name}"));
    let spec = js_string(spec);
    let spec = spec.trim();
    // An ISO 8601 duration (`P1DT2H`, `PT30M`, `P1W`) [doc help.shopify.com .../reference/variables].
    if let Some(rest) = spec.strip_prefix('P') {
        let mut out = ms;
        let mut num = String::new();
        let mut in_time = false;
        for c in rest.chars() {
            match c {
                'T' => in_time = true,
                '0'..='9' => num.push(c),
                u => {
                    let Ok(n) = num.parse::<i64>() else { return invalid() };
                    num.clear();
                    let n = n * sign;
                    out = match (u, in_time) {
                        ('Y', false) => time::add_months_clamped(out, 12 * n),
                        ('M', false) => time::add_months_clamped(out, n),
                        ('W', false) => out + n * 604_800_000,
                        ('D', false) => out + n * 86_400_000,
                        ('H', true) => out + n * 3_600_000,
                        ('M', true) => out + n * 60_000,
                        ('S', true) => out + n * 1000,
                        _ => return invalid(),
                    };
                }
            }
        }
        return if num.is_empty() && !rest.is_empty() { done(out) } else { invalid() };
    }
    // Integer seconds [doc].
    if let Ok(n) = spec.parse::<i64>() {
        return done(ms + n * sign * 1000);
    }
    let split = spec.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(spec.len());
    let (n_text, unit_text) = (&spec[..split], spec[split..].trim_start().to_ascii_lowercase());
    let numeric = !n_text.is_empty() && !n_text.starts_with('.') && !n_text.ends_with('.') && n_text.matches('.').count() <= 1;
    let Some(n) = n_text.parse::<f64>().ok().filter(|_| numeric) else { return invalid() };
    let n = n * sign as f64;
    let ms_per = [("second", 1000.0), ("minute", 60_000.0), ("hour", 3_600_000.0), ("day", 86_400_000.0), ("week", 604_800_000.0)];
    if let Some((_, per)) = ms_per.iter().find(|(u, _)| unit_text.starts_with(u)) {
        return done(ms + (n * per).round() as i64);
    }
    for (u, k) in [("month", 1), ("year", 12)] {
        if unit_text.starts_with(u) {
            if n.fract() != 0.0 {
                return not_covered(format!("{name} with a fraction of a {u} (\"{spec}\")"));
            }
            return done(time::add_months_clamped(ms, n as i64 * k));
        }
    }
    // A number with a unit Flowcal does not read (`"3 mins"`, `"2 d"`): Flow's reading of it is not known [I].
    if unit_text.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return not_covered(format!("{name} unit \"{unit_text}\""));
    }
    invalid()
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn strftime(ms: i64, fmt: &str) -> Result<String> {
    strftime_in(ms, fmt, None)
}

/// Ruby's strftime on a wall-clock time `ms` (read as UTC), in a zone (its offset in minutes and its `%Z`), UTC
/// when none.
fn strftime_in(ms: i64, fmt: &str, zone: Option<(i64, &str)>) -> Result<String> {
    let (off, abbr) = zone.unwrap_or((0, "UTC"));
    let (y, mo, d, h, mi, sec, wd) = time::fields(ms);
    let yday = time::day_of_year(y, mo, d);
    let (iso_year, iso_week) = iso_week(y, yday, wd);
    let h12 = (h + 11) % 12 + 1;
    let mut out = String::new();
    let cs: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] != '%' {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        // Ruby's directive: `%`, flags (`- _ 0 ^ #`), a width, colons (for `z`), the conversion
        // [doc ruby-doc.org Time#strftime; V stress 11-23, fixtures/stress/l2-liquid/runs/s2.stepruns.json step 2].
        let start = i;
        i += 1;
        let mut flags = String::new();
        while i < cs.len() && "-_0^#".contains(cs[i]) {
            flags.push(cs[i]);
            i += 1;
        }
        let mut width = String::new();
        while i < cs.len() && cs[i].is_ascii_digit() {
            width.push(cs[i]);
            i += 1;
        }
        let mut colons = 0;
        while i < cs.len() && cs[i] == ':' {
            colons += 1;
            i += 1;
        }
        let Some(&code) = cs.get(i) else {
            out.extend(&cs[start..]);
            break;
        };
        i += 1;
        let width: Option<usize> = width.parse().ok();
        // A number: its default width and padding, then the flags (`-` none, `_` spaces, `0` zeros).
        let num = |n: i64, w: usize, pad: char| -> String {
            let pad = if flags.contains('-') { None } else if flags.contains('_') { Some(' ') } else if flags.contains('0') { Some('0') } else { Some(pad) };
            let t = n.abs().to_string();
            let sign = if n < 0 { "-" } else { "" };
            match pad {
                None => format!("{sign}{t}"),
                Some(p) => {
                    let w = width.unwrap_or(w).saturating_sub(sign.len());
                    let fill: String = std::iter::repeat_n(p, w.saturating_sub(t.len())).collect();
                    if p == '0' { format!("{sign}{fill}{t}") } else { format!("{fill}{sign}{t}") }
                }
            }
        };
        let zone = |colons: usize| -> String {
            let sign = if off < 0 { '-' } else { '+' };
            let (hh, mm) = (off.abs() / 60, off.abs() % 60);
            match colons {
                0 => format!("{sign}{hh:02}{mm:02}"),
                1 => format!("{sign}{hh:02}:{mm:02}"),
                _ => format!("{sign}{hh:02}:{mm:02}:00"),
            }
        };
        let text = match (code, colons) {
            ('z', 0..=2) => zone(colons),
            (_, 0) => match code {
                'Y' => num(y, 0, '0'),
                'y' => num(y.rem_euclid(100), 2, '0'),
                'C' => num(y.div_euclid(100), 2, '0'),
                'm' => num(mo, 2, '0'),
                'd' => num(d, 2, '0'),
                'e' => num(d, 2, ' '),
                // The day of the year, three digits ("005", "366" [V wave 6, runs/liq-dates.stepruns.json]).
                'j' => num(yday, 3, '0'),
                'H' => num(h, 2, '0'),
                'k' => num(h, 2, ' '),
                'I' => num(h12, 2, '0'),
                'l' => num(h12, 2, ' '),
                'M' => num(mi, 2, '0'),
                'S' => num(sec, 2, '0'),
                // Week of the year, the first Sunday (`%U`) or Monday (`%W`) starting week 1; the ISO week and year.
                'U' => num((yday - 1 + 7 - wd) / 7, 2, '0'),
                'W' => num((yday - 1 + 7 - (wd + 6) % 7) / 7, 2, '0'),
                'V' => num(iso_week, 2, '0'),
                'G' => num(iso_year, 0, '0'),
                'g' => num(iso_year.rem_euclid(100), 2, '0'),
                'u' => num(if wd == 0 { 7 } else { wd }, 1, '0'),
                'w' => num(wd, 1, '0'),
                's' => num((ms - off * 60_000).div_euclid(1000), 1, '0'),
                // Fractional seconds: `%L` milliseconds, `%N` nanoseconds; the width is the number of digits.
                'L' | 'N' => {
                    let digits = width.unwrap_or(if code == 'L' { 3 } else { 9 });
                    let t = format!("{:03}", ms.rem_euclid(1000));
                    format!("{t:0<digits$}")[..digits].to_string()
                }
                'p' => (if h < 12 { "AM" } else { "PM" }).to_string(),
                'P' => (if h < 12 { "am" } else { "pm" }).to_string(),
                'A' => DAYS[wd as usize].to_string(),
                'a' => DAYS[wd as usize][..3].to_string(),
                'B' => MONTHS[(mo - 1) as usize].to_string(),
                'b' | 'h' => MONTHS[(mo - 1) as usize][..3].to_string(),
                'Z' => abbr.to_string(),
                '%' => "%".to_string(),
                'D' | 'x' => format!("{mo:02}/{d:02}/{:02}", y.rem_euclid(100)),
                'F' => format!("{y}-{mo:02}-{d:02}"),
                'T' | 'X' => format!("{h:02}:{mi:02}:{sec:02}"),
                'R' => format!("{h:02}:{mi:02}"),
                'r' => format!("{h12:02}:{mi:02}:{sec:02} {}", if h < 12 { "AM" } else { "PM" }),
                'c' => format!("{} {} {d:>2} {h:02}:{mi:02}:{sec:02} {y}", &DAYS[wd as usize][..3], &MONTHS[(mo - 1) as usize][..3]),
                'v' => format!("{d:>2}-{}-{y:04}", MONTHS[(mo - 1) as usize][..3].to_uppercase()),
                '+' => format!("{} {} {d:>2} {h:02}:{mi:02}:{sec:02} {abbr} {y}", &DAYS[wd as usize][..3], &MONTHS[(mo - 1) as usize][..3]),
                'n' => "\n".to_string(),
                't' => "\t".to_string(),
                // An unknown directive is printed as written (`%q` [V stress 11-23, s2 step 2]).
                _ => {
                    out.extend(&cs[start..i]);
                    continue;
                }
            },
            _ => {
                out.extend(&cs[start..i]);
                continue;
            }
        };
        // Text: `^` upper case, `#` the other case (`%#p` is "am"); a width pads it with spaces.
        let numeric = "YyCmdejHkIlMSUWVGguwsLN".contains(code) || code == 'z';
        let mut text = if flags.contains('^') {
            text.to_uppercase()
        } else if flags.contains('#') {
            if code == 'p' { text.to_lowercase() } else { text.to_uppercase() }
        } else {
            text
        };
        if !numeric {
            if let Some(w) = width {
                let n = text.chars().count();
                if n < w {
                    let p = if flags.contains('0') { '0' } else { ' ' };
                    text = std::iter::repeat_n(p, w - n).collect::<String>() + &text;
                }
            }
        }
        out.push_str(&text);
    }
    Ok(out)
}

/// The ISO 8601 week-numbering year and week of a date (its year, day of the year 1-366, weekday 0 = Sunday).
fn iso_week(y: i64, yday: i64, wd: i64) -> (i64, i64) {
    let iso_wd = (wd + 6) % 7 + 1;
    let weeks = |y: i64| {
        // A year has 53 weeks when it starts on a Thursday, or on a Wednesday in a leap year.
        let jan1 = (time::weekday_of(y, 1, 1) + 6) % 7 + 1;
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        if jan1 == 4 || (leap && jan1 == 3) { 53 } else { 52 }
    };
    let w = (yday - iso_wd + 10) / 7;
    if w < 1 {
        (y - 1, weeks(y - 1))
    } else if w > weeks(y) {
        (y + 1, 1)
    } else {
        (y, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(t: &str, env: Value) -> Result<Value> {
        render(&json!(t), &env)
    }

    #[test]
    fn dates_are_utc_and_months_clamp_as_in_ruby() {
        // [V stress 11-23, fixtures/stress/l2-liquid/runs/s1d.stepruns.json step 2]: Feb 28, not JavaScript's Mar 3.
        let env = json!({ "at": "2026-01-31T10:00:00Z" });
        assert_eq!(r("{{ at | date_plus: \"1 month\" }}", env.clone()).unwrap(), json!("2026-02-28T10:00:00Z"));
        assert_eq!(r("{{ at | date_minus: \"2 hours\" }}", env.clone()).unwrap(), json!("2026-01-31T08:00:00Z"));
        assert_eq!(r("{{ at | date: \"%a %b %e %I%p %%\" }}", env).unwrap(), json!("Sat Jan 31 10AM %"));
    }

    #[test]
    fn the_standard_filters() {
        let env = json!({ "items": [{ "t": "b", "q": 2 }, { "t": "A", "q": 1 }, { "t": "c", "q": null }], "s": "a,b,,c,,", "at": "2026-07-01T10:00:00Z" });
        assert_eq!(r("{{ items | size }}|{{ s | size }}|{{ 13.7 | floor }}|{{ 13.2 | ceil }}|{{ 2.345 | round: 2 }}|{{ -3 | abs }}|{{ -7 | modulo: 3 }}", env.clone()).unwrap(), json!("3|8|13|14|2.35|3|2"));
        assert_eq!(r("{{ s | split: \",\" | size }}|{{ items | map: \"t\" | sort_natural | join: \"\" }}|{{ items | map: \"t\" | sort | join: \"\" }}|{{ items | where: \"q\" | size }}|{{ items | map: \"q\" | compact | join: \"+\" }}", env.clone()).unwrap(), json!("4|Abc|Abc|2|2+1"));
        assert_eq!(r("{{ \"Hello world\" | truncate: 8 }}|{{ \"one two three\" | truncatewords: 2 }}|{{ \"abcdef\" | slice: -3, 2 }}|{{ \"<b>x</b> & y\" | strip_html }}|{{ \"a b&c\" | url_encode }}|{{ \"hi\" | base64_encode }}|{{ \"aGk=\" | base64_decode }}", env.clone()).unwrap(), json!("Hello...|one two...|de|x & y|a+b%26c|aGk=|hi"));
        assert_eq!(r("{{ at | date_in_timezone: \"%Y-%m-%d %H:%M %z\", \"Europe/Madrid\" }}|{{ at | date_plus: \"P1DT2H\" }}|{{ at | date_minus: 3600 }}", env).unwrap(), json!("2026-07-01 12:00 +0200|2026-07-02T12:00:00Z|2026-07-01T09:00:00Z"));
    }

    #[test]
    fn filters_and_assign() {
        assert_eq!(r("{{ 7 | divided_by: 2 }}/{{ 7 | divided_by: 2.0 }}/{{ 7 | divided_by: 2.5 }}/{{ \"3\" | plus: 4 }}", json!({})).unwrap(), json!("3/3.5/2.8/7"));
        assert_eq!(r("{{ l | join: \", \" }}|{{ x | default: \"d\" }}|{{ \"ab\" | replace: \"\", \"-\" }}", json!({ "l": ["a", "b"], "x": "" })).unwrap(), json!("a, b|d|a-b"));
        assert_eq!(r("{% assign k = e | downcase %}{{ k }}-{{ k | upcase }}", json!({ "e": "AbC" })).unwrap(), json!("abc-ABC"));
        assert_eq!(r("{{ \"abc\" | hmac_sha256: \"k\" }}", json!({})).unwrap(), json!("342e519ce0ad6c03a36b98eeb3f1d130db4813b9df4d1160eda488d712dc78ee"));
    }

    #[test]
    fn flow_forbids_or_flowcal_does_not_cover() {
        // A list of texts prints glued [V stress 11-23, l2-liquid runs/s3.stepruns.json step 9]; an object, a list of
        // objects and `.first` as a property are refused [V l2 s4 saves].
        assert_eq!(r("{{ o.tags }}", json!({ "o": { "tags": ["a", "b"] } })).unwrap(), json!("ab"));
        for t in ["{{ o.tags.size }}", "{{ o.tags[0] }}", "{{ o }}", "{{ o.lines }}", "{{ o.tags.first }}", "{{ 1 | pluralize: 'a', 'b' }}"] {
            assert!(!r(t, json!({ "o": { "tags": ["a"], "lines": [{ "q": 1 }] } })).unwrap_err().is_not_covered(), "{t}: Flow refuses it");
        }
        for t in ["{{ o.created_at }}", "{{ x | find_index: 'a' }}"] {
            assert!(r(t, json!({ "o": { "tags": ["a"] }, "x": "a" })).unwrap_err().is_not_covered(), "{t}");
        }
        for t in ["{% include 'x' %}", "{% if x == 1 | plus: 1 %}y{% endif %}"] {
            assert!(r(t, json!({ "x": 1 })).unwrap_err().is_not_covered(), "{t}");
        }
        for t in ["{% if x %}y", "{% endif %}", "{% for a b %}{% endfor %}", "{% capture %}x{% endcapture %}", "{% for a in b %}"] {
            assert!(!r(t, json!({ "x": 1 })).unwrap_err().is_not_covered(), "{t}");
        }
    }

    #[test]
    fn if_elsif_else_unless_case() {
        let t = "{% if n > 2 %}big{% elsif n == 2 %}two{% else %}small{% endif %}";
        assert_eq!(r(t, json!({ "n": 3 })).unwrap(), json!("big"));
        assert_eq!(r(t, json!({ "n": 2.0 })).unwrap(), json!("two"));
        assert_eq!(r(t, json!({ "n": 1 })).unwrap(), json!("small"));
        assert_eq!(r("{% unless t contains 'vip' %}std{% else %}vip{% endunless %}", json!({ "t": ["a", "vip"] })).unwrap(), json!("vip"));
        assert_eq!(r("{% if a and b or c %}y{% else %}n{% endif %}", json!({ "a": false, "b": true, "c": true })).unwrap(), json!("n"));
        assert_eq!(r("{% if s == empty %}e{% endif %}{% if x %}x{% endif %}{% if z %}z{% endif %}", json!({ "s": "", "x": 0, "z": null })).unwrap(), json!("ex"));
        assert_eq!(r("{% case c %}{% when 'FR', 'BE' %}fr{% when 'US' %}us{% else %}other{% endcase %}", json!({ "c": "BE" })).unwrap(), json!("fr"));
        assert_eq!(r("{% if t contains \"a b\" %}y{% endif %}", json!({ "t": "xa by" })).unwrap(), json!("y"));
    }

    #[test]
    fn for_forloop_capture_and_the_bundle_sum() {
        let lines = json!({ "order": { "lineItems": [
            { "quantity": 2, "lineItemGroup": { "productId": "gid://shopify/Product/1" } },
            { "quantity": 1, "lineItemGroup": null },
            { "quantity": 3, "lineItemGroup": { "productId": "gid://shopify/Product/2" } }
        ] } });
        let t = "{% assign n = 0 %}{% for li in order.lineItems %}{% if li.lineItemGroup %}{% assign n = n | plus: li.quantity %}{% endif %}{% endfor %}{{ n }}";
        assert_eq!(r(t, lines.clone()).unwrap(), json!("5"));
        assert_eq!(r("{% for li in order.lineItems %}{{ forloop.index }}/{{ forloop.length }}{% unless forloop.last %},{% endunless %}{% endfor %}", lines.clone()).unwrap(), json!("1/3,2/3,3/3"));
        assert_eq!(r("{% for i in (1..5) limit: 2 offset: 1 %}{{ i }}{% endfor %}|{% for i in (1..3) reversed %}{{ i }}{% if i == 2 %}{% break %}{% endif %}{% endfor %}", json!({})).unwrap(), json!("23|32"));
        assert_eq!(r("{% for x in none %}a{% else %}empty{% endfor %}", json!({})).unwrap(), json!("empty"));
        assert_eq!(r("{% capture m %}Hi {{ who }}{% endcapture %}{{ m | upcase }}", json!({ "who": "Ann" })).unwrap(), json!("HI ANN"));
        assert_eq!(r("a {%- if true -%} b {%- endif -%} c{% comment %}{{ nope }}{% endcomment %}{% raw %}{{ x }}{% endraw %}", json!({})).unwrap(), json!("abc{{ x }}"));
        assert!(r("{% for li in order.lineItems %}{{ li.quantity.size }}{% endfor %}", lines).is_err());
    }

    #[test]
    fn ruby_numbers_dates_and_zones_as_the_store_printed_them() {
        // [V wave 6, runs/liq-numbers.stepruns.json]
        let t = "{{ 7 | divided_by: 2 }}|{{ 7.0 | divided_by: 2 }}|{{ -3.7 | round }}|{{ 3.14159 | round: 2 }}|{{ 4.2 | ceil }}|{{ 4.8 | floor }}|{{ -5 | abs }}|{{ 3 | at_least: 5 }}|{{ 9 | at_most: 5 }}|{{ 10 | modulo: 3 }}|{{ \"3\" | plus: 2 }}|{{ 2 | times: 1.5 }}|{{ 5 | minus: 7.5 }}|{{ 1.0 | plus: 1 }}";
        assert_eq!(r(t, json!({})).unwrap(), json!("3|3.5|-4|3.14|5|4|5|5|5|1|5|3.0|-2.5|2.0"));
        // [V wave 6, runs/agg.stepruns.json]: Sum's Float 50.
        assert_eq!(r("{{ sum }}|{{ sum | floor }}", json!({ "sum": 50.0 })).unwrap(), json!("50.0|50"));
        assert_eq!(r("{{ 0.1 | plus: 0.2 }}|{{ -7 | divided_by: 2 }}|{{ -7 | modulo: 3 }}|{{ 2.675 | round: 2 }}", json!({})).unwrap(), json!("0.3|-4|2|2.68"));
        assert_eq!(ruby_float(1e20), "1.0e+20");
        assert_eq!(ruby_float(1.5e-5), "1.5e-05");
        assert!(r("{{ 1 | divided_by: 0 }}", json!({})).is_err());
        // [V wave 6, runs/liq-nondates.stepruns.json]
        let t = "{{ \"42\" | date: \"%Y\" }}|{{ \"-3.5\" | date: \"%Y-%m-%d\" }}|{{ \"2026-11-19\" | date: \"%H:%M\" }}|{{ \"2026-11-19\" | date: \"%Y-%m-%dT%H:%M:%S%z\" }}|{{ \"nonsense\" | date: \"%Y\" }}";
        assert_eq!(r(t, json!({})).unwrap(), json!("1970|-3.5|00:00|2026-11-19T00:00:00+0000|nonsense"));
        // [V wave 6, runs/liq-arrays.stepruns.json]
        let e = r("{{ \"a,b\" | split: \",\" | concat: \"c\" | join: \"\" }}", json!({})).unwrap_err();
        assert_eq!(e.message(), "Liquid error: concat filter requires an array argument");
        // [V wave 6, runs/liq-zones.stepruns.json]
        let t = "{{ shop.ianaTimezone }}|{{ scheduledAt | date_in_timezone: \"%Y-%m-%d %H:%M %z\", shop.ianaTimezone }}|{{ scheduledAt | date_in_timezone: \"%H:%M %z %Z\", \"Europe/Madrid\" }}|{{ \"2026-07-01T12:00:00Z\" | date_in_timezone: \"%H:%M %z\", \"America/New_York\" }}|{{ \"2026-07-01T12:00:00Z\" | date_in_timezone: \"%H:%M %z\", \"Australia/Sydney\" }}";
        let env = json!({ "shop": { "ianaTimezone": "America/New_York" }, "scheduledAt": "2026-11-22T00:00:00Z" });
        assert_eq!(r(t, env).unwrap(), json!("America/New_York|2026-11-21 19:00 -0500|01:00 +0100 CET|08:00 -0400|22:00 +1000"));
    }

    #[test]
    fn free_names_and_aliases() {
        let t = "{% assign n = 0 %}{% for li in order.lineItems %}{% if li.quantity > min %}{% assign n = n | plus: li.quantity %}{% endif %}{{ forloop.index }}{% endfor %}{{ n }}{{ ghost }}";
        assert_eq!(free_names(t).unwrap(), vec!["order", "min", "ghost"]);
        assert_eq!(for_aliases("{% for li in order.lineItems %}{% for d in li.discountAllocations %}{% endfor %}{% endfor %}"), vec![("li".to_string(), "order.lineItems".to_string()), ("d".to_string(), "order.lineItems.discountAllocations".to_string())]);
    }
}
