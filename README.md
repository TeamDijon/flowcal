# Flowcal

Run Shopify Flow workflows on your machine, without a store.

Version 0.1.0, the first public release. See [CHANGELOG.md](CHANGELOG.md).

Flowcal reads a workflow (Flow's `.flow` export, or the Admin API's JSON) and runs it: the trigger, the conditions,
the Liquid, Run code, For each, Wait, and the actions, step by step. It prints a trace shaped like the one Flow keeps
for a run, and what the run would change on the store. The fixture store works offline by default. Emails and Send HTTP request
actions go to the outbox. [Configured app actions](#app-actions) can make real HTTP calls.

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
cargo install --git https://github.com/TeamDijon/flowcal flowcal --locked   # puts flowcal in ~/.cargo/bin
git clone https://github.com/TeamDijon/flowcal && cd flowcal                 # for the examples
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
   collections, companies, segments, the shop), or lsf: `--store lsf:http://127.0.0.1:9292`. Records use the Admin
   API's field names (`examples/*/store.json` show the shape). The fixture store does not derive fields: a customer's
   `numberOfOrders` is what the file says, not a count of its orders. A field the file leaves out reads as null, and
   a comparison with null is false, without a warning: give every field your conditions read.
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
    { "at": "2026-12-03T08:00:30Z", "tick": true, "expect": {
      "outbox": { "count": 3, "match": { "kind": "email", "to": ["ops@example.com"] }, "contains": { "body": "SHIRT-M" } }
    } }
  ]
}
```

`flowcal scenario` plays it: `tick` fires the schedules due, `{ at, mutation, variables }` runs an Admin mutation and
fires every trigger it causes, `{ at, trigger, id }` fires one. Both `scenario` and `check` evaluate each
`expect` (`examples/order-tagger/scenario.json`):

```json
{ "at": "2026-12-01T09:05:00Z", "expect": { "gid://shopify/Order/1001": { "tags": ["bulk-order"], "metafield": { "custom.tier": "gold" } } } }
```

Use `"note": "text"` alongside `tags` for an exact match or `"note": null` for no note.
The low-stock example checks for three recorded emails to ops@example.com mentioning SHIRT-M.
Flowcal records these emails without sending them. Each outbox assertion covers all runs through that entry.
Use `match` for exact field values and `contains` for substrings. Both accept dotted paths such as
`response.status`. Omit `count` to require at least one match. Supply at least one of the three keys.
The object form reserves `outbox`. For a record named `outbox`, use the list form
`"expect": [{"id": "outbox", "note": null}, {"outbox": {"count": 0}}]`.

Inspect writes with `flowcal scenario <file> --format json` under `.writes` and recorded messages under
`.runs[].outbox`. A search term Flowcal's fixture store does not know is a warning on the run, not a silent result.

### Two stores, one table

```text
$ flowcal compare examples/order-tagger/scenario.json --store fixture --store lsf:http://127.0.0.1:9292
...
14 rows: 14 same, 0 differ (0 not covered, 0 lsf, 0 Flowcal, 0 unattributed); failed expectations: left 0, right 0
```

The same scenario on Flowcal's fixture store and on lsf, step by step and record by record. Each difference is
attributed (Flowcal, lsf, or not covered); exit 1 if one is not. How to start the lsf it talks to: next section.

## Running on lsf

[local-storefront](https://github.com/0xtlt/local-storefront) (lsf) runs a Shopify store's Admin API on your machine.
Install its release binary as its README says. Flowcal is not a Shopify app, but lsf serves an app folder, so give it
a small one, and an empty data folder:

```bash
mkdir -p lsf-app lsf-data
cat > lsf-app/shopify.app.toml <<'EOF'
client_id = "flowcal-local"
name = "flowcal"
application_url = "http://127.0.0.1:9"
[access_scopes]
scopes = "write_customers,write_orders,write_products,write_draft_orders,write_inventory,write_fulfillments,write_companies,write_merchant_managed_fulfillment_orders,write_order_edits,read_locations,read_content,write_discounts,read_assigned_fulfillment_orders,write_metaobjects,write_metaobject_definitions,read_reports,write_publications"
EOF
echo '{ "shop": { "name": "Flowcal", "currency": "EUR" } }' > lsf-data/store.json

