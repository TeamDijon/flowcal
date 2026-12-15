//! Loading a Flow workflow configuration from what the desk can obtain:
//! - the Admin API's JSON (an `automationWorkflows` node, an `automationFlowFileParse` result, or a bare configuration);
//! - a `.flow` export: `<64-hex checksum>:<JSON>`. The checksum is stripped and never forged (Shopify's API terms).
//! Only configuration version 0.1 is read.

use crate::{error, Result};
use std::collections::HashMap;
use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
pub struct Step {
    pub id: String,
    pub task_id: Value,
    pub kind: String,
    pub name: Value,
    /// The step's `task_version` ("0.1", "v1"), as text; "" when absent.
    pub version: String,
    /// config_field_id -> the store's raw value (usually a string).
    pub fields: Map<String, Value>,
}

impl Step {
    pub fn task_id(&self) -> &str {
        self.task_id.as_str().unwrap_or("")
    }
    pub fn field(&self, id: &str) -> Option<&Value> {
        self.fields.get(id)
    }
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "taskId": self.task_id, "type": self.kind, "name": self.name, "fields": self.fields })
    }
}

#[derive(Debug, Clone)]
pub struct Link {
    pub from: String,
    pub port: String,
    pub to: String,
    /// The link as the configuration holds it.
    pub raw: Value,
}

#[derive(Debug, Clone)]
pub struct Workflow {
    pub name: Value,
    pub version: Value,
    pub steps: Vec<Step>,
    pub links: Vec<Link>,
    index: HashMap<String, usize>,
    outgoing: Vec<Vec<(usize, usize)>>,
    pub trigger: usize,
    /// `root.patched_fields`: metafield variables (`order.vipFlag.value`), handle -> the owner type and the metafield.
    pub patched: Vec<Patched>,
}

/// A metafield variable: `{ handle: "vipFlag", field: "metafield", patched_type: "Order", arguments: { namespace,
/// key } }` reads as `vipFlag: metafield(namespace:, key:)` on an Order [V stress 11-23, l1-conditions probe-p3-alias.json
/// saved].
#[derive(Debug, Clone)]
pub struct Patched {
    pub handle: String,
    pub owner: String,
    pub namespace: String,
    pub key: String,
}

impl Workflow {
    pub fn step(&self, id: &str) -> Option<&Step> {
        self.index.get(id).map(|&i| &self.steps[i])
    }
    pub fn trigger(&self) -> &Step {
        &self.steps[self.trigger]
    }
    /// The steps reached from a step's port, in link order (indexes into `steps`).
    pub fn next(&self, step_id: &str, port: &str) -> Vec<usize> {
        let Some(&i) = self.index.get(step_id) else { return vec![] };
        self.outgoing[i].iter()
            .filter_map(|&(link, to)| (self.links[link].port == port).then_some(to))
            .collect()
    }
    /// The conformance `parse` result: { name, version, trigger, steps, links }.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "version": self.version,
            "trigger": self.trigger().id,
            "steps": self.steps.iter().map(Step::to_json).collect::<Vec<_>>(),
            "links": self.links.iter().map(|l| l.raw.clone()).collect::<Vec<_>>(),
        })
    }
}

pub fn is_flow_export(t: &str) -> Option<&str> {
    let b = t.as_bytes();
    if b.len() > 66 && b[..64].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)) && b[64] == b':' && b[65] == b'{' && t.ends_with('}') {
        Some(&t[65..])
    } else {
        None
    }
}

pub fn parse_text(text: &str) -> Result<Workflow> {
    let t = text.trim();
    let body = is_flow_export(t).unwrap_or(t);
    let raw: Value = serde_json::from_str(body).map_err(|e| crate::FlowError::Error(format!("not JSON: {e}")))?;
    normalise(&raw)
}

pub fn load_workflow(path: &std::path::Path) -> Result<Workflow> {
    let text = std::fs::read_to_string(path).map_err(|e| crate::FlowError::Error(format!("{}: {e}", path.display())))?;
    parse_text(&text)
}

