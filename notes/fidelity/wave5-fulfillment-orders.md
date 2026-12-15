# Fidelity: fulfillment order triggers (wave 5)

`crates/flowcal/src/tasks/triggers/fulfillment_orders.rs`. Kit: `fixtures/conformance/wave5-fulfillment-orders.json`
(`--only wave5-fulfillment-orders`, both stores). Sources: [V] seen on the store, [doc] Shopify's documentation, [I]
inferred. Env keys and types: the catalogue's return fields in lower camel [V tasks.json 2026-11-22]. The trigger's
step input: its params, a resource as `<snake>_id`, a scalar under its snake name [V wave 2 rule, engine::trigger_trace].
Flow's pages: help.shopify.com/en/manual/shopify-flow/reference/triggers/<name> [doc]; Admin mutations:
shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name> [doc]. The fixture store holds no fulfillment order as a
root resource (only inside an order): every kit case carries it in its event; on lsf a fulfillment order loads by id.

| Task | Row | Source | Kit |
|---|---|---|---|
| fulfillment_order_ready_to_fulfill (0.1) | env `fulfillmentOrder`; fired directly or on an event (no public mutation makes a fulfillment order ready) | [V tasks.json]; cause [I] | wave5-fulfillment-order-ready-to-fulfill-event |
| fulfillment_order_placed_on_hold (0.1) | env `fulfillmentOrder`, `reason` (String!), `reasonNotes`; caused by fulfillmentOrderHold (payload `fulfillmentOrder`); by id the reason and notes are the last `fulfillmentHolds` entry's | names [V tasks.json]; mutation [doc]; by id [I] (not in the kit: the fixture store has no `fulfillmentOrder(id:)` root) | wave5-fulfillment-order-placed-on-hold-event |
| fulfillment_order_hold_released (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderReleaseHold (payload `fulfillmentOrder`) | [V tasks.json]; [doc] | wave5-fulfillment-order-hold-released-event |
| fulfillment_order_fulfillment_request_submitted (0.1) | env `fulfillmentOrder`, `fulfillmentOrderMerchantRequest`; caused by fulfillmentOrderSubmitFulfillmentRequest, fired on its `submittedFulfillmentOrder`; by id the request is the last of `merchantRequests` | [V tasks.json]; payload key [doc]; last request [I] | wave5-fulfillment-order-fulfillment-request-submitted-event |
| fulfillment_order_fulfillment_request_accepted (0.1) | env `fulfillmentOrder`, `message` (event; null by id); caused by fulfillmentOrderAcceptFulfillmentRequest | [V tasks.json]; [doc]; message by id [I] | wave5-fulfillment-order-fulfillment-request-accepted-event |
| fulfillment_order_fulfillment_request_rejected (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderRejectFulfillmentRequest | [V tasks.json]; [doc] | wave5-fulfillment-order-fulfillment-request-rejected-event |
| fulfillment_order_fulfillment_cancellation_request_submitted (0.1) | env `fulfillmentOrder`, `fulfillmentOrderMerchantRequest` (last of `merchantRequests`); caused by fulfillmentOrderSubmitCancellationRequest | [V tasks.json]; [doc]; last request [I] | wave5-fulfillment-order-fulfillment-cancellation-request-submitted-event |
| fulfillment_order_fulfillment_cancellation_request_accepted (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderAcceptCancellationRequest | [V tasks.json]; [doc] | wave5-fulfillment-order-fulfillment-cancellation-request-accepted-event |
| fulfillment_order_fulfillment_cancellation_request_rejected (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderRejectCancellationRequest | [V tasks.json]; [doc] | wave5-fulfillment-order-fulfillment-cancellation-request-rejected-event |
| fulfillment_order_fulfillment_service_failed_to_complete (0.1) | env `fulfillmentOrder` (status INCOMPLETE [doc: FulfillmentOrderStatus]); fired directly or on an event (the service's side, no Admin mutation) | [V tasks.json]; cause [I] | wave5-fulfillment-order-fulfillment-service-failed-to-complete-event |
| fulfillment_order_line_items_prepared_for_local_delivery (0.1) | env `fulfillmentOrder`; fired directly or on an event | [V tasks.json]; cause [I] | wave5-fulfillment-order-line-items-prepared-for-local-delivery-event |
| fulfillment_order_line_items_prepared_for_pickup (0.1) | env `fulfillmentOrder`; fired directly or on an event (fulfillmentOrderLineItemsPreparedForPickup answers only userErrors [doc]) | [V tasks.json]; [doc] | wave5-fulfillment-order-line-items-prepared-for-pickup-event |

## Probes (a later oracle run on the store)

One per task: a workflow trigger -> Log output `{{ fulfillmentOrder.id }} {{ fulfillmentOrder.status }} {{ fulfillmentOrder.requestStatus }}` (plus the scalars), activated, then the store action, reading the stepRuns (trigger input and output):

- ready_to_fulfill: release a hold on a single-FO order (does release fire ready_to_fulfill as well as hold_released?).
- placed_on_hold: fulfillmentOrderHold with reason OTHER, reasonNotes "probe": `reason`, `reasonNotes` in the input?
- hold_released: fulfillmentOrderReleaseHold on that FO.
- fulfillment_request_submitted / accepted / rejected, cancellation_request_submitted / accepted / rejected: need a fulfillment service location (a test app's); submit, accept, reject with a message: is `message` the service's text, and the merchant request the latest?
- fulfillment_service_failed_to_complete: the service app marks the FO INCOMPLETE (needs the same app).
- prepared_for_local_delivery / prepared_for_pickup: a local-delivery and a pickup order, marked prepared in the admin.
