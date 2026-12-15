//! The command line's contract, on the built binary: help for every command, usage errors with the offending value
//! and a "did you mean", and one exit-code rule (0 ok, 1 a finding, 2 the command could not run). The README's quick
//! start is played as written, on its example.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const COMMANDS: &[&str] = &["validate", "check", "match", "run", "scenario", "compare", "diff", "export", "prompt", "tasks", "conform"];

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/order-tagger")
}

fn flowcal(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flowcal")).args(args).current_dir(example()).output().expect("flowcal runs")
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("an exit code")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A usage error: exit 2, nothing on stdout, the message, the command's usage line and where its help is.
fn usage_error(args: &[&str], says: &str) {
    let o = flowcal(args);
    let err = stderr(&o);
    assert_eq!(code(&o), 2, "{args:?}: {err}");
    assert!(stdout(&o).is_empty(), "{args:?} printed on stdout");
    assert!(err.contains(says), "{args:?}: expected {says:?} in {err}");
    assert!(err.contains(&format!("usage: flowcal {}", args[0])), "{args:?}: no usage line in {err}");
    assert!(err.contains(&format!("Run 'flowcal {} --help'", args[0])), "{args:?}: no pointer to --help in {err}");
}

#[test]
fn top_help_lists_every_command_and_fits_a_screen() {
    let help = stdout(&flowcal(&["--help"]));
    for c in COMMANDS {
        assert!(help.contains(&format!("\n  {c} ")), "{c} missing from --help");
    }
    assert!(help.lines().count() <= 24, "--help is {} lines, more than a 24-line terminal", help.lines().count());
    assert!(help.lines().all(|l| l.chars().count() <= 80), "--help is wider than 80 columns");
    assert!(help.contains("compare   <scenario.json> --store A --store B"), "compare's two stores in --help");
    // Every purpose starts at column 30, a long usage on its own line above it.
    for c in COMMANDS {
        let i = help.lines().position(|l| l.starts_with(&format!("  {c} "))).expect("its row");
        let row = help.lines().nth(i).unwrap_or("");
        let purpose = if row.len() > 30 && row.as_bytes()[29] == b' ' && row.as_bytes()[30] != b' ' { row } else { help.lines().nth(i + 1).unwrap_or("") };
        assert!(purpose.len() > 30 && purpose[..30].ends_with(' ') && !purpose[30..].starts_with(' '), "{c}: purpose not at column 30: {row:?}");
    }
    assert!(help.contains("README.md"));
    assert!(help.contains("Try: cd examples/order-tagger; flowcal validate tagger.json"), "a first command on a file that exists");
    assert_eq!(stdout(&flowcal(&[])), help, "no arguments prints --help");
    assert_eq!(stdout(&flowcal(&["help"])), help);
    assert_eq!(code(&flowcal(&["--help"])), 0);
    assert!(stdout(&flowcal(&["--version"])).starts_with("flowcal "));
}

#[test]
fn every_command_has_its_help() {
    for c in COMMANDS {
        let o = flowcal(&[c, "--help"]);
        let help = stdout(&o);
        assert_eq!(code(&o), 0, "{c} --help");
        for part in ["usage: flowcal", "options:", "exit codes:", "example:\n  flowcal "] {
            assert!(help.contains(part), "{c} --help lacks {part:?}");
        }
        assert_eq!(stdout(&flowcal(&["help", c])), help, "help {c}");
    }
}

#[test]
fn unknown_command_and_option_suggest() {
    let o = flowcal(&["valdate", "tagger.json"]);
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("did you mean validate?"), "{}", stderr(&o));
    usage_error(&["run", "tagger.json", "--frmat", "json"], "did you mean --format?");
    usage_error(&["run", "tagger.json", "--nope"], "run takes --records, --event, --store");
    let o = flowcal(&["--format", "json", "validate", "tagger.json"]);
    assert_eq!(code(&o), 0, "an option before the command is the command's: {}", stderr(&o));
    assert!(stdout(&o).contains("\"validationErrors\""));
    let o = flowcal(&["--format", "json", "valdate", "tagger.json"]);
    assert!(stderr(&o).contains("unknown command valdate; did you mean validate?"), "{}", stderr(&o));
    let o = flowcal(&["help", "nope"]);
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("unknown command nope (the commands: validate, check,"), "{}", stderr(&o));
    for h in ["-h", "--help", "help"] {
        assert_eq!(stdout(&flowcal(&[h, "validate"])), stdout(&flowcal(&["validate", "--help"])), "{h} validate");
    }
}

