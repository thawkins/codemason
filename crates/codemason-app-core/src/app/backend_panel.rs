//! `/backend` TUI surface: the active execution backend and the switcher
//! (spec `openhands` T-005; FR-008).
//!
//! FR-008 requires the TUI to surface the active execution backend and the
//! health of every registered backend, and to offer a command to switch the
//! active one. The registry itself is owned by `codemason-agent`
//! ([`codemason_agent::backend::BackendRegistry`]); this module is its read model
//! for the TUI: it builds a fixed list of rows (id, kind, health, connection)
//! when the panel opens, renders them, and persists a switch by writing the
//! `execution_backend` key into the user-global config file.
//!
//! The panel never executes a tool and never re-probes health: a `local` row is
//! always `ok`, a `docker`/`podman` row is `ok` when its runtime resolves on
//! `PATH` (FR-026), a `remote` row is `ok` when a URL and key are configured
//! (FR-030), and a `kubernetes` row is `ok` when its settings and kubeconfig are
//! complete, without connecting (spec `k8sspec` section 7.9). Selecting an
//! `unavailable` row is refused so the switcher cannot leave the session on a
//! backend that cannot run a tool.

use std::path::{Path, PathBuf};

use codemason_agent::backend::BackendRegistry;
use codemason_config::ExecutionBackendKind;
use codemason_storage::SessionKind;

use crate::app::state::{App, LogLevel};

/// The status line after a backend switch could not be persisted.
///
/// A `[warn]` line never expires, so the retry that saves clears this exact
/// message again ([`App::clear_resolved_status`]).
const BACKEND_NOT_SAVED: &str = "[warn] backend: switch not saved";

/// How the startup status line for an unusable `execution_backend` begins
/// (`Config::unknown_execution_backend_warning`); a saved switch clears it.
const BACKEND_UNKNOWN: &str = "[warn] execution_backend";

/// One row of the `/backend` panel - a registered backend and its health.
#[derive(Debug, Clone)]
pub struct BackendPanelRow {
    /// The stable registry id.
    pub id: String,
    /// The display name.
    pub name: String,
    /// The backend kind label (`local`, `docker`, `podman`, `remote`, `kubernetes`).
    pub kind: &'static str,
    /// Whether this row is the active backend.
    pub active: bool,
    /// The health label (`ok`, `unavailable`, `unknown`).
    pub health: &'static str,
    /// Whether the health is `ok`, for the selectable/dim decision without a
    /// string comparison.
    pub health_ok: bool,
    /// A human-readable detail for a non-`ok` health, if any.
    pub detail: Option<String>,
    /// The secret-free connection summary (FR-035).
    pub connection: String,
}

impl BackendPanelRow {
    /// Whether this row can be selected: its health is `ok`.
    #[must_use]
    pub fn is_selectable(&self) -> bool {
        self.health_ok
    }
}

/// The `/backend` switcher panel state, present while it is open (FR-008).
///
/// The rows are a snapshot taken when the panel opened, so a frame render and a
/// keypress see a fixed list without re-reading the config or probing `PATH`.
#[derive(Debug, Clone)]
pub struct BackendPanelState {
    /// Every registered backend, in registry order (`local` first).
    pub rows: Vec<BackendPanelRow>,
    /// Block-cursor position within [`Self::rows`].
    pub cursor: usize,
    /// The warning for an `execution_backend` value that names no usable
    /// backend, shown above the rows.
    pub warning: Option<String>,
}

/// The id of the entry tools run on when `config` is used with the backend
/// `label` (a kind or an entry's id), as a turn resolves it, or `None` when no
/// such entry is registered.
fn entry_in_use(config: &codemason_config::Config, cwd: &Path, label: &str) -> Option<String> {
    let config = config.with_backend(label)?;
    BackendRegistry::from_config(&config, cwd)
        .selected(&config)
        .map(|entry| entry.id().to_string())
}

