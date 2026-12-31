//! `Delete project` in the sidebar's project menu and the scheduled jobs of the
//! project: which go, which stay, and what refuses the deletion.
//!
//! The menu is opened and answered with keys, as a person does. How the dialog
//! looks is tested in `codemason-gui`.

use std::path::Path;
use std::sync::Arc;

use chrono::{TimeDelta, Utc};
use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_agent::scheduled::{ConfigSource, JobEngine};
use codemason_agent::session::processor::CachedConfig;
use codemason_app_core::app::{App, ProjectContents, SessionToDelete};
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_app_core::status_text;
use codemason_config::{Config, ScheduledConfig};
use codemason_storage::{
    NewWorkflowRun, RunOwner, SessionCheckout, SessionKind, WorkflowStepStatus,
};
use codemason_types::{AppJob, JobSource, RunTrigger, ScheduledRun};
use serde_json::json;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;
#[path = "window_support/mod.rs"]
#[allow(dead_code)]
mod window_support;

/// Two projects, `gone` and `kept`, each a checkout of its own.
struct Rig {
    app: App,
    gone: String,
    folders: tempfile::TempDir,
    /// The question depends on the config, which the environment names.
    _env: std::sync::MutexGuard<'static, ()>,
}

// reason: the guard of the environment stays on the thread of its test.
#[allow(clippy::future_not_send)]
impl Rig {
    fn new() -> Self {
        let env = crate::global_env_lock();
        let mut app = support::make_app();
        app.sidebar.visible = true;
        let folders = crate::test_temp_dir().expect("tempdir");
        let [gone, _] = ["gone", "kept"].map(|name| {
            let folder = checkout(folders.path(), name);
            app.storage.ensure_project(&folder).expect("project").id
        });
        Self {
            app,
            gone,
            folders,
            _env: env,
        }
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
        self.run_of(JobSource::App, id, now_ms);
    }

    /// [`Self::run`] of a job of `source`.
    fn run_of(&self, source: JobSource, id: &str, now_ms: i64) {
        let run = ScheduledRun::start(
            format!("run-{id}"),
            source,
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

    /// Puts `config` in the place of the one on the disk.
    fn configure(&self, config: serde_json::Value, load_error: Option<&str>) {
        let config: Config = serde_json::from_value(config).expect("config");
        *self.app.session_processor.cached_config.lock() = Some(CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: load_error.map(str::to_string),
        });
    }

    /// Configures these Kubernetes entries: id and `keep_workspace_days`.
    fn clusters(&self, entries: &[(&str, u32)]) {
        let entry = |(id, days): &(&str, u32)| {
            json!({"id": id, "kind": "kubernetes", "image": "alpine", "kubernetes": {
                "context": "c", "namespace": "n", "keep_workspace_days": days,
            }})
        };
        let entries: Vec<_> = entries.iter().map(entry).collect();
        self.configure(json!({ "backends": entries }), None);
    }

    /// Stores the backend of a session.
    fn backend(&self, id: &str, backend: &str) {
        let stored = self.app.storage.set_session_backend(id, Some(backend));
        stored.expect("backend");
    }

    /// What the open question lists.
    fn contents(&self) -> ProjectContents {
        let pending = self.app.row_action_confirm.as_ref();
        let action = &pending.expect(&self.app.status).action;
        action.project_contents().expect("a list").clone()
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
    rig.job("update", &gone, |job| {
        let codemason_types::JobWork::Agent { agent, .. } = &mut job.work else {
            panic!("`{}` runs no agent", job.id);
        };
        *agent = RESEARCH_AGENT.into();
    });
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

    let source = ConfigSource::Fixed(ScheduledConfig::default());
    let processor = Arc::clone(&rig.app.session_processor);
    let engine = JobEngine::new(processor, source, rig.folders.path().to_path_buf());
    engine.tick(Utc::now() + TimeDelta::hours(2)).await;
    let runs = rig.app.storage.list_recent_runs(Some(JobSource::App), 100);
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
            "gone is removed from the list with its 1 scheduled job, which cannot be undone. \
             Its folder is kept",
            "gone is removed from the list with its 2 scheduled jobs, which cannot be undone. \
             Its folder is kept",
            "gone is removed from the list with its 1 session and its 2 scheduled jobs, which \
             cannot be undone. Its folder is kept",
        ]
    );
}

