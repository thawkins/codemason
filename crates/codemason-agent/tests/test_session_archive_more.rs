//! Additional tests-only coverage for the session archive export/import
//! (`codemason_agent::session::archive`).
//!
//! Covers the optional-sidecar branches the sibling `test_session_archive.rs`
//! leaves out: trigger-rule export/import, cron-job export/import, loop-state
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

use codemason_agent::session::archive::{
    ArchiveConfig, ImportConfig, export_session_archive, import_session_archive,
};
use codemason_agent::storage::Storage;
use codemason_types::cron::{CronEvent, CronSchedule};
use codemason_types::message::Message;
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
        "cron_job_count": 0,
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

    // Seed a stateful cron job and a matching loop-state file under the
    // redirected global state dir so the export copies it into the archive.
    let loop_state_dir = config_root.path().join("codemason").join("loop-state");
    std::fs::create_dir_all(&loop_state_dir).expect("loop-state dir");

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let session_id = "sess-sidecars".to_string();
    storage
        .create_session(&session_id, "/tmp/project")
        .expect("create session");
    storage
        .create_message(&Message::user_text(&session_id, "go"))
        .expect("user message");

    let cron = CronEvent::new(
        "cron-1".to_string(),
        "general".to_string(),
        "do the thing".to_string(),
        CronSchedule::repeat_now(300),
        "every 5m".to_string(),
        chrono::Utc::now(),
    );
    let mut cron = cron;
    cron.stateful = true;
    storage.insert_cron_event(&cron).expect("insert cron event");
    // A session archive carries only the cron jobs bound to that session.
    storage
        .set_cron_event_session("cron-1", &session_id)
        .expect("bind cron to session");
    std::fs::write(loop_state_dir.join("cron-1.txt"), "loop state body").expect("loop state file");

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
        include_cron: true,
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
        activate_cron: true,
        restore_loop_state: true,
        verify_checksums: true,
        import_triggers: true,
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import with sidecars");

    assert_eq!(result.messages_imported, 1);
    assert_eq!(result.triggers_imported, 1, "the trigger rule is imported");
    assert_eq!(result.cron_jobs_imported, 1, "the cron job is imported");
    assert_eq!(
        result.loop_state_files_restored, 1,
        "the loop state is restored"
    );
    assert!(result.checksums_verified);
    let imported_cron = target.list_cron_events().expect("list cron");
    assert_eq!(imported_cron.len(), 1);
    let imported = target
        .list_trigger_rules_for(&result.session_id)
        .expect("list rules");
    assert_eq!(imported.len(), 1);
    assert!(
        imported[0].rule.enabled,
        "activate_triggers keeps the rule on"
    );
    // Import re-keys the restored loop state under the imported job's fresh id;
    // reading `cron-1.txt` back would only see the file the test seeded.
    assert_eq!(
        std::fs::read_to_string(loop_state_dir.join(format!("{}.txt", imported_cron[0].id)))
            .expect("loop state under the imported job's id"),
        "loop state body"
    );
}

// ---------------------------------------------------------------------------
// Cron session behaviour survives the round trip.
// ---------------------------------------------------------------------------

