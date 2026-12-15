//! A scenario: a store, the workflows on it, and a timeline of changes and trigger events (the format Node 0.1 set, kept):
//!   { "at": iso, "customerUpdate": { "id", "email" } }
//!   { "at": iso, "metafieldsSet": [ { ownerId, namespace, key, type, value } ] }
//!   { "at": iso, "orderCreate": { id, name, tags } }        fires every workflow on order_created, in list order
//!   { "at": iso, "schedule": true }                          fires every scheduled workflow with scheduledAt = at
//!   { "at": iso, "mutation": name, "variables": {...} }      runs the mutation on the store (Store::mutate), then
//!                                                            fires the workflows of every trigger it causes
//!                                                            (a trigger's `caused_by`) on the resource it answers
//!   { "at": iso, "trigger": task_id, "id": gid }             fires that trigger's workflows on the resource
//!   { "at": iso, "expect": { "<id>": { tags?, metafield?, note? }, "outbox": { count?, match?, contains? } } }
//!   { "at": iso }                                            the clock only: resumes the Waits due by then
//!   { "at": iso, "tick": true }                              advances the clock to `at` through every scheduled
//!                                                            workflow's `recurrence` (recurrence.rs): each
//!                                                            occurrence since the last tick (or the store's start
//!                                                            time) fires its workflow with scheduledAt = it, in time
//!                                                            order, the Waits due before it resuming first
//! Before each entry, every suspended run whose Wait is due at or before its time resumes, at the due time
//!   { "at": iso, "flowTriggerReceive": { "handle", "payload" } }   an app's trigger (tasks/appext.rs)
//! (engine::resume). The scenario's `http: [{ match, status, body }]` answers Send HTTP request (tasks/outbox.rs).

use crate::engine::{run, Mode};
use crate::parse::Workflow;
use crate::store::{FixtureStore, Store};
use crate::Result;
use serde_json::{json, Value};

/// Plays a scenario whose workflows are already parsed. `semantics` overrides the scenario's own.
pub fn play(sc: &Value, workflows: &[Workflow], semantics: Option<&str>) -> Result<Value> {
    let semantics = semantics.or_else(|| sc.get("semantics").and_then(Value::as_str));
    let mut store = FixtureStore::new(sc.get("store").unwrap_or(&json!({})), semantics)?;
    play_on(sc, workflows, &mut store)
}

