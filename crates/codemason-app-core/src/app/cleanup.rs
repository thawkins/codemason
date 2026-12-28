//! The Cleanup dialog's inventory: session worktrees, swarm folders and team
//! folders, and the removal of the ones a person selects.
//!
//! The Agent menu's **Cleanup** entry ([`App::cleanup_scan`](crate::app::App::cleanup_scan))
//! scans the three places codemason leaves behind and offers each entry with a
//! checkbox, so a stale worktree, an old swarm folder and a finished team can be
//! cleared in one pass instead of one `/project prune` or `/team delete` each.
//! Two inventories are built from that scan:
//!
//! - [`App::cleanup_entries`] is the conservative one: only what nothing is
//!   using, so a caller may remove every entry without asking (this is what the
//!   prune paths use).
//! - [`App::cleanup_inventory`] is what the dialog lists: **every** session
//!   worktree of every listed project and every swarm and team folder this
//!   instance can see, each carrying the reason it is protected from removal in
//!   [`CleanupEntry::protection`]. A protected row is removed only when the
//!   person ticks the dialog's Force checkbox ([`App::cleanup_selected_with`]).
//!
//! # What counts as unused
//!
//! - **Worktrees** are the ones [`Storage::prunable_session_worktrees`] names
//!   for a listed project: worktrees only archived sessions use. A live
//!   session that owns the worktree, works in it, or works in a subdirectory of
//!   it keeps it out of the unused list, and the scan also keeps out a worktree
//!   any open session view of this process is sitting in right now - at the
//!   worktree or anywhere below it ([`path_is_within`]), because a view whose
//!   row still names the worktree can have changed directory to a subdirectory
//!   of it. [`App::cleanup_inventory`] lists those too, with the reason.
//! - **Swarm folders** and **team folders** are the directories
//!   [`TeamStore::list_teams`] finds that no live team manager drives and no
//!   open session view has as its active team. A swarm is an ordinary team
//!   whose name starts `swarm-` ([`SWARM_PREFIX`]), so the two are told apart
//!   by name and removed the same way.
//!
//! # Worktrees git lists and sessions do not
//!
//! The dialog's worktree tab is built from git rather than from storage: for
//! every listed project it reads
//! [`codemason_agent::project::worktree::list_worktrees`] and compares that with
//! [`Storage::session_worktrees_all`]. A checkout git reports that no session on
//! record owns is a worktree nothing will ever clean up on its own - its session
//! row is gone (deleted, or a database that never saw it) - and it carries
//! [`WorktreeLink::Orphan`], which the dialog draws as the safe row to clear. A
//! checkout a session does own carries [`WorktreeLink::Session`] and is drawn as
//! a warning, because removing it takes a session's working directory with it.
//! Such a row is removed only when the person ticks the dialog's Force checkbox
//! (for the live-session and uncommitted-changes guards) - an orphan needs no
//! force unless it has uncommitted changes.
//!
//! The scan decides and the removal re-checks: a folder that became busy
//! between the scan and the Delete is kept with the reason, never removed. The
//! worktree re-check re-reads the storage query (an unarchived owner takes the
//! worktree back out of the unused set) and the open-view directories; an orphan
//! is re-checked as still unowned by any session and still registered with git.
//! The team re-check repeats the open-team and manager guards and runs
//! [`blocking_members`] under [`TeamStore::update`]'s exclusive lock.
//!
//! # Force
//!
//! A forced pass ([`App::cleanup_selected_with`] with `force`) drops every guard
//! the removal applies, for whichever kinds were ticked:
//!
//! - a worktree loses its two guards - a live session using it, and uncommitted
//!   changes - and is removed with `git worktree remove --force`, so the
//!   checkout and the work in it are lost. It still refuses a path that is no
//!   longer a session worktree of its project, so the checkbox cannot be turned
//!   into arbitrary directory deletion.
//! - a swarm or team folder loses its three - a live manager driving it, an open
//!   session holding it active, and a roster with a live teammate - and is
//!   disbanded and removed anyway. What still drives it is stopped first - its
//!   swarm auto-complete job, its leader sub-agent and its manager's runtime -
//!   so nothing is left writing into a folder that is gone, and this process
//!   forgets the team (`App::forget_removed_team`), because the person asked
//!   for the folder to go rather than for it to be kept until the team finishes.
//!
//! Force drops guards, not validation: an unreadable team config is refused with
//! or without it, because such a directory has not been shown to be a team at
//! all.
//!
//! # Dependencies
//!
//! `codemason-agent` (the worktree and team stores), `codemason-storage` (the
//! worktree queries) and `codemason-types` (the event bus).
//!
//! [`Storage::session_worktrees_all`]: codemason_storage::storage::Storage::session_worktrees_all
//! [`Storage::prunable_session_worktrees`]:
//! codemason_storage::storage::Storage::prunable_session_worktrees

use std::path::{Path, PathBuf};

use codemason_agent::project::Project;
use codemason_agent::project::worktree::{
    comparable_path, default_worktree_root, list_worktrees, remove_worktree, review_worktree_path,
    review_worktrees_dir, worktree_is_dirty,
};
use codemason_agent::team::{TeamManager, TeamStatus, TeamStore, blocking_members};
use codemason_storage::review_is_abandoned;
use codemason_types::event::Event;

use crate::app::App;
use crate::app::project_services::root_of;

/// The team-name prefix a swarm run gives its team (`swarm-<YYYYMMDD-HHMMSS>`).
pub const SWARM_PREFIX: &str = "swarm-";

/// Whether `dir` is `root` itself or sits somewhere inside it.
///
/// Components are compared, not characters: `root` `/a/b` does not contain
/// `/a/bc`, which a string prefix test would claim it does. Both sides are
/// compared as given with no filesystem access, so a directory that no longer
/// exists still matches - which is what a caller re-checking a worktree that
/// another thread is removing needs.
#[must_use]
pub fn path_is_within(dir: &Path, root: &Path) -> bool {
    let mut dir_parts = dir.components();
    root.components().all(|part| dir_parts.next() == Some(part))
}

/// The last path component of an existing worktree, for a row whose git listing
/// named no branch (a detached checkout).
fn worktree_branch_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What kind of leftover an inventory entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupKind {
    /// A session worktree only archived sessions use.
    Worktree,
    /// A `swarm-*` team folder no live manager drives.
    Swarm,
    /// A team folder no live manager drives.
    Team,
}

