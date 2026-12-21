//! The Auto-fix panel's view: every pull/merge request Auto-fix watches,
//! with its status, the wake-ups it has had and the state of the watcher
//! itself.
//!
//! The rows come from the session bindings in storage
//! ([`Storage::autofix_bindings`]), the wake-ups and their reasons from the
//! events Auto-fix recorded ([`Storage::autofix_wakeups`]), the watcher state
//! from the heartbeat the running watcher stores after every poll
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
//! `codemason-storage` for the binding and wake-up types.

use chrono::{DateTime, Utc};
use codemason_agent::autofix::{ForgeStatus, TriggerKind, WatcherHeartbeat, request_label};
use codemason_agent::project::RemoteKind;
use codemason_storage::{AutofixBinding, AutofixWakeup, Storage};
use codemason_types::autofix_text;

use crate::sessions_sidebar_state::relative_age;

/// How Auto-fix treats a bound request, re-exported from
/// [`codemason_agent::autofix`] so the pane and the rest of the app print the
/// same word.
pub use codemason_agent::autofix::AutofixMode;

/// How many of a request's most recent wake-ups a row carries, so a long
/// history cannot grow a card without bound. A row whose request has more says
/// so on a last line ([`AutofixRow::wakeup_lines`]).
pub const WAKEUP_LIMIT: usize = 5;

/// The line a row ends with when its request has had more wake-ups than
/// [`WAKEUP_LIMIT`].
pub const MORE_WAKEUPS: &str = "and earlier wake-ups";

/// The caption above a request's wake-up lines, drawn by the pane and repeated
/// by [`AutofixPanelView::text_lines`] so the two cannot count different rows.
pub const WAKEUPS_LABEL: &str = "Wake-ups";

/// The line under a request that has had no wake-up yet, drawn by the pane and
/// repeated by [`AutofixPanelView::text_lines`].
pub const NO_WAKEUPS: &str = "No wake-ups yet";

/// The line under a request whose wake-up history or attempt counts could not
/// be read, in place of [`NO_WAKEUPS`] and the counts: an unreadable history
/// is not an empty one, and zero attempts would be a fact the panel does not
/// have.
pub const HISTORY_UNREADABLE: &str = "Wake-up history could not be read";

/// The section a request whose session has no project is listed under.
pub const NO_PROJECT_LABEL: &str = "No project";

/// What the pane (and the view's plain text) says when the bindings could not
/// be read.
///
/// It names what could not be read rather than that something went wrong: the
/// rows are missing because the read failed, not because nothing is watched,
/// and the reader needs to know which of the two they are looking at.
pub const READ_ERROR_TEXT: &str = "Could not read the Auto-fix bindings";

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
    /// Wake-ups per kind at the commit last seen, [`TriggerKind::all`] order.
    pub attempts: [(TriggerKind, u32); 3],
    /// The request's most recent wake-ups, newest first, at most
    /// [`WAKEUP_LIMIT`] of them.
    pub wakeups: Vec<AutofixWakeup>,
    /// Whether the request has had more wake-ups than `wakeups` lists.
    pub more_wakeups: bool,
    /// Whether its wake-ups or attempt counts could not be read, so
    /// `wakeups` and `attempts` are empty for want of data, not for want of
    /// wake-ups.
    pub history_unreadable: bool,
    /// What the watcher's last poll read from the forge: merge state, checks
    /// and open review threads; `None` before the first poll.
    pub forge_status: Option<ForgeStatus>,
}

