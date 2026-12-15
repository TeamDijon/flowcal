//! A trigger's resource, loaded from the store with the fields the workflow reads: the paths in its Liquid, its
//! conditions and its For each lists (`order.customer.email`, `lineItemsForeachitem.lineItemGroup.productId` under a
//! For each on `order.lineItems`), and the sub-selection Run code's input query asks of the key. Flow gives a
//! workflow only what it reads (Get data, 2026-11-22); a trigger is assumed to do the same [I].

use crate::graphql::Field;
use crate::parse::Workflow;
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Map, Value};

/// Admin fields that are connections (`(first:) { nodes }`) where Flow shows a plain list. A family whose trigger
/// reads another one adds it here.
pub const CONNECTIONS: &[&str] = &["lineItems", "metafields", "fulfillmentOrders", "variants", "collections", "products", "orders", "media", "events", "fulfillmentLineItems", "merchantRequests"];

fn insert(tree: &mut Vec<Field>, path: &[&str]) {
    let Some((head, rest)) = path.split_first() else { return };
    let i = match tree.iter().position(|f| f.name == *head) {
        Some(i) => i,
        None => {
            tree.push(Field { name: head.to_string(), alias: head.to_string(), args: Map::new(), sub: None });
            tree.len() - 1
        }
    };
    if !rest.is_empty() {
        insert(tree.get_mut(i).expect("just found").sub.get_or_insert_with(Vec::new), rest);
    }
}

fn merge(tree: &mut Vec<Field>, sel: &[Field], prefix: &mut Vec<String>) {
    for f in sel {
        prefix.push(f.name.clone());
        match &f.sub {
            Some(sub) => merge(tree, sub, prefix),
            None => insert(tree, &prefix.iter().map(String::as_str).collect::<Vec<_>>()),
        }
        prefix.pop();
    }
}

