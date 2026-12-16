//! Portable session archive export (spec `piegap` FR-006).
//!
//! This module provides functionality to export a session into a portable
//! archive file containing:
//! - A manifest with SHA-256 checksums of all files
//! - The session transcript (messages)
//! - Session-scoped automation sidecars (trigger rules, cron jobs, loop state)
//!
//! The archive is a `.tar.gz` file that can be imported back into codemason
//! or inspected manually.

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::message;
use codemason_storage::storage::{CronEventRow, Storage};
use codemason_types::cron::{CronEvent, parse_schedule};
use codemason_types::trigger::TriggerRule;

/// Resolve the codemason global-state directory, failing loudly when the
/// platform cannot provide one.
///
/// Consolidates all codemason global state under `~/.config/codemason/` -
/// supersedes the legacy `~/.local/share/codemason/` XDG-data location.
/// Falling back to the current directory would make loop-state exports read
/// from and imports write to a location no cron runner ever inspects, so the
/// caller surfaces a real error rather than a silent wrong path.
fn codemason_data_dir() -> Result<PathBuf> {
    codemason_config::user_dirs::global_state_dir()
        .context("cannot resolve global config/state directory for loop-state I/O")
}

/// Manifest version for the archive format.
const MANIFEST_VERSION: u32 = 1;

/// Read-buffer size used when streaming a file through a SHA-256 hasher.
///
/// Heap-allocated (not a stack array) so clippy's `large_stack_arrays` lint
/// stays satisfied while keeping the streaming read off the whole-file path.
const HASH_READ_BUF_BYTES: usize = 64 * 1024;

/// Archive manifest structure.
///
/// Contains metadata about the archive and SHA-256 checksums for all
/// included files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveManifest {
    /// Format version for the manifest.
    pub manifest_version: u32,
    /// Session ID that was exported.
    pub session_id: String,
    /// Session title.
    pub session_title: String,
    /// Session working directory.
    pub session_directory: String,
    /// The project the session belonged to (spec `projects`). Absent in
    /// archives written before projects were stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ArchiveProject>,
    /// Timestamp when the archive was created (ISO-8601).
    pub created_at: String,
    /// Number of messages in the transcript.
    pub message_count: usize,
    /// Number of trigger rules exported.
    pub trigger_count: usize,
    /// Number of cron jobs exported.
    pub cron_job_count: usize,
    /// Number of loop state files exported.
    pub loop_state_count: usize,
    /// SHA-256 checksums of all files in the archive.
    pub files: HashMap<String, String>,
    /// Sensitivity warning about transcript content.
    pub sensitivity_warning: String,
}

/// The project a session belonged to when it was exported.
///
/// Informational: it tells the reader where the session came from. On
/// import the session is attached to the project of the directory it is
/// imported into, not to this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveProject {
    /// The project's display name.
    pub name: String,
    /// The project's remote, if it had a recognised one. The URL carries no
    /// credentials.
    pub remote: Option<crate::project::ProjectRemote>,
    /// The branch of the session's own worktree, if it had one.
    pub branch: Option<String>,
}

/// Session archive export configuration.
#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    /// Include trigger rules in the export.
    pub include_triggers: bool,
    /// Include cron jobs in the export.
    pub include_cron: bool,
    /// Include loop state files in the export.
    pub include_loop_state: bool,
    /// Include run-cost summaries in the export.
    pub include_cost: bool,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            include_triggers: true,
            include_cron: true,
            include_loop_state: true,
            include_cost: false,
        }
    }
}

