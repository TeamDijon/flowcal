//! The Get data family: every `shopify::flow::fetch::*` of the catalogue. One handler: the step's search (`query`,
//! Liquid), `sort_by` and `max_root_records` become one Admin GraphQL query through `Store::query`
//! (`<field>(first:, query:, sortKey:, reverse:) { nodes { <the fields read> } }`), and the list goes to the
//! environment under the step's key (`getProductData`). Flow returns only the fields the workflow reads (the store's
//! step 2 output held exactly `email`, `id`, `metafields`: what Run code's input query and the Liquid paths named
//! [V oracle day 2026-11-22]); the fields read are the Liquid paths, For each lists and Run code's input query
//! ([`load::read_tree`]). The fixture store searches customers, orders, products, product variants, collections,
//! draft orders, companies and company locations; the other resources run on lsf (`--store lsf:<url>`).
//! Get metaobject entry (`fetch::metaobject`) reads one entry by type and handle.

use super::{liquid, load, Handler, Kind, Out, Registry};
use crate::graphql::Field;
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, not_covered, Result};
use serde_json::{json, Map, Value};

/// What Get data's step input named on 2026-11-22.
pub const ADMIN_API_VERSION: &str = "2026-10";

/// (task suffix, Admin root field, environment key, takes sort_by). The key is the catalogue's return field name in
/// lower camel ("Get Product Data" -> getProductData); the root field is the Admin connection of the return type.
const LISTS: &[(&str, &str, &str, bool)] = &[
    ("abandoned_checkouts", "abandonedCheckouts", "getAbandonedCheckoutData", true),
    ("articles", "articles", "getArticleData", true),
    ("cash_tracking_sessions", "cashTrackingSessions", "getCashTrackingSessionData", true),
    ("catalogs", "catalogs", "getCatalogData", true),
    ("collections", "collections", "getCollectionData", true),
    ("companies", "companies", "getCompanyData", true),
    ("company_locations", "companyLocations", "getCompanyLocationData", true),
    ("customers", "customers", "getCustomerData", true),
    ("discounts", "discountNodes", "getDiscountData", true),
    ("draft_orders", "draftOrders", "getDraftOrderData", true),
    ("fulfillment_orders", "fulfillmentOrders", "getFulfillmentOrderData", true),
    ("gift_cards", "giftCards", "getGiftCardData", true),
    ("inventory_items", "inventoryItems", "getInventoryItemData", false),
    ("locations", "locations", "getLocationData", true),
    ("markets", "markets", "getMarketData", true),
    ("metaobjects", "metaobjects", "getMetaobjectEntries", true),
    ("orders", "orders", "getOrderData", true),
    ("pages", "pages", "getPageData", true),
    ("product_variants", "productVariants", "getProductVariantData", true),
    ("products", "products", "getProductData", true),
    ("selling_plan_groups", "sellingPlanGroups", "getSellingPlanGroupData", true),
    ("subscription_billing_attempts", "subscriptionBillingAttempts", "getSubscriptionBillingAttemptData", true),
    ("subscription_contracts", "subscriptionContracts", "getSubscriptionContractData", false),
];

pub fn register(r: &mut Registry) {
    for (suffix, field, key, sort) in LISTS {
        let id: &'static str = Box::leak(format!("shopify::flow::fetch::{suffix}").into_boxed_str());
        r.add(id, GetData { field, key, sort: *sort, typed: *suffix == "metaobjects" });
    }
    r.add("shopify::flow::fetch::metaobject", GetMetaobject);
}

/// Get data on one resource: its Admin root field, the environment key of its list, whether the task has sort_by,
/// and whether it takes a metaobject `type`.
struct GetData {
    field: &'static str,
    key: &'static str,
    sort: bool,
    typed: bool,
}

