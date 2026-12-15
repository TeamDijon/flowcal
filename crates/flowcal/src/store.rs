//! The fixture store: the Admin data Flowcal's tasks read and write when no lsf runs. Two semantics profiles carry
//! what the desk has seen, so a test can say which world it expects:
//!   `store`   — a development store, 19/11 (the 19/11 probe): a metafield write moves the customer's updatedAt; a
//!               case-only email change is ignored (email kept, updatedAt kept).
//!   `lsf-rc9` — lsf 0.3.0-rc.9 (the replay note): a metafield write leaves updatedAt; a case-only change is stored
//!               and moves updatedAt.
//! Resources are JSON objects: whatever a fixture gives (labels, createdAt) is kept.

use crate::{error, time, Result};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Semantics {
    Store,
    LsfRc9,
}

impl Semantics {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "store" => Ok(Semantics::Store),
            "lsf-rc9" => Ok(Semantics::LsfRc9),
            _ => error(format!("unknown semantics {s}")),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Semantics::Store => "store",
            Semantics::LsfRc9 => "lsf-rc9",
        }
    }
}

/// The seam between Flowcal and the store model: everything the engine, the tasks and the scenario timeline read
/// and write goes through this trait, and nothing else of the store is visible to them. `FixtureStore` is today's
/// implementation. At Flowcal v0.1.0, lsf's store model (its Admin over HTTP) implements the same trait, so the store
/// and the Admin side come from lsf and Flowcal brings the Flow side (the captain, 2026-11-22 19:34;
/// notes/2026-11-22-direction.md). A difference lsf causes then falls in lsf's rows, not Flowcal's.
/// Values are the Admin's JSON (resources by their GID); writes answer like the mutations they stand for.
pub trait Store {
    /// The semantics profile's name (`store`, `lsf-rc9`; an lsf-backed store would name its pin).
    fn semantics(&self) -> &'static str;
    /// The store's clock (ISO, UTC): the time a write stamps on `updatedAt`.
    fn now(&self) -> String;
    fn set_now(&mut self, t: &str);
    /// A customer or an order by id.
    fn find(&self, id: &str) -> Result<Value>;
    /// Any Admin mutation by name, with its variables (the mutation's arguments: `tagsAdd` { id, tags },
    /// `metafieldsSet` { metafields }, `customerCreate` { input }) -> the mutation's payload ({ ..., userErrors }).
    /// lsf runs every mutation of its schema; the fixture store a few (FixtureStore::mutate), the rest not covered.
    fn mutate(&mut self, name: &str, vars: &Value) -> Result<Value>;
    /// An Admin GraphQL query with its variables -> its `data`. The fixture store answers a root field by id
    /// (`customer(id: $id) { ... }`, `node(id:)`) and `shop`.
    fn query(&self, gql: &str, vars: &Value) -> Result<Value>;
    /// Admin `tagsAdd(id, tags)` -> { node, userErrors }.
    fn tags_add(&mut self, id: &str, tags: &[Value]) -> Result<Value> {
        self.mutate("tagsAdd", &json!({ "id": id, "tags": tags }))
    }
    /// Admin `metafieldsSet(metafields)` -> { userErrors }.
    fn metafields_set(&mut self, items: &[Value]) -> Result<Value> {
        self.mutate("metafieldsSet", &json!({ "metafields": items }))
    }
    /// Admin `customerUpdate` ({ id, email }) -> { customer, userErrors }.
    fn customer_update(&mut self, args: &Value) -> Result<Value>;
    /// Creates an order (a scenario's orderCreate) and returns it as the order_created trigger sees it.
    fn order_create(&mut self, order: &Value) -> Result<Value>;
    /// The end state compared with the store's: { customers, orders }.
    fn snapshot(&self) -> Result<Value>;
    /// The writes made so far, in order.
    fn writes(&self) -> Vec<Value>;
    /// The warnings since the last call (a search term ignored, ...).
    fn take_warnings(&mut self) -> Vec<String>;
    /// Admin search, as Flow's Get data calls it: `kind` customers or orders, Shopify's query syntax, a sort key
    /// (ID, UPDATED_AT, CREATED_AT, NAME), at most `first` (≤ 100) items. A term the store would ignore is a warning.
    fn search(&mut self, kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64) -> Result<Vec<Value>>;
}

#[derive(Debug, Clone)]
pub struct FixtureStore {
    pub semantics: Semantics,
    pub now: String,
    pub customers: Vec<Value>,
    pub orders: Vec<Value>,
    /// Every other resource by GID: products, variants, draft orders, collections, companies, company locations,
    /// the shop (the data's `products`, `productVariants`, `draftOrders`, `collections`, `companies`,
    /// `companyLocations`, `shop`).
    pub others: Vec<Value>,
    pub definitions: Vec<Value>,
    pub writes: Vec<Value>,
    /// Search warnings (a cell: Get data searches through `query`, which takes `&self`).
    pub warnings: std::cell::RefCell<Vec<String>>,
    /// The orders orderCreate made: a read of a field such an order does not hold is reported (`not covered`).
    pub created: Vec<String>,
}

/// The data keys of the other resources and their GraphQL types.
/// Fulfillment orders, gift cards, discounts, metaobjects, cash tracking sessions and locations: the other roots Get
/// data searches in Flow's templates (fixtures/templates).
const OTHERS: [(&str, &str); 13] = [
    ("products", "Product"),
    ("productVariants", "ProductVariant"),
    ("draftOrders", "DraftOrder"),
    ("collections", "Collection"),
    ("companies", "Company"),
    ("companyLocations", "CompanyLocation"),
    ("segments", "Segment"),
    ("fulfillmentOrders", "FulfillmentOrder"),
    ("giftCards", "GiftCard"),
    ("discountNodes", "DiscountNode"),
    ("metaobjects", "Metaobject"),
    ("cashTrackingSessions", "CashTrackingSession"),
    ("locations", "Location"),
];

/// The GraphQL types that own metafields and their MetafieldOwnerType.
const OWNER_TYPES: [(&str, &str); 9] = [
    ("Customer", "CUSTOMER"),
    ("Order", "ORDER"),
    ("Product", "PRODUCT"),
    ("ProductVariant", "PRODUCTVARIANT"),
    ("DraftOrder", "DRAFTORDER"),
    ("Collection", "COLLECTION"),
    ("Company", "COMPANY"),
    ("CompanyLocation", "COMPANY_LOCATION"),
    ("Shop", "SHOP"),
];

/// An orderCreate's customer: `customer: { toAssociate: { id } }` (the Admin's OrderCreateCustomerInput, what lsf
/// takes) or the fixture's older `customer: { id }`. A customer the store holds gets the order counted
/// (`numberOfOrders` + 1, `amountSpent.amount` + the order's total: `totalPriceSet.shopMoney.amount`, else the
/// lines' quantity × unit price) and the order carries that customer as it is then. Counted at creation, paid
/// or not, as lsf 0.3.0 does (rehearsal b, dainty-forest-2x1z); when Shopify counts it is not read [I].
fn link_order_customer(customers: &mut [Value], o: &mut Value) {
    let Some(cust) = o.get("customer").filter(|c| !c.is_null()) else { return };
    let id = cust.pointer("/toAssociate/id").or_else(|| cust.get("id")).and_then(Value::as_str).map(str::to_string);
    let Some(id) = id else { return };
    let money = |v: Option<&Value>| v.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
    let total = money(o.pointer("/totalPriceSet/shopMoney/amount")).unwrap_or_else(|| {
        o.get("lineItems").and_then(Value::as_array).map_or(0.0, |lines| {
            lines.iter().map(|l| {
                let q = l.get("quantity").and_then(Value::as_f64).unwrap_or(1.0);
                let p = money(l.pointer("/priceSet/shopMoney/amount")).or_else(|| money(l.get("originalUnitPriceSet").and_then(|p| p.pointer("/shopMoney/amount")))).or_else(|| money(l.get("price"))).unwrap_or(0.0);
                q * p
            }).sum()
        })
    });
    let Some(c) = customers.iter_mut().find(|c| c.get("id").and_then(Value::as_str) == Some(id.as_str())) else {
        o["customer"] = json!({ "id": id });
        return;
    };
    let spent = money(c.pointer("/amountSpent/amount")).unwrap_or(0.0) + total;
    let count = money(c.get("numberOfOrders")).unwrap_or(0.0) + 1.0;
    let currency = c.pointer("/amountSpent/currencyCode").cloned().or_else(|| o.pointer("/lineItems/0/priceSet/shopMoney/currencyCode").cloned()).unwrap_or(Value::Null);
    c["amountSpent"] = json!({ "amount": spent, "currencyCode": currency });
    c["numberOfOrders"] = json!(format!("{count}"));
    // The customer's last order [doc Customer.lastOrder]: the order just made.
    c["lastOrder"] = json!({ "id": o.get("id").cloned().unwrap_or(Value::Null) });
    o["customer"] = c.clone();
}

/// Countries by ISO code, with the names Shopify's MailingAddress.country gives [doc: CountryCode; lsf 0.3.0 gives
/// `France` for FR]. A small table: a code or a name outside it is a warning, never a silent null.
const COUNTRIES: [(&str, &str); 30] = [
    ("FR", "France"), ("US", "United States"), ("CA", "Canada"), ("GB", "United Kingdom"), ("DE", "Germany"), ("ES", "Spain"),
    ("IT", "Italy"), ("BE", "Belgium"), ("CH", "Switzerland"), ("NL", "Netherlands"), ("LU", "Luxembourg"), ("PT", "Portugal"),
    ("IE", "Ireland"), ("AT", "Austria"), ("SE", "Sweden"), ("DK", "Denmark"), ("NO", "Norway"), ("FI", "Finland"),
    ("PL", "Poland"), ("AU", "Australia"), ("NZ", "New Zealand"), ("JP", "Japan"), ("MX", "Mexico"), ("BR", "Brazil"),
    ("MC", "Monaco"), ("GR", "Greece"), ("CZ", "Czechia"), ("SG", "Singapore"), ("HK", "Hong Kong SAR"), ("AE", "United Arab Emirates"),
];

