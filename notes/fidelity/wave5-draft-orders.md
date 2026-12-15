# Fidelity: the draft orders family (wave 5)

File: `crates/flowcal/src/tasks/draft_orders.rs`. Kit: `fixtures/conformance/wave5-draft-orders.json` (tags
`draft-orders`, `wave5`; both stores: the fixture store models draftOrderUpdate's note, and the invoice makes no
call). Workflows: `fixtures/workflows/wave5-draft-order-{note,invoice}.json`. Ids and config field ids are the
store's catalogue [V tasks.json 2026-11-22]; [doc] pages as in orders.md.

| Task | Row | Source | Kit |
|---|---|---|---|
| update_draft_order_note (0.1) | generic draftOrderUpdate {draft_order_id: id, note: input.note}, ids [draft_order_id] | draftOrderUpdate(id, input: DraftOrderInput { note }) [doc; lsf's schema]; the envelope as update_order_note's [V wave 2 tm-order], for a draft order [I] | wave5-draft-order-note (both: the note ends "For #5001") |
| send_draft_order_invoice (0.1) | generic draftOrderInvoiceSend {draft_order_id: id, to: email.to, from: email.from, subject: email.subject, custom_message: email.customMessage}; recorded, not sent: trace mutation `outbox`, result `{ outbox: [{ kind: draft_order_invoice, draftOrderId, to, from, subject, customMessage }] }`, the run's outbox holds it; no Admin call | draftOrderInvoiceSend(id, email: EmailInput) [doc; lsf's schema]; the envelope as send_order_invoice's [V wave 2], for a draft order [I]; not sent: the brief (Flowcal sends nothing) | wave5-draft-order-invoice-recorded (both: the draft order unchanged) |

## Probes that would make each row [V]

- update_draft_order_note: a test run of `wave5-draft-order-note.json` on a development store -> the step input.
- send_draft_order_invoice: a test run of `wave5-draft-order-invoice.json` -> the step input (paths `email.*`?).
