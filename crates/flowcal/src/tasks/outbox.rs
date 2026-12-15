//! The outbox family: what a workflow sends out of the store. Flowcal **records, never sends**: each step leaves an
//! entry in the run's `outbox` (its step input, rendered), and nothing leaves the machine. Ids and config fields are
//! the refreshed catalogue's [V tasks.json 2026-11-22, 205 tasks]; step shapes the store's [V wave 2
//! control-outbox.stepruns.json, control-2.stepruns.json] (notes/fidelity/control.md).
//!
//! - Send internal email (`shopify::flow::send_email` 2.0): fields `address`, `subject`, `message`; step input those
//!   rendered and `shop_id`; in production `{ kind: "email", to, subject, body }` in the outbox. A test run stubs it
//!   (SUCCEEDED, output null), as a write.
//! - Send HTTP request (`shopify::flow::send_http` 2.0): fields `method`, `url`, `headers` (a JSON list of
//!   `[name, value]` pairs, Liquid in them), `body`, `on_client_error`, `on_server_error`. A test run halts at it
//!   (engine.rs, `dry_run_halt`). In production `{ kind: "http", method, url, headers, body, response }`; the
//!   response is the scenario's (`http: [{ match, status, body, headers? }]`, or a run event's `http`), the first
//!   entry whose `match` fits (a text found in the URL, or `{ method?, url? }`); none fits: "not covered: no response
//!   given". Env `sendHttpRequest` `{ status, body, headers, statusText }`.
//! - Send Admin API request (`shopify::admin::admin_api_operation` 0.1): one field `api_call`, a JSON text
//!   `{ "name": "<mutation>", "blob": "<the variables as JSON text, Liquid inside>" }`. Step input `{ mutation_name,
//!   mutation_input (the rendered blob, a text), api_version, hydration_type_patch }`. A test run halts at it; in
//!   production the mutation runs through `Store::mutate` (a store write); env `sendAdminApiRequest` the payload.

use super::{liquid, user_errors, Handler, Kind, Out, Registry};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, not_covered, Result};
use serde_json::{json, Map, Value};
use std::cell::RefCell;

pub fn register(r: &mut Registry) {
    r.add("shopify::flow::send_email", Email);
    r.add("shopify::flow::send_http", Http);
    r.add("shopify::admin::admin_api_operation", AdminApi);
    r.add("shopify::iris::send_shopify_alert_for_errors", Alert);
}

/// Send Shopify alert for errors (`shopify::iris::send_shopify_alert_for_errors` 0.1, wave 5): Flow's own alert to the
/// shop's staff about a workflow's errors. Fields `workflow_id`, `workflow_name`, `workflow_version` (the catalogue's,
/// all required [V tasks.json 2026-11-22]); step input those rendered [I]. In production `{ kind: "alert",
/// workflowId, workflowName, workflowVersion }` in the outbox, nothing sent. A test run stubs it as Send internal
/// email (a write, SUCCEEDED, output null) [I: no halt seen for it]. Row: notes/fidelity/wave5-flow.md.
struct Alert;

