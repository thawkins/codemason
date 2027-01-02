//! `cdmn scheduled` in the built binary: what it lists and logs, what a run
//! prints, and with which exit code it ends.
//!
//! The binary runs in a folder of its own under `target/temp`, with its own
//! config, data and home folders. Its model is a small server in this process.

use std::path::Path;
use std::process::Output;

use chrono::{DateTime, FixedOffset, Local, Utc};
use codemason_agent::storage::{RunOwner, Storage};
use codemason_types::{AppJob, JobSource, JobWorkflow, RunOutcome, RunTrigger, ScheduledRun};
use serde_json::{Value, json};

use crate::test_serve_job_mcp::spawn_backend;

/// What the model of [`spawn_backend`] answers.
const REPLY: &str = "job done";

/// A profile with the jobs of the user config and an empty database.
struct Profile {
    root: tempfile::TempDir,
    storage: Storage,
}

impl Profile {
    /// A profile whose config has `jobs`, and whose agent `general` uses `model`.
    fn new(model: &str, jobs: Value) -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/scheduled-cli");
        std::fs::create_dir_all(&parent).expect("scratch folder");
        let root = tempfile::tempdir_in(parent).expect("profile folder");
        for dir in ["home", "config/codemason", "data", "project"] {
            std::fs::create_dir_all(root.path().join(dir)).expect("profile folder");
        }
        let config = json!({
            "agent": { "general": { "model": model } },
            "scheduled": { "jobs": jobs }
        });
        let config_dir = root.path().join("config/codemason");
        std::fs::write(config_dir.join("codemason.json"), config.to_string()).expect("config");
        let storage = Storage::open(&config_dir.join("codemason.db")).expect("database");
        Self { root, storage }
    }

    /// The folder of the app jobs.
    fn project(&self) -> String {
        self.root.path().join("project").display().to_string()
    }

    /// Stores an app job that is long due, so any tick of an engine starts it.
    fn add(&self, id: &str, agent: &str, prompt: &str) {
        let job = AppJob::new(
            id.to_string(),
            agent.to_string(),
            prompt.to_string(),
            self.project(),
            "from 2020-01-01T00:00:00Z every 1h",
            "2020-01-01T00:00:00Z".parse().expect("time"),
        );
        let stored = self.storage.insert_app_job(&job.expect("job"));
        assert!(stored.expect("store the job"));
    }

    /// Stores the app job `id` that runs the workflow `steps`, saved under that
    /// name in the folder of the app jobs.
    fn add_workflow(&self, id: &str, steps: Value) {
        let folder = Path::new(&self.project()).join(".codemason/workflows");
        std::fs::create_dir_all(&folder).expect("folder");
        let text = json!({ "version": 1, "name": id, "steps": steps, "links": [] });
        std::fs::write(folder.join(format!("{id}.json")), text.to_string()).expect("workflow");
        let job = AppJob::for_workflow(
            id.to_string(),
            JobWorkflow {
                name: id.to_string(),
                inputs: std::collections::BTreeMap::new(),
            },
            self.project(),
            "every 1h",
            Utc::now(),
        );
        let stored = self.storage.insert_app_job(&job.expect("job"));
        assert!(stored.expect("store the job"));
    }

    /// Records a live run of an app job, as another process would.
    fn seed_run(&self, job: &str) {
        let run = ScheduledRun::start(
            format!("run-of-{job}"),
            JobSource::App,
            job.to_string(),
            self.project(),
            RunTrigger::Schedule,
            "local".to_string(),
        );
        let owner = RunOwner {
            token: "another-process",
            now_ms: Utc::now().timestamp_millis(),
            stale_before_ms: 0,
        };
        let started = self.storage.start_scheduled_run(&run, owner);
        assert!(started.expect("seed the run"));
    }

    fn runs(&self, source: JobSource, id: &str) -> Vec<ScheduledRun> {
        let runs = self.storage.list_scheduled_runs(source, id, 10);
        runs.expect("read the runs")
    }

    /// Runs `cdmn <args>` with the model server at `backend`.
    fn cdmn_with(&self, backend: &str, args: &[&str]) -> Output {
        crate::bare_cdmn::bare_cdmn(self.root.path())
            .env("OLLAMA_HOST", backend)
            .env("TZ", "Asia/Kolkata")
            .args(args)
            .output()
            .expect("spawn cdmn")
    }

    /// Runs `cdmn <args>` without a model.
    fn cdmn(&self, args: &[&str]) -> Output {
        self.cdmn_with("http://127.0.0.1:1", args)
    }
}

