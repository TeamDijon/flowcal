//! The save-time validation pass: what the store answers to `automationWorkflowCreate`/`automationWorkflowUpdate`,
//! before any run (the oracle day, 2026-11-22: "the save is an oracle by itself"). Two layers, as the store:
//!   1. a structural error refuses the save (userErrors: nothing is created), one per call (the first):
//!      WORKFLOW_STRUCTURE_INVALID, e.g. "Could not find config field with id: interval" [V, the night's
//!      configuration], a link from a port the task lacks [V wave 2 save-pass.json]; a blank condition
//!      (STEP_CONDITION_EMPTY) and a condition reading a name its scope lacks (INVALID_CONDITION_VALUE)
//!      [V wave 6, save-probes.json val-cond-empty, val-cond-other-trigger];
//!   2. a saved draft carries its validation errors `{ code, stepId, configFieldId, message }`, every one of them
//!      read on the store in wave 6 (fit-llama-cyrk, 2026-11-22; oracle/wave6-validate-diff.mjs compares them all):
//!      - CONFIG_FIELD_NAME_RESOLUTION_ERROR "\"<name>\" is invalid": a root the scope lacks (the trigger's names,
//!        an earlier step's output on the path, a For each item in its loop, the field's own Liquid names), a path
//!        through a value that is not an object (`customer.tags.size`, `customer.tags[0]` as "customer.tags.0",
//!        `emailSubscriptionMethod.id`), a literal where Send Shopify alert takes a variable ("wf-42");
//!      - CONFIG_FIELD_VALIDATION_ERROR "The automation configuration field is invalid. <why>": a required field
//!        blank, a field an object's type lacks (the last segment: "\"nope\" is invalid"), a Liquid syntax error,
//!        a schedule with no future occurrence, trigger_fields not 1 to 5 monitorable `<resource>.<path>` items, a
//!        shipping weight that is not a number greater than 0;
//!      - CONFIG_FIELD_NON_PRIMITIVE_ERROR: an output printing an object or a list (`{{ shop | json }}`);
//!      - CONFIG_FIELD_JAVASCRIPT_ERROR: Run code's lint (an unused `input`, a variable assigned and never read,
//!        `fetch`);
//!      - MULTIPLE_ROOTS (no step, no field): a step no link reaches;
//!      - SHOPIFYQL_TRIGGER_ERROR: Get analytics data under a trigger other than Scheduled time;
//!      - CONFIG_FIELD_MUTATION_NOT_SELECTED / _NOT_FOUND on Send Admin API request's `api_call` [V wave 2].
//!
//! Not modelled (the store's data): a segment the store lacks (CONFIG_FIELD_RESOLUTION_ERROR "This segment
//! definition does not exist"), a shipping service the store does not offer ("This value is not a valid shipping
//! service.") [V wave 6, save-wave5-fixtures.json]. Rows: notes/fidelity/validate.md.

use crate::parse::{parse_text, Step, Workflow};
use crate::tasks::task;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str = "The automation configuration field is invalid.";
const RESOLUTION: &str = "This configuration field references data that doesn't exist or isn't available.";
const NON_PRIMITIVE: &str = "This configuration field must reference a single value rather than an object or list. Outputting entire objects or lists directly is no longer supported. Replace them by [looping over lists or referencing specific individual fields](https://help.shopify.com/en/manual/shopify-flow/getting-started/concepts/variables#complex-data-objects) instead.";
const JAVASCRIPT: &str = "This configuration field contains invalid JavaScript.";

/// `{ structuralError: { code, message } | null, validationErrors: [{ code, stepId, configFieldId, message }] }`.
pub fn validate_text(text: &str) -> Value {
    match parse_text(text) {
        Err(e) => json!({ "structuralError": { "code": "WORKFLOW_STRUCTURE_INVALID", "message": e.message() }, "validationErrors": [] }),
        Ok(wf) => validate(&wf),
    }
}

/// The current time, ms (the schedule check compares with it).
fn system_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn validate(wf: &Workflow) -> Value {
    validate_at(wf, system_now())
}

fn err(code: &str, step: Option<&str>, field: Option<&str>, message: String) -> Value {
    json!({ "code": code, "stepId": step, "configFieldId": field, "message": message })
}

fn name_err(step: &str, field: &str, name: &str) -> Value {
    err("CONFIG_FIELD_NAME_RESOLUTION_ERROR", Some(step), Some(field), format!("{RESOLUTION} \"{name}\" is invalid. Replace this variable."))
}

fn invalid(step: &str, field: &str, why: &str) -> Value {
    err("CONFIG_FIELD_VALIDATION_ERROR", Some(step), Some(field), format!("{INVALID} {why}"))
}

fn structural_err(code: &str, message: String) -> Value {
    json!({ "structuralError": { "code": code, "message": message }, "validationErrors": [] })
}

/// The pass with `now` (ms) as the current time.
pub fn validate_at(wf: &Workflow, now: i64) -> Value {
    if let Some(e) = structural(wf) {
        return structural_err("WORKFLOW_STRUCTURE_INVALID", e);
    }
    if let Some((code, message)) = structure_rules(wf) {
        return structural_err(code, message);
    }
    PATCHED.with(|p| *p.borrow_mut() = wf.patched.iter().map(|x| (x.owner.clone(), x.handle.clone())).collect());
    let mut errors = vec![];
    let trigger = wf.trigger();
    // A required field left blank [V wave 6, save-probes.json val-required]; trigger_fields has its own answer.
    for (step, f, _) in crate::tasks::required_blank(wf) {
        if f != "trigger_fields" {
            errors.push(invalid(&step, &f, "This field is required"));
        }
    }
    // The trigger's environment keys, as its registry entry gives them (order_created: order, shop).
    let mut roots: BTreeSet<String> = task(trigger.task_id()).map(|t| t.env_roots().into_iter().map(String::from).chain(t.step_roots(trigger)).collect()).unwrap_or_default();
    // Flow's secrets, readable from every step [V Flow's templates: `{{secrets.airTable}}` in headers].
    roots.insert("secrets".into());
    // An Updated trigger's trigger_fields: refused, and when no item is a field the resource has, the resource does
    // not resolve [V wave 6, save-probes.json tf-empty, tf-names; save-probes-2.json tf-unknown]; six good items keep
    // it [V save-probes-2.json tf-six].
    if let Some(key) = updated_key(trigger) {
        let (count_ok, items_ok) = trigger_fields_ok(trigger.field("trigger_fields"), key);
        if !(count_ok && items_ok) {
            errors.push(invalid(&trigger.id, "trigger_fields", "Select 1 to 5 fields to monitor."));
        }
        if !items_ok {
            roots.remove(key);
        }
    }
    errors.extend(foreach_body_errors(wf));
    errors.extend(infinite_loop(wf));
    let mut ctx = Ctx { wf, types_of: typed_roots(wf), errors: &mut errors, seen: BTreeSet::new(), structural: None, base: roots.clone(), runcode_schemas: BTreeMap::new() };
    for s in wf.steps.iter().filter(|s| s.task_id() == "shopify::flow::run_code") {
        let schema = s.field("output_schema").and_then(Value::as_str).unwrap_or("").to_string();
        for n in crate::tasks::output_names(wf, s) {
            ctx.runcode_schemas.insert(n, schema.clone());
        }
    }
    for s in wf.next(&trigger.id, "output") {
        ctx.walk(s, &roots);
    }
    if let Some((code, message)) = ctx.structural.take() {
        return structural_err(&code, message);
    }
    // A step no link reaches: one error for the workflow [V wave 6, save-probes.json val-not-connected].
    let reached: BTreeSet<usize> = ctx.seen.iter().map(|(i, _)| *i).collect();
    if wf.steps.iter().enumerate().any(|(i, _)| i != wf.trigger && !reached.contains(&i)) {
        errors.push(err("MULTIPLE_ROOTS", None, None, "Connect or remove unlinked automation steps. Remove or connect unlinked steps".into()));
    }
    for s in &wf.steps {
        if s.task_id() == "shopify::flow::execute_shopifyql" && trigger.task_id() != "shopify::flow::scheduled_time" {
            // [V wave 6, save-probes.json val-analytics-trigger]
            errors.push(err("SHOPIFYQL_TRIGGER_ERROR", Some(&s.id), None, "The ShopifyQL trigger in this automation is invalid. The ShopifyQL query step can only be used with the Scheduled time trigger.".into()));
        }
        errors.extend(field_rules(s, &roots));
    }
    if trigger.task_id() == "shopify::flow::scheduled_time" {
        // No occurrence in the next ten years, a recurrence absent or empty included [V wave 6, save-probes.json
        // val-schedule-past; save-wave5-fixtures.json wave5-scheduled-flow-alert, wave5-returns-lsf (no recurrence)].
        // A rule that fires too often to list is in the future.
        if crate::recurrence::due(trigger.field("recurrence"), now, now + 3_650 * 86_400_000).is_ok_and(|d| d.is_empty()) {
            errors.push(invalid(&trigger.id, "recurrence", "Schedule must have at least one occurrence in the future. Pick a future start time or add a repeat."));
        }
        // A repeat under 10 minutes (FREQ=MINUTELY;INTERVAL=5) [V stress 11-23, fixtures/stress/l6-time/runs/save/
        // schedule-every-5-min.json, l7-runcode/runs/v04-fields.save.json]; hourly saved [V probe-schedule-hourly].
        // The one-year bound is not probed [I].
        let mut rec = vec![];
        texts(trigger.field("recurrence").unwrap_or(&Value::Null), &mut rec);
        let rule = regex::Regex::new(r"FREQ=(SECONDLY|MINUTELY)(?:;[^;\n]*)*").expect("a valid pattern");
        let interval = regex::Regex::new(r"INTERVAL=(\d+)").expect("a valid pattern");
        if rec.iter().flat_map(|t| rule.captures_iter(t).map(|c| (c[1].to_string(), c[0].to_string())).collect::<Vec<_>>()).any(|(freq, r)| {
            freq == "SECONDLY" || interval.captures(&r).and_then(|c| c[1].parse::<u32>().ok()).unwrap_or(1) < 10
        }) {
            errors.push(invalid(&trigger.id, "recurrence", "Schedule repeat interval must be from 10 minutes to one year"));
        }
    }
    errors.sort_by(|a: &Value, b: &Value| {
        (a["stepId"].as_str(), a["configFieldId"].as_str(), a["code"].as_str(), a["message"].as_str()).cmp(&(b["stepId"].as_str(), b["configFieldId"].as_str(), b["code"].as_str(), b["message"].as_str()))
    });
    // The input query's errors are one per occurrence (two nested aliases: two errors [V v03-input-alias-args]).
    errors.dedup_by(|a, b| a == b && a["code"] != "CONFIG_FIELD_GRAPHQL_QUERY_ERROR");
    json!({ "structuralError": null, "validationErrors": errors })
}

