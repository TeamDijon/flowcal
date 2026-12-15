//! Walks a workflow from its trigger by links and ports, and keeps a trace per step execution shaped like the Admin
//! API's AutomationStepRun: status, input, output, logs, conditionalOutput, and `iterationTrail` ("[]" outside a
//! loop, "[0]" in a For each's first iteration). The rules Node 0.1 had (src/engine.js, in git history since R4), which the store set:
//!
//! - `production`: writes go to the store; a write's step run has output null (the answer is kept as `result`); a
//!   condition's branch not taken is absent from the trace (oracle 5).
//! - `test`: writes are stubbed (SUCCEEDED, input rendered, output null, the path goes on); the steps of a branch not
//!   taken are NOT_RUN with their input rendered (oracle day, probe).
//! - A path's result, from which For each builds its output per item: an action with nothing after it gives its own
//!   output; with one step after it, that step's result; a condition in a test run, one list per port with a step
//!   linked (true, then false); in a production run, the taken port's list, or null when nothing is linked to it.
//! - A step whose handler waits (Wait, `Handler::wait`) suspends its path: the run is SUSPENDED with `suspended`
//!   `{ stepId, resumeAt, env, trigger }`; [`resume`] re-loads the trigger's resource and runs the steps after it at
//!   `resumeAt` (the scenario does, scenario.rs).
//!   In a test run a Wait does not wait: SUCCEEDED, the trigger node runs again (its resource re-loaded) and the
//!   steps after it run at once [V wave 2 control-2.stepruns.json].
//! - A step whose output halts (Fail workflow run, `Out::halt`) FAILED with `{ summary }`; nothing runs after it; the
//!   run is COMPLETED with `hasErrors` [V wave 2 runs/fail.stepruns.json]. A step another failure fails makes the
//!   run FAILED [I]. What a step sends (`Out::outbox`) is recorded in the run's `outbox`, never sent.
//! - In a test run a task with side effects outside the store (`Handler::dry_run_halt`: Send HTTP request, Send Admin
//!   API request) is SKIPPED with `{ halted, reason }` and halts the run, COMPLETED [V wave 2 control-outbox].
//! - The trigger's step input is its params (the catalogue's return fields in snake case, a resource as
//!   `<name>_id`), its output the env plus `<name>Id` per resource, `shopDomain` and `shop.myshopifyDomain`
//!   ([`trigger_trace`]) [V wave 2, every stepruns file's step 1].

use crate::parse::Workflow;
use crate::store::Store;
use crate::tasks::{task, validate};
use crate::{FlowError, Result};
use serde_json::{json, Value};

const FOREACH_MAX: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Production,
    Test,
}

impl Mode {
    pub fn parse(s: Option<&str>) -> Result<Mode> {
        match s.unwrap_or("production") {
            "production" => Ok(Mode::Production),
            "test" => Ok(Mode::Test),
            m => Err(FlowError::Error(format!("unknown mode {m}"))),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Production => "production",
            Mode::Test => "test",
        }
    }
}

struct Runner<'a> {
    wf: &'a Workflow,
    store: &'a mut dyn Store,
    mode: Mode,
    trace: Vec<Value>,
    /// The time a write step runs: the store stamps it on `updatedAt` (the run's start plus the write delay).
    write_at: String,
    /// The run's clock (its start, or the time it resumed), ms: a Wait's due time counts from it.
    start_ms: i64,
    /// A Fail workflow run step ran, or a test run halted before a side effect: nothing more runs.
    halted: bool,
    /// The trace entries a Fail workflow run step failed (the run stays COMPLETED with hasErrors).
    fail_steps: Vec<usize>,
    /// The trigger: its step, its (normalized) event and its step input, for a test run's Wait (trigger_params and
    /// the trigger node run again).
    trig: Option<(crate::parse::Step, Value, Value)>,
    /// The Waits this run is suspended at: `{ stepId, resumeAt, env }`.
    waiting: Vec<Value>,
    /// What the run sent out, recorded (tasks/outbox.rs).
    outbox: Vec<Value>,
    run_id: Value,
    /// When the run started (a resumed run keeps it).
    started_at: String,
    /// The Get data, Count and Sum outputs a Wait made unavailable: a step after it that reads one fails, naming it.
    dropped: Vec<String>,
}

