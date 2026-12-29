//! Deleting a project from the sidebar (its heading's `Delete project`).
//!
//! The project leaves the list together with every session in it and with the
//! jobs created in it ([`ProjectContents`]); its folder, and the git worktrees
//! of its sessions, stay on disk, and so does the history of its jobs. Two
//! questions guard it: one for the project, and a second one when it has active
//! sessions ([`RowAction::DeleteProject`]). Each lists what goes. That is read
//! again on every answer, and what the reader has not seen is asked about
//! first. The files of sessions on Kubernetes are not on this computer and go
//! too, some days later; the dialog says so, and what stays.
//!
//! The jobs go before the sessions: a job that is due later would otherwise
//! run, and opening its session would list the project again.
//!
//! The app always has a session open, and creating one in a folder lists that
//! folder's project again, so the focus moves to another project before
//! anything is deleted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use codemason_agent::backend::hosted::inventory::{HostedBackend, cleanup_limits, hosted_backends};
use codemason_config::{Config, ExecutionBackendKind, job_backend};
use codemason_storage::{JobSource, SessionKind};

use super::state::{App, RowAction};
use crate::scheduled_panel::{card_zone, schedule_summary};
use crate::sessions_sidebar_state::display_title;

/// A session that is deleted with its project, and the sessions below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToDelete {
    /// The session.
    pub id: String,
    /// Its name on one line, as the sidebar shows it.
    pub name: String,
    /// The sub-agent, teammate and skill sessions that go with it.
    pub below: Vec<String>,
    /// When its session, or one below it, works on Kubernetes: after how many
    /// days the files of its workspace there are deleted.
    pub workspace_days: Option<u64>,
}

/// A job of the app that is deleted with its project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobToDelete {
    /// Its name.
    pub id: String,
    /// When it runs, in words.
    pub schedule: String,
    /// Whether it is paused.
    pub is_paused: bool,
    /// When it was created, which tells it from a later job of the same name.
    pub created_at: DateTime<Utc>,
}

/// All that is deleted with a project, and what stays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectContents {
    /// The sessions the sidebar lists for it, wherever it shows them.
    pub active: Vec<SessionToDelete>,
    /// Its archived sessions.
    pub archived: Vec<SessionToDelete>,
    /// The sessions of the runs of config jobs.
    pub config_runs: Vec<SessionToDelete>,
    /// The rest, such as a sub-agent session whose parent is not in the project.
    pub other: Vec<SessionToDelete>,
    /// The jobs created in the app.
    pub jobs: Vec<JobToDelete>,
    /// What this project has that stays besides its folder, in words.
    pub kept: BTreeSet<&'static str>,
    /// For the Kubernetes entries of the config that one of its sessions is not
    /// on now: after how many days files it left there are deleted. Whether
    /// there are any, only the cluster knows.
    pub left_days: BTreeSet<u64>,
}

impl ProjectContents {
    /// Every session, without the ones below it.
    pub fn sessions(&self) -> impl Iterator<Item = &SessionToDelete> {
        [&self.active, &self.archived, &self.config_runs, &self.other]
            .into_iter()
            .flatten()
    }

