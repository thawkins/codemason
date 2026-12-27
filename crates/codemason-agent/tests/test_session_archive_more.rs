//! Additional tests-only coverage for the session archive export/import
//! (`codemason_agent::session::archive`).
//!
//! Covers the optional-sidecar branches the sibling `test_session_archive.rs`
//! leaves out: trigger-rule export/import, job export/import, loop-state
//! copy round-trips, checksum-mismatch rejection, and the SEC-codemason-agent-002
//! archive-entry escape/bomb guards. Crafted archives are built by hand with a
//! minimal raw tar writer so no `tar`/`flate2` dev-dependency is required, and
//! the global-state directory is redirected to a temp dir so the loop-state
//! paths never touch the real `~/.config/codemason`.

#![allow(unsafe_code, clippy::await_holding_lock)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::scheduled::{AppJobError, set_app_job_enabled};
use codemason_agent::session::archive::{
    ArchiveConfig, ImportConfig, export_session_archive, import_session_archive,
};
use codemason_agent::storage::Storage;
use codemason_storage::SessionKind;
use codemason_types::AppJob;
use codemason_types::message::Message;
use codemason_types::schedule::ScheduleForm;
use serde_json::json;

// ---------------------------------------------------------------------------
// Global-state isolation: redirect XDG_CONFIG_HOME so loop-state I/O lands in
// a temp dir. Process-global mutation is serialised with the crate-wide
// `global_env_lock` and the guard restores the previous value on drop.
// ---------------------------------------------------------------------------

struct EnvGuard {
    key: &'static str,
    prev: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: process-global mutation, serialised by `global_env_lock`.
        unsafe { std::env::set_var(key, value) };
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: restoring the value saved in `set`.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

fn seeded_storage() -> (Arc<Storage>, String) {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let session_id = "sess-archive-more".to_string();
    storage
        .create_session(&session_id, "/tmp/project")
        .expect("create session");
    storage
        .create_message(&Message::user_text(&session_id, "hello"))
        .expect("user message");
    storage
        .create_message(&Message::assistant_text(&session_id, "hi"))
        .expect("assistant message");
    (storage, session_id)
}

/// Enters a folder and returns to the previous one on drop. The caller holds
/// `global_env_lock` for as long as the guard lives.
struct CwdGuard(PathBuf);

impl CwdGuard {
    fn enter(dir: &Path) -> Self {
        let prev = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(dir).expect("enter folder");
        Self(prev)
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        if let Err(e) = std::env::set_current_dir(&self.0) {
            eprintln!("could not restore the cwd: {e}");
        }
    }
}

/// A job of session `session_id` in `folder`, stored.
fn stored_job(
    storage: &Storage,
    id: &str,
    session_id: &str,
    folder: &Path,
    prompt: &str,
    change: impl FnOnce(&mut AppJob),
) {
    let mut job = AppJob::new(
        id.to_string(),
        "general".to_string(),
        prompt.to_string(),
        folder.display().to_string(),
        "every 5m",
        chrono::Utc::now(),
    )
    .expect("job");
    job.session_id = Some(session_id.to_string());
    change(&mut job);
    assert!(storage.insert_app_job(&job).expect("insert job"));
}

/// The canonical form of a temp folder, as jobs store it.
fn canon(dir: &Path) -> PathBuf {
    dunce::canonicalize(dir).expect("canonical folder")
}

/// Writes the loop state of job `id` in `folder`.
fn write_state(folder: &Path, id: &str, text: &str) {
    let dir = folder.join("loop-state");
    std::fs::create_dir_all(&dir).expect("loop-state dir");
    std::fs::write(dir.join(format!("{id}.txt")), text).expect("loop state file");
}

/// The loop state of job `id` in `folder`.
fn read_state(folder: &Path, id: &str) -> String {
    std::fs::read_to_string(folder.join("loop-state").join(format!("{id}.txt")))
        .expect("loop state under the job's id")
}

// ---------------------------------------------------------------------------
// Minimal raw tar + gzip writer (so crafted/escaping archives can be built).
// ---------------------------------------------------------------------------

fn raw_entry(name: &str, data: &[u8]) -> Vec<u8> {
    raw_typed_entry(name, data, b'0', "")
}

/// A tar symlink entry (`name` -> `target`), for testing that an archive
/// cannot carry a link that the importer copies through.
fn raw_symlink_entry(name: &str, target: &str) -> Vec<u8> {
    raw_typed_entry(name, &[], b'2', target)
}

fn raw_typed_entry(name: &str, data: &[u8], typeflag: u8, linkname: &str) -> Vec<u8> {
    let mut header = [0u8; 512];
    let nb = name.as_bytes();
    header[..nb.len()].copy_from_slice(nb);
    let lb = linkname.as_bytes();
    header[157..157 + lb.len()].copy_from_slice(lb);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size = format!("{:011o}\0", data.len());
    header[124..136].copy_from_slice(size.as_bytes());
    let mtime = format!("{:011o}\0", 0u64);
    header[136..148].copy_from_slice(mtime.as_bytes());
    header[148..156].copy_from_slice(b"        ");
    header[156] = typeflag;
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());

    let mut out = header.to_vec();
    out.extend_from_slice(data);
    let pad = (512 - (data.len() % 512)) % 512;
    out.extend(std::iter::repeat_n(0u8, pad));
    out
}

