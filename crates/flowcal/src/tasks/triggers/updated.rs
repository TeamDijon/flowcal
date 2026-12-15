//! The "Updated" triggers (wave 5, firm-daisy-cm8g): Product, Order, Customer, Collection, Fulfillment order,
//! Inventory item, Location, Refund, Return updated. One required config field, `trigger_fields` ("Fields changed",
//! default `"[]"` [V fixtures/live/tasks.json 2026-11-22]): the merchant picks which fields of the resource, when
//! changed, start the workflow [doc: help.shopify.com/en/manual/shopify-flow/reference/triggers, "<Resource>
//! updated"]. The catalogue lists no return field; the env holds the resource under its lower-camel name [doc].
//!
//! The format of `trigger_fields`: a JSON list of 1 to 5 items, each `"<resource>.<path>"` (`"product.status"`,
//! `"product.variants.price"`) [V wave 6, save-probes.json and save-probes-2.json: tf-*, tfx-*]; anything else is
//! refused at save (validate.rs) and watches nothing here.
//!
//! A causing mutation fires the workflow only when the value of one of its chosen fields differs from the store's
//! value before the mutation ([`Handler::changes`]: the resource found before and after, compared field by field)
//! [V wave 6 prod, runs.json: a vendor write and a write of the value a watched field had ran nothing]. When the
//! store cannot give both states, the fields the mutation names stand in [I]: the keys of its input other than `id`
//! (`productUpdate(product:)`, `orderUpdate(input:)`, `inventoryItemUpdate(id, input)`, `locationEdit(id, input)`),
//! or the fields a state mutation always sets (fulfillmentOrderHold: `status`). Such a run's step input adds
//! `fields_changed` ([`Handler::trigger_input`]). Fired directly (`{ trigger, id }`, an event carrying the resource), it runs. An empty list fires on
//! nothing [I]. Rows: notes/fidelity/wave5-updated.md.

use crate::parse::{field_list, Step, Workflow};
use crate::store::Store;
use crate::tasks::{Handler, Kind, Registry, Trigger};
use crate::Result;
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) {
    let u = |env_key, gql_type, caused_by, fixed| Updated { inner: Trigger { env_key, gql_type, caused_by, extra: &["shop"] }, fixed };
    // A variant's price is written by productVariantsBulkUpdate (the Admin's only API write of it since 2024-04);
    // Product updated watches variants.price and variants.compareAtPrice [doc triggers/product-updated]; that an API
    // price write starts it is [I] (probe P25).
    r.add("shopify::admin::product_changed", u("product", "Product", &["productUpdate", "productVariantsBulkUpdate"], &[]));
    r.add("shopify::admin::order_changed", u("order", "Order", &["orderUpdate"], &[]));
    // Customer updated "runs when a tag is added" too [doc triggers/customer-updated]: a tag write (the timeline's or a
    // run's) fires it through the store's events (scenario.rs `events_of`), as Customer tags added.
    r.add("shopify::admin::customer_changed", u("customer", "Customer", &["customerUpdate"], &[]));
    r.add("shopify::admin::collection_changed", u("collection", "Collection", &["collectionUpdate"], &[]));
    // No fulfillmentOrderUpdate: the state mutations that answer the fulfillment order [doc].
    r.add(
        "shopify::admin::fulfillment_order_changed",
        u(
            "fulfillmentOrder",
            "FulfillmentOrder",
            &["fulfillmentOrderHold", "fulfillmentOrderReleaseHold", "fulfillmentOrderReschedule"],
            &[("fulfillmentOrderHold", &["status", "fulfillmentHolds"]), ("fulfillmentOrderReleaseHold", &["status", "fulfillmentHolds"]), ("fulfillmentOrderReschedule", &["fulfillAt"])],
        ),
    );
    r.add("shopify::admin::inventory_item_changed", u("inventoryItem", "InventoryItem", &["inventoryItemUpdate"], &[]));
    // No locationUpdate: locationEdit(id, input) [doc], and the activation pair.
    r.add(
        "shopify::admin::location_changed",
        u("location", "Location", &["locationEdit", "locationActivate", "locationDeactivate"], &[("locationActivate", &["isActive"]), ("locationDeactivate", &["isActive"])]),
    );
    // No refundUpdate in the Admin API: fired directly.
    r.add("shopify::admin::refund_changed", u("refund", "Refund", &[], &[]));
    // No returnUpdate: the status mutations that answer the return [doc].
    r.add(
        "shopify::admin::return_changed",
        u("return", "Return", &["returnClose", "returnReopen", "returnCancel"], &[("returnClose", &["status"]), ("returnReopen", &["status"]), ("returnCancel", &["status"])]),
    );

    // Flow's own trigger: Workflow error occurred. Fired directly by event (Flowcal does not count a workflow's
    // errors against Flow's threshold [I]); env the seven keys of the event.
    r.add("shopify::flow::workflow_run::workflow_error_threshold_reached", WorkflowError);
}