/// Export a session to a portable archive file.
///
/// Creates a `.tar.gz` archive containing:
/// - `manifest.json` - archive metadata and SHA-256 checksums
/// - `transcript.json` - session messages as JSON array
/// - `triggers.json` - trigger rules (if enabled)
/// - `cron_jobs.json` - cron job definitions (if enabled)
/// - `loop-state/` - loop state files for stateful cron jobs (if enabled)
///
/// # Arguments
///
/// * `storage` - Storage backend to read messages and cron jobs
/// * `session_id` - ID of the session to export
/// * `output_path` - Path where the archive file will be written
/// * `config` - Export configuration options
///
/// # Errors
///
/// Returns an error if:
/// - The session is not found
/// - File I/O operations fail
/// - Archive creation fails
///
/// # Examples
///
/// ```no_run
/// use codemason_agent::session::archive::{export_session_archive, ArchiveConfig};
/// use codemason_storage::Storage;
/// use std::path::Path;
/// use std::sync::Arc;
///
/// let storage = Arc::new(Storage::open_in_memory().unwrap());
/// let config = ArchiveConfig::default();
/// export_session_archive(
///     &storage,
///     "session-id",
///     Path::new("/path/to/archive.tar.gz"),
///     &config,
/// ).unwrap();
/// ```
pub fn export_session_archive(
    storage: &Storage,
    session_id: &str,
    output_path: &Path,
    config: &ArchiveConfig,
) -> Result<PathBuf> {
    // Get session metadata
    let session = storage
        .get_session(session_id)
        .context("Failed to get session")?
        .ok_or_else(|| anyhow!("Session not found: {}", session_id))?;

    // Get messages
    let messages = storage
        .get_messages(session_id)
        .context("Failed to get messages")?;

    // Get trigger rules if enabled
    let triggers: Vec<TriggerRule> = if config.include_triggers {
        storage
            .list_trigger_rules_for(session_id)
            .context("Failed to read trigger rules")?
            .into_iter()
            .map(|row| row.rule)
            .collect()
    } else {
        Vec::new()
    };

    // Get cron jobs if enabled. Only the jobs bound to this session are
    // exported: `list_cron_events` returns every schedule in the global table,
    // so exporting it would put other sessions' and projects' automation
    // prompts into this session's archive.
    let cron_jobs: Vec<CronEventRow> = if config.include_cron {
        storage
            .list_cron_events_for_session(session_id)
            .context("Failed to list cron jobs")?
    } else {
        Vec::new()
    };

    // Create temporary directory for archive contents
    let temp_dir = tempfile::tempdir().context("Failed to create temp directory")?;
    let temp_path = temp_dir.path();

    // Write transcript.json
    let transcript_path = temp_path.join("transcript.json");
    let transcript_json =
        serde_json::to_string_pretty(&messages).context("Failed to serialize messages")?;
    fs::write(&transcript_path, &transcript_json).context("Failed to write transcript.json")?;

    // Write triggers.json if enabled
    let trigger_count = triggers.len();
    if config.include_triggers {
        let triggers_path = temp_path.join("triggers.json");
        let triggers_json =
            serde_json::to_string_pretty(&triggers).context("Failed to serialize triggers")?;
        fs::write(&triggers_path, &triggers_json).context("Failed to write triggers.json")?;
    }

    // Write cron_jobs.json if enabled
    let cron_job_count = cron_jobs.len();
    let mut loop_state_count = 0;
    if config.include_cron {
        // Serialize cron jobs to JSON (skip non-serializable fields)
        #[derive(Serialize)]
        struct CronJobExport {
            id: String,
            agent_type: String,
            prompt: String,
            schedule_form: String,
            start_at: Option<String>,
            duration_secs: Option<i64>,
            schedule_raw: String,
            enabled: bool,
            next_due: String,
            created_at: String,
            last_fired: Option<String>,
            stateful: bool,
            reset_session: bool,
        }

        let cron_exports: Vec<CronJobExport> = cron_jobs
            .iter()
            .map(|c| CronJobExport {
                id: c.id.clone(),
                agent_type: c.agent_type.clone(),
                prompt: c.prompt.clone(),
                schedule_form: c.schedule_form.clone(),
                start_at: c.start_at.clone(),
                duration_secs: c.duration_secs,
                schedule_raw: c.schedule_raw.clone(),
                enabled: c.enabled,
                next_due: c.next_due.clone(),
                created_at: c.created_at.clone(),
                last_fired: c.last_fired.clone(),
                stateful: c.stateful,
                reset_session: c.reset_session,
            })
            .collect();

        let cron_path = temp_path.join("cron_jobs.json");
        let cron_json =
            serde_json::to_string_pretty(&cron_exports).context("Failed to serialize cron jobs")?;
        fs::write(&cron_path, &cron_json).context("Failed to write cron_jobs.json")?;

        // Copy loop state files if enabled
        if config.include_loop_state {
            let loop_state_dir = temp_path.join("loop-state");
            fs::create_dir_all(&loop_state_dir).context("Failed to create loop-state directory")?;

            let data_dir = codemason_data_dir()?;
            let loop_state_source = data_dir.join("loop-state");

            if loop_state_source.exists() {
                for cron_job in &cron_exports {
                    if cron_job.stateful {
                        if !codemason_types::valid_cron_id(&cron_job.id) {
                            tracing::warn!(
                                cron_id = %cron_job.id,
                                "skipping loop state for an unsafe cron event id"
                            );
                            continue;
                        }
                        let source_file = loop_state_source.join(format!("{}.txt", cron_job.id));
                        if source_file.exists() {
                            let dest_file = loop_state_dir.join(format!("{}.txt", cron_job.id));
                            fs::copy(&source_file, &dest_file).with_context(|| {
                                format!("Failed to copy loop state file: {}", source_file.display())
                            })?;
                            loop_state_count += 1;
                        }
                    }
                }
            }
        }
    }

    // Compute SHA-256 checksums and build file list
    let mut file_checksums: HashMap<String, String> = HashMap::new();

    // Hash transcript.json
    let transcript_hash = sha256_file(&transcript_path)?;
    file_checksums.insert("transcript.json".to_string(), transcript_hash);

    // Hash triggers.json if present
    if config.include_triggers {
        let triggers_path = temp_path.join("triggers.json");
        let triggers_hash = sha256_file(&triggers_path)?;
        file_checksums.insert("triggers.json".to_string(), triggers_hash);
    }

    // Hash cron_jobs.json if present
    if config.include_cron {
        let cron_path = temp_path.join("cron_jobs.json");
        let cron_hash = sha256_file(&cron_path)?;
        file_checksums.insert("cron_jobs.json".to_string(), cron_hash);

        // Hash loop state files if present
        if config.include_loop_state {
            let loop_state_dir = temp_path.join("loop-state");
            if loop_state_dir.exists() {
                for entry in fs::read_dir(&loop_state_dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.is_file() {
                        let Some(name) = path.file_name() else {
                            continue;
                        };
                        let file_name = format!("loop-state/{}", name.to_string_lossy());
                        let hash = sha256_file(&path)?;
                        file_checksums.insert(file_name, hash);
                    }
                }
            }
        }
    }

    // The project and branch the session belonged to.
    let project = match storage.get_project(&session.project_id)? {
        Some(row) => {
            let branch = storage
                .session_checkout(&session.id)?
                .and_then(|checkout| checkout.branch);
            let project = crate::project::Project::from(row);
            Some(ArchiveProject {
                name: project.name,
                remote: project.remote,
                branch,
            })
        }
        None => None,
    };

    // Create manifest
    let manifest = ArchiveManifest {
        manifest_version: MANIFEST_VERSION,
        session_id: session.id.clone(),
        session_title: session.title.clone(),
        session_directory: session.directory,
        project,
        created_at: Utc::now().to_rfc3339(),
        message_count: messages.len(),
        trigger_count,
        cron_job_count,
        loop_state_count,
        files: file_checksums,
        sensitivity_warning: "This archive contains the full session transcript which may include sensitive information such as API keys, credentials, or proprietary code. Handle with appropriate security measures.".to_string(),
    };

    // Write manifest.json
    let manifest_path = temp_path.join("manifest.json");
    let manifest_json =
        serde_json::to_string_pretty(&manifest).context("Failed to serialize manifest")?;
    fs::write(&manifest_path, &manifest_json).context("Failed to write manifest.json")?;

    // Create tar.gz archive
    create_tarball(temp_path, output_path)?;

    Ok(output_path.to_path_buf())
}