/// Plays a scenario on any store behind the seam (the fixture store today, lsf later); the scenario's `store`
/// data is not read here: the store is already set up.
pub fn play_on(sc: &Value, workflows: &[Workflow], store: &mut dyn Store) -> Result<Value> {
    let mode = Mode::parse(sc.get("mode").and_then(Value::as_str))?;
    let mut runs = vec![];
    // The workflow of each run (an index into `workflows`), to resume a suspended run.
    let mut owners: Vec<usize> = vec![];
    let mut failures = vec![];
    crate::tasks::outbox::set_http(sc.get("http").unwrap_or(&Value::Null));
    crate::tasks::batches::set_batches(sc.get("fulfillmentOrderBatches").unwrap_or(&Value::Null));
    // The last time schedules were ticked: the store's clock at the start.
    // The writes already answered by their triggers (cascade), and what the cascade has to say.
    let mut seen_writes = store.writes().len();
    let mut warnings: Vec<Value> = vec![];
    let mut receipts: Vec<Value> = vec![];
    let mut last_tick = crate::time::parse(&store.now()).unwrap_or(0);
    for ev in sc.get("timeline").and_then(Value::as_array).into_iter().flatten() {
        let at = ev.get("at").cloned().unwrap_or(Value::Null);
        let at_s = at.as_str().unwrap_or("").to_string();
        if ev.get("tick").is_some_and(|t| t == &Value::Bool(true)) {
            let to = crate::time::parse(&at_s).unwrap_or(last_tick);
            let mut due: Vec<(i64, usize)> = vec![];
            for (i, w) in workflows.iter().enumerate().filter(|(_, w)| w.trigger().task_id() == "shopify::flow::scheduled_time") {
                due.extend(crate::recurrence::due(w.trigger().field("recurrence"), last_tick, to)?.into_iter().map(|t| (t, i)));
            }
            due.sort();
            for (t, i) in due {
                let ts = crate::time::format(t);
                resume_due(&mut runs, &owners, workflows, &ts, store, mode)?;
                store.set_now(&ts);
                runs.push(with_at(&json!(ts), run(&workflows[i], &json!({ "scheduledAt": ts }), &mut *store, mode)?));
                owners.push(i);
            }
            last_tick = last_tick.max(to);
        }
        resume_due(&mut runs, &owners, workflows, &at_s, store, mode)?;
        store.set_now(&at_s);
        if let Some(u) = ev.get("customerUpdate") {
            store.customer_update(u)?;
        }
        if let Some(Value::Array(items)) = ev.get("metafieldsSet") {
            store.metafields_set(items)?;
        }
        if let Some(o) = ev.get("orderCreate") {
            let order = store.order_create(o)?;
            // The store's answer holds a fixed field set (LsfStore's ORDER_FIELDS); each workflow also gets the
            // fields it reads, loaded by id as a `trigger` entry does, every one before the first run (the snapshot
            // rule). A load the store cannot answer keeps the answer as it is (happy-moth-tw9m 2026-11-23: on lsf,
            // `currentSubtotalLineItemsQuantity` was null).
            let id = order.get("id").and_then(Value::as_str).map(str::to_string);
            let mut opened = vec![];
            for (i, w) in workflows.iter().enumerate().filter(|(_, w)| w.trigger().task_id() == "shopify::admin::order_created") {
                let mut o = order.clone();
                if let (Some(id), Value::Object(m)) = (&id, &mut o) {
                    if let Ok(Value::Object(l)) = crate::tasks::load::resource(&mut *store, w, "order", "Order", id) {
                        m.extend(l);
                    }
                }
                opened.push((i, o));
            }
            for (i, o) in opened {
                runs.push(with_at(&at, run(&workflows[i], &json!({ "order": o, "at": at }), &mut *store, mode)?));
                owners.push(i);
            }
        }
        if let Some(name) = ev.get("mutation").and_then(Value::as_str) {
            let vars = ev.get("variables").cloned().unwrap_or(json!({}));
            let caused = crate::tasks::registry().caused_by(name);
            let key_of = |t: &str| crate::tasks::registry().get(t).and_then(|h| h.env_key()).unwrap_or("");
            // The resource each caused trigger answers, as the store held it before the mutation (an Updated trigger
            // compares its watched fields' values, triggers/updated.rs): found by the id the variables give.
            let before: Vec<Option<Value>> = caused
                .iter()
                .map(|t| {
                    let k = key_of(t);
                    let id = [vars.get("id"), vars.pointer("/input/id"), vars.get(k).and_then(|r| r.get("id")), vars.get(format!("{k}Id").as_str())].into_iter().flatten().find_map(Value::as_str);
                    id.and_then(|id| store.find(id).ok()).filter(Value::is_object).map(|b| with_written_variants(store, b, &vars))
                })
                .collect();
            let answer = store.mutate(name, &vars)?;
            crate::tasks::user_errors(name, &answer)?;
            for (trigger, before) in caused.into_iter().zip(before) {
                if let Some(id) = answer.get(key_of(trigger)).and_then(|r| r.get("id")).and_then(Value::as_str) {
                    let mut cause = json!({ "mutation": name, "variables": vars });
                    if let (Some(b), Some(a)) = (before, store.find(id).ok().filter(Value::is_object).map(|a| with_written_variants(store, a, &vars))) {
                        cause["before"] = b;
                        cause["after"] = a;
                    }
                    fire(&mut runs, &mut owners, workflows, trigger, &json!({ "id": id, "at": at, "cause": cause }), store, mode)?;
                }
            }
        }
        if let Some(trigger) = ev.get("trigger").and_then(Value::as_str) {
            // The entry's other keys are the trigger's own fields (`orderRiskLevel`, `tags`, `oldStatus`), passed in the
            // event beside the id (l3-orders H3) [V wave 6 trig-order_risk_analyzed: orderRiskLevel from the event].
            let mut e = ev.as_object().cloned().unwrap_or_default();
            for k in ["trigger", "expect", "mutation", "variables", "orderCreate", "customerUpdate", "metafieldsSet", "schedule"] {
                e.remove(k);
            }
            e.insert("id".into(), ev.get("id").cloned().unwrap_or(Value::Null));
            e.insert("at".into(), at.clone());
            fire(&mut runs, &mut owners, workflows, trigger, &Value::Object(e), store, mode)?;
        }
        if let Some(r) = ev.get("flowTriggerReceive") {
            let handle = r.get("handle").and_then(Value::as_str).unwrap_or("");
            let payload = r.get("payload").cloned().unwrap_or_else(|| json!({}));
            let (ids, mut e, user_errors) = crate::tasks::appext::receive(handle, &payload);
            if user_errors.is_empty() {
                e["at"] = at.clone();
                for id in ids {
                    fire(&mut runs, &mut owners, workflows, &id, &e, store, mode)?;
                }
            }
            receipts.push(json!({ "at": at, "handle": handle, "userErrors": user_errors }));
        }
        if ev.get("schedule").is_some_and(|s| s != &Value::Bool(false) && !s.is_null()) {
            for (i, w) in workflows.iter().enumerate().filter(|(_, w)| w.trigger().task_id() == "shopify::flow::scheduled_time") {
                runs.push(with_at(&at, run(w, &json!({ "scheduledAt": at }), &mut *store, mode)?));
                owners.push(i);
            }
        }
        seen_writes = cascade(&mut runs, &mut owners, workflows, seen_writes, store, mode, &mut warnings)?;
        if let Some(e) = ev.get("expect") {
            for expectation in expectations(e)? {
                let (id, w) = match expectation {
                    Expectation::Record(id, w) => (id, w),
                    Expectation::Outbox(assertion) => {
                        let entries = runs.iter().flat_map(|run| run["outbox"].as_array().into_iter().flatten());
                        let mut total = 0usize;
                        let mut count = 0;
                        for entry in entries {
                            total += 1;
                            if outbox_matches(entry, assertion) {
                                count += 1;
                            }
                        }
                        if assertion["count"].as_u64().map_or(count == 0, |n| count != n) {
                            failures.push(json!({ "at": at, "id": "outbox", "field": "outbox", "expected": assertion, "got": { "count": count, "total": total } }));
                        }
                        continue;
                    }
                };
                let r = store.find(id)?;
                if let Some(Value::Array(tags)) = w.get("tags") {
                    let sorted = |l: &[Value]| {
                        let mut v: Vec<String> = l.iter().map(crate::js_string).collect();
                        v.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                        v
                    };
                    let got = sorted(r.get("tags").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]));
                    let exp = sorted(tags);
                    if got != exp {
                        failures.push(json!({ "at": at, "id": id, "field": "tags", "expected": exp, "got": got }));
                    }
                }
                if let Some(note) = w.get("note") {
                    let got = &r["note"];
                    if got != note {
                        failures.push(json!({ "at": at, "id": id, "field": "note", "expected": note, "got": got }));
                    }
                }
                for (k, v) in w.get("metafield").and_then(Value::as_object).into_iter().flatten() {
                    let got = r.get("metafields").and_then(|m| m.get(k)).and_then(|m| m.get("value")).cloned().unwrap_or(Value::Null);
                    if &got != v {
                        failures.push(json!({ "at": at, "id": id, "field": k, "expected": v, "got": got }));
                    }
                }
            }
        }
    }
    let mut out = json!({ "semantics": store.semantics(), "runs": runs, "failures": failures, "endState": store.snapshot()?, "writes": store.writes() });
    if !warnings.is_empty() {
        out["warnings"] = Value::Array(warnings);
    }
    if !receipts.is_empty() {
        out["flowTriggerReceive"] = Value::Array(receipts);
    }
    // Fulfillment order batches, Flowcal's own model (tasks/batches.rs), when the scenario has any.
    let batches = crate::tasks::batches::batches();
    if !batches.is_empty() {
        out["fulfillmentOrderBatches"] = Value::Array(batches);
    }
    Ok(out)
}

