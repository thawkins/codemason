//! `/sandboxes` and the state behind the Sandboxes dialog (spec `k8sspec`
//! section 7.8).
//!
//! The panel and the command read and change the sandboxes that the configured
//! hosted backends keep on other systems. All of that runs in the background,
//! config and session database included; the [`jobs`] leave their answers in an
//! inbox that [`App::poll_sandbox_result`] empties. An answer carries the
//! generation it was asked in, so one that comes after the panel was closed or
//! shows another backend is dropped.
//!
//! Deleting loses files for good. A job therefore lists again before it changes
//! anything, and leaves alone whatever is no longer as the user saw it.
//!
//! Depends on `codemason_agent::backend::hosted` for the hosts and their rules.

mod jobs;
mod text;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use codemason_agent::backend::hosted::SandboxState;
use codemason_agent::backend::hosted::inventory::{SandboxRow, SandboxUse};
use codemason_agent::backend::hosted::janitor::{ConfiguredHosts, HostSource};
use codemason_agent::session::working::working_sessions;
use codemason_types::sanitize_terminal::sanitize_terminal;
use tokio::task::AbortHandle;

use super::state::{App, LogLevel};
use jobs::{Access, Connections, Listing, Outcome, guarded};
use text::{Command, Previews};

/// What a person is told before workspaces are deleted.
pub const SANDBOX_DELETE_WARNING: &str = "Files in these workspaces that were not pushed or \
     copied elsewhere are lost. This cannot be undone.";

/// What the check for running turns does not cover; told beside
/// [`SANDBOX_DELETE_WARNING`].
pub const SANDBOX_OTHER_PROCESSES: &str = "Turns in another running codemason are not seen.";

/// Why a sandbox cannot be changed while its session works.
const BUSY: &str = "in use: a turn, a sub-agent or a workflow of its session is running";

/// Why a sandbox of someone else cannot be changed.
const OTHERS: &str = "it belongs to another codemason installation";

/// How long to wait after the database could not tell which sessions work.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// Most characters shown of a text that comes from elsewhere.
const MAX_SHOWN_CHARS: usize = 300;

/// How far the list of a panel is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxLoad {
    /// It is being read.
    Loading,
    /// It is shown.
    Ready,
    /// It could not be read, for this reason.
    Failed(String),
}

/// What can be done to a sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxAction {
    /// End its container and keep its workspace.
    Stop,
    /// Remove its container and its workspace.
    Delete,
}

impl SandboxAction {
    /// What was done, such as "deleted".
    const fn past(self) -> &'static str {
        match self {
            Self::Stop => "stopped",
            Self::Delete => "deleted",
        }
    }
}

/// One sandbox as the panel shows it.
///
/// Draw `title` and what the methods return. The texts in `row` that name the
/// sandbox are as its host sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPanelRow {
    /// The sandbox and its use.
    pub row: SandboxRow,
    /// The title of its session, or what became of it with the start of its id.
    pub title: String,
    /// Whether its session is working at the moment.
    pub busy: bool,
}

