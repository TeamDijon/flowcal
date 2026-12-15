//! The conformance protocol (fixtures/conformance/README.md): one request in, one result out, JSON. The runner has
//! inlined every file a case names. A kind the Rust build does not do yet answers `unsupported`.

use crate::condition::{condition_source, evaluate};
use crate::engine::{run, Mode};
use crate::parse::parse_text;
use crate::scenario::play;
use crate::store::{FixtureStore, Store};
use crate::{error, Result};
use serde_json::{json, Value};

/// Kinds the Rust build does not answer yet.
const LATER: [(&str, &str); 0] = [];

/// The kinds a request may name, in the protocol's order (fixtures/conformance/README.md).
pub const KINDS: [&str; 10] = ["parse", "condition-source", "liquid", "runcode", "condition", "validate", "export", "store", "run", "scenario"];

pub fn conform(q: &Value) -> Value {
    conform_on(q, None)
}

/// `lsf`: the store cases (`store`, `run`, `scenario`) are played on lsf at that url (`flowcal conform --store
/// lsf:<url>`), each case's store seeded into lsf's default shop first; the other kinds do not touch a store.
pub fn conform_on(q: &Value, lsf: Option<&str>) -> Value {
    LSF.with(|l| *l.borrow_mut() = lsf.map(str::to_string));
    let kind = q.get("kind").and_then(Value::as_str).unwrap_or("");
    if let Some((_, step)) = LATER.iter().find(|(k, _)| *k == kind) {
        return json!({ "error": { "kind": "unsupported", "message": format!("kind {kind}: the Rust build has it from {step}") } });
    }
    let r = match kind {
        "parse" => text(q, "workflow").and_then(|t| parse_text(t)).map(|w| w.to_json()),
        "condition-source" => condition_source(q.get("field").unwrap_or(&Value::Null)).map(|e| json!({ "expression": e })),
        "liquid" => {
            crate::liquid::set_now(q.get("now").and_then(Value::as_str).and_then(crate::time::parse).unwrap_or(0));
            crate::liquid::render(q.get("template").unwrap_or(&Value::Null), q.get("env").unwrap_or(&json!({}))).map(|o| json!({ "output": o }))
        }
        "runcode" => {
            let t = |k: &str| q.get(k).and_then(Value::as_str).unwrap_or("");
            crate::runcode::run_code(t("code"), t("inputQuery"), t("outputSchema"), q.get("env").unwrap_or(&json!({}))).map(|r| json!({ "input": r.input, "output": r.output, "logs": r.logs }))
        }
        "condition" => text(q, "expression").and_then(|e| evaluate(e, q.get("env").unwrap_or(&json!({})))).map(|(value, seen)| json!({ "value": value, "seen": seen })),
        "validate" => text(q, "workflow").map(crate::validate::validate_text),
        // export: { workflow, flow? } -> { body } or { flow } (export.rs).
        "export" => text(q, "workflow").and_then(|t| if q.get("flow") == Some(&Value::Bool(true)) { crate::export::flow_file(t).map(|f| json!({ "flow": f })) } else { crate::export::body(t).map(|b| json!({ "body": b })) }),
        "store" => store(q),
        "run" => run_kind(q),
        "scenario" => scenario(q),
        _ => {
            let said = match q.get("kind") {
                None => "the request has no \"kind\"".to_string(),
                Some(Value::String(k)) if k.is_empty() => "the request's \"kind\" is empty".to_string(),
                Some(Value::String(k)) => format!("unknown kind {k}"),
                Some(k) => format!("\"kind\" is a text, got {k}"),
            };
            return json!({ "error": { "kind": "unsupported", "message": format!("{said}: one of {}", KINDS.join(", ")) } });
        }
    };
    match r {
        Ok(v) => v,
        Err(e) => json!({ "error": { "kind": if e.is_not_covered() { "not_covered" } else { "error" }, "message": e.message() } }),
    }
}

fn text<'a>(q: &'a Value, k: &str) -> Result<&'a str> {
    q.get(k).and_then(Value::as_str).map_or_else(|| error(format!("request: {k} missing")), Ok)
}

fn semantics(q: &Value) -> Option<&str> {
    q.get("semantics").and_then(Value::as_str)
}