/// A schedule created with `--keep-session` (`reset_session = false`) must come
/// back out of an archive still keeping its session history, rather than
/// silently reverting to a restart-each-run event.
#[tokio::test]
async fn export_and_import_preserves_a_keep_session_cron_job() {
    let (storage, session_id) = seeded_storage();
    let mut cron = CronEvent::new(
        "cron-keep".to_string(),
        "general".to_string(),
        "continue the work".to_string(),
        CronSchedule::repeat_now(300),
        "every 5m".to_string(),
        chrono::Utc::now(),
    );
    cron.reset_session = false;
    storage.insert_cron_event(&cron).expect("insert cron event");
    storage
        .set_cron_event_session("cron-keep", &session_id)
        .expect("bind cron to session");

    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("keep-session.tar.gz");
    let export_config = ArchiveConfig {
        include_cron: true,
        ..Default::default()
    };
    export_session_archive(&storage, &session_id, &archive_path, &export_config).expect("export");

    let target = Arc::new(Storage::open_in_memory().expect("target storage"));
    let import_config = ImportConfig {
        activate_cron: true,
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(result.cron_jobs_imported, 1, "the cron job is imported");

    let imported = target.list_cron_events().expect("list cron");
    assert_eq!(imported.len(), 1);
    assert!(
        !imported[0].reset_session,
        "a keep-session schedule must stay keep-session after a round trip"
    );
}

/// An archive written before the `reset_session` key existed carries no such
/// field; importing it must keep the old restart-each-run behaviour.
#[tokio::test]
async fn import_defaults_a_cron_job_without_a_reset_session_key_to_restart() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("legacy-cron.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([{
        "id": "cron-legacy",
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
    .expect("cron json");

    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("cron_jobs.json", &cron_jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
        verify_checksums: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.cron_jobs_imported, 1, "the cron job is imported");

    let imported = storage.list_cron_events().expect("list cron");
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
// Cron schedule fidelity and loop-state re-keying on import.
// ---------------------------------------------------------------------------

/// Build one exported cron-job JSON entry.
fn cron_export(id: &str, raw: &str, enabled: bool, stateful: bool) -> serde_json::Value {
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
async fn import_keeps_cron_schedule_form_start_and_enabled_flag() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("cron-forms.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([
        cron_export("cron-once", "at 2099-01-01T00:00:00Z", false, false),
        cron_export(
            "cron-from",
            "from 2099-06-01T00:00:00Z every 1h",
            true,
            false
        ),
    ]))
    .expect("cron json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("cron_jobs.json", &cron_jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
        verify_checksums: false,
        restore_loop_state: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.cron_jobs_imported, 2);

    let imported = storage.list_cron_events().expect("list cron");
    let once = imported
        .iter()
        .find(|c| c.schedule_raw.starts_with("at "))
        .expect("one-shot imported");
    assert_eq!(once.schedule_form, "one_shot", "one-shot became {once:?}");
    assert_eq!(once.duration_secs, None);
    assert!(
        once.next_due.starts_with("2099-01-01"),
        "one-shot must stay due at its time: {once:?}"
    );
    assert!(!once.enabled, "a disabled job must stay disabled");

    let from = imported
        .iter()
        .find(|c| c.schedule_raw.starts_with("from "))
        .expect("repeat-from imported");
    assert_eq!(from.schedule_form, "repeat_from", "got {from:?}");
    assert_eq!(from.duration_secs, Some(3600));
    assert!(
        from.start_at
            .as_deref()
            .is_some_and(|s| s.starts_with("2099-06-01")),
        "start time must survive: {from:?}"
    );
    assert!(from.enabled);
}

/// Restored loop state used to keep the exported event id while the imported
/// job got a fresh id and `stateful = false`, so no job ever read it. The
/// state must land under the imported job's id, and the job stay stateful.
#[tokio::test]
async fn import_rekeys_loop_state_to_the_imported_cron_job() {
    let _lock = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("loop-state.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([cron_export("cron-old", "every 5m", true, true)]))
        .expect("cron json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("cron_jobs.json", &cron_jobs[..]),
            ("loop-state/cron-old.txt", b"carried state"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
        restore_loop_state: true,
        verify_checksums: false,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect("import");
    assert_eq!(result.loop_state_files_restored, 1);

    let imported = storage.list_cron_events().expect("list cron");
    assert_eq!(imported.len(), 1);
    assert!(imported[0].stateful, "a stateful job must stay stateful");
    let loop_state_dir = config_root.path().join("codemason").join("loop-state");
    assert_eq!(
        std::fs::read_to_string(loop_state_dir.join(format!("{}.txt", imported[0].id)))
            .expect("loop state under the imported job's id"),
        "carried state"
    );
    assert!(
        !loop_state_dir.join("cron-old.txt").exists(),
        "the exported id must not be written: it may name a live job here"
    );
}

/// An archive whose second cron job has an invalid schedule used to fail only
/// after the session, its messages and the first (enabled) job were already
/// persisted: the job stayed active and a retry duplicated everything, with
/// no `ImportResult` to clean up from. A failed import must persist nothing.
#[tokio::test]
async fn import_with_an_invalid_cron_schedule_persists_nothing() {
    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("bad-cron.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([
        cron_export("cron-good", "every 5m", true, false),
        cron_export("cron-bad", "not a schedule", true, false),
    ]))
    .expect("cron json");
    let transcript =
        serde_json::to_vec(&vec![Message::user_text("crafted", "hello")]).expect("transcript");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", &transcript[..]),
            ("cron_jobs.json", &cron_jobs[..]),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
        verify_checksums: false,
        restore_loop_state: false,
        ..Default::default()
    };
    let err = import_session_archive(&storage, &archive_path, &config)
        .await
        .expect_err("an invalid schedule must fail the import");
    assert!(
        format!("{err:#}").contains("cron-bad"),
        "error names the bad job: {err:#}"
    );
    assert!(
        storage.list_cron_events().expect("list cron").is_empty(),
        "no cron job may stay active after a failed import"
    );
    assert!(
        storage.list_sessions().expect("list sessions").is_empty(),
        "no session may be created by a failed import"
    );
}

