//! Flow's task catalogue, embedded: `catalog/tasks.json`, written by scripts/catalog.mjs from the store's
//! automationTasks (fixtures/live/tasks.json, a development store, 2026-11-22).

use serde_json::Value;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct CatalogTask {
    pub task_id: String,
    pub version: String,
    pub task_type: String,
    pub label: String,
    /// (config field id, required)
    pub fields: Vec<(String, bool)>,
    /// (config field id, the editor's label, the store's default value): what the Sidekick prompt names a field by,
    /// and the value an absent field stands for (sidekick.rs). Empty where the catalogue file has none.
    pub field_info: Vec<(String, String, String)>,
    pub ports: Vec<String>,
    /// The return fields (name, GraphQL type): a trigger's params and env keys (engine.rs, the trigger's trace).
    pub returns: Vec<(String, String)>,
    /// The connector's name: "Flow", "Shopify", or the app's ("Klaviyo").
    pub connector: String,
}

const TEXT: &str = include_str!("../../catalog/tasks.json");
/// Older versions Flow's templates still pin, read from the store by oracle/task-versions.mjs.
const VERSIONS: &str = include_str!("../../catalog/task-versions.json");
/// The apps' tasks Flow's templates use, read from the store by oracle/app-tasks.mjs (the app connector, apps.rs).
const APPS: &str = include_str!("../../catalog/app-tasks.json");

pub fn apps() -> &'static [CatalogTask] {
    static C: OnceLock<Vec<CatalogTask>> = OnceLock::new();
    C.get_or_init(|| read(APPS))
}

/// An app's task at a version, or at any version the file holds; an extension loaded with `--app` first (appext.rs).
pub fn app(task_id: &str, version: &str) -> Option<&'static CatalogTask> {
    if let Some(t) = extra(task_id) {
        return Some(t);
    }
    apps().iter().find(|t| t.task_id == task_id && t.version == version).or_else(|| apps().iter().find(|t| t.task_id == task_id))
}

static EXTRA: std::sync::Mutex<Vec<&'static CatalogTask>> = std::sync::Mutex::new(Vec::new());

/// Adds an app task read from an extension's TOML (appext.rs), for the process's life.
pub fn add_extra(t: CatalogTask) {
    let mut l = EXTRA.lock().expect("the extras");
    l.retain(|x| x.task_id != t.task_id);
    l.push(Box::leak(Box::new(t)));
}

/// The store's own description of an app task (catalog/app-tasks.json), an extension's set aside.
pub fn app_from_store(task_id: &str) -> Option<&'static CatalogTask> {
    apps().iter().find(|t| t.task_id == task_id)
}

pub fn clear_extra() {
    EXTRA.lock().expect("the extras").clear();
}

fn extra(task_id: &str) -> Option<&'static CatalogTask> {
    EXTRA.lock().expect("the extras").iter().find(|t| t.task_id == task_id).copied()
}

/// A task, Flow's or Shopify's or an app's.
pub fn any(task_id: &str) -> Option<&'static CatalogTask> {
    get(task_id).or_else(|| app(task_id, ""))
}

pub fn all() -> &'static [CatalogTask] {
    static C: OnceLock<Vec<CatalogTask>> = OnceLock::new();
    C.get_or_init(|| read(TEXT))
}

fn older() -> &'static [CatalogTask] {
    static C: OnceLock<Vec<CatalogTask>> = OnceLock::new();
    C.get_or_init(|| read(VERSIONS))
}

/// A step's task at the step's own version (`task_version`): the older version when the store gave it
/// (catalog/task-versions.json), else the catalogue's (Flowcal does not refuse a version it does not hold [I]).
pub fn for_step(task_id: &str, version: &str) -> Option<&'static CatalogTask> {
    extra(task_id).or_else(|| older().iter().find(|t| t.task_id == task_id && t.version == version)).or_else(|| get(task_id)).or_else(|| app(task_id, version))
}

fn read(text: &str) -> Vec<CatalogTask> {
    {
        let v: Value = serde_json::from_str(text).expect("a catalogue file is JSON");
        let s = |t: &Value, k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        v["tasks"]
            .as_array()
            .expect("catalog/tasks.json has tasks")
            .iter()
            .map(|t| CatalogTask {
                task_id: s(t, "taskId"),
                version: s(t, "version"),
                task_type: s(t, "taskType"),
                label: s(t, "label"),
                fields: t["configFields"].as_array().into_iter().flatten().map(|f| (s(f, "id"), f["required"] == Value::Bool(true))).collect(),
                field_info: t["configFields"].as_array().into_iter().flatten().map(|f| (s(f, "id"), s(f, "label"), s(f, "default"))).collect(),
                returns: t["returnFields"].as_array().into_iter().flatten().map(|f| (s(f, "name"), s(f, "type"))).collect(),
                connector: t["connector"].get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                ports: t["outputPortIds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
            })
            .collect()
    }
}

pub fn get(task_id: &str) -> Option<&'static CatalogTask> {
    all().iter().find(|t| t.task_id == task_id)
}