thread_local! {
    static LSF: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The case's store: the fixture store, or lsf seeded with the same data (`semantics` is then lsf's pin, and a
/// request's `semantics` is not read: lsf's semantics are lsf's).
fn open_store(data: &Value, semantics: Option<&str>) -> Result<Box<dyn Store>> {
    match LSF.with(|l| l.borrow().clone()) {
        Some(url) => {
            let mut s = crate::lsf::LsfStore::connect(&url, None)?;
            s.seed(data)?;
            Ok(Box::new(s))
        }
        None => Ok(Box::new(FixtureStore::new(data, semantics)?)),
    }
}

fn store(q: &Value) -> Result<Value> {
    let mut s = open_store(q.get("store").unwrap_or(&json!({})), semantics(q))?;
    if let Some(now) = q.get("now").and_then(Value::as_str) {
        s.set_now(now);
    }
    let mut results = vec![];
    for op in q.get("ops").and_then(Value::as_array).into_iter().flatten() {
        let args = op.get("args").unwrap_or(&Value::Null);
        results.push(match op.get("op").and_then(Value::as_str).unwrap_or("") {
            "metafieldsSet" => s.metafields_set(args.as_array().map(Vec::as_slice).unwrap_or(&[]))?,
            "tagsAdd" => {
                let id = args.get(0).and_then(Value::as_str).unwrap_or("");
                let tags = args.get(1).and_then(Value::as_array).cloned().unwrap_or_default();
                s.tags_add(id, &tags)?
            }
            "customerUpdate" => s.customer_update(args)?,
            "orderCreate" => s.order_create(args)?,
            "query" => s.query(args.get("query").and_then(Value::as_str).unwrap_or(""), args.get("variables").unwrap_or(&json!({})))?,
            // Any other op is a mutation by name, its args the variables (Store::mutate).
            other => s.mutate(other, args)?,
        });
    }
    Ok(json!({ "results": results, "endState": s.snapshot()?, "writes": s.writes() }))
}

fn run_kind(q: &Value) -> Result<Value> {
    let mut wf = parse_text(text(q, "workflow")?)?;
    // `fill`: the blank required fields a merchant fills before using a template (fixtures/templates/events.json).
    let filled = q.get("fill").map(|f| crate::tasks::fill_blanks(&mut wf, f)).unwrap_or_default();
    let mut s = open_store(q.get("store").unwrap_or(&json!({})), semantics(q))?;
    let mut r = run(&wf, q.get("event").unwrap_or(&json!({})), &mut *s, Mode::parse(q.get("mode").and_then(Value::as_str))?)?;
    r["endState"] = s.snapshot()?;
    r["writes"] = Value::Array(s.writes());
    if q.get("fill").is_some() {
        r["filled"] = json!(filled.iter().map(|(s, f)| json!({ "stepId": s, "field": f })).collect::<Vec<_>>());
    }
    Ok(r)
}

fn scenario(q: &Value) -> Result<Value> {
    let sc = q.get("scenario").unwrap_or(&Value::Null);
    for ev in sc.get("timeline").and_then(Value::as_array).into_iter().flatten() {
        if let Some(expect) = ev.get("expect") {
            crate::scenario::expectations(expect)?;
        }
    }
    let workflows = sc.get("workflows").and_then(Value::as_array).into_iter().flatten().map(|t| t.as_str().map_or_else(|| error("scenario: a workflow is not a text"), parse_text)).collect::<Result<Vec<_>>>()?;
    if LSF.with(|l| l.borrow().is_none()) {
        return play(sc, &workflows, semantics(q));
    }
    let mut s = open_store(sc.get("store").unwrap_or(&json!({})), None)?;
    crate::scenario::play_on(sc, &workflows, &mut *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_kind_is_answered_and_an_unknown_one_lists_them() {
        for k in KINDS {
            assert_ne!(conform(&json!({ "kind": k }))["error"]["kind"], "unsupported", "{k}");
        }
        let m = conform(&json!({}))["error"]["message"].as_str().unwrap_or("").to_string();
        assert!(m.starts_with("the request has no \"kind\": one of parse, "), "{m}");
        let m = conform(&json!({ "kind": "nope" }))["error"]["message"].as_str().unwrap_or("").to_string();
        assert!(m.starts_with("unknown kind nope: one of "), "{m}");
    }
}