impl CleanupKind {
    /// The heading this kind is listed under in the dialog.
    #[must_use]
    pub const fn section(self) -> &'static str {
        match self {
            Self::Worktree => "Worktrees",
            Self::Swarm => "Swarm folders",
            Self::Team => "Team folders",
        }
    }
}

/// What a session worktree's row is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeLink {
    /// A session on record owns the checkout (archived or not), so removing it
    /// takes that session's working directory with it. The dialog draws these
    /// rows as a warning.
    Session,
    /// Git lists the checkout but no session on record owns it: the worktree
    /// outlived its session row, or never had one. Nothing but the files on
    /// disk is attached to it, so the dialog draws these rows as the safe ones
    /// to clear.
    Orphan,
}

/// One leftover the Cleanup dialog can remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupEntry {
    /// What kind of leftover this is.
    pub kind: CleanupKind,
    /// What the row is called: the project and branch of a worktree, or the
    /// team's name.
    pub label: String,
    /// The folder itself.
    pub path: PathBuf,
    /// The project a worktree belongs to; `None` for a team folder.
    pub project_id: Option<String>,
    /// Why the entry is protected from removal, `None` when it is not: a live
    /// session uses the worktree, it has uncommitted changes, a live manager
    /// drives the team folder, an open session has it active, or its roster still
    /// has a live teammate. Only the dialog's Force checkbox removes a protected
    /// entry; the scan behind [`App::cleanup_entries`] never produces one.
    pub protection: Option<String>,
    /// What a worktree is attached to ([`WorktreeLink`]); `None` for a team or
    /// swarm folder, which has no such link.
    pub link: Option<WorktreeLink>,
}

/// What a cleanup pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// The labels of the entries that were removed.
    pub removed: Vec<String>,
    /// The entries that were kept, each as `label: reason`.
    pub skipped: Vec<String>,
}

impl CleanupReport {
    /// The counts line: how many of the ticked entries were removed, of how
    /// many there were.
    ///
    /// # Returns
    ///
    /// `Removed <n> of <total> item(s).`
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "Removed {} of {} item(s).",
            self.removed.len(),
            self.removed.len() + self.skipped.len()
        )
    }

    /// The report as the transcript renders it.
    ///
    /// # Returns
    ///
    /// The counts first, then one line per removed and per kept entry.
    #[must_use]
    pub fn render(&self) -> String {
        let mut text = self.summary();
        for label in &self.removed {
            text.push_str(&format!("\n- removed `{label}`"));
        }
        for skipped in &self.skipped {
            text.push_str(&format!("\n- kept `{skipped}`"));
        }
        text
    }
}

/// A cleanup pass in progress: the entries still to look at, what has been
/// removed so far, and the decisions the pass takes once at its start.
///
/// [`App::cleanup_run`] makes one and [`App::cleanup_run_step`] removes one
/// entry per call, so a frontend that must keep drawing (the GUI's progress
/// modal) can show what is being removed between entries.
#[derive(Debug, Clone)]
pub struct CleanupRun {
    /// The entries the person ticked, in the order they are looked at.
    entries: Vec<CleanupEntry>,
    /// How many of them have been looked at.
    next: usize,
    /// Whether a protected entry is removed anyway.
    force: bool,
    /// What the pass has done so far.
    report: CleanupReport,
    /// The directories every open view works in, read when the pass started.
    directories_in_use: Vec<PathBuf>,
    /// The project records the pass has read, by id.
    projects: std::collections::HashMap<String, Project>,
}

impl CleanupRun {
    /// How many entries the pass was given.
    #[must_use]
    pub fn total(&self) -> usize {
        self.entries.len()
    }

    /// How many entries the pass has looked at.
    #[must_use]
    pub fn done(&self) -> usize {
        self.next
    }

    /// Whether every entry has been looked at.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.next >= self.entries.len()
    }

    /// The label of the entry the next step will look at, `None` once the pass
    /// is finished.
    #[must_use]
    pub fn next_label(&self) -> Option<&str> {
        self.entries
            .get(self.next)
            .map(|entry| entry.label.as_str())
    }

    /// The finished pass's report.
    #[must_use]
    pub fn into_report(self) -> CleanupReport {
        self.report
    }
}

impl App {
    /// Every unused worktree, swarm folder and team folder this instance can
    /// see, worktrees first and each group sorted by label.
    ///
    /// A storage failure leaves that one group empty rather than failing the
    /// scan: one unreadable project must not hide the other kinds. The failure
    /// itself is logged at `warn`, and [`Self::cleanup_scan`] additionally
    /// reports it, so a dialog can tell "nothing is unused" from "nothing could
    /// be read".
    #[must_use]
    pub fn cleanup_entries(&self) -> Vec<CleanupEntry> {
        self.cleanup_scan().0
    }

    /// [`Self::cleanup_entries`], with the problems the scan hit.
    ///
    /// # Returns
    ///
    /// The entries it could read, and one line per group it could not, each
    /// naming what failed and why. An empty entry list with an empty problem
    /// list is the honest "nothing unused"; an empty entry list with problems is
    /// a scan that found nothing because it could not look.
    #[must_use]
    pub fn cleanup_scan(&self) -> (Vec<CleanupEntry>, Vec<String>) {
        let mut problems = Vec::new();
        let mut entries = self.worktree_entries(false, &mut problems);
        entries.extend(self.team_folders(false, &mut problems));
        (entries, problems)
    }

    /// What the Cleanup dialog lists: every session worktree of every listed
    /// project and every swarm and team folder this instance can see - each with
    /// the reason it is protected, when it is.
    ///
    /// This is [`Self::cleanup_entries`] widened to everything a person may still
    /// want to clear: a worktree a live session owns as well as an archived
    /// session's leftover, one with uncommitted changes, and a team or swarm
    /// folder a manager drives, an open session holds or whose roster is still
    /// live. Those carry a [`CleanupEntry::protection`], so a row says why it
    /// would be kept and only a forced pass removes it.
    ///
    /// # Returns
    ///
    /// The entries, worktrees first and each group sorted by label, and one line
    /// per group the scan could not read.
    #[must_use]
    pub fn cleanup_inventory(&self) -> (Vec<CleanupEntry>, Vec<String>) {
        let mut problems = Vec::new();
        let mut entries = self.worktree_entries(true, &mut problems);
        entries.extend(self.team_folders(true, &mut problems));
        (entries, problems)
    }

