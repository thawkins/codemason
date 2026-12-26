//! Integration tests for `codemason --config <file>` reaching CLI handlers (#57).
//!
//! `main` parses the `--config` file and never loads the default `codemason.json`
//! chain. These tests spawn the built binary with a `--config` file whose
//! values differ from the defaults, inside an isolated `HOME` /
//! `XDG_CONFIG_HOME`, and assert the handler output carries the file's values
//! rather than a reloaded default config.
//!
//! Every write goes under `target/temp/`, and the child process gets its own
//! working directory, so no process-global state is mutated here.

use std::path::{Path, PathBuf};
use std::process::Output;

/// A per-test scratch root under `target/temp/`, removed on drop.
fn scratch() -> tempfile::TempDir {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/temp/cli-config-flag");
    std::fs::create_dir_all(&base).expect("scratch base");
    tempfile::Builder::new()
        .prefix("t-")
        .tempdir_in(&base)
        .expect("scratch dir")
}

/// Write `json` as the `--config` file and run `codemason --config <file> <args>`
/// from `root` with an isolated profile and environment.
fn codemason_with_config(root: &Path, json: &str, args: &[&str]) -> Output {
    let config_file = root.join("custom.json");
    std::fs::write(&config_file, json).expect("config file");
    for dir in ["home", "config"] {
        std::fs::create_dir_all(root.join(dir)).expect("profile dir");
    }
    crate::bare_cdmn::bare_cdmn(root)
        .arg("--config")
        .arg(&config_file)
        .args(args)
        .output()
        .expect("spawn codemason")
}

#[test]
fn test_cli_config_flag_automation_run_reads_config_file() {
    // A reload of the default config yields an enabled service without this
    // job, which refuses with "no enabled automation". Disabling the service in
    // the `--config` file must instead hit the service-disabled refusal, which
    // only the startup config can produce.
    let dir = scratch();
    let user_config = dir.path().join("config/codemason");
    std::fs::create_dir_all(&user_config).expect("user config dir");
    std::fs::write(
        user_config.join("codemason.json"),
        r#"{ "automation": { "automations": [] } }"#,
    )
    .expect("user config");
    let out = codemason_with_config(
        dir.path(),
        r#"{ "automation": { "enabled": false, "automations": [
            { "id": "in-file", "prompt": "p", "trigger": { "kind": "webhook" } }
        ] } }"#,
        &["automation", "run", "in-file"],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "a disabled service must not run");
    assert!(
        stderr.contains("the automation service is disabled"),
        "expected the --config service state to be consulted; stderr: {stderr}"
    );
}

#[test]
fn test_cli_config_flag_automation_run_without_a_block_is_refused_as_disabled() {
    let dir = scratch();
    let out = codemason_with_config(dir.path(), "{}", &["automation", "run", "nightly"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("the automation service is disabled"),
        "{stderr}"
    );
}

#[test]
fn test_cli_config_flag_automation_list_reads_config_file() {
    let dir = scratch();
    let out = codemason_with_config(
        dir.path(),
        r#"{ "automation": { "enabled": true, "automations": [
            { "id": "from-config-file", "prompt": "p", "trigger": { "kind": "webhook" } }
        ] } }"#,
        &["automation", "list"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "exit {:?}, stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("from-config-file"),
        "--config automation not applied; stdout: {stdout}"
    );
}

#[test]
fn test_cli_config_flag_automation_run_of_an_unknown_id_is_a_usage_error() {
    let dir = scratch();
    let out = codemason_with_config(
        dir.path(),
        r#"{ "automation": { "automations": [
            { "id": "in-file", "prompt": "p", "trigger": { "kind": "webhook" } }
        ] } }"#,
        &["automation", "run", "nosuch"],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("no enabled automation `nosuch`"),
        "{stderr}"
    );
}