thread_local! {
    /// The run in progress, for Get workflow run data: `{ id, workflow, startedAt, mode, steps }`.
    static RUN: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
    static RUN_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The run in progress as Get workflow run data shows it: the store's WorkflowRun keys [V wave 2
/// control-2.stepruns.json step 2] with Flowcal's own values (synthetic ids and urls [I]).
pub fn run_info() -> Value {
    RUN.with(|r| r.borrow().clone())
}

fn set_run_info(id: &Value, wf: &Workflow, start: &str, mode: Mode, shop_domain: &str) {
    let n = id.as_str().and_then(|s| s.rsplit('/').next()).unwrap_or("0").to_string();
    let shop = shop_domain.trim_end_matches(".myshopify.com");
    let flow = format!("https://admin.shopify.com/store/{shop}/apps/flow");
    let wf_id = "flowcal";
    RUN.with(|r| {
        *r.borrow_mut() = json!({
            "id": id, "legacyResourceId": n, "retryAttemptCount": 0, "startedAt": start,
            // A test run's event is "manual_event" [V]; a production event's source is not read [I].
            "triggerEvent": { "id": format!("flowcal-event-{n}"), "source": if mode == Mode::Test { "manual_event" } else { "event" }, "triggeredAt": start },
            "url": format!("{flow}/activity/{n}"),
            "workflow": { "id": format!("gid://shopify/Workflow/{wf_id}"), "legacyResourceId": wf_id, "name": wf.name.as_str().unwrap_or(""), "tags": [], "url": format!("{flow}/overview/{wf_id}"), "version": crate::js_string(&wf.version) },
        })
    });
}

/// A run's id: Flowcal's own count in this process [I: the store's run ids are its own].
fn next_run_id() -> Value {
    let n = RUN_COUNT.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    json!(format!("gid://shopify/WorkflowRun/{n}"))
}

/// Seconds between a run's start and its writes, as the store stamped them: oracle 5's 16:10:00Z production tick
/// wrote its four customers at 16:10:03Z (domains `shopify/flowcal-fidelity.md`, the `updatedAt` row). [I]: one
/// reading; a run may take longer. An event's `writeDelay` (seconds, Flowcal's own key) overrides it.
pub const WRITE_DELAY_SECONDS: i64 = 3;

fn trail(iteration: &[usize]) -> String {
    format!("[{}]", iteration.iter().map(usize::to_string).collect::<Vec<_>>().join(","))
}

fn one_or_list(mut results: Vec<Value>) -> Value {
    if results.len() == 1 { results.pop().unwrap() } else { Value::Array(results) }
}

impl Runner<'_> {
    /// A test run's Wait: SUCCEEDED with the store's shapes, the trigger node runs again (its resource re-loaded on
    /// the store as it is now) and the steps after it see the re-loaded data. Gives the env for the steps after it.
    fn wait_in_test(&mut self, idx: usize, secs: i64, env: &Value) -> Value {
        let (input, output) = self.wait_shapes(secs, env);
        self.trace[idx]["input"] = input;
        self.trace[idx]["output"] = output;
        let Some((step, ev, _)) = self.trig.clone() else { return env.clone() };
        let Ok(t) = task(step.task_id()) else { return env.clone() };
        // Re-loaded [V: the second step-1 node]; a store that cannot answer keeps the data as at the trigger [I].
        let (input, reloaded) = match open_trigger(t, &step, &ev, &mut *self.store, self.wf) {
            Ok(x) => x,
            Err(_) => (self.trig.as_ref().map(|t| t.2.clone()).unwrap_or_default(), env.clone()),
        };
        self.trace.push(json!({
            "stepId": step.id, "taskId": step.task_id, "status": "SUCCEEDED", "iterationTrail": "[]",
            "input": input, "output": shown_output(self.wf, &reloaded), "logs": null, "conditionalOutput": null,
        }));
        let mut e = env.clone();
        if let (Value::Object(m), Value::Object(r)) = (&mut e, &typed_env(reloaded)) {
            for (k, v) in r {
                m.insert(k.clone(), v.clone());
            }
        }
        e
    }

    /// A Wait's step input and output, as the store shows them [V wave 2 control-2.stepruns.json step 4]:
    /// `{ wait_in_seconds, trigger_params: { <the trigger's input>, shop_domain } }`, `{ scheduled_timestamp }`
    /// (unix seconds of the run's clock plus the wait).
    fn wait_shapes(&self, secs: i64, env: &Value) -> (Value, Value) {
        let mut params = self.trig.as_ref().map(|t| t.2.clone()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        params["shop_domain"] = env.get("shopDomain").cloned().unwrap_or(Value::Null);
        (json!({ "wait_in_seconds": secs, "trigger_params": params }), json!({ "scheduled_timestamp": self.start_ms / 1000 + secs }))
    }

    fn fail(&mut self, idx: usize, e: &FlowError) -> Value {
        let entry = &mut self.trace[idx];
        entry["status"] = json!("FAILED");
        entry["error"] = step_error(e.message());
        if e.is_not_covered() {
            entry["notCovered"] = json!(true);
        }
        Value::Null
    }

    fn follow(&mut self, idx: usize, step_id: &str, port: &str, env: &Value, iteration: &[usize], not_run: bool) -> Value {
        let nexts = self.wf.next(step_id, port);
        if nexts.is_empty() {
            return self.trace[idx]["output"].clone();
        }
        let results = nexts.into_iter().map(|s| self.exec(s, env, iteration, not_run)).collect();
        one_or_list(results)
    }

    fn exec(&mut self, si: usize, env: &Value, iteration: &[usize], not_run: bool) -> Value {
        if self.halted {
            return Value::Null;
        }
        let mut step = self.wf.steps[si].clone();
        if step.kind == "WAIT" && step.task_id().is_empty() {
            step.task_id = json!("shopify::flow::wait");
        }
        let is_condition = step.kind == "CONDITION";
        self.trace.push(json!({
            "stepId": step.id,
            "taskId": if is_condition { Value::Null } else { step.task_id.clone() },
            "status": if not_run { "NOT_RUN" } else { "SUCCEEDED" },
            "iterationTrail": trail(iteration),
            "input": null, "output": null, "logs": null, "conditionalOutput": null,
        }));
        let idx = self.trace.len() - 1;

        // A Get data / Count / Sum output read after a Wait: Flow's save refuses it (CONFIG_FIELD_NAME_RESOLUTION_ERROR
        // [V stress 11-23, l6 wait-getdata-after]) and "the returned data isn't available after the Wait step" [doc
        // Wait page]; Flowcal fails the step naming it rather than read the list kept from before the Wait.
        if !not_run {
            if let Some(name) = self.dropped.iter().find(|n| step_names(&step, n)).cloned() {
                let msg = format!("\"{name}\" is invalid: a Get data, Count or Sum output is not available after a Wait step (Flow's docs: add the step again after the Wait)");
                return self.fail(idx, &FlowError::Error(msg));
            }
        }

        if step.kind == "FOREACH" {
            if not_run {
                return self.follow(idx, &step.id, "after", env, iteration, not_run);
            }
            let path = step.field("listpath").and_then(Value::as_str).unwrap_or("").to_string();
            let list = crate::condition::resolve(env, &path);
            let Value::Array(items) = list else {
                return self.fail(idx, &FlowError::Error(format!("For each: {path} is not a list")));
            };
            if path.is_empty() {
                return self.fail(idx, &FlowError::Error("For each: no listpath".into()));
            }
            if items.len() > FOREACH_MAX {
                return self.fail(idx, &FlowError::Error(format!("For each: {} items, limit {FOREACH_MAX}", items.len())));
            }
            let item_key = format!("{}Foreachitem", path.rsplit('.').next().unwrap_or(""));
            let body = self.wf.next(&step.id, "loop_body");
            for &b in &body {
                let s = &self.wf.steps[b];
                // One For each nested in another is allowed: Flow's save takes it [V stress 11-23, l6
                // loop-nested-one] and "You can nest only 1 For each loop (iterate) action inside of another" [doc
                // For each]; a loop inside a nested loop is refused.
                let nested_too_deep = s.kind == "FOREACH" && !iteration.is_empty();
                if s.kind == "WAIT" || nested_too_deep || s.task_id().starts_with("shopify::flow::fetch::") || s.task_id().starts_with("shopify::flow::run_code") || s.task_id() == crate::tasks::ai::EVALUATE_DATA {
                    return self.fail(idx, &FlowError::Error(format!("For each: {} cannot sit inside a loop (Flow's docs)", s.task_id())));
                }
            }
            let mut outputs = Vec::new();
            let first = self.trace.len();
            for (i, item) in items.iter().enumerate() {
                let mut e = env.clone();
                e[item_key.as_str()] = item.clone();
                let mut it = iteration.to_vec();
                it.push(i);
                let results = body.iter().map(|&b| self.exec(b, &e, &it, false)).collect();
                outputs.push(one_or_list(results));
            }
            // A body step that failed on some items: every item still runs; the For each FAILED with one cause per
            // failed step run of its own level, input and output null, and After is not taken [V stress 11-23,
            // fixtures/stress/l6-time/runs/probe-fail-paths.stepruns.json, steps 6-8].
            let depth = trail(&[iteration, &[0]].concat()).matches(',').count();
            let causes: Vec<Value> = (first..self.trace.len())
                .filter(|&i| self.trace[i]["status"] == "FAILED" && !self.fail_steps.contains(&i))
                .filter(|&i| self.trace[i]["iterationTrail"].as_str().is_some_and(|t| t.matches(',').count() == depth))
                .map(|i| self.trace[i].get("error").cloned().unwrap_or(Value::Null))
                .collect();
            if !causes.is_empty() {
                let entry = &mut self.trace[idx];
                entry["status"] = json!("FAILED");
                entry["error"] = json!({ "summary": "Ran into multiple errors", "causes": causes });
                return Value::Null;
            }
            self.trace[idx]["output"] = Value::Array(outputs);
            return self.follow(idx, &step.id, "after", env, iteration, not_run);
        }
        let t = match task(step.task_id()) {
            Ok(t) => t,
            Err(e) => return self.fail(idx, &e),
        };
        // A Wait suspends the run here: the steps after it run when the scenario resumes it (resume).
        if !not_run {
            match t.wait(&step, env) {
                Ok(None) => {}
                Ok(Some(secs)) if self.mode == Mode::Test => {
                    let env2 = self.wait_in_test(idx, secs, env);
                    return self.follow(idx, &step.id, "output", &env2, iteration, not_run);
                }
                Ok(Some(secs)) => {
                    let due = crate::time::format(self.start_ms + secs * 1000);
                    let (input, output) = self.wait_shapes(secs, env);
                    self.trace[idx]["input"] = input;
                    self.trace[idx]["output"] = output;
                    self.trace[idx]["status"] = json!("WAITING");
                    self.trace[idx]["resumeAt"] = json!(due);
                    let mut w = json!({ "stepId": step.id, "resumeAt": due, "env": env });
                    // The trigger's event and step input: the resume re-loads its resource (Flow refreshes the data
                    // after a Wait [doc Wait page]) and the next Wait's trigger_params keep them.
                    if let Some((_, ev, input)) = &self.trig {
                        w["trigger"] = json!({ "event": ev, "input": input });
                    }
                    self.waiting.push(w);
                    return Value::Null;
                }
                Err(e) => return self.fail(idx, &e),
            }
        }
        let domain = env.get("shopDomain").and_then(Value::as_str).unwrap_or("").to_string();
        set_run_info(&self.run_id, self.wf, &self.started_at, self.mode, &domain);
        // A condition on a branch not taken is evaluated all the same: its output true or false, the steps on both its
        // ports NOT_RUN with their input [V stress 11-23, fixtures/stress/l8-templates/runs/b04-capture-not-high-risk
        // and b02-tag-oos-per-location .stepruns.json].
        let r = if not_run && t.is_condition() {
            t.run(&step, env, self.store, self.wf)
        } else if not_run {
            t.render(&step, env).map(Option::unwrap_or_default)
        } else if t.is_write() && self.mode == Mode::Test {
            t.render(&step, env).map(Option::unwrap_or_default)
        } else {
            if t.is_write() {
                let at = self.write_at.clone();
                self.store.set_now(&at);
            }
            t.run(&step, env, self.store, self.wf)
        };
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                // A failed Run code keeps its resolved input [V wave 6, runs/rc-throw, rc-memory, rc-timeout].
                if step.task_id() == "shopify::flow::run_code" {
                    let q = step.field("input").map(crate::js_string).unwrap_or_default();
                    self.trace[idx]["input"] = crate::runcode::step_input(&q, env);
                }
                return self.fail(idx, &e);
            }
        };
        // A test run halts before a side effect outside the store: SKIPPED, the run COMPLETED [V wave 2].
        if let (Some(class), false, Mode::Test) = (t.dry_run_halt(), not_run, self.mode) {
            let entry = &mut self.trace[idx];
            entry["status"] = json!("SKIPPED");
            entry["input"] = r.input;
            entry["output"] = json!({ "halted": true, "reason": format!("Dry run execution halted after task with side effects: '{class}'") });
            self.halted = true;
            return Value::Null;
        }
        {
            let entry = &mut self.trace[idx];
            entry["input"] = r.input.clone();
            entry["output"] = r.output.clone();
            entry["logs"] = r.logs.clone();
            entry["conditionalOutput"] = r.conditional_output.clone();
            if let Some(m) = r.mutation {
                entry["mutation"] = json!(m);
                entry["result"] = r.result.clone();
            }
        }
        // A step's sendings: `Out::outbox`, or a list under its result's `outbox` (Send order invoice, tasks/orders.rs).
        let sendings = r.outbox.clone().into_iter().chain(r.result.get("outbox").and_then(Value::as_array).cloned().unwrap_or_default());
        for sent in sendings {
            if let Value::Object(mut sent) = sent {
                sent.insert("stepId".into(), json!(step.id));
                sent.insert("at".into(), json!(self.write_at));
                self.outbox.push(Value::Object(sent));
            }
        }
        if let Some((message, not_covered)) = &r.fail {
            let e = if *not_covered { FlowError::NotCovered(message.clone()) } else { FlowError::Error(message.clone()) };
            return self.fail(idx, &e);
        }
        if let Some(message) = &r.halt {
            self.fail(idx, &FlowError::Error(message.clone()));
            self.trace[idx]["error"] = json!({ "summary": message });
            self.fail_steps.push(idx);
            self.halted = true;
            return Value::Null;
        }
        let names = crate::tasks::output_names(self.wf, &step);
        let env2 = if names.is_empty() {
            env.clone()
        } else {
            let mut e = env.clone();
            let out = r.env.clone().unwrap_or_else(|| r.output.clone());
            for k in names {
                e[k.as_str()] = out.clone();
            }
            e
        };
        if t.is_condition() {
            let port = r.port.unwrap_or("false");
            let branch = |me: &mut Self, p: &str, nr: bool| -> Vec<Value> {
                me.wf.next(&step.id, p).into_iter().map(|s| me.exec(s, &env2, iteration, nr)).collect()
            };
            if not_run {
                let lists = [branch(self, "true", true), branch(self, "false", true)];
                return Value::Array(lists.into_iter().filter(|l| !l.is_empty()).map(Value::Array).collect());
            }
            if self.mode != Mode::Test {
                let taken = branch(self, port, false);
                return if taken.is_empty() { Value::Null } else { Value::Array(taken) };
            }
            let other = if port == "true" { "false" } else { "true" };
            let taken = branch(self, port, false);
            let not_taken = branch(self, other, true);
            let (t_list, f_list) = if port == "true" { (taken, not_taken) } else { (not_taken, taken) };
            return Value::Array([t_list, f_list].into_iter().filter(|l| !l.is_empty()).map(Value::Array).collect());
        }
        self.follow(idx, &step.id, "output", &env2, iteration, not_run)
    }
}

