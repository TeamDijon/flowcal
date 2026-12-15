# Recipe: add a Flow task to Flowcal

One task is four things, each in its family's own files, so several agents can add tasks at once without touching
the same lines. The engine (`engine.rs`), the scenario timeline (`scenario.rs`) and the Store trait (`store.rs`) are
not edited to add a task. The worked example is customer_created: commit "customer_created (a sample flow) through the
registry alone", 44 lines in 5 files.

## 0. Before you start

- Work in a worktree from `main`. Build with `CARGO_HOME` in your scratchpad if `~/.cargo` is read-only (the
  sandbox): `export CARGO_HOME=$TMPDIR/cargo`; crates come from index.crates.io and static.crates.io.
- Read `crates/flowcal/src/tasks/mod.rs` (the registry: `Handler`, `Write`/`write`, `F`, `Trigger`, `Out`, `Kind`),
  and one family file that looks like yours: `tasks/tags.rs` (writes), `tasks/triggers/customers.rs` (a trigger),
  `tasks/core.rs` (custom handlers: Log output, Run code, Get data).

## 1. The catalogue row

`crates/flowcal/catalog/tasks.json` lists every task the store offers (taskId, version, taskType, label, config
fields with `required`, output ports, return fields). It is generated, never hand-edited:

```
node scripts/catalog.mjs          # from fixtures/live/tasks.json (the store's automationTasks)
node scripts/catalog.mjs --check  # npm test runs this
```

- Your task is in it: nothing to do. Use its `taskId` and its config field ids exactly.
- It is not (an id known from memory or docs, not yet read on the store): register it with `r.add_mem(id, h)`
  instead of `r.add`, and mark the fidelity row [mem]. Its fields are not checked until a refresh of
  `fixtures/live/tasks.json` lists it (wave 2); the unit test then tells you to switch to `add`.

What the catalogue does for you, with no code: a step whose task has no handler fails `not covered: <label>`; before
a run, a field the task does not list or a blank required field refuses the run with one error (Flow's save does
the same [V day 2026-11-22]).

## 2. The handler: `crates/flowcal/src/tasks/<family>.rs`

A family file has one `pub fn register(r: &mut Registry)`, and the family is one line in the `families!` list in
`tasks/mod.rs` (keep it sorted). A task joins its family's file when one exists (every tag task goes in `tags.rs`,
every metafield task in `metafields.rs`); a new family is a new file plus its line. Triggers live under
`tasks/triggers/<resource>.rs`, registered with `#[path = "triggers/<resource>.rs"] triggers_<resource>,`.

Which Admin mutation and arguments a task uses: Shopify's Admin GraphQL reference for the API version
(`2026-10`), or lsf's schema (lsf answers introspection: `{ __type(name: "Mutation") { fields { name args { name } } } }`).
Argument names differ: `tagsAdd(id, tags)`, `productCreate(product)`, `customerCreate(input)`,
`draftOrderUpdate(id, input)`. `SEEDS` in `lsf.rs` lists the create mutations' arguments for the seeded types.

**A write** (most actions): declarative. The fields say how the step input is rendered (`F::Text` a Liquid text,
`F::List` a list of Liquid texts such as tags, `F::Json` a JSON text parsed as is such as `metafield`); the closure
turns the step input into the mutation's variables (its GraphQL arguments).

```rust
r.add("shopify::admin::remove_order_tags", write(&[F::Text("order_id"), F::List("tags")], "tagsRemove", |i| json!({ "id": i["order_id"], "tags": i["tags"] })));
```

The `F` list is the catalogue's config fields of the task, each with its kind; a task shaped like an existing one
(remove_* beside add_*) is that line with another task id and mutation.

The envelope is the oracle's: step input = the rendered fields; output null; the mutation and its answer are kept as
`mutation`/`result` on the trace entry; in a test run the write is stubbed (SUCCEEDED, input rendered, no call).
`userErrors` in the answer fail the step with `<mutation>: <messages>`.

**A trigger on a resource**: an entry. `env_key` is the environment key (the catalogue row's `returnFields`, the
name in lower camel: `{"name":"Product","type":"Product!"}` -> `product`), `gql_type` the Admin type, `caused_by` the mutations that fire it, `extra` event keys kept
beside the resource when an event carries it whole.

```rust
r.add("shopify::admin::customer_created", Trigger { env_key: "customer", gql_type: "Customer", caused_by: &["customerCreate"], extra: &["shop"] });
```