#[test]
fn test_cli_config_flag_automation_run_reports_why_it_failed() {
    let dir = scratch();
    // The agent is pinned to a provider that is not usable.
    let user_config = dir.path().join("config/codemason");
    std::fs::create_dir_all(&user_config).expect("user config dir");
    std::fs::write(
        user_config.join("codemason.json"),
        r#"{ "agent": { "general": { "model": "ollama/none" } } }"#,
    )
    .expect("user config");
    let config = r#"{ "automation": { "automations": [
        { "id": "in-file", "prompt": "p", "trigger": { "kind": "webhook" } }
    ] } }"#;

    let out = codemason_with_config(dir.path(), config, &["automation", "run", "in-file"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    let reason = stderr
        .lines()
        .find_map(|line| line.split_once("of `in-file` ended as error: "))
        .map(|(_, reason)| reason.trim().to_string())
        .unwrap_or_else(|| panic!("the reason is printed; stderr: {stderr}"));
    assert_ne!(reason, "");
    assert!(out.stdout.is_empty(), "stdout is for the reply");

    let out = codemason_with_config(dir.path(), config, &["automation", "runs", "in-file"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0));
    let row = stdout
        .lines()
        .find(|line| line.contains("manual"))
        .unwrap_or_else(|| panic!("the run is listed: {stdout}"));
    assert!(row.contains("error"), "{row}");
    let first_word = reason.split_whitespace().next().expect("a word");
    assert!(row.contains(first_word), "the reason is shown: {row}");
}

/// The server runs the jobs of the app too, each in its own folder.
#[test]
fn serve_runs_an_app_job() {
    use std::time::{Duration, Instant};

    use codemason_agent::storage::Storage;
    use codemason_types::{AppJob, JobSource, RunTrigger};

    let dir = scratch();
    let root = dir.path();
    for folder in ["home", "config/codemason", "data", "project"] {
        std::fs::create_dir_all(root.join(folder)).expect("fixture folder");
    }
    // The config has no job, so nothing but the app's one is started.
    std::fs::write(root.join("custom.json"), "{}").expect("config file");
    let storage = Storage::open(&root.join("config/codemason/codemason.db")).expect("database");
    let project = root.join("project").display().to_string();
    let due = "2020-01-01T00:00:00Z".parse().expect("due time");
    let job = |id: &str, agent: &str, prompt: &str| {
        AppJob::new(
            id.to_string(),
            agent.to_string(),
            prompt.to_string(),
            project.clone(),
            "at 2020-01-01T00:00:00Z",
            due,
        )
        .expect("job")
    };
    // A research update needs the handler that the server registers.
    let update = job("update", "research", "/research update tides");
    for job in [job("report", "general", "write it"), update] {
        assert!(storage.insert_app_job(&job).expect("store the job"));
    }

    let server = crate::bare_cdmn::bare_cdmn(root)
        .args(["serve", "--addr", "127.0.0.1:0", "--config"])
        .arg(root.join("custom.json"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(root.join("stderr.txt")).expect("stderr file"))
        .spawn()
        .expect("spawn cdmn serve");
    let server = crate::test_serve_job_engine::Server(server);
    let runs = |id: &str| {
        let runs = storage.list_scheduled_runs(JobSource::App, id, 10);
        runs.expect("read the runs")
    };
    let ended = |id: &str| runs(id).first().is_some_and(|run| run.is_terminal());
    let deadline = Instant::now() + Duration::from_secs(60);
    while (!ended("update") || runs("report").is_empty()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(server);

    let stderr = std::fs::read_to_string(root.join("stderr.txt")).expect("stderr");
    for id in ["report", "update"] {
        let runs = runs(id);
        assert_eq!(runs.len(), 1, "{id}: {stderr}");
        assert_eq!(runs[0].trigger, RunTrigger::Schedule);
        assert_eq!(runs[0].directory, project);
    }
    let detail = runs("update")[0].detail.clone().unwrap_or_default();
    assert!(detail.contains("tides"), "{detail}");
}
