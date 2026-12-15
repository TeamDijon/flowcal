//! Writing a workflow back in the shape of Flow's export (`flowcal export`).
//!
//! A `.flow` file is `<64-hex checksum>:<JSON body>`. Flow's import checks the checksum: the store's
//! `automationFlowFileParse` accepts fbe-B's export as it is and refuses the same body under a zeroed checksum or with
//! none ("flowFileContent must contain a valid exported .flow file.") [V a development store, 2026-11-23, read-only]. Flowcal
//! never makes or forges that checksum (Shopify's API terms; README). So:
//! - the body is written in the export's shape, key for key in the export's order [V fbe-B.flow]: what the API's
//!   `automationWorkflowCreate(configuration:)` takes, and what Flow's editor would hold;
//! - `--flow` writes a `.flow` only when the input is an export whose body Flowcal writes back byte for byte: the
//!   merchant's file, its own checksum kept. Any other `.flow` is refused, with why.

use crate::parse::is_flow_export;
use crate::{error, Result};
use serde_json::{json, Map, Value};

/// The configuration a text holds (an export's body, an API node, an automationFlowFileParse answer, a bare one).
fn configuration(text: &str) -> Result<(Value, Value)> {
    let t = text.trim();
    let raw: Value = serde_json::from_str(is_flow_export(t).unwrap_or(t)).map_err(|e| crate::FlowError::Error(format!("not JSON: {e}")))?;
    let (cfg, name) = if let Some(p) = raw.get("automationFlowFileParse").filter(|p| !p.is_null()) {
        (p.get("configuration").cloned().unwrap_or(Value::Null), p.get("name").cloned())
    } else if let Some(c) = raw.get("configuration").filter(|c| !c.is_null()) {
        (c.clone(), raw.get("name").cloned())
    } else {
        (raw.clone(), None)
    };
    let cfg = match cfg {
        Value::String(s) => serde_json::from_str(&s).map_err(|e| crate::FlowError::Error(format!("configuration is not JSON: {e}")))?,
        v => v,
    };
    if cfg.pointer("/root/steps").and_then(Value::as_array).is_none() {
        return error("not a Flow configuration: root.steps missing");
    }
    let name = name.filter(|n| !n.is_null()).or_else(|| cfg.pointer("/root/workflow_name").cloned()).unwrap_or(Value::Null);
    Ok((cfg, name))
}

/// The export's body for a configuration: `{ __metadata, root: { steps, links, patched_fields, variables, note,
/// vertical_layout_enabled, workflow_name } }`, each step `{ step_id, step_position, config_field_values, task_id,
/// task_version, task_type, description, note, name }` [V fbe-B.flow]. A key the source lacks takes the export's
/// empty value; a step without a position is placed in a row, 180 apart [I: what the editor does with none].
pub fn body(text: &str) -> Result<Value> {
    let (cfg, name) = configuration(text)?;
    let root = &cfg["root"];
    let or = |v: &Value, k: &str, d: Value| v.get(k).cloned().unwrap_or(d);
    let steps: Vec<Value> = root["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, s)| {
            let mut m = Map::new();
            m.insert("step_id".into(), or(s, "step_id", Value::Null));
            m.insert("step_position".into(), or(s, "step_position", json!([180 * (i as i64 + 1), 0])));
            m.insert("config_field_values".into(), or(s, "config_field_values", json!([])));
            m.insert("task_id".into(), or(s, "task_id", Value::Null));
            m.insert("task_version".into(), or(s, "task_version", Value::Null));
            m.insert("task_type".into(), or(s, "task_type", Value::Null));
            m.insert("description".into(), or(s, "description", Value::Null));
            m.insert("note".into(), or(s, "note", Value::Null));
            m.insert("name".into(), or(s, "name", Value::Null));
            Value::Object(m)
        })
        .collect();
    let mut r = Map::new();
    r.insert("steps".into(), Value::Array(steps));
    r.insert("links".into(), or(root, "links", json!([])));
    r.insert("patched_fields".into(), or(root, "patched_fields", json!([])));
    r.insert("variables".into(), or(root, "variables", json!([])));
    r.insert("note".into(), or(root, "note", Value::Null));
    r.insert("vertical_layout_enabled".into(), or(root, "vertical_layout_enabled", json!(true)));
    r.insert("workflow_name".into(), name);
    Ok(json!({ "__metadata": or(&cfg, "__metadata", json!({ "version": 0.1 })), "root": Value::Object(r) }))
}

/// A `.flow` file: the input itself when it is an export whose body Flowcal writes back unchanged; else an error.
pub fn flow_file(text: &str) -> Result<String> {
    let t = text.trim();
    let Some(original) = is_flow_export(t) else {
        return error("export --flow: the input is not a .flow export. Flowcal does not make a .flow checksum (Shopify's; never forged): import the body with automationWorkflowCreate, or export the workflow from Flow's editor");
    };
    let written = serde_json::to_string(&body(t)?).expect("JSON");
    if written != original {
        return error("export --flow: the body Flowcal writes differs from the export's, so the export's checksum would not hold; Flowcal does not make one (never forged)");
    }
    Ok(t.to_string())
}