/// Both questions name all that the list below them holds.
#[tokio::test]
async fn the_questions_count_active_sessions_too() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    for id in ["one", "two", "old"] {
        rig.session(id, None);
    }
    rig.app.storage.archive_session("old").expect("archive");
    let mut texts = Vec::new();
    for id in ["", "first", "second"] {
        if !id.is_empty() {
            rig.job(id, &gone, |_| {});
        }
        rig.ask().await;
        texts.push(rig.question().1);
        rig.agree().await;
        assert_eq!(rig.question().0, "Delete its 2 active sessions too?");
        texts.push(rig.question().1);
        rig.press(KeyCode::Esc).await;
    }

    assert_eq!(
        texts,
        [
            "gone is removed from the list with its 3 sessions, which cannot be undone. Its \
             folder is kept",
            "gone and all its sessions are deleted; cannot be undone. Its folder is kept",
            "gone is removed from the list with its 3 sessions and its 1 scheduled job, which \
             cannot be undone. Its folder is kept",
            "gone, all its sessions and its 1 scheduled job are deleted; cannot be undone. Its \
             folder is kept",
            "gone is removed from the list with its 3 sessions and its 2 scheduled jobs, which \
             cannot be undone. Its folder is kept",
            "gone, all its sessions and its 2 scheduled jobs are deleted; cannot be undone. Its \
             folder is kept",
        ]
    );
}

#[tokio::test]
async fn files_on_kubernetes_are_said_to_be_deleted() {
    let mut rig = Rig::new();
    let cluster = |id: &str, days: u32| {
        json!({"id": id, "kind": "kubernetes", "image": "alpine", "kubernetes": {
            "context": "c", "namespace": "n", "keep_workspace_days": days,
        }})
    };
    let configured = |days| json!({"backends": [cluster("dev", days), cluster("now", 0)]});
    rig.configure(configured(7), None);
    for id in [
        "by-kind", "by-id", "of-job", "above", "at-once", "here", "removed",
    ] {
        rig.session(id, None);
    }
    let storage = Arc::clone(&rig.app.storage);
    let gone = rig.folder("gone");
    let made = storage.create_session_with("below", &gone, Some("above"), SessionKind::Subagent);
    made.expect("session");
    // The session at the top is in the other project, and stays with its files.
    let kept = storage
        .ensure_project(&rig.folder("kept"))
        .expect("kept")
        .id;
    let none = SessionCheckout::default();
    let made = storage.create_session_in_project("top", &kept, &rig.folder("kept"), &none);
    made.expect("session");
    let conn = storage.conn_lock_for_test();
    let moved = conn.expect("lock").execute(
        "UPDATE sessions SET parent_id = 'top' WHERE id = 'here'",
        [],
    );
    assert_eq!(moved.expect("move"), 1);
    for (id, backend) in [
        ("by-kind", "kubernetes"),
        ("by-id", "dev"),
        ("of-job", "job:dev"),
        ("below", "dev"),
        ("at-once", "now"),
        ("here", "dev"),
        ("removed", "no-such-entry"),
    ] {
        rig.backend(id, backend);
    }

    rig.ask().await;
    assert_eq!(
        rig.contents().workspace_lines(),
        [
            "Workspace files of 1 session on Kubernetes are deleted too, at once",
            "Workspace files of 4 sessions on Kubernetes are deleted too, after 7 days",
        ]
    );

    // Fewer days are news.
    rig.agree().await;
    assert_eq!(rig.question().0, "Delete its 6 active sessions too?");
    rig.configure(configured(1), None);
    rig.agree().await;
    assert_eq!(
        rig.contents().workspace_lines()[1],
        "Workspace files of 4 sessions on Kubernetes are deleted too, after 1 day"
    );
    assert!(rig.has_session("by-id"));
    rig.agree().await;
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
}

