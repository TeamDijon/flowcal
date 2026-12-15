//! An app's own Flow extensions (`--app`, `--call-apps`, a scenario's `flowTriggerReceive`), on the built binary,
//! the app played by a local server in the test.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::Duration;

const SECRET: &str = "shpss_test_secret";

fn app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/apps/auction")
}

fn flowcal(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_flowcal"));
    c.args(args).current_dir(app()).env_remove("FLOWCAL_APP_SECRET");
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().expect("flowcal runs")
}

/// A one-request app: answers `answer` (None: never answers), sends back what it received.
fn serve(answer: Option<&'static str>) -> (String, mpsc::Receiver<String>) {
    serve_n(answer, 1)
}

fn serve_n(answer: Option<&'static str>, count: usize) -> (String, mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", l.local_addr().expect("an address"));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || for _ in 0..count {
        let Ok((mut s, _)) = l.accept() else { return };
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut got = vec![];
        let mut buf = [0u8; 4096];
        loop {
            let n = s.read(&mut buf).unwrap_or(0);
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let len: usize = text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                if got.len() >= end + 4 + len || n == 0 {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        tx.send(String::from_utf8_lossy(&got).to_string()).ok();
        match answer {
            Some(a) => {
                s.write_all(a.as_bytes()).ok();
            }
            None => std::thread::sleep(Duration::from_secs(3)),
        }
    });
    (url, rx)
}

#[test]
fn compare_validates_suppressed_calls() {
    for (calls, message) in [("unknown=http://127.0.0.1:1", "flow_action handles: place-bid"), ("place-bid=https://example.com", "an http:// URL")] {
        let o = flowcal(&["compare", "scenario.json", "--store", "fixture", "--store", "fixture", "--call-apps", calls], &[]);
        assert_eq!(o.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&o.stderr).contains(message));
    }
}

#[test]
fn compare_requires_opt_in_for_live_app_calls() {
    let (url, rx) = serve_n(Some("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 47\r\n\r\n{\"return_value\":{\"status\":\"accepted\",\"rank\":2}}"), 4);
    let env = [("FLOWCAL_APP_SECRET", SECRET)];
    let calls = format!("place-bid={url}");
    let mut sc: Value = serde_json::from_slice(&std::fs::read(app().join("scenario.json")).unwrap()).unwrap();
    sc["app"] = json!(app());
    sc["workflows"] = json!([app().join("bid.json"), app().join("bid-placed.json")]);
    sc["callApps"] = json!({"place-bid": url});
    let path = std::env::temp_dir().join(format!("flowcal-compare-{}.json", std::process::id()));
    std::fs::write(&path, sc.to_string()).unwrap();
    let mut args = vec!["compare", path.to_str().unwrap(), "--store", "fixture", "--store", "fixture"];
    let cli = vec!["compare", "scenario.json", "--store", "fixture", "--store", "fixture", "--app", ".", "--call-apps", calls.as_str()];
    for command in [&args, &cli] {
        let o = flowcal(command, &env);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{err}");
        assert_eq!(err.matches("--call-apps-twice").count(), 1, "{err}");
        assert_eq!(rx.try_iter().count(), 0);
    }
    args.push("--call-apps-twice");
    let o = flowcal(&args, &env);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(rx.try_iter().count(), 2);

    args.pop();
    sc["mode"] = json!("test");
    sc["timeline"].as_array_mut().unwrap().truncate(1);
    std::fs::write(&path, sc.to_string()).unwrap();
    let o = flowcal(&args, &[]);
    std::fs::remove_file(&path).unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(!err.contains("--call-apps-twice"), "{err}");
    assert_eq!(rx.try_iter().count(), 0);

    let o = flowcal(&["scenario", "scenario.json", "--app", ".", "--call-apps", &calls], &env);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(rx.try_iter().count(), 1);
    assert_eq!(run_bid(&url, &[]).1, 0);
    assert_eq!(rx.try_iter().count(), 1);
}

fn run_bid(url: &str, extra: &[&str]) -> (Value, i32) {
    let calls = format!("place-bid={url}");
    let mut args = vec!["run", "bid.json", "--records", "records.json", "--event", "event.json", "--app", ".", "--call-apps", &calls, "--format", "json"];
    args.extend_from_slice(extra);
    let o = flowcal(&args, &[("FLOWCAL_APP_SECRET", SECRET), ("FLOWCAL_APP_TIMEOUT_MS", "500")]);
    let out: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("JSON: {}", String::from_utf8_lossy(&o.stderr)));
    (out, o.status.code().unwrap_or(-1))
}

