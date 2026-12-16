//! Integration tests for the dry-run readiness report (T-022).
//!
//! These tests exercise the public [`run_dry_run`] function against temporary
//! configuration directories, with the ambient global config and environment
//! overrides cleared so the verdict does not depend on the host. Each test
//! asserts both the reported [`ReadinessVerdict`] and the suggested exit code.
#![allow(unsafe_code, clippy::await_holding_lock)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::{
    dry_run::{DryRunInputs, ReadinessStatus, ReadinessVerdict},
    provider::create_default_registry as create_provider_registry,
    tool::create_default_registry as create_tool_registry,
};
use tempfile::TempDir;

/// Saves an environment variable and restores it (or removes it) on drop.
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

    fn remove(key: &'static str) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: process-global mutation, serialised by `global_env_lock`.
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

/// Clear the ambient configuration sources `run_dry_run` layers on top of the
/// explicit `--config` file: the global config under `XDG_CONFIG_HOME` and the
/// two `CODEMASON_CONFIG*` environment overrides.
fn isolate_config() -> (TempDir, EnvGuard, EnvGuard, EnvGuard) {
    let xdg = crate::test_temp_dir().expect("failed to create temp dir");
    let g1 = EnvGuard::set("XDG_CONFIG_HOME", xdg.path());
    let g2 = EnvGuard::remove("CODEMASON_CONFIG");
    let g3 = EnvGuard::remove("CODEMASON_CONFIG_CONTENT");
    (xdg, g1, g2, g3)
}

/// Write `contents` to `dir/codemason.json` and return the file path.
fn write_config(dir: &TempDir, contents: &str) -> PathBuf {
    let path = dir.path().join("codemason.json");
    std::fs::write(&path, contents).expect("failed to write temp config");
    path
}

/// Build a default set of registries and inputs for a temp directory.
fn dry_run_inputs(dir: &TempDir, config_path: Option<PathBuf>) -> DryRunInputs {
    DryRunInputs {
        config_path,
        agent_name: "general".to_string(),
        model_override: None,
        provider_registry: Arc::new(create_provider_registry()),
        tool_registry: Arc::new(create_tool_registry()),
        working_dir: dir.path().to_path_buf(),
    }
}

#[tokio::test]
async fn test_dry_run_known_good_ready_exit_0() {
    let _env = crate::global_env_lock();
    let (_xdg, _g1, _g2, _g3) = isolate_config();
    let dir = crate::test_temp_dir().expect("failed to create temp dir");
    // Use an explicit provider config with no required environment variables so
    // the provider section is READY regardless of the host environment.
    let config = r#"
{
  "defaultAgent": "general",
  "provider": {
    "anthropic": {
      "env": []
    }
  }
}
"#;
    let path = write_config(&dir, config);
    let inputs = dry_run_inputs(&dir, Some(path));

    let (report, exit_code) = codemason_agent::dry_run::run_dry_run(inputs).await;

    assert_eq!(
        report.verdict,
        ReadinessVerdict::Ready,
        "known-good config should report READY; sections: {:?}",
        report.sections
    );
    assert_eq!(exit_code, 0, "READY should map to exit code 0");
}

#[tokio::test]
async fn test_dry_run_broken_mcp_blocked_exit_1() {
    let _env = crate::global_env_lock();
    let (_xdg, _g1, _g2, _g3) = isolate_config();
    let dir = crate::test_temp_dir().expect("failed to create temp dir");
    // A reachable loopback address on a port that is almost certainly closed.
    let config = r#"
{
  "defaultAgent": "general",
  "provider": {
    "anthropic": {
      "env": []
    }
  },
  "mcp": {
    "broken": {
      "type": "http",
      "url": "http://127.0.0.1:1/sse"
    }
  }
}
"#;
    let path = write_config(&dir, config);
    let inputs = dry_run_inputs(&dir, Some(path));

    let (report, exit_code) = codemason_agent::dry_run::run_dry_run(inputs).await;

    assert_eq!(
        report.verdict,
        ReadinessVerdict::Blocked,
        "unreachable HTTP MCP server should block the deployment; sections: {:?}",
        report.sections
    );
    assert_eq!(exit_code, 1, "BLOCKED should map to exit code 1");

    let mcp_section = report
        .sections
        .iter()
        .find(|s| s.name == "mcp")
        .expect("mcp section should be present");
    assert_eq!(mcp_section.status, ReadinessStatus::Blocked);
    assert!(mcp_section.items.iter().any(|item| item.name == "broken"));
}

#[tokio::test]
async fn test_dry_run_missing_skill_warning_exit_0() {
    let _env = crate::global_env_lock();
    let (_xdg, _g1, _g2, _g3) = isolate_config();
    let dir = crate::test_temp_dir().expect("failed to create temp dir");
    let missing_dir = dir.path().join("missing-skills");
    // The directory is intentionally absent.
    assert!(!missing_dir.exists());
    let config = format!(
        r#"
{{
  "defaultAgent": "general",
  "provider": {{
    "anthropic": {{
      "env": []
    }}
  }},
  "skill_dirs": ["{}"]
}}
"#,
        missing_dir.display().to_string().replace('\\', "/")
    );
    let path = write_config(&dir, &config);
    let inputs = dry_run_inputs(&dir, Some(path));

    let (report, exit_code) = codemason_agent::dry_run::run_dry_run(inputs).await;

    assert_eq!(
        report.verdict,
        ReadinessVerdict::Warning,
        "missing configured skill directory should warn; sections: {:?}",
        report.sections
    );
    assert_eq!(exit_code, 0, "WARNING should map to exit code 0");

    let skills_section = report
        .sections
        .iter()
        .find(|s| s.name == "skills")
        .expect("skills section should be present");
    assert_eq!(skills_section.status, ReadinessStatus::Warning);
    // The item names the configured directory; compare as paths, since the
    // config spells it with `/` and Windows displays it with `\`.
    assert!(skills_section.items.iter().any(|item| {
        std::path::Path::new(&item.name) == missing_dir && item.status == ReadinessStatus::Warning
    }));
}
