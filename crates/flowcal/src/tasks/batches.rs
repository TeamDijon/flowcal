//! Find or create fulfillment order batch (`shopify::admin::find_or_create_fulfillment_order_batch`, 0.1). No public
//! Admin mutation makes or reads batches (lsf has none, probed 2026-11-22), so Flowcal models them itself, beside the
//! store, as the outbox keeps its sendings: a scenario's `fulfillmentOrderBatches` seeds them, its result lists them
//! under `fulfillmentOrderBatches`. The behaviour is Flow's page [doc help.shopify.com .../actions/
//! find-or-create-fulfillment-order-batch]:
//!
//! - the fulfillment order joins the newest open batch whose name matches, ignoring case and leading or trailing
//!   spaces; with none, a new batch of that name is created (a closed batch is never reused);
//! - a blank fulfillment_order_id takes the trigger's fulfillment order; with none either, the batch is found or
//!   created with nothing added;
//! - a batch holds up to 250 fulfillment orders; a fulfillment order already in another open batch fails the run with
//!   "The item is already in an open batch."; a retry (already in this batch) adds no duplicate;
//! - the result goes to the environment as `fulfillmentOrderBatch` (the catalogue's return field "Fulfillment Order
//!   Batch", FulfillmentOrderBatchSummary! [V tasks.json 2026-11-22]): id, name, status, createdAt, updatedAt [doc].
//!
//! [I]: status values OPEN / IN_PROGRESS / CLOSED (the page says open, in progress, closed) and an in-progress batch
//! not counting as open; a full batch failing the step (the page gives the limit, not what happens past it); the id
//! form `gid://shopify/FulfillmentOrderBatch/<n>`.

use super::{render_fields, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};
use std::cell::RefCell;

pub const MAX_ORDERS: usize = 250;

thread_local! {
    /// The batches of the scenario or run being played: `{ id, name, status, createdAt, updatedAt, fulfillmentOrderIds }`.
    static BATCHES: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

/// Sets the batches a scenario starts with (its `fulfillmentOrderBatches`; none when absent).
pub fn set_batches(seed: &Value) {
    let list = seed.as_array().cloned().unwrap_or_default();
    BATCHES.with(|b| *b.borrow_mut() = list.into_iter().map(|x| {
        let mut x = x;
        if x.get("fulfillmentOrderIds").is_none() {
            x["fulfillmentOrderIds"] = json!([]);
        }
        if x.get("status").is_none() {
            x["status"] = json!("OPEN");
        }
        x
    }).collect());
}

/// The batches now.
pub fn batches() -> Vec<Value> {
    BATCHES.with(|b| b.borrow().clone())
}

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::find_or_create_fulfillment_order_batch", FindOrCreate);
}

struct FindOrCreate;

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl FindOrCreate {
    fn input(&self, step: &Step, env: &Value) -> Result<Value> {
        let mut i = render_fields(step, env, &[F::Text("fulfillment_order_id"), F::Text("name")])?;
        let blank = |v: &Value| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        if blank(&i["fulfillment_order_id"]) {
            i["fulfillment_order_id"] = env.pointer("/fulfillmentOrder/id").cloned().unwrap_or(Value::Null);
        }
        Ok(i)
    }
}

impl Handler for FindOrCreate {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("fulfillmentOrderBatch")
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: self.input(step, env)?, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let input = self.input(step, env)?;
        let name = crate::js_string(&input["name"]);
        if name.trim().is_empty() {
            return error("Find or create fulfillment order batch: the batch name is blank");
        }
        let fo = input["fulfillment_order_id"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string);
        let now = store.now();
        let summary = BATCHES.with(|cell| -> Result<Value> {
            let mut all = cell.borrow_mut();
            let holds = |b: &Value, id: &str| b["fulfillmentOrderIds"].as_array().is_some_and(|l| l.iter().any(|x| x.as_str() == Some(id)));
            let open = |b: &Value| b["status"] == "OPEN";
            // The newest open batch of that name (the last made: the list is in creation order).
            let found = all.iter().rposition(|b| open(b) && key(b["name"].as_str().unwrap_or("")) == key(&name));
            // A fulfillment order in another open batch fails the step before anything is made [I: the order of the
            // checks].
            if let Some(id) = &fo {
                if all.iter().enumerate().any(|(i, b)| Some(i) != found && open(b) && holds(b, id)) {
                    return error("The item is already in an open batch.");
                }
            }
            let at = match found {
                Some(i) => i,
                None => {
                    let mut n = all.len() + 1;
                    while all.iter().any(|b| b["id"] == format!("gid://shopify/FulfillmentOrderBatch/{n}")) {
                        n += 1;
                    }
                    all.push(json!({ "id": format!("gid://shopify/FulfillmentOrderBatch/{n}"), "name": name.trim(), "status": "OPEN", "createdAt": now, "updatedAt": now, "fulfillmentOrderIds": [] }));
                    all.len() - 1
                }
            };
            if let Some(id) = &fo {
                if !holds(&all[at], id) {
                    if all[at]["fulfillmentOrderIds"].as_array().map_or(0, Vec::len) >= MAX_ORDERS {
                        return error(format!("Find or create fulfillment order batch: the batch holds {MAX_ORDERS} fulfillment orders already"));
                    }
                    all[at]["fulfillmentOrderIds"].as_array_mut().expect("a list").push(json!(id));
                    all[at]["updatedAt"] = json!(now);
                }
            }
            let b = &all[at];
            Ok(json!({ "id": b["id"], "name": b["name"], "status": b["status"], "createdAt": b["createdAt"], "updatedAt": b["updatedAt"] }))
        })?;
        Ok(Out { input, output: summary, ..Out::default() })
    }
}