/// Write a `.tar.gz` archive from already-built raw tar entries.
fn write_crafted_raw_archive(path: &Path, entries: &[Vec<u8>]) {
    let mut raw = Vec::new();
    for entry in entries {
        raw.extend_from_slice(entry);
    }
    raw.extend(std::iter::repeat_n(0u8, 1024));
    std::fs::write(path, gzip(&raw)).expect("write archive");
}

fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::default());
        encoder.write_all(raw).expect("gzip write");
        encoder.finish().expect("gzip finish");
    }
    buf
}

/// Write a `.tar.gz` archive built from `(name, bytes)` pairs (paths taken
/// verbatim, so an escaping `../` name survives into the archive).
fn write_crafted_archive(path: &Path, entries: &[(&str, &[u8])]) {
    let mut raw = Vec::new();
    for (name, data) in entries {
        raw.extend(raw_entry(name, data));
    }
    raw.extend(std::iter::repeat_n(0u8, 1024));
    std::fs::write(path, gzip(&raw)).expect("write archive");
}

fn manifest_json(session_directory: &str, files: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "manifest_version": 1,
        "session_id": "crafted",
        "session_title": "Crafted",
        "session_directory": session_directory,
        "created_at": "2024-01-01T00:00:00Z",
        "message_count": 0,
        "trigger_count": 0,
        "job_count": 0,
        "loop_state_count": 0,
        "files": files,
        "sensitivity_warning": "warning",
    }))
    .expect("manifest json")
}

// ---------------------------------------------------------------------------
// Round-trip with every optional sidecar enabled.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn export_and_import_round_trip_all_sidecars() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());

    // Seed a stateful job and a matching loop-state file in its folder, so the
    // export copies it into the archive.
    let source = crate::test_temp_dir().expect("source folder");
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let session_id = "sess-sidecars".to_string();
    storage
        .create_session(&session_id, "/tmp/project")
        .expect("create session");
    storage
        .create_message(&Message::user_text(&session_id, "go"))
        .expect("user message");

    // A session archive carries only the jobs bound to that session.
    stored_job(
        &storage,
        "job-1",
        &session_id,
        source.path(),
        "do the thing",
        |job| job.stateful = true,
    );
    write_state(source.path(), "job-1", "loop state body");

    storage
        .insert_trigger_rule(
            &session_id,
            &codemason_types::trigger::TriggerRule::new("a.flag exists", "run the tests"),
        )
        .expect("create rule");

    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("sidecars.tar.gz");
    let export_config = ArchiveConfig {
        include_triggers: true,
        include_jobs: true,
        include_loop_state: true,
        include_cost: false,
    };
    export_session_archive(&storage, &session_id, &archive_path, &export_config)
        .expect("export with sidecars");
    assert!(archive_path.exists());

    // Import everything back into a fresh store.
    let target = Arc::new(Storage::open_in_memory().expect("target storage"));
    let import_config = ImportConfig {
        activate_triggers: true,
        activate_jobs: true,
        restore_loop_state: true,
        verify_checksums: true,
        import_triggers: true,
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import with sidecars");

    assert_eq!(result.messages_imported, 1);
    assert_eq!(result.triggers_imported, 1, "the trigger rule is imported");
    assert_eq!(result.jobs_imported, 1, "the scheduled job is imported");
    assert_eq!(
        result.loop_state_files_restored, 1,
        "the loop state is restored"
    );
    assert!(result.checksums_verified);
    let imported_jobs = target.list_app_jobs().expect("list jobs");
    assert_eq!(imported_jobs.len(), 1);
    let imported = target
        .list_trigger_rules_for(&result.session_id)
        .expect("list rules");
    assert_eq!(imported.len(), 1);
    assert!(
        imported[0].rule.enabled,
        "activate_triggers keeps the rule on"
    );
    // Import re-keys the restored loop state under the imported job's fresh id;
    // reading `job-1.txt` back would only see the file the test seeded.
    assert_eq!(
        read_state(into.path(), &imported_jobs[0].id),
        "loop state body"
    );
}

// ---------------------------------------------------------------------------
// Session behaviour of a job survives the round trip.
// ---------------------------------------------------------------------------

/// A schedule created with `--keep-session` (`reset_session = false`) must come
/// back out of an archive still keeping its session history, rather than
/// silently reverting to a restart-each-run event.
#[tokio::test]
async fn export_and_import_preserves_a_keep_session_job() {
    let (storage, session_id) = seeded_storage();
    stored_job(
        &storage,
        "job-keep",
        &session_id,
        Path::new("/tmp/project"),
        "continue the work",
        |job| job.reset_session = false,
    );

    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("keep-session.tar.gz");
    let export_config = ArchiveConfig {
        include_jobs: true,
        ..Default::default()
    };
    export_session_archive(&storage, &session_id, &archive_path, &export_config).expect("export");

    let target = Arc::new(Storage::open_in_memory().expect("target storage"));
    let import_config = ImportConfig {
        activate_jobs: true,
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(result.jobs_imported, 1, "the scheduled job is imported");

    let imported = target.list_app_jobs().expect("list jobs");
    assert_eq!(imported.len(), 1);
    assert!(
        !imported[0].reset_session,
        "a keep-session schedule must stay keep-session after a round trip"
    );
}

/// An archive written before the `reset_session` key existed carries no such
/// field; importing it must keep the old restart-each-run behaviour.
#[tokio::test]
async fn import_defaults_a_job_without_a_reset_session_key_to_restart() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("legacy-jobs.tar.gz");
    let jobs = serde_json::to_vec(&json!([{
        "id": "job-legacy",
        "agent_type": "general",
        "prompt": "old archive entry",
        "schedule_form": "repeat_now",
        "start_at": null,
        "duration_secs": 300,
        "schedule_raw": "every 5m",
        "enabled": true,
        "next_due": "2024-01-01T00:00:00Z",
        "created_at": "2024-01-01T00:00:00Z",
        "last_fired": null,
        "stateful": false,
    }]))
    .expect("jobs json");

    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        verify_checksums: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.jobs_imported, 1, "the scheduled job is imported");

    let imported = storage.list_app_jobs().expect("list jobs");
    assert_eq!(imported.len(), 1);
    assert!(
        imported[0].reset_session,
        "an archive with no reset_session key must keep the restart behaviour"
    );
}

