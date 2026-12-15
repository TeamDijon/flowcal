//! The core family: the triggers order_created and scheduled_time, the condition, Log output and Run code (Get data:
//! tasks/fetch.rs). Ids, config field ids and the step-run shapes are the store's (oracle day 2026-11-22;
//! Node 0.1's src/tasks.js, in git history since R4, cites each source).
//!
//! And the generic mutations ([`GENERIC`]): the actions Flow runs as one Admin mutation named in their step input,
//! whatever their family [V wave 2, 2026-11-22: the step runs in fixtures/oracle/wave2/runs/ and prod/]. Rows in
//! notes/fidelity/{orders,resources,tags-metafields}.md.

use super::{liquid, render_fields, Handler, Kind, Out, Registry, Trigger, F};
use crate::condition::{condition_source, evaluate};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::order_created", Trigger { env_key: "order", gql_type: "Order", caused_by: &["orderCreate"], extra: &["shop"] });
    r.add("shopify::flow::scheduled_time", ScheduledTime);
    r.add("shopify::flow::condition", Condition);
    r.add("shopify::flow::print", Print);
    r.add("shopify::flow::run_code", RunCode);
    add_generic(r, GENERIC);
}

/// Registers a table of generic mutations: another family keeps its own table (wave 5) and calls this.
pub fn add_generic(r: &mut Registry, table: &'static [(&'static str, Mutation)]) {
    for (task, g) in table {
        r.add(*task, Generic(g));
    }
}

/// A generic mutation: its name, each config field with the argument path its value takes in the call (Flow's
/// `argument_paths_by_id`), the id fields (Flow's `error_on_empty_args` and `gid_properties`), the top-level argument
/// the call uses for the paths' `input` when the Admin Flowcal calls wants another one, and `record`: the step is
/// recorded (the run's outbox), never called.
pub struct Mutation {
    pub name: &'static str,
    pub args: &'static [(F, &'static str)],
    pub ids: &'static [&'static str],
    pub input_as: Option<&'static str>,
    pub record: Option<fn(&Value) -> Value>,
}