impl SandboxPanelRow {
    /// Why it can be neither selected nor changed; `None` when it can.
    #[must_use]
    pub fn blocked(&self) -> Option<&'static str> {
        if self.is_other() {
            Some(OTHERS)
        } else if self.busy {
            Some(BUSY)
        } else {
            None
        }
    }

    /// Whether another installation made it.
    #[must_use]
    pub fn is_other(&self) -> bool {
        self.row.usage == SandboxUse::OtherInstallation
    }

    /// Whether its session is open, so that it can be shown.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.row.usage == SandboxUse::Open
    }

    /// Whether nobody needs it any more, as far as this installation knows.
    #[must_use]
    pub fn is_unused(&self) -> bool {
        match self.row.usage {
            SandboxUse::Archived | SandboxUse::Ended { .. } => true,
            SandboxUse::Open | SandboxUse::Unknown | SandboxUse::OtherInstallation => false,
        }
    }

    /// The State column, with the reason of a failure.
    #[must_use]
    pub fn state_text(&self) -> String {
        match &self.row.sandbox.state {
            SandboxState::Starting => "Starting".to_string(),
            SandboxState::Running => "Running".to_string(),
            SandboxState::Stopped => "Stopped".to_string(),
            SandboxState::Failed(reason) => format!("Failed: {}", clean(reason)),
        }
    }

    /// The Use column.
    #[must_use]
    pub fn use_text(&self) -> &'static str {
        use_text(self.row.usage)
    }

    /// The Age column: how long ago it was made, such as `3 d`.
    #[must_use]
    pub fn age_text(&self, now: DateTime<Utc>) -> String {
        self.row.sandbox.created.map_or_else(
            || "-".to_string(),
            |at| {
                let (amount, unit) = span(now - at);
                format!("{amount} {}", unit.short())
            },
        )
    }

    /// The Workspace column: its size.
    #[must_use]
    pub fn workspace_text(&self) -> String {
        let size = self.row.sandbox.workspace_size.as_deref();
        size.map_or_else(|| "-".to_string(), clean)
    }

    /// What else there is to know about it: why it cannot be changed, or what
    /// will become of its workspace.
    #[must_use]
    pub fn note(&self, now: DateTime<Utc>) -> Option<String> {
        if let Some(reason) = self.blocked() {
            return Some(reason.to_string());
        }
        if self.row.sandbox.has_container && !self.row.sandbox.has_workspace {
            let note = "Its workspace was not found; if it is gone, the next cleanup removes the \
                        container";
            return Some(note.to_string());
        }
        match self.row.usage {
            SandboxUse::Open | SandboxUse::Archived | SandboxUse::OtherInstallation => None,
            SandboxUse::Ended { delete_after: None } => Some(
                "Its backend is not configured, so the workspace is not deleted by itself"
                    .to_string(),
            ),
            SandboxUse::Ended {
                delete_after: Some(at),
            } if at <= now => Some("Workspace is deleted at the next cleanup".to_string()),
            SandboxUse::Ended {
                delete_after: Some(at),
            } => {
                let (amount, unit) = span(at - now);
                let unit = unit.long(amount);
                Some(format!("Workspace is deleted in {amount} {unit}"))
            }
            SandboxUse::Unknown => Some(
                "This session database does not know its session, so only you can delete it"
                    .to_string(),
            ),
        }
    }
}

/// The Sandboxes panel, present while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPanel {
    /// The ids of the configured hosted backends; empty until they are read.
    pub backends: Vec<String>,
    /// Which of [`Self::backends`] is shown; their number when the one that was
    /// shown is no longer among them.
    pub backend: usize,
    /// Where its rows were read, as [`HostSource::place`] says. An action is done
    /// only there.
    pub place: String,
    /// The system its sandboxes live on, such as "Kubernetes: dev / codemason".
    pub target: String,
    /// Its sandboxes, of every installation.
    pub rows: Vec<SandboxPanelRow>,
    /// The names of the sandboxes there that cannot be read, so that they have no
    /// row: see [`Self::unreadable_text`].
    pub unreadable: BTreeSet<String>,
    /// The names of the ticked sandboxes.
    pub selected: BTreeSet<String>,
    /// Whether the rows of other installations are shown.
    pub show_others: bool,
    /// How far the list is.
    pub load: SandboxLoad,
    /// Whether the question before a deletion is shown.
    pub confirm_delete: bool,
    /// What is being done to the selected sandboxes.
    pub working: Option<SandboxAction>,
    /// The permissions the user lacks there, such as `create pods/exec`.
    pub missing_permissions: Vec<String>,
    /// How the last action ended, with what remains and why.
    pub notice: Option<String>,
}

impl SandboxPanel {
    fn loading() -> Self {
        Self {
            backends: Vec::new(),
            backend: 0,
            place: String::new(),
            target: String::new(),
            rows: Vec::new(),
            unreadable: BTreeSet::new(),
            selected: BTreeSet::new(),
            show_others: false,
            load: SandboxLoad::Loading,
            confirm_delete: false,
            working: None,
            missing_permissions: Vec::new(),
            notice: None,
        }
    }

