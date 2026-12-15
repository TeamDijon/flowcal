# Flowcal

Run Shopify Flow workflows on your machine, without a store.

Version 0.1.0, the first public release. See [CHANGELOG.md](CHANGELOG.md).

Flowcal reads a workflow (Flow's `.flow` export, or the Admin API's JSON) and runs it: the trigger, the conditions,
the Liquid, Run code, For each, Wait, and the actions, step by step. It prints a trace shaped like the one Flow keeps
for a run, and what the run would change on the store. Emails and HTTP requests are recorded, never sent. Every run
starts from the same data, so a workflow change can be tested like code.

It is made for three jobs:

- **Check a workflow before you save it.** `flowcal validate` refuses what Flow's save refuses: an unknown field, a
  blank required field, a step not connected, Liquid Flow rejects.
- **Run it on data you choose.** A fixture file, or [local-storefront](https://github.com/0xtlt/local-storefront)
  (lsf) beside it as the store: Flowcal brings the Flow side, lsf the Admin API.
- **Test it over time.** A scenario plays a timeline: orders created, customers tagged, the clock moved past a Wait or
  a schedule. `flowcal check` exits 1 when an expectation fails, for CI.

Flowcal is not made by Shopify, and it does not run Shopify's Flow. Where it does not know what Flow does, the step
fails `not covered: <what>`. It never guesses a pass.

## Quick start

```bash
cargo install --git https://github.com/TeamDijon/flowcal flowcal --locked
```

A workflow that tags an order of 4 items or more and logs a line (`examples/order-tagger/`):

```text
$ cd examples/order-tagger
$ flowcal validate tagger-typo.json
  INVALID_CONDITION_VALUE: An automation condition contains an invalid value. Step '2': Field currentSubtotalLineItemQuantity not found in path: order.currentSubtotalLineItemQuantity
validate: FAILED

$ flowcal validate tagger.json
validate: ok

$ flowcal run tagger.json --records store.json --event order.json
tagger.json (production): COMPLETED
    1  SUCCEEDED shopify::admin::order_created
    2  SUCCEEDED condition
    3  SUCCEEDED shopify::admin::add_order_tags
    4  SUCCEEDED shopify::flow::print
         log: #1001: 4 items, tagged bulk-order
  write tagsAdd gid://shopify/Order/1001 bulk-order
end state: 0 customers, 2 orders; 1 write
```

`--format json` prints the whole result: `status`, `trace` (one entry per step run, with its `input`, `output` and
`error`), `writes`, `endState` and `outbox`:

```text
$ flowcal run tagger.json --records store.json --event order.json --format json | jq -c '(.trace[2:][] | {stepId, input}), .writes'
{"stepId":"3","input":{"order_id":"gid://shopify/Order/1001","tags":["bulk-order"]}}
{"stepId":"4","input":{"message":"#1001: 4 items, tagged bulk-order"}}
[{"at":"2026-12-01T09:00:03Z","op":"tagsAdd","id":"gid://shopify/Order/1001","tags":["bulk-order"],"added":["bulk-order"],"had":[]}]
```

## How it runs a workflow

1. **The workflow.** Flow's `.flow` export (its checksum is read and left alone) or the API's JSON. `flowcal validate`
   checks it as Flow's save would.
2. **The store.** A fixture file (`--records store.json`: customers, orders, products, variants, draft orders,
   collections, companies, segments, the shop), or lsf: `--store lsf:http://127.0.0.1:9292`.
3. **The event.** `{ "id": "gid://shopify/Customer/1" }` loads the resource with the fields the workflow reads;
   `{ "order": {...} }` gives it whole; `{ "scheduledAt": "..." }` for Scheduled time.
4. **The mode.** Production, or `--mode test`, which stubs the writes as Flow's test run does.

### Over time: scenarios

`examples/low-stock/scenario.json` plays a daily low-stock email over three mornings:

```json
{
  "workflows": ["low-stock.json"],
  "store": { "now": "2026-12-01T07:00:00Z", "productVariants": [ ... ] },
  "timeline": [
    { "at": "2026-12-01T08:00:30Z", "tick": true },
    { "at": "2026-12-02T08:00:30Z", "tick": true },
    { "at": "2026-12-03T08:00:30Z", "tick": true }
  ]
}
```

`flowcal scenario` plays it: `tick` fires the schedules due, `{ at, mutation, variables }` runs an Admin mutation and
fires every trigger it causes, `{ at, trigger, id }` fires one. `flowcal check` adds the save checks and each
`expect` (`examples/order-tagger/scenario.json`). The email is recorded in the run's outbox, not sent; a search term
Flowcal's fixture store does not know is a warning on the run, not a silent result.

### Two stores, one table

```text
$ lsf serve --app <app dir> --data <data dir> --only admin --port 9292 &
$ flowcal compare examples/order-tagger/scenario.json --store fixture --store lsf:http://127.0.0.1:9292
...
14 rows: 14 same, 0 differ (0 not covered, 0 lsf, 0 Flowcal, 0 unattributed); failed expectations: left 0, right 0
```

The same scenario on Flowcal's fixture store and on lsf (0.3.0), step by step and record by record. Each difference
is attributed (Flowcal, lsf, or not covered); exit 1 if one is not. `node scripts/with-lsf.mjs <command with {lsf}>`
starts lsf (`$LSF`), runs the command against it and stops it.

## What it runs

`flowcal tasks` lists the catalogue: 205 triggers and actions of Shopify's and Flow's connectors, 204 with a handler
and For each run by the engine; `flowcal tasks --uncovered` prints none. A handler is not a pass on every store:
where the fixture store does not model a write, the step fails `not covered` and runs on lsf.

- **The engine:** conditions (`any`/`all`/`none`, every operator), Flow Liquid (filters, dates, digests, Ruby
  `strftime`), Run code (QuickJS, a fresh runtime per step, Flow's limits), For each, Wait, Fail, Get run data, the
  snapshot rule (every workflow on one event reads the resource as it was at the trigger).
- **The actions:** tags, metafields, notes, orders, fulfillment orders, products, customers, B2B, segments, Get data
  on 24 roots, Get analytics data (ShopifyQL's `sales` table), the outbox (email, HTTP, Admin API requests).
- **The conformance kit:** 446 cases under `fixtures/conformance/`, played by `node scripts/conformance.mjs`
  against any implementation of the protocol (`flowcal conform`): 403 on the fixture store, the 43 others on lsf
  only. `node scripts/lsf-kit.mjs` plays the kit on lsf 0.3.0: 432 of 433 pass (the 13 others are fixture-only).
  On lsf 0.3.2 and 0.3.3, 431: two cases still expect 0.3.0's customers (a write moves `updatedAt`, an email keeps
  its case).
- **Unit tests:** 49 (`cargo test`).

Where each behaviour comes from (Shopify's reference, a run on a development store, or inferred) is written per task
in [`notes/fidelity/`](notes/fidelity/).

## Commands

| Command | What it does |
|---|---|
| `run <workflow>` | Runs one workflow on one event. `--mode test` stubs the writes. |
| `validate <workflow>` | Flow's save-time checks. Exit 1 on any error. |
| `scenario <file>` | Plays a timeline of mutations, triggers and clock moves. |
| `check <file>` | A scenario's save checks, then its failed expectations and runs. Exit 1 if any. |
| `compare <file> --store a --store b` | Two stores, one table, each difference attributed. |
| `diff <run.json> <step-runs.json>` | A run's trace beside Flow's own step runs. |
| `export <workflow> [--flow]` | Writes a workflow back in the shape of Flow's export; a `.flow` only for an export it writes back byte for byte (its own checksum kept, never made). |
| `tasks [--uncovered]` | The catalogue and how each task runs. |
| `conform` | One conformance request on stdin, one result on stdout. |
| `--version`, `--help` | The version, the usage. |

`run`, `scenario` and `check` print text, or JSON with `--format json`. Exit codes: 0 done, 1 something failed or
differs, 2 the command could not run.

## What it does not do

- It does not talk to Shopify. Nothing leaves your machine: emails and HTTP requests go to the outbox.
- It does not run third-party app actions; an app's step fails `not covered`.
- Flow Liquid outside what is written in the crate fails `not covered`, as does a write the chosen store cannot model.

## Install

As a single binary, from the [releases](https://github.com/TeamDijon/flowcal/releases), for macOS, Linux and Windows on x64
and ARM64:

```bash
curl -fsSL https://github.com/TeamDijon/flowcal/releases/latest/download/flowcal-x86_64-unknown-linux-musl.tar.gz | sudo tar -xz -C /usr/local/bin flowcal
```

Each release carries a `SHA256SUMS` file beside the archives. An npm package (`npx flowcal`) may follow later.

From source, with Rust 1.87 or later and a C compiler (QuickJS is built from its sources):

```bash
cargo install --git https://github.com/TeamDijon/flowcal flowcal --locked
```

## License

MIT. Shopify and Shopify Flow are trademarks of Shopify Inc.; Flowcal is not affiliated with or endorsed by Shopify.
