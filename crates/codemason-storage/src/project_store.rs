//! Project records and per-session checkout data (spec `projects`).
//!
//! A child module of [`crate::storage`] so it can use the connection and its
//! lock macros. Depends on `rusqlite`, `chrono` and `uuid`.

use std::collections::HashMap;

use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

use super::{SessionKind, SessionRow, Storage, session_row_v5};
use crate::project::{
    ProjectRemoteRow, ProjectRow, SessionCheckout, SessionWorktree, default_project_name,
};

/// Column list matching [`project_row`].
const PROJECT_COLUMNS: &str = "id, name, worktree, provider_id, model_id, remote_kind, \
     remote_host, remote_path, remote_url, remote_name, default_branch, remote_checked, \
     created_at, updated_at, archived_at, description, execution_backend";

/// Maps a `projects` row selected with [`PROJECT_COLUMNS`].
fn project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRow> {
    let kind: Option<String> = row.get(5)?;
    let remote = match kind {
        Some(kind) => Some(ProjectRemoteRow {
            kind,
            host: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
            path: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
            url: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
            remote_name: row
                .get::<_, Option<String>>(9)?
                .unwrap_or_else(|| "origin".to_string()),
            default_branch: row.get(10)?,
        }),
        None => None,
    };
    Ok(ProjectRow {
        id: row.get(0)?,
        name: row.get(1)?,
        worktree: row.get(2)?,
        provider_id: row.get(3)?,
        model_id: row.get(4)?,
        description: row.get(15)?,
        execution_backend: row.get(16)?,
        remote,
        remote_checked: row.get::<_, i64>(11)? != 0,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        archived_at: row.get(14)?,
    })
}

/// Returns the project whose worktree is `worktree`, creating it when there
/// is none and restoring it when it was archived.
///
/// Takes a plain connection so the migration can call it inside its
/// transaction.
pub(super) fn ensure_project_on(conn: &Connection, worktree: &str) -> Result<ProjectRow> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO projects (id, name, worktree, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT(worktree) DO UPDATE SET archived_at = NULL",
        params![
            uuid::Uuid::new_v4().to_string(),
            default_project_name(worktree),
            worktree,
            now
        ],
    )?;
    let row = conn.query_row(
        &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE worktree = ?1"),
        params![worktree],
        project_row,
    )?;
    Ok(row)
}

/// Resolves the project id for a new session in `directory`.
///
/// A directory that is some session's own worktree belongs to that session's
/// project. A worktree whose session has been deleted still belongs to the
/// project that created it - the `<name>-<first 8 of the project id>` layout
/// says which, and the migration that re-keys memories reads it too - so
/// resolving it must not mint a second project for the same checkout. Anything
/// else is the project rooted at the directory's work tree root, created when
/// it is not on record.
pub(super) fn project_id_for_directory_on(conn: &Connection, directory: &str) -> Result<String> {
    let root = crate::project::project_root(directory);
    match worktree_project_id_on(conn, &root)? {
        Some(id) => Ok(id),
        None => Ok(ensure_project_on(conn, &root)?.id),
    }
}

/// The project that owns the session worktree `root`; `None` when `root` is no
/// session's worktree. Changes nothing.
fn worktree_project_id_on(conn: &Connection, root: &str) -> Result<Option<String>> {
    let owner: Option<String> = conn
        .query_row(
            "SELECT project_id FROM sessions WHERE worktree = ?1 AND project_id != '' LIMIT 1",
            params![root],
            |r| r.get(0),
        )
        .optional()?;
    match owner {
        Some(id) => Ok(Some(id)),
        None => super::worktree_owner_project_id(conn, root),
    }
}