impl AutofixRow {
    /// Whether this row is a **live** pause: waiting on the user to resume a
    /// watch that still exists.
    ///
    /// The view keeps an enabled binding whose request has merged or closed, or
    /// whose session is archived, so the user can still see and open it - but
    /// with `watched == false`, and nothing clears its `paused` flag. Such a row
    /// is not work waiting on anybody, so it is not counted as paused here; this
    /// is the row-level twin of [`codemason_storage::AutofixBinding::is_paused`],
    /// which the sidebar asks.
    ///
    /// # Returns
    ///
    /// `true` for a paused row of an open request on a session that is not
    /// archived.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.mode == AutofixMode::Paused && self.state == "open" && !self.archived
    }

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
        let mut text = self.location();
        if let Some(fact) = self.automerge_fact() {
            text.push_str(" - ");
            text.push_str(fact);
        }
        if let Some(trigger) = &self.last_trigger {
            text.push_str(" - ");
            text.push_str(trigger);
        }
        if self.archived {
            text.push_str(" - ");
            text.push_str(autofix_text::ARCHIVED_FACT);
        }
        text
    }

    /// The forge's view of the request as the card's status line shows it:
    /// merge state, checks and open review threads.
    ///
    /// Only an open request has one: the last poll of a merged or closed
    /// request describes a request that no longer waits on anything.
    ///
    /// # Returns
    ///
    /// e.g. `["CLEAN, mergeable", "checks 13/13 pass", "0 unresolved threads"]`;
    /// empty when there is nothing to show.
    #[must_use]
    pub fn status_facts(&self) -> Vec<String> {
        match &self.forge_status {
            Some(status) if self.state == "open" => status.facts(),
            _ => Vec::new(),
        }
    }

    /// Where the request lives, as one fact: `host/repo - branch`.
    ///
    /// The one form of it: this row's text line and the GUI card's fact list
    /// both draw it, so the two cannot spell it differently.
    ///
    /// # Returns
    ///
    /// e.g. `github.com/owner/repo - fix/branch`.
    #[must_use]
    pub fn location(&self) -> String {
        format!("{} - {}", self.repo, self.branch)
    }

    /// The facts that lead a request's description, before [`Self::location`]:
    /// the ones a reader must never lose to a cut.
    ///
    /// # Returns
    ///
    /// [`autofix_text::WAITING_FACT`] for a paused request, then the Auto-merge
    /// fact ([`Self::automerge_fact`]); empty when it has neither.
    #[must_use]
    pub fn lead_facts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if self.mode == AutofixMode::Paused {
            parts.push(autofix_text::WAITING_FACT.to_string());
        }
        if let Some(fact) = self.automerge_fact() {
            parts.push(fact.to_string());
        }
        parts
    }

    /// The Auto-merge fact for this row: [`autofix_text::AUTOMERGE_FACT`] when
    /// it will merge, [`autofix_text::AUTOMERGE_HELD_FACT`] when Auto-merge is
    /// on but Auto-fix is not running, so nothing will merge; `None` when
    /// Auto-merge is off.
    ///
    /// Auto-merge acts on the watcher's ready verdict, so a paused binding
    /// never merges: saying "auto-merge on" there promised a merge that could
    /// not happen.
    #[must_use]
    pub fn automerge_fact(&self) -> Option<&'static str> {
        match (self.automerge, self.mode) {
            (false, _) => None,
            (true, AutofixMode::On) => Some(autofix_text::AUTOMERGE_FACT),
            (true, AutofixMode::Paused | AutofixMode::Off) => {
                Some(autofix_text::AUTOMERGE_HELD_FACT)
            }
        }
    }

    /// The facts that follow [`Self::location`], in reading order.
    ///
    /// # Returns
    ///
    /// What woke it last, its wake-up counts and whether its session is
    /// archived, e.g. `["CI failed", "ci 2"]`; empty when the request has
    /// nothing to say past where it is. A merged or closed state is not among
    /// them: the card's badge says it.
    #[must_use]
    pub fn trail_facts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(trigger) = &self.last_trigger {
            parts.push(trigger.clone());
        }
        let attempts = self.attempts_text();
        if !attempts.is_empty() {
            parts.push(attempts);
        }
        if self.archived {
            parts.push(autofix_text::ARCHIVED_FACT.to_string());
        }
        parts
    }

    /// The wake-up counts worth showing, as `ci 2  review 1`.
    ///
    /// # Returns
    ///
    /// The non-zero counts joined by two spaces; empty when nothing fired.
    #[must_use]
    pub fn attempts_text(&self) -> String {
        if self.history_unreadable {
            return String::new();
        }
        self.attempts
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(kind, count)| format!("{} {count}", kind.as_str()))
            .collect::<Vec<_>>()
            .join("  ")
    }

    /// The request's wake-ups as the lines under its card: how long ago each
    /// one fired and why.
    ///
    /// Each line is the stored reason with the request label cut from its
    /// front, because the card's own status line names the request and the pane
    /// is narrow. A row recorded before the reason was stored shows what its
    /// kind means instead ([`kind_reason`]).
    ///
    /// # Arguments
    ///
    /// * `now` - the instant the ages are measured at.
    ///
    /// # Returns
    ///
    /// One line per wake-up, newest first, e.g.
    /// `["5m - auto-fix: CI failed (attempt 1/3)"]`, ending with
    /// [`MORE_WAKEUPS`] when the request has had more than [`WAKEUP_LIMIT`];
    /// empty when it has had none.
    #[must_use]
    pub fn wakeup_lines(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut lines: Vec<String> = self
            .wakeups
            .iter()
            .map(|wakeup| {
                let age = relative_age(&wakeup.fired_at, now);
                let age = if age.is_empty() {
                    wakeup.fired_at.clone()
                } else {
                    age
                };
                format!("{age} - {}", self.reason_of(wakeup))
            })
            .collect();
        if self.more_wakeups {
            lines.push(MORE_WAKEUPS.to_string());
        }
        lines
    }

    /// Whether the request has a wake-up section to show: it has been woken, or
    /// its history could not be read.
    ///
    /// A request that was never woken has nothing to report, so neither the
    /// caption nor a "none yet" line is drawn for it. An unreadable history is
    /// not the same fact, so it still says so.
    ///
    /// # Returns
    ///
    /// `true` when the pane draws the section under the card.
    #[must_use]
    pub fn has_wakeup_section(&self) -> bool {
        self.history_unreadable || self.more_wakeups || !self.wakeups.is_empty()
    }

    /// The line drawn when [`Self::wakeup_lines`] is empty: [`NO_WAKEUPS`], or
    /// [`HISTORY_UNREADABLE`] when the history could not be read.
    #[must_use]
    pub fn no_wakeups_text(&self) -> &'static str {
        if self.history_unreadable {
            HISTORY_UNREADABLE
        } else {
            NO_WAKEUPS
        }
    }

    /// Why `wakeup` fired, without the request label its stored summary
    /// repeats and without the space that follows the label.
    ///
    /// # Arguments
    ///
    /// * `wakeup` - the wake-up to explain.
    ///
    /// # Returns
    ///
    /// e.g. `auto-fix: CI failed (attempt 1/3)`; [`kind_reason`] when the row
    /// carries no reason.
    fn reason_of(&self, wakeup: &AutofixWakeup) -> String {
        let stored = wakeup.reason.trim();
        if stored.is_empty() {
            return kind_reason(&wakeup.kind).to_string();
        }
        match stored.strip_prefix(self.label.as_str()) {
            Some(rest) => rest.trim_start().to_string(),
            None => stored.to_string(),
        }
    }
}

