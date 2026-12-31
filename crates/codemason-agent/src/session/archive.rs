//! Portable session archive export (spec `piegap` FR-006).
//!
//! This module provides functionality to export a session into a portable
//! archive file containing:
//! - A manifest with SHA-256 checksums of all files
//! - The session transcript (messages)
//! - Sidecars of the session (trigger rules, scheduled jobs, loop state)
//! - On request, what its turns cost; an import does not read this
//!
//! The archive is a `.tar.gz` file that can be imported back into codemason
//! or inspected manually.
//!
//! The loop state of a job is in the `loop-state` folder of the job's folder.
//! It is never read or written through a symlink there, so that neither a
//! cloned project nor an archive can reach another file.
//!
//! Depends on `codemason-storage` and on the folder rules of
//! [`scheduled::job`](crate::scheduled::job).

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::message;
use crate::scheduled::job::canonical;
use codemason_storage::storage::{RunCostSummaryRow, SessionKind, Storage, StoredCostPart};
use codemason_types::trigger::TriggerRule;
use codemason_types::{AppJob, JobWork};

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
    /// Number of scheduled jobs exported. An archive of an older version does
    /// not have it.
    #[serde(default)]
    pub job_count: usize,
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
    /// Include scheduled jobs in the export.
    pub include_jobs: bool,
    /// Include loop state files in the export.
    pub include_loop_state: bool,
    /// Include what the turns of the session cost, as `cost.json`, without the
    /// costs of its sub-agents. An import ignores it.
    pub include_cost: bool,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            include_triggers: true,
            include_jobs: true,
            include_loop_state: true,
            include_cost: false,
        }
    }
}

/// The content of `cost.json`.
#[derive(Serialize)]
struct CostExport {
    /// The turns, oldest first.
    turns: Vec<RunCostSummaryRow>,
    /// What each turn cost by provider, model and purpose; `run_id` is the id of
    /// the turn, or null for a request outside a turn.
    parts: Vec<StoredCostPart>,
}

