//! Tests for persisting `vcs.review` (spec `prreview` FR-002, FR-007, FR-008,
//! FR-009).
//!
//! `/review on`, `/review off` and `/review model` save through
//! `persist_review_enabled` / `persist_review_model`, which go through
//! `Config::edit_global_config`: the user-global file (or the `--config` file)
//! is the only file written, so the setting survives a restart even when the
//! project has its own `.codemason/codemason.json`. `Config::merge_project`
//! drops `vcs` from a project overlay (FR-002), so a write into the project
//! file would vanish on the next load.
//!
//! Note: `std::env::set_var` is `unsafe` in Rust 2024; the workspace denies
//! `unsafe_code`, so this test target opts back in explicitly.

#![allow(unsafe_code)]

use codemason_config::{
    Config, ReviewModelRef, persist_review_enabled, persist_review_model, persist_review_settings,
};
use serial_test::serial;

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
        Config::set_config_write_target(None);
        Config::invalidate_load_cache();
        Self {
            tmp,
            prev_cwd: std::env::current_dir().expect("cwd"),
            prev,
        }
    }

    fn global_file(&self) -> std::path::PathBuf {
        self.tmp.path().join(".config/codemason/codemason.json")
    }

    fn write_global(&self, json: &str) {
        let path = self.global_file();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("global dir");
        std::fs::write(path, json).expect("write global");
    }

    /// Create `<tmp>/<name>` with `json` as its project config; returns the dir.
    fn project(&self, name: &str, json: &str) -> std::path::PathBuf {
        let dir = self.tmp.path().join(name);
        std::fs::create_dir_all(dir.join(".codemason")).expect("project dir");
        std::fs::write(dir.join(".codemason/codemason.json"), json).expect("write project");
        dir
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
        Config::set_config_write_target(None);
        Config::invalidate_load_cache();
    }
}

fn read_json(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("parse")
}

#[test]
#[serial]
fn test_persist_review_enabled_writes_only_the_global_file_and_survives_reload() {
    let env = Isolated::new();
    env.write_global(
        r#"{
            "username": "me",
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": { "model": { "provider_id": "anthropic", "model_id": "claude" } }
            }
        }"#,
    );
    let project = env.project("p", r#"{ "username": "project" }"#);
    std::env::set_current_dir(&project).expect("cwd");
    let _loaded = Config::load().expect("load before edit");

    let written = persist_review_enabled(true).expect("persist enabled");
    assert_eq!(
        written,
        env.global_file(),
        "the user-global file is the write target"
    );

    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "username": "me",
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "anthropic", "model_id": "claude" }
                }
            }
        }),
        "the toggle must add only vcs.review.enabled to the global file"
    );
    assert_eq!(
        read_json(&project.join(".codemason/codemason.json")),
        serde_json::json!({ "username": "project" }),
        "the project file must not be touched"
    );

    // A "restart" reads the setting back from the global file even though the
    // project has its own config file; the sibling model choice survives.
    Config::invalidate_load_cache();
    let reloaded = Config::load().expect("reload");
    assert!(reloaded.vcs.review.enabled());
    assert_eq!(
        reloaded.vcs.review.model,
        Some(ReviewModelRef {
            provider_id: "anthropic".to_string(),
            model_id: "claude".to_string(),
        }),
        "the sibling model choice must survive the toggle"
    );

    persist_review_enabled(false).expect("persist disabled");
    assert_eq!(
        read_json(&env.global_file())["vcs"]["review"]["enabled"],
        serde_json::json!(false)
    );
    Config::invalidate_load_cache();
    assert!(
        !Config::load().expect("reload").vcs.review.enabled(),
        "turning the reviewer off must survive a reload"
    );

    // Writing the same value again leaves the file byte-identical (no rewrite).
    let after_off = std::fs::read_to_string(env.global_file()).expect("read global");
    let edited = persist_review_enabled(false).expect("persist disabled again");
    assert_eq!(edited, env.global_file());
    assert_eq!(
        std::fs::read_to_string(env.global_file()).expect("read global"),
        after_off,
        "an unchanged toggle must not rewrite the file"
    );
}

#[test]
#[serial]
fn test_persist_review_model_writes_choice_and_default_removes_the_key() {
    let env = Isolated::new();
    env.write_global(r#"{ "user_note": "keep me", "vcs": { "review": { "enabled": true } } }"#);
    let project = env.project("p", "{}");
    std::env::set_current_dir(&project).expect("cwd");
    let _loaded = Config::load().expect("load before edit");

    let model = ReviewModelRef {
        provider_id: "ollama_cloud".to_string(),
        model_id: "org/qwen3-coder".to_string(),
    };
    let written = persist_review_model(Some(&model)).expect("persist model");
    assert_eq!(written, env.global_file());
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "user_note": "keep me",
            "vcs": {
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "ollama_cloud", "model_id": "org/qwen3-coder" }
                }
            }
        }),
        "the model is saved under vcs.review.model and siblings are kept"
    );
    assert_eq!(
        read_json(&project.join(".codemason/codemason.json")),
        serde_json::json!({}),
        "the project file must not be touched"
    );

    Config::invalidate_load_cache();
    let reloaded = Config::load().expect("reload");
    assert_eq!(reloaded.vcs.review.model.as_ref(), Some(&model));
    assert!(reloaded.vcs.review.enabled());

    // `/review model default` removes the key (FR-009) and keeps `enabled`.
    persist_review_model(None).expect("clear model");
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "user_note": "keep me",
            "vcs": { "review": { "enabled": true } }
        })
    );
    Config::invalidate_load_cache();
    let reloaded = Config::load().expect("reload");
    assert!(reloaded.vcs.review.model.is_none());
    assert!(reloaded.vcs.review.enabled());
}

