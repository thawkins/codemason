//! Second-pass integration tests for the dry-run readiness report.
//!
//! The first-pass file `tests/test_dry_run.rs` covers the three headline
//! verdicts (READY/BLOCKED/WARNING) through a single explicit config each.
//! This file drives the *remaining* branches of `src/dry_run.rs` through its
//! public surface only (`run_dry_run`, `ReadinessReport`, the enums/structs).
//!
//! Every test that calls `run_dry_run` first isolates the ambient global
//! config (`XDG_CONFIG_HOME`, `CODEMASON_CONFIG`, `CODEMASON_CONFIG_CONTENT`) with
//! [`EnvGuard`] so a developer's real `~/.config/codemason/codemason.json` cannot
//! change the verdict, then restores the previous environment on drop. Those
//! process-global mutations are serialised with `serial_test::serial`.
//!
//! `std::env::set_var`/`remove_var` are `unsafe` in Rust 2024; the workspace
//! denies `unsafe_code`, so this test target opts back in explicitly (the
//! same pattern as `test_mcp_connect_timeout.rs` and
//! `crates/codemason-config/tests/test_yolo_persistence.rs`).

#![allow(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::ProviderRegistry;
use codemason_agent::dry_run::{
    DryRunInputs, ReadinessItem, ReadinessReport, ReadinessSection, ReadinessStatus,
    ReadinessVerdict,
};
use codemason_agent::provider::create_default_registry as create_provider_registry;
use codemason_agent::tool::{
    Tool, ToolContext, ToolOutput, ToolRegistry, create_default_registry as create_tool_registry,
};
use serde_json::json;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Environment isolation
// ---------------------------------------------------------------------------

/// Saves an environment variable and restores it (or removes it) on drop.
struct EnvGuard {
    key: &'static str,
    prev: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: process-global mutation; serialised by `serial_test::serial`.
        unsafe { std::env::set_var(key, value) };
        Self { key, prev }
    }

    fn remove(key: &'static str) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: process-global mutation; serialised by `serial_test::serial`.
        unsafe { std::env::remove_var(key) };
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: restoring the value saved in `set`/`remove`.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

/// Moves the process cwd into a scratch dir under `target/temp` and restores it
/// on drop.
///
/// With no global or project config on disk, `Config::load()` writes a default
/// `.codemason/codemason.json` into the process cwd, which under nextest is the
/// crate directory. Pinning the cwd keeps that first-run write out of the
/// repository.
struct CwdGuard {
    prev: PathBuf,
}

impl CwdGuard {
    fn enter() -> Self {
        let prev = std::env::current_dir().expect("cwd");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/temp/dry-run-extra-cwd")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&dir).expect("scratch cwd");
        std::env::set_current_dir(&dir).expect("enter scratch cwd");
        Self { prev }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        // Best effort: the previous cwd always exists unless the test removed it.
        if let Err(e) = std::env::set_current_dir(&self.prev) {
            eprintln!("could not restore cwd {}: {e}", self.prev.display());
        }
    }
}

/// Redirects `XDG_CONFIG_HOME` to an empty temp dir, clears the two config
/// override env vars and pins the cwd to a scratch dir, so `run_dry_run`
/// observes no ambient configuration and writes nothing into the repository.
///
/// The returned `TempDir` and guards must stay bound for the test's duration.
fn isolate() -> (TempDir, EnvGuard, EnvGuard, EnvGuard, CwdGuard) {
    let xdg = crate::test_temp_dir().expect("temp dir");
    let g1 = EnvGuard::set("XDG_CONFIG_HOME", xdg.path());
    let g2 = EnvGuard::remove("CODEMASON_CONFIG");
    let g3 = EnvGuard::remove("CODEMASON_CONFIG_CONTENT");
    (xdg, g1, g2, g3, CwdGuard::enter())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Writes `value` as pretty JSON to `dir/codemason.json` and returns the path.
fn write_json(dir: &TempDir, value: &serde_json::Value) -> PathBuf {
    let path = dir.path().join("codemason.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(value).expect("serialise"),
    )
    .expect("write config");
    path
}

/// Builds default dry-run inputs against `working_dir`.
fn inputs(working_dir: PathBuf, config_path: Option<PathBuf>) -> DryRunInputs {
    DryRunInputs {
        config_path,
        agent_name: "general".to_string(),
        model_override: None,
        provider_registry: Arc::new(create_provider_registry()),
        tool_registry: Arc::new(create_tool_registry()),
        working_dir,
    }
}

fn section<'a>(report: &'a ReadinessReport, name: &str) -> &'a ReadinessSection {
    report
        .sections
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("section '{name}' present"))
}

