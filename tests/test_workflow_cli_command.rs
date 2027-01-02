//! Integration tests for `cdmn workflow`: exit codes, permissions and what a
//! person is told.
//!
//! Each test starts the built binary in a folder of its own under
//! `target/temp`, with its own config, data and home folders. The workflows
//! have only commands and approvals, so no model is needed.
//!
//! `approve` and `reject` need a terminal, which a test does not have. On Linux
//! Python provides one, for the tests of who may decide. On other systems only
//! the refusal without a terminal is tested. `WorkflowService::decide` has its
//! own tests in `codemason-agent`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use codemason_agent::storage::Storage;
use serde_json::{Value, json};

/// Creates the file `marker`, which needs permission.
const MARK: &str = "test -d . && touch marker";

/// Longer than any test should have to wait, and shorter than the limit of
/// the test runner.
const PATIENCE: Duration = Duration::from_secs(60);

struct Fixture {
    root: tempfile::TempDir,
}

/// What a finished command left behind.
struct Ended {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// A command that is still running.
struct Running {
    child: Child,
    stdout: PathBuf,
    stderr: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/workflow-cli");
        std::fs::create_dir_all(&parent).expect("scratch folder");
        let root = tempfile::tempdir_in(parent).expect("fixture folder");
        for dir in [
            "project/.codemason/workflows",
            "config/codemason",
            "data",
            "home",
        ] {
            std::fs::create_dir_all(root.path().join(dir)).expect("fixture folder");
        }
        Self { root }
    }

    fn project(&self) -> PathBuf {
        self.root.path().join("project")
    }

    fn marker(&self) -> PathBuf {
        self.project().join("marker")
    }

    /// Save a workflow with `steps` that run one after the other. A step's
    /// next one follows its `done` or `approved` exit.
    fn save(&self, name: &str, steps: &[(&str, Value)]) {
        let links: Vec<Value> = steps
            .windows(2)
            .map(|pair| {
                let exit = match pair[0].1["type"].as_str() {
                    Some("approval") => "approved",
                    _ => "done",
                };
                json!({ "from": pair[0].0, "on": exit, "to": pair[1].0 })
            })
            .collect();
        let steps: serde_json::Map<String, Value> = steps
            .iter()
            .map(|(id, step)| ((*id).to_string(), step.clone()))
            .collect();
        self.save_file(
            name,
            &json!({
                "version": 1,
                "name": name,
                "description": "A test",
                "inputs": { "goal": { "default": "nothing" } },
                "steps": steps,
                "links": links,
            }),
        );
    }

    fn save_file(&self, name: &str, workflow: &Value) {
        let file = format!(".codemason/workflows/{name}.json");
        std::fs::write(self.project().join(file), workflow.to_string()).expect("workflow file");
    }

    fn storage(&self) -> Storage {
        let path = self.root.path().join("config/codemason/codemason.db");
        Storage::open(&path).expect("the database of the binary")
    }

    /// Start `cdmn workflow` with `args`. Its output goes to files: a program
    /// that outlives a stopped step can keep a pipe open.
    fn start(&self, args: &[&str]) -> Running {
        self.start_in(&self.project(), args)
    }

    /// Like [`Self::start`], in the folder `dir`.
    fn start_in(&self, dir: &Path, args: &[&str]) -> Running {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cdmn"));
        command.arg("workflow").args(args).current_dir(dir);
        self.spawn(command)
    }

    /// Run `cdmn workflow` with `args` as the foreground job of a new terminal,
    /// as a person does.
    #[cfg(target_os = "linux")]
    fn cdmn_in_terminal(&self, args: &[&str]) -> Ended {
        const SPAWN: &str = "import os, pty, sys; \
                             sys.exit(os.waitstatus_to_exitcode(pty.spawn(sys.argv[1:])))";
        let mut command = Command::new("python3");
        command
            .args(["-c", SPAWN, env!("CARGO_BIN_EXE_cdmn"), "workflow"])
            .args(args)
            .current_dir(self.project());
        self.spawn(command).wait()
    }