#[test]
fn options_take_two_dashes() {
    usage_error(&["run", "tagger.json", "-format", "json"], "unknown option -format for run; did you mean --format?");
    usage_error(&["run", "tagger.json", "---format=json"], "did you mean --format?");
    usage_error(&["export", "tagger.json", "--flow", "--flow"], "--flow given twice: give it once");
}

#[test]
fn argument_counts_and_choices_are_checked() {
    usage_error(&["validate", "a.json", "b.json"], "validate takes 1 argument, got 2: unexpected b.json");
    usage_error(&["diff", "run.json"], "diff needs <step-runs.json>");
    usage_error(&["tasks", "x"], "tasks takes no argument");
    usage_error(&["run", "tagger.json", "--format", "yaml"], "unknown --format yaml (the choices: text or json)");
    usage_error(&["run", "tagger.json", "--mode", "prod"], "unknown --mode prod; did you mean production? (the choices: production or test)");
    usage_error(&["check", "scenario.json", "--semantics", "lsf"], "did you mean lsf-rc9?");
    usage_error(&["prompt", "tagger.json", "--variant", "v9"], "v0, v1, v2, v3 or v4");
    usage_error(&["run", "tagger.json", "--format"], "--format needs a value");
    usage_error(&["run", "tagger.json", "--format", "json", "--format", "text"], "--format given twice");
    usage_error(&["tasks", "--uncovered=yes"], "--uncovered takes no value");
}

#[test]
fn store_values_are_checked_before_any_work() {
    usage_error(&["compare", "scenario.json", "--store", "fixture"], "compare needs two stores, got 1");
    usage_error(&["compare", "scenario.json", "--store", "fixture", "--store", "fixture:bad"], "unknown store fixture:bad");
    usage_error(&["check", "missing.json", "--store", "store.json"], "unknown store store.json");
    usage_error(&["conform", "--store", "store"], "unknown store store: fixture (the default) or lsf:<url>");
    usage_error(&["run", "tagger.json", "--store", "lsf:"], "needs lsf's URL");
    usage_error(&["run", "tagger.json", "--store", "fixtur"], "unknown store fixtur; did you mean fixture?");
    usage_error(&["run", "tagger.json", "--store", "fixtur"], "go in --records <s.json>");
    usage_error(&["run", "tagger.json", "--records", "store.json", "--store", "store.json"], "--store store.json is --records store.json, and --records is already given");
    usage_error(&["run", "tagger.json", "--fixture", "store.json"], "unknown option --fixture for run; did you mean --records?");
}

#[test]
fn store_means_where_it_runs_on_every_command() {
    // run: --store fixture is the default store; --store fixture:<semantics> picks its semantics; the records are --records.
    for args in [&["--store", "fixture", "--records", "store.json"][..], &["--store", "fixture:lsf-rc9", "--records", "store.json"], &["--records", "store.json"]] {
        let o = flowcal(&[&["run", "tagger.json", "--event", "order.json"][..], args].concat());
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).is_empty(), "{args:?}: {}", stderr(&o));
    }
    // The old forms still work, each with a note: --store <s.json> and --seed <s.json> are --records <s.json>,
    // --semantics <s> is --store fixture:<s>.
    for (args, says) in [
        (&["--store", "store.json"][..], "note: --store store.json is an old form, read as --records store.json"),
        (&["--seed", "store.json"], "note: --seed store.json is an old form, read as --records store.json"),
        (&["--records", "store.json", "--semantics", "lsf-rc9"], "note: --semantics lsf-rc9 is an old form, read as --store fixture:lsf-rc9"),
    ] {
        let o = flowcal(&[&["run", "tagger.json", "--event", "order.json"][..], args].concat());
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains(says), "{args:?}: {}", stderr(&o));
    }
    usage_error(&["run", "tagger.json", "--store", "nope.json"], "--store nope.json: no such file");
    let o = conform(&["--store", "fixture"], "{}");
    assert_eq!(code(&o), 0, "conform takes --store fixture: {}", stderr(&o));
}