fn item<'a>(sec: &'a ReadinessSection, name: &str) -> &'a ReadinessItem {
    sec.items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("item '{name}' present"))
}

/// A minimal tool whose permission category has no `family:` prefix, so
/// `tools_section` classifies it as uncategorised.
struct EmptyCategoryTool;

#[async_trait::async_trait]
impl Tool for EmptyCategoryTool {
    fn name(&self) -> &'static str {
        "test_empty_category"
    }

    fn description(&self) -> &'static str {
        "test-only tool with an empty permission family"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    fn permission_category(&self) -> &'static str {
        ""
    }

    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &ToolContext,
    ) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput {
            content: String::new(),
            metadata: None,
        })
    }
}

/// Spawns a one-shot-per-connection HTTP responder on an ephemeral loopback
/// port and returns its address. Used to exercise `check_http_mcp` without a
/// real network dependency.
fn spawn_http_responder(status_line: &'static str) -> std::net::SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    std::thread::spawn(move || {
        let mut served = 0;
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let resp =
                format!("HTTP/1.1 {status_line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(resp.as_bytes());
            served += 1;
            if served >= 4 {
                break;
            }
        }
    });
    addr
}

// ---------------------------------------------------------------------------
// config section
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_config_section_defaults_when_no_config_found() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work dir");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Ready);
    assert_eq!(cfg.items.len(), 1);
    assert_eq!(cfg.items[0].name, "config");
    assert_eq!(
        cfg.items[0].message,
        "No config files found; using defaults"
    );
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_config_explicit_invalid_json_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = dir.path().join("codemason.json");
    std::fs::write(&path, "{ not valid json").expect("write bad config");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message.contains("Failed to parse"))
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_config_explicit_missing_file_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = dir.path().join("does-not-exist.json");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message.contains("Failed to read config file"))
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_explicit_config_skips_the_global_project_and_env_layers() {
    // `--config <file>` is the only config the real run loads (`src/main.rs`
    // `load_startup_config`): a broken global, project or environment config
    // must not block or change the readiness report computed for it.
    let (xdg, _g1, _g2, _g3, _cwd) = isolate();
    std::fs::create_dir_all(xdg.path().join("codemason")).expect("mkdir global");
    std::fs::write(
        xdg.path().join("codemason").join("codemason.json"),
        "{ broken global",
    )
    .expect("write global");
    let work = crate::test_temp_dir().expect("work");
    std::fs::create_dir_all(work.path().join(".codemason")).expect("mkdir project");
    std::fs::write(
        work.path().join(".codemason").join("codemason.json"),
        "{ broken project",
    )
    .expect("write project");
    let _content = EnvGuard::set("CODEMASON_CONFIG_CONTENT", "{ broken inline");

    let explicit_dir = crate::test_temp_dir().expect("explicit dir");
    let explicit = write_json(
        &explicit_dir,
        &json!({"provider": {"anthropic": {"env": []}}}),
    );

    let (report, exit) = codemason_agent::dry_run::run_dry_run(inputs(
        work.path().to_path_buf(),
        Some(explicit.clone()),
    ))
    .await;

    let cfg = section(&report, "config");
    assert_eq!(
        cfg.status,
        ReadinessStatus::Ready,
        "the excluded layers must not block the report: {cfg:?}"
    );
    assert_eq!(
        cfg.items.len(),
        1,
        "only the explicit file is read: {cfg:?}"
    );
    assert_eq!(cfg.items[0].name, explicit.display().to_string());
    assert_eq!(cfg.items[0].message, "Config loaded");
    assert_eq!(report.verdict, ReadinessVerdict::Ready);
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_config_parse_error_redacts_a_credential_in_the_serde_message() {
    // serde_json echoes the unexpected value in its invalid_type message, so a
    // credential in a wrongly-typed field reached stdout and the CI report
    // unless the whole diagnostic is redacted, not only the echoed line.
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = dir.path().join("codemason.json");
    let secret = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAA";
    std::fs::write(&path, format!(r#"{{"provider": "{secret}"}}"#)).expect("write bad config");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    let message = &cfg
        .items
        .iter()
        .find(|i| i.status == ReadinessStatus::Blocked)
        .expect("a blocked item")
        .message;
    assert!(
        !message.contains(secret),
        "the credential is redacted from the whole diagnostic: {message}"
    );
    assert!(
        message.contains("[REDACTED]"),
        "the redaction marker is present: {message}"
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_config_parse_error_strips_terminal_escapes_from_the_echo() {
    // The echoed offending line is raw file content: an ESC sequence in it must
    // not reach the terminal that prints the readiness report (SEC-078).
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = dir.path().join("codemason.json");
    std::fs::write(&path, "\u{1b}]0;evil\u{07} not json").expect("write bad config");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    let message = &cfg
        .items
        .iter()
        .find(|i| i.status == ReadinessStatus::Blocked)
        .expect("a blocked item")
        .message;
    assert!(
        !message.contains('\u{1b}') && !message.contains("evil"),
        "terminal escapes from the echoed line are stripped: {message}"
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_global_config_loaded_from_xdg() {
    let xdg = crate::test_temp_dir().expect("xdg");
    std::fs::create_dir_all(xdg.path().join("codemason")).expect("mkdir");
    std::fs::write(xdg.path().join("codemason").join("codemason.json"), "{}")
        .expect("write global");
    let _x = EnvGuard::set("XDG_CONFIG_HOME", xdg.path());
    let _c = EnvGuard::remove("CODEMASON_CONFIG");
    let _cc = EnvGuard::remove("CODEMASON_CONFIG_CONTENT");
    let work = crate::test_temp_dir().expect("work");

    let (report, _exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Ready);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message == "Config loaded" && i.name.ends_with("codemason.json"))
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_global_config_invalid_blocked() {
    let xdg = crate::test_temp_dir().expect("xdg");
    std::fs::create_dir_all(xdg.path().join("codemason")).expect("mkdir");
    std::fs::write(
        xdg.path().join("codemason").join("codemason.json"),
        "{ broken global",
    )
    .expect("write global");
    let _x = EnvGuard::set("XDG_CONFIG_HOME", xdg.path());
    let _c = EnvGuard::remove("CODEMASON_CONFIG");
    let _cc = EnvGuard::remove("CODEMASON_CONFIG_CONTENT");
    let work = crate::test_temp_dir().expect("work");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message.contains("Failed to parse"))
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_project_config_loaded() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work");
    let project_dir = work.path().join(".codemason");
    std::fs::create_dir_all(&project_dir).expect("mkdir project");
    let project_path = project_dir.join("codemason.json");
    std::fs::write(&project_path, "{}").expect("write project config");

    let (report, _exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert!(
        cfg.items
            .iter()
            .any(|i| i.name == project_path.display().to_string() && i.message == "Config loaded")
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_project_config_invalid_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work");
    let project_dir = work.path().join(".codemason");
    std::fs::create_dir_all(&project_dir).expect("mkdir project");
    std::fs::write(project_dir.join("codemason.json"), "{ bad project").expect("write project");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message.contains("Failed to parse"))
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_project_config_with_a_retired_alias_spelling_is_blocked() {
    // FR-031 (T-042): the readiness report parses the same files the real
    // loader reads, so a `tools.aliases` entry naming a retired codemason tool
    // spelling blocks the config section here exactly as it stops the real load.
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work");
    let project_dir = work.path().join(".codemason");
    std::fs::create_dir_all(&project_dir).expect("mkdir project");
    std::fs::write(
        project_dir.join("codemason.json"),
        r#"{"tools": {"aliases": {"bash": "Bash"}}}"#,
    )
    .expect("write project");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    let blocked = cfg
        .items
        .iter()
        .find(|i| i.status == ReadinessStatus::Blocked)
        .unwrap_or_else(|| panic!("a blocked config item is reported: {cfg:?}"));
    assert!(
        blocked.message.contains("bash") && blocked.message.contains("Bash"),
        "the report must name the retired spelling and its replacement: {}",
        blocked.message
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_project_config_with_an_unregistered_alias_target_still_loads() {
    // The other half of FR-031: an alias target this build does not register is
    // not a load error, because a plugin or MCP tool may be bridged after the
    // configuration was read. The readiness report must agree with the loader.
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work");
    let project_dir = work.path().join(".codemason");
    std::fs::create_dir_all(&project_dir).expect("mkdir project");
    std::fs::write(
        project_dir.join("codemason.json"),
        r#"{"tools": {"aliases": {"WebFetch": "tool_from_a_plugin_bridged_later"}}}"#,
    )
    .expect("write project");

    let (report, _exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert!(
        !cfg.items
            .iter()
            .any(|i| i.status == ReadinessStatus::Blocked),
        "an unregistered alias target must not block the readiness report: {cfg:?}"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_env_config_path_loaded() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let env_path = dir.path().join("env-config.json");
    std::fs::write(&env_path, "{}").expect("write env config");
    let _c = EnvGuard::set("CODEMASON_CONFIG", &env_path);
    let work = crate::test_temp_dir().expect("work");

    let (report, _exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert!(
        cfg.items
            .iter()
            .any(|i| i.name == env_path.display().to_string() && i.message == "Config loaded")
    );
}

#[tokio::test]
#[serial_test::serial]
async fn test_env_config_path_invalid_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let env_path = dir.path().join("env-config.json");
    std::fs::write(&env_path, "{ bad env").expect("write env config");
    let _c = EnvGuard::set("CODEMASON_CONFIG", &env_path);
    let work = crate::test_temp_dir().expect("work");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    assert!(
        cfg.items
            .iter()
            .any(|i| i.message.contains("Failed to parse"))
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_env_config_content_inline_loaded() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let _cc = EnvGuard::set("CODEMASON_CONFIG_CONTENT", "{}");
    let work = crate::test_temp_dir().expect("work");

    let (report, _exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    let inline = item(cfg, "CODEMASON_CONFIG_CONTENT");
    assert_eq!(inline.status, ReadinessStatus::Ready);
    assert_eq!(inline.message, "Inline config loaded");
}

#[tokio::test]
#[serial_test::serial]
async fn test_env_config_content_invalid_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let _cc = EnvGuard::set("CODEMASON_CONFIG_CONTENT", "{ not json");
    let work = crate::test_temp_dir().expect("work");

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(work.path().to_path_buf(), None)).await;

    let cfg = section(&report, "config");
    assert_eq!(cfg.status, ReadinessStatus::Blocked);
    let inline = item(cfg, "CODEMASON_CONFIG_CONTENT");
    assert_eq!(inline.status, ReadinessStatus::Blocked);
    assert!(inline.message.contains("Failed to parse"));
    assert_eq!(exit, 1);
}

// ---------------------------------------------------------------------------
// provider section
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_provider_model_override_applied() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(&dir, &json!({"provider": {"anthropic": {"env": []}}}));
    let mut ins = inputs(dir.path().to_path_buf(), Some(path));
    ins.model_override = Some("openai/gpt-4o".to_string());

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let prov = section(&report, "provider");
    let resolved = item(prov, "resolved");
    assert!(
        resolved.message.contains("openai/gpt-4o"),
        "resolved message was: {}",
        resolved.message
    );
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_provider_model_override_invalid_format_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(&dir, &json!({"provider": {"anthropic": {"env": []}}}));
    let mut ins = inputs(dir.path().to_path_buf(), Some(path));
    ins.model_override = Some("no-slash-here".to_string());

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let prov = section(&report, "provider");
    assert_eq!(prov.status, ReadinessStatus::Blocked);
    let bad = item(prov, "model_override");
    assert_eq!(bad.status, ReadinessStatus::Blocked);
    assert!(bad.message.contains("Invalid --model format"));
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_provider_no_model_resolvable_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let work = crate::test_temp_dir().expect("work");
    let mut ins = inputs(work.path().to_path_buf(), None);
    // An empty provider registry means `resolve_default_model` finds nothing.
    ins.provider_registry = Arc::new(ProviderRegistry::new());

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let prov = section(&report, "provider");
    assert_eq!(prov.status, ReadinessStatus::Blocked);
    assert!(
        prov.items
            .iter()
            .any(|i| i.message == "No provider/model could be resolved")
    );
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_provider_all_env_present_ready() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({"provider": {"openai": {"env": ["CODEMASON_DR_TEST_PRESENT"]}}}),
    );
    let _present = EnvGuard::set("CODEMASON_DR_TEST_PRESENT", "1");
    let mut ins = inputs(dir.path().to_path_buf(), Some(path));
    ins.model_override = Some("openai/gpt-4o".to_string());

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let prov = section(&report, "provider");
    let openai = item(prov, "openai");
    assert_eq!(openai.status, ReadinessStatus::Ready);
    assert!(
        openai
            .message
            .contains("All required environment variables present")
    );
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_provider_missing_env_warning() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({"provider": {"openai": {"env": ["CODEMASON_DR_TEST_ABSENT_ZZZ"]}}}),
    );
    let _absent = EnvGuard::remove("CODEMASON_DR_TEST_ABSENT_ZZZ");
    let mut ins = inputs(dir.path().to_path_buf(), Some(path));
    ins.model_override = Some("openai/gpt-4o".to_string());

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let prov = section(&report, "provider");
    let openai = item(prov, "openai");
    assert_eq!(openai.status, ReadinessStatus::Warning);
    assert!(openai.message.contains("Missing environment variables"));
    // A warning is non-fatal: the deployment still exits 0.
    assert_eq!(exit, 0);
    assert_eq!(report.verdict, ReadinessVerdict::Warning);
}

// ---------------------------------------------------------------------------
// skills section
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_skills_dir_is_file_warning() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let not_a_dir = dir.path().join("skills-file");
    std::fs::write(&not_a_dir, "not a directory").expect("write file");
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "skill_dirs": [not_a_dir.display().to_string()]
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let skills = section(&report, "skills");
    assert_eq!(skills.status, ReadinessStatus::Warning);
    let entry = item(skills, &not_a_dir.display().to_string());
    assert_eq!(entry.status, ReadinessStatus::Warning);
    assert_eq!(
        entry.message,
        "Configured skill_dirs entry is not a directory"
    );
    assert_eq!(exit, 0);
}

// ---------------------------------------------------------------------------
// tools section
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_tools_unknown_category_warning() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(&dir, &json!({"provider": {"anthropic": {"env": []}}}));

    let registry = ToolRegistry::new();
    registry.register(Arc::new(EmptyCategoryTool));
    let mut ins = inputs(dir.path().to_path_buf(), Some(path));
    ins.tool_registry = Arc::new(registry);

    let (report, exit) = codemason_agent::dry_run::run_dry_run(ins).await;

    let tools = section(&report, "tools");
    let uncategorized = item(tools, "uncategorized");
    assert_eq!(uncategorized.status, ReadinessStatus::Warning);
    assert!(uncategorized.message.contains("no family prefix"));
    let total = item(tools, "total");
    assert_eq!(total.message, "1 registered tools");
    assert_eq!(
        tools.status,
        ReadinessStatus::Warning,
        "the section takes the worst item status, not a hardcoded Ready"
    );
    assert_eq!(
        report.verdict,
        ReadinessVerdict::Warning,
        "an uncategorized tool makes the report WARNING, not READY"
    );
    assert_eq!(exit, 0, "WARNING still exits 0");
}

// ---------------------------------------------------------------------------
// mcp section
// ---------------------------------------------------------------------------

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_disabled_server_ready() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"s": {"type": "http", "url": "http://127.0.0.1:1", "disabled": true}}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Ready);
    let s = item(mcp, "s");
    assert_eq!(s.status, ReadinessStatus::Ready);
    assert_eq!(s.message, "Server disabled");
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_stdio_spawn_success_ready() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    // A command that exists and exits 0 on the host platform.
    #[cfg(unix)]
    let server = json!({"type": "stdio", "command": "/bin/true"});
    #[cfg(windows)]
    let server = json!({"type": "stdio", "command": "cmd", "args": ["/C", "exit", "0"]});
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"ok": server}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Ready);
    let ok = item(mcp, "ok");
    assert_eq!(ok.status, ReadinessStatus::Ready);
    assert_eq!(ok.message, "stdio server spawned successfully");
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_stdio_spawn_failure_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"bad": {"type": "stdio", "command": "definitely-not-a-real-binary-xyz-123"}}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Blocked);
    let bad = item(mcp, "bad");
    assert_eq!(bad.status, ReadinessStatus::Blocked);
    assert!(bad.message.contains("Failed to spawn stdio server"));
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_invalid_config_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let dir = crate::test_temp_dir().expect("dir");
    // A stdio server with no command fails `validate_mcp_config`.
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"nocommand": {"type": "stdio"}}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Blocked);
    let entry = item(mcp, "nocommand");
    assert_eq!(entry.status, ReadinessStatus::Blocked);
    assert!(entry.message.contains("Config invalid"));
    assert_eq!(exit, 1);
}

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_http_reachable_ready() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let addr = spawn_http_responder("200 OK");
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"h": {
                "type": "http",
                "url": format!("http://{addr}/mcp"),
                "headers": {"X-Test": "1"}
            }}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Ready);
    let h = item(mcp, "h");
    assert_eq!(h.status, ReadinessStatus::Ready);
    assert_eq!(h.message, "HTTP/SSE reachable (status 200)");
    assert_eq!(exit, 0);
}