#[tokio::test]
async fn export_triggers_without_an_engine_yields_no_rules() {
    // `include_triggers` with `None` for the engine maps to an empty list.
    let (storage, session_id) = seeded_storage();
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("no-engine.tar.gz");
    export_session_archive(
        &storage,
        &session_id,
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect("export");

    let target = Arc::new(Storage::open_in_memory().expect("target storage"));
    let import_config = ImportConfig {
        import_triggers: true,
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(result.triggers_imported, 0);
}

// ---------------------------------------------------------------------------
// Crafted archives: checksum, escape and manifest branches.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn import_rejects_a_checksum_mismatch() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("bad-hash.tar.gz");
    let transcript = b"[]";
    write_crafted_archive(
        &archive_path,
        &[
            (
                "manifest.json",
                &manifest_json(
                    "/tmp",
                    json!({ "transcript.json": "0000000000000000000000000000000000000000000000000000000000000000" }),
                ),
            ),
            ("transcript.json", &transcript[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a checksum mismatch must be rejected");
    assert!(
        err.to_string().contains("Checksum verification failed for"),
        "err: {err}"
    );
}

#[tokio::test]
async fn import_rejects_a_missing_manifest_file() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("missing-entry.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[
            (
                "manifest.json",
                &manifest_json(
                    "/tmp",
                    json!({ "absent.json": "0000000000000000000000000000000000000000000000000000000000000000" }),
                ),
            ),
            ("transcript.json", b"[]"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a missing manifest file must be rejected");
    assert!(err.to_string().contains("missing file"), "err: {err}");
}

#[tokio::test]
async fn import_rejects_an_archive_entry_that_escapes_the_extraction_dir() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("escape.tar.gz");
    // An entry path with a parent component must be refused by the guarded
    // unpack before it can write outside the temp dir (SEC-codemason-agent-002).
    write_crafted_archive(
        &archive_path,
        &[
            ("../escape.txt", b"owned"),
            ("manifest.json", &manifest_json("/tmp", json!({}))),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("an escaping entry must be rejected");
    assert!(
        err.to_string().contains("escapes the extraction directory"),
        "err: {err}"
    );
}

#[tokio::test]
async fn import_falls_back_to_cwd_when_manifest_directory_escapes() {
    let _lock = crate::global_env_lock();
    // A manifest `session_directory` outside the working dir is ignored: the
    // import proceeds in the cwd and records the archived value as metadata.
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("escape-dir.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[
            (
                "manifest.json",
                &manifest_json("/etc/should-not-be-used", json!({})),
            ),
            ("transcript.json", b"[]"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let result = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect("import falls back to the cwd");
    assert_eq!(result.messages_imported, 0);
    let session = storage
        .get_session(&result.session_id)
        .expect("get session")
        .expect("session present");
    let cwd = std::env::current_dir().expect("cwd");
    assert_eq!(PathBuf::from(&session.directory), cwd);
}

#[tokio::test]
async fn import_without_checksum_verification_skips_hash_check() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("skip-hash.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[
            (
                "manifest.json",
                &manifest_json("/tmp", json!({ "transcript.json": "deadbeef" })),
            ),
            ("transcript.json", b"[]"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        verify_checksums: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("checksum check disabled");
    assert!(!result.checksums_verified);
}

#[tokio::test]
async fn import_reports_a_missing_manifest() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("no-manifest.tar.gz");
    write_crafted_archive(&archive_path, &[("transcript.json", b"[]")]);

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a missing manifest must be rejected");
    assert!(err.to_string().contains("manifest.json"), "err: {err}");
}

#[tokio::test]
async fn import_reports_a_malformed_manifest() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("bad-manifest.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", b"{ not json }"),
            ("transcript.json", b"[]"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a malformed manifest must be rejected");
    assert!(err.to_string().contains("parse manifest"), "err: {err}");
}

#[tokio::test]
async fn import_reports_a_malformed_transcript() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("bad-transcript.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"{ not a list }"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a malformed transcript must be rejected");
    assert!(err.to_string().contains("parse transcript"), "err: {err}");
}

#[tokio::test]
async fn import_reports_a_missing_transcript() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("no-transcript.tar.gz");
    write_crafted_archive(
        &archive_path,
        &[("manifest.json", &manifest_json("/tmp", json!({})))],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("a missing transcript must be rejected");
    assert!(err.to_string().contains("transcript.json"), "err: {err}");
}

// ---------------------------------------------------------------------------
// Schedule fidelity and loop-state re-keying on import.
// ---------------------------------------------------------------------------

/// Build one exported job JSON entry.
fn job_export(id: &str, raw: &str, enabled: bool, stateful: bool) -> serde_json::Value {
    json!({
        "id": id,
        "agent_type": "general",
        "prompt": "scheduled work",
        "schedule_form": "repeat_now",
        "start_at": null,
        "duration_secs": null,
        "schedule_raw": raw,
        "enabled": enabled,
        "next_due": "2024-01-01T00:00:00Z",
        "created_at": "2024-01-01T00:00:00Z",
        "last_fired": null,
        "stateful": stateful,
    })
}

/// Import used to rebuild every job as `repeat_now(duration or 300)` due now
/// and enabled: a one-shot became a job firing every 5 minutes forever, a
/// disabled job came back enabled, and a `from <ts> every <d>` job lost its
/// start. The imported schedule must match the exported expression.
#[tokio::test]
async fn import_keeps_schedule_form_start_and_enabled_flag() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("job-forms.tar.gz");
    let jobs = serde_json::to_vec(&json!([
        job_export("job-once", "at 2099-01-01T00:00:00Z", false, false),
        job_export(
            "job-from",
            "from 2099-06-01T00:00:00Z every 1h",
            true,
            false
        ),
    ]))
    .expect("jobs json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        verify_checksums: false,
        restore_loop_state: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.jobs_imported, 2);

    let imported = storage.list_app_jobs().expect("list jobs");
    let once = imported
        .iter()
        .find(|c| c.schedule.starts_with("at "))
        .expect("one-shot imported");
    let schedule = once.parsed_schedule().expect("one-shot schedule");
    assert_eq!(
        schedule.form,
        ScheduleForm::OneShot,
        "one-shot became {once:?}"
    );
    assert_eq!(schedule.duration_secs, None);
    assert!(
        once.next_due.to_rfc3339().starts_with("2099-01-01"),
        "one-shot must stay due at its time: {once:?}"
    );
    assert!(!once.enabled, "a disabled job must stay disabled");

    let from = imported
        .iter()
        .find(|c| c.schedule.starts_with("from "))
        .expect("repeat-from imported");
    let schedule = from.parsed_schedule().expect("repeat-from schedule");
    assert_eq!(schedule.form, ScheduleForm::RepeatFrom, "got {from:?}");
    assert_eq!(schedule.duration_secs, Some(3600));
    assert!(
        from.start_at
            .is_some_and(|at| at.to_rfc3339().starts_with("2099-06-01")),
        "start time must survive: {from:?}"
    );
    assert!(from.enabled);
}

/// Restored loop state used to keep the exported event id while the imported
/// job got a fresh id and `stateful = false`, so no job ever read it. The
/// state must land under the imported job's id, and the job stay stateful.
#[tokio::test]
async fn import_rekeys_loop_state_to_the_imported_job() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("loop-state.tar.gz");
    let jobs = serde_json::to_vec(&json!([job_export("job-old", "every 5m", true, true)]))
        .expect("jobs json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
            ("loop-state/job-old.txt", b"carried state"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        restore_loop_state: true,
        verify_checksums: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.loop_state_files_restored, 1);

    let imported = storage.list_app_jobs().expect("list jobs");
    assert_eq!(imported.len(), 1);
    assert!(imported[0].stateful, "a stateful job must stay stateful");
    let loop_state_dir = into.path().join("loop-state");
    assert_eq!(read_state(into.path(), &imported[0].id), "carried state");
    assert!(
        !loop_state_dir.join("job-old.txt").exists(),
        "the exported id must not be written: it may name a live job here"
    );
}

/// Older versions kept the jobs in a file of another name, and counted them
/// under another key. The session is still imported; its jobs are not, and
/// neither is their loop state.
#[tokio::test]
async fn an_archive_of_an_older_version_brings_no_jobs() {
    use sha2::{Digest, Sha256};

    // Loop state that is wrongly restored would land in the working directory.
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("older.tar.gz");
    let transcript =
        serde_json::to_vec(&vec![Message::user_text("crafted", "hello")]).expect("transcript");
    let jobs = serde_json::to_vec(&json!([job_export("job-old", "every 5m", true, true)]))
        .expect("jobs json");
    let sidecars = [
        ("transcript.json", &transcript[..]),
        ("cron_jobs.json", &jobs[..]),
        ("loop-state/job-old.txt", &b"carried state"[..]),
    ];
    let checksums: serde_json::Map<_, _> = sidecars
        .iter()
        .map(|(name, bytes)| {
            let checksum = hex::encode(Sha256::digest(bytes));
            ((*name).to_string(), checksum.into())
        })
        .collect();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&manifest_json("/tmp", checksums.into())).expect("manifest");
    let fields = manifest.as_object_mut().expect("an object");
    fields
        .remove("job_count")
        .expect("the count of this version");
    fields.insert("cron_job_count".to_string(), 1.into());
    let manifest = serde_json::to_vec(&manifest).expect("manifest json");
    let mut entries = vec![("manifest.json", &manifest[..])];
    entries.extend(sidecars);
    write_crafted_archive(&archive_path, &entries);

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let result = import_session_archive(&storage, &archive_path, &with_jobs())
        .await
        .expect("import");

    assert!(result.checksums_verified);
    assert_eq!(result.jobs_imported, 0);
    assert_eq!(result.loop_state_files_restored, 0);
    assert_eq!(storage.list_app_jobs().expect("list jobs").len(), 0);
    let messages = storage.get_messages(&result.session_id).expect("messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].text_content(), "hello");
}

/// An archive whose second scheduled job has an invalid schedule used to fail only
/// after the session, its messages and the first (enabled) job were already
/// persisted: the job stayed active and a retry duplicated everything, with
/// no `ImportResult` to clean up from. A failed import must persist nothing.
#[tokio::test]
async fn import_with_an_invalid_schedule_persists_nothing() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("bad-jobs.tar.gz");
    let jobs = serde_json::to_vec(&json!([
        job_export("job-good", "every 5m", true, false),
        job_export("job-bad", "not a schedule", true, false),
    ]))
    .expect("jobs json");
    let transcript =
        serde_json::to_vec(&vec![Message::user_text("crafted", "hello")]).expect("transcript");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", &transcript[..]),
            ("scheduled_jobs.json", &jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        verify_checksums: false,
        restore_loop_state: false,
        ..Default::default()
    };
    let err = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect_err("an invalid schedule must fail the import");
    assert!(
        format!("{err:#}").contains("job-bad"),
        "error names the bad job: {err:#}"
    );
    assert!(
        storage.list_app_jobs().expect("list jobs").is_empty(),
        "no scheduled job may stay active after a failed import"
    );
    assert!(
        storage.list_sessions().expect("list sessions").is_empty(),
        "no session may be created by a failed import"
    );
}

// ---------------------------------------------------------------------------
// Session-scoped job export, manifest containment and symlink refusal.
// ---------------------------------------------------------------------------

/// The archive of one session carries only the scheduled jobs bound to that
/// session, not every schedule in the global table.
#[tokio::test]
async fn export_scopes_jobs_to_the_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("sess-a", "/tmp/project")
        .expect("session a");
    storage
        .create_session("sess-b", "/tmp/project")
        .expect("session b");
    storage
        .create_message(&Message::user_text("sess-a", "hello"))
        .expect("message");

    for (event_id, session_id, prompt) in [
        ("job-a", "sess-a", "session A's job"),
        ("job-b", "sess-b", "session B's job"),
    ] {
        stored_job(
            &storage,
            event_id,
            session_id,
            Path::new("/tmp/project"),
            prompt,
            |_| {},
        );
    }

    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("scoped-jobs.tar.gz");
    let export_config = ArchiveConfig {
        include_jobs: true,
        include_loop_state: false,
        include_triggers: false,
        ..Default::default()
    };
    export_session_archive(&storage, "sess-a", &archive_path, &export_config).expect("export");

    let target = Arc::new(Storage::open_in_memory().expect("target"));
    let import_config = ImportConfig {
        activate_jobs: true,
        verify_checksums: true,
        restore_loop_state: false,
        ..Default::default()
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(
        result.jobs_imported, 1,
        "only the session's own job is exported"
    );
    let imported = target.list_app_jobs().expect("list jobs");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        imported[0].prompt, "session A's job",
        "the other session's job must not be exported"
    );
    assert_eq!(
        imported[0].session_id,
        Some(result.session_id.clone()),
        "the imported job is bound to the imported session"
    );
}

/// A manifest checksum key must stay inside the extraction directory: an
/// absolute or `..` key used to hash any local file (a hash oracle) and hang
/// on a character device.
#[tokio::test]
async fn import_rejects_manifest_checksum_keys_outside_the_extraction_dir() {
    let dir = crate::test_temp_dir().expect("dir");
    let secret = dir.path().join("outside-secret.txt");
    std::fs::write(&secret, "not for the archive").expect("secret file");
    let secret_abs = secret.display().to_string();

    for (label, key) in [
        ("absolute", secret_abs.as_str()),
        ("parent", "../../outside-secret.txt"),
    ] {
        let archive_path = dir.path().join(format!("checksum-escape-{label}.tar.gz"));
        let manifest = manifest_json("/tmp", json!({ key: "00" }));
        write_crafted_archive(
            &archive_path,
            &[("manifest.json", &manifest), ("transcript.json", b"[]")],
        );
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));
        let config = ImportConfig {
            verify_checksums: true,
            ..Default::default()
        };
        let err = import_session_archive(&storage, &archive_path, &config)
            .await
            .expect_err("a manifest key outside the extraction dir must fail import");
        let text = format!("{err:#}");
        assert!(
            text.contains("escapes the extraction directory"),
            "{label}: {text}"
        );
        assert!(
            !text.contains("got "),
            "{label}: the manifest key must not be hashed: {text}"
        );
    }
}

/// A symlinked loop-state entry in an archive is not restored: copying through
/// it would pull a local file into the imported job's prompt.
#[tokio::test]
async fn import_skips_symlinked_loop_state_entries() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());

    let secret_dir = crate::test_temp_dir().expect("secret dir");
    let secret = secret_dir.path().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET").expect("secret file");

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("symlink-loop-state.tar.gz");
    let jobs = serde_json::to_vec(&json!([job_export("job-link", "every 5m", true, true)]))
        .expect("jobs json");
    let manifest = manifest_json("/tmp", json!({}));
    write_crafted_raw_archive(
        &archive_path,
        &[
            raw_entry("manifest.json", &manifest),
            raw_entry("transcript.json", b"[]"),
            raw_entry("scheduled_jobs.json", &jobs),
            raw_symlink_entry("loop-state/job-link.txt", &secret.display().to_string()),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        restore_loop_state: true,
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(
        result.loop_state_files_restored, 0,
        "a symlinked loop-state entry must not be restored"
    );
    let loop_state_dir = into.path().join("loop-state");
    let restored: Vec<_> = std::fs::read_dir(&loop_state_dir)
        .map(|dir| dir.filter_map(Result::ok).collect())
        .unwrap_or_default();
    assert!(
        restored.is_empty(),
        "no loop-state file may be created from the link: {restored:?}"
    );
}

// ---------------------------------------------------------------------------
// Import rollback and zip-bomb bounds
// ---------------------------------------------------------------------------

/// A raw tar entry whose header declares `declared_size` bytes without carrying
/// them, for exercising the decompressed-size bound (a crafted zip bomb).
fn raw_entry_with_declared_size(name: &str, declared_size: u64) -> Vec<u8> {
    let mut header = [0u8; 512];
    let nb = name.as_bytes();
    header[..nb.len()].copy_from_slice(nb);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size = format!("{declared_size:011o}\0");
    header[124..136].copy_from_slice(size.as_bytes());
    let mtime = format!("{:011o}\0", 0u64);
    header[136..148].copy_from_slice(mtime.as_bytes());
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    header.to_vec()
}

/// When the loop-state destination cannot be created, the import must fail
/// before storing anything: a partial session with enabled scheduled jobs would be
/// duplicated on retry and no `ImportResult` exists to clean it up from.
#[tokio::test]
async fn import_with_unwritable_loop_state_destination_persists_nothing() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    // A regular file where the `loop-state` directory of the new session's
    // folder must be created.
    std::fs::write(into.path().join("loop-state"), b"not a directory").expect("blocker file");

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("unwritable-loop-state.tar.gz");
    let jobs = serde_json::to_vec(&json!([job_export("job-stateful", "every 5m", true, true)]))
        .expect("jobs json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
            ("loop-state/job-stateful.txt", b"state"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_jobs: true,
        restore_loop_state: true,
        verify_checksums: false,
        ..Default::default()
    };
    let err = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect_err("an unwritable loop-state destination must fail the import");
    assert!(
        format!("{err:#}").contains("loop-state"),
        "error names the loop-state destination: {err:#}"
    );
    assert!(
        storage.list_sessions().expect("sessions").is_empty(),
        "no session may be stored when the loop-state restore cannot run"
    );
    assert!(
        storage.list_app_jobs().expect("jobs").is_empty(),
        "no scheduled job may be stored when the import fails"
    );
}

/// The SEC-codemason-agent-002 guard refuses an archive with more entries than
/// the limit rather than extracting without bound.
#[tokio::test]
async fn import_refuses_an_archive_over_the_entry_limit() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("too-many-entries.tar.gz");
    let entries: Vec<Vec<u8>> = (0..10_001).map(|_| raw_entry("x", b"")).collect();
    write_crafted_raw_archive(&archive_path, &entries);

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("an archive over the entry limit must be refused");
    let text = format!("{err:#}");
    assert!(
        text.contains("refusing to extract") && text.contains("entries"),
        "error reports the entry bound: {text}"
    );
}

/// The SEC-codemason-agent-002 guard refuses an archive whose declared
/// decompressed size exceeds the limit, without decompressing it.
#[tokio::test]
async fn import_refuses_an_archive_over_the_decompressed_size_limit() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("declared-size-bomb.tar.gz");
    let bomb = raw_entry_with_declared_size("big.bin", 512 * 1024 * 1024 + 1);
    write_crafted_raw_archive(&archive_path, &[bomb]);

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive_path, &ImportConfig::default())
        .await
        .expect_err("an archive over the declared-size limit must be refused");
    let text = format!("{err:#}");
    assert!(
        text.contains("refusing to extract") && text.contains("decompresses"),
        "error reports the size bound: {text}"
    );
}

