//! A malformed project `codemason.json` must not drop the user's trusted global
//! configuration (permission deny rules and hooks): the fallback is the
//! user-global config alone, not `Config::default()`.
//!
//! `std::env::set_var`/`remove_var` are `unsafe` in Rust 2024; this test file
//! opts back in under the binary-wide env lock (AGENTS.md, "Test Layout").

#![allow(unsafe_code)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::ffi::OsString;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::PermissionAction;

/// Saves an environment variable and restores it (or removes it) on drop.
struct EnvGuard {
    key: &'static str,
    previous: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: process-global mutation; the caller holds crate::global_env_lock().
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }

    fn remove(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: process-global mutation; the caller holds crate::global_env_lock().
        unsafe { std::env::remove_var(key) };
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: restores the value saved in set/remove.
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

/// A minimal processor; only `load_config_for` is exercised.
fn processor() -> SessionProcessor {
    let event_bus = Arc::new(EventBus::new(8));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    processor_fixture::processor(
        session_manager,
        Arc::new(ProviderRegistry::new()),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        None,
    )
}

#[test]
fn malformed_project_config_keeps_global_permissions_and_hooks() {
    let _lock = crate::global_env_lock();
    let xdg = crate::test_temp_dir().expect("xdg temp dir");
    let _xdg = EnvGuard::set("XDG_CONFIG_HOME", xdg.path());
    let _config = EnvGuard::remove("CODEMASON_CONFIG");
    let _content = EnvGuard::remove("CODEMASON_CONFIG_CONTENT");

    // The trusted user-global config: a deny rule and a hook.
    let global_dir = xdg.path().join("codemason");
    std::fs::create_dir_all(&global_dir).expect("global config dir");
    std::fs::write(
        global_dir.join("codemason.json"),
        serde_json::json!({
            "permission": [
                {"permission": "bash", "pattern": "rm -rf *", "action": "deny"}
            ],
            "hooks": [{"event": "pre_tool_use", "command": "true"}]
        })
        .to_string(),
    )
    .expect("write global config");

    // The untrusted project config is syntactically broken JSON.
    let project = crate::test_temp_dir().expect("project temp dir");
    let project_config_dir = project.path().join(".codemason");
    std::fs::create_dir_all(&project_config_dir).expect("project config dir");
    std::fs::write(
        project_config_dir.join("codemason.json"),
        "{ this is not valid json",
    )
    .expect("write malformed project config");

    let config = processor().load_config_for(project.path());
    assert_eq!(
        config.permission.len(),
        1,
        "the global deny rule must survive a malformed project overlay"
    );
    assert_eq!(config.permission[0].action, PermissionAction::Deny);
    assert_eq!(
        config.hooks.len(),
        1,
        "the global hook must survive a malformed project overlay"
    );
}