    /// Whether nothing goes with the project.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sessions().next().is_none() && self.jobs.is_empty()
    }

    /// What is said about files that are deleted elsewhere: a line for each
    /// number of days after which that happens.
    #[must_use]
    pub fn workspace_lines(&self) -> Vec<String> {
        let mut by_days = BTreeMap::<u64, usize>::new();
        for days in self.sessions().filter_map(|it| it.workspace_days) {
            *by_days.entry(days).or_default() += 1;
        }
        let line = |(days, count)| {
            let sessions = if count == 1 { "session" } else { "sessions" };
            let when = after(days);
            format!("Workspace files of {count} {sessions} on Kubernetes are deleted too, {when}")
        };
        by_days.into_iter().map(line).collect()
    }

    /// The line about files that sessions may have left on Kubernetes when they
    /// were moved off it; `None` when no session can have.
    #[must_use]
    pub fn left_line(&self) -> Option<String> {
        if self.left_days.is_empty() {
            return None;
        }
        let when: Vec<_> = self.left_days.iter().copied().map(after).collect();
        Some(format!(
            "Any files left on Kubernetes are deleted too, {}",
            when.join(" or ")
        ))
    }

    /// The line that says what stays.
    #[must_use]
    pub fn kept_line(&self) -> String {
        let mut kept = self.kept.iter().copied();
        let Some(last) = kept.next_back() else {
            return "Kept: the project's folder".to_string();
        };
        let others: String = kept.map(|it| format!(", {it}")).collect();
        format!("Kept: the project's folder{others} and {last}")
    }

    /// Whether something here is not in `shown`, was not active there, or is
    /// not as it was shown. What is gone since does not count.
    fn adds_to(&self, shown: &Self) -> bool {
        fn ids<'a>(
            sessions: impl Iterator<Item = &'a SessionToDelete>,
        ) -> impl Iterator<Item = &'a String> {
            sessions.flat_map(|it| std::iter::once(&it.id).chain(&it.below))
        }
        let seen: HashSet<_> = ids(shown.sessions()).collect();
        let active: HashSet<_> = shown.active.iter().map(|it| &it.id).collect();
        let days: HashMap<_, _> = shown
            .sessions()
            .map(|it| (&it.id, it.workspace_days))
            .collect();
        ids(self.sessions()).any(|id| !seen.contains(id))
            || self.active.iter().any(|it| !active.contains(&it.id))
            || self.sessions().any(|it| {
                it.workspace_days.is_some() && days.get(&it.id) != Some(&it.workspace_days)
            })
            || !self.left_days.is_subset(&shown.left_days)
            || self.jobs.iter().any(|job| !shown.jobs.contains(job))
    }
}

/// When something is deleted that goes after `days`, in words.
fn after(days: u64) -> String {
    match days {
        0 => "at once".to_string(),
        1 => "after 1 day".to_string(),
        n => format!("after {n} days"),
    }
}

/// After how many days the cleanup deletes the files of a deleted session, by
/// the id of the backend that made them. The limits as the cleanup reads them,
/// also for two entries with one id.
fn cleanup_days(hosted: &[HostedBackend]) -> BTreeMap<String, u64> {
    let limits = cleanup_limits(hosted).into_iter();
    limits
        .map(|(id, limits)| (id, limits.keep.as_secs() / 86_400))
        .collect()
}

/// What becomes of the files of a deleted session that are not in its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Elsewhere {
    /// They are on this hosted backend, and deleted after so many days.
    DeletedAfter(String, u64),
    /// This stays, in words.
    Kept(&'static str),
}

impl Elsewhere {
    /// For a session whose stored backend is `stored`. `None` when it has no
    /// such files, or its backend is not configured: nothing is known then, and
    /// no cleanup deletes them.
    fn of(config: &Config, stored: Option<&str>) -> Option<Self> {
        let switched = match stored {
            Some(stored) => Some(config.with_backend(job_backend(stored).unwrap_or(stored))?),
            None => None,
        };
        let config = switched.as_ref().unwrap_or(config);
        match config.effective_execution_backend() {
            ExecutionBackendKind::Local => None,
            ExecutionBackendKind::Docker => Some(Self::Kept("its Docker volumes")),
            ExecutionBackendKind::Podman => Some(Self::Kept("its Podman volumes")),
            ExecutionBackendKind::Remote => Some(Self::Kept(
                "the copies of its sessions on the remote server",
            )),
            ExecutionBackendKind::Kubernetes => {
                let hosted = hosted_backends(config);
                let selected = hosted.iter().find(|backend| backend.selected)?;
                let days = *cleanup_days(&hosted).get(&selected.id)?;
                Some(Self::DeletedAfter(selected.id.clone(), days))
            }
        }
    }
}

