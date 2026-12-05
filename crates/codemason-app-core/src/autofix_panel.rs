//! The Auto-fix panel's view: every pull/merge request Auto-fix watches,
//! with its status, and the state of the watcher itself.
//!
//! The rows come from the session bindings in storage
//! ([`Storage::autofix_bindings`]), the watcher state from the heartbeat the
//! running watcher stores after every poll
//! ([`codemason_agent::autofix::WatcherHeartbeat`]) and the attempt counts
//! from [`Storage::autofix_attempts`]; `App::refresh_autofix_panel` reads
//! them and stores the result of [`autofix_view`] on the `App`, so a frame
//! only draws. The pure builder here keeps the pane testable without a
//! database.
//!
//! Only requests Auto-fix is engaged with are listed: a binding whose
//! Auto-fix is `off` is not watched at all, so it is left out, while a
//! paused one is listed (it is watched, and waiting on the user).
//!
//! Dependencies: `codemason-agent` for the heartbeat and the forge noun, and
//! `codemason-storage` for the binding type.

use chrono::{DateTime, Utc};
use codemason_agent::autofix::WatcherHeartbeat;
use codemason_agent::project::RemoteKind;
use codemason_storage::{AutofixBinding, Storage};

/// The attempt kinds the watcher counts, in reporting order.
pub const ATTEMPT_KINDS: [&str; 3] = ["ci", "conflict", "review"];

/// The section a request whose session has no project is listed under.
pub const NO_PROJECT_LABEL: &str = "No project";

/// What the pane (and the view's plain text) says when the bindings could not
/// be read.
///
/// It names what could not be read rather than that something went wrong: the
/// rows are missing because the read failed, not because nothing is watched,
/// and the reader needs to know which of the two they are looking at.
pub const READ_ERROR_TEXT: &str = "Could not read the Auto-fix bindings";

/// How Auto-fix treats a bound request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AutofixMode {
    /// Watching: a failed check, a conflict or a review wakes the session.
    On,
    /// Paused after too many attempts: waiting on the user.
    Paused,
    /// Turned off for this request: not watched at all.
    Off,
}

impl AutofixMode {
    /// The mode of `binding`.
    ///
    /// # Arguments
    ///
    /// * `binding` - the binding to read.
    ///
    /// # Returns
    ///
    /// `off` when Auto-fix is disabled, `paused` when it is paused, else `on`.
    #[must_use]
    pub fn of(binding: &AutofixBinding) -> Self {
        match (binding.state.enabled, binding.state.paused) {
            (false, _) => Self::Off,
            (true, true) => Self::Paused,
            (true, false) => Self::On,
        }
    }

    /// The mode's name, as `/autofix status` and the `autofix_status` tool
    /// report it.
    ///
    /// # Returns
    ///
    /// `on`, `off` or `paused`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Paused => "paused",
            Self::Off => "off",
        }
    }

    /// The mode's sort rank: watching first, then paused, then off.
    ///
    /// # Returns
    ///
    /// `0` for `on`, `1` for `paused`, `2` for `off`.
    #[must_use]
    const fn rank(self) -> u8 {
        match self {
            Self::On => 0,
            Self::Paused => 1,
            Self::Off => 2,
        }
    }
}

/// Whether the watcher polls `binding`: Auto-fix on, not paused, the request
/// open when last seen, the session not archived.
///
/// # Arguments
///
/// * `binding` - the binding to test.
///
/// # Returns
///
/// `true` when the next poll will look at this request.
#[must_use]
pub fn is_watched(binding: &AutofixBinding) -> bool {
    binding.is_watched()
}

/// `PR #12` / `MR !5`, named as the request's forge spells it.
///
/// # Arguments
///
/// * `binding` - the binding whose request is labelled.
///
/// # Returns
///
/// The short label, e.g. `PR #12`; `request #12` for an unknown forge.
#[must_use]
pub fn request_label(binding: &AutofixBinding) -> String {
    let (short, sigil) =
        RemoteKind::parse(&binding.request.forge).map_or(("request", '#'), |kind| {
            let noun = kind.noun();
            (noun.short, noun.sigil)
        });
    format!("{short} {sigil}{}", binding.request.number)
}