// ---------------------------------------------------------------------------
// Jobs and their loop state follow the imported session's folder.
// ---------------------------------------------------------------------------

/// Exports a session that has one stateful job `tides` in `source`, with loop
/// state.
fn export_tides(source: &Path, archive_dir: &Path) -> PathBuf {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("sess-tides", &source.display().to_string())
        .expect("create session");
    stored_job(&storage, "tides", "sess-tides", source, "tides", |job| {
        job.stateful = true;
    });
    write_state(source, "tides", "high at noon");
    let archive_path = archive_dir.join("tides.tar.gz");
    export_session_archive(
        &storage,
        "sess-tides",
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect("export");
    archive_path
}

fn with_jobs() -> ImportConfig {
    ImportConfig {
        activate_jobs: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn an_imported_job_runs_in_the_new_sessions_folder() {
    let _lock = crate::global_env_lock();
    let source = crate::test_temp_dir().expect("source folder");
    let into = crate::test_temp_dir().expect("target folder");
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = export_tides(&canon(source.path()), dir.path());
    let _cwd = CwdGuard::enter(into.path());

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let result = import_session_archive(&storage, &archive, &with_jobs())
        .await
        .expect("import");

    let jobs = storage.list_app_jobs().expect("list jobs");
    assert_eq!(jobs.len(), 1);
    assert_ne!(jobs[0].id, "tides");
    assert_eq!(PathBuf::from(&jobs[0].directory), canon(into.path()));
    assert_eq!(jobs[0].session_id, Some(result.session_id.clone()));
    let session = storage
        .get_session(&result.session_id)
        .expect("get session")
        .expect("session");
    assert_eq!(session.directory, jobs[0].directory);
}

#[tokio::test]
async fn a_session_with_jobs_is_imported_as_scheduled() {
    let _lock = crate::global_env_lock();
    let source = crate::test_temp_dir().expect("source folder");
    let into = crate::test_temp_dir().expect("target folder");
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = export_tides(&canon(source.path()), dir.path());
    let _cwd = CwdGuard::enter(into.path());
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));

    let with_jobs = import_session_archive(&storage, &archive, &with_jobs())
        .await
        .expect("import with jobs");
    let without = import_session_archive(&storage, &archive, &ImportConfig::default())
        .await
        .expect("import without jobs");

    let kind = |id: &str| storage.session_kind(id).expect("session kind");
    assert_eq!(kind(&with_jobs.session_id), Some(SessionKind::Scheduled));
    assert_eq!(kind(&without.session_id), Some(SessionKind::Interactive));
}

#[tokio::test]
async fn loop_state_travels_between_job_folders() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    let source = crate::test_temp_dir().expect("source folder");
    let into = crate::test_temp_dir().expect("target folder");
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = export_tides(&canon(source.path()), dir.path());
    let _cwd = CwdGuard::enter(into.path());

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let result = import_session_archive(&storage, &archive, &with_jobs())
        .await
        .expect("import");

    assert_eq!(result.loop_state_files_restored, 1);
    let jobs = storage.list_app_jobs().expect("list jobs");
    assert_eq!(read_state(into.path(), &jobs[0].id), "high at noon");
    assert!(
        !config_root
            .path()
            .join("codemason")
            .join("loop-state")
            .exists()
    );
}