/// Import configuration for session archives.
#[derive(Debug, Clone)]
pub struct ImportConfig {
    /// Activate trigger rules from the archive.
    pub activate_triggers: bool,
    /// Activate cron jobs from the archive.
    pub activate_cron: bool,
    /// Restore loop state files from the archive.
    pub restore_loop_state: bool,
    /// Verify SHA-256 checksums before import (fail on mismatch).
    pub verify_checksums: bool,
    /// Import trigger rules from the archive.
    pub import_triggers: bool,
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self {
            activate_triggers: false,
            activate_cron: false,
            restore_loop_state: true,
            verify_checksums: true,
            import_triggers: false,
        }
    }
}

/// Result of importing a session archive.
#[derive(Debug, Clone)]
pub struct ImportResult {
    /// Session ID that was created/updated.
    pub session_id: String,
    /// The project the imported session was attached to: the project of the
    /// directory it was imported into (spec `projects`).
    pub project_id: String,
    /// Number of messages imported.
    pub messages_imported: usize,
    /// Number of trigger rules imported.
    pub triggers_imported: usize,
    /// Number of cron jobs imported.
    pub cron_jobs_imported: usize,
    /// Number of loop state files restored.
    pub loop_state_files_restored: usize,
    /// Checksum verification was performed.
    pub checksums_verified: bool,
}