pub enum Expectation<'a> {
    Record(&'a str, &'a Value),
    Outbox(&'a Value),
}

fn outbox_matches(entry: &Value, assertion: &Value) -> bool {
    let field = |path: &str| path.split('.').try_fold(entry, |v, key| v.get(key));
    assertion["match"].as_object().into_iter().flatten().all(|(k, v)| field(k) == Some(v))
        && assertion["contains"].as_object().into_iter().flatten().all(|(k, v)| {
            field(k).and_then(Value::as_str).is_some_and(|s| s.contains(v.as_str().expect("validated substring")))
        })
}

fn validate_outbox(w: &Value) -> Result<()> {
    let Some(o) = w.as_object().filter(|o| !o.is_empty()) else {
        return crate::error("scenario expect outbox: expected an object with count, match or contains");
    };
    for (k, v) in o {
        match k.as_str() {
            "count" if !v.is_u64() => return crate::error("scenario expect outbox: count must be a non-negative integer"),
            "match" if !v.is_object() => return crate::error("scenario expect outbox: match must be an object"),
            "contains" if !v.as_object().is_some_and(|m| m.values().all(Value::is_string)) => {
                return crate::error("scenario expect outbox: contains must be an object of strings");
            }
            "count" | "match" | "contains" => {}
            _ => return crate::error(format!("scenario expect outbox: unknown key {k:?} (count, match, contains)")),
        }
    }
    Ok(())
}

