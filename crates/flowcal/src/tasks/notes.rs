//! The notes family: update the note of a customer. Order, company and company location notes are generic mutations
//! (core.rs's table: orderUpdate, companyUpdate, companyLocationUpdate [V wave 2 2026-11-22]); the customer's is not:
//! its step input is the plain `{ customer_id, note }` [V wave 2: runs/tm-customer, prod/prod-customer-created.0].
//! One `customerUpdate(input: { id, note })` call [doc]; a blank note is written as "" (clears it) [I].

use super::{write, Registry, F};
use serde_json::json;

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::update_customer_note", write(&[F::Text("customer_id"), F::Text("note")], "customerUpdate", |i| json!({ "input": { "id": i["customer_id"], "note": i["note"] } })));
}
