# Contributing to Flowcal

How Flowcal is built and how far to trust it: the dependencies, the conformance kit, the parity sources, the
coverage tables, the store seam, the oracle and the project's status. Using Flowcal is in the
[README](README.md); this page is for changing it, and for judging a run.

The oracle is the maintainers' Shopify development store (named a development store in the notes), where Flowcal's runs are
compared with real Flow's; outside contributors cannot reach it, and nothing in the tool or its tests needs it. lsf is a local stand-in for a Shopify
store's Admin API (README, [Running on lsf](README.md#running-on-lsf)).

## Checks

```
npm test        # the task catalogue's check, cargo test, the release build, a generated fixture, the conformance kit
```

`npm test` runs, in order: `node scripts/catalog.mjs --check` (the embedded task catalogue is what
`fixtures/live/tasks.json` gives), `cargo test --release --locked` (the unit tests and the command line's contract,
`crates/flowcal/tests/cli.rs`), `cargo build --release --locked`,
and `node scripts/conformance.mjs` (the kit on the binary, fixture-store cases; it ends `conformance: <n> pass, 0 fail`).

## Building blocks

Dependencies, pinned in `Cargo.lock`: `serde_json` with `preserve_order` (keys in insertion order, as in JavaScript);
`regex` (a metafield definition's regex, Get data's field scan, the Run code SDL); `rquickjs` 0.14.0 (Run code, on the
quickjs-ng 0.16.2 engine it bundles, built from its C sources). Flow Liquid and its digests are written in the crate.

**The Sidekick prompt** (`flowcal prompt`, `crates/flowcal/src/sidekick.rs`): how it was evaluated and shortened,
round by round (`--variant v0` to `v4`): [`fixtures/sidekick/evals/README.md`](fixtures/sidekick/evals/README.md).