/// A mailing address as the Admin answers it from an input address: `countryCode` (or a `country` name) ->
/// `countryCodeV2`, `countryCode` and the country's name; `name` from the first and last names [doc MailingAddress;
/// lsf 0.3.0 does the same]. A country the table lacks is returned in `unknown`.
fn mailing_address(a: &Value, unknown: &mut Vec<String>) -> Value {
    let Value::Object(mut m) = a.clone() else { return a.clone() };
    let s = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
    let code = s(&m, "countryCodeV2").or_else(|| s(&m, "countryCode")).map(|c| c.to_uppercase()).or_else(|| {
        let name = s(&m, "country")?;
        let hit = COUNTRIES.iter().find(|(c, n)| n.eq_ignore_ascii_case(&name) || c.eq_ignore_ascii_case(&name)).map(|(c, _)| c.to_string());
        if hit.is_none() {
            unknown.push(name);
        }
        hit
    });
    if let Some(c) = code {
        match COUNTRIES.iter().find(|(k, _)| *k == c) {
            Some((_, n)) => {
                m.entry("country").or_insert(json!(n));
            }
            None if !m.contains_key("country") => unknown.push(c.clone()),
            None => {}
        }
        m.entry("countryCodeV2").or_insert(json!(c));
        m.entry("countryCode").or_insert(json!(c));
    }
    if !m.contains_key("name") {
        let name: Vec<String> = ["firstName", "lastName"].iter().filter_map(|k| s(&m, k)).filter(|x| !x.is_empty()).collect();
        if !name.is_empty() {
            m.insert("name".into(), json!(name.join(" ")));
        }
    }
    Value::Object(m)
}

/// A money amount given as a number or a text.
fn money(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())))
}

fn cents(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// A MoneyBag: the shop amount, and the presentment amount when the two currencies are the same (another presentment
/// currency would need a rate the store does not hold: left out, and a read of it is reported).
fn money_bag(amount: f64, cur: &Value, pres: &Value) -> Value {
    let shop = json!({ "amount": cents(amount), "currencyCode": cur });
    if cur == pres {
        json!({ "shopMoney": shop, "presentmentMoney": shop })
    } else {
        json!({ "shopMoney": shop })
    }
}

/// The tags of a tags write: each item trimmed and split on commas (Admin takes "a, b" as two tags [doc tagsAdd]),
/// blanks dropped, case-insensitive duplicates dropped (the first spelling kept) [doc help.shopify.com/en/manual/
/// shopify-admin/productivity-tools/using-tags: "Tags are not case sensitive"].
fn clean_tags(tags: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for t in tags {
        for part in crate::js_string(t).split(',') {
            let p = part.trim();
            if !p.is_empty() && !out.iter().any(|o| o.as_str().is_some_and(|o| o.eq_ignore_ascii_case(p))) {
                out.push(json!(p));
            }
        }
    }
    out
}

fn same_tag(a: &Value, b: &Value) -> bool {
    crate::js_string(a).trim().eq_ignore_ascii_case(crate::js_string(b).trim())
}

fn owner_type(gql_type: &str) -> &str {
    OWNER_TYPES.iter().find(|(t, _)| *t == gql_type).map_or("", |(_, o)| o)
}

/// Decimal fields as the Admin's JSON gives them: a text, Ruby's Float form ("0.0", "12.5"). A fixture may hold
/// MoneyV2 `amount` as a number; the store answers "0.0", and Liquid prints that [V wave 2 tm-customer, step 2:
/// `amount` 0 renders "0.0"]. Only `amount` is known to be Decimal without the schema [I: other Decimal fields].
pub fn decimals(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, x)| {
            let x = match (k.as_str(), x) {
                ("amount", Value::Number(n)) => {
                    let f = n.as_f64().unwrap_or(0.0);
                    Value::String(if f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.1}") } else { f.to_string() })
                }
                (_, x) => decimals(x),
            };
            (k, x)
        }).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(decimals).collect()),
        x => x,
    }
}

/// The GraphQL type a GID names: `gid://shopify/Customer/1` -> `Customer`.
pub fn gid_type(id: &str) -> Option<&str> {
    id.strip_prefix("gid://shopify/").and_then(|r| r.split(['/', '?']).next())
}

/// The number a GID ends with, as a text: `gid://shopify/Order/9301` -> "9301".
pub fn legacy_id(id: Option<&Value>) -> Option<String> {
    let n = id?.as_str()?.split('?').next()?.rsplit('/').next()?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| n.to_string())
}

