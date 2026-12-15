//! The flowcal binary, in lsf's pattern: one-shot commands, text for a person, `--format json` for a program.
//!
//! The commands, their arguments, options, exit codes and examples are the table `COMMANDS` below: `flowcal --help`
//! and `flowcal <command> --help` print it, and the parser accepts exactly what it lists (an unknown option, a
//! missing or extra argument, or a value outside an option's choices is a usage error, exit 2, before any work).
//!
//! Exit codes, one rule for every command: 0 ok; 1 a finding (a run did not complete, an expectation failed, validate
//! refused, a difference); 2 the command could not run (a usage error, or an input it cannot read or parse).
//! `conform` speaks the conformance protocol: it answers every request on stdout, an error included, and exits 0; no
//! request at all (a terminal or an empty pipe on stdin) is a usage error, exit 2.

use flowcal::{conform::conform_on, diff, engine, lsf::LsfStore, parse, scenario, store::{FixtureStore, Store}, validate};
use serde_json::{json, Value};
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::process::exit;

/// One option of a command: its name, its value's placeholder (None: a flag that takes no value), the values it
/// accepts (empty: any), and one line of help.
struct Opt {
    name: &'static str,
    value: Option<&'static str>,
    choices: &'static [&'static str],
    help: &'static str,
}

const FORMAT: Opt = Opt { name: "format", value: Some("text|json"), choices: &["text", "json"], help: "text for a person (default) or json for a program" };
/// The fixture store's two behaviours, named after `fixture:` in `--store`: `store` (as a Shopify store behaves, the
/// default) and `lsf-rc9` (as lsf 0.3.0-rc.9 behaved; `compare --help` says what it is for, the one place it is told).
const SEMANTICS: &[&str] = &["store", "lsf-rc9"];
/// `--store`, the same on every command: where the command runs. `fixture` is Flowcal's own store, in memory (the
/// default); `lsf:<url>` a running lsf. `fixture:store` and `fixture:lsf-rc9` name the fixture store's behaviour.
const STORE_VALUES: &str = "fixture|lsf:<url>";
const STORE_SCENARIO: Opt = Opt {
    name: "store",
    value: Some(STORE_VALUES),
    choices: &[],
    help: "where it plays: fixture, Flowcal's own store in memory, filled with the scenario's \"store\" (default), or lsf:<url>, a running lsf seeded with it (one more value: flowcal help compare)",
};
const APP: Opt = Opt {
    name: "app",
    value: Some("<dir>"),
    choices: &[],
    help: "an app folder (shopify.app.toml, extensions/*/shopify.extension.toml): its flow_action and flow_trigger extensions become tasks a step names by handle",
};
const CALL_APPS: Opt = Opt {
    name: "call-apps",
    value: Some("<handle=url,...>"),
    choices: &[],
    help: "call these actions of --app in a production run, signed with FLOWCAL_APP_SECRET, instead of recording them (a bare http://host:port: every action, at its runtime_url)",
};
const STORE_SCENARIO_APPS: &[Opt] = &[STORE_SCENARIO, APP, CALL_APPS, FORMAT];

/// Loads `--app` and `--call-apps`, or else the scenario's `app` (a folder beside it) and `callApps`.
fn setup_apps(a: &Args, sc: Option<(&Value, &Path)>) {
    let c = a.cmd;
    let dir = a.opt("app").map(std::path::PathBuf::from).or_else(|| sc.and_then(|(s, base)| s.get("app").and_then(Value::as_str).map(|p| base.join(p))));
    let calls = match (a.opt("call-apps"), sc.and_then(|(s, _)| s.get("callApps"))) {
        (Some(s), _) => flowcal::tasks::appext::parse_calls(s),
        (None, Some(Value::Object(m))) => m.iter().map(|(h, u)| (h.clone(), u.as_str().unwrap_or("").to_string())).collect(),
        (None, Some(Value::String(s))) => flowcal::tasks::appext::parse_calls(s),
        _ => vec![],
    };
    if dir.is_none() && calls.is_empty() {
        return;
    }
    if let Some(d) = &dir {
        if !d.is_dir() {
            usage_error(c, &format!("--app {}: not a folder", d.display()));
        }
    }
    if let Some(ms) = std::env::var("FLOWCAL_APP_TIMEOUT_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        flowcal::tasks::appext::set_timeout(std::time::Duration::from_millis(ms));
    }
    let suppress = c.name == "compare" && a.opt("call-apps-twice").is_none() && !calls.is_empty();
    if suppress {
        flowcal::tasks::appext::configure_record_only(dir.as_deref(), &calls)
    } else {
        flowcal::tasks::appext::configure(dir.as_deref(), &calls, std::env::var("FLOWCAL_APP_SECRET").ok())
    }
    .unwrap_or_else(|e| usage_error(c, e.message()));
    if suppress && sc.and_then(|(s, _)| s.get("mode")).and_then(Value::as_str).unwrap_or("production") == "production" {
        static NOTED: std::sync::Once = std::sync::Once::new();
        NOTED.call_once(|| eprintln!("flowcal: note: compare records app actions in the outbox only. Use --call-apps-twice to send them on both stores."));
    }
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let ws = flowcal::tasks::appext::warnings();
    if !ws.is_empty() && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        for w in ws {
            eprintln!("flowcal: warning: {w}");
        }
    }
}

/// The old names kept for scripts, each read as its new form with a note on stderr: `(commands, old, new, prefix)`,
/// the value given to the old name read as `prefix` + value (`--semantics lsf-rc9` is `--store fixture:lsf-rc9`).
/// `run --store <s.json>` (a file) is also read as `--records <s.json>`.
const ALIASES: &[(&[&str], &str, &str, &str)] = &[(&["run"], "seed", "records", ""), (&["run", "scenario", "check"], "semantics", "store", "fixture:")];

/// One command: what `--help` prints about it and what the parser accepts.
struct Cmd {
    name: &'static str,
    group: &'static str,
    /// The arguments, all required, in order.
    args: &'static [(&'static str, &'static str)],
    opts: &'static [Opt],
    /// One line, a verb phrase, at most 50 characters (the top help's column).
    purpose: &'static str,
    /// More lines for its own help (may be empty).
    more: &'static str,
    exits: &'static str,
    example: &'static str,
}

/// The scenario file, as `scenario --help` prints it and `check_scenario` enforces it (README.md, Scenarios).
const SCENARIO_FORMAT: &str = "A scenario is a JSON file: {\"workflows\": [paths beside it], \"store\": {a fixture store, \"now\" its clock}, \"timeline\": [entries]}; \"mode\" (production|test), \"semantics\" (store|lsf-rc9, as --store fixture:<s>) , \"http\": [{match, status, body}] (the answers to Send HTTP request), \"app\" (an app folder beside it, as --app) and \"callApps\": {handle: url} (as --call-apps) are optional.\nEach entry has an \"at\" (ISO 8601, e.g. 2026-12-01T09:00:00Z) and one of:\n  \"trigger\": <task id>, \"id\": <gid>   fires that trigger's workflows on the resource (other keys: the trigger's own fields)\n  \"mutation\": <name>, \"variables\": {..}   runs the Admin mutation, then fires every trigger it causes\n  \"orderCreate\": {id, name, tags}   creates the order, fires the order-created workflows\n  \"customerUpdate\": {id, email}   changes the customer, fires nothing\n  \"metafieldsSet\": [{ownerId, namespace, key, type, value}]   sets metafields, fires nothing\n  \"schedule\": true   fires every Scheduled time workflow at \"at\"\n  \"flowTriggerReceive\": {\"handle\", \"payload\"}   an app's trigger (a flow_trigger of --app), as the app's flowTriggerReceive delivers it\n  \"tick\": true   advances the clock through each Scheduled time workflow's recurrence, firing each occurrence since the last tick\n  \"expect\": {<gid>: {\"tags\": [..], \"metafield\": {\"ns.key\": v}, \"note\": n}}   a mismatch is a failed expectation\n  \"expect\": {\"outbox\": {count?, match?, contains?}}   the outbox entries so far: count those matching, or at least one\n  nothing else   only advances the clock\nBefore each entry, the Waits due by its \"at\" resume. A malformed file (an unknown key, an \"at\" that is not ISO 8601) is refused, exit 2. `check` adds the save checks and loops.";

const GROUPS: &[&str] = &["Check a workflow", "Run a workflow", "Tools"];