/// Export a session to a portable archive file.
///
/// Creates a `.tar.gz` archive containing:
/// - `manifest.json` - archive metadata and SHA-256 checksums
/// - `transcript.json` - session messages as JSON array
/// - `triggers.json` - trigger rules (if enabled)
/// - `scheduled_jobs.json` - scheduled job definitions (if enabled)
/// - `loop-state/` - loop state files for stateful scheduled jobs (if enabled)
/// - `cost.json` - the turns of the session and the parts of their cost (if enabled). The costs of
///   its sub-agents are left out: they belong to sessions of their own.
///
/// # Arguments
///
/// * `storage` - Storage backend to read messages and scheduled jobs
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

    // Get the jobs if enabled. Only the jobs of this session are exported:
    // the table holds the jobs of every session and project, and their prompts
    // do not belong in this archive.
    let jobs: Vec<AppJob> = if config.include_jobs {
        storage
            .list_app_jobs_of_session(session_id)
            .context("Failed to list scheduled jobs")?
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

    // Write scheduled_jobs.json if enabled
    let job_count = jobs.len();
    let mut loop_state_count = 0;
    if config.include_jobs {
        let exports = jobs
            .iter()
            .filter_map(|job| JobExport::from_job(job).transpose())
            .collect::<Result<Vec<_>>>()?;

        let jobs_path = temp_path.join("scheduled_jobs.json");
        let jobs_json =
            serde_json::to_string_pretty(&exports).context("Failed to serialize scheduled jobs")?;
        fs::write(&jobs_path, &jobs_json).context("Failed to write scheduled_jobs.json")?;

        // Copy loop state files if enabled
        if config.include_loop_state {
            let loop_state_dir = temp_path.join("loop-state");
            fs::create_dir_all(&loop_state_dir).context("Failed to create loop-state directory")?;

            for job in jobs.iter().filter(|job| job.stateful) {
                if copy_loop_state(job, &loop_state_dir)? {
                    loop_state_count += 1;
                }
            }
        }
    }

    // Write cost.json if enabled
    let cost_path = temp_path.join("cost.json");
    if config.include_cost {
        let costs = CostExport {
            turns: storage
                .list_run_cost_summaries(session_id)
                .context("Failed to read the cost of the turns")?,
            parts: storage
                .session_cost_parts(session_id)
                .context("Failed to read the parts of the cost")?,
        };
        let cost_json =
            serde_json::to_string_pretty(&costs).context("Failed to serialize the cost")?;
        fs::write(&cost_path, cost_json).context("Failed to write cost.json")?;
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

    // Hash scheduled_jobs.json if present
    if config.include_jobs {
        let jobs_path = temp_path.join("scheduled_jobs.json");
        let jobs_hash = sha256_file(&jobs_path)?;
        file_checksums.insert("scheduled_jobs.json".to_string(), jobs_hash);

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

    // Hash cost.json if present
    if config.include_cost {
        file_checksums.insert("cost.json".to_string(), sha256_file(&cost_path)?);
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
        job_count,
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
    /// Activate scheduled jobs from the archive.
    pub activate_jobs: bool,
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
            activate_jobs: false,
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
    /// Number of scheduled jobs imported.
    pub jobs_imported: usize,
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
/// * `storage` - Storage backend to write messages and scheduled jobs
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

    // Parse trigger rules and every job before the first persistent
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

    // A bad schedule found mid-import would leave a partial import, so every
    // job is built before the first persistent write.
    let session_id = uuid::Uuid::new_v4().to_string();
    let mut exports: Vec<JobExport> = Vec::new();
    if config.activate_jobs {
        let jobs_path = temp_dir.path().join("scheduled_jobs.json");
        if jobs_path.exists() {
            let jobs_content =
                fs::read_to_string(&jobs_path).context("Failed to read scheduled_jobs.json")?;
            exports = serde_json::from_str(&jobs_content)
                .context("Failed to parse scheduled_jobs.json")?;
        }
    }

    let mut jobs: Vec<AppJob> = Vec::with_capacity(exports.len());
    let mut imported_ids: HashMap<String, String> = HashMap::new();
    for export in exports {
        let old_id = export.id.clone();
        let job = export.into_job(&session_id)?;
        imported_ids.insert(old_id, job.id.clone());
        jobs.push(job);
    }

    // Read every loop state file to restore before the first persistent write.
    let loop_state = if config.restore_loop_state {
        read_archived_loop_state(&temp_dir.path().join("loop-state"), &imported_ids)?
    } else {
        Vec::new()
    };
    // Each rule gets a fresh id (importing one archive twice must not
    // collide) and stays off unless `activate_triggers` asks for it.
    for trigger in &mut triggers {
        trigger.id = codemason_types::trigger::TriggerRuleId::new();
        trigger.enabled = trigger.enabled && config.activate_triggers;
    }

    let mut import = NewSession {
        id: session_id,
        directory: session_dir,
        messages,
        triggers,
        jobs,
        loop_state,
    };
    let mut written = Written::default();
    let project_id = match import.store(storage, &mut written) {
        Ok(project_id) => project_id,
        Err(error) => {
            written.remove(storage, &import.id);
            return Err(error);
        }
    };

    Ok(ImportResult {
        project_id,
        messages_imported: import.messages.len(),
        triggers_imported: import.triggers.len(),
        jobs_imported: import.jobs.len(),
        loop_state_files_restored: import.loop_state.len(),
        checksums_verified: config.verify_checksums,
        session_id: import.id,
    })
}

/// Everything that an import stores, read and checked before the first write.
/// [`NewSession::store`] sets the folder of the jobs, once it exists.
struct NewSession {
    id: String,
    directory: PathBuf,
    messages: Vec<message::Message>,
    triggers: Vec<TriggerRule>,
    jobs: Vec<AppJob>,
    /// The new id of a job and its loop state.
    loop_state: Vec<(String, Vec<u8>)>,
}

/// What an import has written outside the session's own rows, for removal
/// when a later write fails.
#[derive(Default)]
struct Written {
    jobs: Vec<String>,
    files: Vec<PathBuf>,
    /// The folders that were made, each after its parent.
    folders: Vec<PathBuf>,
}

impl NewSession {
    /// Stores the session and returns the id of its project, noting in
    /// `written` what is there to remove if this fails.
    fn store(&mut self, storage: &Storage, written: &mut Written) -> Result<String> {
        written.create_folders(&self.directory)?;
        // Jobs store their folder in canonical form, which links are resolved
        // in only once it exists, and their session works in the same one. A
        // session with jobs is of the kind that has a clock and may be reset
        // by them.
        let kind = if self.jobs.is_empty() {
            SessionKind::Interactive
        } else {
            let cwd = std::env::current_dir().context("Failed to read the working directory")?;
            self.directory = canonical(cwd.join(&self.directory));
            let folder = self.directory.display().to_string();
            for job in &mut self.jobs {
                job.directory.clone_from(&folder);
            }
            SessionKind::Scheduled
        };
        // Refused before anything is stored.
        if !self.loop_state.is_empty() {
            loop_state_folder(&self.directory)?;
        }
        storage.create_session_with(&self.id, &self.directory.to_string_lossy(), None, kind)?;
        // Storage attached the session to the project of its directory.
        let project_id = storage
            .get_session(&self.id)?
            .map(|row| row.project_id)
            .unwrap_or_default();

        for msg in &self.messages {
            // Re-parent each message into the new session with a fresh ID
            storage.create_message(&message::Message {
                id: uuid::Uuid::new_v4().to_string(),
                session_id: self.id.clone(),
                role: msg.role.clone(),
                parts: msg.parts.clone(),
                created_at: msg.created_at,
                updated_at: msg.updated_at,
                edit_seq: 0,
            })?;
        }
        for trigger in &self.triggers {
            storage
                .insert_trigger_rule(&self.id, trigger)
                .context("Failed to store an imported trigger rule")?;
        }
        // Before the jobs: a job may be run as soon as it is stored.
        self.write_loop_state(written)?;
        for job in &self.jobs {
            if !storage.insert_app_job(job)? {
                return Err(anyhow!("A scheduled job named {} already exists", job.id));
            }
            written.jobs.push(job.id.clone());
        }
        Ok(project_id)
    }

    /// Writes the loop state files into the folder of the session.
    fn write_loop_state(&self, written: &mut Written) -> Result<()> {
        if self.loop_state.is_empty() {
            return Ok(());
        }
        let folder = if let Some(folder) = loop_state_folder(&self.directory)? {
            folder
        } else {
            let folder = self.directory.join(LOOP_STATE_DIR);
            fs::create_dir(&folder).with_context(|| {
                format!(
                    "Failed to create loop-state directory: {}",
                    folder.display()
                )
            })?;
            written.folders.push(folder.clone());
            folder
        };
        for (job_id, contents) in &self.loop_state {
            let path = folder.join(format!("{job_id}.txt"));
            let failed = || format!("Failed to restore loop state file: {}", path.display());
            // Never through a file or link that is there already.
            let mut file = File::create_new(&path).with_context(failed)?;
            written.files.push(path.clone());
            file.write_all(contents).with_context(failed)?;
        }
        Ok(())
    }
}

impl Written {
    /// Makes `folder` and its missing parents, noting each one that it made.
    fn create_folders(&mut self, folder: &Path) -> Result<()> {
        if folder.exists() {
            return Ok(());
        }
        let missing: Vec<&Path> = folder
            .ancestors()
            .take_while(|path| !path.as_os_str().is_empty() && !path.exists())
            .collect();
        for path in missing.into_iter().rev() {
            match fs::create_dir(path) {
                Ok(()) => self.folders.push(path.to_path_buf()),
                // Made by another process meanwhile: not ours to remove.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {}
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("Failed to create session directory: {}", path.display())
                    });
                }
            }
        }
        Ok(())
    }

    /// Removes what a failed import of session `session_id` left behind. What
    /// cannot be removed is logged.
    fn remove(&self, storage: &Storage, session_id: &str) {
        for job_id in &self.jobs {
            if let Err(error) = storage.delete_app_job(job_id) {
                tracing::warn!(job = %job_id, error = %error, "failed to roll back an imported job");
            }
        }
        for path in &self.files {
            if let Err(error) = fs::remove_file(path) {
                tracing::warn!(
                    path = %path.display(),
                    error = %error,
                    "failed to roll back an imported loop state file"
                );
            }
        }
        // Inner ones first. `remove_dir` leaves a folder that is not empty.
        for folder in self.folders.iter().rev() {
            if let Err(error) = fs::remove_dir(folder) {
                tracing::warn!(
                    path = %folder.display(),
                    error = %error,
                    "failed to roll back a folder made by an import"
                );
            }
        }
        if let Err(error) = storage.delete_session(session_id) {
            tracing::warn!(
                session_id = %session_id,
                error = %error,
                "failed to roll back an imported session"
            );
        }
    }
}

