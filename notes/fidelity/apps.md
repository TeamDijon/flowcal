# Fidelity: the app connector (`crates/flowcal/src/tasks/apps.rs`)

A merchant's Flow often has an app step (Klaviyo, Slack, Google Sheets, a merchant's own app). Flowcal installs no app
and calls none, except an app of your own whose actions `--call-apps` names (below). It runs an app's task from the store's description of it:
- `crates/flowcal/catalog/app-tasks.json` is read by `node oracle/app-tasks.mjs` through `automationTask(id: "...?version=…")`, read only.
- An app need not be installed for the store to describe its task.
- It holds the 741 app tasks Flow's templates use. The 58 others the store no longer has at any version (listed as `gone`).

| Row | Flowcal | Source |
|---|---|---|
| An app action | Recorded. Each config field is rendered (Liquid, a `default_value` path). The run's `outbox` gets `{ kind: "app", app, task, taskId, fields, note: "recorded, app not called" }`, and the step logs "recorded, app not called". Nothing is sent. In a test run it is stubbed like the store's writes. A field meant as JSON (its id names properties or json, or its template starts as a JSON object or list) that renders to invalid JSON: still recorded, the outbox entry gets `invalidJson: true` and `invalidJsonFields`, `check` prints a WARNING line; the step SUCCEEDED (Klaviyo discards an invalid properties field [doc https://help.klaviyo.com/hc/en-us/articles/360014410811]; Flow does not check it [V stress 11-23, l8]; stress-engine.json `stress-app-invalid-json-field-flagged`) | the schema [V app-tasks.json]; the behaviour is Flowcal's [I] |
| An app action's answer | The scenario's answer: the event's `apps`, by task id or label. Without one, each return field is null. The app's return types are named by the catalogue but not described, so a field inside them is the scenario's to give | [I] |
| The name of an app action's answer | Its label in Flow's camel case (`Validate VAT number in VIES` → `validateVatNumberInVies`), and `result_<step id>` (with `-` as `_`) for newer steps | [V the templates' references] |
| A renamed step (any task) | Read under its name in Flow's camel case too (`Check day` → `checkDay`) | [V 77 renamed steps in the templates, 5 read by name]; the rule [I] |
| Flow's camel case | A character other than a letter, a digit or `_` becomes `_` in place. A run of capitals keeps only its first (`VAT` → `Vat`, `productID` → `productId`). The first word loses its first capital; each later word gains one. 2,039 of the 2,045 names the templates read from app tasks resolve. Not matched: `JSON to CSV` (read `jSONToCsv`), `SFTP Export`, `TikTok` | [V the templates]; the rule [I] |
| An app trigger | Fed from its event in the env shape of its return fields (lower camel). An Admin resource given by id (`customerId`, or a gid text) is loaded from the store with the fields the workflow reads. Other values are taken as given | the return fields [V]; the feeding [I] |
| Validate on an app step | Its config fields are checked against the store's description (a field it no longer lists gives the store's structural error), and its trigger's roots are known. Paths under an app trigger's types are not judged: an app's `InventoryLevel` has `oldAvailable` | [V app-tasks.json]; [I] |

## An app's own extensions (`--app`, `--call-apps`, `flowTriggerReceive`; `crates/flowcal/src/tasks/appext.rs`)

Built from Shopify's docs, read 2026-12-10, before the app it was built for had its extensions; none of it
is checked against Flow yet. The check, once the extension is deployed on a development store: the task id a step gets, the
body and headers the runtime URL receives, the step's status per answer, the trigger's env names.

Docs: [A] shopify.dev/docs/apps/build/flow/actions/create; [E] …/flow/actions/endpoints; [T]
…/flow/triggers/reference; [R] …/docs/api/admin-graphql/latest/mutations/flowTriggerReceive; [C]
…/flow/configure-complex-data-types; [W] …/docs/apps/build/webhooks/verify-deliveries.

| Row | Flowcal | Source |
|---|---|---|
| The extension's file | `[[extensions]]` `name`, `type`, `handle`, `runtime_url`, `return_type_ref`, `config_page_url`, `uid`; `settings.fields` (`type`, `key`, `name`, `required`), at the top level or under the extension | the keys [doc A, C, T]; the `uid` key and the reading [I] |
| A step names the extension | by its `handle`, its `uid`, or `<app name>::<handle>` (lsf's form, `a development store-extensions::erp-import`) | [I]: the task id Flow gives a custom app's step is not documented; to read on a development store |
| Before a deploy | the TOML is the task's description (its fields, its trigger's return fields), so the app's workflows run; without `--app` the step is `not covered: task <id>` as any unknown task | Flowcal's |
| After a deploy | the store's description (`catalog/app-tasks.json`, from `oracle/app-tasks.mjs`) is the reference: a field set or return field set the TOML gives differently is a warning | Flowcal's; the deployed task not yet read |
| A trigger field key with `_` or digits (`products_written`) | read as given, in the env under the same name; a warning quotes the docs | "Should only contain alphabetic values or spaces" [doc T]; whether a deploy refuses it, and the name Flow gives it [I] |
| A trigger's `number_integer` field | return type `Int` (`number_decimal`: `Float`) | [I] |
| An action's fields | a `<x>_reference` field is the step's `<x>_id` (its value the resource's gid, from `<x>.id` when blank); another field its `key` | `customer_id` as a gid at runtime [doc E]; the catalogue's app actions name reference fields `customer_id`, `order_id`, `product_id` [V app-tasks.json]; the blank default [I] |
| The request | `POST`, JSON body `{ shop_id, shopify_domain, action_run_id, action_definition_id, handle, step_reference (with a configuration page only), properties }`; a number field sent as a number, a boolean as a boolean | the shape [doc E: its example]; `shop_id` an integer [doc E's field list; its example shows a string]; `action_definition_id` deprecated, sent with the extension's name as the example shows [doc E]; the typing of booleans [I]; other headers Flow may send [I] |
| The signature | `X-Shopify-Hmac-Sha256`: base64 HMAC-SHA256 of the raw body under the app's client secret | the header and the client secret [doc E]; "works the same as webhooks", whose signature is base64 HMAC of the raw body [doc W] |
| 200 | the step SUCCEEDED; with a `return_type_ref`, the answer's `return_value` is the output (read under the step's label in camel case, as other app actions) | [doc E, C]; the output's name [V the templates' app actions], for an extension [I] |
| 200 without `return_value`, or an answer of 50 KB or more | FAILED, `notCovered`: Flow fails the step transiently and resends | [doc C: "transiently fails", 24 hours; the 36 hours of [E] for other resends] |
| 202 | FAILED, `notCovered`: Flow resends for up to 36 hours until a 200 | [doc E] |
| 429 | FAILED, `notCovered`: Flow resends after `Retry-After` (5 to 3600 s) or at increasing intervals | [doc E] |
| 5XX | FAILED, `notCovered`: Flow resends for up to 36 hours | [doc E] |
| Another 4XX, or any other code (201, 3XX) | FAILED, not resent; the error is the answer's `message`, else its body | [doc E: "Merchants see the raw response body", a `message` key for a friendlier one]; the error's text in the step run [I] |
| No status within 10 s | FAILED, `notCovered`: Flow closes the connection and resends later | [doc E] |
| The app unreachable | FAILED, `notCovered` | [I] |
| What Flow does after its resends fail | not modelled: one attempt | [I] |
| A test run | the action is stubbed, never called | [I], as the recorded app actions |
| `https://` runtime URLs | refused: Flowcal has no TLS (no new crate); point it at the app's local `http://` server | Flowcal's |
| A trigger's payload | `flowTriggerReceive(handle, payload)`: a reference field by `<x>_id` (a number: the resource's legacy id) loads the resource; another field by its key, in the env under its lower-camel name (`Bid status` → `bidStatus`) | the payload keys and numbers [doc T, R]; the env name [I: the catalogue's app triggers name their returns so, V for those] |
| A payload of 50,000 bytes or more | no run; userError `Properties size exceeds the limit of 50000 bytes.` | [doc T]; its `field` [I] |
| An unknown handle | no run; a userError naming the handle | Flowcal's message [I] |
| The app's own call to `flowTriggerReceive` | not intercepted: the scenario entry plays it | Flowcal's |

The template corpus (`scripts/templates.mjs`, `fixtures/conformance/templates-apps.json`): of the 1,035 templates with an
app's step, **881 validate and run** with their app steps recorded:
- 90 use an app task the store no longer has;
- 64 are named by class in `fixtures/templates/named.json` (`patterns`):
  - an app's answer shape (its fields are the app's);
  - a field the app no longer lists;
  - Run code's `Date` (wave 6's);
  - a sample order not on hold for a hold release, and a few templates' own metafields and placeholders.

Closed since wave 4e (Flowcal's, not the apps'):
- the camel-case misses: Flow's rule turns any character that is not a letter, digit or `_` into `_` and drops
  parentheses; an app action is read under the fitted name and, when the template reads one, the name with its first
  word's capitals kept (`jSONToCsv`) or its later words lowered (`getTiktokAdContextForProduct`) [I: the names the
  templates read];
- a condition value left blank for the merchant: a required field's answer (`CONFIG_FIELD_VALIDATION_ERROR` "This field is required" on `condition`, wave 6's wording)
  rather than a parse error [I: the editor's text]; the harness fills it with `fill.condition_value`;
- the mutations the fixture store lacked: `fulfillmentOrderReleaseHold`, `fulfillmentCreate`, `urlRedirectCreate`,
  `customerSet` (store.rs) [doc; I: lines and quantities not modelled].

The harness feeds each app trigger a sample per return field (an Admin resource by id on the sample shop), and each app
action a sample answer. A blank required field of an app is filled with `fill["*"]`.
