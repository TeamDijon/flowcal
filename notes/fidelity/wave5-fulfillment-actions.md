# Fidelity: the fulfillment order actions (wave 5)

File: `crates/flowcal/src/tasks/fulfillment.rs` (beside hold_fulfillment, orders.md). Kit:
`fixtures/conformance/wave5-fulfillment-actions.json` (tags `fulfillment-actions`, `wave5`; `lsf-only` for the
production cases: the fixture store models fulfillmentOrderHold only). Workflows:
`fixtures/workflows/wave5-fulfillment-order-{mark-fulfilled,hold-release,requests}.json`,
`wave5-purchase-shipping-label.json`. Ids and config field ids are the store's catalogue [V tasks.json 2026-11-22];
[doc] pages as in orders.md, read against lsf 0.3.0's 2026-10 schema (introspected 2026-11-22).

| Task | Row | Source | Kit |
|---|---|---|---|
| fulfillment_order_mark_as_fulfilled (0.1) | generic fulfillmentCreate {fulfillment_order_id: fulfillment.lineItemsByFulfillmentOrder.fulfillmentOrderId, message: message, notify_customer: fulfillment.notifyCustomer (a boolean, blank false)}: every line of the fulfillment order (one FulfillmentOrderLineItemsInput, taken as a list of one by GraphQL list input coercion); the step input's mutation_name is `fulfillmentCreateV2`, the call fulfillmentCreate | fulfillmentCreate(fulfillment: FulfillmentInput, message) [doc]; the envelope, its paths and `fulfillmentCreateV2` [V wave 6 runs/wave5-fulfillment-order-mark-fulfilled step 2]; the call's name, the blank default [I] | wave5-mark-fulfilled-test-run (both), wave5-mark-fulfilled (lsf: the order FULFILLED) |
| release_hold_on_fulfillment_order (0.1, "Release fulfillment order holds") | fulfillmentOrderReleaseHold {fulfillment_order_id: id}: every hold (holdIds not sent); step input the plain `{ fulfillment_order_id }`, no envelope | fulfillmentOrderReleaseHold(id, holdIds, externalId) [doc]; the step input [V wave 6 runs/wave5-fulfillment-order-hold-release step 3] | wave5-hold-then-release (lsf: ON_HOLD then UNFULFILLED) |
| fulfillment_order_submit_fulfillment_request (0.1) | generic fulfillmentOrderSubmitFulfillmentRequest {fulfillment_order_id: id, message, notify_customer: notifyCustomer (boolean)}: every line (fulfillmentOrderLineItems not sent) | fulfillmentOrderSubmitFulfillmentRequest(id, message, notifyCustomer, fulfillmentOrderLineItems) [doc]; envelope [I] | wave5-fulfillment-requests-test-run (both); no production case: the request goes to a fulfillment service and the kit's fulfillment order is merchant-managed |
| fulfillment_order_submit_cancellation_request (0.1) | generic fulfillmentOrderSubmitCancellationRequest {fulfillment_order_id: id, message} | fulfillmentOrderSubmitCancellationRequest(id, message) [doc]; envelope [I] | wave5-fulfillment-requests-test-run (both) |
| purchase_shipping_label (1.0) | plain `{ fulfillment_order_id, shipping_date_selection, shipping_carrier_service, shipping_package, total_weight_override }` (rendered texts); shippingLabelPurchase(shippingLabelPurchase { fulfillmentOrderId, shippingDatetime = the run clock + N days (N the first integer in shipping_date_selection, none 0), preferredRateSelection from `carrier:service` or a JSON { carrierCode, serviceCode } (blank or "cheapest": none, the store's default selection), packageInfo from a JSON (blank: none), totalWeight from a JSON or `<value> <unit>` (blank: none) }); the userErrors fail the step; the purchase itself is asynchronous and not awaited | the mutation [doc: actions/purchase-shipping-label: "uses the shippingLabelPurchase mutation"; the field meanings: date relative to the run ("Same day", "1 day later"), cheapest or a fixed service, saved package, custom weight]; the input type [doc: ShippingLabelPurchaseInput, 2026-10]; the fields' value formats and the step input [I, all] | wave5-purchase-shipping-label-test-run (both), wave5-purchase-shipping-label-not-eligible (lsf: the kit order has no shipping line nor address: "The fulfillment order is not eligible for label purchase.", FULFILLMENT_ORDER_INVALID) |

purchase_shipping_label: the brief expected no public mutation; Admin 2026-10 has `shippingLabelPurchase` (lsf's
schema, with Shopify's description: "buys one shipping label for one fulfillment order using Shopify Shipping"), and
Flow's page names it, so the task is registered (tier B, not C). Flowcal records nothing in the outbox for it: the
label is a store purchase, made by the call in production (a test run stubs it).

## Probes that would make each row [V]

- A test run of each workflow above on a development store -> the step inputs: generic envelope or plain; for mark as fulfilled
  the paths the store uses for the fulfillment order id; the blank notify_customer.
- purchase_shipping_label: a test run with each "Send shipping confirmation" choice, a fixed carrier service, a saved
  package and a custom weight -> the values the store renders for shipping_date_selection, shipping_carrier_service,
  shipping_package and total_weight_override (Flowcal's readings of them are [I]); no production run (it buys a
  label).
- release_hold_on_fulfillment_order: a production run on a held fulfillment order of a development store -> its status after.