/// A `loop-state` that is a link, or a state file that is one, could put any
/// file on this machine into an archive.
#[cfg(unix)]
#[test]
fn export_does_not_read_loop_state_through_a_symlink() {
    let outside = crate::test_temp_dir().expect("outside");
    std::fs::write(outside.path().join("tides.txt"), "TOP-SECRET").expect("secret");
    for linked_folder in [true, false] {
        let source = crate::test_temp_dir().expect("source folder");
        let state_dir = source.path().join("loop-state");
        if linked_folder {
            std::os::unix::fs::symlink(outside.path(), &state_dir).expect("link folder");
        } else {
            std::fs::create_dir(&state_dir).expect("state dir");
            std::os::unix::fs::symlink(
                outside.path().join("tides.txt"),
                state_dir.join("tides.txt"),
            )
            .expect("link file");
        }
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));
        storage
            .create_session("sess-tides", "/tmp/project")
            .expect("create session");
        stored_job(
            &storage,
            "tides",
            "sess-tides",
            source.path(),
            "tides",
            |job| job.stateful = true,
        );
        let dir = crate::test_temp_dir().expect("archive dir");
        let archive = dir.path().join("linked.tar.gz");
        export_session_archive(&storage, "sess-tides", &archive, &ArchiveConfig::default())
            .expect("export");

        let target = Arc::new(Storage::open_in_memory().expect("target"));
        let into = crate::test_temp_dir().expect("target folder");
        let _lock = crate::global_env_lock();
        let _cwd = CwdGuard::enter(into.path());
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let result = runtime
            .block_on(import_session_archive(&target, &archive, &with_jobs()))
            .expect("import");
        assert_eq!(result.jobs_imported, 1);
        assert_eq!(
            result.loop_state_files_restored, 0,
            "linked folder: {linked_folder}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn import_does_not_write_loop_state_through_a_symlinked_folder() {
    let _lock = crate::global_env_lock();
    let source = crate::test_temp_dir().expect("source folder");
    let into = crate::test_temp_dir().expect("target folder");
    let outside = crate::test_temp_dir().expect("outside");
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = export_tides(&canon(source.path()), dir.path());
    std::os::unix::fs::symlink(outside.path(), into.path().join("loop-state")).expect("link");
    let _cwd = CwdGuard::enter(into.path());

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let err = import_session_archive(&storage, &archive, &with_jobs())
        .await
        .expect_err("a linked loop-state folder must fail the import");

    assert!(format!("{err:#}").contains("loop-state"), "{err:#}");
    assert!(storage.list_sessions().expect("sessions").is_empty());
    assert_eq!(storage.list_app_jobs().expect("jobs"), [] as [AppJob; 0]);
    assert_eq!(
        std::fs::read_dir(outside.path()).expect("outside").count(),
        0
    );
}

