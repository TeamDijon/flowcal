//! Sidekick builds the flow, Flowcal checks it (the captain's idea, 2026-11-24; fresh-gecko-tfcn).
//!
//! A `.flow` file cannot be made: its checksum is keyed with a secret Shopify holds (notes/flow-checksum.md,
//! flowcal#33). So instead of a ready-to-import file, Flowcal writes a ready-to-paste prompt for Sidekick, Shopify's
//! assistant in the Flow editor, from the workflow model it has validated (`prompt`). Sidekick builds the flow in the
//! editor; the flow's export (or its API JSON) comes back, and `compare` pairs it with the model step by step: what
//! matches, what is only written differently (`equivalent`), and what differs. Sidekick's output is checked, never
//! trusted.
//!
//! Pairing does not use step ids (the editor gives its own): it walks both graphs from the trigger, port by port
//! (`output`, `true`, `false`, `loop_body`, `after`). Compared per step: the task, its version, every config field.
//! Ignored: step ids, positions, names, descriptions, notes, the workflow's tags (Sidekick's carry `sidekick`, places
//! a development store/flow.md). A field's value is `equivalent` when it differs only in writing:
//! - a condition: the readable form and the export's tree alike, the item variable's name aside (condition::canonical);
//! - Liquid: `{{x}}` and `{{ x }}`; a template wrapped (`{"value":..,"default_value":..}`) or not;
//! - JSON text: the same value, spaced or keyed in another order;
//! - Run code's script, input and schema: line endings and trailing spaces;
//! - a field absent on one side and the store's default on the other (catalog/tasks.json).
//! Everything else that differs is `differs`. A missing or an extra step or link is a difference too.

use crate::condition;
use crate::parse::{field_template, parse_text, Link, Step, Workflow};
use crate::tasks::catalog;
use crate::{error, Result};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------------------------------------------
// The walk: both graphs from the trigger, port by port.

/// The steps in the order a depth-first walk from the trigger reaches them (a branch or a loop's body whole before
/// the next port; ports in a fixed order): the order a person builds them in. Then any step not reached.
fn walk_order(wf: &Workflow) -> Vec<usize> {
    fn visit(wf: &Workflow, i: usize, seen: &mut Vec<usize>) {
        if seen.contains(&i) {
            return;
        }
        seen.push(i);
        let id = wf.steps[i].id.clone();
        for port in ports_of(wf, &id) {
            for n in wf.next(&id, &port) {
                visit(wf, n, seen);
            }
        }
    }
    let mut seen = vec![];
    visit(wf, wf.trigger, &mut seen);
    seen.extend((0..wf.steps.len()).filter(|k| !seen.contains(k)).collect::<Vec<_>>());
    seen
}

/// A step's ports with links, in the order the prompt and the walk take them.
fn ports_of(wf: &Workflow, step_id: &str) -> Vec<String> {
    const ORDER: [&str; 5] = ["output", "true", "false", "loop_body", "after"];
    let mut ports: Vec<String> = wf.links.iter().filter(|l| l.from == step_id).map(|l| l.port.clone()).collect();
    ports.dedup();
    ports.sort_by_key(|p| (ORDER.iter().position(|o| o == p).unwrap_or(ORDER.len()), p.clone()));
    ports.dedup();
    ports
}

/// Pairs the model's steps with the export's: (model index, export index).
fn pair(m: &Workflow, e: &Workflow) -> Vec<(usize, usize)> {
    let mut pairs = vec![(m.trigger, e.trigger)];
    let mut i = 0;
    while i < pairs.len() {
        let (mi, ei) = pairs[i];
        let (mid, eid) = (m.steps[mi].id.clone(), e.steps[ei].id.clone());
        let mut ports = ports_of(m, &mid);
        ports.extend(ports_of(e, &eid).into_iter().filter(|p| !ports_of(m, &mid).contains(p)));
        for port in ports {
            let mut free_m: Vec<usize> = m.next(&mid, &port).into_iter().filter(|x| !pairs.iter().any(|p| p.0 == *x)).collect();
            let mut free_e: Vec<usize> = e.next(&eid, &port).into_iter().filter(|x| !pairs.iter().any(|p| p.1 == *x)).collect();
            // The same task first, then what is left in link order (a step on that port with another task: differs).
            let mut k = 0;
            while k < free_m.len() {
                if let Some(j) = free_e.iter().position(|x| e.steps[*x].task_id() == m.steps[free_m[k]].task_id()) {
                    pairs.push((free_m.remove(k), free_e.remove(j)));
                } else {
                    k += 1;
                }
            }
            pairs.extend(free_m.into_iter().zip(free_e));
        }
        i += 1;
    }
    pairs
}

// ---------------------------------------------------------------------------------------------------------------
// Values: what counts as the same.

fn is_run_code_text(task: &str, field: &str) -> bool {
    task == "shopify::flow::run_code" && matches!(field, "script" | "input" | "output_schema")
}

/// The store's default for a field (the catalogue), "" when it holds none.
fn default_of(task: &str, version: &str, field: &str) -> String {
    catalog::for_step(task, version)
        .and_then(|t| t.field_info.iter().find(|(f, _, _)| f == field).map(|(_, _, d)| d.clone()))
        .unwrap_or_default()
}

/// A raw field value as text: the store's values are strings; another JSON value is written as JSON; absent or null
/// is the store's default.
fn raw_text(v: Option<&Value>, default: &str) -> String {
    match v {
        None | Some(Value::Null) => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(x) => x.to_string(),
    }
}

fn liquid_spacing(s: &str) -> String {
    static R: std::sync::OnceLock<(regex::Regex, regex::Regex)> = std::sync::OnceLock::new();
    let (open, close) = R.get_or_init(|| {
        (regex::Regex::new(r"(\{\{-?|\{%-?)\s*").expect("pattern"), regex::Regex::new(r"\s*(-?\}\}|-?%\})").expect("pattern"))
    });
    close.replace_all(&open.replace_all(s, "$1 "), " $1").into_owned()
}

fn line_ends(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_string()
}

/// What a value means, for comparison: a condition's canonical form, a JSON value, or the text with Liquid spacing
/// (Run code's texts: line ends) evened out.
fn meaning(task: &str, field: &str, text: &str) -> Value {
    if task == "shopify::flow::condition" && field == "condition" {
        if let Ok(c) = condition::condition_source(&Value::String(text.to_string())).and_then(|s| condition::canonical(&s)) {
            return json!({ "condition": c });
        }
    }
    if is_run_code_text(task, field) {
        return Value::String(line_ends(text));
    }
    // A schedule: its rules, whether given as Flow's JSON list or as one bare rule.
    if task == "shopify::flow::scheduled_time" && field == "recurrence" {
        let rules = serde_json::from_str::<Vec<String>>(text.trim()).unwrap_or_else(|_| vec![text.to_string()]);
        return json!({ "recurrence": rules.iter().map(|r| line_ends(r)).collect::<Vec<_>>() });
    }
    let t = field_template(&Value::String(text.to_string()));
    let t = t.as_str().unwrap_or(text);
    let trimmed = t.trim();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            // An empty list is an empty field (a list field left blank, `[]` or absent).
            if v.as_array().is_some_and(Vec::is_empty) {
                return Value::String(String::new());
            }
            return spaced(&v);
        }
    }
    Value::String(liquid_spacing(t))
}

