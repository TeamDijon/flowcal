//! LsfStore: the Store trait over a running lsf (0xtlt/local-storefront), its Admin GraphQL API and its control API
//! (`/__lsf/admin`). Chosen by `--store lsf:<url>`. The store model is lsf's; Flowcal brings the Flow side (the
//! captain, 2026-11-22 19:34). lsf is started outside Flowcal with the admin part:
//!   lsf serve --app <app dir> --data <data dir> --only admin --port 9292
//! (scripts/lsf-kit.mjs starts it from the desk's pin for the kit).
//!
//! Semantics are lsf's and named by its pin (`lsf-0.3.0` on the tower, 2026-11-22). What lsf 0.3.0 was seen doing,
//! where it differs from the store (19/11): a metafield write leaves updatedAt; a case-only email change is stored and
//! moves updatedAt (the two rc.9 rows, still there in 0.3.0).
//!
//! Seeding: a Flowcal fixture (`{ now, customers, orders, metafieldDefinitions }`) is written into lsf's default shop
//! through the Admin API, after a reset (`DELETE /__lsf/admin`). lsf gives its own ids; LsfStore keeps a map and
//! answers with the fixture's ids, so traces and end states read as on the fixture store. Each record is created at
//! its `createdAt` on lsf's clock, and its `updatedAt` set by a tag added and removed at that time. An order the
//! fixture gives without lines gets one custom line (lsf, as Shopify, refuses an order without one).

use crate::http::{request, split_url, Answer};
use crate::store::Store;
use crate::{error, time, FlowError, Result};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The desk's lsf pin on the tower (box-infra's scripts/desk/lsf.mjs, 2026-11-22).
pub const DESK_PIN: &str = "lsf-0.3.0";
const VERSION: &str = "2026-10";
const SEED_TAG: &str = "flowcal-seed-touch";

const CUSTOMER_FIELDS: &str = "id email firstName lastName note tags createdAt updatedAt metafields(first: 50) { nodes { namespace key value type } }";
const ORDER_FIELDS: &str = "id name email note tags createdAt updatedAt displayFinancialStatus displayFulfillmentStatus closed cancelledAt";

/// What LsfStore reads of a record (`find`, the end state), by GraphQL type. A family whose kit case reads another
/// resource's end state adds one line (customers and orders first: the end state's two lists).
const FRAGMENTS: &[(&str, &str)] = &[
    ("Customer", CUSTOMER_FIELDS),
    ("Order", ORDER_FIELDS),
    ("Collection", "id title updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    ("Company", "id name note updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    ("CompanyLocation", "id name note updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    ("DraftOrder", "id name tags note: note2 status updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    ("Product", "id title tags status updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    // price and compareAtPrice: Product updated compares them around a productVariantsBulkUpdate (scenario.rs).
    ("ProductVariant", "id title price compareAtPrice updatedAt metafields(first: 50) { nodes { namespace key value type } }"),
    ("Shop", "id name metafields(first: 50) { nodes { namespace key value type } }"),
];

/// The fixture's other resources and how they are created on lsf: (data key, mutation, argument).
const SEEDS: &[(&str, &str, &str)] = &[
    ("products", "productCreate", "product"),
    ("collections", "collectionCreate", "collection"),
    ("draftOrders", "draftOrderCreate", "input"),
    ("companies", "companyCreate", "input"),
];

/// A fixture record as its create mutation's input: its id (mapped by LsfStore::mutate), title or name, tags,
/// note, status, metafields; a draft order gets one custom line, as an order does.
fn seed_input(key: &str, r: &Value) -> Value {
    let mut i = json!({ "id": r.get("id").cloned().unwrap_or(Value::Null) });
    let mfs: Vec<Value> = r.get("metafields").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| {
        let (ns, key) = k.split_once('.').unwrap_or(("custom", k));
        json!({ "namespace": ns, "key": key, "type": v.get("type").and_then(Value::as_str).unwrap_or("single_line_text_field"), "value": crate::js_string(v.get("value").unwrap_or(v)) })
    }).collect();
    let copy = |i: &mut Value, ks: &[&str]| {
        for k in ks {
            if let Some(v) = r.get(*k).filter(|v| !v.is_null()) {
                i[*k] = v.clone();
            }
        }
    };
    match key {
        "products" => {
            i["title"] = r.get("title").cloned().unwrap_or(json!("Flowcal product"));
            copy(&mut i, &["tags", "status"]);
        }
        "collections" => i["title"] = r.get("title").cloned().unwrap_or(json!("Flowcal collection")),
        "draftOrders" => {
            i["lineItems"] = json!([{ "title": "Flowcal line", "quantity": 1, "originalUnitPrice": "1.00" }]);
            copy(&mut i, &["tags", "note", "email"]);
        }
        "companies" => {
            let mut c = json!({ "name": r.get("name").cloned().unwrap_or(json!("Flowcal company")) });
            copy(&mut c, &["note"]);
            i["company"] = c;
            return i;
        }
        _ => {}
    }
    if !mfs.is_empty() {
        i["metafields"] = Value::Array(mfs);
    }
    i
}

pub struct LsfStore {
    authority: String,
    base: String,
    token: String,
    pin: &'static str,
    now: String,
    /// fixture id -> lsf id, and back.
    to_lsf: HashMap<String, String>,
    to_fix: HashMap<String, String>,
    /// The records seeded or created, in order (lsf ids): the end state lists these when the store was seeded.
    known: Vec<String>,
    seeded: bool,
    writes: Vec<Value>,
    warnings: RefCell<Vec<String>>,
}

fn body_json(a: &Answer, what: &str) -> Result<Value> {
    if !(200..300).contains(&a.status) {
        let reason = a.header("x-lsf-reason").unwrap_or("");
        return error(format!("lsf {what}: HTTP {} {reason} {}", a.status, a.body.chars().take(300).collect::<String>()));
    }
    serde_json::from_str(&a.body).map_err(|e| FlowError::Error(format!("lsf {what}: not JSON: {e}")))
}

/// An introspected type reference: (its GraphQL text, `[String!]!`; the named type's kind; its name).
fn type_ref(t: &Value) -> (String, String, String) {
    let kind = t.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "NON_NULL" => {
            let (s, k, n) = type_ref(&t["ofType"]);
            (format!("{s}!"), k, n)
        }
        "LIST" => {
            let (s, k, n) = type_ref(&t["ofType"]);
            (format!("[{s}]"), k, n)
        }
        _ => {
            let n = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            (n.clone(), kind.to_string(), n)
        }
    }
}

fn gid_kind(id: &str) -> Option<&str> {
    id.strip_prefix("gid://shopify/").and_then(|r| r.split('/').next())
}

fn snapshot_ids(mut gql: impl FnMut(&str, Value) -> Result<Value>) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for kind in ["customers", "orders"] {
        let q = format!("query($after: String) {{ {kind}(first: 250, after: $after) {{ nodes {{ id }} pageInfo {{ hasNextPage endCursor }} }} }}");
        let mut after = None;
        let mut seen = HashSet::new();
        loop {
            let data = gql(&q, json!({ "after": after }))?;
            let page = &data[kind];
            let Some(nodes) = page["nodes"].as_array() else {
                return error(format!("lsf: missing {kind} nodes"));
            };
            ids.extend(nodes.iter().filter_map(|n| n["id"].as_str().map(str::to_string)));
            let info = &page["pageInfo"];
            match info["hasNextPage"].as_bool() {
                Some(false) => break,
                Some(true) => {}
                None => return error(format!("lsf: missing {kind} pageInfo.hasNextPage")),
            }
            let Some(cursor) = info["endCursor"].as_str().filter(|s| !s.is_empty()) else {
                return error(format!("lsf: missing {kind} endCursor"));
            };
            if !seen.insert(cursor.to_string()) {
                return error(format!("lsf: repeated {kind} endCursor"));
            }
            after = Some(cursor.to_string());
        }
    }
    Ok(ids)
}