    /// The rows to draw.
    pub fn visible_rows(&self) -> impl Iterator<Item = &SandboxPanelRow> {
        self.rows
            .iter()
            .filter(|row| self.show_others || !row.is_other())
    }

    /// How many rows belong to other installations.
    #[must_use]
    pub fn others(&self) -> usize {
        self.rows.iter().filter(|row| row.is_other()).count()
    }

    /// Whether [`App::sandbox_select_unused`] has something to tick.
    #[must_use]
    pub fn has_unused(&self) -> bool {
        self.unused_rows().next().is_some()
    }

    /// The rows that nobody needs any more and that can be ticked.
    fn unused_rows(&self) -> impl Iterator<Item = &SandboxPanelRow> {
        self.rows
            .iter()
            .filter(|row| row.is_unused() && row.blocked().is_none())
    }

    /// Which sandboxes there are without a row; `None` when there is none.
    #[must_use]
    pub fn unreadable_text(&self) -> Option<String> {
        unreadable_text(&self.unreadable)
    }

    /// The ticked rows.
    pub fn selected_rows(&self) -> impl Iterator<Item = &SandboxPanelRow> {
        self.rows
            .iter()
            .filter(|row| self.selected.contains(&row.row.sandbox.name))
    }

    /// How the ticked sandboxes are named before they are deleted: each by its
    /// title and the start of its session's id, because titles repeat.
    #[must_use]
    pub fn selected_labels(&self) -> Vec<String> {
        let ids = self.rows.iter().map(|row| &*row.row.sandbox.session_id);
        let ids: BTreeSet<&str> = ids.collect();
        self.selected_rows().map(|row| label(row, &ids)).collect()
    }

    /// Shows `listing`. A ticked sandbox that is not what it was when it was
    /// ticked is unticked, and an open question about it is withdrawn.
    fn adopt(&mut self, listing: Result<Listing, String>) {
        let listing = match listing {
            Ok(listing) => listing,
            Err(reason) => {
                self.rows.clear();
                self.unreadable.clear();
                self.missing_permissions.clear();
                self.selected.clear();
                self.confirm_delete = false;
                self.load = SandboxLoad::Failed(reason);
                return;
            }
        };
        let kept: BTreeSet<String> = self
            .selected_rows()
            .filter(|old| {
                listing.rows.iter().any(|new| {
                    new.row.sandbox.name == old.row.sandbox.name && same_sandbox(&new.row, &old.row)
                })
            })
            .map(|row| row.row.sandbox.name.clone())
            .collect();
        if kept != self.selected {
            self.selected = kept;
            self.confirm_delete = false;
        }
        self.place = listing.place;
        self.target = listing.target;
        self.rows = listing.rows;
        self.unreadable = listing.unreadable;
        self.missing_permissions = listing.missing_permissions;
        self.load = SandboxLoad::Ready;
    }
}

/// The background work of the panel and the command.
#[derive(Default)]
pub struct SandboxJobs {
    inbox: Inbox,
    /// Counts what makes the answers on their way out of date.
    generation: u64,
    /// The list job, which is ended when nobody waits for it any more.
    listing: Option<AbortHandle>,
    connections: Connections,
    /// What the previews of the command offered. The command that runs holds it.
    previews: Arc<tokio::sync::Mutex<Previews>>,
    /// The working sessions that the `busy` marks were last asked for.
    working: Option<Vec<String>>,
    /// Whether they are being looked up.
    looking: bool,
    /// Whether the last lookup failed, which is logged once.
    blind: bool,
    /// Replaces the configured hosts in tests.
    hosts: Option<Arc<dyn HostSource>>,
}

impl SandboxJobs {
    /// Whether an answer is waiting or on its way.
    pub(super) fn outstanding(&self) -> bool {
        // Every job holds the inbox until it has answered.
        Arc::strong_count(&self.inbox) > 1 || !lock(&self.inbox).is_empty()
    }

    /// Makes every answer on its way out of date and ends the list job. A stop
    /// or delete goes on.
    fn supersede(&mut self) -> u64 {
        if let Some(listing) = self.listing.take() {
            listing.abort();
        }
        self.generation += 1;
        self.generation
    }
}

