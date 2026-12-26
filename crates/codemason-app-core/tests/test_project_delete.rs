//! `Delete project` in the sidebar's project menu and the scheduled runs of the
//! project: which go, which stay, and what refuses the deletion.
//!
//! The menu is opened and answered with keys, as a person does. How the dialog
//! looks is tested in `codemason-gui`.

use std::path::Path;
use std::sync::Arc;

use chrono::{TimeDelta, Utc};
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_agent::scheduled::{ConfigSource, JobEngine};
use codemason_app_core::app::{App, SessionToDelete};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_config::AutomationConfig;
use codemason_storage::{RunOwner, SessionCheckout, SessionKind};
use codemason_types::{AppJob, JobSource, RunTrigger, ScheduledRun};

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;

/// Two projects, `gone` and `kept`, each a checkout of its own.
struct Rig {
    app: App,
    gone: String,
    folders: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let mut app = support::make_app();
        app.sidebar.visible = true;
        let folders = crate::test_temp_dir().expect("tempdir");
        let [gone, _] = ["gone", "kept"].map(|name| {
            let folder = checkout(folders.path(), name);
            app.storage.ensure_project(&folder).expect("project").id
        });
        Self { app, gone, folders }
    }

    /// The checkout `name`, made if it is missing.
    fn folder(&self, name: &str) -> String {
        checkout(self.folders.path(), name)
    }

    /// Adds a job in `folder`; `edit` changes it before it is stored.
    fn job(&self, id: &str, folder: &str, edit: impl FnOnce(&mut AppJob)) {
        let (id, agent) = (id.to_string(), "general".to_string());
        let prompt = "check the tides".to_string();
        let mut job = AppJob::new(id, agent, prompt, folder.into(), "every 1h", Utc::now())
            .expect("schedule");
        edit(&mut job);
        assert!(self.app.storage.insert_app_job(&job).expect("insert"));
    }

    /// Stores a session of `gone` that works in `worktree`.
    fn session(&self, id: &str, worktree: Option<String>) {
        let checkout = SessionCheckout {
            worktree,
            ..SessionCheckout::default()
        };
        let folder = self.folder("gone");
        let made = self
            .app
            .storage
            .create_session_in_project(id, &self.gone, &folder, &checkout);
        made.expect("session");
    }

    /// Records a run of job `id` by another process, last heard of at `now_ms`.
    fn run(&self, id: &str, now_ms: i64) {
        let run = ScheduledRun::start(
            format!("run-{id}"),
            JobSource::App,
            id.to_string(),
            self.folder("gone"),
            RunTrigger::Schedule,
            "local".to_string(),
        );
        let owner = RunOwner {
            token: "cdmn serve",
            now_ms,
            stale_before_ms: 0,
        };
        let recorded = self.app.storage.start_scheduled_run(&run, owner);
        assert!(recorded.expect("record"));
    }

    fn jobs(&self) -> Vec<String> {
        let jobs = self.app.storage.list_app_jobs().expect("jobs");
        let mut ids: Vec<String> = jobs.into_iter().map(|job| job.id).collect();
        ids.sort();
        ids
    }

    fn has_session(&self, id: &str) -> bool {
        self.app.storage.get_session(id).expect("read").is_some()
    }

    fn is_listed(&self, id: &str) -> bool {
        let projects = self.app.storage.list_projects().expect("projects");
        projects.iter().any(|project| project.id == id)
    }

    async fn press(&mut self, code: KeyCode) {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        self.app.handle_key_event(key).await;
    }

    /// Picks `Delete project` in the menu of `gone`.
    async fn ask(&mut self) {
        self.app.sidebar.dirty = true;
        refresh_if_dirty(&mut self.app);
        let heading = build_rows(&self.app)
            .iter()
            .position(|row| matches!(row, SidebarRow::Header { key, .. } if *key == self.gone));
        self.app.sidebar.cursor = heading.expect("the heading");
        self.app.sidebar.focused = true;
        self.press(KeyCode::Char('m')).await;
        self.press(KeyCode::Char('d')).await;
    }

    /// Answers the open question with Delete.
    async fn agree(&mut self) {
        self.press(KeyCode::Left).await;
        self.press(KeyCode::Enter).await;
    }

    /// The title and text of the open question.
    fn question(&self) -> (String, String) {
        let pending = self.app.row_action_confirm.as_ref();
        let action = &pending.expect(&self.app.status).action;
        (action.title().trim().to_string(), action.body())
    }
}

/// A folder `name` in `parent` that is the root of a checkout, as stored.
fn checkout(parent: &Path, name: &str) -> String {
    let folder = parent.join(name);
    std::fs::create_dir_all(folder.join(".git")).expect("checkout");
    let folder = folder.canonicalize().expect("canonical");
    folder.display().to_string()
}