const COMMANDS: &[Cmd] = &[
    Cmd {
        name: "validate",
        group: "Check a workflow",
        args: &[("<workflow>", "a .flow export or the API's workflow JSON")],
        opts: &[FORMAT],
        purpose: "check a workflow as Flow's save would",
        more: "Prints each error Flow's save would give, then validate: ok or FAILED. An error is a structural one (its code, then Flow's message, which names the step and field: INVALID_CONDITION_VALUE: ... Step '2': Field ...) or a draft's (its code, step, field and message).\nA file that is not a workflow (not JSON, or JSON without a workflow's root.steps) cannot be validated: exit 2, as for every command (--format json still prints its structural error). A workflow Flow would refuse (a link to a missing step, two triggers) is a finding, exit 1, even where run cannot run it.",
        exits: "0 the workflow would save; 1 it would not (each error is printed)",
        example: "flowcal validate tagger.json",
    },
    Cmd {
        name: "check",
        group: "Check a workflow",
        args: &[("<scenario.json>", "a scenario: its workflows (paths beside it), its store and its timeline")],
        opts: STORE_SCENARIO_APPS,
        purpose: "validate a scenario's workflows, then play it",
        more: "Prints warnings, rejected app triggers, endless loops, invalid workflows, failed expectations and runs not completed, then a summary line ending in ok or FAILED. The scenario file's format: flowcal scenario --help.",
        exits: "0 all ok; 1 a workflow invalid, an expectation failed, a run not completed or a loop stopped",
        example: "flowcal check scenario.json",
    },
    Cmd {
        name: "match",
        group: "Check a workflow",
        args: &[("<model>", "the workflow you prompted Sidekick with (flowcal prompt's input)"), ("<export>", "what Sidekick built: its .flow export or API JSON")],
        opts: &[FORMAT],
        purpose: "compare what Sidekick built with its model",
        more: "Sidekick is Shopify's AI assistant in the Flow editor; `flowcal prompt` writes the prompt that asks it to build the model. Steps are paired by walking both flows from the trigger; a value written differently but meaning the same is `equivalent`, not a difference.",
        exits: "0 MATCHES; 1 a difference",
        example: "flowcal match tagger.json ~/Downloads/tagger.flow",
    },
    Cmd {
        name: "run",
        group: "Run a workflow",
        args: &[("<workflow>", "a .flow export or the API's workflow JSON")],
        opts: &[
            Opt { name: "records", value: Some("<s.json>"), choices: &[], help: "the store's records: a JSON file of customers, orders, products... (default: none, an empty store); with --store lsf:<url>, written into lsf first" },
            Opt { name: "event", value: Some("<e.json>"), choices: &[], help: "a file holding the trigger's event, e.g. {\"id\": \"gid://shopify/Order/1\"} (default: {}, no event)" },
            Opt { name: "store", value: Some(STORE_VALUES), choices: &[], help: "where it runs: fixture, Flowcal's own store in memory, holding --records (default), or lsf:<url>, a running lsf (one more value: flowcal help compare)" },
            Opt { name: "mode", value: Some("production|test"), choices: &["production", "test"], help: "test stubs the writes, as Flow's test run (default production)" },
            APP,
            CALL_APPS,
            FORMAT,
        ],
        purpose: "run a workflow once, on one event",
        more: "Text: the step table (step, status, task; under a step, its error, the line it logged, the time it waits until), the outbox (emails and HTTP requests, never sent), each write, the end state.\nJSON: status, trace, writes, endState, outbox.\nOld names, kept for scripts, print a note: --seed <s.json> and --store <s.json> (a file) for --records <s.json>; --semantics <s> for --store fixture:<s>.",
        exits: "0 the run COMPLETED; 1 it did not (FAILED, or SUSPENDED at a Wait)",
        example: "flowcal run tagger.json --records store.json --event order.json",
    },
    Cmd {
        name: "scenario",
        group: "Run a workflow",
        args: &[("<scenario.json>", "a scenario: its workflows (paths beside it), its store and its timeline")],
        opts: STORE_SCENARIO_APPS,
        purpose: "play a timeline of events, check expectations",
        more: SCENARIO_FORMAT,
        exits: "0 every run completed and every expectation held; 1 otherwise",
        example: "flowcal scenario scenario.json --format json",
    },
    Cmd {
        name: "compare",
        group: "Run a workflow",
        args: &[("<scenario.json>", "the scenario played on both stores")],
        opts: &[
            Opt { name: "store", value: Some("fixture[:lsf-rc9]|lsf:<url>"), choices: &[], help: "a store, given exactly twice: the left one, then the right one" },
            APP,
            CALL_APPS,
            Opt { name: "call-apps-twice", value: None, choices: &[], help: "allow live app calls on both stores in production mode (default: outbox only)" },
            FORMAT,
        ],
        purpose: "play one scenario on two stores, compare them",
        more: "The stores: fixture, Flowcal's own store in memory, filled with the scenario's \"store\"; lsf:<url>, a running lsf, seeded with it (README.md, Running on lsf); fixture:lsf-rc9, the fixture store as lsf's release 0.3.0-rc.9 behaved, to see what changed since (fixture:store is plain fixture). The --store of run, scenario and check takes the same three.\nText: one block per run and per end-state record, each step or field on its own row (left, right, same or DIFFERS and to whom it is attributed), then the counts. Failed expectations on either store are counted; only an unattributed difference fails the compare.",
        exits: "0 every difference attributed; 1 one is not",
        example: "flowcal compare scenario.json --store fixture --store fixture:lsf-rc9",
    },
    Cmd {
        name: "diff",
        group: "Run a workflow",
        args: &[("<run.json>", "a `flowcal run --format json` result"), ("<step-runs.json>", "the store's stepRuns for the same run")],
        opts: &[
            Opt { name: "ignore", value: Some("<id,id>"), choices: &[], help: "step ids left out" },
            Opt { name: "fields", value: Some("<f,f>"), choices: &[], help: "fields compared (default status,input,output; also logs, conditionalOutput)" },
            FORMAT,
        ],
        purpose: "compare a run's trace with the store's step runs",
        more: "Steps are paired by id (and by iteration inside For each). Text: each step and field that differs, Flowcal's value and the store's under it (a long value cut short ends in ~), each step only one side ran, then the counts. JSON: the counts and those rows, every value whole. The store's step runs: oracle/05-step-runs.graphql's answer or oracle/step-runs.mjs's output.",
        exits: "0 every step matches; 1 a difference or a missing step",
        example: "flowcal diff run.json step-runs.json --fields status,input,output,logs",
    },
    Cmd {
        name: "export",
        group: "Tools",
        args: &[("<workflow>", "a .flow export or the API's workflow JSON")],
        opts: &[
            Opt { name: "flow", value: None, choices: &[], help: "give back the .flow file itself (unchanged; never a new checksum)" },
            Opt { name: "format", value: Some("text|json"), choices: &["text", "json"], help: "text: the body as one line of JSON (default); json: the same body, pretty-printed" },
        ],
        purpose: "print the API body that creates the workflow",
        more: "The body is what the Admin API's automationWorkflowCreate takes.",
        exits: "0 written",
        example: "flowcal export tagger.json --format json",
    },
    Cmd {
        name: "prompt",
        group: "Tools",
        args: &[("<workflow>", "a workflow `flowcal validate` accepts")],
        opts: &[
            Opt { name: "name", value: Some("<name>"), choices: &[], help: "the workflow's name in the prompt (default: the model's)" },
            Opt { name: "variant", value: Some("v0|v1|v2|v3|v4"), choices: &["v0", "v1", "v2", "v3", "v4"], help: "the prompt's wording (default v4, the one Sidekick follows best; v0 to v3 are earlier wordings, kept to compare)" },
            FORMAT,
        ],
        purpose: "write a Sidekick prompt that builds the workflow",
        more: "Sidekick is Shopify's AI assistant in the Flow editor. Paste the prompt into it; check what it built with `flowcal match`. --format json adds the prompt's size and any value missing from it.",
        exits: "0 written; 1 refused: the workflow does not pass validate",
        example: "flowcal prompt tagger.json > prompt.md",
    },
    Cmd {
        name: "tasks",
        group: "Tools",
        args: &[],
        opts: &[
            Opt { name: "uncovered", value: None, choices: &[], help: "list only the tasks Flowcal cannot run" },
            FORMAT,
        ],
        purpose: "list Flow's tasks and how Flowcal runs each",
        more: "Each row: handler, engine or uncovered; the task's type, id and label. A summary line ends the list.",
        exits: "0 listed; 1 with --uncovered, when a task is uncovered",
        example: "flowcal tasks --uncovered",
    },
    Cmd {
        name: "conform",
        group: "Tools",
        args: &[],
        opts: &[Opt { name: "store", value: Some(STORE_VALUES), choices: &[], help: "where it answers: fixture, Flowcal's own store (default), or lsf:<url>, a running lsf (a request names its own behaviour)" }],
        purpose: "answer one conformance-kit request (test tools)",
        more: "Reads one JSON request on stdin and prints one JSON answer, for the conformance kit's runner (the protocol: fixtures/conformance/README.md). An error in the request is part of the answer.",
        exits: "0 answered, an error included (a request that is not JSON, a case it cannot play: in the JSON answer); 2 a usage error: an unknown option or argument, or no request on stdin (nothing piped in, or an empty pipe)",
        example: "flowcal conform < request.json",
    },
];

const EXITS: &str = "0 ok; 1 a finding (refused, failed, differs); 2 could not run.";

fn command(name: &str) -> Option<&'static Cmd> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// The command's synopsis: `flowcal run <workflow> [options]`.
fn synopsis(c: &Cmd) -> String {
    let mut s = format!("flowcal {}", c.name);
    for (a, _) in c.args {
        s += &format!(" {a}");
    }
    if c.name == "compare" {
        s += " --store <left> --store <right>";
    }
    if !c.opts.is_empty() {
        s += " [options]";
    }
    if c.name == "conform" {
        s += " < request.json";
    }
    s
}