/// What the running watcher last did, as the panel reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutofixWatcherView {
    /// Whether the heartbeat is fresh enough to be a live watcher.
    pub running: bool,
    /// RFC 3339 time the watcher started (`None` when it never ran).
    pub started_at: Option<String>,
    /// RFC 3339 time of the last finished poll.
    pub last_poll_at: Option<String>,
    /// Seconds between polls.
    pub poll_secs: Option<u64>,
    /// Wake-ups per kind per commit before pausing.
    pub max_attempts: Option<u32>,
    /// Requests polled in the last tick.
    pub polled: usize,
    /// Wake-ups published in the last tick.
    pub triggered: usize,
    /// Why a request could not be polled in the last tick.
    pub problems: Vec<String>,
}

impl AutofixWatcherView {
    /// Read the watcher state from `beat`, or `never started` when none was
    /// stored.
    ///
    /// # Arguments
    ///
    /// * `beat` - the stored heartbeat, if any.
    /// * `now` - the time the view is built, for the liveness test.
    ///
    /// # Returns
    ///
    /// The watcher section of the view.
    #[must_use]
    pub fn read(beat: Option<&WatcherHeartbeat>, now: DateTime<Utc>) -> Self {
        let Some(beat) = beat else {
            return Self::default();
        };
        Self {
            running: beat.is_live(now),
            started_at: Some(beat.started_at.clone()),
            last_poll_at: Some(beat.last_tick_at.clone()),
            poll_secs: Some(beat.poll_secs),
            max_attempts: Some(beat.max_attempts),
            polled: beat.watched,
            triggered: beat.triggered,
            problems: beat.problems.clone(),
        }
    }

    /// The watcher's state word, as the `autofix_status` tool reports it.
    ///
    /// # Returns
    ///
    /// `running`, `stopped` or `never_started`.
    #[must_use]
    pub fn state(&self) -> &'static str {
        match (&self.started_at, self.running) {
            (None, _) => "never_started",
            (Some(_), true) => "running",
            (Some(_), false) => "stopped",
        }
    }

    /// The one-line description of the watcher under the panel's heading.
    ///
    /// # Returns
    ///
    /// e.g. `Watcher running - last poll 2026-05-05T10:00:00Z - every 60s -
    /// pauses after 3`; `Watcher never started` when none has run.
    #[must_use]
    pub fn summary(&self) -> String {
        let Some(poll_secs) = self.poll_secs else {
            return "Watcher never started".to_string();
        };
        format!(
            "Watcher {} - last poll {} - every {poll_secs}s - pauses after {} - last poll: {} \
             watched, {} triggered",
            self.state(),
            self.last_poll_at.as_deref().unwrap_or("-"),
            self.max_attempts.unwrap_or(0),
            self.polled,
            self.triggered,
        )
    }
}

/// One request in the panel: its identity, where Auto-fix stands and how
/// many wake-ups it has had at the commit last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofixRow {
    /// The bound session.
    pub session_id: String,
    /// The bound session's title; empty when untitled.
    pub session_title: String,
    /// The id of the project the bound session belongs to; empty when the
    /// session or its project record is gone.
    ///
    /// Sections are keyed by this, never by [`Self::project`]: a display name
    /// is not unique, so two checkouts called `app` are two projects.
    pub project_id: String,
    /// The project the bound session belongs to; empty when it has none.
    pub project: String,
    /// `PR #12` / `MR !5`.
    pub label: String,
    /// The request's title when last seen.
    pub title: String,
    /// The browser URL.
    pub url: String,
    /// `host/repo`.
    pub repo: String,
    /// The source branch.
    pub branch: String,
    /// `open`, `merged` or `closed`, when last seen.
    pub state: String,
    /// How Auto-fix treats the request.
    pub mode: AutofixMode,
    /// Whether the watcher polls it.
    pub watched: bool,
    /// Whether the bound session is archived.
    pub archived: bool,
    /// Summary of the last wake-up.
    pub last_trigger: Option<String>,
    /// Whether Auto-merge is on: the request is merged once it is ready.
    pub automerge: bool,
    /// Wake-ups per kind at the commit last seen, [`ATTEMPT_KINDS`] order.
    pub attempts: [(&'static str, u32); 3],
}

impl AutofixRow {
    /// The section heading this row is listed under: its project, or
    /// [`NO_PROJECT_LABEL`] when its session belongs to none.
    ///
    /// # Returns
    ///
    /// The project name.
    #[must_use]
    pub fn section(&self) -> &str {
        if self.project_id.is_empty() {
            NO_PROJECT_LABEL
        } else {
            &self.project
        }
    }

    /// The key that decides which section the row joins.
    ///
    /// A project id, so two checkouts with the same display name stay apart.
    /// A row whose session has no project record has no id, and `None` can
    /// never equal an id, so a real project called [`NO_PROJECT_LABEL`] cannot
    /// take the orphaned rows.
    ///
    /// # Returns
    ///
    /// The project id, or `None` when the bound session has no project.
    #[must_use]
    pub fn section_key(&self) -> Option<&str> {
        if self.project_id.is_empty() {
            None
        } else {
            Some(&self.project_id)
        }
    }

    /// The row's headline: the request label and its title.
    ///
    /// # Returns
    ///
    /// `PR #12 - Fix the thing`, or just the label when the title is unknown.
    #[must_use]
    pub fn headline(&self) -> String {
        if self.title.is_empty() {
            self.label.clone()
        } else {
            format!("{} - {}", self.label, self.title)
        }
    }

    /// The row's second line: where the request is and what woke it last.
    ///
    /// # Returns
    ///
    /// e.g. `github.com/owner/repo - fix/branch` with ` - CI failed` when it
    /// has been woken.
    #[must_use]
    pub fn details(&self) -> String {
        let mut text = format!("{} - {}", self.repo, self.branch);
        if self.automerge {
            text.push_str(" - auto-merge on");
        }
        if let Some(trigger) = &self.last_trigger {
            text.push_str(" - ");
            text.push_str(trigger);
        }
        if self.archived {
            text.push_str(" - session archived");
        }
        text
    }

    /// The wake-up counts worth showing, as `ci 2  review 1`.
    ///
    /// # Returns
    ///
    /// The non-zero counts joined by two spaces; empty when nothing fired.
    #[must_use]
    pub fn attempts_text(&self) -> String {
        self.attempts
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(kind, count)| format!("{kind} {count}"))
            .collect::<Vec<_>>()
            .join("  ")
    }
}