// ---------------------------------------------------------------------------
// Session-scoped cron export, manifest containment and symlink refusal.
// ---------------------------------------------------------------------------

/// The archive of one session carries only the cron jobs bound to that
/// session, not every schedule in the global table.
#[tokio::test]
async fn export_scopes_cron_jobs_to_the_session() {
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
        let cron = CronEvent::new(
            event_id.to_string(),
            "general".to_string(),
            prompt.to_string(),
            CronSchedule::repeat_now(300),
            "every 5m".to_string(),
            chrono::Utc::now(),
        );
        storage.insert_cron_event(&cron).expect("insert cron");
        storage
            .set_cron_event_session(event_id, session_id)
            .expect("bind cron");
    }

    let dir = crate::test_temp_dir().expect("archive dir");
    let archive_path = dir.path().join("scoped-cron.tar.gz");
    let export_config = ArchiveConfig {
        include_cron: true,
        include_loop_state: false,
        include_triggers: false,
        ..Default::default()
    };
    export_session_archive(&storage, "sess-a", &archive_path, &export_config).expect("export");

    let target = Arc::new(Storage::open_in_memory().expect("target"));
    let import_config = ImportConfig {
        activate_cron: true,
        verify_checksums: true,
        restore_loop_state: false,
        ..Default::default()
    };
    let result = import_session_archive(&target, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(
        result.cron_jobs_imported, 1,
        "only the session's own job is exported"
    );
    let imported = target.list_cron_events().expect("list cron");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        imported[0].prompt, "session A's job",
        "the other session's job must not be exported"
    );
    assert_eq!(
        target
            .cron_session_of_event(&imported[0].id)
            .expect("cron session"),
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

    let secret_dir = crate::test_temp_dir().expect("secret dir");
    let secret = secret_dir.path().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET").expect("secret file");

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("symlink-loop-state.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([cron_export("cron-link", "every 5m", true, true)]))
        .expect("cron json");
    let manifest = manifest_json("/tmp", json!({}));
    write_crafted_raw_archive(
        &archive_path,
        &[
            raw_entry("manifest.json", &manifest),
            raw_entry("transcript.json", b"[]"),
            raw_entry("cron_jobs.json", &cron_jobs),
            raw_symlink_entry("loop-state/cron-link.txt", &secret.display().to_string()),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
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
    let loop_state_dir = config_root.path().join("codemason").join("loop-state");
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
/// before storing anything: a partial session with enabled cron jobs would be
/// duplicated on retry and no `ImportResult` exists to clean it up from.
#[tokio::test]
#[serial_test::serial]
async fn import_with_unwritable_loop_state_destination_persists_nothing() {
    let config_root = crate::test_temp_dir().expect("config root");
    let _env = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    // A regular file where the global `codemason` directory must be created
    // makes `create_dir_all(codemason/loop-state)` fail.
    std::fs::write(config_root.path().join("codemason"), b"not a directory").expect("blocker file");

    let dir = crate::test_temp_dir().expect("dir");
    let archive_path = dir.path().join("unwritable-loop-state.tar.gz");
    let cron_jobs = serde_json::to_vec(&json!([cron_export(
        "cron-stateful",
        "every 5m",
        true,
        true
    )]))
    .expect("cron json");
    write_crafted_archive(
        &archive_path,
        &[
            ("manifest.json", &manifest_json("/tmp", json!({}))),
            ("transcript.json", b"[]"),
            ("cron_jobs.json", &cron_jobs[..]),
            ("loop-state/cron-stateful.txt", b"state"),
        ],
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let config = ImportConfig {
        activate_cron: true,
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
        storage.list_cron_events().expect("cron").is_empty(),
        "no cron job may be stored when the import fails"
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
