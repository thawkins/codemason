//! Tests-only coverage for session archive export/import
//! (`codemason_agent::session::archive`).
//!
//! Round-trips a session through a `.tar.gz` archive with in-memory storage and
//! no trigger engine, then exercises the missing-session and checksum-mismatch
//! error branches. All files live under a temp directory.
#![allow(unsafe_code, clippy::await_holding_lock)]

use std::ffi::OsString;
use std::sync::Arc;

use codemason_agent::session::archive::{
    ArchiveConfig, ImportConfig, export_session_archive, import_session_archive,
};
use codemason_agent::storage::{RunCostSummaryRow, Storage};
use codemason_types::AppJob;
use codemason_types::cost::{CostDetail, CostPart, CostState};
use codemason_types::message::Message;

/// Restores `XDG_CONFIG_HOME` on drop.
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

/// The entries an archive holds, in archive order.
fn archive_entries(path: &std::path::Path) -> Vec<String> {
    let file = std::fs::File::open(path).expect("open archive");
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    archive
        .entries()
        .expect("archive entries")
        .map(|entry| {
            entry
                .expect("valid archive entry")
                .path()
                .expect("entry path")
                .display()
                .to_string()
        })
        .collect()
}

fn seeded_storage() -> (Arc<Storage>, String) {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let session_id = "sess-archive-1".to_string();
    storage
        .create_session(&session_id, "/tmp/project")
        .expect("create session");
    storage
        .create_message(&Message::user_text(&session_id, "hello archive"))
        .expect("user message");
    storage
        .create_message(&Message::assistant_text(&session_id, "hi there"))
        .expect("assistant message");
    (storage, session_id)
}