/// The `execution_backend` value that selects the entry `id` of `kind`, or
/// `None` when no value does.
///
/// The kind label is preferred, but it only reaches the first entry of its
/// kind. The object form covers an id that is itself a kind label. Each value
/// is resolved before it is accepted: one that selects another entry, or
/// nothing at all, would run tools outside the sandbox the user picked.
fn value_selecting(
    config: &codemason_config::Config,
    cwd: &Path,
    id: &str,
    kind: ExecutionBackendKind,
) -> Option<serde_json::Value> {
    if kind.is_local() {
        return Some(kind.as_str().into());
    }
    [
        kind.as_str().into(),
        id.into(),
        serde_json::json!({ "id": id }),
    ]
    .into_iter()
    .find(|value: &serde_json::Value| {
        let mut candidate = config.clone();
        candidate.execution_backend = serde_json::from_value(value.clone()).ok();
        candidate.effective_execution_backend() == kind
            && entry_in_use(&candidate, cwd, kind.as_str()).as_deref() == Some(id)
    })
}

/// What a project or session stores to run tools on the entry `id` of `kind`,
/// or `None` when nothing it can store does.
///
/// Unlike [`value_selecting`] this prefers the id: a stored kind follows the
/// global backend, so a later global switch would move the session to another
/// entry. The kind is stored for an entry that is not in `backends`.
pub(super) fn stored_backend<'a>(
    config: &codemason_config::Config,
    cwd: &Path,
    id: &'a str,
    kind: ExecutionBackendKind,
) -> Option<&'a str> {
    if kind.is_local() {
        return Some(kind.as_str());
    }
    [id, kind.as_str()]
        .into_iter()
        .find(|label| entry_in_use(config, cwd, label).as_deref() == Some(id))
}

impl BackendPanelState {
    /// Build the panel from the configured backends, marking the entry that
    /// tools run on with `active_backend` (a kind or an entry's id) as active
    /// and parking the cursor on it.
    #[must_use]
    pub fn build(config: &codemason_config::Config, cwd: &Path, active_backend: &str) -> Self {
        let registry = BackendRegistry::from_config(config, cwd);
        let active_id = entry_in_use(config, cwd, active_backend);
        let rows: Vec<BackendPanelRow> = registry
            .entries()
            .iter()
            .map(|entry| BackendPanelRow {
                id: entry.id().to_string(),
                name: entry.name().to_string(),
                kind: entry.kind().as_str(),
                active: active_id.as_deref() == Some(entry.id()),
                health: entry.health().as_str(),
                health_ok: entry.health().is_ok(),
                detail: entry.detail().map(str::to_string),
                connection: entry.connection().summary(),
            })
            .collect();
        let cursor = rows.iter().position(|row| row.active).unwrap_or(0);
        Self {
            rows,
            cursor,
            warning: config.unknown_execution_backend_warning(),
        }
    }

    /// The number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows (never in practice: `local` is always present).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The highlighted row, or `None` when the panel has no rows.
    #[must_use]
    pub fn selected(&self) -> Option<&BackendPanelRow> {
        self.rows.get(self.cursor)
    }

    /// Move the highlight up one row (a no-op at the first row).
    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    /// Move the highlight down one row (a no-op at the last row).
    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.rows.len() {
            self.cursor += 1;
        }
    }
}

impl App {
    /// Open the `/backend` switcher panel, snapshotting the registry (FR-008).
    pub fn open_backend_panel(&mut self) {
        let config = codemason_agent::Config::load_for(&self.cwd_path).unwrap_or_default();
        self.backend_panel = Some(self.snapshot_backend_panel(&config));
    }