/// An Updated trigger: a [`Trigger`] (env, load, causes) and, per state mutation, the fields it always changes.
struct Updated {
    inner: Trigger,
    fixed: &'static [(&'static str, &'static [&'static str])],
}

impl Updated {
    /// The fields `mutation` changes: its fixed list, or its input's keys other than the id.
    fn changed(&self, mutation: &str, vars: &Value) -> Vec<String> {
        if let Some((_, f)) = self.fixed.iter().find(|(m, _)| *m == mutation) {
            return f.iter().map(|s| s.to_string()).collect();
        }
        let input = vars.get("input").or_else(|| vars.get(self.inner.env_key)).unwrap_or(vars);
        input.as_object().into_iter().flatten().map(|(k, _)| k.clone()).filter(|k| k != "id").collect()
    }

    /// The workflow's chosen fields, each as the resource's top field the item watches: `<resource>.<path>` is the
    /// only form the store keeps (`product.status`, `product.variants.price` -> variants, `location.address.city` ->
    /// address) [V wave 6, save-probes.json tf-prefixed, save-probes-2.json tf-two, tf-nested, tfx-*]. A bare name
    /// (`status`), an object or another resource's field (`order.note` under product_changed) is refused at save
    /// [V wave 6, save-probes.json tf-names, tf-objects; save-probes-2.json tf-other-resource]: it watches nothing.
    fn chosen(&self, step: &Step) -> Vec<String> {
        self.chosen_paths(step).iter().filter_map(|p| p.split('.').next()).map(str::to_string).collect()
    }

    /// The chosen items as paths under the resource (`variants.price`, `status`).
    fn chosen_paths(&self, step: &Step) -> Vec<String> {
        let prefix = format!("{}.", self.inner.env_key);
        field_list(step.field("trigger_fields").unwrap_or(&json!("[]")))
            .iter()
            .filter_map(crate::validate::trigger_field_item)
            .filter_map(|s| s.trim().strip_prefix(&prefix).map(str::to_string))
            .filter(|s| !s.is_empty() && !s.starts_with('.'))
            .collect()
    }
}

/// The value at a dotted path, mapped over lists (`variants.price` -> each variant's price); a missing key is null.
fn at_path(v: &Value, path: &[&str]) -> Value {
    match (v, path.split_first()) {
        (_, None) => v.clone(),
        (Value::Array(a), Some(_)) => Value::Array(a.iter().map(|x| at_path(x, path)).collect()),
        (Value::Object(o), Some((k, rest))) => o.get(*k).map_or(Value::Null, |x| at_path(x, rest)),
        _ => Value::Null,
    }
}

/// A Decimal's text as its number, at any depth ("10.00" and "10.0" are one price: a store may answer either).
fn numeric(v: Value) -> Value {
    match v {
        Value::String(s) => match s.trim().parse::<f64>() {
            Ok(f) if f.is_finite() && s.trim().chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') => json!(f),
            _ => Value::String(s),
        },
        Value::Number(n) => n.as_f64().map_or(Value::Number(n), |f| json!(f)),
        Value::Array(a) => Value::Array(a.into_iter().map(numeric).collect()),
        x => x,
    }
}

/// The variant a variant write changed (`productVariantsBulkUpdate`'s first variant whose watched field differs, else
/// its first): Product updated's `productVariant` [I].
fn written_variant(cause: &Value, paths: &[String]) -> Option<String> {
    let after = cause.pointer("/after/variants").and_then(Value::as_array);
    let before = cause.pointer("/before/variants").and_then(Value::as_array);
    let subs: Vec<Vec<&str>> = paths.iter().filter_map(|p| p.strip_prefix("variants.")).map(|p| p.split('.').collect()).collect();
    if let (Some(a), Some(b)) = (after, before) {
        if let Some(v) = a.iter().zip(b).find(|(x, y)| subs.iter().any(|s| at_path(x, s) != at_path(y, s))).map(|(x, _)| x) {
            return v.get("id").and_then(Value::as_str).map(str::to_string);
        }
    }
    cause.pointer("/variables/variants/0/id").and_then(Value::as_str).map(str::to_string)
}