/// The first structural refusal: a config field the catalogue does not list (crates/flowcal/src/tasks/mod.rs,
/// `unknown_fields`), the same one a run makes before it starts.
fn structural(wf: &Workflow) -> Option<String> {
    crate::tasks::unknown_fields(wf).err().map(|e| e.message().to_string()).or_else(|| links(wf).err())
}

/// The task id of a step, Flow's control steps included (a WAIT step may carry no task id).
fn task_of(s: &Step) -> &str {
    match (s.task_id(), s.kind.as_str()) {
        ("", "WAIT") => "shopify::flow::wait",
        ("", "FOREACH") => "shopify::flow::foreach",
        ("", "CONDITION") => "shopify::flow::condition",
        (id, _) => id,
    }
}

fn is_wait(s: &Step) -> bool {
    task_of(s) == "shopify::flow::wait"
}

/// The save's refusals of the workflow's shape (userErrors, nothing created), the first one, in the order the store
/// was seen to check them [V stress 11-23, fixtures/stress/l7-runcode/runs/v08-duplicate-ids.save.json,
/// v09-unknown-version.save.json, v01-step-name.save.json, v04a-step-name-other-task.save.json;
/// fixtures/stress/l6-time/runs/save/wait-41-steps.json]. Which one wins when several apply is not known [I].
fn structure_rules(wf: &Workflow) -> Option<(&'static str, String)> {
    let mut ids = BTreeSet::new();
    for s in &wf.steps {
        if !ids.insert(s.id.as_str()) {
            return Some(("INVALID_STEP_ID", format!("Each automation step must have a valid, unique ID. Step ID '{}': must be unique across the steps in a workflow", s.id)));
        }
    }
    // A Shopify or Flow task at a version the store does not have (9.9) [V v09]; app tasks are the apps' [I].
    for s in &wf.steps {
        let id = task_of(s);
        if !s.version.is_empty() && crate::tasks::catalog::get(id).is_some() && crate::tasks::catalog::for_step(id, &s.version).is_some_and(|t| t.version != s.version) {
            return Some(("TASK_NOT_FOUND", "An automation step references a task that doesn't exist or isn't available.".into()));
        }
    }
    // A step's name is its task's label, optionally followed by " (<number>)": "Log output (2)" and "Run code (7)"
    // kept, "logical assignment" on Run code and "Run code" on Log output refused [V v01, v04a]. A null or blank name
    // is the label. Actions only: Flow's own templates name a condition freely ("Check if Device attribute exists") and
    // a loop "For each" (label "For each loop (iterate)") [V the template library]; a Wait not judged [I].
    for s in &wf.steps {
        let Some(name) = s.name.as_str().map(str::trim).filter(|n| !n.is_empty()) else { continue };
        let Some(t) = crate::tasks::catalog::get(task_of(s)) else { continue };
        if t.task_type != "ACTION" || matches!(task_of(s), "shopify::flow::condition" | "shopify::flow::foreach" | "shopify::flow::wait") {
            continue;
        }
        let ok = name == t.label
            || name.strip_prefix(t.label.as_str()).and_then(|r| r.strip_prefix(" (")).and_then(|r| r.strip_suffix(')')).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if !ok {
            return Some(("INVALID_STEP_NAME", format!("Each automation step name must match its task label, optionally followed by a number in parentheses. Step '{}': name must match the task label, optionally suffixed with a number in parentheses.", s.id)));
        }
    }
    if wf.steps.iter().filter(|s| is_wait(s)).count() > 40 {
        return Some(("WAIT_STEP_LIMIT_EXCEEDED", "The automation can't contain more than 40 wait steps.".into()));
    }
    None
}

/// The steps of a For each body that belong to that loop and not to a loop nested in it: every step reachable from
/// `loop_body` through any port, a nested loop's own body left out (its `after` kept).
fn loop_body(wf: &Workflow, loop_id: &str) -> Vec<usize> {
    let mut out: Vec<usize> = vec![];
    let mut todo = wf.next(loop_id, "loop_body");
    while let Some(i) = todo.pop() {
        if out.contains(&i) {
            continue;
        }
        out.push(i);
        let s = &wf.steps[i];
        let ports: &[&str] = if s.kind == "FOREACH" { &["after"] } else { &["output", "true", "false", "after"] };
        for p in ports {
            todo.extend(wf.next(&s.id, p));
        }
    }
    out
}

/// FOREACH_BODY_ERROR on a loop whose body holds a Wait, a Get data or a Run code step, directly or behind a
/// condition, or (for a loop itself inside a loop) a third level of For each [V stress 11-23,
/// fixtures/stress/l6-time/runs/save/loop-wait-direct.json, loop-wait-behind-condition.json; the lane's hand-back for
/// loop-getdata-body, loop-runcode-body, loop-nested-two (step 4, the middle loop)]. The error goes on the nearest
/// loop; whether the outer loops get one too is not known [I].
fn foreach_body_errors(wf: &Workflow) -> Vec<Value> {
    let loops: Vec<&Step> = wf.steps.iter().filter(|s| s.kind == "FOREACH" || task_of(s) == "shopify::flow::foreach").collect();
    let nested: BTreeSet<usize> = loops.iter().flat_map(|l| loop_body(wf, &l.id)).filter(|i| loops.iter().any(|l| l.id == wf.steps[*i].id)).collect();
    let mut out = vec![];
    for l in &loops {
        let body: Vec<&Step> = loop_body(wf, &l.id).into_iter().map(|i| &wf.steps[i]).collect();
        let me = wf.steps.iter().position(|s| s.id == l.id).unwrap_or(usize::MAX);
        let kinds = [
            (body.iter().any(|s| is_wait(s)), "a wait step. To continue, delete the wait step."),
            (body.iter().any(|s| task_of(s).starts_with("shopify::flow::fetch::")), "a get data step. To continue, delete the get data step."),
            (body.iter().any(|s| task_of(s) == "shopify::flow::run_code"), "a run code step. To continue, delete the run code step."),
            (body.iter().any(|s| task_of(s) == crate::tasks::ai::EVALUATE_DATA), "an evaluate data step."),
            (nested.contains(&me) && body.iter().any(|s| s.kind == "FOREACH" || task_of(s) == "shopify::flow::foreach"), "a for each step. To continue, delete this secondary for each step."),
        ];
        for (hit, what) in kinds {
            if hit {
                out.push(err("FOREACH_BODY_ERROR", Some(&l.id), None, format!("The steps inside this loop are invalid. A for each loop can’t contain {what}")));
            }
        }
    }
    out
}

/// INFINITE_LOOP (no step, no field): an action writing what the workflow's own trigger reacts to. Only the pair the
/// store was seen to refuse: Customer tags added with Add customer tags [V stress 11-23,
/// fixtures/stress/l6-time/runs/save/cascade-self-loop.json]; other pairs (product status, order tags) not probed [I].
const INFINITE_PAIRS: &[(&str, &str)] = &[("shopify::admin::customer_tags_added", "shopify::admin::add_customer_tags")];

fn infinite_loop(wf: &Workflow) -> Option<Value> {
    let trigger = wf.trigger().task_id();
    let hit = INFINITE_PAIRS.iter().any(|(t, a)| *t == trigger && wf.steps.iter().any(|s| s.task_id() == *a));
    hit.then(|| err("INFINITE_LOOP", None, None, "This automation could run in an endless loop. Remove the action that changes the data its trigger responds to, or change the trigger. This workflow would run in an endless loop because one of its actions changes the same data that its trigger reacts to. Remove that action or change the trigger to activate this workflow.".into()))
}