/// One run of a workflow on an event: { workflow, mode, status, trace, outbox, warnings }, and `suspended` (the
/// Waits it stopped at, `{ stepId, resumeAt, env }`) when its status is SUSPENDED. An event's `http` gives the HTTP
/// responses (tasks/outbox.rs).
pub fn run(wf: &Workflow, event: &Value, store: &mut dyn Store, mode: Mode) -> Result<Value> {
    let start = ["scheduledAt", "at"].iter().find_map(|k| event.get(*k).and_then(Value::as_str)).map(str::to_string).unwrap_or_else(|| store.now());
    store.set_now(&start);
    if let Some(ms) = crate::time::parse(&start) {
        crate::liquid::set_now(ms);
    }
    if let Some(h) = event.get("http") {
        crate::tasks::outbox::set_http(h);
    }
    // An app's answers, by task id or label (the app connector, tasks/apps.rs).
    crate::tasks::apps::set_answers(event.get("apps").unwrap_or(&Value::Null));
    crate::tasks::ai::set_answers(event.get("evaluateData").unwrap_or(&Value::Null));
    // Flow's save refuses a step whose fields the catalogue does not allow; the run never starts.
    validate(wf)?;
    crate::validate::links(wf).map_err(FlowError::Error)?;
    let trig_step = wf.trigger().clone();
    let trig = task(trig_step.task_id())?;
    if !trig.is_trigger() {
        return Err(FlowError::Error(format!("{} is not a trigger", trig_step.task_id())));
    }
    // Conditions read the resources as at the trigger: a snapshot, not a live read (places flow.md, fbe-B 11-08).
    let mut ev = normalize_event(trig, event);
    let delay = event.get("writeDelay").and_then(Value::as_i64).unwrap_or(WRITE_DELAY_SECONDS);
    let write_at = crate::time::parse(&start).map_or_else(|| start.clone(), |ms| crate::time::format(ms + delay * 1000));
    let start_ms = crate::time::parse(&start).unwrap_or(0);
    // An event shaped as the store's step input names its resources by id; one the store lacks fails step 1, its
    // input the params, output null, nothing after it; the run COMPLETED with errors [V wave 6, every
    // runs/trig-* whose step 1 FAILED: {"summary":"Failed to query data for subsequent steps: Missing resource for
    // <name>"}, one node].
    match from_params(trig_step.task_id(), trig.env_key(), &ev, &mut *store, wf) {
        Some(Err((input, name))) => {
            let mut runner = Runner { wf, store, mode, trace: vec![], write_at, start_ms, halted: true, fail_steps: vec![0], trig: None, waiting: vec![], outbox: vec![], run_id: next_run_id(), started_at: start.clone(), dropped: vec![] };
            runner.trace.push(json!({
                "stepId": trig_step.id, "taskId": trig_step.task_id, "status": "FAILED", "iterationTrail": "[]",
                "input": input, "output": null, "logs": null, "conditionalOutput": null,
                "error": { "summary": format!("Failed to query data for subsequent steps: Missing resource for {name}") },
            }));
            return Ok(finish(runner, wf, mode));
        }
        Some(Ok(e)) => ev = e,
        None => {}
    }
    let (trig_input, env) = open_trigger(trig, &trig_step, &ev, &mut *store, wf)?;
    let mut runner = Runner { wf, store, mode, trace: vec![], write_at, start_ms, halted: false, fail_steps: vec![], trig: Some((trig_step.clone(), ev, trig_input.clone())), waiting: vec![], outbox: vec![], run_id: next_run_id(), started_at: start.clone(), dropped: vec![] };
    runner.trace.push(json!({
        "stepId": trig_step.id, "taskId": trig_step.task_id, "status": "SUCCEEDED", "iterationTrail": "[]",
        "input": trig_input, "output": shown_output(wf, &env), "logs": null, "conditionalOutput": null,
    }));
    let env = with_secrets(wf, event, typed_env(env));
    for s in wf.next(&trig_step.id, "output") {
        runner.exec(s, &env, &[], false);
    }
    Ok(finish(runner, wf, mode))
}