/// The fields of `key` the workflow reads, as a tree.
pub fn read_tree(wf: &Workflow, key: &str) -> Vec<Field> {
    let mut tree = vec![];
    // Item names of For each lists under the key: `lineItemsForeachitem` -> ["lineItems"].
    let mut items: Vec<(String, Vec<String>)> = vec![(key.to_string(), vec![]), (format!("{key}Foreachitem"), vec![])];
    // A nested For each's list is under the outer loop's item (`getOrderDataForeachitem.lineItems`): two passes, so
    // the outer loop's item is known whatever the steps' order.
    for _ in 0..2 {
        for s in wf.steps.iter().filter(|s| s.kind == "FOREACH") {
            let path = s.field("listpath").and_then(Value::as_str).unwrap_or("");
            let segs: Vec<&str> = path.split('.').collect();
            let item = format!("{}Foreachitem", segs[segs.len() - 1]);
            if segs.len() < 2 || items.iter().any(|(n, _)| *n == item) {
                continue;
            }
            let Some(mut p) = items.iter().find(|(n, _)| n == segs[0]).map(|(_, p)| p.clone()) else { continue };
            p.extend(segs[1..].iter().map(|x| x.to_string()));
            insert(&mut tree, &p.iter().map(String::as_str).collect::<Vec<_>>());
            items.push((item, p));
        }
    }
    // Liquid for loops: `{% for li in order.lineItems %}` reads `li.quantity` as `order.lineItems.quantity`.
    for s in wf.steps.iter().filter(|s| s.task_id() != "shopify::flow::run_code") {
        for v in s.fields.iter().filter(|(id, _)| *id != "trigger_fields").map(|(_, v)| v) {
            let Value::String(text) = v else { continue };
            for (var, path) in crate::liquid::for_aliases(text) {
                let segs: Vec<&str> = path.split('.').collect();
                let Some(base) = items.iter().find(|(n, _)| n == segs[0]).map(|(_, p)| p.clone()) else { continue };
                let mut p = base;
                p.extend(segs[1..].iter().map(|x| x.to_string()));
                if !p.is_empty() {
                    insert(&mut tree, &p.iter().map(String::as_str).collect::<Vec<_>>());
                }
                items.push((var, p));
            }
        }
    }
    // Condition quantifiers: `(order.lineItems any? |lineItems_item| (lineItems_item.customAttributes any?
    // |customAttributes_item| (customAttributes_item.key == '_status')))` reads `order.lineItems.customAttributes.key`;
    // outer before inner, so a nested list resolves through its parent's variable (a preorder flow).
    let quant = regex::Regex::new(r"([A-Za-z_][\w.]*)\s+(?:any|all|none|all_and_list_not_empty)\?\s*\|\s*(\w+)\s*\|").expect("a valid pattern");
    for s in wf.steps.iter().filter(|s| s.kind == "CONDITION") {
        let Some(Value::String(text)) = s.field("condition") else { continue };
        for c in quant.captures_iter(text) {
            let segs: Vec<&str> = c[1].split('.').collect();
            let Some(base) = items.iter().find(|(n, _)| n == segs[0]).map(|(_, p)| p.clone()) else { continue };
            let mut p = base;
            p.extend(segs[1..].iter().map(|x| x.to_string()));
            if !p.is_empty() {
                insert(&mut tree, &p.iter().map(String::as_str).collect::<Vec<_>>());
            }
            items.push((c[2].to_string(), p));
        }
    }
    for (name, prefix) in &items {
        let re = regex::Regex::new(&format!(r"\b{name}((?:\.[A-Za-z_]\w*)+)")).expect("a valid pattern");
        for s in &wf.steps {
            let run_code = s.task_id() == "shopify::flow::run_code";
            for (id, v) in &s.fields {
                let Value::String(text) = v else { continue };
                // An Updated trigger's `trigger_fields` (`["fulfillmentOrder.status"]`) names the fields it watches,
                // not what the workflow reads: the run loads what its steps read.
                if (run_code && id != "input") || id == "trigger_fields" {
                    continue;
                }
                for m in re.captures_iter(text) {
                    let mut p: Vec<&str> = prefix.iter().map(String::as_str).collect();
                    p.extend(m[1].split('.').filter(|x| !x.is_empty()));
                    insert(&mut tree, &p);
                }
                // A property a list filter names, along a chain of filters that keep the list's items:
                // `getCustomerData | map: "email"`, `order.lineItems | sort: "currentQuantity" | map: "vendor"`,
                // `order.lineItems | where: "requiresShipping", true | map: "id"` [V stress 11-23, l2-liquid
                // runs/s3.stepruns.json step 1 loads each]. `map` ends the chain (its result is the property's values).
                let by_filter = regex::Regex::new(&format!(r#"\b{name}((?:\.[A-Za-z_]\w*)*)((?:\s*\|\s*[a-z_]+(?:\s*:\s*(?:"[^"]*"|'[^']*'|[^|}}%"'])*)?)+)"#)).expect("a valid pattern");
                let filter = regex::Regex::new(r#"^\s*([a-z_]+)\s*(?::\s*["']([A-Za-z_][\w.]*)["'])?"#).expect("a valid pattern");
                for m in by_filter.captures_iter(text) {
                    for f in m[2].split('|').skip(1) {
                        let Some(c) = filter.captures(f) else { break };
                        let fname = &c[1];
                        if !matches!(fname, "map" | "where" | "sort" | "sort_natural" | "find" | "reject" | "sum" | "uniq" | "reverse" | "compact" | "first" | "last") {
                            break;
                        }
                        if let Some(arg) = c.get(2) {
                            let mut p: Vec<&str> = prefix.iter().map(String::as_str).collect();
                            p.extend(m[1].split('.').filter(|x| !x.is_empty()));
                            p.extend(arg.as_str().split('.'));
                            insert(&mut tree, &p);
                        }
                        if matches!(fname, "map" | "first" | "last" | "sum") {
                            break;
                        }
                    }
                }
            }
        }
    }
    for s in wf.steps.iter().filter(|s| s.task_id() == "shopify::flow::run_code") {
        if let Some(Value::String(q)) = s.field("input") {
            if let Ok(sel) = crate::graphql::parse_selection(q) {
                if let Some(sub) = sel.into_iter().find(|f| f.name == key).and_then(|f| f.sub) {
                    merge(&mut tree, &sub, &mut vec![]);
                }
            }
        }
    }
    patch_handles(&mut tree, &wf.patched);
    tree
}

/// A metafield variable's handle (`order.vipFlag.value`, root.patched_fields) is the aliased field
/// `vipFlag: metafield(namespace:, key:) { value type }`: its `type` types the value ([`typed_metafield`]).
fn patch_handles(tree: &mut [Field], patched: &[crate::parse::Patched]) {
    for f in tree.iter_mut() {
        if let Some(p) = patched.iter().find(|p| p.handle == f.name) {
            f.name = "metafield".into();
            f.args.insert("namespace".into(), json!(p.namespace));
            f.args.insert("key".into(), json!(p.key));
            let sub = f.sub.get_or_insert_with(Vec::new);
            for k in ["value", "type"] {
                if !sub.iter().any(|s| s.name == k) {
                    sub.push(Field { name: k.into(), alias: k.into(), args: Map::new(), sub: None });
                }
            }
        } else if let Some(sub) = &mut f.sub {
            patch_handles(sub, patched);
        }
    }
}

/// The Admin GraphQL selection of a tree, `id` first; connections as `(first: 250) { nodes { ... } }` (the hand list
/// [`CONNECTIONS`]: the tree's type is not known).
pub fn selection(tree: &[Field]) -> String {
    sel(tree, None, true)
}

/// The selection of a tree of `gql_type`: a field whose Admin type is a connection is one (`company.locations`,
/// `contacts`), by the catalogue; through a type the catalogue lacks, the hand list.
pub fn selection_of(tree: &[Field], gql_type: &str) -> String {
    sel(tree, Some(gql_type), true)
}

/// A field's Admin type without `!` and `[]` (a connection as itself), by the catalogue.
fn field_type(parent: &str, name: &str) -> Option<String> {
    crate::validate::admin_types().get(parent)?.get(name)?.as_str().map(|t| t.trim_matches(|c| c == '[' || c == ']' || c == '!').to_string())
}

fn sel(tree: &[Field], ty: Option<&str>, top: bool) -> String {
    let mut parts: Vec<String> = vec![];
    if top && !tree.iter().any(|f| f.name == "id") {
        parts.push("id".into());
    }
    for f in tree {
        let fty = ty.and_then(|t| field_type(t, &f.name));
        let conn = match &fty {
            Some(t) => t.ends_with("Connection"),
            None => CONNECTIONS.contains(&f.name.as_str()),
        };
        let node = fty.as_deref().map(crate::validate::connection_node);
        let inner = match (&f.sub, f.name.as_str()) {
            (Some(sub), _) => Some(sel(sub, node.as_deref(), false)),
            (None, "metafields") => Some("namespace key value type".into()),
            (None, _) if conn => Some("id".into()),
            // An object read whole (`order.customer empty_or_nil?`): its id (GraphQL needs a selection).
            (None, _) if node.as_deref().is_some_and(|t| crate::validate::admin_types().get(t).is_some_and(|o| o.get("id").is_some())) => Some("id".into()),
            (None, _) => None,
        };
        let mut head = if f.alias != f.name { format!("{}: {}", f.alias, f.name) } else { f.name.clone() };
        if !f.args.is_empty() {
            head = format!("{head}({})", f.args.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "));
        }
        parts.push(match inner {
            Some(s) if conn || f.name == "metafields" => format!("{head}(first: 250) {{ nodes {{ {s} }} }}"),
            Some(s) => format!("{head} {{ {s} }}"),
            None => head,
        });
    }
    parts.join(" ")
}

/// The store's JSON as Flow gives it to a workflow, by the Admin type catalogue: Decimal, Money and Float as numbers
/// (a Float: Liquid prints `600.0`), Int and UnsignedInt64 as integers (`numberOfOrders`, `legacyResourceId`). The
/// Admin's JSON (lsf, the fixture store) gives Decimal, Money and UnsignedInt64 as text; Flow's env holds numbers
/// [V stress 11-23: l1-conditions runs/probe-p2-order.stepruns.json step 1 (`amount` 600), l2-liquid runs/s3, s6
/// (`amount`, `numberOfOrders`, `legacyResourceId`), l7-runcode runs/c06-input-order, c11-points-sum]. A field the
/// catalogue lacks (an alias, an app's field) stays as given.
pub fn typed(v: Value, gql_type: &str) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(|x| typed(x, gql_type)).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| {
            let x = match field_type(gql_type, &k) {
                Some(t) => typed_as(x, &crate::validate::connection_node(&t)),
                // An alias on a type with metafields: a metafield variable.
                None if field_type(gql_type, "metafield").is_some() => typed_metafield(x),
                None => x,
            };
            (k, x)
        }).collect()),
        x => x,
    }
}