lsf serve --app lsf-app --data lsf-data --only admin --port 9292 &
until curl -sf http://127.0.0.1:9292/__lsf/status >/dev/null; do sleep 0.2; done
flowcal compare examples/order-tagger/scenario.json --store fixture --store lsf:http://127.0.0.1:9292
kill %1
```

- `scenario`, `check` and `compare` seed lsf from the scenario's `store` (each record created through the Admin API,
  at its `createdAt`); lsf gives its own ids and Flowcal answers with the scenario's.
- The shop itself is lsf's: name it in `lsf-data/store.json` as the scenario's `shop.name`, or `compare` reports the
  shop's name as an unattributed difference.
- `run --records` writes the records into lsf first, and lsf computes what it computes (an order's
  `currentSubtotalLineItemsQuantity` comes from its line items), so a fixture file's hand-written totals can give a
  different run on lsf.
- lsf is seeded with one variant per product, the one it makes by itself: `examples/low-stock/` (three variants of
  one product) runs on the fixture store only, and on lsf stops at exit 2, naming the second variant.
- From a clone of this repository, `LSF=/path/to/lsf node scripts/with-lsf.mjs <command>` does all of the above for
  one command, `{lsf}` in it standing for the URL; `LSF=/path/to/lsf node scripts/lsf-kit.mjs` plays the kit (it runs
  `target/release/flowcal`: `cargo build --release` first).

## What it runs

`flowcal tasks` lists the catalogue: 205 triggers and actions of Shopify's and Flow's connectors, 204 with a handler
and For each run by the engine; `flowcal tasks --uncovered` prints none. A handler is not a pass on every store:
where the fixture store does not model a write, the step fails `not covered` and runs on lsf.

- **The engine:** conditions in the Admin API's readable form, as `flowcal export` prints them
  (`((order.totalPriceSet.shopMoney.amount > 150.0) && (order.customer.numberOfOrders > 1))`): `&&`, `||`, `==` `!=`
  `>` `<` `>=` `<=`, `include?` `start_with?` `end_with?` `in?` and their `not_` forms, `nil?` `not_nil?`
  `empty_or_nil?` `not_empty_and_not_nil?`, and the list quantifiers `any?` `all?` `none?`; strings compare
  ignoring case. Flow Liquid (filters, dates, digests, Ruby
  `strftime`), Run code (QuickJS, a fresh runtime per step, Flow's limits), For each, Wait, Fail, Get run data, the
  snapshot rule (every workflow on one event reads the resource as it was at the trigger).
- **The actions:** tags, metafields, notes, orders, fulfillment orders, products, customers, B2B, segments, Get data
  on 24 roots, Get analytics data (ShopifyQL's `sales` table), the outbox (email, HTTP, Admin API requests).
- **The conformance kit:** 451 cases under `fixtures/conformance/`, played by `node scripts/conformance.mjs`
  against any implementation of the protocol (`flowcal conform`): 408 on the fixture store, the 43 others on lsf
  only. `node scripts/lsf-kit.mjs` plays 438 of them on lsf (the 13 others are fixture-only). Tested on lsf 0.4.0
  and 0.3.3, with the same result: 436 pass, 2 fail. The two still expect lsf 0.3.0's customers (a write moves
  `updatedAt`, an email keeps its case).
- **Unit tests:** `cargo test`.

Where each behaviour comes from (Shopify's reference, a run on a development store, or inferred) is written per task
in [`notes/fidelity/`](notes/fidelity/).

## Commands

| Command | What it does |
|---|---|
| `run <workflow>` | Runs one workflow on one event. `--mode test` stubs the writes. |
| `validate <workflow>` | Flow's save-time checks. Exit 1 on any error. |
| `scenario <file>` | Plays a timeline of mutations, triggers and clock moves. |
| `check <file>` | Summarizes runs, validation, failed expectations, loops, warnings and rejected app triggers. For each incomplete run, lists each failed step’s ID, task and error message. Exit 1 for an invalid workflow, failed expectation, incomplete run or stopped cascade loop. |
| `compare <file> --store a --store b` | Two stores, one table, each difference attributed. Add `--call-apps-twice` to allow live app calls on both stores. |
| `diff <run.json> <step-runs.json>` | A run's trace beside Flow's own step runs. |
| `export <workflow> [--flow]` | Prints the Admin API body that creates the workflow (`automationWorkflowCreate`); with `--flow`, a `.flow` only for an export it writes back byte for byte (its own checksum kept, never made). |
| `prompt <workflow>` | Writes a Sidekick prompt that builds the workflow. |
| `match <model> <export>` | Compares what Sidekick built with its model. |
| `tasks [--uncovered]` | The catalogue and how each task runs. |
| `conform` | One conformance request on stdin, one result on stdout. |
| `--version`, `--help` | The version, the usage. |

`validate`, `check`, `match`, `run`, `scenario`, `compare`, `diff`, `export`, `prompt` and `tasks`
accept `--format json`. For `export` this pretty-prints the API body. `conform` always returns JSON.
Exit 0 means success, 1 a finding and 2 that the command could not run.

Ordinary warnings and rejected app triggers alone leave `check` successful. Each rejection shows the handle
and reason (`rejectedTriggers[].handle` and `userErrors[].message` in JSON). For full step traces, use
`flowcal scenario <file> --format json` and read `.runs[].trace`.

## App actions

App actions normally succeed and record their rendered fields in the outbox. On `run`, `scenario`, `check` and `compare`,
`--app <dir>` loads Flow extensions. Add `--call-apps handle=http://127.0.0.1:3000` to send a real HTTP POST
for that action. A bare URL selects all actions. Flowcal signs calls with `FLOWCAL_APP_SECRET` and records
the call in the outbox. The response can fail the step.