/// The project that work in `directory` belongs to: the one that owns the
/// session worktree it is in, else the one rooted at its work tree root,
/// archived ones included. Unlike [`project_id_for_directory_on`] it changes
/// nothing, and is `None` when that project is not on record.
pub(super) fn known_project_id_on(conn: &Connection, directory: &str) -> Result<Option<String>> {
    let root = crate::project::project_root(directory);
    if let Some(id) = worktree_project_id_on(conn, &root)? {
        return Ok(Some(id));
    }
    Ok(conn
        .query_row(
            "SELECT id FROM projects WHERE worktree = ?1",
            params![root],
            |r| r.get(0),
        )
        .optional()?)
}

impl Storage {
    /// Returns the project rooted at `worktree`, creating it if needed.
    ///
    /// # Arguments
    ///
    /// * `worktree` - canonical root of the local checkout.
    ///
    /// # Errors
    ///
    /// Returns an error if the database write or read fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// let a = storage.ensure_project("/work/app").unwrap();
    /// let b = storage.ensure_project("/work/app").unwrap();
    /// assert_eq!(a.id, b.id);
    /// assert_eq!(a.name, "app");
    /// ```
    pub fn ensure_project(&self, worktree: &str) -> Result<ProjectRow> {
        let conn = lock_conn!(self)?;
        ensure_project_on(&conn, worktree)
    }

    /// Returns the project a session in `directory` belongs to, creating it
    /// if needed: the owning project when `directory` is a session's own
    /// worktree, otherwise the project rooted at the directory's work tree.
    ///
    /// # Errors
    ///
    /// Returns an error if the database write or read fails.
    pub fn project_for_directory(&self, directory: &str) -> Result<ProjectRow> {
        let conn = lock_conn!(self)?;
        let id = project_id_for_directory_on(&conn, directory)?;
        let row = conn.query_row(
            &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"),
            params![id],
            project_row,
        )?;
        Ok(row)
    }

    /// The id of the project a session working in `directory` belongs to,
    /// creating that project if it is not on record yet.
    ///
    /// A session worktree resolves to the project that owns it; a directory
    /// that is no session's worktree resolves to the project rooted at its git
    /// work tree (see [`crate::project::project_root`]). This is the key
    /// structured memories are scoped by (see
    /// [`Storage::memory_scope`](crate::storage::Storage::memory_scope)).
    ///
    /// # Errors
    ///
    /// Returns an error if the database read or write fails.
    pub fn project_id_for_directory(&self, directory: &str) -> Result<String> {
        let conn = lock_conn!(self)?;
        project_id_for_directory_on(&conn, directory)
    }