/// The top help's columns: the command at 2, its arguments at 12, its purpose at 30. Arguments that reach the purpose
/// column get their own line, the purpose under it, so every purpose starts at column 30.
const ARGS_WIDTH: usize = 18;

/// The example every help's example runs on, from the repository's root.
const EXAMPLE_DIR: &str = "examples/order-tagger";

/// The top help: one screen (24 lines of 80 columns at most), the commands first.
fn top_help() -> String {
    let mut out = format!(
        "flowcal {}: check, run and compare Shopify Flow workflows, offline.\nusage: flowcal <command> [arguments] [options]\n",
        env!("CARGO_PKG_VERSION")
    );
    for g in GROUPS {
        out += &format!("{g}:\n");
        for c in COMMANDS.iter().filter(|c| c.group == *g) {
            let mut args: Vec<&str> = c.args.iter().map(|(a, _)| *a).collect();
            match c.name {
                "compare" => args.push("--store A --store B"),
                "conform" => args.push("< request.json"),
                _ => {}
            }
            let args = args.join(" ");
            if args.len() >= ARGS_WIDTH {
                out += &format!("  {:<10}{args}\n{:<w$}{}\n", c.name, "", c.purpose, w = 12 + ARGS_WIDTH);
            } else {
                out += &format!("  {:<10}{:<w$}{}\n", c.name, args, c.purpose, w = ARGS_WIDTH);
            }
        }
    }
    out += "\nOptions: --format text|json (text by default), --store fixture|lsf:<url>.\n";
    out += &format!("Exit codes: {EXITS}\n");
    out += &format!("Try: cd {EXAMPLE_DIR}; flowcal validate tagger.json\n");
    out += "Words: Sidekick, Shopify's AI in Flow; a scenario, a timeline of events (JSON).\n";
    out += "More: flowcal help <command> (or <command> -h); flowcal --version; README.md\n";
    out
}

fn cmd_help(c: &Cmd) -> String {
    let mut out = format!("flowcal {}: {}\n\nusage: {}\n", c.name, c.purpose, synopsis(c));
    if !c.more.is_empty() {
        out += "\n";
        // Each line its own paragraph; an indented line `  left   help` is a row, its help wrapped under it.
        for line in c.more.lines() {
            match line.strip_prefix("  ").and_then(|l| l.split_once("   ")) {
                Some((left, help)) => out += &format!("  {left}\n{}", wrap(help, "      ", 0)),
                None => out += &wrap(line, "", 0),
            }
        }
    }
    // One row: the left column padded to 28, the help wrapped under it; a long left column gets its own line.
    let row = |left: &str, help: &str| {
        if left.len() >= 25 {
            format!("  {left}\n{}", wrap(help, &" ".repeat(28), 0))
        } else {
            format!("  {left:<26}{}", wrap(help, &" ".repeat(28), 28))
        }
    };
    if !c.args.is_empty() {
        out += "\narguments:\n";
        for (a, h) in c.args {
            out += &row(a, h);
        }
    }
    out += "\noptions:\n";
    for o in c.opts {
        let left = match o.value {
            Some(v) => format!("--{} {v}", o.name),
            None => format!("--{}", o.name),
        };
        out += &row(&left, o.help);
    }
    out += &row("-h, --help", "this help");
    // Exit 2 as it applies: a command that reads no file can only be misused.
    let exits = match (c.name, c.args.is_empty()) {
        ("conform", _) => c.exits.to_string(),
        (_, true) => format!("{}; 2 a usage error", c.exits),
        _ => format!("{}; 2 a usage error, or an input it cannot read or parse", c.exits),
    };
    out += &format!("\nexit codes:\n{}", wrap(&exits, "  ", 0));
    out += &format!("\nexample:\n  {}\n", c.example);
    if ["tagger.json", "scenario.json"].iter().any(|f| c.example.contains(f)) && !c.example.contains("~/") {
        out += &format!("  (its files: {EXAMPLE_DIR}/, in the repository)\n");
    }
    out
}

/// Words wrapped at 80 columns: the first line starts at column `first` (already written), the others at `indent`.
fn wrap(text: &str, indent: &str, first: usize) -> String {
    let mut out = String::new();
    let mut col = first;
    if first == 0 {
        out += indent;
        col = indent.len();
    }
    let mut start = true;
    for w in text.split_whitespace() {
        if !start && col + 1 + w.len() > 80 {
            out += &format!("\n{indent}");
            col = indent.len();
            start = true;
        }
        if !start {
            out.push(' ');
            col += 1;
        }
        out += w;
        col += w.len();
        start = false;
    }
    out + "\n"
}

/// An input file's text. A file that cannot be read is a usage error naming its role (`workflow`, `--event`...),
/// the path, and what was wrong: exit 2.
fn read_input(c: &Cmd, role: &str, p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| {
        let why = match e.kind() {
            std::io::ErrorKind::NotFound => "no such file".to_string(),
            std::io::ErrorKind::IsADirectory => "a directory, not a file".to_string(),
            _ => e.to_string(),
        };
        usage_error(c, &format!("{role} {p}: {why}"))
    })
}

/// An input file read as JSON: unreadable or not JSON, a usage error naming its role and path (exit 2).
fn read_json(c: &Cmd, role: &str, p: &str) -> Value {
    serde_json::from_str(&read_input(c, role, p)).unwrap_or_else(|e| usage_error(c, &format!("{role} {p} is not JSON: {e}")))
}

/// The timeline entry keys that say what an entry does (a `trigger` entry's other keys are the trigger's own fields).
const ENTRY_ACTIONS: &[&str] = &["trigger", "mutation", "orderCreate", "customerUpdate", "metafieldsSet", "schedule", "tick", "flowTriggerReceive", "expect"];
/// Every key an entry without `trigger` may hold.
const ENTRY_KEYS: &[&str] = &["at", "trigger", "id", "mutation", "variables", "orderCreate", "customerUpdate", "metafieldsSet", "schedule", "tick", "flowTriggerReceive", "expect"];

/// A scenario file read and its shape checked before anything is played: an object with a list of workflow paths and
/// a timeline of entries, each with an ISO 8601 `at` and only the keys an entry takes. Anything else is a usage error
/// naming the entry and the key (exit 2), never a quiet "0 runs, ok".
fn read_scenario(c: &Cmd, p: &str) -> Value {
    let sc = read_json(c, "scenario", p);
    let bad = |m: String| -> ! { usage_error(c, &format!("scenario {p}: {m} (the format: flowcal scenario --help)")) };
    let Some(top) = sc.as_object() else { bad(format!("not an object, got {}", kind(&sc))) };
    for key in ["workflows", "timeline"] {
        if !top.contains_key(key) {
            let near = top.keys().find(|k| distance(k, key) <= 2).map(|k| format!(" (rename \"{k}\" to \"{key}\"?)")).unwrap_or_default();
            bad(format!("no \"{key}\"{near}"));
        }
    }
    match &sc["workflows"] {
        // An empty list is a scenario of mutations and expectations only (the conformance kit's scenario cases).
        Value::Array(l) => {
            if let Some((i, w)) = l.iter().enumerate().find(|(_, w)| !w.is_string()) {
                bad(format!("workflows[{i}] is a path beside the scenario, got {w}"));
            }
        }
        v => bad(format!("\"workflows\" is a list of paths, got {}", kind(v))),
    }
    let Some(timeline) = sc["timeline"].as_array() else { bad(format!("\"timeline\" is a list of entries, got {}", kind(&sc["timeline"]))) };
    for (i, e) in timeline.iter().enumerate() {
        let Some(entry) = e.as_object() else { bad(format!("timeline[{i}] is an object ({{\"at\": ..., ...}}), got {}", kind(e))) };
        match entry.get("at") {
            Some(Value::String(at)) if flowcal::time::parse(at).is_some() => {}
            Some(at) => bad(format!("timeline[{i}]: \"at\" {at} is not an ISO 8601 time, e.g. \"2026-12-01T09:00:00Z\"")),
            None => bad(format!("timeline[{i}]: no \"at\" (its time, ISO 8601)")),
        }
        if let Some(expect) = entry.get("expect") {
            if let Err(err) = scenario::expectations(expect) {
                bad(format!("timeline[{i}]: {}", err.message()));
            }
        }
        if !entry.contains_key("trigger") {
            if let Some(k) = entry.keys().find(|k| !ENTRY_KEYS.contains(&k.as_str())) {
                let near = suggest(k, ENTRY_ACTIONS.iter().copied().chain(["variables", "id"]));
                bad(format!("timeline[{i}]: unknown key \"{k}\"{near} (an entry takes {})", one_of(ENTRY_ACTIONS)));
            }
        }
    }
    sc
}