#[tokio::test]
async fn the_jobs_of_the_project_go_and_the_others_stay() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.job("enabled", &gone, |_| {});
    rig.job("paused", &gone, |job| job.enabled = false);
    rig.job("update", &gone, |job| job.agent = RESEARCH_AGENT.into());
    rig.job("other", &rig.folder("kept"), |_| {});
    // Its folder starts with the same text.
    rig.job("neighbour", &rig.folder("gone2"), |_| {});
    let due = Utc::now() + TimeDelta::hours(1);
    let timer = |rig: &Rig| rig.app.storage.scheduled_timer("config", &gone);
    let set = rig
        .app
        .storage
        .set_scheduled_timer("config", &gone, "every 1h", due);
    set.expect("timer");

    rig.ask().await;
    rig.agree().await;

    assert!(!rig.app.row_action_confirm_open(), "{}", rig.app.status);
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
    assert_eq!(rig.jobs(), ["neighbour", "other"]);
    assert!(timer(&rig).expect("timer").is_some(), "the config job");

    let source = ConfigSource::Fixed(AutomationConfig::default());
    let processor = Arc::clone(&rig.app.session_processor);
    let engine = JobEngine::new(processor, source, rig.folders.path().to_path_buf());
    engine.tick(Utc::now() + TimeDelta::hours(2)).await;
    let runs = rig.app.storage.list_runs_of_source(JobSource::App, 100);
    let mut started: Vec<String> = runs
        .expect("runs")
        .into_iter()
        .map(|run| run.job_id)
        .collect();
    started.sort();
    assert_eq!(started, ["neighbour", "other"]);
    assert!(!rig.is_listed(&rig.gone), "no run lists it again");
}

#[tokio::test]
async fn a_job_belongs_to_the_project_of_its_session_or_worktree() {
    let mut rig = Rig::new();
    let tree = rig.folder("tree");
    rig.session("branch", Some(tree.clone()));
    rig.job("in-worktree", &tree, |_| {});
    let elsewhere = rig.folder("kept");
    rig.job("by-session", &elsewhere, |job| {
        job.session_id = Some("branch".to_string());
    });
    rig.job("deleted-session", &elsewhere, |job| {
        job.session_id = Some("not-there".to_string());
    });

    rig.ask().await;
    rig.agree().await;
    rig.agree().await;

    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
    assert_eq!(rig.jobs(), ["deleted-session"]);
    assert!(Path::new(&tree).is_dir(), "the worktree is kept");
}

#[tokio::test]
async fn the_question_names_the_number_of_jobs() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    let mut texts = Vec::new();
    for id in ["", "one", "two"] {
        if !id.is_empty() {
            rig.job(id, &gone, |_| {});
        }
        rig.ask().await;
        texts.push(rig.question().1);
        rig.press(KeyCode::Esc).await;
    }
    rig.session("old", None);
    rig.app.storage.archive_session("old").expect("archive");
    rig.ask().await;
    texts.push(rig.question().1);

    assert_eq!(
        texts,
        [
            "gone is removed from the list. Its folder is kept",
            "gone is removed from the list with its 1 scheduled run, which cannot be undone. \
             Its folder is kept",
            "gone is removed from the list with its 2 scheduled runs, which cannot be undone. \
             Its folder is kept",
            "gone is removed from the list with 1 archived or background session and its 2 \
             scheduled runs, which cannot be undone. Its folder is kept",
        ]
    );
}

#[tokio::test]
async fn a_job_added_while_the_question_is_open_is_asked_about() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.job("first", &gone, |_| {});
    rig.ask().await;
    // The number is the same, but it is not the job that was agreed to.
    assert!(rig.app.storage.delete_app_job("first").expect("delete"));
    rig.job("second", &gone, |_| {});

    rig.agree().await;

    let (title, body) = rig.question();
    assert_eq!(title, "Delete project?");
    assert!(body.contains("its 1 scheduled run,"), "{body}");
    assert!(
        !rig.app.row_action_confirm_is_yes(),
        "the default is Cancel"
    );
    assert_eq!(rig.jobs(), ["second"]);
    assert!(rig.is_listed(&rig.gone));

    rig.agree().await;
    assert_eq!(rig.jobs(), [""; 0]);
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
}

#[tokio::test]
async fn a_job_deleted_while_the_question_is_open_is_no_reason_to_ask_again() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.job("first", &gone, |_| {});
    rig.job("second", &gone, |_| {});
    rig.ask().await;
    assert!(rig.app.storage.delete_app_job("first").expect("delete"));

    rig.agree().await;

    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
    assert_eq!(rig.jobs(), [""; 0]);
}

#[tokio::test]
async fn a_live_run_of_a_job_refuses_the_deletion() {
    let mut rig = Rig::new();
    rig.session("work", None);
    rig.job("nightly", &rig.folder("gone"), |_| {});
    rig.ask().await;
    rig.agree().await;
    assert_eq!(rig.question().0, "Delete its 1 active session too?");
    rig.run("nightly", Utc::now().timestamp_millis());

    rig.agree().await;

    let refused = "scheduled run `nightly` is running; stop it or wait until it ends";
    assert!(rig.app.status.contains(refused), "{}", rig.app.status);
    assert!(!rig.app.row_action_confirm_open());
    assert_eq!(rig.jobs(), ["nightly"]);
    assert!(rig.has_session("work") && rig.is_listed(&rig.gone));

    rig.ask().await;
    assert!(!rig.app.row_action_confirm_open(), "refused before asking");
}