/// Everything the Auto-fix panel draws.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutofixPanelView {
    /// The watcher's own state.
    pub watcher: AutofixWatcherView,
    /// The requests Auto-fix is engaged with, watching first.
    pub rows: Vec<AutofixRow>,
    /// How many of `rows` the watcher polls.
    pub watched_count: usize,
    /// How many of `rows` are paused, waiting on the user.
    pub paused_count: usize,
    /// Why the bindings could not be read, when the last read failed.
    ///
    /// A failed read leaves no rows: the ones from the read before it can no
    /// longer be shown as current, and a pane that drew them anyway would say
    /// the watcher is watching requests it may no longer be watching. The pane
    /// states what it could not read instead, and this is where the reason it
    /// has to state comes from.
    pub read_error: Option<String>,
}

impl AutofixPanelView {
    /// The view of a pane whose bindings could not be read.
    ///
    /// The watcher's own state is kept: it comes from the heartbeat, which is a
    /// different read that may well have succeeded, so the pane can still say
    /// whether the watcher is running while it says it cannot see the list.
    ///
    /// # Arguments
    ///
    /// * `watcher` - the watcher's state, as last read.
    /// * `error` - why the bindings could not be read.
    ///
    /// # Returns
    ///
    /// A view with no rows, so nothing is claimed about the requests.
    #[must_use]
    pub fn unreadable(watcher: AutofixWatcherView, error: String) -> Self {
        Self {
            watcher,
            rows: Vec::new(),
            watched_count: 0,
            paused_count: 0,
            read_error: Some(error),
        }
    }

    /// The count line under the panel's heading.
    ///
    /// # Returns
    ///
    /// e.g. `3 watched, 1 paused`; `Nothing watched` when there are no rows.
    #[must_use]
    pub fn counts(&self) -> String {
        if self.rows.is_empty() {
            return "Nothing watched".to_string();
        }
        let mut text = format!("{} watched", self.watched_count);
        if self.paused_count > 0 {
            text.push_str(&format!(", {} paused", self.paused_count));
        }
        text
    }

    /// Drop the row of session `session_id` and count the rest again.
    ///
    /// The app calls this where it has just removed a binding itself
    /// ([`App::remove_autofix_binding`](crate::app::App::remove_autofix_binding)):
    /// it already knows the request is no longer watched, so the card can go
    /// with the dialog that removed it instead of waiting for a read to
    /// confirm what the app just did.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose row to drop; every other row,
    ///   including its project heading's order, is left as it is.
    pub fn forget_session(&mut self, session_id: &str) {
        self.rows.retain(|row| row.session_id != session_id);
        self.watched_count = self.rows.iter().filter(|row| row.watched).count();
        self.paused_count = self
            .rows
            .iter()
            .filter(|row| row.mode == AutofixMode::Paused)
            .count();
        // The rows that remain are still the ones the last read found, so a
        // failed read is still a failed read: `read_error` is untouched.
    }