/// A link from a port the step's task does not have (the catalogue's outputPortIds) refuses the save
/// [V wave 2 save-pass.json, customer-created-fail.json: a Fail workflow run's `output`].
pub fn links(wf: &Workflow) -> std::result::Result<(), String> {
    for l in &wf.links {
        let Some(step) = wf.steps.iter().find(|s| s.id == l.from) else { continue };
        let id = match (step.task_id(), step.kind.as_str()) {
            ("", "WAIT") => "shopify::flow::wait",
            ("", "FOREACH") => "shopify::flow::foreach",
            ("", "CONDITION") => "shopify::flow::condition",
            (id, _) => id,
        };
        let Some(t) = crate::tasks::catalog::get(id) else { continue };
        if !t.ports.contains(&l.port) {
            return Err(format!("The automation configuration doesn't match the required structure. Invalid link: port '{}' does not exist. Valid ports are: {}", l.port, t.ports.join(", ")));
        }
    }
    Ok(())
}

/// Mutations Send Admin API request refuses (a dedicated Flow action does it): `tagsAdd` [V wave 2, the save probe
/// of 2026-11-22]; the others the store refuses are not known [I].
const ADMIN_API_REFUSED: &[&str] = &["tagsAdd"];

/// Send Admin API request's `api_call` as the save judges it.
fn api_call_errors(step: &Step) -> Option<Value> {
    if step.task_id() != "shopify::admin::admin_api_operation" {
        return None;
    }
    let name = crate::tasks::outbox::api_call(step).map(|(n, _)| n).unwrap_or_default();
    let (code, message) = if name.is_empty() {
        ("CONFIG_FIELD_MUTATION_NOT_SELECTED", "Select an Admin API mutation for this configuration field. You must select a mutation.".to_string())
    } else if ADMIN_API_REFUSED.contains(&name.as_str()) {
        (
            "CONFIG_FIELD_MUTATION_NOT_FOUND",
            format!("Mutation \"{name}\" is not supported by the Send Admin API request action in the {} API version. Please check if there is a dedicated Flow action that can perform the operation.", crate::tasks::outbox::API_VERSION),
        )
    } else {
        return None;
    };
    Some(json!({ "code": code, "stepId": step.id, "configFieldId": "api_call", "message": message }))
}

/// Rules on one task's own fields.
fn field_rules(s: &Step, roots: &BTreeSet<String>) -> Vec<Value> {
    let mut out = vec![];
    let text = |f: &str| s.field(f).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
    match task_of(s) {
        // The three fields take variables (the Workflow error trigger's): a literal is a name that does not resolve
        // [V wave 6, save-wave5-fixtures.json wave5-scheduled-flow-alert: "wf-42", "Tag VIP orders", "3"]; the
        // trigger's own name, bare, is the variable (`workflowId`) [V Flow's template "Get a Shopify alert when
        // workflow run errors are detected"].
        "shopify::iris::send_shopify_alert_for_errors" => {
            for f in ["workflow_id", "workflow_name", "workflow_version"] {
                let v = text(f);
                if !v.is_empty() && !v.contains("{{") && !v.contains("{%") && !roots.contains(&v) {
                    out.push(name_err(&s.id, f, &v));
                }
            }
        }
        // [V wave 6, save-wave5-fixtures.json wave5-purchase-shipping-label: "1.5 kg"]; Liquid not judged [I].
        "shopify::admin::purchase_shipping_label" => {
            let v = text("total_weight_override");
            if !v.is_empty() && !v.contains("{{") && !v.contains("{%") && !v.parse::<f64>().is_ok_and(|w| w > 0.0) {
                out.push(invalid(&s.id, "total_weight_override", "Weight must be a number greater than 0."));
            }
        }
        // [V stress 11-23, fixtures/stress/l5-inventory/runs/p11-search.probe.out: 101]; a blank saves (as 0) [V p10];
        // 0 and below not probed [I].
        id if id.starts_with("shopify::flow::fetch::") => {
            if text("max_root_records").parse::<f64>().is_ok_and(|n| n > 100.0) {
                out.push(invalid(&s.id, "max_root_records", "You must supply a value between 1 and 100"));
            }
            // Product variants cannot be sorted by CREATED_AT although the Admin enum has it [V stress 11-23, L5 p01's
            // first save: code and "cannot be sorted by Created at"; the message's full text not stored: I].
            let key = s.field("sort_by").and_then(Value::as_str).and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| v["sortKey"].as_str().map(String::from));
            if id == "shopify::flow::fetch::product_variants" && key.as_deref() == Some("CREATED_AT") {
                out.push(err("CONFIG_FIELD_FETCH_SORT_KEYS_INCOMPATIBILITY", Some(&s.id), Some("sort_by"), "Get product variant data cannot be sorted by Created at".into()));
            }
        }
        // Send internal email's address: literal addresses only, comma separated and unique [V stress 11-23,
        // fixtures/stress/l7-runcode/runs/v04-fields.save.json: "not-an-email", "{{ shop.email }}"; "ops@example.com"
        // kept]. The address syntax beyond `local@domain.tld` not probed [I].
        "shopify::flow::send_email" => {
            let v = text("address");
            let email = regex::Regex::new(r"^[^@\s,;{}]+@[^@\s,;{}]+\.[^@\s,;{}]+$").expect("a valid pattern");
            let parts: Vec<&str> = v.split(',').map(str::trim).collect();
            let unique = parts.iter().collect::<BTreeSet<_>>().len() == parts.len();
            if !v.is_empty() && (v.contains("{{") || v.contains("{%") || !unique || !parts.iter().all(|p| email.is_match(p))) {
                out.push(invalid(&s.id, "address", "Enter a valid email address or a comma separated list of unique addresses. You can't use variables in this field."));
            }
        }
        // A Wait's amount that is not a number [V stress 11-23, v04-fields.save.json: "abc"]; 91 days saves [V
        // fixtures/stress/l6-time/runs/save/wait-91-days.json].
        "shopify::flow::wait" => {
            let d = s.field("wait_duration").and_then(Value::as_str).and_then(|t| serde_json::from_str::<Value>(t).ok());
            let amount = d.as_ref().map(|d| match &d["amount"] {
                Value::String(a) => a.trim().to_string(),
                x => x.to_string(),
            });
            if amount.is_some_and(|a| !a.is_empty() && !a.contains("{{") && a.parse::<f64>().is_err()) {
                out.push(invalid(&s.id, "wait_duration", "This value is not a valid duration."));
            }
        }
        "shopify::flow::run_code" => {
            for m in js_lint(&text("script")) {
                out.push(err("CONFIG_FIELD_JAVASCRIPT_ERROR", Some(&s.id), Some("script"), format!("{JAVASCRIPT} {m}")));
            }
        }
        _ => {}
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// trigger_fields

/// The resource key of an Updated trigger (a task with `trigger_fields`): product_changed -> product.
fn updated_key(trigger: &Step) -> Option<&'static str> {
    let t = crate::tasks::catalog::get(trigger.task_id())?;
    if !t.fields.iter().any(|(f, _)| f == "trigger_fields") {
        return None;
    }
    task(trigger.task_id()).ok().and_then(|h| h.env_key())
}

/// Fields Flow refuses to monitor although the Admin types have them [V wave 6, save-probes-2.json tfx-*, tf-unknown;
/// save-wave5-fixtures.json location-changed-name, refund-changed-note]. Every refund field tried was refused.
const NOT_MONITORABLE: &[&str] = &[
    "product.id",
    "product.updatedAt",
    "product.description",
    "product.metafields.value",
    "location.name",
    "location.legacyResourceId",
    "refund.note",
    "refund.createdAt",
    "refund.updatedAt",
    "refund.order.id",
    "refund.totalRefundedSet.shopMoney.amount",
    "refund.refundLineItems.quantity",
];

/// One trigger_fields item's text: a string, or an object's `name` (`value`, `field`), the form Flow's own templates
/// write (`[{"name":"product.variants.price"}]`) [V Flow's templates]. Either way the `<resource>.` prefix is required:
/// `[{"value":"status"}]` stays refused [V wave 6, save-probes.json tf-objects].
pub(crate) fn trigger_field_item(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        Value::Object(o) => ["name", "value", "field"].iter().find_map(|k| o.get(*k).and_then(Value::as_str)),
        _ => None,
    }
}

/// trigger_fields as the store keeps it: a JSON list of 1 to 5 items, each `<resource>.<path>` of the trigger's own
/// resource [V wave 6: `[]`, `["status"]`, `[{"value":"status"}]`, six items, `["order.note"]` under product_changed
/// refused; `["product.status"]`, `["product.title","product.tags"]`, `["product.variants.price"]` kept], a path its
/// Admin type has (`product.nosuchfield` refused [V]) and not in [`NOT_MONITORABLE`]. Others kept [I].
/// (at most 5 items, every item good and at least one): a list mixing good and bad items is taken as bad [I].
fn trigger_fields_ok(v: Option<&Value>, key: &str) -> (bool, bool) {
    let items = match v {
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Array(a)) => a,
            _ => return (true, false),
        },
        Some(Value::Array(a)) => a.clone(),
        _ => return (true, false),
    };
    let types = admin_types();
    let mut gql: String = key.chars().take(1).flat_map(char::to_uppercase).collect();
    gql.push_str(&key[1..]);
    let good = !items.is_empty() && items.iter().all(|it| {
        let Some(s) = trigger_field_item(it) else { return false };
        let Some(path) = s.strip_prefix(&format!("{key}.")) else { return false };
        if path.is_empty() || NOT_MONITORABLE.contains(&s) {
            return false;
        }
        // The path through the pinned types; a type the file does not hold is not judged.
        let mut ty = gql.clone();
        for seg in path.split('.') {
            let Some(fields) = types.get(&ty).and_then(Value::as_object) else { return true };
            let Some(next) = fields.get(seg).and_then(Value::as_str) else { return false };
            ty = connection_node(next);
        }
        true
    });
    (items.len() <= 5, good)
}

