//! An app's own Flow extensions (`--app <dir>`): each flow_action and flow_trigger an app task named by its handle;
//! an action called with `--call-apps` (`call`), a trigger fed by `flowTriggerReceive` (`receive`).

use super::catalog::{self, CatalogTask};
use crate::{error, Result};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub ty: String,
    pub key: String,
    pub name: String,
    pub required: bool,
}

impl Field {
    /// The resource a reference field names: (`customer_reference` -> ("customer", "Customer")).
    pub fn resource(&self) -> Option<(String, String)> {
        let base = self.ty.strip_suffix("_reference")?;
        let cap = |w: &str, upper: bool| {
            let mut c = w.chars();
            let Some(f) = c.next() else { return String::new() };
            let first: String = if upper { f.to_uppercase().collect() } else { f.to_lowercase().collect() };
            first + c.as_str()
        };
        let ty: String = base.split('_').map(|w| cap(w, true)).collect();
        if ty.is_empty() {
            return None;
        }
        Some((cap(&ty, false), ty))
    }
    /// Its id in the step's fields, in an action's `properties` and in a trigger's payload: `customer_id`, else its key.
    pub fn id(&self) -> String {
        match self.ty.strip_suffix("_reference") {
            Some(base) => format!("{base}_id"),
            None => self.key.clone(),
        }
    }
}

impl Ext {
    /// The task ids a step may name it by: its handle, its uid, and `<app name>::<handle>` (lsf's form).
    pub fn ids(&self, app: &str) -> Vec<String> {
        let mut v = vec![self.handle.clone()];
        if !self.uid.is_empty() && self.uid != self.handle {
            v.push(self.uid.clone());
        }
        if !app.is_empty() {
            v.push(format!("{app}::{}", self.handle));
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ext {
    pub kind: String,
    pub handle: String,
    pub uid: String,
    pub name: String,
    pub runtime_url: String,
    pub return_type_ref: String,
    pub config_page: bool,
    pub fields: Vec<Field>,
}

#[derive(Default)]
struct Config {
    exts: Vec<Ext>,
    app: String,
    calls: Vec<(String, String)>,
    secret: String,
    timeout: Option<Duration>,
    sent: u64,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Config) -> T) -> T {
    let mut c = CONFIG.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(c.get_or_insert_with(Config::default))
}

/// The time Flow waits for a status code.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest trigger payload flowTriggerReceive takes, keys included, and its error.
pub const PAYLOAD_MAX: usize = 50_000;
pub const PAYLOAD_TOO_LARGE: &str = "Properties size exceeds the limit of 50000 bytes.";

/// The Flow extensions of an app folder (or of one extension's folder).
pub fn read_app(dir: &Path) -> Result<(Vec<Ext>, String)> {
    let app = std::fs::read_to_string(dir.join("shopify.app.toml")).ok().map(|t| crate::toml::parse(&t)).transpose()?.unwrap_or(Value::Null);
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut files = vec![];
    if dir.join("shopify.extension.toml").is_file() {
        files.push(dir.join("shopify.extension.toml"));
    }
    if let Ok(rd) = std::fs::read_dir(dir.join("extensions")) {
        let mut ds: Vec<_> = rd.flatten().map(|e| e.path().join("shopify.extension.toml")).filter(|p| p.is_file()).collect();
        ds.sort();
        files.extend(ds);
    }
    let mut exts = vec![];
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| crate::FlowError::Error(format!("{}: {e}", f.display())))?;
        let v = crate::toml::parse(&text).map_err(|e| crate::FlowError::Error(format!("{}: {}", f.display(), e.message())))?;
        let list = v.get("extensions").and_then(Value::as_array).cloned().unwrap_or_default();
        for e in &list {
            let kind = s(e, "type");
            if kind != "flow_action" && kind != "flow_trigger" {
                continue;
            }
            let settings = e.get("settings").or_else(|| (list.len() == 1).then(|| v.get("settings")).flatten());
            let fields = settings.and_then(|x| x.get("fields")).and_then(Value::as_array).into_iter().flatten().map(|f| Field {
                ty: s(f, "type"),
                key: s(f, "key"),
                name: s(f, "name"),
                required: f.get("required") == Some(&Value::Bool(true)),
            });
            let ext = Ext {
                handle: s(e, "handle"),
                uid: s(e, "uid"),
                name: s(e, "name"),
                runtime_url: s(e, "runtime_url"),
                return_type_ref: s(e, "return_type_ref"),
                config_page: e.get("config_page_url").is_some(),
                fields: fields.collect(),
                kind,
            };
            if ext.handle.is_empty() {
                return error(format!("{}: a {} without a handle", f.display(), ext.kind));
            }
            if let Some(bad) = ext.fields.iter().find(|x| x.resource().is_none() && x.key.is_empty()) {
                return error(format!("{}: {}'s {} field has no key", f.display(), ext.handle, bad.ty));
            }
            exts.push(ext);
        }
    }
    Ok((exts, s(&app, "name")))
}