impl LsfStore {
    /// `url`: lsf's address (`http://127.0.0.1:9292`). Reads the default shop's token from `GET /__lsf/admin`.
    pub fn connect(url: &str, pin: Option<&str>) -> Result<Self> {
        let (authority, base) = split_url(url)?;
        let mut s = LsfStore {
            authority,
            base,
            token: String::new(),
            pin: Box::leak(pin.unwrap_or(DESK_PIN).to_string().into_boxed_str()),
            now: time::format(0),
            to_lsf: HashMap::new(),
            to_fix: HashMap::new(),
            known: vec![],
            seeded: false,
            writes: vec![],
            warnings: RefCell::new(vec![]),
        };
        let admin = s.control("GET", "/__lsf/admin", None)?;
        let shop = admin.get("defaultShop").and_then(Value::as_str).unwrap_or("");
        let shops = admin.get("shops").and_then(Value::as_array).cloned().unwrap_or_default();
        let entry = shops.iter().find(|x| x.get("shop").and_then(Value::as_str) == Some(shop)).or(shops.first());
        s.token = match entry.and_then(|x| x.get("token")).and_then(Value::as_str) {
            Some(t) => t.to_string(),
            None => return error("lsf: GET /__lsf/admin gives no shop token (is lsf serving the admin part, with --app?)"),
        };
        Ok(s)
    }

    fn control(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let b = body.map(Value::to_string);
        let a = request(&self.authority, method, &format!("{}{path}", self.base), &[], b.as_deref())?;
        body_json(&a, &format!("{method} {path}"))
    }

    /// One Admin GraphQL call; GraphQL errors fail it; search warnings are kept as Flowcal warnings.
    fn gql(&self, query: &str, variables: Value) -> Result<Value> {
        let body = json!({ "query": query, "variables": variables }).to_string();
        let path = format!("{}/admin/api/{VERSION}/graphql.json", self.base);
        let a = request(&self.authority, "POST", &path, &[("X-Shopify-Access-Token", &self.token)], Some(&body))?;
        let v = body_json(&a, "Admin API")?;
        if let Some(errs) = v.get("errors").filter(|e| !e.is_null()) {
            return error(format!("lsf Admin API: {errs}"));
        }
        for s in v.pointer("/extensions/search").and_then(Value::as_array).into_iter().flatten() {
            for w in s.get("warnings").and_then(Value::as_array).into_iter().flatten() {
                let field = w.get("field").and_then(Value::as_str).unwrap_or("");
                let msg = w.get("message").and_then(Value::as_str).unwrap_or("");
                self.warnings.borrow_mut().push(format!("search: field \"{field}\": {msg} (lsf)"));
            }
        }
        Ok(v.get("data").cloned().unwrap_or(Value::Null))
    }

    fn set_clock(&mut self, t: &str) -> Result<()> {
        let iso = time::iso(t);
        self.control("POST", "/__lsf/admin/clock", Some(&json!({ "now": iso })))?;
        self.now = iso;
        Ok(())
    }

