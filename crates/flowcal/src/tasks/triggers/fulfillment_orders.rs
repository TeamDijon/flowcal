//! Fulfillment order triggers (wave 5). Env keys: the catalogue's return fields in lower camel (`Fulfillment Order`
//! -> `fulfillmentOrder`, `Fulfillment Order Merchant Request` -> `fulfillmentOrderMerchantRequest`) [V tasks.json
//! 2026-11-22]. `caused_by`: the Admin mutations (2026-10) whose payload names the fulfillment order under the key
//! the scenario reads [doc: shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name>]: fulfillmentOrderHold,
//! ReleaseHold, Accept/RejectFulfillmentRequest, Submit/Accept/RejectCancellationRequest answer `fulfillmentOrder`;
//! SubmitFulfillmentRequest answers `submittedFulfillmentOrder`. fulfillmentOrderLineItemsPreparedForPickup answers
//! only userErrors, and no public mutation marks a local delivery prepared, a fulfillment order ready to fulfill or a
//! fulfillment service's failure: those are fired directly (`{ trigger, id }`) or on an event carrying the resource.
//! Scalars beside the resource (`reason`, `reasonNotes`, `message`) come from the event; by id the hold's reason is
//! read from the fulfillment order's last hold, a request's message is null [I]. Rows:
//! notes/fidelity/wave5-fulfillment-orders.md.

use crate::parse::Workflow;
use crate::store::Store;
use crate::tasks::triggers_orders::{How, Rel};
use crate::tasks::{load, Handler, Kind, Registry};
use crate::Result;
use serde_json::{json, Map, Value};

const FO: &str = "fulfillmentOrder";
const FO_TYPE: &str = "FulfillmentOrder";

/// One fulfillment order, fired on the payload key `fire`, with `related` beside it.
const fn fo(fire: &'static str, caused_by: &'static [&'static str], related: &'static [(&'static str, &'static str, How)]) -> Rel {
    Rel { root: FO, gql_type: FO_TYPE, fire, caused_by, related }
}

/// The merchant request just submitted: the last of the fulfillment order's `merchantRequests` [I].
const REQUEST: &[(&str, &str, How)] = &[("fulfillmentOrderMerchantRequest", "merchantRequests", How::Last)];

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::fulfillment_order_ready_to_fulfill", fo(FO, &[], &[]));
    r.add("shopify::admin::fulfillment_order_placed_on_hold", Held);
    r.add("shopify::admin::fulfillment_order_hold_released", fo(FO, &["fulfillmentOrderReleaseHold"], &[]));
    r.add("shopify::admin::fulfillment_order_fulfillment_request_submitted", fo("submittedFulfillmentOrder", &["fulfillmentOrderSubmitFulfillmentRequest"], REQUEST));
    r.add("shopify::admin::fulfillment_order_fulfillment_request_accepted", fo(FO, &["fulfillmentOrderAcceptFulfillmentRequest"], &[("message", "", How::Null)]));
    r.add("shopify::admin::fulfillment_order_fulfillment_request_rejected", fo(FO, &["fulfillmentOrderRejectFulfillmentRequest"], &[]));
    r.add("shopify::admin::fulfillment_order_fulfillment_cancellation_request_submitted", fo(FO, &["fulfillmentOrderSubmitCancellationRequest"], REQUEST));
    r.add("shopify::admin::fulfillment_order_fulfillment_cancellation_request_accepted", fo(FO, &["fulfillmentOrderAcceptCancellationRequest"], &[]));
    r.add("shopify::admin::fulfillment_order_fulfillment_cancellation_request_rejected", fo(FO, &["fulfillmentOrderRejectCancellationRequest"], &[]));
    r.add("shopify::admin::fulfillment_order_fulfillment_service_failed_to_complete", fo(FO, &[], &[]));
    r.add("shopify::admin::fulfillment_order_line_items_prepared_for_local_delivery", fo(FO, &[], &[]));
    r.add("shopify::admin::fulfillment_order_line_items_prepared_for_pickup", fo(FO, &[], &[]));
}

/// Fulfillment order placed on hold: env `fulfillmentOrder`, `reason` (String!), `reasonNotes` (String) [V
/// tasks.json]; caused by fulfillmentOrderHold (payload `fulfillmentOrder` [doc]). By id, the reason and notes are
/// the fulfillment order's last hold's (`fulfillmentHolds { reason reasonNotes }` [doc: FulfillmentHold]) [I].
struct Held;

impl Handler for Held {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        &["fulfillmentOrderHold"]
    }
    fn env_key(&self) -> Option<&'static str> {
        Some(FO)
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec![FO, "reason", "reasonNotes", "shop"]
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let mut env = Map::new();
        if let Some(f) = event.get(FO) {
            env.insert(FO.into(), f.clone());
        } else if let Some(id) = event.get("id").and_then(Value::as_str) {
            env.insert(FO.into(), load::resource(store, wf, FO, FO_TYPE, id)?);
            let holds = store.query("query($id: ID!) { r: fulfillmentOrder(id: $id) { fulfillmentHolds { reason reasonNotes } } }", &json!({ "id": id })).ok();
            let last = holds.as_ref().and_then(|d| d.pointer("/r/fulfillmentHolds")).and_then(Value::as_array).and_then(|a| a.last()).cloned().unwrap_or(Value::Null);
            env.insert("reason".into(), last.get("reason").cloned().unwrap_or(Value::Null));
            env.insert("reasonNotes".into(), last.get("reasonNotes").cloned().unwrap_or(Value::Null));
        }
        for k in ["reason", "reasonNotes", "shop"] {
            if let Some(v) = event.get(k) {
                env.insert(k.into(), v.clone());
            }
        }
        Ok(Value::Object(env))
    }
}