pub fn expectations(e: &Value) -> Result<Vec<Expectation<'_>>> {
    let mut items = vec![];
    match e {
        Value::Object(m) => {
            for (id, w) in m {
                items.push(if id == "outbox" { Expectation::Outbox(w) } else { Expectation::Record(id, w) });
            }
        }
        Value::Array(l) => {
            for x in l {
                if let Some(w) = x.get("outbox") {
                    if !x.as_object().is_some_and(|o| o.len() == 1) {
                        return crate::error("scenario expect: outbox must be the only key in its list item");
                    }
                    items.push(Expectation::Outbox(w));
                } else if let Some(id) = x.get("id").and_then(Value::as_str) {
                    items.push(Expectation::Record(id, x));
                } else {
                    return crate::error(format!("scenario expect: a list item needs an \"id\" or \"outbox\": {x}"));
                }
            }
        }
        x => return crate::error(format!("scenario expect: an object keyed by id or a list of {{ id, tags, metafield, note }} or {{ outbox }}, not {x}")),
    }
    for item in &items {
        let (id, w) = match item {
            Expectation::Record(id, w) => (id, w),
            Expectation::Outbox(w) => {
                validate_outbox(w)?;
                continue;
            }
        };
        let Some(o) = w.as_object() else {
            return crate::error(format!("scenario expect {id}: {{ tags?, metafield?, note? }}, not {w}"));
        };
        for k in o.keys() {
            match k.as_str() {
                "id" if e.is_array() => {}
                "tags" | "metafield" | "note" => {}
                _ => return crate::error(format!("scenario expect {id}: unknown key {k:?} (tags, metafield, note)")),
            }
        }
        if o.get("note").is_some_and(|v| !v.is_string() && !v.is_null()) {
            return crate::error(format!("scenario expect {id}: note must be a string or null"));
        }
        if let Some(tags) = o.get("tags") {
            if !tags.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
                return crate::error(format!("scenario expect {id}: tags must be an array of strings"));
            }
        }
        if let Some(m) = o.get("metafield") {
            let Some(fields) = m.as_object() else {
                return crate::error(format!("scenario expect {id}: metafield must be an object keyed by namespace.key"));
            };
            for key in fields.keys() {
                if !key.split_once('.').is_some_and(|(ns, k)| !ns.is_empty() && !k.is_empty() && !k.contains('.')) {
                    return crate::error(format!("scenario expect {id}: metafield key {key:?} must be namespace.key"));
                }
            }
        }
    }
    Ok(items)
}

#[test]
fn outbox_fields() {
    let entry = json!({"response": {"status": 200}, "body": "all good"});
    assert!(outbox_matches(&entry, &json!({"match": {"response.status": 200}, "contains": {"body": "good"}})));
    assert!(!outbox_matches(&entry, &json!({"match": {"response.status": "200"}})));
    assert!(!outbox_matches(&entry, &json!({"match": {"missing": null}})));
    assert!(!outbox_matches(&entry, &json!({"contains": {"response.status": "200"}})));
}