type Inbox = Arc<Mutex<Vec<Message>>>;

/// What a job leaves for [`App::poll_sandbox_result`].
enum Message {
    /// An answer for the panel, asked for in this generation.
    Panel(u64, Answer),
    /// The marks that show which sessions work: their root sessions. An error
    /// comes after a pause, and they are asked for again.
    Busy(anyhow::Result<BTreeSet<String>>),
    /// What a command says, in the session it was typed in.
    Report {
        origin: Option<String>,
        text: String,
        status: String,
    },
}

enum Answer {
    /// The configured backends and the one that is shown.
    Backends(Vec<String>, usize),
    Listed(Result<Listing, String>),
    /// An action, its outcome, and the list after it.
    Changed(SandboxAction, Outcome, Result<Listing, String>),
}

impl App {
    /// Opens the panel on the backend in use, or on the first hosted one, and
    /// starts to read it.
    pub fn open_sandbox_panel(&mut self) {
        self.sandbox_panel = Some(Box::new(SandboxPanel::loading()));
        self.start_sandbox_listing();
    }

    /// Closes the panel. What it was reading is dropped; a stop or delete that
    /// has begun goes on.
    pub fn close_sandbox_panel(&mut self) {
        self.sandbox_panel = None;
        self.sandbox_jobs.supersede();
    }

    /// Reads the list again. Does nothing while an action runs, which reads it
    /// at its end.
    pub fn sandbox_refresh(&mut self) {
        let Some(panel) = self.sandbox_panel.as_mut().filter(|p| p.working.is_none()) else {
            return;
        };
        panel.load = SandboxLoad::Loading;
        panel.notice = None;
        self.start_sandbox_listing();
    }

    /// Shows the backend at `index` of [`SandboxPanel::backends`].
    pub fn sandbox_show_backend(&mut self, index: usize) {
        let Some(panel) = self.sandbox_panel.as_mut() else {
            return;
        };
        if index == panel.backend || index >= panel.backends.len() {
            return;
        }
        **panel = SandboxPanel {
            backends: std::mem::take(&mut panel.backends),
            backend: index,
            show_others: panel.show_others,
            ..SandboxPanel::loading()
        };
        self.start_sandbox_listing();
    }

    /// Ticks or unticks the sandbox called `name`. One that is in use or belongs
    /// to another installation cannot be ticked.
    pub fn sandbox_set_selected(&mut self, name: &str, selected: bool) {
        let Some(panel) = self.sandbox_panel.as_mut() else {
            return;
        };
        if !selected {
            panel.selected.remove(name);
        } else if panel
            .rows
            .iter()
            .any(|row| row.row.sandbox.name == name && row.blocked().is_none())
        {
            panel.selected.insert(name.to_string());
        }
    }

    /// Ticks the sandboxes of archived and deleted sessions as well.
    pub fn sandbox_select_unused(&mut self) {
        if let Some(panel) = self.sandbox_panel.as_mut() {
            let unused = panel.unused_rows().map(|row| row.row.sandbox.name.clone());
            let unused: Vec<_> = unused.collect();
            panel.selected.extend(unused);
        }
    }

    /// Closes the panel and shows the session of the sandbox called `name`, when it
    /// is an open one. If that fails, the panel stays and says why. From the window
    /// of a session the main window shows it, as after `/session switch`.
    pub fn sandbox_open_session(&mut self, name: &str) {
        let Some(panel) = self.sandbox_panel.as_ref() else {
            return;
        };
        let mut rows = panel.rows.iter();
        let Some(row) = rows.find(|row| row.row.sandbox.name == name && row.is_open()) else {
            return;
        };
        let session = row.row.sandbox.session_id.clone();
        let shown = if self.ask_for_selection(&session) {
            Ok(())
        } else {
            self.switch_to_session(&session)
        };
        match shown {
            Ok(()) => {
                self.sidebar.focused = false;
                self.close_sandbox_panel();
            }
            Err(reason) => {
                if let Some(panel) = self.sandbox_panel.as_mut() {
                    let reason = clean(&reason);
                    panel.notice = Some(format!("The session could not be opened: {reason}"));
                }
            }
        }
    }