/// The folder in a job's folder that holds its loop state.
const LOOP_STATE_DIR: &str = "loop-state";

/// The `loop-state` folder of `job_folder`, if there is one.
///
/// # Errors
///
/// Returns an error if the name is taken by anything but a folder, a symlink
/// included, or cannot be looked at.
fn loop_state_folder(job_folder: &Path) -> Result<Option<PathBuf>> {
    let folder = job_folder.join(LOOP_STATE_DIR);
    match fs::symlink_metadata(&folder) {
        Ok(found) if found.is_dir() => Ok(Some(folder)),
        Ok(_) => Err(anyhow!(
            "loop-state is not a directory: {}",
            folder.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e)
            .with_context(|| format!("Failed to read loop-state directory: {}", folder.display())),
    }
}

/// Copies the loop state of `job` into `dest`. Returns `false` when there is
/// none, or when it is not a regular file in a real folder.
fn copy_loop_state(job: &AppJob, dest: &Path) -> Result<bool> {
    if !codemason_types::valid_job_id(&job.id) {
        tracing::warn!(job_id = %job.id, "skipping loop state for an unsafe job id");
        return Ok(false);
    }
    let folder = match loop_state_folder(Path::new(&job.directory)) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Ok(false),
        Err(error) => {
            tracing::warn!(job_id = %job.id, error = %error, "skipping loop state");
            return Ok(false);
        }
    };
    let name = format!("{}.txt", job.id);
    let source = folder.join(&name);
    match fs::symlink_metadata(&source) {
        Ok(found) if found.is_file() => {}
        Ok(_) => {
            tracing::warn!(path = %source.display(), "skipping loop state that is not a file");
            return Ok(false);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Failed to read loop state file: {}", source.display()));
        }
    }
    fs::copy(&source, dest.join(name))
        .with_context(|| format!("Failed to copy loop state file: {}", source.display()))?;
    Ok(true)
}