    /// The session worktrees of every listed project.
    ///
    /// # Arguments
    ///
    /// * `all` - `false` lists only the unused ones (what an automatic pass may
    ///   remove), `true` lists every worktree git reports, each with what it is
    ///   attached to and the reason it is protected.
    /// * `problems` - collects one line per project whose worktrees could not be
    ///   read.
    ///
    /// A worktree is kept when an open view works anywhere inside it, not only
    /// at its root: the storage query only knows what each live session's row
    /// says, so a view sitting at `<worktree>/src` whose row still names the
    /// worktree itself is exactly the case this extra check exists for.
    fn worktree_entries(&self, all: bool, problems: &mut Vec<String>) -> Vec<CleanupEntry> {
        if all {
            self.inventory_worktrees(problems)
        } else {
            self.unused_worktrees(problems)
        }
    }

    /// The worktrees only archived sessions use: what an automatic pass may
    /// remove without asking.
    fn unused_worktrees(&self, problems: &mut Vec<String>) -> Vec<CleanupEntry> {
        let mut entries = Vec::new();
        let projects = match self.project_manager().list() {
            Ok(projects) => projects,
            Err(e) => {
                tracing::warn!(error = %e, "cleanup: project list failed");
                problems.push(format!("the project list could not be read: {e}"));
                return entries;
            }
        };
        for project in projects {
            let candidates = match self.prunable_worktree_paths(&project.id) {
                Ok(candidates) => candidates,
                Err(e) => {
                    tracing::warn!(project = %project.id, error = %e, "cleanup: worktree scan failed");
                    problems.push(format!(
                        "the worktrees of project '{}' could not be read: {e}",
                        project.name
                    ));
                    continue;
                }
            };
            for path in candidates {
                if self.worktree_in_use(&path) {
                    continue;
                }
                let branch = worktree_branch_label(&path);
                entries.push(CleanupEntry {
                    kind: CleanupKind::Worktree,
                    label: format!("{} / {branch}", project.name),
                    path,
                    project_id: Some(project.id.clone()),
                    protection: None,
                    link: Some(WorktreeLink::Session),
                });
            }
        }
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        entries
    }