/// A job that cannot be stored after the loop state was written: the file, the
/// folder made for it, the first job and the session all go again.
#[tokio::test]
async fn a_failed_import_leaves_no_session_job_or_loop_state() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = dir.path().join("half.tar.gz");
    let jobs = serde_json::to_vec(&json!([
        job_export("job-first", "every 5m", true, true),
        job_export("job-second", "every 1h", true, false),
    ]))
    .expect("jobs json");
    write_crafted_archive(
        &archive,
        &[
            ("manifest.json", &manifest_json("", json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
            ("loop-state/job-first.txt", b"carried state"),
        ],
    );
    let db = dir.path().join("codemason.db");
    let storage = Arc::new(Storage::open(&db).expect("storage"));
    rusqlite::Connection::open(&db)
        .expect("second connection")
        .execute_batch(
            "CREATE TRIGGER refuse_second BEFORE INSERT ON scheduled_jobs \
             WHEN NEW.schedule = 'every 1h' BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .expect("trigger");
    let _cwd = CwdGuard::enter(into.path());

    let err = import_session_archive(&storage, &archive, &with_jobs())
        .await
        .expect_err("the second job is refused");

    assert!(format!("{err:#}").contains("refused"), "{err:#}");
    assert!(storage.list_sessions().expect("sessions").is_empty());
    assert_eq!(storage.list_app_jobs().expect("jobs"), [] as [AppJob; 0]);
    assert!(!into.path().join("loop-state").exists());
}

// ---------------------------------------------------------------------------
// The stored start of a schedule, and the folders an import makes.
// ---------------------------------------------------------------------------

/// Imports a crafted archive of `jobs`, whose manifest names `directory`, into
/// `storage`. The caller has entered the folder to import into.
async fn import_crafted(
    storage: &Arc<Storage>,
    directory: &str,
    jobs: &serde_json::Value,
) -> anyhow::Result<()> {
    let dir = crate::test_temp_dir().expect("archive dir");
    let archive = dir.path().join("crafted.tar.gz");
    let jobs = serde_json::to_vec(jobs).expect("jobs json");
    write_crafted_archive(
        &archive,
        &[
            ("manifest.json", &manifest_json(directory, json!({}))),
            ("transcript.json", b"[]"),
            ("scheduled_jobs.json", &jobs[..]),
        ],
    );
    import_session_archive(storage, &archive, &with_jobs())
        .await
        .map(|_| ())
}

/// A job export whose schedule names a clock time that meant `start_at`.
fn started_export(raw: &str, enabled: bool, start_at: &str) -> serde_json::Value {
    let mut export = job_export("job-clock", raw, enabled, false);
    export["start_at"] = json!(start_at);
    export
}

fn utc(text: &str) -> chrono::DateTime<chrono::Utc> {
    text.parse().expect("time")
}

#[tokio::test]
async fn an_imported_clock_time_keeps_the_day_it_meant() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let start = "2099-03-04T17:00:00+00:00";

    import_crafted(
        &storage,
        "",
        &json!([started_export("at 5pm", true, start)]),
    )
    .await
    .expect("import");

    let jobs = storage.list_app_jobs().expect("list jobs");
    assert_eq!(jobs[0].start_at, Some(utc(start)));
    assert_eq!(jobs[0].next_due, utc(start));
}

#[tokio::test]
async fn an_imported_repeat_from_a_clock_time_keeps_its_time_of_day() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let start = "2024-03-04T03:17:05+00:00";

    let export = started_export("from 5pm every 1d", true, start);
    import_crafted(&storage, "", &json!([export]))
        .await
        .expect("import");

    let jobs = storage.list_app_jobs().expect("list jobs");
    assert_eq!(jobs[0].start_at, Some(utc(start)));
    assert!(jobs[0].next_due > chrono::Utc::now());
    assert_eq!((jobs[0].next_due - utc(start)).num_seconds() % 86_400, 0);
}