/// Flow's secrets (`{{ secrets.<name> }}`, in Send HTTP request's headers in Flow's templates [V templates]): a
/// root every step may read, not shown in the trigger's output. Their values are the event's `secrets` (a scenario
/// gives them); a secret not given renders empty [I]. Only added when the workflow reads one, so other traces keep
/// their environment.
fn with_secrets(wf: &Workflow, event: &Value, mut env: Value) -> Value {
    let reads = wf.steps.iter().flat_map(|s| s.fields.values()).any(|v| v.to_string().contains("secrets."));
    if reads {
        if let Value::Object(m) = &mut env {
            m.insert("secrets".into(), event.get("secrets").cloned().unwrap_or_else(|| json!({})));
        }
    }
    env
}

/// The run's result from its runner: FAILED when a step failed (other than a Fail workflow run step), else SUSPENDED
/// when a Wait holds it, else COMPLETED; `hasErrors` when any step FAILED (Fail workflow run's included).
fn finish(mut runner: Runner<'_>, wf: &Workflow, mode: Mode) -> Value {
    let has_errors = runner.trace.iter().any(|e| e["status"] == "FAILED");
    let failed = runner.trace.iter().enumerate().any(|(i, e)| e["status"] == "FAILED" && !runner.fail_steps.contains(&i));
    // A test run whose step failed (Run code, Log output's Liquid) is COMPLETED with errors [V wave 6, runs/rc-throw,
    // runs/rc-memory, runs/rc-timeout, runs/liq-arrays]; a production run FAILED [I].
    let status = if failed && mode == Mode::Production {
        "FAILED"
    } else if !runner.waiting.is_empty() {
        "SUSPENDED"
    } else {
        "COMPLETED"
    };
    let trace = std::mem::take(&mut runner.trace);
    let warnings: Vec<String> = runner.store.take_warnings();
    let mut r = json!({
        "workflow": wf.name,
        "mode": mode.name(),
        "status": status,
        "hasErrors": has_errors,
        "trace": trace,
        "outbox": runner.outbox,
        "warnings": warnings,
    });
    if !runner.waiting.is_empty() {
        let waiting: Vec<Value> = runner.waiting.iter().map(|w| {
            let mut w = w.clone();
            w["runId"] = runner.run_id.clone();
            w["startedAt"] = json!(runner.started_at);
            w
        }).collect();
        r["suspended"] = Value::Array(waiting);
    }
    r
}