#[test]
fn expectation_shapes() {
    assert!(expectations(&json!({"order": {"note": null}, "outbox": {"count": 0}})).is_ok());
    assert!(expectations(&json!([{"id": "outbox", "note": "ok"}, {"outbox": {"match": {"response.status": 200}, "contains": {"body": "ok"}}}])).is_ok());
    for bad in [json!({"order": {"note": false}}), json!({"order": {"id": "x"}}), json!([{"id": "order", "outbox": {"count": 1}}]), json!([{"outbox": {"count": 1}, "tags": []}])] {
        assert!(expectations(&bad).is_err());
    }
    for w in [json!(null), json!({}), json!({"count": 1, "other": 2}), json!({"count": -1}), json!({"count": 0.5}), json!({"count": "1"}), json!({"match": []}), json!({"contains": null}), json!({"contains": {"body": 1}})] {
        assert!(expectations(&json!({"outbox": w})).is_err());
    }
    for tags in [json!("bulk-order"), json!(["vip", 3]), Value::Null] {
        assert!(expectations(&json!({"order": {"tags": tags}})).is_err());
    }
    for m in [json!([]), Value::Null, json!({"tier": null}), json!({"custom.": "gold"})] {
        assert!(expectations(&json!([{"id": "order", "metafield": m}])).is_err());
    }
    assert!(expectations(&json!({"order": {"tags": [], "metafield": {"custom.tier": "gold", "custom.old": null}}})).is_ok());
}

/// How deep writes may fire triggers that write again (a run's write → a trigger → its run's write → …). Flow's
/// own guard is not documented; past this depth the scenario stops cascading and says so in `warnings` [I].
pub const CASCADE_MAX: usize = 10;

/// The trigger events the store fires on its own for a write (wave 2 saw them in production, 2026-11-22
/// [V fixtures/oracle/wave2/prod/]): Flow's tag write and a customerCreate with tags fire customer_tags_added with
/// the added tags only; a productUpdate that changes the status fires product_status_updated with the old status.
/// Tags removed fire customer_tags_removed [I: by symmetry]. `{ trigger, event }` pairs, in write order.
/// A product before or after a variant write (`productVariantsBulkUpdate(productId, variants)`): its `variants` are the
/// written variants as the store holds them, so Product updated compares `variants.price` (triggers/updated.rs). A
/// store that cannot find a variant leaves the product as it is.
fn with_written_variants(store: &dyn Store, mut product: Value, vars: &Value) -> Value {
    let Some(list) = vars.get("variants").and_then(Value::as_array).filter(|_| vars.get("productId").is_some()) else { return product };
    let found: Option<Vec<Value>> = list.iter().map(|v| v.get("id").and_then(Value::as_str).and_then(|id| store.find(id).ok()).filter(Value::is_object)).collect();
    if let (Some(found), Value::Object(m)) = (found, &mut product) {
        m.insert("variants".into(), Value::Array(found));
    }
    product
}

pub fn events_of(w: &Value) -> Vec<(&'static str, Value)> {
    let at = w.get("at").cloned().unwrap_or(Value::Null);
    let id = w.get("id").and_then(Value::as_str).unwrap_or("");
    let ty = crate::store::gid_type(id).unwrap_or("");
    let nonempty = |v: Option<&Value>| v.and_then(Value::as_array).filter(|a| !a.is_empty()).cloned();
    let mut out = vec![];
    match (w.get("op").and_then(Value::as_str).unwrap_or(""), ty) {
        ("tagsAdd", "Customer") => {
            if let Some(tags) = nonempty(w.get("added").or(w.get("tags"))) {
                out.push(("shopify::admin::customer_tags_added", json!({ "id": id, "tags": tags, "at": at })));
                out.push(("shopify::admin::customer_changed", tags_changed(w, id, &at)));
            }
        }
        ("tagsRemove", "Customer") => {
            if let Some(tags) = nonempty(w.get("removed").or(w.get("tags"))) {
                out.push(("shopify::admin::customer_tags_removed", json!({ "id": id, "tags": tags, "at": at })));
                out.push(("shopify::admin::customer_changed", tags_changed(w, id, &at)));
            }
        }
        // The tags given at creation (the record's, or lsf's variables), not the customer's tags now.
        ("customerCreate", _) => {
            let tags = nonempty(w.get("tags").or_else(|| w.pointer("/vars/input/tags")));
            if let Some(tags) = tags {
                out.push(("shopify::admin::customer_tags_added", json!({ "id": id, "tags": tags, "at": at })));
            }
        }
        ("productUpdate", "Product") => {
            if let Some(old) = w.pointer("/old/status") {
                out.push(("shopify::admin::product_status_updated", json!({ "id": id, "oldStatus": old, "at": at })));
            }
        }
        _ => {}
    }
    out
}