/// Reads the loop state in the extracted folder `dir` of the jobs that are
/// imported, under their new ids. `imported_ids` maps an exported id to the
/// new one.
fn read_archived_loop_state(
    dir: &Path,
    imported_ids: &HashMap<String, String>,
) -> Result<Vec<(String, Vec<u8>)>> {
    let mut found = Vec::new();
    if !dir.exists() {
        return Ok(found);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // A symlink in the archive would be read *through*: pulling the linked
        // local file into the imported job's loop state. `DirEntry::file_type`
        // does not follow symlinks, so only a regular file is restored.
        if !entry.file_type()?.is_file() {
            tracing::warn!(
                entry = %entry.path().display(),
                "ignoring non-regular loop-state archive entry"
            );
            continue;
        }
        let path = entry.path();
        // State is keyed by job id. Only state whose job was imported is
        // restored, under the new id: the exported id may name a live job
        // whose state must not be overwritten.
        let Some(new_id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|old_id| imported_ids.get(old_id))
        else {
            continue;
        };
        let contents = fs::read(&path)
            .with_context(|| format!("Failed to read loop state file: {}", path.display()))?;
        found.push((new_id.clone(), contents));
    }
    Ok(found)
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

/// A job as `scheduled_jobs.json` holds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JobExport {
    /// Exported job id; maps the job's loop-state file to its new id.
    id: String,
    agent_type: String,
    prompt: String,
    /// The form of the schedule, derived from `schedule_raw`.
    schedule_form: String,
    start_at: Option<String>,
    /// The interval, derived from `schedule_raw`.
    duration_secs: Option<i64>,
    schedule_raw: String,
    /// Whether the job was enabled; a disabled job stays disabled.
    enabled: bool,
    next_due: String,
    created_at: String,
    last_fired: Option<String>,
    /// Whether the job runs in stateful loop mode.
    stateful: bool,
    /// Whether each run restarts the job's session from an empty history.
    ///
    /// Consumed on import so a `--keep-session` schedule keeps its history
    /// across the round trip.
    reset_session: bool,
}