/// A step's error as the store renders it: a Liquid error under "Ran into multiple errors" [V wave 6,
/// runs/liq-arrays: {"summary":"Ran into multiple errors","causes":[{"summary":"Liquid error: concat filter requires an
/// array argument"}]}]; Run code's own (runcode::error_value); any other, Flowcal's message as text [I].
fn step_error(message: &str) -> Value {
    if message.starts_with("Liquid error") {
        return json!({ "summary": "Ran into multiple errors", "causes": [{ "summary": message }] });
    }
    crate::runcode::error_value(message).unwrap_or_else(|| json!(message))
}

/// An event that names its resource by `<key>Id` (a store trigger's output, wave2-diff's events) gives it as `id`.
fn normalize_event(trig: &dyn crate::tasks::Handler, event: &Value) -> Value {
    let mut ev = event.clone();
    if let Some(k) = trig.env_key() {
        if ev.get(k).is_none() && ev.get("id").is_none() {
            if let Some(id) = ev.get(format!("{k}Id")).filter(|v| v.is_string()).cloned() {
                ev["id"] = id;
            }
        }
    }
    ev
}

/// The env the steps read, its resources typed by the Admin type catalogue as a store load types them
/// (tasks/load.rs `typed`): a value the event or a scenario's `trigger` entry gives inline is typed the same, so a
/// Decimal given as the JSON integer 600 prints `600.0` in Liquid as Flow does; the trigger's shown output keeps the
/// event's numbers as given (the store's step 1 shows `amount: 600`) [V stress 11-23,
/// fixtures/stress/l8-templates/runs/a21-large-discount.stepruns.json].
fn typed_env(mut env: Value) -> Value {
    if let Value::Object(m) = &mut env {
        for (k, v) in m.iter_mut() {
            let t = crate::tasks::load::root_type(k);
            if !t.is_empty() && (v.is_object() || v.is_array()) {
                *v = crate::tasks::load::typed(std::mem::take(v), &t);
            }
        }
    }
    env
}

