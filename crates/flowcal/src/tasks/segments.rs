//! Look up customer in segment (`shopify::flow::look_up_customer_segment_membership`, v1): Admin
//! `customerSegmentMembership(customerId, segmentIds)` through `Store::query` (lsf answers it itself; the fixture
//! store evaluates the segment's query, segment.rs). The result goes to the environment as `lookUpCustomerInSegment`
//! (the lower camel of the catalogue's label "Look Up Customer In Segment"; the store's save refuses
//! `lookupCustomerInSegment`) [V wave 6, runs/seg.stepruns.json]: the
//! SegmentMembership `{ segmentId, isMember }` (the catalogue's return type SegmentMembership! [V tasks.json
//! 2026-11-22]; its fields from lsf's schema). A blank customer_id takes the trigger's customer [I: the field is
//! optional and the page says the action follows a trigger that provides a customer].

use super::{liquid, render_fields, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::flow::look_up_customer_segment_membership", LookUp);
}

struct LookUp;

impl LookUp {
    fn input(&self, step: &Step, env: &Value) -> Result<Value> {
        let mut i = render_fields(step, env, &[F::Text("customer_id"), F::Text("segment_id")])?;
        let blank = |v: &Value| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        if blank(&i["customer_id"]) {
            i["customer_id"] = liquid(Some(&json!("{{ customer.id }}")), env).unwrap_or(Value::Null);
        }
        Ok(i)
    }
}

impl Handler for LookUp {
    fn kind(&self) -> Kind {
        Kind::GetData
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("lookUpCustomerInSegment")
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let input = self.input(step, env)?;
        let (cid, sid) = (crate::js_string(&input["customer_id"]), crate::js_string(&input["segment_id"]));
        if cid.trim().is_empty() || cid == "null" {
            return error("Look up customer in segment: no customer (customer_id is blank and the trigger gives none)");
        }
        let q = "query($c: ID!, $s: [ID!]!) { customerSegmentMembership(customerId: $c, segmentIds: $s) { memberships { segmentId isMember } } }";
        let d = store.query(q, &json!({ "c": cid, "s": [sid] }))?;
        let m = d.pointer("/customerSegmentMembership/memberships/0").cloned().unwrap_or(Value::Null);
        if m.is_null() {
            return error(format!("Look up customer in segment: no membership answer for segment {sid}"));
        }
        Ok(Out { input, output: json!({ "isMember": m["isMember"], "segmentId": m["segmentId"] }), ..Out::default() })
    }
}