    /// Does `action` to the ticked sandboxes, in the background. It does not ask:
    /// show [`SANDBOX_DELETE_WARNING`] before a deletion.
    ///
    /// One that is in use by then, or is no longer what the panel shows, is left
    /// alone and named in [`SandboxPanel::notice`].
    pub fn sandbox_run(&mut self, action: SandboxAction) {
        let access = self.sandbox_access();
        let Some(panel) = self.sandbox_panel.as_mut().filter(|p| p.working.is_none()) else {
            return;
        };
        let seen: Vec<_> = panel.selected_rows().cloned().collect();
        let Some(backend) = panel.backends.get(panel.backend).cloned() else {
            return;
        };
        if seen.is_empty() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("a sandbox action was requested outside the runtime");
            return;
        };
        panel.confirm_delete = false;
        panel.working = Some(action);
        panel.notice = None;
        let wanted = (panel.backend, backend);
        let place = panel.place.clone();
        let generation = self.sandbox_jobs.supersede();
        let inbox = Arc::clone(&self.sandbox_jobs.inbox);
        runtime.spawn(async move {
            let run = guarded(access.change_shown(&wanted, &place, action, seen.clone())).await;
            let (outcome, listing) = run.unwrap_or_else(|reason| {
                // The changes catch their own panics, so none was begun.
                let mut outcome = Outcome::default();
                outcome.leave(&seen, &reason);
                (outcome, Err(reason))
            });
            let answer = Answer::Changed(action, outcome, listing);
            lock(&inbox).push(Message::Panel(generation, answer));
        });
    }

    /// Applies what the background work has answered. Called from housekeeping.
    pub fn poll_sandbox_result(&mut self) {
        let messages = std::mem::take(&mut *lock(&self.sandbox_jobs.inbox));
        for message in messages {
            match message {
                Message::Panel(generation, answer) => self.apply_sandbox_answer(generation, answer),
                Message::Busy(roots) => self.mark_busy_sandboxes(roots),
                Message::Report {
                    origin,
                    text,
                    status,
                } => {
                    self.report_to_origin(origin.as_deref(), &text);
                    self.show_job_status(origin.as_deref(), "sandboxes", |app| {
                        app.status = status;
                    });
                }
            }
        }
        self.look_for_busy_sandboxes();
    }

    /// Runs `/sandboxes <args>`.
    pub(super) fn handle_sandboxes_command(&mut self, args: &str) {
        let command = match Command::parse(args) {
            Ok(Command::Open) => return self.open_sandbox_panel(),
            Ok(Command::Help) => {
                self.append_assistant_text(&text::help());
                self.status = crate::status_text::sandboxes("help");
                return;
            }
            Ok(command) => command,
            Err(problem) => {
                self.append_assistant_text(&format!("From: /sandboxes\n\n[warn] {problem}"));
                self.status = crate::status_text::sandboxes("nothing done");
                return;
            }
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("`/sandboxes` was run outside the runtime");
            return;
        };
        // One at a time: a `--yes` must know what the preview before it said.
        let previews = Arc::clone(&self.sandbox_jobs.previews);
        let Ok(mut previews) = previews.try_lock_owned() else {
            self.append_assistant_text(
                "From: /sandboxes\n\n[warn] Another `/sandboxes` command is still running, so \
                 nothing was done. Try again when it has answered.",
            );
            self.status = crate::status_text::sandboxes("nothing done");
            return;
        };
        self.status = crate::status_text::sandboxes("working...");
        let origin = self.session.session_id.clone();
        let access = self.sandbox_access();
        let inbox = Arc::clone(&self.sandbox_jobs.inbox);
        runtime.spawn(async move {
            let run = guarded(command.run(&access, &mut previews)).await;
            drop(previews);
            let (text, status) = run.unwrap_or_else(|reason| {
                let text = format!("From: /sandboxes\n\n[err] {reason}");
                (text, crate::status_text::sandboxes("failed"))
            });
            lock(&inbox).push(Message::Report {
                origin,
                text,
                status,
            });
        });
    }

    /// Uses `hosts` instead of the configured ones.
    #[doc(hidden)]
    pub fn set_sandbox_hosts_for_test(&mut self, hosts: Arc<dyn HostSource>) {
        self.sandbox_jobs.hosts = Some(hosts);
    }

    /// What the background work needs of the app.
    fn sandbox_access(&self) -> Access {
        let hosts = self.sandbox_jobs.hosts.clone();
        Access {
            processor: Arc::clone(&self.session_processor),
            storage: Arc::clone(&self.storage),
            hosts: hosts
                .unwrap_or_else(|| Arc::new(ConfiguredHosts::new(Arc::clone(&self.storage)))),
            connections: Arc::clone(&self.sandbox_jobs.connections),
        }
    }

    /// Reads the shown backend, or the one in use when none is shown yet.
    fn start_sandbox_listing(&mut self) {
        let generation = self.sandbox_jobs.supersede();
        let access = self.sandbox_access();
        let Some(panel) = self.sandbox_panel.as_mut() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            panel.load = SandboxLoad::Failed("codemason is not ready yet".to_string());
            return;
        };
        let shown = panel.backends.get(panel.backend).cloned();
        let wanted = shown.map(|id| (panel.backend, id));
        let inbox = Arc::clone(&self.sandbox_jobs.inbox);
        let job = runtime.spawn(async move {
            let tell = |answer| lock(&inbox).push(Message::Panel(generation, answer));
            let listing = guarded(async {
                let configured = access.read_config().await?;
                let found = configured.find(wanted.as_ref());
                // Now, so that another backend can be chosen while this one is
                // slow, cannot be reached or is gone, and none when all are gone.
                let ids = configured.ids();
                let shown = found.as_ref().map_or(ids.len(), |index| *index);
                tell(Answer::Backends(ids, shown));
                access.list(&configured.not_empty()?, found?).await
            });
            let listing = listing.await.flatten();
            tell(Answer::Listed(listing));
        });
        self.sandbox_jobs.listing = Some(job.abort_handle());
    }

    fn apply_sandbox_answer(&mut self, generation: u64, answer: Answer) {
        let current = generation == self.sandbox_jobs.generation;
        let Some(panel) = self.sandbox_panel.as_mut().filter(|_| current) else {
            // Nobody sees how a stop or delete ended, so it goes to the log.
            if let Answer::Changed(action, outcome, _) = answer
                && !outcome.problems(action).is_empty()
            {
                let text = crate::status_text::sandboxes(outcome.remaining(action));
                self.push_log_no_agent(LogLevel::Warn, text);
            }
            return;
        };
        match answer {
            Answer::Backends(ids, index) => {
                panel.backends = ids;
                panel.backend = index;
            }
            Answer::Listed(listing) => panel.adopt(listing),
            Answer::Changed(action, outcome, listing) => {
                panel.working = None;
                panel.adopt(listing);
                panel.notice = Some(outcome.notice(action));
            }
        }
        // The marks of new rows can be older than they are.
        self.sandbox_jobs.working = None;
    }

    /// Asks which sandboxes are in use when a turn has begun or ended since.
    fn look_for_busy_sandboxes(&mut self) {
        let jobs = &mut self.sandbox_jobs;
        if jobs.looking
            || self
                .sandbox_panel
                .as_ref()
                .is_none_or(|p| p.rows.is_empty())
        {
            return;
        }
        let working = working_sessions();
        if jobs.working.as_ref() == Some(&working) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        jobs.working = Some(working);
        jobs.looking = true;
        let blind = jobs.blind;
        let inbox = Arc::clone(&jobs.inbox);
        let storage = Arc::clone(&self.storage);
        runtime.spawn(async move {
            let roots = jobs::working_roots(&storage).await;
            if let Err(error) = &roots {
                if !blind {
                    tracing::warn!("cannot tell which sandboxes are in use: {error:#}");
                }
                tokio::time::sleep(LOOK_AGAIN).await;
            }
            lock(&inbox).push(Message::Busy(roots));
        });
    }

    fn mark_busy_sandboxes(&mut self, roots: anyhow::Result<BTreeSet<String>>) {
        self.sandbox_jobs.looking = false;
        self.sandbox_jobs.blind = roots.is_err();
        let Ok(roots) = roots else {
            // The marks may be wrong, so look again. An action does so itself.
            self.sandbox_jobs.working = None;
            return;
        };
        let rows = self.sandbox_panel.iter_mut().flat_map(|p| &mut p.rows);
        for row in rows {
            row.busy = !row.is_other() && roots.contains(&row.row.sandbox.session_id);
        }
    }
}