/// A trigger's env from its event, and its step input: the handler opens it; the env keys it leaves empty are taken
/// from the event (`oldStatus`, `tags` beside a resource loaded by id); then [`trigger_trace`].
fn open_trigger(trig: &dyn crate::tasks::Handler, step: &crate::parse::Step, ev: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<(Value, Value)> {
    let mut env = trig.open(ev, store, wf)?;
    for k in trig.env_roots() {
        if env.get(k).is_none_or(Value::is_null) {
            if let Some(v) = ev.get(k).filter(|v| !v.is_null()) {
                env[k] = v.clone();
            }
        }
    }
    // The event's `shop` (name, ianaTimezone, ...) reaches the env beside what the handler set [V wave 6,
    // runs/liq-json, runs/liq-zones, runs/rc-engine: step 1's output keeps shop.name and shop.ianaTimezone].
    if let Some(Value::Object(shop)) = ev.get("shop") {
        let mut merged = shop.clone();
        if let Some(Value::Object(own)) = env.get("shop") {
            for (k, v) in own {
                if !v.is_null() || !merged.contains_key(k) {
                    merged.insert(k.clone(), v.clone());
                }
            }
        }
        if env.is_object() {
            env["shop"] = Value::Object(merged);
        }
    }
    // The shop fields the workflow reads and the env lacks (name, email, ianaTimezone, currencyCode, url, id), from the
    // store's shop: Flow loads them into the trigger's output, a Scheduled time's too [V stress 11-23,
    // fixtures/stress/l2-liquid/runs, s2 steps 1 and 4].
    let tree = crate::tasks::load::read_tree(wf, "shop");
    let have = env.get("shop").cloned().unwrap_or(Value::Null);
    if env.is_object() && tree.iter().any(|f| have.get(&f.name).is_none()) {
        let q = format!("query {{ shop {{ {} }} }}", crate::tasks::load::selection(&tree));
        if let Ok(d) = store.query(&q, &json!({})) {
            if let Some(Value::Object(s)) = d.get("shop").cloned().map(crate::tasks::load::unwrap_connections) {
                let mut merged = have.as_object().cloned().unwrap_or_default();
                for (k, v) in s.into_iter().filter(|(k, _)| tree.iter().any(|f| &f.name == k)) {
                    merged.entry(k).or_insert(v);
                }
                env["shop"] = Value::Object(merged);
            }
        }
    }
    let own = trig.trigger_input(ev);
    Ok(trigger_trace_keyed(step.task_id(), trig.env_key(), ev, env, own))
}

/// The trigger's output as the trace shows it: a resource the workflow never names is not in it, its `<name>Id` is
/// [V wave 6, runs/wave5-redirect-taken and runs/wave5-returns: order_created's output is { shop, orderId, shopDomain }
/// when no step reads `order`]. Only a resource Flowcal holds as its id alone is left out (one the event carried whole
/// stays); the env the steps read keeps it (a blank customer_id takes the trigger's customer, tasks/segments.rs) [I].
fn shown_output(wf: &Workflow, env: &Value) -> Value {
    let mut out = env.clone();
    if let Value::Object(m) = &mut out {
        m.retain(|k, v| !(v.as_object().is_some_and(|o| o.len() == 1 && o.contains_key("id")) && !names_key(wf, k)));
    }
    out
}

/// Whether one step's text names `key` as a word.
fn step_names(step: &crate::parse::Step, key: &str) -> bool {
    let Ok(re) = regex::Regex::new(&format!(r"\b{}\b", regex::escape(key))) else { return false };
    step.fields.values().any(|v| match v.as_str() {
        Some(t) => re.is_match(t),
        None => re.is_match(&v.to_string()),
    })
}

/// Whether any step's text names `key` as a word (`order.name`, `{{ order }}`, a Run code query's `order { id }`).
fn names_key(wf: &Workflow, key: &str) -> bool {
    let Ok(re) = regex::Regex::new(&format!(r"\b{}\b", regex::escape(key))) else { return true };
    wf.steps.iter().any(|s| s.fields.values().any(|v| v.as_str().is_some_and(|t| re.is_match(t))))
}

/// A test event shaped as the store's trigger step input: `<snake>_id` per resource (the catalogue's return fields;
/// an Updated trigger's own resource), scalars under their snake names. None: the event has another shape.
/// Some(Err((input, name))): a resource the store lacks, the last in the event's order (step 1 FAILED, "Missing
/// resource for <name>") [V wave 6: runs/trig-fulfillment_order_fulfillment_request_submitted names
/// fulfillmentOrderMerchantRequest where its fulfillment order /1 is missing too; runs/trig-subscription_billing_attempt_success
/// names subscriptionBillingAttempt, the last of order_id, subscription_contract_id, subscription_billing_attempt_id].
/// Some(Ok(event)): the event as Flowcal's handlers take it, each resource loaded with the fields the workflow reads
/// and given by `<camel>Id`, each scalar under its camel name.
fn from_params(task_id: &str, env_key: Option<&str>, ev: &Value, store: &mut dyn Store, wf: &Workflow) -> Option<std::result::Result<Value, (Value, String)>> {
    let Value::Object(m) = ev else { return None };
    let returns = crate::tasks::catalog::get(task_id).map(|t| t.returns.clone()).unwrap_or_default();
    // (camel, snake, GraphQL type) of each resource the trigger can name.
    let mut resources: Vec<(String, String, String)> = returns
        .iter()
        .map(|(n, ty)| {
            let (c, s) = names(n);
            (c, s, ty.trim_end_matches('!').to_string())
        })
        .collect();
    if returns.is_empty() {
        if let Some(k) = env_key {
            let (c, s) = names(k);
            let mut ty = c.clone();
            ty[..1].make_ascii_uppercase();
            resources.push((c, s, ty));
        }
    }
    let is_res = |k: &str| resources.iter().find(|(_, s, _)| format!("{s}_id") == k);
    let shaped = m.iter().any(|(k, v)| v.as_str().is_some_and(|s| s.starts_with("gid://")) && is_res(k).is_some_and(|(c, _, _)| !m.contains_key(c)));
    if !shaped {
        return None;
    }
    let mut out = ev.clone();
    let mut missing: Option<String> = None;
    for (k, v) in m {
        if let (Some((camel, _, ty)), Some(id)) = (is_res(k), v.as_str()) {
            if store.find(id).is_err() {
                missing = Some(camel.clone());
                continue;
            }
            match crate::tasks::load::resource(store, wf, camel, ty, id) {
                Ok(r) => out[camel.as_str()] = r,
                Err(_) => {
                    missing = Some(camel.clone());
                    continue;
                }
            }
            out[format!("{camel}Id").as_str()] = json!(id);
        } else if let Some((camel, _)) = returns.iter().map(|(n, _)| names(n)).find(|(_, s)| s == k) {
            out[camel.as_str()] = v.clone();
        }
    }
    let params: serde_json::Map<String, Value> = m.iter().filter(|(k, _)| !k.contains(|c: char| c.is_ascii_uppercase())).map(|(k, v)| (k.clone(), v.clone())).collect();
    Some(match missing {
        Some(name) => Err((Value::Object(params), name)),
        None => Ok(out),
    })
}

/// `Product Variant` -> (`productVariant`, `product_variant`); `CompanyContact` -> (`companyContact`, `company_contact`).
fn names(field: &str) -> (String, String) {
    let cap = |w: &str, upper: bool| {
        let mut c = w.chars();
        c.next().map(|f| if upper { f.to_ascii_uppercase() } else { f.to_ascii_lowercase() }).into_iter().chain(c).collect::<String>()
    };
    let _ = cap;
    let camel = crate::validate::lower_camel(field);
    let mut snake = String::new();
    for ch in camel.chars() {
        if ch.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(ch.to_ascii_lowercase());
    }
    (camel, snake)
}

/// The trigger's step input and output as the store shows them, from the catalogue's return fields generally
/// [V wave 2: customer_tags_added {customer_id, tags}, product_status_updated {product_id, old_status},
/// inventory_quantity_changed {product_id, product_variant_id, inventory_quantity_prior}, customer_created
/// {customer_id}]: a return field whose env value is an object (or whose `<name>Id` the event gives) is a resource,
/// param `<snake>_id` and env `<camel>Id`; another is a scalar param under its snake name. The output (and the env)
/// gains `shopDomain` and `shop.myshopifyDomain` when the event or the env knows the domain. A handler's own input
/// (Scheduled time) wins. A resource whose id is unknown is left out of the input [I].
pub fn trigger_trace(task_id: &str, event: &Value, env: Value, own_input: Value) -> (Value, Value) {
    trigger_trace_keyed(task_id, None, event, env, own_input)
}

/// [`trigger_trace`] with the trigger's env key: a trigger whose catalogue entry lists no return field (the Updated
/// triggers) names its own resource, param `<snake>_id` and env `<camel>Id` [V wave 6, runs/trig-product_changed,
/// runs/tf-two, runs/tf-prefixed: input { product_id }, output adds productId]. A scalar param the event gives as
/// null stays in the input, null [V wave 6, runs/trig-customer_subscribed_email: "api_client_id": null].
fn trigger_trace_keyed(task_id: &str, env_key: Option<&str>, event: &Value, mut env: Value, own_input: Value) -> (Value, Value) {
    let mut returns = crate::tasks::catalog::any(task_id).map(|t| t.returns.clone()).unwrap_or_default();
    // The resource's `<camel>Id` beside it in the output, also when the handler gives its own input (an Updated
    // trigger's fields_changed run: productId in the output [V wave 6 prod, prod-product-changed.0]).
    if returns.is_empty() {
        if let Some(k) = env_key {
            returns.push((k.to_string(), String::new()));
        }
    }
    let mut input = serde_json::Map::new();
    if !env.is_object() {
        env = json!({});
    }
    for (name, _ty) in &returns {
        let (camel, snake) = names(name);
        let id_key = format!("{camel}Id");
        let v = env.get(&camel).cloned().unwrap_or(Value::Null);
        if v.is_object() || event.get(&id_key).is_some() {
            let id = v.get("id").cloned().filter(|x| !x.is_null()).or_else(|| event.get(&id_key).cloned().filter(|x| !x.is_null()));
            if let Some(id) = id {
                input.insert(format!("{snake}_id"), id.clone());
                env[id_key.as_str()] = id;
            }
        } else if !v.is_null() || event.get(&camel).is_some() || event.get(&snake).is_some() {
            input.insert(snake, v);
        }
    }
    let domain = env
        .pointer("/shop/myshopifyDomain")
        .or_else(|| event.get("shopDomain"))
        .or_else(|| event.pointer("/shop/myshopifyDomain"))
        .filter(|d| d.as_str().is_some_and(|s| !s.is_empty()))
        .cloned();
    if let Some(d) = domain {
        if !env["shop"].is_object() {
            env["shop"] = json!({});
        }
        env["shop"]["myshopifyDomain"] = d.clone();
        env["shopDomain"] = d;
    }
    let input = if !own_input.is_null() {
        own_input
    } else if returns.is_empty() && input.is_empty() {
        Value::Null
    } else {
        Value::Object(input)
    };
    (input, env)
}

/// Resumes a run at one of its Waits (`{ stepId, resumeAt, env, runId, startedAt }`, from `suspended`): the steps
/// after the Wait run at `resumeAt`. The data is refreshed: "After a wait period is over, data related to the workflow
/// is refreshed." [doc https://help.shopify.com/en/manual/shopify-flow/reference/actions/wait]: the trigger's resource
/// is re-loaded from the store as it is at `resumeAt` and a second trigger node is traced, as a test run's Wait does
/// [V wave 2 control-2.stepruns.json; production's node shape I]. A resource deleted during the Wait fails that node,
/// "Failed to query data for subsequent steps: Missing resource for <name>", and nothing after it runs [doc
/// troubleshoot; the text from wave 6's step-1 failure, I for a resume]. Get data / Count / Sum outputs are not
/// available after the Wait [doc Wait page]: a step reading one fails, naming it. Gives the rest of the run:
/// { status, hasErrors, stepFailed, trace (from the trigger node again), outbox, warnings, suspended? }.
pub fn resume(wf: &Workflow, waiting: &Value, store: &mut dyn Store, mode: Mode) -> Result<Value> {
    let at = waiting.get("resumeAt").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| store.now());
    let start_ms = crate::time::parse(&at).unwrap_or(0);
    store.set_now(&at);
    crate::liquid::set_now(start_ms);
    let step_id = waiting.get("stepId").and_then(Value::as_str).unwrap_or("").to_string();
    let mut env = waiting.get("env").cloned().unwrap_or_else(|| json!({}));
    let write_at = crate::time::format(start_ms + WRITE_DELAY_SECONDS * 1000);
    let run_id = waiting.get("runId").cloned().unwrap_or_else(next_run_id);
    let started_at = waiting.get("startedAt").and_then(Value::as_str).unwrap_or(&at).to_string();
    // The data steps' outputs before the Wait leave the env.
    let mut dropped = vec![];
    for s in &wf.steps {
        let id = s.task_id();
        if id.starts_with("shopify::flow::fetch::") || id == "shopify::flow::count" || id == "shopify::flow::sum" {
            for n in crate::tasks::output_names(wf, s) {
                if let Value::Object(m) = &mut env {
                    if m.remove(&n).is_some() {
                        dropped.push(n);
                    }
                }
            }
        }
    }
    let mut runner = Runner { wf, store, mode, trace: vec![], write_at, start_ms, halted: false, fail_steps: vec![], trig: None, waiting: vec![], outbox: vec![], run_id, started_at, dropped };
    if let Some(tr) = waiting.get("trigger") {
        let trig_step = wf.trigger().clone();
        let ev = tr.get("event").cloned().unwrap_or(Value::Null);
        let kept_input = tr.get("input").cloned().unwrap_or(Value::Null);
        runner.trig = Some((trig_step.clone(), ev.clone(), kept_input.clone()));
        if let Ok(t) = task(trig_step.task_id()) {
            // The event re-read by its resource's id (an event that carried the resource whole included).
            let mut ev2 = ev.clone();
            let key = t.env_key();
            if let Some(k) = key {
                if let Some(id) = ev.get(k).and_then(|r| r.get("id")).cloned() {
                    if let Value::Object(m) = &mut ev2 {
                        m.remove(k);
                    }
                    ev2["id"] = id;
                }
            }
            let gone = ev2.get("id").and_then(Value::as_str).filter(|_| key.is_some()).is_some_and(|id| runner.store.find(id).is_err());
            let node = |status: &str, input: Value, output: Value| json!({
                "stepId": trig_step.id, "taskId": trig_step.task_id, "status": status, "iterationTrail": "[]",
                "input": input, "output": output, "logs": null, "conditionalOutput": null,
            });
            if gone {
                let mut n = node("FAILED", kept_input, Value::Null);
                n["error"] = json!({ "summary": format!("Failed to query data for subsequent steps: Missing resource for {}", key.unwrap_or("resource")) });
                runner.trace.push(n);
                runner.halted = true;
            } else if let Ok((input, reloaded)) = open_trigger(t, &trig_step, &ev2, &mut *runner.store, wf) {
                // No second trigger node on success: the store shows one in a test run [V], production's trace is
                // not read [I] (control.json `wait-1h-resumes` pins the trace without it).
                if let (Value::Object(m), Value::Object(r)) = (&mut env, &typed_env(reloaded)) {
                    for (k, v) in r {
                        m.insert(k.clone(), v.clone());
                    }
                }
                runner.trig = Some((trig_step.clone(), ev, input));
            }
        }
    }
    for s in wf.next(&step_id, "output") {
        runner.exec(s, &env, &[], false);
    }
    let step_failed = runner.trace.iter().enumerate().any(|(i, e)| e["status"] == "FAILED" && !runner.fail_steps.contains(&i));
    let mut r = finish(runner, wf, mode);
    r["stepFailed"] = json!(step_failed);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{FixtureStore, Store};

    /// Another store behind the seam (as lsf's will be): it forwards to a fixture store and logs each Admin call.
    struct Logged {
        inner: FixtureStore,
        calls: Vec<String>,
    }

    impl Store for Logged {
        fn semantics(&self) -> &'static str { "logged" }
        fn now(&self) -> String { self.inner.now() }
        fn set_now(&mut self, t: &str) { self.inner.set_now(t) }
        fn find(&self, id: &str) -> Result<Value> { self.inner.find(id) }
        fn mutate(&mut self, name: &str, vars: &Value) -> Result<Value> {
            self.calls.push(format!("{name} {} {}", vars["id"].as_str().unwrap_or(""), vars["tags"]));
            self.inner.mutate(name, vars)
        }
        fn query(&self, gql: &str, vars: &Value) -> Result<Value> { self.inner.query(gql, vars) }
        fn customer_update(&mut self, args: &Value) -> Result<Value> { self.inner.customer_update(args) }
        fn order_create(&mut self, order: &Value) -> Result<Value> { self.inner.order_create(order) }
        fn snapshot(&self) -> Result<Value> { self.inner.snapshot() }
        fn writes(&self) -> Vec<Value> { self.inner.writes() }
        fn take_warnings(&mut self) -> Vec<String> { self.inner.take_warnings() }
        fn search(&mut self, kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64) -> Result<Vec<Value>> {
            self.inner.search(kind, query, sort_key, reverse, first)
        }
    }

    #[test]
    fn the_engine_runs_on_any_store_behind_the_seam() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/fbe-B.flow")).unwrap();
        let wf = crate::parse::parse_text(&text).unwrap();
        let order = json!({ "id": "gid://shopify/Order/1", "name": "#1", "tags": ["fbe-test"] });
        let mut store = Logged { inner: FixtureStore::new(&json!({ "orders": [order] }), None).unwrap(), calls: vec![] };
        let r = run(&wf, &json!({ "order": order, "at": "2026-11-08T16:11:43Z" }), &mut store, Mode::Production).unwrap();
        assert_eq!(r["status"], "COMPLETED");
        assert_eq!(store.calls, vec![r#"tagsAdd gid://shopify/Order/1 ["fbe-b-no-a"]"#.to_string()]);
        assert_eq!(store.snapshot().unwrap()["orders"][0]["tags"], json!(["fbe-b-no-a", "fbe-test"]));
    }
}