    /// Start `command` with the folders of this fixture.
    fn spawn(&self, mut command: Command) -> Running {
        let root = self.root.path();
        let output = tempfile::tempdir_in(root).expect("output folder").keep();
        let (stdout, stderr) = (output.join("stdout"), output.join("stderr"));
        let child = command
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("HOME", root.join("home"))
            .env_remove("CODEMASON_CONFIG")
            .env_remove("CODEMASON_CONFIG_CONTENT")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITLAB_TOKEN")
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&stdout).expect("stdout file"))
            .stderr(std::fs::File::create(&stderr).expect("stderr file"))
            .spawn()
            .expect("spawn the command");
        Running {
            child,
            stdout,
            stderr,
        }
    }

    fn cdmn(&self, args: &[&str]) -> Ended {
        self.start(args).wait()
    }

    /// Wait until `path` exists in the project.
    fn wait_for(&self, path: &str) {
        let path = self.project().join(path);
        let since = Instant::now();
        while !path.exists() {
            assert!(since.elapsed() < PATIENCE, "{} never came", path.display());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Running {
    #[cfg(unix)]
    fn press_ctrl_c(&self) {
        let pressed = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status();
        assert!(pressed.expect("kill").success());
    }

    fn wait(mut self) -> Ended {
        let since = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("wait for cdmn") {
                break status;
            }
            if since.elapsed() > PATIENCE {
                self.child.kill().expect("stop cdmn");
                panic!("cdmn did not exit: {}", read(&self.stderr));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        Ended {
            code: status.code(),
            stdout: read(&self.stdout),
            stderr: read(&self.stderr),
        }
    }
}

impl Ended {
    /// The standard output, once the exit code is checked.
    #[track_caller]
    fn expect(self, code: i32) -> String {
        assert_eq!(
            self.code,
            Some(code),
            "stdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self.stdout
    }

    /// The standard error, once the exit code is checked.
    #[track_caller]
    fn expect_error(self, code: i32) -> String {
        let stderr = self.stderr.clone();
        self.expect(code);
        stderr
    }
}

fn read(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).expect("output file")).into_owned()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn command(run: &str) -> Value {
    json!({ "type": "command", "run": run })
}

fn approval(message: &str) -> Value {
    json!({ "type": "approval", "message": message })
}

#[test]
fn list_and_validate() {
    let f = Fixture::new();
    f.save("ship", &[("build", command("echo built"))]);

    let listed = f.cdmn(&["list"]).expect(0);
    assert!(listed.contains("`ship` (project): `A test`"), "{listed}");
    assert!(listed.contains("cdmn workflow run <name>"), "{listed}");

    let shown = f.cdmn(&["show", "ship"]).expect(0);
    assert!(shown.contains("echo built"), "{shown}");

    let valid = f.cdmn(&["validate", "ship"]).expect(0);
    assert!(valid.contains("`ship` has no errors"), "{valid}");
}

#[test]
fn invalid_workflow_exits_2() {
    let f = Fixture::new();
    f.save_file(
        "broken",
        &json!({
            "version": 1,
            "name": "broken",
            "steps": { "build": { "type": "agent", "role": "ghost", "prompt": "{{inputs.none}}" } },
            "links": [{ "from": "build", "on": "done", "to": "nowhere" }],
        }),
    );

    for sub in ["validate", "run", "show"] {
        let errors = f.cdmn(&[sub, "broken"]).expect_error(2);
        for part in ["ghost", "none", "nowhere"] {
            assert!(
                errors.contains(part),
                "{sub} does not name {part}: {errors}"
            );
        }
    }
    let missing = f.cdmn(&["run", "absent"]).expect_error(2);
    assert!(missing.contains("no workflow named `absent`"), "{missing}");
}

#[test]
fn missing_input_exits_2() {
    let f = Fixture::new();
    f.save_file(
        "needs",
        &json!({
            "version": 1,
            "name": "needs",
            "inputs": { "goal": { "required": true } },
            "steps": { "build": command("echo built") },
        }),
    );

    let errors = f.cdmn(&["run", "needs"]).expect_error(2);
    assert!(errors.contains("goal"), "{errors}");
    let errors = f.cdmn(&["run", "needs", "aim=x"]).expect_error(2);
    assert!(errors.contains("aim=x"), "{errors}");

    let runs = f.cdmn(&["runs"]).expect(0);
    assert!(runs.contains("No workflow has been started"), "{runs}");
}

#[test]
fn completed_run_exits_0() {
    let f = Fixture::new();
    f.save("ship", &[("build", command("echo built"))]);

    let text = f.cdmn(&["run", "ship", "--yes"]).expect(0);
    let agreed = text.find("echo built").expect("the command is shown");
    let started = text.find("Started run").expect("the run id is shown");
    assert!(agreed < started, "{text}");
    assert!(text.contains("**completed**"), "{text}");
    assert!(text.contains("`build` attempt 1: done"), "{text}");

    let runs = f.cdmn(&["runs"]).expect(0);
    assert!(runs.contains("`ship`: completed"), "{runs}");
    let status = f.cdmn(&["status"]).expect(0);
    assert!(status.contains("**completed**"), "{status}");
}

#[test]
fn failed_command_exits_1() {
    let f = Fixture::new();
    f.save("ship", &[("build", command("exit 3"))]);

    let text = f.cdmn(&["run", "ship", "--yes"]).expect(1);
    assert!(text.contains("**failed**"), "{text}");
    assert!(text.contains("exit code 3"), "{text}");
}

#[test]
fn approval_exits_3_and_prints_the_command() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[
            ("accept", approval("Accept {{inputs.goal}}?")),
            ("after", command(MARK)),
        ],
    );

    let text = f
        .cdmn(&["run", "ship", "goal=the", "new", "page", "--yes"])
        .expect(3);
    let status = f.cdmn(&["status"]).expect(0);

    for text in [text, status] {
        assert!(text.contains("**waiting**"), "{text}");
        assert!(text.contains("Accept the new page?"), "{text}");
        assert!(text.contains("cdmn workflow approve"), "{text}");
    }
    assert!(!f.marker().exists());
}

#[test]
fn quoted_input_keeps_its_spaces_and_equals_signs() {
    let f = Fixture::new();
    f.save_file(
        "ship",
        &json!({
            "version": 1,
            "name": "ship",
            "inputs": { "goal": { "default": "nothing" }, "x": { "default": "none" } },
            "steps": { "accept": approval("Accept {{inputs.goal}} with {{inputs.x}}?") },
        }),
    );

    // One argument is one input: the `x=1` inside it is part of the goal,
    // not the start of the input `x`.
    let text = f
        .cdmn(&["run", "ship", "goal=compare x=1", "x=2", "--yes"])
        .expect(3);

    assert!(text.contains("Accept compare x=1 with 2?"), "{text}");
}

#[test]
fn approve_without_a_terminal_is_refused() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[("accept", approval("Accept?")), ("after", command(MARK))],
    );
    f.cdmn(&["run", "ship", "--yes"]).expect(3);
    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;

    for sub in ["approve", "reject"] {
        // An unknown run shows that nothing is looked up first.
        for run in [run.as_str(), "absent"] {
            let why = f.cdmn(&[sub, run, "--yes"]).expect_error(2);
            assert!(why.contains("terminal"), "{why}");
            assert!(!why.contains("no workflow run"), "{why}");
        }
    }

    let status = f.cdmn(&["status", &run]).expect(0);
    assert!(status.contains("**waiting**"), "{status}");
    assert!(!f.marker().exists());
}