/// The catalogue's description of an extension, as `automationTask` would give it.
pub fn task_of(e: &Ext, app: &str) -> CatalogTask {
    let trigger = e.kind == "flow_trigger";
    let label = |f: &Field| if f.name.is_empty() { f.key.clone() } else { f.name.clone() };
    let returns = if trigger {
        e.fields
            .iter()
            .map(|f| match f.resource() {
                Some((_, ty)) => (ty.clone(), format!("{ty}!")),
                None => {
                    let ty = match f.ty.as_str() {
                        "number_integer" => "Int",
                        "number_decimal" => "Float",
                        "boolean" => "Boolean",
                        _ => "String",
                    };
                    (f.key.clone(), format!("{ty}{}", if f.required { "!" } else { "" }))
                }
            })
            .collect()
    } else if e.return_type_ref.is_empty() {
        vec![]
    } else {
        vec![(e.return_type_ref.clone(), e.return_type_ref.clone())]
    };
    CatalogTask {
        task_id: e.handle.clone(),
        version: String::new(),
        task_type: if trigger { "TRIGGER" } else { "ACTION" }.into(),
        label: e.name.clone(),
        fields: if trigger { vec![] } else { e.fields.iter().map(|f| (f.id(), f.required)).collect() },
        field_info: if trigger { vec![] } else { e.fields.iter().map(|f| (f.id(), label(f), String::new())).collect() },
        ports: vec!["output".into()],
        returns,
        connector: if app.is_empty() { "(this app)".into() } else { app.into() },
    }
}

/// Loads an app folder's extensions and the calls asked for (`handle=url,...`; `*=url` for every action, a bare
/// URL the same). A call needs the app's client secret in `FLOWCAL_APP_SECRET`.
pub fn configure(dir: Option<&Path>, calls: &[(String, String)], secret: Option<String>) -> Result<()> {
    configure_app(dir, calls, secret, true)
}

pub fn configure_record_only(dir: Option<&Path>, calls: &[(String, String)]) -> Result<()> {
    configure_app(dir, calls, None, false)
}

fn configure_app(dir: Option<&Path>, calls: &[(String, String)], secret: Option<String>, allow_calls: bool) -> Result<()> {
    let (exts, app_name) = match dir {
        Some(d) => read_app(d)?,
        None => (vec![], String::new()),
    };
    for (h, url) in calls {
        if h != "*" && !exts.iter().any(|e| &e.handle == h && e.kind == "flow_action") {
            let known: Vec<&str> = exts.iter().filter(|e| e.kind == "flow_action").map(|e| e.handle.as_str()).collect();
            let from = dir.map_or("no --app given".to_string(), |d| format!("{}'s flow_action handles: {}", d.display(), if known.is_empty() { "none".into() } else { known.join(", ") }));
            return error(format!("--call-apps {h}={url}: no flow_action with that handle ({from})"));
        }
        if !url.starts_with("http://") {
            return error(format!("--call-apps {h}={url}: an http:// URL (Flowcal has no TLS: give the app's local address)"));
        }
    }
    if dir.is_none() && !calls.is_empty() {
        return error("--call-apps: no --app given".to_string());
    }
    let calls = if allow_calls { calls } else { &[] };
    let secret = secret.unwrap_or_default();
    if !calls.is_empty() && secret.is_empty() {
        return error("--call-apps: set FLOWCAL_APP_SECRET to the app's client secret (Flow signs each call with it)".to_string());
    }
    catalog::clear_extra();
    for e in &exts {
        let t = task_of(e, &app_name);
        for id in e.ids(&app_name) {
            catalog::add_extra(CatalogTask { task_id: id, ..t.clone() });
        }
    }
    with(|c| {
        *c = Config { exts, app: app_name, calls: calls.to_vec(), secret, timeout: c.timeout, sent: 0 };
    });
    Ok(())
}

