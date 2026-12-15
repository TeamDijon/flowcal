# Fidelity: the orders family (wave 1b)

Files: `crates/flowcal/src/tasks/orders.rs`, `tasks/fulfillment.rs`, `tasks/triggers/orders.rs`. Kit:
`fixtures/conformance/orders.json` (tag `orders`; `lsf-only` where the fixture store does not model the mutation).
Ids, versions and config field ids are the store's catalogue [V tasks.json 2026-11-22]. Shopify pages cited as [doc]
are Flow's reference, `help.shopify.com/en/manual/shopify-flow/reference/triggers/<name>` and `.../actions/<name>`,
and the Admin GraphQL reference (2026-10), `shopify.dev/docs/api/admin-graphql/2026-10/mutations/<mutation>`.
The action rows' step inputs are seen on the store since wave 2 (2026-11-22, test runs on a development store:
`fixtures/oracle/wave2/runs/order-created-*.stepruns.json`, kit `fixtures/conformance/wave2-actions.json`); the calls
and the triggers stay [doc] or [I] until a production probe.

## Triggers

Env keys are the catalogue's return fields in lower camel. A trigger with several resources loads its root by id
and the others through a field of it in the same query, each with the fields the workflow reads of its own key [I:
Flow is assumed to load triggers as Get data does, only what is read]. The step input of every trigger is its params, the output adds `<name>Id`, `shopDomain`, `shop` (control.md, the
trigger's step) [V wave 2: order_cancelled `{ order_id, number }` from its testEventSchema, the brief]. "By id": the causing mutation does not answer the root under the trigger's key, so a scenario fires
it with `{ at, trigger, id }`.

| Task | Row | Source | Kit |
|---|---|---|---|
| (the order's customer on orderCreate) | `customer: { toAssociate: { id } }` (or the fixture's `{ id }`) links a stored customer; it gets `numberOfOrders` + 1 and `amountSpent` + the order's total at creation, paid or not, and `order.customer` reads it so | lsf 0.3.0 the same [V lsf 2026-11-23, compare 21/21]; when Shopify counts the order into amountSpent (created or paid) is not read [I]: a lifetime-spend flow on Order created may tag one order late on Shopify. Before dainty-forest-2x1z the fixture store left amountSpent null (a silent false) | order-customer.json `vip-lifetime-spend-second-order` (fixture, lsf) |
| (the order orderCreate makes, fixture store) | Admin's input becomes Order's shape (`store.rs` `order_shape`): `countryCode` -> `countryCodeV2`, `countryCode`, `country` (a 30-country table), `name`; `shippingLines[0]` -> `shippingLine`; `discountCode.{itemFixed,itemPercentage,freeShipping}DiscountCode.code` -> `discountCode` (text), `discountCodes`; money: `subtotalPriceSet` (lines − item discount), `totalShippingPriceSet`, `totalDiscountsSet`, `totalTaxSet` (taxLines; not added when `taxesIncluded`), `totalPriceSet`/`currentTotalPriceSet` (subtotal + shipping − shipping discount + tax), `totalReceivedSet`, `totalOutstandingSet`, each `{ shopMoney, presentmentMoney }` (presentment only when the currencies are the same); `currencyCode` (input `currency`, the lines', the shop's), `presentmentCurrencyCode`; `displayFinancialStatus` (`financialStatus`, else from the transactions: PAID, PARTIALLY_PAID, AUTHORIZED, PENDING), `fullyPaid` (received ≥ total), `paymentGatewayNames`, `subtotalLineItemsQuantity`/`currentSubtotalLineItemsQuantity`, `test` false, `processedAt`, `riskLevel` LOW, `risk.assessments` [], `purchasingEntity` (the customer), `closed`, `confirmed`, `returnStatus`; per line `id`, `variant { id }` and `product { id }` (by the store's productVariants), `sku`, `vendor` (the product's), `requiresShipping` (the variant's, else false), `currentQuantity`, `originalUnitPriceSet`, `originalTotalSet`; one fulfillment order assigned to the store's first location, `deliveryMethod` SHIPPING with a shipping line. A field such an order does not hold, when read, is a run warning `not covered: order.<path> is not modelled by the fixture store's orderCreate` (`app`, `channelInformation`, `customerJourneySummary`, a FO's location without a stored location...), never a quiet null | the fields exist and are filled on a real order [V stress 11-23, fixtures/stress/l3-orders/runs/p-fields.stepruns.json: totalPriceSet, displayFinancialStatus, currencyCode, discountCodes [], paymentGatewayNames [], riskLevel LOW, a custom line requiresShipping false, fullyPaid false when PAID with no transaction]; each derivation is lsf 0.3.0's answer on the same input (the l3-orders lane's fields-log table, 37 of 40 equal); financialStatus from transactions [doc OrderCreateOrderInput.financialStatus]; a free-shipping code's amount and taxes [I] | stress-store.json `order-create-derived-fields`, `orders-created-conditions` (fixture, lsf) |
| (a nested resource on the fixture store) | a nested object whose `id` names a record the store holds (a line's `product`, an order's `customer`, a variant's `product`, a fulfillment's `order`) is read from that record, live; `legacyResourceId` is the GID's number as a text (UnsignedInt64); a customer's `displayName` the names, else the email | a line's product tags read on a real order [V stress 11-23, l3-orders runs/p-fields.stepruns.json, p-tags-case.stepruns.json]; legacyResourceId the GID's number [V p-fields: 6262134407203]; lsf 0.3.0 answers its own number (lsf differs) | stress-store.json `orders-created-fixture-shape-product-tag` (fixture), `order-create-legacy-resource-id` (lsf-differs) |
| (orderMarkAsPaid, orderCancel, fixture store) | orderMarkAsPaid records a manual SALE for what was outstanding (`transactions`, `paymentGatewayNames` + `manual`, `fullyPaid`); orderCancel closes the open fulfillment orders, `closedAt`, and with `restock` shows RESTOCKED | orderMarkAsPaid "manually recording a payment transaction" [doc mutations/orderMarkAsPaid]; lsf 0.3.0 the same (l3-orders t-giftcard, orders-created end state of 9312); RESTOCKED [I, as lsf] | stress-store.json `orders-created-conditions` |
| order_paid (0.1) | env `order`; caused by orderMarkAsPaid | return field Order! [V]; fires when an order is paid [doc: triggers/order-paid] | orders-paid-transaction-triggers (lsf) |
| order_cancelled (0.1) | env `order`, `number` (Order.number); by id (orderCancel answers a job) | return fields Order!, Int! [V]; `number` as Order.number [I] | orders-cancel-then-order-cancelled (lsf) |
| order_fulfilled (0.1) | root `fulfillment` (by id), `order` = fulfillment.order, `allLineItemsShippable` = every line item requiresShipping | return fields [V]; the boolean's meaning [I]; caused by fulfillmentCreate, once per fulfillment: it starts "when fulfillment of one or more line items in a fulfillment order is successful… possible … multiple times for the same order" [doc https://help.shopify.com/en/manual/shopify-flow/reference/triggers/order-fulfilled] (this row said "when the order becomes fully fulfilled", and Flowcal fired it on nothing: corrected, stress 11-23 l3-orders H4); one run per fulfillment covering several fulfillment orders [I]. An event carrying `fulfillment` without `order` gets `order` from `fulfillment.order`, completed from the store (l8-templates N1) | orders-fulfillment-created-and-order-fulfilled (lsf); stress-store.json `order-fulfilled-on-fulfillment-create`, `inline-event-completed-from-store` (fixture) |
| (a `trigger` entry's own fields) | a scenario's `{ at, trigger, id, ... }` passes its other keys to the trigger as its fields (`orderRiskLevel`, `tags`, `oldStatus`); a carried resource is completed from the store with the fields the workflow reads, every object with an id at any depth | orderRiskLevel from the event [V wave 6 trig-order_risk_analyzed.stepruns.json: HIGH]; by id with no level it is derived from the order's assessments [I] (wave5-customers.md's order_risk_analyzed row; l3-orders H3, S22); completion: Flow loads through the API [V l8-templates b19, a08] | stress-store.json `trigger-entry-carries-risk-level`, `inline-event-completed-from-store` |
| order_deleted (0.1) | env `orderId`, `orderLegacyResourceId` (the id's number); nothing loaded; by id (orderDelete answers deletedId) | return fields ID!, UnsignedInt64 [V]; only cancelled or archived orders can be deleted [doc: orderDelete] | orders-order-deleted (lsf) |
| refund_created (0.1) | root `refund`, `order` = refund.order; caused by refundCreate | return fields Refund!, Order! [V]; [doc: triggers/refund-created] | orders-refund-created (lsf) |
| order_transaction_created (0.1) | root `order`, `orderTransaction` = the last of order.transactions; caused by orderMarkAsPaid, orderCreateManualPayment | return fields [V]; "the last one is the new one" [I] | orders-paid-transaction-triggers (lsf) |
| tender_transaction_created (0.1) | root `order`, `tenderTransaction` = the last of the shop's tenderTransactions whose order is it; caused by orderMarkAsPaid, orderCreateManualPayment | return fields [V]; the lookup [I] (Order has no tender transaction field) | orders-paid-transaction-triggers (lsf) |
| fulfillment_created (0.1) | root `fulfillment`, `order`, `location` (fulfillment.location); caused by fulfillmentCreate | return fields [V]; [doc: triggers/fulfillment-created] | orders-fulfillment-created-and-order-fulfilled (lsf) |
| fulfillment_event_created (0.1) | root `fulfillment` (by id: there is no root query for an event), `fulfillmentEvent` = the last of fulfillment.events, `order` | return fields [V]; the last event is the new one [I] | orders-fulfillment-created-and-order-fulfilled (lsf) |
| fulfillment_order_cancelled (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderCancel (answers fulfillmentOrder) | return field [V]; lsf refuses to cancel a merchant-managed fulfillment order ("not in cancelable request state"), so the kit fires it by id | orders-fulfillment-order-triggers (lsf) |
| fulfillment_order_rescheduled (0.1) | env `fulfillmentOrder`; caused by fulfillmentOrderReschedule | return field [V]; only a scheduled fulfillment order can be rescheduled [doc; lsf says so too], kit by id | orders-fulfillment-order-triggers (lsf) |
| fulfillment_order_merged (0.1) | env `fulfillmentOrder`; by id (fulfillmentOrderMerge answers a list) | return field [V] | orders-fulfillment-order-triggers (lsf) |
| fulfillment_order_moved (1.0) | root `fulfillmentOrder` (the moved one), `originalFulfillmentOrder` = the same order, `destinationLocation` = its assignedLocation.location; caused by fulfillmentOrderMove (answer key movedFulfillmentOrder) | return fields [V]; a full move answers the original as the moved one [doc: fulfillmentOrderMove]; a partial move (two orders) [I, not modelled: original = moved] | orders-fulfillment-order-triggers (lsf), orders-trigger-env-from-event (both) |
| fulfillment_order_split (0.1) | root `originalFulfillmentOrder` (by id), `remainingFulfillmentOrder` = the same order, `replacementFulfillmentOrder` null | return fields [V]; remaining and replacement from one id [I] | orders-fulfillment-order-triggers (lsf) |

A run whose event carries the root key takes every env key from the event as given (an event file), on both stores.

## Actions

All are writes: in a test run stubbed (SUCCEEDED, output null, no call) [V oracle day 2026-11-22, the envelope; V wave
2]; in production the mutation(s) through `Store::mutate`, the answers kept as `result`, a `userErrors` (or
`<x>UserErrors`) list failing the step with its messages. Two shapes of step input [V wave 2]:

- **Generic mutation** (core.rs `GENERIC`, one table for every family): `{ mutation_name, argument_paths_by_id: {
  field: path }, api_version: "2026-10", error_on_empty_args: [id fields], gid_properties: [id fields], ...the
  rendered fields }`. The call follows `argument_paths_by_id` (`input.id` -> `{ input: { id } }`). An id field that
  renders blank fails the step `<mutation>: <field> is empty` [I: Flow's message not seen]; what Flow does with
  `gid_properties` (a bare number made a GID?) is not modelled [I].
- **Plain**: the rendered fields, typed where the store types them (booleans and integers as JSON values, a blank field
  the catalogue's defaultValue).

Citations: [V wave 2 <file>, run <the first 12 characters of the run id after AutomationWorkflowRun/>]; every test
run id starts `WyJURVNUIiwi` (base64 of `["TEST",`), so the file names the run.

| Task | Row | Source | Kit |
|---|---|---|---|
| hold_fulfillment (0.4, a sample flow) | plain, the catalogue's fields renamed: `{ order_id, fulfillment_order_id (from fulfillment_id, null when blank), reason, reason_notes (from reasonNotes), notify_merchant (from notifyMerchant, a boolean) }`; fulfillmentOrderHold(id, fulfillmentHold { reason, reasonNotes, notifyMerchant }) on each OPEN fulfillment order of order_id, or on fulfillment_order_id alone; a blank reason is the catalogue's AWAITING_PAYMENT (wave 1 said OTHER [I]: updated); no open fulfillment order fails the step | input [V wave 2 order-created-hold-fulfillment.stepruns.json, run WyJURVNUIiwi]; the call [doc: actions/hold-fulfillment-order; fulfillmentOrderHold]; the OPEN filter, the blank reason and the failure [I] | wave2-order-created-hold-fulfillment (both), orders-hold-fulfillment-sample (lsf: the order ends ON_HOLD; its input expectation updated to the renamed keys), orders-hold-fulfillment-test-run |
| fulfillment_order_move (0.1) | generic fulfillmentOrderMove {fulfillment_order_id: id, location_id: newLocationId}, ids [fulfillment_order_id] | [V wave 2 order-created-move-fulfillment-order.stepruns.json, run WyJURVNUIiwi]; lsf's schema `fulfillmentOrderMove(id, newLocationId)` | wave2-order-created-move-fulfillment-order, orders-move-fulfillment-order-test-run (updated: generic input) |
| find_or_create_fulfillment_order_batch (0.1) | not covered: no public Admin mutation makes a fulfillment order batch, and the task has an output (FulfillmentOrderBatchSummary!) | catalogue [V]; what it calls: unread | none (fails "not covered: Find or create fulfillment order batch") |
| cancel_order (1.0) | plain, typed: `{ order_id, reason, notify_customer, refund, restock (booleans), staff_note }`, blank fields the catalogue's defaults (reason CUSTOMER, the flags false; wave 1 said OTHER [I]: updated); orderCancel(orderId, reason upper-cased, restock, notifyCustomer, refundMethod { originalPaymentMethodsRefund: refund }, staffNote) | input [V wave 2 order-created-cancel.stepruns.json, run WyJURVNUIiwi]; blank defaults [I: the catalogue's defaultValue, not seen blank]; call [doc: orderCancel] | wave2-order-created-cancel, orders-cancel-then-order-cancelled (lsf; updated: booleans) |
| archive_order (0.1) | generic orderClose {order_id: input.id} | [V wave 2 order-created-archive.stepruns.json, run WyJURVNUIiwi] | wave2-order-created-archive, orders-archive (lsf: closed true; updated: generic input) |
| unarchive_order (0.1) | generic orderOpen {order_id: input.id} | [V wave 2 order-created-archive-unarchive.stepruns.json, run WyJURVNUIiwi] | wave2-order-created-archive-unarchive, orders-archive-unarchive (lsf: closed false) |
| mark_order_as_paid (0.1) | plain `{ order_id }` (not generic); orderMarkAsPaid(input { id }) | input [V wave 2 order-created-mark-paid.stepruns.json, run WyJURVNUIiwi]; call [doc: orderMarkAsPaid] | wave2-order-created-mark-paid, orders-mark-as-paid (lsf: PAID) |
| add_order_line_item (0.1) | plain, typed: `{ order_id, variant_id, quantity (an integer), allow_duplicates, add_for_free, notify_customer (booleans; a blank add_for_free the catalogue's false), staff_note, location_id: null }` (location_id is no catalogue field); orderEditBegin(id) -> orderEditAddVariant(variantId, quantity, allowDuplicates) -> with add_for_free orderEditAddLineItemDiscount(100 %) -> orderEditCommit(notifyCustomer, staffNote); a quantity that is not a positive integer fails the step | input [V wave 2 order-created-add-line-item.stepruns.json, run WyJURVNUIiwi]; calls [doc]; the free discount's shape, the quantity check and what location_id does [I] | wave2-order-created-add-line-item, orders-add-line-item (lsf; updated: quantity 2, an integer) |
| send_order_invoice (0.1) | generic orderInvoiceSend {order_id: id, to: email.to, from: email.from, subject: email.subject, custom_message: email.customMessage}; recorded, not sent: the trace entry's mutation is `outbox`, its result `{ outbox: [{ kind: order_invoice, orderId, to, from, subject, customMessage }] }`; no Admin call | input [V wave 2 order-created-send-invoice.stepruns.json, run WyJURVNUIiwi]; not sent: the brief (Flowcal sends nothing) | wave2-order-created-send-invoice, orders-send-invoice-recorded (updated: generic input) |
| update_order_note (0.1) | generic orderUpdate {order_id: input.id, note: input.note} (row in tags-metafields.md) | [V wave 2 tm-order.stepruns.json, run WyJURVNUIiwi] | wave2-tm-order |

## Outside the files listed in the brief

- `tasks/load.rs`: `events` and `fulfillmentLineItems` join `CONNECTIONS` (Fulfillment's connections).
- `lsf.rs`: the order fragment and the end state read `displayFinancialStatus`, `displayFulfillmentStatus`, `closed`,
  `cancelledAt` (lsf only; the fixture store's orders do not carry them), so the hold, the payment and archiving
  show in the end state.
- `scripts/lsf-kit.mjs`: the kit app also asks `write_merchant_managed_fulfillment_orders`, `write_order_edits`,
  `read_locations` (fulfillment orders, order edits and locations are refused without them).
- The lsf-only cases name ids lsf 0.3.0 gives after a reset (deterministic; probed 2026-11-22). A new lsf pin may
  change them: the cases' `about` lists them.

## Wave 2: the probes that would make each row [V]

On a development store, under the captain's session with the scopes of the plan (`write_orders`, `write_fulfillments`,
order edits); each a workflow saved, a test run read through `stepRuns`, then a production run where the row is an
effect, then the cleanup (`oracle/99-cleanup.graphql`).

1. Each trigger above: one workflow `<trigger> -> Log output` printing every env key's `id` (and `number`,
   `allLineItemsShippable`, `orderLegacyResourceId`), activated; cause it on the store (mark paid, cancel, fulfil,
   add an event, refund, delete an archived order, cancel / reschedule / merge / move / split a fulfillment order);
   read the run's trigger step input and output. Settles: the env keys, the step input (null?), which mutation fires
   which trigger (does orderMarkAsPaid fire order_transaction_created and tender_transaction_created?), whether
   order_fulfilled fires only on the last fulfillment, what allLineItemsShippable means, and moved / split's three
   orders on a partial move.
2. hold_fulfillment: test run (the step input with fulfillment_id unset: null or ""?), production on an order with
   two fulfillment orders, one already on hold (which ones are held?), on an order with none open (fails or not?),
   with reason blank (the default reason).
3. cancel_order with each field blank: the defaults of refund, restock, notify and reason.
4. archive_order / unarchive_order / mark_order_as_paid: production, read closed / displayFinancialStatus.
5. add_order_line_item with add_for_free true: the discount on the new line (shape and description); quantity "0".
6. send_order_invoice: test run only (a production run mails the customer): the step input; whether `from` is
   checked against the shop's sender.
7. fulfillment_order_move: production to a second location.
8. find_or_create_fulfillment_order_batch: a test run's step output (the batch summary's fields) to decide whether
   it can be modelled.
9. Refresh `fixtures/live/tasks.json`: the store lists no release-hold, capture-payment, request-fulfillment or
   order-risk task today; a refresh says whether any has appeared (then `add`, a handler, a row).