// ---------------------------------------------------------------------------------------------------------------
// Types of the environment's names

/// The Admin's object types, pinned from lsf's introspection by scripts/admin-types.mjs (catalog/admin-types.json):
/// `{ <Type>: { <field>: <base type> } }`, the types reachable from the catalogue's return types.
pub(crate) fn admin_types() -> &'static Value {
    static T: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    T.get_or_init(|| serde_json::from_str::<Value>(include_str!("../catalog/admin-types.json")).map(|v| v["types"].clone()).unwrap_or(Value::Null))
}

/// A connection reads as its nodes (Flow's lists).
pub(crate) fn connection_node(ty: &str) -> String {
    admin_types().get(ty).and_then(|c| c.get("nodes")).and_then(Value::as_str).filter(|_| ty.ends_with("Connection")).unwrap_or(ty).to_string()
}

/// A return field's name (or an app action's label) as its environment key: "Old Status" -> oldStatus. Flow's rule,
/// read from the names Flow's templates use for 741 app tasks (2,039 of 2,045 resolve) [V the templates; the rule I]:
/// a character other than a letter, a digit or _ is _ in place ("iwish: Daily Report" -> iwish_DailyReport, "Get
/// Customer's Gift Cards" -> getCustomer_sGiftCards); a run of capitals keeps only its first ("VAT" -> Vat, "productID"
/// -> productId, "Handoff page URL" -> handoffPageUrl); the first word loses its first capital ("SKU" -> sku), each
/// later word gains one. Not matched: "JSON to CSV" (read as jSONToCsv), "SFTP Export", "TikTok".
pub(crate) fn lower_camel(name: &str) -> String {
    camel_with(name, Camel::Fitted)
}

/// The spellings Flow has been seen to give a name beside the fitted rule, used only when a workflow reads them:
/// the first word keeping its capitals ("JSON to CSV" -> jSONToCsv, "SFTP Export" -> sFTPExport), and later words in
/// lower case after their first letter ("TikTok" -> Tiktok) [V Flow's templates, 2026-11-23].
pub(crate) fn camel_variants(name: &str) -> Vec<String> {
    let mut v = vec![camel_with(name, Camel::Fitted), camel_with(name, Camel::KeepFirst), camel_with(name, Camel::LowerRest)];
    v.dedup();
    v
}

#[derive(Clone, Copy, PartialEq)]
enum Camel {
    Fitted,
    KeepFirst,
    LowerRest,
}

fn camel_with(name: &str, how: Camel) -> String {
    let mut out = String::new();
    // Parentheses go ("(Get company receivables)" -> GetCompanyReceivables); any other character but an ASCII letter,
    // digit or _ is _ (the Japanese of the same label: one _ each) [V Flow's templates].
    let name: String = name.chars().filter(|c| *c != '(' && *c != ')').collect();
    for (i, w) in name.split_whitespace().enumerate() {
        let c: Vec<char> = w.chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' { ch } else { '_' }).collect();
        if i == 0 && how == Camel::KeepFirst {
            let s: String = c.iter().collect();
            let mut cs = s.chars();
            if let Some(f) = cs.next() {
                out.extend(f.to_lowercase());
                out.push_str(cs.as_str());
            }
            continue;
        }
        if i > 0 && how == Camel::LowerRest {
            let s: String = c.iter().collect();
            let mut cs = s.chars();
            if let Some(f) = cs.next() {
                out.extend(f.to_uppercase());
                out.push_str(&cs.as_str().to_lowercase());
            }
            continue;
        }
        let mut word = String::new();
        let mut k = 0;
        while k < c.len() {
            if c[k].is_uppercase() {
                let mut j = k;
                while j < c.len() && c[j].is_uppercase() {
                    j += 1;
                }
                // A run's last capital before a lower-case letter starts the next part ("JSONTo" -> Json + To).
                let end = if j - k > 1 && j < c.len() && c[j].is_lowercase() { j - 1 } else { j };
                word.push(c[k]);
                word.extend(c[k + 1..end].iter().flat_map(|x| x.to_lowercase()));
                k = end;
            } else {
                word.push(c[k]);
                k += 1;
            }
        }
        let mut cs = word.chars();
        if let Some(f) = cs.next() {
            if i == 0 {
                out.extend(f.to_lowercase());
            } else {
                out.extend(f.to_uppercase());
            }
            out.push_str(cs.as_str());
        }
    }
    out
}

/// The scalars of the catalogue's and the Admin's types, and the enums seen as scalars on the store
/// [V wave 6, save-probes.json trig-customer_subscribed_email: `{{ subscriberType }}` kept, `emailSubscriptionMethod.id`
/// refused]. A type neither here nor in the pinned file (an enum, a type beyond its depth) is not judged.
const SCALARS: &[&str] = &[
    "ID", "String", "Int", "Float", "Boolean", "DateTime", "Date", "URL", "UnsignedInt64", "Decimal", "HTML", "JSON", "BigInt", "Money", "FormattedString", "Color",
    "CustomerSubscribedEmailSourceName", "CustomerSubscribedEmailSubscriberType",
];

/// Every typed name of the workflow: the trigger's return fields, the steps' outputs, and `shop` (every trigger's):
/// name -> raw type (`Customer!`, `[Customer!]!`).
fn typed_roots(wf: &Workflow) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    out.insert("shop".to_string(), "Shop!".to_string());
    for st in &wf.steps {
        let Some(t) = crate::tasks::catalog::for_step(st.task_id(), &st.version) else { continue };
        // An app task's types are the app's (an app's InventoryLevel has oldAvailable): not judged [V the apps' templates].
        if crate::tasks::catalog::get(st.task_id()).is_none() {
            continue;
        }
        if st.id == wf.trigger().id {
            out.extend(t.returns.iter().map(|(n, ty)| (lower_camel(n), ty.clone())));
        } else if let Some((_, ty)) = t.returns.first() {
            out.extend(crate::tasks::output_names(wf, st).into_iter().map(|k| (k, ty.clone())));
        }
    }
    out
}

/// What a path names, as far as the types tell.
#[derive(Debug, PartialEq)]
enum Judged {
    /// An object or a list (printing it is CONFIG_FIELD_NON_PRIMITIVE_ERROR).
    Complex,
    Scalar,
    /// Through a type Flowcal does not hold.
    Unknown,
    /// CONFIG_FIELD_NAME_RESOLUTION_ERROR on the path up to the segment that fails.
    NameRes(String),
    /// CONFIG_FIELD_VALIDATION_ERROR on the segment the object's type lacks.
    Missing(String, String),
}