#[test]
fn input_errors_name_the_role_and_the_file() {
    usage_error(&["run", "nope.json"], "workflow nope.json: no such file");
    usage_error(&["run", "tagger.json", "--event", "nope.json"], "--event nope.json: no such file");
    usage_error(&["run", "tagger.json", "--event", "{\"id\": 1}"], "--event takes a path to a JSON file");
    usage_error(&["check", "nope.json"], "scenario nope.json: no such file");
    usage_error(&["validate", "nope.json"], "workflow nope.json: no such file");
}

#[test]
fn invalid_json_is_exit_2_on_every_command() {
    let bad = std::env::temp_dir().join(format!("flowcal-cli-test-{}.json", std::process::id()));
    std::fs::write(&bad, "{bad").expect("write");
    let bad_s = bad.to_string_lossy().into_owned();
    usage_error(&["validate", &bad_s], "is not JSON");
    usage_error(&["run", &bad_s], "not JSON");
    usage_error(&["check", &bad_s], "is not JSON");
    let o = flowcal(&["validate", &bad_s, "--format", "json"]);
    assert_eq!(code(&o), 2);
    assert!(stdout(&o).contains("WORKFLOW_STRUCTURE_INVALID"));
    std::fs::remove_file(&bad).ok();
}

#[test]
fn the_readme_quick_start_works_as_written() {
    let o = flowcal(&["validate", "tagger.json"]);
    assert_eq!((code(&o), stdout(&o)), (0, "validate: ok\n".to_string()));
    let o = flowcal(&["validate", "tagger-typo.json"]);
    assert_eq!(code(&o), 1);
    assert!(stdout(&o).ends_with("validate: FAILED\n"));
    let o = flowcal(&["run", "tagger.json", "--records", "store.json", "--event", "order.json"]);
    assert_eq!(code(&o), 0);
    assert!(stdout(&o).starts_with("tagger.json (production): COMPLETED\n"), "{}", stdout(&o));
    assert!(stdout(&o).contains("         log: #1001: 4 items, tagged bulk-order\n"), "the line it logs: {}", stdout(&o));
    assert!(stdout(&o).ends_with("; 1 write\n"), "{}", stdout(&o));
    let o = flowcal(&["check", "scenario.json"]);
    assert_eq!(code(&o), 0);
    assert!(stdout(&o).contains("check: 2 runs, 0 failed expectations, 0 runs not completed (ok)"));
    let o = flowcal(&["scenario", "scenario.json"]);
    assert_eq!(code(&o), 0);
    let o = flowcal(&["run", "tagger.json", "--records", "store.json", "--event", "order.json", "--format", "json"]);
    assert_eq!(code(&o), 0);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(v["status"], "COMPLETED");
    let o = flowcal(&["run", "tagger.json", "--records=store.json", "--event=order.json", "--", ]);
    assert_eq!(code(&o), 0, "--name=value and --");
}

/// A file in the temporary folder, removed when dropped.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str, text: &str) -> Temp {
        let p = std::env::temp_dir().join(format!("flowcal-cli-{}-{name}", std::process::id()));
        std::fs::write(&p, text).expect("write");
        Temp(p)
    }
    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