/// Customer updated's event for a tag write: the tags before (`had`, when the write record keeps them) and after,
/// so the trigger compares its watched fields; without `had`, the write's keys stand in (updated.rs).
fn tags_changed(w: &Value, id: &str, at: &Value) -> Value {
    let op = w.get("op").and_then(Value::as_str).unwrap_or("");
    let mut cause = json!({ "mutation": op, "variables": { "id": id, "tags": w.get("tags").cloned().unwrap_or(json!([])) } });
    if let Some(Value::Array(had)) = w.get("had") {
        let delta: Vec<Value> = w.get(if op == "tagsAdd" { "added" } else { "removed" }).and_then(Value::as_array).cloned().unwrap_or_default();
        let after: Vec<Value> = if op == "tagsAdd" { had.iter().chain(delta.iter()).cloned().collect() } else { had.iter().filter(|t| !delta.contains(t)).cloned().collect() };
        cause["before"] = json!({ "id": id, "tags": had });
        cause["after"] = json!({ "id": id, "tags": after });
    }
    json!({ "id": id, "at": at, "cause": cause })
}

/// Fires the store's own events for every write since `from` (the writes' index), then for the writes those runs
/// made, down to CASCADE_MAX levels. Returns the new index.
fn cascade(runs: &mut Vec<Value>, owners: &mut Vec<usize>, workflows: &[Workflow], from: usize, store: &mut dyn Store, mode: Mode, warnings: &mut Vec<Value>) -> Result<usize> {
    let mut from = from;
    for depth in 0..=CASCADE_MAX {
        let writes = store.writes();
        let events: Vec<(&str, Value)> = writes[from.min(writes.len())..].iter().flat_map(events_of).collect();
        from = writes.len();
        if events.is_empty() {
            break;
        }
        if depth == CASCADE_MAX {
            // The loop named: the triggers still firing and the workflows they would run again.
            let mut looping: Vec<String> = vec![];
            for (trigger, _) in &events {
                for (i, w) in workflows.iter().enumerate().filter(|(_, w)| w.trigger().task_id() == *trigger) {
                    let name = w.name.as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("workflow #{}", i + 1), |n| format!("\"{n}\""));
                    let item = format!("{name} on {trigger}");
                    if !looping.contains(&item) {
                        looping.push(item);
                    }
                }
            }
            let what = if looping.is_empty() { String::new() } else { format!(": an endless loop, {} fired again by its own writes", looping.join(", ")) };
            warnings.push(json!(format!("cascade stopped after {CASCADE_MAX} levels of triggers fired by writes{what}")));
            break;
        }
        for (trigger, ev) in events {
            if workflows.iter().any(|w| w.trigger().task_id() == trigger) {
                fire(runs, owners, workflows, trigger, &ev, store, mode)?;
            }
        }
    }
    Ok(from)
}

/// Runs every workflow whose trigger is `trigger` on the event, in list order. Every workflow's resource is loaded
/// before the first one runs: each run reads the resource as it was at the trigger, never what an earlier workflow
/// wrote on the same event (the snapshot rule: fbe-A and fbe-B, two order-created flows, a development store 11-08; places
/// `flow.md`). The old `orderCreate` entry already gave every workflow the same order.
fn fire(runs: &mut Vec<Value>, owners: &mut Vec<usize>, workflows: &[Workflow], trigger: &str, event: &Value, store: &mut dyn Store, mode: Mode) -> Result<()> {
    let at = event.get("at").cloned().unwrap_or(Value::Null);
    let handler = crate::tasks::registry().get(trigger);
    let mut opened = vec![];
    // A mutation's `cause`: the trigger's own filter on the workflow's trigger config (Handler::fires).
    // An Updated trigger: the watched fields the mutation changed (none: no run), given to the run as
    // `fieldsChanged` (its step input's fields_changed).
    let changes = |w: &Workflow| match (handler, event.get("cause")) {
        (Some(h), Some(c)) => h.changes(w.trigger(), c),
        _ => None,
    };
    let fires = |w: &Workflow| match (handler, event.get("cause")) {
        (Some(h), Some(c)) => changes(w).map_or_else(|| h.fires(w.trigger(), c["mutation"].as_str().unwrap_or(""), &c["variables"]), |l| !l.is_empty()),
        _ => true,
    };
    // The store's shop domain, when it has a shop: every production run's trigger output names it (shop,
    // shopDomain) [V wave 6 prod, *.stepruns.json step 1].
    let domain = if event.get("shop").is_none() && event.get("shopDomain").is_none() {
        store.query("query { shop { myshopifyDomain } }", &json!({})).ok().and_then(|d| d.pointer("/shop/myshopifyDomain").cloned()).filter(|d| d.as_str().is_some_and(|s| !s.is_empty()))
    } else {
        None
    };
    for (i, w) in workflows.iter().enumerate().filter(|(_, w)| w.trigger().task_id() == trigger && fires(w)) {
        let mut ev = event.clone();
        if let Some(d) = &domain {
            ev["shop"] = json!({ "myshopifyDomain": d });
        }
        if let Some(l) = changes(w) {
            ev["fieldsChanged"] = json!(l);
        }
        if let (Some(h), Some(key)) = (handler, handler.and_then(|h| h.env_key())) {
            if let (Ok(Value::Object(env)), Value::Object(m)) = (h.open(event, &mut *store, w), &mut ev) {
                if env.contains_key(key) {
                    m.extend(env);
                }
            }
        }
        opened.push((i, ev));
    }
    for (i, ev) in opened {
        runs.push(with_at(&at, run(&workflows[i], &ev, &mut *store, mode)?));
        owners.push(i);
    }
    Ok(())
}