impl Handler for Updated {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        self.inner.caused_by
    }
    fn fires(&self, step: &Step, mutation: &str, variables: &Value) -> bool {
        let changed = self.changed(mutation, variables);
        self.chosen(step).iter().any(|f| changed.contains(f))
    }
    /// The chosen fields whose value the mutation changed: the resource before and after compared field by field
    /// [V wave 6 prod, runs.json w1-w7: a vendor write, a status or note written with the value it had, run
    /// nothing]. Without both states (a store that cannot find the resource), the mutation's keys stand in [I].
    fn changes(&self, step: &Step, cause: &Value) -> Option<Vec<String>> {
        let mut chosen: Vec<String> = vec![];
        for f in self.chosen(step) {
            if !chosen.contains(&f) {
                chosen.push(f);
            }
        }
        let paths = self.chosen_paths(step);
        let out = match (cause.get("before").filter(|v| v.is_object()), cause.get("after").filter(|v| v.is_object())) {
            // A nested item (`variants.price`) compares its own path, so a variant write that changes only
            // `updatedAt` starts nothing [I, by the top-level rule above].
            (Some(b), Some(a)) => chosen
                .into_iter()
                .filter(|f| {
                    paths.iter().filter(|p| p.split('.').next() == Some(f.as_str())).any(|p| {
                        let segs: Vec<&str> = p.split('.').collect();
                        numeric(at_path(b, &segs)) != numeric(at_path(a, &segs))
                    })
                })
                .collect(),
            _ => {
                let changed = self.changed(cause["mutation"].as_str().unwrap_or(""), &cause["variables"]);
                chosen.into_iter().filter(|f| changed.contains(f)).collect()
            }
        };
        Some(out)
    }
    /// A run a mutation started: `{ <snake>_id, fields_changed: { added, updated, removed } }`, one `updated` entry
    /// per changed watched field, `<resource>[id: '<gid>'].<field>` [V wave 6 prod, prod-product-changed.0/1,
    /// prod-customer-changed.0]. What `added` and `removed` hold is not known (empty in every run seen) [I]; a
    /// nested item (`product.variants.price`) is given as its top field [I]. A run fired directly (a test run) keeps
    /// `{ <snake>_id }` [V wave 6, runs/trig-product_changed].
    fn trigger_input(&self, event: &Value) -> Value {
        let (Some(Value::Array(fields)), Some(id)) = (event.get("fieldsChanged"), event.get("id").and_then(Value::as_str)) else { return Value::Null };
        let key = self.inner.env_key;
        let snake: String = key.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['_', c.to_ascii_lowercase()] } else { vec![c] }).collect();
        let updated: Vec<Value> = fields.iter().filter_map(Value::as_str).map(|f| json!(format!("{key}[id: '{id}'].{f}"))).collect();
        json!({ format!("{snake}_id"): id, "fields_changed": { "added": [], "updated": updated, "removed": [] } })
    }
    fn env_key(&self) -> Option<&'static str> {
        self.inner.env_key()
    }
    fn env_roots(&self) -> Vec<&'static str> {
        self.inner.env_roots()
    }
    fn step_roots(&self, step: &Step) -> Vec<String> {
        if self.inner.env_key == "product" && self.chosen(step).iter().any(|f| f.starts_with("variants")) {
            vec!["productVariant".into()]
        } else {
            vec![]
        }
    }
    /// The resource; and on Product updated with a variant field, `productVariant`: the event's (an object), or loaded
    /// from its `variantId` [I: Flow's template reads productVariant; what fills it is not documented].
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let mut env = self.inner.open(event, store, wf)?;
        if !self.step_roots(wf.trigger()).is_empty() {
            // A run a variant write started: the variant it changed [I].
            let written = event.get("cause").and_then(|c| written_variant(c, &self.chosen_paths(wf.trigger())));
            let v = match (event.get("productVariant"), event.get("variantId").and_then(Value::as_str).map(str::to_string).or(written)) {
                (Some(v), _) => v.clone(),
                (None, Some(id)) => crate::tasks::load::resource(store, wf, "productVariant", "ProductVariant", &id)?,
                _ => Value::Null,
            };
            if let Value::Object(m) = &mut env {
                m.insert("productVariant".into(), v);
            }
        }
        Ok(env)
    }
}

/// Workflow error occurred: the env is the event's seven keys (the catalogue's return fields, all String!), named as
/// Flow's docs name them [doc]; the step input their snake-case names [I, as the other triggers' params].
struct WorkflowError;