The env is loaded through `Store::query` with the fields the workflow reads (Liquid paths, conditions, For each
lists and their items, Run code's input query): `tasks/load.rs`. A list that is an Admin connection
(`lineItems(first:) { nodes }`) must be in `load::CONNECTIONS` to be read as a list; add yours there if missing.

**Anything else** (an action with an output, a control task): implement `Handler` (`kind`, `render` for a
side-effect-free rendering, `run`, `output_key` when later steps read its result). See `Print`, `RunCode` and
`GetData` in `tasks/core.rs`.

**The stores.** `Store::mutate(name, vars)` runs any mutation: on lsf (`--store lsf:<url>`) every mutation of
lsf's Admin schema works with no store code (LsfStore builds the document from introspection, maps ids both ways;
a `...Create` whose input names an `id` keeps that id across stores). The fixture store models tagsAdd, tagsRemove,
metafieldsSet, metafieldsDelete, customerCreate, orderCreate and `<type>Update` of `note`/`status` on Order,
Customer, Product, ProductVariant, DraftOrder, Collection, Company, CompanyLocation, Shop (data keys `products`,
`productVariants`, `draftOrders`, `collections`, `companies`, `companyLocations`, `shop`); any other mutation
answers `not covered ... on the fixture store`. A task whose mutation the fixture store does not model is fine:
its kit case is tagged `lsf-only`. `Store::query` answers root fields by id and, on the fixture store, the searched
connections of customers, orders and those data keys (`products(first:, query:, sortKey:, reverse:) { nodes }`:
Get data, `tasks/fetch.rs`); on a seeded lsf a root connection lists only the seeded or created customers and orders.

## 3. The kit case: `fixtures/conformance/<family>.json`

The format is `fixtures/conformance/README.md`. Put the family name in the file's `tags`. A scenario case drives a
trigger or an action end to end:

```json
{ "id": "customer-created-by-mutation", "about": "... [doc]/[V] and where the expectation comes from",
  "request": { "scenario": { "store": { "now": "2026-11-22T12:00:00Z" },
    "workflows": [{ "$file": "fixtures/workflows/customer-created-welcome.json" }],
    "timeline": [{ "at": "2026-11-22T12:01:00Z", "mutation": "customerCreate", "variables": { "input": { "id": "gid://shopify/Customer/101", "email": "new@b.c" } } }] } },
  "expect": { "equals": [{ "at": "runs/0/status", "value": "COMPLETED" }, { "at": "endState/customers/?id=gid:~1~1shopify~1Customer~1101/tags", "value": ["new@b.c", "welcome"] }] } }
```

