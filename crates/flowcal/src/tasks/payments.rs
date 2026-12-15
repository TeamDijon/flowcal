//! The payments family (wave 5): capture payment, order risk assessment, payment reminder, the B2B vaulted charge.
//! Config field ids are the catalogue's [V tasks.json 2026-11-22]; the mutations, Flow's action pages read against the
//! Admin API 2026-10 [doc: help.shopify.com/en/manual/shopify-flow/reference/actions/<name>,
//! shopify.dev/docs/api/admin-graphql/2026-10/mutations/<mutation>] and lsf 0.3.0's schema. Rows:
//! notes/fidelity/wave5-payments.md.
//!
//! - Capture payment: a lookup then one `orderCapture` per authorization left to capture (a custom write); its step
//!   input is the field and the shop's id [V wave 6, runs/wave5-order-created-capture-payment].
//! - Create order risk assessment: `orderRiskAssessmentCreate(orderRiskAssessmentInput: { orderId, riskLevel, facts:
//!   [{ description, sentiment }] })`, a declarative write (the facts list is beyond a generic argument path).
//! - Send payment reminder (`paymentReminderSend`) and Charge vaulted payment (`paymentScheduleCapture`): generic
//!   mutations (core.rs's [`Mutation`], Flow's step input shape [V wave 2] assumed for them [I]). The reminder is an
//!   email to the customer: recorded in the run's outbox, never sent (as Send order invoice).
//!
//! The fixture store models none of these mutations: their end-to-end cases are `lsf-only`.

use super::core::{add_generic, Mutation};
use super::orders::{call, text, Steps};
use super::{write, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::capture_payment", CapturePayment(Steps { fields: &[F::Text("order_id")], last: "orderCapture", run: capture }));
    r.add(
        "shopify::admin::create_order_risk_assessment",
        write(&[F::Text("order_id"), F::Text("risk_level"), F::Text("fact_message"), F::Text("fact_sentiment")], "orderRiskAssessmentCreate", risk_vars),
    );
    add_generic(r, TABLE);
}

const TABLE: &[(&str, Mutation)] = &[
    (
        "shopify::admin::send_payment_reminder",
        Mutation { name: "paymentReminderSend", args: &[(F::Text("payment_schedule_id"), "paymentScheduleId")], ids: &["payment_schedule_id"], input_as: None, record: Some(reminder) },
    ),
    // "Charges a customer's vaulted credit card or debits a vaulted bank account for an order with payment terms"
    // [doc: actions/charge-vaulted-payment-for-b2b-order]; paymentScheduleCapture "captures payment for a due
    // PaymentSchedule using the vaulted payment method associated with the order" [doc: 2026-10].
    ("shopify::admin::capture_vaulted_payment_method", super::core::m("paymentScheduleCapture", &[(F::Text("payment_schedule_id"), "paymentScheduleId")], &["payment_schedule_id"])),
];

/// Capture payment's step input: the field and the shop's id [V wave 6, runs/wave5-order-created-capture-payment step
/// 2: {"order_id", "shop_id": "gid://shopify/Shop/1"}]; the id from the env's `shop.id`, left out when the
/// env lacks it [I: the store's env always knows its shop].
struct CapturePayment(Steps);

impl CapturePayment {
    fn with_shop(o: &mut Out, env: &Value) {
        if let Some(id) = env.pointer("/shop/id").filter(|v| !v.is_null()) {
            o.input["shop_id"] = id.clone();
        }
    }
}

impl Handler for CapturePayment {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let mut o = self.0.render(step, env)?.unwrap_or_default();
        Self::with_shop(&mut o, env);
        Ok(Some(o))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Out> {
        let mut o = self.0.run(step, env, store, wf)?;
        Self::with_shop(&mut o, env);
        Ok(o)
    }
}

/// Admin's enums are upper case (RiskAssessmentResult HIGH, MEDIUM, LOW, NONE, PENDING; RiskFactSentiment POSITIVE,
/// NEUTRAL, NEGATIVE [doc; lsf's schema]): a field written `high` is sent `HIGH` [I].
fn upper(v: &Value) -> Value {
    v.as_str().map_or_else(|| v.clone(), |s| json!(s.trim().to_ascii_uppercase()))
}

fn risk_vars(i: &Value) -> Value {
    json!({ "orderRiskAssessmentInput": {
        "orderId": i["order_id"], "riskLevel": upper(&i["risk_level"]),
        "facts": [{ "description": i["fact_message"], "sentiment": upper(&i["fact_sentiment"]) }],
    } })
}