pub const fn m(name: &'static str, args: &'static [(F, &'static str)], ids: &'static [&'static str]) -> Mutation {
    Mutation { name, args, ids, input_as: None, record: None }
}

/// `productUpdate(input:)` is Flow's path; lsf 0.3.0's 2026-10 schema has only `productUpdate(product:
/// ProductUpdateInput)` (the Admin's current argument), so the call sends `product` (notes/fidelity/resources.md).
const fn product(args: &'static [(F, &'static str)]) -> Mutation {
    Mutation { name: "productUpdate", args, ids: &["product_id"], input_as: Some("product"), record: None }
}

/// The step input of each [V wave 2 2026-11-22, the step runs named in the fidelity rows]: `{ mutation_name,
/// argument_paths_by_id, api_version: "2026-10", error_on_empty_args, gid_properties, ...the rendered fields }`.
pub const GENERIC: &[(&str, Mutation)] = &[
    ("shopify::admin::archive_order", m("orderClose", &[(F::Text("order_id"), "input.id")], &["order_id"])),
    ("shopify::admin::unarchive_order", m("orderOpen", &[(F::Text("order_id"), "input.id")], &["order_id"])),
    ("shopify::admin::update_order_note", m("orderUpdate", &[(F::Text("order_id"), "input.id"), (F::Text("note"), "input.note")], &["order_id"])),
    (
        "shopify::admin::send_order_invoice",
        Mutation {
            name: "orderInvoiceSend",
            args: &[(F::Text("order_id"), "id"), (F::Text("to"), "email.to"), (F::Text("from"), "email.from"), (F::Text("subject"), "email.subject"), (F::Text("custom_message"), "email.customMessage")],
            ids: &["order_id"],
            input_as: None,
            record: Some(super::orders::invoice),
        },
    ),
    ("shopify::admin::fulfillment_order_move", m("fulfillmentOrderMove", &[(F::Text("fulfillment_order_id"), "id"), (F::Text("location_id"), "newLocationId")], &["fulfillment_order_id"])),
    ("shopify::admin::delete_customer", m("customerDelete", &[(F::Text("customer_id"), "input.id")], &["customer_id"])),
    ("shopify::admin::update_company_note", m("companyUpdate", &[(F::Text("company_id"), "companyId"), (F::Text("note"), "input.note")], &["company_id"])),
    ("shopify::admin::update_company_location_note", m("companyLocationUpdate", &[(F::Text("company_location_id"), "companyLocationId"), (F::Text("note"), "input.note")], &["company_location_id"])),
    ("shopify::admin::update_product_status", product(&[(F::Text("product_id"), "input.id"), (F::Text("status"), "input.status")])),
    ("shopify::admin::add_product_to_collection", product(&[(F::Text("product_id"), "input.id"), (F::IdList("collection_id"), "input.collectionsToJoin")])),
    ("shopify::admin::remove_product_from_collection", product(&[(F::Text("product_id"), "input.id"), (F::IdList("collection_ids"), "input.collectionsToLeave")])),
    (
        "shopify::admin::create_metafield_definition",
        m(
            "metafieldDefinitionCreate",
            &[
                (F::Text("name"), "definition.name"),
                (F::Text("description"), "definition.description"),
                (F::Text("namespace"), "definition.namespace"),
                (F::Text("key"), "definition.key"),
                (F::Text("owner_type"), "definition.ownerType"),
                (F::Text("type"), "definition.type"),
            ],
            &[],
        ),
    ),
];

struct Generic(&'static Mutation);

/// A list of ids from its JSON text (`["gid://..."]`), or one id; blank: none.
fn id_list(v: &Value) -> Value {
    match v {
        Value::Array(_) => v.clone(),
        Value::String(s) if s.trim().is_empty() => json!([]),
        Value::String(s) => match serde_json::from_str::<Value>(s.trim()) {
            Ok(l @ Value::Array(_)) => l,
            Ok(Value::String(one)) => json!([one]),
            _ => json!([s.trim()]),
        },
        Value::Null => json!([]),
        v => json!([v]),
    }
}

impl Mutation {
    /// The call's variables: each field's value at its argument path (`input.id` -> `{ input: { id } }`).
    pub fn variables(&self, input: &Value) -> Value {
        let mut vars = Map::new();
        for (f, path) in self.args {
            // An older version's name for the field (Add product to collections 0.1: `collection_ids`, 1.0:
            // `collection_id` [V catalog/task-versions.json]).
            let k = f.key();
            let v = if input[k].is_null() { input.get(format!("{k}s")).or_else(|| k.strip_suffix('s').and_then(|x| input.get(x))).unwrap_or(&Value::Null) } else { &input[k] };
            let v = if matches!(f, F::IdList(_)) { id_list(v) } else { v.clone() };
            let mut parts: Vec<&str> = path.split('.').collect();
            if let (Some(to), Some(first)) = (self.input_as, parts.first_mut()) {
                if *first == "input" {
                    *first = to;
                }
            }
            let (last, outer) = parts.split_last().expect("a path has a segment");
            let mut at = &mut vars;
            for p in outer {
                at = at.entry(p.to_string()).or_insert_with(|| json!({})).as_object_mut().expect("a path's parent is an object");
            }
            at.insert(last.to_string(), v);
        }
        Value::Object(vars)
    }
}

impl Handler for Generic {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let g = self.0;
        let paths: Map<String, Value> = g.args.iter().map(|(f, p)| (f.key().to_string(), json!(p))).collect();
        let mut input = json!({ "mutation_name": g.name, "argument_paths_by_id": paths, "api_version": "2026-10", "error_on_empty_args": g.ids, "gid_properties": g.ids });
        let fields: Vec<F> = g.args.iter().map(|(f, _)| *f).collect();
        if let (Value::Object(m), Value::Object(rendered)) = (&mut input, render_fields(step, env, &fields)?) {
            m.extend(rendered);
        }
        Ok(Some(Out { input, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let g = self.0;
        let mut o = self.render(step, env)?.unwrap_or_default();
        // error_on_empty_args: an id that renders blank fails the step [I: the store's message was not seen].
        if let Some(id) = g.ids.iter().find(|id| o.input[**id].as_str().is_none_or(|s| s.trim().is_empty())) {
            return error(format!("{}: {id} is empty", g.name));
        }
        if let Some(record) = g.record {
            o.result = record(&o.input);
            o.mutation = Some("outbox");
            return Ok(o);
        }
        o.result = super::orders::call(store, g.name, &g.variables(&o.input))?;
        o.mutation = Some(g.name);
        Ok(o)
    }
}

/// The recurrence's step as an ISO 8601 duration (FREQ=MINUTELY;INTERVAL=10 -> PT10M): Flow's `scheduleInterval`,
/// read by its template "on sale" as `date_minus: scheduleInterval` [V the name]; its value's form [I].
fn schedule_interval(rec: Option<&Value>) -> Option<String> {
    let text = crate::parse::field_list(rec?).into_iter().find_map(|v| v.as_str().map(str::to_string)).or_else(|| rec?.as_str().map(str::to_string))?;
    let rule = text.lines().find_map(|l| l.trim().strip_prefix("RRULE:").map(str::to_string))?;
    let part = |k: &str| rule.split(';').find_map(|p| p.strip_prefix(&format!("{k}=")).map(str::to_string));
    let n: i64 = part("INTERVAL").and_then(|x| x.parse().ok()).unwrap_or(1);
    Some(match part("FREQ")?.as_str() {
        "SECONDLY" => format!("PT{n}S"),
        "MINUTELY" => format!("PT{n}M"),
        "HOURLY" => format!("PT{n}H"),
        "DAILY" => format!("P{n}D"),
        "WEEKLY" => format!("P{}D", 7 * n),
        "MONTHLY" => format!("P{n}M"),
        "YEARLY" => format!("P{n}Y"),
        _ => return None,
    })
}

/// Scheduled time (store, 2026-11-22): env shop, shopDomain, scheduledAt; step input {"scheduled_at"}.
struct ScheduledTime;

impl Handler for ScheduledTime {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn open(&self, event: &Value, _store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let mut env = Map::new();
        if let Some(d) = event.get("shopDomain").filter(|d| !d.is_null() && d.as_str() != Some("")) {
            env.insert("shop".into(), json!({ "myshopifyDomain": d }));
            env.insert("shopDomain".into(), d.clone());
        }
        env.insert("scheduledAt".into(), event.get("scheduledAt").cloned().unwrap_or(Value::Null));
        // Only when the workflow reads it: the store's trigger output does not show it [V the oracle day's runs].
        let reads = wf.steps.iter().flat_map(|s| s.fields.values()).any(|v| v.to_string().contains("scheduleInterval"));
        if reads {
            if let Some(i) = event.get("scheduleInterval").cloned().or_else(|| schedule_interval(wf.trigger().field("recurrence")).map(Value::String)) {
                env.insert("scheduleInterval".into(), i);
            }
        }
        Ok(Value::Object(env))
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec!["shop", "shopDomain", "scheduledAt", "scheduleInterval"]
    }
    fn trigger_input(&self, event: &Value) -> Value {
        json!({ "scheduled_at": event.get("scheduledAt").cloned().unwrap_or(Value::Null) })
    }
}

struct Condition;

impl Handler for Condition {
    fn kind(&self) -> Kind {
        Kind::Condition
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let src = condition_source(step.field("condition").unwrap_or(&Value::Null))?;
        let (value, seen) = evaluate(&src, env)?;
        Ok(Out { port: Some(if value { "true" } else { "false" }), output: json!(value), conditional_output: Value::Array(seen), ..Out::default() })
    }
}

/// Log output: input and output {"message"}, the message as logs.
struct Print;

impl Handler for Print {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let message = liquid(step.field("message").or(Some(&json!(""))), env)?;
        Ok(Some(Out { input: json!({ "message": message }), output: json!({ "message": message }), logs: message, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        Ok(self.render(step, env)?.unwrap_or_default())
    }
}

/// Run code: fields input, script, output_schema; its result goes to the environment as `runCode`. The store's
/// output is {"message": logs, "return_value": result}; its logs, the same list.
struct RunCode;

impl Handler for RunCode {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("runCode")
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let text = |k: &str| step.field(k).map(crate::js_string).unwrap_or_default();
        let r = crate::runcode::run_code(&text("script"), &text("input"), &text("output_schema"), env)?;
        let logs = json!(r.logs);
        Ok(Out { input: r.input, output: json!({ "message": logs, "return_value": r.output }), logs, env: Some(r.output), ..Out::default() })
    }
}
