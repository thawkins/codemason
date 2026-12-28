//! Data refresh for the Tasks and Memory side panels.
//!
//! Both panels show rows read from SQLite and cached on the [`App`]: the
//! session's task list (`session.tasks_cache_rows`) and the project's
//! structured memories (`memory_cache_entries`). Reading them every frame
//! would issue a query per repaint, so each cache carries a dirty flag that
//! the events which change it set (task tool results and task events; memory
//! tool results, a panel delete, `/memory clear`), and a frontend calls the
//! refresh here before drawing the panel. Both frontends share it, so the
//! terminal and the GUI read the same rows.
//!
//! Dependencies: `codemason-storage` (the task and memory tables) and
//! `tracing` for refresh failures.

use codemason_storage::storage::MemoryIdentity;

use super::App;

/// Most memories the Memory panel lists.
const MEMORY_PANEL_LIMIT: usize = 100;

impl App {
    /// Re-read the Tasks panel rows when the cache is dirty.
    ///
    /// The rows belong to the selected agent session, or the primary session
    /// when none is selected (the log panel's resolution). On a storage error
    /// the stale rows are kept and the cache stays dirty, so the panel does
    /// not blank out and the next call retries.
    pub fn refresh_tasks_cache(&mut self) {
        if !self.session.tasks_cache_dirty {
            return;
        }
        let session_id = self
            .session
            .selected_agent_session_id
            .clone()
            .or_else(|| self.session.session_id.clone());
        let rows = match &session_id {
            Some(sid) => self
                .storage
                .list_tasks(sid, None)
                .map_err(|e| e.to_string()),
            None => Ok(Vec::new()),
        };
        match rows {
            Ok(rows) => {
                self.session.tasks_cache_rows = rows;
                self.session.tasks_cache_dirty = false;
            }
            Err(e) => {
                tracing::warn!("tasks panel cache refresh failed: {e}");
                self.session.tasks_cache_dirty = true;
            }
        }
    }

    /// Re-read the Memory panel rows when the cache is dirty, then keep the
    /// panel cursor on a row.
    ///
    /// Lists up to 100 memories of the launch project (`cwd_path`, the real
    /// path the memories table keys on, not the `~`-collapsed `cwd`), sorted
    /// by category then id so the drawn order and the cursor index agree.
    /// The scope is the project that directory belongs to, so the panel shows
    /// what every session in the checkout stored - not only the rows written in
    /// one session's worktree, which is what made the store look empty after a
    /// restart.
    /// Their tags are read in one batch (`memory_cache_tags`).
    /// `memory_row_count` is the number of listed rows (one selectable row
    /// per memory), and `memory_cursor` is clamped to it.
    pub fn refresh_memory_cache(&mut self) {
        if self.memory_cache_dirty {
            let scope = self.storage.memory_scope(&self.cwd_path);
            let count = self.storage.count_memories_in_scope(&scope).unwrap_or(0); // no-error-ok: an unreadable count shows 0, as before
            let mut entries = self
                .storage
                .list_memories_in_scope(&scope, MEMORY_PANEL_LIMIT)
                .unwrap_or_default(); // no-error-ok: an unreadable list shows the empty state
            entries.sort_by(|a, b| a.category.cmp(&b.category).then(a.id.cmp(&b.id)));
            let ids: Vec<i64> = entries.iter().map(|row| row.id).collect();
            self.memory_cache_tags = self
                .storage
                .get_memory_tags_batched(&ids)
                .unwrap_or_default(); // no-error-ok: rows without readable tags show none
            self.memory_cache_count = count;
            self.memory_cache_entries = entries;
            self.memory_cache_dirty = false;
        }
        self.memory_row_count = self.memory_cache_entries.len();
        self.memory_cursor = self
            .memory_cursor
            .min(self.memory_row_count.saturating_sub(1));
    }

    /// Put the Memory panel cursor on row `index` (a click on that row), as
    /// Up/Down move it; an index past the last row selects the last one.
    ///
    /// # Arguments
    ///
    /// * `index` - the row, in the panel's category-then-id order.
    pub fn select_memory_row(&mut self, index: usize) {
        self.memory_cursor = index.min(self.memory_row_count.saturating_sub(1));
    }

    /// Ask to delete the memory on row `index` - the Memory pane's card menu.
    ///
    /// The cursor moves to that row and `pending_memory_delete` carries the
    /// confirmation (the window's memory-delete dialog draws it), so the card
    /// menu asks before it acts and its answer is the same dialog `Delete` on
    /// the cursor row asks. Nothing is deleted until it is confirmed.
    ///
    /// # Arguments
    ///
    /// * `index` - the row whose card asked, in the panel's category-then-id
    ///   order; an index past the last row asks about the last one.
    pub fn prompt_memory_delete_row(&mut self, index: usize) {
        self.select_memory_row(index);
        self.prompt_memory_delete_from_cursor();
    }

    /// Replace the content of the memory `identity` names with `content` - the
    /// Memory pane's editor.
    ///
    /// The content is what the agent will recall, so a blank one is refused
    /// here rather than stored: the caller shows the message it returns and
    /// keeps the memory's old text. The write is the storage layer's own
    /// ([`Storage::update_memory_content_if_unchanged`](codemason_storage::Storage::update_memory_content_if_unchanged)),
    /// which records the memory as updated now and writes only while the row is
    /// still the one `identity` was read from - a memory deleted (and its id
    /// handed to another, possibly another project's) since the editor opened is
    /// reported rather than overwritten. A successful write marks the panel
    /// cache dirty, so the card redraws with the new text.
    ///
    /// # Arguments
    ///
    /// * `identity` - the memory as the pane read it: its id, creation stamp and
    ///   project scope, all of which the write must still match.
    /// * `content` - the text to store, exactly as given: its line breaks and
    ///   its indentation are the memory's own.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the memory was written. `Err` carries what to show the
    /// reader: a blank content, a memory that is gone or has been replaced, or
    /// the storage failure.
    ///
    /// # Errors
    ///
    /// As above: the refusal is the caller's to display, not to log.
    pub fn save_memory_content(
        &mut self,
        identity: &MemoryIdentity,
        content: &str,
    ) -> Result<(), String> {
        let id = identity.id;
        if content.trim().is_empty() {
            return Err("A memory needs some content".to_string());
        }
        match self
            .storage
            .update_memory_content_if_unchanged(identity, content)
        {
            Ok(true) => {
                self.memory_cache_dirty = true;
                self.status = crate::status_text::memory_updated(id);
                self.push_log_no_agent(
                    crate::app::state::LogLevel::Info,
                    format!("memory #{id} edited from panel"),
                );
                Ok(())
            }
            Ok(false) => Err(format!(
                "Memory #{id} was deleted or replaced while you were editing it"
            )),
            Err(e) => {
                tracing::warn!("memory #{id} edit failed: {e}");
                Err(format!("Could not save the memory: {e}"))
            }
        }
    }
}