/// Import a session from a portable archive file.
///
/// Extracts a `.tar.gz` archive created by `export_session_archive` and
/// imports the session into the current codemason instance.
///
/// # Arguments
///
/// * `storage` - Storage backend to write messages and cron jobs
/// * `archive_path` - Path to the archive file to import
/// * `config` - Import configuration options
///
/// # Errors
///
/// Returns an error if:
/// - The archive file cannot be read or extracted
/// - The manifest is missing or invalid
/// - Checksum verification fails (if enabled)
/// - The transcript cannot be deserialized
/// - Database writes fail
///
/// # Examples
///
/// ```no_run
/// # use codemason_agent::session::archive::{import_session_archive, ImportConfig};
/// # use codemason_storage::Storage;
/// # use std::path::Path;
/// # use std::sync::Arc;
/// # async fn example() -> anyhow::Result<()> {
/// let storage = Arc::new(Storage::open_in_memory()?);
/// let config = ImportConfig {
///     verify_checksums: true,
///     activate_triggers: false,
///     ..Default::default()
/// };
/// let result = import_session_archive(&storage, Path::new("session.tar.gz"), &config).await?;
/// println!("Imported {} messages", result.messages_imported);
/// # Ok(())
/// # }
/// ```
pub async fn import_session_archive(
    storage: &Arc<Storage>,
    archive_path: &Path,
    config: &ImportConfig,
) -> Result<ImportResult> {
    use flate2::read::GzDecoder;
    use tar::Archive;
    use tempfile::tempdir;

    // Open and extract archive to temp directory
    let archive_file = File::open(archive_path)
        .with_context(|| format!("Failed to open archive: {}", archive_path.display()))?;
    let tar = GzDecoder::new(archive_file);
    let mut archive = Archive::new(tar);

    let temp_dir = tempdir().context("Failed to create temp directory")?;
    // SEC-codemason-agent-002 / SEC-codemason-agent-009 (SECTASKS T-008): `unpack`
    // contains entry *paths* inside the temp dir, but performs no bound on
    // entry count or total decompressed size, so a crafted archive is a
    // zip-bomb / inode-exhaustion vector. Unpack entry-by-entry, refusing an
    // entry whose (lexically normalised) path escapes the temp dir.
    unpack_archive_checked(&mut archive, temp_dir.path())?;

    // Read and validate manifest
    let manifest_path = temp_dir.path().join("manifest.json");
    let manifest_content =
        fs::read_to_string(&manifest_path).context("Failed to read manifest.json")?;
    let manifest: ArchiveManifest =
        serde_json::from_str(&manifest_content).context("Failed to parse manifest.json")?;

    // Verify checksums if enabled
    if config.verify_checksums {
        verify_archive_checksums(temp_dir.path(), &manifest)?;
    }

    // Read transcript
    let transcript_path = temp_dir.path().join("transcript.json");
    let transcript_content =
        fs::read_to_string(&transcript_path).context("Failed to read transcript.json")?;
    let messages: Vec<message::Message> =
        serde_json::from_str(&transcript_content).context("Failed to parse transcript.json")?;

    // Create new session in the manifest's directory (or current dir if unavailable)
    //
    // SEC-codemason-agent-002 (SECTASKS T-008): `manifest.session_directory` is
    // attacker-controlled content inside the archive, so it may not name an
    // arbitrary absolute path (`/home/victim/.ssh`, `/etc/systemd/system`).
    // Accept it only when it resolves inside the current working directory;
    // otherwise fall back to the working directory and record the archived
    // value as metadata only.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let session_dir = if manifest.session_directory.is_empty() {
        cwd.clone()
    } else {
        let candidate = PathBuf::from(&manifest.session_directory);
        if path_within_root(&candidate, &cwd) {
            candidate
        } else {
            tracing::warn!(
                archived = %manifest.session_directory,
                "archive manifest session_directory escapes the working \
                 directory; importing into the working directory instead"
            );
            cwd.clone()
        }
    };

    // Ensure directory exists
    if !session_dir.exists() {
        fs::create_dir_all(&session_dir).with_context(|| {
            format!(
                "Failed to create session directory: {}",
                session_dir.display()
            )
        })?;
    }

    // Parse trigger rules and every cron job before the first persistent
    // write, so a malformed sidecar fails the import with nothing stored.
    let mut triggers: Vec<TriggerRule> = Vec::new();
    if config.import_triggers {
        let triggers_path = temp_dir.path().join("triggers.json");
        if triggers_path.exists() {
            let triggers_content =
                fs::read_to_string(&triggers_path).context("Failed to read triggers.json")?;
            triggers =
                serde_json::from_str(&triggers_content).context("Failed to parse triggers.json")?;
        }
    }

    // A bad schedule
    // found mid-import used to leave the session, its messages and the jobs
    // before it (enabled, so they fired) in storage while returning `Err`, and
    // a retry duplicated them with no `ImportResult` to clean up from.
    let mut cron_events: Vec<(String, CronEvent)> = Vec::new();
    if config.activate_cron {
        let cron_path = temp_dir.path().join("cron_jobs.json");
        if cron_path.exists() {
            let cron_content =
                fs::read_to_string(&cron_path).context("Failed to read cron_jobs.json")?;
            let cron_exports: Vec<CronEventExport> =
                serde_json::from_str(&cron_content).context("Failed to parse cron_jobs.json")?;

            for cron_export in cron_exports {
                // Re-parse the original expression, as every creation path
                // does, so a one-shot stays one-shot and a `from <ts>` job
                // keeps its start, with next_due computed from it.
                let parsed =
                    parse_schedule(&cron_export.schedule_raw, Utc::now()).with_context(|| {
                        format!(
                            "Invalid schedule {:?} for cron job {}",
                            cron_export.schedule_raw, cron_export.id
                        )
                    })?;
                let mut cron_event = CronEvent::new(
                    uuid::Uuid::new_v4().to_string(),
                    cron_export.agent_type,
                    cron_export.prompt,
                    parsed.schedule,
                    cron_export.schedule_raw,
                    parsed.next_due,
                );
                cron_event.enabled = cron_export.enabled;
                cron_event.stateful = cron_export.stateful;
                cron_event.reset_session = cron_export.reset_session;
                cron_events.push((cron_export.id, cron_event));
            }
        }
    }

    // Resolve the loop-state destination and read every file to restore before
    // the first persistent write. A global-state directory that cannot be
    // resolved or created, or a loop-state entry that cannot be read, must fail
    // the import with nothing stored - a retry would otherwise duplicate the
    // session, its messages and its jobs.
    let imported_cron_ids: HashMap<String, String> = cron_events
        .iter()
        .map(|(old_id, event)| (old_id.clone(), event.id.clone()))
        .collect();
    let mut pending_loop_state: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    if config.restore_loop_state {
        let loop_state_dir = temp_dir.path().join("loop-state");
        if loop_state_dir.exists() {
            let data_dir = codemason_data_dir()?;
            let loop_state_target = data_dir.join("loop-state");
            fs::create_dir_all(&loop_state_target)
                .context("Failed to create loop-state directory")?;
            for entry in fs::read_dir(&loop_state_dir)? {
                let entry = entry?;
                // A symlink in the archive would be read *through*: pulling
                // the linked local file into the imported job's loop state.
                // `DirEntry::file_type` does not follow symlinks, so only a
                // regular file is restored.
                if !entry.file_type()?.is_file() {
                    tracing::warn!(
                        entry = %entry.path().display(),
                        "ignoring non-regular loop-state archive entry"
                    );
                    continue;
                }
                let path = entry.path();
                // State is keyed by event id. Only state whose job was
                // imported is restored, under the new id: the exported id
                // may name a live job on this machine whose state must
                // not be overwritten.
                let Some(new_id) = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|old_id| imported_cron_ids.get(old_id))
                else {
                    continue;
                };
                if !codemason_types::valid_cron_id(new_id) {
                    tracing::warn!(
                        cron_id = %new_id,
                        "skipping restore of loop state for an unsafe cron event id"
                    );
                    continue;
                }
                let contents = fs::read(&path).with_context(|| {
                    format!("Failed to read loop state file: {}", path.display())
                })?;
                pending_loop_state
                    .push((loop_state_target.join(format!("{new_id}.txt")), contents));
            }
        }
    }

    // Generate a new session ID and create it
    let session_id = uuid::Uuid::new_v4().to_string();
    storage.create_session(&session_id, &session_dir.to_string_lossy())?;
    // Storage attached the session to the project of `session_dir`.
    let project_id = storage
        .get_session(&session_id)?
        .map(|row| row.project_id)
        .unwrap_or_default();

    let mut imported_count = 0u64;
    for msg in &messages {
        // Re-parent each message into the new session with a fresh ID
        let imported_msg = message::Message {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session_id.clone(),
            role: msg.role.clone(),
            parts: msg.parts.clone(),
            created_at: msg.created_at,
            updated_at: msg.updated_at,
            edit_seq: 0,
        };
        storage.create_message(&imported_msg)?;
        imported_count += 1;
    }

    // Import the trigger rules parsed above.
    // Each rule gets a fresh id (importing one archive twice must not
    // collide) and stays off unless `activate_triggers` asks for it.
    let mut triggers_imported = 0;
    for mut trigger in triggers {
        trigger.id = codemason_types::trigger::TriggerRuleId::new();
        trigger.enabled = trigger.enabled && config.activate_triggers;
        storage
            .insert_trigger_rule(&session_id, &trigger)
            .context("Failed to store an imported trigger rule")?;
        triggers_imported += 1;
    }

    // Import the cron jobs validated above.
    let mut cron_jobs_imported = 0;
    let mut created_cron_ids: Vec<String> = Vec::with_capacity(cron_events.len());
    for (_old_id, cron_event) in cron_events {
        let new_id = cron_event.id.clone();
        storage.insert_cron_event(&cron_event)?;
        // Bind the imported job to the imported session, so it belongs to the
        // session it came from and is exported with it again.
        storage.set_cron_event_session(&cron_event.id, &session_id)?;
        created_cron_ids.push(new_id);
        cron_jobs_imported += 1;
    }

    // Write the loop state files staged before the first write. If one cannot
    // be written, roll the storage writes back so a failed import leaves no
    // partial session behind.
    let mut loop_state_restored = 0;
    for (target_path, contents) in pending_loop_state {
        if let Err(error) = fs::write(&target_path, &contents).with_context(|| {
            format!(
                "Failed to restore loop state file: {}",
                target_path.display()
            )
        }) {
            for cron_id in &created_cron_ids {
                if let Err(cleanup) = storage.delete_cron_event(cron_id) {
                    tracing::warn!(
                        cron_id = %cron_id,
                        error = %cleanup,
                        "failed to roll back an imported cron job"
                    );
                }
            }
            if let Err(cleanup) = storage.delete_session(&session_id) {
                tracing::warn!(
                    session_id = %session_id,
                    error = %cleanup,
                    "failed to roll back an imported session"
                );
            }
            return Err(error);
        }
        loop_state_restored += 1;
    }

    Ok(ImportResult {
        session_id,
        project_id,
        messages_imported: imported_count as usize,
        triggers_imported,
        cron_jobs_imported,
        loop_state_files_restored: loop_state_restored,
        checksums_verified: config.verify_checksums,
    })
}

