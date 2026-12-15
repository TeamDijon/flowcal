//! Order and fulfillment triggers (wave 1b). Env keys are the catalogue's return fields in lower camel
//! (`Order Transaction` -> `orderTransaction`) [V tasks.json 2026-11-22]; what each holds and what fires it is
//! Shopify's Flow trigger reference [doc: help.shopify.com/en/manual/shopify-flow/reference/triggers/<name>] and the
//! Admin API reference of the mutation (2026-10) [doc]; rows in notes/fidelity/orders.md.
//!
//! A trigger with one resource is a [`Trigger`] entry. A trigger with several (refund_created: `refund` and `order`)
//! is a [`Rel`]: one root resource loaded by id, the others reached from it by a field path in the same query
//! (`refund.order`), each with the fields the workflow reads of its own env key. A trigger whose causing mutation
//! does not answer the resource under the trigger's key (orderCancel answers a job) has no `caused_by`: a scenario
//! fires it with `{ at, trigger, id }`.

use crate::graphql::Field;
use crate::parse::Workflow;
use crate::store::Store;
use crate::tasks::load::{read_tree, selection, unwrap_connections};
use crate::tasks::{Handler, Kind, Registry, Trigger};
use crate::{error, Result};
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) {
    // One resource.
    r.add("shopify::admin::order_paid", Trigger { env_key: "order", gql_type: "Order", caused_by: &["orderMarkAsPaid"], extra: &["shop"] });
    r.add("shopify::admin::fulfillment_order_cancelled", Rel::one("fulfillmentOrder", "FulfillmentOrder", &["fulfillmentOrderCancel"]));
    r.add("shopify::admin::fulfillment_order_rescheduled", Rel::one("fulfillmentOrder", "FulfillmentOrder", &["fulfillmentOrderReschedule"]));
    r.add("shopify::admin::fulfillment_order_merged", Rel::one("fulfillmentOrder", "FulfillmentOrder", &[]));
    // Several: the root and the paths to the others.
    r.add("shopify::admin::order_cancelled", Rel { root: "order", gql_type: "Order", fire: "order", caused_by: &[], related: &[("number", "number", How::Scalar)] });
    // Order fulfilled: "when fulfillment of one or more line items in a fulfillment order is successful", possibly
    // several times for one order [doc triggers/order-fulfilled]: fired on each fulfillmentCreate's fulfillment.
    r.add("shopify::admin::order_fulfilled", Rel { root: "fulfillment", gql_type: "Fulfillment", fire: "fulfillment", caused_by: &["fulfillmentCreate"], related: &[("order", "order", How::Obj), ("allLineItemsShippable", "order.lineItems", How::AllShippable)] });
    r.add("shopify::admin::refund_created", Rel { root: "refund", gql_type: "Refund", fire: "refund", caused_by: &["refundCreate"], related: &[("order", "order", How::Obj)] });
    r.add("shopify::admin::order_transaction_created", Rel { root: "order", gql_type: "Order", fire: "order", caused_by: &["orderMarkAsPaid", "orderCreateManualPayment"], related: &[("orderTransaction", "transactions", How::Last)] });
    r.add("shopify::admin::tender_transaction_created", Rel { root: "order", gql_type: "Order", fire: "order", caused_by: &["orderMarkAsPaid", "orderCreateManualPayment"], related: &[("tenderTransaction", "tenderTransactions", How::Tender)] });
    r.add("shopify::admin::fulfillment_created", Rel { root: "fulfillment", gql_type: "Fulfillment", fire: "fulfillment", caused_by: &["fulfillmentCreate"], related: &[("order", "order", How::Obj), ("location", "location", How::Obj)] });
    r.add("shopify::admin::fulfillment_event_created", Rel { root: "fulfillment", gql_type: "Fulfillment", fire: "fulfillment", caused_by: &[], related: &[("fulfillmentEvent", "events", How::Last), ("order", "order", How::Obj)] });
    r.add("shopify::admin::fulfillment_order_moved", Rel { root: "fulfillmentOrder", gql_type: "FulfillmentOrder", fire: "movedFulfillmentOrder", caused_by: &["fulfillmentOrderMove"], related: &[("originalFulfillmentOrder", "", How::Same), ("destinationLocation", "assignedLocation.location", How::Obj)] });
    r.add("shopify::admin::fulfillment_order_split", Rel { root: "originalFulfillmentOrder", gql_type: "FulfillmentOrder", fire: "originalFulfillmentOrder", caused_by: &[], related: &[("remainingFulfillmentOrder", "", How::Same), ("replacementFulfillmentOrder", "", How::Null)] });
    // The resource is gone: the env is its id.
    r.add("shopify::admin::order_deleted", Deleted { id_key: "orderId", legacy_key: "orderLegacyResourceId" });
    // Wave 5: env `order` and `orderRiskLevel` (String!) [V tasks.json]. orderRiskAssessmentCreate answers
    // `orderRiskAssessment`, not the order [doc]: fired directly (`{ trigger, id }` with the order's id, or an event
    // carrying the order); the level comes from the event, else from the order's assessments ([`RiskAnalyzed`]).
    // No cause: "only Shopify's own assessments invoke it" [doc triggers/order-risk-analyzed], so an app's
    // orderRiskAssessmentCreate does not.
    r.add("shopify::admin::order_risk_analyzed", RiskAnalyzed(Trigger { env_key: "order", gql_type: "Order", caused_by: &[], extra: &["shop", "orderRiskLevel"] }));
}

