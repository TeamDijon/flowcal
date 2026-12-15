//! `flowcal compare <scenario> --store fixture --store lsf:<url>`: one scenario played on two stores, both traces in one
//! table. Each row is a step of a run (paired by the run's time and order, the step by its id and iteration), an
//! outbox entry, or a field of a record's end state; a row whose two sides differ is named (what differs) and
//! attributed:
//!
//! - **not covered**: a side's step failed "not covered", or a side's run carries a "not covered" warning (lsf cannot
//!   make what the scenario asks: a bundle line), and the row's difference follows from it;
//! - **lsf**: a known lsf row of domains `shopify/lsf-fidelity.md` (A9: a metafield write leaves updatedAt; A10: a
//!   case-only email change is stored), or one the scenario names in `compare.known`;
//! - **Flowcal**: one the scenario names in `compare.known` with `"to": "Flowcal"` (the fixture store's model);
//! - **unattributed**: none of these. An unattributed difference makes the exit status 1: a new difference is never
//!   passed silently, it is looked at and named (in the scenario, or as a row of the fidelity files).
//!
//! The scenario may carry `"compare": { "known": [{ "where": "<text in the row's place>", "field"?: "<field>",
//! "to": "lsf"|"Flowcal"|"not covered", "reason": "..." }] }`. End-state fields only one store reports (lsf's
//! displayFinancialStatus, closed) are listed once, not compared.

use serde_json::{json, Map, Value};

/// One side: its label (`fixture (store)`, `lsf (lsf-0.3.0)`) and its scenario result (scenario::play's).
pub struct Side<'a> {
    pub label: String,
    pub out: &'a Value,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// The runs paired: by time, then by order among the runs at that time.
fn pair_runs<'a>(a: &'a [Value], b: &'a [Value]) -> Vec<(Option<&'a Value>, Option<&'a Value>)> {
    let key = |l: &'a [Value]| {
        let mut seen: Map<String, Value> = Map::new();
        l.iter()
            .map(|r| {
                let at = s(&r["at"]).to_string();
                let n = seen.get(&at).and_then(Value::as_u64).unwrap_or(0);
                seen.insert(at.clone(), json!(n + 1));
                (format!("{at}#{n}"), r)
            })
            .collect::<Vec<_>>()
    };
    let (ka, kb) = (key(a), key(b));
    let mut out: Vec<(Option<&Value>, Option<&Value>)> = ka.iter().map(|(k, r)| (Some(*r), kb.iter().find(|(x, _)| x == k).map(|(_, r)| *r))).collect();
    for (k, r) in &kb {
        if !ka.iter().any(|(x, _)| x == k) {
            out.push((None, Some(*r)));
        }
    }
    out
}

fn step_key(e: &Value) -> String {
    format!("{}{}", s(&e["stepId"]), e["iterationTrail"].as_str().filter(|t| *t != "[]").unwrap_or(""))
}

/// The run-level "not covered" warnings of a run (lsf's dropped bundle line).
fn not_covered_warnings(r: Option<&Value>) -> Vec<String> {
    r.and_then(|r| r["warnings"].as_array()).into_iter().flatten().filter_map(Value::as_str).filter(|w| w.contains("not covered")).map(str::to_string).collect()
}

fn status_of(e: Option<&Value>) -> String {
    match e {
        None => "absent".into(),
        Some(e) if e["notCovered"] == true => "NOT COVERED".into(),
        Some(e) => s(&e["status"]).to_string(),
    }
}

struct Known {
    rows: Vec<Value>,
}

impl Known {
    fn find(&self, place: &str, field: &str) -> Option<Value> {
        self.rows.iter().find(|k| place.contains(s(&k["where"])) && k.get("field").is_none_or(|f| s(f) == field)).map(|k| json!({ "to": k["to"], "reason": k["reason"] }))
    }
}

