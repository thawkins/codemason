//! The M-025 config load cache notices a config file created after the first
//! load (AUD-A-5).
//!
//! The cache key used to record only the candidate files that existed at load
//! time, so a global `codemason.json` that appeared later (a `git pull`, the
//! user's editor, another process) was never read by a long-running process.

#![allow(unsafe_code)]

use codemason_config::Config;
use serial_test::serial;

/// Restores the env vars this test redirects.
struct EnvGuard(Vec<(&'static str, Option<String>)>);

impl EnvGuard {
    fn new() -> Self {
        Self(
            [
                "XDG_CONFIG_HOME",
                "CODEMASON_CONFIG",
                "CODEMASON_CONFIG_CONTENT",
            ]
            .into_iter()
            .map(|k| (k, std::env::var(k).ok()))
            .collect(),
        )
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.0 {
            match v {
                Some(val) => unsafe { std::env::set_var(k, val) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
    }
}

#[test]
#[serial]
fn test_load_cache_sees_a_global_config_created_after_the_first_load() {
    let _env = EnvGuard::new();
    let tmp = crate::test_temp_dir().expect("temp dir");
    let xdg = tmp.path().join(".config");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(project.join(".codemason")).expect("project dir");
    std::fs::write(project.join(".codemason").join("codemason.json"), "{}")
        .expect("project config");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &xdg) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };

    // First load: no global config exists yet, so the default applies.
    let first = Config::load_for(&project).expect("first load");
    assert!(first.code_index.enabled, "codeindex defaults to enabled");

    // The global config appears afterwards.
    std::fs::create_dir_all(xdg.join("codemason")).expect("global dir");
    std::fs::write(
        xdg.join("codemason").join("codemason.json"),
        r#"{ "code_index": { "enabled": false } }"#,
    )
    .expect("global config");

    let second = Config::load_for(&project).expect("second load");
    assert!(
        !second.code_index.enabled,
        "the newly created global config must be read, not the cached result"
    );
}