#[test]
#[serial]
fn test_persist_review_model_default_drops_empty_sections_only() {
    let env = Isolated::new();

    // Nothing to remove: the file is not even created.
    let written = persist_review_model(None).expect("clear on a missing file");
    assert_eq!(written, env.global_file());
    assert!(
        !env.global_file().exists(),
        "clearing an unset model must not create the config file"
    );

    // `review` holds only the model: removing it leaves no empty `vcs` section.
    env.write_global(
        r#"{ "vcs": { "review": { "model": { "provider_id": "anthropic", "model_id": "claude" } } } }"#,
    );
    persist_review_model(None).expect("clear model");
    assert_eq!(read_json(&env.global_file()), serde_json::json!({}));

    // A sibling `vcs.autofix` keeps the `vcs` object while `review` goes.
    env.write_global(
        r#"{
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": { "model": { "provider_id": "anthropic", "model_id": "claude" } }
            }
        }"#,
    );
    persist_review_model(None).expect("clear model");
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({ "vcs": { "autofix": { "poll_secs": 45 } } })
    );

    // A second clear is a no-op and leaves the bytes as they are.
    let before = std::fs::read_to_string(env.global_file()).expect("read");
    persist_review_model(None).expect("clear model again");
    assert_eq!(
        std::fs::read_to_string(env.global_file()).expect("read"),
        before
    );
}

#[test]
#[serial]
fn test_persist_review_writes_the_explicit_config_target_and_never_the_global() {
    let env = Isolated::new();
    let explicit = env.tmp.path().join("explicit.json");
    std::fs::write(&explicit, "{\n  \"note\": \"keep me\"\n}\n").expect("seed explicit");
    Config::set_config_write_target(Some(explicit.clone()));

    persist_review_enabled(true).expect("persist enabled");
    persist_review_model(Some(&ReviewModelRef {
        provider_id: "anthropic".to_string(),
        model_id: "claude".to_string(),
    }))
    .expect("persist model");

    assert_eq!(
        read_json(&explicit),
        serde_json::json!({
            "note": "keep me",
            "vcs": {
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "anthropic", "model_id": "claude" }
                }
            }
        }),
        "--config is the loaded source, so it must receive the settings"
    );
    assert!(
        !env.global_file().exists(),
        "the unused user-global file must not be created in --config mode"
    );
}

#[test]
#[serial]
fn test_persist_review_refuses_a_malformed_vcs_section() {
    let env = Isolated::new();
    env.write_global(r#"{ "vcs": "not-an-object" }"#);
    let before = std::fs::read_to_string(env.global_file()).expect("read");

    let err = persist_review_enabled(true).expect_err("a non-object vcs must be refused");
    assert!(
        err.to_string().contains("'vcs'"),
        "the error names the offending key: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(env.global_file()).expect("read"),
        before,
        "a refused edit must leave the file untouched"
    );

    env.write_global(r#"{ "vcs": { "review": [] } }"#);
    let err = persist_review_model(Some(&ReviewModelRef {
        provider_id: "a".to_string(),
        model_id: "b".to_string(),
    }))
    .expect_err("a non-object vcs.review must be refused");
    assert!(
        err.to_string().contains("'vcs.review'"),
        "the error names the offending key: {err}"
    );
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({ "vcs": { "review": [] } }),
        "a refused edit must leave the file untouched"
    );
}

#[test]
#[serial]
fn test_persist_review_settings_writes_switch_and_model_together() {
    let env = Isolated::new();
    env.write_global(
        r#"{
            "username": "me",
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": { "enabled": false }
            }
        }"#,
    );
    let model = ReviewModelRef {
        provider_id: "anthropic".to_string(),
        model_id: "claude".to_string(),
    };
    let written = persist_review_settings(true, Some(&model), true).expect("persist settings");
    assert_eq!(written, env.global_file());
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "username": "me",
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "anthropic", "model_id": "claude" }
                }
            }
        }),
        "both settings are stored in one edit and every sibling key is kept"
    );

    persist_review_settings(false, None, true).expect("clear model and turn off");
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "username": "me",
            "vcs": {
                "autofix": { "poll_secs": 45 },
                "review": { "enabled": false }
            }
        }),
        "returning to the main model removes `model` and keeps the siblings"
    );
}

#[test]
#[serial]
fn test_persist_review_settings_stores_the_autofix_default_across_a_reload() {
    let env = Isolated::new();
    env.write_global(r#"{"vcs":{"autofix":{"poll_secs":45},"review":{"enabled":true}}}"#);
    persist_review_settings(true, None, false).expect("turn the default off");
    assert_eq!(
        read_json(&env.global_file()),
        serde_json::json!({
            "vcs": {
                "autofix": { "poll_secs": 45, "default_on": false },
                "review": { "enabled": true }
            }
        }),
        "only the Auto-fix default changes"
    );
    let project = env.project("app", "{}");
    std::env::set_current_dir(&project).expect("enter the project");
    Config::invalidate_load_cache();
    let config = Config::load().expect("reload");
    assert!(!config.vcs.autofix.default_on(), "the choice is persisted");
    assert!(config.vcs.review.enabled(), "reviews stay on");

    persist_review_settings(true, None, true).expect("turn the default on");
    assert_eq!(
        read_json(&env.global_file())["vcs"]["autofix"]["default_on"],
        true
    );
}