/// Compares two scenario results; `sc` is the scenario (its `compare.known`).
pub fn compare(sc: &Value, a: &Side, b: &Side) -> Value {
    let known = Known { rows: sc.pointer("/compare/known").and_then(Value::as_array).cloned().unwrap_or_default() };
    let mut rows = vec![];
    let empty = vec![];
    let ra = a.out["runs"].as_array().unwrap_or(&empty);
    let rb = b.out["runs"].as_array().unwrap_or(&empty);
    for (n, (x, y)) in pair_runs(ra, rb).into_iter().enumerate() {
        let r0 = x.or(y).expect("one side");
        let at = s(&r0["at"]).to_string();
        let wf = r0["workflow"].as_str().unwrap_or("(unnamed)").to_string();
        let warn: Vec<String> = not_covered_warnings(x).into_iter().map(|w| format!("{}: {w}", a.label)).chain(not_covered_warnings(y).into_iter().map(|w| format!("{}: {w}", b.label))).collect();
        let empty_t = vec![];
        let ta = x.and_then(|r| r["trace"].as_array()).unwrap_or(&empty_t);
        let tb = y.and_then(|r| r["trace"].as_array()).unwrap_or(&empty_t);
        let mut keys: Vec<String> = ta.iter().map(step_key).collect();
        keys.extend(tb.iter().map(step_key).filter(|k| !ta.iter().any(|e| &step_key(e) == k)));
        for k in keys {
            let ea = ta.iter().find(|e| step_key(e) == k);
            let eb = tb.iter().find(|e| step_key(e) == k);
            let e0 = ea.or(eb).expect("one side");
            let task = e0["taskId"].as_str().unwrap_or("condition").trim_start_matches("shopify::admin::").trim_start_matches("shopify::flow::").to_string();
            let mut fields = vec![];
            for f in ["status", "input", "output", "error"] {
                let (va, vb) = (ea.map(|e| e[f].clone()), eb.map(|e| e[f].clone()));
                if va != vb {
                    fields.push(f);
                }
            }
            let place = format!("run {} {wf} step {k} {task}", n + 1);
            let attribution = if fields.is_empty() {
                Value::Null
            } else if let Some(e) = [(ea, &a.label), (eb, &b.label)].iter().find_map(|(e, l)| e.filter(|e| e["notCovered"] == true).map(|e| format!("{l}: {}", s(&e["error"])))) {
                json!({ "to": "not covered", "reason": e })
            } else if let Some(w) = warn.first() {
                json!({ "to": "not covered", "reason": w })
            } else {
                known.find(&place, fields[0]).unwrap_or_else(|| json!({ "to": "unattributed", "reason": "" }))
            };
            rows.push(json!({ "kind": "step", "at": at, "run": n + 1, "workflow": wf, "place": place, "step": k, "task": task, "left": status_of(ea), "right": status_of(eb), "differs": fields, "attribution": attribution }));
        }
        // The outbox, entry by entry (email, HTTP: recorded, never sent).
        let empty_o = vec![];
        let oa = x.and_then(|r| r["outbox"].as_array()).unwrap_or(&empty_o);
        let ob = y.and_then(|r| r["outbox"].as_array()).unwrap_or(&empty_o);
        for i in 0..oa.len().max(ob.len()) {
            let (va, vb) = (oa.get(i), ob.get(i));
            let label = |v: Option<&Value>| v.map_or_else(|| "absent".to_string(), |m| format!("{} {}", s(&m["kind"]), s(&m["stepId"])));
            let differs = va != vb;
            let place = format!("run {} {wf} outbox {}", n + 1, i + 1);
            let attribution = if !differs {
                Value::Null
            } else if let Some(w) = warn.first() {
                json!({ "to": "not covered", "reason": w })
            } else {
                known.find(&place, "outbox").unwrap_or_else(|| json!({ "to": "unattributed", "reason": "" }))
            };
            rows.push(json!({ "kind": "outbox", "at": at, "run": n + 1, "workflow": wf, "place": place, "step": "", "task": "outbox", "left": label(va), "right": label(vb), "differs": if differs { json!(["entry"]) } else { json!([]) }, "attribution": attribution }));
        }
    }
    // The records a run with a "not covered" warning was triggered on: their end state follows from it too.
    let mut touched: Vec<(String, String)> = vec![];
    for (r, label) in ra.iter().map(|r| (r, &a.label)).chain(rb.iter().map(|r| (r, &b.label))) {
        if let Some(w) = not_covered_warnings(Some(r)).first() {
            let first = r["trace"].get(0).map(|e| e["output"].clone()).unwrap_or(Value::Null);
            for v in first.as_object().into_iter().flatten().map(|(_, v)| v) {
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    touched.push((id.to_string(), format!("{label}: {w}")));
                }
            }
        }
    }
    let (end, one_sided) = end_state(a, b, &known, &touched);
    rows.extend(end);
    let differing: Vec<&Value> = rows.iter().filter(|r| r["differs"].as_array().is_some_and(|d| !d.is_empty())).collect();
    let count = |to: &str| differing.iter().filter(|r| r["attribution"]["to"] == to).count();
    json!({
        "left": a.label, "right": b.label,
        "rows": rows.clone(),
        "summary": {
            "rows": rows.len(), "same": rows.len() - differing.len(), "differs": differing.len(),
            "notCovered": count("not covered"), "lsf": count("lsf"), "flowcal": count("Flowcal"), "unattributed": count("unattributed"),
        },
        "failures": { "left": a.out["failures"].as_array().map_or(0, Vec::len), "right": b.out["failures"].as_array().map_or(0, Vec::len) },
        "oneSidedFields": one_sided,
    })
}