fn step<'a>(r: &'a Value, id: &str) -> &'a Value {
    r["trace"].as_array().unwrap().iter().find(|s| s["stepId"] == id).unwrap_or(&Value::Null)
}

#[test]
fn a_called_action_is_signed_and_its_return_value_is_the_output() {
    let (url, rx) = serve(Some("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 49\r\n\r\n{\"return_value\":{\"status\":\"accepted\",\"rank\":2}}  "));
    let (r, code) = run_bid(&url, &[]);
    assert_eq!(code, 0, "{r}");
    assert_eq!(step(&r, "2")["status"], "SUCCEEDED");
    assert_eq!(step(&r, "2")["output"], json!({ "status": "accepted", "rank": 2 }));
    assert_eq!(step(&r, "3")["logs"], "bid accepted rank 2");
    let req = rx.recv_timeout(Duration::from_secs(5)).expect("the app was called");
    let (head, body) = req.split_once("\r\n\r\n").expect("a request");
    assert!(head.starts_with("POST /api/flow/actions/place-bid HTTP/1.1"), "{head}");
    let sig = head.lines().find_map(|l| l.strip_prefix("X-Shopify-Hmac-Sha256: ")).expect("the signature header");
    assert_eq!(sig, flowcal::tasks::appext::sign(SECRET, body));
    let b: Value = serde_json::from_str(body).expect("a JSON body");
    assert_eq!(b["shop_id"], 1);
    assert_eq!(b["shopify_domain"], "flowcal.myshopify.com");
    assert_eq!(b["handle"], "place-bid");
    assert_eq!(b["properties"], json!({ "customer_id": "gid://shopify/Customer/1234567", "amount": 15.5 }));
    assert_eq!(r["outbox"][0]["call"]["status"], 200);
}

#[test]
fn a_4xx_fails_the_step_with_the_apps_message() {
    let (url, _rx) = serve(Some("HTTP/1.1 422 Unprocessable\r\nContent-Length: 25\r\n\r\n{\"message\":\"Bid too low\"}"));
    let (r, code) = run_bid(&url, &[]);
    assert_eq!(code, 1);
    assert_eq!(r["status"], "FAILED");
    assert_eq!(step(&r, "2")["status"], "FAILED");
    assert_eq!(step(&r, "2")["error"], "place-bid: 422: Bid too low");
    assert!(step(&r, "2").get("notCovered").is_none());
    assert!(step(&r, "3").is_null(), "no step after a failed one");
}

#[test]
fn a_5xx_or_a_timeout_is_resent_by_flow_and_not_covered_here() {
    let (url, _rx) = serve(Some("HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n"));
    let (r, _) = run_bid(&url, &[]);
    assert_eq!(step(&r, "2")["status"], "FAILED");
    assert_eq!(step(&r, "2")["notCovered"], true);
    assert!(step(&r, "2")["error"].as_str().unwrap().contains("36 hours"));
    let (url, _rx) = serve(None);
    let (r, _) = run_bid(&url, &[]);
    assert_eq!(step(&r, "2")["notCovered"], true);
    assert!(step(&r, "2")["error"].as_str().unwrap().contains("no status code within"), "{}", step(&r, "2"));
}

#[test]
fn a_test_run_does_not_call_the_app() {
    let (url, rx) = serve(Some("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"));
    let (r, _) = run_bid(&url, &["--mode", "test"]);
    assert_eq!(step(&r, "2")["status"], "SUCCEEDED");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "called in a test run");
}

#[test]
fn a_call_needs_the_secret_and_a_known_handle() {
    let o = flowcal(&["run", "bid.json", "--app", ".", "--call-apps", "place-bid=http://127.0.0.1:1"], &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("FLOWCAL_APP_SECRET"));
    let o = flowcal(&["run", "bid.json", "--app", ".", "--call-apps", "place-bd=http://127.0.0.1:1"], &[("FLOWCAL_APP_SECRET", SECRET)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("flow_action handles: place-bid"));
}

#[test]
fn the_scenario_records_the_action_then_plays_the_apps_trigger() {
    let o = flowcal(&["check", "scenario.json", "--format", "json"], &[]);
    let out: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(o.status.code(), Some(0), "{out}");
    let o = flowcal(&["scenario", "scenario.json", "--format", "json"], &[]);
    let out: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["outbox"][0]["note"], "recorded, app not called");
    assert!(runs[0]["outbox"][0].get("invalidJson").is_none());
    assert_eq!(step(&runs[1], "3")["logs"], "ada@example.com bid 15.5 (accepted)");
    assert_eq!(out["flowTriggerReceive"][0]["userErrors"], json!([]));
    assert_eq!(out["failures"], json!([]));
}

