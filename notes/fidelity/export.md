# Fidelity: the `.flow` file (`flowcal export`, `crates/flowcal/src/export.rs`)

A `.flow` file is what a merchant exports from Flow's editor: `<64-hex checksum>:<JSON body>`.

| Row | Flowcal | Source |
|---|---|---|
| Loading an export | As is: the checksum is stripped (never checked or forged), and the body is read like the API's configuration. The condition tree is converted to the readable form | [V fbe-B.flow, a development store 11-08]; kit parse.json |
| The body's shape | `{ __metadata: { version: 0.1 }, root: { steps, links, patched_fields, variables, note, vertical_layout_enabled, workflow_name } }`. Each step is `{ step_id, step_position, config_field_values, task_id, task_version, task_type, description, note, name }` | [V fbe-B.flow] |
| `flowcal export <workflow>` | Writes the body in that shape and key order, from an export, an API node or a bare configuration. A key the source lacks takes the export's empty value; a step without a position is placed in a row, 180 apart. This body is what `automationWorkflowCreate(configuration:)` takes | the shape [V]; the positions [I] |
| `flowcal export <workflow> --flow` | Gives back the merchant's own `.flow`, checksum kept, only when Flowcal writes its body byte for byte (fbe-B does). Any other input is refused, with why | [V fbe-B round trip] |
| Flow's import checks the checksum | The store's `automationFlowFileParse` accepts fbe-B as exported. It refuses the same body under a zeroed checksum, or with none: "flowFileContent must contain a valid exported .flow file." | [V a development store, 2026-11-23, read only] |
| A new `.flow` that Flow's import accepts | Not written. It needs a checksum Flow accepts, and Flowcal never makes or forges one (Shopify's API terms; README) | the operator's to decide |
| A postfix test in the tree (`empty_or_nil?`, `not_empty_and_not_nil?`...) | The export carries an empty right side (`rhs` LiteralValue `""`); the readable form drops it: `(productVariant.barcode empty_or_nil?)`. Until 2026-11-24 Flowcal wrote `(x empty_or_nil? '')` and its own validate refused the flow | [V three real exports on GitHub, read 2026-11-24, fresh-gecko-tfcn: LeftFootSoftware/Help-GS1-Assistant, mcjohnffs/kori-collectibles-test, Tossko/Clevercel, pinned in `fixtures/sidekick/evals/evals.json`]; condition.rs tests |
| A metafield variable's `arguments` | JSON text in an export (`"{\"key\":\"gold_embellished\",\"namespace\":\"custom\"}"`), an object in the API's answer; both read. Until 2026-11-24 an export's variable loaded with an empty namespace and key | [V henrik/thepugautomatic.com-eleventy's real export, read 2026-11-24]; sidekick.rs test |
| Sidekick instead of a `.flow` | `flowcal prompt` writes a prompt for Sidekick from a validated model; `flowcal match` checks Sidekick's export against it (steps paired by walking from the trigger; a value only written differently is `equivalent`). No checksum is made | the evals: `fixtures/sidekick/evals/README.md` [stand-in, not Sidekick]; Sidekick itself [I] until the captain's first paste |

The coordinator asked for an export that Flow's import accepts, field order aside. Given the check above, that is
possible only for an unchanged export. Making a checksum for a changed or new workflow is the operator's ruling to give.
Meanwhile the body goes in through the API (`automationWorkflowCreate`), as wave 2's drafts did.