    /// The panel for the focused session. A session below a sandboxed job runs
    /// on the entry of the job, not on the one the config selects.
    fn snapshot_backend_panel(&self, config: &codemason_config::Config) -> BackendPanelState {
        let mut panel =
            BackendPanelState::build(config, &self.cwd_path, &self.session.active_backend);
        if let Some(backend) = self.job_sandbox_of_session() {
            let entry = config.backend_entry(&backend).map(|entry| &entry.id);
            let used = panel.rows.iter().position(|row| match entry {
                Some(id) => row.id == *id,
                None => row.kind == backend.trim().to_ascii_lowercase(),
            });
            for (index, row) in panel.rows.iter_mut().enumerate() {
                row.active = Some(index) == used;
            }
            panel.cursor = used.unwrap_or(0);
        }
        panel
    }

    /// The sandbox of the job that the focused session belongs to. `None` below a
    /// `local` job: such a session may be moved to a sandbox.
    fn job_sandbox_of_session(&self) -> Option<String> {
        let id = self.session.session_id.as_deref()?;
        let stored = match self.storage.session_backend(id) {
            Ok(stored) => stored?,
            Err(e) => {
                tracing::warn!(error = %e, "session backend not read");
                return None;
            }
        };
        codemason_config::job_sandbox(&stored).map(str::to_string)
    }

    /// Whether the focused session is the one a scheduled job of the app runs in.
    fn is_scheduled_job_session(&self) -> bool {
        let Some(id) = self.session.session_id.as_deref() else {
            return false;
        };
        match self.storage.session_kind(id) {
            Ok(kind) => kind == Some(SessionKind::Scheduled),
            Err(e) => {
                tracing::warn!(error = %e, "session kind not read");
                false
            }
        }
    }

    /// Dismiss the `/backend` panel (`Esc`).
    pub fn close_backend_panel(&mut self) {
        self.backend_panel = None;
    }

    /// Move the panel highlight up (`Up`).
    pub fn backend_panel_move_up(&mut self) {
        if let Some(panel) = self.backend_panel.as_mut() {
            panel.move_up();
        }
    }

    /// Move the panel highlight down (`Down`).
    pub fn backend_panel_move_down(&mut self) {
        if let Some(panel) = self.backend_panel.as_mut() {
            panel.move_down();
        }
    }

    /// Switch the active backend to the highlighted row (`Enter`), leaving the
    /// panel open so the new active row is visible.
    pub fn backend_panel_activate_selected(&mut self) {
        let Some(row) = self
            .backend_panel
            .as_ref()
            .and_then(BackendPanelState::selected)
        else {
            return;
        };
        let id = row.id.clone();
        let kind = row.kind;
        let health = row.health;
        let detail = row.detail.clone();
        self.activate_backend_row(&id, kind, health, detail.as_deref());
        // Re-snapshot the panel so the active marker follows a successful switch
        // (a refused switch leaves the previous active row correct).
        let config = self.session_processor.load_config_for(&self.cwd_path);
        self.backend_panel = Some(self.snapshot_backend_panel(&config));
    }