/// Resumes every suspended run whose Wait is due at or before `at` (the next event's time), earliest first, at its
/// due time; the rest of the run joins the run's entry: its trace, its outbox, its status, `resumed` (the times).
/// A Wait still due after the last event leaves its run SUSPENDED.
fn resume_due(runs: &mut [Value], owners: &[usize], workflows: &[Workflow], at: &str, store: &mut dyn Store, mode: Mode) -> Result<()> {
    let Some(now) = crate::time::parse(at) else { return Ok(()) };
    loop {
        let mut next: Option<(i64, usize, usize)> = None;
        for (ri, r) in runs.iter().enumerate() {
            for (wi, w) in r.get("suspended").and_then(Value::as_array).into_iter().flatten().enumerate() {
                let due = w.get("resumeAt").and_then(Value::as_str).and_then(crate::time::parse).unwrap_or(i64::MAX);
                if due <= now && next.is_none_or(|(d, _, _)| due < d) {
                    next = Some((due, ri, wi));
                }
            }
        }
        let Some((_, ri, wi)) = next else { return Ok(()) };
        let waiting = runs[ri]["suspended"].as_array_mut().expect("a list").remove(wi);
        let rest = crate::engine::resume(&workflows[owners[ri]], &waiting, store, mode)?;
        let r = &mut runs[ri];
        let step_id = waiting["stepId"].clone();
        if let Some(e) = r["trace"].as_array_mut().and_then(|t| t.iter_mut().find(|e| e["stepId"] == step_id && e["status"] == "WAITING")) {
            e["status"] = json!("SUCCEEDED");
        }
        for k in ["trace", "outbox", "warnings"] {
            let more = rest[k].as_array().cloned().unwrap_or_default();
            if let Some(list) = r[k].as_array_mut() {
                list.extend(more);
            }
        }
        for w in rest["suspended"].as_array().into_iter().flatten() {
            r["suspended"].as_array_mut().expect("a list").push(w.clone());
        }
        let resumed_at = waiting["resumeAt"].clone();
        match r.get_mut("resumed").and_then(Value::as_array_mut) {
            Some(l) => l.push(resumed_at),
            None => r["resumed"] = json!([resumed_at]),
        }
        // The same rule as a run without a Wait (engine::finish): a step failed by anything but a Fail workflow run
        // step makes a production run FAILED; any FAILED step means hasErrors [V wave 2 runs/fail.stepruns.json].
        let failed = r["status"] == "FAILED" || (rest["stepFailed"] == true && mode == Mode::Production);
        let open = r["suspended"].as_array().is_some_and(|s| !s.is_empty());
        r["status"] = json!(if failed { "FAILED" } else if open { "SUSPENDED" } else { "COMPLETED" });
        r["hasErrors"] = json!(r["hasErrors"] == true || rest["hasErrors"] == true);
        if !open {
            if let Value::Object(m) = r {
                m.remove("suspended");
            }
        }
    }
}

fn with_at(at: &Value, mut r: Value) -> Value {
    if let Value::Object(m) = &mut r {
        let mut out = serde_json::Map::new();
        out.insert("at".into(), at.clone());
        out.append(m);
        return Value::Object(out);
    }
    r
}