/// The type of a root field's answer (`products` -> Product, `metaobjectByHandle` -> Metaobject); "" when unknown.
pub fn root_type(field: &str) -> String {
    field_type("QueryRoot", field).map(|t| crate::validate::connection_node(&t)).unwrap_or_default()
}

fn typed_as(x: Value, t: &str) -> Value {
    let text = |x: &Value| match x {
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    match (t, &x) {
        (_, Value::Array(a)) => Value::Array(a.iter().cloned().map(|e| typed_as(e, t)).collect()),
        ("Decimal" | "Money" | "Float", _) => text(&x).and_then(serde_json::Number::from_f64).map_or(x, Value::Number),
        ("Int" | "UnsignedInt64", Value::String(s)) => s.trim().parse::<i64>().map(|i| json!(i)).or_else(|_| s.trim().parse::<u64>().map(|u| json!(u))).unwrap_or(x),
        ("Int" | "UnsignedInt64", Value::Number(n)) if n.is_f64() => n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map_or(x.clone(), |f| json!(f as i64)),
        _ if crate::validate::admin_types().get(t).is_some_and(Value::is_object) => typed(x, t),
        _ => x,
    }
}

/// A metafield variable's object (`{ value, type }`, [`patch_handles`]): the value typed by the metafield's type, as
/// the store types it from the definition (boolean, number_integer, number_decimal, list.*) [V stress 11-23, save of
/// l1-conditions probe-p3-alias.json: "'order.vipFlag.value' is String" without a definition; with one, the type I];
/// another type stays text.
fn typed_metafield(x: Value) -> Value {
    let Value::Object(mut o) = x else { return x };
    let (Some(Value::String(t)), Some(Value::String(v))) = (o.get("type").cloned(), o.get("value").cloned()) else { return Value::Object(o) };
    let typed = match t.as_str() {
        "boolean" => match v.as_str() {
            "true" => json!(true),
            "false" => json!(false),
            _ => json!(v),
        },
        "number_integer" => v.trim().parse::<i64>().map_or(json!(v), |i| json!(i)),
        "number_decimal" => v.trim().parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or(json!(v), Value::Number),
        l if l.starts_with("list.") => serde_json::from_str::<Value>(&v).ok().filter(Value::is_array).unwrap_or(json!(v)),
        _ => json!(v),
    };
    o.insert("value".into(), typed);
    Value::Object(o)
}

/// `{ nodes: [...] }` becomes the list, at any depth: Flow shows connections as lists.
pub fn unwrap_connections(v: Value) -> Value {
    match v {
        Value::Object(o) if o.len() == 1 && o.get("nodes").is_some_and(Value::is_array) => unwrap_connections(o.into_iter().next().map(|(_, x)| x).unwrap_or(Value::Null)),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, unwrap_connections(x))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(unwrap_connections).collect()),
        x => x,
    }
}

