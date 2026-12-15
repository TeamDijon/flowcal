//! Count and Sum: Flow actions [doc help.shopify.com/en/manual/shopify-flow/reference/actions/count, .../sum] that the
//! catalogue lists since wave 2's refresh (205 tasks): `shopify::flow::count` (`listpath`, Int!) and
//! `shopify::flow::sum` (`numberpath`, Float!) [V tasks.json, crisp-goose-973v 2026-11-22].
//!
//! - Count: the number of items of the list at `listpath` -> `count` (the page's variable "Count"; a second use is
//!   "Count1", not modelled).
//! - Sum: the total of the numbers at `numberpath`, a path that may go through lists (`order.lineItems.quantity`: every
//!   line's quantity) -> `sum`, a float (the page: "13.0"; `{{ sum | floor }}`). A value that is not a number (a
//!   numeric text, a MoneyV2 `{ amount }` counts) fails the step [I].
//! - Both: step input `{ list }`, the values resolved; Sum's trace output a whole number when it is one, its env value
//!   a float [V wave 6, runs/agg.stepruns.json].

use super::{Handler, Kind, Out, Registry};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::flow::count", Aggregate { sum: false });
    r.add("shopify::flow::sum", Aggregate { sum: true });
}

struct Aggregate {
    sum: bool,
}

/// The values at a dotted path, mapping through every list on the way.
fn values(v: &Value, path: &[&str], out: &mut Vec<Value>) {
    match (v, path.split_first()) {
        (Value::Array(items), _) => items.iter().for_each(|x| values(x, path, out)),
        (_, None) => out.push(v.clone()),
        (Value::Object(o), Some((k, rest))) => {
            if let Some(x) = o.get(*k) {
                // A connection's nodes are its items.
                let x = x.get("nodes").filter(|_| x.is_object()).unwrap_or(x);
                values(x, rest, out);
            }
        }
        _ => {}
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Object(o) => o.get("amount").and_then(num),
        _ => None,
    }
}

impl Aggregate {
    /// The step input `{ list }` (the resolved values), the trace output and the env value: Count's number; Sum's
    /// total, a whole number in the trace (50) and a float in the env, which Liquid prints "50.0" [V wave 6,
    /// runs/agg.stepruns.json: Count input {"list": [{"totalInventory":0},{"totalInventory":0},{"totalInventory":50}]},
    /// output 3; Sum input {"list": [0,0,50]}, output 50; `{{ sum }}` "50.0", `{{ sum | floor }}` "50"].
    fn compute(&self, step: &Step, env: &Value) -> Result<(Value, Value, Value)> {
        let key = if self.sum { "numberpath" } else { "listpath" };
        let path = step.field(key).map(crate::js_string).unwrap_or_default();
        if path.trim().is_empty() {
            return error(format!("{}: no list", if self.sum { "Sum" } else { "Count" }));
        }
        let parts: Vec<&str> = path.split('.').collect();
        if !self.sum {
            let v = crate::condition::resolve(env, &path);
            let v = v.get("nodes").cloned().filter(|_| v.is_object()).unwrap_or(v);
            let list = match v {
                Value::Array(a) => a,
                // A missing list counts 0 [I]; a path through a list (`getProductData.variants`), whose count on Flow
                // is not seen (stress 11-23 l5 L3: the store's answer [I]), is not covered rather than 0.
                Value::Null => {
                    let mut found = vec![];
                    values(env, &parts, &mut found);
                    if found.iter().any(|x| !x.is_null()) {
                        return crate::not_covered(format!("Count of {path}: a path through a list"));
                    }
                    vec![]
                }
                _ => {
                    let mut found = vec![];
                    values(env, &parts, &mut found);
                    found
                }
            };
            let n = json!(list.len());
            return Ok((json!({ "list": list }), n.clone(), n));
        }
        let mut found = vec![];
        values(env, &parts, &mut found);
        let mut total = 0.0;
        for x in found.iter().filter(|x| !x.is_null()) {
            total += num(x).ok_or_else(|| crate::FlowError::Error(format!("Sum: {} is not a number", crate::js_string(x))))?;
        }
        let float = serde_json::Number::from_f64(total).map_or(Value::Null, Value::Number);
        let shown = if total.fract() == 0.0 && total.abs() < 9e15 { json!(total as i64) } else { float.clone() };
        Ok((json!({ "list": found }), shown, float))
    }
}

impl Handler for Aggregate {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn output_key(&self) -> Option<&'static str> {
        Some(if self.sum { "sum" } else { "count" })
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let (input, output, value) = self.compute(step, env)?;
        Ok(Some(Out { input, output, env: Some(value), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        Ok(self.render(step, env)?.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_and_sum_through_lists() {
        let env = json!({ "order": { "lineItems": [{ "quantity": 2, "price": { "amount": "1.5" } }, { "quantity": 3, "price": { "amount": "2" } }] }, "getOrderData": [{ "id": 1 }, { "id": 2 }] });
        let wf = |task: &str, path: &str| crate::parse::parse_text(&json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [
            { "step_id": "1", "task_id": "shopify::flow::scheduled_time", "task_type": "TRIGGER", "config_field_values": [] },
            { "step_id": "2", "task_id": task, "task_type": "ACTION", "config_field_values": [{ "config_field_id": if task.ends_with("sum") { "numberpath" } else { "listpath" }, "value": path }] }],
            "links": [{ "from_step_id": "1", "from_port_id": "output", "to_step_id": "2", "to_port_id": "input" }] } }).to_string()).unwrap();
        let out = |task: &str, path: &str, sum: bool| { let w = wf(task, path); Aggregate { sum }.compute(&w.steps[1], &env).unwrap().2 };
        assert_eq!(out("shopify::flow::count", "getOrderData", false), json!(2));
        assert_eq!(out("shopify::flow::count", "order.lineItems", false), json!(2));
        assert_eq!(out("shopify::flow::sum", "order.lineItems.quantity", true), json!(5.0));
        assert_eq!(out("shopify::flow::sum", "order.lineItems.price", true), json!(3.5));
        let w = wf("shopify::flow::sum", "order.lineItems.quantity");
        let (input, shown, _) = Aggregate { sum: true }.compute(&w.steps[1], &env).unwrap();
        assert_eq!((input, shown), (json!({ "list": [2, 3] }), json!(5)));
    }
}
