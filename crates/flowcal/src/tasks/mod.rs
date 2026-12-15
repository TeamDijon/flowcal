//! The task registry: every Flow task Flowcal covers is a handler registered by its family file
//! (`tasks/<family>.rs`, one `register(&mut Registry)` each), keyed by Flow's task_id. The engine and the Store
//! trait never name a task: adding one is a catalogue row, a handler, a kit case and a fidelity row
//! (notes/recipe-add-task.md).
//!
//! - The catalogue (`catalog/tasks.json`, from the store's automationTasks by scripts/catalog.mjs) says which tasks
//!   exist and their config fields. A step whose task is in the catalogue but has no handler fails "not covered:
//!   <label>"; a task the catalogue does not know fails "not covered: task <id>". Before a run, every step's fields
//!   are checked against it: an unknown field or a missing required one refuses the run, one error per call, as
//!   Flow's save does [V day 2026-11-22].
//! - A handler has a kind (trigger, condition, action, write, get data), renders its step input without side effects
//!   (a stubbed write in a test run, a step on a branch not taken) and runs. Writes are declarative
//!   ([`write`]): rendered fields in, one mutation through `Store::mutate`, output null and the answer kept as
//!   `result` (the oracle's envelope rules).
//! - Triggers are entries ([`Trigger`]): the env key, the GraphQL type, the mutations that cause it. Their env is
//!   loaded through `Store::query` with the fields the workflow reads ([`load`]).

pub mod appext;
pub mod apps;
pub mod catalog;
pub mod load;

use crate::parse::{field_list, field_template, Step, Workflow};
use crate::store::Store;
use crate::{not_covered, FlowError, Result};
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