    /// Ensure the active backend for this session matches `kind`, without an
    /// interactive panel. `/backend <kind|id>` and the startup sync both use it.
    ///
    /// A selector that names a backend kind with no registered descriptor
    /// (e.g. `remote` on a config that only declares `local`) is still a real
    /// switch: it persists the bare label so the next turn resolves that kind.
    /// An unregistered id is refused with the registry listing. A kind keeps
    /// the active entry when that is of the kind, else takes the first one.
    ///
    /// Returns `true` when a switch was attempted (persisted or already active).
    pub fn switch_backend_by_selector(&mut self, selector: &str) -> bool {
        let config = self.session_processor.load_config_for(&self.cwd_path);
        let panel = BackendPanelState::build(&config, &self.cwd_path, &self.session.active_backend);
        let needle = selector.trim().to_ascii_lowercase();
        if let Some(row) = panel
            .rows
            .iter()
            .find(|row| row.active && row.kind == needle)
            .or_else(|| {
                panel
                    .rows
                    .iter()
                    .find(|row| row.id.to_ascii_lowercase() == needle || row.kind == needle)
            })
        {
            let id = row.id.clone();
            let kind = row.kind;
            let health = row.health;
            let detail = row.detail.clone();
            self.activate_backend_row(&id, kind, health, detail.as_deref());
            return true;
        }
        // No registered entry matched. A bare kind label is still a valid
        // selector: probe a config that selects it so the registry synthesises
        // the row, then apply the same health gate as a panel selection. This
        // keeps `/backend remote` (no URL configured) a refusal rather than a
        // switch to a backend that would fail the next turn (FR-031).
        if let Some(kind) = codemason_config::ExecutionBackendKind::from_label(&needle) {
            let mut probe = (*config).clone();
            probe.execution_backend = Some(codemason_config::ExecutionBackend::Kind(
                kind.as_str().to_string(),
            ));
            let probe_panel = BackendPanelState::build(&probe, &self.cwd_path, kind.as_str());
            if let Some(row) = probe_panel
                .rows
                .iter()
                .find(|row| row.kind == kind.as_str())
            {
                let id = row.id.clone();
                let kind = row.kind;
                let health = row.health;
                let detail = row.detail.clone();
                self.activate_backend_row(&id, kind, health, detail.as_deref());
                return true;
            }
        }
        self.append_assistant_text(&format!(
            "From: /backend\n[warn] No registered backend matches `{selector}`. \
             Use `/backend` to list them."
        ));
        self.status = "backend: unknown".to_string();
        false
    }