/// `handle=url,handle=url` (a bare URL: every action) into pairs.
pub fn parse_calls(s: &str) -> Vec<(String, String)> {
    s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| match x.split_once('=') {
        Some((h, u)) if !h.contains("://") => (h.trim().to_string(), u.trim().to_string()),
        _ => ("*".to_string(), x.to_string()),
    }).collect()
}

/// What the loaded extensions do that Shopify's docs say not to: a trigger field key other than letters and spaces.
pub fn warnings() -> Vec<String> {
    let mut out = differences();
    out.extend(key_warnings());
    out
}

/// An extension whose task the store also describes: each difference, the store's being the reference.
fn differences() -> Vec<String> {
    with(|c| {
        let mut out = vec![];
        for e in &c.exts {
            let mine = task_of(e, &c.app);
            for id in e.ids(&c.app) {
                let Some(st) = catalog::app_from_store(&id) else { continue };
                let set = |l: &[(String, bool)]| l.iter().map(|(f, r)| format!("{f}{}", if *r { "!" } else { "" })).collect::<Vec<_>>().join(", ");
                let sorted = |l: &[(String, bool)]| {
                    let mut v = l.to_vec();
                    v.sort();
                    v
                };
                let sorted_r = |l: &[(String, String)]| {
                    let mut v = l.to_vec();
                    v.sort();
                    v
                };
                if sorted(&mine.fields) != sorted(&st.fields) {
                    out.push(format!("{id}: the TOML's fields ({}) are not the store's ({}): the store's description is the reference", set(&mine.fields), set(&st.fields)));
                }
                if sorted_r(&mine.returns) != sorted_r(&st.returns) {
                    out.push(format!("{id}: the TOML's return fields {:?} are not the store's {:?}", mine.returns, st.returns));
                }
            }
        }
        out
    })
}

fn key_warnings() -> Vec<String> {
    with(|c| {
        c.exts
            .iter()
            .filter(|e| e.kind == "flow_trigger")
            .flat_map(|e| e.fields.iter().filter(|f| f.resource().is_none() && !f.key.chars().all(|ch| ch.is_ascii_alphabetic() || ch == ' ')).map(move |f| {
                format!("{}: the field key \"{}\": Shopify's trigger reference says a key \"should only contain alphabetic values or spaces\"; Flowcal reads it as given", e.handle, f.key)
            }))
            .collect()
    })
}

/// For tests: how long a call waits.
pub fn set_timeout(t: Duration) {
    with(|c| c.timeout = Some(t));
}

/// The extension a step's task id names.
pub fn ext(task_id: &str) -> Option<Ext> {
    with(|c| c.exts.iter().find(|e| e.ids(&c.app).iter().any(|i| i == task_id)).cloned())
}

/// The URL a step of this task is called at, when `--call-apps` names it: the URL given, or, when it is a base
/// (no path) and the runtime URL is relative, the two joined.
pub fn call_url(task_id: &str) -> Option<(Ext, String)> {
    let e = ext(task_id).filter(|e| e.kind == "flow_action")?;
    with(|c| {
        let given = c.calls.iter().find(|(h, _)| h == &e.handle).or_else(|| c.calls.iter().find(|(h, _)| h == "*"))?.1.clone();
        Some((e.clone(), join_runtime(&given, &e.runtime_url)))
    })
}