    /// The state of one session's bindings, for the status bar.
    ///
    /// The bar has room for one line, so it says the one thing that decides
    /// whether the user has to act: a bare `paused` when every binding is
    /// waiting on them, the watched count otherwise, and both when there are
    /// both. The panel's own [`Self::counts`] line covers every project; this
    /// covers the session in front of the user.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose bindings are summarized.
    ///
    /// # Returns
    ///
    /// e.g. `Auto-fix: 2 watched`, `Auto-fix: paused`; `None` when the session
    /// has no binding, so a session that never used Auto-fix says nothing.
    #[must_use]
    pub fn session_summary(&self, session_id: &str) -> Option<String> {
        let rows = self.rows.iter().filter(|row| row.session_id == session_id);
        let (mut watched, mut paused) = (0, 0);
        for row in rows {
            if row.watched {
                watched += 1;
            } else {
                paused += 1;
            }
        }
        if watched == 0 && paused == 0 {
            return None;
        }
        let mut text = if watched == 0 {
            "paused".to_string()
        } else {
            format!("{watched} watched")
        };
        if watched > 0 && paused > 0 {
            text.push_str(&format!(", {paused} paused"));
        }
        Some(format!("Auto-fix: {text}"))
    }

    /// The plain text of the view, for a copy or a test.
    ///
    /// An unreadable view says so where the count line would be: "Nothing
    /// watched" would be a claim about the requests, and a failed read is not
    /// the same fact as no request being watched.
    ///
    /// # Returns
    ///
    /// The header lines, then one line per section heading and per row.
    #[must_use]
    pub fn text_lines(&self) -> Vec<String> {
        let mut lines = vec![self.watcher.summary()];
        match &self.read_error {
            Some(error) => lines.push(format!("{}: {error}", READ_ERROR_TEXT)),
            None => lines.push(self.counts()),
        }
        for problem in &self.watcher.problems {
            lines.push(format!("problem: {problem}"));
        }
        for section in self.sections() {
            lines.push(section.project.to_string());
            for row in &section.rows {
                lines.push(format!(
                    "{} [{} {}]",
                    row.headline(),
                    row.mode.label(),
                    row.state
                ));
                lines.push(row.details());
                let attempts = row.attempts_text();
                if !attempts.is_empty() {
                    lines.push(attempts);
                }
            }
        }
        lines
    }

    /// The rows grouped into one section per project, in draw order.
    ///
    /// Rows are grouped by [`AutofixRow::section_key`], the project id, so two
    /// checkouts that share a display name get a section each, and the rows
    /// with no project id take a `None` key that no real id can equal, so they
    /// keep their own last section under [`NO_PROJECT_LABEL`].
    ///
    /// The grouping is decided by the key alone and not by the row order:
    /// [`Self::rows`] is public, so a caller that hands over rows it has not
    /// sorted still gets one section per project rather than two sections for
    /// the same project. With the rows `autofix_view` builds - already ordered
    /// by project name and then id - the sections come out in display-name
    /// order, each keeping its row order (watching first), and the rows with
    /// no project come last together.
    ///
    /// # Returns
    ///
    /// One [`AutofixSection`] per project with rows, none when nothing is
    /// watched.
    #[must_use]
    pub fn sections(&self) -> Vec<AutofixSection<'_>> {
        let mut sections: Vec<AutofixSection<'_>> = Vec::new();
        for row in &self.rows {
            let key = row.section_key();
            match sections.iter_mut().find(|section| section.key == key) {
                Some(section) => section.rows.push(row),
                None => sections.push(AutofixSection {
                    key,
                    project: row.section(),
                    rows: vec![row],
                }),
            }
        }
        sections
    }
}

/// The rows of one project, as the panel lists them under its heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofixSection<'a> {
    /// What identifies the project: its id, or `None` for the section of rows
    /// whose session has no project record.
    ///
    /// Two sections never share a key, which a display name alone could not
    /// promise.
    pub key: Option<&'a str>,
    /// The project's name, or [`NO_PROJECT_LABEL`] when the session has none.
    pub project: &'a str,
    /// The project's rows, watching first.
    pub rows: Vec<&'a AutofixRow>,
}