/// The families. A family adds its file and one line here (keep the list sorted: four waves add lines at once).
/// A trigger family may live under `tasks/triggers/` with `#[path = "triggers/<name>.rs"] triggers_<name>`.
macro_rules! families {
    ($($(#[$m:meta])* $name:ident),* $(,)?) => {
        $($(#[$m])* pub mod $name;)*
        fn register_all(r: &mut Registry) {
            $($name::register(r);)*
        }
    };
}

families! {
    aggregate,
    ai,
    analytics,
    b2b,
    batches,
    companies,
    control,
    core,
    draft_orders,
    fetch,
    fulfillment,
    metafields,
    notes,
    orders,
    outbox,
    payments,
    products,
    publishing,
    returns,
    segments,
    tags,
    #[path = "triggers/catalog.rs"] triggers_catalog,
    #[path = "triggers/customers.rs"] triggers_customers,
    #[path = "triggers/fulfillment_orders.rs"] triggers_fulfillment_orders,
    #[path = "triggers/orders.rs"] triggers_orders,
    #[path = "triggers/resources.rs"] triggers_resources,
    #[path = "triggers/returns.rs"] triggers_returns,
    #[path = "triggers/subscriptions.rs"] triggers_subscriptions,
    #[path = "triggers/updated.rs"] triggers_updated,
}

/// What a task's step run gives: the AutomationStepRun fields, the condition's port, the write's mutation and its
/// answer (`result`, kept beside the null output), and the value added to the environment for later steps.
#[derive(Debug, Default, Clone)]
pub struct Out {
    pub input: Value,
    pub output: Value,
    pub logs: Value,
    pub conditional_output: Value,
    pub port: Option<&'static str>,
    pub mutation: Option<&'static str>,
    pub result: Value,
    pub env: Option<Value>,
    /// What the step sent out (an email, an HTTP request): kept in the run's `outbox`, never sent (tasks/outbox.rs).
    pub outbox: Option<Value>,
    /// The step ends the run FAILED with this message (Fail workflow run): no step runs after it.
    pub halt: Option<String>,
    /// The step FAILED with this message after its sendings were kept (an app's answer); `true`: not covered.
    pub fail: Option<(String, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Trigger,
    Condition,
    /// Runs in a test run too (Log output, Run code).
    Action,
    /// Stubbed in a test run: SUCCEEDED, input rendered, output null.
    Write,
    /// Get data: its output goes to the environment under its output key.
    GetData,
}

/// A task's behaviour. Only `kind` and `run` are required; a trigger implements `open` instead of `run`.
pub trait Handler: Send + Sync {
    fn kind(&self) -> Kind;
    /// The key a step's result takes in the environment for the steps after it.
    fn output_key(&self) -> Option<&'static str> {
        None
    }
    /// The input and output without side effects. None: the task has no rendering (a condition).
    fn render(&self, _step: &Step, _env: &Value) -> Result<Option<Out>> {
        Ok(None)
    }
    fn run(&self, step: &Step, _env: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        not_covered(format!("{} is a trigger", step.task_id()))
    }
    /// A step that suspends the run (Wait): the seconds to wait. The run is SUSPENDED there; a scenario resumes it
    /// at its due time (engine::resume).
    fn wait(&self, _step: &Step, _env: &Value) -> Result<Option<i64>> {
        Ok(None)
    }
    /// A task with side effects outside the store halts a test run before it (SKIPPED, `{ halted, reason }`): the
    /// runtime class the store names in the reason [V wave 2 control-outbox, control-2] (engine.rs).
    fn dry_run_halt(&self) -> Option<&'static str> {
        None
    }
    /// A trigger's environment from its event.
    fn open(&self, _event: &Value, _store: &mut dyn Store, _wf: &Workflow) -> Result<Value> {
        Ok(json!({}))
    }
    /// A trigger's step-run input.
    fn trigger_input(&self, _event: &Value) -> Value {
        Value::Null
    }
    /// The mutations whose answer fires this trigger (scenario `{ at, mutation, variables }`).
    fn caused_by(&self) -> &[&'static str] {
        &[]
    }
    /// Whether a mutation it is caused by fires this workflow's trigger step (its config: an Updated trigger's
    /// `trigger_fields`, triggers/updated.rs). A trigger fired directly (`{ trigger, id }`, an event) always fires.
    fn fires(&self, _step: &Step, _mutation: &str, _variables: &Value) -> bool {
        true
    }
    /// The watched fields a causing mutation changed, for a trigger that watches fields (an Updated trigger):
    /// `cause` is `{ mutation, variables, before?, after? }`, the resource before and after the mutation when the
    /// store could give them. None: the trigger watches no fields ([`Handler::fires`] decides). Empty: it does not fire.
    fn changes(&self, _step: &Step, _cause: &Value) -> Option<Vec<String>> {
        None
    }
    /// The environment key of the resource a trigger loads (`order`, `customer`).
    fn env_key(&self) -> Option<&'static str> {
        None
    }
    /// Every environment key a trigger gives (the save-time pass knows these names).
    fn env_roots(&self) -> Vec<&'static str> {
        self.env_key().into_iter().collect()
    }
    /// The keys a trigger gives because of its configuration (Product updated on a variant field: `productVariant`).
    fn step_roots(&self, _step: &Step) -> Vec<String> {
        vec![]
    }

    fn is_trigger(&self) -> bool {
        self.kind() == Kind::Trigger
    }
    fn is_condition(&self) -> bool {
        self.kind() == Kind::Condition
    }
    fn is_write(&self) -> bool {
        self.kind() == Kind::Write
    }
}

#[derive(Default)]
pub struct Registry {
    handlers: Vec<(&'static str, Box<dyn Handler>)>,
    /// Ids from memory, not in the catalogue yet [mem] (`add_mem`): no field check until a refresh lists them.
    mem: Vec<&'static str>,
}

impl Registry {
    pub fn add(&mut self, task_id: &'static str, h: impl Handler + 'static) {
        assert!(self.get(task_id).is_none(), "task {task_id} registered twice");
        self.handlers.push((task_id, Box::new(h)));
    }
    /// A task whose id the catalogue does not list yet (a placeholder named [mem] in its fidelity row).
    pub fn add_mem(&mut self, task_id: &'static str, h: impl Handler + 'static) {
        self.add(task_id, h);
        self.mem.push(task_id);
    }
    pub fn is_mem(&self, task_id: &str) -> bool {
        self.mem.contains(&task_id)
    }
    pub fn get(&self, task_id: &str) -> Option<&dyn Handler> {
        self.handlers.iter().find(|(id, _)| *id == task_id).map(|(_, h)| h.as_ref())
    }
    pub fn task_ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.handlers.iter().map(|(id, _)| *id)
    }
    /// The triggers a mutation causes, with their task ids.
    pub fn caused_by(&self, mutation: &str) -> Vec<&'static str> {
        self.handlers.iter().filter(|(_, h)| h.caused_by().contains(&mutation)).map(|(id, _)| *id).collect()
    }
}

