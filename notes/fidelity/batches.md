# Fidelity: fulfillment order batches (`tasks/batches.rs`)

No public Admin mutation creates or reads a fulfillment order batch (noble-meadow-wqp8; lsf 0.3.0 has none, probed
2026-11-22), so Flowcal keeps batches beside the store, as the outbox keeps its sendings: a scenario seeds them
(`fulfillmentOrderBatches`) and lists them in its result. The same on both stores.

| Task | Row | Source | Kit |
|---|---|---|---|
| find_or_create_fulfillment_order_batch (ACTION 0.1) | joins the newest open batch whose name matches (case and outer spaces ignored), else creates one; a closed batch is never reused; blank fulfillment_order_id → the trigger's `fulfillmentOrder.id`, none → the batch alone; ≤ 250 per batch; in another open batch → fails "The item is already in an open batch."; already in this one → no duplicate; output `{ id, name, status, createdAt, updatedAt }` under `fulfillmentOrderBatch` | Flow's page [doc help.shopify.com/en/manual/shopify-flow/reference/actions/find-or-create-fulfillment-order-batch]; return type FulfillmentOrderBatchSummary! [V tasks.json 2026-11-22]; status values OPEN/IN_PROGRESS/CLOSED, an in-progress batch not open, the trimmed name kept, a full batch failing, the id form, the check before the create [I] | batches.json (fixture, lsf) |

Wave-2 probe: one run on the store with Log output `{{ fulfillmentOrderBatch }}` (status's spelling, the name as
typed or trimmed, the id form), and a second run with the same fulfillment order in another open batch (the error
text).