/// Maximum number of files an imported archive may contain.
const ARCHIVE_MAX_ENTRIES: u64 = 10_000;

/// Maximum total decompressed bytes an imported archive may contain (512 MiB).
const ARCHIVE_MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// Extract every archive entry into `dest`, refusing escapes and bombs.
///
/// SEC-codemason-agent-002 / SEC-codemason-agent-009 (SECTASKS T-008). `tar::Archive`
/// refuses entry paths that escape `dest`, but performs no bound on entry count
/// or total decompressed size, so a crafted `.tar.gz` is a zip-bomb vector.
/// Each entry is unpacked only after its lexically normalised path is confirmed
/// to stay inside `dest`, and the running counts are checked against
/// [`ARCHIVE_MAX_ENTRIES`] / [`ARCHIVE_MAX_TOTAL_BYTES`].
fn unpack_archive_checked<R: std::io::Read>(
    archive: &mut tar::Archive<R>,
    dest: &Path,
) -> Result<()> {
    let mut entries = 0u64;
    let mut total = 0u64;
    for entry in archive
        .entries()
        .context("Failed to read archive entries")?
    {
        let mut entry = entry.context("Failed to read an archive entry")?;
        entries += 1;
        if entries > ARCHIVE_MAX_ENTRIES {
            return Err(anyhow!(
                "archive contains more than {ARCHIVE_MAX_ENTRIES} entries; refusing to extract"
            ));
        }
        let declared = entry.size();
        total = total.saturating_add(declared);
        if total > ARCHIVE_MAX_TOTAL_BYTES {
            return Err(anyhow!(
                "archive decompresses to more than {ARCHIVE_MAX_TOTAL_BYTES} bytes; \
                 refusing to extract"
            ));
        }
        let path = entry
            .path()
            .context("Failed to read an archive entry path")?
            .into_owned();
        if !path_within_root(&path, dest) {
            return Err(anyhow!(
                "archive entry '{}' escapes the extraction directory",
                path.display()
            ));
        }
        // Only regular files and directories are extracted. A symlink or
        // hardlink entry would be created in the temp dir and then followed by
        // a later read (`manifest.json`, `transcript.json`, `loop-state/*`),
        // pulling an arbitrary local file into the import. Refusing to unpack
        // them leaves the entry absent, so any reader sees a missing file.
        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() && !entry_type.is_dir() {
            tracing::warn!(
                entry = %path.display(),
                "ignoring non-regular archive entry (symlink or special file)"
            );
            continue;
        }
        entry
            .unpack_in(dest)
            .with_context(|| format!("Failed to extract archive entry '{}'", path.display()))?;
    }
    Ok(())
}