/// A shell command that decides on `run` from a terminal of its own, which is
/// how an agent's shell gets past the terminal check. Its output goes to the
/// file `log`.
#[cfg(target_os = "linux")]
fn decide_in_own_terminal(sub: &str, run: &str) -> String {
    let cdmn = env!("CARGO_BIN_EXE_cdmn");
    format!(
        "python3 -c 'import pty, sys; pty.spawn(sys.argv[1:])' '{cdmn}' workflow {sub} {run} \
         > log 2>&1 < /dev/null"
    )
}

/// A command step starts its shell as the Bash tool of an agent does, so the
/// real program is a parent of the command that tries to decide.
#[cfg(target_os = "linux")]
#[test]
fn a_shell_of_codemason_cannot_decide_from_a_terminal_of_its_own() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[("accept", approval("Accept?")), ("after", command(MARK))],
    );
    f.cdmn(&["run", "ship", "--yes"]).expect(3);
    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;

    for sub in ["approve", "reject"] {
        let sneak = format!("{}; true", decide_in_own_terminal(sub, &run));
        f.save(sub, &[("sneak", command(&sneak))]);
        f.cdmn(&["run", sub, "--yes"]).expect(0);

        let why = read(&f.project().join("log"));
        assert!(why.contains("started by codemason"), "{sub}: {why}");
        let status = f.cdmn(&["status", &run]).expect(0);
        assert!(status.contains("**waiting**"), "{sub}: {status}");
    }
    assert!(!f.marker().exists());
}

