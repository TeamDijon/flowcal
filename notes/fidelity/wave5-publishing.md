# Fidelity: the publishing family (wave 5)

File: `crates/flowcal/src/tasks/publishing.rs`. Kit: `fixtures/conformance/wave5-publishing.json` (tags `publishing`,
`wave5`; `lsf-only` where the fixture store does not model the mutation: it models none of these). Workflows:
`fixtures/workflows/wave5-{delete-product,delete-product-variant,publish-hide-product,publish-hide-product-variant,redirects,redirect-taken}.json`.
Ids, versions and config field ids are the store's catalogue [V tasks.json 2026-11-22]. [doc] pages: Flow's
`help.shopify.com/en/manual/shopify-flow/reference/actions/<name>` and the Admin GraphQL reference 2026-10
(`shopify.dev/docs/api/admin-graphql/2026-10/mutations/<mutation>`), read against lsf 0.3.0's 2026-10 schema
(introspected 2026-11-22; its descriptions are Shopify's).

The generic envelope (`{ mutation_name, argument_paths_by_id, api_version, error_on_empty_args, gid_properties,
...fields }`, orders.md) is [V wave 2] for the one-mutation actions read then; for these tasks it is [I] until a
probe. A test run stubs every write (SUCCEEDED, output null) [V oracle day].

| Task | Row | Source | Kit |
|---|---|---|---|
| delete_product (0.1) | generic productDelete {product_id: input.id}, ids [product_id] | mutation [doc: actions/delete-product; productDelete(input: ProductDeleteInput { id }, synchronous)]; envelope [I] | wave5-delete-product-test-run (both), wave5-delete-product (lsf: deletedProductId) |
| delete_product_variant (0.1) | plain `{ variant_id }`; reads `productVariant(id) { product { id } }` then productVariantsBulkDelete(productId, variantsIds: [variant_id]); an unknown variant fails the step; the default (last) variant cannot be deleted (userError fails the step) | 2026-10 has no productVariantDelete, only the bulk mutation, which needs the product [doc: productVariantsBulkDelete; lsf's schema]; the lookup and the plain input [I]; lsf: "Cannot delete default variant." | wave5-delete-product-variant (lsf: a product with two variants, the second deleted) |
| publish_product (1.0) | generic publishablePublish {product_id: id, publication_id: input.publicationId}, ids both | [doc: actions/publish-product; publishablePublish(id, input: [PublicationInput!]!)]; one PublicationInput object for the list: GraphQL list input coercion, lsf accepts it; envelope and ids [I] | wave5-publishing-test-run-inputs (both), wave5-publish-hide-product (lsf: no userErrors) |
| hide_product (1.0, "Unpublish product") | generic publishableUnpublish, same paths | [doc: publishableUnpublish]; envelope [I] | same two cases |
| publish_product_variant (0.1) | generic publishablePublish {product_variant_id: id, publication_id: input.publicationId} | ProductVariant is Publishable in 2026-10 (possibleTypes Collection, Product, ProductVariant) [doc]; that Flow calls this mutation for a variant [I] | wave5-publishing-variant-test-run (both); no production case: lsf 0.3.0 answers userError "Resource does not exist" for a variant id (lsf gap, not a store fact) |
| hide_product_variant (0.1) | generic publishableUnpublish on the variant id | as above [I] | wave5-publishing-variant-test-run |
| created_redirect_url (0.1) | plain `{ path, target, overwrite_target (a boolean, blank false) }`; urlRedirectCreate(urlRedirect { path, target }); with overwrite_target and a redirect already at that path (urlRedirects search, exact path): urlRedirectUpdate(id, urlRedirect { path, target }); without it the store's userError ("Path has already been taken") fails the step | mutation and the option's meaning ("created even if a redirect already exists for the Path") [doc: actions/create-redirect-url]; overwrite as an update, the plain input [I] | wave5-redirects (lsf: create, overwrite updates the same UrlRedirect id), wave5-redirect-path-taken (lsf) |
| delete_redirect_url (0.1, "Delete redirect URLs") | plain `{ path, target }`; urlRedirects(first: 250, query: `target:"<target>"`), kept when the target is equal and, when path is not blank, the path is equal; urlRedirectDelete(id) on each; no match: SUCCEEDED, no call (mutation none) | urlRedirectDelete [doc: actions/delete-redirect-urls]; the doc marks both fields required (the catalogue: path optional) and does not say how redirects are matched: exact match, the blank path and no-match behaviour [I]; at most 250 matches [I] | wave5-redirects (lsf: deletes the one redirect) |

## Outside the files listed in the brief

- `scripts/lsf-kit.mjs`: the kit app also asks `write_publications` (publishablePublish), `write_online_store_navigation`
  (urlRedirect*) and `write_returns` (returns-actions): lsf refuses those mutations without them (ACCESS_DENIED).
- lsf answers a mutation with ids only (LsfStore's selection), so the cases check ids and userErrors, not the
  redirect's path or target.

## Probes that would make each row [V]

- delete_product: a test run of `wave5-delete-product.json` on a development store -> the step input (generic or plain?).
- delete_product_variant: a test run of `wave5-delete-product-variant.json` -> its step input (does the store send
  the generic envelope with productVariantsBulkDelete, or a plain input?); a production run on a throwaway product
  with two variants.
- publish_product / hide_product: a test run of `wave5-publish-hide-product.json` -> both step inputs.
- publish_product_variant / hide_product_variant: a test run of `wave5-publish-hide-product-variant.json` -> the
  mutation name and paths the store uses for a variant.
- created_redirect_url: a test run of `wave5-redirects.json` -> the step input (overwrite_target a boolean?); a
  production run with overwrite_target true on an existing path -> one redirect updated, or deleted and recreated?
- delete_redirect_url: a production run with a blank path and two redirects to the same target -> both deleted?
