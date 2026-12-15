//! The orders family (wave 1b): cancel, mark as paid, add a line item (archive, unarchive and send the invoice are
//! generic mutations: core.rs's table, wave 2). Config
//! field ids are the catalogue's [V tasks.json 2026-11-22]; the mutation each one makes is Flow's action reference
//! [doc: help.shopify.com/en/manual/shopify-flow/reference/actions/<name>] read against the Admin API (2026-10) [doc].
//! Rows in notes/fidelity/orders.md.
//!
//! Every action here is a write: stubbed in a test run (input rendered, no call), one or more mutations through
//! `Store::mutate` in production. The fixture store models none of these mutations: on it they fail "not covered";
//! on lsf they run (kit tag `lsf-only`).

use super::{render_fields, user_errors, write, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::mark_order_as_paid", write(&[F::Text("order_id")], "orderMarkAsPaid", |i| json!({ "input": { "id": i["order_id"] } })));
    r.add("shopify::admin::cancel_order", Steps { fields: CANCEL, last: "orderCancel", run: cancel });
    r.add("shopify::admin::add_order_line_item", Steps { fields: ADD_LINE, last: "orderEditCommit", run: add_line_item });
}

/// The store's typed step inputs [V wave 2 2026-11-22: runs/order-created-cancel, -add-line-item]: booleans and the
/// quantity as JSON values, a blank field the catalogue's defaultValue, add_order_line_item's `location_id` null.
const CANCEL: &[F] = &[F::Text("order_id"), F::TextOr("reason", "CUSTOMER"), F::Bool("notify_customer", false), F::Bool("refund", false), F::Bool("restock", false), F::Text("staff_note")];
const ADD_LINE: &[F] = &[
    F::Text("order_id"),
    F::Text("variant_id"),
    F::Int("quantity", 1),
    F::Bool("allow_duplicates", false),
    F::Bool("add_for_free", false),
    F::Bool("notify_customer", false),
    F::Text("staff_note"),
    F::Null("location_id"),
];

/// A write whose run is a function of the rendered input (several mutations, or none): it gives the answers kept as
/// the step's `result`, and the last mutation names the trace entry's `mutation` (None when nothing was called).
pub struct Steps {
    pub fields: &'static [F],
    pub last: &'static str,
    pub run: fn(&Value, &mut dyn Store) -> Result<(Value, bool)>,
}

impl Handler for Steps {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: render_fields(step, env, self.fields)?, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let (result, called) = (self.run)(&o.input, store)?;
        o.result = result;
        o.mutation = called.then_some(self.last);
        Ok(o)
    }
}

/// A rendered boolean field: "true" is true; blank is `default`; anything else false.
pub fn flag(v: &Value, default: bool) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) if s.trim().is_empty() => default,
        Value::String(s) => s.trim().eq_ignore_ascii_case("true"),
        Value::Null => default,
        _ => default,
    }
}

/// A rendered text, None when blank.
pub fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// One mutation and its userErrors (and any `<x>UserErrors` list beside them) as a step failure.
pub fn call(store: &mut dyn Store, name: &str, vars: &Value) -> Result<Value> {
    let a = store.mutate(name, vars)?;
    user_errors(name, &a)?;
    if let Some(obj) = a.as_object() {
        for (k, v) in obj.iter().filter(|(k, _)| k.ends_with("UserErrors")) {
            user_errors(name, &json!({ "userErrors": v })).map_err(|e| crate::FlowError::Error(format!("{e} ({k})")))?;
        }
    }
    Ok(a)
}

/// Cancel order: `orderCancel(orderId, reason, refundMethod, restock, notifyCustomer, staffNote)`. The reason is
/// Admin's OrderCancelReason (CUSTOMER, DECLINED, FRAUD, INVENTORY, STAFF, OTHER), the catalogue's CUSTOMER when
/// blank (rendered so); refund, restock and notify the catalogue's false when blank.
fn cancel(i: &Value, store: &mut dyn Store) -> Result<(Value, bool)> {
    let reason = text(&i["reason"]).map(|r| r.to_ascii_uppercase()).unwrap_or_else(|| "CUSTOMER".into());
    let mut vars = json!({
        "orderId": i["order_id"], "reason": reason, "restock": flag(&i["restock"], false),
        "notifyCustomer": flag(&i["notify_customer"], false),
        "refundMethod": { "originalPaymentMethodsRefund": flag(&i["refund"], false) },
    });
    if let Some(n) = text(&i["staff_note"]) {
        vars["staffNote"] = json!(n);
    }
    Ok((call(store, "orderCancel", &vars)?, true))
}

/// Add order line item: an order edit (`orderEditBegin`, `orderEditAddVariant`, a 100 % line discount when
/// add_for_free, `orderEditCommit` with notifyCustomer and staffNote) [doc]. The answers are kept in order.
fn add_line_item(i: &Value, store: &mut dyn Store) -> Result<(Value, bool)> {
    let qty: i64 = match i["quantity"].as_i64().map(Ok).or_else(|| text(&i["quantity"]).map(|q| q.parse::<i64>())) {
        Some(Ok(q)) if q > 0 => q,
        _ => return error(format!("add_order_line_item: quantity must be a positive integer, got {}", i["quantity"])),
    };
    let begin = call(store, "orderEditBegin", &json!({ "id": i["order_id"] }))?;
    let Some(edit) = begin.pointer("/calculatedOrder/id").cloned().filter(|v| !v.is_null()) else {
        return error("orderEditBegin: no calculated order");
    };
    let add = call(store, "orderEditAddVariant", &json!({ "id": edit, "variantId": i["variant_id"], "quantity": qty, "allowDuplicates": flag(&i["allow_duplicates"], false) }))?;
    let mut answers = vec![json!({ "orderEditBegin": begin }), json!({ "orderEditAddVariant": add.clone() })];
    if flag(&i["add_for_free"], false) {
        let line = add.pointer("/calculatedLineItem/id").cloned().unwrap_or(Value::Null);
        let d = call(store, "orderEditAddLineItemDiscount", &json!({ "id": edit, "lineItemId": line, "discount": { "percentValue": 100, "description": "Free" } }))?;
        answers.push(json!({ "orderEditAddLineItemDiscount": d }));
    }
    let mut commit = json!({ "id": edit, "notifyCustomer": flag(&i["notify_customer"], false) });
    if let Some(n) = text(&i["staff_note"]) {
        commit["staffNote"] = json!(n);
    }
    answers.push(json!({ "orderEditCommit": call(store, "orderEditCommit", &commit)? }));
    Ok((Value::Array(answers), true))
}

/// Send order invoice (a generic orderInvoiceSend in core.rs's table): recorded, not sent. The trace entry's
/// `mutation` is `outbox` (no Admin call: no mail) and its `result.outbox` holds the rendered message (the run's
/// outbox collects these).
pub fn invoice(i: &Value) -> Value {
    let entry = json!({ "kind": "order_invoice", "orderId": i["order_id"], "to": i["to"], "from": i["from"], "subject": i["subject"], "customMessage": i["custom_message"] });
    json!({ "outbox": [entry] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_texts() {
        assert!(flag(&json!("true"), false));
        assert!(!flag(&json!("false"), true));
        assert!(flag(&json!(""), true));
        assert_eq!(text(&json!("  ")), None);
    }

    #[test]
    fn the_invoice_is_recorded_not_sent() {
        let r = invoice(&json!({ "order_id": "gid://shopify/Order/1", "to": "a@b.c", "from": "s@b.c", "subject": "Hi", "custom_message": "" }));
        assert_eq!(r["outbox"][0]["to"], "a@b.c");
    }
}