/// Send payment reminder: recorded, never sent. The trace's `mutation` is `outbox`, its `result.outbox` the entry.
fn reminder(i: &Value) -> Value {
    json!({ "outbox": [{ "kind": "payment_reminder", "paymentScheduleId": i["payment_schedule_id"] }] })
}

/// A money amount as a number (Admin's Decimal texts, "10.0").
fn amount(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        v => v.as_f64().unwrap_or(0.0),
    }
}

/// What is left to capture on an order: each successful AUTHORIZATION less its successful CAPTUREs, none when voided
/// (a successful VOID child) [I: Flow "captures payment for the order that triggers the workflow" [doc:
/// actions/capture-payment], the amount is not stated: the full remaining authorization, as the admin's Capture
/// button offers]. (parent transaction id, amount text, currency).
pub fn to_capture(transactions: &[Value]) -> Vec<(Value, String, Value)> {
    let ok = |t: &Value| t["status"] == "SUCCESS";
    let children = |id: &Value, kind: &str| transactions.iter().filter(move |t| ok(t) && t["kind"] == kind && t.pointer("/parentTransaction/id") == Some(id)).collect::<Vec<_>>();
    let mut out = vec![];
    for a in transactions.iter().filter(|t| ok(t) && t["kind"] == "AUTHORIZATION") {
        if !children(&a["id"], "VOID").is_empty() {
            continue;
        }
        let money = a.pointer("/amountSet/presentmentMoney").cloned().unwrap_or(Value::Null);
        let authorized = amount(&money["amount"]);
        let captured: f64 = children(&a["id"], "CAPTURE").iter().map(|c| amount(c.pointer("/amountSet/presentmentMoney/amount").unwrap_or(&Value::Null))).sum();
        let left = authorized - captured;
        if left > 0.000_001 {
            let text = if captured == 0.0 { crate::js_string(&money["amount"]) } else { format!("{left:.2}") };
            out.push((a["id"].clone(), text, money["currencyCode"].clone()));
        }
    }
    out
}

/// Capture payment: the order's transactions through `Store::query`, then `orderCapture(input: { id,
/// parentTransactionId, amount, currency })` for each authorization left to capture [doc: OrderCaptureInput]. An order
/// with nothing to capture calls nothing and succeeds [I: the page warns the action "might not take effect"].
fn capture(i: &Value, store: &mut dyn Store) -> Result<(Value, bool)> {
    let Some(order) = text(&i["order_id"]) else { return error("capture_payment: order_id is empty") };
    let q = "query($id: ID!) { order(id: $id) { id transactions { id kind status amountSet { presentmentMoney { amount currencyCode } } parentTransaction { id } } } }";
    let d = store.query(q, &json!({ "id": order }))?;
    let Some(o) = d.get("order").filter(|o| !o.is_null()) else { return error(format!("capture_payment: no order {order}")) };
    let txs = o.get("transactions").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut answers = vec![];
    for (parent, amt, currency) in to_capture(&txs) {
        let mut input = json!({ "id": order, "parentTransactionId": parent, "amount": amt });
        if !currency.is_null() {
            input["currency"] = currency;
        }
        answers.push(call(store, "orderCapture", &json!({ "input": input }))?);
    }
    let called = !answers.is_empty();
    Ok((Value::Array(answers), called))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tx(id: &str, kind: &str, amount: &str, parent: Option<&str>) -> Value {
        json!({ "id": id, "kind": kind, "status": "SUCCESS", "amountSet": { "presentmentMoney": { "amount": amount, "currencyCode": "USD" } }, "parentTransaction": parent.map(|p| json!({ "id": p })) })
    }

    #[test]
    fn captures_what_is_left_of_each_authorization() {
        let txs = [tx("a1", "AUTHORIZATION", "10.0", None), tx("a2", "AUTHORIZATION", "5.0", None), tx("c1", "CAPTURE", "4.0", Some("a2")), tx("a3", "AUTHORIZATION", "3.0", None), tx("v3", "VOID", "3.0", Some("a3"))];
        let got = to_capture(&txs);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0.clone(), got[0].1.as_str()), (json!("a1"), "10.0"));
        assert_eq!((got[1].0.clone(), got[1].1.as_str()), (json!("a2"), "1.00"));
    }

    #[test]
    fn risk_enums_upper_case() {
        let v = risk_vars(&json!({ "order_id": "gid://shopify/Order/1", "risk_level": "high", "fact_message": "m", "fact_sentiment": "negative" }));
        assert_eq!(v["orderRiskAssessmentInput"]["riskLevel"], "HIGH");
        assert_eq!(v["orderRiskAssessmentInput"]["facts"][0]["sentiment"], "NEGATIVE");
    }
}
