//! The Cleanup dialog's inventory: unused session worktrees, swarm folders and
//! team folders, and the removal of the ones a person selects.
//!
//! The Agent menu's **Cleanup** entry ([`App::cleanup_scan`](crate::app::App::cleanup_scan)) scans the
//! three places codemason leaves behind and offers each entry with a checkbox,
//! so a stale worktree, an old swarm folder and a finished team can be cleared
//! in one pass instead of one `/project prune` or `/team delete` each.
//!
//! # What counts as unused
//!
//! - **Worktrees** are the ones [`Storage::prunable_session_worktrees`] names
//!   for a listed project: worktrees only archived sessions use. A live
//!   session that owns the worktree, works in it, or works in a subdirectory of
//!   it keeps it out of the list, and the scan also keeps out a worktree any
//!   open session view of this process is sitting in right now - at the
//!   worktree or anywhere below it ([`path_is_within`]), because a view whose
//!   row still names the worktree can have changed directory to a subdirectory
//!   of it.
//! - **Swarm folders** and **team folders** are the directories
//!   [`TeamStore::list_teams`] finds that no live team manager drives and no
//!   open session view has as its active team. A swarm is an ordinary team
//!   whose name starts `swarm-` ([`SWARM_PREFIX`]), so the two are told apart
//!   by name and removed the same way.
//!
//! The scan decides and the removal re-checks: a folder that became busy
//! between the scan and the Delete is kept with the reason, never removed. The
//! worktree re-check re-reads the storage query (an unarchived owner takes the
//! worktree back out of the unused set) and the open-view directories; the team
//! re-check repeats the open-team and manager guards and runs
//! [`blocking_members`] under [`TeamStore::update`]'s exclusive lock.
//!
//! # Dependencies
//!
//! `codemason-agent` (the worktree and team stores), `codemason-storage` (the
//! unused-worktree query) and `codemason-types` (the event bus).

use std::path::{Path, PathBuf};

use codemason_agent::project::Project;
use codemason_agent::project::worktree::remove_unused_worktree;
use codemason_agent::team::{TeamStatus, TeamStore, blocking_members};
use codemason_types::event::Event;