/// A JSON value's kind, for messages: "a string", "an object"...
fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// A workflow file parsed (a .flow export or the API's JSON); an error names the file (exit 2).
fn read_workflow(c: &Cmd, role: &str, p: &str) -> parse::Workflow {
    parse::parse_text(&read_input(c, role, p)).unwrap_or_else(|e| usage_error(c, &format!("{role} {p}: {}", e.message())))
}

/// A `--store` value that names where to run: `fixture`, `fixture:<semantics>` or `lsf:<url>`.
fn is_store_selector(value: &str) -> bool {
    value == "fixture" || value.starts_with("lsf:") || value.strip_prefix("fixture:").is_some_and(|s| SEMANTICS.contains(&s))
}

/// `run --store <s.json>`, the old form of `--records <s.json>`: a value that is no selector but names a file.
fn is_old_store_file(value: &str) -> bool {
    !is_store_selector(value) && !value.starts_with("fixture:") && (value.ends_with(".json") || value.contains('/') || Path::new(value).is_file())
}

/// A value an option cannot take, said before any work: a `--store` outside its forms, inline JSON where a file is
/// expected.
fn bad_value(c: &Cmd, o: &Opt, value: &str) -> Option<String> {
    let name = o.name;
    let lsf_url_missing = value.strip_prefix("lsf:").is_some_and(|u| u.trim().is_empty());
    if lsf_url_missing {
        return Some(format!("--{name} lsf: needs lsf's URL, e.g. --{name} lsf:http://127.0.0.1:9292"));
    }
    match o.value {
        _ if name == "store" && c.name == "conform" && !(value == "fixture" || value.starts_with("lsf:")) => {
            Some(format!("unknown store {value}: fixture (the default) or lsf:<url>, e.g. lsf:http://127.0.0.1:9292 (a request names its own behaviour)"))
        }
        _ if name == "store" && !is_store_selector(value) => {
            let hint = suggest(value, ["fixture", "fixture:lsf-rc9", "lsf:<url>"].into_iter());
            let file = match c.name {
                "run" => "; the store's records, a JSON file, go in --records <s.json>".to_string(),
                _ => format!("; a scenario carries its own store, its \"store\": {} plays it on lsf with --store lsf:http://127.0.0.1:9292", c.name),
            };
            Some(format!("unknown store {value}{hint} (--store says where it runs: fixture, lsf:<url> or fixture:lsf-rc9{file})"))
        }
        Some(p) if p.contains(".json>") && (value.trim_start().starts_with('{') || value.trim_start().starts_with('[')) => Some(format!(
            "--{name} takes a path to a JSON file, not the JSON itself (got {value}): write it to a file, e.g. {name}.json, and pass --{name} {name}.json"
        )),
        _ => None,
    }
}

/// lsf could not be reached or answered with an error: the message and how to get a running lsf (exit 2).
fn lsf_error(e: &flowcal::FlowError) -> ! {
    let m = e.message();
    if m.starts_with("lsf Admin API:") || m.starts_with("lsf seed") {
        die(&format!("{m}\nlsf is running and answered: what failed is the store Flowcal seeded on it from the scenario\n(README.md, section Running on lsf)."))
    }
    die(&format!("{}\nIs lsf running at that URL? Start it (lsf serve ... --port 9292), or run the\ncommand under 'node scripts/with-lsf.mjs', which starts one and replaces {{lsf}}\nwith its URL (README.md, section Running on lsf).", e.message()))
}

/// The command could not run: exit 2.
fn die(m: &str) -> ! {
    eprintln!("flowcal: {m}");
    exit(2)
}

/// A usage error on a command: the problem, the command's usage line, where its help is; exit 2.
fn usage_error(c: &Cmd, m: &str) -> ! {
    eprintln!("flowcal: {m}\nusage: {}\nRun 'flowcal {} --help' for its options.", synopsis(c), c.name);
    exit(2)
}

/// "a or b", "a, b or c".
fn one_of(choices: &[&str]) -> String {
    match choices.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => choices.join(""),
    }
}

/// Edit distance, for "did you mean".
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(x != *y)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// "; did you mean X?" when one candidate is closer than the others (`v9` among v0 to v4 is none of them) and close
/// enough to be a typo: one edit in a word of up to 4 letters (`foo` is not `now`), two up to 8, a third of it beyond;
/// or the word is the candidate's start (`fix` for `fixture`).
fn suggest<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    let n = word.chars().count();
    let most = match n {
        0..=4 => 1,
        5..=8 => 2,
        _ => n / 3,
    };
    let close: Vec<(usize, &str)> = candidates.map(|c| (distance(word, c), c)).filter(|(d, c)| *d <= most || (n >= 1 && c.starts_with(word))).collect();
    let Some(best) = close.iter().map(|(d, _)| *d).min() else { return String::new() };
    match close.iter().filter(|(d, _)| *d == best).collect::<Vec<_>>()[..] {
        [(_, c)] => format!("; did you mean {c}?"),
        _ => String::new(),
    }
}

struct Args {
    cmd: &'static Cmd,
    /// The command, then its arguments.
    pos: Vec<String>,
    opts: Vec<(String, String)>,
    /// An option given by an old name: its name now, and how it was typed (`fixture`, `--seed`).
    typed: Vec<(String, String)>,
}

impl Args {
    /// Parses a command's arguments against its table entry: `--help` anywhere prints its help; an unknown option,
    /// a missing value, a value outside the choices, or a wrong argument count is a usage error.
    fn parse(c: &'static Cmd, raw: &[String]) -> Args {
        let (mut pos, mut opts, mut typed) = (vec![c.name.to_string()], vec![], vec![]);
        let mut it = raw.iter().skip(1);
        let mut only_args = false;
        while let Some(a) = it.next() {
            if only_args || a == "-" || !a.starts_with('-') {
                pos.push(a.clone());
                continue;
            }
            if a == "--" {
                only_args = true;
                continue;
            }
            if a == "-h" || a == "--help" {
                print!("{}", cmd_help(c));
                exit(0)
            }
            // An option is `--name` or `--name=value`: one dash or three is refused, naming the two-dash form.
            let Some(body) = a.strip_prefix("--").filter(|b| !b.starts_with('-')) else {
                let bare = a.trim_start_matches('-');
                let bare = bare.split_once('=').map_or(bare, |(n, _)| n);
                let hint = if c.opts.iter().any(|o| o.name == bare) { format!("; did you mean --{bare}?") } else { suggest(bare, c.opts.iter().map(|o| o.name)).replace("mean ", "mean --") };
                usage_error(c, &format!("unknown option {a} for {}{hint} (an option takes two dashes, --name; -h is the only short one)", c.name));
            };
            let (given, inline) = match body.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (body.to_string(), None),
            };
            let alias = ALIASES.iter().find(|(cmds, old, _, _)| cmds.contains(&c.name) && *old == given);
            let name = alias.map_or(given.clone(), |(_, _, new, _)| new.to_string());
            let Some(mut o) = c.opts.iter().find(|o| o.name == name) else {
                let mut hint = suggest(&name, c.opts.iter().map(|o| o.name)).replace("mean ", "mean --");
                if ["fixture", "records", "seed"].contains(&name.as_str()) && hint.is_empty() {
                    hint = match c.name {
                        "run" => "; did you mean --records?".to_string(),
                        _ if c.opts.iter().any(|o| o.name == "store") => "; a scenario carries its own store, its \"store\"".to_string(),
                        _ => String::new(),
                    };
                }
                let valid: Vec<String> = c.opts.iter().map(|o| format!("--{}", o.name)).collect();
                let takes = if valid.is_empty() { format!("{} takes no option", c.name) } else { format!("{} takes {}", c.name, valid.join(", ")) };
                usage_error(c, &format!("unknown option {a} for {}{hint} ({takes})", c.name));
            };
            let value = match (o.value, inline) {
                (None, None) => "true".to_string(),
                (None, Some(_)) => usage_error(c, &format!("--{name} takes no value")),
                (Some(_), Some(v)) => v,
                (Some(p), None) => match it.next() {
                    Some(v) if !(v.starts_with("--") && v.len() > 2) => v.clone(),
                    _ => usage_error(c, &format!("--{given} needs a value ({p})")),
                },
            };
            // An old name: its value read in the new form (`--semantics lsf-rc9` is `--store fixture:lsf-rc9`), checked
            // against the old name's choices first so the message names what was typed.
            let mut value = value;
            if let Some((_, old, _, prefix)) = alias.filter(|(_, _, _, p)| !p.is_empty()) {
                if *old == "semantics" && !SEMANTICS.contains(&value.as_str()) {
                    usage_error(c, &format!("unknown --semantics {value}{} (the choices: {}; --semantics is an old name: --store fixture:<s>)", suggest(&value, SEMANTICS.iter().copied()), one_of(SEMANTICS)));
                }
                value = format!("{prefix}{value}");
            }
            // `run --store <s.json>`: the old form of `--records <s.json>`.
            let mut name = name;
            if c.name == "run" && name == "store" && is_old_store_file(&value) {
                name = "records".to_string();
                o = c.opts.iter().find(|o| o.name == "records").expect("run takes --records");
            }
            if name != given {
                typed.push((name.clone(), format!("--{given}")));
                let typed_value = alias.map_or(value.as_str(), |(_, _, _, p)| value.strip_prefix(p).unwrap_or(&value));
                eprintln!("flowcal: note: --{given} {typed_value} is an old form, read as --{name} {value}; write that instead");
            }
            if !o.choices.is_empty() && !o.choices.contains(&value.as_str()) {
                let hint = suggest(&value, o.choices.iter().copied());
                usage_error(c, &format!("unknown --{name} {value}{hint} (the choices: {})", one_of(o.choices)));
            }
            if let Some(m) = bad_value(c, o, &value) {
                usage_error(c, &m);
            }
            // Every option is given once, but compare's two stores.
            let repeats = c.name == "compare" && name == "store";
            if let Some((_, before)) = opts.iter().find(|(n, _)| *n == name).filter(|_| !repeats) {
                let m = match (o.value, name == given) {
                    (None, _) => format!("--{name} given twice: give it once"),
                    (Some(_), true) => format!("--{name} given twice ({before}, then {value}): give it once"),
                    (Some(_), false) => {
                        let typed_value = alias.map_or(value.as_str(), |(_, _, _, p)| value.strip_prefix(p).unwrap_or(&value));
                        format!("--{given} {typed_value} is --{name} {value}, and --{name} is already given ({before}): give one")
                    }
                };
                usage_error(c, &m);
            }
            opts.push((name, value));
        }
        let want = c.args.len();
        let got = pos.len() - 1;
        if got < want {
            let missing: Vec<&str> = c.args[got..].iter().map(|(a, _)| *a).collect();
            usage_error(c, &format!("{} needs {}", c.name, missing.join(" ")));
        }
        if got > want {
            let extra = pos[want + 1..].join(" ");
            let takes = match want {
                0 => "no argument".to_string(),
                1 => "1 argument".to_string(),
                n => format!("{n} arguments"),
            };
            usage_error(c, &format!("{} takes {takes}, got {got}: unexpected {extra}", c.name));
        }
        let stores = opts.iter().filter(|(n, _)| n == "store").count();
        if c.name == "compare" && stores != 2 {
            usage_error(c, &format!("compare needs two stores, got {stores}: e.g. --store fixture --store lsf:http://127.0.0.1:9292"));
        }
        Args { cmd: c, pos, opts, typed }
    }
    /// How an option was typed, for messages: `--seed` when given by that old name, else `--<name>`.
    fn role(&self, name: &str) -> String {
        self.typed.iter().find(|(n, _)| n == name).map_or_else(|| format!("--{name}"), |(_, t)| t.clone())
    }
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    fn json(&self) -> bool {
        // The value was checked against FORMAT's choices when parsed.
        self.opt("format") == Some("json")
    }
}

