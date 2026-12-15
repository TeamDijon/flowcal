//! The fulfillment family (wave 1b): hold fulfillment order; move fulfillment order is a generic
//! mutation (core.rs's table, wave 2). Config field
//! ids are the catalogue's [V tasks.json 2026-11-22]; the mutations, Flow's action reference read against the Admin
//! API (2026-10) [doc]. Find or create fulfillment order batch has no handler: no public Admin mutation makes a
//! batch, so it stays "not covered: Find or create fulfillment order batch". Rows in notes/fidelity/orders.md.
//!
//! Wave 5 (rows in notes/fidelity/wave5-fulfillment-actions.md): mark as fulfilled, release holds, submit a
//! fulfillment or a cancellation request (generic mutations, [`TABLE`]), and purchase shipping label
//! (`shippingLabelPurchase`, a plain write: its date is relative to the run).

use super::core::{m, Mutation};
use super::orders::{call, flag, text, Steps};
use super::{render_fields, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::hold_fulfillment", Steps { fields: HOLD, last: "fulfillmentOrderHold", run: hold });
    super::core::add_generic(r, TABLE);
    // [V wave 6, runs/wave5-fulfillment-order-mark-fulfilled step 2]: the envelope names "fulfillmentCreateV2"; the call
    // is the 2026-10 Admin's fulfillmentCreate (the V2 name is gone from lsf 0.3.0's schema) [I].
    r.add("shopify::admin::fulfillment_order_mark_as_fulfilled", Shaped { m: &MARK_FULFILLED, shape: |mut i| { i["mutation_name"] = json!("fulfillmentCreateV2"); i }, call: None });
    // [V wave 6, runs/wave5-fulfillment-order-hold-release step 3]: the input is the plain field, no envelope.
    r.add("shopify::admin::release_hold_on_fulfillment_order", Shaped { m: &RELEASE_HOLD, shape: |i| json!({ "fulfillment_order_id": i["fulfillment_order_id"] }), call: None });
    r.add("shopify::admin::purchase_shipping_label", Steps { fields: LABEL, last: "shippingLabelPurchase", run: purchase_label });
}

/// The wave-5 generic mutations [doc: Flow's actions/<name>; the arguments, lsf 0.3.0's 2026-10 schema]; the step
/// input is the generic envelope [V wave 6 for mark as fulfilled (named fulfillmentCreateV2); the requests' not read,
/// I], release hold's the plain field [V wave 6]. Mark as fulfilled: `fulfillmentCreate(fulfillment:
/// { lineItemsByFulfillmentOrder: [{ fulfillmentOrderId }], notifyCustomer }, message)`: the path makes one
/// FulfillmentOrderLineItemsInput object, which GraphQL's input coercion takes as a list of one (every line of the
/// fulfillment order is fulfilled). The booleans are JSON booleans, a blank one false [I, as cancel_order's].
const MARK_FULFILLED: Mutation = m(
    "fulfillmentCreate",
    &[
        (F::Text("fulfillment_order_id"), "fulfillment.lineItemsByFulfillmentOrder.fulfillmentOrderId"),
        (F::Text("message"), "message"),
        (F::Bool("notify_customer", false), "fulfillment.notifyCustomer"),
    ],
    &["fulfillment_order_id"],
);

const RELEASE_HOLD: Mutation = m("fulfillmentOrderReleaseHold", &[(F::Text("fulfillment_order_id"), "id")], &["fulfillment_order_id"]);

const TABLE: &[(&str, Mutation)] = &[
    (
        "shopify::admin::fulfillment_order_submit_fulfillment_request",
        m(
            "fulfillmentOrderSubmitFulfillmentRequest",
            &[(F::Text("fulfillment_order_id"), "id"), (F::Text("message"), "message"), (F::Bool("notify_customer", false), "notifyCustomer")],
            &["fulfillment_order_id"],
        ),
    ),
    (
        "shopify::admin::fulfillment_order_submit_cancellation_request",
        m("fulfillmentOrderSubmitCancellationRequest", &[(F::Text("fulfillment_order_id"), "id"), (F::Text("message"), "message")], &["fulfillment_order_id"]),
    ),
];

/// A generic mutation whose step input the store shows otherwise than the envelope (core.rs's generic shape): `shape`
/// makes it from the envelope; the call is `m`'s (its name, its argument paths, from the envelope's fields), or
/// `call`'s name.
pub(crate) struct Shaped {
    pub m: &'static Mutation,
    pub shape: fn(Value) -> Value,
    pub call: Option<&'static str>,
}