/// The cleanup goes by the backend that made a workspace, not by the one its
/// session has now, so files of a session that was moved off go too.
#[tokio::test]
async fn files_left_on_kubernetes_are_said_to_be_deleted() {
    const NOW_THERE: &str =
        "Workspace files of 1 session on Kubernetes are deleted too, after 7 days";
    let left = |when: &str| {
        Some(format!(
            "Any files left on Kubernetes are deleted too, {when}"
        ))
    };
    let on_dev = [("work", "dev")];
    let moved = [("work", "local")];
    let cases: [(&str, &[(&str, u32)], &[(&str, &str)], &[&str], _); 8] = [
        ("no entry", &[], &moved, &[], None),
        ("no session", &[("dev", 7)], &[], &[], None),
        ("all are there", &[("dev", 7)], &on_dev, &[NOW_THERE], None),
        (
            "moved off",
            &[("dev", 7)],
            &moved,
            &[],
            left("after 7 days"),
        ),
        ("one day", &[("dev", 1)], &moved, &[], left("after 1 day")),
        ("at once", &[("dev", 0)], &moved, &[], left("at once")),
        (
            "one of two is there",
            &[("dev", 7)],
            &[("work", "dev"), ("other", "local")],
            &[NOW_THERE],
            left("after 7 days"),
        ),
        (
            "two entries",
            &[("dev", 7), ("now", 0)],
            &moved,
            &[],
            left("at once or after 7 days"),
        ),
    ];
    for (what, clusters, sessions, now_there, expected) in cases {
        let mut rig = Rig::new();
        rig.clusters(clusters);
        // Something is listed in every case.
        rig.job("nightly", &rig.folder("gone"), |_| {});
        for (id, backend) in sessions {
            rig.session(id, None);
            rig.backend(id, backend);
        }

        rig.ask().await;

        assert_eq!(rig.contents().workspace_lines(), now_there, "{what}");
        assert_eq!(rig.contents().left_line(), expected, "{what}");
    }
}

/// The workspace belongs to the session at the top, which stays.
#[tokio::test]
async fn a_session_below_one_that_stays_left_no_files() {
    let mut rig = Rig::new();
    rig.clusters(&[("dev", 7)]);
    rig.session("here", None);
    let storage = Arc::clone(&rig.app.storage);
    let made =
        storage.create_session_with("top", &rig.folder("kept"), None, SessionKind::Interactive);
    made.expect("session");
    let conn = storage.conn_lock_for_test();
    let moved = conn.expect("lock").execute(
        "UPDATE sessions SET parent_id = 'top' WHERE id = 'here'",
        [],
    );
    assert_eq!(moved.expect("move"), 1);

    rig.ask().await;

    assert_eq!(rig.contents().sessions().count(), 1);
    assert_eq!(rig.contents().left_line(), None);
}

#[tokio::test]
async fn a_new_line_about_files_left_on_kubernetes_is_asked_about() {
    let mut rig = Rig::new();
    rig.clusters(&[("dev", 7)]);
    rig.session("work", None);
    rig.backend("work", "dev");
    rig.ask().await;
    assert_eq!(rig.contents().left_line(), None);

    rig.backend("work", "local");
    rig.agree().await;
    let line = rig.contents().left_line().expect("a line");
    assert!(line.ends_with("after 7 days"), "{line}");

    rig.clusters(&[("dev", 1)]);
    rig.agree().await;
    let line = rig.contents().left_line().expect("a line");
    assert!(line.ends_with("after 1 day"), "{line}");
    assert!(rig.has_session("work"));

    // One line less is no news.
    rig.clusters(&[]);
    rig.agree().await;
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
}

/// The default config has no cluster, so the question would hide the files.
#[tokio::test]
async fn a_config_that_cannot_be_read_refuses_the_deletion() {
    let mut rig = Rig::new();
    rig.session("work", None);
    rig.configure(json!({}), Some("codemason.json: expected a comma"));

    rig.ask().await;

    let status = &rig.app.status;
    assert!(!rig.app.row_action_confirm_open());
    assert!(
        status.contains(&status_text::project_files_unknown(""))
            && status.contains("expected a comma"),
        "{status}"
    );
}

