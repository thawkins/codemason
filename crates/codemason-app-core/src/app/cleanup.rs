//! The Cleanup dialog's inventory: unused session worktrees, swarm folders and
//! team folders, and the removal of the ones a person selects.
//!
//! The Agent menu's **Cleanup** entry ([`App::cleanup_entries`]) scans the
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
//!   open session view of this process is sitting in right now.
//! - **Swarm folders** and **team folders** are the directories
//!   [`TeamStore::list_teams`] finds that no live team manager drives and no
//!   open session view has as its active team. A swarm is an ordinary team
//!   whose name starts `swarm-` ([`SWARM_PREFIX`]), so the two are told apart
//!   by name and removed the same way.
//!
//! The scan decides and the removal re-checks: a folder that became busy
//! between the scan and the Delete is kept with the reason, never removed.
//!
//! # Dependencies
//!
//! `codemason-agent` (the worktree and team stores), `codemason-storage` (the
//! unused-worktree query) and `codemason-types` (the event bus).

use std::path::PathBuf;

use codemason_agent::project::Project;
use codemason_agent::project::worktree::remove_unused_worktree;
use codemason_agent::team::{TeamStatus, TeamStore, blocking_members};
use codemason_types::event::Event;

use crate::app::App;

/// The team-name prefix a swarm run gives its team (`swarm-<YYYYMMDD-HHMMSS>`).
pub const SWARM_PREFIX: &str = "swarm-";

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
    /// scan: one unreadable project must not hide the other kinds.
    #[must_use]
    pub fn cleanup_entries(&self) -> Vec<CleanupEntry> {
        let mut entries = self.unused_worktrees();
        entries.extend(self.unused_team_folders());
        entries
    }

    /// The unused session worktrees of every listed project.
    fn unused_worktrees(&self) -> Vec<CleanupEntry> {
        let in_use = self.directories_in_use();
        let mut entries = Vec::new();
        let projects = match self.project_manager().list() {
            Ok(projects) => projects,
            Err(e) => {
                tracing::debug!(error = %e, "cleanup: project list failed");
                return entries;
            }
        };
        for project in projects {
            let candidates = match self.storage.prunable_session_worktrees(&project.id) {
                Ok(candidates) => candidates,
                Err(e) => {
                    tracing::debug!(project = %project.id, error = %e, "cleanup: worktree scan failed");
                    continue;
                }
            };
            let mut seen = std::collections::HashSet::new();
            for (_session_id, worktree) in candidates {
                let path = PathBuf::from(&worktree);
                if !seen.insert(path.clone()) || !path.is_dir() || in_use.contains(&path) {
                    continue;
                }
                let branch = path
                    .file_name()
                    .map_or_else(|| worktree.clone(), |n| n.to_string_lossy().into_owned());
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
    fn unused_team_folders(&self) -> Vec<CleanupEntry> {
        let live = self.live_team_dirs();
        let open = self.open_teams();
        let mut entries = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (name, dir, _project_local) in self.visible_team_dirs() {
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
    /// [`TeamStore::list_teams`] visits the project-local root and the global
    /// one, deduplicating by name (project-local wins). A session running in a
    /// separate worktree has no `.codemason/` above it, so the launch
    /// directory's teams are listed as well: they are the same project's teams,
    /// and leaving them out would hide every one of them.
    fn visible_team_dirs(&self) -> Vec<(String, PathBuf, bool)> {
        let mut teams = TeamStore::list_teams(&self.cwd_path);
        let in_worktree = self.session.directory != self.cwd_path
            && !self.session.directory.as_os_str().is_empty();
        if in_worktree {
            let seen: std::collections::HashSet<String> =
                teams.iter().map(|(name, _, _)| name.clone()).collect();
            for entry in TeamStore::list_teams(&self.session.directory) {
                if !seen.contains(&entry.0) {
                    teams.push(entry);
                }
            }
        }
        teams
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
                    match remove_unused_worktree(&self.storage, &project, &entry.path) {
                        Ok(()) => report.removed.push(entry.label.clone()),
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
    async fn remove_team_folder(&mut self, entry: &CleanupEntry, report: &mut CleanupReport) {
        if self.live_team_dirs().contains(&entry.path) {
            report.skipped.push(format!(
                "{}: a live team manager still drives it",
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
        let refusal = blocking_members(
            store
                .config
                .members
                .iter()
                .map(|m| (m.name.as_str(), m.status)),
        );
        if !refusal.is_empty() {
            report.skipped.push(format!(
                "{}: teammate(s) still live or shutting down: {}",
                entry.label,
                refusal.join(", ")
            ));
            return;
        }
        // A swarm's auto-complete jobs write into the directory; stop them
        // before it is removed, exactly as `/team cleanup` does.
        if entry.kind == CleanupKind::Swarm {
            self.stop_swarm_autocomplete(&entry.label).await;
        }
        let lead_session_id = store.config.lead_session_id.clone();
        // Best effort: the directory goes next, so a failed write only loses a
        // status nobody will read.
        if let Err(e) = TeamStore::update(&entry.path, |config| {
            config.status = TeamStatus::Disbanded;
            Ok(())
        }) {
            tracing::debug!(error = %e, team = %entry.label, "cleanup: disbanded status not written");
        }
        match std::fs::remove_dir_all(&entry.path) {
            Ok(()) => {
                self.forget_removed_team(&entry.label);
                self.event_bus.publish(Event::TeamCleanedUp {
                    session_id: lead_session_id,
                    team_name: entry.label.clone(),
                });
                report.removed.push(entry.label.clone());
            }
            Err(e) => report.skipped.push(format!("{}: {e}", entry.label)),
        }
    }

    /// Drop a removed team from this process's view: a session view's open
    /// team, the swarm state that named it, and the pane counts.
    fn forget_removed_team(&mut self, team_name: &str) {
        if self
            .session
            .active_team
            .as_ref()
            .is_some_and(|team| team.name == team_name)
        {
            self.session.active_team = None;
            self.session.team_members.clear();
            self.session.focused_teammate = None;
        }
        for view in self.background.iter_mut() {
            if view
                .active_team
                .as_ref()
                .is_some_and(|team| team.name == team_name)
            {
                view.active_team = None;
                view.team_members.clear();
                view.focused_teammate = None;
            }
        }
        if self
            .session
            .swarm_state
            .as_ref()
            .is_some_and(|s| s.team_name == team_name)
        {
            self.session.swarm_state = None;
        }
        self.session
            .team_message_counts
            .retain(|(team, _), _| team != team_name);
        self.session.team_task_counts_dirty = true;
        self.drop_team_from_pane(team_name);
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
