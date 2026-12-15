//! The publishing family (wave 5): delete a product or a variant, publish and unpublish a product or a variant on a
//! publication, create and delete URL redirects. Config field ids are the catalogue's [V tasks.json 2026-11-22]; the
//! mutations are Flow's action reference [doc: help.shopify.com/en/manual/shopify-flow/reference/actions/<name>] read
//! against the Admin API 2026-10 (lsf 0.3.0's schema, introspected 2026-11-22). Rows in
//! notes/fidelity/wave5-publishing.md.
//!
//! Delete product and the publish/unpublish actions are generic mutations (one Admin mutation named in the step input,
//! as core.rs's table) [I: the store's step input for these was not read; the generic envelope is assumed as for
//! every wave-2 action of one mutation]. Delete product variant and the redirects need a lookup first: custom handlers
//! with a plain step input (the rendered fields) [I]. The fixture store models none of these mutations (kit cases
//! `lsf-only`, or test runs, where the write is stubbed).

use super::core::{m, Mutation};
use super::orders::{call, flag, text};
use super::{render_fields, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    super::core::add_generic(r, TABLE);
    r.add("shopify::admin::delete_product_variant", Calls { fields: &[F::Text("variant_id")], run: delete_variant });
    r.add("shopify::admin::created_redirect_url", Calls { fields: &[F::Text("path"), F::Text("target"), F::Bool("overwrite_target", false)], run: create_redirect });
    r.add("shopify::admin::delete_redirect_url", Calls { fields: &[F::Text("path"), F::Text("target")], run: delete_redirects });
}

/// `publishablePublish(id, input: [PublicationInput!]!)`: the path `input.publicationId` makes one PublicationInput
/// object, which GraphQL's input coercion takes as a list of one (lsf accepts it, probed 2026-11-22). ProductVariant
/// is Publishable in 2026-10 (the interface's possibleTypes: Collection, Product, ProductVariant) [doc].
const TABLE: &[(&str, Mutation)] = &[
    ("shopify::admin::delete_product", m("productDelete", &[(F::Text("product_id"), "input.id")], &["product_id"])),
    ("shopify::admin::publish_product", m("publishablePublish", &[(F::Text("product_id"), "id"), (F::Text("publication_id"), "input.publicationId")], &["product_id", "publication_id"])),
    ("shopify::admin::hide_product", m("publishableUnpublish", &[(F::Text("product_id"), "id"), (F::Text("publication_id"), "input.publicationId")], &["product_id", "publication_id"])),
    (
        "shopify::admin::publish_product_variant",
        m("publishablePublish", &[(F::Text("product_variant_id"), "id"), (F::Text("publication_id"), "input.publicationId")], &["product_variant_id", "publication_id"]),
    ),
    (
        "shopify::admin::hide_product_variant",
        m("publishableUnpublish", &[(F::Text("product_variant_id"), "id"), (F::Text("publication_id"), "input.publicationId")], &["product_variant_id", "publication_id"]),
    ),
];

/// A write whose run makes its own calls: the answers kept as the step's `result`, the last mutation called naming
/// the trace entry's `mutation` (None when nothing was called).
pub struct Calls {
    pub fields: &'static [F],
    pub run: fn(&Value, &mut dyn Store) -> Result<(Value, Option<&'static str>)>,
}

impl Handler for Calls {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: render_fields(step, env, self.fields)?, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let (result, called) = (self.run)(&o.input, store)?;
        o.result = result;
        o.mutation = called;
        Ok(o)
    }
}

/// Delete product variant: 2026-10 has no productVariantDelete, only `productVariantsBulkDelete(productId,
/// variantsIds)` [doc; lsf's schema], so the variant's product is read first (`productVariant(id) { product { id } }`).
/// A product's last (default) variant cannot be deleted: the userError fails the step (lsf: "Cannot delete default
/// variant.").
fn delete_variant(i: &Value, store: &mut dyn Store) -> Result<(Value, Option<&'static str>)> {
    let Some(variant) = text(&i["variant_id"]) else { return error("delete_product_variant: variant_id is empty") };
    let d = store.query("query($id: ID!) { productVariant(id: $id) { id product { id } } }", &json!({ "id": variant }))?;
    let Some(product) = d.pointer("/productVariant/product/id").and_then(Value::as_str).map(str::to_string) else {
        return error(format!("delete_product_variant: no product variant {variant}"));
    };
    let a = call(store, "productVariantsBulkDelete", &json!({ "productId": product, "variantsIds": [variant] }))?;
    Ok((a, Some("productVariantsBulkDelete")))
}

/// The redirects whose target is `target` (and whose path is `path`, when given), exactly: the search narrows on the
/// target, the comparison is Flowcal's [I].
fn redirects(store: &mut dyn Store, path: Option<&str>, target: Option<&str>) -> Result<Vec<Value>> {
    let q = match (path, target) {
        (_, Some(t)) => format!("target:\"{}\"", t.replace('"', "\\\"")),
        (Some(p), None) => format!("path:\"{}\"", p.replace('"', "\\\"")),
        (None, None) => String::new(),
    };
    let d = store.query("query($q: String) { urlRedirects(first: 250, query: $q) { nodes { id path target } } }", &json!({ "q": q }))?;
    let nodes = d.pointer("/urlRedirects/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(nodes
        .into_iter()
        .filter(|n| path.is_none_or(|p| n["path"].as_str() == Some(p)) && target.is_none_or(|t| n["target"].as_str() == Some(t)))
        .collect())
}

/// Create redirect URL: `urlRedirectCreate(urlRedirect: { path, target })` [doc: actions/create-redirect-url]. With
/// overwrite_target ("Overwrite existing redirect": "the redirect is created even if a redirect already exists for
/// the Path" [doc]) a redirect at that path is updated to the target (`urlRedirectUpdate`) [I: how Flow overwrites is
/// not documented]. Without it, an existing path fails the step with the store's userError ("Path has already been
/// taken").
fn create_redirect(i: &Value, store: &mut dyn Store) -> Result<(Value, Option<&'static str>)> {
    let redirect = json!({ "path": i["path"], "target": i["target"] });
    if flag(&i["overwrite_target"], false) {
        if let Some(p) = text(&i["path"]) {
            if let Some(existing) = redirects(store, Some(&p), None)?.into_iter().next() {
                let a = call(store, "urlRedirectUpdate", &json!({ "id": existing["id"], "urlRedirect": redirect }))?;
                return Ok((a, Some("urlRedirectUpdate")));
            }
        }
    }
    Ok((call(store, "urlRedirectCreate", &json!({ "urlRedirect": redirect }))?, Some("urlRedirectCreate")))
}

/// Delete redirect URLs: `urlRedirectDelete(id)` on each redirect that matches [doc: actions/delete-redirect-urls
/// names urlRedirectDelete, not how redirects are matched]: the target exactly, and the path exactly when it is not
/// blank (the catalogue makes path optional) [I]. No match: the step succeeds with no call [I].
fn delete_redirects(i: &Value, store: &mut dyn Store) -> Result<(Value, Option<&'static str>)> {
    let Some(target) = text(&i["target"]) else { return error("delete_redirect_url: target is empty") };
    let path = text(&i["path"]);
    let found = redirects(store, path.as_deref(), Some(&target))?;
    if found.is_empty() {
        return Ok((json!([]), None));
    }
    let answers = found.iter().map(|r| call(store, "urlRedirectDelete", &json!({ "id": r["id"] }))).collect::<Result<Vec<_>>>()?;
    Ok((Value::Array(answers), Some("urlRedirectDelete")))
}