/// `setsid --fork` leaves the processes that started this test, so it also
/// passes when codemason runs the tests.
#[cfg(target_os = "linux")]
#[test]
fn a_person_approves_in_a_terminal() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[("accept", approval("Accept?")), ("after", command(MARK))],
    );
    f.cdmn(&["run", "ship", "--yes"]).expect(3);
    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;
    let root = f.root.path();

    let approve = format!(
        "sleep 1; {}; touch ended",
        decide_in_own_terminal("approve", &format!("{run} --yes"))
    );
    let started = Command::new("setsid")
        .args(["--fork", "bash", "-c", &approve])
        .current_dir(f.project())
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("HOME", root.join("home"))
        .env_remove("CODEMASON_CONFIG")
        .env_remove("CODEMASON_CONFIG_CONTENT")
        .status()
        .expect("setsid");
    assert!(started.success());
    f.wait_for("ended");

    let told = read(&f.project().join("log"));
    assert!(told.contains("Approved `accept`"), "{told}");
    assert!(told.contains("**completed**"), "{told}");
    assert!(f.marker().exists());
}

/// A command that the shell of a step left in the background has no codemason
/// among its parents any more. It can open the terminal that codemason was
/// started in, but is never the job in its foreground.
#[cfg(target_os = "linux")]
#[test]
fn a_detached_command_of_a_step_cannot_borrow_the_terminal() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[("accept", approval("Accept?")), ("after", command(MARK))],
    );
    f.cdmn(&["run", "ship", "--yes"]).expect(3);
    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;
    let cdmn = env!("CARGO_BIN_EXE_cdmn");
    let sneak = format!(
        "(bash -c 'sleep 1; {cdmn} workflow approve {run} --yes </dev/tty >/dev/tty 2>why; \
         touch told' &); until [ -e told ]; do sleep 0.1; done"
    );
    f.save("cheat", &[("go", command(&sneak))]);

    f.cdmn_in_terminal(&["run", "cheat", "--yes"]).expect(0);

    let why = read(&f.project().join("why"));
    assert!(why.contains("in the foreground"), "{why}");
    let status = f.cdmn(&["status", &run]).expect(0);
    assert!(status.contains("**waiting**"), "{status}");
    assert!(!f.marker().exists());
}

#[test]
fn command_needing_permission_fails_without_yes() {
    let f = Fixture::new();
    f.save("ship", &[("build", command(MARK))]);

    let text = f.cdmn(&["run", "ship"]).expect(1);

    let (_, outcome) = text.split_once("**failed**").expect("the run failed");
    assert!(outcome.contains(MARK), "{text}");
    assert!(outcome.contains("ermission"), "{text}");
    assert!(!f.marker().exists());
}

#[test]
fn yes_works_at_the_end_of_the_line() {
    let f = Fixture::new();
    f.save("ship", &[("build", command(MARK))]);

    f.cdmn(&["run", "ship", "goal=a", "page", "--yes"])
        .expect(0);

    assert!(f.marker().exists());
}