/// Order risk analyzed: a [`Trigger`] whose `orderRiskLevel`, when the event does not give it (fired by id), is the
/// highest `riskLevel` of the order's `risk.assessments` (HIGH > MEDIUM > LOW > NONE), null when it has none [I: the
/// rule is Flowcal's; the trigger page names no values, the store's run carried HIGH, wave 6
/// trig-order_risk_analyzed.stepruns.json; probe P16]. A level the event gives wins.
pub struct RiskAnalyzed(pub Trigger);

impl Handler for RiskAnalyzed {
    fn kind(&self) -> Kind {
        self.0.kind()
    }
    fn caused_by(&self) -> &[&'static str] {
        self.0.caused_by()
    }
    fn env_key(&self) -> Option<&'static str> {
        self.0.env_key()
    }
    fn env_roots(&self) -> Vec<&'static str> {
        self.0.env_roots()
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let mut env = self.0.open(event, store, wf)?;
        if event.get("orderRiskLevel").is_some_and(|v| !v.is_null()) {
            return Ok(env);
        }
        let id = env.get("order").and_then(|o| o.get("id")).or_else(|| event.get("id")).and_then(Value::as_str).map(str::to_string);
        let Some(id) = id else { return Ok(env) };
        let q = "query($id: ID!) { r: order(id: $id) { risk { assessments { riskLevel } } } }";
        let levels = store.query(q, &json!({ "id": id })).ok().map(|d| unwrap_connections(d["r"]["risk"]["assessments"].clone()));
        let rank = |l: &str| ["NONE", "LOW", "MEDIUM", "HIGH"].iter().position(|x| *x == l);
        let top = levels.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|a| a.get("riskLevel").and_then(Value::as_str)).filter(|l| rank(l).is_some()).max_by_key(|l| rank(l)).map(str::to_string);
        if let (Some(top), Value::Object(m)) = (top, &mut env) {
            m.insert("orderRiskLevel".into(), json!(top));
        }
        Ok(env)
    }
}

/// How a related env value is reached from the root.
#[derive(Clone, Copy)]
pub enum How {
    /// An object field (`refund.order`).
    Obj,
    /// The last item of a list or connection (`order.transactions`: the transaction just created [I]).
    Last,
    /// A scalar field of the root (`order.number`).
    Scalar,
    /// The root itself under another key (a full move answers the original fulfillment order as the moved one [doc]).
    Same,
    /// True when every line item of the list at the path requires shipping [I].
    AllShippable,
    /// The latest tender transaction of the root order, from the shop's `tenderTransactions` list [I].
    Tender,
    /// Not known from one id: null [I].
    Null,
}

/// A trigger on several resources: the root (`root`, `gql_type`), the key of the causing mutation's answer that
/// names the root (`fire`), and the related env keys with their path from the root.
pub struct Rel {
    pub root: &'static str,
    pub gql_type: &'static str,
    pub fire: &'static str,
    pub caused_by: &'static [&'static str],
    pub related: &'static [(&'static str, &'static str, How)],
}

impl Rel {
    const fn one(root: &'static str, gql_type: &'static str, caused_by: &'static [&'static str]) -> Rel {
        Rel { root, gql_type, fire: root, caused_by, related: &[] }
    }
}

