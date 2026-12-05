//! Regression test for `/codeindex on` persistence across restart.
//!
//! Note: `std::env::set_var` / `remove_var` are `unsafe` in Rust 2024; the
//! workspace denies `unsafe_code`, so this test target opts back in
//! explicitly (env mutation is contained to the test binary).
//!
//! Bug: when a global config has `code_index.enabled: false` and the user
//! runs `/codeindex on` (which saves to the project config), the `enabled:
//! true` value was stripped by `skip_serializing_if = "is_true"`. On reload
//! the project's absent `enabled` field did not override the global
//! `enabled: false` (because `specified.enabled` was false), so codeindex
//! came back disabled.

#![allow(unsafe_code)]
#![cfg(test)]

use codemason_config::Config;
use serial_test::serial;
use std::io::Write;

fn write_global_config(dir: &std::path::Path, contents: &str) {
    // Mirrors dirs::config_dir() on linux when XDG_CONFIG_HOME is set.
    let cfg_home = dir.join(".config");
    let codemason_dir = cfg_home.join("codemason");
    std::fs::create_dir_all(&codemason_dir).expect("create global .config/codemason");
    let mut file =
        std::fs::File::create(codemason_dir.join("codemason.json")).expect("create file");
    file.write_all(contents.as_bytes()).expect("write file");
}

fn write_project_config(dir: &std::path::Path, contents: &str) {
    let codemason_dir = dir.join(".codemason");
    std::fs::create_dir_all(&codemason_dir).expect("create project .codemason");
    let mut file =
        std::fs::File::create(codemason_dir.join("codemason.json")).expect("create file");
    file.write_all(contents.as_bytes()).expect("write file");
}

struct EnvGuard {
    keys: Vec<(&'static str, Option<String>)>,
    cwd: std::path::PathBuf,
}

impl EnvGuard {
    fn new() -> Self {
        Self {
            keys: vec![
                ("XDG_CONFIG_HOME", std::env::var("XDG_CONFIG_HOME").ok()),
                ("CODEMASON_CONFIG", std::env::var("CODEMASON_CONFIG").ok()),
                (
                    "CODEMASON_CONFIG_CONTENT",
                    std::env::var("CODEMASON_CONFIG_CONTENT").ok(),
                ),
            ],
            cwd: std::env::current_dir().expect("cwd"),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.keys {
            match v {
                Some(val) => unsafe { std::env::set_var(k, val) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        std::env::set_current_dir(&self.cwd).ok();
    }
}

/// Reproduces the bug: global has codeindex off, project has it off,
/// user runs the equivalent of `/codeindex on` then restarts.
#[test]
#[serial]
fn test_codeindex_on_persists_when_global_has_it_disabled() {
    let _guard = EnvGuard::new();
    let tmp = crate::test_temp_dir().expect("temp dir");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).expect("create project dir");

    // Point the global config dir at our temp dir's .config
    unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };

    // Global config: codeindex explicitly disabled.
    write_global_config(tmp.path(), r#"{ "code_index": { "enabled": false } }"#);
    // Project config: also disabled initially.
    write_project_config(&project, r#"{ "code_index": { "enabled": false } }"#);

    std::env::set_current_dir(&project).expect("cwd into project");

    // Initial state: disabled.
    let cfg = Config::load().expect("load");
    assert!(
        !cfg.code_index.enabled,
        "codeindex should start disabled (global + project both off)"
    );

    // Mimic the `/codeindex on` handler: edit `code_index.enabled` in the source file.
    let cfg = Config::load().expect("load for toggle");
    cfg.set_source_value(&["code_index", "enabled"], serde_json::json!(true))
        .expect("save after toggle");

    // Reload (simulate restart).
    let reloaded = Config::load().expect("reload");
    assert!(
        reloaded.code_index.enabled,
        "❌ codeindex should remain enabled after restart (got disabled). \
         Project file:\n{}",
        std::fs::read_to_string(project.join(".codemason").join("codemason.json"))
            .unwrap_or_default()
    );
}

/// `/codeindex off` must persist even when the original config did not
/// explicitly set `enabled` (i.e. it defaulted to true).
#[test]
#[serial]
fn test_codeindex_off_persists_when_original_config_omitted_enabled() {
    let _guard = EnvGuard::new();
    let tmp = crate::test_temp_dir().expect("temp dir");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).expect("create project dir");

    unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };

    // Project config: no code_index section -> defaults to enabled.
    write_project_config(&project, r#"{ "memory": { "enabled": true } }"#);

    std::env::set_current_dir(&project).expect("cwd into project");

    let cfg = Config::load().expect("load");
    assert!(cfg.code_index.enabled, "should default to enabled");

    // Mimic `/codeindex off`.
    let cfg = Config::load().expect("load for toggle");
    cfg.set_source_value(&["code_index", "enabled"], serde_json::json!(false))
        .expect("save after toggle");

    let reloaded = Config::load().expect("reload");
    assert!(
        !reloaded.code_index.enabled,
        "❌ codeindex should remain disabled after restart (got enabled). \
         Project file:\n{}",
        std::fs::read_to_string(project.join(".codemason").join("codemason.json"))
            .unwrap_or_default()
    );
}