/// The URL called: `given` when it has a path, else `given` with the runtime URL's path.
pub fn join_runtime(given: &str, runtime_url: &str) -> String {
    let path_of = |u: &str| {
        let rest = u.split_once("://").map_or(u, |(_, r)| r);
        if u.starts_with('/') { u.to_string() } else { rest.find('/').map_or_else(String::new, |i| rest[i..].to_string()) }
    };
    if path_of(given).trim_matches('/').is_empty() {
        format!("{}{}", given.trim_end_matches('/'), path_of(runtime_url))
    } else {
        given.to_string()
    }
}

/// A property's value as Flow sends it: a number field as a number, a boolean as a boolean, else the text.
fn typed(f: &Field, v: &Value) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    let t = crate::js_string(v);
    match f.ty.as_str() {
        "number_decimal" | "number_integer" => t.trim().parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(|n| {
            if n.as_f64().is_some_and(|x| x.fract() == 0.0 && x.abs() < 9e15) { json!(n.as_f64().unwrap_or(0.0) as i64) } else { Value::Number(n) }
        }).unwrap_or(Value::String(t)),
        "boolean" => match t.trim() {
            "true" => json!(true),
            "false" => json!(false),
            _ => Value::String(t),
        },
        _ => Value::String(t),
    }
}

/// The body Flow POSTs for one step run: `shop_id`, `shopify_domain`, `action_run_id`, `action_definition_id`,
/// `handle`, `step_reference` (with a configuration page only) and `properties`.
pub fn body(e: &Ext, step_id: &str, rendered: &Value, env: &Value, shop: &Value) -> Value {
    let mut props = Map::new();
    for f in &e.fields {
        let id = f.id();
        let given = rendered.get(&id).cloned().unwrap_or(Value::Null);
        let v = match f.resource() {
            Some((root, _)) if given.is_null() || given == json!("") => env.get(&root).and_then(|r| r.get("id")).cloned().unwrap_or(Value::Null),
            Some(_) => given,
            None => typed(f, &given),
        };
        props.insert(id, v);
    }
    let shop_id = shop.get("id").map(crate::js_string).and_then(|s| s.rsplit('/').next().and_then(|n| n.parse::<i64>().ok())).map_or(Value::Null, Value::from);
    let domain = shop.get("myshopifyDomain").cloned().or_else(|| env.get("shopDomain").cloned()).unwrap_or(Value::Null);
    let n = with(|c| {
        c.sent += 1;
        c.sent
    });
    let h = crate::hash::hex(&crate::hash::sha256(format!("{}:{step_id}:{n}", e.handle).as_bytes()));
    let run_id = format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]);
    let mut b = json!({
        "shop_id": shop_id,
        "shopify_domain": domain,
        "action_run_id": run_id,
        "action_definition_id": e.name,
        "handle": e.handle,
    });
    if e.config_page {
        b["step_reference"] = json!(step_id);
    }
    b["properties"] = Value::Object(props);
    b
}

/// `X-Shopify-Hmac-Sha256`'s value for a body.
pub fn sign(secret: &str, body: &str) -> String {
    crate::liquid::base64_encode(&crate::hash::hmac(crate::hash::sha256, secret.as_bytes(), body.as_bytes()))
}

/// What a call did: the step's output, the outbox's `call` record, and the step's failure (its message, and whether
/// it is a case Flowcal does not cover: one Flow resends).
pub struct Called {
    pub output: Value,
    pub record: Value,
    pub fail: Option<(String, bool)>,
}

/// POSTs one step's body and reads the answer as Flow does.
pub fn call(e: &Ext, url: &str, body: &Value) -> Called {
    let text = serde_json::to_string(body).expect("JSON");
    let (secret, timeout) = with(|c| (c.secret.clone(), c.timeout.unwrap_or(TIMEOUT)));
    let sig = sign(&secret, &text);
    let mut record = json!({ "url": url, "body": body, "signed": "X-Shopify-Hmac-Sha256" });
    let answer = crate::http::post(url, &[("X-Shopify-Hmac-Sha256", &sig)], &text, timeout);
    let (output, fail) = match answer {
        Err(crate::http::CallError::Timeout) => {
            record["status"] = Value::Null;
            (Value::Null, Some((format!("{}: no status code within {} s: Flow closes the connection and resends the request later; Flowcal sends once", e.handle, timeout.as_secs_f64()), true)))
        }
        Err(crate::http::CallError::Failed(m)) => {
            record["status"] = Value::Null;
            (Value::Null, Some((format!("{}: the app could not be reached: {m}", e.handle), true)))
        }
        Ok(a) => {
            record["status"] = json!(a.status);
            let parsed = serde_json::from_str::<Value>(&a.body).ok();
            record["answer"] = parsed.clone().unwrap_or_else(|| json!(a.body));
            answer_step(e, a.status, &a.body, parsed.as_ref(), a.header("Retry-After"))
        }
    };
    Called { output, record, fail }
}