/// A run as a step table: id, task, status, iteration, and the error of a failed step.
/// `unnamed` labels a workflow without a name (its file's name, when there is one).
fn run_text(r: &Value, indent: &str, unnamed: &str) -> String {
    let mut out = format!("{indent}{} ({}): {}\n", r["workflow"].as_str().filter(|n| !n.is_empty()).unwrap_or(unnamed), r["mode"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""));
    for e in r["trace"].as_array().into_iter().flatten() {
        let task = e["taskId"].as_str().unwrap_or("condition");
        let trail = e["iterationTrail"].as_str().filter(|t| *t != "[]").map(|t| format!(" {t}")).unwrap_or_default();
        out += &format!("{indent}  {:>3}  {:<9} {task}{trail}\n", e["stepId"].as_str().unwrap_or(""), e["status"].as_str().unwrap_or(""));
        if let Some(err) = e["error"].as_str() {
            let kind = if e["notCovered"] == true { "not covered" } else { "error" };
            out += &format!("{indent}         {kind}: {err}\n");
        }
        // What the step logged (Log output's line, a Run code's console.log), as the run's page in Flow shows it.
        if let Some(log) = e["logs"].as_str().filter(|l| !l.is_empty()) {
            for line in log.lines() {
                out += &format!("{indent}         log: {line}\n");
            }
        }
        if let Some(due) = e["resumeAt"].as_str() {
            out += &format!("{indent}         waits until {due}\n");
        }
    }
    for m in r["outbox"].as_array().into_iter().flatten() {
        let what = match m["kind"].as_str() {
            Some("email") => format!("email to {} \"{}\"", addresses(&m["to"]), m["subject"].as_str().unwrap_or("")),
            Some("http") => format!("{} {}", m["method"].as_str().unwrap_or(""), m["url"].as_str().unwrap_or("")),
            _ => m.to_string(),
        };
        out += &format!("{indent}  outbox (not sent): step {} {what}\n", m["stepId"].as_str().unwrap_or(""));
    }
    for w in r["warnings"].as_array().into_iter().flatten() {
        out += &format!("{indent}  warning: {}\n", w.as_str().unwrap_or(""));
    }
    out
}

fn addresses(v: &Value) -> String {
    v.as_array().map_or_else(|| v.as_str().unwrap_or("").to_string(), |l| l.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
}

/// "1 order", "2 orders".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Each write on one line: `write tagsAdd gid://shopify/Order/1001 bulk-order`.
fn writes_text(writes: &Value) -> String {
    writes
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let tags = w["added"].as_array().or(w["removed"].as_array()).or(w["tags"].as_array()).map(|t| format!(" {}", t.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))).unwrap_or_default();
            format!("  write {} {}{tags}\n", w["op"].as_str().unwrap_or("?"), w["id"].as_str().unwrap_or(""))
        })
        .collect()
}

fn end_state_text(state: &Value, writes: &Value) -> String {
    let n = |k: &str| state[k].as_array().map_or(0, Vec::len);
    format!(
        "end state: {}, {}; {}\n",
        count(n("customers"), "customer", "customers"),
        count(n("orders"), "order", "orders"),
        count(writes.as_array().map_or(0, Vec::len), "write", "writes")
    )
}

/// A workflow's file name, the label of a workflow without a name: `tagger.json`.
fn file_label(p: &str) -> String {
    Path::new(p).file_name().map_or_else(|| p.to_string(), |f| f.to_string_lossy().into_owned())
}

fn failures_text(out: &Value) -> String {
    out["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| format!("FAIL {} {} {}: expected {}, got {}\n", f["at"].as_str().unwrap_or(""), f["id"].as_str().unwrap_or(""), f["field"].as_str().unwrap_or(""), f["expected"], f["got"]))
        .collect()
}

fn play(a: &Args) -> Value {
    play_on_store(a, a.opt("store"))
}

/// Plays the scenario on one store: `fixture` (or `fixture:<semantics>`, or none: the fixture store) or `lsf:<url>`.
fn play_on_store(a: &Args, store: Option<&str>) -> Value {
    let c = a.cmd;
    let path_s = &a.pos[1];
    let path = Path::new(path_s);
    let sc = read_scenario(c, path_s);
    let base = path.parent().unwrap_or(Path::new("."));
    setup_apps(a, Some((&sc, base)));
    let workflows: Vec<_> = sc["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let w = w.as_str().unwrap_or_else(|| usage_error(c, &format!("scenario {path_s}: each of \"workflows\" is a path beside the scenario, got {w}")));
            read_workflow(c, &format!("scenario {path_s}: workflow"), &base.join(w).to_string_lossy())
        })
        .collect();
    match store.and_then(|s| s.strip_prefix("lsf:")) {
        Some(url) => {
            let mut s = LsfStore::connect(url, None).unwrap_or_else(|e| lsf_error(&e));
            s.seed(sc.get("store").unwrap_or(&json!({}))).unwrap_or_else(|e| lsf_error(&e));
            scenario::play_on(&sc, &workflows, &mut s).unwrap_or_else(|e| die(e.message()))
        }
        None => {
            let semantics = store.and_then(|s| s.strip_prefix("fixture:"));
            scenario::play(&sc, &workflows, semantics).unwrap_or_else(|e| die(e.message()))
        }
    }
}

/// A store's label in `compare`: its kind, its URL, its semantics.
fn store_label(store: &str, out: &Value) -> String {
    let sem = out["semantics"].as_str().unwrap_or("");
    match store.strip_prefix("lsf:") {
        Some(_) => format!("lsf ({sem})"),
        None => format!("fixture store ({sem})"),
    }
}

/// `--store lsf:<url>`: the url.
fn lsf_url(a: &Args) -> Option<&str> {
    a.opt("store").and_then(|s| s.strip_prefix("lsf:"))
}

/// `diff`'s rows that are not a match, for a person: each step and field that differs with both values under it, cut
/// to 100 columns (`~` ends a value cut short), and each step only one side ran.
fn diff_text(rows: &[&Value]) -> String {
    let mut out = String::new();
    for r in rows {
        let step = r["stepId"].as_str().unwrap_or("");
        let at = match &r["n"] {
            Value::String(t) if t != "[]" => format!(" iteration {t}"),
            Value::Number(n) if n.as_u64().is_some_and(|n| n > 0) => format!(" run {}", n.as_u64().unwrap_or(0) + 1),
            _ => String::new(),
        };
        match r["verdict"].as_str().unwrap_or("") {
            "missing-store" => out += &format!("  step {step}{at}: only in the run (no step run in the store's)\n"),
            "missing-local" => out += &format!("  step {step}{at}: only in the store's step runs (the run has none)\n"),
            _ => {
                out += &format!("  step {step}{at} {}: DIFFERS\n", r["field"].as_str().unwrap_or(""));
                for (who, k) in [("flowcal", "local"), ("store  ", "store")] {
                    out += &format!("      {who} {}\n", clip(&r[k].to_string(), 100 - 14));
                }
            }
        }
    }
    out
}