const WORKFLOW_ERROR_KEYS: [(&str, &str); 7] = [
    ("workflowId", "workflow_id"),
    ("workflowRunId", "workflow_run_id"),
    ("workflowName", "workflow_name"),
    ("shopDomain", "shop_domain"),
    ("workflowRunUrl", "workflow_run_url"),
    ("workflowUrl", "workflow_url"),
    ("workflowVersion", "workflow_version"),
];

impl Handler for WorkflowError {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_roots(&self) -> Vec<&'static str> {
        WORKFLOW_ERROR_KEYS.iter().map(|(k, _)| *k).collect()
    }
    fn open(&self, event: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Value> {
        let env: Map<String, Value> = WORKFLOW_ERROR_KEYS.iter().filter_map(|(k, _)| event.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        Ok(Value::Object(env))
    }
    fn trigger_input(&self, event: &Value) -> Value {
        // The event's params, no shop_domain [V wave 6, runs/trig-workflow_error_threshold_reached: the six workflow
        // keys]; the domain stays in the output (shopDomain).
        let m: Map<String, Value> = WORKFLOW_ERROR_KEYS.iter().filter(|(_, s)| *s != "shop_domain").filter_map(|(k, s)| event.get(*k).map(|v| (s.to_string(), v.clone()))).collect();
        if m.is_empty() {
            Value::Null
        } else {
            Value::Object(m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(fields: &str) -> Step {
        let wf = crate::parse::parse_text(&json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [{ "step_id": "1", "task_id": "shopify::admin::product_changed", "task_type": "TRIGGER", "config_field_values": [{ "config_field_id": "trigger_fields", "value": fields }] }], "links": [] } }).to_string()).unwrap();
        wf.trigger().clone()
    }

    #[test]
    fn fires_only_on_a_chosen_field() {
        let h = crate::tasks::registry().get("shopify::admin::product_changed").unwrap();
        let v = json!({ "product": { "id": "gid://shopify/Product/1", "status": "ACTIVE" } });
        assert!(h.fires(&step(r#"["product.status"]"#), "productUpdate", &v));
        assert!(h.fires(&step(r#"["product.title","product.status"]"#), "productUpdate", &v));
        assert!(!h.fires(&step(r#"["status"]"#), "productUpdate", &v));
        assert!(!h.fires(&step(r#"["order.status"]"#), "productUpdate", &v));
        assert!(!h.fires(&step(r#"["product.title"]"#), "productUpdate", &v));
        assert!(!h.fires(&step("[]"), "productUpdate", &v));
        let pv = json!({ "product": { "id": "gid://shopify/Product/1", "variants": [] } });
        assert!(h.fires(&step(r#"["product.variants.price"]"#), "productUpdate", &pv));
        let fo = crate::tasks::registry().get("shopify::admin::fulfillment_order_changed").unwrap();
        assert!(fo.fires(&step(r#"["fulfillmentOrder.status"]"#), "fulfillmentOrderHold", &json!({ "id": "x" })));
        assert!(!fo.fires(&step(r#"["fulfillmentOrder.fulfillAt"]"#), "fulfillmentOrderHold", &json!({ "id": "x" })));
    }

    #[test]
    fn changes_compare_values_before_and_after() {
        let h = crate::tasks::registry().get("shopify::admin::product_changed").unwrap();
        let s = step(r#"["product.status","product.title"]"#);
        let cause = |b: Value, a: Value| json!({ "mutation": "productUpdate", "variables": { "product": { "id": "p", "status": "ARCHIVED" } }, "before": b, "after": a });
        let same = cause(json!({ "status": "ARCHIVED", "title": "T" }), json!({ "status": "ARCHIVED", "title": "T" }));
        assert_eq!(h.changes(&s, &same), Some(vec![]));
        let moved = cause(json!({ "status": "DRAFT", "title": "T" }), json!({ "status": "ARCHIVED", "title": "T" }));
        assert_eq!(h.changes(&s, &moved), Some(vec!["status".to_string()]));
        let input = h.trigger_input(&json!({ "id": "gid://shopify/Product/1", "fieldsChanged": ["status"] }));
        assert_eq!(input["fields_changed"]["updated"], json!(["product[id: 'gid://shopify/Product/1'].status"]));
        assert_eq!(input["product_id"], json!("gid://shopify/Product/1"));
        assert!(h.trigger_input(&json!({ "id": "gid://shopify/Product/1" })).is_null());
    }
}