impl JobExport {
    /// The archive form of `job`; `None` for a job that runs a workflow, which
    /// an archive leaves out.
    fn from_job(job: &AppJob) -> Result<Option<Self>> {
        let JobWork::Agent { agent, prompt } = &job.work else {
            return Ok(None);
        };
        let schedule = job
            .parsed_schedule()
            .with_context(|| format!("Invalid schedule for scheduled job {}", job.id))?;
        let form = serde_json::to_value(schedule.form)?;
        Ok(Some(Self {
            id: job.id.clone(),
            agent_type: agent.clone(),
            prompt: prompt.clone(),
            schedule_form: form.as_str().unwrap_or_default().to_string(),
            start_at: job.start_at.map(|at| at.to_rfc3339()),
            duration_secs: schedule.duration_secs,
            schedule_raw: job.schedule.clone(),
            enabled: job.enabled,
            next_due: job.next_due.to_rfc3339(),
            created_at: job.created_at.to_rfc3339(),
            last_fired: job.last_fired.map(|at| at.to_rfc3339()),
            stateful: job.stateful,
            reset_session: job.reset_session,
        }))
    }

    /// A job with a new id for `session_id`, in no folder yet.
    ///
    /// The schedule text is read again, as every creation path does, but the
    /// archived start takes the place of the one in the text: a clock time such
    /// as `5pm` would otherwise mean another day, and a one-shot that has run
    /// would be due again. The due time is computed from that start.
    fn into_job(self, session_id: &str) -> Result<AppJob> {
        let start_at = self
            .start_at
            .as_deref()
            .map(DateTime::parse_from_rfc3339)
            .transpose()
            .with_context(|| {
                format!(
                    "Invalid start time {:?} for scheduled job {}",
                    self.start_at.as_deref().unwrap_or_default(),
                    self.id
                )
            })?
            .map(|at| at.with_timezone(&Utc));
        let now = Utc::now();
        let mut job = AppJob::new(
            uuid::Uuid::new_v4().to_string(),
            self.agent_type,
            self.prompt,
            String::new(),
            &self.schedule_raw,
            now,
        )
        .with_context(|| {
            format!(
                "Invalid schedule {:?} for scheduled job {}",
                self.schedule_raw, self.id
            )
        })?;
        if let Some(start) = start_at {
            job.start_at = Some(start);
            job.next_due = job.parsed_schedule()?.initial_next_due(now);
        }
        job.session_id = Some(session_id.to_string());
        job.enabled = self.enabled;
        job.stateful = self.stateful;
        job.reset_session = self.reset_session;
        Ok(job)
    }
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
