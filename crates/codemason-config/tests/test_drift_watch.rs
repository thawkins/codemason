//! The `drift_watch` config section (spec `driftwatch` FR-001, FR-002):
//! parsing, defaults, the project-overlay rule and `persist_mode`.

#![allow(unsafe_code)]

use codemason_config::Config;
use codemason_config::drift_watch::{DriftWatchConfig, DriftWatchMode, persist_mode};
use serial_test::serial;

#[test]
fn test_section_parses_with_defaults() {
    let config: Config = serde_json::from_str(r#"{"drift_watch":{"mode":"log"}}"#).expect("parse");
    let section = config.drift_watch.expect("section present");

    assert_eq!(section.mode, DriftWatchMode::Log);
    assert_eq!(section.base_url, "http://127.0.0.1:8000");
    assert_eq!(section.model, "typed-decisions");
    assert_eq!(section.every_steps.get(), 5);
    assert_eq!(DriftWatchConfig::default().mode, DriftWatchMode::Off);
}

#[test]
fn test_absent_section_stays_none() {
    let config: Config = serde_json::from_str("{}").expect("parse");
    assert!(config.drift_watch.is_none());
}

#[test]
fn test_zero_every_steps_is_a_parse_error() {
    let parsed = serde_json::from_str::<Config>(r#"{"drift_watch":{"every_steps":0}}"#);
    assert!(parsed.is_err());
}

/// Isolates `XDG_CONFIG_HOME`, the config env overrides and the cwd, and
/// restores them on drop.
struct Isolated {
    tmp: tempfile::TempDir,
    prev_cwd: std::path::PathBuf,
    prev: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl Isolated {
    fn new() -> Self {
        let keys = [
            "XDG_CONFIG_HOME",
            "CODEMASON_CONFIG",
            "CODEMASON_CONFIG_CONTENT",
        ];
        let prev = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        let tmp = crate::test_temp_dir().expect("tempdir");
        // SAFETY: `#[serial]` keeps env mutation single-threaded.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", tmp.path().join(".config"));
            std::env::remove_var("CODEMASON_CONFIG");
            std::env::remove_var("CODEMASON_CONFIG_CONTENT");
        }
        Config::invalidate_load_cache();
        Self {
            tmp,
            prev_cwd: std::env::current_dir().expect("cwd"),
            prev,
        }
    }
}

impl Drop for Isolated {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev_cwd);
        for (key, value) in self.prev.drain(..) {
            // SAFETY: `#[serial]` keeps env mutation single-threaded.
            match value {
                Some(v) => unsafe { std::env::set_var(key, v) },
                None => unsafe { std::env::remove_var(key) },
            }
        }
        Config::invalidate_load_cache();
    }
}

#[test]
#[serial]
fn test_persist_mode_writes_the_user_global_file_not_the_project_file() {
    let env = Isolated::new();
    let global = env.tmp.path().join(".config/codemason/codemason.json");
    std::fs::create_dir_all(global.parent().expect("parent")).expect("global dir");
    std::fs::write(&global, r#"{ "username": "me" }"#).expect("write global");
    let project = env.tmp.path().join("p");
    std::fs::create_dir_all(project.join(".codemason")).expect("project dir");
    let project_file = project.join(".codemason/codemason.json");
    std::fs::write(&project_file, r#"{ "username": "project" }"#).expect("write project");
    let project_before = std::fs::read(&project_file).expect("read project");
    std::env::set_current_dir(&project).expect("cwd");

    let written = persist_mode(DriftWatchMode::Log).expect("persist");

    assert_eq!(
        std::fs::canonicalize(written).expect("written"),
        std::fs::canonicalize(&global).expect("global")
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&global).expect("read")).expect("parse");
    assert_eq!(value["drift_watch"], serde_json::json!({"mode": "log"}));
    assert_eq!(value["username"], "me", "other keys are kept");
    assert_eq!(
        std::fs::read(&project_file).expect("read project"),
        project_before,
        "the project file is untouched"
    );
}