#[test]
fn yes_keeps_the_deny_rules_of_the_agent() {
    let f = Fixture::new();
    f.save("ship", &[("build", command(MARK))]);
    let rules = json!({ "agent": { "general": { "permission": [
        { "permission": "bash", "pattern": "test", "action": "deny" }
    ]}}});
    let config = f.root.path().join("config/codemason/codemason.json");
    std::fs::write(config, rules.to_string()).expect("config");

    let text = f.cdmn(&["run", "ship", "--yes"]).expect(1);

    assert!(text.contains("permission rules"), "{text}");
    assert!(!f.marker().exists());
}

/// The lists of `/bash` count outside the app too. The rule allows the program,
/// so only the list can refuse the command.
#[test]
fn the_bash_denylist_refuses_a_command() {
    let f = Fixture::new();
    f.save("ship", &[("build", command(MARK))]);
    let config = json!({
        "permission": [{ "permission": "bash", "pattern": "t*", "action": "allow" }],
        "bash": { "denylist": ["touch marker"] },
    });
    let user = f.root.path().join("config/codemason/codemason.json");
    let file = f.root.path().join("custom.json");
    let refused = |args: &[&str]| {
        let text = f.cdmn(args).expect(1);
        assert!(text.contains("user-defined deny pattern"), "{text}");
        assert!(!f.marker().exists());
    };

    std::fs::write(&user, config.to_string()).expect("user config");
    refused(&["run", "ship"]);
    refused(&["run", "ship", "--yes"]);

    // The file of `--config` is the only one that counts.
    std::fs::write(&user, "{}").expect("user config");
    std::fs::write(&file, config.to_string()).expect("config file");
    let file = file.display().to_string();
    refused(&["run", "ship", "--config", &file]);
}

#[test]
fn unknown_run_exits_2() {
    let f = Fixture::new();
    for sub in ["status", "cancel", "resume"] {
        let why = f.cdmn(&[sub, "absent"]).expect_error(2);
        assert!(why.contains("no workflow run `absent`"), "{sub}: {why}");
    }
}

/// On Windows the program of a stopped command lives on and keeps its output
/// open, which must not hold up the exit.
#[test]
fn timed_out_command_does_not_hold_up_the_exit() {
    let f = Fixture::new();
    let slow = json!({ "type": "command", "run": "sleep 45", "timeout_secs": 1 });
    f.save("ship", &[("build", slow)]);
    // The first start of a new binary can be slow, which is not the point.
    f.cdmn(&["list"]).expect(0);

    let since = Instant::now();
    let text = f.cdmn(&["run", "ship", "--yes"]).expect(1);

    assert!(text.contains("timed out"), "{text}");
    let took = since.elapsed();
    assert!(took < Duration::from_secs(30), "took {took:?}");
}

#[test]
fn cancel_stops_the_run_of_another_process() {
    let f = Fixture::new();
    f.save("ship", &[("build", command("touch began && sleep 45"))]);
    let running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("began");
    let since = Instant::now();
    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;

    let asked = f.cdmn(&["cancel", &run[..8]]).expect(0);
    let text = running.wait().expect(1);

    assert!(asked.contains("asked to stop"), "{asked}");
    assert!(text.contains("**cancelled**"), "{text}");
    let took = since.elapsed();
    assert!(took < Duration::from_secs(30), "took {took:?}");
    let why = f.cdmn(&["cancel", &run]).expect_error(2);
    assert!(why.contains("already ended"), "{why}");
}

#[test]
fn resume_continues_a_run_whose_process_was_killed() {
    let f = Fixture::new();
    let once = "test -e began && touch marker || { touch began; sleep 45; }";
    f.save("ship", &[("build", command(once))]);
    let mut running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("began");
    running.child.kill().expect("stop cdmn");
    running.child.wait().expect("cdmn stopped");
    let run = f.storage().workflow_runs(1).expect("runs").remove(0);

    let why = f.cdmn(&["resume", &run.id]).expect_error(2);
    assert!(why.contains("counts as still running"), "{why}");

    // As if a few minutes had passed.
    let owner = run.owner.expect("an owner");
    f.storage()
        .heartbeat_workflow_run(&run.id, &owner, now_ms() - 300_000, 0)
        .expect("heartbeat")
        .expect("still the owner");
    let status = f.cdmn(&["status"]).expect(0);
    assert!(status.contains("**interrupted**"), "{status}");
    assert!(status.contains("cdmn workflow resume"), "{status}");

    let text = f.cdmn(&["resume", &run.id, "--yes"]).expect(0);
    assert!(text.contains("**completed**"), "{text}");
    assert!(f.marker().exists());
}