/// The refusal while job `id` runs.
fn running_job((source, id): &(JobSource, String)) -> String {
    let what_to_do = match source {
        JobSource::App => "stop it or wait until it ends",
        // Nothing stops the run of a config job by hand.
        JobSource::Config => "wait until it ends",
    };
    format!("scheduled job `{id}` is running; {what_to_do}")
}

impl App {
    /// Opens the first delete confirmation for project `project_id`.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project the menu was opened on.
    /// * `name` - its name, for the questions.
    ///
    /// # Errors
    ///
    /// Returns a message when it is the only project, when one of its sessions
    /// or jobs is running, or when storage fails.
    pub(crate) fn request_delete_project(
        &mut self,
        project_id: &str,
        name: &str,
    ) -> Result<(), String> {
        let groups = self
            .storage
            .list_sessions_grouped()
            .map_err(|e| e.to_string())?;
        if groups.iter().all(|g| g.project_id == project_id) {
            return Err(crate::status_text::project_is_the_only_one(name));
        }
        let contents = self.project_contents(project_id)?;
        self.open_row_action(RowAction::DeleteProject {
            project_id: project_id.to_string(),
            name: name.to_string(),
            contents: Arc::new(contents),
            asks_sessions: false,
            round: 0,
        });
        Ok(())
    }