/// The end state, record by record (customers, orders, others by id), field by field (the fields both stores report).
fn end_state(a: &Side, b: &Side, known: &Known, touched: &[(String, String)]) -> (Vec<Value>, Value) {
    let records = |out: &Value| -> Vec<Value> { ["customers", "orders", "others"].iter().flat_map(|k| out["endState"][*k].as_array().cloned().unwrap_or_default()).collect() };
    let (la, lb) = (records(a.out), records(b.out));
    let writes_b = b.out["writes"].as_array().cloned().unwrap_or_default();
    let mut rows = vec![];
    let mut one_sided: Map<String, Value> = Map::new();
    let mut ids: Vec<String> = la.iter().map(|r| s(&r["id"]).to_string()).collect();
    ids.extend(lb.iter().map(|r| s(&r["id"]).to_string()).filter(|i| !la.iter().any(|r| s(&r["id"]) == i)));
    for id in ids {
        let ra = la.iter().find(|r| s(&r["id"]) == id);
        let rb = lb.iter().find(|r| s(&r["id"]) == id);
        let case_only_email = ra.zip(rb).is_some_and(|(x, y)| x["email"] != y["email"] && s(&x["email"]).to_lowercase() == s(&y["email"]).to_lowercase());
        let not_covered = touched.iter().find(|(t, _)| *t == id).map(|(_, w)| w.clone());
        let mut keys: Vec<String> = ra.and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k.clone()).collect();
        keys.extend(rb.and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k.clone()).filter(|k| !ra.is_some_and(|r| r.get(k).is_some())));
        for k in keys.into_iter().filter(|k| k != "id") {
            let (va, vb) = (ra.and_then(|r| r.get(&k)), rb.and_then(|r| r.get(&k)));
            if ra.is_some() && rb.is_some() && (va.is_none() || vb.is_none()) {
                let side = if va.is_some() { &a.label } else { &b.label };
                one_sided.insert(k.clone(), json!(side));
                continue;
            }
            let differs = va != vb;
            let place = format!("end {id} {k}");
            let attribution = if !differs {
                Value::Null
            } else if let Some(k2) = known.find(&place, &k) {
                k2
            } else if let Some(w) = &not_covered {
                json!({ "to": "not covered", "reason": w })
            } else if k == "updatedAt" && case_only_email {
                json!({ "to": "lsf", "reason": "A10 (domains shopify/lsf-fidelity.md): the case-only email change lsf stores moves updatedAt" })
            } else if k == "updatedAt" && writes_b.iter().any(|w| s(&w["op"]) == "metafieldsSet" && s(&w["id"]) == id) && b.label.starts_with("lsf") {
                json!({ "to": "lsf", "reason": "A9 (domains shopify/lsf-fidelity.md): a metafield write leaves updatedAt on lsf; the store moves it (the 19/11 probe 19/11)" })
            } else if k == "email" && va.zip(vb).is_some_and(|(x, y)| s(x).to_lowercase() == s(y).to_lowercase()) {
                json!({ "to": "lsf", "reason": "A10 (domains shopify/lsf-fidelity.md): a case-only email change is stored on lsf; the store ignores it (the 19/11 probe 19/11)" })
            } else {
                json!({ "to": "unattributed", "reason": "" })
            };
            let show = |v: Option<&Value>| v.map_or_else(|| "absent".to_string(), |v| match v { Value::String(t) => t.clone(), x => x.to_string() });
            rows.push(json!({ "kind": "end", "at": "end", "run": null, "workflow": id, "place": place, "step": "", "task": k, "left": show(va), "right": show(vb), "differs": if differs { json!([k]) } else { json!([]) }, "attribution": attribution }));
        }
    }
    (rows, Value::Object(one_sided))
}