#[tokio::test]
async fn an_imported_one_shot_that_has_run_cannot_run_again() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let start = "2024-03-04T17:00:00+00:00";

    let export = started_export("at 5pm", false, start);
    import_crafted(&storage, "", &json!([export]))
        .await
        .expect("import");

    let jobs = storage.list_app_jobs().expect("list jobs");
    assert!(!jobs[0].enabled);
    assert_eq!(jobs[0].next_due, utc(start));
    let err = set_app_job_enabled(&storage, &jobs[0].id, true, chrono::Utc::now())
        .expect_err("a passed one-shot must not be enabled");
    assert!(matches!(err, AppJobError::TimePassed(_)), "{err}");
}

#[tokio::test]
async fn a_bad_start_time_or_schedule_leaves_nothing_and_no_folder() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    for (export, named) in [
        (started_export("at 5pm", true, "yesterday"), "yesterday"),
        (
            job_export("job-bad", "not a schedule", true, false),
            "not a schedule",
        ),
    ] {
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));

        let err = import_crafted(&storage, "made/here", &json!([export]))
            .await
            .expect_err("a bad job must fail the import");

        assert!(format!("{err:#}").contains(named), "{err:#}");
        assert!(storage.list_sessions().expect("sessions").is_empty());
        assert_eq!(storage.list_app_jobs().expect("jobs"), [] as [AppJob; 0]);
        assert!(!into.path().join("made").exists(), "{named}");
    }
}