/// The fields a selection asks that `r` does not hold, as paths under `prefix` (lists item by item; an object that is
/// another stored resource, or a field the projection derives, is not walked).
fn absent_paths(store: &FixtureStore, r: &Value, sel: &[crate::graphql::Field], prefix: &str, out: &mut Vec<String>) {
    match r {
        Value::Array(a) => a.iter().for_each(|x| absent_paths(store, x, sel, prefix, out)),
        Value::Object(o) => {
            for f in sel {
                if matches!(f.name.as_str(), "__typename" | "legacyResourceId" | "metafields" | "metafield" | "id") {
                    continue;
                }
                let path = format!("{prefix}.{}", f.name);
                match o.get(&f.name) {
                    None => {
                        if !out.contains(&path) {
                            out.push(path);
                        }
                    }
                    Some(x) => {
                        let Some(sub) = &f.sub else { continue };
                        let sub = sub.iter().find(|s| s.name == "nodes").and_then(|n| n.sub.as_deref()).unwrap_or(sub);
                        let stored = |v: &Value| v.get("id").and_then(Value::as_str).is_some_and(|id| store.find_ref(id).is_ok());
                        match x {
                            Value::Object(_) if stored(x) => {}
                            Value::Array(items) => items.iter().filter(|i| !stored(i)).for_each(|i| absent_paths(store, i, sub, &path, out)),
                            _ => absent_paths(store, x, sub, &path, out),
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn with_defaults(r: &Value, defaults: Value) -> Value {
    let mut m = defaults.as_object().cloned().unwrap_or_default();
    if let Value::Object(o) = r {
        for (k, v) in o {
            m.insert(k.clone(), v.clone());
        }
    }
    Value::Object(m)
}

/// The top-level keys a fixture store file may hold (`FixtureStore::new` reads these and no other), for the command
/// line's warning on a key it would ignore.
pub fn fixture_keys() -> Vec<&'static str> {
    ["now", "semantics", "customers", "orders", "shop", "metafieldDefinitions"].into_iter().chain(OTHERS.iter().map(|(k, _)| *k)).collect()
}

fn list<'a>(d: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    d.get(k).and_then(Value::as_array).into_iter().flatten()
}

impl FixtureStore {
    /// `semantics`: the request's, else the data's own `semantics`, else `store`.
    pub fn new(data: &Value, semantics: Option<&str>) -> Result<Self> {
        let name = semantics.or_else(|| data.get("semantics").and_then(Value::as_str)).unwrap_or("store");
        Ok(FixtureStore {
            semantics: Semantics::parse(name)?,
            now: data.get("now").and_then(Value::as_str).unwrap_or("2026-01-01T00:00:00Z").to_string(),
            customers: list(data, "customers").map(|c| with_defaults(c, json!({ "tags": [], "metafields": {} }))).collect(),
            orders: list(data, "orders").map(|o| with_defaults(o, json!({ "tags": [] }))).collect(),
            others: OTHERS
                .iter()
                .flat_map(|(k, _)| list(data, k))
                .chain(data.get("shop").filter(|s| s.is_object()))
                .map(|r| with_defaults(r, json!({ "tags": [], "metafields": {} })))
                .collect(),
            definitions: list(data, "metafieldDefinitions").cloned().collect(),
            writes: vec![],
            warnings: std::cell::RefCell::new(vec![]),
            created: vec![],
        })
    }

    fn find_ref(&self, id: &str) -> Result<&Value> {
        self.customers.iter().chain(self.orders.iter()).chain(self.others.iter()).find(|r| r.get("id").and_then(Value::as_str) == Some(id)).map_or_else(|| error(format!("no resource {id}")), Ok)
    }

    /// A fulfillment or a fulfillment order the store keeps inside its order (`fulfillments`, `fulfillmentOrders`),
    /// with its `order { id }` [doc Fulfillment.order, FulfillmentOrder.order].
    fn find_nested(&self, id: &str) -> Option<Value> {
        let key = match gid_type(id)? {
            "Fulfillment" => "fulfillments",
            "FulfillmentOrder" => "fulfillmentOrders",
            _ => return None,
        };
        self.orders.iter().find_map(|o| {
            let hit = o.get(key)?.as_array()?.iter().find(|f| f.get("id").and_then(Value::as_str) == Some(id))?;
            let mut f = hit.clone();
            if let Value::Object(m) = &mut f {
                m.entry("order").or_insert_with(|| json!({ "id": o.get("id").cloned().unwrap_or(Value::Null) }));
            }
            Some(f)
        })
    }

    /// An order as Admin's orderCreate answers it from its input (OrderCreateOrderInput) [doc orderCreate,
    /// OrderCreateOrderInput, Order]: what lsf 0.3.0 derives from the same input is the model for each field (the
    /// l3-orders lane's table, stout-fjord-q4m1). Fields already in Order's shape (a fixture written as the output)
    /// are kept as given. Returns the order and the country texts the table lacks.
    fn order_shape(&self, input: &Value, n: usize) -> (Value, Vec<String>) {
        let now = self.now.clone();
        let mut unknown = vec![];
        let s = |v: &Value, k: &str| v.get(k).filter(|x| !x.is_null()).cloned();
        let shop = self.others.iter().find(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Shop"));
        let cur = s(input, "currencyCode")
            .or_else(|| s(input, "currency"))
            .or_else(|| input.pointer("/lineItems/0/priceSet/shopMoney/currencyCode").cloned())
            .or_else(|| shop.and_then(|sh| s(sh, "currencyCode")))
            .unwrap_or(Value::Null);
        let pres = s(input, "presentmentCurrencyCode").or_else(|| s(input, "presentmentCurrency")).unwrap_or_else(|| cur.clone());
        let id = s(input, "id").and_then(|i| i.as_str().map(str::to_string)).unwrap_or_else(|| format!("gid://shopify/Order/{}", 7_000_000 + n));
        let num = legacy_id(Some(&json!(id))).unwrap_or_else(|| n.to_string());
        let mut o = with_defaults(input, json!({ "tags": [], "createdAt": now, "updatedAt": now, "displayFulfillmentStatus": "UNFULFILLED" }));
        o["id"] = json!(id);
        let m = o.as_object_mut().expect("an object");
        for k in ["currency", "presentmentCurrency", "financialStatus", "fulfillmentStatus"] {
            m.remove(k);
        }
        m.insert("tags".into(), Value::Array(clean_tags(m.get("tags").and_then(Value::as_array).map_or(&[][..], Vec::as_slice))));
        // Lines.
        let (mut lines_total, mut qty, mut tax) = (0.0, 0i64, 0.0);
        let tax_of = |v: &Value| v.get("taxLines").and_then(Value::as_array).map_or(0.0, |l| l.iter().filter_map(|t| money(t.pointer("/priceSet/shopMoney/amount")).or_else(|| money(t.get("price")))).sum::<f64>());
        if let Some(Value::Array(lines)) = m.get_mut("lineItems") {
            for (i, line) in lines.iter_mut().enumerate() {
                let Value::Object(l) = line else { continue };
                if let Some(Value::Array(props)) = l.remove("properties") {
                    l.entry("customAttributes").or_insert_with(|| Value::Array(props.iter().map(|p| json!({ "key": p.get("name").cloned().unwrap_or(Value::Null), "value": p.get("value").cloned().unwrap_or(Value::Null) })).collect()));
                }
                l.entry("customAttributes").or_insert_with(|| json!([]));
                l.entry("lineItemGroup").or_insert(Value::Null);
                l.entry("id").or_insert_with(|| json!(format!("gid://shopify/LineItem/{num}{:02}", i + 1)));
                let q = l.get("quantity").and_then(Value::as_i64).unwrap_or(1);
                let price = money(l.get("priceSet").and_then(|p| p.pointer("/shopMoney/amount"))).or_else(|| money(l.get("originalUnitPriceSet").and_then(|p| p.pointer("/shopMoney/amount")))).or_else(|| money(l.get("price"))).unwrap_or(0.0);
                // The variant and its product, from the store's productVariants (`productId` or `product { id }`).
                let vid = l.remove("variantId").or_else(|| l.get("variant").and_then(|v| v.get("id")).cloned()).filter(|v| v.is_string());
                let variant = vid.as_ref().and_then(Value::as_str).and_then(|v| self.find_ref(v).ok());
                if let Some(v) = &vid {
                    l.entry("variant").or_insert_with(|| json!({ "id": v }));
                }
                let pid = variant.and_then(|v| v.get("productId").or_else(|| v.pointer("/product/id"))).cloned().or_else(|| l.get("product").and_then(|p| p.get("id")).cloned());
                let product = pid.as_ref().and_then(Value::as_str).and_then(|p| self.find_ref(p).ok());
                if let Some(p) = &pid {
                    l.entry("product").or_insert_with(|| json!({ "id": p }));
                }
                l.entry("variant").or_insert(Value::Null);
                l.entry("product").or_insert(Value::Null);
                if let Some(sku) = variant.and_then(|v| s(v, "sku")) {
                    l.entry("sku").or_insert(sku);
                }
                l.entry("sku").or_insert(Value::Null);
                l.entry("vendor").or_insert_with(|| product.and_then(|p| s(p, "vendor")).unwrap_or(Value::Null));
                if let Some(t) = l.get("title").cloned() {
                    l.entry("name").or_insert(t);
                }
                // A custom line does not require shipping [V l3-orders p-fields]; a variant's line follows the variant
                // when the store says, else false as lsf 0.3.0 answers.
                let ship = variant.and_then(|v| s(v, "requiresShipping").or_else(|| v.pointer("/inventoryItem/requiresShipping").cloned())).unwrap_or(json!(false));
                l.entry("requiresShipping").or_insert(ship);
                l.entry("currentQuantity").or_insert(json!(q));
                let unit = money_bag(price, &cur, &pres);
                l.entry("originalUnitPriceSet").or_insert(unit);
                l.entry("originalTotalSet").or_insert_with(|| money_bag(price * q as f64, &cur, &pres));
                lines_total += price * q as f64;
                qty += q;
                tax += tax_of(&Value::Object(l.clone()));
            }
        }
        // Addresses.
        for k in ["shippingAddress", "billingAddress"] {
            let a = m.get(k).filter(|a| a.is_object()).map(|a| mailing_address(a, &mut unknown)).unwrap_or(Value::Null);
            m.insert(k.into(), a);
        }
        // Shipping lines: the first is `shippingLine` [doc Order.shippingLine].
        let mut shipping = 0.0;
        let mut ship_lines = m.get("shippingLines").and_then(Value::as_array).cloned().unwrap_or_default();
        for sl in ship_lines.iter_mut().filter_map(Value::as_object_mut) {
            let p = money(sl.get("priceSet").or_else(|| sl.get("originalPriceSet")).and_then(|p| p.pointer("/shopMoney/amount")).or_else(|| sl.get("price"))).unwrap_or(0.0);
            shipping += p;
            sl.entry("originalPriceSet").or_insert_with(|| money_bag(p, &cur, &pres));
            sl.entry("discountedPriceSet").or_insert_with(|| money_bag(p, &cur, &pres));
            tax += tax_of(&Value::Object(sl.clone()));
        }
        m.entry("shippingLine").or_insert_with(|| ship_lines.first().cloned().unwrap_or(Value::Null));
        m.insert("shippingLines".into(), Value::Array(ship_lines));
        // The discount code: its text, the list, the amount (fixed, a percentage of the lines, or the shipping).
        let (mut code, mut item_discount, mut ship_discount) = (Value::Null, 0.0, 0.0);
        if let Some(d) = input.get("discountCode").filter(|d| d.is_object()) {
            if let Some(f) = d.get("itemFixedDiscountCode") {
                code = f.get("code").cloned().unwrap_or(Value::Null);
                item_discount = money(f.pointer("/amountSet/shopMoney/amount")).unwrap_or(0.0).min(lines_total);
            } else if let Some(f) = d.get("itemPercentageDiscountCode") {
                code = f.get("code").cloned().unwrap_or(Value::Null);
                item_discount = cents(lines_total * money(f.get("percentage")).unwrap_or(0.0) / 100.0);
            } else if let Some(f) = d.get("freeShippingDiscountCode") {
                code = f.get("code").cloned().unwrap_or(Value::Null);
                ship_discount = shipping;
            }
            m.insert("discountCode".into(), code.clone());
        }
        m.entry("discountCode").or_insert(Value::Null);
        m.entry("discountCodes").or_insert_with(|| if code.is_null() { json!([]) } else { json!([code]) });
        let discounts = item_discount + ship_discount;
        let subtotal = lines_total - item_discount;
        let included = input.get("taxesIncluded").and_then(Value::as_bool).unwrap_or(false);
        let total = subtotal + shipping - ship_discount + if included { 0.0 } else { tax };
        // Transactions: what was received, the gateways [V l3-orders p-fields: none -> []].
        let txs = m.get("transactions").and_then(Value::as_array).cloned().unwrap_or_default();
        let ok = |t: &Value, kinds: &[&str]| kinds.contains(&t.get("kind").and_then(Value::as_str).unwrap_or("SALE")) && t.get("status").and_then(Value::as_str).unwrap_or("SUCCESS") == "SUCCESS";
        let received: f64 = txs.iter().filter(|t| ok(t, &["SALE", "CAPTURE"])).filter_map(|t| money(t.pointer("/amountSet/shopMoney/amount")).or_else(|| money(t.get("amount")))).sum();
        let mut gateways: Vec<Value> = vec![];
        for g in txs.iter().filter_map(|t| t.get("gateway")) {
            if !gateways.contains(g) {
                gateways.push(g.clone());
            }
        }
        // financialStatus as given, else derived from the transactions [doc OrderCreateOrderInput.financialStatus].
        let status = input.get("financialStatus").cloned().unwrap_or_else(|| {
            json!(if received > 0.0 && received + 0.005 >= total {
                "PAID"
            } else if received > 0.0 {
                "PARTIALLY_PAID"
            } else if txs.iter().any(|t| ok(t, &["AUTHORIZATION"])) {
                "AUTHORIZED"
            } else {
                "PENDING"
            })
        });
        let entries = [
            ("currencyCode", cur.clone()),
            ("presentmentCurrencyCode", pres.clone()),
            ("subtotalPriceSet", money_bag(subtotal, &cur, &pres)),
            ("currentSubtotalPriceSet", money_bag(subtotal, &cur, &pres)),
            ("totalPriceSet", money_bag(total, &cur, &pres)),
            ("currentTotalPriceSet", money_bag(total, &cur, &pres)),
            ("totalShippingPriceSet", money_bag(shipping, &cur, &pres)),
            ("totalDiscountsSet", money_bag(discounts, &cur, &pres)),
            ("currentTotalDiscountsSet", money_bag(discounts, &cur, &pres)),
            ("totalTaxSet", money_bag(tax, &cur, &pres)),
            ("currentTotalTaxSet", money_bag(tax, &cur, &pres)),
            ("totalReceivedSet", money_bag(received, &cur, &pres)),
            ("totalOutstandingSet", money_bag((total - received).max(0.0), &cur, &pres)),
            ("subtotalLineItemsQuantity", json!(qty)),
            ("currentSubtotalLineItemsQuantity", json!(qty)),
            ("taxesIncluded", json!(included)),
            ("displayFinancialStatus", status),
            // fullyPaid follows the money received [V l3-orders p-fields: PAID with no transaction, fullyPaid false].
            ("fullyPaid", json!(received + 0.005 >= total)),
            ("paymentGatewayNames", Value::Array(gateways)),
            ("transactions", Value::Array(txs)),
            ("test", json!(false)),
            ("processedAt", json!(now)),
            ("riskLevel", json!("LOW")),
            ("risk", json!({ "assessments": [] })),
            ("customAttributes", json!([])),
            ("customer", Value::Null),
            ("email", Value::Null),
            ("phone", Value::Null),
            ("note", Value::Null),
            ("closed", json!(false)),
            ("closedAt", Value::Null),
            ("cancelledAt", Value::Null),
            ("cancelReason", Value::Null),
            ("confirmed", json!(true)),
            ("fulfillments", json!([])),
            ("refunds", json!([])),
            ("returnStatus", json!("NO_RETURN")),
            ("lineItems", json!([])),
        ];
        for (k, v) in entries {
            // No currency anywhere (input, lines, shop): left out, so a read of it is reported.
            if k.ends_with("urrencyCode") && v.is_null() {
                continue;
            }
            m.entry(k).or_insert(v);
        }
        if let Some(name) = s(&Value::Object(m.clone()), "name").and_then(|v| v.as_str().map(str::to_string)) {
            let digits: String = name.chars().filter(char::is_ascii_digit).collect();
            if let Ok(nb) = digits.parse::<i64>() {
                m.entry("number").or_insert(json!(nb));
            }
        }
        (o, unknown)
    }

    fn find_mut(&mut self, id: &str) -> Result<&mut Value> {
        let hit = |r: &&mut Value| r.get("id").and_then(Value::as_str) == Some(id);
        match self.customers.iter_mut().chain(self.orders.iter_mut()).chain(self.others.iter_mut()).find(hit) {
            Some(r) => Ok(r),
            None => error(format!("no resource {id}")),
        }
    }

    /// Admin `tagsAdd`: adds the tags the resource lacks, trimmed, compared without case ([`clean_tags`]; lsf 0.3.0
    /// does the same); updatedAt moves only when one was added [I]. The write records the tags before (`had`).
    fn tags_add_impl(&mut self, id: &str, tags: &[Value]) -> Result<Value> {
        let now = self.now.clone();
        let r = self.find_mut(id)?;
        let have: Vec<Value> = r.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
        let added: Vec<Value> = clean_tags(tags).into_iter().filter(|t| !have.iter().any(|h| same_tag(h, t))).collect();
        if !added.is_empty() {
            let m = r.as_object_mut().expect("a resource is an object");
            let mut all = have.clone();
            all.extend(added.iter().cloned());
            m.insert("tags".into(), Value::Array(all));
            m.insert("updatedAt".into(), json!(now));
        }
        self.writes.push(json!({ "at": now, "op": "tagsAdd", "id": id, "tags": tags, "added": added, "had": have }));
        Ok(json!({ "node": { "id": id }, "userErrors": [] }))
    }

    /// Admin `tagsRemove`: removes the tags the resource has; a tag it lacks is no error [doc]; updatedAt moves
    /// only when one was removed [I].
    fn tags_remove(&mut self, id: &str, tags: &[Value]) -> Result<Value> {
        let now = self.now.clone();
        let r = self.find_mut(id)?;
        let have: Vec<Value> = r.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
        let gone = clean_tags(tags);
        let hit = |t: &Value| gone.iter().any(|g| same_tag(g, t));
        let kept: Vec<Value> = have.iter().filter(|t| !hit(t)).cloned().collect();
        if kept.len() != have.len() {
            let m = r.as_object_mut().expect("a resource is an object");
            m.insert("tags".into(), Value::Array(kept));
            m.insert("updatedAt".into(), json!(now));
        }
        let removed: Vec<Value> = have.iter().filter(|t| hit(t)).cloned().collect();
        self.writes.push(json!({ "at": now, "op": "tagsRemove", "id": id, "tags": tags, "removed": removed, "had": have }));
        Ok(json!({ "node": { "id": id }, "userErrors": [] }))
    }

    /// The definition of `ns.key` for an owner: a definition names its ownerType (none: any owner, the older
    /// fixtures' customer definitions).
    fn definition_of(&self, owner: &str, ns: &str, key: &str) -> Option<&Value> {
        let ot = owner_type(gid_type(owner).unwrap_or(""));
        self.definitions.iter().find(|d| {
            let s = |k: &str| d.get(k).and_then(Value::as_str);
            s("namespace") == Some(ns) && s("key") == Some(key) && s("ownerType").is_none_or(|o| o == ot)
        })
    }

    /// Admin `metafieldDefinitionCreate(definition)` -> { createdDefinition { id }, userErrors }: a key in use for the
    /// owner type is TAKEN, with the store's text [V lsf 0.3.0, 2026-11-22].
    fn definition_create(&mut self, d: &Value) -> Result<Value> {
        let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let (ns, key, ot) = (s("namespace"), s("key"), s("ownerType"));
        let taken = self.definitions.iter().any(|x| {
            let g = |k: &str| x.get(k).and_then(Value::as_str);
            g("namespace") == Some(&ns) && g("key") == Some(&key) && g("ownerType").is_none_or(|o| o == ot)
        });
        if taken {
            let ty = OWNER_TYPES.iter().find(|(_, o)| *o == ot).map_or(ot.as_str(), |(t, _)| t);
            let msg = format!("Key is in use for {ty} metafields on the '{ns}' namespace.");
            return Ok(json!({ "createdDefinition": null, "userErrors": [{ "code": "TAKEN", "field": ["definition", "key"], "message": msg }] }));
        }
        let id = format!("gid://shopify/MetafieldDefinition/{}", self.definitions.len() + 1);
        let mut def = d.clone();
        def["id"] = json!(id);
        self.definitions.push(def);
        self.writes.push(json!({ "at": self.now, "op": "metafieldDefinitionCreate", "id": id, "key": format!("{ns}.{key}") }));
        Ok(json!({ "createdDefinition": { "id": id }, "userErrors": [] }))
    }

    /// Admin `metafieldsSet`: a definition refuses a type not its own (INVALID_TYPE) and a number_integer value that
    /// is not an integer (INVALID_VALUE), with the store's texts [V lsf 0.3.0, 2026-11-22]; a value its regex does
    /// not match (INVALID_VALUE).
    fn metafields_set_impl(&mut self, items: &[Value]) -> Result<Value> {
        let mut user_errors = vec![];
        for (n, m) in items.iter().enumerate() {
            let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (ns, key, value) = (s("namespace"), s("key"), m.get("value").cloned().unwrap_or(Value::Null));
            let def = self.definition_of(&s("ownerId"), &ns, &key);
            let def_type = def.and_then(|d| d.get("type")).and_then(Value::as_str).unwrap_or("").to_string();
            let given = s("type");
            if !def_type.is_empty() && !given.is_empty() && given != def_type {
                let msg = format!("Type '{given}' must be consistent with the definition's type: '{def_type}'.");
                user_errors.push(json!({ "field": ["metafields", n.to_string(), "type"], "message": msg, "code": "INVALID_TYPE" }));
                continue;
            }
            let ty_now = if given.is_empty() { def_type.as_str() } else { given.as_str() };
            if ty_now == "number_integer" && crate::js_string(&value).trim().parse::<i64>().is_err() {
                user_errors.push(json!({ "field": ["metafields", n.to_string(), "value"], "message": "Value must be an integer.", "code": "INVALID_VALUE" }));
                continue;
            }
            // The other typed values, refused with lsf 0.3.0's texts (l4-customers H6, c04 on lsf): boolean, date, json
            // and list.* (valid JSON; lsf adds its parser's detail in brackets, not reproduced) [I: as lsf].
            let text = crate::js_string(&value);
            let bad = match ty_now {
                "boolean" if !matches!(text.trim(), "true" | "false") => Some("Value must be true or false.".to_string()),
                "date" if !regex::Regex::new(r"^\d{4}-\d{2}-\d{2}$").expect("a valid pattern").is_match(text.trim()) => Some("Value must be in YYYY-MM-DD format.".to_string()),
                t if (t == "json" || t.starts_with("list.")) && serde_json::from_str::<Value>(&text).is_err() => Some(format!("Value is invalid JSON: unexpected token at '{text}'")),
                _ => None,
            };
            if let Some(msg) = bad {
                user_errors.push(json!({ "field": ["metafields", n.to_string(), "value"], "message": msg, "code": "INVALID_VALUE" }));
                continue;
            }
            if let Some(re) = def.and_then(|d| d.get("regex")).and_then(Value::as_str).filter(|r| !r.is_empty()) {
                let re = regex::Regex::new(re).map_err(|e| crate::FlowError::Error(format!("definition regex: {e}")))?;
                if !re.is_match(&crate::js_string(&value)) {
                    user_errors.push(json!({ "code": "INVALID_VALUE", "message": "Value does not match the regular expression", "field": [ns, key] }));
                    continue;
                }
            }
            let (now, semantics) = (self.now.clone(), self.semantics);
            let owner = s("ownerId");
            let r = self.find_mut(&owner)?.as_object_mut().expect("a resource is an object");
            let ty = m.get("type").filter(|t| !t.is_null()).cloned().unwrap_or(json!("single_line_text_field"));
            let mfs = r.entry("metafields").or_insert_with(|| json!({}));
            if let Value::Object(mm) = mfs {
                mm.insert(format!("{ns}.{key}"), json!({ "value": value, "type": ty }));
            }
            if semantics == Semantics::Store {
                r.insert("updatedAt".into(), json!(now));
            }
            self.writes.push(json!({ "at": now, "op": "metafieldsSet", "id": owner, "key": format!("{ns}.{key}"), "value": value }));
        }
        Ok(json!({ "userErrors": user_errors }))
    }

    /// Admin `metafieldsDelete(metafields: [{ ownerId, namespace, key }])` -> { deletedMetafields, userErrors }: a
    /// metafield the owner lacks gives null in deletedMetafields [doc].
    fn metafields_delete(&mut self, items: &[Value]) -> Result<Value> {
        let mut deleted = vec![];
        for m in items {
            let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (owner, k) = (s("ownerId"), format!("{}.{}", s("namespace"), s("key")));
            let now = self.now.clone();
            let r = self.find_mut(&owner)?;
            let gone = r.get_mut("metafields").and_then(Value::as_object_mut).and_then(|mm| mm.remove(&k)).is_some();
            if gone {
                self.writes.push(json!({ "at": now, "op": "metafieldsDelete", "id": owner, "key": k }));
                deleted.push(json!({ "ownerId": owner, "namespace": s("namespace"), "key": s("key") }));
            } else {
                deleted.push(Value::Null);
            }
        }
        Ok(json!({ "deletedMetafields": deleted, "userErrors": [] }))
    }

    /// `customerCreate(input)`: a new customer; the input's `id`, when given, is kept (so a scenario names it the
    /// same on every store).
    fn customer_create(&mut self, input: &Value) -> Result<Value> {
        let id = input.get("id").and_then(Value::as_str).map_or_else(|| format!("gid://shopify/Customer/{}", 9_000_000 + self.customers.len()), str::to_string);
        let mut c = with_defaults(input, json!({ "tags": [], "metafields": {}, "createdAt": self.now, "updatedAt": self.now }));
        c["id"] = json!(id);
        if let Some(Value::Array(mfs)) = input.get("metafields") {
            let mut mm = Map::new();
            for m in mfs {
                let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                mm.insert(format!("{}.{}", s("namespace"), s("key")), json!({ "value": m["value"], "type": m.get("type").cloned().unwrap_or(json!("single_line_text_field")) }));
            }
            c["metafields"] = Value::Object(mm);
        }
        // `addresses` ({ countryCode, ... }): the first is the default address, its country as countryCodeV2
        // [doc: CustomerInput.addresses, Customer.defaultAddress; lsf 0.3.0 does the same]; none: null.
        // A `country` name gives its code from the table [V l4 c01: defaultAddress Canada/CA]; one it lacks is reported.
        let first = input.get("addresses").and_then(Value::as_array).and_then(|a| a.first()).cloned();
        let mut unknown = vec![];
        let now = self.now.clone();
        let shop = self.others.iter().find(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Shop")).cloned().unwrap_or(json!({}));
        if let Some(m) = c.as_object_mut() {
            if let Some(a) = first.filter(Value::is_object) {
                m.insert("defaultAddress".into(), mailing_address(&a, &mut unknown));
            }
            m.remove("addresses");
            m.insert("tags".into(), Value::Array(clean_tags(m.get("tags").and_then(Value::as_array).map_or(&[][..], Vec::as_slice))));
            // Shopify's new-customer defaults [V fixtures/stress/l4-customers/runs/c01.stepruns.json: amountSpent 0.0,
            // numberOfOrders 0, DISABLED, NOT_SUBSCRIBED/SINGLE_OPT_IN, verifiedEmail, taxExempt false, canDelete,
            // NEVER_SUBSCRIBED, displayName]; the locale is the shop's (`primaryLocale`), else `en` as lsf 0.3.0.
            let s = |k: &str| m.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string);
            let names: Vec<String> = [s("firstName"), s("lastName")].into_iter().flatten().collect();
            let display = if names.is_empty() { s("email").or_else(|| s("phone")).unwrap_or_default() } else { names.join(" ") };
            let email = s("email");
            let consent = |given: Option<&Value>, sms: bool| {
                let mut v = given.filter(|g| g.is_object()).cloned().unwrap_or_else(|| json!({ "marketingState": "NOT_SUBSCRIBED", "marketingOptInLevel": "SINGLE_OPT_IN", "consentUpdatedAt": null }));
                if let Value::Object(cm) = &mut v {
                    cm.entry("marketingOptInLevel").or_insert(json!("SINGLE_OPT_IN"));
                    let given_state = cm.get("marketingState").is_some_and(|x| x != "NOT_SUBSCRIBED");
                    cm.entry("consentUpdatedAt").or_insert(if given_state { json!(now) } else { Value::Null });
                    if sms {
                        cm.entry("consentCollectedFrom").or_insert(json!("OTHER"));
                    }
                }
                v
            };
            let email_consent = if email.is_some() { consent(m.get("emailMarketingConsent"), false) } else { Value::Null };
            let sms_consent = if s("phone").is_some() { consent(m.get("smsMarketingConsent"), true) } else { Value::Null };
            let defaults = [
                ("amountSpent", json!({ "amount": 0.0, "currencyCode": shop.get("currencyCode").cloned().unwrap_or(json!("USD")) })),
                ("numberOfOrders", json!("0")),
                ("state", json!("DISABLED")),
                ("locale", shop.get("primaryLocale").cloned().unwrap_or(json!("en"))),
                ("verifiedEmail", json!(true)),
                ("taxExempt", json!(false)),
                ("displayName", json!(display)),
                ("validEmailAddress", json!(email.as_deref().is_some_and(|e| e.contains('@') && e.rsplit('@').next().is_some_and(|d| d.contains('.'))))),
                ("canDelete", json!(true)),
                ("productSubscriberStatus", json!("NEVER_SUBSCRIBED")),
                ("lastOrder", Value::Null),
                ("note", Value::Null),
                ("defaultAddress", Value::Null),
            ];
            for (k, v) in defaults {
                if m.get(k).is_none_or(|x| x.is_null()) {
                    m.insert(k.into(), v);
                }
            }
            // The consents as given, completed (opt-in level, the time consent was given, sms's source).
            m.insert("emailMarketingConsent".into(), email_consent);
            m.insert("smsMarketingConsent".into(), sms_consent);
        }
        for u in unknown {
            self.warnings.borrow_mut().push(format!("not covered: country \"{u}\" is not in the fixture store's country table (countryCodeV2 left null)"));
        }
        self.customers.push(c.clone());
        let tags = c.get("tags").cloned().unwrap_or_else(|| json!([]));
        self.writes.push(json!({ "at": self.now, "op": "customerCreate", "id": id, "tags": tags }));
        Ok(json!({ "customer": c, "userErrors": [] }))
    }

    /// `<type>Update`: the simple fields `note`, `status` (and customerUpdate's email, with the semantics profile's
    /// rule); updatedAt moves when one changed. The input is `input`, `<type>` or the variables themselves.
    fn field_update(&mut self, name: &str, vars: &Value) -> Result<Value> {
        let ty = name.strip_suffix("Update").unwrap_or(name);
        let mut input = vars.get("input").or_else(|| vars.get(ty)).unwrap_or(vars).clone();
        // draftOrderUpdate(id, input), companyUpdate(companyId, input): the id beside the input.
        let beside = vars.get("id").or_else(|| vars.get(format!("{ty}Id").as_str()));
        if let (Some(id), Some(m)) = (beside.filter(|_| input.get("id").is_none()), input.as_object_mut()) {
            m.insert("id".into(), id.clone());
        }
        let id = input.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        // Product title and vendor, customer tags (the list replaced): wave 6's production writes (oracle/wave6/prod).
        let allowed: &[&str] = match ty {
            "customer" => &["id", "note", "email", "tags"],
            "order" => &["id", "note", "status", "customAttributes"],
            "product" => &[
                "id", "note", "status", "templateSuffix", "descriptionHtml", "collectionsToJoin", "collectionsToLeave", "title", "vendor",
            ],
            _ => &["id", "note", "status"],
        };
        if let Some(k) = input.as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !allowed.contains(&k.as_str())) {
            return crate::not_covered(format!("{name}: field {k} on the fixture store"));
        }
        if ty == "customer" && input.get("email").is_some() {
            self.customer_update(&input)?;
        }
        let now = self.now.clone();
        let r = self.find_mut(&id)?;
        let mut changed = false;
        // The values before, for the triggers a change fires (product_status_updated's oldStatus).
        let mut old = serde_json::Map::new();
        // A product's collections: collectionsToJoin / collectionsToLeave, lists of collection ids [doc ProductUpdateInput].
        if let Some(Value::Array(join)) = input.get("collectionsToJoin") {
            let mut cs = r.get("collections").and_then(Value::as_array).cloned().unwrap_or_default();
            for id in join {
                if !cs.iter().any(|c| c.get("id") == Some(id)) {
                    cs.push(json!({ "id": id }));
                    changed = true;
                }
            }
            r["collections"] = Value::Array(cs);
        }
        if let Some(Value::Array(leave)) = input.get("collectionsToLeave") {
            let mut cs = r.get("collections").and_then(Value::as_array).cloned().unwrap_or_default();
            let n = cs.len();
            cs.retain(|c| !leave.iter().any(|id| c.get("id") == Some(id)));
            changed |= cs.len() != n;
            r["collections"] = Value::Array(cs);
        }
        for k in ["note", "status", "customAttributes", "templateSuffix", "descriptionHtml", "title", "vendor", "tags"] {
            if let Some(v) = input.get(k) {
                if r.get(k) != Some(v) {
                    old.insert(k.into(), r.get(k).cloned().unwrap_or(Value::Null));
                    r[k] = v.clone();
                    changed = true;
                }
            }
        }
        if changed {
            r["updatedAt"] = json!(now);
        }
        let out = r.clone();
        self.writes.push(json!({ "at": now, "op": name, "id": id, "input": input, "old": old }));
        Ok(json!({ ty: out, "userErrors": [] }))
    }

    /// The list a search runs on: customers, orders, or the other resources of one type (Get data's root fields).
    fn search_list(&self, kind: &str) -> Option<Vec<&Value>> {
        match kind {
            "customers" => Some(self.customers.iter().collect()),
            "orders" => Some(self.orders.iter().collect()),
            _ => {
                let ty = OTHERS.iter().find(|(k, _)| *k == kind)?.1;
                Some(self.others.iter().filter(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some(ty)).collect())
            }
        }
    }

    /// Get data's search on the fixture store: the list of root `kind` searched by [`crate::search::search`] (the
    /// grammar, the fields per root, what fails and what is ignored are there); its warnings join the run's.
    fn search_in(&self, kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64) -> Result<Vec<Value>> {
        let Some(list) = self.search_list(kind) else { return crate::not_covered(format!("search on {kind} on the fixture store")) };
        let variants = self.search_list("productVariants").unwrap_or_default();
        let found = crate::search::search(list, &variants, kind, query, sort_key, reverse, first, time::parse(&self.now).unwrap_or(0))?;
        self.warnings.borrow_mut().extend(found.warnings);
        Ok(found.items)
    }

    /// A resource as a selection asks it: metafields as a list of { namespace, key, value, type } (`nodes` when the
    /// selection asks a connection), `__typename` from the GID.
    /// A nested object whose `id` names a resource the store holds (a line's `product { id }`, an order's
    /// `customer { id }`, a variant's `product`) is read from that record, the nested object's own keys kept beside
    /// it: Admin answers the live resource [V l3-orders p-fields: a line's product.tags; l5 p12: the inventory
    /// trigger's product]. `legacyResourceId` is the GID's number, as a text (UnsignedInt64 in Admin's JSON) [doc].
    fn project_sel(&self, v: &Value, sel: &[crate::graphql::Field]) -> Value {
        match v {
            Value::Array(a) => Value::Array(a.iter().map(|x| self.project_sel(x, sel)).collect()),
            Value::Object(o0) => {
                let wants_more = sel.iter().any(|f| f.name != "id" && f.name != "__typename" && f.name != "legacyResourceId");
                let stored = o0.get("id").and_then(Value::as_str).filter(|_| wants_more).and_then(|id| self.find_ref(id).ok().cloned().or_else(|| self.find_nested(id)));
                let merged;
                let o = match stored {
                    Some(Value::Object(mut r)) => {
                        for (k, x) in o0 {
                            r.entry(k.clone()).or_insert_with(|| x.clone());
                        }
                        merged = r;
                        &merged
                    }
                    _ => o0,
                };
                let mut out = Map::new();
                for f in sel {
                    let mut x = o.get(&f.name).cloned().unwrap_or(Value::Null);
                    // `__typename`: as the record states it (a union value without an id: PurchasingCompany, a
                    // discount), else from the GID.
                    if f.name == "__typename" && !x.is_string() {
                        x = o.get("id").and_then(Value::as_str).and_then(gid_type).map_or(Value::Null, |t| json!(t));
                    }
                    if f.name == "legacyResourceId" && x.is_null() {
                        x = legacy_id(o.get("id")).map_or(Value::Null, |n| json!(n));
                    }
                    // An inventory level's `available`: its quantity named available (l5-inventory H4) [V l5 p12:
                    // "levels=Shop location:100"; doc InventoryLevel.quantities(names:)].
                    if f.name == "available" && x.is_null() {
                        if let Some(q) = o.get("quantities").and_then(Value::as_array).and_then(|l| l.iter().find(|q| q.get("name").and_then(Value::as_str) == Some("available"))) {
                            x = q.get("quantity").cloned().unwrap_or(Value::Null);
                        }
                    }
                    // A customer's displayName: the names, else the email [V l4 c01; lsf 0.3.0 the same].
                    if f.name == "displayName" && x.is_null() && o.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Customer") {
                        let s = |k: &str| o.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
                        let names: Vec<String> = [s("firstName"), s("lastName")].into_iter().flatten().collect();
                        x = if names.is_empty() { s("email").map_or(Value::Null, |e| json!(e)) } else { json!(names.join(" ")) };
}

                    // `metafield(namespace:, key:)` (a metafield variable's alias): the one entry, or null.
                    if f.name == "metafield" {
                        let arg = |k: &str| f.args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                        let (ns, key) = (arg("namespace"), arg("key"));
                        x = o.get("metafields").and_then(|m| m.get(format!("{ns}.{key}"))).map_or(Value::Null, |mf| {
                            json!({ "namespace": ns, "key": key, "value": mf.get("value").cloned().unwrap_or(Value::Null), "type": mf.get("type").cloned().unwrap_or(Value::Null) })
                        });
                    }
                    if f.name == "metafields" {
                        if let Value::Object(mm) = &x {
                            x = Value::Array(mm.iter().map(|(nk, mf)| {
                                let (ns, key) = nk.split_once('.').unwrap_or((nk.as_str(), ""));
                                json!({ "namespace": ns, "key": key, "value": mf.get("value").cloned().unwrap_or(Value::Null), "type": mf.get("type").cloned().unwrap_or(Value::Null) })
                            }).collect());
                        }
                    }
                    if let Some(sub) = &f.sub {
                        x = match sub.iter().find(|s| s.name == "nodes") {
                            Some(nodes) if x.is_array() => json!({ "nodes": self.project_sel(&x, nodes.sub.as_deref().unwrap_or(&[])) }),
                            _ if x.is_null() => Value::Null,
                            _ => self.project_sel(&x, sub),
                        };
                    }
                    out.insert(f.alias.clone(), x);
                }
                Value::Object(out)
            }
            x => x.clone(),
        }
    }
}

impl FixtureStore {
    /// `fulfillmentOrderHold(id, fulfillmentHold)`: the fulfillment order goes ON_HOLD with the hold; its order shows
    /// displayFulfillmentStatus ON_HOLD when all of its fulfillment orders are on hold [doc: FulfillmentOrderHold,
    /// OrderDisplayFulfillmentStatus]; a fulfillment order not OPEN is a userError [I].
    fn fulfillment_order_hold(&mut self, vars: &Value) -> Result<Value> {
        let id = vars.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let now = self.now.clone();
        let hold = vars.get("fulfillmentHold").cloned().unwrap_or(json!({}));
        let Some(o) = self.orders.iter_mut().find(|o| o.get("fulfillmentOrders").and_then(Value::as_array).is_some_and(|l| l.iter().any(|f| f["id"] == json!(id)))) else {
            return error(format!("no fulfillment order {id}"));
        };
        let fos = o["fulfillmentOrders"].as_array_mut().expect("a list");
        let fo = fos.iter_mut().find(|f| f["id"] == json!(id)).expect("just found");
        if fo["status"] != "OPEN" {
            return Ok(json!({ "fulfillmentOrder": null, "userErrors": [{ "field": ["id"], "message": format!("The fulfillment order's status is {}", fo["status"].as_str().unwrap_or("")) }] }));
        }
        fo["status"] = json!("ON_HOLD");
        let mut h = json!({ "reason": hold.get("reason").cloned().unwrap_or(json!("OTHER")) });
        if let Some(n) = hold.get("reasonNotes") {
            h["reasonNotes"] = n.clone();
        }
        match fo.get_mut("fulfillmentHolds").and_then(Value::as_array_mut) {
            Some(l) => l.push(h),
            None => fo["fulfillmentHolds"] = json!([h]),
        }
        let answer = json!({ "id": fo["id"], "status": fo["status"] });
        if fos.iter().all(|f| f["status"] == "ON_HOLD") {
            o["displayFulfillmentStatus"] = json!("ON_HOLD");
        }
        o["updatedAt"] = json!(now);
        self.writes.push(json!({ "at": now, "op": "fulfillmentOrderHold", "id": id, "fulfillmentHold": hold }));
        Ok(json!({ "fulfillmentOrder": answer, "userErrors": [] }))
    }

    /// The order holding a fulfillment order, and the fulfillment order's index there.
    fn fulfillment_order_at(&mut self, id: &str) -> Option<(usize, usize)> {
        self.orders.iter().enumerate().find_map(|(i, o)| o.get("fulfillmentOrders").and_then(Value::as_array).and_then(|l| l.iter().position(|f| f["id"] == json!(id))).map(|k| (i, k)))
    }

    /// fulfillmentOrderReleaseHold(id): an ON_HOLD fulfillment order is OPEN again, its holds gone [doc]; another
    /// status answers a userError [I: the store's text].
    fn fulfillment_order_release(&mut self, vars: &Value) -> Result<Value> {
        let id = vars.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let now = self.now.clone();
        let Some((i, k)) = self.fulfillment_order_at(&id) else { return error(format!("no fulfillment order {id}")) };
        let o = &mut self.orders[i];
        let fo = &mut o["fulfillmentOrders"][k];
        if fo["status"] != "ON_HOLD" {
            return Ok(json!({ "fulfillmentOrder": null, "userErrors": [{ "field": ["id"], "message": format!("The fulfillment order's status is {}", fo["status"].as_str().unwrap_or("")) }] }));
        }
        fo["status"] = json!("OPEN");
        fo["fulfillmentHolds"] = json!([]);
        let answer = json!({ "id": fo["id"], "status": "OPEN" });
        if o["displayFulfillmentStatus"] == "ON_HOLD" {
            o["displayFulfillmentStatus"] = json!("UNFULFILLED");
        }
        o["updatedAt"] = json!(now);
        self.writes.push(json!({ "at": now, "op": "fulfillmentOrderReleaseHold", "id": id }));
        Ok(json!({ "fulfillmentOrder": answer, "userErrors": [] }))
    }

    /// fulfillmentCreate(fulfillment: { lineItemsByFulfillmentOrder: [{ fulfillmentOrderId }] }): each named
    /// fulfillment order fulfilled whole (CLOSED), a fulfillment on its order; the order FULFILLED when all are closed
    /// [doc; I: lines and quantities not modelled].
    fn fulfillment_create(&mut self, vars: &Value) -> Result<Value> {
        let by = vars.pointer("/fulfillment/lineItemsByFulfillmentOrder").cloned().unwrap_or(Value::Null);
        let ids: Vec<String> = match by {
            Value::Array(l) => l.iter().filter_map(|x| x.get("fulfillmentOrderId").and_then(Value::as_str).map(str::to_string)).collect(),
            Value::Object(_) => by.get("fulfillmentOrderId").and_then(Value::as_str).map(str::to_string).into_iter().collect(),
            _ => vec![],
        };
        let now = self.now.clone();
        let fid = format!("gid://shopify/Fulfillment/{}", 8_000_000 + self.writes.len());
        for id in &ids {
            let Some((i, k)) = self.fulfillment_order_at(id) else { return error(format!("no fulfillment order {id}")) };
            let o = &mut self.orders[i];
            o["fulfillmentOrders"][k]["status"] = json!("CLOSED");
            let all = o["fulfillmentOrders"].as_array().is_some_and(|l| l.iter().all(|f| f["status"] == "CLOSED"));
            if all {
                o["displayFulfillmentStatus"] = json!("FULFILLED");
            }
            match o.get_mut("fulfillments").and_then(Value::as_array_mut) {
                Some(l) => l.push(json!({ "id": fid, "status": "SUCCESS", "createdAt": now, "updatedAt": now })),
                None => o["fulfillments"] = json!([{ "id": fid, "status": "SUCCESS", "createdAt": now, "updatedAt": now }]),
            }
            o["updatedAt"] = json!(now);
        }
        self.writes.push(json!({ "at": now, "op": "fulfillmentCreate", "id": fid, "vars": vars }));
        Ok(json!({ "fulfillment": { "id": fid, "status": "SUCCESS" }, "userErrors": [] }))
    }

    /// customerSet(input, identifier?): the customer the identifier (id, email or phone) or the input's id or email
    /// finds, updated with the input's simple fields; else created [doc customerSet; I: the fields kept].
    fn customer_set(&mut self, vars: &Value) -> Result<Value> {
        let input = vars.get("input").cloned().unwrap_or(json!({}));
        let ident = vars.get("identifier").cloned().unwrap_or(Value::Null);
        let pick = |k: &str| ident.get(k).or_else(|| input.get(k)).and_then(Value::as_str).map(str::to_string);
        let (id, email) = (pick("id"), pick("email"));
        let at = self.customers.iter().position(|c| id.as_deref().is_some_and(|i| c["id"] == json!(i)) || email.as_deref().is_some_and(|e| c.get("email").and_then(Value::as_str).is_some_and(|x| x.eq_ignore_ascii_case(e))));
        let Some(i) = at else { return self.customer_create(&input) };
        let now = self.now.clone();
        let c = &mut self.customers[i];
        for k in ["email", "firstName", "lastName", "phone", "note", "tags", "locale"] {
            if let Some(v) = input.get(k) {
                c[k] = v.clone();
            }
        }
        c["updatedAt"] = json!(now);
        let out = c.clone();
        self.writes.push(json!({ "at": now, "op": "customerSet", "id": out["id"], "vars": vars }));
        Ok(json!({ "customer": out, "userErrors": [] }))
    }

    /// The root fields answered by an evaluator rather than by id: `customerSegmentMembership(customerId,
    /// segmentIds)` (segment.rs, the store's `segments`) and `shopifyqlQuery(query)` (shopifyql.rs, its orders).
    fn analytics(&self, name: &str, arg: &dyn Fn(&str) -> Value) -> Result<Option<Value>> {
        let now = time::parse(&self.now).unwrap_or(0);
        match name {
            "customerSegmentMembership" => {
                let cid = arg("customerId");
                let customer = self.find_ref(cid.as_str().unwrap_or(""))?;
                let ids: Vec<Value> = match arg("segmentIds") {
                    Value::Array(a) => a,
                    v => vec![v],
                };
                let mut memberships = vec![];
                for id in ids {
                    let seg = self.find_ref(id.as_str().unwrap_or("")).map_err(|_| crate::FlowError::Error(format!("customerSegmentMembership: segment {id} does not exist")))?;
                    let q = seg.get("query").and_then(Value::as_str).unwrap_or("");
                    memberships.push(json!({ "segmentId": id, "isMember": crate::segment::member(q, customer, &self.orders, now)? }));
                }
                Ok(Some(json!({ "memberships": memberships })))
            }
            "shopifyqlQuery" => Ok(Some(crate::shopifyql::run(arg("query").as_str().unwrap_or(""), &self.orders, now)?)),
            _ => Ok(None),
        }
    }
}

impl Store for FixtureStore {
    fn semantics(&self) -> &'static str {
        self.semantics.name()
    }

    fn now(&self) -> String {
        self.now.clone()
    }

    fn set_now(&mut self, t: &str) {
        self.now = time::iso(t);
    }

    fn find(&self, id: &str) -> Result<Value> {
        self.find_ref(id).cloned().or_else(|e| self.find_nested(id).ok_or(e))
    }

    fn writes(&self) -> Vec<Value> {
        self.writes.clone()
    }

    fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.warnings.borrow_mut())
    }

    /// Get data's search ([`FixtureStore::search_in`]), at most 100 items.
    fn search(&mut self, kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64) -> Result<Vec<Value>> {
        if first > 100 {
            return error("Get data returns at most 100 items");
        }
        Ok(self.search_in(kind, query, sort_key, reverse, first)?.into_iter().map(decimals).collect())
    }

    /// The mutations the fixture store models: tagsAdd, tagsRemove, metafieldsSet, metafieldsDelete,
    /// customerCreate, orderCreate, and `<type>Update` on note/status (customerUpdate: note, email). Any other is
    /// not covered here and runs on lsf (`--store lsf:<url>`).
    fn mutate(&mut self, name: &str, vars: &Value) -> Result<Value> {
        let s = |k: &str| vars.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let l = |k: &str| vars.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        match name {
            "tagsAdd" => self.tags_add_impl(&s("id"), &l("tags")),
            "tagsRemove" => self.tags_remove(&s("id"), &l("tags")),
            "metafieldsSet" => self.metafields_set_impl(&l("metafields")),
            "metafieldsDelete" => self.metafields_delete(&l("metafields")),
            "metafieldDefinitionCreate" => self.definition_create(vars.get("definition").unwrap_or(&json!({}))),
            "customerCreate" => self.customer_create(vars.get("input").unwrap_or(&json!({}))),
            "orderCreate" => Ok(json!({ "order": self.order_create(vars.get("order").unwrap_or(&json!({})))?, "userErrors": [] })),
            "fulfillmentOrderHold" => self.fulfillment_order_hold(vars),
            "customerDelete" => {
                // customerDelete(input: { id }) -> deletedCustomerId [doc].
                let id = vars.pointer("/input/id").and_then(Value::as_str).unwrap_or("").to_string();
                let before = self.customers.len();
                self.customers.retain(|c| c.get("id").and_then(Value::as_str) != Some(id.as_str()));
                if self.customers.len() == before {
                    return Ok(json!({ "deletedCustomerId": null, "userErrors": [{ "field": ["id"], "message": "Customer does not exist" }] }));
                }
                self.writes.push(json!({ "at": self.now, "op": "customerDelete", "id": id }));
                Ok(json!({ "deletedCustomerId": id, "userErrors": [] }))
            }
            "fulfillmentOrderReleaseHold" => self.fulfillment_order_release(vars),
            "fulfillmentCreate" => self.fulfillment_create(vars),
            "urlRedirectCreate" => {
                // urlRedirectCreate(urlRedirect: { path, target }) [doc]: kept among the other resources.
                let r = vars.get("urlRedirect").cloned().unwrap_or(json!({}));
                let id = format!("gid://shopify/UrlRedirect/{}", self.others.len() + 1);
                let red = json!({ "id": id, "path": r.get("path").cloned().unwrap_or(Value::Null), "target": r.get("target").cloned().unwrap_or(Value::Null) });
                self.others.push(red.clone());
                self.writes.push(json!({ "at": self.now, "op": "urlRedirectCreate", "id": id, "vars": vars }));
                Ok(json!({ "urlRedirect": red, "userErrors": [] }))
            }
            "customerSet" => self.customer_set(vars),
            "orderMarkAsPaid" => {
                // orderMarkAsPaid(input: { id }): the order paid by a manual transaction for what was outstanding [doc
                // orderMarkAsPaid: "manually recording a payment transaction"; lsf 0.3.0 adds gateway `manual`].
                let id = vars.pointer("/input/id").and_then(Value::as_str).unwrap_or("").to_string();
                let now = self.now.clone();
                let o = self.find_mut(&id)?;
                o["displayFinancialStatus"] = json!("PAID");
                o["updatedAt"] = json!(now);
                if let Some(due) = money(o.pointer("/totalOutstandingSet/shopMoney/amount")) {
                    let cur = o.get("currencyCode").cloned().unwrap_or(Value::Null);
                    let pres = o.get("presentmentCurrencyCode").cloned().unwrap_or_else(|| cur.clone());
                    let tx = json!({ "kind": "SALE", "status": "SUCCESS", "gateway": "manual", "amountSet": money_bag(due, &cur, &pres), "processedAt": now });
                    match o.get_mut("transactions").and_then(Value::as_array_mut) {
                        Some(l) => l.push(tx),
                        None => o["transactions"] = json!([tx]),
                    }
                    match o.get_mut("paymentGatewayNames").and_then(Value::as_array_mut) {
                        Some(l) if !l.contains(&json!("manual")) => l.push(json!("manual")),
                        Some(_) => {}
                        None => o["paymentGatewayNames"] = json!(["manual"]),
                    }
                    let received = money(o.pointer("/totalReceivedSet/shopMoney/amount")).unwrap_or(0.0) + due;
                    o["totalReceivedSet"] = money_bag(received, &cur, &pres);
                    o["totalOutstandingSet"] = money_bag(0.0, &cur, &pres);
                    o["fullyPaid"] = json!(true);
                }
                let out = o.clone();
                self.writes.push(json!({ "at": self.now, "op": "orderMarkAsPaid", "id": id }));
                Ok(json!({ "order": out, "userErrors": [] }))
            }
            "orderCancel" => {
                // orderCancel(orderId, reason, refund, restock, notifyCustomer, staffNote): an async job on the store
                // [doc]; here at once: cancelledAt, cancelReason, closed [I].
                let id = s("orderId");
                let now = self.now.clone();
                let o = self.find_mut(&id)?;
                o["cancelledAt"] = json!(now);
                o["cancelReason"] = vars.get("reason").cloned().unwrap_or(Value::Null);
                o["closed"] = json!(true);
                o["closedAt"] = json!(now);
                o["updatedAt"] = json!(now);
                // Its open fulfillment orders closed; with `restock`, RESTOCKED (lsf 0.3.0, l3-orders L1) [I].
                if let Some(fos) = o.get_mut("fulfillmentOrders").and_then(Value::as_array_mut) {
                    for fo in fos.iter_mut().filter(|f| f["status"] == "OPEN" || f["status"] == "ON_HOLD") {
                        fo["status"] = json!("CLOSED");
                    }
                }
                if vars.get("restock") == Some(&json!(true)) && o["displayFulfillmentStatus"] != "FULFILLED" {
                    o["displayFulfillmentStatus"] = json!("RESTOCKED");
                }
                self.writes.push(json!({ "at": self.now, "op": "orderCancel", "id": id, "vars": vars }));
                Ok(json!({ "job": { "id": "gid://shopify/Job/1", "done": true }, "orderCancelUserErrors": [] }))
            }
            "productVariantsBulkUpdate" => {
                // productVariantsBulkUpdate(productId, variants: [{ id, price, compareAtPrice }]) [doc Admin
                // 2024-04+: the only API write of a variant's price]: each variant of the product updated; another
                // field is not covered. Answers { product, productVariants, userErrors }.
                let pid = s("productId");
                if pid.is_empty() {
                    return crate::not_covered("productVariantsBulkUpdate: productId is required (the Admin's argument)".to_string());
                }
                let now = self.now.clone();
                let mut out = vec![];
                for v in vars.get("variants").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(k) = v.as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !["id", "price", "compareAtPrice"].contains(&k.as_str())) {
                        return crate::not_covered(format!("productVariantsBulkUpdate: field {k} on the fixture store"));
                    }
                    let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let r = self.find_mut(&id)?;
                    for k in ["price", "compareAtPrice"] {
                        if let Some(x) = v.get(k) {
                            r[k] = x.clone();
                        }
                    }
                    r["updatedAt"] = json!(now);
                    out.push(r.clone());
                }
                let product = self.find(&pid)?;
                self.writes.push(json!({ "at": self.now, "op": "productVariantsBulkUpdate", "id": pid, "vars": vars }));
                Ok(json!({ "product": product, "productVariants": out, "userErrors": [] }))
            }
            n if n.ends_with("Update") && n.len() > 6 => self.field_update(n, vars),
            _ => crate::not_covered(format!("mutation {name} on the fixture store (lsf runs it)")),
        }
    }

    /// Root fields by id (`customer(id:)`, `order(id:)`, ..., `node(id:)`; a GID of another type gives null),
    /// `shop`, and Get data's searched connections (`products(first:, query:, sortKey:, reverse:) { nodes }`,
    /// [`FixtureStore::search_in`]); `$var` arguments from `vars`.
    fn query(&self, gql: &str, vars: &Value) -> Result<Value> {
        let mut out = Map::new();
        for f in crate::graphql::parse_selection(gql)? {
            let arg = |k: &str| match f.args.get(k) {
                Some(Value::String(v)) if v.starts_with('$') => vars.get(&v[1..]).cloned().unwrap_or(Value::Null),
                Some(v) => v.clone(),
                None => Value::Null,
            };
            if let Some(answer) = self.analytics(&f.name, &arg)? {
                out.insert(f.alias.clone(), self.project_sel(&answer, f.sub.as_deref().unwrap_or(&[])));
                continue;
            }
            let hit = if f.name == "metaobjectByHandle" {
                // metaobjectByHandle(handle: { type, handle }).
                let h = arg("handle");
                self.others.iter().find(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Metaobject") && r.get("type") == h.get("type") && r.get("handle") == h.get("handle")).cloned()
            } else if f.name == "shop" {
                self.others.iter().find(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Shop")).cloned()
            } else if let Some(id) = arg("id").as_str() {
                let want = gid_type(id).unwrap_or("");
                let ok = f.name == "node" || f.name.eq_ignore_ascii_case(want);
                let hit = self.find_ref(id).ok().cloned().or_else(|| self.find_nested(id)).filter(|_| ok);
                // An order orderCreate made: a field it does not hold is not modelled, said rather than a quiet null.
                if let Some(r) = hit.as_ref().filter(|_| self.created.iter().any(|c| c == id)) {
                    let mut absent = vec![];
                    absent_paths(self, r, f.sub.as_deref().unwrap_or(&[]), "order", &mut absent);
                    for p in absent {
                        self.warnings.borrow_mut().push(format!("not covered: {p} is not modelled by the fixture store's orderCreate (read as null)"));
                    }
                }
                hit
            } else if self.search_list(&f.name).is_some() {
                // A searched connection (Get data): `<kind>(first:, query:, sortKey:, reverse:) { nodes { ... } }`.
                let first = arg("first").as_f64().map_or(10, |x| x as i64);
                let mut items = self.search_in(&f.name, arg("query").as_str().unwrap_or(""), arg("sortKey").as_str().unwrap_or("ID"), arg("reverse").as_bool().unwrap_or(false), i64::MAX)?;
                // metaobjects(type:): one definition's entries.
                if let Some(t) = arg("type").as_str() {
                    items.retain(|r| r.get("type").and_then(Value::as_str) == Some(t));
                }
                items.truncate(first.max(0) as usize);
                let nodes = f.sub.as_deref().unwrap_or(&[]).iter().find(|s| s.name == "nodes").and_then(|n| n.sub.clone()).unwrap_or_default();
                out.insert(f.alias.clone(), json!({ "nodes": self.project_sel(&Value::Array(items), &nodes) }));
                continue;
            } else {
                return crate::not_covered(format!("query field {} on the fixture store", f.name));
            };
            out.insert(f.alias.clone(), hit.map_or(Value::Null, |r| decimals(self.project_sel(&r, f.sub.as_deref().unwrap_or(&[])))));
        }
        Ok(Value::Object(out))
    }

    /// Admin `customerUpdate`, the email only (what the scenarios change).
    fn customer_update(&mut self, args: &Value) -> Result<Value> {
        let id = args.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let (now, semantics) = (self.now.clone(), self.semantics);
        let c = self.find_mut(&id)?;
        if let Some(email) = args.get("email").filter(|e| !e.is_null()) {
            let current = c.get("email").cloned().unwrap_or(Value::Null);
            if *email != current {
                let lower = |v: &Value| v.as_str().unwrap_or("").to_lowercase();
                let case_only = lower(email) == lower(&current);
                if case_only && semantics == Semantics::Store {
                    return Ok(json!({ "customer": c.clone(), "userErrors": [] }));
                }
                let m = c.as_object_mut().expect("a resource is an object");
                m.insert("email".into(), email.clone());
                m.insert("updatedAt".into(), json!(now));
            }
        }
        Ok(json!({ "customer": c.clone(), "userErrors": [] }))
    }

    /// An order as Admin's orderCreate makes it, for what the fixture store models: a line's `properties`
    /// ({ name, value }) read back as its `customAttributes` ({ key, value }) [doc: OrderCreateLineItemInput, LineItem;
    /// lsf 0.3.0 does the same]; one OPEN fulfillment order when the input gives none (Shopify makes one per
    /// fulfilling location [doc]; one here [I]), displayFulfillmentStatus UNFULFILLED. A line's `lineItemGroup` is
    /// kept: a bundle made at checkout, which orderCreate cannot make (lsf drops it, with a warning).
    fn order_create(&mut self, order: &Value) -> Result<Value> {
        let n = self.orders.len() + 1;
        let (mut o, unknown) = self.order_shape(order, n);
        for c in unknown {
            self.warnings.borrow_mut().push(format!("not covered: country \"{c}\" is not in the fixture store's country table (countryCodeV2/country left as given)"));
        }
        link_order_customer(&mut self.customers, &mut o);
        if let Some(cid) = o.pointer("/customer/id").cloned() {
            o.as_object_mut().map(|m| m.entry("purchasingEntity").or_insert_with(|| json!({ "id": cid })));
        }
        o.as_object_mut().map(|m| m.entry("purchasingEntity").or_insert(Value::Null));
        if let Some(id) = o.get("id").and_then(Value::as_str) {
            self.created.push(id.to_string());
        }
        if o.get("fulfillmentOrders").is_none() {
            let id = o.get("id").and_then(Value::as_str).and_then(|i| i.rsplit('/').next()).map_or_else(|| format!("{}", 7_000_000 + n), str::to_string);
            let mut fo = json!({ "id": format!("gid://shopify/FulfillmentOrder/{id}"), "status": "OPEN", "fulfillmentHolds": [] });
            // Assigned to the store's first location, when it has one; delivered by shipping when the order has a
            // shipping line (lsf 0.3.0: "Shop location", SHIPPING) [doc DeliveryMethodType]. Otherwise not held:
            // a read is reported.
            if let Some(loc) = self.others.iter().find(|r| r.get("id").and_then(Value::as_str).and_then(gid_type) == Some("Location")) {
                fo["assignedLocation"] = json!({ "name": loc.get("name").cloned().unwrap_or(Value::Null), "location": { "id": loc["id"] } });
            }
            if o.get("shippingLines").and_then(Value::as_array).is_some_and(|l| !l.is_empty()) {
                fo["deliveryMethod"] = json!({ "methodType": "SHIPPING" });
            }
            o["fulfillmentOrders"] = json!([fo]);
        }
        self.orders.push(o.clone());
        Ok(o)
    }

    /// The end state a convergence run compares with the store's: { customers, orders }, each
    /// { id, email, name, tags (sorted), metafields, updatedAt }; a field the resource lacks is left out.
    fn snapshot(&self) -> Result<Value> {
        let pick = |r: &Value| {
            let mut m = Map::new();
            for k in ["id", "email", "name", "metafields", "updatedAt", "displayFulfillmentStatus"] {
                if let Some(v) = r.get(k) {
                    m.insert(k.into(), v.clone());
                }
            }
            let mut tags: Vec<Value> = r.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
            tags.sort_by(|a, b| crate::js_string(a).encode_utf16().cmp(crate::js_string(b).encode_utf16()));
            m.insert("tags".into(), Value::Array(tags));
            Value::Object(m)
        };
        let mut out = json!({ "customers": self.customers.iter().map(pick).collect::<Vec<_>>(), "orders": self.orders.iter().map(pick).collect::<Vec<_>>() });
        // The other resources, only when the store has some (so the kit's end states keep their shape).
        if !self.others.is_empty() {
            out["others"] = self.others.iter().map(|r| {
                let mut p = pick(r);
                for k in ["note", "status"] {
                    if let Some(v) = r.get(k) {
                        p[k] = v.clone();
                    }
                }
                p
            }).collect();
        }
        Ok(out)
    }
}