/// Whether `new` is still what the user saw as `old`: the same session's, with
/// the same use.
fn same_sandbox(new: &SandboxRow, old: &SandboxRow) -> bool {
    new.sandbox.session_id == old.sandbox.session_id
        && new.sandbox.installation == old.sandbox.installation
        && std::mem::discriminant(&new.usage) == std::mem::discriminant(&old.usage)
}

/// The start of `id` that is long enough to name it among `ids`.
fn short(id: &str, ids: &BTreeSet<&str>) -> String {
    let length = id.chars().count();
    (8..length)
        .map(|end| id.chars().take(end).collect::<String>())
        .find(|start| {
            ids.iter()
                .filter(|id| id.starts_with(start.as_str()))
                .count()
                == 1
        })
        .unwrap_or_else(|| id.to_string())
}

/// How a result names `row`: titles repeat, so with the id of its session, which
/// is cut as far as `ids` allow.
fn label(row: &SandboxPanelRow, ids: &BTreeSet<&str>) -> String {
    let id = clean(&short(&row.row.sandbox.session_id, ids));
    format!("{} ({id})", row.title)
}

/// Names the sandboxes that a list leaves out; `None` when there is none.
fn unreadable_text(names: &BTreeSet<String>) -> Option<String> {
    let (what, are) = match names.len() {
        0 => return None,
        1 => ("1 sandbox".to_string(), "is"),
        count => (format!("{count} sandboxes"), "are"),
    };
    let names: Vec<_> = names.iter().map(|name| clean(name)).collect();
    let names = names.join(", ");
    Some(format!(
        "{what} could not be read and {are} not shown: {names}."
    ))
}