/// A value cut to `n` characters, `~` at its end when it was cut.
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}~", s.chars().take(n - 1).collect::<String>())
    }
}

/// A validation result as lines: the structural error, or each validation error.
fn validation_text(v: &Value) -> String {
    let mut out = String::new();
    if let Some(m) = v["structuralError"]["message"].as_str() {
        out += &format!("  {}: {m}\n", v["structuralError"]["code"].as_str().unwrap_or(""));
    }
    for e in v["validationErrors"].as_array().into_iter().flatten() {
        let step = e["stepId"].as_str().map(|s| format!(" step {s}")).unwrap_or_default();
        let field = e["configFieldId"].as_str().map(|f| format!(" field {f}")).unwrap_or_default();
        out += &format!("  {}{step}{field}: {}\n", e["code"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or(""));
    }
    out
}

fn all_completed(out: &Value) -> bool {
    out["runs"].as_array().is_some_and(|r| r.iter().all(|r| r["status"] == "COMPLETED"))
}

/// The label of the scenario's runs whose workflow has no name: the file of its only workflow without one (none when
/// two or more have no name, as a run does not say which ran).
fn unnamed_label(c: &Cmd, p: &str) -> Option<String> {
    let sc = read_scenario(c, p);
    let base = Path::new(p).parent().unwrap_or(Path::new("."));
    let unnamed: Vec<&str> = sc["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|w| read_workflow(c, &format!("scenario {p}: workflow"), &base.join(w).to_string_lossy()).name.as_str().is_none_or(str::is_empty))
        .collect();
    match unnamed[..] {
        [one] => Some(file_label(one)),
        _ => None,
    }
}

/// The scenario's "store" keys Flowcal would ignore, warned once.
fn warn_scenario_store(c: &Cmd, p: &str) {
    warn_store_keys(&format!("scenario {p}: \"store\""), &read_scenario(c, p)["store"]);
}

/// Each run whose workflow has no name gets `label` (its file), as `run` labels its own.
fn label_runs(out: &mut Value, label: Option<&str>) {
    let Some(label) = label else { return };
    for r in out["runs"].as_array_mut().into_iter().flatten() {
        if r["workflow"].as_str().is_none_or(str::is_empty) {
            r["workflow"] = json!(label);
        }
    }
}

/// A fixture store's top-level key Flowcal would ignore: warned on stderr, with the closest key (a key such as
/// "about", or one starting with _ or $, is a note and passes).
fn warn_store_keys(role: &str, data: &Value) {
    let known = flowcal::store::fixture_keys();
    for k in data.as_object().into_iter().flat_map(|o| o.keys()) {
        if !known.contains(&k.as_str()) && k != "about" && !k.starts_with('_') && !k.starts_with('$') {
            eprintln!("flowcal: warning: {role}: unknown key \"{k}\" is ignored{} (a fixture store holds {})", suggest(k, known.iter().copied()), known.join(", "));
        }
    }
}

const UNKNOWN_COMMAND_TAIL: &str = "Run 'flowcal --help' for the commands.";

/// An unknown command: the closest one, or the list when none is close (exit 2).
fn unknown_command(name: &str) -> ! {
    let hint = if name == "version" { "; did you mean --version?".to_string() } else { suggest(name, COMMANDS.iter().map(|c| c.name)) };
    let list = if hint.is_empty() { format!(" (the commands: {})", COMMANDS.iter().map(|c| c.name).collect::<Vec<_>>().join(", ")) } else { String::new() };
    die(&format!("unknown command {name}{hint}{list}\n{UNKNOWN_COMMAND_TAIL}"))
}

/// Options given before the command (`flowcal --format json validate x`) moved after it, so they parse as the
/// command's own; the arguments as typed when only options are given.
fn command_first(raw: Vec<String>) -> Vec<String> {
    let takes_value = |a: &str| a.strip_prefix("--").is_some_and(|n| !n.contains('=') && COMMANDS.iter().flat_map(|c| c.opts).any(|o| o.name == n && o.value.is_some()));
    let mut i = 0;
    while i < raw.len() {
        // The first word that is not an option or its value: the command (an unknown one is then named as such).
        if !raw[i].starts_with('-') {
            let mut moved = vec![raw[i].clone()];
            moved.extend(raw[..i].iter().cloned());
            moved.extend(raw[i + 1..].iter().cloned());
            return moved;
        }
        i += if takes_value(&raw[i]) { 2 } else { 1 };
    }
    raw
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let raw = match raw.first().map(String::as_str) {
        Some(f) if f.starts_with('-') && !matches!(f, "-h" | "--help" | "-V" | "--version") => command_first(raw),
        _ => raw,
    };
    let first = raw.first().map(String::as_str);
    match first {
        None => {
            print!("{}", top_help());
            return;
        }
        // `flowcal help <command>`, `flowcal --help <command>`, `flowcal -h <command>`: that command's help.
        Some("help" | "--help" | "-h") => {
            match raw.get(1).map(String::as_str) {
                None => print!("{}", top_help()),
                Some(name) => match command(name) {
                    Some(c) => print!("{}", cmd_help(c)),
                    None => unknown_command(name),
                },
            }
            return;
        }
        Some("--version" | "-V") => {
            println!("flowcal {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("-v") => die(&format!("unknown option -v; did you mean --version (or -V)?\n{UNKNOWN_COMMAND_TAIL}")),
        Some(f) if f.starts_with('-') => die(&format!("unknown option {f}, and no command after it: flowcal <command> [arguments] [options]\n{UNKNOWN_COMMAND_TAIL}")),
        Some(_) => {}
    }
    let name = first.unwrap_or_default();
    let Some(c) = command(name) else { unknown_command(name) };
    let a = Args::parse(c, &raw);
    match c.name {
        "conform" => {
            // A terminal on stdin: nothing was piped in, and reading would wait for typing with no prompt.
            if std::io::stdin().is_terminal() {
                usage_error(c, "conform reads one JSON request on stdin, and none is piped in: flowcal conform < request.json (the protocol: fixtures/conformance/README.md)");
            }
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap_or_else(|e| die(&format!("stdin: {e}")));
            // An empty pipe holds no request to answer: the same usage error as a terminal.
            if input.trim().is_empty() {
                usage_error(c, "conform reads one JSON request on stdin, and the pipe was empty: flowcal conform < request.json (the protocol: fixtures/conformance/README.md)");
            }
            let out = match serde_json::from_str::<Value>(&input) {
                Ok(q) => conform_on(&q, lsf_url(&a)),
                Err(e) => json!({ "error": { "kind": "error", "message": format!("request is not JSON: {e}") } }),
            };
            println!("{out}");
        }
        "run" => {
            setup_apps(&a, None);
            let wf = read_workflow(c, "workflow", &a.pos[1]);
            let event = a.opt("event").map(|p| read_json(c, "--event", p)).unwrap_or_else(|| json!({}));
            let mut store: Box<dyn Store> = match lsf_url(&a) {
                Some(url) => {
                    let mut s = LsfStore::connect(url, None).unwrap_or_else(|e| lsf_error(&e));
                    if let Some(p) = a.opt("records") {
                        let data = read_json(c, &a.role("records"), p);
                        warn_store_keys(&format!("{} {p}", a.role("records")), &data);
                        s.seed(&data).unwrap_or_else(|e| lsf_error(&e));
                    }
                    Box::new(s)
                }
                None => {
                    let data = a.opt("records").map(|p| read_json(c, &a.role("records"), p)).unwrap_or_else(|| json!({}));
                    if let Some(p) = a.opt("records") {
                        warn_store_keys(&format!("{} {p}", a.role("records")), &data);
                    }
                    let semantics = a.opt("store").and_then(|s| s.strip_prefix("fixture:"));
                    Box::new(FixtureStore::new(&data, semantics).unwrap_or_else(|e| die(e.message())))
                }
            };
            let mode = engine::Mode::parse(a.opt("mode")).unwrap_or_else(|e| die(e.message()));
            let trigger = wf.trigger().task_id().to_string();
            let scheduled = trigger == "shopify::flow::scheduled_time";
            let mut r = engine::run(&wf, &event, &mut *store, mode).unwrap_or_else(|e| {
                let m = e.message();
                // The resource the event names is not in the store: say which file names it and where it should be.
                if m.starts_with("no ") && lsf_url(&a).is_none() {
                    let store_said = match a.opt("records") {
                        Some(p) => format!("it is not in {} {p}", a.role("records")),
                        None => "without --records the store is empty: add --records <s.json>".to_string(),
                    };
                    usage_error(c, &format!("{m} (named by --event {}): {store_said}", a.opt("event").unwrap_or("")));
                }
                die(m)
            });
            // An event that names no resource: the trigger ran on nothing, which a COMPLETED would hide.
            // It names one by "id", or gives the trigger's resource whole ({"order": {...}}).
            let key = flowcal::tasks::registry().get(&trigger).and_then(|h| flowcal::tasks::Handler::env_key(h));
            let names_something = event.get("id").is_some() || key.is_none_or(|k| event.get(k).is_some_and(Value::is_object));
            if !scheduled && !names_something {
                let given = a.opt("event").map_or("no --event given".to_string(), |p| format!("--event {p} names no resource (no \"id\")"));
                eprintln!("flowcal: warning: {given}: the trigger {trigger} ran on no resource; pass --event <e.json> holding {{\"id\": \"gid://shopify/...\"}}");
            }
            if r["workflow"].as_str().is_none_or(str::is_empty) {
                r["workflow"] = json!(file_label(&a.pos[1]));
            }
            r["endState"] = store.snapshot().unwrap_or_else(|e| die(e.message()));
            r["writes"] = Value::Array(store.writes());
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&r).expect("JSON"));
            } else {
                print!("{}{}{}", run_text(&r, "", &file_label(&a.pos[1])), writes_text(&r["writes"]), end_state_text(&r["endState"], &r["writes"]));
            }
            exit(if r["status"] == "COMPLETED" { 0 } else { 1 });
        }
        "scenario" => {
            warn_scenario_store(c, &a.pos[1]);
            let mut out = play(&a);
            // A workflow without a name is labelled by its file when it is the scenario's only one without a name.
            let label = unnamed_label(c, &a.pos[1]);
            label_runs(&mut out, label.as_deref());
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&out).expect("JSON"));
            } else {
                let unnamed = "(a workflow without a name)";
                println!("scenario ({} semantics)", out["semantics"].as_str().unwrap_or(""));
                for r in out["runs"].as_array().into_iter().flatten() {
                    print!("{} {}", r["at"].as_str().unwrap_or(""), run_text(r, "  ", unnamed).trim_start());
                }
                print!("{}{}", failures_text(&out), end_state_text(&out["endState"], &out["writes"]));
            }
            let failed = out["failures"].as_array().is_some_and(|f| !f.is_empty());
            exit(if all_completed(&out) && !failed { 0 } else { 1 });
        }
        "compare" => {
            let stores: Vec<&str> = a.opts.iter().filter(|(n, _)| n == "store").map(|(_, v)| v.as_str()).collect();
            let [left, right] = stores[..] else {
                usage_error(c, &format!("compare needs two stores, got {}: --store fixture --store lsf:<url>", stores.len()))
            };
            warn_scenario_store(c, &a.pos[1]);
            let (oa, ob) = (play_on_store(&a, Some(left)), play_on_store(&a, Some(right)));
            let sc = read_scenario(c, &a.pos[1]);
            let label = unnamed_label(c, &a.pos[1]);
            let mut c = flowcal::compare::compare(&sc, &flowcal::compare::Side { label: store_label(left, &oa), out: &oa }, &flowcal::compare::Side { label: store_label(right, &ob), out: &ob });
            // The rows' label of a workflow without a name: its file, as run and scenario print it (the attribution,
            // made on the rows' places, is left as it is).
            for r in c["rows"].as_array_mut().into_iter().flatten() {
                if r["workflow"] == "(unnamed)" {
                    r["workflow"] = json!(label.as_deref().unwrap_or("(a workflow without a name)"));
                }
            }
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&c).expect("JSON"));
            } else {
                print!("{}", flowcal::compare::text(&c, &a.pos[1]));
            }
            exit(if c["summary"]["unattributed"] == 0 { 0 } else { 1 });
        }
        "export" => {
            // The export's body (JSON), or with --flow the merchant's own .flow back, checksum kept (export.rs).
            let text = read_input(c, "workflow", &a.pos[1]);
            if a.opt("flow").is_some() {
                // As the export is: no newline added.
                print!("{}", flowcal::export::flow_file(&text).unwrap_or_else(|e| usage_error(c, &format!("workflow {}: {}", a.pos[1], e.message()))));
            } else {
                let b = flowcal::export::body(&text).unwrap_or_else(|e| usage_error(c, &format!("workflow {}: {}", a.pos[1], e.message())));
                println!("{}", if a.json() { serde_json::to_string_pretty(&b).expect("JSON") } else { serde_json::to_string(&b).expect("JSON") });
            }
        }
        "validate" => {
            let text = read_input(c, "workflow", &a.pos[1]);
            let v = validate::validate_text(&text);
            let ok = v["structuralError"].is_null() && v["validationErrors"].as_array().is_none_or(Vec::is_empty);
            // A file that is not a workflow (not JSON, JSON without root.steps, a configuration version Flowcal cannot
            // read) is an input the command cannot parse (exit 2, as `run`, `prompt` and `export` on it), not a finding.
            let unparsable = v["structuralError"]["message"].as_str().is_some_and(|m| ["not JSON", "configuration is not JSON", "not a Flow configuration", "configuration version"].iter().any(|p| m.starts_with(p)));
            if unparsable && !a.json() {
                usage_error(c, &format!("workflow {} is {}", a.pos[1], v["structuralError"]["message"].as_str().unwrap_or("")));
            }
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&v).expect("JSON"));
            } else {
                print!("{}", validation_text(&v));
                println!("validate: {}", if ok { "ok" } else { "FAILED" });
            }
            exit(if ok { 0 } else if unparsable { 2 } else { 1 });
        }
        "check" => {
            let base = Path::new(&a.pos[1]).parent().unwrap_or(Path::new(".")).to_path_buf();
            let sc = read_scenario(c, &a.pos[1]);
            setup_apps(&a, Some((&sc, &base)));
            let validation: Vec<Value> = sc["workflows"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|w| {
                let text = read_input(c, &format!("scenario {}: workflow", a.pos[1]), &base.join(w).to_string_lossy());
                json!({ "workflow": w, "result": validate::validate_text(&text) })
            }).filter(|v| !v["result"]["structuralError"].is_null() || v["result"]["validationErrors"].as_array().is_some_and(|e| !e.is_empty())).collect();
            warn_scenario_store(c, &a.pos[1]);
            let mut out = play(&a);
            label_runs(&mut out, unnamed_label(c, &a.pos[1]).as_deref());
            let not_completed: Vec<Value> = out["runs"].as_array().into_iter().flatten().filter(|r| r["status"] != "COMPLETED").map(|r| {
                let failed_steps: Vec<Value> = r["trace"].as_array().into_iter().flatten().filter(|e| e["status"] == "FAILED").map(|e| {
                    let error = &e["error"];
                    let message = error.as_str().or_else(|| error["message"].as_str()).or_else(|| error["summary"].as_str()).unwrap_or("");
                    let mut step = json!({ "stepId": e["stepId"], "task": e["taskId"], "message": message });
                    if e["notCovered"] == true {
                        step["notCovered"] = json!(true);
                    }
                    step
                }).collect();
                json!({ "at": r["at"], "workflow": r["workflow"], "status": r["status"], "failedSteps": failed_steps })
            }).collect();
            let failures = out["failures"].as_array().cloned().unwrap_or_default();
            // The cascade guard stopped an endless loop of runs: a failed check, naming the loop.
            let loops: Vec<Value> = out["warnings"].as_array().into_iter().flatten().filter(|w| w.as_str().is_some_and(|s| s.starts_with("cascade stopped"))).cloned().collect();
            // A body or app field sent as JSON that does not parse: printed, not failed (the store does not check it).
            let invalid_json: Vec<Value> = out["runs"].as_array().into_iter().flatten().flat_map(|r| {
                r["outbox"].as_array().into_iter().flatten().filter(|m| m["invalidJson"] == true).map(|m| json!({ "at": r["at"], "workflow": r["workflow"], "stepId": m["stepId"], "fields": m.get("invalidJsonFields") })).collect::<Vec<_>>()
            }).collect();
            // The runs' warnings (a search query Flow ignores, ...): shown, not failing the check.
            let warnings: Vec<Value> = out["runs"].as_array().into_iter().flatten().enumerate().flat_map(|(i, r)| r["warnings"].as_array().into_iter().flatten().map(move |w| json!({ "run": i, "at": r["at"], "workflow": r["workflow"], "warning": w }))).collect();
            let rejected: Vec<_> = out["flowTriggerReceive"].as_array().into_iter().flatten()
                .filter(|r| r["userErrors"].as_array().is_some_and(|errors| !errors.is_empty())).collect();
            let ok = failures.is_empty() && not_completed.is_empty() && validation.is_empty() && loops.is_empty();
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&json!({ "ok": ok, "runs": out["runs"].as_array().map_or(0, Vec::len), "failures": failures, "notCompleted": not_completed, "validation": validation, "loops": loops, "invalidJson": invalid_json, "rejectedTriggers": rejected, "warnings": warnings })).expect("JSON"));
            } else {
                for w in &warnings {
                    println!("WARNING run {} {} {}: {}", w["run"], w["at"].as_str().unwrap_or(""), w["workflow"].as_str().unwrap_or(""), w["warning"].as_str().unwrap_or(""));
                }
                for r in rejected {
                    for err in r["userErrors"].as_array().into_iter().flatten() {
                        println!("REJECTED {} flowTriggerReceive {}: {}", r["at"].as_str().unwrap_or(""), r["handle"].as_str().unwrap_or(""), err["message"].as_str().unwrap_or(""));
                    }
                }
                for l in &loops {
                    println!("LOOP {}", l.as_str().unwrap_or(""));
                }
                for m in &invalid_json {
                    let fields = m["fields"].as_array().map(|f| format!(" (fields {})", f.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))).unwrap_or_default();
                    println!("WARNING {} {}: step {} sends invalid JSON{fields}", m["at"].as_str().unwrap_or(""), m["workflow"].as_str().unwrap_or(""), m["stepId"].as_str().unwrap_or(""));
                }
                for v in &validation {
                    print!("INVALID {}\n{}", v["workflow"].as_str().unwrap_or(""), validation_text(&v["result"]));
                }
                print!("{}", failures_text(&out));
                for r in &not_completed {
                    println!("NOT COMPLETED {} {}: {}", r["at"].as_str().unwrap_or(""), r["workflow"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""));
                    for step in r["failedSteps"].as_array().into_iter().flatten() {
                        let suffix = if step["notCovered"] == true { " [not covered]" } else { "" };
                        println!("  step {} ({}): {}{suffix}", step["stepId"].as_str().unwrap_or(""), step["task"].as_str().unwrap_or("condition"), step["message"].as_str().unwrap_or(""));
                    }
                }
                let loops_text = if loops.is_empty() { String::new() } else { format!(", {} endless loop stopped by the cascade guard", loops.len()) };
                println!("check: {} runs, {} failed expectations, {} runs not completed{loops_text} ({})", out["runs"].as_array().map_or(0, Vec::len), failures.len(), not_completed.len(), if ok { "ok" } else { "FAILED" });
            }
            exit(if ok { 0 } else { 1 });
        }
        "tasks" => {
            let all = flowcal::tasks::coverage();
            let rows: Vec<_> = all.iter().filter(|(_, how)| a.opt("uncovered").is_none() || *how == "uncovered").collect();
            if a.json() {
                let v: Vec<Value> = rows.iter().map(|(t, how)| json!({ "taskId": t.task_id, "taskType": t.task_type, "label": t.label, "coverage": how })).collect();
                println!("{}", serde_json::to_string_pretty(&v).expect("JSON"));
            } else {
                for (t, how) in &rows {
                    println!("{how:<9} {:<9} {} ({})", t.task_type, t.task_id, t.label);
                }
                let n = |h: &str| all.iter().filter(|(_, how)| *how == h).count();
                println!("{} tasks in the catalogue: {} with a handler, {} run by the engine, {} uncovered", all.len(), n("handler"), n("engine"), n("uncovered"));
            }
            exit(if a.opt("uncovered").is_some() && !rows.is_empty() { 1 } else { 0 });
        }
        "prompt" => {
            // The Sidekick prompt for a validated model (sidekick.rs); refused, exit 1 (a finding), when validate
            // refuses the model. --variant names a round of the evals' hill climb (sidekick::VARIANTS).
            use flowcal::sidekick;
            let names: Vec<&str> = sidekick::VARIANTS.iter().map(|(n, _)| *n).collect();
            let variant = a.opt("variant").unwrap_or(sidekick::DEFAULT_VARIANT);
            let st = sidekick::style(variant).unwrap_or_else(|| usage_error(c, &format!("unknown variant {variant}: {}", names.join(", "))));
            let text = read_input(c, "workflow", &a.pos[1]);
            // A file that does not parse cannot be prompted (exit 2); one validate refuses is a finding (exit 1).
            read_workflow(c, "workflow", &a.pos[1]);
            let p = sidekick::prompt_with(&text, a.opt("name"), &st).unwrap_or_else(|e| {
                eprintln!("flowcal: {}", e.message());
                exit(1)
            });
            if a.json() {
                let wf = parse::parse_text(&text).unwrap_or_else(|e| die(e.message()));
                let missing: Vec<Value> = sidekick::pieces(&wf, &st).into_iter().filter(|(_, piece)| !p.contains(piece.as_str())).map(|(at, piece)| json!({ "at": at, "piece": piece })).collect();
                println!("{}", serde_json::to_string_pretty(&json!({ "variant": variant, "chars": p.chars().count(), "missing": missing, "prompt": p })).expect("JSON"));
            } else {
                print!("{p}");
            }
        }
        "match" => {
            // The model against the flow Sidekick built (its .flow export or API JSON): exit 1 on a difference.
            // Both parsed first, so a file that does not parse is named with its role (exit 2).
            read_workflow(c, "model", &a.pos[1]);
            read_workflow(c, "export", &a.pos[2]);
            let mut r = flowcal::sidekick::compare(&read_input(c, "model", &a.pos[1]), &read_input(c, "export", &a.pos[2])).unwrap_or_else(|e| die(e.message()));
            // A workflow without a name is labelled by its file, as every command labels it.
            for (side, p) in [("model", &a.pos[1]), ("export", &a.pos[2])] {
                if r["workflow"][side].as_str().is_none_or(str::is_empty) && r["workflow"].is_object() {
                    r["workflow"][side] = json!(file_label(p));
                }
            }
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&r).expect("JSON"));
            } else {
                print!("{}", flowcal::sidekick::text(&r));
            }
            exit(if r["ok"] == true { 0 } else { 1 });
        }
        "diff" => {
            let (run_v, runs_v) = (read_json(c, "run result", &a.pos[1]), read_json(c, "step runs", &a.pos[2]));
            // A file of another shape would compare nothing and pass: refused (exit 2).
            if !run_v.is_array() && !run_v["trace"].is_array() {
                usage_error(c, &format!("run result {} has no \"trace\": give a `flowcal run --format json` result", a.pos[1]));
            }
            let has_runs = runs_v.is_array() || ["/automationWorkflowRun/stepRuns/nodes", "/stepRuns/nodes", "/nodes"].iter().any(|p| runs_v.pointer(p).is_some_and(Value::is_array));
            if !has_runs {
                usage_error(c, &format!("step runs {} has no step runs: give the store's stepRuns (oracle/05-step-runs.graphql's answer, oracle/step-runs.mjs's output, or a list)", a.pos[2]));
            }
            let local = diff::trace_of(&run_v);
            let store = diff::step_runs_of(&runs_v);
            let ignore: Vec<String> = a.opt("ignore").map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default();
            let fields: Vec<&str> = a.opt("fields").map_or(vec!["status", "input", "output"], |f| f.split(',').collect());
            let d = diff::diff_trace(&local, &store, &fields, &ignore);
            let rows: Vec<&Value> = d.rows.iter().filter(|r| r["verdict"] != "match").collect();
            if a.json() {
                println!("{}", serde_json::to_string_pretty(&json!({ "match": d.matched, "differs": d.differs, "missing": d.missing, "rows": rows })).expect("JSON"));
            } else {
                print!("{}", diff_text(&rows));
                let verdict = if d.differs > 0 || d.missing > 0 { "DIFFERS" } else { "MATCHES" };
                println!("diff: {} match, {} {}, {} on one side only: {verdict}", count(d.matched, "field", "fields"), d.differs, if d.differs == 1 { "differs" } else { "differ" }, count(d.missing, "step", "steps"));
            }
            exit(if d.differs > 0 || d.missing > 0 { 1 } else { 0 });
        }
        _ => unreachable!("every command in COMMANDS has its arm"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_variant_choices_are_sidekicks() {
        let names: Vec<&str> = flowcal::sidekick::VARIANTS.iter().map(|(n, _)| *n).collect();
        let prompt = command("prompt").expect("prompt");
        let variant = prompt.opts.iter().find(|o| o.name == "variant").expect("--variant");
        assert_eq!(variant.choices, &names[..]);
        assert!(variant.help.contains(&format!("default {}", flowcal::sidekick::DEFAULT_VARIANT)));
    }

    #[test]
    fn every_command_has_its_group_and_help_fits_80_columns() {
        for c in COMMANDS {
            assert!(GROUPS.contains(&c.group), "{}", c.name);
            assert!(c.purpose.len() <= 50, "{}: the purpose is the top help's last column, 50 characters at most", c.name);
            for line in cmd_help(c).lines() {
                assert!(line.chars().count() <= 80, "{}: {line}", c.name);
            }
        }
        let top = top_help();
        assert!(top.lines().count() <= 24, "--help fits a 24-line terminal");
        for c in COMMANDS {
            assert!(top.contains(&format!("  {:<10}", c.name)), "{} not in --help", c.name);
        }
    }

    #[test]
    fn one_of_reads() {
        assert_eq!(one_of(&["text", "json"]), "text or json");
        assert_eq!(one_of(&["a", "b", "c"]), "a, b or c");
    }
}