/// The step's output and failure for an answer, by its status code.
pub fn answer_step(e: &Ext, status: u16, raw: &str, parsed: Option<&Value>, retry_after: Option<&str>) -> (Value, Option<(String, bool)>) {
    let h = &e.handle;
    let resent = |why: String| (Value::Null, Some((format!("{h}: {why}; Flowcal sends once"), true)));
    match status {
        200 => {
            if raw.len() >= 50_000 {
                return resent("the answer is 50 KB or more: Flow fails the step transiently and resends it".into());
            }
            if e.return_type_ref.is_empty() {
                return (Value::Null, None);
            }
            match parsed.and_then(|p| p.get("return_value")) {
                Some(v) => (v.clone(), None),
                None => resent(format!("200 without a return_value ({}): Flow fails the step transiently when a field the workflow reads is missing, and resends it", e.return_type_ref)),
            }
        }
        202 => resent("202 Accepted: Flow resends the request at increasing intervals, for up to 36 hours, until a 200".into()),
        429 => resent(match retry_after {
            Some(s) => format!("429 with Retry-After {s}: Flow resends it after that wait (5 to 3600 s)"),
            None => "429: Flow resends the request at increasing intervals, for up to 36 hours".into(),
        }),
        500..=599 => resent(format!("{status}: Flow resends the request at increasing intervals, for up to 36 hours")),
        _ => {
            let shown = parsed.and_then(|p| p.get("message")).and_then(Value::as_str).map_or_else(|| raw.to_string(), str::to_string);
            (Value::Null, Some((format!("{h}: {status}: {shown}"), false)))
        }
    }
}