    /// Acts on a confirmed [`RowAction::DeleteProject`]: asks about the active
    /// sessions, or about what was added since the question came up, else
    /// deletes.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project.
    /// * `name` - its name.
    /// * `shown` - what the question listed, whether it was the one about the
    ///   active sessions, and its round.
    ///
    /// # Errors
    ///
    /// Returns a message when a session or job is running, when there is no
    /// other project to move to, or when something could not be deleted. The
    /// project is kept then.
    pub(super) fn confirm_delete_project(
        &mut self,
        project_id: &str,
        name: &str,
        (shown, asked_sessions, round): (&ProjectContents, bool, u64),
    ) -> Result<(), String> {
        let contents = self.project_contents(project_id)?;
        let asks_sessions = !contents.active.is_empty();
        if contents.adds_to(shown) || (asks_sessions && !asked_sessions) {
            self.open_row_action(RowAction::DeleteProject {
                project_id: project_id.to_string(),
                name: name.to_string(),
                contents: Arc::new(contents),
                asks_sessions,
                round: round + 1,
            });
            return Ok(());
        }
        self.leave_project(project_id)?;
        let jobs: Vec<String> = contents.jobs.iter().map(|job| job.id.clone()).collect();
        let sessions: Vec<String> = contents.sessions().map(|it| it.id.clone()).collect();
        let below = contents.sessions().flat_map(|it| it.below.clone());
        let deleted: Vec<String> = sessions.iter().cloned().chain(below).collect();
        let busy = self.sessions_with_workflows(project_id, &deleted)?;
        let running = self
            .storage
            .delete_idle_app_jobs(&jobs, &busy, self.job_engine.run_owner())
            .map_err(|e| e.to_string())?;
        if let Some(job) = running {
            return Err(running_job(&job));
        }
        self.delete_sessions_by_id(&sessions)
            .and_then(|()| {
                self.project_manager()
                    .remove(project_id)
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| {
                let gone = crate::status_text::project_jobs_deleted(jobs.len());
                crate::status_text::project_partly_deleted(name, &e) + &gone
            })?;
        self.status = format!("project: `{name}` deleted; its folder is kept");
        Ok(())
    }

    /// `sessions` and those of the workflow runs that jobs started in the
    /// project. The latter are not deleted, but such a run works in the project,
    /// also when it is of a config job, which is in no list of the app's jobs.
    fn sessions_with_workflows(
        &self,
        project_id: &str,
        sessions: &[String],
    ) -> Result<Vec<String>, String> {
        let mut all = self
            .storage
            .job_workflow_sessions_of_project(project_id)
            .map_err(|e| e.to_string())?;
        all.extend_from_slice(sessions);
        Ok(all)
    }

    /// What is deleted with the project, sessions newest first. Refuses when a
    /// session or a job is running: checked for all of them first, so a delete
    /// never stops half way.
    fn project_contents(&self, project_id: &str) -> Result<ProjectContents, String> {
        let text = |e: anyhow::Error| e.to_string();
        let storage = &self.storage;
        let jobs = storage.list_app_jobs_of_project(project_id).map_err(text)?;
        let mut trees = Vec::new();
        for id in storage.project_session_roots(project_id).map_err(text)? {
            let tree = storage.session_tree_ids(&id).map_err(text)?;
            trees.push((id, tree));
        }
        let ids: Vec<String> = jobs.iter().map(|job| job.id.clone()).collect();
        let deleted: Vec<String> = trees.iter().flat_map(|(_, tree)| tree.clone()).collect();
        let busy = self.sessions_with_workflows(project_id, &deleted)?;
        let running = storage.running_job(&ids, &busy, self.job_engine.run_owner());
        if let Some(job) = running.map_err(text)? {
            return Err(running_job(&job));
        }
        let mut contents = ProjectContents {
            jobs: jobs
                .iter()
                .map(|job| JobToDelete {
                    id: job.id.clone(),
                    schedule: schedule_summary(job, card_zone(job)),
                    is_paused: !job.enabled,
                    created_at: job.created_at,
                })
                .collect(),
            ..ProjectContents::default()
        };
        let listed = storage
            .list_project_sessions(project_id, false)
            .map_err(text)?;
        let listed: HashSet<String> = listed.into_iter().map(|row| row.id).collect();
        let mut rows = Vec::new();
        for (id, tree) in trees {
            self.check_tree_idle(&id, &tree)?;
            // `None`: deleted by another process since.
            if let Some(row) = storage.get_session(&id).map_err(text)? {
                rows.push((row, tree));
            }
        }
        rows.sort_by(|(a, _), (b, _)| b.updated_at.cmp(&a.updated_at));
        let (clusters, mut elsewhere) = self.files_elsewhere()?;
        for (row, tree) in rows {
            let workspace_days =
                self.note_files(&tree, &clusters, &mut elsewhere, &mut contents)?;
            let kind = storage.session_kind(&row.id).map_err(text)?;
            let group = if listed.contains(&row.id) {
                &mut contents.active
            } else if kind == Some(SessionKind::ScheduledRun) {
                &mut contents.config_runs
            } else if row.archived_at.is_some() {
                &mut contents.archived
            } else {
                &mut contents.other
            };
            let title = row.title.split_whitespace().collect::<Vec<_>>().join(" ");
            group.push(SessionToDelete {
                name: display_title(&row.id, &title),
                below: tree.into_iter().skip(1).collect(),
                id: row.id,
                workspace_days,
            });
        }
        if !contents.jobs.is_empty() || !contents.config_runs.is_empty() {
            contents.kept.insert("the run history in /scheduled log");
        }
        let has_workflows = storage.has_workflow_sessions_besides(project_id, &deleted);
        if has_workflows.map_err(text)? {
            contents.kept.insert("its workflow sessions");
        }
        Ok(contents)
    }

    /// Looks up what becomes of the files of a session that is deleted with the
    /// ones below it, `tree`, and adds to `contents` what stays of them, and
    /// after how many days those go that it may have left on another one of
    /// `clusters`.
    ///
    /// Returns after how many days its workspace on Kubernetes is deleted, if it
    /// has one.
    fn note_files(
        &self,
        tree: &[String],
        clusters: &BTreeMap<String, u64>,
        elsewhere: &mut impl FnMut(&str) -> Option<Elsewhere>,
        contents: &mut ProjectContents,
    ) -> Result<Option<u64>, String> {
        let text = |e: anyhow::Error| e.to_string();
        let mut now_on = BTreeMap::new();
        for id in tree {
            let checkout = self.storage.session_checkout(id).map_err(text)?;
            if checkout.is_some_and(|it| it.worktree.is_some()) {
                contents.kept.insert("the worktrees of its sessions");
            }
            match elsewhere(id) {
                Some(Elsewhere::DeletedAfter(cluster, days)) => {
                    now_on.insert(cluster, days);
                }
                Some(Elsewhere::Kept(what)) => {
                    contents.kept.insert(what);
                }
                None => {}
            }
        }
        let Some(first) = tree.first() else {
            return Ok(None);
        };
        // All of a tree share the workspace of the session at its top. That one
        // stays when it is in another project.
        let top = self.storage.root_session_id(first).map_err(text)?;
        if top != *first {
            return Ok(None);
        }
        // The cleanup goes by the backend that made a workspace. Which ones a
        // session was on before is not stored, so each may have files of it.
        let others = clusters.iter().filter(|(id, _)| !now_on.contains_key(*id));
        contents.left_days.extend(others.map(|(_, days)| *days));
        Ok(now_on.into_values().min())
    }

    /// The configured clusters as [`cleanup_days`], and a lookup of [`Elsewhere`]
    /// by the id of a session, with what is stored and configured now.
    ///
    /// Refuses while the config cannot be read: the default one has no cluster,
    /// so the question would hide that files are deleted there.
    fn files_elsewhere(
        &self,
    ) -> Result<
        (
            BTreeMap<String, u64>,
            impl FnMut(&str) -> Option<Elsewhere> + use<>,
        ),
        String,
    > {
        let config = self.session_processor.load_config_in_force();
        let config =
            config.map_err(|e| crate::status_text::project_files_unknown(&format!("{e:#}")))?;
        let stored = self.storage.session_backends().map_err(|e| e.to_string())?;
        let clusters = cleanup_days(&hosted_backends(&config));
        // Asked for every session, and there are only a few backends.
        let mut known = HashMap::<Option<String>, Option<Elsewhere>>::new();
        let lookup = move |id: &str| {
            let stored = stored.get(id).cloned();
            known
                .entry(stored)
                .or_insert_with_key(|stored| Elsewhere::of(&config, stored.as_deref()))
                .clone()
        };
        Ok((clusters, lookup))
    }

    /// Whether the focused view works in the project.
    fn is_focused_in_project(&self, project_id: &str) -> Result<bool, String> {
        let owner = match self.session.session_id.as_deref() {
            Some(id) => self.storage.session_project_id(id),
            // Not created yet. Read only: resolving the folder the usual way
            // would list its project again.
            None => {
                let directory = if self.session.directory.as_os_str().is_empty() {
                    &self.cwd_path
                } else {
                    &self.session.directory
                };
                let root =
                    codemason_storage::project::project_root(&directory.display().to_string());
                self.storage
                    .get_project_by_worktree(&root)
                    .map(|row| row.map(|p| p.id))
            }
        }
        .map_err(|e| e.to_string())?;
        Ok(owner.as_deref() == Some(project_id))
    }

    /// Moves the focus out of the project: to an open session of another
    /// project, else to a stored one, else to a new one.
    fn leave_project(&mut self, project_id: &str) -> Result<(), String> {
        if !self.is_focused_in_project(project_id)? {
            return Ok(());
        }
        let open: Vec<String> = self
            .background
            .iter()
            .filter_map(|view| view.session_id.clone())
            .collect();
        for id in open {
            let owner = self
                .storage
                .session_project_id(&id)
                .map_err(|e| e.to_string())?;
            if owner.is_some_and(|owner| owner != project_id) {
                return self.switch_to_session(&id);
            }
        }
        let groups = self
            .storage
            .list_sessions_grouped()
            .map_err(|e| e.to_string())?;
        let mut reason = "there is no other project to move to".to_string();
        for group in groups.into_iter().filter(|g| g.project_id != project_id) {
            let moved = match group.sessions.first() {
                Some(session) => self.switch_to_session(&session.id),
                None => self.open_new_session_in_project(&group.project.into(), None, None),
            };
            match moved {
                Ok(()) => return Ok(()),
                Err(e) => reason = e,
            }
        }
        Err(format!("no other project could be opened: {reason}"))
    }
}