#[tokio::test]
async fn a_suspended_or_abandoned_run_does_not_hold_the_deletion_up() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.job("suspended", &gone, |_| {});
    rig.job("abandoned", &gone, |_| {});
    let now = Utc::now().timestamp_millis();
    rig.run("suspended", now);
    let storage = &rig.app.storage;
    let held = storage.heartbeat_scheduled_run("run-suspended", "cdmn serve", now, true);
    assert!(held.expect("suspend"));
    rig.run("abandoned", now - 3_600_000);

    rig.ask().await;
    rig.agree().await;

    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
    assert_eq!(rig.jobs(), [""; 0]);
    let runs = rig.app.storage.list_runs_of_source(JobSource::App, 100);
    assert_eq!(runs.expect("runs").len(), 2, "the history stays");
}

#[tokio::test]
async fn a_deletion_that_fails_part_way_says_so() {
    let mut rig = Rig::new();
    rig.session("work", None);
    rig.job("nightly", &rig.folder("gone"), |_| {});
    rig.ask().await;
    rig.agree().await;
    let conn = rig.app.storage.conn_lock_for_test();
    let made = conn.expect("lock").execute_batch(
        "CREATE TRIGGER full BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
    made.expect("trigger");

    rig.agree().await;

    let status = &rig.app.status;
    assert!(
        status.contains("`gone` could not be deleted completely"),
        "{status}"
    );
    assert!(status.contains("disk full"), "{status}");
    assert!(rig.is_listed(&rig.gone) && rig.has_session("work"));
}

/// Every group has an entry; the names come from users and agents.
#[tokio::test]
async fn what_is_listed_is_what_is_deleted() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    let storage = Arc::clone(&rig.app.storage);
    for id in ["active", "untitled-session", "archived"] {
        rig.session(id, None);
    }
    storage
        .update_session("active", "Fix\nthe  tides")
        .expect("title");
    storage.archive_session("archived").expect("archive");
    let child = |id: &str, parent: Option<&str>, kind| {
        storage
            .create_session_with(id, &gone, parent, kind)
            .expect("session");
    };
    child("helper", Some("active"), SessionKind::Subagent);
    child("helper-2", Some("helper"), SessionKind::Subagent);
    child("job-run", None, SessionKind::ScheduledRun);
    child("orphan", None, SessionKind::Subagent);
    rig.job("nightly", &gone, |job| job.enabled = false);
    rig.ask().await;

    let pending = rig.app.row_action_confirm.as_ref().expect("asks");
    let contents = pending.action.project_contents().expect("a list").clone();
    let names = |sessions: &[SessionToDelete]| -> Vec<(String, usize)> {
        let named = sessions.iter().map(|it| (it.name.clone(), it.below.len()));
        let mut named: Vec<_> = named.collect();
        named.sort();
        named
    };
    assert_eq!(
        names(&contents.active),
        [
            ("Fix the tides".to_string(), 2),
            ("untitled -session".to_string(), 0)
        ]
    );
    assert_eq!(contents.archived[0].id, "archived");
    assert_eq!(contents.config_runs[0].id, "job-run");
    assert_eq!(contents.other[0].id, "orphan");
    let [job] = &contents.jobs[..] else {
        panic!("{:?}", contents.jobs)
    };
    assert_eq!(
        (job.id.as_str(), job.schedule.as_str(), job.is_paused),
        ("nightly", "every 1h", true)
    );
    let mut listed: Vec<&String> = contents
        .sessions()
        .flat_map(|it| std::iter::once(&it.id).chain(&it.below))
        .collect();
    listed.sort();
    let of_project = [
        "active",
        "archived",
        "helper",
        "helper-2",
        "job-run",
        "orphan",
        "untitled-session",
    ];
    assert_eq!(listed, of_project);

    rig.agree().await;
    rig.agree().await;

    for id in of_project {
        assert!(!rig.has_session(id), "{id}: {}", rig.app.status);
    }
    assert_eq!(rig.jobs(), [""; 0]);
}

#[tokio::test]
async fn a_session_added_while_the_question_is_open_is_asked_about() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.session("work", None);
    rig.ask().await;
    rig.agree().await;
    let asked = rig.app.row_action_confirm.clone().expect("asks").action;
    let late = |id: &str, parent, kind| {
        let made = rig.app.storage.create_session_with(id, &gone, parent, kind);
        made.expect("session");
    };
    late("job-run", None, SessionKind::ScheduledRun);
    late("helper", Some("work"), SessionKind::Subagent);

    rig.agree().await;

    let again = rig.app.row_action_confirm.clone().expect("asks").action;
    assert_ne!(asked, again);
    assert_eq!(rig.question().0, "Delete its 1 active session too?");
    let contents = again.project_contents().expect("a list");
    assert_eq!(contents.config_runs.len(), 1);
    assert_eq!(contents.active[0].below, ["helper"]);
    assert!(rig.has_session("work") && rig.has_session("job-run"));

    rig.agree().await;
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
}