    fn lsf_id(&self, id: &str) -> String {
        self.to_lsf.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    fn remember(&mut self, fixture: &str, lsf: &str) {
        self.to_lsf.insert(fixture.to_string(), lsf.to_string());
        self.to_fix.insert(lsf.to_string(), fixture.to_string());
        self.known.push(lsf.to_string());
    }

    /// Every lsf id in a value becomes the fixture's.
    fn to_fixture(&self, v: Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.to_fix.get(&s).cloned().unwrap_or(s)),
            Value::Array(a) => Value::Array(a.into_iter().map(|x| self.to_fixture(x)).collect()),
            Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, self.to_fixture(x))).collect()),
            x => x,
        }
    }

    /// Every fixture id in a value becomes lsf's.
    fn to_lsf_ids(&self, v: Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.to_lsf.get(&s).cloned().unwrap_or(s)),
            Value::Array(a) => Value::Array(a.into_iter().map(|x| self.to_lsf_ids(x)).collect()),
            Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, self.to_lsf_ids(x))).collect()),
            x => x,
        }
    }

    /// A type's fields from introspection: (name, type reference as GraphQL writes it, the named type's kind and
    /// name, whether an argument is required).
    fn type_fields(&self, ty: &str) -> Result<Vec<(String, String, String, String, bool)>> {
        const REF: &str = "kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } }";
        let q = format!("query($n: String!) {{ __type(name: $n) {{ fields {{ name args {{ type {{ kind }} }} type {{ {REF} }} }} }} }}");
        let d = self.gql(&q, json!({ "n": ty }))?;
        let fields = d.pointer("/__type/fields").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(fields
            .iter()
            .map(|f| {
                let (text, kind, named) = type_ref(&f["type"]);
                let required_arg = f["args"].as_array().into_iter().flatten().any(|a| a.pointer("/type/kind").and_then(Value::as_str) == Some("NON_NULL"));
                (f["name"].as_str().unwrap_or("").to_string(), text, kind, named, required_arg)
            })
            .collect())
    }

    /// A mutation's arguments (name, GraphQL type) and its payload selection, from introspection; kept per process.
    fn mutation_shape(&self, name: &str) -> Result<(Vec<(String, String)>, String)> {
        thread_local! {
            static SHAPES: RefCell<HashMap<String, (Vec<(String, String)>, String)>> = RefCell::new(HashMap::new());
        }
        if let Some(s) = SHAPES.with(|m| m.borrow().get(name).cloned()) {
            return Ok(s);
        }
        const REF: &str = "kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } }";
        let q = format!("{{ __type(name: \"Mutation\") {{ fields {{ name args {{ name type {{ {REF} }} }} type {{ name }} }} }} }}");
        let d = self.gql(&q, json!({}))?;
        let fields = d.pointer("/__type/fields").and_then(Value::as_array).cloned().unwrap_or_default();
        let Some(f) = fields.iter().find(|f| f["name"] == name) else {
            return crate::not_covered(format!("mutation {name}: not in lsf's Admin schema ({})", self.pin));
        };
        let args: Vec<(String, String)> = f["args"].as_array().into_iter().flatten().map(|a| (a["name"].as_str().unwrap_or("").to_string(), type_ref(&a["type"]).0)).collect();
        let payload_type = f.pointer("/type/name").and_then(Value::as_str).unwrap_or("");
        let mut sel = vec![];
        for (fname, _, kind, named, req) in self.type_fields(payload_type)? {
            if req {
                continue;
            }
            match kind.as_str() {
                "SCALAR" | "ENUM" => sel.push(fname),
                "OBJECT" | "INTERFACE" => {
                    let sub = self.type_fields(&named)?;
                    if sub.iter().any(|s| s.0 == "id") {
                        sel.push(format!("{fname} {{ id }}"));
                    } else {
                        let scalars: Vec<String> = sub.iter().filter(|s| !s.4 && (s.2 == "SCALAR" || s.2 == "ENUM")).map(|s| s.0.clone()).collect();
                        if !scalars.is_empty() {
                            sel.push(format!("{fname} {{ {} }}", scalars.join(" ")));
                        }
                    }
                }
                _ => {}
            }
        }
        let shape = (args, sel.join(" "));
        SHAPES.with(|m| m.borrow_mut().insert(name.to_string(), shape.clone()));
        Ok(shape)
    }

    /// The Admin's node as Flowcal's resource: metafields as `{ "ns.key": { value, type } }`, ids the fixture's,
    /// a null field left out (the fixture store has no such key).
    fn resource(&self, node: &Value) -> Value {
        let mut m = Map::new();
        for (k, v) in node.as_object().into_iter().flatten() {
            if k == "metafields" {
                let mut mf = Map::new();
                for n in v.get("nodes").and_then(Value::as_array).into_iter().flatten() {
                    let s = |k: &str| n.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    mf.insert(format!("{}.{}", s("namespace"), s("key")), json!({ "value": n["value"], "type": n["type"] }));
                }
                m.insert(k.clone(), Value::Object(mf));
            } else if k != "__typename" && !v.is_null() {
                m.insert(k.clone(), v.clone());
            }
        }
        self.to_fixture(Value::Object(m))
    }

    fn fetch(&self, lsf_id: &str) -> Result<Option<Value>> {
        // Only the id's own type: two types' fields of one name may differ in type (status).
        let frags: String = FRAGMENTS.iter().filter(|(t, _)| gid_kind(lsf_id) == Some(*t)).map(|(t, f)| format!(" ... on {t} {{ {f} }}")).collect();
        let q = format!("query($id: ID!) {{ node(id: $id) {{ __typename{frags} }} }}");
        let d = self.gql(&q, json!({ "id": lsf_id }))?;
        Ok(d.get("node").filter(|n| !n.is_null()).map(|n| self.resource(n)))
    }

    fn user_errors(v: &Value, what: &str) -> Result<()> {
        match v.get("userErrors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
            Some(e) => error(format!("lsf seed {what}: {}", Value::Array(e.clone()))),
            None => Ok(()),
        }
    }

    /// Puts the record's updatedAt at `t` (a tag added and removed at that time on lsf's clock).
    fn touch(&mut self, lsf_id: &str, t: &str) -> Result<()> {
        self.set_clock(t)?;
        let m = "mutation($id: ID!, $t: [String!]!) { a: tagsAdd(id: $id, tags: $t) { userErrors { message } } }";
        self.gql(m, json!({ "id": lsf_id, "t": [SEED_TAG] }))?;
        let m = "mutation($id: ID!, $t: [String!]!) { r: tagsRemove(id: $id, tags: $t) { userErrors { message } } }";
        self.gql(m, json!({ "id": lsf_id, "t": [SEED_TAG] }))?;
        Ok(())
    }

    /// Resets lsf's default shop and writes the fixture into it (see the module's note).
    /// tagsAdd / tagsRemove, the write recording the tags before (`had`) and the ones actually added or removed (lsf
    /// compares tags without case, as Shopify [doc using-tags]): a tag already there adds nothing and fires nothing
    /// (l6-time I-9); a removal records `removed` for Customer tags removed (l4-customers M5).
    fn tags_write(&mut self, op: &str, id: &str, tags: &[Value]) -> Result<Value> {
        let had: Vec<Value> = self.find(id).ok().and_then(|r| r.get("tags").and_then(Value::as_array).cloned()).unwrap_or_default();
        let q = format!("mutation($id: ID!, $t: [String!]!) {{ {op}(id: $id, tags: $t) {{ node {{ id }} userErrors {{ field message }} }} }}");
        let r = self.gql(&q, json!({ "id": self.lsf_id(id), "t": tags }))?;
        let after: Vec<Value> = self.find(id).ok().and_then(|r| r.get("tags").and_then(Value::as_array).cloned()).unwrap_or_default();
        let lower = |v: &Value| crate::js_string(v).trim().to_lowercase();
        let (key, delta): (&str, Vec<Value>) = if op == "tagsAdd" {
            ("added", after.iter().filter(|t| !had.iter().any(|h| lower(h) == lower(t))).cloned().collect())
        } else {
            ("removed", had.iter().filter(|t| !after.iter().any(|a| lower(a) == lower(t))).cloned().collect())
        };
        self.writes.push(json!({ "at": self.now, "op": op, "id": id, "tags": tags, key: delta, "had": had }));
        Ok(self.to_fixture(r[op].clone()))
    }

    pub fn seed(&mut self, data: &Value) -> Result<()> {
        self.control("DELETE", "/__lsf/admin", None)?;
        self.to_lsf.clear();
        self.to_fix.clear();
        self.known.clear();
        self.writes.clear();
        self.seeded = true;
        let now = data.get("now").and_then(Value::as_str).unwrap_or("2026-01-01T00:00:00Z").to_string();
        self.set_clock(&now)?;
        for d in data.get("metafieldDefinitions").and_then(Value::as_array).into_iter().flatten() {
            let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let mut def = json!({ "ownerType": d.get("ownerType").and_then(Value::as_str).unwrap_or("CUSTOMER"), "namespace": s("namespace"), "key": s("key"), "name": format!("{}.{}", s("namespace"), s("key")), "type": d.get("type").and_then(Value::as_str).unwrap_or("single_line_text_field") });
            if let Some(re) = d.get("regex").and_then(Value::as_str) {
                def["validations"] = json!([{ "name": "regex", "value": re }]);
            }
            let r = self.gql("mutation($d: MetafieldDefinitionInput!) { metafieldDefinitionCreate(definition: $d) { userErrors { field message code } } }", json!({ "d": def }))?;
            Self::user_errors(&r["metafieldDefinitionCreate"], "metafieldDefinitionCreate")?;
        }
        let at = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).map(str::to_string);
        for c in data.get("customers").and_then(Value::as_array).cloned().unwrap_or_default() {
            let created = at(&c, "createdAt").or_else(|| at(&c, "updatedAt")).unwrap_or_else(|| now.clone());
            self.set_clock(&created)?;
            let mut input = json!({ "email": c.get("email").cloned().unwrap_or(Value::Null), "tags": c.get("tags").cloned().unwrap_or(json!([])) });
            for (k, f) in [("firstName", "firstName"), ("lastName", "lastName"), ("note", "note")] {
                if let Some(v) = c.get(f) {
                    input[k] = v.clone();
                }
            }
            let mfs: Vec<Value> = c.get("metafields").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| {
                let (ns, key) = k.split_once('.').unwrap_or(("custom", k));
                let (value, ty) = match v {
                    Value::Object(o) if o.contains_key("value") => (o["value"].clone(), o.get("type").and_then(Value::as_str).unwrap_or("single_line_text_field").to_string()),
                    other => (other.clone(), "single_line_text_field".to_string()),
                };
                json!({ "namespace": ns, "key": key, "type": ty, "value": crate::js_string(&value) })
            }).collect();
            if !mfs.is_empty() {
                input["metafields"] = Value::Array(mfs);
            }
            let r = self.gql("mutation($i: CustomerInput!) { customerCreate(input: $i) { customer { id } userErrors { field message } } }", json!({ "i": input }))?;
            Self::user_errors(&r["customerCreate"], "customerCreate")?;
            let id = r.pointer("/customerCreate/customer/id").and_then(Value::as_str).unwrap_or("").to_string();
            self.remember(c.get("id").and_then(Value::as_str).unwrap_or(&id), &id);
            if let Some(u) = at(&c, "updatedAt").filter(|u| time::parse(u) != time::parse(&created)) {
                self.touch(&id, &u)?;
            }
        }
        for o in data.get("orders").and_then(Value::as_array).cloned().unwrap_or_default() {
            let created = at(&o, "createdAt").or_else(|| at(&o, "updatedAt")).unwrap_or_else(|| now.clone());
            let id = self.create_order(&o, &created)?;
            if let Some(u) = at(&o, "updatedAt").filter(|u| time::parse(u) != time::parse(&created)) {
                self.touch(&id, &u)?;
            }
        }
        // The other resources, through Store::mutate (which maps the fixture's id to lsf's).
        for (key, mutation, arg) in SEEDS {
            for r in data.get(*key).and_then(Value::as_array).cloned().unwrap_or_default() {
                let created = at(&r, "createdAt").or_else(|| at(&r, "updatedAt")).unwrap_or_else(|| now.clone());
                self.set_clock(&created)?;
                let answer = self.mutate(mutation, &json!({ *arg: seed_input(key, &r) }))?;
                Self::user_errors(&answer, mutation)?;
                let lid = self.lsf_id(r.get("id").and_then(Value::as_str).unwrap_or(""));
                if let Some(n) = r.get("totalInventory").and_then(Value::as_i64).filter(|n| *key == "products" && *n != 0) {
                    self.seed_inventory(&lid, n)?;
                }
                if let Some(u) = at(&r, "updatedAt").filter(|u| time::parse(u) != time::parse(&created)) {
                    self.touch(&lid, &u)?;
                }
            }
        }
        // Segments (`segments`, `{ id, name, query }`): segmentCreate takes its arguments bare; the ids are mapped but
        // not snapshotted (a segment is no end-state resource).
        for s in data.get("segments").and_then(Value::as_array).cloned().unwrap_or_default() {
            let r = self.gql("mutation($n: String!, $q: String!) { segmentCreate(name: $n, query: $q) { segment { id } userErrors { field message } } }", json!({ "n": s.get("name").cloned().unwrap_or(json!("Flowcal segment")), "q": s.get("query").cloned().unwrap_or(json!("")) }))?;
            Self::user_errors(&r["segmentCreate"], "segmentCreate")?;
            let lid = r.pointer("/segmentCreate/segment/id").and_then(Value::as_str).unwrap_or("").to_string();
            let fid = s.get("id").and_then(Value::as_str).unwrap_or(&lid).to_string();
            self.to_lsf.insert(fid.clone(), lid.clone());
            self.to_fix.insert(lid, fid);
        }
        self.seed_defaults(data)?;
        self.writes.clear();
        self.set_clock(&now)
    }

    /// A fixture product's `totalInventory`: lsf derives it from inventory levels, as Shopify does, so the default
    /// variant's item is tracked and its `available` quantity at the first location set to it (inventorySetQuantities
    /// needs an idempotency key since 2026-04; lsf 0.3.0 checks it).
    fn seed_inventory(&mut self, product: &str, n: i64) -> Result<()> {
        let d = self.gql("query($id: ID!) { product(id: $id) { variants(first: 1) { nodes { inventoryItem { id } } } } locations(first: 1) { nodes { id } } }", json!({ "id": product }))?;
        let (Some(item), Some(loc)) = (d.pointer("/product/variants/nodes/0/inventoryItem/id").and_then(Value::as_str), d.pointer("/locations/nodes/0/id").and_then(Value::as_str)) else {
            return error(format!("lsf seed totalInventory: no inventory item or location for {product}"));
        };
        let r = self.gql("mutation($id: ID!) { inventoryItemUpdate(id: $id, input: { tracked: true }) { userErrors { field message } } }", json!({ "id": item }))?;
        Self::user_errors(&r["inventoryItemUpdate"], "inventoryItemUpdate")?;
        let digits: String = item.chars().filter(char::is_ascii_digit).collect();
        let key = format!("00000000-0000-4000-8000-{:0>12}", &digits[digits.len().saturating_sub(12)..]);
        let q = format!("mutation($i: InventorySetQuantitiesInput!) {{ inventorySetQuantities(input: $i) @idempotent(key: \"{key}\") {{ userErrors {{ field message }} }} }}");
        let r = self.gql(&q, json!({ "i": { "name": "available", "reason": "correction", "quantities": [{ "inventoryItemId": item, "locationId": loc, "quantity": n, "changeFromQuantity": null }] } }))?;
        Self::user_errors(&r["inventorySetQuantities"], "inventorySetQuantities")
    }

    /// The records lsf makes by itself, mapped to the fixture's: a product's default variant (`productVariants`, each
    /// `{ id, productId }`, one per product), a company's default location (`companyLocations`, `{ id, companyId }`,
    /// one per company), the shop (`shop` { id }); their metafields set through metafieldsSet.
    fn seed_defaults(&mut self, data: &Value) -> Result<()> {
        let mut found = vec![];
        for (key, parent, nested, q) in [
            ("productVariants", "productId", "/product/id", "query($id: ID!) { n: product(id: $id) { c: variants(first: 1) { nodes { id } } } }"),
            ("companyLocations", "companyId", "/company/id", "query($id: ID!) { n: company(id: $id) { c: locations(first: 1) { nodes { id } } } }"),
        ] {
            let mut seen = std::collections::HashSet::new();
            for r in data.get(key).and_then(Value::as_array).cloned().unwrap_or_default() {
                let rid = r.get("id").and_then(Value::as_str).unwrap_or("(no id)");
                let Some(fpid) = r.get(parent).or_else(|| r.pointer(nested)).and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    return error(format!("lsf seed {key}: {rid} names no parent (\"{parent}\" or \"{}\": {{ \"id\" }})", &nested[1..nested.len() - 3]));
                };
                if !seen.insert(fpid.to_string()) {
                    return error(format!("lsf seed {key}: {rid} is a second record under {fpid}; lsf is seeded with one per parent (the one lsf makes by itself), so this store plays on the fixture store only"));
                }
                let pid = self.lsf_id(fpid);
                let d = self.gql(q, json!({ "id": pid }))?;
                let Some(lid) = d.pointer("/n/c/nodes/0/id").and_then(Value::as_str).map(str::to_string) else {
                    return error(format!("lsf seed {key}: no default record under {pid}"));
                };
                found.push((r, lid));
            }
        }
        if let Some(shop) = data.get("shop").filter(|s| s.is_object()) {
            let d = self.gql("{ shop { id myshopifyDomain } }", json!({}))?;
            found.push((shop.clone(), d.pointer("/shop/id").and_then(Value::as_str).unwrap_or("").to_string()));
            // The fixture's shop domain stands for lsf's, as its ids do (a trigger's output names the shop).
            if let (Some(f), Some(l)) = (shop.get("myshopifyDomain").and_then(Value::as_str), d.pointer("/shop/myshopifyDomain").and_then(Value::as_str)) {
                self.to_lsf.insert(f.to_string(), l.to_string());
                self.to_fix.insert(l.to_string(), f.to_string());
            }
        }
        for (r, lid) in found {
            let fid = r.get("id").and_then(Value::as_str).unwrap_or(&lid).to_string();
            self.remember(&fid, &lid);
            let items: Vec<Value> = r.get("metafields").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| {
                let (ns, key) = k.split_once('.').unwrap_or(("custom", k));
                json!({ "ownerId": fid, "namespace": ns, "key": key, "type": v.get("type").and_then(Value::as_str).unwrap_or("single_line_text_field"), "value": v.get("value").unwrap_or(v) })
            }).collect();
            if !items.is_empty() {
                let answer = self.metafields_set(&items)?;
                Self::user_errors(&answer, "metafieldsSet")?;
            }
        }
        Ok(())
    }

    /// orderCreate at `t` on lsf's clock; returns lsf's id (remembered under the fixture's).
    fn create_order(&mut self, o: &Value, t: &str) -> Result<String> {
        self.set_clock(t)?;
        let mut input = json!({ "tags": o.get("tags").cloned().unwrap_or(json!([])), "lineItems": [{ "title": "Flowcal line", "quantity": 1, "priceSet": { "shopMoney": { "amount": "1.00", "currencyCode": "USD" } } }] });
        for k in ["name", "email", "note", "processedAt"] {
            if let Some(v) = o.get(k).filter(|v| !v.is_null()) {
                input[k] = v.clone();
            }
        }
        // The fixture's own lines when it gives them (`{ title, quantity, priceSet }`: Get analytics data reads them).
        if let Some(lines) = o.get("lineItems").and_then(Value::as_array).filter(|l| !l.is_empty()) {
            input["lineItems"] = Value::Array(lines.iter().map(|l| {
                let amount = l.pointer("/priceSet/shopMoney/amount").cloned().unwrap_or(json!("1.00"));
                json!({ "title": l.get("title").cloned().unwrap_or(json!("Flowcal line")), "quantity": l.get("quantity").cloned().unwrap_or(json!(1)), "priceSet": { "shopMoney": { "amount": amount, "currencyCode": "USD" } } })
            }).collect());
        }
        let r = self.gql("mutation($o: OrderCreateOrderInput!) { orderCreate(order: $o) { order { id } userErrors { field message code } } }", json!({ "o": input }))?;
        Self::user_errors(&r["orderCreate"], "orderCreate")?;
        let id = r.pointer("/orderCreate/order/id").and_then(Value::as_str).unwrap_or("").to_string();
        self.remember(o.get("id").and_then(Value::as_str).unwrap_or(&id), &id);
        Ok(id)
    }

    /// A search query with the fixture's ids (`id:<n>` terms) put in lsf's.
    fn query_to_lsf(&self, q: &str) -> String {
        let re = regex::Regex::new(r"\bid:(\S+)").expect("a valid pattern");
        re.replace_all(q, |c: &regex::Captures| {
            let v = c[1].trim_matches(['"', '\'']);
            let hit = self.to_lsf.iter().find(|(f, _)| f.as_str() == v || f.rsplit('/').next() == Some(v));
            match hit {
                Some((_, l)) => format!("id:{}", l.rsplit('/').next().unwrap_or(l)),
                None => c[0].to_string(),
            }
        })
        .into_owned()
    }
}

