//! Persistent storage layer backed by `SQLite`.
//!
//! [`Storage`] manages the database lifecycle (open, migrate) and exposes
//! CRUD operations for sessions, messages, provider credentials, and MCP
//! server configuration. All access is thread-safe via an internal `Mutex`.
//!
//! # Async writes
//!
//! Because `rusqlite` is synchronous, write operations block the calling
//! thread. Use [`Storage::write_async`] to off-load any write closure onto a
//! `tokio` blocking thread-pool thread, keeping the async executor free:
//!
//! ```no_run
//! use std::sync::Arc;
//! use codemason_storage::storage::Storage;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let storage = Arc::new(Storage::open_in_memory()?);
//! let id = "sess-1".to_string();
//! Storage::write_async(Arc::clone(&storage), move |s| {
//!     s.create_session(&id, "/tmp")
//! }).await?;
//! # Ok(()) }
//! ```

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand::RngExt;

use codemason_types::cost::{CostDetail, CostPart, CostPurpose, CostState, combine_states};
use codemason_types::message::{Message, MessagePart, Role};
use codemason_types::stored_output::parts_for_storage;

use crate::pr_review_owner::{current_process_owner, owner_is_alive, review_is_abandoned};

/// Monotonically increasing schema version.
///
/// Bumped whenever the migration batch in `Storage::migrate` changes (new
/// tables, columns, indexes, or FTS virtual tables).  On a warm start the
/// stored version is compared against this constant; when they match the
/// entire 34-statement `CREATE ... IF NOT EXISTS` batch and the 7
/// `pragma_table_info` column probes are skipped, reducing `Storage::open`
/// from ~41 SQL round-trips to a single `CREATE TABLE` + `SELECT`.
///
/// Public so tests can assert the persisted `schema_version` setting against
/// the compiler-enforced value instead of a hard-coded literal.
///
/// **Every additive change to `SCHEMA_DDL` or to a column probe in
/// `add_task_columns` / `add_session_columns` must bump this**, even when the
/// change is one `ALTER TABLE` inside an existing probe: a database whose
/// stored version already equals it takes the fast path and runs neither, so a
/// column added without a bump is present on a fresh database and missing on
/// every upgraded one. The queries that name it then fail on the user's machine
/// and nowhere in CI, where every test starts from a fresh database.
/// `session_requests.automerge` and `autofix_events.claim_token` both shipped
/// that way under version 15 and neither reached an existing database until the
/// 15 to 16 bump; the `automerge` case is covered by
/// `tests/test_automerge_column_migration.rs`, and
/// `test_schema_version_fast_path_repairs_a_column_its_version_lacks` holds the
/// fast path itself to the rule for a column of its own.
///
/// Version 17 adds `autofix_events.reason`, the summary each wake-up was
/// recorded with.
///
/// Version 18 exists only because version 17 was already recorded when
/// `autofix_events.binding_scoped` was added without a bump: a database written
/// by the 17 release already claims 17, so it took the fast path and never ran
/// that `ALTER TABLE`, and every wake-up the watcher tried to record failed on
/// the missing column. Auto-fix then polled, found the CI failure or the review
/// comment, failed to record it and went silent, because that failure was only a
/// log line. `tests/test_autofix_binding_scoped_migration.rs` holds a version-17
/// database to the repair.
///
/// Version 19 adds `memories.project_id`, the project a memory belongs to.
/// Memories used to be keyed by the directory of the session that wrote them,
/// which for a session in its own git worktree is a path that disappears with
/// the session, so every restart looked like a new, empty memory store. The
/// migration also backfills the key from the owning session or project on
/// record. `tests/test_memory_project_migration.rs` holds a version-18
/// database to the repair.
///
/// Versions 20 and 21 added `cron_events.reset_session` and
/// `cron_events.session_id` for the cron scheduler. Version 31 removes the
/// table, so nothing has to add them any more.
///
/// Version 22 exists only because `session_requests.forge_status` and
/// `session_requests.autofix_wakeups` joined the column probe in `migrate`
/// after version 21 was already being written, and neither was bumped: a
/// database from that release claims 21, takes the fast path above, keeps a
/// `session_requests` table without either column, and every read of it fails
/// (`no such column: forge_status`). `Storage::autofix_bindings` is the first
/// such read, so the Auto-fix panel reports the bindings as unreadable and the
/// watcher sees none; `bind_session_request_watched` then fails on the same
/// column, which left `autofix_add` unable to bind a request it had just
/// opened. `tests/test_schema_version_fast_path.rs` holds a version-21 database
/// to the repair.
///
/// Version 23 adds the `trigger_rules` table (dynamic trigger rules) and the
/// `session_notices` table (trigger notices raised while their session was not
/// open, kept until it is). A version-22 database takes the fast path and would
/// never create them, and then every rule operation and every session delete
/// (whose cascade names both tables) fails.
/// `tests/test_trigger_rules_migration.rs` and `tests/test_session_notices.rs`
/// hold a version-22 database to the repair.
///
/// Version 24 adds the `drift_checks` table (drift watcher answers). A
/// version-23 database takes the fast path and would never create it, and
/// then every drift check write and every session delete (whose cascade names
/// the table) fails. `tests/test_drift_checks.rs` holds a version-23 database
/// to the repair.
///
/// Version 25 adds the `pr_reviews` table (recorded pull request reviews, spec
/// `prreview` FR-012, FR-017, FR-029). A version-24 database takes the fast
/// path and would never create it, so the reviewer could record nothing at
/// all. `tests/test_pr_reviews_migration.rs` holds a version-23 database to
/// the repair.
///
/// Version 26 normalises the `host`/`repo` of existing `pr_reviews` rows to
/// lowercase. The table is keyed on the lowercased pair (`pr_review_key`),
/// and SQLite's TEXT equality is case-sensitive, so a row written before that
/// change under the remote's spelling (e.g. `Acme/Widget`) would never match a
/// lowercased lookup and the pull request would read as unreviewed. A
/// version-25 database takes the fast path and keeps the mixed-case rows, so
/// `tests/test_pr_reviews_migration.rs` holds one to the repair.
///
/// Version 27 adds `pr_reviews.owner`, the identity of the process that claimed
/// the review (spec `prreview` FR-017). A run whose process died leaves its
/// `running` row behind; with the owner recorded, the next `/review` can tell a
/// dead process from a live one and take the pull request over at once instead
/// of waiting out [`PR_REVIEW_ABANDONED_AFTER_MINS`]. Rows written before the
/// column existed hold an empty owner, which is judged by the window alone, so
/// `tests/test_pr_reviews_migration.rs` holds a version-26 database to the
/// repair.
///
/// Version 28 adds the `workflow_runs` and `workflow_steps` tables (workflow
/// run records). A version-27 database takes the fast path and would never
/// create them, so no workflow could start. `tests/test_workflow_runs.rs` holds
/// a version-27 database to the repair.
///
/// Version 29 adds the `scheduled_timers` and `scheduled_runs` tables
/// (scheduled jobs). A version-28 database takes the fast path and would never
/// create them, so no job could run. `tests/test_scheduled_jobs.rs` holds a
/// version-28 database to the repair. It also removes what the scheduler before
/// them stored: its `automation_runs` table, and the sessions of those runs.
/// `tests/test_scheduled_migration.rs` holds a version-28 database to that, and
/// to keeping every other session.
///
/// Version 30 adds the `deleted_sessions` table, the ids of deleted sessions. A
/// version-29 database takes the fast path and would never create it, and then
/// no session could be deleted. `tests/test_deleted_sessions.rs` holds a
/// version-29 database to the repair.
///
/// Version 31 adds the `scheduled_jobs` table, the jobs created in the app. A
/// version-30 database takes the fast path and would never create it, so no job
/// could be added. `tests/test_scheduled_app_jobs.rs` holds a version-30
/// database to the repair. It also removes the `cron_events` table of the cron
/// scheduler and the sessions of its jobs; the jobs are not carried over.
/// `tests/test_scheduled_migration.rs` holds a version-30 database to that.
///
/// Version 32 adds what the session map draws: the
/// `session_request_history.base_branch` and `sessions.forked_from` columns and
/// the `session_run_ends` table. A version-31 database takes the fast path and
/// would never create them, and then no session could be deleted or forked.
/// `tests/test_schema_version_fast_path.rs` holds a version-31 database to the
/// repair, and a version-30 one to both.
///
/// Version 33 adds `session_requests.autofix_default_off`, which tells Auto-fix
/// turned off by `vcs.autofix.default_on = false` from the user's own
/// `/autofix off`. A version-32 database takes the fast path and would never
/// create it, and then no request could be bound.
/// `tests/test_schema_version_fast_path.rs` holds a version-32 database to the
/// repair.
///
/// Version 34 adds the `session_loops` table, the loops that are not over. A
/// version-33 database takes the fast path and would never create it, and then no
/// session could be deleted. `tests/test_session_loops.rs` holds a version-33
/// database to the repair.
///
/// Version 35 adds what a job that runs a workflow needs: the columns
/// `scheduled_jobs.workflow` and `workflow_inputs`, `scheduled_runs.workflow`,
/// `workflow_run_id` and `announced`, `workflow_runs.from_job`, and an index on
/// `workflow_runs.run_session_id`. A version-34 database takes the fast path and
/// would never get them, and then no job could be read.
/// `tests/test_scheduled_migration.rs` holds a version-32 database to the repair.
/// Before the merge into `main` this step was version 33 on its branch, so such a
/// database lacks steps 33 and 34 above; `tests/test_schema_version_35.rs` holds it,
/// and those of versions 32, 33 and 34, to getting all of them.
///
/// Version 36 adds the `workflow_step_parts` table, the items of a For each step,
/// and `run_cost_summaries.unpriced_model`. A version-35 database takes the fast
/// path and would never get them, and then no workflow could end and no cost be
/// stored. `tests/test_workflow_parts.rs` holds a version-35 database to the repair.
///
/// Version 38 adds what a turn cost in parts: the `run_cost_parts` table and the
/// columns `state`, `requests`, `cache_read_tokens` and `cache_write_tokens` of
/// `run_cost_summaries`. A version-36 database takes the fast path and would
/// never get them, and then no turn could be stored and no session deleted.
/// Before the merge into `main` this step was version 36 on its branch, so such a
/// database lacks the step 36 above. `tests/test_run_cost_parts.rs` holds both to
/// the repair.
/// Version 37 adds `workflow_runs.blueprints_json`, the team blueprints a run was
/// started with. A version-36 database takes the fast path and would never get it,
/// and then no run could be read. `tests/test_workflow_team_parts.rs` holds a
/// version-36 database to the repair.
pub const SCHEMA_VERSION: u32 = 38;

/// The most notices kept for one session; older ones are dropped first, so a
/// rule that fires often while its session stays closed cannot grow the table
/// without bound.
pub const SESSION_NOTICES_MAX: usize = 50;

/// Hard cap on rows returned by one `search_session_messages` call. Clamped
/// before the `usize` is bound as `i64` for SQLite `LIMIT`, so an oversized
/// value cannot wrap negative and become SQLite's "no limit".
pub const SESSION_SEARCH_MAX_LIMIT: usize = 200;

// PERF-071: static SQL bodies hoisted to `const &str` so the session read
// paths build no `String` and the prepared-statement cache sees a stable
// key.  The two variants exist only for the legacy pre-`format_version`
// schema; the common path is the `_FMT_VERSION` form.
const SQL_GET_SESSION_FMT_VERSION: &str = "SELECT id, title, project_id, directory, parent_id, version, format_version, \
     created_at, updated_at, archived_at, summary FROM sessions WHERE id = ?1";
const SQL_GET_SESSION_LEGACY: &str = "SELECT id, title, project_id, directory, parent_id, version, \
     created_at, updated_at, archived_at, summary FROM sessions WHERE id = ?1";
const SQL_LIST_SESSIONS_FMT_VERSION: &str = "SELECT id, title, project_id, directory, parent_id, version, format_version, \
     created_at, updated_at, archived_at, summary \
     FROM sessions WHERE archived_at IS NULL AND kind != 'workflow' ORDER BY updated_at DESC";
const SQL_LIST_SESSIONS_LEGACY: &str = "SELECT id, title, project_id, directory, parent_id, version, \
     created_at, updated_at, archived_at, summary \
     FROM sessions WHERE archived_at IS NULL AND kind != 'workflow' ORDER BY updated_at DESC";

/// Canonical `SELECT` column list for a structured memory row.
///
/// Shared by every memory read path so the column order cannot drift from
/// [`memory_row_from_sql`] (see `ANTIPAT.md` M3.7).
const SQL_MEMORY_COLUMNS: &str = "id, content, category, source, confidence, project, session_id, \
     created_at, updated_at, access_count, last_accessed, project_id";

/// Decodes a stored `messages.parts` JSON column.
///
/// `SQLITE T-01`: the index is contentless, so a search result's text is
/// rebuilt from the message's own `parts` rather than read back from an FTS
/// shadow copy. A row whose JSON will not parse is logged and reported as an
/// error to the caller, which skips it - a corrupt body must not be silently
/// rendered as an empty string (FUNC-020).
fn decode_parts(parts_json: String) -> rusqlite::Result<Vec<MessagePart>> {
    serde_json::from_str(&parts_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

/// Extract searchable text content from a message's parts.
///
/// Concatenates all [`MessagePart::Text`] blocks, tool-call names, and
/// reasoning text.  This is the text that gets indexed in `messages_fts`
/// and returned in [`MessageSearchResult::content`].
fn extract_message_text(parts: &[MessagePart]) -> String {
    // Pre-compute capacity to avoid reallocations: sum of text lengths plus
    // separators and tool-call brackets.
    let capacity = parts
        .iter()
        .map(|p| match p {
            MessagePart::Text { text } | MessagePart::Reasoning { text, .. } => text.len() + 1,
            MessagePart::ToolCall { tool, .. } => tool.len() + 9,
            MessagePart::Image(_) => 0,
        })
        .sum();
    let mut buf = String::with_capacity(capacity);
    let mut first = true;
    for part in parts {
        let text = match part {
            MessagePart::Text { text } | MessagePart::Reasoning { text, .. } => text.as_str(),
            MessagePart::Image(_) => continue,
            MessagePart::ToolCall { tool, .. } => {
                if !first {
                    buf.push(' ');
                }
                first = false;
                buf.push_str("[tool: ");
                buf.push_str(tool);
                buf.push(']');
                continue;
            }
        };
        if !first {
            buf.push(' ');
        }
        first = false;
        buf.push_str(text);
    }
    buf
}

/// Fixed key used for legacy XOR-based obfuscation (v1 format).
const OBFUSCATION_KEY: &[u8] = b"codemason-obfuscation-key-v1";

/// Version prefix for the legacy unauthenticated keystream format.
const ENCRYPT_V2_PREFIX: &str = "v2:";

/// Version prefix for the authenticated AEAD format (SEC-codemason-storage-001).
const ENCRYPT_V3_PREFIX: &str = "v3:";

/// Nonce length in bytes for the legacy v2 keystream format.
const NONCE_LEN: usize = 16;

/// File name of the per-install credential key, under the state directory.
const CREDENTIAL_KEY_FILE: &str = "credential.key";

/// SQLite `busy_timeout` in milliseconds for the writer and read-only
/// connections (ANTIPAT D-8).
///
/// R-24: generous enough that a startup write (e.g. the background FTS
/// warm-up, which holds a single long write transaction and can take ~9 s on a
/// 2,000+ message history) never surfaces as an immediate `SQLITE_BUSY`;
/// 5 s was too short.
const BUSY_TIMEOUT_MS: i64 = 30_000;

/// SQLite `wal_autocheckpoint` threshold in pages (ANTIPAT D-8).
///
/// R-23: the SQLite default is 1,000 pages; 500 is more aggressive so the WAL
/// file does not grow to hundreds of MB for a desktop agent that may run for
/// hours.
const WAL_AUTOCHECKPOINT_PAGES: i64 = 500;

/// SQLite `journal_size_limit` in bytes: the most the WAL file may keep after a
/// checkpoint (32 MiB).
///
/// `wal_autocheckpoint` only decides *when* a checkpoint runs; it does not cap
/// the WAL file. A checkpoint can never truncate the WAL while another
/// connection still holds a reader mark, so without this pragma the file
/// ratchets up to the high-water mark of the largest burst and stays there
/// (observed: a 670 MB WAL on a 2 GB database). `journal_size_limit` tells
/// SQLite to truncate the WAL back to this bound at each checkpoint, so the
/// steady state is bounded instead of monotonic.
const WAL_JOURNAL_SIZE_LIMIT_BYTES: i64 = 32 * 1024 * 1024;

/// Fill an `N`-byte array with cryptographically secure random bytes.
///
/// Centralises the `rand::rng().fill(..)` pattern used for the credential key
/// and the AEAD nonce.
fn fill_random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    rand::rng().fill(&mut bytes[..]);
    bytes
}

/// Per-installation 32-byte AEAD key.
///
/// SEC-codemason-storage-001 (SECTASKS T-017): the previous scheme keyed an
/// unauthenticated XOR keystream with `blake3::derive_key(.., "$USER:$HOME")` -
/// two non-secret values - and fell back to *hardcoded* literals when the
/// environment was stripped, so every container/CI instance shared a
/// publicly-known key. The key is now 32 random bytes generated on first use
/// and stored in a `0600` file under the codemason state directory. Losing the
/// key makes existing credentials unreadable, which is the intended trade-off
/// for a credential store that can no longer be decrypted from the database
/// file alone.
///
/// Ordering invariant (audit T-112): [`load_or_create_credential_key`] creates
/// the file with `mode(0o600)` via `OpenOptionsExt` *before* writing the key
/// bytes and *before* returning, so the file is never world-readable and this
/// key is never used to encrypt/decrypt anything until the `0600` file exists
/// and has been written. The `#[cfg(unix)]` arm is the authoritative path; the
/// non-unix fallback uses the process ACLs. The path is derived from
/// `dirs::data_dir()` (the OS user's private state directory), not from a
/// world-writable location.
static CREDENTIAL_KEY: LazyLock<[u8; 32]> = LazyLock::new(|| {
    if let Some(key) = load_or_create_credential_key() {
        return key;
    }
    // Degraded fallback: the state directory is not writable, so a key file
    // cannot be persisted. Derive a process-lifetime key instead of using a
    // hardcoded constant, and warn loudly - credentials written under this key
    // are not recoverable after exit, but they are never decryptable from the
    // database file by a third party either.
    tracing::warn!(
        "credential key file could not be persisted; using a per-process key. \
         Stored credentials will not survive a restart."
    );
    fill_random()
});

/// Load the per-install credential key, generating it on first use.
///
/// Returns `None` when the key file cannot be read or created.
///
/// Ordering invariant (audit T-112): the key bytes are written to a temp file
/// created `0600` on unix *before* they are published, and on any failure the
/// key is not returned, so no encryption ever happens under a world-readable
/// or unwritten key file.
fn load_or_create_credential_key() -> Option<[u8; 32]> {
    load_or_create_credential_key_in(&credential_key_dir()?)
}

/// [`load_or_create_credential_key`] with the key directory supplied, so a
/// test can point it at a scratch directory.
///
/// The key is minted exactly once (audit CO-02). It is written in full to a
/// private temp file and then published with `hard_link`, which fails when
/// the key file already exists: a reader never sees a partial key, and of two
/// processes starting together the second adopts the first one's key instead
/// of replacing it. A key file of the wrong length is never replaced, because
/// replacing it would orphan every stored credential; the caller then falls
/// back to a per-process key.
#[doc(hidden)]
#[must_use]
pub fn load_or_create_credential_key_in(dir: &std::path::Path) -> Option<[u8; 32]> {
    if std::fs::create_dir_all(dir).is_err() {
        return None;
    }
    let path = dir.join(CREDENTIAL_KEY_FILE);
    match read_credential_key(&path) {
        KeyFile::Valid(key) => return Some(key),
        KeyFile::Missing => {}
        KeyFile::Unusable => return None,
    }

    let key = fill_random();
    let suffix: [u8; 8] = fill_random();
    let tmp_path = dir.join(format!(
        ".{CREDENTIAL_KEY_FILE}.{}.{:016x}.tmp",
        std::process::id(),
        u64::from_le_bytes(suffix)
    ));
    if let Err(e) = write_new_key_file(&tmp_path, &key) {
        tracing::warn!(path = %tmp_path.display(), error = %e, "failed to write credential key");
        let _ = std::fs::remove_file(&tmp_path); // INTENTIONAL: best-effort cleanup of a failed temp key
        return None;
    }
    let published = std::fs::hard_link(&tmp_path, &path);
    let _ = std::fs::remove_file(&tmp_path); // INTENTIONAL: the temp name is unique; a leftover is harmless
    match published {
        Ok(()) => Some(key),
        // Another process published first: adopt its key.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match read_credential_key(&path)
        {
            KeyFile::Valid(key) => Some(key),
            KeyFile::Missing | KeyFile::Unusable => None,
        },
        // A filesystem without hard links: create the key file in place,
        // still refusing to replace an existing one.
        Err(_) => match write_new_key_file(&path, &key) {
            Ok(()) => Some(key),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "failed to create credential key");
                None
            }
        },
    }
}

/// What is at the credential key path.
enum KeyFile {
    /// A complete 32-byte key.
    Valid([u8; 32]),
    /// No key file yet.
    Missing,
    /// A key file that cannot be read or has the wrong length.
    Unusable,
}

/// Read the credential key file at `path`.
fn read_credential_key(path: &std::path::Path) -> KeyFile {
    match std::fs::read(path) {
        Ok(bytes) => match <[u8; 32]>::try_from(bytes.as_slice()) {
            Ok(key) => KeyFile::Valid(key),
            Err(_) => {
                tracing::warn!(
                    path = %path.display(),
                    bytes = bytes.len(),
                    "credential key file has the wrong length; leaving it in place"
                );
                KeyFile::Unusable
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => KeyFile::Missing,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "failed to read credential key");
            KeyFile::Unusable
        }
    }
}

/// Create `path` (failing if it exists), owner-only on unix, and write and
/// sync `key` into it.
fn write_new_key_file(path: &std::path::Path, key: &[u8; 32]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(key)?;
    file.sync_all()
}

/// Directory holding the per-install credential key.
fn credential_key_dir() -> Option<std::path::PathBuf> {
    dirs::data_dir()
        .map(|d| d.join("codemason"))
        .or_else(|| dirs::config_dir().map(|d| d.join("codemason")))
}

/// Legacy machine-derived key, retained only to decrypt `v2:` rows.
///
/// SEC-codemason-storage-001/002 (SECTASKS T-017): never used to write. A
/// database written by an older build holds `v2:` values under this key; the
/// migration path reads them once and immediately re-encrypts with the AEAD
/// key. New writes always use [`ENCRYPT_V3_PREFIX`].
static LEGACY_MACHINE_KEY: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let username = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "codemason-default-user".to_string());

    let home = dirs::home_dir().map_or_else(
        || "codemason-default-home".to_string(),
        |p| p.to_string_lossy().into_owned(),
    );

    let input = format!("{username}:{home}");
    blake3::derive_key("codemason credential encryption v2", input.as_bytes())
});

/// Restrict a file to `0600` (owner read/write) on unix.
///
/// SEC-codemason-storage-003 (SECTASKS T-017): the SQLite database, its WAL
/// sidecars, and the activity log are created with the process umask (commonly
/// 0644), so another local user can read the encrypted credentials and the
/// whole session history. The permission is applied after creation and also to
/// the `-wal` / `-shm` siblings, which SQLite creates lazily.
pub(crate) fn restrict_file_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for candidate in [
            path.to_path_buf(),
            sibling(path, "-wal"),
            sibling(path, "-shm"),
        ] {
            if let Ok(metadata) = std::fs::metadata(&candidate) {
                let mut perms = metadata.permissions();
                if perms.mode() & 0o777 != 0o600 {
                    perms.set_mode(0o600);
                    if let Err(e) = std::fs::set_permissions(&candidate, perms) {
                        tracing::warn!(
                            path = %candidate.display(),
                            error = %e,
                            "failed to restrict database file permissions"
                        );
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path; // INTENTIONAL: parameter retained for API stability
    }
}

/// Restrict a directory to `0700` (owner-only) on unix.
pub(crate) fn restrict_dir_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut perms = metadata.permissions();
            if perms.mode() & 0o777 != 0o700 {
                perms.set_mode(0o700);
                if let Err(e) = std::fs::set_permissions(path, perms) {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "failed to restrict state directory permissions"
                    );
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path; // INTENTIONAL: parameter retained for API stability
    }
}

/// Append `suffix` to a path's file name (`/a/b.db` + `-wal` -> `/a/b.db-wal`).
#[cfg(unix)]
fn sibling(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

///
/// Returns a `v3:` prefixed base64 string containing `nonce || ciphertext ||
/// tag` (SEC-codemason-storage-001 / SECTASKS T-017). The AEAD authenticates the
/// payload, so tampering with a stored credential fails decryption loudly
/// instead of yielding attacker-chosen garbage.
///
/// # Examples
///
/// ```
/// use codemason_storage::storage::{encrypt_key, decrypt_key};
///
/// let encrypted = encrypt_key("sk-secret-key");
/// assert!(encrypted.starts_with("v3:"));
/// assert_ne!(encrypted, "sk-secret-key");
/// let recovered = decrypt_key(&encrypted);
/// assert_eq!(recovered, "sk-secret-key");
/// ```
#[must_use]
pub fn encrypt_key(key: &str) -> String {
    encrypt_key_with_context(key, b"provider_auth")
}

/// Encrypt `plaintext` with `context` as AEAD associated data.
///
/// `context` binds a ciphertext to the field it belongs to, so a value moved
/// between columns fails authentication.
#[must_use]
pub fn encrypt_key_with_context(plaintext: &str, context: &[u8]) -> String {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};

    let cipher = chacha20poly1305::ChaCha20Poly1305::new((&*CREDENTIAL_KEY).into());
    let nonce: [u8; 12] = fill_random();

    let payload = Payload {
        msg: plaintext.as_bytes(),
        aad: context,
    };
    // `encrypt` only fails if the message length overflows the AEAD limits,
    // which cannot happen for a credential-sized string.
    match cipher.encrypt((&nonce).into(), payload) {
        Ok(ciphertext) => {
            let mut blob = Vec::with_capacity(12 + ciphertext.len());
            blob.extend_from_slice(&nonce);
            blob.extend_from_slice(&ciphertext);
            format!("{ENCRYPT_V3_PREFIX}{}", STANDARD.encode(&blob))
        }
        Err(error) => {
            // Fail closed: never fall back to a weaker encoding. The error is
            // carried into the log so the failure can be attributed.
            tracing::error!(
                error = %error,
                aad_len = context.len(),
                "credential encryption failed; refusing to store a weaker encoding"
            );
            String::new()
        }
    }
}

/// Decrypts an API key encrypted with [`encrypt_key`].
///
/// Handles the authenticated `v3:` format, plus the legacy `v2:` (machine-key
/// XOR keystream) and v1 (repeating-key XOR) formats for backward
/// compatibility. Returns the original key, or an empty string when decoding
/// fails.
///
/// # Examples
///
/// ```
/// use codemason_storage::storage::{encrypt_key, decrypt_key};
///
/// let encrypted = encrypt_key("my-api-key");
/// let recovered = decrypt_key(&encrypted);
/// assert_eq!(recovered, "my-api-key");
/// ```
#[must_use]
pub fn decrypt_key(encoded: &str) -> String {
    match decrypt_key_checked(encoded) {
        Ok(s) => s,
        Err(reason) => {
            tracing::warn!(reason, "decrypt_key: stored credential is corrupt");
            String::new()
        }
    }
}

/// Decrypt a stored credential, distinguishing a corrupt value from an absent
/// one.
///
/// [`decrypt_key`] maps every failure to an empty string, which makes a corrupt
/// key look absent. Callers that must not silently drop a secret it cannot
/// decode (e.g. the redaction-registry seed) use this instead (FUNC-013).
fn decrypt_key_checked(encoded: &str) -> std::result::Result<String, &'static str> {
    if let Some(v3_data) = encoded.strip_prefix(ENCRYPT_V3_PREFIX) {
        decrypt_v3(v3_data, b"provider_auth")
    } else if let Some(v2_data) = encoded.strip_prefix(ENCRYPT_V2_PREFIX) {
        // Legacy format: unauthenticated machine-key keystream. Read-only -
        // the caller migrates the value to v3 immediately after a successful
        // decode (SEC-codemason-storage-001/002).
        decrypt_v2_legacy(v2_data)
    } else {
        // Legacy v1: repeating-key XOR over a hardcoded constant. Already
        // compromised by definition; decrypt once so the migration can
        // re-wrap it, and require the operator to rotate.
        deobfuscate_key_v1(encoded)
    }
}

/// Authenticated decryption of a `v3:` payload.
fn decrypt_v3(data: &str, context: &[u8]) -> std::result::Result<String, &'static str> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};

    let blob = STANDARD
        .decode(data)
        .map_err(|_| "base64 decode failed for v3 credential")?;
    if blob.len() < 12 + 16 {
        return Err("v3 payload too short");
    }
    let (nonce, ciphertext) = blob.split_at(12);
    // The 12-byte slice is validated by `blob.len() < 12 + 16` above.
    let nonce: &[u8; 12] = nonce.try_into().map_err(|_| "v3 nonce length invalid")?;
    let cipher = chacha20poly1305::ChaCha20Poly1305::new((&*CREDENTIAL_KEY).into());
    let plaintext = cipher
        .decrypt(
            nonce.into(),
            Payload {
                msg: ciphertext,
                aad: context,
            },
        )
        .map_err(|_| "v3 authentication failed (wrong key or tampered ciphertext)")?;
    String::from_utf8(plaintext).map_err(|_| "decrypted bytes are not valid UTF-8")
}

/// Legacy `v2:` decryption under the machine-derived key (read-only).
fn decrypt_v2_legacy(data: &str) -> std::result::Result<String, &'static str> {
    let payload = STANDARD
        .decode(data)
        .map_err(|_| "base64 decode failed for v2-encrypted key")?;
    if payload.len() < NONCE_LEN {
        return Err("v2 payload too short");
    }
    let (nonce, ciphertext) = payload.split_at(NONCE_LEN);
    // ANTIPAT D-4: the length check above makes `try_into` infallible today, but
    // an all-zero fallback would silently decrypt a legacy row under a zero
    // nonce if that check were ever loosened. Fail closed instead.
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| "v2 nonce length invalid")?;
    let keystream = generate_legacy_keystream(&nonce, ciphertext.len());
    let plaintext: Vec<u8> = ciphertext
        .iter()
        .zip(keystream.iter())
        .map(|(c, k)| c ^ k)
        .collect();
    String::from_utf8(plaintext).map_err(|_| "decrypted bytes are not valid UTF-8")
}

/// Generates a legacy v2 keystream using blake3 in XOF mode.
///
/// SEC-codemason-storage-001 (SECTASKS T-017): retained only so `v2:` rows from
/// an older build can be read once and re-encrypted; never used to write.
fn generate_legacy_keystream(nonce: &[u8; NONCE_LEN], len: usize) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new_keyed(&LEGACY_MACHINE_KEY);
    hasher.update(nonce);
    let mut output = vec![0u8; len];
    let mut reader = hasher.finalize_xof();
    reader.fill(&mut output);
    output
}

/// Legacy v1 obfuscation - kept for reading old database entries.
///
/// Returns `Err` when the encoded value cannot be decoded or does not decode to
/// valid UTF-8, so a corrupt key is distinguishable from an absent one instead
/// of both mapping to an empty string (FUNC-013).
fn deobfuscate_key_v1(encoded: &str) -> std::result::Result<String, &'static str> {
    let Ok(xored) = STANDARD.decode(encoded) else {
        return Err("base64 decode failed");
    };
    let bytes: Vec<u8> = xored
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ OBFUSCATION_KEY[i % OBFUSCATION_KEY.len()])
        .collect();
    String::from_utf8(bytes).map_err(|_| "decoded bytes are not valid UTF-8")
}

/// SQLite-backed storage for sessions, messages, and provider credentials.
///
/// # Error style (intentional asymmetry, C-5)
///
/// This CRUD store surfaces bare `anyhow` errors - its failures are uniform
/// infrastructure faults callers do not match on. The append-only
/// [`ActivityLog`](crate::activity_log::ActivityLog) instead returns the typed
/// [`AppendError`](crate::activity_log::AppendError) enum because its appends
/// are rejected for semantic reasons callers must distinguish (FR-002/FR-010).
pub struct Storage {
    conn: Mutex<Connection>,
    /// PERF-069: a second, read-only connection used by the read-only query
    /// methods so a long-running write (or the startup FTS warm-up on another
    /// connection) never serialises reads behind it.  With WAL enabled readers
    /// and writers do not block each other, so this connection is always a
    /// consistent snapshot reader.  `None` for in-memory databases, where a
    /// second connection cannot observe the same data; those fall back to the
    /// single writer connection.
    reader: Option<Mutex<Connection>>,
    /// PERF-004: cached result of the `format_version` column-existence
    /// pragma query.  Populated once during [`Storage::migrate`] (or lazily
    /// on the first session read if the storage was constructed without
    /// running migrations) and reused by [`Storage::get_session`] and
    /// [`Storage::list_sessions`] to skip one `SQLite` round-trip per call.
    /// An `AtomicBool` is sufficient because the schema never loses the
    /// column once it has been added.
    has_format_version: std::sync::atomic::AtomicBool,
    /// The hook [`Storage::autofix_bindings`] calls before it reads, if the
    /// owner of *this* database installed one.
    ///
    /// It lives on the instance rather than in a process-wide cell because it
    /// observes one database's read path: a `OnceLock` would be shared by every
    /// `Storage` in the process, so under parallel tests one database's recorder
    /// would see another's reads (and two tests installing one would overwrite
    /// each other). See [`Storage::set_autofix_bindings_read_hook`].
    autofix_bindings_read_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Opaque per-instance identity for process-local caches; never reused
    /// while a `Weak` to it survives.
    cache_identity: Arc<()>,
}

/// Acquires the database connection lock, mapping a poisoned mutex to an anyhow error.
macro_rules! lock_conn {
    ($self:expr) => {
        $self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("database lock poisoned: {e}"))
    };
}

/// PERF-069: acquires the read-only connection lock, falling back to the
/// writer connection when no separate reader exists (in-memory storage).
/// Maps a poisoned mutex to an anyhow error.
macro_rules! lock_conn_read {
    ($self:expr) => {
        match &$self.reader {
            Some(reader) => reader
                .lock()
                .map_err(|e| anyhow::anyhow!("database read lock poisoned: {e}")),
            None => $self
                .conn
                .lock()
                .map_err(|e| anyhow::anyhow!("database lock poisoned: {e}")),
        }
    };
}

mod desk;
mod job_workflows;
mod loops;
#[path = "project_store.rs"]
mod project_store;
pub use job_workflows::{JobApproval, SettleRule, Settled, WaitingStep};
pub use loops::{LoopCounts, LoopRunState, SavedLoop};
mod scheduled;
pub use scheduled::{ClaimOutcome, Hold, RunOwner, ScheduledTimer, TimerClaim};
mod scheduled_jobs;
pub use scheduled_jobs::{AppJobClaim, DamagedAppJob};
mod workflow_parts;
pub use workflow_parts::{
    AgentStart, PartState, WorkflowPart, WorkflowPartRow, WorkflowPartStatus,
};
mod workflow_runs;
pub use workflow_runs::{
    CancelOutcome, DecideOutcome, Heartbeat, NewWorkflowRun, WaitingWorkflowRun, WorkflowRunHead,
    WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow, WorkflowStepStatus,
};

/// The full schema: every table and index, all `IF NOT EXISTS`, applied in
/// one batch by [`Storage::migrate`]'s slow path.
const SCHEMA_DDL: &str = "

            CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL DEFAULT '',
            project_id TEXT NOT NULL DEFAULT '',
            directory TEXT NOT NULL,
            parent_id TEXT,
            version INTEGER NOT NULL DEFAULT 1,
            format_version INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            archived_at TEXT,
            summary TEXT
            );

            -- SQLITE T-05: the only list query filters `archived_at IS NULL`
            -- and orders by `updated_at DESC`; without this index every session
            -- picker runs a full scan plus a temp b-tree sort. Partial, so it
            -- only holds live sessions even as the archive grows.
            CREATE INDEX IF NOT EXISTS idx_sessions_active_updated
            ON sessions(updated_at DESC) WHERE archived_at IS NULL;

            CREATE TABLE IF NOT EXISTS messages (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            role TEXT NOT NULL,
            parts TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY (session_id) REFERENCES sessions(id)
            );

            CREATE INDEX IF NOT EXISTS idx_messages_session
            ON messages(session_id, created_at);

            CREATE TABLE IF NOT EXISTS provider_auth (
            provider_id TEXT PRIMARY KEY,
            api_key TEXT NOT NULL,
            updated_at TEXT NOT NULL
            );

            -- SQLITE T-14: the `mcp_servers` and `snapshots` tables were
            -- removed from the schema - neither had a producer or a consumer
            -- anywhere in the tree (MCP servers are read from config files and
            -- discovery; snapshots are the file-based ones in `snapshot.rs`).
            -- Their historical DDL is recorded in `docs/sqlite.md` (T-14).
            DROP TABLE IF EXISTS mcp_servers;
            DROP TABLE IF EXISTS snapshots;

            CREATE TABLE IF NOT EXISTS run_cost_summaries (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            model_id TEXT NOT NULL,
            input_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            total_cost_usd REAL NOT NULL,
            duration_ms INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            FOREIGN KEY (session_id) REFERENCES sessions(id)
            );

            CREATE INDEX IF NOT EXISTS idx_run_cost_session
            ON run_cost_summaries(session_id, created_at);

            CREATE TABLE IF NOT EXISTS background_tasks (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            command TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'running',
            exit_code INTEGER,
            stdout TEXT NOT NULL DEFAULT '',
            stderr TEXT NOT NULL DEFAULT '',
            progress_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            completed_at TEXT,
            FOREIGN KEY (session_id) REFERENCES sessions(id)
            );

            CREATE INDEX IF NOT EXISTS idx_bg_tasks_session
            ON background_tasks(session_id, status, updated_at);

            CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS discovered_models (
            provider_id TEXT PRIMARY KEY,
            models_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS todos (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            title TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            description TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY (session_id) REFERENCES sessions(id)
            );

            CREATE INDEX IF NOT EXISTS idx_todos_session
            ON todos(session_id, status);

            -- SQLITE T-06: both list variants order by `created_at`, which is
            -- not a prefix of (session_id, status), so every list sorted in a
            -- temp b-tree. Kept alongside idx_todos_session: that one serves
            -- the filtered count paths.
            -- `id` is the tie-break in the `list_tasks` ORDER BY, so it is
            -- part of the index; without it SQLite still reports a temp
            -- b-tree for the last ORDER BY term.
            CREATE INDEX IF NOT EXISTS idx_todos_session_created
            ON todos(session_id, created_at, id);

            -- Durable initiatives (jcodeport spec M8): long-lived goals that
            -- survive across sessions, with JSON milestone tracking.
            CREATE TABLE IF NOT EXISTS initiatives (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'active',
            milestones_json TEXT NOT NULL DEFAULT '[]',
            progress INTEGER NOT NULL DEFAULT 0,
            project TEXT NOT NULL DEFAULT '',
            session_id TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            closed_at TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_initiatives_project
            ON initiatives(project, status);

            -- Structured memory store tables (Milestone 3)
            CREATE TABLE IF NOT EXISTS memories (
            id INTEGER PRIMARY KEY,
            content TEXT NOT NULL,
            category TEXT NOT NULL CHECK(category IN ('fact','pattern','preference','insight','error','workflow')),
            source TEXT NOT NULL DEFAULT '',
            confidence REAL NOT NULL DEFAULT 0.5,
            project TEXT NOT NULL DEFAULT '',
            session_id TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            access_count INTEGER NOT NULL DEFAULT 0,
            last_accessed TEXT,
            project_id TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS memory_tags (
            memory_id INTEGER NOT NULL,
            tag TEXT NOT NULL,
            PRIMARY KEY (memory_id, tag),
            FOREIGN KEY (memory_id) REFERENCES memories(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_memory_tags_tag
            ON memory_tags(tag);

            CREATE INDEX IF NOT EXISTS idx_memories_category
            ON memories(category, confidence DESC);

            CREATE INDEX IF NOT EXISTS idx_memories_project
            ON memories(project, updated_at DESC);

            CREATE INDEX IF NOT EXISTS idx_memories_confidence
            ON memories(confidence DESC, updated_at DESC);

            -- Knowledge graph tables (Milestone 9)
            CREATE TABLE IF NOT EXISTS kg_entities (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            entity_type TEXT NOT NULL CHECK(entity_type IN ('project','tool','language','pattern','person','concept')),
            mention_count INTEGER NOT NULL DEFAULT 1,
            first_memory_id INTEGER,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            UNIQUE(name, entity_type)
            );

            CREATE TABLE IF NOT EXISTS kg_relationships (
            id INTEGER PRIMARY KEY,
            source_id INTEGER NOT NULL,
            target_id INTEGER NOT NULL,
            relation_type TEXT NOT NULL CHECK(relation_type IN ('uses','prefers','depends_on','avoids','related_to')),
            confidence REAL NOT NULL DEFAULT 0.7,
            source_memory_id INTEGER,
            created_at TEXT NOT NULL,
            FOREIGN KEY (source_id) REFERENCES kg_entities(id) ON DELETE CASCADE,
            FOREIGN KEY (target_id) REFERENCES kg_entities(id) ON DELETE CASCADE,
            UNIQUE(source_id, target_id, relation_type)
            );

            CREATE INDEX IF NOT EXISTS idx_kg_entities_name
            ON kg_entities(name);

            CREATE INDEX IF NOT EXISTS idx_kg_entities_type
            ON kg_entities(entity_type);

            CREATE INDEX IF NOT EXISTS idx_kg_relationships_source
            ON kg_relationships(source_id);

            CREATE INDEX IF NOT EXISTS idx_kg_relationships_target
            ON kg_relationships(target_id);

            -- M5: Full-text search index over session messages.
            -- SQLITE T-01: contentless FTS5 (`content=''`) because nothing
            -- reads the stored document back - `rank` comes from bm25 and no
            -- call site uses `highlight()`. The old standalone shape kept a
            -- full second copy of every message text in `messages_fts_content`.
            -- The vtab therefore holds nothing but the token index; the key
            -- columns live in `message_fts_keys` below, where a real index can
            -- reach `session_id` (an `UNINDEXED` vtab column cannot be sought,
            -- so every session-scoped search scanned the whole index).
            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
            content,
            content = '',
            contentless_delete = 1,
            tokenize = 'porter unicode61'
            );

            CREATE TABLE IF NOT EXISTS message_fts_keys (
            rowid INTEGER PRIMARY KEY,
            message_id TEXT NOT NULL UNIQUE,
            session_id TEXT NOT NULL,
            role TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_fts_keys_session
            ON message_fts_keys(session_id);

            -- Dynamic trigger rules (FR-002): one row per rule, owned by the
            -- session that created it. `enabled` and `fired_at` are the
            -- authoritative copies of those rule fields; `last_state` is the
            -- condition's value at the previous poll and `edge_seq` counts
            -- claimed false-to-true edges (the claim is a compare-and-set
            -- on it, so two pollers never fire one edge twice). `fingerprint`
            -- is a `changes` condition's baseline, shared so every poller
            -- compares against the same one.
            CREATE TABLE IF NOT EXISTS trigger_rules (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            rule_json TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            last_state INTEGER NOT NULL DEFAULT 0,
            edge_seq INTEGER NOT NULL DEFAULT 0,
            fired_at TEXT,
            created_at TEXT NOT NULL,
            fingerprint TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_trigger_rules_session
            ON trigger_rules(session_id);

            -- Display-only notices raised while their session was not open
            -- (trigger fires), shown once when it is opened. Never part of
            -- the session's messages, so never sent to the model.
            CREATE TABLE IF NOT EXISTS session_notices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            message TEXT NOT NULL,
            created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_session_notices_session
            ON session_notices(session_id, id);

            -- Drift watcher checks (spec driftwatch): one row per question
            -- round sent to the local Laya server. A successful check has
            -- `error` NULL and `answers` set; a failed one has `error` set.
            -- `label` is the user's verdict on a successful check.
            CREATE TABLE IF NOT EXISTS drift_checks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            step INTEGER NOT NULL,
            model TEXT NOT NULL,
            state TEXT NOT NULL,
            questions TEXT NOT NULL,
            answers TEXT,
            drift_score REAL,
            latency_ms INTEGER NOT NULL,
            error TEXT,
            label TEXT,
            created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_drift_checks_session
            ON drift_checks(session_id, id);

            -- The sessions deleted from this database (spec k8sspec 7.7).
            -- Their files on other systems are deleted on this record alone:
            -- an id that is merely not in `sessions` may belong to a session
            -- of the database this one was copied or restored from. Rows are
            -- never removed: a host can be out of reach for any time, and one
            -- row is about 100 bytes.
            CREATE TABLE IF NOT EXISTS deleted_sessions (
            id TEXT PRIMARY KEY,
            deleted_at TEXT NOT NULL
            ) WITHOUT ROWID;

             -- Recorded pull request reviews (spec `prreview` FR-012, FR-017,
             -- FR-029): one row for each review, so the findings of an earlier
             -- review still count after a later one. The primary key's last
             -- component is the start time, which is what distinguishes two
             -- reviews of one pull request; the partial unique index allows only
             -- one row in state `running` per pull request, so a window and a
             -- headless process on one database cannot both start a review.
             CREATE TABLE IF NOT EXISTS pr_reviews (
             host TEXT NOT NULL,
             repo TEXT NOT NULL,
             number INTEGER NOT NULL,
             head_sha TEXT NOT NULL,
             state TEXT NOT NULL,
             model TEXT NOT NULL DEFAULT '',
             review_id INTEGER,
             findings INTEGER NOT NULL DEFAULT 0,
             body_findings INTEGER NOT NULL DEFAULT 0,
             detail TEXT NOT NULL DEFAULT '',
             started_at TEXT NOT NULL,
             finished_at TEXT,
             owner TEXT NOT NULL DEFAULT '',
             PRIMARY KEY (host, repo, number, started_at)
             );

             CREATE UNIQUE INDEX IF NOT EXISTS idx_pr_reviews_running
             ON pr_reviews(host, repo, number) WHERE state = 'running';

             -- Workflow runs: one row per run. `owner` is the token of the
             -- runner advancing it, NULL when the run is parked or ended.
             -- Times are epoch milliseconds.
             CREATE TABLE IF NOT EXISTS workflow_runs (
             id TEXT PRIMARY KEY,
             name TEXT NOT NULL,
             source TEXT NOT NULL,
             inputs_json TEXT NOT NULL,
             working_dir TEXT NOT NULL,
             run_session_id TEXT NOT NULL,
             starter_session_id TEXT,
             status TEXT NOT NULL,
             reason TEXT,
             cancel_requested INTEGER NOT NULL DEFAULT 0,
             owner TEXT,
             heartbeat_ms INTEGER NOT NULL,
             active_ms INTEGER NOT NULL DEFAULT 0,
             agent_starts INTEGER NOT NULL DEFAULT 0,
             started_ms INTEGER NOT NULL,
             ended_ms INTEGER,
             from_job INTEGER NOT NULL DEFAULT 0,
             blueprints_json TEXT
             );

             -- One row per attempt of a step. `finish_order` is the order
             -- results are replayed in, so no two may share a place.
             CREATE TABLE IF NOT EXISTS workflow_steps (
             run_id TEXT NOT NULL,
             step TEXT NOT NULL,
             attempt INTEGER NOT NULL,
             status TEXT NOT NULL,
             exit TEXT,
             output TEXT,
             reason TEXT,
             session_id TEXT,
             finish_order INTEGER,
             started_ms INTEGER NOT NULL,
             ended_ms INTEGER,
             PRIMARY KEY (run_id, step, attempt)
             );

             CREATE UNIQUE INDEX IF NOT EXISTS idx_workflow_steps_finish_order
             ON workflow_steps(run_id, finish_order);

             -- One row per item of an attempt of a For each step, or per leader,
             -- teammate and task of a Team step. `item` is JSON.
             CREATE TABLE IF NOT EXISTS workflow_step_parts (
             run_id TEXT NOT NULL,
             step TEXT NOT NULL,
             attempt INTEGER NOT NULL,
             number INTEGER NOT NULL,
             item TEXT NOT NULL,
             status TEXT NOT NULL,
             exit TEXT,
             output TEXT,
             reason TEXT,
             session_id TEXT,
             started_ms INTEGER,
             ended_ms INTEGER,
             PRIMARY KEY (run_id, step, attempt, number)
             );

             -- Scheduled jobs created in the app. `schedule` is the text as
             -- typed and `start_at` what its clock time meant at creation.
             CREATE TABLE IF NOT EXISTS scheduled_jobs (
             id TEXT PRIMARY KEY,
             agent TEXT NOT NULL,
             prompt TEXT NOT NULL,
             directory TEXT NOT NULL,
             schedule TEXT NOT NULL,
             start_at TEXT,
             session_id TEXT,
             enabled INTEGER NOT NULL,
             stateful INTEGER NOT NULL,
             reset_session INTEGER NOT NULL,
             next_due TEXT NOT NULL,
             last_fired TEXT,
             created_at TEXT NOT NULL,
             workflow TEXT,
             workflow_inputs TEXT
             );

             -- Scheduled jobs: when each job is next due. `directory` is empty
             -- unless the job keeps one timer per folder. Times are RFC 3339.
             CREATE TABLE IF NOT EXISTS scheduled_timers (
             id TEXT NOT NULL,
             directory TEXT NOT NULL DEFAULT '',
             schedule TEXT NOT NULL,
             next_due TEXT NOT NULL,
             done INTEGER NOT NULL DEFAULT 0,
             last_fired TEXT,
             PRIMARY KEY (id, directory)
             );

             -- One row per run of a scheduled job. `owner` is the token of the
             -- process running it and `heartbeat_ms` when it last was alive.
             CREATE TABLE IF NOT EXISTS scheduled_runs (
             id TEXT PRIMARY KEY,
             source TEXT NOT NULL,
             job_id TEXT NOT NULL,
             directory TEXT NOT NULL,
             trigger TEXT NOT NULL,
             started_at TEXT NOT NULL,
             ended_at TEXT,
             outcome TEXT,
             backend TEXT NOT NULL,
             output_ref TEXT,
             session_id TEXT,
             detail TEXT,
             owner TEXT NOT NULL,
             heartbeat_ms INTEGER NOT NULL,
             suspended INTEGER NOT NULL DEFAULT 0,
             workflow TEXT,
             workflow_run_id TEXT,
             announced TEXT NOT NULL DEFAULT '[]'
             );

             CREATE INDEX IF NOT EXISTS idx_scheduled_runs_job
             ON scheduled_runs(source, job_id, started_at DESC);

";

/// Columns added to `sessions`, `trigger_rules` and `todos` after their
/// tables first shipped (SQLite has no `ADD COLUMN IF NOT EXISTS`).
/// Records in `has_format_version` whether `sessions.format_version` exists.
fn add_task_columns(
    tx: &Connection,
    has_format_version: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    // Idempotent column additions (SQLite has no ALTER TABLE ADD COLUMN IF NOT EXISTS)
    for (table, col) in &[
        ("sessions", "format_version"),
        ("trigger_rules", "fingerprint"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            let sql = if *table == "sessions" && *col == "format_version" {
                "ALTER TABLE sessions ADD COLUMN format_version INTEGER NOT NULL DEFAULT 1;"
            } else {
                &format!("ALTER TABLE {table} ADD COLUMN {col} BLOB;")
            };
            tx.execute_batch(sql)?;
        } else if *table == "sessions" && *col == "format_version" {
            // PERF-004: cache the column existence so get_session /
            // list_sessions can skip the pragma round-trip on every
            // call. `migrate` runs exactly once per Storage handle, so
            // recording the result here is safe.
            has_format_version.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    // todo2tasks T-002: additive migration for the Task model columns.
    // Adds `active_form`, `owner`, `metadata` (JSON text), and
    // `blocked_by` (JSON text array) to the `todos` table.  Existing
    // rows receive safe defaults via ADD COLUMN ... DEFAULT (FR-002):
    //   active_form -> NULL   (TaskRow.active_form = None)
    //   owner       -> NULL   (TaskRow.owner = None)
    //   metadata    -> '{}'    (empty JSON object)
    //   blocked_by  -> '[]'    (empty JSON array)
    for (col, default_expr) in &[
        ("active_form", "NULL"),
        ("owner", "NULL"),
        ("metadata", "'{}'"),
        ("blocked_by", "'[]'"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('todos') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            let sql = format!("ALTER TABLE todos ADD COLUMN {col} TEXT DEFAULT {default_expr};");
            tx.execute_batch(&sql)?;
        }
    }
    Ok(())
}

/// Sidebar and request-binding columns and tables (MULTISESSION,
/// SESSIONMENU), each added only when missing.
fn add_session_columns(tx: &Connection) -> Result<()> {
    // MULTISESSION T4.1: pinned sessions and per-project grouping. The
    // `pinned` flag is additive with a zero default; the partial index
    // serves the sidebar's per-project, most-recent-first listing.
    let has_pinned: bool = tx
        .prepare_cached("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='pinned'")?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_pinned {
        tx.execute_batch("ALTER TABLE sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_sessions_project_updated
         ON sessions(project_id, updated_at DESC) WHERE archived_at IS NULL;",
    )?;
    // MULTISESSION: what created a session (`interactive`, `subagent`,
    // `teammate`, `skill`, `scheduled_run`) and fast child lookup. Rows from
    // before this column read as `interactive`.
    let has_kind: bool = tx
        .prepare_cached("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='kind'")?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_kind {
        tx.execute_batch(
            "ALTER TABLE sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'interactive';",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_sessions_parent
         ON sessions(parent_id) WHERE parent_id IS NOT NULL;",
    )?;
    // SESSIONMENU M2: a user-settable "unread" mark that survives a
    // restart. Rows from before this column read as read.
    let has_unread: bool = tx
        .prepare_cached("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='unread'")?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_unread {
        tx.execute_batch("ALTER TABLE sessions ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;")?;
    }
    // SESSIONMENU M3: user-defined sidebar sections. A session with no
    // `section_id` (or one naming a deleted section) shows under its
    // project.
    let has_section: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='section_id'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_section {
        tx.execute_batch("ALTER TABLE sessions ADD COLUMN section_id TEXT;")?;
    }
    // SESSIONMENU M4: the pull/merge request a session is bound to.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_requests (
             session_id TEXT PRIMARY KEY,
             forge TEXT NOT NULL,
             host TEXT NOT NULL,
             repo TEXT NOT NULL,
             number INTEGER NOT NULL,
             title TEXT NOT NULL DEFAULT '',
             web_url TEXT NOT NULL,
             head_branch TEXT NOT NULL,
             state TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );",
    )?;
    // SESSIONMENU M5: Auto-fix state on the binding, and the triggers
    // already acted on (dedup and attempt count, FR-17, FR-19).
    for (col, ty) in &[
        ("autofix", "INTEGER NOT NULL DEFAULT 0"),
        ("autofix_paused", "INTEGER NOT NULL DEFAULT 0"),
        ("head_sha", "TEXT"),
        ("last_polled_at", "TEXT"),
        ("last_trigger", "TEXT"),
        ("autofix_resumed_at", "TEXT"),
        // Wake-ups since Auto-fix was last turned on, across every commit:
        // the request's total attempt cap. A counter rather than a count of
        // `autofix_events`, because the history prune deletes old commits'
        // rows and a count would then hand a looping request a fresh budget.
        ("autofix_wakeups", "INTEGER NOT NULL DEFAULT 0"),
        // Merge the request once the watcher finds it ready.
        ("automerge", "INTEGER NOT NULL DEFAULT 0"),
        // What the last poll read from the forge (merge state, checks, open
        // threads), as JSON, for the Auto-fix panel's card.
        ("forge_status", "TEXT"),
        // Auto-fix is off because `vcs.autofix.default_on` was `false` when the
        // request was bound, not because the user turned it off.
        ("autofix_default_off", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('session_requests') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!(
                "ALTER TABLE session_requests ADD COLUMN {col} {ty};"
            ))?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS autofix_events (
             session_id TEXT NOT NULL,
             head_sha TEXT NOT NULL,
             kind TEXT NOT NULL,
             item_id TEXT NOT NULL,
             fired_at TEXT NOT NULL,
             reason TEXT NOT NULL DEFAULT '',
             PRIMARY KEY (session_id, head_sha, kind, item_id)
         );",
    )?;
    // Why each wake-up happened, as the watcher summarised it when it fired
    // (e.g. `PR #12 auto-fix: CI failed (attempt 1/3)`), so the Auto-fix panel
    // can list a request's wake-ups with their reasons. Empty on the rows an
    // upgraded database already held.
    let has_reason: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('autofix_events') WHERE name='reason'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_reason {
        tx.execute_batch("ALTER TABLE autofix_events ADD COLUMN reason TEXT NOT NULL DEFAULT '';")?;
    }
    // Which claim wrote a row, when it was a claim that must be withdrawn
    // again if the attempt never reached the forge (see
    // `Storage::claim_autofix_merge`). NULL for every other row: a wake-up or a
    // ready notice is not withdrawable.
    let has_claim_token: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('autofix_events') WHERE name='claim_token'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_claim_token {
        tx.execute_batch("ALTER TABLE autofix_events ADD COLUMN claim_token TEXT;")?;
    }
    // Whether the row's dedup identity lives for the whole binding
    // (`DedupScope::Ever`) rather than for one head commit. The age prune may
    // drop a per-commit row once its commit is history, but an `Ever` identity
    // is what stops the same review comment waking the session again after the
    // branch moves on, so it has to survive until the binding changes.
    let has_binding_scoped: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('autofix_events') \
             WHERE name='binding_scoped'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_binding_scoped {
        // The added column defaults to 0, which the prune reads as "this is a
        // per-commit identity the age window may drop". That is wrong for the
        // review rows an earlier release recorded: a review item dedups for the
        // life of the binding, so on a database that already held some, the
        // first prune past `event_days` deleted the very rows that stop an
        // answered comment waking the session again, and every later poll
        // re-presented it as new. The rows carry no scope of their own - the
        // column is what would have recorded it - so `kind` is the only signal
        // there is, and `'review'` is the one kind recorded under
        // [`DedupScope::Ever`] (`ci` and `conflict` are per commit).
        tx.execute_batch(
            "ALTER TABLE autofix_events ADD COLUMN binding_scoped INTEGER NOT NULL DEFAULT 0; \
             UPDATE autofix_events SET binding_scoped = 1 WHERE kind = 'review';",
        )?;
    }
    // Every pull/merge request ever bound to a session (created by a
    // tool or bound by the user), so the sidebar can count and list them
    // after the session is rebound. Seeded from the current bindings.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_request_history (
             session_id TEXT NOT NULL,
             forge TEXT NOT NULL,
             host TEXT NOT NULL,
             repo TEXT NOT NULL,
             number INTEGER NOT NULL,
             title TEXT NOT NULL DEFAULT '',
             web_url TEXT NOT NULL,
             head_branch TEXT NOT NULL,
             state TEXT NOT NULL,
             first_seen_at TEXT NOT NULL,
             PRIMARY KEY (session_id, host, repo, number)
         );
         INSERT OR IGNORE INTO session_request_history
             (session_id, forge, host, repo, number, title, web_url, head_branch, state,
              first_seen_at)
             SELECT session_id, forge, host, repo, number, title, web_url, head_branch,
                    state, updated_at FROM session_requests;",
    )?;
    // Each request's diff size (lines added and removed), read from the
    // forge after the request is recorded; NULL until then.
    for col in ["additions", "deletions"] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('session_request_history') \
                 WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!(
                "ALTER TABLE session_request_history ADD COLUMN {col} INTEGER;"
            ))?;
        }
    }
    // Why an open request cannot land, so a session row can draw its badge
    // red: CI failed, or the request conflicts with its target. NULL and 0
    // both mean "no problem reported", so a forge that has not finished
    // computing mergeability is not mistaken for a clean one either.
    for col in ["ci_failed", "merge_conflict"] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('session_request_history') \
                 WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!(
                "ALTER TABLE session_request_history ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0;"
            ))?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sidebar_sections (
             id TEXT PRIMARY KEY,
             name TEXT NOT NULL UNIQUE COLLATE NOCASE,
             created_at TEXT NOT NULL
         );",
    )?;
    // The session map: each request's target branch, the session a fork was
    // copied from, and how the last /loop and /spec impl run of a session
    // ended. NULL means not known, and for `forked_from` not a fork.
    for (table, col) in [
        ("session_request_history", "base_branch"),
        ("sessions", "forked_from"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} TEXT;"))?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_run_ends (
             session_id TEXT NOT NULL,
             kind TEXT NOT NULL,
             data TEXT NOT NULL,
             ended_at INTEGER NOT NULL,
             PRIMARY KEY (session_id, kind)
         );",
    )?;
    loops::create_loops_table(tx)?;
    Ok(())
}

/// Adds the columns of jobs that run a workflow, and the index of their runs
/// (version 35), the model without a price of a stored cost (version 36), and the
/// blueprints of a run (version 37).
fn add_workflow_columns(tx: &Connection) -> Result<()> {
    for (table, col, ty) in [
        ("scheduled_jobs", "workflow", "TEXT"),
        ("scheduled_jobs", "workflow_inputs", "TEXT"),
        ("scheduled_runs", "workflow", "TEXT"),
        ("scheduled_runs", "workflow_run_id", "TEXT"),
        ("scheduled_runs", "announced", "TEXT NOT NULL DEFAULT '[]'"),
        ("workflow_runs", "from_job", "INTEGER NOT NULL DEFAULT 0"),
        ("run_cost_summaries", "unpriced_model", "TEXT"),
        ("workflow_runs", "blueprints_json", "TEXT"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))?
            > 0;
        if !has_col {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ty};"))?;
        }
    }
    // Every turn of every session asks whether it is below a run of a job.
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_workflow_runs_session ON workflow_runs(run_session_id);",
    )?;
    Ok(())
}

/// The state of a `run_cost_summaries` row, for SQL. It is NULL when a build
/// older than version 37 wrote the row to a newer database; the rule is that of
/// [`CostState::of_unlabelled_cost`], and a named model without a price makes a
/// cost above zero a lower limit.
const RUN_STATE_SQL: &str = "COALESCE(state, CASE WHEN total_cost_usd <= 0 THEN 'unknown' \
     WHEN unpriced_model IS NULL THEN 'estimated' ELSE 'partial' END)";

/// Adds the parts of a turn's cost and the columns of the turn they sum up to
/// (version 37). It reads `unpriced_model`, so [`add_workflow_columns`] comes first.
///
/// An older build can still use the database: it leaves the new columns out when
/// it stores a turn, so each has a default or may be NULL, and it deletes a
/// session without naming `run_cost_parts`, so the parts go by the foreign key.
fn add_run_cost_parts(tx: &Connection) -> Result<()> {
    for (col, ty) in [
        ("state", "TEXT"),
        ("requests", "INTEGER NOT NULL DEFAULT 0"),
        ("cache_read_tokens", "INTEGER NOT NULL DEFAULT 0"),
        ("cache_write_tokens", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('run_cost_summaries') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))?
            > 0;
        if has_col {
            continue;
        }
        tx.execute_batch(&format!(
            "ALTER TABLE run_cost_summaries ADD COLUMN {col} {ty};"
        ))?;
        if col == "state" {
            tx.execute(
                &format!("UPDATE run_cost_summaries SET state = {RUN_STATE_SQL}"),
                [],
            )?;
        }
    }
    // `run_id` is NULL for requests outside a turn, such as a manual compaction.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_cost_parts (
             id INTEGER PRIMARY KEY,
             run_id TEXT,
             session_id TEXT NOT NULL,
             created_at TEXT NOT NULL,
             provider_id TEXT NOT NULL,
             model_id TEXT NOT NULL,
             purpose TEXT NOT NULL,
             requests INTEGER NOT NULL,
             input_tokens INTEGER NOT NULL,
             output_tokens INTEGER NOT NULL,
             cache_read_tokens INTEGER NOT NULL,
             cache_write_tokens INTEGER NOT NULL,
             cost_usd REAL NOT NULL,
             state TEXT NOT NULL,
             FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS idx_run_cost_parts_session
             ON run_cost_parts(session_id, created_at);",
    )?;
    Ok(())
}

/// Every stored part, and each turn without parts as one chat part without a
/// provider, for use as a subquery.
///
/// A turn's time is on one of its parts: the first one of the turn's own model,
/// or the first one when that model did not answer. The parts of a turn have its
/// `created_at`, which lets the lookups use the index.
static COST_PARTS_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT p.session_id, p.created_at, p.id AS part_id, p.run_id, p.provider_id, \
             p.model_id, p.purpose, p.requests, p.input_tokens, p.output_tokens, \
             p.cache_read_tokens, p.cache_write_tokens, p.cost_usd, p.state, \
             COALESCE((SELECT r.duration_ms FROM run_cost_summaries r \
                 WHERE r.id = p.run_id AND p.id = ( \
                     SELECT q.id FROM run_cost_parts q \
                     WHERE q.session_id = p.session_id AND q.created_at = p.created_at \
                     AND q.run_id = p.run_id \
                     ORDER BY q.model_id = r.model_id DESC, q.id LIMIT 1)), 0) AS duration_ms \
         FROM run_cost_parts p \
         UNION ALL \
         SELECT session_id, created_at, 0, id, '', model_id, 'chat', requests, input_tokens, \
             output_tokens, cache_read_tokens, cache_write_tokens, total_cost_usd, \
             {RUN_STATE_SQL}, duration_ms \
         FROM run_cost_summaries r \
         WHERE NOT EXISTS (SELECT 1 FROM run_cost_parts q \
             WHERE q.session_id = r.session_id AND q.created_at = r.created_at \
             AND q.run_id = r.id)"
    )
});

/// Reads a stored cost state. A name this build does not know, written by a
/// newer one, is an unknown cost.
fn cost_state_from_db(stored: &str) -> CostState {
    CostState::parse(stored).unwrap_or_else(|| {
        tracing::warn!(state = %stored, "unknown cost state in the database");
        CostState::Unknown
    })
}

/// Reads a stored purpose; a name this build does not know counts as chat.
fn cost_purpose_from_db(stored: &str) -> CostPurpose {
    CostPurpose::parse(stored).unwrap_or_else(|| {
        tracing::warn!(purpose = %stored, "unknown cost purpose in the database");
        CostPurpose::Chat
    })
}

/// Reads the parts that `filter`, a condition on [`COST_PARTS_SQL`], admits,
/// oldest first.
fn query_cost_parts(
    conn: &Connection,
    filter: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<StoredCostPart>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT run_id, provider_id, model_id, purpose, requests, input_tokens, output_tokens, \
             cache_read_tokens, cache_write_tokens, cost_usd, state \
         FROM ({}) WHERE {filter} ORDER BY created_at, part_id",
        *COST_PARTS_SQL
    ))?;
    let parts = stmt
        .query_map(params, |row| {
            Ok(StoredCostPart {
                run_id: row.get(0)?,
                part: CostPart {
                    provider_id: row.get(1)?,
                    model_id: row.get(2)?,
                    purpose: cost_purpose_from_db(&row.get::<_, String>(3)?),
                    requests: row.get::<_, i64>(4)? as u64,
                    input_tokens: row.get::<_, i64>(5)? as u64,
                    output_tokens: row.get::<_, i64>(6)? as u64,
                    cache_read_tokens: row.get::<_, i64>(7)? as u64,
                    cache_write_tokens: row.get::<_, i64>(8)? as u64,
                    cost_usd: row.get(9)?,
                    state: cost_state_from_db(&row.get::<_, String>(10)?),
                },
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(parts)
}

/// Inserts the row of a turn; its id is the run id.
fn insert_run_cost(conn: &Connection, row: &RunCostSummaryRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO run_cost_summaries \
         (id, session_id, model_id, input_tokens, output_tokens, total_cost_usd, duration_ms, \
          created_at, state, requests, cache_read_tokens, cache_write_tokens) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        row.id,
        row.session_id,
        row.model_id,
        row.input_tokens as i64,
        row.output_tokens as i64,
        row.total_cost_usd,
        row.duration_ms as i64,
        row.created_at,
        row.detail.state.as_str(),
        row.detail.requests as i64,
        row.detail.cache_read_tokens as i64,
        row.detail.cache_write_tokens as i64,
    ])?;
    Ok(())
}

/// Inserts `parts` of the turn `run_id`, or of no turn.
fn insert_cost_parts(
    conn: &Connection,
    session_id: &str,
    run_id: Option<&str>,
    created_at: &str,
    parts: &[CostPart],
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO run_cost_parts \
         (run_id, session_id, created_at, provider_id, model_id, purpose, requests, input_tokens, \
          output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, state) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for part in parts {
        stmt.execute(params![
            run_id,
            session_id,
            created_at,
            part.provider_id,
            part.model_id,
            part.purpose.as_str(),
            part.requests as i64,
            part.input_tokens as i64,
            part.output_tokens as i64,
            part.cache_read_tokens as i64,
            part.cache_write_tokens as i64,
            part.cost_usd,
            part.state.as_str(),
        ])?;
    }
    Ok(())
}

/// Add `memories.project_id` and key the rows an earlier release wrote.
///
/// Memories were scoped by the directory of the session that recorded them
/// (`memories.project`). A session with its own git worktree runs in
/// `.../worktrees/<project>-<id prefix>/<branch>`, a path that belongs to that
/// one session and disappears with it, so the next session (and every restart)
/// saw an empty store even though the rows were still in the database. A row
/// is keyed by the project it belongs to instead, and this migration backfills
/// the key from what is on record, in order:
///
/// 1. a team's bucket, whose rows `team_memory_write` wrote, is keyed in the
///    `team:<name>` namespace a team's reads are confined to now;
/// 2. the session that recorded the row, while its row exists - the strongest
///    evidence there is, and the only one that re-homes a directory that was
///    never a checkout (a client label, a basename an older release wrote);
/// 3. the session that owned the directory, matched on the directory itself;
/// 4. the project whose worktree is the directory (a session that runs in the
///    project root, with no worktree of its own);
/// 5. the project a session worktree belongs to, read from the
///    `<name>-<first 8 of the project id>` layout
///    `project::worktree::session_worktree_path` writes. This is what re-homes
///    the rows of sessions that have since been deleted;
/// 6. the nearest project root the directory sits inside, on whole path
///    components, so `/work/repo/src` belongs to `/work/repo` and never to
///    `/work/repo2`.
///
/// A row none of those resolve keeps an empty `project_id`. No scope admits
/// such a row, whatever its `project` column says: one written with no project
/// at all is not handed to every project that asks, because a scoped
/// `/memory clear` would then delete another project's memories. The unscoped
/// API is what reaches them.
fn add_memory_columns(tx: &Connection) -> Result<()> {
    let has_project_id: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('memories') WHERE name='project_id'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_project_id {
        tx.execute_batch("ALTER TABLE memories ADD COLUMN project_id TEXT NOT NULL DEFAULT '';")?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_memories_project_id
         ON memories(project_id, updated_at DESC);",
    )?;

    // Rule 1: a team's bucket. Its rows are the ones `team_memory_write`
    // wrote, and nothing after this may claim them: the project heuristics
    // below would read `project = 'alpha'` as a checkout called `alpha` and
    // hand the team's notes - which a project-scoped `memory_forget` could then
    // delete - to that project.
    tx.execute(
        "UPDATE memories SET project_id = 'team:' || project \
         WHERE project_id = '' AND project != '' AND source = 'team_memory_write'",
        [],
    )?;

    // Rule 2: the session that recorded the row, asked before its directory is.
    // A row `project = 'alpha'` beside a real session id belongs to that
    // session's project, and the directory it names may never have been a
    // checkout at all (a basename an older release wrote, a row with no
    // directory). A value that names neither the directory nor the worktree of
    // the session that wrote it is a label its client chose, and that namespace
    // is left alone - as is a team's, which rule 1 has already keyed.
    let recorded_by: Vec<(i64, String, String)> = tx
        .prepare(
            "SELECT id, session_id, project FROM memories \
             WHERE project_id = '' AND session_id != ''",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, session_id, project) in recorded_by {
        let owner: Option<(String, String, String)> = tx
            .prepare_cached(
                "SELECT project_id, COALESCE(directory, ''), COALESCE(worktree, '') \
                 FROM sessions WHERE id = ?1 AND project_id != ''",
            )?
            .query_row(params![session_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((project_id, directory, worktree)) = owner else {
            continue;
        };
        if project.is_empty()
            || names_directory(&project, &directory)
            || names_directory(&project, &worktree)
        {
            tx.execute(
                "UPDATE memories SET project_id = ?1 WHERE id = ?2",
                params![project_id, id],
            )?;
        }
    }

    // Rules 3 and 4 in one statement, so a database with many memories is
    // re-keyed without a round trip per row.
    tx.execute_batch(
        "UPDATE memories SET project_id = COALESCE(
             (SELECT s.project_id FROM sessions s
               WHERE s.project_id != ''
                 AND (s.worktree = memories.project OR s.directory = memories.project)
               LIMIT 1),
             (SELECT p.id FROM projects p WHERE p.worktree = memories.project LIMIT 1),
             '')
         WHERE project_id = '' AND project != '';",
    )?;

    // Rule 5: what is left was written by a session whose row is gone; its
    // directory is still a session worktree of one of the stored projects.
    let unkeyed: Vec<String> = tx
        .prepare("SELECT DISTINCT project FROM memories WHERE project_id = '' AND project != ''")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for project in unkeyed {
        if let Some(id) = worktree_owner_project_id(tx, &project)? {
            tx.execute(
                "UPDATE memories SET project_id = ?1 WHERE project_id = '' AND project = ?2",
                params![id, project],
            )?;
        }
    }

    // Rule 6: a row written from a subdirectory of a checkout whose session is
    // gone. `/work/repo/src` is the project rooted at `/work/repo`, matched on
    // whole path components so `/work/repo2` stays a different project, and the
    // nearest (longest) root wins when several contain the directory.
    let projects: Vec<(String, String)> = tx
        .prepare("SELECT id, worktree FROM projects WHERE worktree != ''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    if !projects.is_empty() {
        let unkeyed: Vec<(i64, String)> = tx
            .prepare("SELECT id, project FROM memories WHERE project_id = '' AND project != ''")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (id, directory) in unkeyed {
            let owner = projects
                .iter()
                .filter(|(_, root)| is_under(&directory, root))
                .max_by_key(|(_, root)| root.len())
                .map(|(project_id, _)| project_id);
            if let Some(project_id) = owner {
                tx.execute(
                    "UPDATE memories SET project_id = ?1 WHERE id = ?2",
                    params![project_id, id],
                )?;
            }
        }
    }
    Ok(())
}

/// Whether a memory's `project` value names `directory`: the path itself, or
/// the basename an older release wrote in its place.
fn names_directory(key: &str, directory: &str) -> bool {
    if directory.is_empty() {
        return false;
    }
    key == directory || Path::new(directory).file_name().and_then(|n| n.to_str()) == Some(key)
}

/// Whether `directory` is `root` itself or sits inside it, judged on whole path
/// components: `/work/repo/src` is under `/work/repo`, `/work/repo2` is not.
fn is_under(directory: &str, root: &str) -> bool {
    match directory.strip_prefix(root) {
        Some("") => true,
        Some(rest) => rest.starts_with('/') || rest.starts_with('\\'),
        None => false,
    }
}

/// The project a session-worktree directory belongs to, read from the
/// `<name>-<first 8 characters of the project id>` parent directory
/// `project::worktree::session_worktree_path` creates, or `None` when the path
/// is not one or the prefix names no single project.
///
/// The migration cannot ask the filesystem - the worktree is usually gone by
/// the time its rows are re-keyed - so the layout is the only evidence left.
fn worktree_owner_project_id(tx: &Connection, directory: &str) -> Result<Option<String>> {
    let Some(parent) = Path::new(directory)
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    else {
        return Ok(None);
    };
    let Some((_, short_id)) = parent.rsplit_once('-') else {
        return Ok(None);
    };
    if short_id.len() != 8 || !short_id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let mut stmt = tx.prepare_cached(
        "SELECT id FROM projects WHERE length(id) = 36 AND substr(id, 9, 1) = '-' \
         AND substr(id, 1, 8) = ?1",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![short_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    // Two projects whose ids share a prefix cannot be told apart from the path
    // alone; leave the row legacy-keyed rather than guess between them.
    Ok(match ids.len() {
        1 => ids.into_iter().next(),
        _ => None,
    })
}

/// Give sessions their project rows: derive missing project ids, add the
/// project columns, and re-key legacy work-tree roots (spec `projects`).
fn migrate_projects(tx: &Connection) -> Result<()> {
    // Sessions created before project ids were recorded carry ''. Derive
    // the project from the stored directory once, here, so listing never
    // touches the filesystem.
    let unassigned: Vec<(String, String)> = tx
        .prepare("SELECT id, directory FROM sessions WHERE project_id = ''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, directory) in unassigned {
        tx.execute(
            "UPDATE sessions SET project_id = ?1 WHERE id = ?2",
            params![crate::project::project_root(&directory), id],
        )?;
    }

    // Spec `projects`: a project is a stored record. `sessions.project_id`
    // held the work-tree root path up to schema 5; give every distinct
    // root a project row and point its sessions at the row's id. No git
    // command runs here: remotes are detected when a project is first
    // used.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        worktree TEXT NOT NULL UNIQUE,
        provider_id TEXT,
        model_id TEXT,
        remote_kind TEXT,
        remote_host TEXT,
        remote_path TEXT,
        remote_url TEXT,
        remote_name TEXT,
        default_branch TEXT,
        remote_checked INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        archived_at TEXT
        );",
    )?;
    for (col, ty) in &[
        ("branch", "TEXT"),
        ("worktree", "TEXT"),
        ("pr_count", "INTEGER"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {col} {ty};"))?;
        }
    }
    // Project properties (schema 13): a description shown after the
    // project name, and an execution backend kind that new sessions
    // copy into `sessions.execution_backend`. NULL means the global one.
    for (table, col) in &[
        ("projects", "description"),
        ("projects", "execution_backend"),
        ("sessions", "execution_backend"),
    ] {
        let has_col: bool = tx
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name='{col}'"
            ))?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        if !has_col {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} TEXT;"))?;
        }
    }
    let legacy_roots: Vec<String> = tx
        .prepare(
            "SELECT DISTINCT project_id FROM sessions \
             WHERE project_id NOT IN (SELECT id FROM projects)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut rekeyed: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for root in legacy_roots {
        let project = project_store::ensure_project_on(tx, &root)?;
        tx.execute(
            "UPDATE sessions SET project_id = ?1 WHERE project_id = ?2",
            params![project.id, root],
        )?;
        rekeyed.insert(root, project.id);
    }
    rekey_sidebar_sections(tx, &rekeyed)?;
    Ok(())
}

/// Normalises the `host`/`repo` of existing `pr_reviews` rows to lowercase
/// (version 26, spec `prreview` FR-011, FR-012, FR-017).
///
/// Rows written before the key was lowercased hold the project remote's
/// spelling, while the lookups now ask in lowercase; SQLite compares TEXT
/// case-sensitively, so such a row would be invisible to `last_pr_review`,
/// `posted_pr_reviews` and `recorded_review_ids` and the pull request would
/// read as unreviewed (a second review would post, and a posted review's
/// findings would no longer count, FR-032).
///
/// Two `running` rows that differ only in case would collide on the partial
/// unique index once lowercased, so the older of them is marked failed first
/// and only the newest keeps running.
fn migrate_pr_reviews(tx: &Connection) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    tx.execute(
        "UPDATE pr_reviews SET state = 'failed', finished_at = ?1, \
         detail = CASE WHEN detail = '' THEN ?2 ELSE detail END \
         WHERE state = 'running' AND EXISTS (\
             SELECT 1 FROM pr_reviews AS newer \
             WHERE newer.state = 'running' \
               AND lower(newer.host) = lower(pr_reviews.host) \
               AND lower(newer.repo) = lower(pr_reviews.repo) \
               AND newer.number = pr_reviews.number \
               AND newer.started_at > pr_reviews.started_at)",
        params![
            now,
            "superseded: another running review of the same pull request"
        ],
    )?;
    tx.execute_batch("UPDATE OR REPLACE pr_reviews SET host = lower(host), repo = lower(repo);")?;
    Ok(())
}

/// Adds `pr_reviews.owner` to a table created before it existed (version 27,
/// spec `prreview` FR-017).
///
/// Rows already in the table keep the empty default, which
/// [`review_is_abandoned`](crate::pr_review_owner::review_is_abandoned) judges
/// by the abandonment window alone, as before.
fn add_pr_review_owner(tx: &Connection) -> Result<()> {
    let has_owner: bool = tx
        .prepare_cached("SELECT COUNT(*) FROM pragma_table_info('pr_reviews') WHERE name='owner'")?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if !has_owner {
        tx.execute_batch("ALTER TABLE pr_reviews ADD COLUMN owner TEXT NOT NULL DEFAULT '';")?;
    }
    Ok(())
}

/// Whether the database was last migrated to [`SCHEMA_VERSION`].
fn schema_is_current(conn: &Connection) -> Result<bool> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored == Some(SCHEMA_VERSION.to_string()))
}

/// Record [`SCHEMA_VERSION`] and rebuild a legacy message index, inside the
/// migration transaction.
fn record_schema_version(tx: &Connection) -> Result<()> {
    // Record the schema version so the next `Storage::open` (including
    // the background FTS warmup connection) hits the fast path. Written via
    // the transaction (not `conn`) so it commits atomically with the DDL
    // above (FUNC-019).
    let now = Utc::now().to_rfc3339();
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('schema_version', ?1, ?2)",
        params![SCHEMA_VERSION.to_string(), now],
    )?;

    // SQLITE T-01: the message index changed from a standalone FTS5 table
    // (which copied every message body into `messages_fts_content`) to a
    // contentless table keyed through `message_fts_keys`. A database
    // written by an earlier version still has the old shape, and the batch
    // above cannot have replaced it (`CREATE ... IF NOT EXISTS` leaves an
    // existing vtab alone), so detect and rebuild it here.
    let legacy_message_fts: bool = tx
        .prepare_cached(
            "SELECT COUNT(*) FROM pragma_table_info('messages_fts') WHERE name = 'message_id'",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0;
    if legacy_message_fts {
        tx.execute_batch(
            "DROP TABLE IF EXISTS messages_fts;
             CREATE VIRTUAL TABLE messages_fts USING fts5(
                 content,
                 content = '',
                 contentless_delete = 1,
                 tokenize = 'porter unicode61'
             );",
        )?;
    }
    Ok(())
}

/// Removes what the schedulers before the scheduled jobs left: the run history
/// of automations, the cron jobs, and the sessions of both with the sessions
/// below them, archived ones too. Every other session is kept.
fn remove_old_scheduler_data(tx: &Connection) -> Result<()> {
    let ids: Vec<String> = tx
        .prepare(
            "WITH RECURSIVE tree(id) AS ( \
                 SELECT id FROM sessions WHERE kind IN ('automation', 'cron') \
                 UNION SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id) \
             SELECT id FROM tree",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    delete_session_rows(tx, &ids)?;
    tx.execute_batch("DROP TABLE IF EXISTS automation_runs; DROP TABLE IF EXISTS cron_events;")?;
    Ok(())
}

/// Deletes the sessions `ids` with everything stored for them and records that
/// it did, inside the caller's transaction; see [`Storage::delete_session`].
/// Their descendants are not looked up, so `ids` must name them too.
///
/// Each table is cleared with one statement for all sessions, because every
/// `DELETE FROM sessions` is slow after search index entries were deleted: its
/// foreign key check needs a savepoint, and at a savepoint the index writes its
/// pending changes to disk. Session by session, thousands take a minute. The ids
/// are bound as one JSON array, so their number has no limit.
fn delete_session_rows(tx: &Connection, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let ids = serde_json::to_string(ids)?;
    // `session_presence` reads it. An id can have been deleted before.
    tx.execute(
        "INSERT OR REPLACE INTO deleted_sessions (id, deleted_at) \
         SELECT value, ?2 FROM json_each(?1)",
        params![ids, Utc::now().to_rfc3339()],
    )?;
    // Same cascade as `delete_messages`: the index entries, whose rowids only the
    // keys know, then the keys, then the messages.
    tx.execute(
        "DELETE FROM messages_fts WHERE rowid IN ( \
             SELECT rowid FROM message_fts_keys \
             WHERE session_id IN (SELECT value FROM json_each(?1)))",
        params![ids],
    )?;
    for key in [loops::ANSWERED_KEY, loops::FILES_KEY] {
        tx.execute(
            "DELETE FROM settings WHERE key IN (SELECT ?2 || value FROM json_each(?1))",
            params![ids, key],
        )?;
    }
    for table in [
        "message_fts_keys",
        "messages",
        "session_requests",
        "session_request_history",
        "session_run_ends",
        "session_loops",
        "autofix_events",
        "run_cost_parts",
        "run_cost_summaries",
        "background_tasks",
        "todos",
        "trigger_rules",
        "session_notices",
        "drift_checks",
        "sessions",
    ] {
        let column = if table == "sessions" {
            "id"
        } else {
            "session_id"
        };
        tx.execute(
            &format!("DELETE FROM {table} WHERE {column} IN (SELECT value FROM json_each(?1))"),
            params![ids],
        )?;
    }
    Ok(())
}

// The binds-read hook is per `Storage` instance: `autofix_bindings` is where the
// panel's refresh and the `autofix_status` tool both start their work, and the
// property both must keep is that the thread doing it is neither the one drawing
// a window nor the one driving an async runtime. A query cannot be made slow on
// demand, so a test states the property by observing which thread arrives there
// (see `Storage::set_autofix_bindings_read_hook`); nothing in production
// installs one.

impl Storage {
    /// Acquire the internal connection lock for raw SQL access.
    ///
    /// Returns a `MutexGuard` that derefs to the `rusqlite::Connection`.
    /// Intended for migration verification tests that need to inspect
    /// table schemas directly.
    #[doc(hidden)]
    pub fn conn_lock_for_test(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|e| anyhow::anyhow!("database lock poisoned: {e}"))
    }

    /// Install (or, with `None`, clear) the hook [`Storage::autofix_bindings`]
    /// calls before it reads the bindings of **this** database.
    ///
    /// For tests that assert which thread performs the read, against one
    /// `Storage`. The hook is held by the instance, so a database cannot observe
    /// another's reads and two tests in one process cannot overwrite each
    /// other's; dropping the hook still restores cleanup, but it is no longer
    /// what provides isolation.
    #[doc(hidden)]
    pub fn set_autofix_bindings_read_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        match self.autofix_bindings_read_hook.lock() {
            Ok(mut installed) => *installed = hook,
            // A poisoned lock here is a test's panic, not state: overwrite it.
            Err(poisoned) => *poisoned.into_inner() = hook,
        }
    }

    /// This database's bindings-read hook, if any, copied out so the caller can
    /// run it without holding the lock (the hook may itself install one).
    fn installed_autofix_bindings_read_hook(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        match self.autofix_bindings_read_hook.lock() {
            Ok(installed) => installed.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// PERF-069: whether this storage has a dedicated read-only connection.
    ///
    /// Returns `true` for file-backed storage that opened its reader
    /// successfully, `false` for in-memory storage (and any file-backed
    /// storage whose reader could not be opened), where reads share the
    /// writer connection.
    #[must_use]
    pub fn has_reader(&self) -> bool {
        self.reader.is_some()
    }

    /// PERF-004: return whether the `sessions.format_version` column
    /// exists, using the cached `AtomicBool` when it has already been
    /// populated (by [`migrate`](Self::migrate) or a prior call).
    ///
    /// On the first call after construction - when the flag is still
    /// `false` - this runs the `pragma_table_info` query once and records
    /// the result so every subsequent `get_session` / `list_sessions`
    /// call skips the `SQLite` round-trip.  The schema never loses the
    /// column after it has been added, so caching is safe.
    fn has_format_version_cached(&self, conn: &rusqlite::Connection) -> Result<bool> {
        if self
            .has_format_version
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(true);
        }
        let has: bool = conn
            .prepare_cached(
                "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='format_version'",
            )?
            .query_row([], |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            > 0;
        self.has_format_version
            .store(has, std::sync::atomic::Ordering::Relaxed);
        Ok(has)
    }

    /// Opens (or creates) a `SQLite` database at the given filesystem path and
    /// runs migrations to ensure the schema is up to date.
    ///
    /// # Errors
    ///
    /// Returns an error if the parent directory cannot be created, the database
    /// file cannot be opened, or migrations fail.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use codemason_storage::storage::Storage;
    /// use std::path::Path;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let storage = Storage::open(Path::new("/tmp/codemason-test.db"))?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            // SEC-codemason-storage-003 (SECTASKS T-017): the directory holds the
            // credential table and the full transcript history; keep it 0700.
            restrict_dir_permissions(parent);
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open database at {}", path.display()))?;
        // The database file (created above with the process umask) and its WAL
        // sidecars must be 0600: the row contents are the credentials.
        restrict_file_permissions(path);
        // R-24: generous busy_timeout FIRST, before any pragma that can contend
        // with another connection. `PRAGMA journal_mode=WAL` on a database that
        // is still in rollback-journal mode needs a brief exclusive lock to
        // rewrite the header, and it honours whatever busy handler is installed
        // when it runs. Setting the timeout afterwards meant the switch used
        // rusqlite's 5 s default and, when a second codemason process (two CLI
        // invocations, a concurrent test run) held a read or write lock on the
        // shared `~/.config/codemason/codemason.db`, `Storage::open` failed outright
        // with `Error code 5: database is locked` instead of waiting. Ordering
        // the timeout first makes every subsequent pragma as patient as the
        // rest of the connection. See `BUSY_TIMEOUT_MS`.
        conn.pragma_update(None, "busy_timeout", BUSY_TIMEOUT_MS)?;
        // SQLITE T-13: the bundled SQLite is compiled with foreign keys on, the one
        // of a system is not.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // PERF: Use WAL so background writers (e.g. the FTS warm-up) do not
        // block concurrent readers on the main thread, and set a busy_timeout
        // so a transient lock never surfaces as an immediate `DatabaseBusy`
        // error. Without these, `journal_mode=delete` serialises every reader
        // behind a writer and startup `get_setting` calls stall for the whole
        // rebuild.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // H-008: `synchronous=NORMAL` (instead of the default FULL) avoids an
        // fsync on every WAL commit while remaining crash-safe (the WAL is
        // still durable on checkpoint). This matches the activity-log store.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // R-23: explicit WAL auto-checkpoint so the WAL file does not grow to
        // hundreds of MB. See `WAL_AUTOCHECKPOINT_PAGES`.
        conn.pragma_update(None, "wal_autocheckpoint", WAL_AUTOCHECKPOINT_PAGES)?;
        // R-23: bound the WAL file itself. `wal_autocheckpoint` only schedules
        // checkpoints; without a size limit a checkpoint that could not
        // truncate (a concurrent reader held a mark) leaves the file at its
        // high-water mark forever. See `WAL_JOURNAL_SIZE_LIMIT_BYTES`.
        conn.pragma_update(None, "journal_size_limit", WAL_JOURNAL_SIZE_LIMIT_BYTES)?;
        let mut storage = Self {
            conn: Mutex::new(conn),
            reader: None,
            has_format_version: std::sync::atomic::AtomicBool::new(false),
            autofix_bindings_read_hook: Mutex::new(None),
            cache_identity: Arc::new(()),
        };
        storage.migrate()?;
        // SEC-codemason-storage-003 (SECTASKS T-041): the WAL sidecars are created
        // lazily by SQLite on the first write (the migration above), under the
        // process umask. Re-apply the 0600 restriction now that they exist, so
        // the sidecar files are not left world-readable.
        restrict_file_permissions(path);
        // PERF-069: open the dedicated read-only connection after migration so
        // the schema is complete. On any failure the reader is left `None` and
        // reads fall back to sharing the writer connection - a graceful
        // degradation rather than an `open` failure.
        storage.reader = Self::open_read_only(path);
        Ok(storage)
    }

    /// PERF-069: opens a second, read-only connection to the same database
    /// file for the read-only query paths. Returns `None` if the connection
    /// cannot be opened (e.g. the file is not readable), in which case callers
    /// fall back to the writer connection.
    ///
    /// WAL is a persistent database property set by the writer, so a
    /// read-only connection automatically observes it and never needs to run
    /// the `journal_mode` pragma (which would require a write). Only the
    /// connection-local `busy_timeout` is set so a transient lock during a
    /// checkpoint does not surface as `SQLITE_BUSY`.
    fn open_read_only(path: &Path) -> Option<Mutex<Connection>> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).ok()?;
        conn.pragma_update(None, "busy_timeout", BUSY_TIMEOUT_MS)
            .ok()?;
        Some(Mutex::new(conn))
    }

    /// R-23: Run a `PRAGMA wal_checkpoint(TRUNCATE)` to truncate the WAL file
    /// back to zero size.
    ///
    /// This is the explicit shutdown/operator checkpoint. It is *not* what
    /// bounds the WAL during a run: `journal_size_limit` (see
    /// `WAL_JOURNAL_SIZE_LIMIT_BYTES`) is what stops the file retaining the
    /// high-water mark of a large write burst, because `wal_autocheckpoint`
    /// alone can never truncate it back down.
    ///
    /// # Errors
    ///
    /// Returns an error if the writer connection's lock is poisoned or the
    /// checkpoint pragma itself fails.
    pub fn checkpoint_wal(&self) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        Ok(())
    }

    /// Returns the current `journal_mode` (e.g. `"wal"`, `"delete"`) for the
    /// underlying connection.  Used by tests to assert that a file-backed
    /// [`open`](Self::open) enables WAL so a background writer never
    /// serialises concurrent readers.
    pub fn journal_mode(&self) -> Result<String> {
        let conn = lock_conn!(self)?;
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        Ok(mode)
    }

    /// Opens an ephemeral in-memory database, useful for testing.
    ///
    /// # Errors
    ///
    /// Returns an error if the in-memory database cannot be created or
    /// migrations fail.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// ```
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let storage = Self {
            conn: Mutex::new(conn),
            // PERF-069: in-memory databases cannot be shared with a second
            // connection, so reads share the writer connection.
            reader: None,
            has_format_version: std::sync::atomic::AtomicBool::new(false),
            autofix_bindings_read_hook: Mutex::new(None),
            cache_identity: Arc::new(()),
        };
        storage.migrate()?;
        Ok(storage)
    }

    /// An opaque token unique to this storage instance, for process-local
    /// caches keyed by handle identity.
    #[doc(hidden)]
    #[must_use]
    pub fn cache_identity(&self) -> Arc<()> {
        Arc::clone(&self.cache_identity)
    }

    fn migrate(&self) -> Result<()> {
        let conn = lock_conn!(self)?;

        // Fast path: ensure the `settings` table exists (a single cheap
        // `CREATE TABLE IF NOT EXISTS`), then check whether the stored
        // `schema_version` matches [`SCHEMA_VERSION`].  On a warm start this
        // avoids re-parsing and catalog-checking all 34 `CREATE ... IF NOT
        // EXISTS` statements and 7 `pragma_table_info` column probes.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
            );",
        )?;
        if schema_is_current(&conn)? {
            // Schema is current - skip the full batch.  The
            // `format_version` column definitely exists on any DB with this
            // version, so cache that fact for `get_session` / `list_sessions`.
            self.has_format_version
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        }

        // Slow path: run the full migration batch atomically. The DDL batch and
        // the `schema_version` upsert below must commit together: if the batch
        // applied but the version write were lost, the next open would re-run
        // migrations against a schema it already believes is old, and a
        // concurrent open could observe a half-applied schema (FUNC-019).
        //
        // IMMEDIATE, not the default DEFERRED: the batch reads before it
        // writes, and SQLite refuses at once, without the busy timeout, to turn
        // a read into a write while another process is writing. So of two
        // processes that upgraded at once, one failed with "database is
        // locked". Now it waits here, and then finds the work done.
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        if schema_is_current(&tx)? {
            self.has_format_version
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        }

        tx.execute_batch(SCHEMA_DDL)?;
        add_task_columns(&tx, &self.has_format_version)?;
        add_session_columns(&tx)?;
        // Before `add_memory_columns`, so its backfill reads the project ids
        // `migrate_projects` re-keys legacy work-tree roots into and finds a
        // `projects` table that already holds them.
        migrate_projects(&tx)?;
        add_memory_columns(&tx)?;
        migrate_pr_reviews(&tx)?;
        add_pr_review_owner(&tx)?;
        add_workflow_columns(&tx)?;
        add_run_cost_parts(&tx)?;
        record_schema_version(&tx)?;
        // After `record_schema_version`, which gives the message index the
        // shape that deleting a session relies on.
        remove_old_scheduler_data(&tx)?;

        // `commit` consumes the transaction, so there is no dangling `tx` to
        // drop here.
        tx.commit()?;

        // Release the connection guard BEFORE the warm-up. The two take the
        // same `Mutex`, so holding it across the call self-deadlocked: every
        // `Storage::open_in_memory` (and so every test that builds storage)
        // hung inside `backfill_missing_fts_rows`. The guard is `mut`, so this
        // `drop` unlocks the connection.
        drop(conn);

        // Rebuild the message index and its key table from the base table after
        // the migration has committed. On a fresh database both sides are empty
        // and this is a no-op; on an upgrade it re-indexes every message once.
        self.warm_message_search_index()?;

        Ok(())
    }
    // -- Session CRUD ----------------------------------------------

    /// Inserts a new session row with the given `id` and `directory`.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails (e.g., duplicate id).
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/home/user/project").unwrap();
    /// ```
    pub fn create_session(&self, id: &str, directory: &str) -> Result<()> {
        self.create_session_with(id, directory, None, SessionKind::Interactive)
    }

    /// Creates a session with an explicit parent and kind (spec MULTISESSION).
    ///
    /// A sub-agent, teammate or forked-skill session records the session that
    /// started it as its parent, so it is archived with that session and never
    /// listed as a top-level session. The link is recorded even when the
    /// parent row is missing (a team re-spawned from disk after its lead was
    /// pruned): the child must still start, and the missing parent is logged.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{SessionKind, Storage};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("lead", "/tmp/project").unwrap();
    /// storage
    ///     .create_session_with("child", "/tmp/project", Some("lead"), SessionKind::Subagent)
    ///     .unwrap();
    /// assert_eq!(storage.list_child_sessions("lead").unwrap().len(), 1);
    /// ```
    pub fn create_session_with(
        &self,
        id: &str,
        directory: &str,
        parent_id: Option<&str>,
        kind: SessionKind,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        if let Some(parent) = parent_id {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                params![parent],
                |r| r.get(0),
            )?;
            if !exists {
                tracing::warn!(
                    session_id = %id,
                    parent_id = %parent,
                    "creating a child session whose parent is not in storage"
                );
            }
        }
        // A child session belongs to its parent's project; any other session
        // to the project its directory resolves to.
        let inherited: Option<String> = match parent_id {
            Some(parent) => conn
                .query_row(
                    "SELECT project_id FROM sessions WHERE id = ?1 AND project_id != ''",
                    params![parent],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        };
        let project_id = match inherited {
            Some(id) => id,
            None => project_store::project_id_for_directory_on(&conn, directory)?,
        };
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO sessions \
             (id, project_id, directory, parent_id, kind, created_at, updated_at, \
              execution_backend) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, \
              CASE WHEN ?4 IS NULL \
               THEN (SELECT execution_backend FROM projects WHERE id = ?2) \
               ELSE (SELECT execution_backend FROM sessions WHERE id = ?4) END)",
            params![
                id,
                project_id,
                directory,
                parent_id,
                kind.as_str(),
                now,
                now
            ],
        )?;
        Ok(())
    }

    /// The live direct children of a session, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_child_sessions(&self, parent_id: &str) -> Result<Vec<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, title, project_id, directory, parent_id, version, format_version, \
             created_at, updated_at, archived_at, summary FROM sessions \
             WHERE parent_id = ?1 AND archived_at IS NULL ORDER BY created_at",
        )?;
        let rows = stmt
            .query_map(params![parent_id], session_row_v5)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The live sub-agent sessions that have at least one live teammate
    /// child: the team leaders, whether or not their team still exists,
    /// oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_leader_sessions(&self) -> Result<Vec<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, title, project_id, directory, parent_id, version, format_version, \
             created_at, updated_at, archived_at, summary FROM sessions AS s \
             WHERE s.kind = ?1 AND s.archived_at IS NULL AND EXISTS (\
             SELECT 1 FROM sessions AS c WHERE c.parent_id = s.id AND c.kind = ?2 \
             AND c.archived_at IS NULL) ORDER BY s.created_at",
        )?;
        let rows = stmt
            .query_map(
                params![
                    SessionKind::Subagent.as_str(),
                    SessionKind::Teammate.as_str()
                ],
                session_row_v5,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// What created a session, or `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_kind(&self, id: &str) -> Result<Option<SessionKind>> {
        let conn = lock_conn_read!(self)?;
        let kind: Option<String> = conn
            .query_row(
                "SELECT kind FROM sessions WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(kind.map(|k| SessionKind::parse(&k)))
    }

    /// Fetches a single session by `id`, returning `None` if it does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/home/user/project").unwrap();
    /// let session = storage.get_session("sess-1").unwrap();
    /// assert!(session.is_some());
    /// assert_eq!(session.unwrap().directory, "/home/user/project");
    /// ```
    pub fn get_session(&self, id: &str) -> Result<Option<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        // PERF-004: skip the pragma_table_info round-trip when we already
        // know from `migrate()` whether the `format_version` column exists.
        // On the rare miss (storage constructed without migrate, or the
        // flag was never set), fall back to the pragma query and cache the
        // result so subsequent calls stay on the fast path.
        let has_format_version = self.has_format_version_cached(&conn)?;
        // PERF-071: use hoisted `const &str` SQL so no `String` is built per call.
        let sql = if has_format_version {
            SQL_GET_SESSION_FMT_VERSION
        } else {
            SQL_GET_SESSION_LEGACY
        };

        let mut stmt = conn.prepare_cached(sql)?;
        let row = stmt
            .query_row(params![id], |row| {
                Ok(SessionRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    project_id: row.get(2)?,
                    directory: row.get(3)?,
                    parent_id: row.get(4)?,
                    version: row.get(5)?,
                    format_version: if has_format_version { row.get(6)? } else { 1 },
                    created_at: if has_format_version {
                        row.get(7)?
                    } else {
                        row.get(6)?
                    },
                    updated_at: if has_format_version {
                        row.get(8)?
                    } else {
                        row.get(7)?
                    },
                    archived_at: if has_format_version {
                        row.get(9)?
                    } else {
                        row.get(8)?
                    },
                    summary: if has_format_version {
                        row.get(10)?
                    } else {
                        row.get(9)?
                    },
                })
            })
            .optional()?;
        Ok(row)
    }

    /// Lists all non-archived sessions ordered by most recently updated.
    ///
    /// The session of a workflow run ([`SessionKind::Workflow`]) is left out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project-a").unwrap();
    /// storage.create_session("sess-2", "/tmp/project-b").unwrap();
    /// let sessions = storage.list_sessions().unwrap();
    /// assert_eq!(sessions.len(), 2);
    /// ```
    pub fn list_sessions(&self) -> Result<Vec<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        // PERF-004: use the cached `format_version` existence flag so we
        // skip the pragma round-trip on every `list_sessions` call.
        let has_format_version = self.has_format_version_cached(&conn)?;
        // PERF-071: use hoisted `const &str` SQL so no `String` is built per call.
        let sql = if has_format_version {
            SQL_LIST_SESSIONS_FMT_VERSION
        } else {
            SQL_LIST_SESSIONS_LEGACY
        };

        let mut stmt = conn.prepare_cached(sql)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SessionRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    project_id: row.get(2)?,
                    directory: row.get(3)?,
                    parent_id: row.get(4)?,
                    version: row.get(5)?,
                    format_version: if has_format_version { row.get(6)? } else { 1 },
                    created_at: if has_format_version {
                        row.get(7)?
                    } else {
                        row.get(6)?
                    },
                    updated_at: if has_format_version {
                        row.get(8)?
                    } else {
                        row.get(7)?
                    },
                    archived_at: if has_format_version {
                        row.get(9)?
                    } else {
                        row.get(8)?
                    },
                    summary: if has_format_version {
                        row.get(10)?
                    } else {
                        row.get(9)?
                    },
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Updates the title of an existing session and touches `updated_at`.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails, or when no row matched `id` -
    /// a session that has been deleted must not report a successful rename.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.update_session("sess-1", "My New Title").unwrap();
    /// let session = storage.get_session("sess-1").unwrap().unwrap();
    /// assert_eq!(session.title, "My New Title");
    ///
    /// // A session that no longer exists cannot be renamed.
    /// assert!(storage.update_session("sess-gone", "Too late").is_err());
    /// ```
    pub fn update_session(&self, id: &str, title: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let updated = conn.execute(
            "UPDATE sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now, id],
        )?;
        if updated == 0 {
            anyhow::bail!("session not found: {id}");
        }
        Ok(())
    }

    /// Marks a session as archived by setting `archived_at` to the current time.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.archive_session("sess-1").unwrap();
    /// let sessions = storage.list_sessions().unwrap();
    /// assert!(sessions.is_empty(), "archived sessions are excluded from list");
    /// ```
    pub fn archive_session(&self, id: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        // A session's sub-agent, teammate and skill sessions go with it.
        conn.execute(
            "WITH RECURSIVE tree(id) AS ( \
                 SELECT ?2 UNION SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id) \
             UPDATE sessions SET archived_at = ?1, updated_at = ?1 \
             WHERE id IN (SELECT id FROM tree) AND archived_at IS NULL",
            params![now, id],
        )?;
        Ok(())
    }

    /// Clears a session's archive mark so it is listed again (MULTISESSION
    /// FR-08).
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.archive_session("sess-1").unwrap();
    /// storage.unarchive_session("sess-1").unwrap();
    /// assert_eq!(storage.list_sessions().unwrap().len(), 1);
    /// ```
    pub fn unarchive_session(&self, id: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        // Its descendants come back with it.
        conn.execute(
            "WITH RECURSIVE tree(id) AS ( \
                 SELECT ?2 UNION SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id) \
             UPDATE sessions SET archived_at = NULL, updated_at = ?1 \
             WHERE id IN (SELECT id FROM tree)",
            params![now, id],
        )?;
        Ok(())
    }

    /// Lists archived top-level and child sessions, most recently archived
    /// first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.archive_session("sess-1").unwrap();
    /// assert_eq!(storage.list_archived_sessions().unwrap().len(), 1);
    /// ```
    pub fn list_archived_sessions(&self) -> Result<Vec<SessionRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, title, project_id, directory, parent_id, version, format_version, \
             created_at, updated_at, archived_at, summary \
             FROM sessions WHERE archived_at IS NOT NULL ORDER BY archived_at DESC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SessionRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    project_id: row.get(2)?,
                    directory: row.get(3)?,
                    parent_id: row.get(4)?,
                    version: row.get(5)?,
                    format_version: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                    archived_at: row.get(9)?,
                    summary: row.get(10)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Pins or unpins a session (MULTISESSION FR-08). Pinning does not touch
    /// `updated_at`, so it never reorders the session list.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.set_session_pinned("sess-1", true).unwrap();
    /// assert!(storage.pinned_session_ids().unwrap().contains("sess-1"));
    /// ```
    pub fn set_session_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET pinned = ?1 WHERE id = ?2",
            params![i64::from(pinned), id],
        )?;
        Ok(())
    }

    /// Ids of the pinned, non-archived sessions.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn pinned_session_ids(&self) -> Result<std::collections::HashSet<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn
            .prepare_cached("SELECT id FROM sessions WHERE pinned = 1 AND archived_at IS NULL")?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// Marks a session unread or read (SESSIONMENU FR-08). Like pinning, it
    /// does not touch `updated_at`, so it never reorders the session list.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.set_session_unread("sess-1", true).unwrap();
    /// assert!(storage.unread_session_ids().unwrap().contains("sess-1"));
    /// ```
    pub fn set_session_unread(&self, id: &str, unread: bool) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE sessions SET unread = ?1 WHERE id = ?2",
            params![i64::from(unread), id],
        )?;
        Ok(())
    }

    /// Ids of the unread, non-archived sessions.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn unread_session_ids(&self) -> Result<std::collections::HashSet<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn
            .prepare_cached("SELECT id FROM sessions WHERE unread = 1 AND archived_at IS NULL")?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// Ids of a session and all its descendants (sub-agent, teammate, skill
    /// sessions), the session itself first. Empty when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_tree_ids(&self, id: &str) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        Self::tree_ids(&conn, id)
    }

    /// [`Storage::session_tree_ids`] on an open connection.
    fn tree_ids(conn: &rusqlite::Connection, id: &str) -> Result<Vec<String>> {
        let mut stmt = conn.prepare_cached(
            "WITH RECURSIVE tree(id, depth) AS ( \
                 SELECT id, 0 FROM sessions WHERE id = ?1 \
                 UNION SELECT s.id, t.depth + 1 FROM sessions s JOIN tree t ON s.parent_id = t.id) \
             SELECT id FROM tree ORDER BY depth",
        )?;
        let ids = stmt
            .query_map(params![id], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// Permanently deletes a session and all its descendants (SESSIONMENU
    /// FR-13): their messages and search index entries, run cost summaries,
    /// background task rows and todos, then the session rows. Memories and
    /// initiatives are project knowledge and are kept. The ids stay on record as
    /// [`SessionPresence::Deleted`]. One transaction, so a failure deletes and
    /// records nothing.
    ///
    /// # Returns
    ///
    /// The ids deleted, the session itself first; empty when it did not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if a query fails; nothing is deleted then.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{SessionKind, Storage};
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("lead", "/tmp/project").unwrap();
    /// storage
    ///     .create_session_with("child", "/tmp/project", Some("lead"), SessionKind::Subagent)
    ///     .unwrap();
    /// storage.create_message(&Message::user_text("lead", "hi")).unwrap();
    /// assert_eq!(storage.delete_session("lead").unwrap(), ["lead", "child"]);
    /// assert!(storage.get_session("child").unwrap().is_none());
    /// assert!(storage.get_messages("lead").unwrap().is_empty());
    /// ```
    pub fn delete_session(&self, id: &str) -> Result<Vec<String>> {
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE, because it reads first: see `delete_messages`.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ids = Self::tree_ids(&tx, id)?;
        delete_session_rows(&tx, &ids)?;
        tx.commit()?;
        Ok(ids)
    }

    /// What this database knows of each session of `ids`.
    ///
    /// Files on other systems are deleted once their session is
    /// [`Deleted`](SessionPresence::Deleted), so a failure to look is always an
    /// error and never an answer. A session that is stored counts, whatever the
    /// record of deleted sessions says.
    ///
    /// # Returns
    ///
    /// An answer for every id of `ids`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_presence(&self, ids: &[String]) -> Result<HashMap<String, SessionPresence>> {
        let conn = lock_conn_read!(self)?;
        // One JSON array, so the number of ids has no limit.
        let wanted = serde_json::to_string(ids)?;
        let mut stmt = conn.prepare_cached(
            "SELECT w.value, s.id IS NOT NULL, s.archived_at IS NOT NULL, d.id IS NOT NULL \
             FROM json_each(?1) w LEFT JOIN sessions s ON s.id = w.value \
             LEFT JOIN deleted_sessions d ON d.id = w.value",
        )?;
        let rows = stmt.query_map(params![wanted], |row| {
            let presence = match (row.get(1)?, row.get(2)?, row.get(3)?) {
                (true, true, _) => SessionPresence::Archived,
                (true, false, _) => SessionPresence::Open,
                (false, _, true) => SessionPresence::Deleted,
                (false, _, false) => SessionPresence::Unknown,
            };
            Ok((row.get(0)?, presence))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Copies a session's transcript into a new top-level interactive
    /// session (SESSIONMENU FR-10).
    ///
    /// The fork works in the same directory, is titled `title`, and gets
    /// every message of `source` with a new id, in order, with the original
    /// timestamps and its own search index entries. The source is not
    /// changed and the two are not linked: deleting or archiving one leaves
    /// the other alone.
    ///
    /// # Arguments
    ///
    /// * `source` - the session to copy.
    /// * `new_id` - id for the new session.
    /// * `title` - title for the new session.
    ///
    /// # Errors
    ///
    /// Returns an error when `source` does not exist or a write fails; then
    /// nothing is created.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("src", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("src", "hi")).unwrap();
    /// storage.fork_session("src", "copy", "src (fork)").unwrap();
    /// assert_eq!(storage.get_messages("copy").unwrap()[0].text_content(), "hi");
    /// ```
    pub fn fork_session(&self, source: &str, new_id: &str, title: &str) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        // The fork belongs to the source's project record.
        let found: Option<(String, String)> = tx
            .query_row(
                "SELECT directory, project_id FROM sessions WHERE id = ?1",
                params![source],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((directory, project_id)) = found else {
            anyhow::bail!("session not found: {source}");
        };
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO sessions \
             (id, title, project_id, directory, parent_id, kind, created_at, updated_at, \
              execution_backend, forked_from) \
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?6, \
              (SELECT execution_backend FROM sessions WHERE id = ?7), ?7)",
            params![
                new_id,
                title,
                project_id,
                directory,
                SessionKind::Interactive.as_str(),
                now,
                source
            ],
        )?;
        let rows: Vec<(String, String, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT role, parts, created_at, updated_at FROM messages \
                 WHERE session_id = ?1 ORDER BY created_at ASC",
            )?;
            stmt.query_map(params![source], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (role, parts_json, created, updated) in rows {
            let message_id = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO messages (id, session_id, role, parts, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![message_id, new_id, role, parts_json, created, updated],
            )?;
            let parts: Vec<MessagePart> = serde_json::from_str(&parts_json)?;
            Self::upsert_fts_row(&tx, &message_id, new_id, &role, &parts)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Binds a session to a pull/merge request, replacing any earlier
    /// binding (SESSIONMENU FR-14). The session's Auto-fix on/off setting is
    /// kept; its paused state, last-seen head commit and dedup history are
    /// kept only when the same request is bound again.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{SessionRequest, Storage};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("s", "/tmp/project").unwrap();
    /// let request = SessionRequest {
    ///     session_id: "s".into(),
    ///     forge: "github".into(),
    ///     host: "github.com".into(),
    ///     repo: "o/r".into(),
    ///     number: 7,
    ///     title: "Fix".into(),
    ///     web_url: "https://github.com/o/r/pull/7".into(),
    ///     head_branch: "fix".into(),
    ///     state: "open".into(),
    /// };
    /// storage.set_session_request(&request).unwrap();
    /// assert_eq!(storage.session_request("s").unwrap(), Some(request));
    /// ```
    pub fn set_session_request(&self, request: &SessionRequest) -> Result<()> {
        self.write_session_request(request, AutofixOnBind::Keep)
    }

    /// [`Storage::set_session_request`], plus the Auto-fix change `autofix`
    /// asks for, in the same transaction as the binding write. A separate
    /// second write could fail (a busy database) after the binding landed,
    /// leaving a request bound with Auto-fix off while the caller reported
    /// an error.
    fn write_session_request(
        &self,
        request: &SessionRequest,
        autofix: AutofixOnBind,
    ) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        // The binding and its history row are written together. IMMEDIATE, not
        // the default DEFERRED: the decision below is a read (`previous`) that
        // the writes then act on, and a deferred transaction upgrades its read
        // snapshot on the first write. If another process bound this session
        // in between, that upgrade fails with `SQLITE_BUSY_SNAPSHOT`, which
        // `busy_timeout` cannot wait out because retrying the upgrade can never
        // succeed without a fresh snapshot. Taking the write lock up front
        // serialises the two binds instead, so the loser waits and then sees
        // the winner's binding rather than failing.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Is this a rebind to a *different* request? The dedup history, the
        // attempt streak and Auto-merge describe one binding, not one session,
        // so they are dropped when the binding changes (Auto-merge carried over
        // let a request the agent opened later merge without the user arming
        // it, audit AF-01). Without that, a session rebound
        // between two GitLab instances that both have `note:501` suppressed the
        // second instance's note, because the first one's id was still recorded
        // against the session. `forge` and `host` are part of the identity for
        // the same reason - `o/r#7` on two hosts is two requests.
        let previous: Option<(String, String, String, i64)> = tx
            .query_row(
                "SELECT forge, host, repo, number FROM session_requests WHERE session_id = ?1",
                params![request.session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        // Keep the history only for the request already bound. A first bind,
        // or one after `clear_session_request`, drops whatever an earlier
        // binding left behind.
        let first_bind = previous.is_none();
        let keep_history = previous.is_some_and(|(forge, host, repo, number)| {
            forge == request.forge
                && host == request.host
                && repo == request.repo
                && number == i64::try_from(request.number).unwrap_or(i64::MAX)
        });
        tx.execute(
            "INSERT INTO session_requests \
             (session_id, forge, host, repo, number, title, web_url, head_branch, state, \
              updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(session_id) DO UPDATE SET \
              autofix_paused = CASE WHEN number = excluded.number AND repo = excluded.repo \
                  AND forge = excluded.forge AND host = excluded.host \
                  THEN autofix_paused ELSE 0 END, \
              head_sha = CASE WHEN number = excluded.number AND repo = excluded.repo \
                  AND forge = excluded.forge AND host = excluded.host \
                  THEN head_sha ELSE NULL END, \
              automerge = CASE WHEN number = excluded.number AND repo = excluded.repo \
                  AND forge = excluded.forge AND host = excluded.host \
                  THEN automerge ELSE 0 END, \
              autofix_wakeups = CASE WHEN number = excluded.number AND repo = excluded.repo \
                  AND forge = excluded.forge AND host = excluded.host \
                  THEN autofix_wakeups ELSE 0 END, \
              forge_status = CASE WHEN number = excluded.number AND repo = excluded.repo \
                  AND forge = excluded.forge AND host = excluded.host \
                  THEN forge_status ELSE NULL END, \
              forge = excluded.forge, host = excluded.host, repo = excluded.repo, \
              number = excluded.number, title = excluded.title, web_url = excluded.web_url, \
              head_branch = excluded.head_branch, state = excluded.state, \
              updated_at = excluded.updated_at",
            params![
                request.session_id,
                request.forge,
                request.host,
                request.repo,
                i64::try_from(request.number).unwrap_or(i64::MAX),
                request.title,
                request.web_url,
                request.head_branch,
                request.state,
                Utc::now().to_rfc3339()
            ],
        )?;
        let enable = match autofix {
            AutofixOnBind::Keep => false,
            AutofixOnBind::OnIfFirst => {
                first_bind
                    || (!keep_history
                        && tx.query_row(
                            "SELECT autofix_default_off FROM session_requests \
                             WHERE session_id = ?1",
                            params![request.session_id],
                            |r| r.get::<_, bool>(0),
                        )?)
            }
            AutofixOnBind::On => true,
            AutofixOnBind::OffIfNew => {
                if !keep_history {
                    // An `/autofix off` of the user's own is left unmarked, so it
                    // stays in force when the setting is turned on again.
                    tx.execute(
                        "UPDATE session_requests SET autofix = 0, autofix_default_off = \
                         CASE WHEN ?2 OR autofix = 1 THEN 1 ELSE autofix_default_off END \
                         WHERE session_id = ?1",
                        params![request.session_id, first_bind],
                    )?;
                }
                false
            }
        };
        if enable {
            // What `set_session_autofix(.., true)` writes.
            tx.execute(
                "UPDATE session_requests SET autofix = 1, autofix_default_off = 0, \
                 autofix_paused = 0, \
                 autofix_resumed_at = ?2, autofix_wakeups = 0 WHERE session_id = ?1",
                params![request.session_id, Utc::now().to_rfc3339()],
            )?;
        }
        if !keep_history {
            // Same transaction as the binding write, so a poll can never see
            // the new request with the old request's history.
            tx.execute(
                "DELETE FROM autofix_events WHERE session_id = ?1",
                params![request.session_id],
            )?;
        }
        tx.execute(
            "INSERT INTO session_request_history \
             (session_id, forge, host, repo, number, title, web_url, head_branch, state, \
              first_seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(session_id, host, repo, number) DO UPDATE SET \
              forge = excluded.forge, title = excluded.title, web_url = excluded.web_url, \
              head_branch = excluded.head_branch, state = excluded.state",
            params![
                request.session_id,
                request.forge,
                request.host,
                request.repo,
                i64::try_from(request.number).unwrap_or(i64::MAX),
                request.title,
                request.web_url,
                request.head_branch,
                request.state,
                Utc::now().to_rfc3339()
            ],
        )?;
        // The sidebar's per-branch request count (`pr_count`) is otherwise
        // only written by the forge poll, so a request just opened from this
        // session stayed uncounted until the next poll (issue #78). The
        // requests bound to this session from its branch are a lower bound
        // (the poll counts every state), so raise the count to it for every
        // session of the project on that branch, never lowering it.
        tx.execute(
            "UPDATE sessions SET pr_count = ( \
                 SELECT COUNT(*) FROM session_request_history \
                 WHERE session_id = ?1 AND head_branch = ?2) \
             WHERE branch = ?2 \
               AND (id = ?1 OR project_id = (SELECT project_id FROM sessions WHERE id = ?1)) \
               AND COALESCE(pr_count, 0) < ( \
                 SELECT COUNT(*) FROM session_request_history \
                 WHERE session_id = ?1 AND head_branch = ?2)",
            params![request.session_id, request.head_branch],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every pull/merge request ever bound to session `session_id`, newest
    /// first. The current binding is among them; earlier ones stay after a
    /// rebind or `/autofix unbind`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_request_history(&self, session_id: &str) -> Result<Vec<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT session_id, forge, host, repo, number, title, web_url, head_branch, state \
             FROM session_request_history WHERE session_id = ?1 \
             ORDER BY first_seen_at DESC, number DESC",
        )?;
        let rows = stmt
            .query_map(params![session_id], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every session's request history, keyed by session id, each list newest
    /// first as [`Self::session_request_history`] orders it; sessions with no
    /// requests are absent. One query, for the sessions sidebar.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_request_histories(&self) -> Result<HashMap<String, Vec<SessionRequest>>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT session_id, forge, host, repo, number, title, web_url, head_branch, state \
             FROM session_request_history \
             ORDER BY session_id, first_seen_at DESC, number DESC",
        )?;
        let rows = stmt
            .query_map([], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut histories: HashMap<String, Vec<SessionRequest>> = HashMap::new();
        for request in rows {
            histories
                .entry(request.session_id.clone())
                .or_default()
                .push(request);
        }
        Ok(histories)
    }

    /// One history row per pull/merge request still recorded as `open` in a
    /// live (not archived) session, so its state can be refreshed. The
    /// `session_id` is any one session that had it.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn open_request_history(&self) -> Result<Vec<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT MIN(h.session_id), h.forge, h.host, h.repo, h.number, MAX(h.title), \
             MAX(h.web_url), MAX(h.head_branch), h.state FROM session_request_history h \
             JOIN sessions s ON s.id = h.session_id \
             WHERE h.state = 'open' AND s.archived_at IS NULL \
             GROUP BY h.forge, h.host, h.repo, h.number \
             ORDER BY h.host, h.repo, h.number",
        )?;
        let rows = stmt
            .query_map([], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One history row per GitHub pull request of a live (not archived)
    /// session whose diff size has not been read yet, in any state, so the
    /// history refresh can read it once. GitLab merge requests report no
    /// line counts and are left out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn request_history_missing_stats(&self) -> Result<Vec<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT MIN(h.session_id), h.forge, h.host, h.repo, h.number, MAX(h.title), \
             MAX(h.web_url), MAX(h.head_branch), MAX(h.state) FROM session_request_history h \
             JOIN sessions s ON s.id = h.session_id \
             WHERE h.forge = 'github' AND h.additions IS NULL AND s.archived_at IS NULL \
             GROUP BY h.forge, h.host, h.repo, h.number \
             ORDER BY h.host, h.repo, h.number",
        )?;
        let rows = stmt
            .query_map([], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Records the diff size of request `number` of `repo` on `host` in
    /// every session's history.
    ///
    /// # Arguments
    ///
    /// * `host`, `repo`, `number` - the request.
    /// * `additions`, `deletions` - lines added and removed.
    ///
    /// # Returns
    ///
    /// The number of history rows that changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_request_diff_stats(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        additions: u64,
        deletions: u64,
    ) -> Result<usize> {
        let as_i64 = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_request_history SET additions = ?4, deletions = ?5 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 \
               AND (additions IS NOT ?4 OR deletions IS NOT ?5)",
            params![
                host,
                repo,
                as_i64(number),
                as_i64(additions),
                as_i64(deletions)
            ],
        )?;
        Ok(changed)
    }

    /// The diff size of every request whose size has been read, keyed by
    /// `(host, repo, number)`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn request_diff_stats(&self) -> Result<HashMap<RequestKey, DiffStats>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT host, repo, number, MAX(additions), MAX(deletions) \
             FROM session_request_history \
             WHERE additions IS NOT NULL AND deletions IS NOT NULL \
             GROUP BY host, repo, number",
        )?;
        let count = |n: i64| u64::try_from(n).unwrap_or(0);
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        count(r.get::<_, i64>(2)?),
                    ),
                    DiffStats {
                        additions: count(r.get::<_, i64>(3)?),
                        deletions: count(r.get::<_, i64>(4)?),
                    },
                ))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// Records `base` as the target branch of request `number` of `repo` on
    /// `host` in every session's history.
    ///
    /// # Returns
    ///
    /// The number of history rows that changed. An empty `base` means the
    /// forge did not say, and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_request_base(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        base: &str,
    ) -> Result<usize> {
        if base.is_empty() {
            return Ok(0);
        }
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_request_history SET base_branch = ?4 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 AND base_branch IS NOT ?4",
            params![host, repo, i64::try_from(number).unwrap_or(i64::MAX), base],
        )?;
        Ok(changed)
    }

    /// The target branch of each request whose branch is known.
    ///
    /// # Returns
    ///
    /// The branches, keyed by `(host, repo, number)`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn request_bases(&self) -> Result<HashMap<RequestKey, String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT host, repo, number, MAX(base_branch) FROM session_request_history \
             WHERE base_branch IS NOT NULL GROUP BY host, repo, number",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let number = u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0);
                Ok(((r.get(0)?, r.get(1)?, number), r.get(3)?))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// Which session each fork was copied from.
    ///
    /// # Returns
    ///
    /// Fork id to source id, for forks that are not archived. The source may
    /// have been deleted since.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_forks(&self) -> Result<HashMap<String, String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, forked_from FROM sessions \
             WHERE forked_from IS NOT NULL AND archived_at IS NULL",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// Keeps how the last run of `end.kind` in a session ended, in place of an
    /// earlier one.
    ///
    /// # Arguments
    ///
    /// * `end` - The session, the kind of run, its data and when it ended.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_run_end(&self, end: &RunEnd) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "INSERT OR REPLACE INTO session_run_ends (session_id, kind, data, ended_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![end.session_id, end.kind.as_str(), end.data, end.ended_at],
        )?;
        Ok(())
    }

    /// Every kept end of a run, for sessions that are not archived.
    ///
    /// # Returns
    ///
    /// The ends, oldest first. A row of a kind this version does not know is
    /// left out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn run_ends(&self) -> Result<Vec<RunEnd>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT e.session_id, e.kind, e.data, e.ended_at FROM session_run_ends e \
             JOIN sessions s ON s.id = e.session_id WHERE s.archived_at IS NULL \
             ORDER BY e.ended_at, e.session_id, e.kind",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let Some(kind) = RunKind::parse(&r.get::<_, String>(1)?) else {
                    return Ok(None);
                };
                Ok(Some(RunEnd {
                    session_id: r.get(0)?,
                    kind,
                    data: r.get(2)?,
                    ended_at: r.get(3)?,
                }))
            })?
            .filter_map(rusqlite::Result::transpose)
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Removes the kept end of a run of `kind` in `session_id`.
    ///
    /// # Returns
    ///
    /// The number of rows removed.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn delete_run_end(&self, session_id: &str, kind: RunKind) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let removed = conn.execute(
            "DELETE FROM session_run_ends WHERE session_id = ?1 AND kind = ?2",
            params![session_id, kind.as_str()],
        )?;
        Ok(removed)
    }

    /// Records the current `state` and `title` of request `number` of
    /// `repo` on `host` in every session's history.
    ///
    /// # Returns
    ///
    /// The number of history rows that changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_request_history_state(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        state: &str,
        title: &str,
    ) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_request_history SET state = ?4, title = ?5 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 \
               AND (state <> ?4 OR title <> ?5)",
            params![
                host,
                repo,
                i64::try_from(number).unwrap_or(i64::MAX),
                state,
                title
            ],
        )?;
        Ok(changed)
    }

    /// Records why open request `number` of `repo` on `host` cannot land, in
    /// every session's history, so a session row can draw its badge red.
    ///
    /// Only problems are stored: a clean request is recorded as clean, which
    /// is the same value a history row has before its problem is first read,
    /// so "not read yet" and "nothing wrong" are deliberately indistinguishable
    /// (neither is a failure, and a badge must not turn green on a guess).
    ///
    /// # Returns
    ///
    /// The number of history rows that changed.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_request_problems(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        problem: RequestProblem,
    ) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_request_history SET ci_failed = ?4, merge_conflict = ?5 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 \
               AND (ci_failed <> ?4 OR merge_conflict <> ?5)",
            params![
                host,
                repo,
                i64::try_from(number).unwrap_or(i64::MAX),
                i64::from(problem.ci_failed),
                i64::from(problem.conflict)
            ],
        )?;
        Ok(changed)
    }

    /// Why each open request cannot land, keyed by `(host, repo, number)`.
    /// Requests with no recorded problem are absent, so a caller reads a
    /// missing key as [`RequestProblem::default`].
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn request_problems(&self) -> Result<HashMap<RequestKey, RequestProblem>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT host, repo, number, MAX(ci_failed), MAX(merge_conflict) \
             FROM session_request_history \
             WHERE ci_failed <> 0 OR merge_conflict <> 0 \
             GROUP BY host, repo, number",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                    ),
                    RequestProblem {
                        ci_failed: r.get::<_, i64>(3)? != 0,
                        conflict: r.get::<_, i64>(4)? != 0,
                    },
                ))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// The request session `session_id` is bound to, if any.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_request(&self, session_id: &str) -> Result<Option<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                "SELECT session_id, forge, host, repo, number, title, web_url, head_branch, \
                 state FROM session_requests WHERE session_id = ?1",
                params![session_id],
                session_request_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Binds `request` to the top-level session of `request.session_id`
    /// (see [`Storage::root_session_id`]), so a request created by a
    /// sub-agent belongs to the session the user sees.
    ///
    /// A session that had no binding before gets Auto-fix turned on when
    /// `autofix_default` is set (`vcs.autofix.default_on`, FR-16), and so does
    /// one bound to another request whose Auto-fix only that setting had kept
    /// off; the user's own `/autofix off` stays in force. When it is
    /// not, a request the session was not bound to yet starts with Auto-fix
    /// off, also when Auto-fix was on for the session's previous request; binding
    /// the same request again keeps its setting.
    ///
    /// # Returns
    ///
    /// The id of the session the request was bound to.
    ///
    /// # Errors
    ///
    /// Returns an error if a query or the write fails.
    pub fn bind_session_request(
        &self,
        request: &SessionRequest,
        autofix_default: bool,
    ) -> Result<String> {
        let autofix = if autofix_default {
            AutofixOnBind::OnIfFirst
        } else {
            AutofixOnBind::OffIfNew
        };
        self.bind_root(request, autofix)
    }

    /// Binds `request` to the top-level session of `request.session_id`, as
    /// [`Storage::bind_session_request`] does, and turns Auto-fix on for it
    /// whatever its earlier setting, in the same transaction (the
    /// `autofix_add` tool, which opens a request in order to watch it).
    ///
    /// # Returns
    ///
    /// The id of the session the request was bound to.
    ///
    /// # Errors
    ///
    /// Returns an error if a query or the write fails; then nothing is
    /// written.
    pub fn bind_session_request_watched(&self, request: &SessionRequest) -> Result<String> {
        self.bind_root(request, AutofixOnBind::On)
    }

    /// The shared body of the two binds above.
    fn bind_root(&self, request: &SessionRequest, autofix: AutofixOnBind) -> Result<String> {
        let root = self.root_session_id(&request.session_id)?;
        let bound = SessionRequest {
            session_id: root.clone(),
            ..request.clone()
        };
        self.write_session_request(&bound, autofix)?;
        Ok(root)
    }

    /// Removes session `session_id`'s binding; a no-op when it has none.
    ///
    /// The session's dedup history and attempt streak go with it, in the same
    /// transaction. They describe one binding, exactly as they do for a
    /// rebind (see [`Storage::set_session_request`]), so a session unbound and
    /// then bound to another request must not carry the first request's ids
    /// into the second: `note:501` on two GitLab instances is two notes, and
    /// keeping the row would silently suppress the new one.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn clear_session_request(&self, session_id: &str) -> Result<()> {
        self.clear_session_request_if(session_id, None).map(|_| ())
    }

    /// Removes session `session_id`'s binding, but only while it is still the
    /// request `expected` names; the events go with it as in
    /// [`Storage::clear_session_request`].
    ///
    /// The check and the delete are one statement inside an immediate
    /// transaction, so a background bind cannot land between them: a caller
    /// that first reads the binding and then clears it would otherwise unbind
    /// whatever request arrived in between. That is exactly the Auto-fix
    /// panel's *Remove* confirmation, which names a request the reader saw and
    /// must never remove a replacement nobody asked about.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session holding the binding.
    /// * `expected` - the request to remove as `(forge, host, repo, number)` -
    ///   the same four fields a bind treats as one binding's identity - or
    ///   `None` to remove whatever the session is bound to.
    ///
    /// # Returns
    ///
    /// `true` when a binding was removed, `false` when the session had none or
    /// its binding is a different request (which is then left untouched, with
    /// its events).
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails; nothing is removed then.
    pub fn clear_session_request_if(
        &self,
        session_id: &str,
        expected: Option<(&str, &str, &str, u64)>,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE, not the default DEFERRED: the delete's WHERE clause reads
        // the row it removes, so taking the write lock up front makes the two
        // one decision instead of a read a concurrent bind could sit between.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let removed = match expected {
            Some((forge, host, repo, number)) => tx.execute(
                "DELETE FROM session_requests WHERE session_id = ?1 AND forge = ?2 \
                 AND host = ?3 AND repo = ?4 AND number = ?5",
                params![
                    session_id,
                    forge,
                    host,
                    repo,
                    i64::try_from(number).unwrap_or(i64::MAX)
                ],
            )?,
            None => tx.execute(
                "DELETE FROM session_requests WHERE session_id = ?1",
                params![session_id],
            )?,
        };
        if removed == 0 {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM autofix_events WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Auto-fix state of session `session_id`'s binding; `None` when the
    /// session is not bound (SESSIONMENU FR-16, FR-22).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_autofix(&self, session_id: &str) -> Result<Option<AutofixState>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                "SELECT autofix, autofix_paused, head_sha, last_polled_at, last_trigger, \
                 automerge, forge_status FROM session_requests WHERE session_id = ?1",
                params![session_id],
                |r| {
                    Ok(AutofixState {
                        enabled: r.get::<_, i64>(0)? != 0,
                        paused: r.get::<_, i64>(1)? != 0,
                        head_sha: r.get(2)?,
                        last_polled_at: r.get(3)?,
                        last_trigger: r.get(4)?,
                        automerge: r.get::<_, i64>(5)? != 0,
                        forge_status: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Whether `session_id`'s binding is one the Auto-fix watcher polls -
    /// Auto-fix on, not paused, the request open and the session not archived:
    /// the same predicate [`Storage::autofix_watch_list`] applies to every
    /// binding, asked of one session.
    ///
    /// A consumer outside the watcher (the **Merge it** press's review hold,
    /// spec `prreview` FR-033) asks here, so a binding the watcher never polls
    /// never holds a verdict for a review that would never start.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn is_autofix_watched(&self, session_id: &str) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        let watched = conn
            .prepare_cached(
                "SELECT 1 FROM session_requests r \
                 JOIN sessions s ON s.id = r.session_id \
                 WHERE r.session_id = ?1 AND r.autofix = 1 AND r.autofix_paused = 0 \
                   AND r.state = 'open' AND s.archived_at IS NULL",
            )?
            .query_row(params![session_id], |_| Ok(()))
            .optional()?
            .is_some();
        Ok(watched)
    }

    /// Turns Auto-fix on or off for session `session_id`'s binding. Either
    /// way the paused state is cleared. Turning it on also restarts the
    /// attempt count (see [`Storage::autofix_attempts`]), so `on` resumes a
    /// paused watcher on the same commit; the items already acted on stay
    /// recorded and are not reported again.
    ///
    /// # Returns
    ///
    /// `false` when the session has no binding (nothing changed).
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{SessionRequest, Storage};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("s", "/tmp/project").unwrap();
    /// assert!(!storage.set_session_autofix("s", true).unwrap());
    /// storage
    ///     .set_session_request(&SessionRequest {
    ///         session_id: "s".into(),
    ///         forge: "github".into(),
    ///         host: "github.com".into(),
    ///         repo: "o/r".into(),
    ///         number: 7,
    ///         title: "Fix".into(),
    ///         web_url: "https://github.com/o/r/pull/7".into(),
    ///         head_branch: "fix".into(),
    ///         state: "open".into(),
    ///     })
    ///     .unwrap();
    /// assert!(storage.set_session_autofix("s", true).unwrap());
    /// assert!(storage.session_autofix("s").unwrap().unwrap().enabled);
    /// ```
    pub fn set_session_autofix(&self, session_id: &str, enabled: bool) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE session_requests SET autofix = ?2, autofix_default_off = 0, \
             autofix_paused = 0, \
             autofix_resumed_at = CASE WHEN ?2 = 1 THEN ?3 ELSE autofix_resumed_at END, \
             autofix_wakeups = CASE WHEN ?2 = 1 THEN 0 ELSE autofix_wakeups END \
             WHERE session_id = ?1",
            params![session_id, i64::from(enabled), Utc::now().to_rfc3339()],
        )?;
        Ok(changed > 0)
    }

    /// Turns Auto-merge on or off for session `session_id`'s binding
    /// (SESSIONMENU, Auto-merge).
    ///
    /// Auto-merge acts on the watcher's "ready to merge" verdict, which only
    /// a watched binding gets, so turning it on also turns Auto-fix on as
    /// `/autofix on` does (clearing a pause and restarting the attempt
    /// count). Turning it off leaves Auto-fix as it is.
    ///
    /// # Returns
    ///
    /// `false` when the session has no binding (nothing changed).
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_session_automerge(&self, session_id: &str, on: bool) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = if on {
            conn.execute(
                "UPDATE session_requests SET automerge = 1, autofix = 1, \
                 autofix_default_off = 0, autofix_paused = 0, \
                 autofix_resumed_at = CASE WHEN autofix = 1 AND autofix_paused = 0 \
                     THEN autofix_resumed_at ELSE ?2 END, \
                 autofix_wakeups = CASE WHEN autofix = 1 AND autofix_paused = 0 \
                     THEN autofix_wakeups ELSE 0 END \
                 WHERE session_id = ?1",
                params![session_id, Utc::now().to_rfc3339()],
            )?
        } else {
            conn.execute(
                "UPDATE session_requests SET automerge = 0 WHERE session_id = ?1",
                params![session_id],
            )?
        };
        Ok(changed > 0)
    }

    /// Whether `binding`'s session is still bound to that same request (forge,
    /// host, repository and number) with Auto-fix on, not paused, and
    /// Auto-merge on: the check the watcher repeats immediately before it asks
    /// the forge to merge, so a `/autofix off`, a pause, a rebind or Auto-merge
    /// turned off while the poll ran wins over the merge.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn automerge_armed(&self, binding: &SessionRequest) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        binding_current(&conn, binding, " AND automerge = 1")
    }

    /// Pauses Auto-fix for `binding` once the attempt cap is reached, only if
    /// the session is still bound to that request with Auto-fix on and not
    /// paused and the count of `kind` wake-ups at `head_sha` since Auto-fix was
    /// last turned on is still at least `cap` - both re-checked in one
    /// transaction (audit AF-02). It used to pause by session id after an
    /// unguarded read, so a rebind during the poll paused the new binding, an
    /// `/autofix off` mid-poll still got a pause, two processes both paused and
    /// both announced it, and an `/autofix on` from another process (which
    /// restarts the count) was paused straight away with a stale count.
    ///
    /// It also pauses once the request's wake-ups of every kind and on every
    /// commit since Auto-fix was last turned on reach `total_cap`: the
    /// per-commit count restarts on each push, so it alone cannot stop an
    /// agent that pushes on every wake-up.
    ///
    /// # Returns
    ///
    /// The count this call paused at (the `kind` count when `cap` tripped,
    /// otherwise the request's total), or `None` when it did not pause (the
    /// binding changed, Auto-fix is off or already paused, or both counts are
    /// below their caps again).
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn pause_autofix_if_current(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        cap: u32,
        total_cap: u32,
    ) -> Result<Option<u32>> {
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE for the reason `record_autofix_wakeup` uses it: the check
        // and the write are one step, so a rebind, an `/autofix off` or a second
        // process's pause landing between them cannot be overwritten or doubled.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !binding_current(&tx, binding, "")? {
            return Ok(None);
        }
        let attempts = attempts_since_resume(&tx, &binding.session_id, head_sha, kind)?;
        let total = total_attempts_since_resume(&tx, &binding.session_id)?;
        if attempts < cap && total < total_cap {
            return Ok(None);
        }
        tx.execute(
            "UPDATE session_requests SET autofix_paused = 1 WHERE session_id = ?1",
            params![binding.session_id],
        )?;
        tx.commit()?;
        Ok(Some(if attempts >= cap { attempts } else { total }))
    }

    /// Pauses (or resumes) Auto-fix for session `session_id` without
    /// changing its on/off setting (FR-19).
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn set_autofix_paused(&self, session_id: &str, paused: bool) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE session_requests SET autofix_paused = ?2 WHERE session_id = ?1",
            params![session_id, i64::from(paused)],
        )?;
        Ok(())
    }

    /// Bindings the Auto-fix watcher polls: Auto-fix on, not paused, the
    /// request open when last seen, and the session not archived.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_watch_list(&self) -> Result<Vec<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT r.session_id, r.forge, r.host, r.repo, r.number, r.title, r.web_url, \
             r.head_branch, r.state FROM session_requests r \
             JOIN sessions s ON s.id = r.session_id \
             WHERE r.autofix = 1 AND r.autofix_paused = 0 AND r.state = 'open' \
               AND s.archived_at IS NULL \
             ORDER BY r.session_id",
        )?;
        let rows = stmt
            .query_map([], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Open GitHub bindings with Auto-fix off whose session is not archived:
    /// the watcher does not fix them, but an automatic review does not depend on
    /// Auto-fix (spec `prreview` FR-012).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn review_only_list(&self) -> Result<Vec<SessionRequest>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT r.session_id, r.forge, r.host, r.repo, r.number, r.title, r.web_url, \
             r.head_branch, r.state FROM session_requests r \
             JOIN sessions s ON s.id = r.session_id \
             WHERE r.autofix = 0 AND r.state = 'open' AND r.forge = 'github' \
               AND s.archived_at IS NULL \
             ORDER BY r.session_id",
        )?;
        let rows = stmt
            .query_map([], session_request_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Records that `binding`'s request, whose Auto-fix is off, is no longer
    /// open, so [`Storage::review_only_list`] stops listing it. Nothing is
    /// written when the session was rebound or Auto-fix was turned on meanwhile.
    ///
    /// # Arguments
    ///
    /// * `binding` - the binding as it was listed.
    /// * `state` - the state the forge reported.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn record_review_only_state(&self, binding: &SessionRequest, state: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE session_requests SET state = ?2 WHERE session_id = ?1 AND repo = ?3 \
             AND number = ?4 AND forge = ?5 AND host = ?6 AND autofix = 0",
            params![
                binding.session_id,
                state,
                binding.repo,
                i64::try_from(binding.number).unwrap_or(i64::MAX),
                binding.forge,
                binding.host
            ],
        )?;
        Ok(())
    }

    /// Every binding with its Auto-fix state and whether its session is
    /// archived, ordered by session id (`autofix_status` tool).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_bindings(&self) -> Result<Vec<AutofixBinding>> {
        if let Some(hook) = self.installed_autofix_bindings_read_hook() {
            hook();
        }
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT r.session_id, r.forge, r.host, r.repo, r.number, r.title, r.web_url, \
             r.head_branch, r.state, r.autofix, r.autofix_paused, r.head_sha, \
             r.last_polled_at, r.last_trigger, s.archived_at IS NOT NULL, \
             COALESCE(s.title, ''), COALESCE(s.project_id, ''), COALESCE(p.name, ''), \
             r.automerge, r.forge_status \
             FROM session_requests r LEFT JOIN sessions s ON s.id = r.session_id \
             LEFT JOIN projects p ON p.id = s.project_id \
             ORDER BY r.session_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AutofixBinding {
                    request: SessionRequest {
                        session_id: r.get(0)?,
                        forge: r.get(1)?,
                        host: r.get(2)?,
                        repo: r.get(3)?,
                        number: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                        title: r.get(5)?,
                        web_url: r.get(6)?,
                        head_branch: r.get(7)?,
                        state: r.get(8)?,
                    },
                    state: AutofixState {
                        enabled: r.get::<_, i64>(9)? != 0,
                        paused: r.get::<_, i64>(10)? != 0,
                        head_sha: r.get(11)?,
                        last_polled_at: r.get(12)?,
                        last_trigger: r.get(13)?,
                        automerge: r.get::<_, i64>(18)? != 0,
                        forge_status: r.get(19)?,
                    },
                    archived: r.get(14)?,
                    session_title: r.get(15)?,
                    project_id: r.get(16)?,
                    project_name: r.get(17)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Ids of all bound sessions, each with whether Auto-fix is paused
    /// waiting on the user (sidebar glyphs, FR-22).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn bound_sessions(&self) -> Result<HashMap<String, bool>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt =
            conn.prepare_cached("SELECT session_id, autofix_paused FROM session_requests")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(rows)
    }

    /// Records what the last Auto-fix poll read from the forge about
    /// `binding`'s request (`status`, JSON the agent writes and the Auto-fix
    /// panel reads). Written after [`Self::record_autofix_poll`] kept the poll,
    /// under the same guard, so a poll that raced a rebind cannot paint the
    /// new request with the old one's status.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn record_autofix_forge_status(
        &self,
        binding: &SessionRequest,
        status: &str,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE session_requests SET forge_status = ?2 WHERE session_id = ?1 \
             AND repo = ?3 AND number = ?4 AND forge = ?5 AND host = ?6 AND autofix = 1",
            params![
                binding.session_id,
                status,
                binding.repo,
                i64::try_from(binding.number).unwrap_or(i64::MAX),
                binding.forge,
                binding.host
            ],
        )?;
        Ok(())
    }

    /// Records one Auto-fix poll of `binding`'s request: its state, title
    /// and head commit as seen now. Nothing is written unless the session is
    /// still bound to that same request with Auto-fix on and not paused, so a
    /// poll that was running while the user rebound the session or turned
    /// Auto-fix off cannot overwrite the new state.
    ///
    /// # Returns
    ///
    /// `false` when the binding changed and the poll result was dropped.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn record_autofix_poll(
        &self,
        binding: &SessionRequest,
        state: &str,
        title: &str,
        head_sha: &str,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE session_requests SET state = ?2, title = ?3, head_sha = ?4, \
             last_polled_at = ?5 WHERE session_id = ?1 AND repo = ?6 AND number = ?7 \
             AND forge = ?8 AND host = ?9 AND autofix = 1 AND autofix_paused = 0",
            params![
                binding.session_id,
                state,
                title,
                head_sha,
                Utc::now().to_rfc3339(),
                binding.repo,
                i64::try_from(binding.number).unwrap_or(i64::MAX),
                binding.forge,
                binding.host
            ],
        )?;
        // The history row follows only a poll that was kept. A request that
        // leaves `open` drops its diff size, so the history refresh's
        // backfill (`request_history_missing_stats`) reads the final one.
        if changed > 0 {
            tx.execute(
                "UPDATE session_request_history SET state = ?2, title = ?3, \
                 additions = CASE WHEN state <> ?2 AND ?2 <> 'open' THEN NULL ELSE additions END, \
                 deletions = CASE WHEN state <> ?2 AND ?2 <> 'open' THEN NULL ELSE deletions END \
                 WHERE session_id = ?1 AND repo = ?4 AND number = ?5 AND host = ?6",
                params![
                    binding.session_id,
                    state,
                    title,
                    binding.repo,
                    i64::try_from(binding.number).unwrap_or(i64::MAX),
                    binding.host
                ],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// The `items` of `kind` not yet acted on for session `session_id`, in
    /// the order given (dedup, FR-17).
    ///
    /// What counts as "already acted on" is `scope`'s business, and this is
    /// the whole reason the scope exists: see [`DedupScope`].
    ///
    /// This is a preliminary read only. Two polls landing either side of a push
    /// can both see the same item as fresh here, so
    /// [`Storage::record_autofix_wakeup`] applies `scope` a second time, inside
    /// the recording write's immediate transaction; that write, not this read,
    /// is the gate that refuses the second poll.
    ///
    /// [`DedupScope::Ever`] ignores `head_sha` and so reads back every commit of
    /// the binding. That is safe because the rows describe one binding rather
    /// than one session: [`Storage::set_session_request`] drops them in the same
    /// transaction as the binding write when the request changes, and
    /// [`Storage::clear_session_request`] drops them when it is removed. A
    /// session rebound between two hosts therefore starts a clean history, and
    /// one host's note id cannot suppress the other's.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session Auto-fix wakes.
    /// * `head_sha` - the request's head commit at this poll; read only for
    ///   [`DedupScope::HeadCommit`].
    /// * `kind` - the trigger kind's stored spelling.
    /// * `items` - the item ids found by this poll.
    /// * `scope` - how far back to look for an item already acted on.
    ///
    /// # Returns
    ///
    /// The subset of `items` this poll may act on.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn new_autofix_items(
        &self,
        session_id: &str,
        head_sha: &str,
        kind: &str,
        items: &[String],
        scope: DedupScope,
    ) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        // One statement per scope rather than a nullable predicate: SQLite
        // would then never use the primary key's `head_sha` column, and
        // `(session_id, head_sha, kind, item_id)` is exactly the lookup a
        // per-commit poll makes on every tick.
        let mut stmt = match scope {
            DedupScope::HeadCommit => conn.prepare_cached(
                "SELECT 1 FROM autofix_events \
                 WHERE session_id = ?1 AND head_sha = ?2 AND kind = ?3 AND item_id = ?4",
            )?,
            DedupScope::Ever => conn.prepare_cached(
                "SELECT 1 FROM autofix_events \
                 WHERE session_id = ?1 AND kind = ?2 AND item_id = ?3",
            )?,
        };
        let mut fresh = Vec::new();
        for item in items {
            let known = match scope {
                DedupScope::HeadCommit => stmt.exists(params![session_id, head_sha, kind, item])?,
                DedupScope::Ever => stmt.exists(params![session_id, kind, item])?,
            };
            if !known {
                fresh.push(item.clone());
            }
        }
        Ok(fresh)
    }

    /// How many wake-ups of `kind` session `session_id` has had at
    /// `head_sha` since Auto-fix was last turned on (attempt cap, FR-19).
    /// Items recorded together count once.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_attempts(&self, session_id: &str, head_sha: &str, kind: &str) -> Result<u32> {
        let conn = lock_conn_read!(self)?;
        attempts_since_resume(&conn, session_id, head_sha, kind)
    }

    /// [`Storage::autofix_attempts`] for every kind at once: one query per
    /// request instead of one per kind, for the Auto-fix panel.
    ///
    /// # Returns
    ///
    /// The attempt count per kind; a kind with no wake-up is absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_attempts_by_kind(
        &self,
        session_id: &str,
        head_sha: &str,
    ) -> Result<HashMap<String, u32>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT e.kind, COUNT(DISTINCT e.fired_at) FROM autofix_events e \
             LEFT JOIN session_requests r ON r.session_id = e.session_id \
             WHERE e.session_id = ?1 AND e.head_sha = ?2 \
               AND e.fired_at > COALESCE(r.autofix_resumed_at, '') \
             GROUP BY e.kind",
        )?;
        let rows = stmt.query_map(params![session_id, head_sha], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.map(|row| {
            row.map(|(kind, count)| (kind, u32::try_from(count).unwrap_or(u32::MAX)))
                .map_err(Into::into)
        })
        .collect()
    }

    /// How many wake-ups session `session_id` has had since Auto-fix was last
    /// turned on, across every commit and trigger kind; items recorded
    /// together count once. Notices are not wake-ups for work and are not
    /// counted. Kept as a counter on the binding, so pruning old history does
    /// not lower it.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_total_attempts(&self, session_id: &str) -> Result<u32> {
        let conn = lock_conn_read!(self)?;
        total_attempts_since_resume(&conn, session_id)
    }

    /// The wake-ups Auto-fix recorded for `request`'s session, newest first,
    /// with the reason each one fired.
    ///
    /// One entry per wake-up: the items a single wake-up covered are written
    /// with the same `fired_at` and the same reason, so they are one wake-up
    /// rather than one per item. A row of [`NOTICE_KIND`] is the informational
    /// ready/merge notice, not a wake-up, and is left out.
    ///
    /// The history is read for a *request*, not for a session alone: the
    /// binding is compared inside the same statement, so a caller that read the
    /// bindings in an earlier query - the Auto-fix panel does - gets an empty
    /// list rather than the replacement request's wake-ups when the session was
    /// rebound to another request in between. Separating the two reads would
    /// leave that window open even though the rebind drops the old events.
    ///
    /// # Arguments
    ///
    /// * `request` - the bound request to read the wake-ups of.
    /// * `limit` - the most wake-ups to return.
    ///
    /// # Returns
    ///
    /// At most `limit` wake-ups, newest first; empty when none was recorded, or
    /// when the session is no longer bound to `request`.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn autofix_wakeups(
        &self,
        request: &SessionRequest,
        limit: usize,
    ) -> Result<Vec<AutofixWakeup>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT e.head_sha, e.kind, e.fired_at, MAX(e.reason) FROM autofix_events e \
             WHERE e.session_id = ?1 AND e.kind <> ?2 \
               AND EXISTS (SELECT 1 FROM session_requests r \
                           WHERE r.session_id = ?1 AND r.forge = ?3 AND r.host = ?4 \
                             AND r.repo = ?5 AND r.number = ?6) \
             GROUP BY e.head_sha, e.kind, e.fired_at \
             ORDER BY e.fired_at DESC LIMIT ?7",
        )?;
        let rows = stmt.query_map(
            params![
                request.session_id,
                NOTICE_KIND,
                request.forge,
                request.host,
                request.repo,
                i64::try_from(request.number).unwrap_or(i64::MAX),
                i64::try_from(limit).unwrap_or(i64::MAX)
            ],
            |r| {
                Ok(AutofixWakeup {
                    head_sha: r.get(0)?,
                    kind: r.get(1)?,
                    fired_at: r.get(2)?,
                    reason: r.get(3)?,
                })
            },
        )?;
        let mut wakeups = Vec::new();
        for row in rows {
            wakeups.push(row?);
        }
        Ok(wakeups)
    }

    /// Records one wake-up of `kind` at `head_sha` covering `items` for
    /// `binding`'s session, and remembers `summary` as its last trigger.
    /// Nothing is recorded unless the session is still bound to that same
    /// request with Auto-fix on and not paused (checked in the same
    /// transaction).
    ///
    /// This is where dedup is actually decided. [`Storage::new_autofix_items`]
    /// is only a preliminary read whose answer the caller uses to build the
    /// prompt; `scope` is applied again here, inside one immediate
    /// transaction, so two processes that both saw an item as fresh cannot
    /// both record it.
    ///
    /// # Returns
    ///
    /// The items this call newly recorded, which may be a strict subset of
    /// `items`. An empty result means another process recorded them first
    /// (spec SESSIONMENU R2) or the binding changed, so the caller must not
    /// wake the session.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing is recorded.
    pub fn record_autofix_wakeup(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        items: &[String],
        summary: &str,
        scope: DedupScope,
    ) -> Result<Vec<String>> {
        self.record_wakeup(binding, head_sha, kind, items, summary, scope, None)
    }

    /// [`Storage::record_autofix_wakeup`], but only while the request's
    /// wake-ups since Auto-fix was last turned on
    /// ([`Storage::autofix_total_attempts`]) are below `total_cap`, checked in
    /// the recording transaction.
    ///
    /// The watcher reads the total before it records; two processes that both
    /// read "one left" would otherwise both record and overshoot the cap. The
    /// loser records nothing and the next poll pauses the binding.
    ///
    /// # Returns
    ///
    /// The items this call newly recorded; empty when the cap is reached, as
    /// well as in every case [`Storage::record_autofix_wakeup`] records nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing is recorded.
    #[allow(clippy::too_many_arguments)] // reason: the record's fields plus its cap
    pub fn record_autofix_wakeup_within_budget(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        items: &[String],
        summary: &str,
        scope: DedupScope,
        total_cap: u32,
    ) -> Result<Vec<String>> {
        self.record_wakeup(
            binding,
            head_sha,
            kind,
            items,
            summary,
            scope,
            Some(total_cap),
        )
    }

    /// The body of [`Storage::record_autofix_wakeup`] and
    /// [`Storage::record_autofix_wakeup_within_budget`].
    #[allow(clippy::too_many_arguments)] // reason: shared body of the two records
    fn record_wakeup(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        items: &[String],
        summary: &str,
        scope: DedupScope,
        total_cap: Option<u32>,
    ) -> Result<Vec<String>> {
        let session_id = binding.session_id.as_str();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE, not the default DEFERRED: with a deferred transaction
        // each process would take its read snapshot before the other's
        // insert, so two polls landing either side of a push both see the
        // comment as unrecorded and both insert it under their own head
        // SHA - one comment, two wake-ups. `Ever` needs the read and the
        // insert to be a single step.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = binding_current(&tx, binding, "")?;
        if !current {
            return Ok(Vec::new());
        }
        if let Some(cap) = total_cap
            && total_attempts_since_resume(&tx, session_id)? >= cap
        {
            return Ok(Vec::new());
        }
        let fired_at = Utc::now().to_rfc3339();
        // Stored on the row so the age prune can tell an identity that lives for
        // the binding from one that only covers a commit (see
        // `Storage::prune_autofix_history`).
        let binding_scoped = i64::from(matches!(scope, DedupScope::Ever));
        let mut recorded = Vec::new();
        for item in items {
            let inserted = match scope {
                DedupScope::HeadCommit => tx.execute(
                    "INSERT OR IGNORE INTO autofix_events \
                     (session_id, head_sha, kind, item_id, fired_at, binding_scoped, reason) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        session_id,
                        head_sha,
                        kind,
                        item,
                        fired_at,
                        binding_scoped,
                        summary
                    ],
                )?,
                // The `NOT EXISTS` is what makes `Ever` atomic: it sees this
                // transaction's own inserts, so neither a second item in
                // `items` nor a second process can record the same id twice.
                DedupScope::Ever => tx.execute(
                    "INSERT INTO autofix_events \
                     (session_id, head_sha, kind, item_id, fired_at, binding_scoped, reason) \
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE NOT EXISTS ( \
                         SELECT 1 FROM autofix_events \
                         WHERE session_id = ?1 AND kind = ?3 AND item_id = ?4)",
                    params![
                        session_id,
                        head_sha,
                        kind,
                        item,
                        fired_at,
                        binding_scoped,
                        summary
                    ],
                )?,
            };
            if inserted > 0 {
                recorded.push(item.clone());
            }
        }
        // A wake-up that recorded nothing never happened, so it has no
        // "last trigger" to remember.
        if !recorded.is_empty() {
            tx.execute(
                "UPDATE session_requests SET last_trigger = ?2, \
                 autofix_wakeups = autofix_wakeups + 1 WHERE session_id = ?1",
                params![session_id, summary],
            )?;
        }
        tx.commit()?;
        Ok(recorded)
    }

    /// Records the informational "nothing is outstanding" notice (`kind`,
    /// `item`) for `binding`'s session at `head_sha`, and remembers `summary`
    /// as the binding's last trigger.
    ///
    /// This is the ready notice's write path, and it is a separate entry point
    /// from [`Storage::record_autofix_wakeup`] because of one condition that
    /// cannot be read outside the write: the notice must not be recorded for a
    /// commit the session was woken about. Reading that with
    /// [`Storage::autofix_attempts`] and then calling the wake-up write leaves a
    /// window in which another process records a CI, conflict or review wake-up
    /// for the same commit, and the notice then tells the user to land a commit
    /// the agent is in the middle of changing. So the absence of any other
    /// wake-up for `head_sha` since Auto-fix was last turned on is checked
    /// inside the same immediate transaction as the insert.
    ///
    /// # Arguments
    ///
    /// * `binding` - the polled binding.
    /// * `head_sha` - the request's head commit at this poll.
    /// * `kind` - the notice's stored kind.
    /// * `item` - the notice's item id, which is what dedups it.
    /// * `summary` - its summary, kept as the binding's last trigger.
    ///
    /// # Returns
    ///
    /// Whether the notice was recorded. `false` means another process recorded
    /// it first, the session was woken about this commit, or the binding changed
    /// (or was paused), so the caller must not publish it.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing is recorded.
    pub fn record_autofix_ready_notice(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        item: &str,
        summary: &str,
    ) -> Result<bool> {
        let session_id = binding.session_id.as_str();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE for the reason `record_autofix_wakeup` uses it: the reads
        // that decide this write must not be stale by the time it lands.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = binding_current(&tx, binding, "")?;
        if !current {
            return Ok(false);
        }
        // Anything else the session was woken about at this commit means it is
        // being worked on. The window is the one `autofix_attempts` counts, so
        // `/autofix on` still clears the history it always cleared; the notice's
        // own kind is excluded, because a repeat of the notice is the dedup
        // below rather than a wake-up.
        let woken = woken_at_commit(&tx, session_id, head_sha, kind)?;
        if woken {
            return Ok(false);
        }
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO autofix_events \
             (session_id, head_sha, kind, item_id, fired_at, reason) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                session_id,
                head_sha,
                kind,
                item,
                Utc::now().to_rfc3339(),
                summary
            ],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE session_requests SET last_trigger = ?2 WHERE session_id = ?1",
            params![session_id, summary],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Records a one-per-commit lifecycle notice (`kind`, `item`) for
    /// `binding`'s session at `head_sha`, and remembers `summary` as the
    /// binding's last trigger.
    ///
    /// This is [`Storage::record_autofix_ready_notice`] without its "the
    /// session was woken about this commit" refusal, and the difference is
    /// the point: that refusal keeps the poll from telling the user to land a
    /// commit the agent is in the middle of changing, which says nothing about
    /// a request that has *merged*. A session woken about a red commit that the
    /// user then merged by hand must still be told the request is closed,
    /// because that is when Auto-fix stops watching it.
    ///
    /// The insert is what makes the notice idempotent: two processes polling one
    /// database both see the merged state, and only the one whose row is
    /// inserted announces it.
    ///
    /// # Arguments
    ///
    /// * `binding` - the polled binding.
    /// * `head_sha` - the request's head commit at this poll.
    /// * `kind` - the notice's stored kind.
    /// * `item` - the notice's item id, which is what dedups it.
    /// * `summary` - its summary, kept as the binding's last trigger.
    ///
    /// # Returns
    ///
    /// Whether the notice was recorded. `false` means another process recorded
    /// it first or the binding changed (or was paused), so the caller must not
    /// publish it.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing is recorded.
    pub fn record_autofix_lifecycle_notice(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        item: &str,
        summary: &str,
    ) -> Result<bool> {
        let session_id = binding.session_id.as_str();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE: the binding read and the insert must not be separated by
        // another process's rebind.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: bool = tx
            .prepare_cached(
                "SELECT 1 FROM session_requests WHERE session_id = ?1 AND repo = ?2 \
                 AND number = ?3 AND forge = ?4 AND host = ?5 AND autofix = 1 \
                 AND autofix_paused = 0",
            )?
            .exists(params![
                session_id,
                binding.repo,
                i64::try_from(binding.number).unwrap_or(i64::MAX),
                binding.forge,
                binding.host
            ])?;
        if !current {
            return Ok(false);
        }
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO autofix_events \
             (session_id, head_sha, kind, item_id, fired_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, head_sha, kind, item, Utc::now().to_rfc3339()],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE session_requests SET last_trigger = ?2 WHERE session_id = ?1",
            params![session_id, summary],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Claims this poll's one Auto-merge attempt at `head_sha` and returns the
    /// claim, or `None` when it may not merge.
    ///
    /// This is [`Storage::record_autofix_ready_notice`] with a token recorded
    /// on the row, so a cancel can withdraw *this* claim and no one else's.
    /// `None` means what that call's `false` means - another process recorded
    /// the claim first, the session was woken about this commit, or the binding
    /// changed (or was paused) - plus the forge not being asked yet.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing is recorded.
    pub fn claim_autofix_merge(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        item: &str,
        summary: &str,
    ) -> Result<Option<AutofixClaim>> {
        let session_id = binding.session_id.as_str();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE for the reason `record_autofix_ready_notice` uses it: the
        // reads that decide this write must not be stale when it lands, or two
        // processes both claim the commit.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = binding_current(&tx, binding, "")?;
        if !current {
            return Ok(None);
        }
        let woken = woken_at_commit(&tx, session_id, head_sha, kind)?;
        if woken {
            return Ok(None);
        }
        let token = uuid::Uuid::new_v4().to_string();
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO autofix_events \
             (session_id, head_sha, kind, item_id, fired_at, claim_token, reason) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session_id,
                head_sha,
                kind,
                item,
                Utc::now().to_rfc3339(),
                token,
                summary
            ],
        )?;
        if inserted == 0 {
            return Ok(None);
        }
        tx.execute(
            "UPDATE session_requests SET last_trigger = ?2 WHERE session_id = ?1",
            params![session_id, summary],
        )?;
        tx.commit()?;
        Ok(Some(AutofixClaim {
            session_id: session_id.to_string(),
            head_sha: head_sha.to_string(),
            kind: kind.to_string(),
            item: item.to_string(),
            token,
        }))
    }

    /// Withdraws the Auto-merge claim for `head_sha` if the merge never
    /// happened, so the commit can be merged once the session is armed again.
    ///
    /// [`Storage::claim_autofix_merge`] claims one merge attempt per head
    /// commit under the `merge` item. A claim is only correct to keep when the
    /// forge was actually asked: a merge cancelled before the call (Auto-merge
    /// or Auto-fix turned off, a pause, a rebind, while the poll ran) leaves the
    /// commit unmerged but claimed, and no later poll could ever merge it.
    /// Releasing the claim is therefore the other half of the cancel path.
    ///
    /// The removal is scoped to the `claim_token` the withdrawing poll got from
    /// [`Storage::claim_autofix_merge`], not to the item id alone. A rebind
    /// clears the old history, so by the time a cancelled poll handles its
    /// cancel another watcher can have claimed the newly bound request at the
    /// same head SHA; deleting by `(session, sha, kind, item)` would then remove
    /// *that* claim and let a third poll claim it again while the second merge
    /// is still in flight, which is exactly what the cross-process
    /// one-attempt-per-commit guarantee exists to prevent. A token that no
    /// longer matches removes nothing.
    ///
    /// Only the claim is removed: the ready notice's own row (`ready` item) is
    /// a separate id and stays, so a re-armed merge does not re-publish it.
    ///
    /// # Returns
    ///
    /// Whether this poll's claim was removed. `false` means it had already been
    /// replaced (by a rebind) or removed, so there is nothing to undo.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn release_autofix_claim(&self, claim: &AutofixClaim) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let removed = conn.execute(
            "DELETE FROM autofix_events \
             WHERE session_id = ?1 AND head_sha = ?2 AND kind = ?3 AND item_id = ?4 \
               AND claim_token = ?5",
            params![
                claim.session_id,
                claim.head_sha,
                claim.kind,
                claim.item,
                claim.token
            ],
        )?;
        Ok(removed > 0)
    }

    /// Marks a claim as done with: the forge merged the request or took it
    /// into its merge queue, so the claim is now a record, not a lease.
    ///
    /// [`Storage::reclaim_stale_autofix_claim`] only withdraws rows that still
    /// carry a `claim_token`, so clearing it keeps the sweep from treating a
    /// queued request's claim - which nobody renews once the poll returns - as
    /// a crash survivor and asking the forge again while the queue still holds
    /// the request.
    ///
    /// # Returns
    ///
    /// Whether the claim was still this poll's.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn settle_autofix_claim(&self, claim: &AutofixClaim) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let settled = conn.execute(
            "UPDATE autofix_events SET claim_token = NULL \
             WHERE session_id = ?1 AND head_sha = ?2 AND kind = ?3 AND item_id = ?4 \
               AND claim_token = ?5",
            params![
                claim.session_id,
                claim.head_sha,
                claim.kind,
                claim.item,
                claim.token
            ],
        )?;
        Ok(settled > 0)
    }

    /// Puts a live claim's age back to now, so the stale-claim sweep cannot
    /// mistake an in-flight merge for a crashed one.
    ///
    /// [`Storage::claim_autofix_merge`] records when the claim was taken and
    /// [`Storage::reclaim_stale_autofix_claim`] treats a claim older than its
    /// window as a crash survivor. A merge can outlast that window - the forge
    /// is asked over several calls, each with its own timeout - so the claiming
    /// poll renews its own claim while it waits (see
    /// `codemason_agent::autofix`, `ClaimLease`). A process that died stops
    /// renewing, and its claim ages out exactly as before.
    ///
    /// # Returns
    ///
    /// Whether the claim is still this poll's. `false` means its row is gone -
    /// a rebind cleared the history, the sweep withdrew it, or another poll's
    /// withdrawal took it - so there is nothing left to keep alive.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn renew_autofix_claim(&self, claim: &AutofixClaim) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let renewed = conn.execute(
            "UPDATE autofix_events SET fired_at = ?6 \
             WHERE session_id = ?1 AND head_sha = ?2 AND kind = ?3 AND item_id = ?4 \
               AND claim_token = ?5",
            params![
                claim.session_id,
                claim.head_sha,
                claim.kind,
                claim.item,
                claim.token,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(renewed > 0)
    }

    /// Withdraws a merge claim left standing by a process that died between
    /// [`Storage::claim_autofix_merge`] and its own withdrawal.
    ///
    /// A claim is withdrawn explicitly when the merge is cancelled or the
    /// forge refused it, but a process killed mid-merge never gets to do
    /// either. Without this sweep its claim is permanent, and the head commit
    /// can never be merged again: the next poll finds the claim, reports
    /// nothing, and the request reads "ready to merge" for ever.
    ///
    /// A claim is stale when it is older than `older_than`, it is the `item`
    /// row of `kind` for `binding`, and nothing was recorded at that commit
    /// after it: a newer row means this poll is looking at a commit that has
    /// already been acted on, so the claim is not a crash survivor but a
    /// record of a merge that did happen (or of a wake-up that superseded it).
    /// Only a claim at `head_sha` qualifies - a claim at an older commit is
    /// history and is left alone.
    ///
    /// `kind` and `item` are named by the caller rather than fixed here: the
    /// autofix vocabulary belongs to `codemason_agent::autofix`, and this
    /// crate only knows the shape of an event row.
    ///
    /// `older_than` is a *renewal* window, not a ceiling on how long a merge
    /// takes: the claiming poll calls [`Storage::renew_autofix_claim`] while it
    /// waits, so a live claim is never as old as this window however long the
    /// forge takes, and only a process that stopped renewing ages out. Passing
    /// the poll interval is therefore correct, and passing something shorter
    /// than the renewal interval is not.
    ///
    /// # Returns
    ///
    /// Whether a claim was withdrawn. `false` means there was nothing stale,
    /// so the caller's own [`Storage::claim_autofix_merge`] has already had
    /// its say.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn reclaim_stale_autofix_claim(
        &self,
        binding: &SessionRequest,
        head_sha: &str,
        kind: &str,
        item: &str,
        older_than: chrono::Duration,
    ) -> Result<bool> {
        let session_id = binding.session_id.as_str();
        let cutoff = (Utc::now() - older_than).to_rfc3339();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE so the "nothing newer at this commit" read cannot go stale
        // between it and the delete.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: bool = tx
            .prepare_cached(
                "SELECT 1 FROM session_requests WHERE session_id = ?1 AND repo = ?2 \
                 AND number = ?3 AND forge = ?4 AND host = ?5 AND autofix = 1 \
                 AND autofix_paused = 0",
            )?
            .exists(params![
                session_id,
                binding.repo,
                i64::try_from(binding.number).unwrap_or(i64::MAX),
                binding.forge,
                binding.host
            ])?;
        if !current {
            return Ok(false);
        }
        let removed = tx.execute(
            "DELETE FROM autofix_events \
             WHERE session_id = ?1 AND head_sha = ?2 AND kind = ?3 AND item_id = ?4 \
               AND claim_token IS NOT NULL AND fired_at < ?5 \
               AND NOT EXISTS ( \
                   SELECT 1 FROM autofix_events e \
                   WHERE e.session_id = autofix_events.session_id \
                     AND e.head_sha = autofix_events.head_sha \
                     AND e.fired_at > autofix_events.fired_at)",
            params![session_id, head_sha, kind, item, cutoff],
        )?;
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Claims a review of a pull request by recording a `running` row, or
    /// returns `None` when it may not be claimed (spec `prreview` FR-012, FR-017,
    /// FR-027).
    ///
    /// With [`PrReviewClaimMode::Automatic`] the insert happens only when the
    /// pull request has no row of any state: a posted review, a failed automatic
    /// review and a running one all turn the automatic review away, so it never
    /// runs twice. The `WHERE NOT EXISTS` and the partial unique index on running
    /// rows make that hold even across processes.
    ///
    /// With [`PrReviewClaimMode::OnDemand`] a `running` row that is abandoned -
    /// its owner process is gone, or it is older than
    /// [`PR_REVIEW_ABANDONED_AFTER_MINS`] - is first marked `failed`, in the same
    /// immediate transaction as the insert, so `/review` can take over a review
    /// whose process died while a live running review still refuses it (FR-017).
    ///
    /// The claim records the process that made it ([`current_process_owner`]),
    /// which is what lets a later claim tell a row left behind by a process that
    /// ended (a crash or a kill) from one a live process is still running.
    ///
    /// # Returns
    ///
    /// The running row this claim created, or `None` when another review of the
    /// pull request is running (or, for an automatic claim, when the pull request
    /// already has a row).
    ///
    /// # Errors
    ///
    /// Returns an error if the transaction fails.
    pub fn claim_pr_review(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        head_sha: &str,
        model: &str,
        mode: PrReviewClaimMode,
    ) -> Result<Option<PrReview>> {
        let number_key = i64::try_from(number).unwrap_or(i64::MAX);
        let (host_key, repo_key) = pr_review_key(host, repo);
        let now = Utc::now();
        let started_at = now.to_rfc3339();
        let owner = current_process_owner();
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE for the reason `claim_autofix_merge` uses it: the check and
        // the insert are one step, so two processes claiming the same pull
        // request cannot both pass it. The partial unique index on running rows
        // decides a race that slips past it anyway.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let inserted = match mode {
            PrReviewClaimMode::Automatic => tx.execute(
                "INSERT OR IGNORE INTO pr_reviews \
                 (host, repo, number, head_sha, state, model, started_at, owner) \
                 SELECT ?1, ?2, ?3, ?4, 'running', ?5, ?6, ?7 \
                 WHERE NOT EXISTS (SELECT 1 FROM pr_reviews \
                                   WHERE host = ?1 AND repo = ?2 AND number = ?3)",
                params![
                    host_key, repo_key, number_key, head_sha, model, started_at, owner
                ],
            )?,
            PrReviewClaimMode::OnDemand => {
                // FR-017: only an abandoned running row is taken over. A row
                // whose owner process is gone is abandoned at once; one whose
                // owner cannot be checked is judged by the window alone.
                let running = tx
                    .prepare_cached(
                        "SELECT host, repo, number, head_sha, state, model, review_id, \
                         findings, body_findings, detail, started_at, finished_at, owner \
                         FROM pr_reviews WHERE host = ?1 AND repo = ?2 AND number = ?3 \
                           AND state = 'running'",
                    )?
                    .query_row(params![host_key, repo_key, number_key], pr_review_from_row)
                    .optional()?;
                if let Some(review) = running
                    && review_is_abandoned(&review, now)
                {
                    let detail = if owner_is_alive(&review.owner) == Some(false) {
                        PR_REVIEW_ABANDONED_OWNER_DETAIL
                    } else {
                        PR_REVIEW_ABANDONED_DETAIL
                    };
                    tx.execute(
                        "UPDATE pr_reviews SET state = 'failed', finished_at = ?4, \
                         detail = CASE WHEN detail = '' THEN ?5 ELSE detail END \
                         WHERE host = ?1 AND repo = ?2 AND number = ?3 \
                           AND state = 'running' AND started_at = ?6",
                        params![
                            host_key,
                            repo_key,
                            number_key,
                            started_at,
                            detail,
                            review.started_at
                        ],
                    )?;
                }
                tx.execute(
                    "INSERT OR IGNORE INTO pr_reviews \
                     (host, repo, number, head_sha, state, model, started_at, owner) \
                     VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6, ?7)",
                    params![
                        host_key, repo_key, number_key, head_sha, model, started_at, owner
                    ],
                )?
            }
        };
        tx.commit()?;
        if inserted == 0 {
            return Ok(None);
        }
        Ok(Some(PrReview {
            host: host_key,
            repo: repo_key,
            number,
            head_sha: head_sha.to_string(),
            state: PrReviewState::Running,
            model: model.to_string(),
            review_id: None,
            findings: 0,
            body_findings: 0,
            detail: String::new(),
            started_at,
            finished_at: None,
            owner: owner.to_string(),
        }))
    }

    /// Rewrites the owner recorded on one `pr_reviews` row, for tests that need
    /// a running claim from a process that is no longer alive (spec `prreview`
    /// FR-017).
    ///
    /// The row is identified by `started_at`, the last component of its primary
    /// key, so the test must pass the `started_at` of the claim it rewrites.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    #[doc(hidden)]
    pub fn set_pr_review_owner_for_test(
        &self,
        host: &str,
        repo: &str,
        number: u64,
        started_at: &str,
        owner: &str,
    ) -> Result<()> {
        let (host_key, repo_key) = pr_review_key(host, repo);
        let conn = lock_conn!(self)?;
        conn.execute(
            "UPDATE pr_reviews SET owner = ?1 \
             WHERE host = ?2 AND repo = ?3 AND number = ?4 AND started_at = ?5",
            params![
                owner,
                host_key,
                repo_key,
                i64::try_from(number).unwrap_or(i64::MAX),
                started_at
            ],
        )?;
        Ok(())
    }

    /// Records that the claimed review `claim` has started running: moves its
    /// `started_at` to now (spec `prreview` FR-017, NFR-002).
    ///
    /// A review is claimed before it takes the one-permit semaphore, so a second
    /// review of the same pull request is refused while the first waits its turn
    /// (FR-017). Its abandonment window must run from the moment it can work,
    /// not from the moment it queued behind another review, or a review that
    /// waited longer than [`PR_REVIEW_ABANDONED_AFTER_MINS`] would be taken for
    /// one whose process died while it is running.
    ///
    /// # Returns
    ///
    /// Whether the row was still running and was updated; `false` leaves
    /// `claim` untouched.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn start_pr_review(&self, claim: &mut PrReview) -> Result<bool> {
        let started_at = Utc::now().to_rfc3339();
        let (host_key, repo_key) = pr_review_key(&claim.host, &claim.repo);
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE pr_reviews SET started_at = ?5 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 AND started_at = ?4 \
               AND state = 'running'",
            params![
                host_key,
                repo_key,
                i64::try_from(claim.number).unwrap_or(i64::MAX),
                claim.started_at,
                started_at,
            ],
        )?;
        if changed > 0 {
            claim.started_at = started_at;
        }
        Ok(changed > 0)
    }

    /// Finishes the running review row `claim` with `finish`, or reports `false`
    /// when that row was no longer running (spec `prreview` FR-003, FR-024,
    /// FR-027).
    ///
    /// `state`, `review_id` and the finding counts are written by one `UPDATE`
    /// (FR-033): nothing can observe a review that has stopped running before its
    /// findings are recorded. Only a row still in state `running` is updated, so
    /// a finish that arrives after `/review` marked the row abandoned cannot
    /// rewrite the newer record.
    ///
    /// # Returns
    ///
    /// Whether the row was updated. `false` means it had already been finished or
    /// marked abandoned.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn finish_pr_review(&self, claim: &PrReview, finish: PrReviewFinish) -> Result<bool> {
        let (state, review_id, findings, body_findings, detail) = match finish {
            PrReviewFinish::Posted {
                review_id,
                findings,
                body_findings,
                detail,
            } => (
                PrReviewState::Posted,
                Some(i64::try_from(review_id).unwrap_or(i64::MAX)),
                i64::from(findings),
                i64::from(body_findings),
                detail,
            ),
            PrReviewFinish::Failed { detail } => (PrReviewState::Failed, None, 0i64, 0i64, detail),
        };
        let conn = lock_conn!(self)?;
        let (host_key, repo_key) = pr_review_key(&claim.host, &claim.repo);
        let changed = conn.execute(
            "UPDATE pr_reviews SET state = ?5, review_id = ?6, findings = ?7, \
             body_findings = ?8, detail = ?9, finished_at = ?10 \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 AND started_at = ?4 \
               AND state = 'running'",
            params![
                host_key,
                repo_key,
                i64::try_from(claim.number).unwrap_or(i64::MAX),
                claim.started_at,
                state.as_str(),
                review_id,
                findings,
                body_findings,
                detail,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(changed > 0)
    }

    /// The latest recorded review of a pull request, in any state, or `None` when
    /// it has never been reviewed (spec `prreview` FR-011, FR-012, FR-027).
    ///
    /// Ordered by `started_at`, the last component of the row's primary key, so
    /// the latest review - running, posted or failed - is the one returned.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn last_pr_review(&self, host: &str, repo: &str, number: u64) -> Result<Option<PrReview>> {
        let conn = lock_conn_read!(self)?;
        let (host_key, repo_key) = pr_review_key(host, repo);
        let row = conn
            .prepare_cached(
                "SELECT host, repo, number, head_sha, state, model, review_id, findings, \
                 body_findings, detail, started_at, finished_at, owner \
                 FROM pr_reviews WHERE host = ?1 AND repo = ?2 AND number = ?3 \
                 ORDER BY started_at DESC LIMIT 1",
            )?
            .query_row(
                params![
                    host_key,
                    repo_key,
                    i64::try_from(number).unwrap_or(i64::MAX)
                ],
                pr_review_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Every review row still in state `running`, oldest first.
    ///
    /// The review engine removes its worktree when a review ends (FR-034), so a
    /// `running` row that is younger than [`PR_REVIEW_ABANDONED_AFTER_MINS`] is
    /// the record of a review that may still be holding its review worktree -
    /// in this process or another one. The Cleanup dialog asks here so it keeps
    /// a live review's worktree while listing a leftover one (FR-013, FR-034).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn running_pr_reviews(&self) -> Result<Vec<PrReview>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT host, repo, number, head_sha, state, model, review_id, findings, \
             body_findings, detail, started_at, finished_at, owner \
             FROM pr_reviews WHERE state = 'running' ORDER BY started_at",
        )?;
        let reviews = stmt
            .query_map([], pr_review_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(reviews)
    }

    /// The forge ids of the reviews recorded as posted on a pull request, oldest
    /// first (spec `prreview` FR-029).
    ///
    /// Every posted review of the pull request is returned, so the findings of an
    /// earlier review still count after a later one. A running or failed row has
    /// no id and is left out: only a posted review has comments on the forge to
    /// match.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn recorded_review_ids(&self, host: &str, repo: &str, number: u64) -> Result<Vec<u64>> {
        let conn = lock_conn_read!(self)?;
        let (host_key, repo_key) = pr_review_key(host, repo);
        let mut stmt = conn.prepare_cached(
            "SELECT review_id FROM pr_reviews \
             WHERE host = ?1 AND repo = ?2 AND number = ?3 \
               AND state = 'posted' AND review_id IS NOT NULL \
             ORDER BY started_at",
        )?;
        let ids = stmt
            .query_map(
                params![
                    host_key,
                    repo_key,
                    i64::try_from(number).unwrap_or(i64::MAX)
                ],
                |r| r.get::<_, i64>(0),
            )?
            .map(|r| r.map(|id| u64::try_from(id).unwrap_or(0)))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }

    /// The recorded reviews posted on a pull request, oldest first (spec
    /// `prreview` FR-029).
    ///
    /// Every posted review of the pull request is returned, carrying its forge
    /// `review_id` and its `body_findings` count: what Auto-fix needs to
    /// recognise a recorded review's comments and review body as a review
    /// item. A running or failed row has no review on the forge and is left
    /// out.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn posted_pr_reviews(&self, host: &str, repo: &str, number: u64) -> Result<Vec<PrReview>> {
        let conn = lock_conn_read!(self)?;
        let (host_key, repo_key) = pr_review_key(host, repo);
        let mut stmt = conn.prepare_cached(
            "SELECT host, repo, number, head_sha, state, model, review_id, findings, \
             body_findings, detail, started_at, finished_at, owner \
             FROM pr_reviews WHERE host = ?1 AND repo = ?2 AND number = ?3 \
               AND state = 'posted' AND review_id IS NOT NULL \
             ORDER BY started_at",
        )?;
        let reviews = stmt
            .query_map(
                params![
                    host_key,
                    repo_key,
                    i64::try_from(number).unwrap_or(i64::MAX)
                ],
                pr_review_from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(reviews)
    }

    /// The top-level session of `session_id`: follows `parent_id` up from a
    /// sub-agent, teammate or skill session. Returns `session_id` itself
    /// when it has no parent or is not stored.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn root_session_id(&self, session_id: &str) -> Result<String> {
        let conn = lock_conn_read!(self)?;
        let root: Option<String> = conn
            .query_row(
                "WITH RECURSIVE up(id, parent_id, depth) AS ( \
                     SELECT id, parent_id, 0 FROM sessions WHERE id = ?1 \
                     UNION SELECT s.id, s.parent_id, u.depth + 1 FROM sessions s \
                     JOIN up u ON s.id = u.parent_id WHERE u.depth < 64) \
                 SELECT id FROM up ORDER BY depth DESC LIMIT 1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(root.unwrap_or_else(|| session_id.to_string()))
    }

    /// Creates a sidebar section (SESSIONMENU FR-11).
    ///
    /// # Returns
    ///
    /// The new section.
    ///
    /// # Errors
    ///
    /// Returns an error when the name is empty or already used (ignoring
    /// case), or the insert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// let section = storage.create_section("Reviews").unwrap();
    /// assert_eq!(storage.list_sections().unwrap(), [section]);
    /// assert!(storage.create_section("reviews").is_err());
    /// ```
    pub fn create_section(&self, name: &str) -> Result<SidebarSection> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("a section needs a name");
        }
        let conn = lock_conn!(self)?;
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sidebar_sections WHERE name = ?1)",
            params![name],
            |r| r.get(0),
        )?;
        if exists {
            anyhow::bail!("a section named `{name}` already exists");
        }
        let section = SidebarSection {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
        };
        conn.execute(
            "INSERT INTO sidebar_sections (id, name, created_at) VALUES (?1, ?2, ?3)",
            params![section.id, section.name, Utc::now().to_rfc3339()],
        )?;
        Ok(section)
    }

    /// Renames a sidebar section.
    ///
    /// # Errors
    ///
    /// Returns an error when the name is empty, used by another section, or
    /// the section does not exist.
    pub fn rename_section(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("a section needs a name");
        }
        let conn = lock_conn!(self)?;
        let taken: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sidebar_sections WHERE name = ?1 AND id <> ?2)",
            params![name, id],
            |r| r.get(0),
        )?;
        if taken {
            anyhow::bail!("a section named `{name}` already exists");
        }
        let changed = conn.execute(
            "UPDATE sidebar_sections SET name = ?1 WHERE id = ?2",
            params![name, id],
        )?;
        if changed == 0 {
            anyhow::bail!("section not found: {id}");
        }
        Ok(())
    }

    /// Deletes a sidebar section; its sessions go back to their projects.
    ///
    /// # Errors
    ///
    /// Returns an error if a write fails; then nothing changes.
    pub fn delete_section(&self, id: &str) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET section_id = NULL WHERE section_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM sidebar_sections WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    /// Every sidebar section, ordered by name (ignoring case).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_sections(&self) -> Result<Vec<SidebarSection>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, name FROM sidebar_sections ORDER BY name COLLATE NOCASE, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SidebarSection {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Moves a session into a sidebar section, or back to its project with
    /// `None`. Does not touch `updated_at`.
    ///
    /// # Errors
    ///
    /// Returns an error when the section does not exist or the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("s", "/tmp/project").unwrap();
    /// let section = storage.create_section("Reviews").unwrap();
    /// storage.set_session_section("s", Some(&section.id)).unwrap();
    /// assert_eq!(storage.session_sections().unwrap()["s"], section.id);
    /// ```
    pub fn set_session_section(&self, session_id: &str, section_id: Option<&str>) -> Result<()> {
        let conn = lock_conn!(self)?;
        if let Some(section) = section_id {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sidebar_sections WHERE id = ?1)",
                params![section],
                |r| r.get(0),
            )?;
            if !exists {
                anyhow::bail!("section not found: {section}");
            }
        }
        conn.execute(
            "UPDATE sessions SET section_id = ?1 WHERE id = ?2",
            params![section_id, session_id],
        )?;
        Ok(())
    }

    /// Section of every non-archived session placed in an existing section,
    /// keyed by session id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_sections(&self) -> Result<HashMap<String, String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, s.section_id FROM sessions s \
             JOIN sidebar_sections x ON x.id = s.section_id \
             WHERE s.archived_at IS NULL",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Lists non-archived top-level sessions grouped by project
    /// (MULTISESSION FR-02).
    ///
    /// Sub-agent and teammate sessions (`parent_id` set) and runs of config jobs
    /// are left out; the session of a job created in the app is listed, because a
    /// job has no other session to file it under (`LISTED_SESSION_KINDS`). Groups
    /// are ordered by their most recently updated session, and sessions within a
    /// group by `updated_at`, newest first. Projects with no live session follow,
    /// most recently updated first (spec `projects`).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("a", "/nonexistent/one").unwrap();
    /// storage.create_session("b", "/nonexistent/two").unwrap();
    /// let groups = storage.list_sessions_grouped().unwrap();
    /// assert_eq!(groups.len(), 2);
    /// ```
    pub fn list_sessions_grouped(&self) -> Result<Vec<ProjectSessions>> {
        // Only the sessions a person works in, and the runs a schedule
        // started: child sessions (sub-agents, teammates, forked skills) and
        // runs of scheduled jobs are left out.
        let rows: Vec<SessionRow> = {
            let conn = lock_conn_read!(self)?;
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT id, title, project_id, directory, parent_id, version, format_version, \
                 created_at, updated_at, archived_at, summary FROM sessions \
                 WHERE archived_at IS NULL AND parent_id IS NULL AND {LISTED_SESSION_KINDS} \
                 ORDER BY updated_at DESC"
            ))?;
            stmt.query_map([], session_row_v5)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let projects = self.list_projects()?;
        let mut groups: Vec<ProjectSessions> = Vec::new();
        for row in rows {
            if let Some(group) = groups.iter_mut().find(|g| g.project_id == row.project_id) {
                group.sessions.push(row);
                continue;
            }
            // A session always carries a project id since schema 6; a row
            // whose project record is gone still lists, under its directory.
            let known = match projects.iter().find(|p| p.id == row.project_id) {
                Some(project) => Some(project.clone()),
                None => self.get_project(&row.project_id)?,
            };
            groups.push(ProjectSessions {
                project_id: row.project_id.clone(),
                orphan: known.is_none(),
                project: known.unwrap_or_else(|| orphan_project(&row)),
                sessions: vec![row],
            });
        }
        // Projects with no live session are listed after the active ones.
        for project in projects {
            if !groups.iter().any(|g| g.project_id == project.id) {
                groups.push(ProjectSessions {
                    project_id: project.id.clone(),
                    orphan: false,
                    project,
                    sessions: Vec::new(),
                });
            }
        }
        Ok(groups)
    }

    // -- Message CRUD ----------------------------------------------

    /// Persists a new message and bumps the parent session's `updated_at`.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or the insert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// let msg = Message::user_text("sess-1", "Hello, agent!");
    /// storage.create_message(&msg).unwrap();
    /// ```
    pub fn create_message(&self, msg: &Message) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        // H-008: wrap the multi-statement write in a single transaction so the
        // message insert + FTS sync + session-touch commit once instead of
        // three implicit autocommits (three fsyncs per message in WAL mode).
        let tx = conn.transaction()?;
        Self::insert_message_tx(&tx, msg)?;
        tx.commit()?;
        Ok(())
    }

    /// Creates several messages in one transaction: all are stored, with
    /// their search-index rows, or none is.
    ///
    /// Used by `/redo` to put an undone turn back, so a failure part-way
    /// cannot leave half a turn in the history.
    ///
    /// # Errors
    ///
    /// Returns an error if any insert fails (for example an id that already
    /// exists); nothing is stored in that case.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// let turn = [
    ///     Message::user_text("sess-1", "question"),
    ///     Message::user_text("sess-1", "follow-up"),
    /// ];
    /// storage.create_messages(&turn).unwrap();
    /// assert_eq!(storage.get_messages("sess-1").unwrap().len(), 2);
    /// ```
    pub fn create_messages(&self, messages: &[Message]) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        for msg in messages {
            Self::insert_message_tx(&tx, msg)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Inserts one message, its search-index row and the session touch inside
    /// `tx`.
    fn insert_message_tx(tx: &rusqlite::Transaction<'_>, msg: &Message) -> Result<()> {
        let parts_json = serde_json::to_string(&parts_for_storage(&msg.parts))?;
        let role_str = msg.role.to_string();
        let created = msg.created_at.to_rfc3339();
        let updated = msg.updated_at.to_rfc3339();
        tx.execute(
            "INSERT INTO messages (id, session_id, role, parts, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                msg.id,
                msg.session_id,
                role_str,
                parts_json,
                created,
                updated
            ],
        )?;
        // M5 / SQLITE T-01: sync the contentless FTS index and its key row.
        Self::upsert_fts_row(tx, &msg.id, &msg.session_id, &role_str, &msg.parts)?;
        // Touch session updated_at
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, msg.session_id],
        )?;
        Ok(())
    }

    /// The files of all pictures that a stored message still refers to: attached
    /// ones, and those that a tool gave (`images` in the output of its call).
    ///
    /// Pasted images live in a scratch directory
    /// (`<cwd>/target/temp/codemason_paste_*.png`) that is pruned by age, but a
    /// stored message keeps only the path: deleting the file leaves the message
    /// pointing at nothing, so replaying that session sends the turn without the
    /// picture and the model says it cannot see it. The pruner asks this first
    /// and keeps every file still named here.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails, or if a row's `parts` JSON cannot be
    /// parsed - a scan that silently skipped those rows would let the pruner
    /// delete an image the row it could not read still needs.
    pub fn referenced_attachment_paths(&self) -> Result<Vec<PathBuf>> {
        // In parts, each parsed after the lock is given back: this reads the whole
        // table, and the window reads through the same connection meanwhile.
        const ROWS_AT_ONCE: usize = 200;
        let mut paths = Vec::new();
        let mut last_row = 0i64;
        loop {
            let rows = {
                let conn = lock_conn_read!(self)?;
                let mut stmt = conn.prepare_cached(
                    "SELECT rowid, parts FROM messages WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
                )?;
                stmt.query_map(params![last_row, ROWS_AT_ONCE as i64], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
            };
            let Some((row, _)) = rows.last() else {
                break;
            };
            last_row = *row;
            for (_, parts_json) in rows {
                let parts: Vec<MessagePart> = serde_json::from_str(&parts_json)?;
                for part in parts {
                    match part {
                        MessagePart::Image(image) => paths.push(image.path),
                        MessagePart::ToolCall { state, .. } => {
                            let images = state.output.as_ref().and_then(|it| it.get("images"));
                            let images = images.and_then(serde_json::Value::as_array);
                            paths.extend(images.into_iter().flatten().filter_map(|image| {
                                image.get("path")?.as_str().map(PathBuf::from)
                            }));
                        }
                        MessagePart::Text { .. } | MessagePart::Reasoning { .. } => {}
                    }
                }
            }
        }
        Ok(paths)
    }

    /// Retrieves all messages for a session, ordered chronologically.
    ///
    /// # Errors
    ///
    /// Returns an error if the query or deserialization fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "Hi")).unwrap();
    /// let messages = storage.get_messages("sess-1").unwrap();
    /// assert_eq!(messages.len(), 1);
    /// assert_eq!(messages[0].text_content(), "Hi");
    /// ```
    pub fn get_messages(&self, session_id: &str) -> Result<Vec<Message>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, session_id, role, parts, created_at, updated_at \
             FROM messages WHERE session_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |row| {
                let id: String = row.get(0)?;
                let sid: String = row.get(1)?;
                let role_str: String = row.get(2)?;
                let parts_json: String = row.get(3)?;
                let created_str: String = row.get(4)?;
                let updated_str: String = row.get(5)?;
                Ok((id, sid, role_str, parts_json, created_str, updated_str))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut messages = Vec::with_capacity(rows.len());
        for (id, sid, role_str, parts_json, created_str, updated_str) in rows {
            let role = match role_str.as_str() {
                "user" => Role::User,
                "compaction" => Role::Compaction,
                _ => Role::Assistant,
            };
            let parts: Vec<MessagePart> = match serde_json::from_str(&parts_json) {
                Ok(parts) => parts,
                Err(e) => {
                    // A corrupt row must not be silently turned into an empty
                    // message with no trace (FUNC-020). Skip it explicitly.
                    tracing::warn!(
                        message_id = %id,
                        error = %e,
                        "skipping message with corrupt parts JSON"
                    );
                    continue;
                }
            };
            let created_at = DateTime::parse_from_rfc3339(&created_str)
                .map_or_else(|_| Utc::now(), |dt| dt.with_timezone(&Utc));
            let updated_at = DateTime::parse_from_rfc3339(&updated_str)
                .map_or_else(|_| Utc::now(), |dt| dt.with_timezone(&Utc));
            messages.push(Message {
                id,
                session_id: sid,
                role,
                parts,
                created_at,
                updated_at,
                edit_seq: 0,
            });
        }
        Ok(messages)
    }

    /// Updates the parts and `updated_at` timestamp of an existing message.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or the update fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::{Message, MessagePart};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// let mut msg = Message::user_text("sess-1", "draft");
    /// storage.create_message(&msg).unwrap();
    /// msg.parts = vec![MessagePart::Text { text: "revised".into() }];
    /// storage.update_message(&msg).unwrap();
    /// ```
    pub fn update_message(&self, msg: &Message) -> Result<()> {
        self.update_message_parts(msg, true)
    }

    /// Updates the parts and `updated_at` timestamp of a message, optionally
    /// syncing the FTS index.
    ///
    /// When `sync_fts` is `false` the `messages_fts` entry is left untouched.
    /// This is used for cheap interim saves whose text content is unchanged
    /// (e.g. a tool-call status transition mid-step) so the FTS index is not
    /// rewritten on every stream event.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or the update fails.
    fn update_message_parts(&self, msg: &Message, sync_fts: bool) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let parts_json = serde_json::to_string(&parts_for_storage(&msg.parts))?;
        let updated = Utc::now().to_rfc3339();
        // H-008: wrap the parts update + FTS resync in a single transaction so
        // the two statements commit once instead of two implicit autocommits.
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE messages SET parts = ?1, updated_at = ?2 WHERE id = ?3",
            params![parts_json, updated, msg.id],
        )?;
        if sync_fts {
            // M5 / SQLITE T-01: re-sync the contentless index and its key row.
            let role_str = msg.role.to_string();
            Self::upsert_fts_row(&tx, &msg.id, &msg.session_id, &role_str, &msg.parts)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Updates the parts of a message without rewriting the FTS index.
    ///
    /// This is a cheap variant of [`Storage::update_message`] intended for
    /// interim (in-progress) assistant saves whose searchable text content is
    /// unchanged - typically a tool-call status transition mid-step. The FTS
    /// entry is only re-synced once the message is finalised via
    /// [`Storage::update_message`].
    ///
    /// # Errors
    ///
    /// Returns an error if serialization or the update fails.
    pub fn update_message_parts_skip_fts(&self, msg: &Message) -> Result<()> {
        self.update_message_parts(msg, false)
    }

    /// Deletes all messages for a session.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// let deleted = storage.delete_messages("sess-1").unwrap();
    /// assert_eq!(deleted, 1);
    /// assert!(storage.get_messages("sess-1").unwrap().is_empty());
    /// ```
    pub fn delete_messages(&self, session_id: &str) -> Result<usize> {
        let mut conn = lock_conn!(self)?;
        // C-3: the FTS delete and the base-table delete must commit together,
        // otherwise a failure between them desyncs the search index from the
        // messages table. IMMEDIATE, because the cascade reads first: a write of
        // another process after that read would fail the delete at once, where
        // `busy_timeout` does not help.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = Self::delete_messages_tx(&tx, session_id)?;
        tx.commit()?;
        Ok(n)
    }

    /// Replaces all messages of a session with `messages`, in one
    /// transaction: the old messages and their search-index rows are deleted
    /// and the new ones inserted, or nothing changes.
    ///
    /// Used by compaction to swap a session's history for its compacted
    /// form, so a failure part-way cannot leave an empty or partial history.
    ///
    /// # Errors
    ///
    /// Returns an error if any delete or insert fails; the stored history is
    /// then unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "old")).unwrap();
    /// storage
    ///     .replace_messages("sess-1", &[Message::user_text("sess-1", "new")])
    ///     .unwrap();
    /// let stored = storage.get_messages("sess-1").unwrap();
    /// assert_eq!(stored.len(), 1);
    /// assert_eq!(stored[0].text_content(), "new");
    /// ```
    pub fn replace_messages(&self, session_id: &str, messages: &[Message]) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE, because it reads first: see `delete_messages`.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::delete_messages_tx(&tx, session_id)?;
        for msg in messages {
            Self::insert_message_tx(&tx, msg)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The three-table cascade of [`Storage::delete_messages`] (FTS rowids,
    /// `message_fts_keys`, `messages`) inside the caller's transaction.
    fn delete_messages_tx(tx: &rusqlite::Transaction<'_>, session_id: &str) -> Result<usize> {
        // SQLITE T-01: the key table carries `session_id`, so the scoped lookup
        // is an index seek on `idx_fts_keys_session` instead of a scan of the
        // whole virtual table.
        let keyed: Vec<(i64, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT rowid, message_id FROM message_fts_keys WHERE session_id = ?1",
            )?;
            stmt.query_map(params![session_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (rowid, _message_id) in &keyed {
            // A contentless table with `contentless_delete=1` supports a plain
            // rowid delete; the FTS5 'delete' command is forbidden there.
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
        }
        tx.execute(
            "DELETE FROM message_fts_keys WHERE session_id = ?1",
            params![session_id],
        )?;
        let n = tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(n)
    }

    /// Deletes the named messages of one session.
    ///
    /// The same three-table cascade as [`Storage::delete_messages`] (FTS rowid,
    /// `message_fts_keys`, `messages`) in one transaction, scoped to `ids`. An
    /// id that does not belong to `session_id` is left alone. Returns the
    /// number of messages deleted.
    ///
    /// # Errors
    ///
    /// Returns an error if a delete fails; nothing is deleted in that case.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// let keep = Message::user_text("sess-1", "keep");
    /// let drop = Message::user_text("sess-1", "drop");
    /// storage.create_message(&keep).unwrap();
    /// storage.create_message(&drop).unwrap();
    /// assert_eq!(storage.delete_messages_by_id("sess-1", &[drop.id]).unwrap(), 1);
    /// assert_eq!(storage.get_messages("sess-1").unwrap()[0].id, keep.id);
    /// ```
    pub fn delete_messages_by_id(&self, session_id: &str, ids: &[String]) -> Result<usize> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        let mut deleted = 0;
        for id in ids {
            let rowids: Vec<i64> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT rowid FROM message_fts_keys WHERE session_id = ?1 AND message_id = ?2",
                )?;
                stmt.query_map(params![session_id, id], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for rowid in rowids {
                tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
            }
            tx.execute(
                "DELETE FROM message_fts_keys WHERE session_id = ?1 AND message_id = ?2",
                params![session_id, id],
            )?;
            deleted += tx.execute(
                "DELETE FROM messages WHERE session_id = ?1 AND id = ?2",
                params![session_id, id],
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Deletes every message whose `created_at` is older than `max_age`.
    ///
    /// This is the age-based counterpart to [`Storage::delete_messages`]: the
    /// same three-table cascade (FTS rowids, `message_fts_keys`, `messages`) in
    /// one transaction, but scoped by a timestamp cutoff instead of a session
    /// id. Sessions themselves are deliberately left intact - pruning a
    /// session's old messages empties its transcript while keeping the session
    /// listed and resumable.
    ///
    /// `created_at` is stored as an RFC 3339 string, so a lexicographic
    /// comparison against the cutoff string orders correctly without parsing
    /// every row.
    ///
    /// Deleting rows returns their pages to SQLite's freelist; the database
    /// file does not shrink until a `VACUUM`, which requires exclusive access
    /// and so is an explicit operator action rather than part of this call.
    ///
    /// # Errors
    ///
    /// Returns an error if the retention window is out of range for
    /// [`chrono::Duration`], or if the delete fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// // A zero window keeps nothing: the fresh message is already "older".
    /// let deleted = storage
    ///     .prune_messages_older_than(chrono::Duration::zero())
    ///     .unwrap();
    /// assert_eq!(deleted, 1);
    /// assert!(storage.get_messages("sess-1").unwrap().is_empty());
    /// ```
    pub fn prune_messages_older_than(&self, max_age: chrono::Duration) -> Result<usize> {
        // SEC-049 precedent: use the fallible chrono constructor so an
        // out-of-range window returns an error instead of panicking inside
        // the subtraction.
        let cutoff = chrono::Utc::now()
            .checked_sub_signed(max_age)
            .context("message retention cutoff out of range")?
            .to_rfc3339();

        let mut conn = lock_conn!(self)?;
        // C-3: the FTS delete and the base-table delete must commit together,
        // otherwise a failure between them desyncs the search index from the
        // messages table.
        let tx = conn.transaction()?;
        // Collect the FTS rowids for the doomed messages up front: the
        // contentless index supports a plain rowid delete, but the rowids must
        // be read before the base rows that identify them are gone.
        let doomed: Vec<i64> = {
            let mut stmt = tx.prepare_cached(
                "SELECT k.rowid
                   FROM message_fts_keys k
                   JOIN messages m ON m.id = k.message_id
                  WHERE m.created_at < ?1",
            )?;
            stmt.query_map(params![cutoff], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for rowid in &doomed {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
        }
        tx.execute(
            "DELETE FROM message_fts_keys
              WHERE message_id IN (SELECT id FROM messages WHERE created_at < ?1)",
            params![cutoff],
        )?;
        let n = tx.execute(
            "DELETE FROM messages WHERE created_at < ?1",
            params![cutoff],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// Counts the messages that [`Storage::prune_messages_older_than`] would
    /// delete for the same `max_age`, without deleting anything.
    ///
    /// The read-only counterpart to the prune: it uses the same fallible cutoff
    /// computation and the same predicate, so a `--dry-run` report and the
    /// prune that follows it cannot disagree about what is in the window.
    ///
    /// # Errors
    ///
    /// Returns an error if the retention window is out of range for
    /// [`chrono::Duration`], or if the count fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// // A zero window would expire the fresh message, but counting deletes nothing.
    /// let n = storage
    ///     .count_messages_older_than(chrono::Duration::zero())
    ///     .unwrap();
    /// assert_eq!(n, 1);
    /// assert_eq!(storage.get_messages("sess-1").unwrap().len(), 1);
    /// ```
    pub fn count_messages_older_than(&self, max_age: chrono::Duration) -> Result<usize> {
        let cutoff = chrono::Utc::now()
            .checked_sub_signed(max_age)
            .context("message retention cutoff out of range")?
            .to_rfc3339();

        let conn = lock_conn!(self)?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE created_at < ?1",
            params![cutoff],
            |row| row.get(0),
        )?;
        usize::try_from(n).context("message count out of range")
    }

    /// Prunes Auto-fix bookkeeping: old `autofix_events` rows and the
    /// `session_request_history` rows of requests nothing watches.
    ///
    /// Two tables grow without bound as Auto-fix runs, and neither is part of a
    /// transcript anybody reads, so they are expired on the same pass that
    /// prunes messages.
    ///
    /// **`autofix_events`** loses a row when it is older than `event_days`
    /// *and* belongs to none of three protected sets:
    ///
    /// - the binding's **current** commit, whatever its age. Dropping that row
    ///   would make an item the session was already woken about look new again,
    ///   and the same comment would wake it a second time.
    /// - one of the newest `keep_commits` commits of its session. The age window
    ///   alone would empty a quiet binding's history; the commit window alone
    ///   would let a busy branch grow without bound.
    /// - every [`DedupScope::Ever`] identity of a session that is still bound.
    ///   Those ids dedup for the life of the binding, so their row *is* the
    ///   answer to "has this already been reported": a review comment recorded
    ///   at a commit the branch has since moved past is not history, and
    ///   deleting it would let the next poll read the same unchanged comment as
    ///   new and wake the session again (`DedupScope::Ever` promises a rebind is
    ///   what drops these rows, not the clock). The row records its own scope in
    ///   `binding_scoped`, so expiry never has to know which trigger kinds those
    ///   are; a row written before the column existed is given its scope by the
    ///   migration, which infers it from the kind. Once the session has no
    ///   binding left the identity means nothing and ages out with everything
    ///   else.
    ///
    /// **`session_request_history`** loses a row only when the request it
    /// records is no longer referenced by `session_requests` *and* the forge
    /// last reported it merged or closed. An open request is kept even if
    /// nothing currently references it: a session can be rebound to it, and the
    /// sidebar's count would otherwise forget a request that is still landing.
    ///
    /// Neither `session_requests` nor `sessions` is touched, so a live binding
    /// always survives its own prune.
    ///
    /// # Arguments
    ///
    /// * `event_days` - age window for event rows.
    /// * `keep_commits` - commits per session whose rows are kept by age.
    ///
    /// # Returns
    ///
    /// `(events, history)` - how many rows each table lost.
    ///
    /// # Errors
    ///
    /// Returns an error if a delete fails; nothing is deleted in that case.
    pub fn prune_autofix_history(
        &self,
        event_days: chrono::Duration,
        keep_commits: usize,
    ) -> Result<(usize, usize)> {
        let cutoff = (Utc::now() - event_days).to_rfc3339();
        let keep = i64::try_from(keep_commits).unwrap_or(i64::MAX);
        let mut conn = lock_conn!(self)?;
        // IMMEDIATE: the protection reads and the delete must see one snapshot.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // The protected commits are collected first, per session, because the
        // "newest K of this session" set cannot be expressed as a correlated
        // subquery: SQLite refuses a correlated reference inside a subquery
        // that carries a `LIMIT`.
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS autofix_protected ( \
                 session_id TEXT NOT NULL, \
                 head_sha TEXT NOT NULL, \
                 PRIMARY KEY (session_id, head_sha) \
             ); \
             DELETE FROM autofix_protected;",
        )?;
        // The newest `keep` commits of each session, by the last time anything
        // was recorded at that commit.
        tx.execute(
            "INSERT OR IGNORE INTO autofix_protected (session_id, head_sha) \
             SELECT session_id, head_sha FROM ( \
                 SELECT session_id, head_sha, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY session_id ORDER BY newest DESC \
                        ) AS rn \
                 FROM ( \
                     SELECT session_id, head_sha, MAX(fired_at) AS newest \
                     FROM autofix_events GROUP BY session_id, head_sha \
                 ) \
             ) WHERE rn <= ?1",
            params![keep],
        )?;
        // Plus every binding's current commit, whatever its age.
        tx.execute(
            "INSERT OR IGNORE INTO autofix_protected (session_id, head_sha) \
             SELECT session_id, head_sha FROM session_requests WHERE head_sha <> ''",
            [],
        )?;
        let events = tx.execute(
            "DELETE FROM autofix_events \
             WHERE fired_at < ?1 \
               AND NOT EXISTS ( \
                   SELECT 1 FROM autofix_protected p \
                   WHERE p.session_id = autofix_events.session_id \
                     AND p.head_sha = autofix_events.head_sha \
               ) \
               AND NOT ( \
                   binding_scoped = 1 AND EXISTS ( \
                       SELECT 1 FROM session_requests r \
                       WHERE r.session_id = autofix_events.session_id \
                   ) \
               )",
            params![cutoff],
        )?;
        tx.execute_batch("DROP TABLE IF EXISTS autofix_protected;")?;
        let history = tx.execute(
            "DELETE FROM session_request_history \
             WHERE state <> 'open' \
               AND NOT EXISTS ( \
                   SELECT 1 FROM session_requests r \
                   WHERE r.session_id = session_request_history.session_id \
                     AND r.host = session_request_history.host \
                     AND r.repo = session_request_history.repo \
                     AND r.number = session_request_history.number \
               )",
            [],
        )?;
        tx.commit()?;
        Ok((events, history))
    }

    /// The ids of the compaction summaries of `session_id` that a prune with
    /// `keep` would delete, newest-first order applied so the newest `keep`
    /// summaries are the ones retained.
    fn compaction_summary_ids_tx(
        tx: &rusqlite::Transaction<'_>,
        session_id: &str,
        keep: usize,
    ) -> Result<Vec<(i64, String)>> {
        // Compaction summaries are distinguished by their role column, so the
        // lookup is an index seek on `(session_id)` plus a row filter rather
        // than a scan of the whole messages table.
        let mut stmt = tx.prepare_cached(
            "SELECT m.rowid, m.id
               FROM messages m
              WHERE m.session_id = ?1 AND m.role = 'compaction'
              ORDER BY m.created_at DESC, m.rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // The first `keep` rows are the newest summaries and stay; the rest are
        // superseded by them because every compaction anchors on the previous
        // summary.
        Ok(rows.into_iter().skip(keep).collect())
    }

    /// Deletes every compaction summary of `session_id` except the newest
    /// `keep`, returning how many were deleted.
    ///
    /// Every compaction is summarised with the previous summary as its anchor,
    /// so a later summary already merges in everything still true from the
    /// earlier ones: only the newest `keep` are meaningful, and each superseded
    /// copy is replayed by the transcript builder as its own assistant turn.
    /// This is the stored-history counterpart to
    /// `codemason_agent::session::history::drop_superseded_summaries`, which
    /// filters the request without touching the database.
    ///
    /// Ordinary messages are never touched: only rows whose role is
    /// `compaction` are candidates. `keep = 0` deletes every summary.
    ///
    /// # Errors
    ///
    /// Returns an error if a delete fails; nothing is deleted in that case,
    /// because the FTS rows, the key rows and the message rows are removed in
    /// one transaction.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::{Message, MessagePart, Role};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// for (index, text) in ["oldest", "newest"].iter().enumerate() {
    ///     let mut msg = Message {
    ///         id: format!("summary-{index}"),
    ///         session_id: "sess-1".to_string(),
    ///         role: Role::Compaction,
    ///         parts: vec![MessagePart::Text {
    ///             text: (*text).to_string(),
    ///         }],
    ///         created_at: chrono::Utc::now() + chrono::Duration::minutes(index as i64),
    ///         updated_at: chrono::Utc::now() + chrono::Duration::minutes(index as i64),
    ///         edit_seq: 0,
    ///     };
    ///     msg.touch();
    ///     storage.create_message(&msg).unwrap();
    /// }
    /// assert_eq!(storage.delete_compaction_messages("sess-1", 1).unwrap(), 1);
    /// let stored = storage.get_messages("sess-1").unwrap();
    /// assert_eq!(stored.len(), 1);
    /// assert_eq!(stored[0].text_content(), "newest");
    /// ```
    pub fn delete_compaction_messages(&self, session_id: &str, keep: usize) -> Result<usize> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        let doomed = Self::compaction_summary_ids_tx(&tx, session_id, keep)?;
        let mut deleted = 0;
        for (rowid, message_id) in &doomed {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
            tx.execute(
                "DELETE FROM message_fts_keys WHERE session_id = ?1 AND message_id = ?2",
                params![session_id, message_id],
            )?;
            deleted += tx.execute(
                "DELETE FROM messages WHERE session_id = ?1 AND id = ?2",
                params![session_id, message_id],
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Counts the compaction summaries that
    /// [`Storage::delete_compaction_messages`] would delete for the same
    /// `keep`, without deleting anything.
    ///
    /// The read-only counterpart to the prune, sharing its candidate query so
    /// a `--dry-run` report and the delete that follows it cannot disagree.
    ///
    /// # Errors
    ///
    /// Returns an error if the count fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// // No summaries, so nothing to prune and nothing counted.
    /// assert_eq!(storage.count_compaction_messages("sess-1", 1).unwrap(), 0);
    /// ```
    pub fn count_compaction_messages(&self, session_id: &str, keep: usize) -> Result<usize> {
        let conn = lock_conn_read!(self)?;
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND role = 'compaction'",
            params![session_id],
            |row| row.get(0),
        )?;
        let total = usize::try_from(total).context("message count out of range")?;
        Ok(total.saturating_sub(keep))
    }

    // -- Run-cost summaries (FR-018) ------------------------------------

    /// Inserts a persisted run-cost summary row (FR-018).
    ///
    /// Run-cost summaries are stored separately from the session transcript so
    /// that the default session export never exposes per-run dollar costs.
    /// They are only included in an export when the caller explicitly opts in
    /// via the `include_cost` flag.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails (e.g., foreign-key violation when
    /// the referenced session does not exist).
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{RunCostSummaryRow, Storage};
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// let row = RunCostSummaryRow {
    ///     id: "rc-1".to_string(),
    ///     session_id: "sess-1".to_string(),
    ///     model_id: "gpt-4o".to_string(),
    ///     input_tokens: 100,
    ///     output_tokens: 50,
    ///     total_cost_usd: 0.001,
    ///     duration_ms: 1_200,
    ///     created_at: chrono::Utc::now().to_rfc3339(),
    ///     detail: Default::default(),
    /// };
    /// storage.create_run_cost_summary(&row).unwrap();
    /// let summaries = storage.list_run_cost_summaries("sess-1").unwrap();
    /// assert_eq!(summaries.len(), 1);
    /// assert_eq!(summaries[0].model_id, "gpt-4o");
    /// ```
    pub fn create_run_cost_summary(&self, row: &RunCostSummaryRow) -> Result<()> {
        let conn = lock_conn!(self)?;
        insert_run_cost(&conn, row)
    }

    /// Stores a turn and the parts of its cost in one transaction. The parts
    /// belong to the turn `row.id`.
    ///
    /// # Errors
    ///
    /// Returns an error if an insert fails, for example because the session does
    /// not exist; nothing is stored then.
    pub fn create_run_cost(&self, row: &RunCostSummaryRow, parts: &[CostPart]) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        insert_run_cost(&tx, row)?;
        insert_cost_parts(&tx, &row.session_id, Some(&row.id), &row.created_at, parts)?;
        tx.commit()?;
        Ok(())
    }

    /// Stores, as of now, the cost of requests made outside a turn, such as a
    /// manual compaction. They count in the session but are not a run.
    ///
    /// # Errors
    ///
    /// Returns an error if an insert fails, for example because the session does
    /// not exist; nothing is stored then.
    pub fn create_cost_parts(&self, session_id: &str, parts: &[CostPart]) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        insert_cost_parts(&tx, session_id, None, &Utc::now().to_rfc3339(), parts)?;
        tx.commit()?;
        Ok(())
    }

    /// The parts of everything the session was charged for, oldest first. A turn
    /// stored without parts is one chat part with an empty provider.
    ///
    /// Sessions below this one are not included; see
    /// [`Self::subagent_cost_parts`].
    ///
    /// # Errors
    ///
    /// Returns an error if the query or row mapping fails.
    pub fn session_cost_parts(&self, session_id: &str) -> Result<Vec<StoredCostPart>> {
        let conn = lock_conn_read!(self)?;
        query_cost_parts(&conn, "session_id = ?1", params![session_id])
    }

    /// Whether the cost of the turn `run_id` is stored.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn has_run_cost(&self, run_id: &str) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached("SELECT 1 FROM run_cost_summaries WHERE id = ?1")?;
        Ok(stmt.exists(params![run_id])?)
    }

    /// The parts of all sessions below `session_id`, at any depth, without the
    /// session itself, oldest first.
    ///
    /// `since` is an inclusive RFC 3339 lower bound on the time a part was
    /// stored, which is when its turn ended; `None` means all time.
    ///
    /// # Errors
    ///
    /// Returns an error if the query or row mapping fails.
    pub fn subagent_cost_parts(
        &self,
        session_id: &str,
        since: Option<&str>,
    ) -> Result<Vec<StoredCostPart>> {
        let conn = lock_conn_read!(self)?;
        query_cost_parts(
            &conn,
            "session_id IN ( \
                 WITH RECURSIVE tree(id) AS ( \
                     SELECT ?1 UNION SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id) \
                 SELECT id FROM tree WHERE id <> ?1) \
             AND (?2 IS NULL OR created_at >= ?2)",
            params![session_id, since],
        )
    }

    /// What the session `root` and all sessions below it have cost so far.
    ///
    /// A model is named when the cost of a request to it is not known, in full or
    /// in part. A turn stored before there were parts names the model that was
    /// stored with it.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn session_tree_cost(&self, root: &str) -> Result<TreeCost> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "WITH RECURSIVE tree(id) AS ( \
                 SELECT ?1 \
                 UNION SELECT s.id FROM sessions s JOIN tree t ON s.parent_id = t.id), \
             costs(unpriced, usd) AS ( \
                 SELECT CASE WHEN p.state IN ('unknown', 'partial') THEN p.model_id END, \
                     p.cost_usd \
                 FROM run_cost_parts p JOIN tree t ON p.session_id = t.id \
                 UNION ALL \
                 SELECT r.unpriced_model, r.total_cost_usd \
                 FROM run_cost_summaries r JOIN tree t ON r.session_id = t.id \
                 WHERE NOT EXISTS (SELECT 1 FROM run_cost_parts q \
                     WHERE q.session_id = r.session_id AND q.created_at = r.created_at \
                     AND q.run_id = r.id)) \
             SELECT unpriced, SUM(usd) FROM costs GROUP BY unpriced ORDER BY unpriced",
        )?;
        let rows = stmt.query_map(params![root], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, f64>(1)?))
        })?;
        let mut cost = TreeCost::default();
        for row in rows {
            let (unpriced, usd) = row?;
            cost.usd += usd;
            cost.unpriced.extend(unpriced);
        }
        Ok(cost)
    }

    /// Retrieves all run-cost summaries for a session, ordered chronologically
    /// (oldest first) by `created_at`.
    ///
    /// Used by the `--include-cost` session export path (FR-018) to attach
    /// per-run cost data to an export that explicitly requested it.
    ///
    /// # Errors
    ///
    /// Returns an error if the query or row mapping fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// // No summaries yet for a fresh session.
    /// assert!(storage.list_run_cost_summaries("sess-1").unwrap().is_empty());
    /// ```
    pub fn list_run_cost_summaries(&self, session_id: &str) -> Result<Vec<RunCostSummaryRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT id, session_id, model_id, input_tokens, output_tokens, total_cost_usd, \
             duration_ms, created_at, {RUN_STATE_SQL}, requests, cache_read_tokens, \
             cache_write_tokens \
             FROM run_cost_summaries WHERE session_id = ?1 ORDER BY created_at ASC",
        ))?;
        let rows = stmt
            .query_map(params![session_id], |row| {
                Ok(RunCostSummaryRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    model_id: row.get(2)?,
                    input_tokens: row.get::<_, i64>(3)? as u64,
                    output_tokens: row.get::<_, i64>(4)? as u64,
                    total_cost_usd: row.get(5)?,
                    duration_ms: row.get::<_, i64>(6)? as u64,
                    created_at: row.get(7)?,
                    detail: CostDetail {
                        run_id: row.get(0)?,
                        state: cost_state_from_db(&row.get::<_, String>(8)?),
                        requests: row.get::<_, i64>(9)? as u64,
                        cache_read_tokens: row.get::<_, i64>(10)? as u64,
                        cache_write_tokens: row.get::<_, i64>(11)? as u64,
                    },
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Aggregates the stored costs per model across sessions.
    ///
    /// A turn is charged to each model that answered in it and is a run of each,
    /// so the runs of the rows can add up to more than
    /// [`Self::usage_run_count`]. Its time counts once, for the turn's own model.
    /// Requests outside a turn add tokens and cost but no run.
    ///
    /// `since` is an inclusive RFC 3339 lower bound on `created_at` (`None`
    /// means all time). `directory` restricts the result to sessions whose
    /// working directory equals it (`None` means every project). Rows are
    /// ordered by total cost, highest first, then by model id.
    ///
    /// # Errors
    ///
    /// Returns an error if the query or row mapping fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// assert!(storage.usage_stats(None, None).unwrap().is_empty());
    /// ```
    pub fn usage_stats(
        &self,
        since: Option<&str>,
        directory: Option<&str>,
    ) -> Result<Vec<UsageStatsRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT c.model_id, COUNT(DISTINCT c.run_id), COUNT(DISTINCT c.session_id), \
             SUM(c.input_tokens), SUM(c.output_tokens), SUM(c.cost_usd), \
             SUM(c.duration_ms), SUM(c.cache_read_tokens), GROUP_CONCAT(DISTINCT c.state) \
             FROM ({}) c LEFT JOIN sessions s ON s.id = c.session_id \
             WHERE (?1 IS NULL OR c.created_at >= ?1) \
             AND (?2 IS NULL OR s.directory = ?2) \
             GROUP BY c.model_id \
             ORDER BY SUM(c.cost_usd) DESC, c.model_id ASC",
            *COST_PARTS_SQL
        ))?;
        let rows = stmt
            .query_map(params![since, directory], |row| {
                Ok(UsageStatsRow {
                    model_id: row.get(0)?,
                    runs: row.get::<_, i64>(1)? as u64,
                    sessions: row.get::<_, i64>(2)? as u64,
                    input_tokens: row.get::<_, i64>(3)? as u64,
                    output_tokens: row.get::<_, i64>(4)? as u64,
                    total_cost_usd: row.get(5)?,
                    duration_ms: row.get::<_, i64>(6)? as u64,
                    cache_read_tokens: row.get::<_, i64>(7)? as u64,
                    state: combine_states(
                        row.get::<_, String>(8)?.split(',').map(cost_state_from_db),
                    ),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Counts the runs, each once however many models answered in it.
    ///
    /// Takes the same `since` and `directory` filters as
    /// [`Self::usage_stats`].
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn usage_run_count(&self, since: Option<&str>, directory: Option<&str>) -> Result<u64> {
        let conn = lock_conn_read!(self)?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) \
             FROM run_cost_summaries r LEFT JOIN sessions s ON s.id = r.session_id \
             WHERE (?1 IS NULL OR r.created_at >= ?1) \
             AND (?2 IS NULL OR s.directory = ?2)",
            params![since, directory],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    /// Counts the distinct sessions that have a stored cost.
    ///
    /// Takes the same `since` and `directory` filters as
    /// [`Self::usage_stats`].
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// assert_eq!(storage.usage_session_count(None, None).unwrap(), 0);
    /// ```
    pub fn usage_session_count(&self, since: Option<&str>, directory: Option<&str>) -> Result<u64> {
        let conn = lock_conn_read!(self)?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT c.session_id) \
             FROM (SELECT session_id, created_at FROM run_cost_summaries \
                 UNION ALL SELECT session_id, created_at FROM run_cost_parts) c \
             LEFT JOIN sessions s ON s.id = c.session_id \
             WHERE (?1 IS NULL OR c.created_at >= ?1) \
             AND (?2 IS NULL OR s.directory = ?2)",
            params![since, directory],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    // -- Provider Auth ---------------------------------------------

    /// Stores or replaces the API key for the given provider.
    ///
    /// # Errors
    ///
    /// Returns an error if the upsert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_provider_auth("anthropic", "sk-ant-my-key").unwrap();
    /// ```
    pub fn set_provider_auth(&self, provider_id: &str, api_key: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let encrypted = encrypt_key(api_key);
        conn.execute(
            "INSERT OR REPLACE INTO provider_auth (provider_id, api_key, updated_at) \
             VALUES (?1, ?2, ?3)",
            params![provider_id, encrypted, now],
        )?;
        // Register in the in-memory secret registry for exact-match redaction.
        crate::sanitize::register_secret(api_key);
        Ok(())
    }

    /// Removes the stored API key for the given provider.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_provider_auth("anthropic", "sk-ant-my-key").unwrap();
    /// storage.delete_provider_auth("anthropic").unwrap();
    /// assert!(storage.get_provider_auth("anthropic").unwrap().is_none());
    /// ```
    pub fn delete_provider_auth(&self, provider_id: &str) -> Result<()> {
        // Unregister the secret before deleting from DB.
        if let Ok(Some(key)) = self.get_provider_auth(provider_id) {
            crate::sanitize::unregister_secret(&key);
        }
        let conn = lock_conn!(self)?;
        conn.execute(
            "DELETE FROM provider_auth WHERE provider_id = ?1",
            params![provider_id],
        )?;
        Ok(())
    }

    /// Retrieves the stored API key for a provider, or `None` if not set.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_provider_auth("anthropic", "sk-ant-my-key").unwrap();
    /// let key = storage.get_provider_auth("anthropic").unwrap();
    /// assert_eq!(key.unwrap(), "sk-ant-my-key");
    /// ```
    pub fn get_provider_auth(&self, provider_id: &str) -> Result<Option<String>> {
        // NOTE: must use the writer connection (not `lock_conn_read!`) because
        // the legacy-credential branch below auto-migrates the row.
        let conn = lock_conn!(self)?;
        let mut stmt =
            conn.prepare_cached("SELECT api_key FROM provider_auth WHERE provider_id = ?1")?;
        let encoded = stmt
            .query_row(params![provider_id], |row| row.get::<_, String>(0))
            .optional()?;

        let Some(ref enc) = encoded else {
            return Ok(None);
        };

        // Already in the authenticated format: a corrupt value is surfaced as
        // an error rather than downgraded to an empty string
        // (SEC-codemason-storage-004 / SECTASKS T-017).
        if enc.starts_with(ENCRYPT_V3_PREFIX) {
            return match decrypt_key_checked(enc) {
                Ok(plaintext) => Ok(Some(plaintext)),
                Err(reason) => {
                    tracing::warn!(
                        provider_id,
                        reason,
                        "get_provider_auth: stored credential is corrupt"
                    );
                    anyhow::bail!(
                        "stored credential for provider '{provider_id}' is corrupt: {reason}"
                    );
                }
            };
        }

        // Legacy value (v2 keystream or v1 XOR): decrypt once, then re-wrap it
        // with the AEAD key so the exposure window closes on first read
        // (SEC-codemason-storage-002).
        match decrypt_key_checked(enc) {
            Ok(plaintext) => {
                if !plaintext.is_empty() {
                    let migrated = encrypt_key(&plaintext);
                    let now = Utc::now().to_rfc3339();
                    if let Err(e) = conn.execute(
                        "UPDATE provider_auth SET api_key = ?1, updated_at = ?2 \
                         WHERE provider_id = ?3",
                        params![migrated, now, provider_id],
                    ) {
                        tracing::warn!(
                            provider_id,
                            error = %e,
                            "get_provider_auth: failed to migrate a legacy credential"
                        );
                    } else {
                        tracing::warn!(
                            provider_id,
                            "get_provider_auth: migrated a legacy credential to the \
                             authenticated format; rotate this key because the \
                             previous format did not protect it"
                        );
                    }
                }
                Ok(Some(plaintext))
            }
            Err(reason) => {
                // A corrupt stored key must not masquerade as "no key".
                tracing::warn!(
                    provider_id,
                    reason,
                    "get_provider_auth: stored credential is corrupt"
                );
                anyhow::bail!(
                    "stored credential for provider '{provider_id}' is corrupt: {reason}"
                );
            }
        }
    }

    /// The ids of the providers that have a non-empty credential in the
    /// encrypted credential store.
    ///
    /// An empty stored value is not a credential: keyless providers such as
    /// Ollama keep one as the marker that they were selected. A row that cannot
    /// be decrypted is skipped (and logged) rather than reported as a
    /// credential.
    ///
    /// # Errors
    ///
    /// Returns an error if the database query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_provider_auth("anthropic", "sk-ant-my-key").unwrap();
    /// storage.set_provider_auth("ollama", "").unwrap();
    /// assert_eq!(
    ///     storage.stored_provider_credential_ids().unwrap(),
    ///     vec!["anthropic".to_string()]
    /// );
    /// ```
    pub fn stored_provider_credential_ids(&self) -> Result<Vec<String>> {
        let rows: Vec<(String, String)> = {
            let conn = lock_conn_read!(self)?;
            let mut stmt = conn.prepare_cached("SELECT provider_id, api_key FROM provider_auth")?;
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut ids = Vec::new();
        for (provider_id, encoded) in rows {
            match decrypt_key_checked(&encoded) {
                Ok(key) if !key.trim().is_empty() => ids.push(provider_id),
                Ok(_) => {}
                Err(reason) => {
                    tracing::debug!(
                        provider_id,
                        reason,
                        "stored_provider_credential_ids: skipping an undecryptable credential"
                    );
                }
            }
        }
        Ok(ids)
    }

    /// Seeds the global secret registry with all stored provider credentials.
    ///
    /// Call this once at startup so that [`crate::sanitize::redact_secrets`]
    /// can perform exact-match redaction on known secrets.
    ///
    /// A row whose credential cannot be decrypted is logged and skipped: it
    /// cannot be added to the registry, but silently dropping it would leave the
    /// key escaping redaction with no trace (FUNC-013).
    ///
    /// # Errors
    ///
    /// Returns an error if the database query fails.
    pub fn seed_secret_registry(&self) -> Result<()> {
        let rows: Vec<(String, String)> = {
            let conn = lock_conn_read!(self)?;
            let mut stmt = conn.prepare_cached("SELECT provider_id, api_key FROM provider_auth")?;
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };

        let mut keys = Vec::with_capacity(rows.len());
        let mut skipped = 0usize;
        for (provider_id, encoded) in rows {
            match decrypt_key_checked(&encoded) {
                Ok(key) if !key.is_empty() => keys.push(key),
                // A decryptable-but-empty value is a genuinely absent credential.
                Ok(_) => {}
                Err(reason) => {
                    skipped += 1;
                    tracing::warn!(
                        provider_id,
                        reason,
                        "seed_secret_registry: skipping undecryptable credential (it will not be redacted)"
                    );
                }
            }
        }

        if skipped > 0 {
            tracing::warn!(
                skipped,
                total = keys.len() + skipped,
                "seed_secret_registry: some credentials could not be decoded and are not redacted"
            );
        }

        crate::sanitize::seed_secrets(keys);
        Ok(())
    }

    // -- Settings (key-value) --------------------------------------

    /// The id of this codemason installation: 12 lower-case hex digits, made on
    /// first use and kept in this database. It marks what codemason creates on
    /// other systems, so it is safe in a Kubernetes label.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read or written.
    pub fn installation_id(&self) -> Result<String> {
        const KEY: &str = "installation_id";
        if let Some(id) = self.get_setting(KEY)? {
            return Ok(id);
        }
        // The first 12 digits of a version 4 UUID are all random.
        let mut id = uuid::Uuid::new_v4().simple().to_string();
        id.truncate(12);
        let conn = lock_conn!(self)?;
        // Another process may have been faster. Its id stays, and is read back.
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO NOTHING",
            params![KEY, id, Utc::now().to_rfc3339()],
        )?;
        let kept = conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![KEY],
            |row| row.get(0),
        )?;
        Ok(kept)
    }

    /// Stores or replaces a setting value.
    ///
    /// # Errors
    ///
    /// Returns an error if the upsert fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_setting("theme", "dark").unwrap();
    /// ```
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params![key, value, now],
        )?;
        Ok(())
    }

    /// Takes or renews the lease named `key` for `holder`, for `ttl` from now.
    ///
    /// A lease is a settings row holding `holder`, its `rank` and an expiry
    /// time. It is taken when the row is missing, expired, already `holder`'s,
    /// or held at a lower rank; another holder's live lease at the same or a
    /// higher rank is left alone. The read and the write are one
    /// IMMEDIATE transaction, so two processes cannot both take it.
    ///
    /// The expiry is stored rather than inferred from the caller's own
    /// interval, so processes configured with different intervals agree on
    /// when a lease has lapsed.
    ///
    /// # Arguments
    ///
    /// * `key` - the settings key the lease lives under.
    /// * `holder` - an id unique to the would-be holder.
    /// * `rank` - the holder's precedence: a higher rank takes a live lease
    ///   from a lower one. A row written without a rank reads as 0.
    /// * `ttl` - how long the lease lasts unless renewed.
    ///
    /// # Returns
    ///
    /// Whether `holder` holds the lease now.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read or written.
    pub fn try_take_lease(
        &self,
        key: &str,
        holder: &str,
        rank: u8,
        ttl: std::time::Duration,
    ) -> Result<bool> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = Utc::now();
        let current: Option<String> = tx
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(value) = current {
            let lease: serde_json::Value =
                serde_json::from_str(&value).unwrap_or(serde_json::Value::Null);
            let other = lease["holder"].as_str().is_some_and(|h| h != holder);
            let live = lease["expires_at"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .is_some_and(|t| t > now);
            let outranked = lease["rank"].as_u64().unwrap_or(0) >= u64::from(rank);
            if other && live && outranked {
                return Ok(false);
            }
        }
        let ttl = chrono::Duration::from_std(ttl).unwrap_or(chrono::Duration::MAX);
        let expires_at = now.checked_add_signed(ttl).unwrap_or(now);
        let value = serde_json::json!({
            "holder": holder,
            "rank": rank,
            "expires_at": expires_at.to_rfc3339(),
        });
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params![key, value.to_string(), now.to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Gives up the lease named `key` if `holder` holds it, so the next
    /// would-be holder takes it at once instead of waiting for it to expire.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn release_lease(&self, key: &str, holder: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "DELETE FROM settings WHERE key = ?1 AND json_extract(value, '$.holder') = ?2",
            params![key, holder],
        )?;
        Ok(())
    }

    /// Removes a setting value.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_setting("theme", "dark").unwrap();
    /// storage.delete_setting("theme").unwrap();
    /// assert!(storage.get_setting("theme").unwrap().is_none());
    /// ```
    pub fn delete_setting(&self, key: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Retrieves a setting value, or `None` if not set.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.set_setting("theme", "dark").unwrap();
    /// let val = storage.get_setting("theme").unwrap();
    /// assert_eq!(val.unwrap(), "dark");
    /// ```
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached("SELECT value FROM settings WHERE key = ?1")?;
        let val = stmt
            .query_row(params![key], |row| row.get::<_, String>(0))
            .optional()?;
        Ok(val)
    }

    /// Stores or replaces cached discovered model metadata for a provider.
    ///
    /// The payload should be a serialized JSON array of model metadata.
    ///
    /// # Errors
    ///
    /// Returns an error if the upsert fails.
    pub fn set_discovered_models(&self, provider_id: &str, models_json: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR REPLACE INTO discovered_models (provider_id, models_json, updated_at) VALUES (?1, ?2, ?3)",
            params![provider_id, models_json, now],
        )?;
        Ok(())
    }

    /// Retrieves cached discovered model metadata for a provider, or `None` if absent.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_discovered_models(&self, provider_id: &str) -> Result<Option<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn
            .prepare_cached("SELECT models_json FROM discovered_models WHERE provider_id = ?1")?;
        let val = stmt
            .query_row(params![provider_id], |row| row.get::<_, String>(0))
            .optional()?;
        Ok(val)
    }

    /// Deletes cached discovered model metadata for a provider.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn delete_discovered_models(&self, provider_id: &str) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "DELETE FROM discovered_models WHERE provider_id = ?1",
            params![provider_id],
        )?;
        Ok(())
    }

    // -- Todo CRUD ---------------------------------------------------

    /// Creates a new TODO item in the given session.
    pub fn create_task_simple(
        &self,
        id: &str,
        session_id: &str,
        title: &str,
        status: &str,
        description: &str,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO todos (id, session_id, title, status, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, session_id, title, status, description, &now, &now],
        )?;
        Ok(())
    }

    /// Lists TODO items for a session, optionally filtered by status.
    ///
    /// Pass `Some("pending")` etc. to filter, or `None` / `Some("all")` for all.
    pub fn list_tasks(
        &self,
        session_id: &str,
        status_filter: Option<&str>,
    ) -> Result<Vec<TaskRow>> {
        let conn = lock_conn_read!(self)?;
        let rows = match status_filter {
            Some(s) if s != "all" => {
                let mut stmt = conn.prepare_cached(
                    "SELECT id, session_id, title, status, description, created_at, updated_at,
                            active_form, owner, metadata, blocked_by
                     FROM todos WHERE session_id = ?1 AND status = ?2
                     ORDER BY created_at, id",
                )?;
                stmt.query_map(params![session_id, s], map_task_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
            _ => {
                let mut stmt = conn.prepare_cached(
                    "SELECT id, session_id, title, status, description, created_at, updated_at,
                            active_form, owner, metadata, blocked_by
                     FROM todos WHERE session_id = ?1
                     ORDER BY created_at, id",
                )?;
                stmt.query_map(params![session_id], map_task_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
        };
        Ok(rows)
    }

    /// Updates a TODO item's status and/or title/description.
    pub fn update_task_simple(
        &self,
        id: &str,
        session_id: &str,
        title: Option<&str>,
        status: Option<&str>,
        description: Option<&str>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut sets: Vec<String> = vec!["updated_at = ?1".to_string()];
        let mut idx = 2u32;
        let mut vals: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(now)];

        if let Some(t) = title {
            // FUNC-043: the placeholder index is deterministic; build it from
            // `idx` instead of an `unreachable!()` on the only branch.
            sets.push(format!("title = ?{idx}"));
            vals.push(Box::new(t.to_string()));
            idx += 1;
        }
        if let Some(s) = status {
            sets.push(format!("status = ?{idx}"));
            vals.push(Box::new(s.to_string()));
            idx += 1;
        }
        if let Some(d) = description {
            sets.push(format!("description = ?{idx}"));
            vals.push(Box::new(d.to_string()));
            idx += 1;
        }

        // id and session_id placeholders
        let id_ph = format!("?{idx}");
        let sid_ph = format!("?{}", idx + 1);
        vals.push(Box::new(id.to_string()));
        vals.push(Box::new(session_id.to_string()));

        let sql = format!(
            "UPDATE todos SET {} WHERE id = {} AND session_id = {}",
            sets.join(", "),
            id_ph,
            sid_ph
        );
        let params: Vec<&dyn rusqlite::types::ToSql> =
            vals.iter().map(std::convert::AsRef::as_ref).collect();
        let changed = conn.execute(&sql, params.as_slice())?;
        Ok(changed > 0)
    }

    /// Deletes a TODO item.
    pub fn delete_task(&self, id: &str, session_id: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "DELETE FROM todos WHERE id = ?1 AND session_id = ?2",
            params![id, session_id],
        )?;
        Ok(changed > 0)
    }

    /// Deletes all TODO items for a session. Returns the number removed.
    pub fn clear_tasks(&self, session_id: &str) -> Result<usize> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "DELETE FROM todos WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(changed)
    }

    // -- Task CRUD (todo2tasks T-003) -------------------------------

    /// Creates a new Task row in the `todos` table with all Task-model
    /// columns populated.
    ///
    /// This is the Task-layer replacement for [`create_task_simple`](Self::create_task_simple),
    /// accepting the four new columns added by the T-002 migration:
    /// `active_form`, `owner`, `metadata` (JSON text), and `blocked_by`
    /// (JSON text array).
    ///
    /// # Arguments
    ///
    /// * `id` - unique task identifier (generated by the caller via the
    ///   existing `generate_todo_id` scheme, FR-012).
    /// * `session_id` - session this task belongs to (FR-001).
    /// * `subject` - imperative title (stored in the `title` column).
    /// * `description` - free-text description carrying acceptance criteria.
    /// * `status` - initial status; callers should pass `"pending"`.
    /// * `active_form` - present-continuous phrase for progress indicators
    ///   (FR-007); `None` when not provided.
    /// * `owner` - free-form owner label (FR-006); `None` when not provided.
    /// * `metadata` - JSON text blob (FR-008); pass `"{}"` for empty.
    /// * `blocked_by` - task IDs that must reach `completed` before this
    ///   task is available (FR-001); empty slice for no dependencies.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails (e.g., duplicate id or
    /// foreign-key violation).
    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        &self,
        id: &str,
        session_id: &str,
        subject: &str,
        description: &str,
        status: &str,
        active_form: Option<&str>,
        owner: Option<&str>,
        metadata: &str,
        blocked_by: &[String],
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = chrono::Utc::now().to_rfc3339();
        let blocked_by_json = serde_json::to_string(blocked_by)?;
        conn.execute(
            "INSERT OR IGNORE INTO todos
             (id, session_id, title, status, description, created_at, updated_at,
              active_form, owner, metadata, blocked_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                session_id,
                subject,
                status,
                description,
                &now,
                &now,
                active_form,
                owner,
                metadata,
                &blocked_by_json
            ],
        )?;
        Ok(())
    }

    /// Fetches a single Task by `id` and `session_id`, returning `None`
    /// if it does not exist.
    ///
    /// Reads all 11 columns including the Task-model fields added by
    /// T-002.  Satisfies FR-014 (TaskGet output) at the storage layer.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_task(&self, id: &str, session_id: &str) -> Result<Option<TaskRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, session_id, title, status, description, created_at, updated_at,
                    active_form, owner, metadata, blocked_by
             FROM todos WHERE id = ?1 AND session_id = ?2",
        )?;
        let row = stmt
            .query_row(params![id, session_id], map_task_row)
            .optional()?;
        Ok(row)
    }

    /// Updates a Task row, setting any combination of the Task-model
    /// fields.
    ///
    /// This is the Task-layer replacement for [`update_task_simple`](Self::update_task_simple),
    /// supporting all columns including `active_form`, `owner`, `metadata`,
    /// and `blocked_by` (FR-013).
    ///
    /// The [`TaskUpdateParams`] struct uses `Option<Option<...>>` for
    /// `active_form` and `owner` to distinguish "don't change this
    /// field" (`None`) from "clear it to NULL" (`Some(None)`) from
    /// "set it to a value" (`Some(Some(...))`).  For `blocked_by`,
    /// `None` means "don't change" and `Some(slice)` means "replace
    /// the entire dependency list" - the `add_blocked_by` / `add_blocks`
    /// merge semantics are a tool-layer concern (T-008).
    ///
    /// # Returns
    ///
    /// `true` if a row was updated, `false` if no matching task was
    /// found.
    ///
    /// # Errors
    ///
    /// Returns an error if the SQL update fails.
    pub fn update_task(
        &self,
        id: &str,
        session_id: &str,
        params: &TaskUpdateParams<'_>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut sets: Vec<String> = vec!["updated_at = ?1".to_string()];
        let mut idx = 2u32;
        let mut vals: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(now)];

        if let Some(subject) = params.subject {
            sets.push(format!("title = ?{idx}"));
            vals.push(Box::new(subject.to_string()));
            idx += 1;
        }
        if let Some(status) = params.status {
            sets.push(format!("status = ?{idx}"));
            vals.push(Box::new(status.to_string()));
            idx += 1;
        }
        if let Some(description) = params.description {
            sets.push(format!("description = ?{idx}"));
            vals.push(Box::new(description.to_string()));
            idx += 1;
        }
        if let Some(active_form) = params.active_form {
            sets.push(format!("active_form = ?{idx}"));
            vals.push(Box::new(active_form.map(|s| s.to_string())));
            idx += 1;
        }
        if let Some(owner) = params.owner {
            sets.push(format!("owner = ?{idx}"));
            vals.push(Box::new(owner.map(|s| s.to_string())));
            idx += 1;
        }
        if let Some(metadata) = params.metadata {
            sets.push(format!("metadata = ?{idx}"));
            vals.push(Box::new(metadata.to_string()));
            idx += 1;
        }
        if let Some(blocked_by) = params.blocked_by {
            let json = serde_json::to_string(blocked_by)?;
            sets.push(format!("blocked_by = ?{idx}"));
            vals.push(Box::new(json));
            idx += 1;
        }

        // id and session_id placeholders
        let id_ph = format!("?{idx}");
        let sid_ph = format!("?{}", idx + 1);
        vals.push(Box::new(id.to_string()));
        vals.push(Box::new(session_id.to_string()));

        let sql = format!(
            "UPDATE todos SET {} WHERE id = {} AND session_id = {}",
            sets.join(", "),
            id_ph,
            sid_ph
        );
        let sql_params: Vec<&dyn rusqlite::types::ToSql> =
            vals.iter().map(std::convert::AsRef::as_ref).collect();
        let changed = conn.execute(&sql, sql_params.as_slice())?;
        Ok(changed > 0)
    }

    // -- Task DAG derivation (todo2tasks T-004) ---------------------

    /// Fetches a single Task with derived DAG fields (`blocks`, `is_blocked`,
    /// `is_available`) computed from the full session task set.
    ///
    /// Satisfies FR-005 (blocked status derivation) and FR-014 (TaskGet
    /// output with derived `blocks`) at the storage layer.
    ///
    /// Returns `None` if no task with the given `id` exists in `session_id`.
    pub fn get_task_view(&self, id: &str, session_id: &str) -> Result<Option<TaskView>> {
        let tasks = self.list_tasks(session_id, None)?;
        let dag = compute_task_dag(&tasks);
        let task = tasks.iter().find(|t| t.id == id);
        match task {
            Some(t) => {
                let derived = dag.get(&t.id).cloned().unwrap_or_default();
                Ok(Some(TaskView {
                    task: t.clone(),
                    derived,
                }))
            }
            None => Ok(None),
        }
    }

    /// Lists all Tasks for a session with derived DAG fields (`blocks`,
    /// `is_blocked`, `is_available`), ordered by `created_at`.
    ///
    /// Satisfies FR-005 and FR-015 (TaskList output with derived fields)
    /// at the storage layer.
    ///
    /// Pass `Some("pending")` etc. to filter, or `None` / `Some("all")`
    /// for all statuses.  The DAG is always computed from the **full**
    /// (unfiltered) task set so that `blocks` and `is_blocked` are
    /// correct regardless of the status filter.
    pub fn list_task_views(
        &self,
        session_id: &str,
        status_filter: Option<&str>,
    ) -> Result<Vec<TaskView>> {
        let all_tasks = self.list_tasks(session_id, None)?;
        let dag = compute_task_dag(&all_tasks);
        let filtered = match status_filter {
            Some(s) if s != "all" => all_tasks
                .iter()
                .filter(|t| t.status == s)
                .cloned()
                .collect::<Vec<_>>(),
            _ => all_tasks,
        };
        Ok(filtered
            .into_iter()
            .map(|t| {
                let derived = dag.get(&t.id).cloned().unwrap_or_default();
                TaskView { task: t, derived }
            })
            .collect())
    }

    // -- Durable Initiatives (jcodeport spec M8) --------------------------

    /// Inserts a new durable initiative.
    ///
    /// `milestones` is serialised to JSON into `milestones_json`.
    ///
    /// # Errors
    ///
    /// Fails when `id` is taken, also by another project, or when the database
    /// cannot be written.
    pub fn create_initiative(
        &self,
        id: &str,
        title: &str,
        description: &str,
        milestones: &[InitiativeMilestone],
        project: &str,
        session_id: &str,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let milestones_json = serde_json::to_string(milestones)?;
        conn.execute(
            "INSERT INTO initiatives (id, title, description, status, milestones_json, progress, project, session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'active', ?4, 0, ?5, ?6, ?7, ?7)",
            params![id, title, description, milestones_json, project, session_id, now],
        )
        .map_err(|e| {
            // The id is the only thing this insert can clash on.
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                anyhow::anyhow!(
                    "Initiative id '{id}' is already in use. Ids are shared by all projects on \
                     this computer. Choose a different id, for example with the project name in it."
                )
            } else {
                e.into()
            }
        })?;
        Ok(())
    }

    /// Fetches a single initiative by ID, scoped to `project`.
    pub fn get_initiative(&self, id: &str, project: &str) -> Result<Option<InitiativeRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, title, description, status, milestones_json, progress, project, session_id, created_at, updated_at, closed_at
             FROM initiatives WHERE id = ?1 AND project = ?2",
        )?;
        let row = stmt
            .query_row(params![id, project], initiative_from_row)
            .optional()?;
        Ok(row)
    }

    /// Lists initiatives for a project, optionally filtered by status.
    ///
    /// Pass `Some("active")` etc. to filter, or `None` / `Some("all")` for all.
    pub fn list_initiatives(
        &self,
        project: &str,
        status_filter: Option<&str>,
    ) -> Result<Vec<InitiativeRow>> {
        let conn = lock_conn_read!(self)?;
        let rows = match status_filter {
            Some(s) if s != "all" => {
                let mut stmt = conn.prepare_cached(
                    "SELECT id, title, description, status, milestones_json, progress, project, session_id, created_at, updated_at, closed_at
                     FROM initiatives WHERE project = ?1 AND status = ?2
                     ORDER BY created_at",
                )?;
                stmt.query_map(params![project, s], initiative_from_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
            _ => {
                let mut stmt = conn.prepare_cached(
                    "SELECT id, title, description, status, milestones_json, progress, project, session_id, created_at, updated_at, closed_at
                     FROM initiatives WHERE project = ?1
                     ORDER BY created_at",
                )?;
                stmt.query_map(params![project], initiative_from_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
        };
        Ok(rows)
    }

    /// Updates mutable initiative fields and/or status/closed_at.
    ///
    /// Returns `true` when a row was updated. `closed_at` is set automatically
    /// when `status` transitions to `completed` or `abandoned` and is cleared
    /// when the initiative re-opens (`active`/`paused`).
    #[allow(clippy::too_many_arguments)]
    pub fn update_initiative(
        &self,
        id: &str,
        project: &str,
        title: Option<&str>,
        description: Option<&str>,
        milestones: Option<&[InitiativeMilestone]>,
        progress: Option<u8>,
        status: Option<&str>,
        note: Option<&str>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        // Checkpoint notes are recorded in the `initiative_notes` JSON array
        // embedded in the description is *not* used - notes are appended to a
        // dedicated `settings` key instead so they never collide with the
        // human-readable description. Kept simple: ignore when None.
        let _ = note; // INTENTIONAL: parameter retained for API stability

        let now = Utc::now().to_rfc3339();
        // C-1: standardise on the explicit `idx`-counter placeholder scheme used
        // by `update_task`/`update_task_simple` instead of the magic `?NOW`
        // token plus `vals.len()` indexing.
        let mut sets: Vec<String> = vec!["updated_at = ?1".to_string()];
        let mut idx = 2u32;
        let mut vals: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(now.clone())];

        if let Some(t) = title {
            sets.push(format!("title = ?{idx}"));
            vals.push(Box::new(t.to_string()));
            idx += 1;
        }
        if let Some(d) = description {
            sets.push(format!("description = ?{idx}"));
            vals.push(Box::new(d.to_string()));
            idx += 1;
        }
        if let Some(m) = milestones {
            let mj = serde_json::to_string(m)?;
            sets.push(format!("milestones_json = ?{idx}"));
            vals.push(Box::new(mj));
            idx += 1;
        }
        if let Some(p) = progress {
            sets.push(format!("progress = ?{idx}"));
            vals.push(Box::new(i64::from(p)));
            idx += 1;
        }
        if let Some(s) = status {
            sets.push(format!("status = ?{idx}"));
            vals.push(Box::new(s.to_string()));
            idx += 1;
            if s == "completed" || s == "abandoned" {
                sets.push(format!("closed_at = ?{idx}"));
                vals.push(Box::new(now.clone()));
                idx += 1;
            } else {
                sets.push("closed_at = NULL".to_string());
            }
        }

        let id_ph = format!("?{idx}");
        vals.push(Box::new(id.to_string()));
        let proj_ph = format!("?{}", idx + 1);
        vals.push(Box::new(project.to_string()));

        let sql = format!(
            "UPDATE initiatives SET {} WHERE id = {} AND project = {}",
            sets.join(", "),
            id_ph,
            proj_ph
        );
        let params: Vec<&dyn rusqlite::types::ToSql> =
            vals.iter().map(std::convert::AsRef::as_ref).collect();
        let changed = conn.execute(&sql, params.as_slice())?;
        Ok(changed > 0)
    }

    // -- Trigger rules ------------------------------------------------

    /// Store a new trigger rule owned by `session_id` (FR-002), with its
    /// condition unseen (`last_state` false) and no claimed edges.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session that owns the rule.
    /// * `rule` - the rule; its `enabled` and `fired_at` seed those columns.
    ///
    /// # Errors
    ///
    /// Returns an error if the rule cannot be serialised or the insert fails
    /// (e.g. a duplicate id).
    pub fn insert_trigger_rule(
        &self,
        session_id: &str,
        rule: &codemason_types::trigger::TriggerRule,
    ) -> Result<()> {
        let rule_json = serde_json::to_string(rule).context("serialise trigger rule")?;
        let conn = lock_conn!(self)?;
        conn.execute(
            "INSERT INTO trigger_rules \
             (id, session_id, rule_json, enabled, fired_at, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                rule.id.as_str(),
                session_id,
                rule_json,
                i64::from(rule.enabled),
                rule.fired_at.map(|t| t.to_rfc3339()),
                rule.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Keep a display-only notice for `session_id` until the session is
    /// opened, dropping its oldest beyond [`SESSION_NOTICES_MAX`].
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn add_session_notice(&self, session_id: &str, message: &str) -> Result<()> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO session_notices (session_id, message, created_at) VALUES (?1, ?2, ?3)",
            params![session_id, message, chrono::Utc::now().to_rfc3339()],
        )?;
        tx.execute(
            "DELETE FROM session_notices WHERE session_id = ?1 AND id NOT IN \
             (SELECT id FROM session_notices WHERE session_id = ?1 ORDER BY id DESC LIMIT ?2)",
            params![session_id, SESSION_NOTICES_MAX as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remove and return `session_id`'s kept notices, oldest first. Taking
    /// is one transaction, so each notice is shown once even when two
    /// frontends open the session together.
    ///
    /// # Errors
    ///
    /// Returns an error if the read or the delete fails.
    pub fn take_session_notices(&self, session_id: &str) -> Result<Vec<String>> {
        let mut conn = lock_conn!(self)?;
        let tx = conn.transaction()?;
        let messages = {
            let mut stmt = tx.prepare_cached(
                "SELECT message FROM session_notices WHERE session_id = ?1 ORDER BY id",
            )?;
            stmt.query_map(params![session_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?
        };
        tx.execute(
            "DELETE FROM session_notices WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.commit()?;
        Ok(messages)
    }

    /// Store one drift check and return its id (FR-010), or `None` when its
    /// session no longer exists.
    ///
    /// A check runs in the background and may finish after its session was
    /// deleted. One statement tests and inserts, so no row can outlive the
    /// session (NFR-004).
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn add_drift_check(&self, check: &NewDriftCheck) -> Result<Option<i64>> {
        let conn = lock_conn!(self)?;
        let inserted = conn.execute(
            "INSERT INTO drift_checks (session_id, step, model, state, questions, answers, \
             drift_score, latency_ms, error, created_at) \
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10 \
             WHERE EXISTS (SELECT 1 FROM sessions WHERE id = ?1)",
            params![
                check.session_id,
                check.step,
                check.model,
                check.state,
                check.questions,
                check.answers,
                check.drift_score,
                check.latency_ms,
                check.error,
                chrono::Utc::now().to_rfc3339(),
            ],
        )?;
        Ok((inserted > 0).then(|| conn.last_insert_rowid()))
    }

    /// The newest `limit` drift checks of `session_id`, newest first.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn recent_drift_checks(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<DriftCheckRow>> {
        let conn = lock_conn!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "{DRIFT_CHECK_SELECT} WHERE session_id = ?1 ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = stmt
            .query_map(params![session_id, limit as i64], drift_check_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Totals over every session's drift checks (FR-012).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn drift_check_counts(&self) -> Result<DriftCheckCounts> {
        let conn = lock_conn!(self)?;
        let counts = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(error IS NOT NULL), 0), \
             COALESCE(SUM(label IS NOT NULL), 0) FROM drift_checks",
            [],
            |r| {
                Ok(DriftCheckCounts {
                    total: r.get(0)?,
                    failed: r.get(1)?,
                    labelled: r.get(2)?,
                })
            },
        )?;
        Ok(counts)
    }

    /// Set `label` on the newest successful drift check of `session_id`,
    /// replacing an earlier label (FR-013). Returns `false` when the session
    /// has no successful check.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails.
    pub fn label_latest_drift_check(&self, session_id: &str, label: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE drift_checks SET label = ?2 WHERE id = (SELECT MAX(id) FROM drift_checks \
             WHERE session_id = ?1 AND error IS NULL AND answers IS NOT NULL)",
            params![session_id, label],
        )?;
        Ok(changed > 0)
    }

    /// Every labelled drift check of every session, oldest first (FR-013).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn labelled_drift_checks(&self) -> Result<Vec<DriftCheckRow>> {
        let conn = lock_conn!(self)?;
        let mut stmt = conn.prepare_cached(&format!(
            "{DRIFT_CHECK_SELECT} WHERE label IS NOT NULL ORDER BY id"
        ))?;
        let rows = stmt
            .query_map([], drift_check_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every stored trigger rule, oldest first (FR-002).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored rule does not parse.
    pub fn list_trigger_rules(&self) -> Result<Vec<TriggerRuleRow>> {
        self.query_trigger_rules(None)
    }

    /// The trigger rules owned by `session_id`, oldest first (FR-002).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or a stored rule does not parse.
    pub fn list_trigger_rules_for(&self, session_id: &str) -> Result<Vec<TriggerRuleRow>> {
        self.query_trigger_rules(Some(session_id))
    }

    /// Shared body of [`Self::list_trigger_rules`] and
    /// [`Self::list_trigger_rules_for`].
    fn query_trigger_rules(&self, session_id: Option<&str>) -> Result<Vec<TriggerRuleRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT session_id, rule_json, enabled, fired_at, last_state, edge_seq, \
             fingerprint FROM trigger_rules WHERE ?1 IS NULL OR session_id = ?1 \
             ORDER BY created_at, id",
        )?;
        let raw = stmt
            .query_map(params![session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raw.into_iter()
            .map(
                |(session_id, rule_json, enabled, fired_at, last_state, edge_seq, fingerprint)| {
                    let mut rule: codemason_types::trigger::TriggerRule =
                        serde_json::from_str(&rule_json).context("parse stored trigger rule")?;
                    rule.enabled = enabled != 0;
                    rule.fired_at = fired_at
                        .as_deref()
                        .map(DateTime::parse_from_rfc3339)
                        .transpose()
                        .context("parse trigger rule fired_at")?
                        .map(|t| t.with_timezone(&Utc));
                    Ok(TriggerRuleRow {
                        session_id,
                        rule,
                        last_state: last_state != 0,
                        edge_seq: u64::try_from(edge_seq).unwrap_or_default(),
                        fingerprint,
                    })
                },
            )
            .collect()
    }

    /// How many trigger rules `session_id` owns (for `trigger.max_rules`).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn count_trigger_rules_for(&self, session_id: &str) -> Result<usize> {
        let conn = lock_conn_read!(self)?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM trigger_rules WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or_default())
    }

    /// Enable or disable a trigger rule.
    ///
    /// # Returns
    ///
    /// `false` when no rule has `rule_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_trigger_rule_enabled(&self, rule_id: &str, enabled: bool) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE trigger_rules SET enabled = ?1 WHERE id = ?2",
            params![i64::from(enabled), rule_id],
        )?;
        Ok(changed == 1)
    }

    /// Delete a trigger rule.
    ///
    /// # Returns
    ///
    /// `false` when no rule has `rule_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn delete_trigger_rule(&self, rule_id: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute("DELETE FROM trigger_rules WHERE id = ?1", params![rule_id])?;
        Ok(changed == 1)
    }

    /// Clear a rule's matched state once its condition is false again.
    ///
    /// A compare-and-set on `edge_seq`, like [`Self::claim_trigger_fire`]: a
    /// poller holding a snapshot from before another poller claimed a new
    /// edge cannot reset that edge's state and so make it fire twice.
    ///
    /// # Arguments
    ///
    /// * `rule_id` - the rule.
    /// * `expected_edge_seq` - the `edge_seq` the poller read.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn clear_trigger_rule_state(&self, rule_id: &str, expected_edge_seq: u64) -> Result<bool> {
        let expected = i64::try_from(expected_edge_seq).context("edge sequence out of range")?;
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE trigger_rules SET last_state = 0 WHERE id = ?1 AND edge_seq = ?2",
            params![rule_id, expected],
        )?;
        Ok(changed == 1)
    }

    /// Replace a `changes` condition's baseline (`None` clears it), only if
    /// it is still `expected`.
    ///
    /// A compare-and-set, so a slow poller cannot overwrite a newer baseline
    /// with the one it computed from an older read.
    ///
    /// # Arguments
    ///
    /// * `rule_id` - the rule.
    /// * `expected` - the baseline the poller read.
    /// * `fingerprint` - the new baseline.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_trigger_rule_fingerprint(
        &self,
        rule_id: &str,
        expected: Option<&str>,
        fingerprint: Option<&str>,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE trigger_rules SET fingerprint = ?1 WHERE id = ?2 AND fingerprint IS ?3",
            params![fingerprint, rule_id, expected],
        )?;
        Ok(changed == 1)
    }

    /// Claim the fire of the rule's next false-to-true edge.
    ///
    /// A compare-and-set on `edge_seq`: it succeeds only while the stored
    /// sequence is still `expected_edge_seq`, so two pollers sharing this
    /// database (the TUI and the GUI) can never both fire one edge, and only
    /// while the rule is still enabled, so a rule disabled during evaluation
    /// does not fire from a stale snapshot. A
    /// successful claim advances the sequence, records the condition as true
    /// and the fire time, and disables the rule when `disable` (fire-once).
    ///
    /// # Returns
    ///
    /// `true` when this caller won the claim.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn claim_trigger_fire(
        &self,
        rule_id: &str,
        expected_edge_seq: u64,
        fired_at: DateTime<Utc>,
        disable: bool,
    ) -> Result<bool> {
        let expected = i64::try_from(expected_edge_seq).context("edge sequence out of range")?;
        let conn = lock_conn!(self)?;
        let changed = conn.execute(
            "UPDATE trigger_rules SET edge_seq = edge_seq + 1, last_state = 1, \
             fired_at = ?1, enabled = CASE WHEN ?2 THEN 0 ELSE enabled END \
             WHERE id = ?3 AND edge_seq = ?4 AND enabled = 1",
            params![fired_at.to_rfc3339(), disable, rule_id, expected],
        )?;
        Ok(changed == 1)
    }

    // -- Structured Memory CRUD --------------------------------------

    /// Inserts a new structured memory with category, tags, and confidence.
    ///
    /// `project` is the directory the memory was recorded in and `project_id`
    /// the project it belongs to ([`Self::memory_scope`]); the id is what the
    /// scoped reads match, so every session in the same checkout - worktree or
    /// not, and after a restart - shares one memory set.
    ///
    /// Returns the auto-generated row ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails (e.g., invalid category).
    #[allow(clippy::too_many_arguments)]
    pub fn create_memory(
        &self,
        content: &str,
        category: &str,
        source: &str,
        confidence: f64,
        project: &str,
        project_id: &str,
        session_id: &str,
        tags: &[String],
    ) -> Result<i64> {
        let mut conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();

        // C-3: the memory insert, tag rows, and FTS insert must commit together
        // so a mid-write failure cannot leave the FTS index out of sync with the
        // base table.
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO memories (content, category, source, confidence, project, project_id, session_id, created_at, updated_at, access_count, last_accessed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, 0, ?8)",
            params![content, category, source, confidence, project, project_id, session_id, now],
        )?;

        let id = tx.last_insert_rowid();

        for tag in tags {
            tx.execute(
                "INSERT OR IGNORE INTO memory_tags (memory_id, tag) VALUES (?1, ?2)",
                params![id, tag],
            )?;
        }

        tx.commit()?;
        Ok(id)
    }

    /// The scope structured memories are read and written in for `directory`:
    /// the id of the project the directory belongs to.
    ///
    /// A session with its own git worktree runs in a directory of its own
    /// (`.../worktrees/<project>-<id prefix>/<branch>`), so keying a memory by
    /// the session's directory made the store look empty to the next session and
    /// after every restart. The project id is the same for every session in the
    /// same checkout, worktree or not.
    ///
    /// A directory no project can be resolved for keeps an empty project id, so
    /// the scope is the directory alone - the legacy key, and the only one a
    /// memory recorded outside every project has. The resolution failure is
    /// logged rather than swallowed, because the resulting scope is narrower
    /// than the caller asked for.
    pub fn memory_scope(&self, directory: &Path) -> MemoryScope {
        let full = directory.to_string_lossy().to_string();
        match self.project_id_for_directory(&full) {
            Ok(project_id) => MemoryScope {
                project_id,
                directory: directory.to_path_buf(),
            },
            Err(e) => {
                tracing::warn!(
                    directory = %directory.display(),
                    error = %e,
                    "structured-memory project resolution failed; scoping to the directory alone"
                );
                MemoryScope {
                    project_id: String::new(),
                    directory: directory.to_path_buf(),
                }
            }
        }
    }

    /// [`Self::memory_scope`] for a session: the project its session row names,
    /// else what its directory resolves to.
    ///
    /// The session row is the stronger evidence - it is the project the session
    /// was created in, whether or not its working directory has moved since -
    /// and it is what a sub-agent session (which has no row of its own) falls
    /// back from.
    pub fn memory_scope_for_session(&self, session_id: &str, directory: &Path) -> MemoryScope {
        match self.session_project_id(session_id) {
            Ok(Some(project_id)) if !project_id.is_empty() => MemoryScope {
                project_id,
                directory: directory.to_path_buf(),
            },
            Ok(_) => self.memory_scope(directory),
            Err(e) => {
                tracing::warn!(
                    session_id,
                    error = %e,
                    "session project lookup failed; resolving the memory scope from the directory"
                );
                self.memory_scope(directory)
            }
        }
    }

    /// Retrieves a single structured memory by ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_memory(&self, id: i64) -> Result<Option<MemoryRow>> {
        let conn = lock_conn_read!(self)?;
        let row = conn
            .query_row(
                &format!("SELECT {SQL_MEMORY_COLUMNS} FROM memories WHERE id = ?1"),
                params![id],
                memory_row_from_sql,
            )
            .optional()?;
        Ok(row)
    }

    /// Retrieves tags for a structured memory.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_memory_tags(&self, memory_id: i64) -> Result<Vec<String>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt =
            conn.prepare_cached("SELECT tag FROM memory_tags WHERE memory_id = ?1 ORDER BY tag")?;
        let tags: Vec<String> = stmt
            .query_map(params![memory_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tags)
    }

    /// M-002: retrieve tags for a specific set of memory IDs in a single
    /// batched query, replacing the N+1 `get_memory_tags` pattern at hot call
    /// sites. Returns a `memory_id -> tags` map (only entries with at least one
    /// tag are present).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_memory_tags_batched(&self, memory_ids: &[i64]) -> Result<HashMap<i64, Vec<String>>> {
        if memory_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = lock_conn_read!(self)?;
        // Build a dynamic `IN (?1, ?2, ...)` clause.
        let placeholders: Vec<String> = (1..=memory_ids.len()).map(|i| format!("?{i}")).collect();
        let sql = format!(
            "SELECT memory_id, tag FROM memory_tags WHERE memory_id IN ({}) ORDER BY memory_id, tag",
            placeholders.join(", ")
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> = memory_ids
            .iter()
            .map(|id| id as &dyn rusqlite::ToSql)
            .collect();
        let mut map: HashMap<i64, Vec<String>> = HashMap::new();
        let rows = stmt.query_map(params.as_slice(), |row| {
            let memory_id: i64 = row.get(0)?;
            let tag: String = row.get(1)?;
            Ok((memory_id, tag))
        })?;
        for (id, tag) in rows.flatten() {
            map.entry(id).or_default().push(tag);
        }
        Ok(map)
    }

    /// Retrieves tags for all structured memories in a single query (FR-010).
    ///
    /// Returns a map of `memory_id -> tags`.  This avoids issuing one SQLite
    /// query per memory row during visualisation generation, replacing N
    /// queries with one.
    ///
    /// Rows that fail to deserialize are silently skipped - tags are
    /// denormalized data and a partial row is preferable to failing the
    /// entire query.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn get_all_memory_tags(&self) -> Result<std::collections::HashMap<i64, Vec<String>>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt =
            conn.prepare_cached("SELECT memory_id, tag FROM memory_tags ORDER BY memory_id, tag")?;
        let mut map: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
        let rows = stmt.query_map([], |row| {
            let memory_id: i64 = row.get(0)?;
            let tag: String = row.get(1)?;
            Ok((memory_id, tag))
        })?;
        // `flatten()` silently skips rows where the closure returned Err;
        // this is intentional (see doc comment above).
        for (id, tag) in rows.flatten() {
            map.entry(id).or_default().push(tag);
        }
        Ok(map)
    }

    /// Searches structured memories by keyword, optionally filtered by
    /// categories, tags, and minimum confidence.
    ///
    /// Returns the most recently updated/highest-confidence matches first.
    /// Increments `access_count` and updates `last_accessed` for returned results.
    ///
    /// The agent-facing `memory_recall` tool does **not** use this: it calls
    /// [`Self::search_memories_in_scope`], because an unscoped search let a
    /// session read another checkout's notes. This remains the across-everything
    /// query - used by cross-project recall and by the HTTP `/memory/search`
    /// route (which carries no project notion). The extraction engine's
    /// duplicate check does not use it either: it searches within the project
    /// ([`Self::search_memories_in_scope`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn search_memories(
        &self,
        query: &str,
        categories: Option<&[String]>,
        tags: Option<&[String]>,
        limit: usize,
        min_confidence: f64,
    ) -> Result<Vec<MemoryRow>> {
        self.search_within(None, query, categories, tags, limit, min_confidence)
    }

    /// Search structured memories scoped to one project.
    ///
    /// [`Self::search_memories`] has no project predicate at all, so the
    /// agent-facing `memory_recall` tool returned every project's notes: a
    /// session in one checkout could read and quote memories recorded in
    /// another. `memory.cross_project.enabled` (default `false`) was accepted,
    /// documented and read by nothing; it is consulted here, so the default now
    /// means "this project only" and enabling it opts into the old
    /// across-everything behaviour.
    ///
    /// The scope is the one [`Self::memory_scope`] resolves for the session's
    /// directory: the project the session belongs to, plus the directory keys
    /// rows written by an earlier release carry (see [`MemoryScope`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn search_memories_in_scope(
        &self,
        scope: &MemoryScope,
        query: &str,
        categories: Option<&[String]>,
        tags: Option<&[String]>,
        limit: usize,
        min_confidence: f64,
        cross_project: bool,
    ) -> Result<Vec<MemoryRow>> {
        if cross_project {
            return self.search_memories(query, categories, tags, limit, min_confidence);
        }
        self.search_within(Some(scope), query, categories, tags, limit, min_confidence)
    }

    /// [`Self::search_memories`] with an optional project predicate.
    ///
    /// `None` means "no project filter" and is exactly
    /// [`Self::search_memories`].
    fn search_within(
        &self,
        scope: Option<&MemoryScope>,
        query: &str,
        categories: Option<&[String]>,
        tags: Option<&[String]>,
        limit: usize,
        min_confidence: f64,
    ) -> Result<Vec<MemoryRow>> {
        let rows: Vec<MemoryRow> = {
            let conn = lock_conn_read!(self)?;

            let terms: Vec<String> = query
                .split_whitespace()
                .filter(|s| !s.is_empty())
                .map(|term| term.to_ascii_lowercase())
                .collect();

            if terms.is_empty() {
                return Ok(Vec::new());
            }

            let mut sql = format!("SELECT {SQL_MEMORY_COLUMNS} FROM memories e WHERE 1=1");
            let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
            let mut param_index = 1;

            if let Some(scope) = scope {
                let (clause, scope_params) = scope.sql_clause(param_index);
                param_index += scope_params.len();
                sql.push_str(&format!(" AND {clause}"));
                params_vec.extend(scope_params);
            }

            if let Some(cats) = categories
                && !cats.is_empty()
            {
                let placeholders: Vec<String> =
                    (0..cats.len()).map(|_| format!("?{param_index}")).collect();
                sql.push_str(&format!(" AND e.category IN ({})", placeholders.join(", ")));
                for cat in cats {
                    params_vec.push(Box::new(cat.clone()));
                    param_index += 1;
                }
            }

            for term in &terms {
                sql.push_str(&format!(" AND LOWER(e.content) LIKE ?{param_index}"));
                params_vec.push(Box::new(format!("%{term}%")));
                param_index += 1;
            }

            sql.push_str(&format!(" AND e.confidence >= ?{param_index}"));
            params_vec.push(Box::new(min_confidence));
            param_index += 1;

            if let Some(tags) = tags
                && !tags.is_empty()
            {
                let tag_count = tags.len();
                let placeholders: Vec<String> =
                    (0..tags.len()).map(|_| format!("?{param_index}")).collect();
                sql.push_str(&format!(
                    " AND e.id IN (SELECT memory_id FROM memory_tags WHERE tag IN ({}) GROUP BY memory_id HAVING COUNT(DISTINCT tag) = {tag_count})",
                    placeholders.join(", ")
                ));
                for tag in tags {
                    params_vec.push(Box::new(tag.clone()));
                    param_index += 1;
                }
            }

            sql.push_str(&format!(
                " ORDER BY e.updated_at DESC, e.confidence DESC LIMIT ?{param_index}"
            ));
            params_vec.push(Box::new(limit as i64));

            let param_refs: Vec<&dyn rusqlite::types::ToSql> =
                params_vec.iter().map(std::convert::AsRef::as_ref).collect();

            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.query_map(param_refs.as_slice(), memory_row_from_sql)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        self.bump_memory_access_counts(&rows)?;
        Ok(rows)
    }

    /// Increment the access counter of every returned memory.
    ///
    /// Runs after the read lock is released: on an in-memory database the read
    /// path falls back to the writer connection, so a nested `lock_conn!` while
    /// the read guard is still held would deadlock the same `Mutex`.
    fn bump_memory_access_counts(&self, rows: &[MemoryRow]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let conn = lock_conn!(self)?;
        for row in rows {
            let now = Utc::now().to_rfc3339();
            // ANTIPAT D-1: a failed counter update was discarded with `let _ =`,
            // contradicting `increment_memory_access`, which propagates `?`. Log
            // the cause so a broken access counter is diagnosable, without
            // failing the whole search for a best-effort bookkeeping write.
            if let Err(e) = conn.execute(
                "UPDATE memories SET access_count = access_count + 1, last_accessed = ?1 WHERE id = ?2",
                params![now, row.id],
            ) {
                tracing::warn!(error = %e, memory_id = %row.id, "memory access-count bump failed");
            }
        }
        Ok(())
    }

    /// Lists recent structured memories for a project, ordered by recency
    /// and confidence.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_memories(&self, project: &str, limit: usize) -> Result<Vec<MemoryRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            &format!("SELECT {SQL_MEMORY_COLUMNS} FROM memories WHERE project = ?1 ORDER BY updated_at DESC, confidence DESC LIMIT ?2"),
        )?;
        let rows = stmt
            .query_map(params![project, limit as i64], memory_row_from_sql)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Deletes a structured memory by ID (cascades to tags and FTS).
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn delete_memory(&self, id: i64) -> Result<bool> {
        let conn = lock_conn!(self)?;

        let affected = conn.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    /// Deletes structured memories matching filter criteria.
    ///
    /// At least one filter criterion must be provided (safety).
    ///
    /// # Errors
    ///
    /// Returns an error if no criteria are provided or the delete fails.
    pub fn delete_memories_by_filter(
        &self,
        older_than_days: Option<u32>,
        max_confidence: Option<f64>,
        category: Option<&str>,
        tags: Option<&[String]>,
    ) -> Result<usize> {
        if older_than_days.is_none()
            && max_confidence.is_none()
            && category.is_none()
            && tags.is_none_or(<[std::string::String]>::is_empty)
        {
            anyhow::bail!("At least one filter criterion is required to delete memories");
        }

        let conn = lock_conn!(self)?;
        // SEC-049: `older_than_days` is attacker-controlled; use the fallible
        // chrono constructors so an out-of-range retention window returns an
        // error instead of panicking inside the subtraction.
        let cutoff = older_than_days
            .map(|days| -> Result<String> {
                let duration = chrono::Duration::try_days(i64::from(days))
                    .context("memory retention duration out of range")?;
                let dt = Utc::now()
                    .checked_sub_signed(duration)
                    .context("memory retention cutoff out of range")?;
                Ok(dt.to_rfc3339())
            })
            .transpose()?;

        // Build a subquery to find IDs to delete.
        let mut conditions = Vec::new();
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let mut param_idx = 1;

        if let Some(ref cutoff) = cutoff {
            conditions.push(format!("updated_at < ?{param_idx}"));
            params_vec.push(Box::new(cutoff.clone()));
            param_idx += 1;
        }
        if let Some(max_conf) = max_confidence {
            conditions.push(format!("confidence <= ?{param_idx}"));
            params_vec.push(Box::new(max_conf));
            param_idx += 1;
        }
        if let Some(cat) = category {
            conditions.push(format!("category = ?{param_idx}"));
            params_vec.push(Box::new(cat.to_string()));
            param_idx += 1;
        }
        if let Some(tags) = tags
            && !tags.is_empty()
        {
            let placeholders: Vec<String> = (0..tags.len())
                .map(|i| format!("?{}", param_idx + i))
                .collect();
            conditions.push(format!(
                "id IN (SELECT memory_id FROM memory_tags WHERE tag IN ({}) GROUP BY memory_id)",
                placeholders.join(", ")
            ));
            for tag in tags {
                params_vec.push(Box::new(tag.clone()));
            }
        }

        let where_clause = conditions.join(" AND ");
        let sql = format!("DELETE FROM memories WHERE {where_clause}");

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();

        // SQLITE T-03/T-11: one set-based DELETE, so the statement count does
        // not grow with the number of memories deleted.
        let deleted = conn.execute(&sql, param_refs.as_slice())?;

        Ok(deleted)
    }

    /// Deletes every structured memory in a project's scope.
    ///
    /// The scope is the one [`Self::memory_scope`] resolves for a session's
    /// directory (see [`MemoryScope`]), so a clear in one session removes the
    /// project's memories and nothing else.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn clear_memories_in_scope(&self, scope: &MemoryScope) -> Result<usize> {
        let (clause, params_vec) = scope.sql_clause(1);
        let conn = lock_conn!(self)?;

        // One statement for the whole set: the per-id loop this replaced did
        // two statements per memory. There is no FTS index over `memories` to
        // keep in step (SQLITE T-03 dropped it), so the base DELETE is the
        // complete operation.
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let deleted = conn.execute(
            &format!("DELETE FROM memories WHERE {clause}"),
            param_refs.as_slice(),
        )?;

        Ok(deleted)
    }

    /// Deletes a structured memory by ID, only if it is in this scope.
    ///
    /// [`Self::delete_memory`] has no project predicate, so a session in one
    /// checkout could delete a memory recorded in an unrelated one. The
    /// agent-facing `memory_forget` tool calls this instead unless the operator
    /// has set `memory.cross_project.enabled` *and* the call passes
    /// `cross_project: true`, so deletion is
    /// confined to the same rows [`Self::search_memories_in_scope`] would
    /// have shown the session - including the pre-fix rows that carry an empty
    /// `project` key, which a session can recall and must therefore be able to
    /// remove.
    ///
    /// Returns `false` both for an id that does not exist and for one that
    /// belongs to another project; a caller that needs to tell those apart
    /// reads the row with [`Self::get_memory`] first.
    ///
    /// # Errors
    ///
    /// Returns an error if the delete fails.
    pub fn delete_memory_in_scope(&self, id: i64, scope: &MemoryScope) -> Result<bool> {
        // The predicate numbers its placeholders from `?2`, because `?1` is the
        // id this delete is for.
        let (clause, scope_params) = scope.sql_clause(2);
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(id)];
        params_vec.extend(scope_params);
        let sql = format!("DELETE FROM memories WHERE id = ?1 AND {clause}");

        let conn = lock_conn!(self)?;
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let deleted = conn.execute(&sql, param_refs.as_slice())?;
        Ok(deleted > 0)
    }

    /// Deletes structured memories matching filter criteria, only within this
    /// scope.
    ///
    /// The scoped sibling of [`Self::delete_memories_by_filter`], for the same
    /// reason as [`Self::delete_memory_in_scope`]: a filtered delete with no
    /// project predicate erased matching notes from every checkout, so
    /// `memory_forget({"category": "fact"})` in one repository cleared them all.
    ///
    /// # Errors
    ///
    /// Returns an error if no criteria are provided or the delete fails.
    pub fn delete_memories_by_filter_in_scope(
        &self,
        scope: &MemoryScope,
        older_than_days: Option<u32>,
        max_confidence: Option<f64>,
        category: Option<&str>,
        tags: Option<&[String]>,
    ) -> Result<usize> {
        if older_than_days.is_none()
            && max_confidence.is_none()
            && category.is_none()
            && tags.is_none_or(<[std::string::String]>::is_empty)
        {
            anyhow::bail!("At least one filter criterion is required to delete memories");
        }

        // SEC-049: `older_than_days` is attacker-controlled; the fallible
        // chrono constructors keep an out-of-range window an error rather
        // than a panic inside the subtraction.
        let cutoff = older_than_days
            .map(|days| -> Result<String> {
                let duration = chrono::Duration::try_days(i64::from(days))
                    .context("memory retention duration out of range")?;
                let dt = Utc::now()
                    .checked_sub_signed(duration)
                    .context("memory retention cutoff out of range")?;
                Ok(dt.to_rfc3339())
            })
            .transpose()?;

        let (scope_clause, scope_params) = scope.sql_clause(1);

        let mut conditions = vec![scope_clause];
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
        let mut param_idx = params_vec.len() + 1;

        if let Some(ref cutoff) = cutoff {
            conditions.push(format!("updated_at < ?{param_idx}"));
            params_vec.push(Box::new(cutoff.clone()));
            param_idx += 1;
        }
        if let Some(max_conf) = max_confidence {
            conditions.push(format!("confidence <= ?{param_idx}"));
            params_vec.push(Box::new(max_conf));
            param_idx += 1;
        }
        if let Some(cat) = category {
            conditions.push(format!("category = ?{param_idx}"));
            params_vec.push(Box::new(cat.to_string()));
            param_idx += 1;
        }
        if let Some(tags) = tags
            && !tags.is_empty()
        {
            let placeholders: Vec<String> = (0..tags.len())
                .map(|i| format!("?{}", param_idx + i))
                .collect();
            conditions.push(format!(
                "id IN (SELECT memory_id FROM memory_tags WHERE tag IN ({}) GROUP BY memory_id)",
                placeholders.join(", ")
            ));
            for tag in tags {
                params_vec.push(Box::new(tag.clone()));
            }
        }

        let conn = lock_conn!(self)?;
        let sql = format!("DELETE FROM memories WHERE {}", conditions.join(" AND "));
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let deleted = conn.execute(&sql, param_refs.as_slice())?;
        Ok(deleted)
    }

    /// Updates the confidence score of a memory.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn update_memory_confidence(&self, id: i64, confidence: f64) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let affected = conn.execute(
            "UPDATE memories SET confidence = ?1, updated_at = ?2 WHERE id = ?3",
            params![confidence, now, id],
        )?;
        Ok(affected > 0)
    }

    /// Increments the access count and updates `last_accessed` for a memory.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn increment_memory_access(&self, id: i64) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let affected = conn.execute(
            "UPDATE memories SET access_count = access_count + 1, last_accessed = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(affected > 0)
    }

    /// Counts the total number of structured memories.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn count_memories(&self) -> Result<u64> {
        let conn = lock_conn_read!(self)?;
        let count: u64 = conn.query_row("SELECT COUNT(*) FROM memories", [], |row| {
            let n: i64 = row.get(0)?;
            Ok(n as u64)
        })?;
        Ok(count)
    }

    /// Counts structured memories in a project's scope.
    ///
    /// The scope is the one [`Self::memory_scope`] resolves for a session's
    /// directory: the project the session belongs to, plus the directory keys
    /// rows written by an earlier release carry (see [`MemoryScope`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn count_memories_in_scope(&self, scope: &MemoryScope) -> Result<u64> {
        let (clause, params_vec) = scope.sql_clause(1);
        let conn = lock_conn_read!(self)?;
        let sql = format!("SELECT COUNT(*) FROM memories WHERE {clause}");
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let count: i64 = conn.query_row(&sql, param_refs.as_slice(), |row| row.get(0))?;
        Ok(count.max(0).cast_unsigned())
    }

    /// Lists structured memories in a project's scope, most recently updated
    /// first.
    ///
    /// The scope is the one [`Self::memory_scope`] resolves for a session's
    /// directory: the project the session belongs to, plus the directory keys
    /// rows written by an earlier release carry (see [`MemoryScope`]).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_memories_in_scope(
        &self,
        scope: &MemoryScope,
        limit: usize,
    ) -> Result<Vec<MemoryRow>> {
        let (clause, mut params_vec) = scope.sql_clause(1);
        let limit_index = params_vec.len() + 1;
        params_vec.push(Box::new(limit as i64));
        let conn = lock_conn_read!(self)?;
        let sql = format!(
            "SELECT {SQL_MEMORY_COLUMNS} FROM memories WHERE {clause} \
             ORDER BY updated_at DESC, confidence DESC LIMIT ?{limit_index}"
        );
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), memory_row_from_sql)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// List all structured memories across every project.
    ///
    /// Returns entries ordered by most recently updated first, limited to the
    /// requested number. This is used by UI panels that need to surface every
    /// stored memory regardless of project scope.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_all_memories(&self, limit: usize) -> Result<Vec<MemoryRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            &format!("SELECT {SQL_MEMORY_COLUMNS} FROM memories ORDER BY updated_at DESC, confidence DESC LIMIT ?1"),
        )?;
        let rows = stmt
            .query_map(params![limit as i64], memory_row_from_sql)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Updates the content of a memory.
    ///
    /// This writes whichever row holds `id` now. A caller that read the row
    /// earlier and must not write a different one uses
    /// [`Storage::update_memory_content_if_unchanged`] with the
    /// [`MemoryIdentity`] it read.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn update_memory_content(&self, id: i64, content: &str) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let affected = conn.execute(
            "UPDATE memories SET content = ?1, updated_at = ?2 WHERE id = ?3",
            params![content, now, id],
        )?;
        Ok(affected > 0)
    }

    /// Updates the content of a memory, but only while the row is still the one
    /// `identity` names.
    ///
    /// `memories.id` is a plain `INTEGER PRIMARY KEY`, so SQLite hands a deleted
    /// row's id to the next insert. A reader that held only the id would then
    /// write the replacement - which may belong to another project - instead of
    /// reporting that the memory it read is gone. Matching the creation stamp
    /// and the project scope in the same statement that writes makes that
    /// impossible to race: either the row is unchanged since it was read and the
    /// write lands, or nothing is written at all.
    ///
    /// # Arguments
    ///
    /// * `identity` - the row as the caller read it.
    /// * `content` - the text to store.
    ///
    /// # Returns
    ///
    /// `true` when the row was written; `false` when no row matches the
    /// identity, so the memory was deleted or its id now names a replacement.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn update_memory_content_if_unchanged(
        &self,
        identity: &MemoryIdentity,
        content: &str,
    ) -> Result<bool> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        let affected = conn.execute(
            "UPDATE memories SET content = ?1, updated_at = ?2
             WHERE id = ?3 AND created_at = ?4 AND project_id = ?5",
            params![
                content,
                now,
                identity.id,
                identity.created_at,
                identity.project_id
            ],
        )?;
        Ok(affected > 0)
    }

    /// Sets the tags for a memory, replacing any existing tags.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub fn set_memory_tags(&self, memory_id: i64, tags: &[String]) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "DELETE FROM memory_tags WHERE memory_id = ?1",
            params![memory_id],
        )?;
        for tag in tags {
            conn.execute(
                "INSERT INTO memory_tags (memory_id, tag) VALUES (?1, ?2)",
                params![memory_id, tag],
            )?;
        }
        Ok(())
    }

    // -- Knowledge Graph CRUD --------------------------------------------

    /// Insert or update a knowledge graph entity.
    ///
    /// If an entity with the same `name` and `entity_type` already exists,
    /// its `mention_count` is incremented and `updated_at` is refreshed.
    /// Otherwise, a new entity is created.
    ///
    /// Returns the entity's row ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert/upsert fails.
    pub fn upsert_entity(
        &self,
        name: &str,
        entity_type: &str,
        first_memory_id: i64,
    ) -> Result<i64> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();

        // Try to find existing entity.
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM kg_entities WHERE name = ?1 AND entity_type = ?2",
                params![name, entity_type],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(id) = existing {
            // Increment mention count and update timestamp.
            conn.execute(
                        "UPDATE kg_entities SET mention_count = mention_count + 1, updated_at = ?1 WHERE id = ?2",
                        params![now, id],
                    )?;
            Ok(id)
        } else {
            // Insert new entity.
            conn.execute(
                        "INSERT INTO kg_entities (name, entity_type, mention_count, first_memory_id, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5)",
                        params![name, entity_type, first_memory_id, now, now],
                    )?;
            Ok(conn.last_insert_rowid())
        }
    }

    /// Create a relationship between two entities.
    ///
    /// If a relationship with the same source, target, and type already exists,
    /// the confidence is updated to the maximum of the existing and new values.
    ///
    /// # Errors
    ///
    /// Returns an error if the insert fails.
    pub fn create_relationship(
        &self,
        source_id: i64,
        target_id: i64,
        relation_type: &str,
        confidence: f64,
        source_memory_id: Option<i64>,
    ) -> Result<i64> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();

        // Use INSERT OR REPLACE to handle uniqueness constraint.
        conn.execute(
                    "INSERT INTO kg_relationships (source_id, target_id, relation_type, confidence, source_memory_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(source_id, target_id, relation_type) DO UPDATE SET confidence = MAX(confidence, ?4)",
                    params![source_id, target_id, relation_type, confidence, source_memory_id, now],
                )?;
        Ok(conn.last_insert_rowid())
    }

    /// List all knowledge graph entities, ordered by descending mention count.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_entities(&self) -> Result<Vec<KgEntityRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, entity_type, mention_count, created_at, updated_at FROM kg_entities ORDER BY mention_count DESC",
        )?;
        let entities = stmt
            .query_map([], |row| {
                Ok(KgEntityRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    entity_type: row.get(2)?,
                    mention_count: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(entities)
    }

    /// List all knowledge graph relationships, ordered by descending confidence.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn list_relationships(&self) -> Result<Vec<KgRelationshipRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, source_id, target_id, relation_type, confidence, source_memory_id, created_at FROM kg_relationships ORDER BY confidence DESC",
        )?;
        let relationships = stmt
            .query_map([], |row| {
                Ok(KgRelationshipRow {
                    id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    relation_type: row.get(3)?,
                    confidence: row.get(4)?,
                    source_memory_id: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(relationships)
    }

    /// Execute a knowledge graph query: find all entities and relationships
    /// connected to a given entity (1-hop neighbours).
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    pub fn query_entity_neighbours(
        &self,
        entity_id: i64,
    ) -> Result<(Vec<KgEntityRow>, Vec<KgRelationshipRow>)> {
        let conn = lock_conn_read!(self)?;

        // Find all relationships where this entity is source or target.
        let mut rel_stmt = conn.prepare_cached(
            "SELECT id, source_id, target_id, relation_type, confidence, source_memory_id, created_at
             FROM kg_relationships WHERE source_id = ?1 OR target_id = ?1",
        )?;
        let relationships: Vec<KgRelationshipRow> = rel_stmt
            .query_map(params![entity_id], |row| {
                Ok(KgRelationshipRow {
                    id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    relation_type: row.get(3)?,
                    confidence: row.get(4)?,
                    source_memory_id: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // Collect all unique entity IDs from relationships.
        let mut entity_ids = std::collections::HashSet::new();
        entity_ids.insert(entity_id);
        for rel in &relationships {
            entity_ids.insert(rel.source_id);
            entity_ids.insert(rel.target_id);
        }

        // Fetch all neighbour entities.
        let ids: Vec<i64> = entity_ids.into_iter().collect();
        let placeholders: Vec<String> = ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 1))
            .collect::<Vec<_>>();
        let sql = format!(
            "SELECT id, name, entity_type, mention_count, created_at, updated_at FROM kg_entities WHERE id IN ({})",
            placeholders.join(",")
        );
        let mut entity_stmt = conn.prepare_cached(&sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = ids
            .iter()
            .map(|id| id as &dyn rusqlite::types::ToSql)
            .collect();
        let entities: Vec<KgEntityRow> = entity_stmt
            .query_map(params.as_slice(), |row| {
                Ok(KgEntityRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    entity_type: row.get(2)?,
                    mention_count: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok((entities, relationships))
    }

    /// Returns `true` if the session has at least one assistant message.
    ///
    /// Used to skip re-running init exchanges on sessions that already have
    /// an assistant turn.  This is a storage-level query (no `Message`
    /// hydration) so it is cheap.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// assert!(!storage.has_assistant_messages("sess-1").unwrap());
    /// let msg = Message::assistant_text("sess-1", "Hi");
    /// storage.create_message(&msg).unwrap();
    /// assert!(storage.has_assistant_messages("sess-1").unwrap());
    /// ```
    pub fn has_assistant_messages(&self, session_id: &str) -> Result<bool> {
        let conn = lock_conn_read!(self)?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM messages WHERE session_id = ?1 AND role IN ('assistant', 'compaction') LIMIT 1",
                params![session_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }

    /// Executes a blocking write closure on a Tokio blocking-thread-pool thread.
    ///
    /// All `rusqlite` operations are synchronous. Call this from async code to
    /// avoid stalling the async executor during writes. The closure receives a
    /// reference to the storage and returns any `Result<T>`.
    ///
    /// # Errors
    ///
    /// Returns an error if the blocking task panics or if the closure itself
    /// returns an error.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use codemason_storage::storage::Storage;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let storage = Arc::new(Storage::open_in_memory()?);
    /// let id = "sess-1".to_string();
    /// Storage::write_async(Arc::clone(&storage), move |s| {
    ///     s.create_session(&id, "/tmp")
    /// }).await?;
    /// # Ok(()) }
    /// ```
    pub async fn write_async<F, T>(storage: Arc<Self>, f: F) -> Result<T>
    where
        F: FnOnce(&Self) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        tokio::task::spawn_blocking(move || f(&storage))
            .await
            .context("storage write task panicked")?
    }

    /// Inserts a new background task row.
    pub fn create_background_task(&self, row: &BackgroundTaskRow) -> Result<()> {
        let conn = lock_conn!(self)?;
        conn.execute(
            "INSERT INTO background_tasks (
                id, session_id, command, status, exit_code,
                stdout, stderr, progress_json, created_at, updated_at, completed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                row.id,
                row.session_id,
                row.command,
                row.status,
                row.exit_code,
                row.stdout,
                row.stderr,
                row.progress_json,
                row.created_at,
                row.updated_at,
                row.completed_at
            ],
        )?;
        Ok(())
    }

    /// Fetches a single background task by id.
    pub fn get_background_task(&self, id: &str) -> Result<Option<BackgroundTaskRow>> {
        let conn = lock_conn_read!(self)?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, session_id, command, status, exit_code, stdout, stderr,
                    progress_json, created_at, updated_at, completed_at
             FROM background_tasks WHERE id = ?1",
        )?;
        Ok(stmt
            .query_row(params![id], |row| {
                Ok(BackgroundTaskRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    command: row.get(2)?,
                    status: row.get(3)?,
                    exit_code: row.get(4)?,
                    stdout: row.get(5)?,
                    stderr: row.get(6)?,
                    progress_json: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    completed_at: row.get(10)?,
                })
            })
            .optional()?)
    }

    /// Lists background tasks, optionally filtered by session and/or status.
    pub fn list_background_tasks(
        &self,
        session_id: Option<&str>,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<BackgroundTaskRow>> {
        let conn = lock_conn_read!(self)?;
        let mut sql = String::from(
            "SELECT id, session_id, command, status, exit_code, stdout, stderr,
                    progress_json, created_at, updated_at, completed_at
             FROM background_tasks WHERE 1=1",
        );
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some(sid) = session_id {
            sql.push_str(" AND session_id = ?");
            params_vec.push(Box::new(sid.to_string()));
        }
        if let Some(st) = status {
            sql.push_str(" AND status = ?");
            params_vec.push(Box::new(st.to_string()));
        }
        sql.push_str(" ORDER BY updated_at DESC LIMIT ?");
        params_vec.push(Box::new(limit as i64));
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(param_refs.as_slice(), |row| {
                Ok(BackgroundTaskRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    command: row.get(2)?,
                    status: row.get(3)?,
                    exit_code: row.get(4)?,
                    stdout: row.get(5)?,
                    stderr: row.get(6)?,
                    progress_json: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    completed_at: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Updates status, exit code, and optional completion timestamp for a task.
    pub fn update_background_task_status(
        &self,
        id: &str,
        status: &str,
        exit_code: Option<i64>,
        completed_at: Option<&str>,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE background_tasks SET status = ?1, exit_code = ?2, completed_at = ?3, updated_at = ?4 WHERE id = ?5",
            params![status, exit_code, completed_at, now, id],
        )?;
        Ok(())
    }

    /// Overwrites stdout/stderr/progress and updates status/exit-code/completed_at
    /// in a single SQL statement.
    ///
    /// T-010 / FR-008: batching the output and status updates into one storage
    /// transaction avoids the previous two-write pattern on every background
    /// task completion. The caller is responsible for short-circuiting when
    /// stdout/stderr/progress have not changed (see `background/mod.rs`).
    #[allow(clippy::too_many_arguments)]
    pub fn set_background_task_output_and_status(
        &self,
        id: &str,
        stdout: &str,
        stderr: &str,
        progress_json: &str,
        status: &str,
        exit_code: Option<i64>,
        completed_at: Option<&str>,
    ) -> Result<()> {
        let conn = lock_conn!(self)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE background_tasks
             SET stdout = ?1,
                 stderr = ?2,
                 progress_json = ?3,
                 status = ?4,
                 exit_code = ?5,
                 completed_at = ?6,
                 updated_at = ?7
             WHERE id = ?8",
            params![
                stdout,
                stderr,
                progress_json,
                status,
                exit_code,
                completed_at,
                now,
                id
            ],
        )?;
        Ok(())
    }

    /// Removes background tasks older than the given number of minutes.
    pub fn cleanup_background_tasks(
        &self,
        session_id: Option<&str>,
        older_than_minutes: i64,
        completed_only: bool,
    ) -> Result<usize> {
        let conn = lock_conn!(self)?;
        // SEC-049: `older_than_minutes` is attacker-controlled; use the
        // fallible chrono constructors so an out-of-range retention window
        // returns an error instead of panicking inside the subtraction.
        let duration = chrono::Duration::try_minutes(older_than_minutes)
            .context("background task retention duration out of range")?;
        let cutoff = Utc::now()
            .checked_sub_signed(duration)
            .context("background task retention cutoff out of range")?
            .to_rfc3339();
        let mut sql = String::from("DELETE FROM background_tasks WHERE updated_at < ?1");
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        params_vec.push(Box::new(cutoff));
        if completed_only {
            sql.push_str(" AND status IN ('completed', 'failed', 'cancelled')");
        }
        if let Some(sid) = session_id {
            sql.push_str(" AND session_id = ?2");
            params_vec.push(Box::new(sid.to_string()));
        }
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params_vec.iter().map(std::convert::AsRef::as_ref).collect();
        Ok(conn.execute(&sql, param_refs.as_slice())?)
    }

    // -- M5: Session message search --------------------------------------

    /// Searches the current session's messages using the FTS5 full-text index.
    ///
    /// Returns matching messages ranked by FTS5 relevance, with extracted text
    /// content.  Compaction messages are included so the search covers the full
    /// stored history, not just the active context window.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or the FTS match syntax is invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "database migration plan")).unwrap();
    /// storage.create_message(&Message::assistant_text("sess-1", "I will help with the migration")).unwrap();
    /// let results = storage.search_conversation("sess-1", "migration", 10).unwrap();
    /// assert!(!results.is_empty());
    /// ```
    pub fn search_conversation(
        &self,
        session_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MessageSearchResult>> {
        let conn = lock_conn_read!(self)?;

        // Sanitise the FTS query.
        let safe_query = sanitize_fts_query(query);
        if safe_query.is_empty() {
            return Ok(Vec::new());
        }

        // SQLITE T-01: `session_id` is in `message_fts_keys`, so it is a real
        // index seek. Inside the vtab it was an `UNINDEXED` column, which made
        // the session filter a post-filter over a full scan of the index.
        let mut stmt = conn.prepare_cached(
            "SELECT k.message_id, k.session_id, k.role, m.parts,
                    m.created_at, s.title, s.directory, f.rank AS rank
             FROM message_fts_keys k
             INNER JOIN messages_fts f ON f.rowid = k.rowid
             INNER JOIN messages m ON m.id = k.message_id
             LEFT JOIN sessions s ON s.id = k.session_id
             WHERE messages_fts MATCH ?1 AND k.session_id = ?2
             ORDER BY f.rank
             LIMIT ?3",
        )?;

        // FUNC-044: bind by column name so a schema/column-order shift surfaces
        // an error instead of silently zeroing the rank.
        let rows = stmt
            .query_map(params![safe_query, session_id, limit as i64], |row| {
                Ok(MessageSearchResult {
                    message_id: row.get("message_id")?,
                    session_id: row.get("session_id")?,
                    role: row.get("role")?,
                    content: extract_message_text(&decode_parts(row.get("parts")?)?),
                    created_at: row.get("created_at")?,
                    session_title: row.get("title")?,
                    session_directory: row.get("directory")?,
                    rank: row.get("rank")?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(rows)
    }

    /// Searches across all sessions' messages using the FTS5 full-text index
    /// with optional filters.
    ///
    /// Supports filtering by date range, working directory, roles, and
    /// per-session result limits.  Returns ranked results from all matching
    /// sessions.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or the FTS match syntax is invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::{Storage, SessionSearchParams};
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project-a").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "database migration")).unwrap();
    /// storage.create_session("sess-2", "/tmp/project-b").unwrap();
    /// storage.create_message(&Message::assistant_text("sess-2", "the migration is done")).unwrap();
    ///
    /// let params = SessionSearchParams {
    ///     query: "migration".to_string(),
    ///     limit: 10,
    ///     ..Default::default()
    /// };
    /// let results = storage.search_session_messages(&params).unwrap();
    /// assert!(!results.is_empty());
    /// ```
    pub fn search_session_messages(
        &self,
        params: &SessionSearchParams,
    ) -> Result<Vec<MessageSearchResult>> {
        let conn = lock_conn_read!(self)?;

        // Sanitise the FTS query.
        let safe_query = sanitize_fts_query(&params.query);
        if safe_query.is_empty() {
            return Ok(Vec::new());
        }

        // Build the SQL query with optional filters.
        // We use a CTE to apply max_per_session if requested.
        let has_max_per_session = params.max_per_session.is_some();
        let max_per_session = params
            .max_per_session
            .unwrap_or(0)
            .min(SESSION_SEARCH_MAX_LIMIT);

        let mut where_clauses = vec!["messages_fts MATCH ?1".to_string()];
        let mut sql_params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        sql_params.push(Box::new(safe_query));

        let mut param_idx = 2; // ?1 is the FTS query

        if let Some(ref since) = params.since {
            where_clauses.push(format!("m.created_at >= ?{param_idx}"));
            sql_params.push(Box::new(since.clone()));
            param_idx += 1;
        }

        if let Some(ref until) = params.until {
            where_clauses.push(format!("m.created_at <= ?{param_idx}"));
            sql_params.push(Box::new(until.clone()));
            param_idx += 1;
        }

        if let Some(ref working_dir) = params.working_dir {
            where_clauses.push(format!("s.directory = ?{param_idx}"));
            sql_params.push(Box::new(working_dir.clone()));
            param_idx += 1;
        }

        if let Some(ref roles) = params.roles
            && !roles.is_empty()
        {
            let placeholders: Vec<String> = (0..roles.len())
                .map(|i| format!("?{}", param_idx + i))
                .collect();
            where_clauses.push(format!("k.role IN ({})", placeholders.join(", ")));
            for role in roles {
                sql_params.push(Box::new(role.clone()));
            }
            param_idx += roles.len();
        }
        if let Some(ref session_id) = params.session_id {
            where_clauses.push(format!("k.session_id = ?{param_idx}"));
            sql_params.push(Box::new(session_id.clone()));
            param_idx += 1;
        }
        // Filter content classes before LIMIT so the limit applies to rows the
        // caller will actually see rather than to rows discarded afterwards.
        if !params.include_system {
            where_clauses.push("k.role != 'compaction'".to_string());
        }
        if !params.include_tools {
            where_clauses
                .push(r#"COALESCE(m.parts, '') NOT LIKE '%"type":"tool_call"%'"#.to_string());
        }

        let where_sql = where_clauses.join(" AND ");
        let limit = params.limit.min(SESSION_SEARCH_MAX_LIMIT);

        let sql = if has_max_per_session {
            // Use ROW_NUMBER() to limit per session.
            format!(
                "WITH ranked AS (
                    SELECT k.message_id, k.session_id, k.role, m.parts,
                           m.created_at, s.title, s.directory, f.rank AS rank,
                           ROW_NUMBER() OVER (PARTITION BY k.session_id ORDER BY f.rank) AS rn
                    FROM message_fts_keys k
                    INNER JOIN messages_fts f ON f.rowid = k.rowid
                    INNER JOIN messages m ON m.id = k.message_id
                    LEFT JOIN sessions s ON s.id = k.session_id
                    WHERE {where_sql}
                )
                SELECT message_id, session_id, role, parts,
                       created_at, title, directory, rank AS rank
                FROM ranked
                WHERE rn <= ?{param_idx}
                ORDER BY rank
                LIMIT ?{}",
                param_idx + 1
            )
        } else {
            format!(
                "SELECT k.message_id, k.session_id, k.role, m.parts,
                        m.created_at, s.title, s.directory, f.rank AS rank
                 FROM message_fts_keys k
                 INNER JOIN messages_fts f ON f.rowid = k.rowid
                 INNER JOIN messages m ON m.id = k.message_id
                 LEFT JOIN sessions s ON s.id = k.session_id
                 WHERE {where_sql}
                 ORDER BY f.rank
                 LIMIT ?{param_idx}"
            )
        };

        if has_max_per_session {
            sql_params.push(Box::new(max_per_session as i64));
        }
        sql_params.push(Box::new(limit as i64));
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            sql_params.iter().map(std::convert::AsRef::as_ref).collect();

        let mut stmt = conn.prepare_cached(&sql)?;
        // FUNC-044: bind by column name so a schema/column-order shift surfaces
        // an error instead of silently zeroing the rank.
        let rows = stmt
            .query_map(param_refs.as_slice(), |row| {
                Ok(MessageSearchResult {
                    message_id: row.get("message_id")?,
                    session_id: row.get("session_id")?,
                    role: row.get("role")?,
                    content: extract_message_text(&decode_parts(row.get("parts")?)?),
                    created_at: row.get("created_at")?,
                    session_title: row.get("title")?,
                    session_directory: row.get("directory")?,
                    rank: row.get("rank")?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(rows)
    }

    /// Returns the total message count and per-role breakdown for a session.
    ///
    /// Used by the `conversation_search` stats mode to give the agent a quick
    /// overview of the current session size.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// storage.create_message(&Message::assistant_text("sess-1", "hi there")).unwrap();
    /// let stats = storage.conversation_stats("sess-1").unwrap();
    /// assert_eq!(stats.total, 2);
    /// ```
    pub fn conversation_stats(&self, session_id: &str) -> Result<ConversationStats> {
        let conn = lock_conn_read!(self)?;
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?;

        let user_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND role = 'user'",
            params![session_id],
            |r| r.get(0),
        )?;

        let assistant_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND role = 'assistant'",
            params![session_id],
            |r| r.get(0),
        )?;

        let compaction_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND role = 'compaction'",
            params![session_id],
            |r| r.get(0),
        )?;

        let has_compaction = compaction_count > 0;

        Ok(ConversationStats {
            total,
            user_count,
            assistant_count,
            compaction_count,
            has_compaction,
        })
    }

    /// Rebuilds the `messages_fts` index from the existing `messages` table.
    ///
    /// This should be called on startup (T-043) to ensure the FTS index is
    /// up to date after an upgrade or after messages were inserted by a
    /// version of codemason that predated the FTS index.
    ///
    /// Returns the number of messages indexed.
    ///
    /// # Errors
    ///
    /// Returns an error if the rebuild fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_storage::storage::Storage;
    /// use codemason_types::message::Message;
    ///
    /// let storage = Storage::open_in_memory().unwrap();
    /// storage.create_session("sess-1", "/tmp/project").unwrap();
    /// storage.create_message(&Message::user_text("sess-1", "hello")).unwrap();
    /// // `create_message` already maintains `messages_fts` incrementally, so a
    /// // warm-up finds zero missing rows (PERF-013).
    /// let count = storage.warm_message_search_index().unwrap();
    /// assert_eq!(count, 0);
    /// ```
    pub fn warm_message_search_index(&self) -> Result<usize> {
        self.backfill_missing_fts_rows()
    }

    /// Backfills the `messages_fts` rows that are missing for existing
    /// messages, returning how many were indexed (PERF-013 / PERF-FTS-SCAN).
    ///
    /// On a warm start this is normally a zero-row no-op because
    /// [`create_message`](Self::create_message) maintains the index
    /// incrementally; rows are only missing after an upgrade that introduced
    /// the index, or when a write path left them out.
    ///
    /// The reconcile is a rowid diff between `messages` and
    /// `message_fts_keys`, which is an ordinary table with an indexed key
    /// column (`SQLITE T-01`). Before the key table existed the diff had to go
    /// through the virtual table, whose key columns were `UNINDEXED`.
    ///
    /// When rows ARE missing the catch-up inserts run in a single transaction:
    /// FTS5 indexes are batch-oriented, so many small transactions trigger
    /// expensive incremental index merges.
    fn backfill_missing_fts_rows(&self) -> Result<usize> {
        let mut conn = lock_conn!(self)?;

        // The keys are (rowid, message_id, session_id, role); only the ids are
        // needed to diff the two rowid domains, and `messages.parts` - the
        // multi-megabyte column - is never touched here.
        let mut indexed: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        {
            let mut stmt = conn.prepare_cached("SELECT rowid, message_id FROM message_fts_keys")?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
            drop(stmt);
            indexed.extend(rows);
        }
        let candidates: Vec<(i64, String, String, String)> = {
            let mut stmt =
                conn.prepare_cached("SELECT rowid, id, session_id, role FROM messages")?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            rows
        };

        if indexed.is_empty() && candidates.is_empty() {
            return Ok(0);
        }

        // A message is a repair candidate when the key table has no row for its
        // rowid, or when the key names a different message (what a re-inserted
        // id leaves behind). Every base rowid is remembered so the orphan sweep
        // can tell "indexed" from "message gone".
        let mut repairs: Vec<(i64, String, String, String)> = Vec::new();
        let mut known: std::collections::HashSet<i64> = std::collections::HashSet::new();
        // Index rows whose message no longer exists would otherwise be left
        // behind, and a stale key row makes the session-scoped lookups return
        // phantom message ids.
        let mut stale_rows: Vec<(i64, String)> = Vec::new();
        for (rowid, id, session_id, role) in candidates {
            known.insert(rowid);
            match indexed.get(&rowid) {
                Some(stored) if *stored == id => {}
                _ => repairs.push((rowid, id, session_id, role)),
            }
        }
        for (rowid, message_id) in indexed
            .into_iter()
            .filter(|(rowid, _)| !known.contains(rowid))
        {
            stale_rows.push((rowid, message_id));
        }
        stale_rows.sort_unstable_by_key(|(rowid, _)| *rowid);
        let orphaned = stale_rows.len();

        let tx = conn.transaction()?;
        // `replace_fts_row` re-reads the parts JSON for each visited row, so the
        // reported count is the number of rows the reconcile *visited* - a row
        // whose body cannot be parsed is reported too, because the caller uses
        // the count to decide whether the index needed attention at all. The
        // returned flag is what decides a *backfill*: a row the index already
        // covers must not count, or a warm start with nothing to do would
        // report every message as repaired.
        let mut backfilled = 0;
        for (rowid, id, _session_id, _role) in repairs {
            if Self::replace_fts_row(&tx, rowid, &id)? {
                backfilled += 1;
            }
        }
        let repaired = backfilled + orphaned;
        for (rowid, _message_id) in stale_rows {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
            tx.execute(
                "DELETE FROM message_fts_keys WHERE rowid = ?1",
                params![rowid],
            )?;
        }
        tx.commit()?;

        Ok(repaired)
    }

    /// Writes (or rewrites) the `messages_fts` index row for one message.
    ///
    /// `SQLITE T-01`: the index is contentless, so a rewrite is the FTS5
    /// `'delete'` command for the old document followed by a plain `INSERT` of
    /// the new text, plus the `message_fts_keys` row that carries the key
    /// columns. The rowid is the message's `messages.rowid`, so the two tables
    /// stay in step without joining on an `UNINDEXED` column.
    fn upsert_fts_row(
        tx: &rusqlite::Transaction<'_>,
        message_id: &str,
        session_id: &str,
        role: &str,
        parts: &[MessagePart],
    ) -> Result<()> {
        let rowid: i64 = tx.query_row(
            "SELECT rowid FROM messages WHERE id = ?1",
            params![message_id],
            |row| row.get(0),
        )?;
        // A contentless table keeps no copy of the document, so the old text is
        // unknown here; `contentless_delete=1` makes the delete-by-rowid form
        // sufficient (it needs only the rowid, not the previous content).
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
        tx.execute(
            "INSERT INTO messages_fts (rowid, content) VALUES (?1, ?2)",
            params![rowid, extract_message_text(parts)],
        )?;
        tx.execute(
            "INSERT INTO message_fts_keys (rowid, message_id, session_id, role) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(rowid) DO UPDATE SET \
                 message_id = excluded.message_id, \
                 session_id = excluded.session_id, \
                 role       = excluded.role",
            params![rowid, message_id, session_id, role],
        )?;
        Ok(())
    }

    /// Replaces the FTS index row `rowid` so it indexes the message's current
    /// text, taking the session id and role from the base row.
    ///
    /// Returns `false` when the message body cannot be parsed, in which case
    /// the index row is left as it was and the failure is logged.
    fn replace_fts_row(
        tx: &rusqlite::Transaction<'_>,
        rowid: i64,
        message_id: &str,
    ) -> Result<bool> {
        let (session_id, role, parts_json): (String, String, String) = tx.query_row(
            "SELECT session_id, role, parts FROM messages WHERE id = ?1",
            params![message_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let parts: Vec<MessagePart> = match serde_json::from_str(&parts_json) {
            Ok(parts) => parts,
            Err(e) => {
                tracing::warn!(
                    message_id = %message_id,
                    error = %e,
                    "skipping FTS backfill for message with corrupt parts JSON"
                );
                return Ok(false);
            }
        };
        // Drop any previous index row for this rowid, then write the fresh one.
        // `contentless_delete=1` accepts the rowid-only form.
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
        tx.execute(
            "INSERT INTO messages_fts (rowid, content) VALUES (?1, ?2)",
            params![rowid, extract_message_text(&parts)],
        )?;
        tx.execute(
            "INSERT INTO message_fts_keys (rowid, message_id, session_id, role) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(rowid) DO UPDATE SET \
                 message_id = excluded.message_id, \
                 session_id = excluded.session_id, \
                 role       = excluded.role",
            params![rowid, message_id, session_id, role],
        )?;
        Ok(true)
    }
}

/// Statistics about a session's message history.
///
/// Returned by [`Storage::conversation_stats`].  Used by the
/// `conversation_search` tool's stats mode.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ConversationStats {
    /// Total number of messages in the session.
    pub total: i64,
    /// Number of user messages.
    pub user_count: i64,
    /// Number of assistant messages.
    pub assistant_count: i64,
    /// Number of compaction messages.
    pub compaction_count: i64,
    /// `true` if the session has been compacted at least once.
    pub has_compaction: bool,
}

/// Sanitise a user-supplied query string for safe use as an FTS5 MATCH expression.
///
/// Splits on whitespace, wraps each term in double quotes (removing any
/// embedded double quotes), and joins with spaces so FTS5 treats each term
/// as a phrase query connected by implicit AND.
fn sanitize_fts_query(query: &str) -> String {
    query
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(|term| format!("\"{}\"", term.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Raw row representation of a session as stored in `SQLite`.
#[derive(Debug, Clone)]
pub struct SessionRow {
    /// Unique session identifier.
    pub id: String,
    /// Human-readable session title.
    pub title: String,
    /// Project this session belongs to.
    pub project_id: String,
    /// Working directory path stored as a string.
    pub directory: String,
    /// Optional parent session id for forked sessions.
    pub parent_id: Option<String>,
    /// Optimistic-concurrency version counter.
    pub version: i64,
    /// Storage format version for backward compatibility.
    pub format_version: i64,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
    /// ISO-8601 archive timestamp, if archived.
    pub archived_at: Option<String>,
    /// JSON-encoded session summary, if available.
    pub summary: Option<String>,
}

/// What [`Storage::session_presence`] found of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPresence {
    /// It is stored and not archived.
    Open,
    /// It is stored and archived, so it can be restored.
    Archived,
    /// It was deleted from this database.
    Deleted,
    /// This database never had it, or an older codemason deleted it. A copy or a
    /// restored backup does not have the sessions made after it.
    Unknown,
}

/// What created a session (spec MULTISESSION).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// A session a person works in (TUI, ACP or HTTP client).
    Interactive,
    /// A sub-agent spawned by another session.
    Subagent,
    /// A team member led by another session.
    Teammate,
    /// A forked skill run started by another session.
    Skill,
    /// One run of a scheduled job from the config. Every run gets a new
    /// session, so a list of top-level sessions leaves them out.
    ScheduledRun,
    /// The session of a job created in the app. It has no parent session, so
    /// it is listed with the sessions a person works in.
    Scheduled,
    /// The session of a workflow run, parent of its step sessions. It holds no
    /// conversation, so [`Storage::list_sessions`],
    /// [`Storage::list_sessions_grouped`] and [`Storage::list_project_sessions`]
    /// leave it out. [`Storage::list_child_sessions`] and
    /// [`Storage::list_archived_sessions`] do return it.
    Workflow,
}

impl SessionKind {
    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Subagent => "subagent",
            Self::Teammate => "teammate",
            Self::Skill => "skill",
            Self::ScheduledRun => "scheduled_run",
            Self::Scheduled => "scheduled",
            Self::Workflow => "workflow",
        }
    }

    /// Parses a stored spelling; anything unknown reads as interactive.
    #[must_use]
    pub fn parse(stored: &str) -> Self {
        match stored {
            "subagent" => Self::Subagent,
            "teammate" => Self::Teammate,
            "skill" => Self::Skill,
            "scheduled_run" => Self::ScheduledRun,
            "scheduled" => Self::Scheduled,
            "workflow" => Self::Workflow,
            _ => Self::Interactive,
        }
    }
}

/// The kinds of session a top-level session list shows: the ones a person
/// works in and the sessions of the app's scheduled jobs (which a row draws
/// with a clock). A sub-agent, teammate,
/// forked skill or run of a config job is filed under the session that started
/// it, and is listed as a child row instead.
pub(crate) const LISTED_SESSION_KINDS: &str = "kind IN ('interactive', 'scheduled')";

/// Maps a request row selected as `session_id, forge, host, repo, number,
/// title, web_url, head_branch, state` (from `session_requests` or
/// `session_request_history`).
fn session_request_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRequest> {
    Ok(SessionRequest {
        session_id: r.get(0)?,
        forge: r.get(1)?,
        host: r.get(2)?,
        repo: r.get(3)?,
        number: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
        title: r.get(5)?,
        web_url: r.get(6)?,
        head_branch: r.get(7)?,
        state: r.get(8)?,
    })
}

/// Maps a full session row (schema with `format_version`).
fn session_row_v5(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        title: row.get(1)?,
        project_id: row.get(2)?,
        directory: row.get(3)?,
        parent_id: row.get(4)?,
        version: row.get(5)?,
        format_version: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        archived_at: row.get(9)?,
        summary: row.get(10)?,
    })
}

/// The sessions of one project, as returned by
/// [`Storage::list_sessions_grouped`].
#[derive(Debug, Clone)]
pub struct ProjectSessions {
    /// The project's id.
    pub project_id: String,
    /// The project record.
    pub project: crate::project::ProjectRow,
    /// Whether the project record is gone and [`Self::project`] stands in for
    /// it, named after the directory of the session.
    pub orphan: bool,
    /// The project's sessions, most recently updated first.
    pub sessions: Vec<SessionRow>,
}

/// A stand-in project for a session whose project record no longer exists,
/// so the session still lists under its directory.
fn orphan_project(row: &SessionRow) -> crate::project::ProjectRow {
    crate::project::ProjectRow {
        id: row.project_id.clone(),
        name: crate::project::default_project_name(&row.directory),
        worktree: row.directory.clone(),
        provider_id: None,
        model_id: None,
        description: None,
        execution_backend: None,
        remote: None,
        remote_checked: true,
        created_at: row.created_at.clone(),
        updated_at: row.updated_at.clone(),
        archived_at: None,
    }
}

/// Rewrites the collapsed-section keys of the persisted sidebar layout
/// (`tui.sessions.sidebar`) from project roots to project ids. Keys that are
/// not in `rekeyed` (the pinned section) are kept.
fn rekey_sidebar_sections(
    conn: &Connection,
    rekeyed: &std::collections::HashMap<String, String>,
) -> Result<()> {
    if rekeyed.is_empty() {
        return Ok(());
    }
    let saved: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'tui.sessions.sidebar'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(saved) = saved else {
        return Ok(());
    };
    let Ok(mut layout) = serde_json::from_str::<serde_json::Value>(&saved) else {
        return Ok(());
    };
    let Some(collapsed) = layout.get_mut("collapsed").and_then(|c| c.as_array_mut()) else {
        return Ok(());
    };
    for key in collapsed.iter_mut() {
        if let Some(id) = key.as_str().and_then(|k| rekeyed.get(k)) {
            *key = serde_json::Value::String(id.clone());
        }
    }
    conn.execute(
        "UPDATE settings SET value = ?1 WHERE key = 'tui.sessions.sidebar'",
        params![layout.to_string()],
    )?;
    Ok(())
}

/// What a binding write does to the session's Auto-fix setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutofixOnBind {
    /// Leave it as it is.
    Keep,
    /// Turn it on when the session had no binding before, or when the request is
    /// another one and only the setting had kept Auto-fix off
    /// (`vcs.autofix.default_on`, FR-16).
    OnIfFirst,
    /// Turn it on (and clear a pause) whatever it was.
    On,
    /// Turn it off when the request is not the one already bound
    /// (`vcs.autofix.default_on = false`).
    OffIfNew,
}
/// The pull request (GitHub) or merge request (GitLab) a session is bound
/// to (spec SESSIONMENU FR-14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRequest {
    /// The bound session.
    pub session_id: String,
    /// `github` or `gitlab`.
    pub forge: String,
    /// Host name from the git remote, e.g. `github.com`.
    pub host: String,
    /// Repository path: `owner/name`, or `group/sub/project`.
    pub repo: String,
    /// PR number or MR iid.
    pub number: u64,
    /// Title when last seen.
    pub title: String,
    /// Browser URL.
    pub web_url: String,
    /// Source branch.
    pub head_branch: String,
    /// `open`, `merged` or `closed`, when last seen.
    pub state: String,
}

/// A pull/merge request's identity across sessions: `(host, repo, number)`.
pub type RequestKey = (String, String, u64);

/// Which kind of repeating run a [`RunEnd`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunKind {
    /// A `/loop` run.
    Loop,
    /// A `/spec impl` run.
    Spec,
}

impl RunKind {
    /// The stored spelling: `loop` or `spec`.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Spec => "spec",
        }
    }

    /// The kind stored as `text`, or `None` when this version does not know it.
    fn parse(text: &str) -> Option<Self> {
        [Self::Loop, Self::Spec]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

/// How the last run of one kind in a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd {
    /// The session the run was in.
    pub session_id: String,
    /// The kind of run.
    pub kind: RunKind,
    /// JSON that only app-core reads.
    pub data: String,
    /// When the run ended, in Unix seconds.
    pub ended_at: i64,
}

/// How old a `running` review may be before `/review` treats it as abandoned
/// and claims the pull request again (spec `prreview` FR-017).
///
/// A review whose process died leaves its row in state `running` for ever;
/// without this window the pull request could never be reviewed again. A row
/// whose owner is known to be gone is abandoned at once
/// ([`review_is_abandoned`]); the
/// window is the backstop for one whose owner cannot be checked.
pub const PR_REVIEW_ABANDONED_AFTER_MINS: i64 = 60;

/// The `detail` written when a `running` review row is marked `failed` as
/// abandoned (FR-017).
const PR_REVIEW_ABANDONED_DETAIL: &str = "abandoned: no result within 60 minutes";

/// The `detail` written when a `running` review row is marked `failed` because
/// the process that claimed it is no longer running (FR-017).
const PR_REVIEW_ABANDONED_OWNER_DETAIL: &str = "abandoned: the process that ran it has ended";

/// The state of one `pr_reviews` row (spec `prreview` FR-017, FR-029).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrReviewState {
    /// A review is in progress; only one row per pull request may be here.
    Running,
    /// The review was posted to the forge.
    Posted,
    /// The review ended without posting.
    Failed,
}

impl PrReviewState {
    /// The state as the `pr_reviews.state` column stores it.
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Posted => "posted",
            Self::Failed => "failed",
        }
    }

    /// Reads the column back. An unknown value reads as [`Self::Failed`], the
    /// safe reading: it is never matched as a posted review's comments and never
    /// lets the automatic review run again.
    fn from_db(raw: &str) -> Self {
        match raw {
            "running" => Self::Running,
            "posted" => Self::Posted,
            _ => Self::Failed,
        }
    }
}

/// Whether a review claim is the automatic first review or one the user asked
/// for (spec `prreview` FR-012, FR-017, FR-027).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrReviewClaimMode {
    /// The watcher's automatic first review: recorded only when the pull request
    /// has no row of any state, so a posted or failed review is never retried
    /// automatically.
    Automatic,
    /// `/review`: refused only while another review is running, and a running
    /// row older than [`PR_REVIEW_ABANDONED_AFTER_MINS`] is marked `failed` first.
    OnDemand,
}

/// How a review ended, the outcome [`Storage::finish_pr_review`] writes in one
/// update (spec `prreview` FR-003, FR-024, FR-027).
///
/// The variant enforces the shape of the row: a posted review always carries the
/// forge's id and its finding counts, and a failed one carries no review id, so
/// no caller can record a `posted` row without them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrReviewFinish {
    /// The review was posted.
    Posted {
        /// The forge's id of the review.
        review_id: u64,
        /// How many findings the review reported.
        findings: u32,
        /// How many of those went in the review body rather than as an inline
        /// comment (`body_findings`).
        body_findings: u32,
        /// The review's web URL.
        detail: String,
    },
    /// The review ended without posting.
    Failed {
        /// The reason, redacted (NFR-003).
        detail: String,
    },
}

/// One recorded pull request review: a row of `pr_reviews` (spec `prreview`
/// FR-012, FR-017, FR-029).
///
/// The row is also the claim a running review holds: its identity is the primary
/// key `(host, repo, number, started_at)`, which is what [`Storage::finish_pr_review`]
/// writes back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrReview {
    /// Host name from the git remote, e.g. `github.com`.
    pub host: String,
    /// Repository path: `owner/name`.
    pub repo: String,
    /// Pull request number.
    pub number: u64,
    /// Head commit the review read.
    pub head_sha: String,
    /// Whether the review is running, posted or failed.
    pub state: PrReviewState,
    /// `provider/model` the reviewing agent ran on.
    pub model: String,
    /// The forge's id of the posted review; `None` unless posted.
    pub review_id: Option<u64>,
    /// Count of findings the review reported.
    pub findings: u32,
    /// Count of findings that had no commentable line and went in the body.
    pub body_findings: u32,
    /// Review URL when posted; redacted reason when failed; empty while running.
    pub detail: String,
    /// RFC 3339 time the review started; the row's key with the request.
    pub started_at: String,
    /// RFC 3339 time the review ended; `None` while running.
    pub finished_at: Option<String>,
    /// The process that claimed the review, as
    /// [`current_process_owner`]
    /// built it; empty on a row written before owners were recorded.
    pub owner: String,
}

/// The key a `pr_reviews` row is stored under: `host` and `repo` lowercased
/// (spec `prreview` FR-011, FR-012, FR-017).
///
/// GitHub owner and repository names are case-insensitive, and one pull request
/// is named in two spellings that need not agree: the project's git remote
/// (canonicalised from its URL) and the session's binding (the request URL or
/// the forge's `full_name`). Keying every write and every read on the lowercased
/// pair is what lets the watcher, `/review` and `/review status` find the same
/// rows under either spelling.
fn pr_review_key(host: &str, repo: &str) -> (String, String) {
    (host.to_ascii_lowercase(), repo.to_ascii_lowercase())
}

/// Maps a full `pr_reviews` row, in the column order [`Storage::last_pr_review`]
/// selects.
fn pr_review_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PrReview> {
    Ok(PrReview {
        host: row.get(0)?,
        repo: row.get(1)?,
        number: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
        head_sha: row.get(3)?,
        state: PrReviewState::from_db(&row.get::<_, String>(4)?),
        model: row.get(5)?,
        review_id: row
            .get::<_, Option<i64>>(6)?
            .and_then(|id| u64::try_from(id).ok()),
        findings: u32::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
        body_findings: u32::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
        detail: row.get(9)?,
        started_at: row.get(10)?,
        finished_at: row.get(11)?,
        owner: row.get(12)?,
    })
}

/// A request's diff size, as its forge reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DiffStats {
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
}

/// Why an open pull/merge request cannot land, as its forge reports it: a
/// red badge in the sessions sidebar means one of these holds.
///
/// Only problems are recorded, never their absence as a positive "healthy"
/// verdict: a forge that has not finished computing mergeability reports
/// neither, and a check that is still running is not a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RequestProblem {
    /// The request conflicts with its target branch, or the forge reports it
    /// as not mergeable.
    pub conflict: bool,
    /// CI failed for the head commit: a failed or timed-out check run, a
    /// failed commit status, or a failed head pipeline.
    pub ci_failed: bool,
}

impl RequestProblem {
    /// Whether this reports any problem at all.
    #[must_use]
    pub const fn is_clean(self) -> bool {
        !self.conflict && !self.ci_failed
    }

    /// The problems as the words a tooltip names them by, e.g.
    /// `["CI failed", "merge conflict"]`; empty when there is none.
    #[must_use]
    pub fn labels(self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.ci_failed {
            labels.push(codemason_types::autofix_text::CI_LABEL);
        }
        if self.conflict {
            labels.push(codemason_types::autofix_text::CONFLICT_LABEL);
        }
        labels
    }
}

/// The kind the informational "nothing is outstanding" notice and the
/// Auto-merge claim are recorded under (spec SESSIONMENU, Auto-merge).
///
/// They are not wake-ups - the notice wakes nothing and carries no prompt - so
/// [`Storage::autofix_wakeups`] leaves them out. The watcher spells this kind
/// `codemason_agent::autofix::READY_KIND`, which is this constant: the table owns
/// the persisted spelling, so the two cannot drift apart.
pub const NOTICE_KIND: &str = "ready";

/// One wake-up Auto-fix recorded for a bound request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofixWakeup {
    /// The commit the wake-up was for.
    pub head_sha: String,
    /// The trigger kind: `ci`, `conflict` or `review`.
    pub kind: String,
    /// RFC 3339 time it fired.
    pub fired_at: String,
    /// The summary stored with it: why the session was woken. Empty on a row
    /// written before the column existed.
    pub reason: String,
}

/// One binding as the `autofix_status` tool reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofixBinding {
    /// The binding.
    pub request: SessionRequest,
    /// Its Auto-fix state.
    pub state: AutofixState,
    /// Whether the bound session is archived (archived sessions are not
    /// polled).
    pub archived: bool,
    /// The bound session's title; empty when untitled.
    pub session_title: String,
    /// The bound session's project id; empty when the session or its project
    /// record is gone.
    ///
    /// This is what identifies the project: a project's display name is not
    /// unique, so two checkouts called `app` share a name but never an id.
    pub project_id: String,
    /// The bound session's project name; empty when the project is gone.
    pub project_name: String,
}

impl AutofixBinding {
    /// Whether the watcher polls this binding: Auto-fix on, not paused, the
    /// request open when last seen, and the session not archived.
    ///
    /// The Auto-fix panel and the `autofix_status` tool both ask here, so the
    /// panel's list and the tool's answer cannot drift apart and leave a
    /// request shown in one and missing from the other. The dock tab's count
    /// is not one of them: it counts the distinct requests of
    /// [`Storage::autofix_watch_list`], so a request two sessions are bound to
    /// counts once there and twice in the panel.
    #[must_use]
    pub fn is_watched(&self) -> bool {
        self.state.enabled && !self.state.paused && self.request.state == "open" && !self.archived
    }

    /// Whether this binding is a **live** pause: Auto-fix on and paused after
    /// too many attempts, on a request that is still open and a session that is
    /// not archived.
    ///
    /// A pause is only something the user can act on while there is still a
    /// watch to resume. Nothing clears `paused` when the request merges or the
    /// session is archived, so a binding can stay `enabled && paused` with no
    /// watch behind it for ever; reporting that as "waiting on you" sends the
    /// user to resume something that no longer exists. Every surface that names
    /// a paused request asks here, so the sidebar card, the Auto-fix panel and
    /// the status bar cannot disagree about which ones are waiting.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.state.enabled && self.state.paused && self.request.state == "open" && !self.archived
    }
}

/// Auto-fix state of a bound session (spec SESSIONMENU FR-16, FR-19).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutofixState {
    /// Auto-fix is on for this session.
    pub enabled: bool,
    /// Paused after too many attempts; waiting on the user.
    pub paused: bool,
    /// Head commit when last polled.
    pub head_sha: Option<String>,
    /// RFC 3339 time of the last poll.
    pub last_polled_at: Option<String>,
    /// Summary of the last wake-up.
    pub last_trigger: Option<String>,
    /// Auto-merge is on: the watcher merges the request once it is ready.
    pub automerge: bool,
    /// What the last poll read from the forge, as the JSON
    /// [`Storage::record_autofix_forge_status`] stored; `None` before the
    /// first poll.
    pub forge_status: Option<String>,
}

/// One Auto-merge attempt claimed by the poll that is about to make it
/// (spec SESSIONMENU, Auto-merge).
///
/// The claim is the row [`Storage::claim_autofix_merge`] recorded, and the
/// `token` in it is what [`Storage::release_autofix_claim`] matches on: the
/// row is identified by more than `(session, head commit, item)` because a
/// rebind clears the history, so a second watcher can hold a claim for the same
/// commit under the same ids while this poll is still merging. Without the
/// token a cancel would remove that claim and break the
/// one-attempt-per-commit guarantee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofixClaim {
    /// The bound session.
    pub session_id: String,
    /// The commit the attempt is for.
    pub head_sha: String,
    /// The notice kind the claim was recorded under.
    pub kind: String,
    /// The claim's item id.
    pub item: String,
    /// What makes this claim identifiable as *this* claim.
    pub token: String,
}

/// How far back [`Storage::new_autofix_items`] looks for an item already
/// acted on (spec SESSIONMENU FR-17).
///
/// The two scopes exist because the two populations of trigger item are not
/// alike:
///
/// - A job, a check run, a status or a failed pipeline job is a *result*
///   about one commit. Its id is only meaningful for that commit, and a new
///   commit deserves to be reported even when the same job fails again, so
///   these dedup per head commit.
/// - A review comment, a review, or a conversation comment is a *request*
///   made by a person. Its id is meaningful for the whole request, and the
///   natural answer to it is a new commit - which is exactly when a
///   per-commit scope would present it as new all over again, re-waking the
///   session about a comment it already answered and spending the attempt
///   cap on it. These dedup for the life of the binding instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupScope {
    /// An item is new once per head commit.
    HeadCommit,
    /// An item is new once per binding: it is never reported again, however
    /// many commits are pushed afterwards. The recorded rows are dropped when
    /// the binding changes or is removed, so "once" means once for *this*
    /// request, not for the session's whole history.
    Ever,
}

/// A user-defined sidebar section (spec SESSIONMENU FR-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarSection {
    /// Stable id.
    pub id: String,
    /// Display name, unique ignoring case.
    pub name: String,
}

// -- Initiatives (jcodeport spec M8) --------------------------------------

/// A serialisable milestone within a durable initiative.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct InitiativeMilestone {
    /// Stable milestone identifier (unique within the initiative).
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// `true` when the milestone is complete.
    pub done: bool,
    /// ISO-8601 completion timestamp (set when `done` flips to true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
}

/// Row representation of a durable initiative.
#[derive(Debug, Clone)]
pub struct InitiativeRow {
    /// Unique initiative identifier.
    pub id: String,
    /// Human-readable goal title.
    pub title: String,
    /// Longer description / success criteria.
    pub description: String,
    /// Lifecycle status: active, paused, completed, abandoned.
    pub status: String,
    /// JSON-encoded `Vec<InitiativeMilestone>`.
    pub milestones_json: String,
    /// Overall progress 0-100.
    pub progress: u32,
    /// Project the initiative belongs to (typically working-dir string).
    pub project: String,
    /// Session that created the initiative (informational).
    pub session_id: String,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
    /// ISO-8601 close timestamp (when status became completed/abandoned).
    pub closed_at: Option<String>,
}

impl InitiativeRow {
    /// Decode `milestones_json` into a structured milestone list.
    ///
    /// A malformed value is logged and reported as an empty list rather than
    /// silently blanked (FUNC-022).
    #[must_use]
    pub fn milestones(&self) -> Vec<InitiativeMilestone> {
        match serde_json::from_str(&self.milestones_json) {
            Ok(milestones) => milestones,
            Err(e) => {
                tracing::warn!(
                    initiative_id = %self.id,
                    error = %e,
                    "corrupt milestones_json; treating initiative milestones as empty"
                );
                Vec::new()
            }
        }
    }
}

/// Row-mapping helper for `initiatives` queries.
fn initiative_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<InitiativeRow> {
    let progress_i: i64 = row.get(5)?;
    let id: String = row.get(0)?;
    let progress = initiative_progress(progress_i, &id);
    Ok(InitiativeRow {
        id,
        title: row.get(1)?,
        description: row.get(2)?,
        status: row.get(3)?,
        milestones_json: row.get(4)?,
        progress,
        project: row.get(6)?,
        session_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        closed_at: row.get(10)?,
    })
}

/// Clamp a stored initiative `progress` value into `0..=100`, logging an
/// out-of-range value instead of silently coercing it to `0` (FUNC-022).
fn initiative_progress(value: i64, initiative_id: &str) -> u32 {
    match u32::try_from(value) {
        Ok(v) if v <= 100 => v,
        Ok(v) => {
            tracing::warn!(
                initiative_id,
                progress = v,
                "initiative progress above 100; clamping"
            );
            100
        }
        Err(_) => {
            tracing::warn!(
                initiative_id,
                progress = value,
                "invalid initiative progress; treating as 0"
            );
            0
        }
    }
}

/// Row representation of a TODO item.
///
/// (todo2tasks T-001: extended with `active_form`, `owner`, `metadata`,
/// and `blocked_by` fields to support the Task model.  T-002: the
/// corresponding SQLite columns are added via additive `ALTER TABLE`
/// migration with safe defaults - see FR-002.)
#[derive(Debug, Clone)]
pub struct TaskRow {
    /// Unique todo identifier.
    pub id: String,
    /// Session this todo belongs to.
    pub session_id: String,
    /// Short title of the todo item.
    pub title: String,
    /// Current status (e.g. pending, done).
    pub status: String,
    /// Detailed description of the todo.
    pub description: String,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
    /// Present-continuous phrase shown in progress indicators (FR-007).
    /// `None` when not set (legacy rows or tasks without an active form).
    pub active_form: Option<String>,
    /// Free-form owner label naming the agent/worker responsible (FR-006).
    /// `None` when not set.
    pub owner: Option<String>,
    /// Arbitrary key-value metadata stored as a JSON text blob (FR-008).
    /// Defaults to `"{}"` for rows that predate the T-002 migration.
    pub metadata: String,
    /// Task IDs that must reach `completed` before this task is available
    /// (FR-001).  Empty for rows that predate the T-002 migration;
    /// persisted as a JSON array in SQLite.
    pub blocked_by: Vec<String>,
}

/// Optional-field container for [`Storage::update_task`] (todo2tasks T-003,
/// FR-013).
///
/// Every field is `Option`:
/// - `None` -> **do not change** this column.
/// - `Some(value)` -> set the column to `value`.
///
/// For `active_form` and `owner`, which are nullable, a nested
/// `Option<Option<&str>>` is used so the caller can distinguish
/// "leave unchanged" (`None`) from "clear to NULL" (`Some(None)`)
/// from "set to a string" (`Some(Some("..."))`).
///
/// For `blocked_by`, `None` means "leave the dependency list unchanged"
/// and `Some(slice)` means "replace the entire list".  The
/// `add_blocked_by` / `add_blocks` merge semantics are a tool-layer
/// concern (T-008), not a storage-layer one.
#[derive(Debug, Default, Clone)]
pub struct TaskUpdateParams<'a> {
    /// New imperative subject (stored in the `title` column).
    pub subject: Option<&'a str>,
    /// New status: `"pending"`, `"in_progress"`, or `"completed"`.
    /// The caller is responsible for rejecting `"blocked"` (FR-005,
    /// T-017) and validating the transition.
    pub status: Option<&'a str>,
    /// New description text.
    pub description: Option<&'a str>,
    /// New active-form phrase.
    /// `None` -> unchanged; `Some(None)` -> clear to NULL; `Some(Some(x))` -> set.
    pub active_form: Option<Option<&'a str>>,
    /// New owner label.
    /// `None` -> unchanged; `Some(None)` -> clear to NULL; `Some(Some(x))` -> set.
    pub owner: Option<Option<&'a str>>,
    /// New metadata JSON text blob (FR-008).
    pub metadata: Option<&'a str>,
    /// Full replacement for the `blocked_by` dependency list (FR-001).
    /// `None` -> unchanged; `Some(slice)` -> replace.
    pub blocked_by: Option<&'a [String]>,
}

// -- Task DAG derivation (todo2tasks T-004) ----------------------------

/// Derived/computed DAG fields for a single task (todo2tasks T-004,
/// FR-005).
///
/// These fields are **not stored** in the database - they are computed
/// at read time from the full session task set by
/// [`compute_task_dag`].
///
/// # Fields
///
/// - `blocks` - inverse edges: task IDs that list *this* task in their
///   `blocked_by`.  Satisfies FR-014 (TaskGet output includes derived
///   `blocks`).
/// - `is_blocked` - `true` if this task's status is `"pending"` and at
///   least one ID in its `blocked_by` list is not `"completed"`
///   (FR-005).  A `"blocked"` status value is never stored; blocked-ness
///   is always derived.
/// - `is_available` - `true` if this task's status is `"pending"`, its
///   `owner` is `None` or empty, and every ID in its `blocked_by` list
///   is `"completed"` (or `blocked_by` is empty).  See the spec's
///   Definitions section.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct TaskDerived {
    /// Task IDs that this task blocks (inverse of `blocked_by`).
    pub blocks: Vec<String>,
    /// Derived blocked flag (FR-005).
    pub is_blocked: bool,
    /// Derived available flag.
    pub is_available: bool,
}

/// A task row paired with its derived DAG fields, for read/display
/// purposes (todo2tasks T-004).
///
/// Returned by [`Storage::get_task_view`] and
/// [`Storage::list_task_views`].  The tool layer (T-009 / T-010) will
/// consume this to produce `TaskGet` / `TaskList` output.
#[derive(Debug, Clone)]
pub struct TaskView {
    /// The raw task row from the `todos` table.
    pub task: TaskRow,
    /// Derived DAG fields computed from the full session task set.
    pub derived: TaskDerived,
}

/// Computes derived DAG fields for all tasks in a session
/// (todo2tasks T-004, FR-005).
///
/// Given a slice of [`TaskRow`] values (typically from
/// [`Storage::list_tasks`]), this function:
///
/// 1. Builds a status lookup map (`id` -> `status`) so that
///    `blocked_by` references can be resolved without scanning the
///    slice repeatedly.
/// 2. Computes the **inverse edge** (`blocks`) for each task: if task
///    `B` lists `A` in `B.blocked_by`, then `A` blocks `B`, so `A`'s
///    `blocks` set includes `B`.
/// 3. Computes `is_blocked` per FR-005: status is `"pending"` **and**
///    at least one `blocked_by` ID is not `"completed"`.
/// 4. Computes `is_available`: status is `"pending"`, owner is
///    `None`/empty, and all `blocked_by` IDs are `"completed"`
///    (or `blocked_by` is empty).
///
/// # Edge cases
///
/// - A `blocked_by` entry that does not correspond to any task in the
///   slice is treated as "not completed" - the task stays blocked.
///   This should not happen in normal operation (T-017 validates
///   references), but the graceful fallback prevents panic.
/// - Tasks with status `"in_progress"` or `"completed"` are never
///   blocked or available.
///
/// # Returns
///
/// A `HashMap<String, TaskDerived>` keyed by task ID.
pub fn compute_task_dag(tasks: &[TaskRow]) -> std::collections::HashMap<String, TaskDerived> {
    // Build id -> status lookup for O(1) blocked_by resolution.
    let status_map: HashMap<&str, &str> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.status.as_str()))
        .collect();

    let mut dag: HashMap<String, TaskDerived> = HashMap::with_capacity(tasks.len());

    // First pass: compute is_blocked and is_available for each task.
    for t in tasks {
        let mut derived = TaskDerived::default();

        if t.status == "pending" {
            // is_blocked: at least one blocker is not completed.
            let any_unfinished = t.blocked_by.iter().any(|dep_id| {
                status_map
                    .get(dep_id.as_str())
                    .is_none_or(|s| *s != "completed")
            });
            derived.is_blocked = !t.blocked_by.is_empty() && any_unfinished;

            // is_available: owner is empty and all blockers are completed.
            let owner_empty = t.owner.as_deref().is_none_or(|o| o.is_empty());
            let all_blockers_done = t.blocked_by.iter().all(|dep_id| {
                status_map
                    .get(dep_id.as_str())
                    .is_some_and(|s| *s == "completed")
            });
            derived.is_available = owner_empty && all_blockers_done;
        }

        dag.insert(t.id.clone(), derived);
    }

    // Second pass: compute inverse edges (blocks).
    // If B lists A in blocked_by, then A blocks B.
    for t in tasks {
        for dep_id in &t.blocked_by {
            if let Some(dep_derived) = dag.get_mut(dep_id)
                && !dep_derived.blocks.contains(&t.id)
            {
                dep_derived.blocks.push(t.id.clone());
            }
        }
    }

    // Sort blocks vectors for deterministic output.
    for derived in dag.values_mut() {
        derived.blocks.sort();
    }

    dag
}

// -- Cycle detection (todo2tasks T-005, FR-004) ------------------------

/// Error returned when adding a dependency edge would create a cycle
/// in the session task graph (todo2tasks T-005, FR-004).
///
/// The `cycle_path` field lists the task IDs that form the cycle,
/// starting and ending with the same ID, e.g. `["a", "b", "c", "a"]`
/// means `a -> b -> c -> a` (a depends on b, b depends on c, c depends
/// on a).
#[derive(Debug, Clone, thiserror::Error)]
#[error("dependency cycle detected: {} (would create a circular dependency)", cycle_path.join(" -> "))]
pub struct CycleError {
    /// Ordered list of task IDs forming the cycle, starting and ending
    /// with the same ID.
    pub cycle_path: Vec<String>,
}

/// Checks whether adding a `blocked_by` edge from `source` to `target`
/// would create a dependency cycle in the session task graph
/// (todo2tasks T-005, FR-004).
///
/// "Source depends on target" means `target` is being added to
/// `source`'s `blocked_by` list.  A cycle exists if `target` already
/// (directly or transitively) depends on `source`, because the new
/// edge would close the loop: `source -> target -> ... -> source`.
///
/// The function performs a depth-first search from `target` following
/// existing `blocked_by` edges.  If `source` is reachable from
/// `target`, the path is reconstructed and returned as a
/// [`CycleError`].
///
/// # Arguments
///
/// - `tasks` - all tasks in the session (the full graph snapshot).
/// - `source` - the task ID that will gain a new dependency on
///   `target`.
/// - `target` - the task ID being added to `source`'s `blocked_by`.
///
/// # Returns
///
/// - `Ok(())` if the edge is safe (no cycle).
/// - `Err(CycleError)` if the edge would create a cycle, with
///   `cycle_path` showing the full loop starting at `source`.
///
/// # Edge cases
///
/// - `source == target` is a self-loop and is always rejected.
/// - `blocked_by` references to task IDs not in `tasks` are silently
///   ignored (they lead nowhere in the DFS).  T-017 validates
///   references separately.
///
/// # Performance
///
/// O(N + E) where N is the number of tasks and E is the number of
/// `blocked_by` edges, using stdlib `HashMap` / `HashSet` only
/// (NFR-003 - no new dependencies).
pub fn detect_cycle(tasks: &[TaskRow], source: &str, target: &str) -> Result<(), CycleError> {
    use std::collections::HashSet;

    // Self-loop: a task cannot depend on itself.
    if source == target {
        return Err(CycleError {
            cycle_path: vec![source.to_string(), source.to_string()],
        });
    }

    // Build adjacency list: task_id -> blocked_by list.
    let adj: HashMap<&str, &[String]> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.blocked_by.as_slice()))
        .collect();

    // DFS from target following blocked_by edges.
    // If we reach source, we found a cycle: source -> target -> ... -> source.
    let mut visited: HashSet<&str> = HashSet::new();
    // Stack entries: (current node, path from target to current node).
    let mut stack: Vec<(&str, Vec<String>)> = vec![(target, vec![target.to_string()])];

    while let Some((node, path)) = stack.pop() {
        if node == source {
            // Found a path target -> ... -> source.
            // Full cycle: source -> target -> ... -> source.
            let mut cycle_path = vec![source.to_string()];
            cycle_path.extend(path);
            return Err(CycleError { cycle_path });
        }

        if !visited.insert(node) {
            continue;
        }

        // Follow blocked_by edges from this node.
        if let Some(deps) = adj.get(node) {
            for dep in deps.iter().rev() {
                if !visited.contains(dep.as_str()) {
                    let mut new_path = path.clone();
                    new_path.push(dep.clone());
                    stack.push((dep, new_path));
                }
            }
        }
    }

    Ok(())
}

/// Maps a `rusqlite::Row` to a [`TaskRow`], reading the 4 new Task-model
/// columns added by the todo2tasks T-002 migration (`active_form`, `owner`,
/// `metadata`, `blocked_by`).  Legacy rows that predate the migration get
/// safe defaults from the `ADD COLUMN ... DEFAULT` clause (FR-002):
/// `active_form` and `owner` are `NULL` -> `None`; `metadata` is `'{}'`;
/// `blocked_by` is `'[]'` -> empty `Vec`.
fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    let metadata_str: String = row.get(9)?;
    let blocked_by_str: String = row.get(10)?;
    let id: String = row.get(0)?;
    // A corrupt blocker list is logged with the task id rather than silently
    // blanked (FUNC-022).
    let blocked_by: Vec<String> = match serde_json::from_str(&blocked_by_str) {
        Ok(list) => list,
        Err(e) => {
            tracing::warn!(
                task_id = %id,
                error = %e,
                "corrupt blocked_by JSON; treating task blockers as empty"
            );
            Vec::new()
        }
    };
    Ok(TaskRow {
        id,
        session_id: row.get(1)?,
        title: row.get(2)?,
        status: row.get(3)?,
        description: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        active_form: row.get(7)?,
        owner: row.get(8)?,
        metadata: metadata_str,
        blocked_by,
    })
}

/// What a session and all sessions below it have cost.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeCost {
    /// The sum in US dollars, without what is not known.
    pub usd: f64,
    /// Models that were used and whose cost is not known, in full or in part, by
    /// name. With any, the cost can be higher than `usd`.
    pub unpriced: Vec<String>,
}

/// Per-model usage totals aggregated from the stored parts of each turn.
///
/// Returned by [`Storage::usage_stats`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UsageStatsRow {
    /// Model identifier the totals belong to.
    pub model_id: String,
    /// Number of agent runs in which the model answered.
    pub runs: u64,
    /// Number of distinct sessions that used the model.
    pub sessions: u64,
    /// Total input (prompt) tokens.
    pub input_tokens: u64,
    /// Total output (completion) tokens.
    pub output_tokens: u64,
    /// The sum of the costs that are known, in USD.
    pub total_cost_usd: f64,
    /// Total wall-clock run time in milliseconds.
    pub duration_ms: u64,
    /// The part of the input that was read from the cache.
    pub cache_read_tokens: u64,
    /// How much is known about the cost.
    pub state: CostState,
}

/// A stored part of a cost, with the turn it belongs to.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredCostPart {
    /// The turn; `None` for requests outside a turn.
    pub run_id: Option<String>,
    /// What was used and what it cost.
    pub part: CostPart,
}

/// Row representation of a persisted run-cost summary (FR-018).
///
/// Mirrors the `run_cost_summaries` table. Run-cost summaries are stored
/// separately from the session transcript so the default session export
/// never exposes per-run dollar costs; they are only attached to an export
/// when the caller explicitly opts in via the `include_cost` flag.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(from = "RunCostSummaryJson")]
pub struct RunCostSummaryRow {
    /// Unique identifier for this summary record (UUID v4).
    pub id: String,
    /// Session this summary belongs to.
    pub session_id: String,
    /// Model identifier that produced the usage.
    pub model_id: String,
    /// Total input (prompt) tokens across all LLM requests in the run.
    pub input_tokens: u64,
    /// Total output (completion) tokens across all LLM requests in the run.
    pub output_tokens: u64,
    /// The part of the cost that is known, in USD; read it together with
    /// `detail.state`.
    pub total_cost_usd: f64,
    /// Wall-clock duration of the run in milliseconds.
    pub duration_ms: u64,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// The state of the cost, the requests and the cached tokens. Its `run_id`
    /// is not stored: a row that is read has its own `id` there.
    pub detail: CostDetail,
}

/// [`RunCostSummaryRow`] as JSON. `detail` is missing in what was written before
/// it existed, and what it says then depends on the cost, which
/// `#[serde(default)]` cannot see.
#[derive(serde::Deserialize)]
struct RunCostSummaryJson {
    id: String,
    session_id: String,
    model_id: String,
    input_tokens: u64,
    output_tokens: u64,
    total_cost_usd: f64,
    duration_ms: u64,
    created_at: String,
    detail: Option<CostDetail>,
}

impl From<RunCostSummaryJson> for RunCostSummaryRow {
    fn from(json: RunCostSummaryJson) -> Self {
        let detail = json.detail.unwrap_or_else(|| CostDetail {
            run_id: json.id.clone(),
            state: CostState::of_unlabelled_cost(json.total_cost_usd),
            ..CostDetail::default()
        });
        Self {
            id: json.id,
            session_id: json.session_id,
            model_id: json.model_id,
            input_tokens: json.input_tokens,
            output_tokens: json.output_tokens,
            total_cost_usd: json.total_cost_usd,
            duration_ms: json.duration_ms,
            created_at: json.created_at,
            detail,
        }
    }
}

/// The project's directory basename (the legacy project key), or `&str::default()`
/// when the path has no final component.
///
/// Shared by the memory project-scope queries so the current (full-path) and
/// legacy (basename) key rule lives in one place.
fn project_name(project_dir: &Path) -> &str {
    project_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
}

/// The project a structured memory belongs to, plus the legacy directory keys
/// an earlier release keyed it by.
///
/// A memory is keyed by the project it belongs to - the `projects` row a
/// session's directory resolves to - not by the directory of the session that
/// recorded it. A session with its own git worktree runs in a directory of its
/// own, so a directory key made the store look empty to the next session and
/// after every restart, even though the rows were still in the database; the
/// project id is the same for every session in one checkout, worktree or not.
///
/// [`MemoryScope::directory`] is kept because rows written by an earlier
/// release carry the session directory in their `project` column and no
/// project id: they stay visible through it, and it is the only key a memory
/// recorded outside every project has.
///
/// Build one with [`Storage::memory_scope`] or
/// [`Storage::memory_scope_for_session`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryScope {
    /// The project id (`projects.id`), empty when it could not be resolved.
    pub project_id: String,
    /// Directory the scope was resolved from.
    pub directory: PathBuf,
}

impl MemoryScope {
    /// The directory keys a legacy row may carry: the full path, and the
    /// basename older versions used.
    fn legacy_keys(&self) -> Vec<String> {
        let full = self.directory.to_string_lossy().to_string();
        if full.is_empty() {
            return Vec::new();
        }
        let name = project_name(&self.directory);
        if name.is_empty() || name == full {
            vec![full]
        } else {
            vec![full, name.to_string()]
        }
    }

    /// The SQL predicate, with its bound values, that confines a statement to
    /// this scope.
    ///
    /// A row matches when its `project_id` is this project's. A row an earlier
    /// release wrote carries no project id, so it is matched on the legacy
    /// `project` column instead - and only such a row is: a keyed row keeps its
    /// own key whatever its `project` column happens to say, so a team's
    /// `team:<name>` bucket or another project's memory is never reachable from
    /// a scope that merely shares a name or a path with it.
    ///
    /// A row with neither key is admitted by no scope at all. It is a memory
    /// nothing on record identifies, and handing it to every scope would let a
    /// scoped `/memory clear` delete another project's memories. The unscoped
    /// API (`Storage::search_memories`, `Storage::list_memories`) is what
    /// reaches one.
    ///
    /// A scope with no project id (a directory outside every project) matches
    /// on the directory keys alone, and a scope with no key of any kind matches
    /// nothing rather than everything.
    ///
    /// The clause numbers its placeholders from `first_param`, so a caller that
    /// binds other values first can place them ahead of the scope values.
    ///
    /// The clause is **parenthesised**: it contains an `OR`, and a caller joins
    /// it to its other criteria with `AND`, where SQL's precedence would
    /// otherwise bind `a OR b AND c` as `a OR (b AND c)` and drop every
    /// criterion after the scope.
    fn sql_clause(&self, first_param: usize) -> (String, Vec<Box<dyn rusqlite::types::ToSql>>) {
        let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let legacy = self.legacy_keys();
        let mut arms: Vec<String> = Vec::new();
        let mut next = first_param;

        if !self.project_id.is_empty() {
            arms.push(format!("project_id = ?{next}"));
            params_vec.push(Box::new(self.project_id.clone()));
            next += 1;
        }

        if !legacy.is_empty() {
            let placeholders: Vec<String> = (0..legacy.len())
                .map(|i| format!("?{}", next + i))
                .collect();
            arms.push(format!(
                "(project_id = '' AND project IN ({}))",
                placeholders.join(", ")
            ));
            for key in &legacy {
                params_vec.push(Box::new(key.clone()));
            }
        }

        if arms.is_empty() {
            // No key of any kind: nothing is this scope's.
            return ("(0)".to_string(), params_vec);
        }
        (format!("({})", arms.join(" OR ")), params_vec)
    }
}

/// Maps a SQL row to a [`MemoryRow`].
fn memory_row_from_sql(row: &rusqlite::Row) -> rusqlite::Result<MemoryRow> {
    Ok(MemoryRow {
        id: row.get(0)?,
        content: row.get(1)?,
        category: row.get(2)?,
        source: row.get(3)?,
        confidence: row.get(4)?,
        project: row.get(5)?,
        session_id: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        access_count: row.get(9)?,
        last_accessed: row.get(10)?,
        project_id: row.get(11)?,
    })
}

/// Row representation of a structured memory.
#[derive(Debug, Clone)]
pub struct MemoryRow {
    /// Auto-generated row ID.
    pub id: i64,
    /// The memory content.
    pub content: String,
    /// Category: fact, pattern, preference, insight, error, workflow.
    pub category: String,
    /// Source of the memory (e.g., tool name, auto-extract).
    pub source: String,
    /// Confidence score (0.0-1.0).
    pub confidence: f64,
    /// Project this memory belongs to.
    pub project: String,
    /// Id of the project this memory belongs to (`projects.id`); empty for a
    /// row written before memories carried one.
    pub project_id: String,
    /// Session that created this memory.
    pub session_id: String,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
    /// Number of times this memory has been accessed in search results.
    pub access_count: i64,
    /// ISO-8601 timestamp of last access.
    pub last_accessed: Option<String>,
}

/// One memory row as a reader found it: what an edit must still name before it
/// may write.
///
/// The id alone does not identify a memory for long. `memories.id` is a plain
/// `INTEGER PRIMARY KEY` (no `AUTOINCREMENT`), so deleting the highest-id memory
/// and inserting another gives the new memory the deleted one's id - and that
/// insert may be in another project. An editor that saved by id would then
/// overwrite a memory it never read; carrying the creation stamp and the project
/// scope as well lets
/// [`Storage::update_memory_content_if_unchanged`] refuse that instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryIdentity {
    /// The row id the reader saw.
    pub id: i64,
    /// When that row was created, as stored (`created_at`), which a replacement
    /// row does not share.
    pub created_at: String,
    /// The project scope the row was created in (`project_id`); empty for a row
    /// written before memories carried one.
    pub project_id: String,
}

impl MemoryIdentity {
    /// The identity of `row`.
    ///
    /// # Arguments
    ///
    /// * `row` - the memory as it was read.
    #[must_use]
    pub fn of(row: &MemoryRow) -> Self {
        Self {
            id: row.id,
            created_at: row.created_at.clone(),
            project_id: row.project_id.clone(),
        }
    }
}

/// Row representation of a knowledge-graph entity.
///
/// Mirrors the `kg_entities` table.  The agent crate maps this into its
/// `codemason_agent::memory::knowledge_graph::Entity` type (which carries the
/// same fields) so that `codemason-storage` does not need to depend on the
/// agent's memory module.
#[derive(Debug, Clone)]
pub struct KgEntityRow {
    /// Unique row ID.
    pub id: i64,
    /// Entity name (e.g. `"Rust"`, `"Docker"`).
    pub name: String,
    /// Entity type (`project`/`tool`/`language`/`pattern`/`person`/`concept`).
    pub entity_type: String,
    /// Number of memories mentioning this entity.
    pub mention_count: i64,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
}

/// Row representation of a knowledge-graph relationship.
///
/// Mirrors the `kg_relationships` table.  The agent crate maps this into its
/// `codemason_agent::memory::knowledge_graph::Relationship` type.
#[derive(Debug, Clone)]
pub struct KgRelationshipRow {
    /// Unique row ID.
    pub id: i64,
    /// Source entity ID.
    pub source_id: i64,
    /// Target entity ID.
    pub target_id: i64,
    /// Relationship type (`uses`/`prefers`/`depends_on`/`avoids`/`related_to`).
    pub relation_type: String,
    /// Confidence in this relationship (0.0-1.0).
    pub confidence: f64,
    /// The memory ID that established this relationship, if any.
    pub source_memory_id: Option<i64>,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
}

/// Row representation of a background shell task.
///
/// Mirrors the `background_tasks` table used by the M3 background task manager.
#[derive(Debug, Clone)]
pub struct BackgroundTaskRow {
    /// Unique task identifier (UUID v4).
    pub id: String,
    /// Session that owns this task.
    pub session_id: String,
    /// Shell command being executed.
    pub command: String,
    /// Current status: `running`, `completed`, `failed`, or `cancelled`.
    pub status: String,
    /// Exit code when the process finished.
    pub exit_code: Option<i64>,
    /// Captured standard output.
    pub stdout: String,
    /// Captured standard error.
    pub stderr: String,
    /// Parsed `JCODE_PROGRESS` payload as JSON text.
    pub progress_json: String,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last-updated timestamp.
    pub updated_at: String,
    /// ISO-8601 completion timestamp, if finished.
    pub completed_at: Option<String>,
}

// -- M5: Session message search types ---------------------------------------

/// A single message search result from the `messages_fts` full-text index.
///
/// Returned by [`Storage::search_conversation`] and
/// [`Storage::search_session_messages`].  The `content` field is the
/// extracted text from the message parts (text blocks, tool names,
/// reasoning) - not the raw JSON parts blob.
#[derive(Debug, Clone)]
pub struct MessageSearchResult {
    /// Unique message identifier (UUID v4).
    pub message_id: String,
    /// Session this message belongs to.
    pub session_id: String,
    /// Message role: `user`, `assistant`, or `compaction`.
    pub role: String,
    /// Extracted text content from the message parts.
    pub content: String,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// Session title, if available (joined from `sessions` table).
    pub session_title: Option<String>,
    /// Session working directory, if available.
    pub session_directory: Option<String>,
    /// FTS5 rank score (lower = more relevant).
    pub rank: f64,
}

/// Parameters for cross-session message search ([`Storage::search_session_messages`]).
///
/// All filter fields are optional; when `None`, no filter is applied for that
/// dimension.
#[derive(Debug, Clone, Default)]
pub struct SessionSearchParams {
    /// Full-text search query (FTS5 syntax).
    pub query: String,
    /// Maximum total results to return.
    pub limit: usize,
    /// Maximum results per session (applied after ranking).
    pub max_per_session: Option<usize>,
    /// Only include messages created on or after this ISO-8601 timestamp.
    pub since: Option<String>,
    /// Only include messages created on or before this ISO-8601 timestamp.
    pub until: Option<String>,
    /// Filter to sessions whose working directory matches this path.
    pub working_dir: Option<String>,
    /// Filter to specific roles (e.g. `["user", "assistant"]`).
    pub roles: Option<Vec<String>>,
    /// When `true`, include tool-call content in the extracted text.
    pub include_tools: bool,
    /// When `true`, include reasoning/system content in the extracted text.
    pub include_system: bool,
    /// Restrict search to a specific session id (optional).
    pub session_id: Option<String>,
}

// -- Trigger rules (FR-002) ------------------------------------------

/// A stored trigger rule with its owner and poll state (FR-002).
///
/// Returned by [`Storage::list_trigger_rules`] and
/// [`Storage::list_trigger_rules_for`]. `rule.enabled` and `rule.fired_at`
/// are read from their authoritative columns.
#[derive(Debug, Clone)]
pub struct TriggerRuleRow {
    /// The session that owns the rule.
    pub session_id: String,
    /// The rule itself.
    pub rule: codemason_types::trigger::TriggerRule,
    /// The condition's value at the previous poll.
    pub last_state: bool,
    /// How many false-to-true edges have been claimed.
    pub edge_seq: u64,
    /// A `changes` condition's stored baseline; `None` before its first
    /// check.
    pub fingerprint: Option<String>,
}

// -- Drift checks (spec driftwatch) -----------------------------------

/// A drift check to store. `questions` and `answers` are JSON text.
#[derive(Debug, Clone, PartialEq)]
pub struct NewDriftCheck {
    /// The session the check belongs to.
    pub session_id: String,
    /// The agent step the check was made at.
    pub step: i64,
    /// The model the check asked for.
    pub model: String,
    /// The text state that was sent.
    pub state: String,
    /// The questions asked, as JSON text.
    pub questions: String,
    /// The answers, as JSON text; `None` when the check failed.
    pub answers: Option<String>,
    /// The drift score, when the server gave one.
    pub drift_score: Option<f64>,
    /// How long the request took.
    pub latency_ms: i64,
    /// Why the check failed; `None` when it succeeded.
    pub error: Option<String>,
}

/// A stored drift check with its id, time and label.
#[derive(Debug, Clone, PartialEq)]
pub struct DriftCheckRow {
    /// Row id; later checks have larger ids.
    pub id: i64,
    /// When the check was stored (RFC 3339).
    pub created_at: String,
    /// The user's label, if any.
    pub label: Option<String>,
    /// The check itself.
    pub check: NewDriftCheck,
}

/// Totals over all stored drift checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriftCheckCounts {
    /// All checks.
    pub total: i64,
    /// Checks with an error.
    pub failed: i64,
    /// Checks with a label.
    pub labelled: i64,
}

/// Column list shared by the drift check queries; see [`drift_check_from_row`].
const DRIFT_CHECK_SELECT: &str = "SELECT id, created_at, label, session_id, step, model, state, \
     questions, answers, drift_score, latency_ms, error FROM drift_checks";

/// Build a [`DriftCheckRow`] from a [`DRIFT_CHECK_SELECT`] row.
fn drift_check_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DriftCheckRow> {
    Ok(DriftCheckRow {
        id: r.get(0)?,
        created_at: r.get(1)?,
        label: r.get(2)?,
        check: NewDriftCheck {
            session_id: r.get(3)?,
            step: r.get(4)?,
            model: r.get(5)?,
            state: r.get(6)?,
            questions: r.get(7)?,
            answers: r.get(8)?,
            drift_score: r.get(9)?,
            latency_ms: r.get(10)?,
            error: r.get(11)?,
        },
    })
}

/// `codemason-llm` reads provider keys through this trait so it does not
/// depend on `codemason-storage` (#10, LC-08).
impl codemason_types::provider_auth::ProviderAuthSource for Storage {
    fn get_provider_auth(&self, provider_id: &str) -> Result<Option<String>> {
        Self::get_provider_auth(self, provider_id)
    }

    fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Self::get_setting(self, key)
    }
}

/// `codemason-llm` persists a provider credential it rotated itself through
/// this sink so it does not depend on `codemason-storage` (spec `codexauth`
/// D-5).
impl codemason_types::provider_auth::ProviderAuthSink for Storage {
    fn set_provider_auth(&self, provider_id: &str, credential: &str) -> Result<()> {
        Self::set_provider_auth(self, provider_id, credential)
    }
}

/// Whether the session row for `binding` is still bound to that same request
/// (session, repo, number, forge, host) with Auto-fix on and not paused, plus
/// `extra` (an `AND ...` clause or `""`).
///
/// The one statement of the binding-identity rule every guarded Auto-fix write
/// re-checks inside its transaction; it was copied four times and kept being
/// adjusted (audit AF-07).
fn binding_current(
    conn: &rusqlite::Connection,
    binding: &SessionRequest,
    extra: &str,
) -> Result<bool> {
    let sql = format!(
        "SELECT 1 FROM session_requests WHERE session_id = ?1 AND repo = ?2 \
         AND number = ?3 AND forge = ?4 AND host = ?5 AND autofix = 1 \
         AND autofix_paused = 0{extra}"
    );
    Ok(conn.prepare_cached(&sql)?.exists(params![
        binding.session_id,
        binding.repo,
        i64::try_from(binding.number).unwrap_or(i64::MAX),
        binding.forge,
        binding.host
    ])?)
}

/// Whether `session_id` was woken about `head_sha` for any kind other than
/// `kind` since Auto-fix was last resumed.
fn woken_at_commit(
    conn: &rusqlite::Connection,
    session_id: &str,
    head_sha: &str,
    kind: &str,
) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM autofix_events e \
             JOIN session_requests r ON r.session_id = e.session_id \
             WHERE e.session_id = ?1 AND e.head_sha = ?2 AND e.kind <> ?3 \
               AND e.fired_at > COALESCE(r.autofix_resumed_at, '') LIMIT 1",
        )?
        .exists(params![session_id, head_sha, kind])?)
}

/// How many wake-ups session `session_id` has had since Auto-fix was last
/// turned on, across every commit and kind: the `autofix_wakeups` counter,
/// which each recorded wake-up raises by one and turning Auto-fix on or
/// binding another request resets. Shared by [`Storage::autofix_total_attempts`],
/// the budgeted record and the attempt-cap pause, which must read it inside
/// their own transactions.
fn total_attempts_since_resume(conn: &rusqlite::Connection, session_id: &str) -> Result<u32> {
    let count: Option<i64> = conn
        .query_row(
            "SELECT autofix_wakeups FROM session_requests WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(u32::try_from(count.unwrap_or(0)).unwrap_or(u32::MAX))
}

/// How many wake-ups of `kind` session `session_id` has had at `head_sha`
/// since Auto-fix was last turned on; items recorded together count once.
/// Shared by [`Storage::autofix_attempts`] and the attempt-cap pause, which
/// must recount inside its own transaction.
fn attempts_since_resume(
    conn: &rusqlite::Connection,
    session_id: &str,
    head_sha: &str,
    kind: &str,
) -> Result<u32> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT e.fired_at) FROM autofix_events e \
         LEFT JOIN session_requests r ON r.session_id = e.session_id \
         WHERE e.session_id = ?1 AND e.head_sha = ?2 AND e.kind = ?3 \
           AND e.fired_at > COALESCE(r.autofix_resumed_at, '')",
        params![session_id, head_sha, kind],
        |r| r.get(0),
    )?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}