#[test]
fn scenario_checks_notes_and_outbox() {
    let scenario = |note: &str, count: u64| serde_json::json!({
        "workflows": [],
        "store": {"now": "2026-12-01T08:00:00Z", "customers": [{"id": "gid://shopify/Customer/1", "note": "hello"}]},
        "timeline": [{"at": "2026-12-01T09:00:00Z", "expect": [
            {"id": "gid://shopify/Customer/1", "note": note}, {"outbox": {"count": count}}
        ]}]
    }).to_string();
    let pass = Temp::new("notes-pass.json", &scenario("hello", 0));
    let fail = Temp::new("notes-fail.json", &scenario("bye", 1));
    for cmd in ["check", "scenario"] {
        for file in [&pass.path(), "../low-stock/scenario.json"] {
            let o = flowcal(&[cmd, file]);
            assert_eq!(code(&o), 0, "{} {}", stdout(&o), stderr(&o));
        }
        let o = flowcal(&[cmd, &fail.path()]);
        assert_eq!(code(&o), 1, "{}", stderr(&o));
        let out = stdout(&o);
        assert!(out.contains(r#"FAIL 2026-12-01T09:00:00Z gid://shopify/Customer/1 note: expected "bye", got "hello""#), "{out}");
        assert!(out.contains(r#"FAIL 2026-12-01T09:00:00Z outbox outbox: expected {"count":1}, got {"count":0,"total":0}"#), "{out}");
    }
}

#[test]
fn a_malformed_scenario_is_refused_before_it_plays() {
    let wf = example().join("tagger.json").to_string_lossy().into_owned();
    let cases = [
        (r#"{"workflows": ["W"], "timeline": [{"at": "2026-12-01T09:00:00Z", "triger": "x"}]}"#, r#"timeline[0]: unknown key "triger"; did you mean trigger?"#),
        (r#"{"workflows": ["W"], "timeline": [{"at": "nonsense"}]}"#, r#"timeline[0]: "at" "nonsense" is not an ISO 8601 time"#),
        (r#"{"workflows": ["W"], "timeline": "x"}"#, r#""timeline" is a list of entries, got a string"#),
        (r#"{"workflows": ["W"], "timline": []}"#, r#"no "timeline" (rename "timline""#),
        (r#"{"workflows": [], "timeline": [{"at": "2026-12-01T09:00:00Z", "expect": {"order": {"tags": "vip"}}}]}"#, "tags must be an array of strings"),
        (r#"{"workflows": [], "timeline": [{"at": "2026-12-01T09:00:00Z", "expect": [{"id": "order", "metafield": []}]}]}"#, "metafield must be an object"),
        (r#"{"workflows": [], "timeline": [{"at": "2026-12-01T09:00:00Z", "expect": {"outbox": {"count": -1}}}]}"#, "count must be a non-negative integer"),
        (r#"{"workflows": [], "timeline": [{"at": "2026-12-01T09:00:00Z", "expect": {"order": {"note": 1}}}]}"#, "note must be a string or null"),
        (r#"{"workflows": [3], "timeline": []}"#, r#"workflows[0] is a path beside the scenario, got 3"#),
    ];
    for (i, (text, says)) in cases.iter().enumerate() {
        let sc = Temp::new(&format!("scenario-{i}.json"), &text.replace('W', &wf));
        for cmd in ["check", "scenario"] {
            usage_error(&[cmd, &sc.path()], says);
        }
    }
    // No workflows is a scenario too: mutations and expectations only, played as before.
    let sc = Temp::new("scenario-no-workflows.json", r#"{"store": {"now": "2026-11-22T12:00:00Z", "customers": [{"id": "gid://shopify/Customer/1", "email": "a@b.c", "tags": ["new"]}]}, "workflows": [], "timeline": [{"at": "2026-11-22T12:01:00Z", "mutation": "tagsAdd", "variables": {"id": "gid://shopify/Customer/1", "tags": ["vip"]}}, {"at": "2026-11-22T12:02:00Z", "expect": {"gid://shopify/Customer/1": {"tags": ["new", "vip"]}}}]}"#);
    for cmd in ["check", "scenario"] {
        let o = flowcal(&[cmd, &sc.path()]);
        assert_eq!(code(&o), 0, "{cmd}: {}", stderr(&o));
    }
}

#[test]
fn inputs_of_the_wrong_shape_are_refused() {
    usage_error(&["diff", "order.json", "store.json"], r#"run result order.json has no "trace""#);
    let run = Temp::new("run.json", r#"{"trace": []}"#);
    usage_error(&["diff", &run.path(), "store.json"], "step runs store.json has no step runs");
    usage_error(&["prompt", "order.json"], "workflow order.json: not a Flow configuration");
    usage_error(&["match", "tagger.json", "order.json"], "export order.json: not a Flow configuration");
    usage_error(&["export", "order.json"], "workflow order.json: not a Flow configuration");
    assert_eq!(code(&flowcal(&["prompt", "tagger-typo.json"])), 1, "validate's refusal is a finding");
}

#[test]
fn run_says_what_its_event_and_store_lack() {
    usage_error(&["run", "tagger.json", "--event", "order.json"], "without --records the store is empty: add --records <s.json>");
    let o = flowcal(&["run", "tagger.json", "--records", "store.json"]);
    assert!(stderr(&o).contains("warning: no --event given"), "{}", stderr(&o));
    let o = flowcal(&["run", "tagger.json", "--records", "store.json", "--event", "order.json"]);
    assert!(stderr(&o).is_empty(), "{}", stderr(&o));
    assert!(stdout(&o).contains("  write tagsAdd gid://shopify/Order/1001 bulk-order\n"), "{}", stdout(&o));
    let o = flowcal(&["run", "tagger.json", "--records", "store.json", "--event", "order.json", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(v["workflow"], "tagger.json", "the text's label");
    let store = Temp::new("store.json", r#"{"custmers": [], "about": "a note"}"#);
    let o = flowcal(&["run", "tagger.json", "--records", &store.path()]);
    let err = stderr(&o);
    assert!(err.contains(r#"unknown key "custmers" is ignored; did you mean customers?"#), "{err}");
    assert!(!err.contains("\"about\""), "a note key passes: {err}");
}

#[test]
fn a_workflow_without_a_name_is_labelled_by_its_file_everywhere() {
    let o = flowcal(&["scenario", "scenario.json", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert!(v["runs"].as_array().is_some_and(|r| !r.is_empty() && r.iter().all(|r| r["workflow"] == "tagger.json")), "{v}");
    let o = flowcal(&["compare", "scenario.json", "--store", "fixture", "--store", "fixture:lsf-rc9"]);
    let out = stdout(&o);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(out.contains("run 1 at 2026-12-01T09:05:01Z: tagger.json\n"), "{out}");
    assert!(out.lines().all(|l| l.chars().count() <= 100), "compare is wider than 100 columns:\n{out}");
    assert!(!out.contains("2026-12-01T09~"), "a time is cut short:\n{out}");
}

#[test]
fn exit_codes_say_only_what_applies() {
    let tasks = stdout(&flowcal(&["tasks", "--help"]));
    assert!(tasks.contains("2 a usage error\n") && !tasks.contains("cannot read"), "{tasks}");
    let export = stdout(&flowcal(&["export", "--help"]));
    assert!(export.contains("one line of JSON"), "export's text is JSON on one line: {export}");
}

/// `flowcal conform <args>` with `request` piped in.
fn conform(args: &[&str], request: &str) -> Output {
    use std::io::Write;
    let mut p = Command::new(env!("CARGO_BIN_EXE_flowcal")).arg("conform").args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().expect("conform");
    p.stdin.take().expect("stdin").write_all(request.as_bytes()).expect("write");
    p.wait_with_output().expect("conform")
}

#[test]
fn conform_names_what_its_request_lacks() {
    let o = conform(&[], "");
    assert_eq!(code(&o), 2, "an empty pipe holds no request: a usage error, as a terminal");
    assert!(stdout(&o).is_empty());
    assert!(stderr(&o).contains("the pipe was empty"), "{}", stderr(&o));
    let o = conform(&[], "{bad");
    assert_eq!(code(&o), 0, "a request that is not JSON is answered");
    assert!(stdout(&o).contains("request is not JSON"), "{}", stdout(&o));
}

#[test]
fn every_output_labels_and_aligns_for_a_person() {
    // match labels a workflow without a name by its file, as run, scenario and compare do.
    let o = flowcal(&["match", "tagger.json", "tagger.json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).starts_with("model tagger.json against export tagger.json\n"), "{}", stdout(&o));
    // diff's text is a table for a person, not JSON lines.
    let run = flowcal(&["run", "tagger.json", "--records", "store.json", "--event", "order.json", "--format", "json"]);
    let run_file = Temp::new("diff-run.json", &stdout(&run));
    let mut v: serde_json::Value = serde_json::from_slice(&run.stdout).expect("JSON");
    let mut nodes: Vec<serde_json::Value> = v["trace"].as_array_mut().expect("trace").drain(..).collect();
    nodes[3]["logs"] = serde_json::json!("another line");
    nodes.remove(1);
    let runs = Temp::new("diff-runs.json", &serde_json::json!({ "nodes": nodes }).to_string());
    let o = flowcal(&["diff", &run_file.path(), &runs.path(), "--fields", "status,logs"]);
    let out = stdout(&o);
    assert_eq!(code(&o), 1, "{out}");
    assert!(out.contains("  step 2: only in the run (no step run in the store's)\n"), "{out}");
    assert!(out.contains("  step 4 logs: DIFFERS\n      flowcal \"#1001: 4 items, tagged bulk-order\"\n      store   \"another line\"\n"), "{out}");
    assert!(out.ends_with("diff: 5 fields match, 1 differs, 1 step on one side only: DIFFERS\n"), "{out}");
    assert!(!out.contains('{'), "no JSON in diff's text: {out}");
    // validate on JSON that is not a workflow: an input it cannot parse, exit 2, as run, prompt and export.
    usage_error(&["validate", "store.json"], "workflow store.json is not a Flow configuration");
    let o = flowcal(&["validate", "store.json", "--format", "json"]);
    assert_eq!(code(&o), 2);
    assert!(stdout(&o).contains("WORKFLOW_STRUCTURE_INVALID"));
    // A short word unlike every candidate gets no "did you mean".
    let store = Temp::new("store-foo.json", r#"{"foo": []}"#);
    let err = stderr(&flowcal(&["run", "tagger.json", "--records", &store.path()]));
    assert!(err.contains(r#"unknown key "foo" is ignored (a fixture store holds"#), "{err}");
}

#[test]
fn options_that_contradict_are_refused() {
    usage_error(&["scenario", "scenario.json", "--store", "fixture:store", "--semantics", "lsf-rc9"], "--semantics lsf-rc9 is --store fixture:lsf-rc9, and --store is already given (fixture:store): give one");
    usage_error(&["run", "tagger.json", "--store", "lsf:http://127.0.0.1:1", "--semantics", "store"], "and --store is already given (lsf:http://127.0.0.1:1)");
    let help = stdout(&flowcal(&["conform", "--help"]));
    assert!(!help.contains("cannot read or parse"), "conform answers a bad request in JSON: {help}");
    let o = flowcal(&["-v"]);
    assert!(stderr(&o).contains("did you mean --version"));
}

#[test]
fn check_names_failed_steps() {
    let wf = Temp::new("uncovered.json", r#"{"__metadata":{"version":0.1},"root":{
        "steps":[
            {"step_id":"1","task_id":"shopify::flow::scheduled_time","task_type":"TRIGGER","config_field_values":[]},
            {"step_id":"2","task_id":"shopify::admin::unknown_action","task_type":"ACTION","config_field_values":[]}
        ],
        "links":[{"from_step_id":"1","from_port_id":"output","to_step_id":"2","to_port_id":"input"}]
    }}"#);
    let sc = Temp::new("failed-step.json", &serde_json::json!({"workflows": [wf.path()], "timeline": [
        {"at": "2026-12-01T09:00:00Z", "schedule": true}
    ]}).to_string());
    let text = flowcal(&["check", &sc.path()]);
    let json = flowcal(&["check", &sc.path(), "--format", "json"]);
    assert_eq!(code(&text), 1, "{}", stderr(&text));
    assert_eq!(code(&json), 1, "{}", stderr(&json));
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(v["notCompleted"][0]["failedSteps"], serde_json::json!([{
        "stepId": "2", "task": "shopify::admin::unknown_action", "message": "task shopify::admin::unknown_action", "notCovered": true
    }]));
    assert!(stdout(&text).contains(": FAILED\n  step 2 (shopify::admin::unknown_action): task shopify::admin::unknown_action [not covered]\n"), "{}", stdout(&text));
}

#[test]
fn rejected_triggers_are_visible_without_failing_check() {
    let sc = Temp::new("rejected.json", &serde_json::json!({"workflows": [], "timeline": [
        {"at": "2026-12-01T09:00:00Z", "flowTriggerReceive": {"handle": "missing"}},
        {"at": "2026-12-01T09:01:00Z", "flowTriggerReceive": {"handle": "large", "payload": {"data": "x".repeat(50000)}}}
    ]}).to_string());
    let text = flowcal(&["check", &sc.path()]);
    let json = flowcal(&["check", &sc.path(), "--format", "json"]);
    assert_eq!(code(&text), 0, "{}", stderr(&text));
    assert_eq!(code(&json), 0, "{}", stderr(&json));
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["runs"], 0);
    for (i, (handle, reason)) in [("missing", "no flow_trigger"), ("large", "Properties size exceeds")].iter().enumerate() {
        let receipt = &v["rejectedTriggers"][i];
        assert_eq!(receipt["handle"], *handle);
        assert!(receipt["userErrors"][0]["message"].as_str().unwrap().contains(*reason));
        assert!(stdout(&text).contains(&format!("flowTriggerReceive {handle}: {reason}")));
    }
}