/// Liquid spacing evened out inside a JSON value's strings (a tag list's templates).
fn spaced(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(liquid_spacing(s)),
        Value::Array(a) => Value::Array(a.iter().map(spaced).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), spaced(x))).collect()),
        x => x.clone(),
    }
}

/// Where two texts part: "line N: model `...`, export `...`" for a long or multi-line value.
fn first_difference(a: &str, b: &str) -> String {
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let n = la.iter().zip(&lb).position(|(x, y)| x != y).unwrap_or(la.len().min(lb.len()));
    let show = |l: Option<&&str>| l.map_or_else(|| "(no line)".to_string(), |s| format!("`{}`", clip(s, 120)));
    format!("first difference at line {}: model {}, export {} ({} lines against {})", n + 1, show(la.get(n)), show(lb.get(n)), la.len(), lb.len())
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

fn label_of(task: &str, version: &str) -> String {
    catalog::for_step(task, version).map_or_else(|| task.to_string(), |t| t.label.clone())
}

fn field_label(task: &str, version: &str, field: &str) -> String {
    catalog::for_step(task, version)
        .and_then(|t| t.field_info.iter().find(|(f, _, _)| f == field).map(|(_, l, _)| l.clone()))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| field.to_string())
}

/// One step of the model against its pair in the export: the field rows and the step's verdict.
fn compare_step(ms: &Step, es: &Step) -> (String, Vec<Value>) {
    let task = ms.task_id();
    if task != es.task_id() {
        let row = json!({ "field": "task", "label": "Task", "verdict": "differs", "model": task, "export": es.task_id(), "why": format!("the model has {} ({}), the export {} ({})", label_of(task, &ms.version), task, label_of(es.task_id(), &es.version), es.task_id()) });
        return ("differs".into(), vec![row]);
    }
    let mut rows = vec![];
    // A model that pins no version leaves it to the editor (a model written by hand).
    if !ms.version.is_empty() && ms.version != es.version {
        rows.push(json!({ "field": "task_version", "label": "Task version", "verdict": "differs", "model": ms.version, "export": es.version, "why": format!("the model pins version {}, the export has {} (the editor's current version?): another version may run differently", ms.version, es.version) }));
    }
    let mut ids: Vec<&String> = ms.fields.keys().collect();
    ids.extend(es.fields.keys().filter(|k| !ms.fields.contains_key(*k)));
    for id in ids {
        let default = default_of(task, &ms.version, id);
        let (a, b) = (raw_text(ms.fields.get(id), &default), raw_text(es.fields.get(id), &default));
        let absent = |s: &Step| !s.fields.contains_key(id.as_str());
        let (verdict, why) = if a == b && absent(ms) == absent(es) {
            ("match", String::new())
        } else if a == b {
            ("equivalent", format!("absent on one side, the store's default (`{}`) on the other", clip(&default, 60)))
        } else if meaning(task, id, &a) == meaning(task, id, &b) {
            let how = if task == "shopify::flow::condition" {
                "the same condition, written differently (form, spacing or the item variable's name)"
            } else if is_run_code_text(task, id) {
                "the same text but for line endings and trailing spaces"
            } else {
                "the same value, written differently (Liquid spacing, the template's wrapper, or JSON layout)"
            };
            ("equivalent", how.to_string())
        } else if a.contains('\n') || b.contains('\n') || a.len() > 120 || b.len() > 120 {
            ("differs", first_difference(&a, &b))
        } else {
            ("differs", format!("model `{a}`, export `{b}`"))
        };
        rows.push(json!({ "field": id, "label": field_label(task, &ms.version, id), "verdict": verdict, "model": a, "export": b, "why": why }));
    }
    let verdict = if rows.iter().any(|r| r["verdict"] == "differs") {
        "differs"
    } else if rows.iter().any(|r| r["verdict"] == "equivalent") {
        "equivalent"
    } else {
        "match"
    };
    (verdict.into(), rows)
}

/// The model against Sidekick's flow (its `.flow` export, or the API JSON of `automationWorkflows`).
pub fn compare(model_text: &str, export_text: &str) -> Result<Value> {
    let m = parse_text(model_text).map_err(|e| crate::FlowError::Error(format!("the model: {}", e.message())))?;
    let e = parse_text(export_text).map_err(|e| crate::FlowError::Error(format!("the export: {}", e.message())))?;
    let pairs = pair(&m, &e);
    let to_e = |mi: usize| pairs.iter().find(|p| p.0 == mi).map(|p| p.1);
    let to_m = |ei: usize| pairs.iter().find(|p| p.1 == ei).map(|p| p.0);

    let mut steps = vec![];
    for mi in walk_order(&m) {
        let ms = &m.steps[mi];
        let row = match to_e(mi) {
            Some(ei) => {
                let es = &e.steps[ei];
                let (verdict, fields) = compare_step(ms, es);
                json!({ "modelStep": ms.id, "exportStep": es.id, "taskId": ms.task_id(), "label": label_of(ms.task_id(), &ms.version), "verdict": verdict, "fields": fields })
            }
            None => json!({ "modelStep": ms.id, "exportStep": null, "taskId": ms.task_id(), "label": label_of(ms.task_id(), &ms.version), "verdict": "missing", "fields": [] }),
        };
        steps.push(row);
    }
    for ei in walk_order(&e).into_iter().filter(|ei| to_m(*ei).is_none()) {
        let es = &e.steps[ei];
        steps.push(json!({ "modelStep": null, "exportStep": es.id, "taskId": es.task_id(), "label": label_of(es.task_id(), &es.version), "verdict": "extra", "fields": [] }));
    }

    // Links: each model link and its image in the export; then the export's links with no model link.
    let idx = |wf: &Workflow, id: &str| wf.steps.iter().position(|s| s.id == id);
    let has = |wf: &Workflow, from: &str, port: &str, to: &str| wf.links.iter().any(|l| l.from == from && l.port == port && l.to == to);
    let mut links = vec![];
    for l in &m.links {
        let image = (idx(&m, &l.from).and_then(to_e), idx(&m, &l.to).and_then(to_e));
        let found = matches!(image, (Some(a), Some(b)) if has(&e, &e.steps[a].id, &l.port, &e.steps[b].id));
        links.push(json!({ "text": format!("{} -> {}", l.from, l.to), "port": l.port, "verdict": if found { "match" } else { "missing" } }));
    }
    let name_in_model = |id: &str| match idx(&e, id).and_then(to_m) {
        Some(mi) => m.steps[mi].id.clone(),
        None => format!("(extra {id})"),
    };
    for l in &e.links {
        let back = (idx(&e, &l.from).and_then(to_m), idx(&e, &l.to).and_then(to_m));
        let found = matches!(back, (Some(a), Some(b)) if has(&m, &m.steps[a].id, &l.port, &m.steps[b].id));
        if !found {
            links.push(json!({ "text": format!("{} -> {}", name_in_model(&l.from), name_in_model(&l.to)), "port": l.port, "verdict": "extra" }));
        }
    }

    // Metafield variables (root.patched_fields): the model's must be there.
    let key = |p: &crate::parse::Patched| format!("{} on {}: {}.{}", p.handle, p.owner, p.namespace, p.key);
    let variables: Vec<Value> = m.patched.iter().map(|p| json!({ "variable": key(p), "verdict": if e.patched.iter().any(|q| key(q) == key(p)) { "match" } else { "missing" } }))
        .chain(e.patched.iter().filter(|q| !m.patched.iter().any(|p| key(p) == key(q))).map(|q| json!({ "variable": key(q), "verdict": "extra" })))
        .collect();

    let count = |v: &[Value], what: &str| v.iter().filter(|x| x["verdict"] == what).count();
    let ok = ["differs", "missing", "extra"].iter().all(|w| count(&steps, w) == 0 && count(&links, w) == 0 && count(&variables, w) == 0);
    Ok(json!({
        "ok": ok,
        "workflow": { "model": m.name, "export": e.name },
        "steps": steps,
        "links": links,
        "variables": variables,
        "summary": {
            "steps": m.steps.len(), "match": count(&steps, "match"), "equivalent": count(&steps, "equivalent"),
            "differs": count(&steps, "differs"), "missing": count(&steps, "missing"), "extra": count(&steps, "extra"),
            "links": m.links.len(), "linksMatch": count(&links, "match"), "linksMissing": count(&links, "missing"), "linksExtra": count(&links, "extra"),
            "variablesMissing": count(&variables, "missing"), "variablesExtra": count(&variables, "extra"),
        },
    }))
}

