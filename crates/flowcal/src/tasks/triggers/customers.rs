//! Customer triggers. customer_created: env `customer` (the catalogue's return field Customer!), caused by
//! customerCreate; its step input `{ customer_id }` and output (env plus customerId, shopDomain, shop) are built by the
//! engine from the catalogue's return fields [V wave 2] (engine::trigger_trace).
//!
//! Wave 5 (firm-daisy-cm8g): env keys are the catalogue's return fields in lower camel [V tasks.json 2026-11-22];
//! what fires each is Flow's trigger reference [doc: help.shopify.com/en/manual/shopify-flow/reference/triggers] and
//! the Admin API reference of the mutation (2026-10) [doc]. A mutation whose answer does not name the resource under
//! the env key (customerDelete answers `deletedCustomerId`, customerPaymentMethodRevoke
//! `revokedCustomerPaymentMethodId`) cannot cause the trigger in a scenario: fired directly (`{ trigger, id }`, an
//! event). Rows: notes/fidelity/wave5-customers.md.

use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::tasks::triggers_orders::{How, Rel};
use crate::tasks::triggers_resources::Deleted;
use crate::tasks::{load, Handler, Kind, Registry, Trigger};
use crate::{not_covered, Result};
use serde_json::{Map, Value};

pub fn register(r: &mut Registry) {
    let t = |env_key, gql_type, caused_by, extra| Trigger { env_key, gql_type, caused_by, extra };
    r.add("shopify::admin::customer_created", Trigger { env_key: "customer", gql_type: "Customer", caused_by: &["customerCreate"], extra: &["shop"] });

    // Abandonment and its customer: the root loaded by the abandonment's id (the Admin's `abandonment(id:)`), the
    // customer reached from it; or both carried by the event. No Admin mutation creates an abandonment: fired directly.
    let abandonment = || Rel { root: "abandonment", gql_type: "Abandonment", fire: "abandonment", caused_by: &[], related: &[("customer", "customer", How::Obj)] };
    r.add("shopify::admin::abandoned_checkout", abandonment());
    r.add("shopify::admin::customer_visit", abandonment());

    // The customer is gone: its id and legacy id (resources.rs's deletion shape). customerDelete answers
    // `deletedCustomerId`, not a customer: fired directly with the deleted id.
    r.add("shopify::admin::customer_deleted", Deleted { id_key: "customerId", legacy_key: "customerLegacyResourceId" });
    // Account state changes come from the customer's own account activation or the admin's disable: no Admin
    // mutation of 2026-10 sets the state [doc]: fired directly.
    r.add("shopify::admin::customer_disabled", t("customer", "Customer", &[], &["shop"]));
    r.add("shopify::admin::customer_enabled", t("customer", "Customer", &[], &["shop"]));
    r.add("shopify::admin::customer_joined_segment", SegmentChange);
    r.add("shopify::admin::customer_left_segment", SegmentChange);
    // customerEmailMarketingConsentUpdate (the only Admin mutation that changes an existing customer's email consent
    // [doc]) answers the customer; it fires only when the new marketingState is SUBSCRIBED.
    r.add(
        "shopify::admin::customer_subscribed_email",
        When {
            inner: Trigger { env_key: "customer", gql_type: "Customer", caused_by: &["customerEmailMarketingConsentUpdate"], extra: &["shop", "apiClientId", "subscriberType", "emailSubscriptionMethod"] },
            test: |_step, _mutation, vars| vars.pointer("/input/emailMarketingConsent/marketingState").and_then(Value::as_str) == Some("SUBSCRIBED"),
        },
    );
    // customerPaymentMethodRevoke answers `revokedCustomerPaymentMethodId`: fired directly.
    r.add("shopify::admin::customer_payment_method_revoke", t("customerPaymentMethod", "CustomerPaymentMethod", &[], &["shop"]));
    r.add(
        "shopify::admin::customer_payment_method_update",
        t("customerPaymentMethod", "CustomerPaymentMethod", &["customerPaymentMethodCreditCardUpdate", "customerPaymentMethodPaypalBillingAgreementUpdate"], &["shop"]),
    );
}

/// A [`Trigger`] that a causing mutation fires only when `test` holds on its variables (the workflow's trigger step
/// given too).
pub(crate) struct When {
    pub(crate) inner: Trigger,
    pub(crate) test: fn(&Step, &str, &Value) -> bool,
}

impl Handler for When {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        self.inner.caused_by
    }
    fn fires(&self, step: &Step, mutation: &str, variables: &Value) -> bool {
        (self.test)(step, mutation, variables)
    }
    fn env_key(&self) -> Option<&'static str> {
        self.inner.env_key()
    }
    fn env_roots(&self) -> Vec<&'static str> {
        self.inner.env_roots()
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        self.inner.open(event, store, wf)
    }
}

/// Customer joined / left segment: config `segment_id` (the segment the workflow listens to, a Segment GID [I]);
/// env `customer` and `segment` [V tasks.json]. The customer: carried by the event or loaded by id; the segment:
/// carried by the event or loaded by the config's id, with the fields the workflow reads. An event naming another
/// segment does not start the workflow on Flow [doc]; Flowcal cannot skip a run from a trigger, so it fails it as
/// not covered, never a pass (as metaobject_created). Membership is not re-checked: the event says it changed [I].
struct SegmentChange;

impl Handler for SegmentChange {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_key(&self) -> Option<&'static str> {
        Some("customer")
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec!["customer", "segment", "shop"]
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let want = wf.trigger().field("segment_id").map(crate::js_string).unwrap_or_default();
        let mut env = Map::new();
        if let Some(c) = event.get("customer") {
            env.insert("customer".into(), c.clone());
        } else if let Some(id) = event.get("id").and_then(Value::as_str) {
            env.insert("customer".into(), load::resource(store, wf, "customer", "Customer", id)?);
        }
        match event.get("segment") {
            Some(s) => {
                let got = s.get("id").and_then(Value::as_str).unwrap_or("");
                if !want.is_empty() && !got.is_empty() && got != want {
                    return not_covered(format!("{}: a change of segment {got}, the workflow listens to {want} (Flow does not run it)", wf.trigger().task_id()));
                }
                env.insert("segment".into(), s.clone());
            }
            None if !want.is_empty() => {
                env.insert("segment".into(), load::resource(store, wf, "segment", "Segment", &want)?);
            }
            None => {}
        }
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}