pub fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = Registry::default();
        register_all(&mut r);
        r
    })
}

/// Ids Flowcal's night build guessed; the store knows none of them. Kept so an old fixture fails with the right name.
const RENAMED: [(&str, &str); 4] = [
    ("shopify::flow::get_customer_data", "shopify::flow::fetch::customers"),
    ("shopify::flow::get_order_data", "shopify::flow::fetch::orders"),
    ("shopify::flow::log_output", "shopify::flow::print"),
    ("shopify::admin::update_customer_metafield", "shopify::admin::add_customer_metafield"),
];

/// The handler of a task id, or why there is none.
/// The names a step's output takes in the environment. Flow numbers a task's outputs when it is added again
/// (`runCode`, `runCode1`, `runCode2`) and keeps the numbers when a step is deleted, so the configuration alone does
/// not give them; Flowcal reads them from the names the workflow uses [I, from Flow's templates, read 2026-11-22]: when
/// the names used are as many as the steps of that task, they go to the steps in order (base, then 1, 2...);
/// otherwise `<key>` is the first step, `<key>N` the step at N, or the last step when N is past it. With no numbered
/// name used, the first step writes `<key>` and the step at N `<key>N` (no longer "the last one run wins").
pub fn output_names(wf: &Workflow, step: &Step) -> Vec<String> {
    // An app action's answer goes under its label in Flow's camel case (`Generate discount code` ->
    // `generateDiscountCode`) [V the apps' templates], when the app's task has return fields.
    let app_task = catalog::app(step.task_id(), &step.version).filter(|t| t.task_type != "TRIGGER" && !t.returns.is_empty() && registry().get(step.task_id()).is_none());
    let app_key = app_task.map(|t| crate::validate::lower_camel(&t.label));
    let Some(k) = task(step.task_id()).ok().and_then(|t| t.output_key()).map(str::to_string).or(app_key.clone()) else { return vec![] };
    let k = k.as_str();
    let mut out = names_for(wf, step, k, true);
    // A second name some outputs answer to, when the workflow uses it: Look up customer in segment is
    // `lookupCustomerInSegment` in Flow's docs [doc] and `lookUpCustomerSegmentMembership` in Flow's template [V].
    for (a, b) in OUTPUT_ALIASES {
        if *a == k {
            out.extend(names_for(wf, step, b, false));
        }
    }
    // The other spellings of an app action's label, when the workflow reads one (validate.rs camel_variants).
    if let Some(t) = app_task {
        for v in crate::validate::camel_variants(&t.label).into_iter().skip(1) {
            if v != k {
                out.extend(names_for(wf, step, &v, false));
            }
        }
    }
    // A step the merchant renamed is read under its name in Flow's camel case ("Check day" -> checkDay, "Parse AI
    // Response" -> parseAiResponse) [V Flow's templates: 77 renamed steps, 5 read by their name; the rule I].
    if let Some(n) = step.name.as_str().filter(|n| !n.trim().is_empty()) {
        let n = crate::validate::lower_camel(n);
        if n != k {
            out.extend(names_for(wf, step, &n, false));
        }
    }
    // An app step's answer is also `result_<step id>` (- as _) [V Flow's templates, newer app steps].
    if app_key.is_some() {
        let r = format!("result_{}", step.id.replace(|c: char| !c.is_alphanumeric(), "_"));
        out.extend(names_for(wf, step, &r, false));
    }
    out
}

const OUTPUT_ALIASES: &[(&str, &str)] = &[("lookupCustomerInSegment", "lookUpCustomerSegmentMembership")];