impl Shaped {
    fn envelope(&self, step: &Step, env: &Value) -> Result<Value> {
        let g = self.m;
        let paths: serde_json::Map<String, Value> = g.args.iter().map(|(f, p)| (f.key().to_string(), json!(p))).collect();
        let mut input = json!({ "mutation_name": g.name, "argument_paths_by_id": paths, "api_version": "2026-10", "error_on_empty_args": g.ids, "gid_properties": g.ids });
        let fields: Vec<F> = g.args.iter().map(|(f, _)| *f).collect();
        if let (Value::Object(m), Value::Object(rendered)) = (&mut input, render_fields(step, env, &fields)?) {
            m.extend(rendered);
        }
        Ok(input)
    }
}

impl Handler for Shaped {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: (self.shape)(self.envelope(step, env)?), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let g = self.m;
        let full = self.envelope(step, env)?;
        let mut o = Out { input: (self.shape)(full.clone()), ..Out::default() };
        let name = self.call.unwrap_or(g.name);
        if let Some(id) = g.ids.iter().find(|id| full[**id].as_str().is_none_or(|s| s.trim().is_empty())) {
            return error(format!("{name}: {id} is empty"));
        }
        if let Some(record) = g.record {
            o.result = record(&full);
            o.mutation = Some("outbox");
            return Ok(o);
        }
        o.result = call(store, name, &g.variables(&full))?;
        o.mutation = Some(name);
        Ok(o)
    }
}

/// Purchase shipping label: the rendered fields as they are [I: the step input was not read on the store].
const LABEL: &[F] = &[F::Text("fulfillment_order_id"), F::Text("shipping_date_selection"), F::Text("shipping_carrier_service"), F::Text("shipping_package"), F::Text("total_weight_override")];

/// Purchase shipping label: `shippingLabelPurchase(shippingLabelPurchase: { fulfillmentOrderId, shippingDatetime,
/// preferredRateSelection?, packageInfo?, totalWeight? })` [doc: actions/purchase-shipping-label names the mutation;
/// its input, the 2026-10 schema]. What the fields' values look like is not documented [I, every reading below]:
/// - shipping_date_selection ("Same day", "1 day later", relative to the run [doc]): the first integer in it is the
///   number of days after the run's clock, none is the same day;
/// - shipping_carrier_service: blank or "cheapest" leaves the store's default rate selection; else a JSON
///   `{ carrierCode, serviceCode }` or `carrier:service`;
/// - shipping_package: blank, the product's package [doc]; else a JSON PackageInfoInput;
/// - total_weight_override: blank, the line items' weights [doc]; else a JSON WeightInput or `<value> <unit>` (kg, g,
///   lb, oz or the WeightUnit name).
///
/// The label is bought asynchronously by the store; the step does not wait for it (no output [doc]).
fn purchase_label(i: &Value, store: &mut dyn Store) -> Result<(Value, bool)> {
    let Some(fo) = text(&i["fulfillment_order_id"]) else { return error("purchase_shipping_label: fulfillment_order_id is empty") };
    let days: i64 = text(&i["shipping_date_selection"])
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).find(|p| !p.is_empty()).and_then(|p| p.parse().ok()))
        .unwrap_or(0);
    let Some(now) = crate::time::parse(&store.now()) else { return error(format!("purchase_shipping_label: the clock {} is no instant", store.now())) };
    let mut input = json!({ "fulfillmentOrderId": fo, "shippingDatetime": crate::time::format(now + days * 86_400_000) });
    if let Some(s) = text(&i["shipping_carrier_service"]).filter(|s| !s.eq_ignore_ascii_case("cheapest")) {
        input["preferredRateSelection"] = match serde_json::from_str::<Value>(&s) {
            Ok(v @ Value::Object(_)) => v,
            _ => match s.split_once(':') {
                Some((c, sv)) => json!({ "carrierCode": c.trim(), "serviceCode": sv.trim() }),
                None => return error(format!("purchase_shipping_label: shipping_carrier_service {s:?} is not carrier:service")),
            },
        };
    }
    if let Some(p) = text(&i["shipping_package"]) {
        match serde_json::from_str::<Value>(&p) {
            Ok(v @ Value::Object(_)) => input["packageInfo"] = v,
            _ => return error(format!("purchase_shipping_label: shipping_package {p:?} is not a package (JSON)")),
        }
    }
    if let Some(w) = text(&i["total_weight_override"]) {
        input["totalWeight"] = weight(&w).ok_or_else(|| crate::FlowError::Error(format!("purchase_shipping_label: total_weight_override {w:?} is not a weight")))?;
    }
    Ok((call(store, "shippingLabelPurchase", &json!({ "shippingLabelPurchase": input }))?, true))
}

