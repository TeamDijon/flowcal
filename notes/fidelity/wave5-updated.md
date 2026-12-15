# Fidelity: wave 5 Updated triggers (and Workflow error occurred)

The nine "<Resource> updated" triggers and Flow's own Workflow error occurred (`tasks/triggers/updated.rs`). Kit:
`fixtures/conformance/wave5-updated.json` (`--only wave5-updated`). Sources: [V] seen on the store, [doc] Shopify's
documentation (Flow's trigger reference, help.shopify.com/en/manual/shopify-flow/reference/triggers, and the Admin
GraphQL reference 2026-10), [I] inferred.

## The mechanism

- Config: one required field, `trigger_fields`, label "Fields changed", default `"[]"` [V fixtures/live/tasks.json
  2026-11-22]: a JSON list of 1 to 5 items, each `"<resource>.<path>"` (`"product.status"`, `"product.variants.price"`,
  `"location.address.city"`) [V wave 6, save-probes.json tf-prefixed; save-probes-2.json tf-two, tf-nested, tfx-*].
  A bare name (`"status"`), an object, `[]`, six items, another resource's field (`"order.note"` under product_changed)
  or a field Flow does not monitor (`product.id`, `location.name`, every refund field tried) is refused at save and
  the resource then does not resolve (validate.rs; the list in notes/fidelity/validate.md) [V wave 6 tf-*, tfx-*].
  The wave-5 fixtures carry the store's form since wave 6 (`["product.status"]`); `wave5-location-changed-name-log`
  and `wave5-refund-changed-note-log` watch fields the store refuses (location.name, refund.note): their runs here
  stand, their saves would not.
- Env: the resource under its lower-camel name (`product`, `fulfillmentOrder`, `return`) [doc]; the catalogue lists
  no return field, so the step input is null [I]. Loaded by id with the fields the workflow reads, or carried by the
  event.
- Firing: the merchant picks which fields, when changed, start the workflow [doc]. A causing mutation fires a workflow
  only when the VALUE of one of its chosen fields (an item's first segment after `<resource>.`: `product.variants.price`
  watches `variants`; an item in another form watches nothing) differs from the store's value before the mutation
  [V wave 6 prod, runs.json: product_changed on [product.status, product.title] ran for a title change (w2) and a
  status change (w3), not for a vendor change (w1) nor a status set to the value it had (w4); customer_changed on
  [customer.note] ran for a note change (w6), not for tags (w5) nor the same note again (w7)]. scenario.rs finds the
  resource before and after the mutation and `Handler::changes` compares the chosen fields. When the store cannot find
  it before or after, the fields the mutation names stand in [I]: the keys of its input other than `id`, or the fields
  a state mutation always sets. An empty list fires on nothing [I]. Fired directly (`{ trigger, id }`, an event), the
  workflow runs.
- fields_changed: a run a mutation started has the step input `{ <snake>_id, fields_changed: { added: [], updated:
  ["<resource>[id: '<gid>'].<field>"], removed: [] } }`, one `updated` entry per watched field changed [V wave 6 prod,
  prod-product-changed.0 (status), .1 (title), prod-customer-changed.0 (note)], and the output adds `<resource>Id` and
  the shop's domain. What `added` and `removed` hold (empty in every run seen), and the entry of a nested item
  (`product.variants.price`: Flowcal gives its top field), are [I]. A test run (fired directly) keeps `{ <snake>_id }`
  [V wave 6, runs/trig-product_changed]. Kit: wave6-prod.json.