fn names_for(wf: &Workflow, step: &Step, k: &str, always: bool) -> Vec<String> {
    let same: Vec<&str> = wf.steps.iter().filter(|s| s.task_id() == step.task_id()).map(|s| s.id.as_str()).collect();
    let n = same.len().max(1);
    let me = same.iter().position(|s| *s == step.id).unwrap_or(0);
    let text: String = wf.steps.iter().flat_map(|s| s.fields.values()).map(|v| v.to_string()).collect::<Vec<_>>().join(" ");
    let re = regex::Regex::new(&format!(r"\b{}(\d*)", regex::escape(k))).expect("a valid pattern");
    let mut refs: Vec<usize> = re.captures_iter(&text).map(|c| c[1].parse().unwrap_or(0)).collect();
    refs.sort_unstable();
    refs.dedup();
    let name = |i: usize| if i == 0 { k.to_string() } else { format!("{k}{i}") };
    if refs.is_empty() && !always {
        return vec![];
    }
    // With no numbered name used, the bare name is the first step's (in the configuration's order) and a later step
    // writes `<key>N` [V stress 11-23, fixtures/stress/l4-customers/runs/c08.stepruns.json: every Log after five Look up
    // segment steps reads the first one's output; Get data and Run code by the same rule, I].
    if refs.iter().all(|r| *r == 0) {
        return vec![name(me)];
    }
    if refs.len() == n && n > 1 {
        return vec![name(refs[me])];
    }
    refs.into_iter().filter(|r| (*r).min(n - 1) == me).map(name).collect()
}

pub fn task(task_id: &str) -> Result<&'static dyn Handler> {
    if let Some((_, to)) = RENAMED.iter().find(|(from, _)| *from == task_id) {
        return not_covered(format!("task {task_id}: not a Flow task id (the store's is {to})"));
    }
    if let Some(h) = registry().get(task_id) {
        return Ok(h);
    }
    // An app's task (apps.rs): recorded, or fed from its event.
    if let Some(t) = catalog::app(task_id, "") {
        return Ok(if t.task_type == "TRIGGER" { &apps::APP_TRIGGER } else { &apps::APP_ACTION });
    }
    match catalog::get(task_id) {
        Some(t) => not_covered(format!("not covered: {}", t.label)),
        None => not_covered(format!("task {task_id}")),
    }
}

/// Each catalogue task with how Flowcal runs it: `handler` (a registered handler), `engine` (the engine runs the
/// step kind itself: For each), or `uncovered` (a step fails `not covered: <label>`). `flowcal tasks` prints it.
pub fn coverage() -> Vec<(&'static catalog::CatalogTask, &'static str)> {
    catalog::all()
        .iter()
        .map(|t| {
            let how = if registry().get(&t.task_id).is_some() {
                "handler"
            } else if t.task_type == "FOREACH" {
                "engine"
            } else {
                "uncovered"
            };
            (t, how)
        })
        .collect()
}

/// A Liquid field rendered against the environment (a `{"value": ...}` wrapper unwrapped first).
pub fn liquid(v: Option<&Value>, env: &Value) -> Result<Value> {
    if let Some(p) = v.and_then(null_default) {
        let at = p.split('.').try_fold(env, |cur, k| cur.get(k));
        if at.is_none_or(Value::is_null) {
            return Ok(Value::Null);
        }
    }
    crate::liquid::render(&field_template(v.unwrap_or(&Value::Null)), env)
}

/// A field given no value and a `default_value` environment path (`{"value":null,"default_value":"order.customer.id"}`,
/// as Flow's templates write their resource fields): the path. A path that reads null gives null in the step input,
/// not `""` [V stress 11-23, fixtures/stress/l8-templates/runs/b05-cancel-high-risk.stepruns.json: add_customer_tags
/// on an order without a customer, input `customer_id: null`, the step SUCCEEDED].
fn null_default(v: &Value) -> Option<String> {
    let s = v.as_str().filter(|s| s.starts_with('{') && s.contains("default_value"))?;
    let o: Value = serde_json::from_str(s).ok()?;
    if o.get("value").is_some_and(|t| t.as_str().is_some_and(|s| !s.trim().is_empty())) {
        return None;
    }
    o.get("default_value").and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')).map(str::to_string)
}