    /// Apply a backend selection: refuse an `unavailable` row, no-op when
    /// already active, otherwise persist the switch to the config file.
    fn activate_backend_row(&mut self, id: &str, kind: &str, health: &str, detail: Option<&str>) {
        if health != "ok" {
            let reason = detail.unwrap_or("not reachable");
            self.append_assistant_text(&format!(
                "From: /backend\n[warn] Backend `{id}` is unavailable ({reason}); \
                 the active backend is unchanged."
            ));
            self.status = "backend: unavailable".to_string();
            return;
        }
        let Some(parsed_kind) = ExecutionBackendKind::from_label(kind) else {
            return;
        };
        // Another session in this project may have switched the backend
        // since this one last looked: use the config as it is now, not the
        // cached value.
        let current = codemason_agent::Config::load_for(&self.cwd_path).unwrap_or_default();
        // A sub-agent of a sandboxed job stays in the sandbox of the job.
        if let Some(backend) = self.job_sandbox_of_session() {
            self.append_assistant_text(&format!(
                "From: /backend\n[warn] This session belongs to a job with the backend \
                 `{backend}` and stays there; nothing was changed."
            ));
            self.status = "backend: set by the job".to_string();
            return;
        }
        // Each run sets the session of a scheduled job to the backend of its
        // project, so a sandbox chosen here would be gone at the next run.
        if self.is_scheduled_job_session() {
            self.append_assistant_text(
                "From: /backend\n[warn] This session belongs to a scheduled job, whose runs use \
                 the backend of the project; nothing was changed. Use `/project backend` to \
                 change it.",
            );
            self.status = "backend: set by the project".to_string();
            return;
        }
        // A session created in a project with its own backend keeps that
        // backend whatever the global one is, so the switch applies to it
        // alone and the global setting is left as it is.
        if let Some(session_id) = self.session.session_id.clone()
            && matches!(self.storage.session_backend(&session_id), Ok(Some(_)))
        {
            let Some(stored) = stored_backend(&current, &self.cwd_path, id, parsed_kind) else {
                self.refuse_unselectable_backend(id);
                return;
            };
            match self.storage.set_session_backend(&session_id, Some(stored)) {
                Ok(()) => {
                    self.session.active_backend = stored.to_string();
                    // The sidebar shows each session's backend icon.
                    self.sidebar.dirty = true;
                    // A retry that now saves clears the warning the failed
                    // attempt left behind.
                    self.clear_resolved_status(BACKEND_NOT_SAVED);
                    self.append_assistant_text(&format!(
                        "From: /backend\n[ok] This session now runs tools on **{kind}** \
                         (`{id}`). It has a backend of its own, so the global backend \
                         is unchanged. The change applies to the next turn."
                    ));
                }
                Err(e) => {
                    self.append_assistant_text(&format!(
                        "From: /backend\n[warn] Failed to save the backend switch: {e}"
                    ));
                    self.status = BACKEND_NOT_SAVED.to_string();
                }
            }
            return;
        }
        self.session.active_backend = current.effective_execution_backend().as_str().to_string();
        let in_use = parsed_kind.is_local()
            || entry_in_use(&current, &self.cwd_path, kind).as_deref() == Some(id);
        // `local` standing in for an unusable value is still a real switch: it
        // replaces that value in the file.
        if kind == self.session.active_backend && in_use && !current.has_unknown_execution_backend()
        {
            self.append_assistant_text(&format!(
                "From: /backend\n[i]  `{id}` is already the active execution backend."
            ));
            return;
        }
        let Some(value) = value_selecting(&current, &self.cwd_path, id, parsed_kind) else {
            self.refuse_unselectable_backend(id);
            return;
        };
        match self.persist_active_backend(kind, value) {
            Ok(()) => {
                // Sessions on the global backend show its icon in the sidebar.
                self.sidebar.dirty = true;
                // A retry that now saves clears the warning the failed
                // attempt left behind.
                self.clear_resolved_status(BACKEND_NOT_SAVED);
                self.clear_resolved_status(BACKEND_UNKNOWN);
                self.append_assistant_text(&format!(
                    "From: /backend\n[ok] Active execution backend is now **{kind}** \
                     (`{id}`). The change applies to the next turn."
                ));
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("backend: switched active backend to {kind} ({id})"),
                );
            }
            Err(e) => {
                self.append_assistant_text(&format!(
                    "From: /backend\n[warn] Failed to persist the backend switch: {e}"
                ));
                self.push_log_no_agent(LogLevel::Error, format!("backend: save failed: {e}"));
                self.status = BACKEND_NOT_SAVED.to_string();
            }
        }
    }

    /// Report that no value selects the backend entry `id`.
    fn refuse_unselectable_backend(&mut self, id: &str) {
        self.append_assistant_text(&format!(
            "From: /backend\n[warn] Backend `{id}` cannot be selected: another \
             `backends` entry answers to that name. Give it a unique `id`. The active \
             backend is unchanged."
        ));
        self.status = "backend: unavailable".to_string();
    }

    /// Persist `value` as `execution_backend` into the user-global config file
    /// (see [`Self::backend_config_path`]) and set the in-memory active backend
    /// to `kind`, the kind that value resolves to.
    fn persist_active_backend(
        &mut self,
        kind: &str,
        value: serde_json::Value,
    ) -> Result<(), String> {
        let path = self
            .backend_config_path()
            .ok_or_else(|| "no config destination found".to_string())?;
        // A first switch may be the first write to the user-global config.
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        crate::app::state::atomic_config_update(&path, |json| {
            let obj = json
                .as_object_mut()
                .ok_or_else(|| "config root is not an object".to_string())?;
            obj.insert("execution_backend".to_string(), value);
            Ok(())
        })?;
        self.session.active_backend = kind.to_string();
        // The next turn resolves the backend from the freshly-saved file.
        self.session_processor.invalidate_config_cache();
        Ok(())
    }

    /// The config file a backend switch is written to: the explicit
    /// `--config <file>` in that mode, else the user-global config.
    ///
    /// Never the project-local `.codemason/codemason.json`: a project file may
    /// not set `execution_backend` (it could downgrade the user's sandbox), so
    /// a switch written there would be ignored on the next load. A per-project
    /// backend is chosen in the project's properties instead, which live in the
    /// user's own storage, not in the repository.
    fn backend_config_path(&self) -> Option<PathBuf> {
        codemason_config::Config::config_write_target()
            .or_else(codemason_config::Config::global_config_path)
    }
}