/// A trigger delivered as `flowTriggerReceive(handle:, payload:)`: the task ids of the workflows to start, their event
/// (reference fields as `<resource>Id` gids, other fields under their lower-camel key), and the mutation's userErrors.
pub fn receive(handle: &str, payload: &Value) -> (Vec<String>, Value, Vec<Value>) {
    let size = serde_json::to_string(payload).map_or(0, |s| s.len());
    if size >= PAYLOAD_MAX {
        return (vec![], Value::Null, vec![json!({ "field": null, "message": PAYLOAD_TOO_LARGE })]);
    }
    let Some(e) = with(|c| c.exts.iter().find(|e| e.handle == handle && e.kind == "flow_trigger").cloned()) else {
        return (vec![], Value::Null, vec![json!({ "field": ["handle"], "message": format!("no flow_trigger with the handle {handle} in --app") })]);
    };
    let mut ev = Map::new();
    for f in &e.fields {
        let given = payload.get(f.id()).cloned().unwrap_or(Value::Null);
        match f.resource() {
            Some((root, ty)) => {
                let id = match &given {
                    Value::Number(n) => Some(format!("gid://shopify/{ty}/{n}")),
                    Value::String(s) if s.starts_with("gid://") => Some(s.clone()),
                    Value::String(s) if !s.is_empty() => Some(format!("gid://shopify/{ty}/{s}")),
                    _ => None,
                };
                if let Some(id) = id {
                    ev.insert(format!("{root}Id"), json!(id));
                }
            }
            None => {
                ev.insert(crate::validate::lower_camel(&f.key), given);
            }
        }
    }
    (with(|c| e.ids(&c.app)), Value::Object(ev), vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bid() -> Ext {
        Ext {
            kind: "flow_action".into(),
            handle: "place-bid".into(),
            uid: String::new(),
            name: "Place Auction Bid".into(),
            runtime_url: "/api/flow/actions/place-bid".into(),
            return_type_ref: String::new(),
            config_page: false,
            fields: vec![
                Field { ty: "customer_reference".into(), key: String::new(), name: String::new(), required: true },
                Field { ty: "number_decimal".into(), key: "amount".into(), name: "Bid Amount".into(), required: true },
            ],
        }
    }

    #[test]
    fn the_body_flow_sends() {
        let env = json!({ "customer": { "id": "gid://shopify/Customer/1234567" } });
        let b = body(&bid(), "step-2", &json!({ "customer_id": "", "amount": "10.5" }), &env, &json!({ "id": "gid://shopify/Shop/1", "myshopifyDomain": "flowcal.myshopify.com" }));
        assert_eq!(b["shop_id"], 1);
        assert_eq!(b["shopify_domain"], "flowcal.myshopify.com");
        assert_eq!(b["handle"], "place-bid");
        assert_eq!(b["properties"], json!({ "customer_id": "gid://shopify/Customer/1234567", "amount": 10.5 }));
        assert!(b.get("step_reference").is_none());
        assert_eq!(b["action_run_id"].as_str().unwrap().len(), 36);
    }

    #[test]
    fn the_signature_is_base64_hmac_sha256_of_the_raw_body() {
        // RFC 4231 test case 2.
        assert_eq!(sign("Jefe", "what do ya want for nothing?"), "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=");
    }

    #[test]
    fn statuses_as_flow_treats_them() {
        let e = bid();
        assert_eq!(answer_step(&e, 200, "", None, None), (Value::Null, None));
        for s in [202, 429, 500, 503] {
            assert!(answer_step(&e, s, "", None, None).1.is_some_and(|(_, resent)| resent), "{s}");
        }
        let (_, f) = answer_step(&e, 400, "{\"message\":\"Bid too low\"}", Some(&json!({ "message": "Bid too low" })), None);
        assert_eq!(f, Some(("place-bid: 400: Bid too low".into(), false)));
        assert_eq!(answer_step(&e, 404, "nope", None, None).1, Some(("place-bid: 404: nope".into(), false)));
        assert!(answer_step(&e, 201, "", None, None).1.is_some_and(|(_, r)| !r));
        let mut r = bid();
        r.return_type_ref = "Auction".into();
        let v = json!({ "return_value": { "status": "COMPLETE" } });
        assert_eq!(answer_step(&r, 200, &v.to_string(), Some(&v), None).0, json!({ "status": "COMPLETE" }));
        assert!(answer_step(&r, 200, "{}", Some(&json!({})), None).1.is_some());
    }

    #[test]
    fn fields_and_calls() {
        let f = Field { ty: "company_contact_reference".into(), key: String::new(), name: String::new(), required: false };
        assert_eq!(f.resource(), Some(("companyContact".into(), "CompanyContact".into())));
        assert_eq!(f.id(), "company_contact_id");
        for ty in ["_reference", "é_reference", "a__reference"] {
            let g = Field { ty: ty.into(), key: String::new(), name: String::new(), required: false };
            let _ = g.resource();
        }
        assert_eq!(Field { ty: "_reference".into(), key: String::new(), name: String::new(), required: false }.resource(), None);
        let n = Field { ty: "number_integer".into(), key: "n".into(), name: String::new(), required: false };
        assert_eq!((typed(&n, &Value::Null), typed(&n, &json!("3"))), (Value::Null, json!(3)));
        assert_eq!(join_runtime("http://127.0.0.1:3000", "https://app.example.com/api/flow/bid"), "http://127.0.0.1:3000/api/flow/bid");
        assert_eq!(join_runtime("http://127.0.0.1:3000/", "/api/flow/bid"), "http://127.0.0.1:3000/api/flow/bid");
        assert_eq!(join_runtime("http://127.0.0.1:3000/other", "/api/flow/bid"), "http://127.0.0.1:3000/other");
        assert_eq!(parse_calls("place-bid=http://127.0.0.1:3000, http://x:1/"), vec![("place-bid".into(), "http://127.0.0.1:3000".into()), ("*".into(), "http://x:1/".into())]);
    }
}