    /// Fetches a project by id, archived ones included.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_project(&self, id: &str) -> Result<Option<ProjectRow>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"),
                params![id],
                project_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Fetches the project rooted at `worktree`, archived ones included.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_project_by_worktree(&self, worktree: &str) -> Result<Option<ProjectRow>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE worktree = ?1"),
                params![worktree],
                project_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists the non-archived projects, most recently updated first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_projects(&self) -> Result<Vec<ProjectRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE archived_at IS NULL \
             ORDER BY updated_at DESC, name"
        ))?;
        let rows = stmt
            .query_map([], project_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Finds a non-archived project by exact id, exact name
    /// (case-insensitive), or unique id prefix.
    ///
    /// # Arguments
    ///
    /// * `key` - what the user typed.
    ///
    /// # Returns
    ///
    /// `Ok(None)` when nothing matches.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails, or if `key` matches more than one
    /// project.
    pub fn find_project(&self, key: &str) -> Result<Option<ProjectRow>> {
        let projects = self.list_projects()?;
        if let Some(exact) = projects.iter().find(|p| p.id == key) {
            return Ok(Some(exact.clone()));
        }
        let mut matches: Vec<&ProjectRow> = projects
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case(key))
            .collect();
        if matches.is_empty() && !key.is_empty() {
            matches = projects.iter().filter(|p| p.id.starts_with(key)).collect();
        }
        match matches.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some((*one).clone())),
            many => anyhow::bail!(
                "'{key}' matches {} projects; use the project id instead",
                many.len()
            ),
        }
    }

    /// Sets a project's display name.
    ///
    /// # Errors
    ///
    /// Returns an error if `name` is blank or the update fails.
    pub fn rename_project(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "a project name cannot be empty");
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE projects SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, Utc::now().to_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Sets or clears the base provider/model new sessions start with.
    ///
    /// # Arguments
    ///
    /// * `id` - the project.
    /// * `model` - `(provider_id, model_id)`, or `None` to clear it.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_project_base_model(&self, id: &str, model: Option<(&str, &str)>) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE projects SET provider_id = ?1, model_id = ?2, updated_at = ?3 WHERE id = ?4",
            params![
                model.map(|m| m.0),
                model.map(|m| m.1),
                Utc::now().to_rfc3339(),
                id
            ],
        )?;
        Ok(())
    }

    /// Sets or clears (`None`) the description shown after the project's
    /// name.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_project_description(&self, id: &str, description: Option<&str>) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE projects SET description = ?1, updated_at = ?2 WHERE id = ?3",
            params![description, Utc::now().to_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Sets or clears (`None`: the global one) the execution backend that
    /// sessions created in the project from now on use: a kind (`local`,
    /// `podman`, `docker`, `remote`, `kubernetes`) or the id of a `backends` entry. Existing
    /// sessions keep theirs.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_project_backend(&self, id: &str, backend: Option<&str>) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE projects SET execution_backend = ?1, updated_at = ?2 WHERE id = ?3",
            params![backend, Utc::now().to_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Sets the execution backend session `id` uses (see
    /// [`Self::session_backend`]); `None` returns it to the global one.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_session_backend(&self, id: &str, backend: Option<&str>) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET execution_backend = ?1 WHERE id = ?2",
            params![backend, id],
        )?;
        Ok(())
    }

    /// Gives session `id` the execution backend its project has now, as creating
    /// the session does. Without a setting, or a project, that is the global one.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn follow_project_backend(&self, id: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET execution_backend = \
             (SELECT p.execution_backend FROM projects p WHERE p.id = sessions.project_id) \
             WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// The execution backend a session created in `directory` now would get
    /// from its project; `None` means the global one.
    ///
    /// Unlike creating the session, this neither records a project nor takes
    /// one out of the archive, so a view may call it.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails.
    pub fn new_session_backend(&self, directory: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let backend = conn
            .query_row(
                "SELECT execution_backend FROM projects WHERE id = ?1",
                params![known_project_id_on(&conn, directory)?],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(backend)
    }

    /// The execution backend session `id` was created with; `None` means the
    /// global one. It is the setting of its project, a kind or the id of a
    /// `backends` entry, or, below a job, `job:` and the backend of that job.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_backend(&self, id: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let backend = conn
            .query_row(
                "SELECT execution_backend FROM sessions WHERE id = ?1",
                params![id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(backend)
    }

    /// The execution backend of every session that has its own (see
    /// [`Self::session_backend`]), keyed by session id; sessions on the
    /// global one are absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_backends(&self) -> Result<HashMap<String, String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, execution_backend FROM sessions WHERE execution_backend IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// Records the result of remote detection: the remote, or `None` when
    /// the worktree has no recognised remote. Either way the project is
    /// marked as checked.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_project_remote(&self, id: &str, remote: Option<&ProjectRemoteRow>) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE projects SET remote_kind = ?1, remote_host = ?2, remote_path = ?3, \
             remote_url = ?4, remote_name = ?5, default_branch = ?6, remote_checked = 1, \
             updated_at = ?7 WHERE id = ?8",
            params![
                remote.map(|r| r.kind.as_str()),
                remote.map(|r| r.host.as_str()),
                remote.map(|r| r.path.as_str()),
                remote.map(|r| r.url.as_str()),
                remote.map(|r| r.remote_name.as_str()),
                remote.and_then(|r| r.default_branch.as_deref()),
                Utc::now().to_rfc3339(),
                id
            ],
        )?;
        Ok(())
    }

    /// Removes a project from the list. Its sessions and files are kept; the
    /// project returns when a session is next created in its worktree.
    ///
    /// The session of a workflow run and every session below it do not count as
    /// live here: they are hidden, so a user could not archive them first.
    ///
    /// # Errors
    ///
    /// Returns an error if the project still has live sessions, or if the
    /// update fails.
    pub fn archive_project(&self, id: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let live: i64 = conn.query_row(
            "WITH RECURSIVE hidden(id) AS ( \
                 SELECT id FROM sessions WHERE kind = 'workflow' \
                 UNION SELECT s.id FROM sessions s JOIN hidden h ON s.parent_id = h.id) \
             SELECT COUNT(*) FROM sessions \
             WHERE project_id = ?1 AND archived_at IS NULL \
             AND id NOT IN (SELECT id FROM hidden)",
            params![id],
            |r| r.get(0),
        )?;
        anyhow::ensure!(
            live == 0,
            "the project still has {live} live session(s); archive them first"
        );
        conn.execute(
            "UPDATE projects SET archived_at = ?1 WHERE id = ?2",
            params![Utc::now().to_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Creates an interactive session in a named project, optionally with a
    /// session-owned checkout.
    ///
    /// # Arguments
    ///
    /// * `id` - the new session id.
    /// * `project_id` - the owning project; must exist.
    /// * `directory` - the session's working directory.
    /// * `checkout` - the session's branch and worktree, if it owns one.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist or the insert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::SessionCheckout;
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// let project = storage.ensure_project("/work/app").unwrap();
    /// let checkout = SessionCheckout {
    ///     branch: Some("feature".into()),
    ///     worktree: Some("/work/trees/feature".into()),
    ///     pr_count: None,
    /// };
    /// storage
    ///     .create_session_in_project("s1", &project.id, "/work/trees/feature", &checkout)
    ///     .unwrap();
    /// assert_eq!(storage.session_checkout("s1").unwrap(), Some(checkout));
    /// ```
    pub fn create_session_in_project(
        &self,
        id: &str,
        project_id: &str,
        directory: &str,
        checkout: &SessionCheckout,
    ) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        // One transaction: the caller removes the session's worktree when this
        // fails, which is only safe if a failure leaves no session row behind.
        let tx = conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            params![project_id],
            |r| r.get(0),
        )?;
        anyhow::ensure!(exists, "project not found: {project_id}");
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO sessions \
             (id, project_id, directory, kind, branch, worktree, pr_count, created_at, updated_at, \
              execution_backend) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, \
              (SELECT execution_backend FROM projects WHERE id = ?2))",
            params![
                id,
                project_id,
                directory,
                SessionKind::Interactive.as_str(),
                checkout.branch,
                checkout.worktree,
                checkout.pr_count,
                now
            ],
        )?;
        tx.execute(
            "UPDATE projects SET archived_at = NULL, updated_at = ?1 WHERE id = ?2",
            params![now, project_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The checkout data of one session, or `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_checkout(&self, id: &str) -> Result<Option<SessionCheckout>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                "SELECT branch, worktree, pr_count FROM sessions WHERE id = ?1",
                params![id],
                |r| {
                    Ok(SessionCheckout {
                        branch: r.get(0)?,
                        worktree: r.get(1)?,
                        pr_count: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Checkout data for every non-archived session that has a branch, keyed
    /// by session id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_checkouts(&self) -> Result<HashMap<String, SessionCheckout>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, branch, worktree, pr_count FROM sessions \
             WHERE archived_at IS NULL AND branch IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    SessionCheckout {
                        branch: r.get(1)?,
                        worktree: r.get(2)?,
                        pr_count: r.get(3)?,
                    },
                ))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Sets a session's branch and worktree.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_session_checkout(
        &self,
        id: &str,
        branch: Option<&str>,
        worktree: Option<&str>,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET branch = ?1, worktree = ?2 WHERE id = ?3",
            params![branch, worktree, id],
        )?;
        Ok(())
    }

    /// The session worktrees of a project that only archived sessions use,
    /// as `(session_id, worktree)` pairs.
    ///
    /// A worktree is in use, and so not returned, while any live session
    /// owns it or works in it: a session started with a plain `/session new`
    /// from inside a branch worktree inherits the directory without owning
    /// the worktree, and one may work in a subdirectory of it.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn prunable_session_worktrees(&self, project_id: &str) -> Result<Vec<(String, String)>> {
        let conn = lock_conn_read!(self)?;
        // `substr` rather than `LIKE`: a path may contain `%` or `_`. A
        // subdirectory is matched after either separator, so a Windows
        // `worktree\src` session also keeps the worktree in use.
        let mut stmt = conn.prepare_cached(
            "SELECT id, worktree FROM sessions s \
             WHERE project_id = ?1 AND archived_at IS NOT NULL AND worktree IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM sessions live \
                 WHERE live.archived_at IS NULL \
                 AND (live.worktree = s.worktree \
                      OR live.directory = s.worktree \
                      OR substr(live.directory, 1, length(s.worktree) + 1) \
                         IN (s.worktree || '/', s.worktree || '\\'))) \
             ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Every session worktree on record, for any project, each with the project
    /// it belongs to and whether a live session uses it.
    ///
    /// This is the set the Cleanup dialog compares git's own worktree list
    /// against: a checkout git reports that is absent here is on disk with no
    /// session on record (`codemason_agent::project::worktree::list_worktrees`
    /// supplies the other side). [`Self::session_worktrees`] is the same rows for
    /// one project.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_worktrees_all(&self) -> Result<Vec<SessionWorktree>> {
        let conn = lock_conn_read!(self)?;
        // `substr` rather than `LIKE`: a path may contain `%` or `_`. A
        // subdirectory is matched after either separator, so a Windows
        // `worktree\src` session also marks the worktree live.
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT s.project_id, s.worktree, EXISTS (SELECT 1 FROM sessions live \
                 WHERE live.archived_at IS NULL \
                 AND (live.worktree = s.worktree \
                      OR live.directory = s.worktree \
                      OR substr(live.directory, 1, length(s.worktree) + 1) \
                         IN (s.worktree || '/', s.worktree || '\\'))) AS live \
             FROM sessions s \
             WHERE s.worktree IS NOT NULL \
             ORDER BY s.project_id, s.worktree",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SessionWorktree {
                    project_id: r.get(0)?,
                    path: r.get(1)?,
                    live: r.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The session worktrees of one project, each with whether a live session
    /// uses it.
    ///
    /// The Cleanup dialog lists these so a worktree can be cleared whether or
    /// not an archived session owns it; [`Self::prunable_session_worktrees`] is
    /// the same set with the ones a live session uses removed.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_worktrees(&self, project_id: &str) -> Result<Vec<SessionWorktree>> {
        Ok(self
            .session_worktrees_all()?
            .into_iter()
            .filter(|row| row.project_id == project_id)
            .collect())
    }

    /// The project session `id` belongs to, `None` when the session has no
    /// project on record.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_project_id(&self, id: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        Ok(conn
            .query_row(
                "SELECT project_id FROM sessions WHERE id = ?1 AND project_id != ''",
                params![id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Records that the session worktree at `worktree` was removed from
    /// disk.
    ///
    /// Every session that owned it forgets it (the branch is kept), and
    /// every session whose directory was the worktree or inside it is moved
    /// to `fallback_directory` (the project worktree), so a session that is
    /// unarchived later still has a working directory that exists.
    ///
    /// # Errors
    ///
    /// Returns an error if an update fails.
    pub fn forget_removed_worktree(&self, worktree: &str, fallback_directory: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET directory = ?2 \
             WHERE directory = ?1 \
                OR substr(directory, 1, length(?1) + 1) IN (?1 || '/', ?1 || '\\')",
            params![worktree, fallback_directory],
        )?;
        conn.execute(
            "UPDATE sessions SET worktree = NULL WHERE worktree = ?1",
            params![worktree],
        )?;
        Ok(())
    }

    /// Stores the last known pull/merge request count for every session of
    /// `project_id` on `branch`. `None` marks the count unknown.
    ///
    /// # Returns
    ///
    /// The number of sessions whose stored count changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_branch_pr_count(
        &self,
        project_id: &str,
        branch: &str,
        count: Option<i64>,
    ) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE sessions SET pr_count = ?1 \
             WHERE project_id = ?2 AND branch = ?3 AND pr_count IS NOT ?1",
            params![count, project_id, branch],
        )?;
        Ok(changed)
    }

    /// The largest stored request count of a project's sessions on
    /// `branch`, or `None` when none is known.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn branch_pr_count(&self, project_id: &str, branch: &str) -> Result<Option<i64>> {
        let conn = lock_conn_read!(self)?;
        let count = conn.query_row(
            "SELECT MAX(pr_count) FROM sessions WHERE project_id = ?1 AND branch = ?2",
            params![project_id, branch],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    /// The distinct branches of a project's non-archived sessions.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn project_session_branches(&self, project_id: &str) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT branch FROM sessions \
             WHERE project_id = ?1 AND archived_at IS NULL AND branch IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![project_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The sessions to delete so that nothing of a project's sessions is left:
    /// each one that is not below another session of the project, whether it is
    /// listed, archived or a run of a scheduled job. Workflow runs and the
    /// sessions below them are left out, as [`Self::archive_project`] does.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn project_session_roots(&self, project_id: &str) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "WITH RECURSIVE hidden(id) AS ( \
                 SELECT id FROM sessions WHERE kind = 'workflow' \
                 UNION SELECT s.id FROM sessions s JOIN hidden h ON s.parent_id = h.id) \
             SELECT s.id FROM sessions s \
             WHERE s.project_id = ?1 AND s.id NOT IN (SELECT id FROM hidden) \
             AND NOT EXISTS (SELECT 1 FROM sessions p \
                 WHERE p.id = s.parent_id AND p.project_id = s.project_id)",
        )?;
        let ids = stmt
            .query_map(params![project_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// Whether the project has a workflow run's session that is not in `ids`:
    /// one that stays when `ids` are deleted.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project.
    /// * `ids` - the sessions to leave out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn has_workflow_sessions_besides(&self, project_id: &str, ids: &[String]) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        let found = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions \
             WHERE project_id = ?1 AND kind = 'workflow' \
             AND id NOT IN (SELECT value FROM json_each(?2)))",
            params![project_id, serde_json::to_string(ids)?],
            |r| r.get(0),
        )?;
        Ok(found)
    }

    /// Lists a project's sessions, newest first.
    ///
    /// # Arguments
    ///
    /// * `project_id` - the project.
    /// * `archived` - `true` lists the archived sessions instead of the live
    ///   ones.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_project_sessions(
        &self,
        project_id: &str,
        archived: bool,
    ) -> Result<Vec<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        let filter = if archived {
            "archived_at IS NOT NULL"
        } else {
            "archived_at IS NULL"
        };
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT id, title, project_id, directory, parent_id, version, format_version, \
             created_at, updated_at, archived_at, summary FROM sessions \
             WHERE project_id = ?1 AND {filter} AND parent_id IS NULL AND {} \
             ORDER BY updated_at DESC",
            crate::storage::LISTED_SESSION_KINDS
        ))?;
        let rows = stmt
            .query_map(params![project_id], session_row_v5)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
