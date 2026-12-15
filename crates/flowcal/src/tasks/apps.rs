//! The app connector: a task of an app (a uuid task id: Klaviyo, Slack, Google Sheets, a merchant's own app), as
//! the store's catalogue describes it (catalog/app-tasks.json, read by oracle/app-tasks.mjs from `automationTask`).
//! Flowcal installs no app and calls none, but an app's own action named by `--call-apps` (appext.rs).
//!
//! An app action is recorded: each config field rendered (Liquid, a `default_value` path), the run's `outbox` gets
//! `{ kind: "app", app, task, taskId, fields }`, the step logs "recorded, app not called". Nothing is sent. Its return
//! fields are not given (the app would answer them): the step's output is null [I]. In a test run the step is
//! stubbed like the store's writes (Kind::Write) [I: whether a test run calls an app was not read].
//!
//! An app trigger is fed from its event, in the env shape of its return fields: each return field's lower-camel name
//! (`Customer` -> `customer`, `Community title` -> `communityTitle`), the event's value under that name; an Admin
//! resource (Customer, Order, Product, ProductVariant...) given by id (`customerId`, or a gid text) is loaded from
//! the store with the fields the workflow reads. The shop beside it, as every trigger [I].

use super::{liquid, Handler, Kind, Out};
use crate::parse::{field_template, Step, Workflow};
use crate::store::Store;
use crate::Result;
use serde_json::{json, Map, Value};

thread_local! {
    static ANSWERS: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

/// The run's app answers (the event's `apps`: `{ <task id or label>: { <return field>: value } }`).
pub fn set_answers(v: &Value) {
    ANSWERS.with(|a| *a.borrow_mut() = v.clone());
}

pub struct AppAction;
pub struct AppTrigger;
pub static APP_ACTION: AppAction = AppAction;
pub static APP_TRIGGER: AppTrigger = AppTrigger;

/// The text the trace and the outbox carry for an app step.
pub const RECORDED: &str = "recorded, app not called";
/// The same for an action `--call-apps` names.
pub const CALLED: &str = "called the app";

fn lower_camel(name: &str) -> String {
    crate::validate::lower_camel(name)
}

impl Handler for AppAction {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let t = super::catalog::for_step(step.task_id(), &step.version);
        let ids: Vec<String> = match t {
            Some(t) => t.fields.iter().map(|(f, _)| f.clone()).collect(),
            None => step.fields.keys().cloned().collect(),
        };
        let mut fields = Map::new();
        for f in ids {
            let v = step.field(&f).map(field_template);
            fields.insert(f, liquid(v.as_ref().or(Some(&json!(""))), env)?);
        }
        Ok(Some(Out { input: Value::Object(fields), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let t = super::catalog::for_step(step.task_id(), &step.version);
        if let Some((ext, url)) = super::appext::call_url(step.task_id()) {
            let mut shop = env.get("shop").cloned().unwrap_or(Value::Null);
            if shop.get("id").is_none_or(Value::is_null) || shop.get("myshopifyDomain").is_none_or(Value::is_null) {
                if let Ok(Some(s)) = store.query("query { shop { id myshopifyDomain } }", &json!({})).map(|d| d.get("shop").cloned()) {
                    let mut m = s.as_object().cloned().unwrap_or_default();
                    m.extend(shop.as_object().cloned().unwrap_or_default().into_iter().filter(|(_, v)| !v.is_null()));
                    shop = Value::Object(m);
                }
            }
            let body = super::appext::body(&ext, &step.id, &o.input, env, &shop);
            let called = super::appext::call(&ext, &url, &body);
            o.outbox = Some(json!({
                "kind": "app",
                "app": t.map(|t| t.connector.clone()).unwrap_or_default(),
                "task": ext.name,
                "taskId": step.task_id(),
                "fields": o.input,
                "note": CALLED,
                "call": called.record,
            }));
            o.logs = json!([format!("{CALLED}: {url}")]);
            o.output = called.output;
            o.fail = called.fail;
            return Ok(o);
        }
        o.outbox = Some(json!({
            "kind": "app",
            "app": t.map(|t| t.connector.clone()).unwrap_or_default(),
            "task": t.map(|t| t.label.clone()).unwrap_or_default(),
            "taskId": step.task_id(),
            "fields": o.input,
            "note": RECORDED,
        }));
        // A field meant as JSON (its id names properties or json, or its template is a JSON object or list) whose
        // rendered text does not parse: recorded as is, with `invalidJson` (check prints it). Klaviyo: "Make sure
        // Customer Properties and Event Properties each evaluate to a valid JSON object" and discards an invalid field
        // [doc https://help.klaviyo.com/hc/en-us/articles/360014410811]; Flow does not check it [V stress 11-23, l8].
        let bad: Vec<Value> = o.input.as_object().into_iter().flatten().filter(|(id, v)| {
            let id_l = id.to_ascii_lowercase();
            let raw = step.field(id).and_then(Value::as_str).unwrap_or("").trim_start();
            let reference = raw.starts_with("{\"value\"");
            let meant = !reference && (id_l.contains("properties") || id_l.contains("json") || raw.starts_with("{\"") || raw.starts_with("[{"));
            meant && v.as_str().is_some_and(|t| !t.trim().is_empty() && serde_json::from_str::<Value>(t).is_err())
        }).map(|(id, _)| json!(id)).collect();
        if !bad.is_empty() {
            let entry = o.outbox.as_mut().expect("just set");
            entry["invalidJson"] = json!(true);
            entry["invalidJsonFields"] = Value::Array(bad);
        }
        o.logs = json!([RECORDED]);
        // The app's answer: the scenario's (event `apps`, by task id or label), else each return field null [I].
        if let Some(t) = t.filter(|t| !t.returns.is_empty()) {
            let given = ANSWERS.with(|a| {
                let a = a.borrow();
                a.get(step.task_id()).or_else(|| a.get(&t.label)).cloned()
            });
            let own = super::appext::ext(step.task_id()).is_some();
            o.output = given.or(own.then_some(Value::Null)).unwrap_or_else(|| Value::Object(t.returns.iter().map(|(n, _)| (lower_camel(n), Value::Null)).collect()));
        }
        Ok(o)
    }
}

/// The Admin types an app trigger's resource may be, and whether the fixture store can load them by id.
const ADMIN: &[&str] = &["Customer", "Order", "Product", "ProductVariant", "DraftOrder", "Collection", "Company", "CompanyLocation"];

impl Handler for AppTrigger {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec!["shop"]
    }
    fn step_roots(&self, step: &Step) -> Vec<String> {
        super::catalog::for_step(step.task_id(), &step.version).map(|t| t.returns.iter().map(|(n, _)| lower_camel(n)).collect()).unwrap_or_default()
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let step = wf.trigger();
        let mut env = Map::new();
        let returns = super::catalog::for_step(step.task_id(), &step.version).map(|t| t.returns.clone()).unwrap_or_default();
        for (name, ty) in returns {
            let key = lower_camel(&name);
            let base = ty.trim_matches(|c| c == '[' || c == ']' || c == '!').to_string();
            let given = event.get(&key).cloned();
            let id = match &given {
                Some(Value::String(s)) if s.starts_with("gid://") => Some(s.clone()),
                None => event.get(format!("{key}Id")).and_then(Value::as_str).map(str::to_string),
                _ => None,
            };
            let v = match id {
                Some(id) if ADMIN.contains(&base.as_str()) => super::load::resource(store, wf, &key, &base, &id)?,
                _ => given.unwrap_or(Value::Null),
            };
            env.insert(key, v);
        }
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}
