//! Tests for the process-wide lazy-load mode (spec `metatoolspec` FR-002,
//! FR-012, FR-013): the runtime value, the `sync_runtime_flags` fan-out, the
//! `sync_from_config` fallback and the persist-to-source helper.
//!
//! The mode is a process-global and the persistence tests redirect
//! `XDG_CONFIG_HOME` and the working directory, so the cases that touch either
//! are serialised and run inside a private temp directory under `target/temp`.

#![allow(unsafe_code)]

use std::env;
use std::path::PathBuf;

use codemason_config::tools_lazy_load::{self, LazyLoadMode};

/// A private working directory with `XDG_CONFIG_HOME` redirected, so a persist
/// writes inside `target/temp` and never touches a real config file. Dropping
/// it restores the cwd and the environment, and resets the process-wide mode to
/// `off` (the inert default) so the next test does not inherit this one's state.
struct Sandbox {
    original_cwd: PathBuf,
    saved: Vec<(&'static str, Option<String>)>,
    temp: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let temp = crate::test_temp_dir().expect("tempdir");
        let original_cwd = env::current_dir().expect("cwd");
        let keys = [
            "XDG_CONFIG_HOME",
            "CODEMASON_CONFIG",
            "CODEMASON_CONFIG_CONTENT",
        ];
        let saved = keys.iter().map(|k| (*k, env::var(k).ok())).collect();
        // SAFETY: this target opts in to `unsafe` for env mutation; the tests
        // that build a sandbox are `#[serial]`, so nothing else races them.
        unsafe {
            env::set_var("XDG_CONFIG_HOME", temp.path().join("config"));
            env::remove_var("CODEMASON_CONFIG");
            env::remove_var("CODEMASON_CONFIG_CONTENT");
        }
        env::set_current_dir(temp.path()).expect("chdir to sandbox");
        Self {
            original_cwd,
            saved,
            temp,
        }
    }

    /// Write `contents` as the project config `./.codemason/codemason.json`.
    ///
    /// # Returns
    ///
    /// The path written, which is the config source `Config::load` selects.
    fn write_project_config(&self, contents: &str) -> PathBuf {
        let dir = self.temp.path().join(".codemason");
        std::fs::create_dir_all(&dir).expect("create .codemason dir");
        let path = dir.join("codemason.json");
        std::fs::write(&path, contents).expect("write project config");
        path
    }

    /// The project config file's parsed JSON, read from disk.
    fn read_project_config(&self) -> serde_json::Value {
        let raw = std::fs::read_to_string(self.temp.path().join(".codemason/codemason.json"))
            .expect("read project config");
        serde_json::from_str(&raw).expect("parse project config")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        env::set_current_dir(&self.original_cwd).ok();
        for (k, v) in &self.saved {
            match v {
                // SAFETY: see `Sandbox::new`.
                Some(val) => unsafe { env::set_var(k, val) },
                None => unsafe { env::remove_var(k) },
            }
        }
        tools_lazy_load::set_mode(LazyLoadMode::Off);
        let _ = &self.temp;
    }
}

#[test]
#[serial_test::serial]
fn test_runtime_mode_defaults_off_and_set_mode_round_trips() {
    tools_lazy_load::set_mode(LazyLoadMode::Off);
    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Off,
        "the runtime mode defaults to off (FR-012)"
    );

    tools_lazy_load::set_mode(LazyLoadMode::Auto);
    assert_eq!(tools_lazy_load::mode(), LazyLoadMode::Auto);

    tools_lazy_load::set_mode(LazyLoadMode::On);
    assert_eq!(tools_lazy_load::mode(), LazyLoadMode::On);

    tools_lazy_load::sync_from_config_value(LazyLoadMode::Off);
    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Off,
        "sync_from_config_value sets the runtime value without a disk read"
    );
}

