# Fidelity: resources (wave 1c)

Resource triggers (`tasks/triggers/resources.rs`), product and customer actions (`tasks/products.rs`), company
location actions (`tasks/companies.rs`), Get data on every resource (`tasks/fetch.rs`). Kit:
`fixtures/conformance/resources.json` (`--only resources`). Sources: [V] seen on the store, [doc] Shopify's
documentation, [I] inferred, [mem] from memory, not in the store's catalogue of 2026-11-22. Every row is [doc] or
less until wave 2 runs its probe on a development store (see "For wave 2" below).

## Triggers

Env keys and types: the catalogue's return fields in lower camel [V tasks.json 2026-11-22]. The env holds the fields
the workflow reads, loaded through `Store::query` by id, or the event's resource as given [I, as Get data]. Step input
null [I]. `caused_by`: the Admin create mutation whose answer names the resource under the env key [doc].

| Task | Row | Source | Kit |
|---|---|---|---|
| product_added (0.1) | env `product`; caused by productCreate | [V tasks.json]; mutation [doc] | product-added-update-status (both), product-added-by-mutation (lsf) |
| collection_created (0.1) | env `collection`, `publishedAt` from the event; caused by collectionCreate | [V tasks.json]; when publishedAt is set on a by-id run [I: null] | collection-created-direct (both), -by-mutation (lsf), -event-published-at (both) |
| draft_order_created (0.1) | env `draftOrder`; caused by draftOrderCreate | [V tasks.json] | draft-order-created-direct (both), -by-mutation (lsf) |
| draft_order_deleted (0.1) | env `draftOrderId`, `draftOrderLegacyResourceId` (the id's number, as a string: UnsignedInt64 [doc]); no store read; fired directly (draftOrderDelete answers `deletedId`, not caused) | names [V tasks.json]; values [I] | draft-order-deleted-direct (both) |
| inventory_item_created (0.1) | env `inventoryItem`; fired directly or on an event (productCreate answers the product, not the item) | [V tasks.json]; cause [I] | inventory-item-created-event (both) |
| customer_payment_method_create (1) | env `customerPaymentMethod`; caused by customerPaymentMethodCreditCardCreate / RemoteCreate / PaypalBillingAgreementCreate | [V tasks.json]; mutations [doc] | customer-payment-method-create-event (both) |
| metaobject_created (0.1) | config `type` (required); env `metaobject`; caused by metaobjectCreate; an entry of another type: **not covered** (Flow does not run the workflow [doc]; Flowcal cannot skip a run) | `type` [V tasks.json]; env key [I: the catalogue lists no return field] | metaobject-created-its-type, -other-type (both) |
| automatic_discount_created (0.1) | env `discount` (DiscountAutomaticNode); fired directly or on an event (the Admin answers `automaticDiscountNode`) | [V tasks.json]; by id, loaded through the Admin root `automaticDiscountNode(id:)` [doc shopify.dev], which lsf 0.3.0 answers [V lsf probe 2026-11-23] (Flowcal asked `discountAutomaticNode` until dainty-forest-2x1z, so by id it failed); a read inside `automaticDiscount` (a union: Basic, Bxgy, FreeShipping, App) fails the store's query, as Flowcal does not select a union's members: **not covered**, Flowcal's gap [V lsf] | automatic-discount-created-event (both); automatic-discount-created-by-id (lsf) |
| discount_code_created (0.1) | env `discount` (DiscountCodeNode); as above (`codeDiscountNode`) | as above | discount-code-created-event (both) |
| company_created (0.1) | env `company`; caused by companyCreate | [V tasks.json] | company-created-direct (both), -by-mutation (lsf) |
| company_location_created (0.1) | env `companyLocation`; caused by companyLocationCreate (not by companyCreate's first location [I]) | [V tasks.json] | company-location-created-event (both) |
| company_contact_created (0.1) | env `companyContact`; caused by companyContactCreate | [V tasks.json] | company-contact-created-event (both) |
| selling_plan_group_created (1) | env `sellingPlanGroup`; caused by sellingPlanGroupCreate | [V tasks.json] | selling-plan-group-created-event (both) |
| subscription_contract_created (1) | env `subscriptionContract`, `customer` (from the event only; by id the customer is not loaded: [I]) ; caused by subscriptionContractAtomicCreate | [V tasks.json] | subscription-contract-created-event (both) |
| dispute_created (0.1) | env `dispute` (ShopifyPaymentsDispute, root `dispute(id:)`); fired directly or on an event | [V tasks.json] | dispute-created-event (both) |
| payment_schedule_due (0.1) | env `paymentSchedule`; on an event (no Admin root field reads one by id: **not covered** by id) | [V tasks.json] | payment-schedule-due-event (both) |
| customer_tags_added (0.1) | env `customer`, `tags`; input `{ customer_id, tags }`, output adds `customerId`, `shopDomain`, `shop` (every trigger: control.md, the trigger's step) | [V tasks.json 2026-11-22; V wave 2 runs/trig-customer-tags-added.stepruns.json, run WyJURVNUIiwi] | customer-tags-added-mem (both); wave2-engine.json `wave2-trigger-customer-tags-added` |
| customer_tags_removed (0.1) | as customer_tags_added | [V tasks.json 2026-11-22]; the trace [I, as customer_tags_added] | none |
| order_tags_added, product_tags_added | not Flow tasks (only an uninstalled app, Workflow Companion, has tasks with these labels under uuid ids): not registered, **not covered** | [V tasks.json 2026-11-22, 205 tasks] | order-tags-added-not-native, product-tags-added-not-native (wave 1's [mem] passes, now not_covered) |
| product_status_updated (0.1) | env `product`, `oldStatus`; input `{ product_id, old_status }`; by id, `oldStatus` comes from the event (null otherwise [I]) | [V tasks.json; V wave 2 runs/trig-product-status-updated.stepruns.json, run WyJURVNUIiwi; prod/prod-product.0.stepruns.json, run WyJQUk9EVUNU] | product-status-updated-mem (both); wave2-engine.json `wave2-trigger-product-status-updated` |
| inventory_quantity_changed (0.1) (preorders) | env `product`, `productVariant`, `inventoryQuantityPrior` (no top-level `inventoryQuantity`: read `productVariant.inventoryQuantity`); input `{ product_id, product_variant_id, inventory_quantity_prior }`; by id the variant is the root and its product is read in the same query (a `Rel`), on the fixture store from the product's own record (live: a tag a run added is seen) and an inventory level's `available` from its `quantities` named available; the prior from the event (a timeline `trigger` entry may carry `inventoryQuantityPrior`), null by id otherwise | [V tasks.json; V wave 2 runs/trig-inventory-quantity-changed.stepruns.json, run WyJURVNUIiwi]; by id [I]; the product live and `available` filled [V stress 11-23, fixtures/stress/l5-inventory/runs, p12] (l5-inventory H4; the stub `productVariants[].product` was read before). No mutation causes it yet (inventoryAdjustQuantities is not modelled on the fixture store; lsf now gets its `@idempotent` key) | inventory-quantity-changed-event (renamed from -mem); wave2-engine.json `wave2-trigger-inventory-quantity-changed`; stress-store.json `inventory-trigger-live-product` (both), `inventory-level-available` (fixture) |

Not in wave 1c: tender_transaction_created, fulfillment_order_merged / rescheduled (order and fulfillment triggers,
wave 1b's family).

## Actions

Step input [V wave 2 2026-11-22]: the product actions, delete customer and the company location note are generic
mutations (core.rs `GENERIC`: `{ mutation_name, argument_paths_by_id, api_version: "2026-10", error_on_empty_args,
gid_properties, ...fields }`, the call following the paths; orders.md says the shape); the other company location
writes keep the rendered config fields [I: not run on the store]. In a test run the write is stubbed (SUCCEEDED, input
rendered, output null). Test run ids start `WyJURVNUIiwi`, production ones `WyJQUk9EVUNU`: the file names the run.

| Task | Row | Source | Kit |
|---|---|---|---|
| update_product_status (0.1) | generic productUpdate {product_id: input.id, status: input.status}; called as productUpdate(**product**: {id, status}): lsf 0.3.0's 2026-10 schema has only `productUpdate(product: ProductUpdateInput, identifier, media)`, no `input:` (Flow's path; the Admin's older ProductInput argument) | input [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi; prod-product.1.stepruns.json, run WyJQUk9EVUNU]; production archived the seed product [V wave 2 prod/end-state.json]; the argument [V lsf schema, read 2026-11-22] | wave2-res-product, wave2-prod-product-status (both: ARCHIVED), product-added-update-status (updated: generic input) |
| add_product_to_collection (1.0) | generic productUpdate {product_id: input.id, collection_id: input.collectionsToJoin}; the Collections field stays its JSON TEXT (`"[\"gid://...\"]"`) in the step input, the call parses it to a list: productUpdate(product: {id, collectionsToJoin: [ids]}) (wave 1's collectionAddProducts per collection and its list input [I]: replaced) | input [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi]; the parse [I]; `product:` as above. Fixture store: not covered (its productUpdate models note and status only); lsf runs it | wave2-res-product, wave2-add-product-to-collection-lsf (lsf), add-product-to-collections-test-run (updated: generic input, the text) |
| remove_product_from_collection (1.0, new) | generic productUpdate {product_id: input.id, collection_ids: input.collectionsToLeave}, the same text and call (collectionsToLeave) | [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi] | wave2-res-product, wave2-remove-product-from-collection-lsf (lsf) |
| delete_customer (0.1) | generic customerDelete {customer_id: input.id} | [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi] | wave2-tm-customer, delete-customer (lsf; updated: generic input) |
| update_company_location_note (0.1, new) | generic companyLocationUpdate {company_location_id: companyLocationId, note: input.note} | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; the call [I: the paths as Admin arguments; lsf's schema `companyLocationUpdate(companyLocationId, input)`] | wave2-tm-company-location, wave2-company-location-note-production (both: the note lands) |
| add_catalog_to_company_location (0.1) | {catalog_id, company_location_id}; catalogContextUpdate(catalogId, contextsToAdd: {companyLocationIds}) | [doc]; input [I] | add-catalog-to-company-location-test-run (both) |
| update_company_location_checkout_to_draft (0.1) | {company_location_id, checkout_to_draft}; companyLocationUpdate(companyLocationId, input: {buyerExperienceConfiguration: {checkoutToDraft: bool}}) | [doc]; the "true"/"false" text as a boolean [I]; whether Flow runs it generic (likely, as the note) [I] | -test-run (both) |
| update_company_location_editable_shipping_address (0.1) | as above, `editableShippingAddress` | [doc] | -test-run (both) |
| update_company_location_payment_terms (0.1) | as above, `paymentTermsTemplateId` (blank: null) | [doc] | -test-run (both) |

The company location writes run on lsf in production; the fixture store models the note only.

Writes that fire other workflows [V wave 2 prod/*.stepruns.json, prod/end-state.json]: on the store a Flow write
fires the changed resource's triggers in other workflows: add_customer_tags fired customer_tags_added (its `tags` the
added tags only: runs prod-customer-tags-added.0 and .1, run WyJQUk9EVUNU, "added flowcal-prod" / "added
flowcal-seed"), and the product's status change fired product_status_updated with `oldStatus` (prod-product.0 and .1,
run WyJQUk9EVUNU). **Flowcal does not do this yet**: customer_tags_added and product_status_updated have no
`caused_by` (tasks/triggers/resources.rs), and a scenario fires `caused_by` triggers only for its timeline's
`mutation` entries, not for a run's own writes (scenario.rs). Both are outside the action files (the trigger and
scenario owners'); no kit case until then.

## Get data

One handler for every `shopify::flow::fetch::*` (23 lists): `<field>(first: max_root_records, query, sortKey,
reverse) { nodes { the fields read } }` through `Store::query`; the output keeps the fields read, sorted by name (`id`
only when nothing is read) [V oracle day 2026-11-22: Get customer data]. Step input
`{ field_name, api_version, query_args: { sortKey, reverse, query }, max_root_records }` [V for customers]; for the
others `field_name` is the Admin root field [I], tasks without `sort_by` (inventory items, subscription contracts)
leave out sortKey and reverse [I], metaobjects add `type` and pass sortKey as the String the Admin takes [doc]. More
than 100: refused, as before. Get customer data and Get order data keep the oracle runs' outputs (`npm test`).

| Task | Root field / env key | Fixture store | Kit |
|---|---|---|---|
| fetch::customers, fetch::orders | customers / getCustomerData, orders / getOrderData | yes | the oracle runs (run.json) |
| fetch::products | products / getProductData | yes | get-product-data-both-stores (same output on both) |
| fetch::draft_orders | draftOrders / getDraftOrderData | yes | get-draft-order-data-both-stores |
| fetch::collections, product_variants, companies, company_locations | collections, productVariants, companies, companyLocations | yes (the data's lists) | get-data-*-query (lsf) |
| fetch::abandoned_checkouts, articles, cash_tracking_sessions, catalogs, discounts (`discountNodes`), fulfillment_orders, gift_cards, inventory_items, locations, markets, metaobjects, pages, selling_plan_groups, subscription_billing_attempts, subscription_contracts | as named, env `get<Resource>Data` (`getMetaobjectEntries`) | not covered (lsf) | get-data-*-query (lsf: the query is one lsf's schema answers; an empty list) |
| fetch::metaobject (Get metaobject entry) | metaobjectByHandle(handle: {type, handle}) / `metaobject` [I]; null when none [I]; input {type, handle} [I] | not covered | get-metaobject-entry-none (lsf) |

The fixture store's search (`crates/flowcal/src/search.rs`, stress 11-23; kit `stress-search.json`, `search.json`).
Sources: [V stress 11-23, fixtures/stress/l5-inventory/runs/<file>] (the l5 lane's test runs on a development store), [doc
shopify.dev/docs/api/usage/search-syntax], [doc shopify.dev/docs/api/admin-graphql/latest/queries/<root>].

| Feature | Fixture store | Source |
|---|---|---|
| precedence | OR binds tighter than AND: `A OR B AND C` is `(A OR B) AND C` (the earlier "AND binds tighter [I]" was wrong) | [doc search-syntax]; [V p11-search.stepruns.json P4] |
| parentheses | grouped; an unbalanced `(` is closed at the end, a stray `)` dropped (was: not covered) | [V p07-search, p08-search.stepruns.json] |
| `-term`, `NOT term` | negation | [V p10-search.stepruns.json: `-tag:Accessory NOT status:draft`] |
| `id:` | the numeric id, `>`/`<` ranges; a full GID (quoted or not) matches nothing (was: matched) | [V p06-search.stepruns.json P0, V1] |
| a malformed date | the step fails "Hydration query failed: Invalid timestamp for query filter `created_at`. (BAD_REQUEST)" (was: term dropped, every record) | [V p08a-invalid-date.stepruns.json] |
| a field the root does not know (`bogus_field`, `Email` with a capital, `tags` on customers, `inventory_total` on variants) | every record (the query ignored), with a warning that the run and `flowcal check` print | [V p05, p07 V48, p10-search.stepruns.json]; [doc search-syntax] |
| a field the root knows that Flowcal does not model (products title, vendor, product_type, out_of_stock_somewhere...; orders channel, chargeback_status, return_status...; customers email_marketing_state, total_spent, country...) | the step fails `not covered: search field <f> on <root>` (was: every record, a warning) | the field lists [doc queries/<root>] |
| a root with no field table here (collections, companies, discounts, metaobjects, ...) | id, created_at, updated_at, tag, tag_not, email; fulfillment orders `status`, gift cards `expires_on`, cash tracking sessions `opening_time` (dates); any other field not covered | [doc queries/<root>]; filters [I] |
| an empty value (`customer_id:` when a Liquid id renders nothing) | not covered (Flow's answer not seen) | [I] |
| products | status (lower-case enum, `a,b` either), inventory_total (number, comparators), tag, tag_not, sku (the product's variants), id, created_at, updated_at | [V p02, p03, p04, p08-search]; sku on products [doc] |
| product variants | inventory_quantity, sku (case-insensitive, `*` prefix), product_id (the product GID's number), id, updated_at, tag, tag_not | [V p02, p09, p11-search] |
| orders | financial_status, fulfillment_status (shipped/unshipped/partial as synonyms [doc]; `any`), status (open, closed, cancelled, not_closed), name (with or without `#`), customer_id (the customer GID's number: works with or without `legacyResourceId`), email, processed_at, tag, tag_not, id, dates | [V p02, p03, p04, p07, p11-search]; status values [doc queries/orders] |
| customers | customer_date (creation date), orders_count (`numberOfOrders`, comparators), email, tag (case-insensitive), tag_not, id, created_at [I], updated_at | [V p04, p07, p08, p09-search] |
| draft orders | status (open, invoice_sent, completed), customer_id, id, tag, dates | [doc queries/draftOrders]; filters [I] |
| sort keys | as before (ID, CREATED_AT, UPDATED_AT, NAME, TITLE and the templates' keys); product variants by CREATED_AT fail the step "cannot be sorted by Created at" (Flow refuses the save) | [V lane l5 p01's first save] |
| max_root_records blank | saves; the step input reads 0; every match, up to 100 (was: not covered "NaN") | [V p10-search.stepruns.json: 16 returned]; the 100 cap [I] |

On lsf a seeded store answers with the
seeded customers and orders only (lsf's default shop holds a customer of its own; other records lsf makes on the way are kept); `id:` terms are mapped to lsf's.

Not covered here: look_up_customer_segment_membership (needs a segment on the store: lsf has segments, no case yet),
execute_shopifyql (Get analytics data).

## For wave 2 (the probe steps that make a row [V])

One workflow per trigger on a development store, a test run, read `stepRuns`: the trigger step's input and output (env keys,
whether the env holds only the fields read). For the writes: one production run each on a seeded record, cleaned up
by `oracle/99-cleanup.graphql` (update_product_status on a draft product; add_product_to_collection with two
collections: the step input's list shape; delete_customer on a seeded customer). Get data: one run per resource the
store holds (products, collections, draft orders, variants) with a Liquid read of one field: the step input's
`field_name` for a two-word resource (`productVariants` or `product_variants`), and Get metaobject entry's output key.
The [mem] triggers: their ids and env keys from the refreshed `fixtures/live/tasks.json`.