A scenario can set `"app": "./my-app"` relative to its file and `"callApps": {"handle": "http://127.0.0.1:3000"}`.
In production mode (the default), **`compare` records app actions in the outbox** and prints one note to
stderr if you configure calls with `callApps` or `--call-apps`. Add `--call-apps-twice` to allow live calls.
Both stores play the scenario, so the same action can reach your app twice.

With `run --mode test` or `"mode": "test"` in a scenario, Flowcal stubs app actions without sending them or
recording them in the outbox. `compare` prints no delivery note in test mode, even with `--call-apps-twice`.
In either mode, Flowcal validates configured calls and requires `FLOWCAL_APP_SECRET` except when comparing
without `--call-apps-twice`, where only the secret is optional.

## What it does not do

- Flowcal does not fetch records from Shopify. To run on a store's data, export what the workflow reads (Admin API queries) into a
  fixture file or an lsf data folder, and compare a run with Flow's own (`flowcal diff`).
- Flow Liquid outside what is written in the crate fails `not covered`, as does a write the chosen store cannot model.

## Install

As a single binary, from the [releases](https://github.com/TeamDijon/flowcal/releases), for macOS, Linux and Windows on x64
and ARM64:

```bash
curl -fsSL https://github.com/TeamDijon/flowcal/releases/latest/download/flowcal-x86_64-unknown-linux-musl.tar.gz | sudo tar -xz -C /usr/local/bin flowcal
```

Without `sudo`, extract it into a folder on your `PATH` instead (`tar -xz -C ~/.local/bin flowcal`). Each release
carries a `SHA256SUMS` file beside the archives. An npm package (`npx flowcal`) may follow later.

From source, with Rust 1.87 or later and a C compiler (QuickJS is built from its sources):

```bash
cargo install --git https://github.com/TeamDijon/flowcal flowcal --locked
```

## License

MIT. Shopify and Shopify Flow are trademarks of Shopify Inc.; Flowcal is not affiliated with or endorsed by Shopify.