#[test]
#[serial_test::serial]
fn test_sync_runtime_flags_carries_the_lazy_mode() {
    let mut config = codemason_config::Config::default();
    config.tools.lazy_load.mode = LazyLoadMode::Auto;

    codemason_config::sync_runtime_flags(&config);

    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Auto,
        "the startup fan-out must carry `tools.lazy_load.mode` to the runtime value"
    );

    // Restore the inert default for any later test in the binary.
    config.tools.lazy_load.mode = LazyLoadMode::Off;
    codemason_config::sync_runtime_flags(&config);
    assert_eq!(tools_lazy_load::mode(), LazyLoadMode::Off);
}

#[test]
#[serial_test::serial]
fn test_persist_mode_writes_only_the_mode_key_and_updates_the_runtime() {
    let sandbox = Sandbox::new();
    let _ = sandbox.write_project_config(r#"{ "tools": { "wire_trace": true } }"#);
    tools_lazy_load::set_mode(LazyLoadMode::Off);

    tools_lazy_load::persist_mode(LazyLoadMode::Auto).expect("persist lazy mode auto");

    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Auto,
        "persisting a mode makes it the process-wide value"
    );
    let root = sandbox.read_project_config();
    assert_eq!(
        root["tools"]["lazy_load"]["mode"],
        serde_json::json!("auto"),
        "the mode is written to the loaded source's `tools.lazy_load.mode`: {root}"
    );
    assert_eq!(
        root["tools"]["wire_trace"],
        serde_json::json!(true),
        "every other key in the file is left as it was: {root}"
    );
    assert!(
        root.get("gcf").is_none() && root.get("provider").is_none(),
        "nothing from a merged config is copied into the source file: {root}"
    );
}

#[test]
#[serial_test::serial]
fn test_persisted_mode_round_trips_through_config_load() {
    let sandbox = Sandbox::new();
    let _ = sandbox.write_project_config("{ }");

    tools_lazy_load::persist_mode(LazyLoadMode::On).expect("persist lazy mode on");

    // `Config::load` is mtime-cached; the write must have dropped the cache, so
    // the reload sees the persisted value without a second persist call.
    let reloaded = codemason_config::Config::load().expect("reload config");
    assert_eq!(
        reloaded.tools.lazy_load.mode,
        LazyLoadMode::On,
        "the persisted mode must be what the next load reads back"
    );
}

#[test]
#[serial_test::serial]
fn test_sync_from_config_reads_the_mode_from_the_loaded_source() {
    let sandbox = Sandbox::new();
    let _ = sandbox.write_project_config(r#"{ "tools": { "lazy_load": { "mode": "on" } } }"#);
    tools_lazy_load::set_mode(LazyLoadMode::Off);

    tools_lazy_load::sync_from_config();

    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::On,
        "sync_from_config takes the mode from the file the process loaded"
    );
}

#[test]
#[serial_test::serial]
fn test_sync_from_config_falls_back_to_off_when_the_config_is_unreadable() {
    let sandbox = Sandbox::new();
    let _ = sandbox.write_project_config("{ this is not json");
    tools_lazy_load::set_mode(LazyLoadMode::Auto);

    tools_lazy_load::sync_from_config();

    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Off,
        "an unreadable config falls back to the inert default (FR-012)"
    );
}

#[test]
#[serial_test::serial]
fn test_persist_mode_fails_without_changing_the_runtime_on_a_bad_config() {
    let sandbox = Sandbox::new();
    let _ = sandbox.write_project_config("{ this is not json");
    tools_lazy_load::set_mode(LazyLoadMode::Off);

    let error = tools_lazy_load::persist_mode(LazyLoadMode::On)
        .expect_err("persisting over an unreadable config must be reported, not overwrite it");
    assert!(
        error.to_string().contains("tools.lazy_load.mode"),
        "the error names the key it was asked to persist: {error}"
    );
    assert_eq!(
        tools_lazy_load::mode(),
        LazyLoadMode::Off,
        "a failed persist leaves the runtime mode as it was"
    );
}
