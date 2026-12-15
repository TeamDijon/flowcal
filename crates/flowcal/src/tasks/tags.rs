//! The tags family: add and remove tags on an order, a customer, a product, a draft order (every tag task of the
//! catalogue). Step input as the store renders it: the id field and the tags list [V oracle day 2026-11-22, add order
//! and customer tags; the others the same shape, [doc]]. One `tagsAdd(id, tags)` / `tagsRemove(id, tags)` call;
//! a tag the resource lacks is no error in `tagsRemove` (Admin reference) and a userError fails the step.

use super::{write, Registry, F};
use serde_json::json;

/// `tags!(registry, task id, id field, mutation)`: the write `{ <id field>, tags }` -> `<mutation>(id, tags)`.
macro_rules! tags {
    ($r:ident, $task:literal, $id:literal, $m:literal) => {
        $r.add($task, write(&[F::Text($id), F::List("tags")], $m, |i| json!({ "id": i[$id], "tags": i["tags"] })))
    };
}

pub fn register(r: &mut Registry) {
    tags!(r, "shopify::admin::add_order_tags", "order_id", "tagsAdd");
    tags!(r, "shopify::admin::remove_order_tags", "order_id", "tagsRemove");
    tags!(r, "shopify::admin::add_customer_tags", "customer_id", "tagsAdd");
    tags!(r, "shopify::admin::remove_customer_tags", "customer_id", "tagsRemove");
    tags!(r, "shopify::admin::add_product_tags", "product_id", "tagsAdd");
    tags!(r, "shopify::admin::remove_product_tags", "product_id", "tagsRemove");
    tags!(r, "shopify::admin::add_draft_order_tags", "draft_order_id", "tagsAdd");
    tags!(r, "shopify::admin::remove_draft_order_tags", "draft_order_id", "tagsRemove");
}
