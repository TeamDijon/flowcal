# Fidelity: return triggers (wave 5)

`crates/flowcal/src/tasks/triggers/returns.rs`. Kit: `fixtures/conformance/wave5-returns.json` (`--only
wave5-returns`, both stores). Sources: [V] seen on the store, [doc] Shopify's documentation, [I] inferred. Env
`return` (the catalogue's return field `Return!`) [V tasks.json 2026-11-22]; step input `{ return_id }` [V wave 2
rule]. `caused_by`: the Admin mutation whose payload answers the return under `return` [doc:
shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name>]. The fixture store holds no returns: the kit carries the
return in its event; on lsf a return loads by id. Statuses: ReturnStatus [doc].

| Task | Row | Source | Kit |
|---|---|---|---|
| return_requested (0.1) | env `return` (status REQUESTED); caused by returnRequest (not returnCreate, which opens a return the merchant made [I]) | [V tasks.json]; [doc] | wave5-return-requested-event |
| return_approved (0.1) | env `return` (OPEN); caused by returnApproveRequest | [V tasks.json]; [doc] | wave5-return-approved-event |
| return_declined (0.1) | env `return` (DECLINED); caused by returnDeclineRequest | [V tasks.json]; [doc] | wave5-return-declined-event |
| return_cancelled (0.1) | env `return` (CANCELED); caused by returnCancel | [V tasks.json]; [doc] | wave5-return-cancelled-event |
| return_closed (0.1) | env `return` (CLOSED); caused by returnClose | [V tasks.json]; [doc] | wave5-return-closed-event |
| return_processed (0.1) | env `return`; caused by returnProcess (status after processing: OPEN while items remain [I]) | [V tasks.json]; [doc]; status [I] | wave5-return-processed-event |
| return_reopened (0.1) | env `return` (OPEN); caused by returnReopen | [V tasks.json]; [doc] | wave5-return-reopened-event |

## Probes (a later oracle run on the store)

A fulfilled test order; workflows trigger -> Log output `{{ return.name }} {{ return.status }}` for each task; then
returnRequest (customer side, or the admin's "request"), returnApproveRequest, returnProcess, returnClose,
returnReopen, returnCancel on a second return, returnDeclineRequest on a third: one run each, the input `{ return_id }`?
does returnProcess fire return_closed too when it closes the return?