use crate::app::App;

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
    /// The report as the transcript renders it.
    ///
    /// # Returns
    ///
    /// The counts first, then one line per removed and per kept entry.
    #[must_use]
    pub fn render(&self) -> String {
        let mut text = format!(
            "Removed {} of {} item(s).",
            self.removed.len(),
            self.removed.len() + self.skipped.len()
        );
        for label in &self.removed {
            text.push_str(&format!("\n- removed `{label}`"));
        }
        for skipped in &self.skipped {
            text.push_str(&format!("\n- kept `{skipped}`"));
        }
        text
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
        let mut entries = self.unused_worktrees(&mut problems);
        entries.extend(self.unused_team_folders(&mut problems));
        (entries, problems)
    }

    /// The unused session worktrees of every listed project.
    ///
    /// A worktree is kept when an open view works anywhere inside it, not only
    /// at its root: the storage query only knows what each live session's row
    /// says, so a view sitting at `<worktree>/src` whose row still names the
    /// worktree itself is exactly the case this extra check exists for.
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
                let branch = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                entries.push(CleanupEntry {
                    kind: CleanupKind::Worktree,
                    label: format!("{} / {branch}", project.name),
                    path,
                    project_id: Some(project.id.clone()),
                });
            }
        }
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        entries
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
        directories_in_use
            .iter()
            .any(|dir| path_is_within(dir, path))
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

    /// The swarm and team folders nothing in this process drives.
    fn unused_team_folders(&self, problems: &mut Vec<String>) -> Vec<CleanupEntry> {
        let live = self.live_team_dirs();
        let open = self.open_teams();
        let mut entries = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (name, dir, _project_local) in self.visible_team_dirs(problems) {
            if !seen.insert(dir.clone()) || live.contains(&dir) || open.contains(&name) {
                continue;
            }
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
            });
        }
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        entries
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
    /// through [`remove_unused_worktree`], which refuses one with uncommitted
    /// changes; a team folder goes through the guard `/team cleanup` uses
    /// ([`blocking_members`]) and then `remove_dir_all`.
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
        let mut report = CleanupReport::default();
        let mut projects: std::collections::HashMap<String, Project> =
            std::collections::HashMap::new();
        // The directories every open view works in are read once: no removal here
        // moves a view, so the set cannot change under this loop while this
        // process holds it. The unused-worktree set is deliberately *not* cached
        // that way - see `cleanup_recheck_worktree`.
        let directories_in_use = self.directories_in_use();
        for entry in entries {
            match entry.kind {
                CleanupKind::Worktree => {
                    let project = match self.cleanup_project(&entry.project_id, &mut projects) {
                        Ok(project) => project,
                        Err(reason) => {
                            report.skipped.push(format!("{}: {reason}", entry.label));
                            continue;
                        }
                    };
                    if let Err(reason) =
                        self.cleanup_recheck_worktree(&project, &entry.path, &directories_in_use)
                    {
                        report.skipped.push(format!("{}: {reason}", entry.label));
                        continue;
                    }
                    match remove_unused_worktree(&self.storage, &project, &entry.path) {
                        Ok(_) => report.removed.push(entry.label.clone()),
                        Err(reason) => report.skipped.push(format!("{}: {reason}", entry.label)),
                    }
                }
                CleanupKind::Swarm | CleanupKind::Team => {
                    self.remove_team_folder(entry, &mut report).await;
                }
            }
        }
        report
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
            .any(|candidate| candidate == path);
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
    async fn remove_team_folder(&mut self, entry: &CleanupEntry, report: &mut CleanupReport) {
        if self.live_team_dirs().contains(&entry.path) {
            report.skipped.push(format!(
                "{}: a live team manager still drives it",
                entry.label
            ));
            return;
        }
        // The scan kept out a team an open view already has; a view can acquire
        // it while the dialog is up, so ask again before touching anything.
        if self.open_teams().iter().any(|name| name == &entry.label) {
            report.skipped.push(format!(
                "{}: an open session has this team active",
                entry.label
            ));
            return;
        }
        if let Err(e) = TeamStore::load(&entry.path) {
            report.skipped.push(format!("{}: {e}", entry.label));
            return;
        }
        // A swarm's auto-complete jobs write into the directory; stop them
        // before it is removed, exactly as `/team cleanup` does. This awaits, so
        // the roster is re-read under the lock afterwards rather than before.
        if entry.kind == CleanupKind::Swarm {
            self.stop_swarm_autocomplete(&entry.label).await;
        }
        // Disband under the exclusive lock, refusing inside it when the roster
        // has become live since the scan: `mutate` runs while the lock is held,
        // so the leader's bind or spawn cannot interleave between the check and
        // the write. A failed write means the config is not the one just
        // checked, so the directory must not be removed.
        let lead_session_id = match TeamStore::update(&entry.path, |config| {
            let refusal =
                blocking_members(config.members.iter().map(|m| (m.name.as_str(), m.status)));
            if !refusal.is_empty() {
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

    /// Drop a removed team from this process's view: the state every session
    /// view holds for it (`SessionView::forget_team`) and its manager in the
    /// Teams pane.
    ///
    /// # Arguments
    ///
    /// * `team_name` - the team whose folder was removed.
    /// * `team_dir` - that folder, when there was one: only views whose own
    ///   project resolves the name to it are reset, so a parked session with
    ///   a same-named team in another project keeps it. `None` (a team that
    ///   only lived in memory) resets the focused view alone.
    pub(crate) fn forget_removed_team(&mut self, team_name: &str, team_dir: Option<&Path>) {
        self.forget_team_in_views(team_name, team_dir);
        self.drop_team_from_pane(team_name);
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
fn resolves_to(directory: &Path, team_name: &str, team_dir: &Path) -> bool {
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