#[tokio::test]
#[serial_test::serial]
async fn test_mcp_http_error_status_blocked() {
    let (_xdg, _g1, _g2, _g3, _cwd) = isolate();
    let addr = spawn_http_responder("500 Internal Server Error");
    let dir = crate::test_temp_dir().expect("dir");
    let path = write_json(
        &dir,
        &json!({
            "provider": {"anthropic": {"env": []}},
            "mcp": {"h": {"type": "sse", "url": format!("http://{addr}/sse")}}
        }),
    );

    let (report, exit) =
        codemason_agent::dry_run::run_dry_run(inputs(dir.path().to_path_buf(), Some(path))).await;

    let mcp = section(&report, "mcp");
    assert_eq!(mcp.status, ReadinessStatus::Blocked);
    let h = item(mcp, "h");
    assert_eq!(h.status, ReadinessStatus::Blocked);
    assert!(
        h.message.contains("HTTP/SSE connectivity failed") && h.message.contains("HTTP 500"),
        "message was: {}",
        h.message
    );
    assert_eq!(exit, 1);
}

// ---------------------------------------------------------------------------
// report rendering, serde, and enum display / conversion
// ---------------------------------------------------------------------------

#[test]
fn test_report_to_json_and_human_string() {
    let report = ReadinessReport {
        verdict: ReadinessVerdict::Warning,
        sections: vec![
            ReadinessSection {
                name: "config".to_string(),
                status: ReadinessStatus::Ready,
                items: vec![ReadinessItem {
                    name: "config".to_string(),
                    status: ReadinessStatus::Ready,
                    message: "No config files found; using defaults".to_string(),
                }],
            },
            ReadinessSection {
                name: "mcp".to_string(),
                status: ReadinessStatus::Warning,
                items: Vec::new(),
            },
        ],
    };

    let json = report.to_json().expect("to_json");
    assert!(json.contains("\"verdict\": \"WARNING\""));
    assert!(json.contains("\"status\": \"ready\""));

    let human = report.to_human_string();
    assert!(human.contains("config: ready"));
    assert!(human.contains("mcp: warning"));
    assert!(human.contains("Verdict: WARNING"));

    let back: ReadinessReport = serde_json::from_str(&json).expect("round trip");
    assert_eq!(back.verdict, ReadinessVerdict::Warning);
    assert_eq!(back.sections.len(), 2);
    assert_eq!(back.sections[0].items.len(), 1);
}

#[test]
fn test_verdict_status_display_and_conversion() {
    assert_eq!(ReadinessVerdict::Ready.to_string(), "READY");
    assert_eq!(ReadinessVerdict::Warning.to_string(), "WARNING");
    assert_eq!(ReadinessVerdict::Blocked.to_string(), "BLOCKED");

    assert_eq!(ReadinessStatus::Ready.to_string(), "ready");
    assert_eq!(ReadinessStatus::Warning.to_string(), "warning");
    assert_eq!(ReadinessStatus::Blocked.to_string(), "blocked");

    assert_eq!(
        ReadinessStatus::from(ReadinessVerdict::Ready),
        ReadinessStatus::Ready
    );
    assert_eq!(
        ReadinessStatus::from(ReadinessVerdict::Warning),
        ReadinessStatus::Warning
    );
    assert_eq!(
        ReadinessStatus::from(ReadinessVerdict::Blocked),
        ReadinessStatus::Blocked
    );
}