fn non_null(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| !x.is_null())
}

fn check_cycles(steps: &[Step], outgoing: &[Vec<(usize, usize)>]) -> Result<()> {
    let mut done = vec![false; steps.len()];
    let mut active = vec![None; steps.len()];
    let mut path = Vec::new();
    for start in 0..steps.len() {
        if done[start] {
            continue;
        }
        active[start] = Some(0);
        path.push((start, 0));
        while let Some((node, next)) = path.last_mut() {
            let node = *node;
            let Some(&(_, to)) = outgoing[node].get(*next) else {
                done[node] = true;
                active[node] = None;
                path.pop();
                continue;
            };
            *next += 1;
            if let Some(first) = active[to] {
                let mut ids: Vec<_> = path[first..].iter().map(|&(i, _)| steps[i].id.as_str()).collect();
                ids.push(&steps[to].id);
                return error(format!("links form a cycle: {}", ids.join(" -> ")));
            }
            if !done[to] {
                active[to] = Some(path.len());
                path.push((to, 0));
            }
        }
    }
    Ok(())
}

pub fn normalise(raw: &Value) -> Result<Workflow> {
    let mut name = non_null(raw.get("name")).or_else(|| non_null(raw.pointer("/root/workflow_name"))).cloned();
    let mut cfg = raw;
    if let Some(p) = non_null(raw.get("automationFlowFileParse")) {
        name = p.get("name").cloned();
        cfg = p.get("configuration").unwrap_or(&Value::Null);
    } else if let Some(c) = non_null(raw.get("configuration")) {
        cfg = c;
    }
    let Some(steps_raw) = cfg.pointer("/root/steps").and_then(Value::as_array) else {
        return error("not a Flow configuration: root.steps missing");
    };
    let version = cfg.pointer("/__metadata/version").cloned().unwrap_or(Value::Null);
    if version.as_f64() != Some(0.1) {
        let shown = if version.is_null() { "undefined".to_string() } else { version.to_string() };
        return error(format!("configuration version {shown}: Flowcal 0.1 reads 0.1 only"));
    }
    let name = non_null(name.as_ref()).or_else(|| non_null(cfg.pointer("/root/workflow_name"))).cloned().unwrap_or(Value::Null);
    let mut steps = Vec::new();
    for s in steps_raw {
        let mut fields = Map::new();
        for f in s.get("config_field_values").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = f.get("config_field_id").and_then(Value::as_str) {
                fields.insert(id.to_string(), f.get("value").cloned().unwrap_or(Value::Null));
            }
        }
        steps.push(Step {
            id: id_string(s.get("step_id")),
            task_id: s.get("task_id").cloned().unwrap_or(Value::Null),
            kind: s.get("task_type").and_then(Value::as_str).unwrap_or("").to_string(),
            name: s.get("name").cloned().unwrap_or(Value::Null),
            version: match s.get("task_version") {
                Some(Value::String(v)) => v.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => String::new(),
            },
            fields,
        });
    }
    let mut index = HashMap::new();
    for (i, step) in steps.iter().enumerate() {
        index.entry(step.id.clone()).or_insert(i);
    }
    let mut outgoing = vec![vec![]; steps.len()];
    let mut links = Vec::new();
    for l in cfg.pointer("/root/links").and_then(Value::as_array).into_iter().flatten() {
        let (from, to) = (id_string(l.get("from_step_id")), id_string(l.get("to_step_id")));
        let (Some(&src), Some(&dst)) = (index.get(&from), index.get(&to)) else {
            return error(format!("link to an unknown step: {l}"));
        };
        outgoing[src].push((links.len(), dst));
        links.push(Link { from, to, port: l.get("from_port_id").and_then(Value::as_str).unwrap_or("").to_string(), raw: l.clone() });
    }
    let triggers: Vec<usize> = steps.iter().enumerate().filter(|(_, s)| s.kind == "TRIGGER").map(|(i, _)| i).collect();
    if triggers.len() != 1 {
        return error(format!("expected one TRIGGER step, found {}", triggers.len()));
    }
    check_cycles(&steps, &outgoing)?;
    let s = |v: &Value, p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let patched = cfg.pointer("/root/patched_fields").and_then(Value::as_array).into_iter().flatten()
        .filter(|p| p.get("field").and_then(Value::as_str) == Some("metafield"))
        .map(|p| {
            // `arguments` is an object in the API's answer, and JSON text in a `.flow` export:
            // "{\"key\":\"gold_embellished\",\"namespace\":\"custom\"}" [V a real export, henrik/thepugautomatic.com-eleventy
            // "Synchronise variant inventory quantity.flow", read 2026-11-24, fresh-gecko-tfcn].
            let args = match p.get("arguments") {
                Some(Value::String(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
                Some(v) => v.clone(),
                None => Value::Null,
            };
            Patched { handle: s(p, "/handle"), owner: s(p, "/patched_type"), namespace: s(&args, "/namespace"), key: s(&args, "/key") }
        })
        .filter(|p| !p.handle.is_empty())
        .collect();
    Ok(Workflow { name, version, steps, links, index, outgoing, trigger: triggers[0], patched })
}

fn id_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(x) => x.to_string(),
    }
}

