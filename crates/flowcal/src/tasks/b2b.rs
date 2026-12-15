//! The B2B family (wave 5): delete company, remove catalog from company location, send B2B access email. Config field
//! ids are the catalogue's [V tasks.json 2026-11-22]; each is a generic mutation (core.rs's [`Mutation`]: Flow runs
//! most actions as one Admin mutation named in the step input [V wave 2]; that shape for these [I]), names and
//! arguments from the Admin API 2026-10 [doc] and lsf 0.3.0's schema. Rows: notes/fidelity/wave5-b2b.md.
//!
//! - Delete company: `companyDelete(id)`.
//! - Remove catalog from company location: `catalogContextUpdate(catalogId, contextsToRemove: { companyLocationIds })`,
//!   the sibling of add_catalog_to_company_location (companies.rs).
//! - Send B2B access email: recorded in the run's outbox, never sent. The mutation Flow uses is not public: the Admin
//!   mutation that sent it, `companyContactSendWelcomeEmail(companyContactId, email)`, is gone from 2026-10 (its page
//!   404s, lsf's schema lacks it) [I]; Flowcal calls nothing.
//!
//! The fixture store models none of these mutations: end-to-end cases are `lsf-only`.

use super::core::{add_generic, m, Mutation};
use super::{Registry, F};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    add_generic(r, TABLE);
    // The envelope's api_version is "unstable" [V wave 6, runs/wave5-company-contact-created-b2b-access step 2].
    r.add(
        "shopify::admin::send_b2b_access_email",
        super::fulfillment::Shaped { m: &ACCESS_EMAIL, shape: |mut i| { i["api_version"] = json!("unstable"); i }, call: None },
    );
}

const TABLE: &[(&str, Mutation)] = &[
    ("shopify::admin::delete_company", m("companyDelete", &[(F::Text("company_id"), "id")], &["company_id"])),
    (
        "shopify::admin::remove_catalog_from_company_location",
        // Only the location is an id the store checks [V wave 6, runs/wave5-company-location-created-remove-catalog
        // step 2: error_on_empty_args and gid_properties ["company_location_id"]].
        m("catalogContextUpdate", &[(F::Text("catalog_id"), "catalogId"), (F::IdList("company_location_id"), "contextsToRemove.companyLocationIds")], &["company_location_id"]),
    ),
];

const ACCESS_EMAIL: Mutation = Mutation { name: "companyContactSendWelcomeEmail", args: &[(F::Text("company_contact_id"), "companyContactId")], ids: &["company_contact_id"], input_as: None, record: Some(access_email) };

/// Send B2B access email: the entry the run's outbox keeps (the contact; the address is the contact's customer's,
/// not looked up) [I].
fn access_email(i: &Value) -> Value {
    json!({ "outbox": [{ "kind": "b2b_access_email", "companyContactId": i["company_contact_id"] }] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_catalog_sends_the_location_as_a_list() {
        let v = TABLE[1].1.variables(&json!({ "catalog_id": "gid://shopify/CompanyLocationCatalog/1", "company_location_id": "gid://shopify/CompanyLocation/3" }));
        assert_eq!(v, json!({ "catalogId": "gid://shopify/CompanyLocationCatalog/1", "contextsToRemove": { "companyLocationIds": ["gid://shopify/CompanyLocation/3"] } }));
    }
}