/// The report as lines for a person: one line per step, each field that is not a plain match under it, the links
/// that differ, then the verdict (MATCHES or DIFFERS).
pub fn text(r: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut out = format!("model {} against export {}\n", r["workflow"]["model"].as_str().unwrap_or("(unnamed)"), r["workflow"]["export"].as_str().unwrap_or("(unnamed)"));
    for st in r["steps"].as_array().into_iter().flatten() {
        let ids = match (st["modelStep"].as_str(), st["exportStep"].as_str()) {
            (Some(a), Some(b)) => format!("{a} = {}", clip(b, 12)),
            (Some(a), None) => format!("{a} = (none)"),
            (None, Some(b)) => format!("(none) = {}", clip(b, 12)),
            _ => String::new(),
        };
        out += &format!("  {:<10} {:<20} {} ({})\n", s(&st["verdict"]).to_uppercase(), ids, s(&st["label"]), s(&st["taskId"]));
        for f in st["fields"].as_array().into_iter().flatten().filter(|f| f["verdict"] != "match") {
            out += &format!("             {} {}: {}\n", s(&f["verdict"]), s(&f["field"]), s(&f["why"]));
        }
    }
    for l in r["links"].as_array().into_iter().flatten().filter(|l| l["verdict"] != "match") {
        out += &format!("  link {} {} on port `{}`\n", s(&l["verdict"]), s(&l["text"]), s(&l["port"]));
    }
    for v in r["variables"].as_array().into_iter().flatten().filter(|v| v["verdict"] != "match") {
        out += &format!("  metafield variable {} {}\n", s(&v["verdict"]), s(&v["variable"]));
    }
    let n = &r["summary"];
    out += &format!(
        "steps {}: {} match, {} equivalent, {} differ, {} missing, {} extra; links {}: {} match, {} missing, {} extra: {}\n",
        n["steps"], n["match"], n["equivalent"], n["differs"], n["missing"], n["extra"], n["links"], n["linksMatch"], n["linksMissing"], n["linksExtra"],
        if r["ok"] == true { "MATCHES" } else { "DIFFERS" }
    );
    out
}

// ---------------------------------------------------------------------------------------------------------------
// The prompt, in named variants: each round of the eval's hill climb (shorter prompt, same scores) is one variant,
// so a round's prompts can be written again (`flowcal prompt --variant v2`; fixtures/sidekick/evals/README.md).

/// How a variant writes the prompt.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    /// The rules at the top: 2 the full five, 1 the short form, 0 none.
    pub rules: u8,
    /// A "Task: <label> (`id`, version `v`)" line under each heading (else the id goes in the heading).
    pub task_line: bool,
    /// The task's id and version (else its label only).
    pub task_id: bool,
    /// A field named by the editor's label, by its id, or both.
    pub field_label: bool,
    pub field_id: bool,
    /// A condition and a recurrence also in plain words.
    pub gloss: bool,
    /// A list field as bullets, one value each (else its JSON text).
    pub bullets: bool,
    /// A port in words ("inside the loop (port `loop_body`: runs once per item) of") or only its id.
    pub port_words: bool,
    /// The opening count line and the closing request to list what was set.
    pub frame: bool,
    /// Round 0's fixes (v1 on): metafield variables, a list said to be one, an empty one left empty, an object's
    /// JSON kept, no version where the model pins none.
    pub fixes: bool,
    /// Round 1's fix (v2 on): bullets only for a list of plain values; a list of lists or objects keeps its JSON.
    pub nested: bool,
    /// Round 3 (v4 on): one opening line, `## 2. Label` headings, and the metafield variables' one-line instruction
    /// kept in the short form (v3's stand-in skipped a variable listed bare).
    pub compact: bool,
}

/// The variants, oldest first: v0 is round 0 of the evals.
pub const VARIANTS: &[(&str, Style)] = &[
    ("v0", Style { rules: 2, task_line: true, task_id: true, field_label: true, field_id: true, gloss: true, bullets: true, port_words: true, frame: true, fixes: false, nested: false, compact: false }),
    ("v1", Style { rules: 2, task_line: true, task_id: true, field_label: true, field_id: true, gloss: true, bullets: true, port_words: true, frame: true, fixes: true, nested: false, compact: false }),
    ("v2", Style { rules: 1, task_line: false, task_id: true, field_label: true, field_id: false, gloss: false, bullets: true, port_words: false, frame: false, fixes: true, nested: true, compact: false }),
    ("v3", Style { rules: 1, task_line: false, task_id: false, field_label: true, field_id: false, gloss: false, bullets: false, port_words: false, frame: false, fixes: true, nested: true, compact: false }),
    ("v4", Style { rules: 1, task_line: false, task_id: false, field_label: true, field_id: false, gloss: false, bullets: false, port_words: false, frame: false, fixes: true, nested: true, compact: true }),
];

/// The variant `flowcal prompt` writes when none is named: the shortest that held the evals' scores
/// (fixtures/sidekick/evals/README.md, the rounds table).
pub const DEFAULT_VARIANT: &str = "v4";

