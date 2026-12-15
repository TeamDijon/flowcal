# Fidelity: Evaluate data (`crates/flowcal/src/tasks/ai.rs`)

Flow's AI action, announced in Flow's changelog of 2026-12-09. [doc] is its help page,
https://help.shopify.com/en/manual/shopify-flow/reference/actions/evaluate-data, read 2026-12-10. The store's
catalogue (`catalog/tasks.json`, a development store's automationTasks of 2026-11-22) predates it. Its task id and field ids
are therefore placeholders [mem/I] until a catalogue refresh reads them. That refresh needs the store session of the
oracle runbook, which the agent cannot open.

| Row | Flowcal | Source |
|---|---|---|
| The task | `shopify::flow::evaluate_data`, registered `add_mem` (fields not checked against a catalogue) | the id [mem/I]; the action [doc] |
| Its fields | `question` and `data` (Liquid, rendered), `answer_type` (Single answer, Multiple answers, Yes or no, Score) and the answers, descriptions and minimum kept in the step's input as given | the fields, their Liquid and their defaults [doc]; the field ids [I] |
| Inside a For each | refused at save: FOREACH_BODY_ERROR "A for each loop can’t contain an evaluate data step." (Flowcal's wording, in the form of the other loop errors); at run, the For each fails | "A for each loop can't contain an evaluate data step" [doc] |
| Question over 10,000 or Data over 50,000 characters, after Liquid | the step fails; no truncation | [doc]; the message [I] |
| The model's token limit ("too long for the model") | not modelled | [doc] |
| An empty Question | the step fails | [doc] |
| An empty Data to evaluate | no model call; output `{answer: null, probability: null, probabilities: [], confident: false, model: null}` | "returns an empty result", `confident` false [doc]; the other fields [I] |
| The answer | the event's `evaluateData` (by step id, or one answer for every step), used as given as the output; none: the step fails `not covered` (Flowcal cannot predict a model) | Flowcal's |
| The output | under `evaluateData`; a second step `evaluateData1`, and so on; fields `answer`, `answers_above_minimum`, `answer_description`, `probability`, `probabilities`, `confidence`, `confident`, `score`, `model`, by answer type | [doc] |
| Below the minimum | not computed: the given answer is taken as is | [doc]: `answer` empty below Minimum confidence/probability |
| The 10 s model timeout, retries, a busy model, throttling | not modelled | [doc] |
| A test run | the step runs as in production (the given answer), since Flow calls the real model in a test run | [doc] |
