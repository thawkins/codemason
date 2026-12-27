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
use std::process::{Child, ExitStatus, Stdio};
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
    fn serve(&self, addr: &str) -> Server {
        let root = self.root.path();
        let child = crate::bare_cdmn::bare_cdmn(root)
            .args(["serve", "--addr", addr, "--config"])
            .arg(root.join("trusted.json"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(root.join("stderr.txt")).expect("stderr file"))
            .spawn()
            .expect("spawn cdmn serve");
        Server(child)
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

/// A running server, killed when the test is done with it or panics.
pub struct Server(pub Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Waits until `server` has ended by itself; kills it after [`PATIENCE`].
fn wait(mut server: Server) -> Option<ExitStatus> {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if let Some(status) = server.0.try_wait().expect("try_wait") {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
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
    let server = fixture.serve("127.0.0.1:0");
    let deadline = Instant::now() + PATIENCE;
    while fixture.job() != (1, true) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(server);
    assert_eq!(fixture.job(), (1, true), "stderr: {}", fixture.stderr());
    assert!(fixture.engine_ticked(), "the abandoned run must be closed");
}

/// The job's agent must not find a provider key or address of the person who
/// runs the tests. Only the names are read; a failure shows no value.
#[cfg(target_os = "linux")]
#[test]
fn the_server_inherits_no_other_variable() {
    let fixture = Fixture::new();
    let server = fixture.serve("127.0.0.1:0");
    let path = format!("/proc/{}/environ", server.0.id());
    let deadline = Instant::now() + PATIENCE;
    let mut names: Vec<String> = Vec::new();
    // The file is empty until the new program has been loaded.
    while names.is_empty() && Instant::now() < deadline {
        names = std::fs::read(&path)
            .expect("environ")
            .split(|byte| *byte == 0)
            .filter_map(|entry| entry.split(|byte| *byte == b'=').next())
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect();
    }
    assert!(names.iter().any(|name| name == "HOME"), "{names:?}");
    for name in &names {
        assert!(
            crate::bare_cdmn::ALLOWED.contains(&name.as_str()),
            "the server inherited `{name}`"
        );
    }
}