fn erp() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/apps/erp")
}

#[test]
fn an_undeployed_apps_action_runs_from_its_toml_then_its_trigger_follows() {
    let wf = erp().join("erp-nightly.json");
    let wf = wf.to_string_lossy();
    let o = flowcal(&["run", &wf, "--format", "json"], &[]);
    let r: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!((step(&r, "2")["error"].clone(), step(&r, "2")["notCovered"].clone()), (json!("task a development store-extensions::erp-import"), json!(true)), "without --app: {r}");
    let dir = erp();
    let dir = dir.to_string_lossy();
    let o = flowcal(&["run", &wf, "--app", &dir, "--format", "json"], &[]);
    let r: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(step(&r, "2")["status"], "SUCCEEDED");
    assert_eq!(r["outbox"][0]["fields"], json!({ "mode": "shopify" }));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("warning"), "keys in letters and spaces: no warning");

    let (url, rx) = serve(Some("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 50\r\n\r\n{\"message\":\"started (shopify): MATMAS_x.csv\"}     "));
    let calls = format!("erp-import={url}");
    let o = flowcal(&["run", &wf, "--app", &dir, "--call-apps", &calls, "--format", "json"], &[("FLOWCAL_APP_SECRET", SECRET), ("FLOWCAL_APP_TIMEOUT_MS", "500")]);
    let r: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(step(&r, "2")["status"], "SUCCEEDED", "{r}");
    let req = rx.recv_timeout(Duration::from_secs(5)).expect("the app was called");
    let (head, body) = req.split_once("\r\n\r\n").expect("a request");
    assert!(head.starts_with("POST /flow/actions/erp-import HTTP/1.1"), "the runtime_url's path behind the local address: {head}");
    let sig = head.lines().find_map(|l| l.strip_prefix("X-Shopify-Hmac-Sha256: ")).expect("signed");
    assert_eq!(sig, flowcal::tasks::appext::sign(SECRET, body));
    let b: Value = serde_json::from_str(body).unwrap();
    assert_eq!((b["handle"].clone(), b["properties"].clone()), (json!("erp-import"), json!({ "mode": "shopify" })));
    assert!(b["action_run_id"].as_str().is_some_and(|s| !s.is_empty()));

    let sc = erp().join("scenario.json");
    let o = flowcal(&["scenario", &sc.to_string_lossy(), "--format", "json"], &[]);
    let out: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{out}");
    assert_eq!(runs[0]["outbox"][0]["taskId"], "a development store-extensions::erp-import");
    assert_eq!(step(&runs[1], "2")["logs"], "MATMAS_20261210_0600.csv shopify done: 4 written, 0 failed, 8 refused. 4 products written, 0 failed, 8 rows refused");
    assert_eq!(runs[0]["at"], "2026-12-10T05:00:00Z", "the tick fires the 06:00 Paris occurrence");
    let o = flowcal(&["check", &sc.to_string_lossy()], &[]);
    assert_eq!(o.status.code(), Some(0), "check: {}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn a_payload_over_50000_bytes_is_refused() {
    let dir = std::env::temp_dir().join(format!("flowcal-apps-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut sc: Value = serde_json::from_str(&std::fs::read_to_string(app().join("scenario.json")).unwrap()).unwrap();
    sc["app"] = json!(app().to_string_lossy());
    sc["workflows"] = json!([app().join("bid-placed.json").to_string_lossy()]);
    sc["timeline"] = json!([{ "at": "2026-12-01T09:00:05Z", "flowTriggerReceive": { "handle": "auction-bid-placed", "payload": { "customer_id": 1234567, "Bid status": "x".repeat(50_000) } } }]);
    let p = dir.join("big.json");
    std::fs::write(&p, sc.to_string()).unwrap();
    let o = flowcal(&["scenario", &p.to_string_lossy(), "--format", "json"], &[]);
    let out: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    std::fs::remove_file(&p).ok();
    assert_eq!(out["runs"], json!([]));
    assert_eq!(out["flowTriggerReceive"][0]["userErrors"][0]["message"], "Properties size exceeds the limit of 50000 bytes.");
}