thread_local! {
    /// The workflow's metafield variables being validated: (owner type, handle).
    static PATCHED: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A path (`customer.tags.0`) from a typed root. A field an object type lacks is the last-segment error
/// [V wave 6, save-probes.json val-liquid-unknown-field, val-snake-case]; a segment after a value that is not an
/// object, `size` and an index are the whole path's name resolution error [V val-liquid-size, val-liquid-index,
/// trig-customer_subscribed_email; I for a list of objects]. `shop` is an object whose `billingAddress` is one [V
/// liq-json, liq-json-shop]; its other fields are not judged.
fn judge(raw: &str, segs: &[&str]) -> Judged {
    let types = admin_types();
    let base = |t: &str| t.trim_matches(|c| c == '[' || c == ']' || c == '!').to_string();
    let list = raw.contains('[');
    let mut ty = base(raw);
    let mut path = segs[0].to_string();
    let index = |s: &str| s == "size" || s.chars().all(|c| c.is_ascii_digit());
    for seg in &segs[1..] {
        path = format!("{path}.{seg}");
        if ty == "Shop" {
            if *seg == "billingAddress" {
                ty = "MailingAddress".into();
                continue;
            }
            return if index(seg) { Judged::NameRes(path) } else { Judged::Unknown };
        }
        if let Some(fields) = types.get(&ty).and_then(Value::as_object) {
            if let Some(next) = fields.get(*seg).and_then(Value::as_str) {
                ty = connection_node(next);
                continue;
            }
            // A metafield variable (root.patched_fields) on its owner type is a Metafield [V stress 11-23, save of
            // l1-conditions probe-p3-alias.json].
            if PATCHED.with(|p| p.borrow().iter().any(|(owner, handle)| *owner == ty && handle == seg)) {
                ty = "Metafield".into();
                continue;
            }
            return if index(seg) { Judged::NameRes(path) } else { Judged::Missing(seg.to_string(), path) };
        }
        if SCALARS.contains(&ty.as_str()) || index(seg) {
            return Judged::NameRes(path);
        }
        return Judged::Unknown;
    }
    if segs.len() == 1 && list || ty == "Shop" || types.get(&ty).is_some() {
        Judged::Complex
    } else if SCALARS.contains(&ty.as_str()) {
        Judged::Scalar
    } else {
        Judged::Unknown
    }
}

/// The operators a String takes in a condition, the store's list [V stress 11-23, L1 writes log 00:52:24Z].
const STRING_OPS: &[&str] = &["!=", "==", "empty_or_nil?", "end_with?", "in?", "include?", "not_empty_and_not_nil?", "not_end_with?", "not_in?", "not_include?", "not_start_with?", "start_with?"];

/// The base type a path ends on, a scalar of a single value only (None through a list, an unknown field or a type the
/// pinned file does not hold). A metafield variable is a Metafield (its `value` a String).
fn path_type(raw: &str, segs: &[&str]) -> Option<String> {
    let types = admin_types();
    if raw.contains('[') {
        return None;
    }
    let mut ty = raw.trim_matches(|c| c == '[' || c == ']' || c == '!').to_string();
    for seg in &segs[1..] {
        let fields = types.get(&ty)?.as_object()?;
        match fields.get(*seg).and_then(Value::as_str) {
            Some(next) if next.contains('[') || next.ends_with("Connection") => return None,
            Some(next) => ty = next.trim_matches(|c| c == '[' || c == ']' || c == '!').to_string(),
            None if PATCHED.with(|p| p.borrow().iter().any(|(owner, handle)| *owner == ty && handle == seg)) => ty = "Metafield".into(),
            None => return None,
        }
    }
    Some(ty)
}

/// The paths of a text that start at one of `names`: (root, segments with `[0]` read as `.0`).
fn paths_in(text: &str, names: &[&String]) -> Vec<Vec<String>> {
    if names.is_empty() {
        return vec![];
    }
    let alt = names.iter().map(|n| regex::escape(n)).collect::<Vec<_>>().join("|");
    let re = regex::Regex::new(&format!(r"(?:^|[^\w.])({alt})\b((?:\.[A-Za-z_]\w*|\.\d+|\[\d+\])*)")).expect("a valid pattern");
    let seg = regex::Regex::new(r"[A-Za-z_]\w*|\d+").expect("a valid pattern");
    re.captures_iter(text)
        .map(|c| {
            let mut v = vec![c[1].to_string()];
            v.extend(seg.find_iter(&c[2]).map(|m| m.as_str().to_string()));
            v
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Liquid

/// A tag or an output Ruby Liquid's tokenizer leaves unterminated, with its message [V wave 6, save-probes.json
/// val-liquid-parse: `{{ customer.email ` -> "Variable '{{' was not properly terminated with regexp: /\}\}/"; I: the
/// tag's twin].
fn liquid_unterminated(t: &str) -> Option<String> {
    let mut i = 0;
    while let Some(p) = t[i..].find('{').map(|p| p + i) {
        let rest = &t[p..];
        if rest.starts_with("{%") {
            let Some(e) = rest[2..].find("%}") else { return Some(r"Tag '{%' was not properly terminated with regexp: /\%\}/".into()) };
            i = p + 2 + e + 2;
        } else if rest.starts_with("{{") {
            // `{{.*?}}?`: up to the first `}`, and a second one if it follows.
            let Some(e) = rest[2..].find('}') else { return Some(r"Variable '{{' was not properly terminated with regexp: /\}\}/".into()) };
            let end = p + 2 + e;
            if !t[end + 1..].starts_with('}') {
                return Some(format!(r"Variable '{}' was not properly terminated with regexp: /\}}\}}/", &t[p..=end]));
            }
            i = end + 2;
        } else {
            i = p + 1;
        }
    }
    None
}

/// Ruby Liquid's tags, Shopify's included (`render` saves and fails at run [V S55]).
const LIQUID_TAGS: &[&str] = &[
    "if", "elsif", "else", "endif", "unless", "endunless", "case", "when", "endcase", "for", "endfor", "break", "continue", "cycle", "tablerow", "endtablerow", "capture", "endcapture",
    "assign", "increment", "decrement", "raw", "endraw", "comment", "endcomment", "liquid", "echo", "render", "include", "ifchanged", "endifchanged",
];

/// A tag's text with its quoted strings blanked.
fn strip_quotes(t: &str) -> String {
    regex::Regex::new(r#""[^"]*"|'[^']*'"#).expect("a valid pattern").replace_all(t, "''").into_owned()
}

/// The output tags of a text that print a bare path, or a path through `| json` only: (path text).
fn printed_paths(t: &str) -> Vec<String> {
    let re = regex::Regex::new(r"\{\{-?\s*([A-Za-z_]\w*(?:\.[A-Za-z_]\w*|\.\d+|\[\d+\])*)\s*(?:\|\s*json\s*)?-?\}\}").expect("a valid pattern");
    re.captures_iter(t).map(|c| c[1].to_string()).collect()
}

/// Every text in a field value: the string itself, and the strings inside it when it is JSON text.
fn texts(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            out.push(s.clone());
            if let Ok(inner @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str::<Value>(s) {
                texts(&inner, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| texts(x, out)),
        Value::Object(o) => o.values().for_each(|x| texts(x, out)),
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The walk from the trigger

struct Ctx<'a> {
    wf: &'a Workflow,
    types_of: BTreeMap<String, String>,
    errors: &'a mut Vec<Value>,
    seen: BTreeSet<(usize, Vec<String>)>,
    /// The first structural refusal met (code, message).
    structural: Option<(String, String)>,
    /// The trigger's names: all that a Wait leaves in scope.
    base: BTreeSet<String>,
    /// Each Run code step's output name -> its output schema.
    runcode_schemas: BTreeMap<String, String>,
}

impl Ctx<'_> {
    fn push(&mut self, e: Value) {
        if !self.errors.contains(&e) {
            self.errors.push(e);
        }
    }

    fn refuse(&mut self, code: &str, message: String) {
        if self.structural.is_none() {
            self.structural = Some((code.into(), message));
        }
    }

    /// The typed names in scope.
    fn typed<'b>(&'b self, roots: &BTreeSet<String>) -> Vec<&'b String> {
        self.types_of.keys().filter(|k| roots.contains(*k)).collect()
    }

    /// One Liquid text of a field.
    fn liquid(&mut self, step: &str, field: &str, t: &str, roots: &BTreeSet<String>) {
        if !t.contains("{{") && !t.contains("{%") {
            return;
        }
        if let Some(m) = liquid_unterminated(t) {
            self.push(invalid(step, field, &format!("Liquid syntax error: {m}")));
            return;
        }
        // A tag Ruby Liquid does not have [V stress 11-23, fixtures/stress/l7-runcode/runs/v04-fields.save.json:
        // "Unknown tag 'frobnicate'"].
        let tag = regex::Regex::new(r"\{%-?\s*([A-Za-z_]\w*)").expect("a valid pattern");
        if let Some(c) = tag.captures_iter(t).find(|c| !LIQUID_TAGS.contains(&&c[1])) {
            self.push(invalid(step, field, &format!("Liquid syntax error: Unknown tag '{}'", &c[1])));
            return;
        }
        match crate::liquid::free_names(t) {
            Ok(found) => {
                for f in found.iter().filter(|f| !roots.contains(*f)) {
                    self.push(name_err(step, field, f));
                }
            }
            // Flowcal's parse refusal in the store's words: a block never closed, a stray end tag [V v04-fields.save.json,
            // v05-branches.save.json: `{% if %}` and `{% endif %}`; other blocks I]; anything else in Flowcal's words [I].
            Err(e) if !e.is_not_covered() => {
                let m = e.message();
                let open = regex::Regex::new(r"^Liquid: \{% (\w+) %\} without \{% end\w+ %\}$").expect("a valid pattern");
                let stray = regex::Regex::new(r"^Liquid: unexpected \{% (\w+) %\}$").expect("a valid pattern");
                let why = if let Some(c) = open.captures(m) {
                    format!("'{}' tag was never closed", &c[1])
                } else if let Some(c) = stray.captures(m) {
                    format!("Unknown tag '{}'", &c[1])
                } else {
                    m.to_string()
                };
                self.push(invalid(step, field, &format!("Liquid syntax error: {why}")));
                return;
            }
            Err(_) => return,
        }
        // A filter the store does not have [V stress 11-23, l2-liquid s1b (pluralize, handleize, money, camelize),
        // v04-fields.save.json (nosuchfilter)]; a filter Flowcal lacks and the store was not asked about fails the run
        // "not covered" instead [I].
        let filt = regex::Regex::new(r"\|\s*([A-Za-z_]\w*)").expect("a valid pattern");
        let tags = regex::Regex::new(r"(?s)\{[{%](.*?)[%}]\}").expect("a valid pattern");
        if let Some(name) = tags.captures_iter(t).flat_map(|c| filt.captures_iter(&strip_quotes(&c[1])).map(|f| f[1].to_string()).collect::<Vec<_>>()).find(|n| crate::liquid::UNKNOWN_TO_FLOW.contains(&n.as_str())) {
            self.push(invalid(step, field, &format!("Liquid error: unknown filter '{name}'")));
        }
        // Paths inside the tags and outputs.
        let tags = regex::Regex::new(r"(?s)\{[{%](.*?)[%}]\}").expect("a valid pattern");
        let typed: Vec<String> = self.typed(roots).into_iter().cloned().collect();
        let names: Vec<&String> = typed.iter().collect();
        let mut found = vec![];
        for c in tags.captures_iter(t) {
            found.extend(paths_in(&c[1], &names));
        }
        // A Run code output read by a later step, typed by that step's `type Output` [V stress 11-23,
        // c03-syntax-save.save.json (`runCode.nope`: a field Output lacks), v02-schema-refs.save.json (a DateTime and
        // a Decimal field, and a step whose schema has no Output, do not resolve)]; JSON and custom types not judged [I].
        let rc: Vec<&String> = self.runcode_schemas.keys().filter(|k| roots.contains(*k)).collect();
        let mut rc_paths = vec![];
        for c in tags.captures_iter(t) {
            rc_paths.extend(paths_in(&c[1], &rc));
        }
        for p in rc_paths.into_iter().filter(|p| p.len() > 1) {
            let whole = format!("{}.{}", p[0], p[1]);
            match crate::runcode::parse_sdl(&self.runcode_schemas[&p[0]]) {
                Err(_) => self.push(name_err(step, field, &whole)),
                Ok(types) => {
                    let out = types.iter().find(|(n, _)| n == "Output").map(|(_, f)| f.clone()).unwrap_or_default();
                    match out.iter().find(|(n, _)| *n == p[1]) {
                        None => self.push(invalid(step, field, &format!("\"{}\" is invalid. Replace this variable.", p[1]))),
                        Some((_, ty)) if matches!(ty.trim_matches(|c| c == '[' || c == ']' || c == '!'), "DateTime" | "Decimal") => self.push(name_err(step, field, &whole)),
                        _ => {}
                    }
                }
            }
        }
        for p in found {
            if self.runcode_schemas.contains_key(&p[0]) {
                continue;
            }
            let segs: Vec<&str> = p.iter().map(String::as_str).collect();
            match judge(&self.types_of[&p[0]], &segs) {
                Judged::NameRes(path) => self.push(name_err(step, field, &path)),
                Judged::Missing(seg, _) => self.push(invalid(step, field, &format!("\"{seg}\" is invalid. Replace this variable."))),
                _ => {}
            }
        }
        // An object or a list printed [V wave 6, save-probes.json liq-json, liq-json-shop,
        // trig-customer_payment_method_*].
        for p in printed_paths(t) {
            let segs = paths_in(&p, &names);
            let Some(segs) = segs.first().filter(|s| s.len() == p.replace('[', ".").split('.').filter(|x| !x.is_empty()).count()) else { continue };
            let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
            if judge(&self.types_of[&segs[0]], &refs) == Judged::Complex {
                self.push(err("CONFIG_FIELD_NON_PRIMITIVE_ERROR", Some(step), Some(field), NON_PRIMITIVE.into()));
            }
        }
    }

    /// A condition: blank and unknown names refuse the save; a typed path through a field its type lacks too [I].
    fn condition(&mut self, step: &Step, roots: &BTreeSet<String>) {
        let src = match crate::condition::condition_source(step.field("condition").unwrap_or(&Value::Null)) {
            Ok(s) => s,
            Err(e) if !e.is_not_covered() => return self.push(err("CONDITION_INVALID", Some(&step.id), Some("condition"), e.message().to_string())),
            Err(_) => return,
        };
        if src.trim().is_empty() {
            return self.refuse("STEP_CONDITION_EMPTY", format!("An automation step condition can't be blank. Step '{}': condition must not be blank.", step.id));
        }
        // A comparison left without its value is a blank the merchant fills: a required field's answer [V val-required for
        // a field; I for a condition value: the store's answer to such a draft not read].
        if crate::condition::blank_values(&src) > 0 {
            return self.push(invalid(&step.id, "condition", "This field is required"));
        }
        // A condition Flowcal cannot parse (an unknown operator `includes?`) and a negation `!( … )` are the store's
        // syntax error, at column 1 both times seen [V stress 11-23, fixtures/stress/l7-runcode/runs/
        // v05a-condition-includes.save.json; L1 writes log 00:55:04Z, `!(order.poNumber == 'zz')`]; the column of
        // other syntax errors not probed [I]. A parse failure is never taken as ok.
        let syntax = format!("An automation condition contains an invalid value. Step '{}': Syntax error at line 1, column 1: {}", step.id, src.trim());
        let names = match crate::condition::roots(&src) {
            Ok(n) => n,
            Err(e) if !e.is_not_covered() => return self.push(err("CONDITION_INVALID", Some(&step.id), Some("condition"), e.message().to_string())),
            Err(_) => return self.refuse("INVALID_CONDITION_VALUE", syntax),
        };
        let not_found = |seg: &str, path: &str| format!("An automation condition contains an invalid value. Step '{}': Field {seg} not found in path: {path}", step.id);
        for name in names.iter().filter(|n| !roots.contains(*n)) {
            let path = paths_in(&src, &[name]).first().map(|p| p.join(".")).unwrap_or_else(|| name.clone());
            return self.refuse("INVALID_CONDITION_VALUE", not_found(name, &path));
        }
        let typed: Vec<String> = self.typed(roots).into_iter().cloned().collect();
        let names: Vec<&String> = typed.iter().collect();
        for p in paths_in(&src, &names) {
            let segs: Vec<&str> = p.iter().map(String::as_str).collect();
            // `__typename` on a union or interface field (a type the pinned catalogue names but does not hold as an
            // object) is refused in a condition: "Field __typename not found in path: order.purchasingEntity.__typename"
            // [V stress 11-23, l1-conditions M2, the save of the first P2 attempt].
            if let Some(i) = segs.iter().position(|s| *s == "__typename").filter(|i| *i > 1) {
                let types = admin_types();
                let mut ty = self.types_of[&p[0]].trim_matches(|c| c == '[' || c == ']' || c == '!').to_string();
                for s in &segs[1..i] {
                    match types.get(&ty).and_then(|t| t.get(*s)).and_then(Value::as_str) {
                        Some(next) => ty = connection_node(next.trim_matches(|c| c == '[' || c == ']' || c == '!')),
                        None => {
                            ty.clear();
                            break;
                        }
                    }
                }
                if !ty.is_empty() && types.get(&ty).is_none() && !SCALARS.contains(&ty.as_str()) {
                    return self.refuse("INVALID_CONDITION_VALUE", not_found("__typename", &segs[..=i].join(".")));
                }
            }
            match judge(&self.types_of[&p[0]], &segs) {
                Judged::NameRes(path) | Judged::Missing(_, path) => {
                    let seg = path.rsplit('.').next().unwrap_or("").to_string();
                    return self.refuse("INVALID_CONDITION_VALUE", not_found(&seg, &path));
                }
                _ => {}
            }
        }
        let Ok((cmps, negates)) = crate::condition::comparisons(&src) else { return };
        if negates {
            return self.refuse("INVALID_CONDITION_VALUE", syntax);
        }
        // A String's operators, and a String compared with a Boolean [V stress 11-23, L1 writes log 00:52:24Z
        // (`runCode.blank nil?`), 00:57:25Z (`order.vipFlag.value == true`)]. Other scalar types' tables, a String
        // against a number and the list operators' CONDITION_TYPE_ERROR are not modelled [I].
        for c in cmps {
            let Some(lhs) = c.lhs else { continue };
            // `x.email != ''`: a draft error naming the field [V stress 11-23, fixtures/stress/l6-time/runs/save/
            // loop-wait-behind-condition.json]; `== ''` and a field name of several words not seen [I].
            if c.op == "!=" && c.rhs == Some(Value::String(String::new())) {
                let last = lhs.rsplit('.').next().unwrap_or("");
                let mut name: String = last.chars().take(1).flat_map(char::to_uppercase).collect();
                name.push_str(&last[last.chars().next().map_or(0, char::len_utf8)..]);
                self.push(err("CONDITION_NOT_EMPTY", Some(&step.id), None, format!("Enter a value in the automation condition. {name} is required. Select the \"Empty or does not exist\" operator to check for blank values")));
                continue;
            }
            let segs: Vec<&str> = lhs.split('.').collect();
            let Some(raw) = self.types_of.get(segs[0]).filter(|_| roots.contains(segs[0])) else { continue };
            if path_type(raw, &segs).as_deref() != Some("String") {
                continue;
            }
            let prefix = format!("An automation condition contains an invalid value. Step '{}':", step.id);
            if !STRING_OPS.contains(&c.op.as_str()) {
                return self.refuse("INVALID_CONDITION_VALUE", format!("{prefix} Operator '{}' is not supported for type String (string). Path '{lhs}' resolves to String. Operators allowed for string: {}.", c.op, STRING_OPS.join(", ")));
            }
            if let Some(Value::Bool(b)) = c.rhs {
                return self.refuse("INVALID_CONDITION_VALUE", format!("{prefix} Type mismatch in '{lhs} {} {b}': '{lhs}' is String (string), but the right-hand value {b} is Boolean (boolean). The operator '{}' requires both sides to be the same type.", c.op, c.op));
            }
        }
    }

    /// Run code's script, input query and output schema as the save judges them [V stress 11-23,
    /// fixtures/stress/l7-runcode/runs/c03-syntax-save.save.json, c07-input-save.save.json,
    /// v03-input-alias-args.save.json]. The lint findings are `js_lint`'s (field_rules).
    fn runcode(&mut self, step: &Step, roots: &BTreeSet<String>) {
        let text = |f: &str| step.field(f).and_then(Value::as_str).unwrap_or("").to_string();
        let js = |m: &str| err("CONFIG_FIELD_JAVASCRIPT_ERROR", Some(&step.id), Some("script"), format!("{JAVASCRIPT} {m}"));
        let script = text("script");
        if !script.trim().is_empty() {
            let code = strip_js(&script);
            if let Some(m) = js_parse_error(&script) {
                self.push(js(&format!("Parsing error: {m}")));
            } else if regex::Regex::new(r"export\s+default\s+async\b").expect("a valid pattern").is_match(&code) {
                self.push(js("Unexpected use of 'async'"));
            } else if !regex::Regex::new(r"export\s+default\b").expect("a valid pattern").is_match(&code) {
                self.push(js("This module must have a default export that is a function declaration or a function expression."));
                // `function main` neither exported nor called [V c03 step 8; `export function main` (step 9) not].
                let decl = regex::Regex::new(r"(^|[^\w.])function\s+main\s*\(").expect("a valid pattern");
                if decl.is_match(&code) && !regex::Regex::new(r"export\s+function\s+main\b").expect("a valid pattern").is_match(&code) && code.matches("main").count() == 1 {
                    self.push(js("'main' is defined but never used."));
                }
            }
        }
        let schema = text("output_schema");
        if schema.matches('{').count() > schema.matches('}').count() {
            self.push(err("CONFIG_FIELD_GRAPHQL_SCHEMA_ERROR", Some(&step.id), Some("output_schema"), "This configuration field references data that isn't available in the Admin API schema. Unexpected end of document. Did you forget to add a closing bracket?".into()));
        }
        let q = |m: String| err("CONFIG_FIELD_GRAPHQL_QUERY_ERROR", Some(&step.id), Some("input"), format!("This configuration field contains an invalid Admin API query. {m}"));
        let input = text("input");
        if input.matches('{').count() > input.matches('}').count() {
            return self.push(q("Unexpected end of document. Did you forget to add a closing bracket?".into()));
        }
        let Ok(fields) = crate::graphql::parse_run_code_input(&input) else { return };
        let mut found = vec![];
        for f in &fields {
            if f.name.starts_with("__") || f.name.is_empty() {
                continue;
            }
            if !roots.contains(&f.name) && !self.types_of.contains_key(&f.name) {
                found.push(format!("Field '{}' doesn't exist on type 'Query'", f.name));
                continue;
            }
            let Some(raw) = self.types_of.get(&f.name).filter(|_| roots.contains(&f.name)) else { continue };
            let ty = connection_node(raw.trim_matches(|c| c == '[' || c == ']' || c == '!'));
            input_fields(&ty, f.sub.as_deref().unwrap_or(&[]), &mut found);
        }
        for m in found {
            self.errors.push(q(m));
        }
    }

    fn walk(&mut self, si: usize, roots: &BTreeSet<String>) {
        let wf = self.wf;
        if !self.seen.insert((si, roots.iter().cloned().collect())) {
            return;
        }
        let step = &wf.steps[si];
        if let Some(e) = api_call_errors(step) {
            self.push(e);
        }
        let is_runcode = step.task_id() == "shopify::flow::run_code";
        if is_runcode {
            self.runcode(step, roots);
        }
        if step.kind != "CONDITION" && step.kind != "FOREACH" && !is_runcode {
            for (field, v) in &step.fields {
                if field == "listpath" || field == "numberpath" {
                    continue;
                }
                let mut ts = vec![];
                texts(v, &mut ts);
                for t in ts {
                    self.liquid(&step.id, field, &t, roots);
                }
            }
        }
        // A list path (For each, Count; Sum's numberpath) names a list in scope.
        for key in ["listpath", "numberpath"] {
            if let Some(Value::String(path)) = step.field(key) {
                let r = path.trim().split('.').next().unwrap_or("").to_string();
                if !r.is_empty() && !roots.contains(&r) {
                    self.push(name_err(&step.id, key, &r));
                } else if let Some(raw) = self.types_of.get(&r).cloned() {
                    let segs: Vec<&str> = path.trim().split('.').collect();
                    match judge(&raw, &segs) {
                        Judged::NameRes(p) => self.push(name_err(&step.id, key, &p)),
                        Judged::Missing(seg, _) => self.push(invalid(&step.id, key, &format!("\"{seg}\" is invalid. Replace this variable."))),
                        _ => {}
                    }
                }
            }
        }
        if step.kind == "CONDITION" {
            self.condition(step, roots);
        }
        if step.kind == "FOREACH" {
            let path = step.field("listpath").and_then(Value::as_str).unwrap_or("");
            let mut inner = roots.clone();
            inner.insert(format!("{}Foreachitem", path.rsplit('.').next().unwrap_or("")));
            for s in wf.next(&step.id, "loop_body") {
                self.walk(s, &inner);
            }
            for s in wf.next(&step.id, "after") {
                self.walk(s, roots);
            }
            return;
        }
        let mut after = roots.clone();
        after.extend(crate::tasks::output_names(wf, step));
        // After a Wait only the trigger's data is available: an earlier step's output (Get data, Count) and a For
        // each item are names that do not resolve [V stress 11-23, the lane's hand-back for wait-getdata-after
        // ("count", "getCustomerData"); fixtures/stress/l6-time/runs/save/loop-wait-direct.json
        // ("getCustomerDataForeachitem")]; every other step's output taken the same [I].
        if is_wait(step) {
            after = self.base.clone();
        }
        let ports: &[&str] = if step.kind == "CONDITION" { &["true", "false"] } else { &["output"] };
        for p in ports {
            for s in wf.next(&step.id, p) {
                self.walk(s, &after);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Run code's input query and script parse

/// The input query's fields below a root of type `ty`, against the pinned Admin types: a field the type lacks (a
/// connection reads as its nodes, so `nodes`/`edges` are such fields) with GraphQL-Ruby's suggestion, an argument
/// on a list, an alias below the top level, an object without selections [V stress 11-23, c07-input-save.save.json,
/// v03-input-alias-args.save.json]. A type the file does not hold is not judged.
fn input_fields(ty: &str, fields: &[crate::graphql::Field], out: &mut Vec<String>) {
    let types = admin_types();
    let Some(known) = types.get(ty).and_then(Value::as_object) else { return };
    for f in fields {
        if f.name.starts_with("__") || f.name.is_empty() {
            continue;
        }
        let shown = if f.alias.is_empty() { &f.name } else { &f.alias };
        if !f.alias.is_empty() && f.alias != f.name {
            out.push("Aliases are only allowed on top-level query fields".into());
        }
        // A metafield variable on its owner, a Metaobject's fields (its definition's), and `InventoryLevel.available`
        // (gone from the pinned Admin version, read by Flow's own templates) are not judged [V Flow's templates; I].
        let patched = PATCHED.with(|p| p.borrow().iter().any(|(owner, handle)| owner == ty && *handle == f.name));
        if patched || ty == "Metaobject" || (ty == "InventoryLevel" && f.name == "available") {
            continue;
        }
        let Some(next) = known.get(&f.name).and_then(Value::as_str) else {
            // Ruby's DidYouMean: within ceil(len / 4) edits [I: the threshold; V for `nope` -> `note`].
            let limit = f.name.chars().count().div_ceil(4);
            let best = known.keys().map(|k| (levenshtein(k, &f.name), k)).filter(|(d, _)| *d <= limit).min();
            let hint = best.map(|(_, k)| format!(" (Did you mean `{k}`?)")).unwrap_or_default();
            out.push(format!("Field '{}' doesn't exist on type '{ty}'{hint}", f.name));
            continue;
        };
        if next.ends_with("Connection") {
            for a in f.args.keys() {
                out.push(format!("Field '{shown}' doesn't accept argument '{a}'"));
            }
        }
        let node = connection_node(next);
        match &f.sub {
            Some(sub) => input_fields(&node, sub, out),
            None if types.get(next).is_some() && !next.ends_with("Connection") => {
                out.push(format!("Field must have selections (field '{}' returns {next} but has no selections. Did you mean '{} {{ ... }}'?)", f.name, f.name));
            }
            None => {}
        }
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The script compiled as a module by the QuickJS the crate embeds, never run: its syntax error as ESLint words it
/// when the token is known ("Unexpected token ;" [V c03 step 5]), else QuickJS's own text [I].
fn js_parse_error(script: &str) -> Option<String> {
    let rt = rquickjs::Runtime::new().ok()?;
    let ctx = rquickjs::Context::full(&rt).ok()?;
    ctx.with(|ctx| {
        let r = rquickjs::Module::declare(ctx.clone(), "flow.js", script.to_string());
        let e = match r {
            Ok(_) => return None,
            Err(_) => ctx.catch(),
        };
        let o = e.as_object()?;
        let message: String = o.get("message").ok()?;
        let stack: String = o.get("stack").unwrap_or_default();
        // "at flow.js:2:37": the token there.
        let at = regex::Regex::new(r"flow\.js:(\d+):(\d+)").expect("a valid pattern");
        let token = at.captures(&stack).and_then(|c| {
            let (l, col): (usize, usize) = (c[1].parse().ok()?, c[2].parse().ok()?);
            let line = script.lines().nth(l.checked_sub(1)?)?;
            let ch = line.chars().nth(col.checked_sub(1)?)?;
            (!ch.is_alphanumeric() && !ch.is_whitespace()).then(|| ch.to_string())
        });
        Some(match token {
            Some(t) => format!("Unexpected token {t}"),
            None => message,
        })
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Run code's lint

/// The script with its strings, template texts and comments blanked (a template's `${ }` kept as code).
fn strip_js(src: &str) -> String {
    #[derive(Clone, Copy)]
    enum S {
        Code,
        Line,
        Block,
        Str(char),
        Tmpl,
    }
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let (mut st, mut i, mut braces, mut tmpl) = (S::Code, 0usize, 0usize, Vec::<usize>::new());
    while i < c.len() {
        let (ch, nx) = (c[i], c.get(i + 1).copied().unwrap_or('\0'));
        let blank = |ch: char| if ch == '\n' { '\n' } else { ' ' };
        match st {
            S::Code => match ch {
                '/' if nx == '/' => {
                    st = S::Line;
                    out.push(' ');
                }
                '/' if nx == '*' => {
                    st = S::Block;
                    out.push_str("  ");
                    i += 1;
                }
                '"' | '\'' => {
                    st = S::Str(ch);
                    out.push(' ');
                }
                '`' => {
                    st = S::Tmpl;
                    out.push(' ');
                }
                '{' => {
                    braces += 1;
                    out.push(ch);
                }
                '}' if tmpl.last() == Some(&braces) => {
                    tmpl.pop();
                    st = S::Tmpl;
                    out.push(' ');
                }
                '}' => {
                    braces = braces.saturating_sub(1);
                    out.push(ch);
                }
                _ => out.push(ch),
            },
            S::Line => {
                if ch == '\n' {
                    st = S::Code;
                }
                out.push(blank(ch));
            }
            S::Block => {
                if ch == '*' && nx == '/' {
                    st = S::Code;
                    out.push_str("  ");
                    i += 1;
                } else {
                    out.push(blank(ch));
                }
            }
            S::Str(q) => {
                if ch == '\\' {
                    out.push(' ');
                    out.push(blank(nx));
                    i += 1;
                } else {
                    if ch == q || ch == '\n' {
                        st = S::Code;
                    }
                    out.push(blank(ch));
                }
            }
            S::Tmpl => {
                if ch == '\\' {
                    out.push(' ');
                    out.push(blank(nx));
                    i += 1;
                } else if ch == '`' {
                    st = S::Code;
                    out.push(' ');
                } else if ch == '$' && nx == '{' {
                    tmpl.push(braces);
                    st = S::Code;
                    out.push_str("  ");
                    i += 1;
                } else {
                    out.push(blank(ch));
                }
            }
        }
        i += 1;
    }
    out
}

/// Run code's editor lint, the findings the store reported [V wave 6, save-probes.json rc-*; the corrected scripts of
/// save-probes-2.json saved clean]: main's parameter never read ("'input' is defined but never used."), a `let`/`var`
/// /`const` local only ever written ("'i' is assigned a value but never used.", `i++;` as a statement is a write),
/// and any reference to `fetch` (`typeof fetch` included). Conservative: a name read anywhere counts as used, a
/// destructured parameter or declaration is not judged; other lint rules are not known [I].
fn js_lint(script: &str) -> Vec<String> {
    let code = strip_js(script);
    let ident = regex::Regex::new(r"[A-Za-z_$][\w$]*").expect("a valid pattern");
    // (start, end) of every identifier that is not a property (`a.b`'s b).
    let ids: Vec<(usize, usize)> = ident.find_iter(&code).filter(|m| !code[..m.start()].trim_end().ends_with('.') || code[..m.start()].trim_end().ends_with("...")).map(|m| (m.start(), m.end())).collect();
    let code = code.as_str();
    let uses = |name: &str| -> Vec<(usize, usize)> { ids.iter().filter(|(s, e)| &code[*s..*e] == name).copied().collect() };
    let mut out = vec![];
    let main = regex::Regex::new(r"function\s+main\s*\(\s*([A-Za-z_$][\w$]*)\s*\)").expect("a valid pattern");
    if let Some(c) = main.captures(&code) {
        let m = c.get(1).expect("the group");
        if uses(m.as_str()).into_iter().all(|(s, _)| s == m.start()) {
            out.push(format!("'{}' is defined but never used.", m.as_str()));
        }
    }
    let decl = regex::Regex::new(r"\b(?:let|var|const)\s+([A-Za-z_$][\w$]*)\s*=[^=>]").expect("a valid pattern");
    let starts_statement = |s: usize| {
        let before = code[..s].trim_end();
        before.is_empty() || before.ends_with([';', '{', '}'])
    };
    for c in decl.captures_iter(&code) {
        let m = c.get(1).expect("the group");
        let write_only = uses(m.as_str()).into_iter().filter(|(s, _)| *s != m.start()).all(|(s, e)| {
            let after = code[e..].trim_start();
            let before = code[..s].trim_end();
            let ends_statement = |rest: &str| rest.is_empty() || rest.starts_with([';', '}']);
            // `i++;` `i--;`
            (starts_statement(s) && (after.starts_with("++") || after.starts_with("--")) && ends_statement(after[2..].trim_start()))
                // `++i;`
                || ((before.ends_with("++") || before.ends_with("--")) && starts_statement(before.len() - 2) && ends_statement(after))
                // `i = ...;` `i += ...;`
                || (starts_statement(s) && {
                    let a = after.trim_start_matches(['+', '-', '*', '/', '%']);
                    a.starts_with('=') && !a.starts_with("==") && !a.starts_with("=>")
                })
        });
        if write_only {
            out.push(format!("'{}' is assigned a value but never used.", m.as_str()));
        }
    }
    if !uses("fetch").is_empty() {
        out.push("Unexpected use of 'fetch'. \"fetch\" is not supported in the `Run code` action.".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_lint_reports_the_stores_findings() {
        assert_eq!(js_lint("export default function main(input) {\n  return { message: 42 };\n}"), vec!["'input' is defined but never used."]);
        assert_eq!(js_lint("export default function main(input) {\n  let i = 0;\n  while (true) { i++; }\n}"), vec!["'input' is defined but never used.", "'i' is assigned a value but never used."]);
        assert_eq!(js_lint("export default function main(input) {\n  let i = 0;\n  while (input.shop.name) { i++; }\n  return { message: String(i) };\n}"), Vec::<String>::new());
        let f = js_lint("export default function main(input) {\n  const r = [input.x, typeof fetch, 'fetch'];\n  return { message: r.join('|') };\n}");
        assert_eq!(f, vec!["Unexpected use of 'fetch'. \"fetch\" is not supported in the `Run code` action."]);
        assert!(js_lint("export default function main(input) {\n  // input unused? no\n  return { message: `${input.shop.name}` };\n}").is_empty());
    }

    #[test]
    fn unterminated_liquid() {
        assert_eq!(liquid_unterminated("{{ customer.email ").as_deref(), Some(r"Variable '{{' was not properly terminated with regexp: /\}\}/"));
        assert_eq!(liquid_unterminated("{{ a } b").as_deref(), Some(r"Variable '{{ a }' was not properly terminated with regexp: /\}\}/"));
        assert_eq!(liquid_unterminated("{% if x %}{{ y }}{% endif %} {"), None);
    }

    #[test]
    fn judged_paths() {
        assert_eq!(judge("Customer!", &["customer", "tags", "size"]), Judged::NameRes("customer.tags.size".into()));
        assert_eq!(judge("Customer!", &["customer", "nope"]), Judged::Missing("nope".into(), "customer.nope".into()));
        assert_eq!(judge("Customer!", &["customer"]), Judged::Complex);
        assert_eq!(judge("Shop!", &["shop", "billingAddress"]), Judged::Complex);
        assert_eq!(judge("Shop!", &["shop", "name"]), Judged::Unknown);
        assert_eq!(judge("CustomerSubscribedEmailSourceName!", &["emailSubscriptionMethod", "id"]), Judged::NameRes("emailSubscriptionMethod.id".into()));
        assert_eq!(trigger_fields_ok(Some(&json!(r#"["product.variants.price"]"#)), "product"), (true, true));
        assert_eq!(trigger_fields_ok(Some(&json!(r#"["status"]"#)), "product"), (true, false));
        assert_eq!(trigger_fields_ok(Some(&json!(r#"["product.nosuchfield"]"#)), "product"), (true, false));
        assert_eq!(trigger_fields_ok(Some(&json!("[]")), "product"), (true, false));
        let six = r#"["product.title","product.tags","product.status","product.vendor","product.handle","product.productType"]"#;
        assert_eq!(trigger_fields_ok(Some(&json!(six)), "product"), (false, true));
    }

    /// a sample flow: the store saves and runs a postfix test with the editor's empty right side, `(o.note empty_or_nil? '')`;
    /// validate took it for a syntax error. Each postfix test, bare and with `''`, in the order-created fixture.
    #[test]
    fn a_postfix_test_with_the_stores_empty_right_side_validates() {
        let base = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/workflows/vip-lifetime.json")).unwrap();
        let old = "(order.customer.amountSpent.amount >= 1000.0)";
        assert!(base.contains(old));
        // `nil?` and `not_nil?` parse too, but a String's operators do not hold them: the type's refusal, not a syntax error.
        for op in ["nil?", "not_nil?"] {
            let v = validate_text(&base.replace(old, &format!("(order.note {op} '')"))).to_string();
            assert!(v.contains(&format!("Operator '{op}' is not supported for type String")), "{v}");
        }
        for op in ["empty_or_nil?", "not_empty_and_not_nil?"] {
            for c in [
                format!("(order.note {op} '')"),
                format!("(order.note {op})"),
                format!("((order.note {op} '') || (order.note not_include? 'GEOrderId'))"),
                format!("(order.lineItems any? |li| (li.sku {op} ''))"),
            ] {
                let v = validate_text(&base.replace(old, &c));
                assert!(v["structuralError"].is_null() && v["validationErrors"].as_array().is_some_and(Vec::is_empty), "{c}: {v}");
            }
        }
        // A non-empty right side is not seen in the store's form: still the syntax error [I].
        let v = validate_text(&base.replace(old, "(order.note empty_or_nil? 'x')"));
        assert!(v.to_string().contains("Syntax error at line 1, column 1"), "{v}");
    }
}