fn field(name: &str) -> Field {
    Field { name: name.to_string(), alias: name.to_string(), args: Map::new(), sub: None }
}

/// `sub` merged into `tree` under `path` (each segment created when missing).
fn graft(tree: &mut Vec<Field>, path: &[&str], sub: &[Field]) {
    let Some((head, rest)) = path.split_first() else {
        for f in sub {
            match tree.iter_mut().find(|t| t.name == f.name) {
                Some(t) => {
                    if let Some(s) = &f.sub {
                        graft(t.sub.get_or_insert_with(Vec::new), &[], s);
                    }
                }
                None => tree.push(f.clone()),
            }
        }
        return;
    };
    let i = match tree.iter().position(|f| f.name == *head) {
        Some(i) => i,
        None => {
            tree.push(field(head));
            tree.len() - 1
        }
    };
    let node = &mut tree[i];
    if rest.is_empty() && sub.is_empty() {
        return;
    }
    graft(node.sub.get_or_insert_with(Vec::new), rest, sub);
}

/// The workflow's read tree of `key`, with `id` first (every object env value carries its id).
fn tree_with_id(wf: &Workflow, key: &str) -> Vec<Field> {
    let mut t = read_tree(wf, key);
    if !t.iter().any(|f| f.name == "id") {
        t.insert(0, field("id"));
    }
    t
}

/// `v` cut down to the fields of `tree` (lists item by item).
fn project(v: &Value, tree: &[Field]) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(|x| project(x, tree)).collect()),
        Value::Object(o) => {
            let mut out = Map::new();
            for f in tree {
                if let Some(x) = o.get(&f.name) {
                    out.insert(f.name.clone(), match &f.sub {
                        Some(s) => project(x, s),
                        None => x.clone(),
                    });
                }
            }
            Value::Object(out)
        }
        x => x.clone(),
    }
}

fn at_path<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(v, |acc, k| acc.get(k).unwrap_or(&Value::Null))
}

fn segs(path: &str) -> Vec<&str> {
    path.split('.').filter(|s| !s.is_empty()).collect()
}

impl Rel {
    fn load(&self, store: &mut dyn Store, wf: &Workflow, id: &str) -> Result<Map<String, Value>> {
        let root_tree = tree_with_id(wf, self.root);
        let mut q_tree = root_tree.clone();
        for (key, path, how) in self.related {
            let p = segs(path);
            match how {
                How::Obj | How::Last | How::Same => graft(&mut q_tree, &p, &tree_with_id(wf, key)),
                How::Scalar => graft(&mut q_tree, &p, &[]),
                How::AllShippable => graft(&mut q_tree, &p, &[field("requiresShipping")]),
                How::Tender | How::Null => {}
            }
        }
        let mut name = self.gql_type.to_string();
        name[..1].make_ascii_lowercase();
        let q = format!("query($id: ID!) {{ r: {name}(id: $id) {{ {} }} }}", selection(&q_tree));
        let d = store.query(&q, &json!({ "id": id }))?;
        let raw = match d.get("r") {
            Some(r) if !r.is_null() => crate::tasks::load::typed(unwrap_connections(r.clone()), self.gql_type),
            _ => return error(format!("no {} {id}", self.gql_type)),
        };
        let mut env = Map::new();
        env.insert(self.root.into(), project(&raw, &root_tree));
        for (key, path, how) in self.related {
            let p = segs(path);
            let v = match how {
                How::Obj => project(at_path(&raw, &p), &tree_with_id(wf, key)),
                How::Same => project(&raw, &tree_with_id(wf, key)),
                How::Last => at_path(&raw, &p).as_array().and_then(|a| a.last()).map_or(Value::Null, |x| project(x, &tree_with_id(wf, key))),
                How::Scalar => at_path(&raw, &p).clone(),
                How::AllShippable => {
                    let items = at_path(&raw, &p).as_array().cloned().unwrap_or_default();
                    json!(items.iter().all(|i| i.get("requiresShipping") == Some(&json!(true))))
                }
                How::Tender => tender(store, wf, key, path, id)?,
                How::Null => Value::Null,
            };
            env.insert((*key).into(), v);
        }
        Ok(env)
    }
}