- Timeline entries: `{ at, mutation, variables }` (runs it, fires every trigger whose `caused_by` names it, on the
  resource the answer names under the trigger's `env_key`), `{ at, trigger, id }` (fires one trigger directly),
  and the older `orderCreate`, `customerUpdate`, `metafieldsSet`, `schedule`, `expect`.
- A **workflow's own write** does not go through `caused_by`: the triggers a step's write fires in other workflows
  (the cascade) are a fixed list in `scenario.rs::events_of` (tag adds and removes, customerCreate with tags,
  productUpdate of a status) [V wave 2 prod]. A new action whose write should fire a trigger (consent → "Customer
  subscribed to email") does not, until a line is added there: the one place outside the task's files you may edit,
  with the store's source for the cascade in the comment. Without a source, leave it and say so in the row.
- A `run` case checks one step's input and output (`trace/?stepId=2/input`); a `store` case calls the store alone
  (an op is a mutation name with its variables, or `query` with `{ query, variables }`).
- Workflows: compact API JSON (one line) in `fixtures/workflows/`, every config field the catalogue requires. For a
  trigger on a resource with no modelled write, follow it with Log output (`shopify::flow::print`, field `message`,
  e.g. `{{ product.title }}`) and check `runs/0/trace/1/output`.
- `--only <tag>` filters on the cases' `tags` (the file's and the case's), not on file names: put the family name in
  the file's `tags`.
- Tags: `lsf-only` (the fixture store does not model the mutation: `npm test` leaves it out, lsf-kit runs it);
  `lsf-differs` (the store's behaviour where lsf differs: a row in domains `shopify/lsf-fidelity.md`).
- Give the resources GIDs (`gid://shopify/Customer/101`): lsf needs them to map ids.
- An expectation states what the store or Flow's docs say, never only what Flowcal produced.
- The end state: `{ customers, orders }`, plus `others` (every other resource, with `note` and `status`) when there
  is one. On lsf a resource is read through `FRAGMENTS` in `crates/flowcal/src/lsf.rs` (Customer, Order, Product,
  Collection, DraftOrder, Company today): a family whose end state reads another type adds one line there.
- Store data on lsf: customers and orders, and `products`, `collections`, `draftOrders`, `companies` (created
  through `SEEDS` in lsf.rs with their GIDs mapped; `registry.json`'s `store-other-resources` shows them). Another
  resource is one `SEEDS` line plus its case in `seed_input`; give a product its `status` (lsf defaults one).

## 4. The fidelity row: `notes/fidelity/<family>.md`

One table per family file, one row per task: what Flowcal does, its source, the kit cases. Sources: [V] seen on the
store (date, run or probe), [doc] Shopify's documentation (the page), [I] inferred, [mem] an id or shape from memory,
`not covered` (with what would cover it, e.g. "lsf only", "wave 2 probe").

```
| Task | Row | Source | Kit |
|---|---|---|---|
| customer_created (TRIGGER 0.1) | env `customer`, loaded with the fields read; caused by customerCreate; input null | return field `Customer!` [V tasks.json 2026-11-22]; input [I] | customers.json (fixture, lsf) |
```

## 5. The commands

```
npm test                                           # catalogue check, cargo test, the kit on the fixture store
node scripts/conformance.mjs --only <family> --verbose
node scripts/conformance.mjs --case <id> --verbose
node scripts/lsf-kit.mjs --only <family>           # the same cases on lsf (starts the desk's pin)
node scripts/lsf-kit.mjs                           # the whole kit on lsf: only the lsf-differs cases may fail
target/release/flowcal tasks --uncovered           # catalogue tasks with no handler (none since wave 4; a catalogue refresh may add some)
```

Time in a kit case or a scenario: `{ "at": ... }` alone advances the clock and resumes the Waits due by then;
`{ "at": ..., "tick": true }` advances it through the Scheduled time workflows' `recurrence` (iCal RRULEs,
`crates/flowcal/src/recurrence.rs`), one run per occurrence. A case that tests the fixture store's own evaluator at
its edge (a segment clause or ShopifyQL it answers `not covered`) is tagged `fixture-only`: lsf evaluates those itself.
The same tag holds a case that shows a step `not covered` on the fixture store when lsf runs it (an `lsf-only`
mutation's step). `lsf-kit.mjs` counts the `fixture-only` cases it skips in its "lsf-only not run" figure.

A worked workflow and scenario beyond the kit: `fixtures/workflows/<name>.json` and
`fixtures/workflows/<name>.scenario.json` (its `workflows` paths relative to the scenario). A scenario whose task
is lsf-only fails `flowcal check` on the fixture store by design: check it with
`node scripts/with-lsf.mjs target/release/flowcal check <scenario> --store lsf:{lsf}`.

A task registered with `add_mem` is not in `flowcal tasks` (the catalogue's list): the unit test
`every_handler_is_in_the_catalogue_with_its_kind` and the kit case are what show it runs. Its config field ids are
a guess: take them from Shopify's help page for the action when it names them, else the Admin mutation's argument
names in snake case, and say [mem] in the row. A task Flow does not offer at all is not added to Flowcal: a client
asking for it is told so, and the nearest Flow way (Send Admin API request, Run code, an app) is shown instead.

**App tasks.** An app's trigger or action that is in `crates/flowcal/catalog/app-tasks.json` (the template
library's apps) needs no code: `tasks/apps.rs` records the action with its inputs and feeds the trigger from its
event (`notes/fidelity/apps.md`). The file is read from the store by `oracle/app-tasks.mjs` (`automationTask`, under the
captain's sign-in). One not in it (a new app, a task the library never used): the right route is that script on
a development store (it reads by id, the app need not be installed, the tasks the template library names: a task outside the
library needs its id added to what the script reads); until then, a row added by hand (id, kind, config fields, return fields, from
the app's own description), marked [mem] in `apps.md` and in the PR, with a kit case; the connector then runs it as
the others. Any later run of `app-tasks.mjs` overwrites the hand row.

`fidelity-count.mjs` counts any `[V…]` as store-verified, `[V lsf …]` included: write lsf-only evidence as
`[V lsf]` and say in the row that a development store did not see it.

The copy of a worktree (`cp -a`) keeps a `.git` file that points at the original's gitdir: `git` in the copy writes
the original's index. Make a real worktree from `main` (outside the sandbox if `.git/worktrees` is read-only), or
`git init` the copy before using git in it.

Done for a task: its handler registered, its kit case passing on the fixture store (or tagged `lsf-only`) and on
lsf, its fidelity row with a source. Rebase on `main` before you push; a conflict in the `families!` list or in
`FRAGMENTS` is two added lines: keep both.

## The example diff (customer_created, outside the kit and the row)

```diff
--- a/crates/flowcal/src/tasks/mod.rs
+++ b/crates/flowcal/src/tasks/mod.rs
@@ families! {
     core,
     metafields,
     tags,
+    #[path = "triggers/customers.rs"] triggers_customers,
 }
--- /dev/null
+++ b/crates/flowcal/src/tasks/triggers/customers.rs
+//! Customer triggers. customer_created: env `customer` (the catalogue's return field Customer!), caused by
+//! customerCreate; its step input is not read on the store yet [I] (null, as order_created's).
+
+use crate::tasks::{Registry, Trigger};
+
+pub fn register(r: &mut Registry) {
+    r.add("shopify::admin::customer_created", Trigger { env_key: "customer", gql_type: "Customer", caused_by: &["customerCreate"], extra: &["shop"] });
+}
```

plus `fixtures/workflows/customer-created-welcome.json` (1 line), `fixtures/conformance/customers.json` (2 cases)
and `notes/fidelity/customers.md` (1 row).