/// What a wake-up of `kind` is about, for a row that carries no stored reason.
///
/// A database written before the reason was stored holds `ci`, `conflict` and
/// `review` rows with an empty reason, and "5m - " alone says nothing.
///
/// # Arguments
///
/// * `kind` - the stored trigger kind.
///
/// # Returns
///
/// e.g. `CI failed`; the kind itself when it is one this build does not know.
#[must_use]
pub fn kind_reason(kind: &str) -> &str {
    codemason_types::autofix_text::kind_reason(kind)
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

/// How many of `rows` the watcher polls, and how many are paused waiting on the
/// user.
///
/// The one counting rule every count line uses: a live paused binding is paused,
/// and a row that is retained with `watched == false` and is not paused is
/// neither (its request landed, or its session is archived).
///
/// # Arguments
///
/// * `rows` - the rows to count.
///
/// # Returns
///
/// `(watched, paused)`.
fn count_rows<'a>(rows: impl Iterator<Item = &'a AutofixRow>) -> (usize, usize) {
    let (mut watched, mut paused) = (0, 0);
    for row in rows {
        if row.watched {
            watched += 1;
        } else if row.is_paused() {
            paused += 1;
        }
    }
    (watched, paused)
}

/// The `N watched[, M paused]` phrase both count lines are built from.
///
/// # Arguments
///
/// * `watched` - how many requests the watcher polls.
/// * `paused` - how many are waiting on the user; `0` adds nothing.
///
/// # Returns
///
/// e.g. `3 watched, 1 paused`.
fn count_phrase(watched: usize, paused: usize) -> String {
    let mut text = format!("{watched} watched");
    if paused > 0 {
        text.push_str(&format!(", {paused} paused"));
    }
    text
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
        count_phrase(self.watched_count, self.paused_count)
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
        (self.watched_count, self.paused_count) = count_rows(self.rows.iter());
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
    /// Only a live paused binding is counted as paused, the same rule
    /// [`Self::paused_count`] uses: a binding whose request has been merged or
    /// closed, or whose session is archived, is retained in the view with
    /// `watched == false` and is not work waiting on anybody. Counting it would
    /// tell the user to intervene on a request that needs nothing, so a session
    /// with nothing watched and nothing paused says nothing at all.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose bindings are summarized.
    ///
    /// # Returns
    ///
    /// e.g. `Auto-fix: 2 watched`, `Auto-fix: paused`; `None` when the session
    /// has no binding left to report, so a session that never used Auto-fix, or
    /// whose only request has landed, says nothing.
    #[must_use]
    pub fn session_summary(&self, session_id: &str) -> Option<String> {
        let (watched, paused) =
            count_rows(self.rows.iter().filter(|row| row.session_id == session_id));
        if watched == 0 && paused == 0 {
            return None;
        }
        let text = if watched == 0 {
            "paused".to_string()
        } else {
            count_phrase(watched, paused)
        };
        Some(format!("Auto-fix: {text}"))
    }

    /// The plain text of the view, for a copy or a test.
    ///
    /// An unreadable view says so where the count line would be: "Nothing
    /// watched" would be a claim about the requests, and a failed read is not
    /// the same fact as no request being watched.
    ///
    /// # Arguments
    ///
    /// * `now` - the instant the wake-up ages are measured at.
    ///
    /// # Returns
    ///
    /// The header lines, then one line per section heading and per row: the
    /// row's status line, its supporting line, its attempt counts when it has
    /// any, and its wake-ups under [`WAKEUPS_LABEL`] when it has a section
    /// ([`AutofixRow::has_wakeup_section`]). Those are the rows the pane draws, so this length is what
    /// bounds its scroll offset.
    #[must_use]
    pub fn text_lines(&self, now: DateTime<Utc>) -> Vec<String> {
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
                    row.mode.word(),
                    row.state
                ));
                lines.push(row.details());
                let status = row.status_facts();
                if !status.is_empty() {
                    lines.push(status.join(" - "));
                }
                let attempts = row.attempts_text();
                if !attempts.is_empty() {
                    lines.push(attempts);
                }
                if !row.has_wakeup_section() {
                    continue;
                }
                lines.push(WAKEUPS_LABEL.to_string());
                let wakeups = row.wakeup_lines(now);
                if wakeups.is_empty() {
                    lines.push(row.no_wakeups_text().to_string());
                } else {
                    lines.extend(wakeups);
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
/// * `wakeups` - reads one request's wake-ups, newest first; the builder keeps
///   the newest [`WAKEUP_LIMIT`] and reports whether there were more, so a
///   reader may hand over [`WAKEUP_LIMIT`] + 1 entries to answer that.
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
    wakeups: impl Fn(&AutofixBinding) -> Vec<AutofixWakeup>,
) -> AutofixPanelView {
    let mut rows: Vec<AutofixRow> = Vec::new();
    for binding in bindings {
        let mode = AutofixMode::of(binding.state.enabled, binding.state.paused);
        if mode == AutofixMode::Off {
            continue;
        }
        let counts = TriggerKind::all().map(|kind| (kind, attempts(&binding, kind.as_str())));
        let mut recent = wakeups(&binding);
        let more_wakeups = recent.len() > WAKEUP_LIMIT;
        recent.truncate(WAKEUP_LIMIT);
        rows.push(AutofixRow {
            session_id: binding.request.session_id.clone(),
            session_title: binding.session_title.clone(),
            project_id: binding.project_id.clone(),
            project: binding.project_name.clone(),
            label: request_label(
                RemoteKind::parse(&binding.request.forge),
                binding.request.number,
            ),
            title: binding.request.title.clone(),
            url: binding.request.web_url.clone(),
            repo: format!("{}/{}", binding.request.host, binding.request.repo),
            branch: binding.request.head_branch.clone(),
            state: binding.request.state.clone(),
            mode,
            watched: binding.is_watched(),
            archived: binding.archived,
            last_trigger: binding.state.last_trigger.clone(),
            automerge: binding.state.automerge,
            attempts: counts,
            wakeups: recent,
            more_wakeups,
            history_unreadable: false,
            forge_status: binding
                .state
                .forge_status
                .as_deref()
                .and_then(ForgeStatus::parse),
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
    let (watched_count, paused_count) = count_rows(rows.iter());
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
    // Sessions whose wake-ups or counts could not be read. The closures can
    // only return a value, so they note the failure here and the rows are
    // marked after the view is built: an unreadable history is drawn as
    // unreadable, never as "No wake-ups yet" or zero attempts.
    let unreadable: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::default();
    // Each request's attempt counts, read once per request; `None` when the
    // read failed (and the request is in `unreadable`).
    let counts: std::cell::RefCell<
        std::collections::HashMap<String, Option<std::collections::HashMap<String, u32>>>,
    > = std::cell::RefCell::default();
    let mut view = autofix_view(
        bindings.clone(),
        beat.as_ref(),
        Utc::now(),
        |binding, kind| {
            let Some(sha) = &binding.state.head_sha else {
                return 0;
            };
            let session_id = &binding.request.session_id;
            // Every kind of one request is read in one query, the first time
            // the view asks about that request.
            let mut counts = counts.borrow_mut();
            let by_kind = counts.entry(session_id.clone()).or_insert_with(|| {
                storage
                    .autofix_attempts_by_kind(session_id, sha)
                    .map_err(|e| {
                        tracing::warn!(error = %e, "autofix panel: attempts unreadable");
                        unreadable.borrow_mut().insert(session_id.clone());
                    })
                    .ok()
            });
            by_kind
                .as_ref()
                .and_then(|by_kind| by_kind.get(kind).copied())
                .unwrap_or(0)
        },
        // One more than the panel lists, so the row can say that earlier
        // wake-ups exist instead of ending silently at the cap. The whole
        // request is handed over, not just its session id: the bindings were
        // read above, and a rebind since then would otherwise list the
        // replacement request's wake-ups under the card drawn for the old one.
        |binding| {
            storage
                .autofix_wakeups(&binding.request, WAKEUP_LIMIT + 1)
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "autofix panel: wake-ups unreadable");
                    unreadable
                        .borrow_mut()
                        .insert(binding.request.session_id.clone());
                    Vec::new()
                })
        },
    );
    let unreadable = unreadable.into_inner();
    for row in &mut view.rows {
        row.history_unreadable = unreadable.contains(&row.session_id);
    }
    PanelRead {
        view,
        bindings: Some(bindings),
    }
}