#[tokio::test]
async fn the_kept_line_names_only_what_the_project_has() {
    let mut rig = Rig::new();
    let gone = rig.folder("gone");
    rig.configure(json!({}), None);
    rig.session("work", None);
    rig.ask().await;
    assert_eq!(rig.contents().kept_line(), "Kept: the project's folder");
    assert_eq!(rig.contents().workspace_lines(), [""; 0]);
    rig.press(KeyCode::Esc).await;

    let storage = Arc::clone(&rig.app.storage);
    let workflow = |id: &str, parent| {
        let made = storage.create_session_with(id, &gone, parent, SessionKind::Workflow);
        made.expect("session");
    };
    // It is below a session that is deleted, and goes with it.
    workflow("goes", Some("work"));
    rig.ask().await;
    assert_eq!(rig.contents().kept_line(), "Kept: the project's folder");
    rig.press(KeyCode::Esc).await;

    workflow("stays", None);
    rig.job("nightly", &gone, |_| {});
    rig.session("branch", Some(rig.folder("tree")));
    for (id, backend) in [("a", "docker"), ("b", "podman"), ("c", "remote")] {
        rig.session(id, None);
        rig.backend(id, backend);
    }
    rig.ask().await;
    assert_eq!(
        rig.contents().kept_line(),
        "Kept: the project's folder, its Docker volumes, its Podman volumes, its workflow \
         sessions, the copies of its sessions on the remote server, the run history in /scheduled \
         log and the worktrees of its sessions"
    );

    rig.agree().await;
    rig.agree().await;
    assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
    assert!(rig.has_session("stays") && !rig.has_session("goes"));
}

