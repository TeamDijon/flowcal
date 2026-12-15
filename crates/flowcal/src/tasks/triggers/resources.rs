//! Resource triggers: products, collections, draft orders, inventory, payment methods, metaobjects, discounts,
//! companies, selling plans, subscriptions, disputes, payment schedules. Env keys and types: the catalogue's return
//! fields in lower camel [V tasks.json 2026-11-22]; `caused_by`: the Admin mutations whose answer names the resource
//! under that key [doc]; step input null, as order_created's [I]. Rows: notes/fidelity/resources.md.
//!
//! A trigger whose resource the fixture store does not hold (an inventory item, a metaobject, a discount...) runs on
//! an event that carries the resource whole (`{ "inventoryItem": {...} }`), or on lsf by id.
//!
//! Tag, status and inventory quantity triggers: in the refreshed catalogue (wave 2); their trace shapes are the
//! store's [V wave 2 runs/trig-*.stepruns.json] (engine.rs builds the trigger's input and output).

use crate::parse::Workflow;
use crate::store::Store;
use crate::tasks::triggers_orders::{How, Rel};
use crate::tasks::{load, Handler, Kind, Registry, Trigger};
use crate::{not_covered, Result};
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) {
    let t = |env_key, gql_type, caused_by, extra| Trigger { env_key, gql_type, caused_by, extra };
    r.add("shopify::admin::product_added", t("product", "Product", &["productCreate"], &["shop"]));
    r.add("shopify::admin::collection_created", t("collection", "Collection", &["collectionCreate"], &["shop", "publishedAt"]));
    r.add("shopify::admin::draft_order_created", t("draftOrder", "DraftOrder", &["draftOrderCreate"], &["shop"]));
    r.add("shopify::admin::draft_order_deleted", Deleted { id_key: "draftOrderId", legacy_key: "draftOrderLegacyResourceId" });
    r.add("shopify::admin::inventory_item_created", t("inventoryItem", "InventoryItem", &[], &["shop"]));
    r.add(
        "shopify::admin::customer_payment_method_create",
        t("customerPaymentMethod", "CustomerPaymentMethod", &["customerPaymentMethodCreditCardCreate", "customerPaymentMethodRemoteCreate", "customerPaymentMethodPaypalBillingAgreementCreate"], &["shop"]),
    );
    r.add("shopify::admin::metaobject_created", MetaobjectCreated);
    // The Admin answers discount creates under automaticDiscountNode / codeDiscountNode, not `discount`: fired directly.
    r.add("shopify::admin::automatic_discount_created", t("discount", "DiscountAutomaticNode", &[], &["shop"]));
    r.add("shopify::admin::discount_code_created", t("discount", "DiscountCodeNode", &[], &["shop"]));
    r.add("shopify::admin::company_created", t("company", "Company", &["companyCreate"], &["shop"]));
    r.add("shopify::admin::company_location_created", t("companyLocation", "CompanyLocation", &["companyLocationCreate"], &["shop"]));
    r.add("shopify::admin::company_contact_created", t("companyContact", "CompanyContact", &["companyContactCreate"], &["shop"]));
    r.add("shopify::admin::selling_plan_group_created", t("sellingPlanGroup", "SellingPlanGroup", &["sellingPlanGroupCreate"], &["shop"]));
    r.add("shopify::admin::subscription_contract_created", t("subscriptionContract", "SubscriptionContract", &["subscriptionContractAtomicCreate"], &["shop", "customer"]));
    r.add("shopify::admin::dispute_created", t("dispute", "Dispute", &[], &["shop"]));
    r.add("shopify::admin::payment_schedule_due", t("paymentSchedule", "PaymentSchedule", &[], &["shop"]));

    // Catalogued since wave 2's refresh [V tasks.json 2026-11-22, 205 tasks]; scalars beside the resource: `tags`,
    // `oldStatus`, `inventoryQuantityPrior` (from the event; null when loaded by id [I]).
    r.add("shopify::admin::customer_tags_added", t("customer", "Customer", &[], &["shop", "tags"]));
    r.add("shopify::admin::customer_tags_removed", t("customer", "Customer", &[], &["shop", "tags"]));
    r.add("shopify::admin::product_status_updated", t("product", "Product", &[], &["shop", "oldStatus"]));
    // Two resources: the variant, and its product reached in the same query.
    r.add(
        "shopify::admin::inventory_quantity_changed",
        Rel { root: "productVariant", gql_type: "ProductVariant", fire: "productVariant", caused_by: &[], related: &[("product", "product", How::Obj), ("inventoryQuantityPrior", "", How::Null)] },
    );
    // order_tags_added and product_tags_added are not Flow's own tasks (only an app's, uuid ids): not registered.
    // Wave 5: env companyContact, companyLocation, permissionName [V tasks.json]; companyContactAssignRole answers a
    // role assignment, not the contact: fired directly (the contact by id; location and permission from the event).
    r.add("shopify::admin::company_contact_permission_assigned", t("companyContact", "CompanyContact", &[], &["shop", "companyLocation", "permissionName"]));
}

/// A deletion trigger: the resource is gone, so the env holds its id and its legacy id (the catalogue's return
/// fields `ID!` and `UnsignedInt64`, the Admin's string form [doc]), from the event's id.
pub(crate) struct Deleted {
    pub(crate) id_key: &'static str,
    pub(crate) legacy_key: &'static str,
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
        let legacy = event.get(self.legacy_key).cloned().unwrap_or_else(|| id.as_str().and_then(|s| s.rsplit('/').next()).filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())).map_or(Value::Null, |t| json!(t)));
        let mut env = Map::new();
        env.insert(self.id_key.into(), id);
        env.insert(self.legacy_key.into(), legacy);
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}

/// Metaobject entry created: config field `type` (the definition it listens to); env `metaobject` [I: the
/// catalogue lists no return field]; caused by metaobjectCreate. An entry of another type does not start the
/// workflow on Flow [doc]; Flowcal cannot skip a run from a trigger, so it fails it as not covered, never a pass.
struct MetaobjectCreated;

impl Handler for MetaobjectCreated {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        &["metaobjectCreate"]
    }
    fn env_key(&self) -> Option<&'static str> {
        Some("metaobject")
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec!["metaobject", "shop"]
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let want = wf.trigger().field("type").map(crate::js_string).unwrap_or_default();
        let mut env = Map::new();
        let ty = if let Some(m) = event.get("metaobject") {
            env.insert("metaobject".into(), m.clone());
            m.get("type").and_then(Value::as_str).map(str::to_string)
        } else if let Some(id) = event.get("id").and_then(Value::as_str) {
            let d = store.query("query($id: ID!) { r: metaobject(id: $id) { type } }", &json!({ "id": id }))?;
            env.insert("metaobject".into(), load::resource(store, wf, "metaobject", "Metaobject", id)?);
            d.pointer("/r/type").and_then(Value::as_str).map(str::to_string)
        } else {
            None
        };
        if let Some(ty) = ty.filter(|t| !want.is_empty() && *t != want) {
            return not_covered(format!("metaobject_created: an entry of type {ty}, the workflow listens to {want} (Flow does not run it)"));
        }
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}
