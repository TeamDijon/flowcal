//! The B2B company location actions: add catalog (`catalogContextUpdate`), checkout to draft, editable shipping
//! address and payment terms (`companyLocationUpdate` with `buyerExperienceConfiguration`) [doc: Admin GraphQL
//! 2026-10]. Step input: the rendered config fields [I]. The fixture store does not model these mutations (not
//! covered there); lsf runs them. Company and company location notes are generic mutations (core.rs, wave 2). Rows:
//! notes/fidelity/resources.md.

use super::{write, Registry, F};
use serde_json::{json, Value};

/// A Flow boolean field ("true"/"false" text, the catalogue's default "false") as a JSON boolean.
fn flag(v: &Value) -> Value {
    match v {
        Value::Bool(b) => json!(b),
        v => json!(crate::js_string(v).trim() == "true"),
    }
}

/// `companyLocationUpdate(companyLocationId, input: { buyerExperienceConfiguration: { <key>: value } })`.
fn buyer_experience(id: &Value, key: &str, value: Value) -> Value {
    json!({ "companyLocationId": id, "input": { "buyerExperienceConfiguration": { key: value } } })
}

pub fn register(r: &mut Registry) {
    r.add(
        "shopify::admin::add_catalog_to_company_location",
        write(&[F::Text("catalog_id"), F::Text("company_location_id")], "catalogContextUpdate", |i| json!({ "catalogId": i["catalog_id"], "contextsToAdd": { "companyLocationIds": [i["company_location_id"]] } })),
    );
    r.add(
        "shopify::admin::update_company_location_checkout_to_draft",
        write(&[F::Text("company_location_id"), F::Text("checkout_to_draft")], "companyLocationUpdate", |i| buyer_experience(&i["company_location_id"], "checkoutToDraft", flag(&i["checkout_to_draft"]))),
    );
    r.add(
        "shopify::admin::update_company_location_editable_shipping_address",
        write(&[F::Text("company_location_id"), F::Text("editable_shipping_address")], "companyLocationUpdate", |i| buyer_experience(&i["company_location_id"], "editableShippingAddress", flag(&i["editable_shipping_address"]))),
    );
    r.add(
        "shopify::admin::update_company_location_payment_terms",
        write(&[F::Text("company_location_id"), F::Text("payment_terms_template_id")], "companyLocationUpdate", |i| {
            let t = &i["payment_terms_template_id"];
            buyer_experience(&i["company_location_id"], "paymentTermsTemplateId", if t.as_str().is_some_and(str::is_empty) { Value::Null } else { t.clone() })
        }),
    );
}