/// `/scheduled log` shows the runs of both sources, so it is named once.
#[tokio::test]
async fn the_kept_history_is_named_where_it_is_shown() {
    for (has_app_job, has_config_run) in [(true, false), (false, true), (true, true)] {
        let mut rig = Rig::new();
        let gone = rig.folder("gone");
        rig.configure(json!({}), None);
        if has_app_job {
            rig.job("nightly", &gone, |_| {});
        }
        if has_config_run {
            let kind = SessionKind::ScheduledRun;
            let made = rig
                .app
                .storage
                .create_session_with("job-run", &gone, None, kind);
            made.expect("session");
        }
        rig.ask().await;
        assert_eq!(
            rig.contents().kept_line(),
            "Kept: the project's folder and the run history in /scheduled log"
        );
    }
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
    assert!(body.contains("its 1 scheduled job,"), "{body}");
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

/// What was agreed to is not what would be deleted.
#[tokio::test]
async fn a_job_changed_while_the_question_is_open_is_asked_about() {
    let changes: [(&str, fn(&mut AppJob)); 3] = [
        ("replaced", |job| job.created_at += TimeDelta::seconds(5)),
        ("another schedule", |job| job.schedule = "every 2h".into()),
        ("resumed", |job| job.enabled = true),
    ];
    for (what, change) in changes {
        let mut rig = Rig::new();
        let gone = rig.folder("gone");
        rig.job("nightly", &gone, |job| job.enabled = false);
        rig.ask().await;
        let storage = Arc::clone(&rig.app.storage);
        let mut job = storage.app_job("nightly").expect("read").expect("job");
        assert!(storage.delete_app_job("nightly").expect("delete"));
        change(&mut job);
        assert!(storage.insert_app_job(&job).expect("insert"));

        rig.agree().await;

        assert!(rig.app.row_action_confirm_open(), "{what}");
        assert_eq!(rig.jobs(), ["nightly"], "{what}");
        rig.agree().await;
        assert!(!rig.is_listed(&rig.gone), "{what}: {}", rig.app.status);
    }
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

    let refused = "scheduled job `nightly` is running; stop it or wait until it ends";
    assert!(rig.app.status.contains(refused), "{}", rig.app.status);
    assert!(!rig.app.row_action_confirm_open());
    assert_eq!(rig.jobs(), ["nightly"]);
    assert!(rig.has_session("work") && rig.is_listed(&rig.gone));

    rig.ask().await;
    assert!(!rig.app.row_action_confirm_open(), "refused before asking");
}

/// A config job is not deleted, but its run works in a session that would be.
#[tokio::test]
async fn a_live_run_of_a_config_job_refuses_the_deletion() {
    let mut rig = Rig::new();
    let made = rig.app.storage.create_session_with(
        "job-run",
        &rig.folder("gone"),
        None,
        SessionKind::ScheduledRun,
    );
    made.expect("session");
    rig.job("nightly", &rig.folder("gone"), |_| {});
    rig.ask().await;
    rig.run_of(JobSource::Config, "sweep", Utc::now().timestamp_millis());
    let storage = Arc::clone(&rig.app.storage);
    let bound = storage.set_scheduled_run_session("run-sweep", "cdmn serve", "job-run");
    assert!(bound.expect("bind"));

    rig.agree().await;

    let refused = "scheduled job `sweep` is running; wait until it ends";
    assert!(rig.app.status.contains(refused), "{}", rig.app.status);
    assert!(rig.has_session("job-run") && rig.is_listed(&rig.gone));
    assert_eq!(rig.jobs(), ["nightly"]);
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
    let runs = rig.app.storage.list_recent_runs(Some(JobSource::App), 100);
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
        status.contains(&status_text::project_partly_deleted("gone", "")),
        "{status}"
    );
    assert!(status.contains("disk full"), "{status}");
    assert!(
        status.contains(&status_text::project_jobs_deleted(1)),
        "{status}"
    );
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

/// The window goes with its session, wherever the main window is, and nothing
/// opens the session or lists the project again.
#[tokio::test]
async fn a_session_in_its_own_window_goes_with_the_project() {
    // With no other session open, only the move to another project keeps a new
    // session from being made in the folder.
    for (is_selected, is_other_open) in [(true, true), (false, true), (true, false)] {
        let mut rig = Rig::new();
        let (gone, kept) = (rig.folder("gone"), rig.folder("kept"));
        let mut ids = Vec::new();
        for folder in [&kept, &gone, &gone] {
            let opened = rig.app.open_new_session_in(folder.into());
            opened.expect("session");
            ids.push(rig.app.session.session_id.clone().expect("id"));
        }
        let [other, parked, windowed] = &ids[..] else {
            panic!("{ids:?}")
        };
        for id in [windowed, other] {
            rig.app.open_session_window(id).expect("window");
        }
        if !is_other_open {
            rig.app.switch_to_session(other).expect("select");
            rig.app.close_focused_session().expect("close");
        }
        let selected = if is_selected { windowed } else { other };
        rig.app.switch_to_session(selected).expect("select");

        rig.ask().await;
        rig.agree().await;
        rig.agree().await;

        assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
        let left = if is_other_open { &ids[..1] } else { &[] };
        assert_eq!(rig.app.session_windows(), left);
        assert!(!rig.app.has_session_window(windowed));
        assert!(rig.app.enter_session(windowed).is_none());
        assert_eq!(rig.app.session.session_id.as_ref(), Some(other));
        assert_eq!(window_support::open(&rig.app), ids[..1]);
        assert_eq!(rig.app.cwd_path, Path::new(&kept));

        window_support::one_pass(&mut rig.app).await;
        assert!(!rig.has_session(windowed) && !rig.has_session(parked));
        assert!(!rig.is_listed(&rig.gone), "it is not listed again");
    }
}

/// A run that waits for an approval is unfinished, although no process runs it.
/// The run of the app's job is found by its id, that of the config by the
/// session of its workflow run, which is not deleted with the project.
#[tokio::test]
async fn a_waiting_workflow_of_a_job_refuses_the_deletion() {
    for source in [JobSource::App, JobSource::Config] {
        let mut rig = Rig::new();
        let gone = rig.folder("gone");
        rig.job("nightly", &gone, |_| {});
        rig.ask().await;
        let id = match source {
            JobSource::App => "nightly",
            JobSource::Config => "sweep",
        };
        let storage = Arc::clone(&rig.app.storage);
        let made = storage.create_session_with("flow", &gone, None, SessionKind::Workflow);
        made.expect("session");
        rig.run_of(source, id, 0);
        let run = NewWorkflowRun {
            id: "wf".to_string(),
            name: "release".to_string(),
            source: "{}".to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: gone,
            run_session_id: "flow".to_string(),
            starter_session_id: None,
        };
        let job_run = format!("run-{id}");
        let linked = storage.insert_job_workflow_run(&run, "w", &job_run, "cdmn serve", 0);
        assert!(linked.expect("link"));
        let waiting = WorkflowStepStatus::Waiting;
        let asked = storage.start_workflow_step("wf", "w", "accept", waiting, false, 0);
        assert_eq!(asked.expect("ask"), Some(1));
        assert!(storage.park_workflow_run("wf", "w", 0).expect("park"));

        // Refused when the question is answered, and before it is asked.
        let refused =
            format!("scheduled job `{id}` waits for an approval; answer it or cancel its run");
        rig.agree().await;
        assert!(rig.app.status.contains(&refused), "{}", rig.app.status);
        rig.app.status.clear();
        rig.ask().await;
        assert!(rig.app.status.contains(&refused), "{}", rig.app.status);
        assert!(!rig.app.row_action_confirm_open());
        assert_eq!(rig.jobs(), ["nightly"]);
        assert!(rig.is_listed(&rig.gone));

        let now = Utc::now().timestamp_millis();
        let cancelled = storage.request_workflow_cancel("wf", now, now);
        cancelled.expect("cancel");
        rig.ask().await;
        rig.agree().await;
        assert!(!rig.is_listed(&rig.gone), "{}", rig.app.status);
        assert!(rig.has_session("flow"), "it stays, as before");
    }
}

/// A run that waits can wait for days, so the refusal says what ends it.
#[tokio::test]
async fn a_project_with_a_waiting_run_is_kept() {
    for (source, id) in [(JobSource::App, "nightly"), (JobSource::Config, "sweep")] {
        let mut rig = Rig::new();
        let gone = rig.folder("gone");
        rig.job("nightly", &gone, |_| {});
        rig.ask().await;
        let storage = Arc::clone(&rig.app.storage);
        let made = storage.create_session_with("flow", &gone, None, SessionKind::Workflow);
        made.expect("session");
        rig.run_of(source, id, 0);
        let run = NewWorkflowRun {
            id: "wf".to_string(),
            name: "release".to_string(),
            source: "{}".to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: gone,
            run_session_id: "flow".to_string(),
            starter_session_id: None,
        };
        let job_run = format!("run-{id}");
        let linked = storage.insert_job_workflow_run(&run, "w", &job_run, "cdmn serve", 0);
        assert!(linked.expect("link"));
        let waiting = WorkflowStepStatus::Waiting;
        let asked = storage.start_workflow_step("wf", "w", "accept", waiting, false, 0);
        assert_eq!(asked.expect("ask"), Some(1));
        assert!(storage.park_workflow_run("wf", "w", 0).expect("park"));

        // Refused when the question is answered, and before it is asked.
        let refused =
            format!("scheduled job `{id}` waits for an approval; answer it or cancel its run");
        rig.agree().await;
        assert!(rig.app.status.contains(&refused), "{}", rig.app.status);
        rig.app.status.clear();
        rig.ask().await;
        assert!(rig.app.status.contains(&refused), "{}", rig.app.status);
        assert!(!rig.app.row_action_confirm_open());
        assert_eq!(rig.jobs(), ["nightly"]);
        assert!(rig.is_listed(&rig.gone));
    }
}

/// While its engine waits for MCP servers, a config job that runs a workflow has
/// neither a session nor a workflow run by which the project could be known.
#[tokio::test]
async fn a_config_job_that_starts_its_workflow_refuses_the_deletion() {
    let mut rig = Rig::new();
    let start = |rig: &Rig, id: &str, folder: String| {
        let mut run = ScheduledRun::start(
            format!("run-{id}"),
            JobSource::Config,
            id.to_string(),
            folder,
            RunTrigger::Schedule,
            "local".to_string(),
        );
        run.workflow = Some("release".to_string());
        let owner = RunOwner {
            token: "cdmn serve",
            now_ms: Utc::now().timestamp_millis(),
            stale_before_ms: 0,
        };
        let recorded = rig.app.storage.start_scheduled_run(&run, owner);
        assert!(recorded.expect("record"));
    };
    rig.job("nightly", &rig.folder("gone"), |_| {});
    start(&rig, "elsewhere", rig.folder("kept"));
    rig.ask().await;
    assert!(rig.app.row_action_confirm_open(), "{}", rig.app.status);
    start(&rig, "sweep", rig.folder("gone"));

    rig.agree().await;

    let refused = "scheduled job `sweep` is running; wait until it ends";
    assert!(rig.app.status.contains(refused), "{}", rig.app.status);
    assert_eq!(rig.jobs(), ["nightly"]);
    assert!(rig.is_listed(&rig.gone));
    rig.app.status.clear();
    rig.ask().await;
    assert!(rig.app.status.contains(refused), "{}", rig.app.status);
}