impl Store for LsfStore {
    fn semantics(&self) -> &'static str {
        self.pin
    }

    fn now(&self) -> String {
        self.now.clone()
    }

    fn set_now(&mut self, t: &str) {
        if let Err(e) = self.set_clock(t) {
            self.warnings.borrow_mut().push(format!("lsf clock: {e}"));
        }
    }

    fn find(&self, id: &str) -> Result<Value> {
        match self.fetch(&self.lsf_id(id))? {
            Some(r) => Ok(r),
            None => error(format!("no resource {id}")),
        }
    }

    fn tags_add(&mut self, id: &str, tags: &[Value]) -> Result<Value> {
        self.tags_write("tagsAdd", id, tags)
    }

    fn metafields_set(&mut self, items: &[Value]) -> Result<Value> {
        let input: Vec<Value> = items.iter().map(|m| {
            let mut x = json!({ "ownerId": self.lsf_id(m.get("ownerId").and_then(Value::as_str).unwrap_or("")), "namespace": m["namespace"], "key": m["key"], "value": crate::js_string(m.get("value").unwrap_or(&Value::Null)) });
            if let Some(t) = m.get("type").filter(|t| !t.is_null()) {
                x["type"] = t.clone();
            }
            x
        }).collect();
        let r = self.gql("mutation($m: [MetafieldsSetInput!]!) { metafieldsSet(metafields: $m) { userErrors { field message code } } }", json!({ "m": input }))?;
        let out = r["metafieldsSet"].clone();
        if out["userErrors"].as_array().is_none_or(Vec::is_empty) {
            for m in items {
                let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                self.writes.push(json!({ "at": self.now, "op": "metafieldsSet", "id": s("ownerId"), "key": format!("{}.{}", s("namespace"), s("key")), "value": m.get("value").cloned().unwrap_or(Value::Null) }));
            }
        }
        Ok(json!({ "userErrors": out.get("userErrors").cloned().unwrap_or(json!([])) }))
    }

    /// Any mutation of lsf's schema: the document is built from introspection (the arguments the variables give,
    /// the payload's scalars, `{ id }` of its objects, the scalars of its error lists). Ids are mapped both ways; a
    /// `...Create` whose input names an `id` lsf does not know creates the record and maps that id to lsf's.
    fn mutate(&mut self, name: &str, vars: &Value) -> Result<Value> {
        match name {
            "tagsAdd" => return self.tags_add(vars["id"].as_str().unwrap_or(""), vars["tags"].as_array().map(Vec::as_slice).unwrap_or(&[])),
            "tagsRemove" => return self.tags_write("tagsRemove", vars["id"].as_str().unwrap_or(""), vars["tags"].as_array().map(Vec::as_slice).unwrap_or(&[])),
            "metafieldsSet" => return self.metafields_set(vars["metafields"].as_array().map(Vec::as_slice).unwrap_or(&[])),
            _ => {}
        }
        let (args, payload) = self.mutation_shape(name)?;
        let mut lvars = Map::new();
        let mut defs = vec![];
        let mut call = vec![];
        let mut fixture_id = None;
        for (arg, ty) in &args {
            let Some(v) = vars.get(arg) else { continue };
            let mut v = self.to_lsf_ids(v.clone());
            // A line's `lineItemGroup` (a bundle made at checkout) is a fixture-store extension: Admin's
            // OrderCreateLineItemInput has no such field, so lsf, as Shopify, cannot make one. Dropped, with a warning.
            if name == "orderCreate" {
                for line in v.get_mut("lineItems").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                    if line.remove("lineItemGroup").is_some_and(|g| !g.is_null()) {
                        self.warnings.borrow_mut().push("not covered on lsf: orderCreate makes no line item group (a bundle line); lineItemGroup dropped".into());
                    }
                }
            }
            if name.ends_with("Create") {
                if let Some(id) = v.get("id").and_then(Value::as_str).filter(|id| !self.to_fix.contains_key(*id)).map(str::to_string) {
                    v.as_object_mut().expect("an input object").remove("id");
                    fixture_id = Some(id);
                }
            }
            defs.push(format!("${arg}: {ty}"));
            call.push(format!("{arg}: ${arg}"));
            lvars.insert(arg.clone(), v);
        }
        // The inventory quantity mutations take an idempotency key as of Admin 2026-04, and lsf requires it (l5-inventory
        // M2; the seed's inventorySetQuantities already sends one).
        let idem = if matches!(name, "inventoryAdjustQuantities" | "inventorySetQuantities" | "inventoryMoveQuantities") {
            format!(" @idempotent(key: \"flowcal-{name}-{}-{}\")", self.writes.len(), self.now.replace([':', '-'], ""))
        } else {
            String::new()
        };
        let doc = if defs.is_empty() { format!("mutation {{ r: {name}{idem} {{ {payload} }} }}") } else { format!("mutation({}) {{ r: {name}({}){idem} {{ {payload} }} }}", defs.join(", "), call.join(", ")) };
        let r = self.gql(&doc, Value::Object(lvars))?.get("r").cloned().unwrap_or(Value::Null);
        if name.ends_with("Create") {
            let ty = name.strip_suffix("Create").unwrap_or(name).to_lowercase();
            let mut created: Vec<String> = r.as_object().into_iter().flatten().filter_map(|(_, x)| x.get("id").and_then(Value::as_str)).filter(|id| !self.to_fix.contains_key(*id)).map(str::to_string).collect();
            // The record of the mutation's own type first (productCreate -> a Product).
            created.sort_by_key(|id| gid_kind(id).map(str::to_lowercase) != Some(ty.clone()));
            if let Some(lid) = created.first() {
                let fid = fixture_id.unwrap_or_else(|| lid.clone());
                self.remember(&fid, lid);
            }
        }
        let r = self.to_fixture(r);
        // The resource the mutation answers (its fixture id), for the triggers a write fires (scenario::events_of).
        let id = r.as_object().into_iter().flatten().find_map(|(_, x)| x.get("id").and_then(Value::as_str)).map(str::to_string);
        self.writes.push(json!({ "at": self.now, "op": name, "vars": vars, "id": id }));
        Ok(r)
    }

    /// The query as given, the fixture's ids in its variables put in lsf's (and in `id:` search terms of its string
    /// variables) and lsf's answered back as the fixture's. A seeded store answers a root connection (Get data's
    /// search, `{ nodes }`) with the customers and orders seeded or created only, as `search` does: lsf's default shop holds a
    /// customer of its own.
    fn query(&self, gql: &str, vars: &Value) -> Result<Value> {
        let mut v = self.to_lsf_ids(vars.clone());
        for x in v.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            if let Value::String(s) = x {
                *s = self.query_to_lsf(s);
            }
        }
        let mut d = self.gql(gql, v)?;
        if self.seeded {
            for nodes in d.as_object_mut().into_iter().flat_map(|m| m.values_mut()).filter_map(|r| r.get_mut("nodes").and_then(Value::as_array_mut)) {
                // Customers and orders only (what `search` filtered): records lsf makes on the way (transactions,
                // variants, fulfillment orders) are the run's own.
                nodes.retain(|n| n.get("id").and_then(Value::as_str).is_none_or(|id| !matches!(gid_kind(id), Some("Customer" | "Order")) || self.known.iter().any(|k| k == id)));
            }
        }
        Ok(self.to_fixture(d))
    }

    fn customer_update(&mut self, args: &Value) -> Result<Value> {
        let mut input = json!({ "id": self.lsf_id(args.get("id").and_then(Value::as_str).unwrap_or("")) });
        if let Some(e) = args.get("email").filter(|e| !e.is_null()) {
            input["email"] = e.clone();
        }
        let q = format!("mutation($i: CustomerInput!) {{ customerUpdate(input: $i) {{ customer {{ {CUSTOMER_FIELDS} }} userErrors {{ field message }} }} }}");
        let r = self.gql(&q, json!({ "i": input }))?;
        let c = r.pointer("/customerUpdate/customer").map(|c| self.resource(c)).unwrap_or(Value::Null);
        Ok(json!({ "customer": c, "userErrors": r.pointer("/customerUpdate/userErrors").cloned().unwrap_or(json!([])) }))
    }

    fn order_create(&mut self, order: &Value) -> Result<Value> {
        let now = self.now.clone();
        let id = self.create_order(order, &now)?;
        match self.fetch(&id)? {
            Some(o) => Ok(o),
            None => error(format!("lsf: the order {id} it created is not found")),
        }
    }

    fn snapshot(&self) -> Result<Value> {
        let ids: Vec<String> = if self.seeded {
            self.known.clone()
        } else {
            snapshot_ids(|q, vars| self.gql(q, vars))?
        };
        let (mut customers, mut orders, mut others) = (vec![], vec![], vec![]);
        for id in ids {
            let Some(r) = self.fetch(&id)? else { continue };
            let mut m = Map::new();
            let other = !matches!(gid_kind(&id), Some("Customer" | "Order"));
            for k in ["id", "email", "name", "metafields", "updatedAt", "note", "status", "displayFinancialStatus", "displayFulfillmentStatus", "closed", "cancelledAt"] {
                if let Some(v) = r.get(k).filter(|_| other || !["note", "status"].contains(&k)) {
                    m.insert(k.into(), v.clone());
                }
            }
            let mut tags: Vec<Value> = r.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
            tags.sort_by(|a, b| crate::js_string(a).encode_utf16().cmp(crate::js_string(b).encode_utf16()));
            m.insert("tags".into(), Value::Array(tags));
            match gid_kind(&id) {
                Some("Order") => {
                    m.remove("metafields");
                    orders.push(Value::Object(m))
                }
                Some("Customer") => customers.push(Value::Object(m)),
                // Another type, as the fixture store lists it: read through its FRAGMENTS line (none: left out).
                _ if m.contains_key("id") => others.push(Value::Object(m)),
                _ => {}
            }
        }
        let mut out = json!({ "customers": customers, "orders": orders });
        if !others.is_empty() {
            out["others"] = Value::Array(others);
        }
        Ok(out)
    }

    fn writes(&self) -> Vec<Value> {
        self.writes.clone()
    }

    fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.warnings.borrow_mut())
    }

    fn search(&mut self, kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64) -> Result<Vec<Value>> {
        if first > 100 {
            return error("Get data returns at most 100 items");
        }
        let fields = match kind {
            "customers" => CUSTOMER_FIELDS,
            "orders" => ORDER_FIELDS,
            _ => return crate::not_covered(format!("search on {kind}")),
        };
        let q = format!("query($q: String, $first: Int!, $reverse: Boolean) {{ list: {kind}(first: $first, query: $q, sortKey: {sort_key}, reverse: $reverse) {{ nodes {{ {fields} }} }} }}");
        let lq = self.query_to_lsf(query);
        let d = self.gql(&q, json!({ "q": lq, "first": first.max(0), "reverse": reverse }))?;
        let nodes = d.pointer("/list/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
        let known: Vec<&String> = self.known.iter().collect();
        Ok(nodes.iter().filter(|n| !self.seeded || n["id"].as_str().is_some_and(|i| known.iter().any(|k| *k == i))).map(|n| self.resource(n)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_pages_each_connection_in_order() {
        let mut calls = 0;
        let ids = snapshot_ids(|q, vars| {
            let kind = ["customers", "orders"][calls / 3];
            let page = calls % 3;
            calls += 1;
            assert!(q.contains(&format!("{kind}(first: 250, after: $after)")));
            assert_eq!(vars["after"], [Value::Null, json!("a"), json!("b")][page]);
            Ok(json!({ (kind): {
                "nodes": [{ "id": format!("{kind}{page}") }],
                "pageInfo": { "hasNextPage": page < 2, "endCursor": (["a", "b", "c"][page]) }
            }}))
        }).unwrap();
        assert_eq!(ids, ["customers0", "customers1", "customers2", "orders0", "orders1", "orders2"]);
    }

    #[test]
    fn snapshot_rejects_missing_or_cyclic_cursors() {
        for cursors in [vec![None], vec![Some("")], vec![Some("a"), Some("b"), Some("a")]] {
            let mut cursors = cursors.into_iter();
            let result = snapshot_ids(|_, _| {
                let cursor = cursors.next().expect("paging should have stopped");
                Ok(json!({ "customers": {
                    "nodes": [],
                    "pageInfo": { "hasNextPage": true, "endCursor": cursor }
                }}))
            });
            assert!(result.is_err());
            assert!(cursors.next().is_none());
        }
    }
}