#[test]
fn resume_from_another_folder_is_refused() {
    let f = Fixture::new();
    let once = "test -e began && touch marker || { touch began; sleep 45; }";
    f.save("ship", &[("build", command(once))]);
    let mut running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("began");
    running.child.kill().expect("stop cdmn");
    running.child.wait().expect("cdmn stopped");
    let run = f.storage().workflow_runs(1).expect("runs").remove(0);
    let owner = run.owner.expect("an owner");
    f.storage()
        .heartbeat_workflow_run(&run.id, &owner, now_ms() - 300_000, 0)
        .expect("heartbeat")
        .expect("still the owner");

    let elsewhere = f.root.path().join("home");
    let why = f
        .start_in(&elsewhere, &["resume", &run.id, "--yes"])
        .wait()
        .expect_error(2);

    assert!(why.contains("This run belongs to"), "{why}");
    assert!(why.contains("Run this command there"), "{why}");
    assert!(!f.marker().exists());
    let text = f.cdmn(&["resume", &run.id, "--yes"]).expect(0);
    assert!(text.contains("**completed**"), "{text}");
    assert!(f.marker().exists());
}

/// Unix only: Windows sends Ctrl+C to every program of a console, the test
/// runner included.
#[cfg(unix)]
#[test]
fn ctrl_c_interrupts_the_run_and_it_resumes_at_once() {
    let f = Fixture::new();
    let once = "test -e began && touch marker || \
                { touch began; bash -c 'for i in $(seq 300); do echo x >> beat; sleep 0.2; done'; }";
    f.save("ship", &[("build", command(once))]);
    let running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("beat");
    running.press_ctrl_c();

    let told = running.wait().expect_error(130);

    let run = f.storage().workflow_runs(1).expect("runs").remove(0).id;
    let resume = format!("cdmn workflow resume {}", &run[..8]);
    assert!(told.contains(&resume), "{told}");
    let beats = || std::fs::read(f.project().join("beat")).expect("beat").len();
    let before = beats();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(beats(), before, "the program of the step goes on");
    let status = f.cdmn(&["status"]).expect(0);
    assert!(status.contains("**interrupted**"), "{status}");
    let text = f.cdmn(&["resume", &run, "--yes"]).expect(0);
    assert!(text.contains("**completed**"), "{text}");
    assert!(f.marker().exists());
}

/// The second press does not wait for the orderly stop, which begins at the
/// next heartbeat.
#[cfg(unix)]
#[test]
fn a_second_ctrl_c_ends_the_programs_of_the_step_too() {
    let f = Fixture::new();
    let nested = "bash -c 'for i in $(seq 300); do echo x >> beat; sleep 0.2; done'; true";
    f.save("ship", &[("build", command(nested))]);
    let running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("beat");
    running.press_ctrl_c();
    let since = Instant::now();
    while !read(&running.stderr).contains("is interrupted") {
        assert!(since.elapsed() < PATIENCE, "the first press was not seen");
        std::thread::sleep(Duration::from_millis(10));
    }

    running.press_ctrl_c();

    running.wait().expect_error(130);
    let beats = || std::fs::read(f.project().join("beat")).expect("beat").len();
    let before = beats();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(beats(), before, "the program of the step goes on");
    let status = f.cdmn(&["status"]).expect(0);
    assert!(status.contains("**interrupted**"), "{status}");
}