impl Handler for GetData {
    fn kind(&self) -> Kind {
        Kind::GetData
    }
    fn output_key(&self) -> Option<&'static str> {
        Some(self.key)
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Out> {
        let query = crate::js_string(&liquid(step.field("query").or(Some(&json!(""))), env)?);
        let sort = step.field("sort_by").and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_else(|| json!({ "sortKey": "ID", "order": "ASCENDING" }));
        let sort_key = sort.get("sortKey").and_then(Value::as_str).unwrap_or("ID").to_string();
        let reverse = sort.get("order").and_then(Value::as_str) == Some("DESCENDING");
        // A blank max_root_records saves on Flow; the step input reads 0 and every match comes back [V stress 11-23,
        // fixtures/stress/l5-inventory/runs/p10-search.stepruns.json: 16 returned]. Up to 100 here, Get data's ceiling
        // [doc help.shopify.com/en/manual/shopify-flow/reference/actions/get-customer-data: 0 to 100; I for a blank].
        let blank = matches!(step.field("max_root_records"), Some(Value::String(s)) if s.trim().is_empty());
        let max = match step.field("max_root_records") {
            None | Some(Value::Null) => 10.0,
            _ if blank => 0.0,
            Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
            Some(v) => crate::js_string(v).trim().parse::<f64>().unwrap_or(f64::NAN),
        };
        if !max.is_finite() || max.fract() != 0.0 {
            return not_covered(format!("Get data: max_root_records {max}"));
        }
        let max = max as i64;
        if max > 100 {
            return error("Get data returns at most 100 items");
        }
        let first = if blank { 100 } else { max.max(0) };
        if !sort_key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return error(format!("Get data: sort key {sort_key}"));
        }
        // An enum on every connection but metaobjects, whose sortKey is a String ("id", "type", "updated_at",
        // "display_name") [doc: Admin GraphQL metaobjects].
        let sort_arg = if self.typed { format!("\"{}\"", sort_key.to_lowercase()) } else { sort_key.clone() };
        let mut query_args = Map::new();
        let mut defs = vec!["$q: String", "$first: Int!"];
        let mut args = vec!["first: $first".to_string(), "query: $q".to_string()];
        let mut vars = json!({ "q": query, "first": first });
        if self.sort {
            query_args.insert("sortKey".into(), json!(sort_key));
            query_args.insert("reverse".into(), json!(reverse));
            defs.push("$reverse: Boolean");
            args.push(format!("sortKey: {sort_arg}"));
            args.push("reverse: $reverse".into());
            vars["reverse"] = json!(reverse);
        }
        query_args.insert("query".into(), json!(query));
        if self.typed {
            let ty = crate::js_string(&liquid(step.field("type"), env)?);
            query_args.insert("type".into(), json!(ty));
            defs.push("$type: String!");
            args.push("type: $type".into());
            vars["type"] = json!(ty);
        }
        let tree = load::read_tree(wf, self.key);
        let node_ty = load::root_type(self.field);
        let doc = format!("query({}) {{ list: {}({}) {{ nodes {{ {} }} }} }}", defs.join(", "), self.field, args.join(", "), load::selection_of(&tree, &node_ty));
        let d = store.query(&doc, &vars)?;
        let nodes = d.pointer("/list/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(Out {
            input: json!({ "field_name": self.field, "api_version": ADMIN_API_VERSION, "query_args": query_args, "max_root_records": max }),
            output: Value::Array(nodes.into_iter().map(|n| read_only(load::typed(load::unwrap_connections(n), &node_ty), &tree)).collect()),
            ..Out::default()
        })
    }
}

/// The fields read and nothing else, sorted by name (the store's step output: `id` only when it was read, or when
/// nothing was).
fn read_only(node: Value, tree: &[Field]) -> Value {
    let mut names: Vec<&str> = tree.iter().map(|f| f.alias.as_str()).collect();
    if names.is_empty() {
        names.push("id");
    }
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    let mut out = Map::new();
    for n in names {
        out.insert(n.to_string(), node.get(n).cloned().unwrap_or(Value::Null));
    }
    Value::Object(out)
}

/// Get metaobject entry (`fetch::metaobject` v1): `type` and `handle` (Liquid); the entry, with the fields read, under
/// `getMetaobjectEntry` (the name Flow's template "Update products in batches from product data stored in Airtable" reads
/// [V templates]; the catalogue's return field is "Metaobject"), null when there is none [I]. Step input {type, handle} [I].
struct GetMetaobject;

impl Handler for GetMetaobject {
    fn kind(&self) -> Kind {
        Kind::GetData
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("getMetaobjectEntry")
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Out> {
        let ty = crate::js_string(&liquid(step.field("type"), env)?);
        let handle = crate::js_string(&liquid(step.field("handle"), env)?);
        let tree = load::read_tree(wf, "getMetaobjectEntry");
        let doc = format!("query($h: MetaobjectHandleInput!) {{ r: metaobjectByHandle(handle: $h) {{ {} }} }}", load::selection(&tree));
        let d = store.query(&doc, &json!({ "h": { "type": ty, "handle": handle } }))?;
        let output = match d.get("r") {
            Some(r) if !r.is_null() => read_only(load::typed(load::unwrap_connections(r.clone()), "Metaobject"), &tree),
            _ => Value::Null,
        };
        Ok(Out { input: json!({ "type": ty, "handle": handle }), output, ..Out::default() })
    }
}