/// `src`'s keys that `dst` lacks, added at any depth (objects key by key, lists of the same length item by item):
/// what an event carries wins, the store fills the rest.
pub fn fill_absent(dst: &mut Value, src: &Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(k) {
                    Some(x) => fill_absent(x, v),
                    None => {
                        d.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (Value::Array(d), Value::Array(s)) if d.len() == s.len() => d.iter_mut().zip(s).for_each(|(x, y)| fill_absent(x, y)),
        _ => {}
    }
}

/// An event's resource completed from the store: every object with an `id` that lacks a field of `tree` is filled
/// from the store's record of that id (the event's own values kept), at any depth (`dispute.order.customer`). A
/// record the store does not hold, or a type it cannot answer, leaves the value as given.
pub fn complete(store: &mut dyn Store, v: &mut Value, tree: &[Field]) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|x| complete(store, x, tree)),
        Value::Object(o) => {
            let lacks = tree.iter().any(|f| !o.contains_key(&f.name));
            let id = o.get("id").and_then(Value::as_str).map(str::to_string);
            if let (true, Some(id)) = (lacks, id) {
                if let Some(t) = crate::store::gid_type(&id).filter(|t| !t.is_empty()) {
                    let mut field = t.to_string();
                    field[..1].make_ascii_lowercase();
                    let q = format!("query($id: ID!) {{ r: {field}(id: $id) {{ {} }} }}", selection(tree));
                    if let Ok(d) = store.query(&q, &json!({ "id": id })) {
                        if let Some(r) = d.get("r").filter(|r| r.is_object()) {
                            fill_absent(v, &unwrap_connections(r.clone()));
                        }
                    }
                }
            }
            if let Value::Object(o) = v {
                for f in tree {
                    if let (Some(sub), Some(x)) = (&f.sub, o.get_mut(&f.name)) {
                        complete(store, x, sub);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The first path of a tree through a segment named like a type (a capital first letter): a union member.
fn union_member(tree: &[Field], prefix: &str) -> Option<String> {
    tree.iter().find_map(|f| {
        let p = format!("{prefix}.{}", f.alias);
        if f.name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Some(p);
        }
        f.sub.as_deref().and_then(|s| union_member(s, &p))
    })
}

/// The resource `id` of `gql_type`, with the fields the workflow reads of `key`.
pub fn resource(store: &mut dyn Store, wf: &Workflow, key: &str, gql_type: &str, id: &str) -> Result<Value> {
    let tree = read_tree(wf, key);
    // A union or interface member (`purchasingEntity.PurchasingCompany.company`, `discount.DiscountCodeBasic.codes`):
    // Flow's templates read them (an inline fragment `... on PurchasingCompany`), which Flowcal's loader does not
    // build: loud, not a null read quietly (phase 1c bug 3; the store's env shape for a member I).
    if let Some(p) = union_member(&tree, key) {
        return crate::not_covered(format!("union member path {p} (an inline fragment `... on {}`)", p.rsplit('.').next().unwrap_or("")));
    }
    // A workflow that reads nothing but the id needs no query: the event names it [I].
    if tree.iter().all(|f| f.name == "id" && f.sub.is_none()) {
        return Ok(json!({ "id": id }));
    }
    // The Admin's root field is the type in lower camel, but for the discount nodes: `automaticDiscountNode(id:)` and
    // `codeDiscountNode(id:)` [doc shopify.dev queries/automaticDiscountNode; lsf 0.3.0 answers both, 2026-11-23].
    let mut field = match gql_type {
        "DiscountAutomaticNode" => "automaticDiscountNode".to_string(),
        "DiscountCodeNode" => "codeDiscountNode".to_string(),
        t => t.to_string(),
    };
    field[..1].make_ascii_lowercase();
    let q = format!("query($id: ID!) {{ r: {field}(id: $id) {{ {} }} }}", selection_of(&tree, gql_type));
    let d = store.query(&q, &json!({ "id": id }))?;
    match d.get("r") {
        Some(r) if !r.is_null() => Ok(typed(unwrap_connections(r.clone()), gql_type)),
        _ => error(format!("no {gql_type} {id}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_paths_and_for_each_items_make_one_selection() {
        let wf = crate::parse::parse_text(&json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [
            { "step_id": "1", "task_id": "shopify::admin::order_created", "task_type": "TRIGGER", "config_field_values": [] },
            { "step_id": "2", "task_type": "FOREACH", "config_field_values": [{ "config_field_id": "listpath", "value": "order.lineItems" }] },
            { "step_id": "3", "task_id": "shopify::flow::print", "task_type": "ACTION", "config_field_values": [{ "config_field_id": "message", "value": "{{ order.customer.email }} {{ lineItemsForeachitem.lineItemGroup.productId }} {{ order.name }}" }] }
        ], "links": [] } }).to_string()).unwrap();
        assert_eq!(selection(&read_tree(&wf, "order")), "id lineItems(first: 250) { nodes { lineItemGroup { productId } } } customer { email } name");
    }

    #[test]
    fn liquid_for_items_read_through_their_list() {
        let wf = crate::parse::parse_text(&json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [
            { "step_id": "1", "task_id": "shopify::admin::order_created", "task_type": "TRIGGER", "config_field_values": [] },
            { "step_id": "2", "task_id": "shopify::flow::print", "task_type": "ACTION", "config_field_values": [{ "config_field_id": "message", "value": "{% for li in order.lineItems %}{% if li.lineItemGroup %}{{ li.quantity }}{% endif %}{% endfor %}" }] }
        ], "links": [] } }).to_string()).unwrap();
        assert_eq!(selection(&read_tree(&wf, "order")), "id lineItems(first: 250) { nodes { lineItemGroup quantity } }");
    }

    #[test]
    fn connections_by_type_and_values_typed() {
        let tree = vec![Field { name: "locations".into(), alias: "locations".into(), args: Map::new(), sub: Some(vec![Field { name: "name".into(), alias: "name".into(), args: Map::new(), sub: None }]) }];
        assert_eq!(selection_of(&tree, "Company"), "id locations(first: 250) { nodes { name } }");
        let v = typed(json!({ "legacyResourceId": "9711", "totalPriceSet": { "shopMoney": { "amount": "600.0" } }, "lineItems": [{ "quantity": 2 }], "name": "#1" }), "Order");
        assert_eq!(v, json!({ "legacyResourceId": 9711, "totalPriceSet": { "shopMoney": { "amount": 600.0 } }, "lineItems": [{ "quantity": 2 }], "name": "#1" }));
        assert!(v.pointer("/totalPriceSet/shopMoney/amount").is_some_and(Value::is_f64));
    }

    #[test]
    fn connections_unwrap() {
        assert_eq!(unwrap_connections(json!({ "a": { "nodes": [{ "b": { "nodes": [] } }] } })), json!({ "a": [{ "b": [] }] }));
    }
}