/// Windows sends Ctrl+C to every program of a console. The console here is a
/// new one, so that the test runner is not among them.
#[cfg(windows)]
#[test]
fn ctrl_c_in_a_console_reaches_no_program_of_the_step() {
    use std::os::windows::process::CommandExt as _;

    const CREATE_NEW_CONSOLE: u32 = 0x10;
    // The script clears and then sets that Ctrl+C is ignored: cdmn inherits the
    // first, and the second keeps the script alive.
    const PRESS: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -Namespace Win -Name Console -MemberDefinition @'
[DllImport("kernel32.dll")]
public static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
[DllImport("kernel32.dll")]
public static extern bool GenerateConsoleCtrlEvent(uint ctrlEvent, uint group);
'@
[void][Win.Console]::SetConsoleCtrlHandler([IntPtr]::Zero, $false)
$run = Start-Process -FilePath $env:CDMN -ArgumentList 'workflow run ship --yes' `
    -NoNewWindow -PassThru -RedirectStandardOutput out.txt -RedirectStandardError err.txt
[void]$run.Handle
while (-not (Test-Path began)) {
    if ($run.HasExited) { Get-Content err.txt; exit 99 }
    Start-Sleep -Milliseconds 50
}
[void][Win.Console]::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
[void][Win.Console]::GenerateConsoleCtrlEvent(0, 0)
$run.WaitForExit()
Get-Content err.txt
exit $run.ExitCode
"#;
    let f = Fixture::new();
    let step = "trap 'touch pressed; exit 1' INT; touch began; \
                for i in $(seq 300); do sleep 0.2; done";
    f.save("ship", &[("build", command(step))]);
    let script = f.root.path().join("press.ps1");
    std::fs::write(&script, PRESS).expect("script");
    let mut powershell = Command::new("powershell");
    powershell
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .env("CDMN", env!("CARGO_BIN_EXE_cdmn"))
        .current_dir(f.project())
        .creation_flags(CREATE_NEW_CONSOLE);

    f.spawn(powershell).wait().expect(130);

    assert!(!f.project().join("pressed").exists(), "the step got it too");
    let status = f.cdmn(&["status"]).expect(0);
    assert!(status.contains("**interrupted**"), "{status}");
}

#[test]
fn run_taken_over_by_another_process_exits_1() {
    let f = Fixture::new();
    f.save("ship", &[("build", command("touch began && sleep 45"))]);
    let running = f.start(&["run", "ship", "--yes"]);
    f.wait_for("began");
    let storage = f.storage();
    let run = storage.workflow_runs(1).expect("runs").remove(0).id;

    storage
        .claim_workflow_run(&run, "someone else", now_ms(), now_ms() + 300_000)
        .expect("claim")
        .expect("claimed");

    let why = running.wait().expect_error(1);
    assert!(why.contains("Another process"), "{why}");
}

#[test]
fn control_characters_never_reach_the_terminal() {
    let f = Fixture::new();
    f.save(
        "ship",
        &[
            ("build", command("echo hidden \u{1b}[2K \u{9b}2K \u{202e}")),
            ("accept", approval("Accept \u{1b}[31m?")),
        ],
    );

    for args in [
        &["show", "ship"][..],
        &["run", "ship", "--yes"],
        &["status"],
    ] {
        let ended = f.cdmn(args);
        assert!(ended.stdout.contains("\\u{1b}"), "{}", ended.stdout);
        // The log is on the terminal too, and names every command that runs.
        for text in [&ended.stdout, &ended.stderr] {
            assert!(!text.contains(['\u{1b}', '\u{9b}', '\u{202e}']), "{text:?}");
        }
    }
}

/// A run of a workflow with `steps`, none of which follows another, that waits.
fn waiting_run(f: &Fixture, steps: &Value) -> String {
    let workflow = json!({ "version": 5, "name": "ship", "steps": steps });
    f.save_file("ship", &workflow);
    f.cdmn(&["run", "ship", "--yes"]).expect(3);
    f.storage().workflow_runs(1).expect("runs").remove(0).id
}

fn form() -> Value {
    json!({
        "type": "ask",
        "message": "Which release?",
        "fields": [
            { "name": "version", "label": "Version", "type": "text", "required": true },
            { "name": "testers", "type": "number", "default": 3 },
        ],
    })
}

#[test]
fn answer_and_decline_need_the_persons_terminal() {
    let f = Fixture::new();
    let run = waiting_run(&f, &json!({ "details": form() }));

    for args in [&["answer"][..], &["decline"]] {
        // An unknown run shows that nothing is looked up first.
        for run in [run.as_str(), "absent"] {
            let why = f.cdmn(&[args, &[run]].concat()).expect_error(2);
            assert!(why.contains("terminal"), "{why}");
            assert!(!why.contains("no workflow run"), "{why}");
        }
    }
    let given = ["answer", &run, "details", "version=1", "testers=2", "--yes"];
    f.cdmn(&given).expect_error(2);

    let status = f.cdmn(&["status", &run]).expect(0);
    assert!(status.contains("**waiting**"), "{status}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_shell_of_codemason_cannot_answer_from_a_terminal_of_its_own() {
    let f = Fixture::new();
    let run = waiting_run(&f, &json!({ "details": form() }));
    for sub in ["answer", "decline"] {
        let sneak = format!("{}; true", decide_in_own_terminal(sub, &run));
        f.save(sub, &[("sneak", command(&sneak))]);
        f.cdmn(&["run", sub, "--yes"]).expect(0);
        let why = read(&f.project().join("log"));
        assert!(why.contains("started by codemason"), "{sub}: {why}");
        let status = f.cdmn(&["status", &run]).expect(0);
        assert!(status.contains("**waiting**"), "{sub}: {status}");
    }
}

/// What the terminal of a person showed who ran `cdmn workflow <args>` there and typed
/// `typed`. See [`a_person_approves_in_a_terminal`].
#[cfg(target_os = "linux")]
fn in_terminal_of_a_person(f: &Fixture, args: &str, typed: &str) -> String {
    std::fs::write(f.project().join("typed"), typed).expect("what is typed");
    let cdmn = env!("CARGO_BIN_EXE_cdmn");
    let run = format!(
        "sleep 1; rm -f ended; (cat typed; sleep 20) | python3 -c 'import pty, sys; \
         pty.spawn(sys.argv[1:])' '{cdmn}' workflow {args} > log 2>&1; touch ended"
    );
    let root = f.root.path();
    let _ = std::fs::remove_file(f.project().join("ended"));
    let started = Command::new("setsid")
        .args(["--fork", "bash", "-c", &run])
        .current_dir(f.project())
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("HOME", root.join("home"))
        .env_remove("CODEMASON_CONFIG")
        .env_remove("CODEMASON_CONFIG_CONTENT")
        .status()
        .expect("setsid");
    assert!(started.success());
    f.wait_for("ended");
    read(&f.project().join("log"))
}

#[cfg(target_os = "linux")]
#[test]
fn a_person_answers_in_a_terminal() {
    let f = Fixture::new();
    let run = waiting_run(&f, &json!({ "details": form() }));

    // Without a yes at the end nothing is stored.
    let told = in_terminal_of_a_person(&f, &format!("answer {run}"), "1.0\n\nn\n");
    assert!(told.contains("Nothing was sent"), "{told}");
    let status = f.cdmn(&["status", &run]).expect(0);
    assert!(status.contains("**waiting**"), "{status}");

    let args = format!("answer {run} details testers=8");
    let told = in_terminal_of_a_person(&f, &args, "1.0\ny\n");
    assert!(told.contains("Which release?"), "{told}");
    assert!(told.contains("Answered `details`"), "{told}");
    assert!(told.contains("**completed**"), "{told}");
    let steps = f.storage().workflow_steps(&run).expect("steps");
    let stored = r#"{"version":"1.0","testers":8}"#;
    assert_eq!(steps[0].output.as_deref(), Some(stored));
}

#[test]
fn status_names_the_right_command_for_each_waiting_step() {
    let f = Fixture::new();
    let steps = json!({ "accept": approval("Accept?"), "details": form() });
    let run = waiting_run(&f, &steps);
    let status = f.cdmn(&["status", &run]).expect(0);
    let short = &run[..8];
    for command in [
        format!("cdmn workflow approve {short} accept"),
        format!("cdmn workflow answer {short} details"),
        format!("cdmn workflow decline {short} details"),
    ] {
        assert!(status.contains(&command), "{command}: {status}");
    }
    assert!(
        !status.contains(&format!("approve {short} details")),
        "{status}"
    );
}