/// A field value that wraps a Liquid template: {"value":"{{ order.id }}","default_value":"order.id"} -> the template.
pub fn field_template(v: &Value) -> Value {
    if let Value::String(s) = v {
        if s.starts_with('{') && s.contains("\"value\"") {
            if let Ok(o) = serde_json::from_str::<Value>(s) {
                if let Some(t) = o.get("value").filter(|t| t.as_str().is_some_and(|s| !s.trim().is_empty())) {
                    return t.clone();
                }
                // No value given: the default, an environment path (`order.id`), as Flow's templates write their
                // resource fields: {"value":null,"default_value":"order.id"} [V Flow's templates; I: rendered as
                // `{{ order.id }}`].
                if let Some(p) = o.get("default_value").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) {
                    return Value::String(format!("{{{{ {} }}}}", p.trim()));
                }
                if let Some(t) = o.get("value").filter(|t| t.is_string()) {
                    return t.clone();
                }
                // Neither a value nor a default: blank (a field the merchant fills).
                if o.get("default_value").is_some() {
                    return Value::String(String::new());
                }
            }
        }
    }
    v.clone()
}

/// A list field: a JSON list (as itself or as its text), or a single value.
pub fn field_list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Array(a)) => a,
            _ => vec![v.clone()],
        },
        _ => vec![v.clone()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_name_only_the_repeated_path() {
        for (last, cycle) in [(2, "2 -> 2"), (3, "2 -> 3 -> 2"), (5, "2 -> 3 -> 4 -> 5 -> 2")] {
            let steps: Vec<_> = (1..=last).map(|i| json!({"step_id": i, "task_type": if i == 1 { "TRIGGER" } else { "ACTION" }})).collect();
            let links: Vec<_> = (1..=last).map(|i| json!({"from_step_id": i, "from_port_id": "output", "to_step_id": if i == last { 2 } else { i + 1 }})).collect();
            let raw = json!({"__metadata": {"version": 0.1}, "root": {"steps": steps, "links": links}});
            assert_eq!(normalise(&raw).unwrap_err().message(), format!("links form a cycle: {cycle}"));
        }
    }

    #[test]
    fn for_each_body_and_after_are_separate_paths() {
        let wf = parse_text(include_str!("../../../fixtures/workflows/sidekick-sample.json")).unwrap();
        assert_eq!(wf.steps[wf.next("4", "loop_body")[0]].id, "5");
        assert_eq!(wf.steps[wf.next("4", "after")[0]].id, "7");
    }
}
