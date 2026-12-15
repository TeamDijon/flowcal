# The conformance kit (R0)

Every Flowcal test that says something about Flow, the store or the scenario timeline, as data: a request in, what
the answer must hold out. Any implementation (Node 0.1 until R4, the Rust binary since) runs the same kit through the
same runner, so two implementations can be compared and one retired safely (the direction note, R0 and R4).

```
npm run conformance                                    # the Rust binary, every case
node scripts/conformance.mjs --only fbe                # the cases tagged fbe
node scripts/conformance.mjs --case oracle5-four-test-run --verbose
node scripts/conformance.mjs --allow-unsupported -- target/release/flowcal conform    # another implementation
```

The runner exits 0 when every selected case passes; a case the implementation answers `unsupported` fails the run
unless `--allow-unsupported` is given (R1 runs the fbe cases with it, before Liquid and Run code exist in Rust).

## The protocol

An implementation is a command. The runner starts it once per case, writes one **request** (JSON) on its stdin and
reads one **result** (JSON) on its stdout. Exit status is ignored; the answer is the JSON.

- The request is `{ "kind": ..., ...the case's request }`, with every file the case names already inlined: the
  implementation reads nothing from disk. A workflow is always its text (API JSON or a `.flow` export).
- An error is a result: `{ "error": { "kind": "not_covered" | "error" | "unsupported", "message": "..." } }`.
  `not_covered` is Flowcal's "this is not modelled" (a fidelity row, never a pass); `error` is a refusal Flow itself
  would make (a bad configuration, a forbidden Run code call); `unsupported` is "this implementation does not do this
  kind yet". A crash or a non-JSON answer fails the case, even one that expects an error.