/// A WeightInput from a JSON one or `<value> <unit>`.
fn weight(w: &str) -> Option<Value> {
    if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(w) {
        return Some(v);
    }
    let (n, u) = w.trim().split_once(char::is_whitespace).unwrap_or((w.trim(), "kg"));
    let value: f64 = n.parse().ok()?;
    let unit = match u.trim().to_ascii_lowercase().as_str() {
        "kg" | "kilograms" => "KILOGRAMS",
        "g" | "grams" => "GRAMS",
        "lb" | "lbs" | "pounds" => "POUNDS",
        "oz" | "ounces" => "OUNCES",
        _ => return None,
    };
    Some(json!({ "value": value, "unit": unit }))
}

/// The store renames the catalogue's fields in the step input: fulfillment_id -> fulfillment_order_id (null when
/// blank), reasonNotes -> reason_notes, notifyMerchant -> notify_merchant (a boolean) [V wave 2 2026-11-22:
/// runs/order-created-hold-fulfillment]; a blank reason is the catalogue's AWAITING_PAYMENT [I].
const HOLD: &[F] = &[
    F::Text("order_id"),
    F::Renamed("fulfillment_order_id", &F::TextOrNull("fulfillment_id")),
    F::TextOr("reason", "AWAITING_PAYMENT"),
    F::Renamed("reason_notes", &F::Text("reasonNotes")),
    F::Renamed("notify_merchant", &F::Bool("notifyMerchant", false)),
];

/// Hold fulfillment order: `fulfillmentOrderHold(id, fulfillmentHold: { reason, reasonNotes, notifyMerchant })` on the
/// order's open fulfillment orders, or on the one fulfillment_id names [doc]. The reason is Admin's
/// FulfillmentHoldReason (AWAITING_PAYMENT, HIGH_RISK_OF_FRAUD, INCORRECT_ADDRESS, INVENTORY_OUT_OF_STOCK, OTHER, ...),
/// the catalogue's AWAITING_PAYMENT when blank [I]. An order with no open fulfillment order fails the step [I].
fn hold(i: &Value, store: &mut dyn Store) -> Result<(Value, bool)> {
    let targets: Vec<Value> = match text(&i["fulfillment_order_id"]) {
        Some(fo) => vec![json!(fo)],
        None => {
            let q = "query($id: ID!) { order(id: $id) { fulfillmentOrders(first: 250) { nodes { id status } } } }";
            let d = store.query(q, &json!({ "id": i["order_id"] }))?;
            let Some(nodes) = d.pointer("/order/fulfillmentOrders/nodes").and_then(Value::as_array) else {
                return error(format!("hold_fulfillment: no order {}", i["order_id"]));
            };
            nodes.iter().filter(|n| n["status"] == "OPEN").map(|n| n["id"].clone()).collect()
        }
    };
    if targets.is_empty() {
        return error(format!("hold_fulfillment: the order {} has no open fulfillment order", i["order_id"].as_str().unwrap_or("")));
    }
    let mut h = json!({ "reason": text(&i["reason"]).map(|r| r.to_ascii_uppercase()).unwrap_or_else(|| "AWAITING_PAYMENT".into()), "notifyMerchant": flag(&i["notify_merchant"], false) });
    if let Some(n) = text(&i["reason_notes"]) {
        h["reasonNotes"] = json!(n);
    }
    let answers = targets.iter().map(|fo| call(store, "fulfillmentOrderHold", &json!({ "id": fo, "fulfillmentHold": h }))).collect::<Result<Vec<_>>>()?;
    Ok((Value::Array(answers), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weight_from_json_or_text() {
        assert_eq!(weight("1.5 kg"), Some(json!({ "value": 1.5, "unit": "KILOGRAMS" })));
        assert_eq!(weight("{\"value\":2,\"unit\":\"POUNDS\"}"), Some(json!({ "value": 2, "unit": "POUNDS" })));
        assert_eq!(weight("heavy"), None);
    }

    #[test]
    fn mark_as_fulfilled_names_the_fulfillment_order() {
        let g = &MARK_FULFILLED;
        let v = g.variables(&json!({ "fulfillment_order_id": "gid://shopify/FulfillmentOrder/1", "message": "", "notify_customer": true }));
        assert_eq!(v, json!({ "fulfillment": { "lineItemsByFulfillmentOrder": { "fulfillmentOrderId": "gid://shopify/FulfillmentOrder/1" }, "notifyCustomer": true }, "message": "" }));
    }
}