const fn use_text(usage: SandboxUse) -> &'static str {
    match usage {
        SandboxUse::Open => "Open",
        SandboxUse::Archived => "Archived",
        SandboxUse::Ended { .. } => "Ended",
        SandboxUse::Unknown => "Unknown",
        SandboxUse::OtherInstallation => "Other installation",
    }
}

/// A unit of time in a column or a sentence.
#[derive(Clone, Copy)]
enum Unit {
    Minute,
    Hour,
    Day,
}

impl Unit {
    const fn short(self) -> &'static str {
        match self {
            Self::Minute => "min",
            Self::Hour => "h",
            Self::Day => "d",
        }
    }

    const fn long(self, amount: i64) -> &'static str {
        match (self, amount) {
            (Self::Minute, 1) => "minute",
            (Self::Minute, _) => "minutes",
            (Self::Hour, 1) => "hour",
            (Self::Hour, _) => "hours",
            (Self::Day, 1) => "day",
            (Self::Day, _) => "days",
        }
    }
}

/// `duration` in the largest unit that it fills, rounded down.
fn span(duration: chrono::Duration) -> (i64, Unit) {
    if duration.num_days() > 0 {
        (duration.num_days(), Unit::Day)
    } else if duration.num_hours() > 0 {
        (duration.num_hours(), Unit::Hour)
    } else {
        (duration.num_minutes().max(0), Unit::Minute)
    }
}

/// A text from elsewhere, safe to show: one line, without control characters,
/// and cut to a readable length.
fn clean(text: &str) -> String {
    let text = sanitize_terminal(text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    super::helpers::truncate_chars(&line, MAX_SHOWN_CHARS)
}

/// `error` as a reason to show, without credentials.
fn reason_of(error: &anyhow::Error) -> String {
    clean(&codemason_types::sanitize::redact_secrets(&format!(
        "{error:#}"
    )))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
