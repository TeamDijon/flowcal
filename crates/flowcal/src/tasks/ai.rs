//! Evaluate data, Flow's AI action: Flowcal cannot predict a model, so the answer is the event's `evaluateData`
//! (by step id, or one answer for every step), else the step is not covered. Rows: notes/fidelity/evaluate-data.md.

use super::{liquid, Handler, Kind, Out, Registry};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, not_covered, Result};
use serde_json::{json, Value};

/// A placeholder id: the store's catalogue predates the action.
pub const EVALUATE_DATA: &str = "shopify::flow::evaluate_data";
pub const QUESTION_MAX: usize = 10_000;
pub const DATA_MAX: usize = 50_000;

pub fn register(r: &mut Registry) {
    r.add_mem(EVALUATE_DATA, EvaluateData);
}

thread_local! {
    static ANSWERS: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

/// The run's model answers (the event's `evaluateData`).
pub fn set_answers(v: &Value) {
    ANSWERS.with(|a| *a.borrow_mut() = v.clone());
}

struct EvaluateData;

fn text(step: &Step, id: &str, env: &Value) -> Result<String> {
    let v = step.field(id).map(crate::parse::field_template);
    Ok(crate::js_string(&liquid(v.as_ref().or(Some(&json!(""))), env)?))
}

impl Handler for EvaluateData {
    fn kind(&self) -> Kind {
        Kind::Action
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("evaluateData")
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        let mut input = serde_json::Map::new();
        for (id, v) in &step.fields {
            let v = if id == "data" || id == "question" { json!(text(step, id, env)?) } else { v.clone() };
            input.insert(id.clone(), v);
        }
        Ok(Some(Out { input: Value::Object(input), ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let question = text(step, "question", env)?;
        let data = text(step, "data", env)?;
        if question.trim().is_empty() {
            return error("Evaluate data: the Question is empty");
        }
        let (q, d) = (question.chars().count(), data.chars().count());
        if q > QUESTION_MAX {
            return error(format!("Evaluate data: the Question is {q} characters after its variables, over the {QUESTION_MAX} limit (not truncated)"));
        }
        if d > DATA_MAX {
            return error(format!("Evaluate data: the Data to evaluate is {d} characters after its variables, over the {DATA_MAX} limit (not truncated)"));
        }
        if data.trim().is_empty() {
            o.output = json!({ "answer": null, "probability": null, "probabilities": [], "confident": false, "model": null });
            o.logs = json!(["no data to evaluate: the model was not called"]);
            return Ok(o);
        }
        let given = ANSWERS.with(|a| {
            let a = a.borrow();
            a.get(&step.id).filter(|v| v.is_object()).cloned().or_else(|| a.get("answer").is_some().then(|| a.clone()))
        });
        match given {
            Some(v) => {
                o.output = v;
                Ok(o)
            }
            None => not_covered(format!("Evaluate data: Flowcal cannot predict the model's answer; give it in the event's evaluateData.{} (answer, probability, probabilities, confidence, confident, score, model)", step.id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FixtureStore;

    fn workflow(fields: Value) -> Workflow {
        let wf = json!({ "__metadata": { "version": 0.1 }, "root": { "steps": [
            { "step_id": "1", "task_id": "shopify::admin::order_created", "task_type": "TRIGGER", "config_field_values": [] },
            { "step_id": "2", "task_id": EVALUATE_DATA, "task_type": "ACTION", "config_field_values": fields.as_object().unwrap().iter().map(|(k, v)| json!({ "config_field_id": k, "value": v })).collect::<Vec<_>>() }
        ], "links": [] } });
        crate::parse::normalise(&wf).unwrap()
    }

    fn step(fields: Value) -> Workflow {
        workflow(fields)
    }

    fn run(wf: &Workflow, env: &Value) -> Result<Out> {
        let mut store = FixtureStore::new(&json!({}), None).unwrap();
        EvaluateData.run(&wf.steps[1], env, &mut store, wf)
    }

    #[test]
    fn the_answer_is_given_or_not_covered() {
        let s = step(json!({ "question": "Does this note ask for a refund?", "data": "{{ order.note }}", "answer_type": "YES_OR_NO" }));
        let env = json!({ "order": { "note": "Please refund me" } });
        set_answers(&Value::Null);
        let e = run(&s, &env).err().unwrap();
        assert!(e.is_not_covered() && e.message().contains("evaluateData.2"), "{e:?}");
        set_answers(&json!({ "2": { "answer": "Yes", "probability": 0.92 } }));
        let o = run(&s, &env).unwrap();
        assert_eq!(o.output["answer"], "Yes");
        assert_eq!(o.input["data"], "Please refund me");
        set_answers(&json!({ "answer": "No" }));
        assert_eq!(run(&s, &env).unwrap().output["answer"], "No");
        set_answers(&Value::Null);
    }

    #[test]
    fn the_limits_after_liquid_and_the_empty_cases() {
        set_answers(&Value::Null);
        let env = json!({ "big": "x".repeat(DATA_MAX + 1) });
        let e = run(&step(json!({ "question": "Q?", "data": "{{ big }}" })), &env).err().unwrap();
        assert!(!e.is_not_covered() && e.message().contains("50000 limit"), "{e:?}");
        let e = run(&step(json!({ "question": "q".repeat(QUESTION_MAX + 1), "data": "d" })), &env).err().unwrap();
        assert!(e.message().contains("10000 limit"));
        assert!(run(&step(json!({ "question": "", "data": "d" })), &env).err().unwrap().message().contains("Question is empty"));
        let o = run(&step(json!({ "question": "Q?", "data": "{{ nothing }}" })), &env).unwrap();
        assert_eq!(o.output["confident"], false);
    }
}