| kind | request | result |
|---|---|---|
| `parse` | `workflow` | `{ name, version, trigger, steps: [{ id, taskId, type, name, fields }], links }` (fields: the raw strings) |
| `condition-source` | `field` (a `.flow` condition tree, JSON text) | `{ expression }` (the API's readable form) |
| `liquid` | `template`, `env`, `now?` (the run's clock) | `{ output }` |
| `condition` | `expression`, `env` | `{ value, ... }` |
| `runcode` | `code`, `inputQuery`, `outputSchema`, `env` | `{ input, output, logs }` |
| `store` | `store`, `semantics?`, `now?`, `ops: [{ op, args }]` (an op: metafieldsSet, tagsAdd, customerUpdate, orderCreate, `query` { query, variables }, or any mutation name with its variables) | `{ results, endState, writes }` |
| `run` | `workflow`, `store`, `event` (`http?`: the HTTP responses), `mode?` (`production`), `semantics?` | `{ status, trace, outbox, endState, writes, warnings, suspended? }` |
| `scenario` | `scenario` (workflows as texts), `semantics?` | `{ semantics, runs, failures, endState, writes }` |
| `validate` | `workflow` | `{ structuralError: { code, message } \| null, validationErrors: [{ code, stepId, configFieldId, message }] }` |

Each file's `about` states its kind's shapes in full. A `trace` entry is shaped like the Admin API's
`AutomationStepRun`: `{ stepId, taskId, status, iterationTrail, input, output, logs, conditionalOutput, error? }`;
`endState` is `{ customers, orders }`, each `{ id, email, name, tags (sorted), metafields, updatedAt }`.

## A case

```json
{ "id": "...", "about": "...", "kind": "...", "tags": ["fbe"], "request": { ... }, "expect": { ... } }
```

`kind` and `tags` may sit on the file instead (a case's kind wins; tags add up). In a request or an expectation:

- `{"$file": "path"}` is the file's text; `{"$json": "path"}` its JSON; either with `"at": "<path>"` picks a part
  (for `$file`, that part as JSON text). `{"$scenario": "path"}` is a scenario with its `workflows` replaced by their
  texts. Paths are from the repository root (a scenario's workflows, from its folder).
- `expect.error: { kind?, includes? }`: the result must be that error.
- `expect.equals: [{ at, value, unordered? } | { at, includes }]`: the value at a path, compared with keys sorted
  (and lists sorted with `unordered`), or a string containing a text.
- `expect.trace: { at? ("trace"), expected, fields? (status, input, output, logs), matches? }`: executions are
  paired by step id and `iterationTrail` and compared field by field; a missing or extra execution fails. The store's
  `{ state, value }` counts as `value` when available, and a JSON text counts as its value, so the store's
  `stepRuns` serve as `expected` unchanged. `matches` pins the number of fields compared.

A path is segments split on `/`: a key, an index, `?k=v` (the first item whose `k` is `v`), `*k=v` (all of them),
`#` (a length); `~1` stands for `/` inside a segment (`?id=gid:~1~1shopify~1Customer~11`).

## What is in it

| File | Cases | From |
|---|---|---|
| `parse.json` | `.flow` and API JSON, the live nodes, refusals | a development store 11-08 |
| `condition.json` | operators, empty lists, short-circuit, the `.flow` tree | Flow help; the oracle day |
| `liquid.json` | dates (UTC), hashes, Ruby `strip`, `assign`, `if`/`unless`/`case`/`for`/`capture`, what is an error | Flow help; the replay |
| `runcode.json` | a scheduled flow's hash parity, no clock/random/imports, the SDL, the time cap | Flow help |
| `store.json` | the regex refusal, both semantics, `tagsAdd` | the 19/11 probe; the replay note |
| `run.json` | test and production runs; not covered; the oracle day's and oracle 5's runs against the store's own `stepRuns` (`fixtures/oracle/`), end state included | a development store, 2026-11-22 |
| `scenario.json` | fbe-A/B's end state; a scheduled flow in both semantics | a development store 11-08, 19/11 |
| `validate.json` | the save-time pass: a config field the task lacks (structural), an unknown variable (validation error), the saved workflows clean | the oracle day's saves, 2026-11-22 |
| `registry.json` | the catalogue's checks before a run, not covered by label, the Store's generic mutate/query | the catalogue; [V day 2026-11-22] |
| `customers.json` | customer_created, by mutation and directly, on both stores | the catalogue; notes/fidelity/customers.md |
| `control.json` | Wait (suspend, resume), Fail workflow run, Get workflow run data; the outbox (internal email, HTTP request: recorded, never sent), Send Admin API request; a hold flow's envelope count | the catalogue; a development store 2026-11-12; notes/fidelity/control.md |
| `resources.json` | resource triggers (direct, by mutation, on a carried event, [mem]), product/customer/company location actions, Get data on every resource | the catalogue; notes/fidelity/resources.md |
| `segments.json` | Look up customer in segment: the segment query subset on the fixture store, lsf's segments | Flow's page; notes/fidelity/segments.md |
| `analytics.json` | Get analytics data (ShopifyQL over the orders), Scheduled time's recurrence (`tick`) | Flow's page; lsf 0.3.0 probe; notes/fidelity/analytics.md |
| `batches.json` | Find or create fulfillment order batch (Flowcal's own model: no public mutation) | Flow's page; notes/fidelity/batches.md |
| `aggregate.json` | Count, Sum, condition dates as instants | Flow's pages; notes/fidelity/aggregate.md |
| `templates.json` | Flow's template library: the templates of Shopify and Flow tasks only, validated and run on the sample shop (generated by `node scripts/templates.mjs --write`) | fixtures/templates/; notes/fidelity/templates.md |
| `templates-apps.json` | the templates with an app's step, through the app connector (generated with templates.json) | catalog/app-tasks.json; notes/fidelity/apps.md |
| `apps.json` | the app connector: an app action recorded, an app trigger fed from its event, an app's answer, a renamed step | the store's app tasks; notes/fidelity/apps.md |
| `failure.json` | a run gone wrong: Send HTTP request's retry, fail and ignore, a 429 judged as a server error, a run failed part-way | Flow's pages; notes/fidelity/failure.md |
| `export.json` | `flowcal export`: the body in the export's shape, an unchanged `.flow` given back, no checksum made | fbe-B.flow; the store's automationFlowFileParse (read only); notes/fidelity/export.md |
| `cascade.json` | triggers fired by a run's own writes (tags added, customer created with tags, status updated), the resource loaded when the run runs, the depth guard | wave 2 in production (fixtures/oracle/wave2/prod/); notes/fidelity/cascade.md |
| `editor.json` | `validate`: the editor's draft errors (required, names in conditions and list paths, a field a type lacks, refused Liquid, not connected, trigger compatibility, a past schedule) | Flow's pages; notes/fidelity/validate.md |
| `search.json` | the fixture store's search forms for Get data (OR, negation, relative dates) | Shopify's search syntax; notes/fidelity/aggregate.md |
| `wave6-validate.json` | `validate`: the store's save verdicts (code, step, field, message) for wave 6's probes and the wave-5 fixtures (tags `wave6`, `validate6`) | wave 6 saves, 2026-11-22 (fixtures/oracle/wave6/save-*.json) |
| `wave6-liquid.json` | `liquid`: numbers, the date filter, strftime codes, time zones, json, concat's error, against the store's text (`wave6`, `liquid6`) | wave 6 probes (oracle/wave6-probes.mjs) |
| `wave6-runs.json` | `run`: test runs' traces (trigger trace, shop fields, Updated triggers, a missing resource, Count/Sum, segments, Run code, Liquid errors) (`wave6`, `runs6`) | wave 6 test runs (fixtures/oracle/wave6/runs) |
| `wave6-prod.json` | `scenario`/`run`: production runs: Updated triggers fire on a watched field's value change, fields_changed; deleted and variant-added traces (`wave6`, `prod6`) | wave 6 production runs (fixtures/oracle/wave6/prod) |
| `<family>.json` | one file per task family (notes/recipe-add-task.md) | its fidelity rows |

Tags:
- `fbe`: what R1 must pass (fbe-A/B's parse, conditions, store and runs);
- `oracle`: the store traces;
- `liquid`;
- `getdata`: a Get data run without Run code (the holdout);
- `lsf-differs`: a case that states the store's semantics where lsf (0.3.0) differs, so it fails on LsfStore by
  lsf's doing: domains `shopify/lsf-fidelity.md` rows A9 and A10 (`node scripts/lsf-kit.mjs` plays the kit on lsf;
  `--skip lsf-differs` leaves them out);
- `registry`, `customers`, `<family>`: the family's cases;
- `lsf-only`: a mutation the fixture store does not model; the runner leaves it out unless the command has `--store`
  (lsf-kit runs it);
- `fixture-only`: the fixture store's own evaluator at its edge (a segment clause or ShopifyQL beyond its subset:
  `not covered`); lsf evaluates such a query itself, so lsf-kit leaves the case out;
- `template`: Flow's own templates (templates.json, templates-apps.json) and the operators they brought (condition.json).
  **160 of the 180 templates that use only Shopify and Flow tasks validate and run** (20 named in
  fixtures/templates/named.json). **1,035 more use an app's task**: with the app connector (an app action recorded, the
  app not called; an app trigger fed a sample payload), **875 of those 1,035 validate and run**, 70 are named and 90
  use an app task the store no longer has. `node scripts/templates.mjs` prints the counts;
- `apps`: the app connector's own cases (apps.json);
- `failure`: a run gone wrong (failure.json); `export`: the export shape (export.json);
- `runcode`: every case that needs Run code. `--skip runcode` leaves them out. Kept out of the kit: the diff's own unit test (in `crates/flowcal/src/diff.rs` since R4) and the oracle-5 prediction
check (a fact about a past prediction, not about an implementation).

Adding a case: the store wins. A case states what the store did or what Flow's docs say, with its source in `about`;
a value only an implementation produced is not an expectation.
