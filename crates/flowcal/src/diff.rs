//! The convergence diff: Flowcal's trace against the store's `stepRuns` for the same workflow and fixture (the port
//! of Node 0.1's src/diff.js, in git history since R4: same rows, same verdicts). Executions are paired by step id and `iterationTrail` ("[]"
//! outside a loop, "[0]", "[1,2]" inside; the store serves it), and by order when one side has no trail. The store's
//! input/output/logs are AutomationRunData { state, value }: a value counts only when `state` is "available"
//! (otherwise null); a JSON text counts as the value it holds. Each field gives a row: match, differs, or missing on
//! one side. A row that differs is a candidate for the fidelity map (domains shopify/flowcal-fidelity.md), or for
//! lsf's if lsf caused it.

use serde_json::{json, Map, Value};

fn status(v: &Value) -> Value {
    match v.as_str() {
        Some("SUCCEEDED" | "SUCCESS" | "COMPLETED") => json!("SUCCEEDED"),
        Some("FAILED" | "ERROR") => json!("FAILED"),
        _ => v.clone(),
    }
}

/// Keys sorted; a string holding a JSON object or list counts as that value.
fn canon(v: &Value) -> Value {
    match v {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Null) => Value::Null,
            Ok(p @ (Value::Object(_) | Value::Array(_))) => canon(&p),
            _ => v.clone(),
        },
        Value::Array(a) => Value::Array(a.iter().map(canon).collect()),
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), canon(&m[k]))).collect())
        }
        x => x.clone(),
    }
}

fn run_data(v: &Value) -> Value {
    match v {
        Value::Object(m) if m.contains_key("state") && m.contains_key("value") => {
            if m["state"] == "available" { m["value"].clone() } else { Value::Null }
        }
        x => x.clone(),
    }
}

fn step_id(e: &Value) -> String {
    match &e["stepId"] {
        Value::String(s) => s.clone(),
        x => x.to_string(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Diff {
    pub rows: Vec<Value>,
    pub matched: usize,
    pub differs: usize,
    pub missing: usize,
}

/// Pairs two traces and compares `fields` (the store's step runs may be the second list, unchanged).
pub fn diff_trace(local: &[Value], store: &[Value], fields: &[&str], ignore: &[String]) -> Diff {
    let has_trail = |l: &[Value]| !l.is_empty() && l.iter().all(|e| e["iterationTrail"].is_string());
    let keyed = has_trail(local) && has_trail(store);
    // id -> executions in order, ids in first-seen order; then key -> (id, n, entry), first position kept on a repeat.
    let index = |list: &[Value]| -> Vec<(String, (String, Value, Value))> {
        let mut groups: Vec<(String, Vec<&Value>)> = vec![];
        for e in list.iter().filter(|e| !ignore.contains(&step_id(e))) {
            let id = step_id(e);
            match groups.iter_mut().find(|(g, _)| *g == id) {
                Some((_, xs)) => xs.push(e),
                None => groups.push((id, vec![e])),
            }
        }
        let mut out: Vec<(String, (String, Value, Value))> = vec![];
        for (id, xs) in groups {
            for (i, e) in xs.into_iter().enumerate() {
                let (key, n) = if keyed {
                    let t = e["iterationTrail"].as_str().unwrap_or("").to_string();
                    (format!("{id}@{t}"), json!(t))
                } else {
                    (format!("{id}#{i}"), json!(i))
                };
                let item = (id.clone(), n, e.clone());
                match out.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = item,
                    None => out.push((key, item)),
                }
            }
        }
        out
    };
    let (l, s) = (index(local), index(store));
    let mut keys: Vec<&String> = l.iter().map(|(k, _)| k).collect();
    for (k, _) in &s {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    let find = |list: &[(String, (String, Value, Value))], k: &str| list.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    let mut d = Diff::default();
    for k in keys {
        let (a, b) = (find(&l, k), find(&s, k));
        let (id, n) = a.as_ref().or(b.as_ref()).map(|(id, n, _)| (id.clone(), n.clone())).expect("one side has the key");
        let (Some((_, _, a)), Some((_, _, b))) = (&a, &b) else {
            let verdict = if a.is_some() { "missing-store" } else { "missing-local" };
            d.missing += 1;
            d.rows.push(json!({ "stepId": id, "n": n, "field": "*", "verdict": verdict }));
            continue;
        };
        for f in fields {
            let (x, y) = if *f == "status" { (status(&a[*f]), status(&b[*f])) } else { (run_data(&a[*f]), run_data(&b[*f])) };
            let same = canon(&x).to_string() == canon(&y).to_string();
            let mut row = Map::new();
            row.insert("stepId".into(), json!(id));
            row.insert("n".into(), n.clone());
            row.insert("field".into(), json!(f));
            row.insert("verdict".into(), json!(if same { "match" } else { "differs" }));
            if same {
                d.matched += 1;
            } else {
                d.differs += 1;
                row.insert("local".into(), x);
                row.insert("store".into(), y);
            }
            d.rows.push(Value::Object(row));
        }
    }
    d
}

/// The trace in a file: a `flowcal run` result ({ trace }), a scenario's run, or a bare list.
pub fn trace_of(v: &Value) -> Vec<Value> {
    v.get("trace").unwrap_or(v).as_array().cloned().unwrap_or_default()
}

/// The step runs in a file: 05-step-runs' answer, oracle/step-runs.mjs's { run, nodes }, or a bare list.
pub fn step_runs_of(v: &Value) -> Vec<Value> {
    let picked = v
        .pointer("/automationWorkflowRun/stepRuns/nodes")
        .or_else(|| v.pointer("/stepRuns/nodes"))
        .or_else(|| v.get("nodes"))
        .unwrap_or(v);
    picked.as_array().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_by_step_and_trail_and_names_what_differs() {
        let local = vec![
            json!({ "stepId": "1", "iterationTrail": "[]", "status": "SUCCEEDED", "input": null, "output": { "a": 1 } }),
            json!({ "stepId": "5", "iterationTrail": "[0]", "status": "SUCCEEDED", "input": { "tags": ["x"] }, "output": null }),
            json!({ "stepId": "5", "iterationTrail": "[1]", "status": "SUCCEEDED", "input": { "tags": ["y"] }, "output": null }),
        ];
        // The store: sorted by step id, JSON texts, run data, its own status spelling; one execution missing.
        let store = vec![
            json!({ "stepId": "5", "iterationTrail": "[1]", "status": "SUCCESS", "input": { "state": "available", "value": "{\"tags\":[\"y\"]}" }, "output": { "state": "unavailable", "value": "x" } }),
            json!({ "stepId": "1", "iterationTrail": "[]", "status": "SUCCEEDED", "input": null, "output": "{\"a\":2}" }),
        ];
        let d = diff_trace(&local, &store, &["status", "input", "output"], &[]);
        assert_eq!((d.matched, d.differs, d.missing), (5, 1, 1));
        let off: Vec<String> = d.rows.iter().filter(|r| r["verdict"] != "match").map(|r| format!("{}{}{}", r["stepId"], r["n"], r["verdict"])).collect();
        assert_eq!(off, vec![r#""1""[]""differs""#, r#""5""[0]""missing-store""#]);
        assert_eq!(diff_trace(&local, &store, &["status"], &["1".into(), "5".into()]).rows.len(), 0);
    }
}
