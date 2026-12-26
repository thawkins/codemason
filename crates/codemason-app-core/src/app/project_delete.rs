//! Deleting a project from the sidebar (its heading's `Delete project`).
//!
//! The project leaves the list together with every session in it; its folder,
//! and the git worktrees of its sessions, stay on disk. Two questions guard
//! it: one for the project, and a second one when it has active sessions
//! ([`RowAction::DeleteProject`]).
//!
//! The app always has a session open, and creating one in a folder lists that
//! folder's project again, so the focus moves to another project before
//! anything is deleted.

use super::state::{App, RowAction};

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
    /// is running, or when storage fails.
    pub(crate) fn request_delete_project(
        &mut self,
        project_id: &str,
        name: &str,
    ) -> Result<(), String> {
        self.ask_delete_project(project_id, name, false)
    }

    /// Opens a delete confirmation for the project: the first question, or the
    /// one about its active sessions when `asks_sessions` is set.
    fn ask_delete_project(
        &mut self,
        project_id: &str,
        name: &str,
        asks_sessions: bool,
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
        let sessions = self.deletable_project_sessions(project_id)?;
        let active = self.active_project_sessions(project_id)?;
        self.open_row_action(RowAction::DeleteProject {
            project_id: project_id.to_string(),
            name: name.to_string(),
            active,
            inactive: sessions.len().saturating_sub(active),
            asks_sessions,
        });
        Ok(())
    }

    /// Acts on a confirmed [`RowAction::DeleteProject`]: asks about the active
    /// sessions the reader has not agreed to delete yet, else deletes.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project.
    /// * `name` - its name.
    /// * `agreed` - how many active sessions the reader agreed to delete.
    ///
    /// # Errors
    ///
    /// Returns a message when a session is running or could not be deleted, or
    /// when there is no other project to move to. The project is kept then.
    pub(super) fn confirm_delete_project(
        &mut self,
        project_id: &str,
        name: &str,
        agreed: usize,
    ) -> Result<(), String> {
        // Counted again: a session can start while a question is open.
        if self.active_project_sessions(project_id)? > agreed {
            return self.ask_delete_project(project_id, name, true);
        }
        let sessions = self.deletable_project_sessions(project_id)?;
        self.leave_project(project_id)?;
        self.delete_sessions_by_id(&sessions)?;
        self.project_manager()
            .remove(project_id)
            .map_err(|e| e.to_string())?;
        self.status = format!("project: `{name}` deleted; its folder is kept");
        Ok(())
    }

    /// How many sessions the sidebar lists for the project, wherever it shows
    /// them (pinned and sectioned ones included).
    fn active_project_sessions(&self, project_id: &str) -> Result<usize, String> {
        self.storage
            .list_project_sessions(project_id, false)
            .map(|rows| rows.len())
            .map_err(|e| e.to_string())
    }

    /// The sessions to delete with the project, refusing when one is running:
    /// checked for all of them first, so a delete never stops half way.
    fn deletable_project_sessions(&self, project_id: &str) -> Result<Vec<String>, String> {
        let roots = self
            .storage
            .project_session_roots(project_id)
            .map_err(|e| e.to_string())?;
        for id in &roots {
            let tree = self
                .storage
                .session_tree_ids(id)
                .map_err(|e| e.to_string())?;
            self.check_tree_idle(id, &tree)?;
        }
        Ok(roots)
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
