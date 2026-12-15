//! The control family: Wait, Fail workflow run, Get workflow run data (ids and config fields from the catalogue,
//! [V tasks.json 2026-11-22]; behaviour from Flow's docs or inferred, notes/fidelity/control.md row by row).
//!
//! - Wait (`shopify::flow::wait`, taskType WAIT): `wait_duration` is a JSON text `{"amount": "1", "unit": "hours"}`
//!   (the catalogue's default `{"amount": "0", "unit":"seconds"}`). The run suspends at the step (engine.rs) and a
//!   scenario resumes it at its due time; the steps after it see the data as at the trigger [I].
//! - Fail workflow run: the run ends FAILED with the rendered `message`; nothing runs after it.
//! - Get workflow run data: the run's own data under `getWorkflowRunData` (the store's save refuses `workflowRun`
//!   [V wave 2 save-pass.json, customer-created-run-data.json]); the WorkflowRun keys are the store's (engine::run_info).
//! - Wait's step input and output are the store's (`wait_in_seconds`, `trigger_params`; `scheduled_timestamp`): the
//!   engine builds them, it knows the trigger (engine.rs).

use super::{liquid, Handler, Kind, Out, Registry};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::flow::wait", Wait);
    r.add("shopify::flow::fail_workflow_run", Fail);
    r.add("shopify::flow::get_workflow_run_data", RunData);
}

/// Wait: its step input is the duration as configured; it suspends the run for that long.
struct Wait;

/// The duration: `{amount, unit}` (amount a number or a numeric text, Liquid allowed), in seconds. Units seconds to
/// weeks, singular or plural [I: the store's unit names other than "seconds" not read].
pub fn duration(step: &Step, env: &Value) -> Result<(Value, i64)> {
    let raw = step.field("wait_duration").cloned().unwrap_or_else(|| json!("{\"amount\": \"0\", \"unit\":\"seconds\"}"));
    let parsed: Value = match &raw {
        Value::String(s) => serde_json::from_str(s).map_err(|e| crate::FlowError::Error(format!("Wait: wait_duration is not JSON ({e})")))?,
        v => v.clone(),
    };
    let amount = liquid(parsed.get("amount"), env)?;
    let n: f64 = match &amount {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        v => crate::js_string(v).trim().parse().unwrap_or(f64::NAN),
    };
    if !n.is_finite() || n < 0.0 {
        return error(format!("Wait: amount {} is not a duration", crate::js_string(&amount)));
    }
    let unit = parsed.get("unit").and_then(Value::as_str).unwrap_or("seconds").to_ascii_lowercase();
    let per = match unit.trim_end_matches('s') {
        "second" => 1.0,
        "minute" => 60.0,
        "hour" => 3600.0,
        "day" => 86_400.0,
        "week" => 604_800.0,
        _ => return error(format!("Wait: unit {unit}")),
    };
    Ok((json!({ "amount": amount, "unit": unit }), (n * per).round() as i64))
}

impl Handler for Wait {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let (d, _) = duration(step, env)?;
        // The engine replaces it with the store's shape when the step runs (engine::Runner::wait_shapes).
        Ok(Some(Out { input: json!({ "wait_duration": d }), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        Ok(self.render(step, env)?.unwrap_or_default())
    }
    fn wait(&self, step: &Step, env: &Value) -> Result<Option<i64>> {
        duration(step, env).map(|(_, s)| Some(s))
    }
}

/// Fail workflow run: input {"message"}; the step FAILED with `{ summary: message }`, the run COMPLETED with
/// hasErrors [V wave 2 runs/fail.stepruns.json] (engine.rs). It has no output port.
struct Fail;

impl Handler for Fail {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let message = liquid(step.field("message").or(Some(&json!(""))), env)?;
        Ok(Some(Out { input: json!({ "message": message }), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        o.halt = Some(crate::js_string(&o.input["message"]));
        Ok(o)
    }
}

/// Get workflow run data: the run as the engine knows it (engine::run_info), with the store's WorkflowRun keys.
struct RunData;

impl Handler for RunData {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("getWorkflowRunData")
    }
    fn render(&self, _step: &Step, _env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: json!({}), output: crate::engine::run_info(), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        Ok(self.render(step, env)?.unwrap_or_default())
    }
}