/// Build the panel's view.
///
/// Requests whose Auto-fix is off are left out (they are not watched);
/// the rest are ordered watching first, then paused, then by label.
///
/// # Arguments
///
/// * `bindings` - every binding in the database.
/// * `beat` - the stored watcher heartbeat, if any.
/// * `now` - the time the view is built.
/// * `attempts` - reads one request's wake-up count for a kind: called with
///   the binding and the kind (`ci`, `conflict` or `review`).
///
/// # Returns
///
/// The view, ready to draw.
#[must_use]
pub fn autofix_view(
    bindings: impl IntoIterator<Item = AutofixBinding>,
    beat: Option<&WatcherHeartbeat>,
    now: DateTime<Utc>,
    attempts: impl Fn(&AutofixBinding, &str) -> u32,
) -> AutofixPanelView {
    let mut rows: Vec<AutofixRow> = Vec::new();
    for binding in bindings {
        let mode = AutofixMode::of(&binding);
        if mode == AutofixMode::Off {
            continue;
        }
        let counts = ATTEMPT_KINDS.map(|kind| (kind, attempts(&binding, kind)));
        rows.push(AutofixRow {
            session_id: binding.request.session_id.clone(),
            session_title: binding.session_title.clone(),
            project_id: binding.project_id.clone(),
            project: binding.project_name.clone(),
            label: request_label(&binding),
            title: binding.request.title.clone(),
            url: binding.request.web_url.clone(),
            repo: format!("{}/{}", binding.request.host, binding.request.repo),
            branch: binding.request.head_branch.clone(),
            state: binding.request.state.clone(),
            mode,
            watched: is_watched(&binding),
            archived: binding.archived,
            last_trigger: binding.state.last_trigger.clone(),
            automerge: binding.state.automerge,
            attempts: counts,
        });
    }
    rows.sort_by(|a, b| {
        (
            a.project_id.is_empty(),
            a.project.as_str(),
            a.project_id.as_str(),
            a.mode.rank(),
            a.archived,
            &a.label,
        )
            .cmp(&(
                b.project_id.is_empty(),
                b.project.as_str(),
                b.project_id.as_str(),
                b.mode.rank(),
                b.archived,
                &b.label,
            ))
    });
    let watched_count = rows.iter().filter(|row| row.watched).count();
    let paused_count = rows
        .iter()
        .filter(|row| row.mode == AutofixMode::Paused)
        .count();
    AutofixPanelView {
        watcher: AutofixWatcherView::read(beat, now),
        rows,
        watched_count,
        paused_count,
        read_error: None,
    }
}

/// One completed read of the panel's rows.
///
/// The read is done off the draw thread and left here; the housekeeping pass
/// applies it ([`App::refresh_autofix_panel`](crate::app::App::refresh_autofix_panel)).
/// A frame must never run it itself: every query goes through the connection
/// the watcher writes through, and a write holding that lock parks the reader
/// for as long as the storage busy timeout (30 s), which on the draw thread is
/// a frozen window.
#[derive(Debug, Clone)]
pub struct PanelRead {
    /// The rows and the watcher state, as the read found them.
    pub view: AutofixPanelView,
    /// The bindings the read saw, or `None` when it could not read them.
    ///
    /// The status bar's summaries are tested against the bindings that still
    /// stand (`App::forget_spent_autofix_summaries`), and a failed read is no
    /// evidence that a summary has stopped being true.
    pub bindings: Option<Vec<AutofixBinding>>,
}

/// Read everything the panel draws.
///
/// Runs on the thread
/// [`App::refresh_autofix_panel`](crate::app::App::refresh_autofix_panel)
/// starts, so it may block: see [`PanelRead`].
///
/// # Arguments
///
/// * `storage` - the database to read.
/// * `watcher` - the watcher state the panel last drew. A bindings read that
///   failed keeps it, because the heartbeat is a different read that may well
///   have succeeded.
///
/// # Returns
///
/// The view to draw, and the bindings it was built from (or `None` when they
/// could not be read).
#[must_use]
pub fn read_panel(storage: &Storage, watcher: AutofixWatcherView) -> PanelRead {
    let bindings = match storage.autofix_bindings() {
        Ok(bindings) => bindings,
        Err(e) => {
            tracing::warn!(error = %e, "autofix panel: bindings not read");
            return PanelRead {
                view: AutofixPanelView::unreadable(watcher, e.to_string()),
                bindings: None,
            };
        }
    };
    let beat = WatcherHeartbeat::load(storage);
    let view = autofix_view(
        bindings.clone(),
        beat.as_ref(),
        Utc::now(),
        |binding, kind| {
            let Some(sha) = &binding.state.head_sha else {
                return 0;
            };
            storage
                .autofix_attempts(&binding.request.session_id, sha, kind)
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, kind, "autofix panel: attempts unreadable");
                    0
                })
        },
    );
    PanelRead {
        view,
        bindings: Some(bindings),
    }
}