impl Handler for Alert {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let mut input = Map::new();
        for k in ["workflow_id", "workflow_name", "workflow_version"] {
            input.insert(k.into(), liquid(step.field(k).or(Some(&json!(""))), env)?);
        }
        Ok(Some(Out { input: Value::Object(input), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let i = &o.input;
        o.outbox = Some(json!({ "kind": "alert", "workflowId": i["workflow_id"], "workflowName": i["workflow_name"], "workflowVersion": i["workflow_version"] }));
        Ok(o)
    }
}

/// The Admin API version Send Admin API request runs on [V wave 2 control-2.stepruns.json step 6].
pub const API_VERSION: &str = "2026-10";

thread_local! {
    /// The HTTP responses the scenario (or the run's event) gives.
    static HTTP: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

/// Sets the HTTP responses for the runs that follow (`http: [{ match, status, body, headers? }]`).
pub fn set_http(responses: &Value) {
    HTTP.with(|h| *h.borrow_mut() = responses.as_array().cloned().unwrap_or_default());
}

/// Send internal email: fields `address` (comma-separated allowed), `subject`, `message`.
struct Email;

impl Handler for Email {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let mut input = Map::new();
        for k in ["address", "subject", "message"] {
            input.insert(k.into(), liquid(step.field(k).or(Some(&json!(""))), env)?);
        }
        // The shop's id beside the fields [V control-outbox step 3].
        input.insert("shop_id".into(), env.pointer("/shop/id").cloned().unwrap_or(Value::Null));
        Ok(Some(Out { input: Value::Object(input), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let to: Vec<Value> = crate::js_string(&o.input["address"]).split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| json!(s)).collect();
        if to.is_empty() {
            return error("Send internal email: no recipient");
        }
        o.outbox = Some(json!({ "kind": "email", "to": to, "subject": o.input["subject"], "body": o.input["message"] }));
        Ok(o)
    }
}

/// Send HTTP request. Output and env `sendHttpRequest`: `{ status, body, headers, statusText }` [Flow's templates].
struct Http;

/// The headers as `[[name, value], ...]`, each part rendered (an object or `[{ key|name, value }]` taken too).
fn headers(step: &Step, env: &Value) -> Result<Value> {
    let Some(raw) = step.field("headers") else { return Ok(json!([])) };
    let parsed: Value = match raw {
        Value::String(s) if s.trim().is_empty() => return Ok(json!([])),
        Value::String(s) => serde_json::from_str(s).map_err(|e| crate::FlowError::Error(format!("Send HTTP request: headers are not JSON ({e})")))?,
        v => v.clone(),
    };
    let pairs: Vec<(Value, Value)> = match parsed {
        Value::Object(m) => m.into_iter().map(|(k, v)| (json!(k), v)).collect(),
        Value::Array(items) => items
            .into_iter()
            .map(|it| match it {
                Value::Array(p) => (p.first().cloned().unwrap_or_default(), p.get(1).cloned().unwrap_or_default()),
                o => (o.get("key").or_else(|| o.get("name")).cloned().unwrap_or_default(), o.get("value").cloned().unwrap_or_default()),
            })
            .collect(),
        _ => return error("Send HTTP request: headers are not a list"),
    };
    let mut out = vec![];
    for (k, v) in pairs {
        out.push(json!([liquid(Some(&k), env)?, liquid(Some(&v), env)?]));
    }
    Ok(Value::Array(out))
}

fn fits(m: &Value, method: &str, url: &str) -> bool {
    match m {
        Value::Null => true,
        Value::String(s) => url.contains(s.as_str()),
        Value::Object(o) => {
            o.get("method").and_then(Value::as_str).is_none_or(|x| x.eq_ignore_ascii_case(method)) && o.get("url").and_then(Value::as_str).is_none_or(|x| url.contains(x))
        }
        _ => false,
    }
}

/// The reason phrase of a status [I: the store's statusText not read].
fn status_text(status: i64) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

impl Handler for Http {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("sendHttpRequest")
    }
    fn dry_run_halt(&self) -> Option<&'static str> {
        Some("FlowRuntime::Library::Shopify::Functions::SendHttpRequest::V2")
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let method = crate::js_string(&liquid(step.field("method").or(Some(&json!("GET"))), env)?).to_ascii_uppercase();
        let url = liquid(step.field("url"), env)?;
        let body = liquid(step.field("body").or(Some(&json!(""))), env)?;
        // "fail" when not configured [I: the catalogue's default not read].
        let on = |k: &str| step.field(k).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("fail").to_string();
        let input = json!({ "method": method, "url": url, "headers": headers(step, env)?, "body": body, "on_client_error": on("on_client_error"), "on_server_error": on("on_server_error") });
        Ok(Some(Out { input, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let (method, url) = (crate::js_string(&o.input["method"]), crate::js_string(&o.input["url"]));
        // Every answer the scenario gives for this request, in order: the first is the first attempt; a "retry" setting
        // takes the next one, as Flow resends [doc help.shopify.com .../actions/send-http-request: "Retry for up to 24
        // hours until receiving a different response code or timing out"].
        let answers: Vec<Value> = HTTP.with(|h| h.borrow().iter().filter(|r| fits(r.get("match").unwrap_or(&Value::Null), &method, &url)).cloned().collect());
        if answers.is_empty() {
            return not_covered(format!("Send HTTP request: no response given for {method} {url} (the scenario's `http`)"));
        }
        let class = |st: i64| if (400..500).contains(&st) && st != 429 { "on_client_error" } else if st >= 500 || st == 429 { "on_server_error" } else { "" };
        let code = |r: &Value| r.get("status").and_then(Value::as_i64).unwrap_or(200);
        let mut at = 0;
        while !class(code(&answers[at])).is_empty() && o.input[class(code(&answers[at]))] == "retry" {
            let next = answers[at + 1..].iter().position(|r| code(r) != code(&answers[at]));
            match next {
                Some(k) => at += 1 + k,
                None => {
                    let st = code(&answers[at]);
                    o.outbox = Some(json!({ "kind": "http", "method": method, "url": url, "headers": o.input["headers"], "body": o.input["body"], "attempts": answers.len(), "response": { "status": st } }));
                    return error(format!("Send HTTP request: {method} {url} answered {st} until the retries timed out (24 hours [doc]); the run fails"));
                }
            }
        }
        let attempts = at + 1;
        let r = answers[at].clone();
        let status = code(&r);
        let body = match r.get("body") {
            Some(Value::String(s)) => json!(s),
            Some(Value::Null) | None => json!(""),
            Some(v) => json!(v.to_string()),
        };
        let text = r.get("statusText").cloned().unwrap_or_else(|| json!(status_text(status)));
        let answer = json!({ "status": status, "body": body, "headers": r.get("headers").cloned().unwrap_or(json!({})), "statusText": text });
        o.outbox = Some(json!({ "kind": "http", "method": method, "url": url, "headers": o.input["headers"], "body": o.input["body"], "response": answer }));
        if attempts > 1 {
            o.outbox.as_mut().expect("just set")["attempts"] = json!(attempts);
        }
        // A body sent as JSON (a Content-Type header naming json) that does not parse: recorded as sent, with
        // `invalidJson` (check prints it). The store does not check the body at save [V stress 11-23, l8 draft
        // 01a205fa] and sends what the Liquid rendered; the receiver's answer is its own [I].
        let says_json = o.input["headers"].as_array().into_iter().flatten().any(|h| {
            h.get(0).and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("content-type")) && h.get(1).and_then(Value::as_str).is_some_and(|v| v.to_ascii_lowercase().contains("json"))
        });
        if let Some(text) = o.input["body"].as_str().filter(|b| says_json && !b.trim().is_empty()) {
            if serde_json::from_str::<Value>(text).is_err() {
                o.outbox.as_mut().expect("just set")["invalidJson"] = json!(true);
            }
        }
        // A code outside 2XX-5XX (1XX, 600 and up): "any other code ... marks the HTTP request as failing, fails the
        // workflow run" whatever the settings [doc https://help.shopify.com/en/manual/shopify-flow/reference/actions/send-http-request].
        if !(200..600).contains(&status) {
            return error(format!("Send HTTP request: {method} {url} answered {status}, a code Flow treats as a failure"));
        }
        // on_client_error (4XX) / on_server_error (5XX or 429): "fail" fails the step and the run; "ignore" goes on
        // [doc: "Ignore the error and continue the workflow run"]; a retry that got another code is judged on it.
        let c = class(status);
        let fails = !c.is_empty() && o.input[c] == "fail";
        if fails {
            return error(format!("Send HTTP request: {method} {url} answered {status}"));
        }
        o.output = answer;
        Ok(o)
    }
}

/// Send Admin API request: `api_call` `{ name, blob }`; the mutation runs through `Store::mutate`; its userErrors
/// fail the step; the payload is the output and the env's `sendAdminApiRequest`.
struct AdminApi;

/// The mutation name and the blob (the variables' JSON text, Liquid inside) of `api_call`.
pub fn api_call(step: &Step) -> Result<(String, String)> {
    let raw = step.field("api_call").cloned().unwrap_or(Value::Null);
    let v: Value = match &raw {
        Value::String(s) if s.trim().is_empty() => Value::Null,
        Value::String(s) => serde_json::from_str(s).map_err(|e| crate::FlowError::Error(format!("Send Admin API request: api_call is not JSON ({e})")))?,
        v => v.clone(),
    };
    let name = v.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let blob = match v.get("blob") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => "{}".to_string(),
        Some(o) => o.to_string(),
    };
    Ok((name, blob))
}

impl Handler for AdminApi {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("sendAdminApiRequest")
    }
    fn dry_run_halt(&self) -> Option<&'static str> {
        Some("FlowRuntime::Library::Shopify::Functions::SuperTask::V1")
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let (name, blob) = api_call(step)?;
        let text = crate::js_string(&liquid(Some(&json!(blob)), env)?);
        Ok(Some(Out { input: json!({ "mutation_name": name, "mutation_input": text, "api_version": API_VERSION, "hydration_type_patch": "{}" }), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let name = crate::js_string(&o.input["mutation_name"]);
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            return error(format!("Send Admin API request: mutation \"{name}\""));
        }
        let text = crate::js_string(&o.input["mutation_input"]);
        let vars: Value = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text).map_err(|e| crate::FlowError::Error(format!("Send Admin API request: the variables are not JSON once rendered ({e})")))?
        };
        let answer = store.mutate(&name, &vars)?;
        user_errors(&name, &answer)?;
        o.output = answer.clone();
        o.result = answer;
        Ok(o)
    }
}