**The conformance kit**: cases as JSON under [`fixtures/conformance/`](fixtures/conformance/README.md),
played by `node scripts/conformance.mjs [--only tag] [--skip tag] [-- <command>]` against any implementation of the
protocol (`flowcal conform`). The default command is the binary. The kit judges against the store's own traces: the
oracle days' five runs, two of them production, end state included. Its counts, dated: [Where Flowcal
stands](#where-flowcal-stands).

## What it runs

`flowcal tasks` lists the catalogue (`crates/flowcal/catalog/tasks.json`, 205 tasks read from a development store's
`automationTasks` on 2026-11-22): 204 have a handler, For each is the engine's, none is uncovered. A handler is not a
pass on every store: where the fixture store does not model a write, the step fails `not covered` there and runs on lsf
(kit tag `lsf-only`); where neither store can answer, it fails `not covered` on both. Never a silent pass.

**Parity sources**, in the order a row takes them: **[V]** seen on a development store (the oracle days, the probes, the
catalogue read) or on lsf where the row is lsf's; **[doc]** Shopify's Flow or Admin reference; **[mem]** an id from a
model's memory, not in the store's (filtered) catalogue read, until a refresh lists it; **[I]** inferred. Each family's
rows, task by task, are in `notes/fidelity/<family>.md`.

### The engine

| Part | Covered | Parity source |
|---|---|---|
| Configuration | API JSON (`automationWorkflows`, `automationFlowFileParse`), `.flow` with the checksum stripped (never forged), its condition tree converted to the readable form; save-time validation (`flowcal validate`) | [V] live fixtures 11-08, the oracle day |
| Conditions | `any?`/`all?`/`none?` (nested), `== != > < >= <=`, `include?`/`not_include?`, `start_with?`/`end_with?` (and `not_`), `in?`/`not_in?`, `empty`, `&&`/`\|\|`; case-insensitive strings; empty lists; read on the trigger snapshot | [V] oracle day (holdout); Flow help |
| The snapshot rule | every workflow on one event reads the resource as it was at the trigger, never what another workflow wrote on the same event (two overlapping order-created flows) | [V] fbe-A/fbe-B, a development store 11-08 |
| Flow Liquid | output tags, `assign`, `if`/`elsif`/`else`/`unless`, `case`, `for` (`limit`, `offset`, `reversed`), `capture`, `raw`; filters: Shopify Liquid's standard set (size, floor, round, map, where, truncate, url_encode, ...), `date_minus`/`date_plus` (units, seconds, ISO durations), `date_in_timezone`, digests, `split`; Ruby strftime; camelCase only; `.size`, `[0]` and a list output are errors (Flow refuses them); the rest fails `not covered` (notes/fidelity/not-covered.md) | [V] holdout (filters); [doc] Flow help, variables; shopify.github.io/liquid; `split` [I] |
| Run code | QuickJS, a fresh runtime per step; `{message, return_value}`; 5 s, size caps, `Date` defined but its calls refused, `Math.random` refused, no timers/imports/network; SDL-checked output | [V] oracle day; [doc] Flow help, run code; memory and stack caps [I] |
| For each, Wait, Fail, Get run data | For each ≤ 1,000 items, ports `loop_body`/`after`; Wait suspends and the scenario resumes it; Fail ends the run FAILED | [V] For each (oracle 5); the rest [doc], rows in `control.md` |
| Modes | production (the branch not taken is absent; a write's output null, kept as `result`); test (writes stubbed, the branch not taken NOT_RUN, rendered) | [V] oracle 5 |
| Trace and diff | per step and `iterationTrail`: status, input, output, logs, conditionalOutput; `flowcal diff` pairs it with the store's `stepRuns`; `flowcal compare` pairs two stores' traces | [V] AutomationStepRun |

### Tasks by family

| Family (handlers) | Tasks: the catalogue's ids | Fixture store | lsf | Parity source | Rows |
|---|---|---|---|---|---|
| Core (`core.rs`) | triggers `order_created`, `scheduled_time`; Condition, Log output (`print`), Run code | runs | runs | [V] oracle day, fbe 11-08, a probe | `orders.md` (order_created), `control.md` (Run code, conditions), `oracle/day-2026-11-22.md` |
| Customers (`triggers/customers.rs`) | trigger `customer_created` | runs | runs | [V] catalogue; env loaded with the fields read [I] | `customers.md` |
| Tags (`tags.rs`) | add/remove tags on order, customer, product, draft order (8) | runs | runs | [V] oracle 5 (tagsAdd), the rest [doc] | `tags-metafields.md` |
| Metafields (`metafields.rs`) | update/remove metafield on customer, order, product, variant, collection, company, company location, draft order, shop; `create_metafield_definition` (19) | runs (definition regex, type and value checks) | runs | [V] oracle 5 (customer metafield); userErrors [V lsf]; the rest [doc] | `tags-metafields.md` |
| Notes (`notes.rs`) | `update_order_note`, `update_customer_note`, `update_company_note` | runs | runs | [doc] | `tags-metafields.md` |
| Orders (`orders.rs`, `triggers/orders.rs`) | 14 order and fulfillment triggers (order paid, cancelled, fulfilled, deleted, refund created, transactions, fulfillment and fulfillment order events); cancel, archive, unarchive, mark paid, add line item, send invoice (recorded, never sent) | the writes: not covered | runs | [V] catalogue ids; behaviour [doc]; ON_HOLD end state [V lsf] | `orders.md` |
| Fulfillment (`fulfillment.rs`) | `hold_fulfillment`, `fulfillment_order_move` | hold runs, move not covered | runs | [doc] FulfillmentOrderHold; lsf end state ON_HOLD | `orders.md` |
| Resources (`triggers/resources.rs`, `products.rs`, `fetch.rs`) | resource triggers (customer tags added and removed, product status updated, inventory quantity changed, metaobject created; order and product tags added are no Flow task, so `not covered`); `update_product_status`, `add_product_to_collection`, `delete_customer`; Get data on 24 roots (`fetch::customers` ... `fetch::subscription_contracts`) | Get data and simple writes run; the rest not covered | runs (`add_product_to_collection` is a generic productUpdate with `collectionsToJoin` [V]) | [V] catalogue; behaviour [doc] | `resources.md` |
| Outbox (`outbox.rs`) | Send internal email, Send HTTP request (the scenario's answer), Send Admin API request [mem ids] | recorded, never sent | recorded, never sent | [doc] Flow help; ids [mem] | `control.md` |
| Batches (`batches.rs`) | `find_or_create_fulfillment_order_batch` | Flowcal's own model (no public Admin mutation) | the same model | [I] | `batches.md` |

**The long tail**: the newest handlers, parity weakest; read each row before trusting a run.

| Family (handlers) | Tasks: the catalogue's ids | Fixture store | lsf | Parity source | Rows |
|---|---|---|---|---|---|
| B2B (`companies.rs`) | `add_catalog_to_company_location`, `update_company_location_checkout_to_draft`, `update_company_location_editable_shipping_address`, `update_company_location_payment_terms`; triggers company, company location, company contact created | not covered (writes) | runs | [doc] | `resources.md` |
| Segments (`segments.rs`) | `look_up_customer_segment_membership` | the evaluator's subset of the segment query language; beyond it not covered | runs where lsf's seed writes the fields | [doc]; lsf [V] | `segments.md` |
| Analytics (`analytics.rs`) | `execute_shopifyql` (Get analytics data) | the `sales` table subset | the `sales` table (lsf answers no other: not covered) | [V lsf 0.3.0 probe]; [doc] | `analytics.md` |
| Discounts, disputes, payments, metaobjects, gift cards, articles and pages, cash tracking, subscriptions, selling plans, markets, abandoned checkouts | triggers `automatic_discount_created`, `discount_code_created`, `dispute_created`, `payment_schedule_due`, `customer_payment_method_create`, `metaobject_created` [mem]; Get data `fetch::discounts`, `gift_cards`, `articles`, `pages`, `metaobject(s)`, `cash_tracking_sessions`, `subscription_contracts`, `subscription_billing_attempts`, `selling_plan_groups`, `markets`, `abandoned_checkouts`, `catalogs` | Get data on the fixture's records; triggers fired by id | runs where lsf's schema answers; `automatic_discount_created` by id is not covered (`resources.md`) | [V] catalogue; [doc] | `resources.md` |

**Adding a task**: [`notes/recipe-add-task.md`](notes/recipe-add-task.md). Tasks live in `crates/flowcal/src/tasks/`, one
file per family, each registering its handlers (`Handler`, the declarative `write`, `Trigger` entries); the engine
and the Store trait never name a task. Fidelity rows per family: `notes/fidelity/`.

## The seam with lsf

The store sits behind the `Store` trait in `crates/flowcal/src/store.rs`: `find`, the clock, `search`, the Admin
writes, `orderCreate`, `snapshot`, and two generic calls: `mutate(name, vars)` (any Admin mutation) and
`query(gql, vars)`. LsfStore forwards both (a mutation's document built from lsf's introspection, ids mapped both
ways), so on lsf a new action needs no store code; FixtureStore models a resource by GID (tags, metafields, note,
status; customerCreate, orderCreate) and answers not covered for the rest. The engine, the tasks and the scenario
timeline see the store only through it. Two implementations: `FixtureStore`, a fixture folder in two semantics, and
`LsfStore` (`crates/flowcal/src/lsf.rs`), a running lsf through its Admin GraphQL API and its control API.

- The semantics are lsf's, named by its pin: a run on lsf reports `"semantics": "lsf-0.3.0"`. `--store fixture:<s>`
  picks the fixture store's own two instead (`store`: a development store as seen; `lsf-rc9`: lsf 0.3.0-rc.9 as seen).
- The kit on lsf: its count is in [Where Flowcal stands](#where-flowcal-stands). The cases that fail there are tagged
  `lsf-differs`, each one of lsf's own behaviours (a metafield write leaves `updatedAt` as it was; a case-only email
  change is stored), listed in [`notes/lsf-issues.md`](notes/lsf-issues.md). None is Flowcal's.
- The HTTP client is the standard library's (`crates/flowcal/src/http.rs`): no new crate.

A unit test runs the engine on a third store behind the trait.

## The oracle and what is still [I]

- Run on 2026-11-22, test and production: [`oracle/day-2026-11-22.md`](oracle/day-2026-11-22.md).
- The runbook: [`oracle/README.md`](oracle/README.md).
- What Flowcal still assumes, each row with the line that settles it on the next oracle day:
  [`oracle/open-rows.md`](oracle/open-rows.md).

## Status and history

### Where Flowcal stands

On 2026-11-23, after the stress test of that day. Each number is the output of the command beside it.

| What | Number | Command |
|---|---|---|
| Flow's task catalogue (the store's Shopify and Flow tasks, read 2026-11-22) | 205 tasks: 204 with a handler, 1 run by the engine (For each), 0 uncovered | `flowcal tasks --uncovered` |
| Flow's template library (1,215 pinned), Shopify and Flow tasks only | 160 of 180 validate and run (20 named). Fewer than before the stress test (169): a Get data query Flowcal cannot answer now fails `not covered` where it returned every record, and validate refuses what the store's save refuses (a step named by hand, `pluralize`). "Runs" mostly means the trigger fired: an effect action executes in 63 of the 180 on the sample shop (`notes/stress/issues.md`, the harness section) | `node scripts/templates.mjs` |
| The same library, templates with an app's step | 875 of 1,035 validate and run (70 named; 90 use an app task the store no longer has) | `node scripts/templates.mjs` |
| Fidelity rows (`notes/fidelity/*.md`) | 398 rows: 235 store-verified [V] (a run, a save or a probe; `[V lsf]` rows counted in), 97 on [doc], 38 on [I] alone, 28 untagged (site lists); 199 carry an [I] part | `node scripts/fidelity-count.mjs` |
| The conformance kit, fixture store | 2,860 pass, 0 fail (58 lsf-only not run) | `npm test` (or `node scripts/conformance.mjs`) |
| The conformance kit, lsf 0.3.0 | 1,747 pass, 6 fail: the 6 tagged `lsf-differs` (the templates and the other `fixture-only` cases are not run on lsf) | `node scripts/lsf-kit.mjs` |
| The stress test of 2026-11-23 (eight lanes, 229 cases, 62 drafts and their test runs on a development store) | 75 faults found (23 high, 26 medium, 26 low), each with its repro and Flow's evidence. After the fixes (three rounds): 48 fixed, 2 made loud, 7 partly, 18 open (every high one fixed) | [`notes/stress/issues.md`](notes/stress/issues.md), Flow's behaviours in [`notes/stress/knowledge.md`](notes/stress/knowledge.md) |

How far to trust a run: a row tagged [V] was seen on a development store (the oracle days); [doc] follows
Shopify's reference and has not been seen; [I] is Flowcal's guess. Read the task's row before trusting its step.
What Flowcal does not model fails its step `not covered: <what>`, never a silent pass.

Known limits:
- **Token-bound rows.** The oracle's sign-in cannot read fulfillment orders, returns, transfers, subscriptions,
  locations or draft orders, and `orderCreate` refuses it (offline tokens only), so those families' behaviour is
  [doc] or [I], never [V] (`oracle/README.md`).
- **Store-lacks rows.** Five rows were read only on a resource the store lacks ("Missing resource for <name>", the
  trigger step fails): that failure is [V], the trigger's success path [doc] or [I].
- **The checksum.** A `.flow` export loads as is (the checksum stripped); `flowcal export --flow` gives back only an
  unchanged export. Flowcal never makes or forges a checksum, so a changed workflow goes in through the API, or
  through Sidekick from Flowcal's prompt, checked on its way back (`flowcal prompt`, `flowcal match`: the README's
  [Sidekick builds, Flowcal checks](README.md#sidekick-builds-flowcal-checks)) (`notes/fidelity/export.md`). The checksum is keyed with a server-held secret, not computable
  (`notes/flow-checksum.md`, flowcal#33).
- **Apps recorded, not called.** An app's action is recorded with its inputs; an app trigger is fed from its event.
  No app is ever called (`notes/fidelity/apps.md`).
- **Emails and HTTP recorded, not sent.** Send internal email, Send HTTP request and Send Admin API request go to the
  run's `outbox`; an HTTP answer comes from the scenario (`notes/fidelity/control.md`, `failure.md`).
- **lsf's own differences.** Six kit cases differ on lsf by lsf's behaviour (`notes/lsf-issues.md`).

Name: "Flowcal", "for Shopify Flow" at most (Shopify's API terms §5). Where it is going:
[`notes/2026-11-22-direction.md`](notes/2026-11-22-direction.md). In short:
- (a) an agent validates a Flow change locally in Flowcal, then against real Flow on a development store (the oracle);
- (b) Flowcal follows lsf's pattern: a Rust binary, checked row by row against Shopify, reused for admin work.

History:
- built 2026-11-21 in the maintainers' notes repository (private) from a feasibility study;
- moved here with its history on 2026-11-22, and checked against the store the same day;
- ported from Node to Rust the same week (steps R0 to R4 of the direction note; the Node version is in git history);
- lsf as a store (`LsfStore`, step R5); next, step R6: reuse for admin work.