#[tokio::test]
async fn export_then_import_round_trips_messages() {
    let (storage, session_id) = seeded_storage();
    let dir = crate::test_temp_dir().expect("tempdir");
    let archive_path = dir.path().join("session.tar.gz");

    let written = export_session_archive(
        &storage,
        &session_id,
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect("export");
    assert_eq!(written, archive_path);
    assert!(archive_path.exists(), "archive file must be written");
    let entries = archive_entries(&archive_path);
    assert!(
        entries.iter().any(|name| name == "scheduled_jobs.json"),
        "{entries:?}"
    );

    let import_config = ImportConfig {
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &import_config)
        .await
        .expect("import");

    assert_eq!(result.messages_imported, 2);
    assert!(result.checksums_verified);
    assert_ne!(
        result.session_id, session_id,
        "import creates a fresh session"
    );

    let imported = storage
        .get_messages(&result.session_id)
        .expect("imported messages");
    assert_eq!(imported.len(), 2);
}

#[tokio::test]
async fn export_config_flags_omit_optional_files() {
    let _env = crate::global_env_lock();
    let config_root = crate::test_temp_dir().expect("config root");
    let _xdg = EnvGuard::set("XDG_CONFIG_HOME", config_root.path());
    let (storage, session_id) = seeded_storage();

    // Seed every optional sidecar: a trigger rule, a stateful scheduled job bound to
    // the session, and the job's loop-state file. Exporting with the flags off
    // must omit all three from the archive; without them the omission would be
    // unobservable.
    let folder = crate::test_temp_dir().expect("job folder");
    let loop_state_dir = folder.path().join("loop-state");
    std::fs::create_dir_all(&loop_state_dir).expect("loop-state dir");
    let mut job = AppJob::new(
        "job-optional".to_string(),
        "general".to_string(),
        "scheduled work".to_string(),
        folder.path().display().to_string(),
        "every 5m",
        chrono::Utc::now(),
    )
    .expect("job");
    job.stateful = true;
    job.session_id = Some(session_id.clone());
    assert!(storage.insert_app_job(&job).expect("insert job"));
    std::fs::write(loop_state_dir.join("job-optional.txt"), "loop state body")
        .expect("loop state file");
    storage
        .insert_trigger_rule(
            &session_id,
            &codemason_types::trigger::TriggerRule::new("a.flag exists", "run the tests"),
        )
        .expect("store trigger rule");

    let dir = crate::test_temp_dir().expect("tempdir");
    let archive_path = dir.path().join("minimal.tar.gz");

    let config = ArchiveConfig {
        include_triggers: false,
        include_jobs: false,
        include_loop_state: false,
        include_cost: false,
    };
    export_session_archive(&storage, &session_id, &archive_path, &config).expect("export");

    let entries = archive_entries(&archive_path);
    assert!(
        !entries.iter().any(|name| name == "triggers.json"),
        "include_triggers=false must omit triggers.json: {entries:?}"
    );
    assert!(
        !entries.iter().any(|name| name == "scheduled_jobs.json"),
        "include_jobs=false must omit scheduled_jobs.json: {entries:?}"
    );
    assert!(
        !entries.iter().any(|name| name.starts_with("loop-state/")),
        "include_loop_state=false must omit loop-state files: {entries:?}"
    );

    // The archive still carries the session itself.
    assert!(entries.iter().any(|name| name == "transcript.json"));
    assert!(entries.iter().any(|name| name == "manifest.json"));

    // Re-import with all optional import features off to cover those branches.
    let import_config = ImportConfig {
        activate_triggers: false,
        activate_jobs: false,
        restore_loop_state: false,
        verify_checksums: true,
        import_triggers: false,
    };
    let result = import_session_archive(&storage, &archive_path, &import_config)
        .await
        .expect("import");
    assert_eq!(result.triggers_imported, 0);
    assert_eq!(result.jobs_imported, 0);
    assert_eq!(result.loop_state_files_restored, 0);
}

#[test]
fn export_unknown_session_errors() {
    let (storage, _session_id) = seeded_storage();
    let dir = crate::test_temp_dir().expect("tempdir");
    let archive_path = dir.path().join("missing.tar.gz");

    let err = export_session_archive(
        &storage,
        "no-such-session",
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect_err("unknown session must error");
    assert!(err.to_string().contains("Session not found"), "err: {err}");
}

#[tokio::test]
async fn import_rejects_a_truncated_archive() {
    let (storage, session_id) = seeded_storage();
    let dir = crate::test_temp_dir().expect("tempdir");
    let archive_path = dir.path().join("bad.tar.gz");
    export_session_archive(
        &storage,
        &session_id,
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect("export");

    // Truncate the gzip stream part-way so decompression fails unexpectedly.
    // (Flipping a byte inside the compressed body is unreliable: it can land
    // in trailing padding or produce a still-valid stream.)
    let bytes = std::fs::read(&archive_path).expect("read archive");
    assert!(bytes.len() > 4);
    std::fs::write(&archive_path, &bytes[..bytes.len() / 2]).expect("truncate archive");

    let import_config = ImportConfig {
        verify_checksums: true,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &import_config).await;
    assert!(
        result.is_err(),
        "a truncated archive must fail import at decompression"
    );
}

#[tokio::test]
async fn import_missing_archive_file_errors() {
    let (storage, _session_id) = seeded_storage();
    let dir = crate::test_temp_dir().expect("tempdir");
    let missing = dir.path().join("nope.tar.gz");
    let err = import_session_archive(&storage, &missing, &ImportConfig::default())
        .await
        .expect_err("missing archive must error");
    assert!(
        err.to_string().contains("Failed to open archive"),
        "err: {err}"
    );
}

#[test]
fn archive_config_defaults_enable_trigger_jobs_and_loop_state() {
    let config = ArchiveConfig::default();
    assert!(config.include_triggers);
    assert!(config.include_jobs);
    assert!(config.include_loop_state);
    assert!(!config.include_cost);
}

#[test]
fn import_config_defaults_restore_loop_state_with_verification() {
    let config = ImportConfig::default();
    assert!(!config.activate_triggers);
    assert!(!config.activate_jobs);
    assert!(config.restore_loop_state);
    assert!(config.verify_checksums);
    assert!(!config.import_triggers);
}

/// A session's stored trigger rules travel with its archive: an import with
/// `import_triggers` stores them under the new session, with fresh ids, and
/// leaves them disabled unless `activate_triggers` is set.
#[tokio::test]
async fn test_archive_round_trips_trigger_rules() {
    let (storage, session_id) = seeded_storage();
    for (condition, action) in [("a.done exists", "run a"), ("b.log changes", "run b")] {
        storage
            .insert_trigger_rule(
                &session_id,
                &codemason_types::trigger::TriggerRule::new(condition, action),
            )
            .expect("store rule");
    }
    let dir = crate::test_temp_dir().expect("tempdir");
    let archive_path = dir.path().join("session.tar.gz");
    export_session_archive(
        &storage,
        &session_id,
        &archive_path,
        &ArchiveConfig::default(),
    )
    .expect("export");

    let import_config = ImportConfig {
        import_triggers: true,
        ..Default::default()
    };
    let result = import_session_archive(&storage, &archive_path, &import_config)
        .await
        .expect("import");

    assert_eq!(result.triggers_imported, 2);
    let imported = storage
        .list_trigger_rules_for(&result.session_id)
        .expect("list imported");
    assert_eq!(imported.len(), 2);
    assert!(
        imported.iter().all(|row| !row.rule.enabled),
        "imported rules stay off unless activate_triggers is set"
    );
    let originals = storage.list_trigger_rules_for(&session_id).expect("list");
    assert!(
        imported
            .iter()
            .all(|row| originals.iter().all(|o| o.rule.id != row.rule.id)),
        "imported rules get fresh ids"
    );
}

/// The JSON of `name` in the archive at `path`.
fn archived_json(path: &std::path::Path, name: &str) -> serde_json::Value {
    let file = std::fs::File::open(path).expect("open archive");
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let entries = archive.entries().expect("archive entries");
    let entry = entries
        .map(|entry| entry.expect("valid archive entry"))
        .find(|entry| entry.path().is_ok_and(|path| path.ends_with(name)));
    serde_json::from_reader(entry.expect("the file is in the archive")).expect("valid JSON")
}

/// Only an export that asks for the costs has them, and an import leaves them
/// alone: the imported session has cost nothing here.
#[tokio::test]
async fn test_archive_has_the_costs_only_on_request() {
    let (storage, session_id) = seeded_storage();
    let part = |requests, cost_usd, state| CostPart {
        provider_id: "ollama_cloud".to_string(),
        model_id: "m".to_string(),
        requests,
        input_tokens: 900,
        output_tokens: 90,
        cache_read_tokens: 700,
        cost_usd,
        state,
        ..CostPart::default()
    };
    let turn = RunCostSummaryRow {
        id: "run-1".to_string(),
        session_id: session_id.clone(),
        model_id: "m".to_string(),
        input_tokens: 900,
        output_tokens: 90,
        total_cost_usd: 0.25,
        duration_ms: 1_000,
        created_at: chrono::Utc::now().to_rfc3339(),
        detail: CostDetail {
            run_id: "run-1".to_string(),
            state: CostState::Partial,
            requests: 3,
            cache_read_tokens: 700,
            cache_write_tokens: 0,
        },
    };
    storage
        .create_run_cost(&turn, &[part(3, 0.25, CostState::Partial)])
        .expect("store the turn");
    storage
        .create_cost_parts(&session_id, &[part(1, 0.5, CostState::Actual)])
        .expect("store a manual compaction");

    let dir = crate::test_temp_dir().expect("tempdir");
    let export = |name: &str, include_cost| {
        let path = dir.path().join(name);
        let config = ArchiveConfig {
            include_cost,
            ..ArchiveConfig::default()
        };
        export_session_archive(&storage, &session_id, &path, &config).expect("export");
        path
    };

    let without = export("without.tar.gz", false);
    let mut entries = archive_entries(&without);
    assert!(!entries.iter().any(|name| name.contains("cost")));
    let files = archived_json(&without, "manifest.json")["files"].clone();
    assert!(files.get("cost.json").is_none(), "{files}");

    let with = export("with.tar.gz", true);
    entries.push("cost.json".to_string());
    entries.sort();
    let mut with_entries = archive_entries(&with);
    with_entries.sort();
    assert_eq!(with_entries, entries);
    let files = archived_json(&with, "manifest.json")["files"].clone();
    assert!(files["cost.json"].is_string(), "{files}");
    let cost = archived_json(&with, "cost.json");
    assert_eq!(cost["turns"].as_array().map(Vec::len), Some(1));
    assert_eq!(cost["turns"][0]["id"], "run-1");
    assert_eq!(cost["turns"][0]["total_cost_usd"], 0.25);
    assert_eq!(cost["turns"][0]["detail"]["state"], "partial");
    assert_eq!(cost["turns"][0]["detail"]["requests"], 3);
    assert_eq!(cost["turns"][0]["detail"]["cache_read_tokens"], 700);
    assert_eq!(cost["parts"].as_array().map(Vec::len), Some(2));
    assert_eq!(cost["parts"][0]["run_id"], "run-1");
    assert_eq!(cost["parts"][0]["part"]["provider_id"], "ollama_cloud");
    assert_eq!(cost["parts"][0]["part"]["state"], "partial");
    assert_eq!(cost["parts"][1]["run_id"], serde_json::Value::Null);
    assert_eq!(cost["parts"][1]["part"]["cost_usd"], 0.5);

    let imported = import_session_archive(&storage, &with, &ImportConfig::default())
        .await
        .expect("import");
    assert_eq!(imported.messages_imported, 2);
    let parts = storage.session_cost_parts(&imported.session_id);
    assert_eq!(parts.expect("parts"), []);
}