/// Whether `candidate` (relative or absolute) is lexically inside `root`.
///
/// Used on archive-supplied paths that must not name an absolute location or
/// climb out with `..`. The root itself is canonicalised when possible so a
/// symlinked working directory still compares correctly.
fn path_within_root(candidate: &Path, root: &Path) -> bool {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canonical_root.join(candidate)
    };
    // Reject any parent-directory component outright, then require the
    // lexically normalised form to stay under the root.
    let mut normalised = PathBuf::new();
    for component in resolved.components() {
        match component {
            std::path::Component::ParentDir => return false,
            std::path::Component::CurDir => {}
            other => normalised.push(other.as_os_str()),
        }
    }
    normalised.starts_with(&canonical_root)
}

/// Verify SHA-256 checksums of all files in an extracted archive.
///
/// # Errors
///
/// Returns an error if any file's checksum does not match the manifest.
fn verify_archive_checksums(extract_dir: &Path, manifest: &ArchiveManifest) -> Result<()> {
    use sha2::{Digest, Sha256};

    for (file_path, expected_hash) in &manifest.files {
        // Every manifest key is attacker-controlled content: confine it to the
        // extraction directory the way `unpack_archive_checked` confines entry
        // paths, or a key like `/etc/shadow` or `../../x` turns the verifier
        // into a hash oracle over any local file (and a character device like
        // `/dev/zero` into a hang).
        let key = Path::new(file_path);
        if key.is_absolute() || !path_within_root(key, extract_dir) {
            return Err(anyhow!(
                "Checksum verification failed: manifest path '{}' escapes the \
                 extraction directory",
                file_path
            ));
        }
        let full_path = extract_dir.join(key);
        // `symlink_metadata` does not follow links: require a regular file so a
        // symlink entry cannot redirect the read outside the extraction dir.
        let metadata = fs::symlink_metadata(&full_path).with_context(|| {
            format!("Checksum verification failed: missing file '{}'", file_path)
        })?;
        if !metadata.file_type().is_file() {
            return Err(anyhow!(
                "Checksum verification failed: '{}' is not a regular file",
                file_path
            ));
        }

        let file = File::open(&full_path)
            .with_context(|| format!("Failed to open file: {}", full_path.display()))?;
        let mut reader = BufReader::new(file);
        let mut hasher = Sha256::new();

        let mut buf = vec![0u8; HASH_READ_BUF_BYTES];
        loop {
            let n = std::io::Read::read(&mut reader, &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }

        let actual_hash = hex::encode(hasher.finalize());
        if actual_hash != *expected_hash {
            return Err(anyhow!(
                "Checksum verification failed for '{}': expected {}, got {}",
                file_path,
                expected_hash,
                actual_hash
            ));
        }
    }

    Ok(())
}

/// Cron job export structure for import.
#[derive(Debug, Clone, Deserialize)]
struct CronEventExport {
    /// Exported event id; maps the job's loop-state file to its new id.
    id: String,
    agent_type: String,
    prompt: String,
    // reason: schedule_form is parsed to preserve round-trip fidelity but unused here.
    #[allow(dead_code)]
    schedule_form: String,
    // reason: start_at is read from export payloads but not needed for re-import.
    #[allow(dead_code)]
    start_at: Option<String>,
    // reason: the interval is re-derived from schedule_raw on import.
    #[allow(dead_code)]
    duration_secs: Option<i64>,
    schedule_raw: String,
    /// Whether the job was enabled; a disabled job stays disabled.
    enabled: bool,
    // reason: next_due is informational from the export and not used on import.
    #[allow(dead_code)]
    next_due: String,
    // reason: created_at is preserved for audit traceability but not consumed.
    #[allow(dead_code)]
    created_at: String,
    // reason: last_fired is historical metadata that is not re-imported.
    #[allow(dead_code)]
    last_fired: Option<String>,
    /// Whether the job runs in stateful loop mode.
    stateful: bool,
    /// Whether each run restarts the event's session from an empty history.
    ///
    /// Consumed on import so a `--keep-session` schedule keeps its history
    /// across the round trip. An archive written before the option existed has
    /// no such key and defaults to `true`, which is what those runs did.
    #[serde(default = "reset_session_default")]
    reset_session: bool,
}

/// Default for [`CronEventExport::reset_session`] when the key is absent.
const fn reset_session_default() -> bool {
    true
}

/// Compute SHA-256 hash of a file.
fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};

    let file =
        File::open(path).with_context(|| format!("Failed to open file: {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();

    let mut buf = vec![0u8; HASH_READ_BUF_BYTES];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    let result = hasher.finalize();
    Ok(hex::encode(result))
}

/// Create a tar.gz archive from a directory.
fn create_tarball(source_dir: &Path, output_path: &Path) -> Result<()> {
    let file = File::create(output_path)
        .with_context(|| format!("Failed to create archive: {}", output_path.display()))?;
    write_tarball(source_dir, file)?;
    Ok(())
}

/// Write `source_dir` as a gzip-compressed tarball into `writer` and return
/// the writer once the gzip stream is complete.
///
/// Split from [`create_tarball`] so the gzip completion path can be tested
/// against a failing writer.
fn write_tarball<W: std::io::Write>(source_dir: &Path, writer: W) -> Result<W> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::Builder;

    let encoder = GzEncoder::new(writer, Compression::default());
    let mut tar = Builder::new(encoder);

    // Add all files and directories
    for entry in walkdir::WalkDir::new(source_dir) {
        let entry = entry?;
        let path = entry.path();
        let relative_path = path.strip_prefix(source_dir)?;

        // Skip the root directory itself
        if relative_path.as_os_str().is_empty() {
            continue;
        }

        let relative_str = relative_path.to_string_lossy().to_string();

        if path.is_file() {
            tar.append_path_with_name(path, &relative_str)?;
        } else if path.is_dir() {
            tar.append_dir_all(&relative_str, path)?;
        }
    }

    // `Builder::finish` only writes the tar end blocks into the encoder; the
    // buffered deflate data and the gzip CRC trailer are written when the
    // encoder finishes. Dropping it instead would swallow a write error there
    // (e.g. a full disk) and report a truncated archive as success.
    let encoder = tar.into_inner()?;
    Ok(encoder.finish()?)
}

#[cfg(test)]
#[path = "../../tests/inline/archive_tests.rs"]
mod tests;