    /// Every worktree git reports for every listed project, each with what it is
    /// attached to: a session on record, or nothing at all.
    ///
    /// The list comes from git, not from storage, so a checkout that outlived
    /// its session row is still listed - that is the case a dialog built from
    /// session rows alone can never show, and the one worth clearing.
    fn inventory_worktrees(&self, problems: &mut Vec<String>) -> Vec<CleanupEntry> {
        let mut entries = Vec::new();
        // Fails closed: without the recorded set every checkout would read as an
        // orphan, which is the opposite of the truth, so nothing is offered.
        let recorded = match self.storage.session_worktrees_all() {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = %e, "cleanup: worktree records unreadable");
                problems.push(format!("the recorded worktrees could not be read: {e}"));
                return entries;
            }
        };
        let projects = match self.project_manager().list() {
            Ok(projects) => projects,
            Err(e) => {
                tracing::warn!(error = %e, "cleanup: project list failed");
                problems.push(format!("the project list could not be read: {e}"));
                return entries;
            }
        };
        // The review engine keeps its own worktrees under `<root>/reviews` (spec
        // `prreview` FR-013, FR-034). They are listed here like any other
        // checkout - a review that crashed or was killed leaves one behind, and
        // this is the one place it could be cleared - and only a worktree a live
        // review holds right now is protected, so the dialog never removes the
        // directory under a running review.
        let root = self.worktree_root.clone().or_else(default_worktree_root);
        let review_dir = root
            .as_deref()
            .map(|root| comparable_path(&review_worktrees_dir(root)));
        for project in projects {
            let held_reviews = match root.as_deref() {
                Some(root) => self.held_review_worktrees(&project, root),
                None => Ok(Vec::new()),
            };
            if let Err(reason) = &held_reviews {
                problems.push(format!("the running reviews could not be read: {reason}"));
            }
            let listings = match list_worktrees(&project) {
                Ok(listings) => listings,
                Err(e) => {
                    tracing::warn!(project = %project.id, error = %e, "cleanup: worktree listing failed");
                    problems.push(format!(
                        "the worktrees of project '{}' could not be read: {e}",
                        project.name
                    ));
                    continue;
                }
            };
            for listing in listings {
                let listed = comparable_path(&listing.path);
                if review_dir
                    .as_ref()
                    .is_some_and(|dir| path_is_within(&listed, dir))
                {
                    let protection = match &held_reviews {
                        Ok(held) if held.contains(&listed) => {
                            Some("a live review is using it".to_string())
                        }
                        Ok(_) => self.worktree_protection(&listing.path, false),
                        // Fail closed: a review may hold this worktree and the
                        // rows that would say so could not be read.
                        Err(reason) => Some(reason.clone()),
                    };
                    let branch = listing
                        .branch
                        .unwrap_or_else(|| worktree_branch_label(&listing.path));
                    entries.push(CleanupEntry {
                        kind: CleanupKind::Worktree,
                        label: format!("{} / {branch}", project.name),
                        path: listing.path,
                        project_id: Some(project.id.clone()),
                        protection,
                        // No session owns a review worktree: it is offered as
                        // the orphan that is safe to clear.
                        link: Some(WorktreeLink::Orphan),
                    });
                    continue;
                }
                let owned = recorded
                    .iter()
                    .any(|row| comparable_path(Path::new(&row.path)) == listed);
                let link = if owned {
                    WorktreeLink::Session
                } else {
                    WorktreeLink::Orphan
                };
                let in_use = owned && self.worktree_in_use(&listing.path);
                let protection = self.worktree_protection(&listing.path, in_use);
                let branch = listing
                    .branch
                    .unwrap_or_else(|| worktree_branch_label(&listing.path));
                entries.push(CleanupEntry {
                    kind: CleanupKind::Worktree,
                    label: format!("{} / {branch}", project.name),
                    path: listing.path,
                    project_id: Some(project.id.clone()),
                    protection,
                    link: Some(link),
                });
            }
        }
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        entries
    }

    /// The review worktrees a live review holds for `project`: the ones this
    /// process's review engine has open, and the worktree of every review row
    /// still `running` that is not abandoned (spec `prreview` FR-013, FR-017,
    /// FR-034) - its owner process is still running and it is younger than the
    /// abandonment window - which is how a review running in another process is
    /// seen.
    ///
    /// Returns the storage error when the running rows could not be read, so
    /// the caller keeps every review worktree rather than guessing.
    fn held_review_worktrees(
        &self,
        project: &Project,
        root: &Path,
    ) -> Result<Vec<PathBuf>, String> {
        let mut held: Vec<PathBuf> = self
            .pr_reviewer
            .get()
            .map(|reviewer| {
                reviewer
                    .active_worktrees()
                    .iter()
                    .map(|path| comparable_path(path))
                    .collect()
            })
            .unwrap_or_default();
        let running = self
            .storage
            .running_pr_reviews()
            .map_err(|e| e.to_string())?;
        let now = chrono::Utc::now();
        for review in running {
            if !review_is_abandoned(&review, now) {
                held.push(comparable_path(&review_worktree_path(
                    root,
                    project,
                    review.number,
                    &review.head_sha,
                )));
            }
        }
        Ok(held)
    }

    /// Why `path` would be kept, when it would: a live session uses it, or it has
    /// changes a commit would pick up.
    ///
    /// A worktree git cannot be asked about is treated as dirty: the guard must
    /// fail closed, or a forced removal would discard work the scan never checked.
    fn worktree_protection(&self, path: &Path, in_use: bool) -> Option<String> {
        if in_use {
            return Some("a live session is using it".to_string());
        }
        if worktree_is_dirty(path).unwrap_or(true) {
            return Some(codemason_agent::project::worktree::UNCOMMITTED_CHANGES.to_string());
        }
        None
    }

    /// The distinct worktree paths storage reports as prunable for one project.
    fn prunable_worktree_paths(&self, project_id: &str) -> Result<Vec<PathBuf>, String> {
        let candidates = self
            .storage
            .prunable_session_worktrees(project_id)
            .map_err(|e| e.to_string())?;
        let mut seen = std::collections::HashSet::new();
        let mut paths = Vec::new();
        for (_session_id, worktree) in candidates {
            let path = PathBuf::from(&worktree);
            if path.is_dir() && seen.insert(path.clone()) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// Whether an open session view of this process is working at `path` or
    /// anywhere inside it.
    ///
    /// The component-aware check is the point: a view at `<worktree>/src` is
    /// using `<worktree>`, so a prefix comparison that crosses a path separator
    /// would wrongly report the checkout as free.
    fn worktree_in_use(&self, path: &std::path::Path) -> bool {
        Self::path_in_use(path, &self.directories_in_use())
    }

    /// [`Self::worktree_in_use`] against a list already gathered by the caller.
    ///
    /// # Arguments
    ///
    /// * `path` - the worktree directory to test.
    /// * `directories_in_use` - the directories open views work in, as
    ///   [`Self::directories_in_use`] returns them.
    fn path_in_use(path: &std::path::Path, directories_in_use: &[PathBuf]) -> bool {
        let path = comparable_path(path);
        directories_in_use
            .iter()
            .any(|dir| path_is_within(&comparable_path(dir), &path))
    }

    /// The directories the focused and every parked session are working in.
    ///
    /// The storage query only knows what each live session's row says; a view
    /// in this process may be sitting somewhere its row does not mention, so
    /// its own directory counts as in use too.
    fn directories_in_use(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if !self.session.directory.as_os_str().is_empty() {
            dirs.push(self.session.directory.clone());
        }
        for view in self.background.iter() {
            if !view.directory.as_os_str().is_empty() {
                dirs.push(view.directory.clone());
            }
        }
        dirs
    }

    /// The swarm and team folders this instance can see.
    ///
    /// # Arguments
    ///
    /// * `all` - `false` lists only the folders nothing drives (what an automatic
    ///   pass may remove), `true` lists every folder reachable from this session,
    ///   each carrying the reason it is protected when something still holds it.
    /// * `problems` - collects one line per team root that could not be listed.
    fn team_folders(&self, all: bool, problems: &mut Vec<String>) -> Vec<CleanupEntry> {
        let live = self.live_team_dirs();
        let open = self.open_teams();
        let mut entries = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (name, dir, _project_local) in self.visible_team_dirs(problems) {
            if !seen.insert(dir.clone()) {
                continue;
            }
            let driven = live.contains(&dir);
            let active = open.contains(&name);
            // The conservative list skips only a folder something drives. A live
            // roster does not skip it: the removal names that reason, so an
            // automatic pass still sees the folder and reports it kept.
            if !all && (driven || active) {
                continue;
            }
            let protection = if all {
                self.team_protection(&dir, driven, active)
            } else {
                None
            };
            let kind = if name.starts_with(SWARM_PREFIX) {
                CleanupKind::Swarm
            } else {
                CleanupKind::Team
            };
            entries.push(CleanupEntry {
                kind,
                label: name,
                path: dir,
                project_id: None,
                protection,
                // A team is not a worktree, so it has no link.
                link: None,
            });
        }
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        entries
    }

    /// Why a team folder would be kept, when it would: a live manager drives it,
    /// an open session has it active, or its roster still has a live teammate.
    ///
    /// The three are the guards [`Self::remove_team_folder`] applies, named here
    /// so a row says why the removal would refuse it and the dialog's Force
    /// checkbox has something to override. A config that cannot be read is
    /// reported as a reason too: the removal refuses such a folder with or
    /// without force, and a row that said nothing would look removable.
    ///
    /// # Arguments
    ///
    /// * `dir` - the team folder.
    /// * `driven` - whether a live manager drives it.
    /// * `active` - whether an open session has it as its active team.
    fn team_protection(&self, dir: &Path, driven: bool, active: bool) -> Option<String> {
        let mut reasons: Vec<String> = Vec::new();
        if driven {
            reasons.push("a live team manager still drives it".to_string());
        }
        if active {
            reasons.push("an open session has this team active".to_string());
        }
        if reasons.is_empty() {
            match TeamStore::load(dir) {
                Ok(store) => {
                    let refusal = blocking_members(
                        store
                            .config
                            .members
                            .iter()
                            .map(|member| (member.name.as_str(), member.status)),
                    );
                    if !refusal.is_empty() {
                        reasons.push(format!(
                            "teammate(s) still live or shutting down: {}",
                            refusal.join(", ")
                        ));
                    }
                }
                Err(e) => reasons.push(format!("its team config could not be read: {e}")),
            }
        }
        if reasons.is_empty() {
            None
        } else {
            Some(reasons.join("; "))
        }
    }

    /// The team directories a live team manager drives right now.
    fn live_team_dirs(&self) -> Vec<PathBuf> {
        self.session_processor
            .team_managers
            .all()
            .into_iter()
            .map(|manager| manager.team_dir.clone())
            .collect()
    }

    /// The teams an open session view has as its active team, focused or
    /// parked.
    fn open_teams(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .session
            .active_team
            .as_ref()
            .map(|team| team.name.clone())
            .into_iter()
            .collect();
        for view in self.background.iter() {
            if let Some(team) = view.active_team.as_ref() {
                names.push(team.name.clone());
            }
        }
        names
    }

    /// Every team directory reachable from this session.
    ///
    /// [`TeamStore::list_teams_checked`] visits the project-local root and the
    /// global one, deduplicating by name (project-local wins). A session running
    /// in a separate worktree has no `.codemason/` above it, so the owning
    /// project's main checkout is listed as well: its teams are the same
    /// project's teams, and leaving them out would hide every one of them.
    ///
    /// `cwd_path` cannot stand in for the main checkout. Once a session has
    /// switched to a branch worktree, `apply_session_directory` sets `cwd_path`
    /// to that session's directory - so `cwd_path` follows the worktree too, and
    /// a "is the session somewhere other than the launch directory" test is
    /// false exactly when the extra root is needed. The checkout is therefore
    /// resolved from storage through the session's own directory, which is the
    /// same route `ProjectManager::resolve_for_dir` takes.
    ///
    /// A root that exists but cannot be listed is reported in `problems` and the
    /// other roots still contribute their teams, so an unreadable team root is
    /// never drawn as "nothing unused".
    fn visible_team_dirs(&self, problems: &mut Vec<String>) -> Vec<(String, PathBuf, bool)> {
        let mut roots: Vec<PathBuf> = vec![self.cwd_path.clone()];
        for root in self.team_discovery_roots(problems) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        let mut teams: Vec<(String, PathBuf, bool)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for root in &roots {
            let found = match TeamStore::list_teams_checked(root) {
                Ok(found) => found,
                Err(e) => {
                    tracing::warn!(root = %root.display(), error = %e, "cleanup: team root unreadable");
                    problems.push(format!(
                        "the teams under '{}' could not be read: {e}",
                        root.display()
                    ));
                    continue;
                }
            };
            for (name, dir, project_local) in found {
                if seen.insert(name.clone()) {
                    teams.push((name, dir, project_local));
                }
            }
        }
        teams
    }

    /// The main checkouts of the projects the focused and parked sessions work
    /// in, for team discovery.
    ///
    /// A directory storage cannot place in a project is skipped: an unreadable
    /// row must not hide the teams the other roots still offer. It is reported
    /// in `problems` rather than dropped silently, so a scan that could not
    /// reach a project's teams does not read as "there are none".
    fn team_discovery_roots(&self, problems: &mut Vec<String>) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for dir in self.directories_in_use() {
            match self
                .storage
                .project_for_directory(&dir.display().to_string())
            {
                Ok(project) => {
                    let worktree = PathBuf::from(&project.worktree);
                    if !worktree.as_os_str().is_empty() {
                        roots.push(worktree);
                    }
                }
                Err(e) => {
                    tracing::warn!(directory = %dir.display(), error = %e, "cleanup: team root unreadable");
                    problems.push(format!(
                        "the teams of '{}' could not be read: {e}",
                        dir.display()
                    ));
                }
            }
        }
        roots
    }

    /// Remove the selected entries, reporting every one.
    ///
    /// Each entry is re-checked before it is touched, so a folder that became
    /// busy after the dialog listed it is kept with the reason. A worktree goes
    /// through [`codemason_agent::project::worktree::remove_unused_worktree`],
    /// which refuses one with uncommitted
    /// changes; a team folder goes through the guard `/team cleanup` uses
    /// ([`blocking_members`]) and then `remove_dir_all`.
    ///
    /// This is [`Self::cleanup_selected_with`] without force: every guard the
    /// scan applied is applied again, and nothing a live session uses is
    /// touched.
    ///
    /// # Arguments
    ///
    /// * `entries` - the entries the person ticked in the Cleanup dialog.
    ///
    /// # Returns
    ///
    /// What was removed and what was kept, with the reason for each keep.
    /// Nothing is written to the transcript here; [`App::report_cleanup`] does
    /// that.
    pub async fn cleanup_selected(&mut self, entries: &[CleanupEntry]) -> CleanupReport {
        self.cleanup_selected_with(entries, false).await
    }

    /// [`Self::cleanup_selected`], with `force` dropping the removal's guards.
    ///
    /// With `force` a worktree a live session is using, or one with uncommitted
    /// changes, is removed anyway ([`remove_worktree`] with `--force`), which
    /// loses the checkout and the work in it. The one question force still asks
    /// is that the path is a session worktree of its project - the checkbox must
    /// not become a way to delete an arbitrary directory - and the sessions that
    /// worked in it are moved to the project worktree afterwards
    /// ([`Storage::forget_removed_worktree`]), so an open session left in the
    /// removed checkout keeps a directory that exists.
    ///
    /// Force reaches team and swarm folders too: a roster with a live teammate, a
    /// folder a live manager drives, and one an open session holds active are all
    /// removed anyway, and this process forgets the team so no view keeps
    /// pointing at the folder. A team config that cannot be read is still
    /// refused, because then the directory has not been shown to be a team.
    ///
    /// # Arguments
    ///
    /// * `entries` - the entries the person ticked.
    /// * `force` - remove protected entries anyway.
    ///
    /// # Returns
    ///
    /// What was removed and what was kept, with the reason for each keep.
    ///
    /// [`Storage::forget_removed_worktree`]:
    /// codemason_storage::storage::Storage::forget_removed_worktree
    pub async fn cleanup_selected_with(
        &mut self,
        entries: &[CleanupEntry],
        force: bool,
    ) -> CleanupReport {
        let mut run = self.cleanup_run(entries, force);
        while !run.is_finished() {
            self.cleanup_run_step(&mut run).await;
        }
        run.into_report()
    }

    /// Start a cleanup pass over `entries` without removing anything yet.
    ///
    /// The pass holds the decisions it takes once - the directories every open
    /// view works in, and the project records it has read - so
    /// [`Self::cleanup_run_step`] can remove one entry per call with the same
    /// guards [`Self::cleanup_selected_with`] applies. A caller that must keep
    /// drawing while folders are removed (the GUI) steps the pass; one that can
    /// wait calls `cleanup_selected_with`, which is this run driven to the end.
    ///
    /// # Arguments
    ///
    /// * `entries` - the entries the person ticked.
    /// * `force` - remove protected entries anyway.
    ///
    /// # Returns
    ///
    /// The pass, holding every entry and nothing done yet.
    #[must_use]
    pub fn cleanup_run(&self, entries: &[CleanupEntry], force: bool) -> CleanupRun {
        CleanupRun {
            entries: entries.to_vec(),
            next: 0,
            force,
            report: CleanupReport::default(),
            // The directories every open view works in are read once: no removal
            // moves a view, so the set cannot change under the pass while this
            // process holds it. The unused-worktree set is deliberately *not*
            // cached that way - see `cleanup_recheck_worktree`.
            directories_in_use: self.directories_in_use(),
            projects: std::collections::HashMap::new(),
        }
    }

    /// Remove the next entry of `run`, re-checking the guards for it, and record
    /// what became of it.
    ///
    /// A finished pass is left alone, so a caller may step once per frame
    /// without asking whether there is work left.
    ///
    /// # Arguments
    ///
    /// * `run` - the pass to step.
    pub async fn cleanup_run_step(&mut self, run: &mut CleanupRun) {
        let Some(entry) = run.entries.get(run.next).cloned() else {
            return;
        };
        match entry.kind {
            CleanupKind::Worktree => {
                match self.cleanup_project(&entry.project_id, &mut run.projects) {
                    // An entry whose project is gone is kept, not guessed at.
                    Err(reason) => run
                        .report
                        .skipped
                        .push(format!("{}: {reason}", entry.label)),
                    Ok(project) => {
                        // An orphan is nobody's checkout, so force does not widen
                        // what may be deleted: the same question is asked with and
                        // without it. A session's worktree keeps the ownership
                        // check under force and the full unused + open-view
                        // re-check otherwise.
                        let recheck = match entry.link {
                            Some(WorktreeLink::Orphan) => {
                                self.cleanup_recheck_orphan(&project, &entry.path)
                            }
                            _ if run.force => {
                                self.cleanup_recheck_worktree_of_project(&project, &entry.path)
                            }
                            _ => self.cleanup_recheck_worktree(
                                &project,
                                &entry.path,
                                &run.directories_in_use,
                            ),
                        };
                        match recheck {
                            Err(reason) => run
                                .report
                                .skipped
                                .push(format!("{}: {reason}", entry.label)),
                            Ok(()) => {
                                // Release codemason's own index for the checkout
                                // before git deletes the directory: on Windows an
                                // open database file inside it makes the removal
                                // fail and the worktree is kept.
                                self.release_project_index(&root_of(&entry.path));
                                match remove_worktree(
                                    &self.storage,
                                    &project,
                                    &entry.path,
                                    run.force,
                                ) {
                                    Ok(_) => run.report.removed.push(entry.label.clone()),
                                    Err(reason) => run
                                        .report
                                        .skipped
                                        .push(format!("{}: {reason}", entry.label)),
                                }
                            }
                        }
                    }
                }
            }
            CleanupKind::Swarm | CleanupKind::Team => {
                self.remove_team_folder(&entry, &mut run.report, run.force)
                    .await;
            }
        }
        run.next += 1;
    }

    /// Re-check that `path` is still an orphan of `project`: git still lists it
    /// as a worktree of that repository, and no session on record owns it.
    ///
    /// A forced pass asks this too. Force drops the live-session and
    /// uncommitted-changes guards; it does not turn the dialog into a way to
    /// delete a checkout a session took back between the scan and the Delete,
    /// which is why the ownership question is asked again here rather than
    /// trusted from the row's [`WorktreeLink`].
    fn cleanup_recheck_orphan(&self, project: &Project, path: &Path) -> Result<(), String> {
        // A review worktree a live review holds is never an orphan this dialog
        // may remove, force or not: the review is still writing in it.
        if let Some(root) = self.worktree_root.clone().or_else(default_worktree_root) {
            let listed = comparable_path(path);
            let held = self.held_review_worktrees(project, &root)?;
            if held.contains(&listed) {
                return Err("a live review is using it".to_string());
            }
        }
        let owned = self
            .storage
            .session_worktrees_all()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|row| comparable_path(Path::new(&row.path)) == comparable_path(path));
        if owned {
            return Err("a session on record owns it again; it is not an orphan".to_string());
        }
        let registered = list_worktrees(project)
            .map_err(|e| e.to_string())?
            .iter()
            .any(|listing| comparable_path(&listing.path) == comparable_path(path));
        if !registered {
            return Err("git no longer lists it as a worktree of this project".to_string());
        }
        Ok(())
    }

    /// Re-check that `path` is still one of `project`'s session worktrees,
    /// whatever its archive state.
    ///
    /// This is the check a forced removal keeps: force drops the "unused" and
    /// "clean" guards, but never the fact that the row named a checkout of this
    /// project. The query is re-read here for the same reason
    /// [`Self::cleanup_recheck_worktree`] re-reads it: a worktree can be
    /// forgotten ([`Storage::forget_removed_worktree`]) between the scan and the
    /// Delete, and a path that no session owns any more is not this dialog's to
    /// delete.
    fn cleanup_recheck_worktree_of_project(
        &self,
        project: &Project,
        path: &Path,
    ) -> Result<(), String> {
        let owned = self
            .storage
            .session_worktrees(&project.id)
            .map_err(|e| e.to_string())?
            .iter()
            .any(|row| comparable_path(Path::new(&row.path)) == comparable_path(path));
        if !owned {
            return Err("no longer a session worktree of this project".to_string());
        }
        Ok(())
    }

    /// Re-check that `path` is still an unused worktree of `project`.
    ///
    /// The dialog holds the entries it drew, so by the time Delete is pressed
    /// the list can be stale: a session that owned the worktree can have been
    /// unarchived, and another session - or another part of this GUI - can have
    /// started working in it or below it. Removing it then would destroy a live
    /// clean checkout and relocate its stored directory
    /// ([`Storage::forget_removed_worktree`]), so both questions are asked
    /// again here rather than trusted from the scan.
    ///
    /// The storage query is re-run per entry rather than once per project. An
    /// earlier removal in the same pass calls
    /// [`Storage::forget_removed_worktree`], and another codemason window can
    /// unarchive a session at any point, so an inventory gathered before the
    /// first removal would still authorise deleting a checkout that a later
    /// entry's owner has taken back. Only the project metadata is cached, and
    /// that is a name and a worktree root rather than an ownership answer.
    ///
    /// # Arguments
    ///
    /// * `project` - the project the worktree belongs to.
    /// * `path` - the worktree directory.
    /// * `directories_in_use` - the directories every open view works in, read
    ///   once by the caller.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the worktree may go, or the reason it must be kept.
    fn cleanup_recheck_worktree(
        &self,
        project: &Project,
        path: &Path,
        directories_in_use: &[PathBuf],
    ) -> Result<(), String> {
        let unused = self
            .prunable_worktree_paths(&project.id)?
            .iter()
            .any(|candidate| comparable_path(candidate) == comparable_path(path));
        if !unused {
            return Err("no longer unused: a live session uses it again".to_string());
        }
        if Self::path_in_use(path, directories_in_use) {
            return Err("an open session is working in it".to_string());
        }
        Ok(())
    }

    /// The project a worktree entry belongs to, cached in `projects`.
    fn cleanup_project(
        &self,
        project_id: &Option<String>,
        projects: &mut std::collections::HashMap<String, Project>,
    ) -> Result<Project, String> {
        let id = project_id
            .as_deref()
            .ok_or_else(|| "the worktree names no project".to_string())?;
        if let Some(project) = projects.get(id) {
            return Ok(project.clone());
        }
        let project = self
            .project_manager()
            .get(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("project `{id}` is no longer listed"))?;
        projects.insert(id.to_string(), project.clone());
        Ok(project)
    }

    /// Remove one swarm or team folder, re-checking that nothing drives it.
    ///
    /// Every guard the scan applied is applied again, because the dialog can sit
    /// open for a while: a view that acquires the team, a leader that binds a
    /// manager, or a teammate that starts working all take the folder out of the
    /// "unused" set after the list was drawn. The roster check runs under
    /// [`TeamStore::update`]'s exclusive lock and its failure aborts the removal,
    /// so a team cannot gain a member between the check and the `Disbanded`
    /// write, and a directory whose config could not be rewritten is left in
    /// place rather than deleted while it may still be live.
    ///
    /// A forced pass (`force`) drops the three guards - a live manager, an open
    /// session's active team, and a roster with a live teammate - so the folder
    /// is removed anyway. The team is then forgotten by this process
    /// ([`Self::forget_removed_team`]), which unbinds its manager and resets
    /// every view that had it active, so the window does not keep pointing at a
    /// folder that is gone. A config that cannot be read is still refused: force
    /// drops the guards, not the check that the directory is a team at all.
    ///
    /// # Order, and why nothing writes into a folder that is going
    ///
    /// A removal stops what still drives the folder *before* the directory goes,
    /// so a late write cannot land in a folder that has already been reported
    /// removed:
    ///
    /// 1. the swarm auto-complete job, which writes tasks and hooks into the
    ///    directory ([`App::stop_swarm_autocomplete_in`]);
    /// 2. the team-leader sub-agent, found by the folder's own recorded
    ///    `lead_session_id`, which drives the team through its tools and is not
    ///    part of the manager's runtime ([`Self::cancel_leader_task`]);
    /// 3. the `Disbanded` write, under the exclusive lock, which is what stops a
    ///    concurrent `spawn_teammate` from re-creating `config.json`;
    /// 4. the manager's own runtime, whose teammates, poll loops and watchdog
    ///    are stopped and awaited ([`TeamManager::shutdown_all`]) and then
    ///    unbound, which also aborts what is left.
    ///
    /// Steps 1, 2 and 4 are scoped by *directory*, not by name: two projects can
    /// each have an `alpha`, and removing one must not cancel the other's leader
    /// or stop its manager and swarm job.
    ///
    /// # Arguments
    ///
    /// * `entry` - the swarm or team folder to remove.
    /// * `report` - collects what became of it.
    /// * `force` - remove it even when a guard says something still holds it.
    async fn remove_team_folder(
        &mut self,
        entry: &CleanupEntry,
        report: &mut CleanupReport,
        force: bool,
    ) {
        if !force && self.live_team_dirs().contains(&entry.path) {
            report.skipped.push(format!(
                "{}: a live team manager still drives it",
                entry.label
            ));
            return;
        }
        // The scan kept out a team an open view already has; a view can acquire
        // it while the dialog is up, so ask again before touching anything.
        if !force && self.open_teams().iter().any(|name| name == &entry.label) {
            report.skipped.push(format!(
                "{}: an open session has this team active",
                entry.label
            ));
            return;
        }
        let store = match TeamStore::load(&entry.path) {
            Ok(store) => store,
            Err(e) => {
                report.skipped.push(format!("{}: {e}", entry.label));
                return;
            }
        };
        // A swarm's auto-complete jobs write into the directory; stop them
        // before it is removed, exactly as `/team cleanup` does. This awaits, so
        // the roster is re-read under the lock afterwards rather than before.
        if entry.kind == CleanupKind::Swarm {
            self.stop_swarm_autocomplete_in(&entry.label, &entry.path)
                .await;
        }
        // The leader is an `AgentManager` task rather than part of the team's
        // runtime, so unbinding the manager would leave it running model and
        // tool calls against a folder that is about to go.
        self.cancel_leader_task(&store.config.lead_session_id).await;
        // Disband under the exclusive lock, refusing inside it when the roster
        // has become live since the scan: `mutate` runs while the lock is held,
        // so the leader's bind or spawn cannot interleave between the check and
        // the write. A failed write means the config is not the one just
        // checked, so the directory must not be removed.
        let lead_session_id = match TeamStore::update(&entry.path, |config| {
            let refusal =
                blocking_members(config.members.iter().map(|m| (m.name.as_str(), m.status)));
            if !refusal.is_empty() && !force {
                return Err(anyhow::anyhow!(
                    "teammate(s) still live or shutting down: {}",
                    refusal.join(", ")
                ));
            }
            config.status = TeamStatus::Disbanded;
            Ok(config.lead_session_id.clone())
        }) {
            Ok(lead_session_id) => lead_session_id,
            Err(e) => {
                report.skipped.push(format!("{}: {e}", entry.label));
                return;
            }
        };
        // The team is Disbanded, so no new teammate can spawn into it; the ones
        // already running still have to be stopped and awaited, or a status
        // write they are in the middle of lands in the folder after it is gone.
        let manager = self.team_manager_for(&entry.path);
        if let Some(manager) = manager.as_ref()
            && let Err(e) = manager.shutdown_all().await
        {
            tracing::warn!(team = %entry.label, error = %e,
                "cleanup: stopping the team's teammates failed");
        }
        if let Some(manager) = manager.clone() {
            self.session_processor.team_managers.remove_if(&manager);
        }
        match std::fs::remove_dir_all(&entry.path) {
            Ok(()) => {
                self.forget_removed_team(&entry.label, Some(&entry.path));
                self.event_bus.publish(Event::TeamCleanedUp {
                    session_id: lead_session_id,
                    team_name: entry.label.clone(),
                });
                report.removed.push(entry.label.clone());
            }
            Err(e) => report.skipped.push(format!("{}: {e}", entry.label)),
        }
    }

    /// The manager, if any, that drives `dir` right now.
    ///
    /// Managers are registered by team name, and a name is unique per project
    /// rather than per machine, so two projects can each have an `alpha`. The
    /// lookup compares each manager's own `team_dir`, so a removal acts on the
    /// manager of the folder it is removing and leaves a same-named team in
    /// another project alone.
    ///
    /// # Arguments
    ///
    /// * `dir` - the team folder the caller is acting on.
    fn team_manager_for(&self, dir: &Path) -> Option<std::sync::Arc<TeamManager>> {
        let dir = comparable_path(dir);
        self.session_processor
            .team_managers
            .all()
            .into_iter()
            .find(|manager| comparable_path(&manager.team_dir) == dir)
    }

    /// Cancel the team-leader sub-agent that leads the team recording
    /// `lead_session_id`.
    ///
    /// The leader is an `AgentManager` task, not part of the team's own runtime,
    /// so stopping the manager leaves it running against a folder that is about
    /// to go (`/team delete` cancels it the same way). It is found by the
    /// session id the folder itself records rather than by the team name, which
    /// another project may share.
    ///
    /// # Arguments
    ///
    /// * `lead_session_id` - the leader session the team's config records.
    async fn cancel_leader_task(&mut self, lead_session_id: &str) {
        let Some(agent_manager) = self.session_processor.agent_manager.get().cloned() else {
            return;
        };
        if codemason_agent::team::leader::cancel_leader_for_session(&agent_manager, lead_session_id)
            .await
        {
            tracing::info!(lead_session_id, "cleanup: cancelled the team's leader");
        }
    }

    /// Drop a removed team from this process's view: the state every session
    /// view holds for it (`SessionView::forget_team`) and its manager in the
    /// Teams pane.
    ///
    /// # Arguments
    ///
    /// * `team_name` - the team whose folder was removed.
    /// * `team_dir` - that folder, when there was one: only views whose own
    ///   project resolves the name to it are reset, so a parked session with
    ///   a same-named team in another project keeps it, and only a manager whose
    ///   own `team_dir` is that folder is unbound. `None` (a team that only
    ///   lived in memory) resets the focused view alone.
    pub(crate) fn forget_removed_team(&mut self, team_name: &str, team_dir: Option<&Path>) {
        self.forget_team_in_views(team_name, team_dir);
        self.drop_team_from_pane_in(team_name, team_dir);
    }

    /// The view half of [`App::forget_removed_team`], without the pane's
    /// manager, for a caller that decides about the manager itself.
    pub(crate) fn forget_team_in_views(&mut self, team_name: &str, team_dir: Option<&Path>) {
        let Some(team_dir) = team_dir else {
            self.session.forget_team(team_name);
            return;
        };
        let fallback = self.cwd_path.clone();
        for view in std::iter::once(&mut self.session).chain(self.background.iter_mut()) {
            let directory = if view.directory.as_os_str().is_empty() {
                fallback.as_path()
            } else {
                view.directory.as_path()
            };
            if resolves_to(directory, team_name, team_dir) {
                view.forget_team(team_name);
            }
        }
    }

    /// Report a cleanup pass in the transcript and the status line.
    ///
    /// # Arguments
    ///
    /// * `report` - what [`App::cleanup_selected`] did.
    pub fn report_cleanup(&mut self, report: &CleanupReport) {
        let text = crate::app::helpers::from_cmd("cleanup", &report.render());
        self.append_assistant_text(&text);
        self.status = format!(
            "cleanup: {} removed, {} kept",
            report.removed.len(),
            report.skipped.len()
        );
    }
}

/// Whether a session working in `directory` would find team `team_name` in
/// `team_dir`: its own project's teams root holds it, or `team_dir` is the
/// global one and the project has no team of that name to shadow it (the
/// lookup order of `codemason_agent::team::find_team_dir`). Compared by the
/// canonical teams root, which still exists after the team folder is gone.
///
/// Public so the removal paths that act on one *folder* can scope a name-keyed
/// registry to it: a team name is unique per project, not per machine, so two
/// projects can each have an `alpha`.
pub(crate) fn resolves_to(directory: &Path, team_name: &str, team_dir: &Path) -> bool {
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let Some(root) = team_dir.parent().map(canonical) else {
        return false;
    };
    if let Some(project) = codemason_agent::team::find_project_teams_dir(directory) {
        let project = canonical(&project);
        if project == root {
            return true;
        }
        if project.join(team_name).is_dir() {
            return false;
        }
    }
    codemason_agent::team::global_teams_dir().is_some_and(|global| canonical(&global) == root)
}