| Task | Row | Source | Kit |
|---|---|---|---|
| product_changed (0.1) | env `product`; caused by productUpdate, runs when a watched field's value changes; fields_changed | field [V tasks.json]; mutation [doc]; values compared, fields_changed [V wave 6 prod] | wave5-product-changed-status (both), wave5-product-changed-other-field-no-run (both), wave6-prod-product-changed-* |
| product_changed on a variant price (stout-fjord-q4m1 round 3, S20) | caused by productVariantsBulkUpdate(productId, variants) too: the written variants compared before and after by the watched path (`variants.price`, `variants.compareAtPrice`; "10.00" and "10.0" one value), so a new price starts the workflow and the same price written again does not; fields_changed names `variants`; `productVariant` is the first variant whose watched field changed. The fixture store runs the mutation (price, compareAtPrice; another field not covered; productId required); lsf's find reads a variant's price. No productVariantUpdate (gone from the Admin since 2024-04 [I]) | that Product updated watches variants.price and variants.compareAtPrice [doc https://help.shopify.com/en/manual/shopify-flow/reference/triggers/product-updated]; Flow's price-alert template reads productVariant [V templates]; that Flow starts it on an API price write, the same-value rule for a nested item and which variant fills productVariant [I] (probe P25) | stress-round3.json `stress-product-updated-on-variant-price` (both) |
| order_changed (0.1) | env `order`; caused by orderUpdate (`input:` keys) only. **An order edit (orderEditBegin … orderEditCommit) fires nothing in Flowcal, and says nothing**: whether Shopify's Order updated runs on an edit's commit, and which watched fields it reports (`lineItems`?), is not read: an open probe, not a "no" (rehearsal c, dainty-forest-2x1z) | [V tasks.json]; [doc]; the edit [I, open] | wave5-order-changed-note (both) |
| customer_changed (0.1) | env `customer`; caused by customerUpdate, and by a tag write (tagsAdd or tagsRemove that adds or removes a tag, the timeline's or a run's, through the store's events: before/after are the tags around the write), runs when a watched field's value changes; fields_changed | [V tasks.json]; [doc]; values compared, fields_changed [V wave 6 prod]; a tag write: "runs when a tag is added" [doc https://help.shopify.com/en/manual/shopify-flow/reference/triggers/customer-updated] (l4-customers H5); a tag removed [I: by symmetry] | wave5-customer-changed-note (both; a workflow on [email, tags] does not run), wave6-prod-customer-changed-*, stress-store.json `customer-updated-on-tags-add` (both) |
| collection_changed (0.1) | env `collection`; caused by collectionUpdate (`collection:` keys, as lsf's schema; `input:` read too) | [V tasks.json]; [doc] | wave5-collection-changed-title (lsf: the fixture store models note/status only), wave5-collection-changed-event (both) |
| fulfillment_order_changed (0.1) | env `fulfillmentOrder`; no fulfillmentOrderUpdate: caused by fulfillmentOrderHold, fulfillmentOrderReleaseHold (`status`, `fulfillmentHolds`), fulfillmentOrderReschedule (`fulfillAt`) | [V tasks.json]; mutations [doc]; fields changed [I] | wave5-fulfillment-order-changed-hold (fixture-only: the fixture store answers no `fulfillmentOrder(id:)`, so the workflow reads the id alone; lsf gives a created order's fulfillment orders ids a timeline cannot name) |
| inventory_item_changed (0.1) | env `inventoryItem`; caused by inventoryItemUpdate(id, input) | [V tasks.json]; [doc] | wave5-inventory-item-changed-event (both) |
| location_changed (0.1) | env `location`; no locationUpdate: caused by locationEdit(id, input), locationActivate / locationDeactivate (`isActive`) | [V tasks.json]; [doc]; fields [I] | wave5-location-changed-event (both) |
| refund_changed (0.1) | env `refund`; no Admin mutation updates a refund: fired directly | [V tasks.json]; cause [I] | wave5-refund-changed-event (both) |
| return_changed (0.1) | env `return`; no returnUpdate: caused by returnClose, returnReopen, returnCancel (`status`) | [V tasks.json]; [doc]; fields [I] | wave5-return-changed-event (both) |
| workflow_run::workflow_error_threshold_reached (0.1) | Flow's own trigger: env `workflowId`, `workflowRunId`, `workflowName`, `shopDomain`, `workflowRunUrl`, `workflowUrl`, `workflowVersion` from the event; step input their snake names; fired directly by event (Flowcal does not count errors against Flow's threshold) | the seven String! return fields [V tasks.json]; env names [doc: workflow-error-occurred]; input [I] | wave5-workflow-error-event (both) |

## Probes (a later oracle run on a development store)

- ~~probe: save a product_changed workflow on a development store and read its trigger_fields~~ done in wave 6 (save-probes.json,
  save-probes-2.json). Open: which fields each resource monitors beyond those tried; a list mixing good and bad items.
- ~~product_changed / customer_changed: a chosen field, another field, a chosen field set to its value~~ done in
  wave 6 prod (values compared). Open: order_changed, collection_changed the same; a nested item's fields_changed.
- order_changed on an order edit: an Order updated workflow watching `lineItems` (and one watching `note`), then
  orderEditBegin, orderEditAddVariant, orderEditCommit on a test order; read the runs (does it run, fields_changed).
- fulfillment_order_changed: hold, release, reschedule an order's fulfillment order with [status] chosen; read runs.
- inventory_item_changed, location_changed, return_changed: inventoryItemUpdate sku, locationEdit name, returnClose;
  read the runs and the trigger's input (null?).
- refund_changed: find what updates a refund on the store (a refund note edit in the admin?) and read the run.
- workflow_error_threshold_reached: make a workflow fail repeatedly; read the error workflow's trigger stepRun (env
  names, the input keys).
