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
use codemason_agent::autofix::WatcherHeartbeat;
use codemason_agent::project::RemoteKind;
use codemason_storage::{AutofixBinding, AutofixWakeup};

use crate::sessions_sidebar_state::relative_age;

/// The attempt kinds the watcher counts, in reporting order.
pub const ATTEMPT_KINDS: [&str; 3] = ["ci", "conflict", "review"];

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

/// The section a request whose session has no project is listed under.
pub const NO_PROJECT_LABEL: &str = "No project";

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
    /// The request's most recent wake-ups, newest first, at most
    /// [`WAKEUP_LIMIT`] of them.
    pub wakeups: Vec<AutofixWakeup>,
    /// Whether the request has had more wake-ups than `wakeups` lists.
    pub more_wakeups: bool,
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
    match kind {
        "ci" => "CI failed",
        "conflict" => "merge conflict",
        "review" => "new review comments",
        other => other,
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
}

impl AutofixPanelView {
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

    /// The plain text of the view, for a copy or a test.
    ///
    /// # Arguments
    ///
    /// * `now` - the instant the wake-up ages are measured at.
    ///
    /// # Returns
    ///
    /// The header lines, then one line per section heading and per row: the
    /// row's status line, its supporting line, its attempt counts when it has
    /// any, and its wake-ups under [`WAKEUPS_LABEL`] - or [`NO_WAKEUPS`] when it
    /// has had none. Those are the rows the pane draws, so this length is what
    /// bounds its scroll offset.
    #[must_use]
    pub fn text_lines(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut lines = vec![self.watcher.summary(), self.counts()];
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
                lines.push(WAKEUPS_LABEL.to_string());
                let wakeups = row.wakeup_lines(now);
                if wakeups.is_empty() {
                    lines.push(NO_WAKEUPS.to_string());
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
        let mode = AutofixMode::of(&binding);
        if mode == AutofixMode::Off {
            continue;
        }
        let counts = ATTEMPT_KINDS.map(|kind| (kind, attempts(&binding, kind)));
        let mut recent = wakeups(&binding);
        let more_wakeups = recent.len() > WAKEUP_LIMIT;
        recent.truncate(WAKEUP_LIMIT);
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
            wakeups: recent,
            more_wakeups,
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
    }
}
