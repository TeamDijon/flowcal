//! The metafields family: update and remove a metafield on every owner the catalogue has (order, customer, product,
//! product variant, draft order, collection, company, company location, shop), and create a metafield definition.
//!
//! - Update (`add_<owner>_metafield` v1.0): step input `<owner>_id`, `metafield` (the field's JSON: namespace, key,
//!   type), `value` [V oracle day 2026-11-22, the customer's; the other owners the same fields, catalogue]. One
//!   `metafieldsSet` call. A definition's refusal (a type not the definition's, a value its type or regex refuses)
//!   is a userError, which fails the step.
//! - Remove (`remove_<owner>_metafield` v1.0): step input `<owner>_id`, `metafield`; one `metafieldsDelete` call
//!   ({ ownerId, namespace, key }); a metafield the owner lacks is no error (deletedMetafields: [null]) [doc].
//! - The shop's have no id field: the shop's id is read first (`{ shop { id } }`) [I].
//! - create_metafield_definition (v0.1) is a generic mutation (`metafieldDefinitionCreate`, `definition.*`): core.rs's
//!   table [V wave 2 2026-11-22, runs/tm-customer]. A key in use is a userError (TAKEN).

use super::{render_fields, user_errors, write, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

/// `set!(registry, task id, id field)`: `{ <id field>, metafield, value }` -> metafieldsSet.
macro_rules! set {
    ($r:ident, $task:literal, $id:literal) => {
        $r.add($task, write(&[F::Text($id), F::Json("metafield"), F::Text("value")], "metafieldsSet", |i| json!({ "metafields": [set_item(&i[$id], i)] })))
    };
}

/// `remove!(registry, task id, id field)`: `{ <id field>, metafield }` -> metafieldsDelete.
macro_rules! remove {
    ($r:ident, $task:literal, $id:literal) => {
        $r.add($task, write(&[F::Text($id), F::Json("metafield")], "metafieldsDelete", |i| json!({ "metafields": [delete_item(&i[$id], i)] })))
    };
}

fn set_item(owner: &Value, i: &Value) -> Value {
    let m = &i["metafield"];
    json!({ "ownerId": owner, "namespace": m["namespace"], "key": m["key"], "type": m["type"], "value": i["value"] })
}

fn delete_item(owner: &Value, i: &Value) -> Value {
    let m = &i["metafield"];
    json!({ "ownerId": owner, "namespace": m["namespace"], "key": m["key"] })
}

/// The shop's metafield tasks: the step input has no owner id; the shop's id is read from the store first.
struct ShopMetafield {
    fields: &'static [F],
    mutation: &'static str,
    item: fn(&Value, &Value) -> Value,
}

impl Handler for ShopMetafield {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: render_fields(step, env, self.fields)?, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let shop = store.query("{ shop { id } }", &json!({}))?;
        let Some(id) = shop.pointer("/shop/id").filter(|v| v.is_string()).cloned() else {
            return error("the store has no shop");
        };
        let answer = store.mutate(self.mutation, &json!({ "metafields": [(self.item)(&id, &o.input)] }))?;
        user_errors(self.mutation, &answer)?;
        o.result = answer;
        o.mutation = Some(self.mutation);
        Ok(o)
    }
}

pub fn register(r: &mut Registry) {
    set!(r, "shopify::admin::add_order_metafield", "order_id");
    set!(r, "shopify::admin::add_customer_metafield", "customer_id");
    set!(r, "shopify::admin::add_product_metafield", "product_id");
    set!(r, "shopify::admin::add_product_variant_metafield", "variant_id");
    set!(r, "shopify::admin::add_draft_order_metafield", "draft_order_id");
    set!(r, "shopify::admin::add_collection_metafield", "collection_id");
    set!(r, "shopify::admin::add_company_metafield", "company_id");
    set!(r, "shopify::admin::add_company_location_metafield", "company_location_id");
    r.add("shopify::admin::add_shop_metafield", ShopMetafield { fields: &[F::Json("metafield"), F::Text("value")], mutation: "metafieldsSet", item: set_item });

    remove!(r, "shopify::admin::remove_order_metafield", "order_id");
    remove!(r, "shopify::admin::remove_customer_metafield", "customer_id");
    remove!(r, "shopify::admin::remove_product_metafield", "product_id");
    remove!(r, "shopify::admin::remove_product_variant_metafield", "variant_id");
    remove!(r, "shopify::admin::remove_draft_order_metafield", "draft_order_id");
    remove!(r, "shopify::admin::remove_collection_metafield", "collection_id");
    remove!(r, "shopify::admin::remove_company_metafield", "company_id");
    remove!(r, "shopify::admin::remove_company_location_metafield", "company_location_id");
    r.add("shopify::admin::remove_shop_metafield", ShopMetafield { fields: &[F::Json("metafield")], mutation: "metafieldsDelete", item: delete_item });
}
