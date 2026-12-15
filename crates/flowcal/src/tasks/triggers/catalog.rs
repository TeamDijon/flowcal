//! Catalog and inventory triggers (wave 5): product and variant deletions and additions, stock thresholds,
//! collection and inventory item deletions, inventory transfers. Env keys: the catalogue's return fields in lower
//! camel [V tasks.json 2026-11-22]. A deletion's env is the gone resource's id and legacy id (`ID!`,
//! `UnsignedInt64`: a string in the Admin API [doc]) from the event, as draft_order_deleted's. `caused_by`:
//! inventoryTransferMarkAsReadyToShip answers `inventoryTransfer` [doc: Admin 2026-10]; the deletes answer a deleted
//! id (productDelete `deletedProductId`, collectionDelete `deletedCollectionId`), productVariantsBulkCreate a list,
//! and stock thresholds follow inventory adjustments (an `inventoryAdjustmentGroup`): fired directly or on an event.
//! Rows: notes/fidelity/wave5-catalog.md.

use crate::parse::Workflow;
use crate::store::Store;
use crate::tasks::load::{read_tree, selection, unwrap_connections};
use crate::tasks::triggers_orders::{How, Rel};
use crate::tasks::{load, Handler, Kind, Registry, Trigger};
use crate::Result;
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) {
    let t = |env_key, gql_type, caused_by| Trigger { env_key, gql_type, caused_by, extra: &["shop"] };
    r.add("shopify::admin::product_deleted", Gone { id_key: "productId", legacy_key: Some("productLegacyResourceId"), title: true });
    r.add(
        "shopify::admin::product_variant_added",
        Rel { root: "productVariant", gql_type: "ProductVariant", fire: "productVariant", caused_by: &[], related: &[("product", "product", How::Obj)] },
    );
    r.add("shopify::admin::product_variant_deleted", VariantGone);
    r.add("shopify::admin::variant_in_stock_updated", t("productVariant", "ProductVariant", &[]));
    r.add("shopify::admin::variant_out_of_stock_updated", t("productVariant", "ProductVariant", &[]));
    r.add("shopify::admin::collection_deleted", Gone { id_key: "collectionId", legacy_key: Some("collectionLegacyResourceId"), title: false });
    r.add("shopify::admin::inventory_item_deleted", Gone { id_key: "inventoryItemId", legacy_key: Some("inventoryItemLegacyResourceId"), title: false });
    r.add("shopify::admin::inventory_transfer_complete", t("inventoryTransfer", "InventoryTransfer", &[]));
    r.add("shopify::admin::inventory_transfer_ready_to_ship", t("inventoryTransfer", "InventoryTransfer", &["inventoryTransferMarkAsReadyToShip"]));
}

/// The id's trailing number as a string (`gid://shopify/Product/42` -> "42"), the Admin's UnsignedInt64 form.
fn legacy_of(id: &Value) -> Value {
    id.as_str().and_then(|s| s.rsplit('/').next()).filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())).map_or(Value::Null, |t| json!(t))
}

/// A deletion trigger: env `id_key` (from the event's key or its `id`), `legacy_key` (the event's, or the id's
/// number), and for a product its `title` (the event's; fired by id while the store still holds the product, its
/// title read from it; null otherwise [I]).
pub(crate) struct Gone {
    pub id_key: &'static str,
    pub legacy_key: Option<&'static str>,
    pub title: bool,
}

impl Handler for Gone {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_roots(&self) -> Vec<&'static str> {
        let mut v = vec![self.id_key];
        v.extend(self.legacy_key);
        if self.title {
            v.push("title");
        }
        v.push("shop");
        v
    }
    fn open(&self, event: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Value> {
        let id = event.get(self.id_key).or_else(|| event.get("id")).cloned().unwrap_or(Value::Null);
        let mut env = Map::new();
        if let Some(k) = self.legacy_key {
            env.insert(k.into(), event.get(k).cloned().unwrap_or_else(|| legacy_of(&id)));
        }
        if self.title {
            let title = match event.get("title") {
                Some(t) => t.clone(),
                None => match id.as_str() {
                    Some(i) => store.query("query($id: ID!) { r: product(id: $id) { title } }", &json!({ "id": i })).ok().and_then(|d| d.pointer("/r/title").cloned()).unwrap_or(Value::Null),
                    None => Value::Null,
                },
            };
            env.insert("title".into(), title);
        }
        env.insert(self.id_key.into(), id);
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}

/// Product variant deleted: env `product` (Product!), `productVariantId`, `productVariantLegacyResourceId`,
/// `inventoryQuantityPrior` (Int!) [V tasks.json]. From the event; fired by id (the variant's) while the store
/// still holds it, its product is read through `productVariant.product`, else from the event's `productId`; the
/// prior quantity is the event's, null by id [I].
struct VariantGone;

impl Handler for VariantGone {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn env_roots(&self) -> Vec<&'static str> {
        vec!["product", "productVariantId", "productVariantLegacyResourceId", "inventoryQuantityPrior", "shop"]
    }
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let id = event.get("productVariantId").or_else(|| event.get("id")).cloned().unwrap_or(Value::Null);
        let mut env = Map::new();
        let product = if let Some(p) = event.get("product") {
            p.clone()
        } else if let Some(pid) = event.get("productId").and_then(Value::as_str) {
            load::resource(store, wf, "product", "Product", pid)?
        } else if let Some(vid) = id.as_str() {
            let mut tree = read_tree(wf, "product");
            if !tree.iter().any(|f| f.name == "id") {
                tree.insert(0, crate::graphql::Field { name: "id".into(), alias: "id".into(), args: Map::new(), sub: None });
            }
            let q = format!("query($id: ID!) {{ r: productVariant(id: $id) {{ product {{ {} }} }} }}", selection(&tree));
            store.query(&q, &json!({ "id": vid })).ok().and_then(|d| d.pointer("/r/product").cloned()).map(unwrap_connections).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        env.insert("product".into(), product);
        env.insert("productVariantLegacyResourceId".into(), event.get("productVariantLegacyResourceId").cloned().unwrap_or_else(|| legacy_of(&id)));
        env.insert("productVariantId".into(), id);
        env.insert("inventoryQuantityPrior".into(), event.get("inventoryQuantityPrior").cloned().unwrap_or(Value::Null));
        if let Some(s) = event.get("shop") {
            env.insert("shop".into(), s.clone());
        }
        Ok(Value::Object(env))
    }
}