#[tokio::test]
async fn a_missing_session_folder_is_made_and_stored_in_canonical_form() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    let _cwd = CwdGuard::enter(into.path());
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));

    let export = job_export("job-made", "every 5m", true, false);
    import_crafted(&storage, "made/here", &json!([export]))
        .await
        .expect("import");

    let jobs = storage.list_app_jobs().expect("list jobs");
    assert_eq!(
        PathBuf::from(&jobs[0].directory),
        canon(&into.path().join("made/here"))
    );
}

/// A write that fails after the session folder was made takes the folder away
/// again, but not one that was there before.
#[tokio::test]
async fn a_failed_import_removes_the_session_folder_it_made() {
    let _lock = crate::global_env_lock();
    let into = crate::test_temp_dir().expect("target folder");
    std::fs::create_dir(into.path().join("kept")).expect("folder");
    let dir = crate::test_temp_dir().expect("db dir");
    let db = dir.path().join("codemason.db");
    let storage = Arc::new(Storage::open(&db).expect("storage"));
    rusqlite::Connection::open(&db)
        .expect("second connection")
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON scheduled_jobs \
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .expect("trigger");
    let _cwd = CwdGuard::enter(into.path());

    let export = job_export("job-refused", "every 5m", true, false);
    let err = import_crafted(&storage, "kept/made/here", &json!([export]))
        .await
        .expect_err("the job is refused");

    assert!(format!("{err:#}").contains("refused"), "{err:#}");
    assert!(storage.list_sessions().expect("sessions").is_empty());
    assert!(into.path().join("kept").is_dir());
    assert!(!into.path().join("kept/made").exists());
}