pub fn style(name: &str) -> Option<Style> {
    VARIANTS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// What a port is called in the prompt.
fn port_words(port: &str, st: &Style) -> String {
    if !st.port_words {
        return match port {
            "output" => "after".into(),
            p => format!("on port `{p}` of"),
        };
    }
    match port {
        "output" => "after".into(),
        "true" => "on the **true** branch (port `true`) of".into(),
        "false" => "on the **false** branch (port `false`) of".into(),
        "loop_body" => "inside the loop (port `loop_body`: runs once per item) of".into(),
        "after" => "after the loop ends (port `after`: runs once, when every item is done) of".into(),
        p => format!("on port `{p}` of"),
    }
}

/// A fence longer than any run of backticks in the text.
fn fenced(text: &str, lang: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{lang}\n{text}\n{fence}")
}

fn inline(text: &str) -> String {
    if text.contains('`') {
        format!("`` {text} ``")
    } else {
        format!("`{text}`")
    }
}

/// The recurrence in words, when the rule is a plain FREQ and INTERVAL from a DTSTART.
fn recurrence_words(rule: &str) -> Option<String> {
    let mut start = None;
    let (mut freq, mut interval, mut extra) = (None, 1i64, vec![]);
    for line in rule.lines() {
        if let Some(d) = line.strip_prefix("DTSTART") {
            let (zone, t) = d.trim_start_matches(';').split_once(':')?;
            let zone = zone.strip_prefix("TZID=").unwrap_or(if t.ends_with('Z') { "UTC" } else { "floating" });
            let t = t.trim_end_matches('Z');
            if t.len() < 13 {
                return None;
            }
            start = Some(format!("{}-{}-{} {}:{} ({zone})", &t[0..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13]));
        } else if let Some(r) = line.strip_prefix("RRULE:") {
            for part in r.split(';') {
                match part.split_once('=')? {
                    ("FREQ", f) => freq = Some(f.to_string()),
                    ("INTERVAL", n) => interval = n.parse().ok()?,
                    ("WKST", _) => {}
                    (k, v) => extra.push(format!("{k}={v}")),
                }
            }
        }
    }
    let unit = match freq?.as_str() {
        "MINUTELY" => "minute",
        "HOURLY" => "hour",
        "DAILY" => "day",
        "WEEKLY" => "week",
        "MONTHLY" => "month",
        "YEARLY" => "year",
        _ => return None,
    };
    let every = if interval == 1 { format!("every {unit}") } else { format!("every {interval} {unit}s") };
    let extra = if extra.is_empty() { String::new() } else { format!(", with {}", extra.join(", ")) };
    Some(format!("{every}, starting {}{extra}", start?))
}

/// How a field is named: **Label** (`id`), **Label**, or **id**.
fn field_name(step: &Step, id: &str, st: &Style) -> String {
    let label = field_label(step.task_id(), &step.version, id);
    match (st.field_label && label != id, st.field_id) {
        (true, true) => format!("**{label}** (`{id}`)"),
        (true, false) => format!("**{label}**"),
        _ => format!("**{id}**"),
    }
}

/// A condition field's readable source (a tree converted), or the raw text.
fn condition_text(value: &Value) -> String {
    condition::condition_source(value).unwrap_or_else(|_| raw_text(Some(value), ""))
}

/// A recurrence field's rules.
fn recurrence_rules(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_else(|_| vec![raw.to_string()])
}

/// One field of a step, as the prompt asks for it.
fn field_prompt(step: &Step, id: &str, value: &Value, st: &Style) -> String {
    let task = step.task_id();
    let name = field_name(step, id, st);
    let raw = raw_text(Some(value), "");
    if raw.trim().is_empty() {
        return format!("- {name}: leave empty.\n");
    }
    if task == "shopify::flow::condition" && id == "condition" {
        let src = condition_text(value);
        let words = if st.gloss { condition::describe(&src).map(|d| format!("In words: {d}.\n  As Flow writes it:")).unwrap_or_default() } else { String::new() };
        let head = if words.is_empty() { "exactly this condition:".to_string() } else { format!("build exactly this condition.\n  {words}") };
        return format!("- {name}: {head}\n\n{}\n\n", fenced(&src, ""));
    }
    if is_run_code_text(task, id) {
        let lang = if id == "script" { "javascript" } else { "graphql" };
        let head = if st.rules == 2 { "replace the default with exactly this text, every character kept:" } else { "exactly:" };
        return format!("- {name}: {head}\n\n{}\n\n", fenced(&raw, lang));
    }
    if task == "shopify::flow::scheduled_time" && id == "recurrence" {
        let rules = recurrence_rules(&raw);
        if !st.gloss {
            return format!("- {name}:\n\n{}\n\n", fenced(&rules.join("\n"), ""));
        }
        let words: Vec<String> = rules.iter().map(|r| recurrence_words(r).unwrap_or_else(|| "as the rule says".into())).collect();
        return format!("- {name}: {}. The rule, as Flow stores it:\n\n{}\n\n", words.join("; and "), fenced(&rules.join("\n"), ""));
    }
    let t = field_template(value);
    let t = t.as_str().map_or(raw.clone(), str::to_string);
    match serde_json::from_str::<Value>(t.trim()) {
        Ok(Value::Array(items)) if st.fixes && items.is_empty() => format!("- {name}: leave empty.\n"),
        Ok(Value::Array(items)) if st.bullets && !(st.nested && items.iter().any(|i| i.is_array() || i.is_object())) => {
            let list: Vec<String> = items.iter().map(|i| format!("  - {}", inline(&raw_text(Some(i), "")))).collect();
            let n = items.len();
            let head = match (st.fixes, st.rules) {
                (true, 2) => format!("a list of {n} {}, each exactly as written (case kept, Liquid included):", if n == 1 { "value" } else { "values" }),
                (true, _) => format!("a list of {n}:"),
                (false, 2) => format!("exactly these {n} values, each as written (case kept, Liquid included):"),
                (false, _) => format!("{n} values:"),
            };
            format!("- {name}: {head}\n{}\n", list.join("\n"))
        }
        Ok(Value::Array(_)) if st.fixes => format!("- {name}: the list {}\n", inline(t.trim())),
        Ok(Value::Object(o)) if st.fixes => {
            let words: Vec<String> = o.iter().map(|(k, v)| format!("{k} {}", raw_text(Some(v), ""))).collect();
            let gloss = if st.gloss { format!(" ({})", words.join(", ")) } else { String::new() };
            format!("- {name}: {}{gloss}\n", inline(t.trim()))
        }
        Ok(Value::Object(o)) => {
            let list: Vec<String> = o.iter().map(|(k, v)| format!("{k} {}", inline(&raw_text(Some(v), "")))).collect();
            format!("- {name}: {}.\n", list.join(", "))
        }
        _ if t.contains('\n') => format!("- {name}: exactly this text:\n\n{}\n\n", fenced(&t, "")),
        _ => format!("- {name}: {}\n", inline(&t)),
    }
}

/// The pieces of the model a prompt must carry for a rebuild to be possible, each as the prompt writes it: every
/// step's task (its id, or its label when the variant writes labels only) and every non-empty field value. The evals'
/// coverage check (`flowcal prompt --format json`): a piece missing is a prompt that cannot be followed exactly.
pub fn pieces(wf: &Workflow, st: &Style) -> Vec<(String, String)> {
    let mut out = vec![];
    if st.fixes {
        for p in &wf.patched {
            let at = format!("metafield variable {}", p.handle);
            out.extend([(at.clone(), p.handle.clone()), (at.clone(), p.namespace.clone()), (at, p.key.clone())]);
        }
    }
    for s in &wf.steps {
        let task = s.task_id();
        let what = if st.task_id { task.to_string() } else { label_of(task, &s.version) };
        out.push((format!("step {} task", s.id), what));
        for (id, value) in &s.fields {
            let raw = raw_text(Some(value), "");
            if raw.trim().is_empty() {
                continue;
            }
            let at = format!("step {} {id}", s.id);
            if task == "shopify::flow::condition" && id == "condition" {
                out.push((at, condition_text(value)));
                continue;
            }
            if is_run_code_text(task, id) {
                out.push((at, raw));
                continue;
            }
            if task == "shopify::flow::scheduled_time" && id == "recurrence" {
                out.extend(recurrence_rules(&raw).into_iter().flat_map(|r| r.lines().map(str::to_string).collect::<Vec<_>>()).map(|l| (at.clone(), l)));
                continue;
            }
            let t = field_template(value);
            let t = t.as_str().map_or(raw.clone(), str::to_string);
            match serde_json::from_str::<Value>(t.trim()) {
                Ok(Value::Array(items)) if st.bullets && !(st.nested && items.iter().any(|i| i.is_array() || i.is_object())) => out.extend(items.iter().map(|i| (at.clone(), raw_text(Some(i), "")))),
                Ok(Value::Array(items)) if st.fixes && items.is_empty() => {}
                Ok(Value::Array(_) | Value::Object(_)) if st.fixes => out.push((at, t.trim().to_string())),
                Ok(Value::Object(o)) => out.extend(o.values().map(|i| (at.clone(), raw_text(Some(i), "")))),
                _ => out.push((at, t)),
            }
        }
    }
    out
}

/// The prompt Sidekick is given for a validated model, in the default variant.
pub fn prompt(model_text: &str, name: Option<&str>) -> Result<String> {
    prompt_with(model_text, name, &style(DEFAULT_VARIANT).expect("the default variant exists"))
}

/// The prompt in a given style: refused when Flowcal's save checks refuse the model.
pub fn prompt_with(model_text: &str, name: Option<&str>, st: &Style) -> Result<String> {
    let v = crate::validate::validate_text(model_text);
    let problems: Vec<String> = v["structuralError"]["message"].as_str().map(str::to_string).into_iter()
        .chain(v["validationErrors"].as_array().into_iter().flatten().map(|e| format!("step {} {}: {}", e["stepId"].as_str().unwrap_or(""), e["configFieldId"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or(""))))
        .collect();
    if !problems.is_empty() {
        return error(format!("prompt: the model does not pass `flowcal validate`, so no prompt is written: {}", problems.join("; ")));
    }
    let wf = parse_text(model_text)?;
    let order = walk_order(&wf);
    let number = |id: &str| order.iter().position(|i| wf.steps[*i].id == id).map_or(0, |k| k + 1);
    let name = name.map(str::to_string).or_else(|| wf.name.as_str().map(str::to_string));

    let mut out = String::new();
    if !st.compact {
        out += "Build a new Shopify Flow workflow exactly as specified below.\n\n";
    } else {
        out += "Build this Shopify Flow workflow. ";
    }
    match st.rules {
        2 => {
            out += "Rules:\n";
            out += "- Use exactly the steps listed, connected exactly as listed. Do not add, remove, merge or reorder steps, and do not add a Log output or any other step of your own.\n";
            out += "- Copy every value character for character: code, queries, Liquid, tags and texts are case- and whitespace-sensitive. Do not fix, improve, translate or reformat anything.\n";
            out += "- Where a field below is not mentioned, leave it at its default.\n";
            out += "- Do not turn the workflow on. Leave it off (a draft).\n";
            out += "- If you cannot set something exactly as written, do not approximate: build the rest, then list what you could not set and why.\n\n";
        }
        1 => {
            out += "Only these steps, connected as listed; copy every value exactly (case, spaces, Liquid); other fields at their defaults. Do not turn the workflow on. If something cannot be set exactly, say so instead of approximating.\n\n";
        }
        _ => {}
    }
    if let Some(n) = &name {
        out += &format!("Workflow name: {}\n\n", inline(n));
    }
    if st.frame {
        out += &format!("The workflow has {} steps. Step 1 is the trigger.\n\n", wf.steps.len());
    }
    // Metafield variables (root.patched_fields): from v1 (v0 left them out: round 0's henrik flow).
    if st.fixes && !wf.patched.is_empty() {
        out += match (st.rules, st.compact) {
            (2, _) => "## Metafield variables\n\nAdd these metafield variables first (the editor's variables), so the steps can read them:\n",
            (_, true) => "## Metafield variables\n\nAdd these first:\n",
            _ => "## Metafield variables\n\n",
        };
        for p in &wf.patched {
            let owner = p.owner.chars().next().map_or_else(String::new, |c| c.to_lowercase().collect::<String>() + &p.owner[c.len_utf8()..]);
            out += &format!("- {}: {} metafield, namespace {}, key {} (read as `{owner}.{}.value`)\n", inline(&p.handle), p.owner, inline(&p.namespace), inline(&p.key), p.handle);
        }
        out += "\n";
    }
    for (k, i) in order.iter().enumerate() {
        let s = &wf.steps[*i];
        // A task Flowcal's catalogue does not hold (an app's it never read): from v1, named by its id and version, with
        // why (the v4 held-out GTIN flow, whose heading was a bare uuid).
        let known = catalog::for_step(s.task_id(), &s.version).is_some();
        let label = if st.fixes && !known {
            let v = if s.version.is_empty() { String::new() } else { format!(", version `{}`", s.version) };
            format!("an app's task, id `{}`{v} (not in Flowcal's catalogue: the app that provides it must be installed)", s.task_id())
        } else {
            label_of(s.task_id(), &s.version)
        };
        let kind = if s.kind == "TRIGGER" { "Trigger" } else { "Step" };
        // A model that pins no version leaves it to the editor: from v1 the prompt says none.
        let version = if st.fixes && s.version.is_empty() { String::new() } else { format!(", version `{}`", s.version) };
        if st.task_line {
            out += &format!("## {kind} {} — {label}\n\n", k + 1);
            if st.task_id {
                out += &format!("Task: {label} (`{}`{version}).\n", s.task_id());
            }
        } else if st.task_id {
            let version = if st.fixes && s.version.is_empty() { String::new() } else { format!(" {}", s.version) };
            out += &format!("## {kind} {} — {label} (`{}`{version})\n", k + 1, s.task_id());
        } else {
            if st.compact {
                out += &format!("## {}. {label}\n", k + 1);
            } else {
                out += &format!("## {kind} {} — {label}\n", k + 1);
            }
        }
        let incoming: Vec<&Link> = wf.links.iter().filter(|l| l.to == s.id).collect();
        for l in &incoming {
            let from = wf.step(&l.from).map(|f| label_of(f.task_id(), &f.version)).unwrap_or_default();
            if st.port_words {
                out += &format!("Place it {} step {} ({from}).\n", port_words(&l.port, st), number(&l.from));
            } else {
                out += &format!("{} step {}.\n", capitalised(&port_words(&l.port, st)), number(&l.from));
            }
        }
        if incoming.is_empty() && s.kind != "TRIGGER" {
            out += "Not connected to any step.\n";
        }
        if !s.fields.is_empty() && (st.task_line || !incoming.is_empty()) {
            out += "\n";
        }
        for (id, value) in &s.fields {
            out += &field_prompt(s, id, value, st);
        }
        out += "\n";
    }
    if st.frame {
        out += "When the workflow is built, list each step with the values you set, and say anything you could not set exactly.\n";
    }
    let mut out = out.replace("\n\n\n", "\n\n");
    while out.ends_with("\n\n") {
        out.pop();
    }
    Ok(out)
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rel: &str) -> String {
        std::fs::read_to_string(format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }
    /// The tests' model: a neutral flow of a scheduled flow's shape (public; a scheduled flow itself is a client's and stays out of the
    /// public tree).
    const SAMPLE: &str = "fixtures/workflows/sidekick-sample.json";
    fn model() -> Value {
        serde_json::from_str(&read(SAMPLE)).unwrap()
    }
    fn sample_script() -> String {
        model()["root"]["steps"][2]["config_field_values"][2]["value"].as_str().unwrap().to_string()
    }
    /// A file the public tree drops (a client's flow, Shopify's template library): None there, and the test that needs
    /// it says so and stops.
    fn read_if_present(rel: &str) -> Option<String> {
        let t = std::fs::read_to_string(format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"))).ok();
        if t.is_none() {
            eprintln!("{rel} is not in this tree (the public tree drops it): this test checks nothing here");
        }
        t
    }
    /// The model as the editor would give it back: ids of its own, steps in another order, positions, notes, a name.
    fn as_export(m: &Value) -> Value {
        let new_id = |id: &str| format!("0193a7c2-5b1e-7d40-9f3a-00000000000{id}");
        let mut body = crate::export::body(&m.to_string()).unwrap();
        let root = body["root"].as_object_mut().unwrap();
        let mut steps = root["steps"].as_array().unwrap().clone();
        steps.reverse();
        for (i, s) in steps.iter_mut().enumerate() {
            let id = new_id(s["step_id"].as_str().unwrap());
            s["step_id"] = json!(id);
            s["step_position"] = json!([40 * i, 200 * i]);
            s["description"] = json!("Sidekick's words");
        }
        root.insert("steps".into(), Value::Array(steps));
        for l in root["links"].as_array_mut().unwrap() {
            for k in ["from_step_id", "to_step_id"] {
                let id = new_id(l[k].as_str().unwrap());
                l[k] = json!(id);
            }
        }
        root.insert("workflow_name".into(), json!("Sample (Sidekick)"));
        body
    }
    fn step_mut<'a>(e: &'a mut Value, model_id: &str) -> &'a mut Value {
        let want = format!("0193a7c2-5b1e-7d40-9f3a-00000000000{model_id}");
        e["root"]["steps"].as_array_mut().unwrap().iter_mut().find(|s| s["step_id"] == want.as_str()).unwrap()
    }
    fn field_mut<'a>(e: &'a mut Value, model_id: &str, field: &str) -> &'a mut Value {
        let s = step_mut(e, model_id);
        &mut s["config_field_values"].as_array_mut().unwrap().iter_mut().find(|f| f["config_field_id"] == field).unwrap()["value"]
    }
    fn report(m: &Value, e: &Value) -> Value {
        compare(&m.to_string(), &e.to_string()).unwrap()
    }
    /// Each step's and link's verdict other than match, as "step <model id> <verdict>" / "field <model id>.<field> <verdict>" / "link ... <verdict>".
    fn not_matching(r: &Value) -> Vec<String> {
        let mut out = vec![];
        for s in r["steps"].as_array().unwrap() {
            let id = s["modelStep"].as_str().map_or_else(|| format!("extra:{}", s["taskId"].as_str().unwrap()), str::to_string);
            if s["verdict"] != "match" {
                out.push(format!("step {id} {}", s["verdict"].as_str().unwrap()));
            }
            for f in s["fields"].as_array().into_iter().flatten().filter(|f| f["verdict"] != "match") {
                out.push(format!("field {id}.{} {}", f["field"].as_str().unwrap(), f["verdict"].as_str().unwrap()));
            }
        }
        for l in r["links"].as_array().unwrap().iter().filter(|l| l["verdict"] != "match") {
            out.push(format!("link {} {} {}", l["text"].as_str().unwrap(), l["port"].as_str().unwrap(), l["verdict"].as_str().unwrap()));
        }
        out
    }

    #[test]
    fn a_real_export_matches_itself() {
        let flow = read("fixtures/fbe-B.flow");
        let r = compare(&flow, &flow).unwrap();
        assert_eq!(r["ok"], true, "{r:#}");
        assert_eq!(r["summary"]["match"], 4);
        assert!(not_matching(&r).is_empty());
    }

    #[test]
    fn the_api_form_and_the_export_of_one_flow_match_the_condition_tree_read_as_its_readable_form() {
        // The same store workflow (fbe-B): automationFlowFileParse's answer holds the readable condition, the .flow a tree.
        let r = compare(&read("fixtures/parse-fbe-B.json"), &read("fixtures/fbe-B.flow")).unwrap();
        assert_eq!(r["ok"], true, "{r:#}");
        assert!(not_matching(&r).iter().all(|d| d.ends_with("equivalent")), "{:?}", not_matching(&r));
    }

    #[test]
    fn the_model_against_its_own_export_shape_matches_whatever_the_ids_order_and_positions() {
        let r = report(&model(), &as_export(&model()));
        assert_eq!(r["ok"], true, "{:?}", not_matching(&r));
        assert!(not_matching(&r).is_empty(), "{:?}", not_matching(&r));
        assert_eq!(r["summary"]["steps"], 9);
        assert_eq!(r["summary"]["links"], 8);
        assert_eq!(r["steps"][3]["exportStep"], "0193a7c2-5b1e-7d40-9f3a-000000000004");
        assert_eq!(r["workflow"]["export"], "Sample (Sidekick)");
    }

    #[test]
    fn a_condition_as_the_editors_tree_with_another_item_name_is_equivalent() {
        let mut e = as_export(&model());
        let tree = json!({ "uuid": "a", "operator": "AND", "operation_type": "LogicalExpression", "lhs": {
            "uuid": "b", "operator": "ANY", "operation_type": "ArrayExpression",
            "array_path": { "value": "runCode.baseline", "full_environment_path": "runCode.baseline", "comparison_value_type": "EnvironmentValue" },
            "array_item_key": { "value": "baselineItem", "comparison_value_type": "EnvironmentValue" },
            "operation": { "uuid": "c", "operator": "==", "operation_type": "Comparison",
                "lhs": { "value": "baselineItem.id", "comparison_value_type": "EnvironmentValue" },
                "rhs": { "value": "getCustomerDataForeachitem.id", "comparison_value_type": "EnvironmentValue" } } } });
        *field_mut(&mut e, "8", "condition") = json!(tree.to_string());
        let r = report(&model(), &e);
        assert_eq!(r["ok"], true);
        assert_eq!(not_matching(&r), vec!["step 8 equivalent", "field 8.condition equivalent"]);
    }

    #[test]
    fn a_condition_that_tests_another_thing_differs() {
        let mut e = as_export(&model());
        *field_mut(&mut e, "8", "condition") = json!("(runCode.baseline any? |baseline_item| (baseline_item.id != getCustomerDataForeachitem.id))");
        let r = report(&model(), &e);
        assert_eq!(r["ok"], false);
        assert_eq!(not_matching(&r), vec!["step 8 differs", "field 8.condition differs"]);
    }

    #[test]
    fn the_script_with_crlf_and_trailing_spaces_is_equivalent_one_character_off_differs_at_its_line() {
        let script = sample_script();
        let mut e = as_export(&model());
        *field_mut(&mut e, "3", "script") = json!(script.replace('\n', "  \r\n"));
        let r = report(&model(), &e);
        assert_eq!(not_matching(&r), vec!["step 3 equivalent", "field 3.script equivalent"]);

        let mut e = as_export(&model());
        *field_mut(&mut e, "3", "script") = json!(script.replacen("toLowerCase()", "toUpperCase()", 1));
        let r = report(&model(), &e);
        assert_eq!(not_matching(&r), vec!["step 3 differs", "field 3.script differs"]);
        let f = &r["steps"][2]["fields"].as_array().unwrap().iter().find(|f| f["field"] == "script").unwrap().clone();
        let line = 1 + script.lines().position(|l| l.contains("toLowerCase()")).unwrap();
        assert!(f["why"].as_str().unwrap().contains(&format!("line {line}")), "{f}");
    }

    #[test]
    fn a_tag_changed_differs_liquid_spacing_and_an_unwrapped_template_are_equivalent() {
        let mut e = as_export(&model());
        *field_mut(&mut e, "5", "tags") = json!(r#"["has_edited_email_y","edit_email_date_{{ scheduledAt | date: \"%d%m%y-%H%M\" }}"]"#);
        assert_eq!(not_matching(&report(&model(), &e)), vec!["step 5 differs", "field 5.tags differs"]);

        let mut e = as_export(&model());
        *field_mut(&mut e, "6", "value") = json!("{{changedForeachitem.newEmail}}");
        *field_mut(&mut e, "5", "customer_id") = json!("{{ changedForeachitem.id }}");
        *field_mut(&mut e, "6", "metafield") = json!(r#"{ "type": "single_line_text_field", "key": "last_email", "namespace": "crm" }"#);
        let r = report(&model(), &e);
        assert_eq!(r["ok"], true);
        assert_eq!(not_matching(&r), vec!["step 5 equivalent", "field 5.customer_id equivalent", "step 6 equivalent", "field 6.metafield equivalent", "field 6.value equivalent"]);
    }

    #[test]
    fn a_field_left_at_the_stores_default_is_equivalent_to_its_absence_another_value_differs() {
        let mut m = model();
        let fields = m["root"]["steps"][1]["config_field_values"].as_array_mut().unwrap();
        fields.retain(|f| f["config_field_id"] != "max_root_records");
        let mut e = as_export(&m);
        step_mut(&mut e, "2")["config_field_values"].as_array_mut().unwrap().push(json!({ "config_field_id": "max_root_records", "value": "10" }));
        assert_eq!(not_matching(&report(&m, &e)), vec!["step 2 equivalent", "field 2.max_root_records equivalent"]);
        *field_mut(&mut e, "2", "max_root_records") = json!("250");
        assert_eq!(not_matching(&report(&m, &e)), vec!["step 2 differs", "field 2.max_root_records differs"]);
    }

    #[test]
    fn another_task_version_differs_and_says_both() {
        let mut e = as_export(&model());
        step_mut(&mut e, "2")["task_version"] = json!("v2");
        let r = report(&model(), &e);
        assert_eq!(not_matching(&r), vec!["step 2 differs", "field 2.task_version differs"]);
        let f = r["steps"][1]["fields"].as_array().unwrap().iter().find(|f| f["field"] == "task_version").unwrap().clone();
        assert_eq!((f["model"].as_str(), f["export"].as_str()), (Some("v1"), Some("v2")));
    }

    #[test]
    fn a_model_that_pins_no_version_takes_the_editors() {
        let mut m = model();
        m["root"]["steps"][1].as_object_mut().unwrap().remove("task_version");
        let r = report(&m, &as_export(&model()));
        assert!(not_matching(&r).is_empty(), "{:?}", not_matching(&r));
    }

    #[test]
    fn a_schedule_as_one_bare_rule_an_empty_list_and_an_absent_list_field_are_equivalent() {
        let mut e = as_export(&model());
        *field_mut(&mut e, "1", "recurrence") = json!("DTSTART;TZID=Etc/UTC:20261122T000000\nRRULE:FREQ=MINUTELY;INTERVAL=10;WKST=MO");
        assert_eq!(not_matching(&report(&model(), &e)), vec!["step 1 equivalent", "field 1.recurrence equivalent"]);
        *field_mut(&mut e, "1", "recurrence") = json!("DTSTART;TZID=Etc/UTC:20261122T000000\nRRULE:FREQ=MINUTELY;INTERVAL=15;WKST=MO");
        assert_eq!(not_matching(&report(&model(), &e)), vec!["step 1 differs", "field 1.recurrence differs"]);

        let mut m = model();
        m["root"]["steps"][4]["config_field_values"][1]["value"] = json!("[]");
        let mut e = as_export(&m);
        step_mut(&mut e, "5")["config_field_values"].as_array_mut().unwrap().retain(|f| f["config_field_id"] != "tags");
        assert_eq!(not_matching(&report(&m, &e)), vec!["step 5 equivalent", "field 5.tags equivalent"]);
    }

    #[test]
    fn a_metafield_variable_from_an_export_its_arguments_as_json_text_matches_the_api_form_and_is_in_the_prompt() {
        // A real export writes `arguments` as JSON text; the API as an object.
        let variable = |args: Value| json!([{ "id": "v1", "handle": "embellished", "field": "metafield", "patched_type": "Product", "arguments": args, "merchant_configured": true }]);
        let mut m = model();
        m["root"]["patched_fields"] = variable(json!(r#"{"key":"gold_embellished","namespace":"custom"}"#));
        let wf = parse_text(&m.to_string()).unwrap();
        assert_eq!((wf.patched[0].namespace.as_str(), wf.patched[0].key.as_str()), ("custom", "gold_embellished"));
        let mut e = as_export(&m);
        e["root"]["patched_fields"] = variable(json!({ "namespace": "custom", "key": "gold_embellished" }));
        assert!(report(&m, &e)["ok"] == true);
        e["root"]["patched_fields"] = json!([]);
        let r = report(&m, &e);
        assert_eq!(r["ok"], false);
        assert_eq!(r["variables"][0]["verdict"], "missing");
        let p = prompt_with(&m.to_string(), None, &style("v1").unwrap()).unwrap();
        assert!(p.contains("`embellished`") && p.contains("`custom`") && p.contains("`gold_embellished`"), "{p}");
    }

    #[test]
    fn from_v1_a_list_says_it_is_a_list_an_empty_one_is_left_empty_an_object_keeps_its_json() {
        let mut m = model();
        m["root"]["steps"][4]["config_field_values"][1]["value"] = json!(r#"["only"]"#);
        m["root"]["steps"][5]["config_field_values"][2]["value"] = json!("[]");
        let p = prompt_with(&m.to_string(), None, &style("v1").unwrap()).unwrap();
        assert!(p.contains("a list of 1 value"), "{p}");
        assert!(p.contains("(`value`): leave empty."), "{p}");
        assert!(p.contains(r#"`{"namespace":"crm","key":"last_email","type":"single_line_text_field"}`"#), "{p}");
    }

    #[test]
    fn a_step_left_out_is_missing_with_its_links_a_step_added_is_extra() {
        let mut e = as_export(&model());
        let id6 = "0193a7c2-5b1e-7d40-9f3a-000000000006";
        e["root"]["steps"].as_array_mut().unwrap().retain(|s| s["step_id"] != id6);
        e["root"]["links"].as_array_mut().unwrap().retain(|l| l["to_step_id"] != id6);
        let r = report(&model(), &e);
        assert_eq!(r["ok"], false);
        assert_eq!(not_matching(&r), vec!["step 6 missing", "link 5 -> 6 output missing"]);

        let mut e = as_export(&model());
        e["root"]["steps"].as_array_mut().unwrap().push(json!({ "step_id": "x1", "step_position": [0, 0], "config_field_values": [{ "config_field_id": "message", "value": "done" }], "task_id": "shopify::flow::log", "task_version": "0.1", "task_type": "ACTION", "description": null, "note": null, "name": null }));
        e["root"]["links"].as_array_mut().unwrap().push(json!({ "from_step_id": "0193a7c2-5b1e-7d40-9f3a-000000000009", "from_port_id": "output", "to_step_id": "x1", "to_port_id": "input" }));
        let r = report(&model(), &e);
        assert_eq!(not_matching(&r), vec!["step extra:shopify::flow::log extra", "link 9 -> (extra x1) output extra"]);
    }

    #[test]
    fn a_branch_on_the_wrong_port_differs() {
        let mut e = as_export(&model());
        for l in e["root"]["links"].as_array_mut().unwrap() {
            if l["from_port_id"] == "true" {
                l["from_port_id"] = json!("false");
            }
        }
        let r = report(&model(), &e);
        assert_eq!(r["ok"], false);
        assert_eq!(not_matching(&r), vec!["step 9 missing", "step extra:shopify::admin::add_customer_metafield extra", "link 8 -> 9 true missing", "link 8 -> (extra 0193a7c2-5b1e-7d40-9f3a-000000000009) false extra"]);
    }

    #[test]
    fn the_text_report_names_each_difference_and_ends_on_the_verdict() {
        let mut e = as_export(&model());
        *field_mut(&mut e, "5", "tags") = json!(r#"["has_edited_email_Y"]"#);
        let t = text(&report(&model(), &e));
        assert!(t.contains("tags"), "{t}");
        assert!(t.contains("has_edited_email_Y"), "{t}");
        assert!(t.trim_end().ends_with("DIFFERS"), "{t}");
        let t = text(&report(&model(), &as_export(&model())));
        assert!(t.trim_end().ends_with("MATCHES"), "{t}");
    }

    #[test]
    fn the_first_draft_v0_holds_every_value_of_the_model_verbatim() {
        let p = prompt_with(&read(SAMPLE), Some("Sample (Sidekick trial)"), &style("v0").unwrap()).unwrap();
        let m = model();
        for s in m["root"]["steps"].as_array().unwrap() {
            let task = catalog::get(s["task_id"].as_str().unwrap()).unwrap();
            assert!(p.contains(&task.label), "label {}", task.label);
            assert!(p.contains(s["task_id"].as_str().unwrap()));
            for f in s["config_field_values"].as_array().unwrap() {
                let v = field_template(&f["value"]);
                let v = v.as_str().unwrap();
                match serde_json::from_str::<Value>(v) {
                    Ok(Value::Array(items)) => items.iter().for_each(|i| assert!(p.contains(i.as_str().unwrap()), "{i}")),
                    Ok(Value::Object(o)) => o.values().for_each(|i| assert!(p.contains(i.as_str().unwrap()), "{i}")),
                    _ => assert!(p.contains(v), "{} {}", s["step_id"], f["config_field_id"]),
                }
            }
        }
        assert!(p.contains("Sample (Sidekick trial)"));
        assert!(p.contains(&sample_script()), "the script, whole");
        assert!(p.contains("every 10 minutes"));
    }

    #[test]
    fn the_first_draft_v0_says_where_each_step_hangs_and_leaves_the_flow_off() {
        let p = prompt_with(&read(SAMPLE), None, &style("v0").unwrap()).unwrap();
        assert!(p.to_lowercase().contains("do not turn"), "{p}");
        assert!(p.contains("`loop_body`") && p.contains("`after`") && p.contains("`true`"));
        // Nine steps, depth first: a loop's body whole before what follows the loop.
        let heads = ["Trigger 1 — Scheduled time", "Step 2 — Get customer data", "Step 3 — Run code", "Step 4 — For each loop", "Step 5 — Add customer tags",
            "Step 6 — Update customer metafield", "Step 7 — For each loop", "Step 8 — Condition", "Step 9 — Update customer metafield"];
        let order: Vec<usize> = heads.iter().map(|l| p.find(&format!("## {l}")).unwrap_or_else(|| panic!("{l}\n{p}"))).collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        assert!(p.contains("Place it inside the loop (port `loop_body`: runs once per item) of step 4"));
        assert!(p.contains("Place it on the **true** branch (port `true`) of step 8"));
    }

    #[test]
    fn every_variant_carries_every_piece_of_every_eval_model_it_can_read() {
        // The coverage check the evals run, on the models in the repository (the online ones are fetched, not here).
        let (Some(set), Some(lib)) = (read_if_present("fixtures/sidekick/evals/evals.json"), read_if_present("fixtures/templates/library.json")) else { return };
        let set: Value = serde_json::from_str(&set).unwrap();
        let lib: Value = serde_json::from_str(&lib).unwrap();
        for e in set["evals"].as_array().unwrap() {
            let text = match e["kind"].as_str().unwrap() {
                "local" => match read_if_present(e["path"].as_str().unwrap()) {
                    Some(t) => t,
                    None => continue,
                },
                "template" => lib["templates"].as_array().unwrap().iter().find(|t| t["id"] == e["templateId"]).unwrap()["configuration"].to_string(),
                _ => continue,
            };
            let wf = parse_text(&text).unwrap();
            for (name, st) in VARIANTS {
                let p = prompt_with(&text, None, st).unwrap();
                let missing: Vec<_> = pieces(&wf, st).into_iter().filter(|(_, piece)| !p.contains(piece.as_str())).collect();
                assert!(missing.is_empty(), "{} {name}: {missing:?}", e["id"]);
            }
        }
    }

    #[test]
    fn the_default_prompt_numbers_the_steps_depth_first_names_ports_and_leaves_the_flow_off() {
        let p = prompt(&read(SAMPLE), None).unwrap();
        assert!(p.contains("Do not turn the workflow on."), "{p}");
        let heads = ["1. Scheduled time", "2. Get customer data", "3. Run code", "4. For each loop", "5. Add customer tags", "6. Update customer metafield", "7. For each loop", "8. Condition", "9. Update customer metafield"];
        let order: Vec<usize> = heads.iter().map(|l| p.find(&format!("## {l}")).unwrap_or_else(|| panic!("{l}\n{p}"))).collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        assert!(p.contains("On port `loop_body` of step 4.") && p.contains("On port `after` of step 4.") && p.contains("On port `true` of step 8."), "{p}");
        assert!(p.contains(&sample_script()), "the script, whole");
    }

    #[test]
    fn an_app_task_flowcal_does_not_know_is_named_by_its_id_and_why() {
        let mut m = model();
        m["root"]["steps"][4]["task_id"] = json!("0199e496-d9cb-7c08-94be-4ba7c1725ef2");
        m["root"]["steps"][4]["task_version"] = json!("1.0");
        let p = prompt(&m.to_string(), None).unwrap_or_else(|e| panic!("{}", e.message()));
        assert!(p.contains("## 5. an app's task, id `0199e496-d9cb-7c08-94be-4ba7c1725ef2`, version `1.0` (not in Flowcal's catalogue"), "{p}");
    }

    #[test]
    fn a_model_flowcal_refuses_gets_no_prompt() {
        let mut m = model();
        m["root"]["links"].as_array_mut().unwrap().retain(|l| l["to_step_id"] != "9");
        let e = prompt(&m.to_string(), None).unwrap_err();
        assert!(e.message().contains("validate"), "{}", e.message());
    }

    #[test]
    fn the_committed_sample_prompt_is_what_flowcal_writes() {
        // The client's model and its committed prompt; the public tree has neither (and rewrites the name), so the
        // paths are built from one constant and no line names them whole.
        const CASE: &str = "sample";
        let model_path = format!("fixtures/{CASE}.json");
        let prompt_path = format!("fixtures/sidekick/{CASE}.prompt.md");
        let (Some(text), Some(committed)) = (read_if_present(&model_path), read_if_present(&prompt_path)) else { return };
        let p = prompt(&text, Some("a scheduled flow (Sidekick trial)")).unwrap();
        assert!(p == committed, "regenerate with flowcal prompt {model_path} --name 'a scheduled flow (Sidekick trial)' > {prompt_path}");
    }
}
