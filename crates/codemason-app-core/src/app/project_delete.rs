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
use codemason_agent::backend::hosted::inventory::{cleanup_limits, hosted_backends};
use codemason_config::{Config, ExecutionBackendKind, job_backend};
use codemason_storage::SessionKind;

use super::state::{App, RowAction};
use crate::cron_panel::{card_zone, schedule_summary};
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
            let when = match days {
                0 => "at once".to_string(),
                1 => "after 1 day".to_string(),
                n => format!("after {n} days"),
            };
            format!("Workspace files of {count} {sessions} on Kubernetes are deleted too, {when}")
        };
        by_days.into_iter().map(line).collect()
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
            || self.jobs.iter().any(|job| !shown.jobs.contains(job))
    }
}

/// What becomes of the files of a deleted session that are not in its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Elsewhere {
    /// They are deleted after so many days.
    DeletedAfter(u64),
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
                // The limits as the cleanup reads them, also for two entries
                // with one id.
                let hosted = hosted_backends(config);
                let selected = hosted.iter().find(|backend| backend.selected)?;
                let keep = cleanup_limits(&hosted).get(&selected.id)?.keep;
                Some(Self::DeletedAfter(keep.as_secs() / 86_400))
            }
        }
    }
}

/// The refusal while job `id` runs.
fn running_job(id: &str) -> String {
    format!("scheduled run `{id}` is running; stop it or wait until it ends")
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
            return Err(format!(
                "`{name}` is the only project; open another one before deleting it"
            ));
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
        let running = self
            .storage
            .delete_idle_app_jobs(&jobs, &deleted, self.job_engine.run_owner())
            .map_err(|e| e.to_string())?;
        if let Some(id) = running {
            return Err(running_job(&id));
        }
        self.delete_sessions_by_id(&sessions)
            .and_then(|()| {
                self.project_manager()
                    .remove(project_id)
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| {
                let gone = match jobs.len() {
                    0 => String::new(),
                    1 => "; its 1 scheduled run is deleted".to_string(),
                    n => format!("; its {n} scheduled runs are deleted"),
                };
                format!("project `{name}` could not be deleted completely: {e}{gone}")
            })?;
        self.status = format!("project: `{name}` deleted; its folder is kept");
        Ok(())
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
        let running = storage.running_job(&ids, &deleted, self.job_engine.run_owner());
        if let Some(id) = running.map_err(text)? {
            return Err(running_job(&id));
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
        let mut elsewhere = self.files_elsewhere()?;
        for (row, tree) in rows {
            let workspace_days = self.note_files(&tree, &mut elsewhere, &mut contents.kept)?;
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
            contents.kept.insert("the run history in /cron log");
        }
        let has_workflows = storage.has_workflow_sessions_besides(project_id, &deleted);
        if has_workflows.map_err(text)? {
            contents.kept.insert("its workflow sessions");
        }
        Ok(contents)
    }

    /// Looks up what becomes of the files of a session that is deleted with the
    /// ones below it, `tree`, and adds to `kept` what stays of them.
    ///
    /// Returns after how many days its workspace on Kubernetes is deleted, if it
    /// has one.
    fn note_files(
        &self,
        tree: &[String],
        elsewhere: &mut impl FnMut(&str) -> Option<Elsewhere>,
        kept: &mut BTreeSet<&'static str>,
    ) -> Result<Option<u64>, String> {
        let text = |e: anyhow::Error| e.to_string();
        let mut days = Vec::new();
        for id in tree {
            let checkout = self.storage.session_checkout(id).map_err(text)?;
            if checkout.is_some_and(|it| it.worktree.is_some()) {
                kept.insert("the worktrees of its sessions");
            }
            match elsewhere(id) {
                Some(Elsewhere::DeletedAfter(after)) => days.push(after),
                Some(Elsewhere::Kept(what)) => {
                    kept.insert(what);
                }
                None => {}
            }
        }
        let (Some(first), Some(days)) = (tree.first(), days.into_iter().min()) else {
            return Ok(None);
        };
        // All of a tree share the workspace of the session at its top. That one
        // stays when it is in another project.
        let top = self.storage.root_session_id(first).map_err(text)?;
        Ok((top == *first).then_some(days))
    }

    /// Looks up [`Elsewhere`] by the id of a session, with what is stored and
    /// configured now.
    ///
    /// Refuses while the config cannot be read: the default one has no cluster,
    /// so the question would hide that files are deleted there.
    fn files_elsewhere(&self) -> Result<impl FnMut(&str) -> Option<Elsewhere> + use<>, String> {
        let config = self.session_processor.load_config_in_force();
        let config =
            config.map_err(|e| format!("cannot tell which files would be deleted: {e:#}"))?;
        let stored = self.storage.session_backends().map_err(|e| e.to_string())?;
        // Asked for every session, and there are only a few backends.
        let mut known = HashMap::<Option<String>, Option<Elsewhere>>::new();
        Ok(move |id: &str| {
            let stored = stored.get(id).cloned();
            *known
                .entry(stored)
                .or_insert_with_key(|stored| Elsewhere::of(&config, stored.as_deref()))
        })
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