/// `at` as `cdmn` shows it on the clock of its reader. chrono reads the `TZ`
/// that [`Profile::cdmn_with`] sets only on Unix; elsewhere `cdmn` takes the
/// zone of the system, as this process does.
fn shown(at: DateTime<Utc>) -> String {
    let zone = if cfg!(unix) {
        FixedOffset::east_opt(19_800).expect("the offset of Kolkata")
    } else {
        *at.with_timezone(&Local).offset()
    };
    let local = at.with_timezone(&zone);
    local.format("%Y-%m-%d %H:%M %:z").to_string()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The line of `text` that starts with the cell `first`.
fn row<'a>(text: &'a str, first: &str) -> &'a str {
    text.lines()
        .find(|line| line.split_whitespace().next() == Some(first))
        .unwrap_or_else(|| panic!("no row `{first}`: {text}"))
}

#[test]
fn list_shows_app_and_config_jobs() {
    let profile = Profile::new(
        "ollama/none",
        json!([
            { "id": "hook", "prompt": "p", "trigger": { "kind": "webhook" } },
            { "id": "resting", "prompt": "p", "enabled": false,
              "trigger": { "kind": "schedule", "schedule": "every 1h" } }
        ]),
    );
    profile.add("report", "general", "write it");

    for args in [&["scheduled"][..], &["scheduled", "list"]] {
        let out = profile.cdmn(args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let text = stdout(&out);
        let head = row(&text, "Id");
        for column in ["Source", "Agent", "Starts", "State", "Next due", "Folder"] {
            assert!(head.contains(column), "{column}: {text}");
        }
        let report = row(&text, "report");
        assert!(report.contains(" app "), "{report}");
        assert!(report.contains(&profile.project()), "{report}");
        let due = shown("2020-01-01T00:00:00Z".parse().expect("time"));
        assert!(report.contains(&due), "{report}");
        #[cfg(unix)]
        assert!(report.contains("2020-01-01 05:30 +05:30"), "{report}");
        let hook = row(&text, "hook");
        assert!(hook.contains(" config "), "{hook}");
        assert!(
            hook.contains("Runs on webhook /scheduled/hook/webhook"),
            "{hook}"
        );
        assert!(hook.contains("no webhook secret"), "{hook}");
        assert!(row(&text, "resting").contains("Off in config"), "{text}");
    }
}

#[test]
fn an_empty_list_says_how_to_get_jobs() {
    let profile = Profile::new("ollama/none", json!([]));

    let out = profile.cdmn(&["scheduled", "list"]);

    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    assert!(text.starts_with("No scheduled jobs."), "{text}");
    assert!(text.contains("webhooks or notifications"), "{text}");
}

/// The engine of the shell command never ticks: a job that is due stays due.
#[test]
fn no_command_starts_a_due_job() {
    let profile = Profile::new("ollama/none", json!([]));
    profile.add("due", "general", "write it");
    profile.add("other", "general", "write it");
    let due = |id: &str| {
        let job = profile.storage.app_job(id).expect("read the job");
        job.expect("the job").next_due
    };
    let before = (due("due"), due("other"));

    for args in [&["list"][..], &["log"], &["run", "other"]] {
        profile.cdmn(&[&["scheduled"], args].concat());
    }

    assert_eq!(profile.runs(JobSource::App, "due").len(), 0);
    let runs = profile.runs(JobSource::App, "other");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].trigger, RunTrigger::Manual);
    assert_eq!((due("due"), due("other")), before);
}

#[test]
fn run_prints_the_reply_of_an_app_job() {
    let (backend, _requests) = spawn_backend();
    let profile = Profile::new("ollama/test-model", json!([]));
    profile.add("report", "general", "write it");

    let out = profile.cdmn_with(&backend, &["scheduled", "run", "report"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), format!("{REPLY}\n"));
    let runs = profile.runs(JobSource::App, "report");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, Some(RunOutcome::Success));
    assert_eq!(runs[0].directory, profile.project());
}

/// A whole update would ask the web. This item has no command to repeat, which
/// only the handler of research updates can tell: an engine without it refuses
/// the job. How a finished update is printed is tested in
/// `inline/scheduled_cli_tests.rs`.
#[test]
fn run_hands_a_research_update_to_its_handler() {
    let profile = Profile::new("ollama/none", json!([]));
    let item = Path::new(&profile.project()).join("research/tides");
    std::fs::create_dir_all(&item).expect("item folder");
    let report = "---\nname: tides\ntitle: Tides\ntopic: Tides\nstatus: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# Tides\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    profile.add("research-tides", "research", "/research update tides");

    let out = profile.cdmn(&["scheduled", "run", "research-tides"]);

    let told = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "{told}");
    assert!(
        told.contains("ended as error: research/tides has no recorded command to replay"),
        "{told}"
    );
    assert_eq!(profile.runs(JobSource::App, "research-tides").len(), 1);
}

