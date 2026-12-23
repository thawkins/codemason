//! When `cdmn serve` starts the scheduled job engine: once it has its port.
//!
//! The engine ticks as soon as it starts, and a claimed due time is used up
//! even if the process ends before the agent has run. So a server that cannot
//! get its port must leave the due jobs alone.
//!
//! The built binary runs in a folder of its own under `target/temp`, with its
//! own config, data and home folders.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use codemason_agent::storage::{RunOwner, Storage};
use codemason_types::{JobSource, RunTrigger, ScheduledRun};

/// Longer than a start takes on a busy machine, and shorter than the limit of
/// the test runner.
const PATIENCE: Duration = Duration::from_secs(60);

/// How often the server is started on the taken port. The process ends soon
/// after the failed bind, which could be before a wrongly started engine has
/// left a trace. All starts share one database, and a trace of any of them
/// stays there.
const STARTS: usize = 10;

const SCHEDULE: &str = "at 2020-01-01T00:00:00Z";

/// The id of the run that [`Fixture::abandon_a_run`] records.
const ABANDONED: &str = "abandoned";

/// A profile with one job, `launch`, that is due once.
struct Fixture {
    root: tempfile::TempDir,
    storage: Storage,
}

impl Fixture {
    fn new() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/serve-job-engine");
        std::fs::create_dir_all(&parent).expect("scratch folder");
        let root = tempfile::tempdir_in(parent).expect("fixture folder");
        for dir in ["home", "config/codemason", "data"] {
            std::fs::create_dir_all(root.path().join(dir)).expect("fixture folder");
        }
        let config = serde_json::json!({ "automation": { "enabled": true, "automations": [{
            "id": "launch",
            "prompt": "p",
            "trigger": { "kind": "schedule", "schedule": SCHEDULE }
        }] } });
        std::fs::write(root.path().join("trusted.json"), config.to_string()).expect("config file");
        let storage =
            Storage::open(&root.path().join("config/codemason/codemason.db")).expect("database");
        let due = "2020-01-01T00:00:00Z".parse().expect("due time");
        storage
            .set_scheduled_timer("launch", "", SCHEDULE, due)
            .expect("a due one-shot");
        Self { root, storage }
    }

    /// Records a run whose process is gone. Closing it is the first thing an
    /// engine does, several steps before it claims a due job.
    fn abandon_a_run(&self) {
        let run = ScheduledRun::start(
            ABANDONED.to_string(),
            JobSource::Config,
            "other".to_string(),
            "/elsewhere".to_string(),
            RunTrigger::Schedule,
            "local".to_string(),
        );
        let long_ago = RunOwner {
            token: "a-process-that-is-gone",
            now_ms: 0,
            stale_before_ms: 0,
        };
        let recorded = self.storage.start_scheduled_run(&run, long_ago);
        assert!(recorded.expect("an abandoned run"));
    }

    /// Whether an engine has ticked since [`Self::abandon_a_run`].
    fn engine_ticked(&self) -> bool {
        let run = self.storage.get_scheduled_run(ABANDONED).expect("run");
        run.expect("the abandoned run").is_terminal()
    }

    /// Starts `cdmn serve --addr <addr>`; its stderr goes to a file.
    fn serve(&self, addr: &str) -> Child {
        let root = self.root.path();
        Command::new(env!("CARGO_BIN_EXE_cdmn"))
            .args(["serve", "--addr", addr, "--config"])
            .arg(root.join("trusted.json"))
            .current_dir(root)
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env_remove("CODEMASON_TOKEN")
            .env_remove("CODEMASON_CONFIG")
            .env_remove("CODEMASON_CONFIG_CONTENT")
            // Nothing listens there, so a job that starts reaches no model.
            .env("OLLAMA_HOST", "http://127.0.0.1:1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(root.join("stderr.txt")).expect("stderr file"))
            .spawn()
            .expect("spawn cdmn serve")
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(self.root.path().join("stderr.txt")).expect("stderr")
    }

    /// The number of recorded runs, and whether the timer is used up.
    fn job(&self) -> (usize, bool) {
        let runs = self
            .storage
            .list_scheduled_runs(JobSource::Config, "launch", 10)
            .expect("runs");
        let timer = self
            .storage
            .scheduled_timer("launch", "")
            .expect("timer")
            .expect("the seeded timer");
        (runs.len(), timer.done)
    }
}

/// Waits until `child` has ended by itself; kills it after [`PATIENCE`].
fn wait(mut child: Child) -> Option<ExitStatus> {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[test]
fn a_taken_port_uses_up_no_due_job() {
    let fixture = Fixture::new();
    fixture.abandon_a_run();
    let taken = TcpListener::bind("127.0.0.1:0").expect("a port");
    let addr = taken.local_addr().expect("address").to_string();
    for start in 1..=STARTS {
        let status = wait(fixture.serve(&addr)).expect("no server without its port");
        let stderr = fixture.stderr();
        assert_eq!(status.code(), Some(1), "start {start}: {stderr}");
        assert!(
            stderr.contains("Address already in use") || stderr.contains("os error 10048"),
            "start {start} must say that the port is taken: {stderr}"
        );
        let (runs, done) = fixture.job();
        assert_eq!(runs, 0, "start {start} claimed the job");
        assert!(!done, "start {start} used up the one-shot");
        assert!(!fixture.engine_ticked(), "start {start} ran the engine");
    }
}

#[test]
fn a_server_with_its_port_starts_a_due_job() {
    let fixture = Fixture::new();
    fixture.abandon_a_run();
    let mut child = fixture.serve("127.0.0.1:0");
    let deadline = Instant::now() + PATIENCE;
    while fixture.job() != (1, true) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(fixture.job(), (1, true), "stderr: {}", fixture.stderr());
    assert!(fixture.engine_ticked(), "the abandoned run must be closed");
}