/// The table as text, within 100 columns: a header line per run (its number, time and workflow) and per end-state
/// record, then one row per step or field (left, right, same or DIFFERS and to whom it is attributed; under a
/// difference, what differs and why, wrapped), then the counts.
pub fn text(c: &Value, title: &str) -> String {
    const W: usize = 21;
    let was_cut = std::cell::Cell::new(false);
    let cut = |t: &str, n: usize| {
        if t.chars().count() > n {
            was_cut.set(true);
            format!("{}~", t.chars().take(n - 1).collect::<String>())
        } else {
            t.to_string()
        }
    };
    let mut out = format!("compare {title}\n  left:  {}\n  right: {}\n\n", s(&c["left"]), s(&c["right"]));
    out += &format!("  {:<28}{:<w$} {:<w$} {}\n", "step / field", "left", "right", "verdict", w = W);
    let mut last: Option<(Value, String)> = None;
    let mut last_reason = String::new();
    for r in c["rows"].as_array().into_iter().flatten() {
        let group = (r["run"].clone(), s(&r["workflow"]).to_string());
        if last.as_ref() != Some(&group) {
            out += &if r["kind"] == "end" { format!("end state of {}\n", group.1) } else { format!("run {} at {}: {}\n", r["run"], s(&r["at"]), group.1) };
            last = Some(group);
        }
        let step = if r["kind"] == "step" { format!("{:>3} {}", s(&r["step"]), s(&r["task"])) } else { s(&r["task"]).to_string() };
        let differs: Vec<&str> = r["differs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let verdict = if differs.is_empty() { "same".to_string() } else { format!("DIFFERS -> {}", s(&r["attribution"]["to"])) };
        out += &format!("  {:<28}{:<w$} {:<w$} {verdict}\n", cut(&step, 27), cut(s(&r["left"]), W), cut(s(&r["right"]), W), w = W);
        if !differs.is_empty() {
            let reason = s(&r["attribution"]["reason"]);
            let why = match reason {
                "" => "no known reason".to_string(),
                _ if reason == last_reason => "the same reason as above".to_string(),
                _ => reason.to_string(),
            };
            last_reason = reason.to_string();
            out += &wrap(&format!("{} {}: {why}", differs.join(", "), if differs.len() == 1 { "differs" } else { "differ" }), 6, 100);
        }
    }
    let sm = &c["summary"];
    out += &format!(
        "\n{} rows: {} same, {} differ ({} not covered, {} lsf, {} Flowcal, {} unattributed)\nfailed expectations: left {}, right {}\n",
        sm["rows"], sm["same"], sm["differs"], sm["notCovered"], sm["lsf"], sm["flowcal"], sm["unattributed"], c["failures"]["left"], c["failures"]["right"]
    );
    if was_cut.get() {
        out += "a value ending in ~ is cut short: --format json gives each whole\n";
    }
    if let Some(o) = c["oneSidedFields"].as_object().filter(|o| !o.is_empty()) {
        out += &format!("fields only one store reports (not compared): {}\n", o.iter().map(|(k, v)| format!("{k} ({})", s(v))).collect::<Vec<_>>().join(", "));
    }
    out
}

/// Words wrapped at `width` columns, every line indented by `indent`.
fn wrap(text: &str, indent: usize, width: usize) -> String {
    let pad = " ".repeat(indent);
    let mut out = pad.clone();
    let mut col = indent;
    for (i, w) in text.split_whitespace().enumerate() {
        if i > 0 && col + 1 + w.chars().count() > width {
            out += &format!("\n{pad}");
            col = indent;
        } else if i > 0 {
            out.push(' ');
            col += 1;
        }
        out += w;
        col += w.chars().count();
    }
    out + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(at: &str, steps: Value, warnings: Value) -> Value {
        json!({ "at": at, "workflow": "W", "status": "COMPLETED", "trace": steps, "outbox": [], "warnings": warnings })
    }

    #[test]
    fn a_difference_is_attributed_or_left_unattributed() {
        let left = json!({ "runs": [run("t1", json!([{ "stepId": "1", "status": "SUCCEEDED", "output": 1 }, { "stepId": "2", "status": "SUCCEEDED", "output": true }]), json!([]))], "endState": { "customers": [{ "id": "c", "tags": ["a"], "updatedAt": "u1", "email": "x@e.com" }] }, "writes": [] });
        let right = json!({ "runs": [run("t1", json!([{ "stepId": "1", "status": "SUCCEEDED", "output": 2 }, { "stepId": "2", "status": "FAILED", "notCovered": true, "error": "mutation x" }]), json!([]))], "endState": { "customers": [{ "id": "c", "tags": ["a"], "updatedAt": "u0", "email": "X@e.com" }] }, "writes": [{ "op": "metafieldsSet", "id": "c" }] });
        let sc = json!({ "compare": { "known": [{ "where": "step 1", "to": "Flowcal", "reason": "the fixture's model" }] } });
        let c = compare(&sc, &Side { label: "fixture (store)".into(), out: &left }, &Side { label: "lsf (lsf-0.3.0)".into(), out: &right });
        let to: Vec<&str> = c["rows"].as_array().unwrap().iter().filter(|r| !r["differs"].as_array().unwrap().is_empty()).map(|r| r["attribution"]["to"].as_str().unwrap()).collect();
        assert_eq!(to, ["Flowcal", "not covered", "lsf", "lsf"]);
        assert_eq!(c["summary"]["unattributed"], 0);
        assert_eq!(c["summary"]["same"], 1);
    }

    #[test]
    fn a_run_on_one_side_only_and_a_run_warning() {
        let left = json!({ "runs": [run("t1", json!([{ "stepId": "1", "status": "SUCCEEDED" }, { "stepId": "3", "status": "SUCCEEDED" }]), json!([]))] });
        let right = json!({ "runs": [run("t1", json!([{ "stepId": "1", "status": "SUCCEEDED" }]), json!(["not covered on lsf: orderCreate makes no line item group"])), run("t2", json!([]), json!([]))] });
        let c = compare(&json!({}), &Side { label: "fixture".into(), out: &left }, &Side { label: "lsf".into(), out: &right });
        let step3 = c["rows"].as_array().unwrap().iter().find(|r| r["step"] == "3").unwrap();
        assert_eq!(step3["right"], "absent");
        assert_eq!(step3["attribution"]["to"], "not covered");
        assert_eq!(c["summary"]["unattributed"], 0);
    }
}