#[test]
fn run_exit_codes() {
    let webhook = json!({ "kind": "webhook" });
    let profile = Profile::new(
        "ollama/none",
        json!([
            { "id": "twin", "prompt": "p", "trigger": webhook },
            { "id": "resting", "prompt": "p", "enabled": false, "trigger": webhook }
        ]),
    );
    for id in ["twin", "broken", "busy"] {
        profile.add(id, "general", "write it");
    }

    for (args, code, reason) in [
        (&["run"][..], 2, "missing job id"),
        (&["run", "nosuch"], 2, "no scheduled job `nosuch`"),
        (&["run", "twin"], 2, "use `app:twin` or `config:twin`"),
        (&["run", "broken"], 1, "of `broken` ended as error: "),
        (&["run", "resting"], 1, "`resting` is off in the config"),
        (&["run", "busy"], 1, "`busy` is already running"),
        (&["log", "twin"], 2, "use `app:twin` or `config:twin`"),
        (&["add", "x"], 2, "unknown sub-command `add`"),
    ] {
        if args == ["run", "busy"] {
            // Only now: a run whose owner is silent for a minute is over.
            profile.seed_run("busy");
        }
        let out = profile.cdmn(&[&["scheduled"], args].concat());
        let told = stderr(&out);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {told}");
        assert!(told.contains(reason), "{args:?}: {told}");
        assert_eq!(stdout(&out), "", "{args:?}");
    }
}

#[test]
fn log_shows_a_run_that_is_going() {
    let profile = Profile::new("ollama/none", json!([]));
    profile.add("busy", "general", "write it");
    profile.seed_run("busy");
    let started = shown(profile.runs(JobSource::App, "busy")[0].started_at);

    for args in [&["scheduled", "log"][..], &["scheduled", "log", "busy"]] {
        let out = profile.cdmn(args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let text = stdout(&out);
        let run = text.lines().find(|line| line.contains(" busy "));
        let run = run.unwrap_or_else(|| panic!("the run is listed: {text}"));
        assert!(run.contains(&started), "{run}");
        #[cfg(unix)]
        assert!(run.contains("+05:30"), "{run}");
        assert!(run.contains(" app "), "{run}");
        assert!(run.contains(" schedule "), "{run}");
        assert!(run.contains(" running "), "{run}");
    }

    let out = profile.cdmn(&["scheduled", "log", "nosuch"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "No execution log entries for job `nosuch`.\n");
}

#[test]
fn help_names_every_sub_command() {
    let profile = Profile::new("ollama/none", json!([]));

    let out = profile.cdmn(&["scheduled", "help"]);

    assert_eq!(out.status.code(), Some(0));
    let text = stdout(&out);
    for sub in ["list", "run <id>", "log [id]", "help"] {
        assert!(text.contains(&format!("cdmn scheduled {sub}")), "{text}");
    }
}

#[test]
fn the_old_command_and_flag_are_unknown() {
    let profile = Profile::new("ollama/none", json!([]));

    let out = profile.cdmn(&["automation", "list"]); // old-name-ok: proves that the command is gone
    assert_eq!(out.status.code(), Some(2));
    let told = stderr(&out);
    assert!(told.contains("unrecognized subcommand"), "{told}");
    assert!(!told.contains("scheduled"), "{told}");

    let export = ["session", "export-archive", "nosuch"];
    let old = profile.cdmn(&[&export[..], &["--no-cron"]].concat()); // old-name-ok: proves that the flag is gone
    assert_eq!(old.status.code(), Some(2));
    assert!(stderr(&old).contains("unexpected argument"));
    // The new flag is read: only the session is missing.
    let new = profile.cdmn(&[&export[..], &["--no-scheduled"]].concat());
    assert_eq!(new.status.code(), Some(1), "{}", stderr(&new));
}

#[test]
fn list_tells_of_a_damaged_job() {
    let profile = Profile::new("ollama/none", json!([]));
    for id in ["broken", "tides"] {
        profile.add(id, "general", "p");
    }
    profile
        .storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'broken'")
        .expect("damage the row");

    let out = profile.cdmn(&["scheduled", "list"]);

    assert!(out.status.success(), "{}", stderr(&out));
    row(&stdout(&out), "tides");
    assert!(
        stderr(&out).contains("`broken` cannot be read"),
        "{}",
        stderr(&out)
    );
}

/// A workflow of these approvals, which starts nothing.
fn approvals(steps: &[&str]) -> Value {
    let ask = |id: &&str| {
        let step = json!({ "type": "approval", "message": "Is the s3cret plan fine?" });
        ((*id).to_string(), step)
    };
    Value::Object(steps.iter().map(ask).collect())
}

/// The exit code of a workflow that runs `command`, and what was printed.
fn run_command(profile: &Profile, id: &str, command: &str) -> (Option<i32>, String, String) {
    profile.add_workflow(id, json!({ "it": { "type": "command", "run": command } }));
    let out = profile.cdmn(&["scheduled", "run", id]);
    (out.status.code(), stdout(&out), stderr(&out))
}

#[test]
fn the_exit_code_is_three_when_it_waits() {
    let profile = Profile::new("ollama/none", json!([]));
    profile.add_workflow("one", approvals(&["accept"]));
    profile.add_workflow("two", approvals(&["accept", "publish"]));

    for (job, commands) in [
        ("one", &["approve {run}"][..]),
        ("two", &["approve {run} accept", "approve {run} publish"]),
    ] {
        let out = profile.cdmn(&["scheduled", "run", job]);

        let (told, failed) = (stdout(&out), stderr(&out));
        assert_eq!(out.status.code(), Some(3), "{told}{failed}");
        assert!(!failed.contains("unfinished"), "{failed}");
        let runs = profile.runs(JobSource::App, job);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].outcome, None);
        let id = runs[0].workflow_run_id.as_deref().expect("a workflow run");
        let short = &id[..8];
        assert!(told.contains(&format!("run {short}")), "{told}");
        assert!(told.contains("waiting for approval"), "{told}");
        assert!(
            told.contains(&profile.project()),
            "where to type it: {told}"
        );
        let typed: Vec<_> = told
            .lines()
            .filter_map(|line| line.trim().strip_prefix("cdmn workflow "))
            .collect();
        let expected: Vec<_> = commands
            .iter()
            .map(|command| command.replace("{run}", short))
            .collect();
        assert_eq!(typed, expected, "{told}");
        // The text of the approval can quote what an agent wrote.
        assert!(!told.contains("s3cret") && !failed.contains("s3cret"));
    }

    let again = profile.cdmn(&["scheduled", "run", "one"]);
    assert_eq!(again.status.code(), Some(1), "it is not started again");
}

