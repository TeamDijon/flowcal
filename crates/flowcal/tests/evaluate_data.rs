//! Evaluate data on the built binary: the answer from the event, repeats as evaluateData1, not covered without an
//! answer, refused inside a For each.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/workflows").join(name)
}

fn run(tag: &str, event: Value, mode: &str) -> (Value, i32) {
    let dir = std::env::temp_dir().join(format!("flowcal-ed-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let records = dir.join("records.json");
    std::fs::write(&records, json!({ "orders": [{ "id": "gid://shopify/Order/1", "name": "#1", "note": "Please refund me, it is urgent" }] }).to_string()).unwrap();
    let ev = dir.join("event.json");
    std::fs::write(&ev, event.to_string()).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_flowcal"))
        .args(["run", &fixture("evaluate-data.json").to_string_lossy(), "--records", &records.to_string_lossy(), "--event", &ev.to_string_lossy(), "--mode", mode, "--format", "json"])
        .output()
        .expect("flowcal runs");
    std::fs::remove_dir_all(&dir).ok();
    (serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr))), o.status.code().unwrap_or(-1))
}

fn step<'a>(r: &'a Value, id: &str) -> &'a Value {
    r["trace"].as_array().unwrap().iter().find(|s| s["stepId"] == id).unwrap_or(&Value::Null)
}

#[test]
fn the_answers_come_from_the_event_and_a_repeat_is_evaluate_data_1() {
    let ev = json!({ "id": "gid://shopify/Order/1", "evaluateData": {
        "2": { "answer": "Yes", "probability": 0.93, "model": "m" },
        "3": { "answer": 3, "score": 2.8, "confident": true, "model": "m" } } });
    let (r, code) = run("answers", ev.clone(), "production");
    assert_eq!(code, 0, "{r}");
    assert_eq!(step(&r, "2")["input"]["data"], "Please refund me, it is urgent");
    assert_eq!(step(&r, "4")["logs"], "refund Yes, urgency 2.8");
    let (t, _) = run("test-mode", ev, "test");
    assert_eq!(step(&t, "4")["logs"], "refund Yes, urgency 2.8", "a test run evaluates too");
}

#[test]
fn without_an_answer_the_step_is_not_covered() {
    let (t, _) = run("none-test", json!({ "id": "gid://shopify/Order/1" }), "test");
    assert_eq!(step(&t, "2")["notCovered"], true, "in a test run too");
    let (r, code) = run("none", json!({ "id": "gid://shopify/Order/1" }), "production");
    assert_eq!(code, 1);
    assert_eq!(step(&r, "2")["status"], "FAILED");
    assert_eq!(step(&r, "2")["notCovered"], true);
    assert!(step(&r, "3").is_null());
}

#[test]
fn a_for_each_cannot_hold_it() {
    let o = Command::new(env!("CARGO_BIN_EXE_flowcal")).args(["validate", &fixture("evaluate-data-in-loop.json").to_string_lossy()]).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("A for each loop can’t contain an evaluate data step."));
}