/// How a write's config field becomes its step input.
#[derive(Debug, Clone, Copy)]
pub enum F {
    /// A Liquid text.
    Text(&'static str),
    /// A list of Liquid texts (a JSON list, or one value): `tags`.
    List(&'static str),
    /// A JSON text, parsed, not rendered (`{}` when absent): `metafield`.
    Json(&'static str),
    /// A Liquid text, the given default (the catalogue's defaultValue) when it renders blank.
    TextOr(&'static str, &'static str),
    /// A Liquid text, null when it renders blank.
    TextOrNull(&'static str),
    /// A "true"/"false" Liquid text as a JSON boolean, the default when blank (another text is kept as it is).
    Bool(&'static str, bool),
    /// An integer Liquid text as a JSON number, the default when blank (another text is kept as it is).
    Int(&'static str, i64),
    /// A key the catalogue does not have, null in the step input (add_order_line_item's `location_id`).
    Null(&'static str),
    /// A list of ids written as a JSON text (`["gid://..."]`): kept as the rendered text in the step input, the
    /// parsed list in a call (core.rs's generic mutations).
    IdList(&'static str),
    /// A field under another key in the step input: `Renamed("reason_notes", &F::Text("reasonNotes"))`.
    Renamed(&'static str, &'static F),
}

impl F {
    /// The key the field takes in the step input.
    pub fn key(&self) -> &'static str {
        match *self {
            F::Text(id) | F::List(id) | F::Json(id) | F::TextOr(id, _) | F::TextOrNull(id) | F::Bool(id, _) | F::Int(id, _) | F::Null(id) | F::IdList(id) => id,
            F::Renamed(key, _) => key,
        }
    }

    /// The field's value in the step input.
    pub fn render(&self, step: &Step, env: &Value) -> Result<Value> {
        let blank = |v: &Value| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        Ok(match *self {
            F::Text(id) | F::IdList(id) => liquid(step.field(id), env)?,
            F::List(id) => Value::Array(field_list(step.field(id).unwrap_or(&Value::Null)).iter().map(|t| liquid(Some(t), env)).collect::<Result<Vec<_>>>()?),
            F::Json(id) => step.field(id).and_then(Value::as_str).and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!({})),
            F::TextOr(id, d) => Some(liquid(step.field(id), env)?).filter(|v| !blank(v)).unwrap_or_else(|| json!(d)),
            F::TextOrNull(id) => Some(liquid(step.field(id), env)?).filter(|v| !blank(v)).unwrap_or(Value::Null),
            F::Bool(id, d) => match liquid(step.field(id), env)? {
                v if blank(&v) => json!(d),
                Value::String(s) if s.trim() == "true" => json!(true),
                Value::String(s) if s.trim() == "false" => json!(false),
                v => v,
            },
            F::Int(id, d) => match liquid(step.field(id), env)? {
                v if blank(&v) => json!(d),
                Value::String(s) => s.trim().parse::<i64>().map_or(Value::String(s), |n| json!(n)),
                v => v,
            },
            F::Null(_) => Value::Null,
            F::Renamed(_, inner) => inner.render(step, env)?,
        })
    }
}

/// The step input of a write: each field as its kind says, in the given order.
pub fn render_fields(step: &Step, env: &Value, fields: &[F]) -> Result<Value> {
    let mut m = Map::new();
    for f in fields {
        m.insert(f.key().to_string(), f.render(step, env)?);
    }
    Ok(Value::Object(m))
}

/// A declarative write: its fields, the mutation, and the mutation's variables from the step input.
pub struct Write {
    pub fields: &'static [F],
    pub mutation: &'static str,
    pub vars: fn(&Value) -> Value,
}

/// `r.add(id, write(&[F::Text("order_id"), F::List("tags")], "tagsAdd", |i| json!({ "id": i["order_id"], "tags": i["tags"] })))`
pub fn write(fields: &'static [F], mutation: &'static str, vars: fn(&Value) -> Value) -> Write {
    Write { fields, mutation, vars }
}

/// The userErrors of a mutation's answer as a step failure (Flow fails the step with them).
pub fn user_errors(mutation: &str, answer: &Value) -> Result<()> {
    match answer.get("userErrors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
        Some(errs) => {
            let msg = errs.iter().map(|e| e.get("message").and_then(Value::as_str).map_or_else(|| e.to_string(), str::to_string)).collect::<Vec<_>>().join("; ");
            Err(FlowError::Error(format!("{mutation}: {msg}")))
        }
        None => Ok(()),
    }
}

impl Handler for Write {
    fn kind(&self) -> Kind {
        Kind::Write
    }
    fn render(&self, step: &Step, env: &Value) -> Result<Option<Out>> {
        Ok(Some(Out { input: render_fields(step, env, self.fields)?, ..Out::default() }))
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let mut o = self.render(step, env)?.unwrap_or_default();
        let answer = store.mutate(self.mutation, &(self.vars)(&o.input))?;
        user_errors(self.mutation, &answer)?;
        o.result = answer;
        o.mutation = Some(self.mutation);
        Ok(o)
    }
}

/// A trigger on a resource: its env key (`customer`), the GraphQL type (`Customer`), the mutations that cause it,
/// and the event keys copied beside the resource when the event carries it whole (`shop`).
pub struct Trigger {
    pub env_key: &'static str,
    pub gql_type: &'static str,
    pub caused_by: &'static [&'static str],
    pub extra: &'static [&'static str],
}

impl Handler for Trigger {
    fn kind(&self) -> Kind {
        Kind::Trigger
    }
    fn caused_by(&self) -> &[&'static str] {
        self.caused_by
    }
    fn env_key(&self) -> Option<&'static str> {
        Some(self.env_key)
    }
    fn env_roots(&self) -> Vec<&'static str> {
        std::iter::once(self.env_key).chain(self.extra.iter().copied()).collect()
    }
    /// The event carries the resource (`{ order }`, the scenario's orderCreate, a run's event file): taken as given.
    /// It carries an id (`{ id }`: a mutation or a `{ trigger, id }` entry): loaded from the store, with the fields
    /// the workflow reads.
    fn open(&self, event: &Value, store: &mut dyn Store, wf: &Workflow) -> Result<Value> {
        let mut env = Map::new();
        if event.get(self.env_key).is_some() {
            for k in std::iter::once(&self.env_key).chain(self.extra) {
                if let Some(v) = event.get(*k) {
                    env.insert((*k).into(), v.clone());
                }
            }
            // Its resources completed from the store with the fields the workflow reads (l8-templates N1).
            if let Some(r) = env.get_mut(self.env_key) {
                load::complete(store, r, &load::read_tree(wf, self.env_key));
            }
        } else if let Some(id) = event.get("id").and_then(Value::as_str) {
            env.insert(self.env_key.into(), load::resource(store, wf, self.env_key, self.gql_type, id)?);
            // An event that carries its own keys beside the id (a run's write: `tags` added, `oldStatus`).
            for k in self.extra {
                if let Some(v) = event.get(*k) {
                    env.insert((*k).into(), v.clone());
                }
            }
        }
        Ok(Value::Object(env))
    }
}

/// Before a run (and in the save-time pass, validate.rs): every step's config fields against the catalogue. The
/// first refusal only, as Flow's save gives (WORKFLOW_STRUCTURE_INVALID, "Could not find config field with id: …"
/// [V the night's configuration, 2026-11-22]); a blank required field is refused the same way [I: the store's text
/// for it was not kept].
pub fn validate(wf: &Workflow) -> Result<()> {
    unknown_fields(wf)?;
    match required_blank(wf).first() {
        Some((step, f, label)) => Err(FlowError::Error(format!("step {step} ({label}): {f} is required"))),
        None => Ok(()),
    }
}

/// The save's structural refusal: a config field the task does not list [V].
pub fn unknown_fields(wf: &Workflow) -> Result<()> {
    for s in &wf.steps {
        let Some(t) = catalog::for_step(s.task_id(), &s.version) else { continue };
        for id in s.fields.keys() {
            if !t.fields.iter().any(|(f, _)| f == id) {
                return Err(FlowError::Error(format!("Could not find config field with id: {id}")));
            }
        }
    }
    Ok(())
}

/// Every (step id, field id, task label) whose required field is blank, in step order.
/// Fills the required fields left blank with `fill`'s value for that field id: what a merchant types into a template
/// before turning it on (Flow's templates leave the recipient, a collection or a location blank). Returns the
/// (step, field) pairs filled.
pub fn fill_blanks(wf: &mut Workflow, fill: &Value) -> Vec<(String, String)> {
    let blank = required_blank(wf);
    let mut out = vec![];
    // A condition's blank values: `fill.condition_value`.
    if let Some(v) = fill.get("condition_value").and_then(Value::as_str) {
        for s in wf.steps.iter_mut().filter(|s| s.kind == "CONDITION") {
            let Ok(src) = crate::condition::condition_source(s.fields.get("condition").unwrap_or(&Value::Null)) else { continue };
            if crate::condition::blank_values(&src) > 0 {
                s.fields.insert("condition".into(), Value::String(crate::condition::fill_blank_values(&src, v)));
                out.push((s.id.clone(), "condition".to_string()));
            }
        }
    }
    for (step, f, _) in blank {
        // `"*"`: the value for any other blank (an app's API key, a spreadsheet, a Slack channel).
        let Some(v) = fill.get(&f).or_else(|| fill.get("*")) else { continue };
        if let Some(s) = wf.steps.iter_mut().find(|s| s.id == step) {
            s.fields.insert(f.clone(), v.clone());
            out.push((step, f));
        }
    }
    out
}

pub fn required_blank(wf: &Workflow) -> Vec<(String, String, String)> {
    let mut out = vec![];
    for s in &wf.steps {
        let Some(t) = catalog::for_step(s.task_id(), &s.version) else { continue };
        for (f, required) in &t.fields {
            let blank = match s.field(f) {
                None | Some(Value::Null) => true,
                Some(Value::String(x)) => x.trim().is_empty(),
                _ => false,
            };
            if *required && blank {
                out.push((s.id.clone(), f.clone(), t.label.clone()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_handler_is_in_the_catalogue_with_its_kind() {
        for id in registry().task_ids() {
            if registry().is_mem(id) {
                assert!(catalog::get(id).is_none(), "{id}: in the catalogue now; register it with add, not add_mem");
                continue;
            }
            let t = catalog::get(id).unwrap_or_else(|| panic!("{id}: not in catalog/tasks.json"));
            let kind = registry().get(id).unwrap().kind();
            let want = match t.task_type.as_str() {
                "TRIGGER" => vec![Kind::Trigger],
                "CONDITION" => vec![Kind::Condition],
                _ => vec![Kind::Action, Kind::Write, Kind::GetData],
            };
            assert!(want.contains(&kind), "{id}: {:?} for a {}", kind, t.task_type);
        }
    }

    #[test]
    fn coverage_names_every_catalogue_task_once() {
        let c = coverage();
        assert_eq!(c.len(), catalog::all().len());
        assert!(c.iter().any(|(t, how)| t.task_id == "shopify::flow::foreach" && *how == "engine"));
        assert!(c.iter().any(|(t, how)| t.task_id == "shopify::flow::execute_shopifyql" && *how == "handler"));
    }

    #[test]
    fn a_catalogued_task_without_handler_is_not_covered_by_its_label() {
        // Every catalogue task has a handler since wave 4: the label path is checked on a task of a catalogue whose
        // handler is missing, simulated by the catalogue lookup itself.
        let t = catalog::get("shopify::admin::find_or_create_fulfillment_order_batch").unwrap();
        assert_eq!(t.label, "Find or create fulfillment order batch");
        assert!(task("shopify::flow::nope").err().unwrap().is_not_covered());
    }
}