/// The rules of permission allow `echo` and not `exit`.
#[test]
fn a_workflow_that_ends_has_the_exit_code_of_its_outcome() {
    let profile = Profile::new("ollama/none", json!([]));

    let (code, _, told) = run_command(&profile, "good", "echo fine");
    assert_eq!(code, Some(0), "{told}");
    let (code, printed, told) = run_command(&profile, "bad", "exit 1");
    assert_eq!(code, Some(1), "{told}");
    assert_eq!(printed, "");
    assert!(told.contains("of `bad` ended as error: "), "{told}");
}

#[test]
fn lists_and_log_show_the_workflow_and_waiting() {
    let profile = Profile::new("ollama/none", json!([]));
    profile.add_workflow("tides", approvals(&["accept"]));
    let out = profile.cdmn(&["scheduled", "run", "tides"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));

    let list = stdout(&profile.cdmn(&["scheduled", "list"]));
    let job = row(&list, "tides");
    assert!(job.contains("  Workflow: tides  "), "{list}");
    assert!(job.contains("waiting for approval"), "{list}");

    let log = stdout(&profile.cdmn(&["scheduled", "log", "tides"]));
    let run = log.lines().find(|line| line.contains("  tides  "));
    let run = run.unwrap_or_else(|| panic!("the run is listed: {log}"));
    assert!(run.contains("  waiting for approval  "), "{log}");
    assert!(run.contains("Workflow: tides"), "{log}");
}

#[test]
fn help_tells_the_exit_code_of_a_run_that_waits() {
    let profile = Profile::new("ollama/none", json!([]));
    let text = stdout(&profile.cdmn(&["scheduled", "help"]));
    assert!(text.contains("3 when"), "{text}");
    assert!(text.contains("workflow"), "{text}");
}

#[test]
fn a_form_ends_with_exit_code_three_and_names_its_command() {
    let profile = Profile::new("ollama/none", json!([]));
    let form = json!({
        "type": "ask",
        "message": "s3cret question",
        "fields": [{ "name": "version", "label": "s3cret label", "type": "text" }],
    });
    profile.add_workflow("form", json!({ "details": form }));
    let file = Path::new(&profile.project()).join(".codemason/workflows/form.json");
    let text = std::fs::read_to_string(&file).expect("workflow");
    let mut workflow: Value = serde_json::from_str(&text).expect("json");
    workflow["version"] = json!(5);
    std::fs::write(&file, workflow.to_string()).expect("workflow");

    let out = profile.cdmn(&["scheduled", "run", "form"]);

    let (told, failed) = (stdout(&out), stderr(&out));
    assert_eq!(out.status.code(), Some(3), "{told}{failed}");
    assert!(told.contains("waiting for an answer"), "{told}");
    assert!(told.contains("cdmn workflow answer "), "{told}");
    assert!(!told.contains("approve"), "{told}");
    assert!(!told.contains("s3cret"), "{told}");
    let list = stdout(&profile.cdmn(&["scheduled", "list"]));
    assert!(
        row(&list, "form").contains("waiting for an answer"),
        "{list}"
    );
}
