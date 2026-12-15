# Fidelity: the return actions (wave 5)

File: `crates/flowcal/src/tasks/returns.rs` (the return triggers: `tasks/triggers/returns.rs`). Kit:
`fixtures/conformance/wave5-returns-actions.json` (tags `returns-actions`, `wave5`). Workflows:
`fixtures/workflows/wave5-returns.json` (order created), `wave5-returns-lsf.json` (scheduled). Ids and config field
ids are the store's catalogue [V tasks.json 2026-11-22]. The fixture store models no return: a production run fails
"not covered" there; test runs (stubbed) run on both stores.

| Task | Row | Source | Kit |
|---|---|---|---|
| close_return (0.1) | generic returnClose {return_id: id}, ids [return_id] | returnClose(id) [doc; lsf's schema]; envelope [I] | wave5-returns-test-run-inputs (both), wave5-returns-close-reopen-cancel (lsf) |
| reopen_return (0.1) | generic returnReopen {return_id: id} | returnReopen(id): reopens a closed return [doc]; envelope [I] | same two cases |
| cancel_return (0.1) | generic returnCancel {return_id: id} | returnCancel(id) [doc]; envelope [I] | same two cases |

The lsf case makes the return through the timeline (orderCreate, fulfillmentCreate, returnCreate on the fulfilled
line) and runs close, reopen, cancel: each answers no userErrors. The return's status is not read: with nothing seeded,
lsf's end state lists customers and orders only.

## Probes that would make each row [V]

- A test run of `wave5-returns.json` on a development store -> the three step inputs (generic envelope?).
- A production run on a real return of a development store (close, reopen, cancel) -> the return's status after each.