/// The last tender transaction whose order is `order_id`, with the fields the workflow reads of `key`.
fn tender(store: &mut dyn Store, wf: &Workflow, key: &str, list: &str, order_id: &str) -> Result<Value> {
    let tree = tree_with_id(wf, key);
    let mut q_tree = tree.clone();
    graft(&mut q_tree, &["order"], &[field("id")]);
    let q = format!("query {{ r: {list}(first: 250) {{ nodes {{ {} }} }} }}", selection(&q_tree));
    let d = unwrap_connections(store.query(&q, &json!({}))?);
    let hit = d.get("r").and_then(Value::as_array).and_then(|a| a.iter().rev().find(|t| at_path(t, &["order", "id"]).as_str() == Some(order_id)).cloned());
    Ok(hit.map_or(Value::Null, |t| project(&t, &tree)))
}

impl Handler for Rel {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        self.caused_by
    }
    fn env_key(&self) -> Option<&'static str> {
        Some(self.fire)
    }
    fn env_roots(&self) -> Vec<&'static str> {
        std::iter::once(self.root).chain(self.related.iter().map(|(k, _, _)| *k)).chain(["shop"]).collect()
    }
    /// The event carries the root resource (a run's event file): its env keys taken as given. It carries an id: the
    /// root and the related values loaded from the store in one query.
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        if let Some(root) = event.get(self.root) {
            let mut env: Map<String, Value> = self.env_roots().into_iter().filter_map(|k| event.get(k).map(|v| (k.to_string(), v.clone()))).collect();
            // The related keys the event does not carry, from the root it carries (order_fulfilled's `order` from
            // `fulfillment.order`), then every resource completed from the store (l8-templates N1).
            for (key, path, how) in self.related {
                if env.get(*key).is_some_and(|v| !v.is_null()) {
                    continue;
                }
                let p = segs(path);
                let v = match how {
                    How::Obj | How::Scalar => at_path(root, &p).clone(),
                    How::Same => root.clone(),
                    How::Last => at_path(root, &p).as_array().and_then(|a| a.last()).cloned().unwrap_or(Value::Null),
                    How::AllShippable | How::Tender | How::Null => continue,
                };
                if !v.is_null() {
                    env.insert((*key).into(), v);
                }
            }
            for k in std::iter::once(self.root).chain(self.related.iter().map(|(k, _, _)| *k)) {
                if let Some(v) = env.get_mut(k).filter(|v| v.is_object()) {
                    crate::tasks::load::complete(store, v, &tree_with_id(wf, k));
                }
            }
            return Ok(Value::Object(env));
        }
        match event.get("id").and_then(Value::as_str) {
            Some(id) => Ok(Value::Object(self.load(store, wf, id)?)),
            None => Ok(json!({})),
        }
    }
}

/// A deletion trigger: the env is the deleted resource's id and its legacy (numeric) id.
pub struct Deleted {
    pub id_key: &'static str,
    pub legacy_key: &'static str,
}

impl Handler for Deleted {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec![self.id_key, self.legacy_key, "shop"]
    }
    fn open(&self, event: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Value> {
        let id = event.get(self.id_key).or_else(|| event.get("id")).cloned().unwrap_or(Value::Null);
        let legacy = event.get(self.legacy_key).cloned().unwrap_or_else(|| {
            id.as_str().and_then(|s| s.rsplit('/').next()).and_then(|n| n.parse::<u64>().ok()).map_or(Value::Null, |n| json!(n))
        });
        Ok(json!({ self.id_key: id, self.legacy_key: legacy }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_paths_graft_into_one_selection() {
        let mut t = vec![field("id"), field("note")];
        graft(&mut t, &["order"], &[field("id"), field("name")]);
        graft(&mut t, &["order", "lineItems"], &[field("requiresShipping")]);
        graft(&mut t, &["number"], &[]);
        assert_eq!(selection(&t), "id note order { id name lineItems(first: 250) { nodes { requiresShipping } } } number");
    }

    #[test]
    fn a_deleted_order_gives_its_ids() {
        let d = Deleted { id_key: "orderId", legacy_key: "orderLegacyResourceId" };
        let wf = crate::parse::parse_text(&json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [{ "step_id": "1", "task_id": "shopify::admin::order_deleted", "task_type": "TRIGGER", "config_field_values": [] }], "links": [] } }).to_string()).unwrap();
        let mut s = crate::store::FixtureStore::new(&json!({}), None).unwrap();
        assert_eq!(d.open(&json!({ "id": "gid://shopify/Order/42" }), &mut s, &wf).unwrap(), json!({ "orderId": "gid://shopify/Order/42", "orderLegacyResourceId": 42 }));
    }
}
