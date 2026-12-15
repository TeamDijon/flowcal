# Fidelity: Flow's own alert (wave 5)

File: `crates/flowcal/src/tasks/outbox.rs` (`Alert`). Kit: `fixtures/conformance/wave5-flow-alert.json` (tag
`flow-alert`). Id and config field ids are the store's catalogue [V tasks.json 2026-11-22].

| Task | Row | Source | Kit |
|---|---|---|---|
| send_shopify_alert_for_errors (`shopify::iris::`, 0.1) | a write: step input `{ workflow_id, workflow_name, workflow_version }` rendered; production records `{ kind: alert, workflowId, workflowName, workflowVersion }` in the run's outbox, nothing sent; a test run stubs it (SUCCEEDED, output null), as Send internal email | the three required fields [V catalogue]; meant after Workflow error occurred (`workflow_run::workflow_error_threshold_reached`, whose return fields carry the workflow's id, name and version [V catalogue]); the alert's recipients (the shop's staff), the step input, the stub (no halt) [I] | flow-alert-recorded, flow-alert-test-run (both) |

The kit drives it from Scheduled time with literal fields: Workflow error occurred has no handler yet (not this
family's). Probe for a later oracle run: Workflow error occurred -> Send Shopify alert for errors on a development store; the
step input and whether a test run stubs or halts it (`dry_run_halt`).
