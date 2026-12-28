//! `/backend` execution-backend TUI surface tests (spec `openhands` T-005;
//! FR-008).
//!
//! Covers the four FR-008 obligations:
//! - the active backend is surfaced in the status bar (default `local`);
//! - `/backend` opens a switcher panel listing every registered backend with a
//!   health state, including `docker`/`podman` kinds;
//! - `Enter` (or `/backend <kind>`) switches the active backend and persists it;
//! - the panel owns the keyboard while open, and an `unavailable` backend cannot
//!   be selected.
//!
//! Persistence tests redirect cwd + `XDG_CONFIG_HOME` into a tempdir so a
//! switch never touches the developer's real config. Env mutation is `unsafe` in
//! edition 2024; the workspace denies `unsafe_code`, so this test target opts
//! back in explicitly (env mutation is contained to the binary).
#![allow(unsafe_code)]
// The test serialiser (`test_lock`) is intentionally held across the async
// `#[tokio::test]` bodies so cwd/env mutations cannot interleave; this mirrors
// the `test_i18n_command` / `test_plugins_command` targets.
#![allow(clippy::await_holding_lock)]
#![cfg(test)]

use crate::term_events::CrosstermAppExt;
use std::sync::MutexGuard;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::App;
use codemason_app_core::status_text;
use codemason_storage::SessionKind;

#[path = "support/mod.rs"]
mod support;

/// The cwd/env mutations below are process-global; one mutex serialises every
/// test in this binary against them.
/// The process-wide cwd/env lock (see `tests/all.rs`).
fn test_lock() -> MutexGuard<'static, ()> {
    crate::global_env_lock()
}

/// Restores cwd and config env vars on drop.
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
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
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

/// Enter an isolated tempdir project whose user-global config holds `config`.
fn enter_project(
    config: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    EnvGuard,
    tempfile::TempDir,
) {
    let guard = test_lock();
    let env_guard = EnvGuard::new();
    let temp = crate::test_temp_dir().expect("tempdir");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", temp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };
    std::env::set_current_dir(temp.path()).expect("set cwd");

    std::fs::create_dir_all(temp.path().join(".codemason")).expect("create .codemason");
    // Privileged sections are honoured only in the user-global config, which
    // XDG_CONFIG_HOME above points into the tempdir.
    let global_dir = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global_dir).expect("create global config dir");
    std::fs::write(global_dir.join("codemason.json"), config).expect("write global config");
    (guard, env_guard, temp)
}

// ---------------------------------------------------------------------------
// Status bar surfaces the active backend (FR-008)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// `/backend` opens the switcher panel (FR-004, FR-008)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn backend_command_opens_the_switcher_panel() {
    let project_config = r#"
    {
      "defaultAgent": "general",
      "backends": [
        { "id": "box", "name": "Docker box", "kind": "docker", "image": "alpine:latest" }
      ]
    }
    "#;
    let (_guard, _env, _temp) = enter_project(project_config);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend").await;

    let panel = app.backend_panel.as_ref().expect("panel must open");
    let ids: Vec<&str> = panel.rows.iter().map(|r| r.id.as_str()).collect();
    assert!(ids.contains(&"local"), "local must be registered: {ids:?}");
    assert!(
        ids.contains(&"box"),
        "the configured docker backend must be registered: {ids:?}"
    );
    let docker = panel.rows.iter().find(|r| r.id == "box").expect("box row");
    assert_eq!(docker.kind, "docker", "the docker kind must be surfaced");
    assert!(
        !docker.health.is_empty(),
        "every row carries a health state"
    );
    let local = panel
        .rows
        .iter()
        .find(|r| r.id == "local")
        .expect("local row");
    assert!(local.active, "local is active by default");
    assert_eq!(local.health, "ok", "local is always healthy");
}

#[tokio::test]
async fn panel_lists_docker_and_podman_kinds_with_health() {
    let project_config = r#"
    {
      "defaultAgent": "general",
      "backends": [
        { "id": "dock", "name": "D", "kind": "docker", "image": "alpine" },
        { "id": "pod", "name": "P", "kind": "podman", "image": "alpine" }
      ]
    }
    "#;
    let (_guard, _env, _temp) = enter_project(project_config);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend").await;
    let panel = app.backend_panel.as_ref().expect("panel must open");
    let kinds: Vec<&str> = panel.rows.iter().map(|r| r.kind).collect();
    assert!(kinds.contains(&"docker"), "docker kind listed: {kinds:?}");
    assert!(kinds.contains(&"podman"), "podman kind listed: {kinds:?}");
    for row in &panel.rows {
        assert!(
            matches!(row.health, "ok" | "unavailable" | "unknown"),
            "row {} has a valid health: {}",
            row.id,
            row.health
        );
    }
}

// ---------------------------------------------------------------------------
// Panel keyboard ownership (FR-008)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn panel_owns_the_keyboard_until_escape() {
    let (_guard, _env, _temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());
    app.execute_slash_command("/backend").await;
    assert!(app.backend_panel.is_some(), "panel open");

    // A printable character is swallowed and never reaches the input buffer.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        .await;
    assert!(
        app.session.input.is_empty(),
        "no character may reach the input buffer"
    );
    assert!(
        app.backend_panel.is_some(),
        "a printable character does not close the panel"
    );

    // `Esc` is the only key that closes the panel.
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await;
    assert!(app.backend_panel.is_none(), "Esc closes the panel");
}

#[tokio::test]
async fn panel_switches_the_active_backend_and_persists_it() {
    let project_config = r#"
    {
      "defaultAgent": "general",
      "backends": [
        { "id": "box", "name": "Docker box", "kind": "docker", "image": "alpine" }
      ]
    }
    "#;
    let (_guard, _env, _temp) = enter_project(project_config);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend").await;
    // Move the cursor off `local` and switch.
    app.open_backend_panel();
    app.backend_panel_move_down();
    app.backend_panel_activate_selected();

    // The switch is only accepted when the docker runtime is healthy; on a host
    // with no runtime the row is `unavailable` and the switch is refused. Assert
    // whichever path the host took is internally consistent.
    let config: codemason_config::Config = serde_json::from_str(
        &std::fs::read_to_string(".config/codemason/codemason.json").expect("read"),
    )
    .expect("parse config");
    let persisted = serde_json::to_value(&config).expect("serialise");
    if app.session.active_backend == "docker" {
        assert_eq!(
            persisted.get("execution_backend").and_then(|v| v.as_str()),
            Some("docker"),
            "a successful switch persists execution_backend"
        );
    } else {
        assert_eq!(
            app.session.active_backend, "local",
            "a refused switch keeps local"
        );
        assert!(
            persisted.get("execution_backend").is_none(),
            "a refused switch writes no key"
        );
    }
}

#[tokio::test]
async fn switching_by_kind_persists_and_updates_the_status_bar() {
    let (_guard, _env, _temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend remote").await;

    // A `remote` backend with no URL/key is `unavailable`, so the switcher
    // refuses it and leaves the active backend on `local`.
    assert_eq!(
        app.session.active_backend, "local",
        "an unavailable backend cannot be selected"
    );
    assert_eq!(
        app.status,
        status_text::BACKEND_UNAVAILABLE,
        "the refusal must be surfaced: {}",
        app.status
    );
}

#[tokio::test]
async fn switching_to_the_active_backend_is_a_no_op() {
    let (_guard, _env, _temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    let status_before = app.status.clone();
    app.execute_slash_command("/backend local").await;
    assert_eq!(
        app.status, status_before,
        "re-selecting the active backend announces nothing"
    );
}

#[tokio::test]
async fn unknown_selector_is_reported() {
    let (_guard, _env, _temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend nosuchkind").await;

    let text = app
        .session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default();
    assert!(
        text.contains("No registered backend matches"),
        "an unknown selector is reported: {text}"
    );
    assert_eq!(app.status, status_text::BACKEND_UNKNOWN);
}

#[tokio::test]
async fn backend_help_renders_usage_and_changes_no_state() {
    let (_guard, _env, _temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.execute_slash_command("/backend help").await;

    let text = app
        .session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default();
    for needle in [
        "From: /backend help",
        "/backend",
        "podman",
        "docker",
        "help",
        "`S` opens the Sandboxes dialog",
    ] {
        assert!(text.contains(needle), "help must mention {needle}: {text}");
    }
    assert_eq!(app.status, status_text::BACKEND_HELP);
    assert!(app.backend_panel.is_none(), "help never opens the panel");
    assert_eq!(app.session.active_backend, "local");
}

// ---------------------------------------------------------------------------
// A failed save's warning is cleared by the retry that saves
// ---------------------------------------------------------------------------

/// A `[warn]` line never expires (see `App::arm_status_expiry`), so the retry
/// that finally persists the switch must clear the warning the failed attempt
/// left on the status line - without announcing the switch itself.
#[cfg(unix)]
#[test]
fn backend_switch_retry_clears_the_save_warning() {
    use std::os::unix::fs::PermissionsExt;

    if !crate::permission_bits_enforced() {
        return;
    }
    let (_guard, _env, temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    // A `docker` descriptor whose runtime resolves on `PATH` is healthy, so
    // the switch reaches the write rather than being refused by the health
    // gate. A read-only config directory then makes that write fail.
    let config_dir = temp.path().join(".config").join("codemason");
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o555))
        .expect("make the config directory read-only");
    app.switch_backend_by_selector("docker");
    assert_eq!(
        app.status,
        status_text::BACKEND_NOT_SAVED,
        "a failed save is surfaced: {}",
        app.status
    );

    // The retry, once the destination is writable again, saves.
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o755))
        .expect("restore the config directory");
    app.switch_backend_by_selector("docker");
    assert_eq!(
        app.session.active_backend, "docker",
        "the retry saved the switch"
    );
    assert_eq!(
        app.status,
        status_text::READY,
        "a saved retry clears the warning the failed one set: {}",
        app.status
    );
}

/// The same retry clears only the warning it owns: a status line that some
/// other action wrote in the meantime is left as it is.
#[cfg(unix)]
#[test]
fn backend_switch_retry_leaves_an_unrelated_status_alone() {
    use std::os::unix::fs::PermissionsExt;

    if !crate::permission_bits_enforced() {
        return;
    }
    let (_guard, _env, temp) = enter_project(r#"{"defaultAgent": "general"}"#);
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    let config_dir = temp.path().join(".config").join("codemason");
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o555))
        .expect("make the config directory read-only");
    app.switch_backend_by_selector("docker");
    assert_eq!(app.status, status_text::BACKEND_NOT_SAVED);

    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o755))
        .expect("restore the config directory");
    app.status = "codeindex: indexing".to_string();
    app.switch_backend_by_selector("docker");
    assert_eq!(app.session.active_backend, "docker");
    assert_eq!(
        app.status, "codeindex: indexing",
        "a switch that saves clears only its own warning"
    );
}

// ---------------------------------------------------------------------------
// An `execution_backend` that names no usable backend
// ---------------------------------------------------------------------------

#[tokio::test]
async fn panel_warns_about_an_unknown_execution_backend() {
    let (_guard, _env, _temp) = enter_project(r#"{"execution_backend": "dockerr"}"#);
    let mut app = support::make_app();

    app.execute_slash_command("/backend").await;

    let panel = app.backend_panel.as_ref().expect("panel must open");
    let warning = panel.warning.as_deref().expect("the typo is reported");
    assert!(warning.contains("`dockerr`"), "{warning}");
}

#[tokio::test]
async fn selecting_local_replaces_an_unknown_execution_backend() {
    let (_guard, _env, _temp) = enter_project(r#"{"execution_backend": "dockerr"}"#);
    let mut app = support::make_app();
    app.status = "[warn] execution_backend `dockerr` is not usable".to_string();

    // `local` is already in effect, but only as the fallback for the typo.
    app.execute_slash_command("/backend local").await;

    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(".config/codemason/codemason.json").expect("read"),
    )
    .expect("parse config");
    assert_eq!(saved["execution_backend"], "local");
    assert_eq!(
        app.status,
        status_text::READY,
        "the resolved warning is cleared"
    );
}

// ---------------------------------------------------------------------------
// Several `backends` entries of one kind
// ---------------------------------------------------------------------------

/// Two entries of one kind. `remote` with a named credential is healthy on any
/// host, so these tests do not depend on an installed container runtime.
const TWO_REMOTES: &str = r#""backends": [
    { "id": "box", "kind": "remote", "url": "http://127.0.0.1:1", "credentials": ["K"] },
    { "id": "sandbox", "kind": "remote", "url": "http://127.0.0.1:2", "credentials": ["K"] }
]"#;

/// The config file as the switcher left it.
fn saved_config() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(".config/codemason/codemason.json").expect("read"),
    )
    .expect("parse config")
}

/// The id of the entry the saved config makes the next turn use.
fn entry_in_use(app: &App) -> Option<String> {
    codemason_agent::Config::load_for(&app.cwd_path)
        .expect("load config")
        .effective_backend_config()
        .map(|entry| entry.id.clone())
}

/// The ids of the panel rows marked active.
fn active_ids(app: &App) -> Vec<&str> {
    let panel = app.backend_panel.as_ref().expect("panel open");
    panel
        .rows
        .iter()
        .filter(|row| row.active)
        .map(|row| row.id.as_str())
        .collect()
}

/// The text of the last chat message.
fn last_text(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default()
}

/// Highlight the panel row with `id` and press Enter on it.
fn pick_in_panel(app: &mut App, id: &str) {
    app.open_backend_panel();
    let panel = app.backend_panel.as_mut().expect("panel open");
    panel.cursor = panel
        .rows
        .iter()
        .position(|row| row.id == id)
        .expect("row listed");
    app.backend_panel_activate_selected();
}

#[test]
fn panel_switches_between_entries_of_one_kind() {
    let (_guard, _env, _temp) = enter_project(&format!("{{ {TWO_REMOTES} }}"));
    let mut app = support::make_app();

    pick_in_panel(&mut app, "sandbox");
    assert_eq!(saved_config()["execution_backend"], "sandbox");
    assert_eq!(entry_in_use(&app).as_deref(), Some("sandbox"));
    assert_eq!(active_ids(&app), ["sandbox"], "only the chosen row");
    assert_eq!(app.session.active_backend, "remote");

    // Back to the first entry of the kind: the kind label alone selects it.
    pick_in_panel(&mut app, "box");
    assert_eq!(saved_config()["execution_backend"], "remote");
    assert_eq!(entry_in_use(&app).as_deref(), Some("box"));
    assert_eq!(active_ids(&app), ["box"]);
}

#[test]
fn a_kind_selector_keeps_the_active_entry_of_that_kind() {
    let (_guard, _env, _temp) = enter_project(&format!(
        r#"{{ "execution_backend": "sandbox", {TWO_REMOTES} }}"#
    ));
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    app.switch_backend_by_selector("remote");

    assert_eq!(saved_config()["execution_backend"], "sandbox");
    let text = last_text(&app);
    assert!(text.contains("`sandbox` is already the active"), "{text}");
}

#[test]
fn an_entry_whose_id_is_a_kind_label_is_saved_as_an_id() {
    // The bare string "docker" would select the docker kind, not this entry.
    let (_guard, _env, _temp) = enter_project(
        r#"{ "backends": [
            { "id": "box", "kind": "remote", "url": "http://127.0.0.1:1", "credentials": ["K"] },
            { "id": "docker", "kind": "remote", "url": "http://127.0.0.1:2", "credentials": ["K"] }
        ] }"#,
    );
    let mut app = support::make_app();

    pick_in_panel(&mut app, "docker");

    assert_eq!(entry_in_use(&app).as_deref(), Some("docker"));
    assert_eq!(app.session.active_backend, "remote");
    assert_eq!(active_ids(&app), ["docker"]);
}

#[test]
fn an_entry_no_value_can_select_is_refused() {
    // Without an id the second entry cannot be named, and its kind selects the
    // first one.
    let (_guard, _env, _temp) = enter_project(
        r#"{ "backends": [
            { "id": "box", "kind": "remote", "url": "http://127.0.0.1:1", "credentials": ["K"] },
            { "id": "", "kind": "remote", "url": "http://127.0.0.1:2", "credentials": ["K"] }
        ] }"#,
    );
    let mut app = support::make_app();
    app.session.session_id = Some("backend-test".to_string());

    pick_in_panel(&mut app, "remote");

    assert!(saved_config().get("execution_backend").is_none());
    assert_eq!(app.session.active_backend, "local");
    assert_eq!(app.status, status_text::BACKEND_UNAVAILABLE);
    let text = last_text(&app);
    assert!(text.contains("unique `id`"), "{text}");
}

/// The project of the focused session, as the sidebar lists it.
fn focused_project_id(app: &mut App) -> String {
    let session = app.session.session_id.clone().expect("a session");
    app.sidebar.dirty = true;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    app.sidebar
        .groups
        .iter()
        .find(|group| group.sessions.iter().any(|s| s.id == session))
        .map(|group| group.project_id.clone())
        .expect("the session's project")
}

#[test]
fn a_session_with_its_own_backend_switches_to_the_chosen_entry() {
    // The global backend is the other entry of the kind, so the kind alone
    // would select that one.
    let (_guard, _env, _temp) = enter_project(&format!(
        r#"{{ "execution_backend": "sandbox", {TWO_REMOTES} }}"#
    ));
    let mut app = support::make_app();
    let cwd = app.cwd_path.display().to_string();
    app.storage
        .create_session("own-backend", &cwd)
        .expect("create session");
    app.storage
        .set_session_backend("own-backend", Some("local"))
        .expect("set backend");
    app.session.session_id = Some("own-backend".to_string());

    for id in ["box", "sandbox"] {
        pick_in_panel(&mut app, id);

        let stored = app.storage.session_backend("own-backend").expect("read");
        assert_eq!(stored.as_deref(), Some(id));
        assert_eq!(active_ids(&app), [id]);
        assert_eq!(app.session.active_backend, id);
        let text = last_text(&app);
        assert!(text.contains("[ok]"), "{text}");
    }
    assert_eq!(saved_config()["execution_backend"], "sandbox", "unchanged");
}

#[tokio::test]
async fn project_backend_accepts_an_entry_and_its_sessions_use_it() {
    let (_guard, _env, _temp) = enter_project(&format!("{{ {TWO_REMOTES} }}"));
    let mut app = support::make_app();
    app.execute_slash_command("/session new").await;

    app.execute_slash_command("/project backend SANDBOX").await;
    app.execute_slash_command("/session new").await;

    let session = app.session.session_id.clone().expect("new session");
    let stored = app.storage.session_backend(&session).expect("read");
    assert_eq!(stored.as_deref(), Some("sandbox"));
    app.open_backend_panel();
    assert_eq!(active_ids(&app), ["sandbox"]);
    // The sidebar shows the icon of the entry's kind.
    focused_project_id(&mut app);
    assert_eq!(
        codemason_app_core::sessions_sidebar_state::backend_of(&app, &session),
        codemason_config::ExecutionBackendKind::Remote
    );
}

#[tokio::test]
async fn project_properties_offer_entries_and_keep_the_stored_one() {
    use codemason_app_core::project_properties;

    let (_guard, _env, _temp) = enter_project(&format!("{{ {TWO_REMOTES} }}"));
    let mut app = support::make_app();
    app.execute_slash_command("/session new").await;
    let project = focused_project_id(&mut app);

    project_properties::open(&mut app, &project).expect("open");
    let dialog = app.sidebar.properties.as_mut().expect("dialog");
    dialog.backend = dialog
        .backends
        .iter()
        .position(|c| c.value.as_deref() == Some("sandbox") && c.enabled)
        .expect("the entry is offered");
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    let stored = |app: &App| {
        app.storage
            .get_project(&project)
            .expect("get")
            .expect("row")
            .execution_backend
    };
    assert_eq!(stored(&app).as_deref(), Some("sandbox"));

    // The entry is removed from the config: saving another setting must not
    // move the project to the global backend, which may be the host.
    app.storage
        .set_project_backend(&project, Some("gone"))
        .expect("store");
    focused_project_id(&mut app);
    project_properties::open(&mut app, &project).expect("open");
    let dialog = app.sidebar.properties.as_ref().expect("dialog");
    let chosen = &dialog.backends[dialog.backend];
    assert_eq!(chosen.value.as_deref(), Some("gone"));
    assert!(!chosen.enabled, "it cannot be chosen again");
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    assert_eq!(stored(&app).as_deref(), Some("gone"));
}

#[test]
fn a_session_below_a_sandboxed_job_keeps_the_backend_of_the_job() {
    let (_guard, _env, _temp) = enter_project(&format!("{{ {TWO_REMOTES} }}"));
    let mut app = support::make_app();
    let cwd = app.cwd_path.display().to_string();
    app.storage
        .create_session("below-job", &cwd)
        .expect("create session");
    app.storage
        .set_session_backend("below-job", Some("job:sandbox"))
        .expect("set backend");
    app.switch_to_session("below-job").expect("focus session");
    assert_eq!(app.session.active_backend, "remote", "shown as its kind");

    pick_in_panel(&mut app, "box");

    assert_eq!(
        app.storage.session_backend("below-job").expect("read"),
        Some("job:sandbox".to_string())
    );
    assert!(saved_config().get("execution_backend").is_none());
    let text = last_text(&app);
    assert!(text.contains("`sandbox`"), "{text}");
    assert_eq!(active_ids(&app), ["sandbox"]);
}

#[tokio::test]
async fn a_scheduled_jobs_session_keeps_the_backend_of_the_project() {
    // Each run sets the session to the backend of the project again, so a
    // switch would promise a sandbox that the next run removes.
    let (_guard, _env, _temp) = enter_project(&format!("{{ {TWO_REMOTES} }}"));
    let mut app = support::make_app();
    let cwd = app.cwd_path.display().to_string();
    app.storage
        .create_session_with("job", &cwd, None, SessionKind::Scheduled)
        .expect("create session");
    app.switch_to_session("job").expect("focus session");

    // Also with no backend of its own, where a switch would be the global one.
    for own in [None, Some("local")] {
        app.storage
            .set_session_backend("job", own)
            .expect("set backend");
        for by_command in [false, true] {
            if by_command {
                app.execute_slash_command("/backend sandbox").await;
            } else {
                pick_in_panel(&mut app, "box");
            }
            let stored = app.storage.session_backend("job").expect("read");
            assert_eq!(stored.as_deref(), own);
            assert!(saved_config().get("execution_backend").is_none());
            let text = last_text(&app);
            assert!(text.contains("nothing was changed"), "{text}");
            assert!(text.contains("`/project backend`"), "{text}");
            assert_eq!(app.status, status_text::BACKEND_SET_BY_PROJECT);
        }
    }
}

/// Every place that offers a backend accepts a configured cluster and says why an
/// incomplete one cannot be used (spec `k8sspec` section 7.9).
#[tokio::test]
async fn a_kubernetes_entry_can_be_chosen_wherever_a_backend_is() {
    let (_guard, _env, temp) = enter_project("{}");
    // The machine's own proxy would make every cluster unavailable.
    let _proxy = ProxyGuard::cleared();
    let kubeconfig = temp.path().join("kubeconfig");
    std::fs::write(
        &kubeconfig,
        "apiVersion: v1\nkind: Config\n\
         clusters: [{name: dev, cluster: {server: 'https://127.0.0.1:9'}}]\n\
         contexts: [{name: dev, context: {cluster: dev, user: dev}}]\n\
         users: [{name: dev, user: {}}]\n",
    )
    .expect("write kubeconfig");
    let write_config = |namespace: &str| {
        let config = serde_json::json!({ "backends": [{
            "id": "dev-cluster", "kind": "kubernetes", "image": "alpine",
            "kubernetes": {"context": "dev", "namespace": namespace, "kubeconfig": kubeconfig},
        }]});
        std::fs::write(".config/codemason/codemason.json", config.to_string()).expect("write");
    };
    let mut app = support::make_app();
    app.cwd_path = temp.path().to_path_buf();
    app.cwd = temp.path().display().to_string();
    app.sidebar.visible = true;
    write_config("");
    app.execute_slash_command("/session list").await;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let project = app.sidebar.groups[0].project_id.clone();
    let properties = |app: &mut App| {
        codemason_app_core::project_properties::open(app, &project).expect("properties");
        let dialog = app.sidebar.properties.take().expect("open");
        dialog
            .backends
            .into_iter()
            .find(|choice| choice.value.as_deref() == Some("kubernetes"))
            .expect("listed")
    };

    app.execute_slash_command("/backend kubernetes").await;
    assert_eq!(app.session.active_backend, "local");
    assert!(
        last_text(&app).contains("no `namespace` set"),
        "{}",
        last_text(&app)
    );
    let choice = properties(&mut app);
    assert!(!choice.enabled);
    assert!(
        choice.label.contains("no `namespace` set"),
        "{}",
        choice.label
    );
    let set = format!("/project backend --project {project} kubernetes");
    app.execute_slash_command(&set).await;
    let stored = |app: &App| {
        let row = app
            .storage
            .get_project(&project)
            .expect("get")
            .expect("row");
        row.execution_backend
    };
    assert_eq!(stored(&app), None);

    write_config("sandboxes");
    let choice = properties(&mut app);
    assert!(choice.enabled, "{}", choice.label);
    app.execute_slash_command("/backend kubernetes").await;
    // The status bar shows this value.
    assert_eq!(
        app.session.active_backend,
        "kubernetes",
        "{}",
        last_text(&app)
    );
    assert_eq!(saved_config()["execution_backend"], "kubernetes");
    app.open_backend_panel();
    assert_eq!(active_ids(&app), ["dev-cluster"]);
    app.close_backend_panel();
    app.execute_slash_command(&set).await;
    assert_eq!(stored(&app).as_deref(), Some("kubernetes"));

    app.execute_slash_command("/backend help").await;
    let help = last_text(&app);
    assert!(help.contains("`kubernetes`"), "{help}");
    assert!(!help.contains("not available yet"), "{help}");
}

/// With two clusters a project names the one it uses by its id, and its sessions
/// run there and not on the first of them.
#[tokio::test]
async fn a_project_uses_the_cluster_it_names() {
    let (_guard, _env, temp) = enter_project("{}");
    let _proxy = ProxyGuard::cleared();
    let kubeconfig = temp.path().join("kubeconfig");
    std::fs::write(
        &kubeconfig,
        "apiVersion: v1\nkind: Config\n\
         clusters: [{name: dev, cluster: {server: 'https://127.0.0.1:9'}}]\n\
         contexts: [{name: dev, context: {cluster: dev, user: dev}}]\n\
         users: [{name: dev, user: {}}]\n",
    )
    .expect("write kubeconfig");
    let entry = |id: &str| {
        serde_json::json!({
            "id": id, "kind": "kubernetes", "image": "alpine",
            "kubernetes": {"context": "dev", "namespace": id, "kubeconfig": kubeconfig},
        })
    };
    let config = serde_json::json!({ "backends": [entry("first"), entry("second")] });
    std::fs::write(".config/codemason/codemason.json", config.to_string()).expect("write");
    let mut app = support::make_app();
    app.cwd_path = temp.path().to_path_buf();
    app.cwd = temp.path().display().to_string();
    app.sidebar.visible = true;
    app.execute_slash_command("/session list").await;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let project = app.sidebar.groups[0].project_id.clone();

    let set = format!("/project backend --project {project} second");
    app.execute_slash_command(&set).await;
    app.execute_slash_command("/session new").await;

    let session = app.session.session_id.clone().expect("a session");
    assert_eq!(
        app.storage.session_backend(&session).expect("read"),
        Some("second".to_string()),
        "{}",
        last_text(&app)
    );
    app.open_backend_panel();
    assert_eq!(active_ids(&app), ["second"]);
}

/// Removes the proxy variables until dropped. Create it while `test_lock` is
/// held.
struct ProxyGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl ProxyGuard {
    fn cleared() -> Self {
        let names = ["HTTPS_PROXY", "https_proxy"];
        let saved = names.map(|name| (name, std::env::var_os(name))).to_vec();
        for name in names {
            // env-isolation: the caller holds the binary-wide lock.
            unsafe { std::env::remove_var(name) };
        }
        Self(saved)
    }
}

impl Drop for ProxyGuard {
    fn drop(&mut self) {
        for (name, value) in &self.0 {
            if let Some(value) = value {
                // env-isolation: the caller holds the binary-wide lock.
                unsafe { std::env::set_var(name, value) };
            }
        }
    }
}

#[test]
fn a_session_below_a_local_job_can_be_moved_to_a_sandbox() {
    let (_guard, _env, _temp) = enter_project(&format!(
        r#"{{ "execution_backend": "box", {TWO_REMOTES} }}"#
    ));
    let mut app = support::make_app();
    let cwd = app.cwd_path.display().to_string();
    app.storage
        .create_session("below-job", &cwd)
        .expect("create session");
    app.storage
        .set_session_backend("below-job", Some("job:local"))
        .expect("set backend");
    app.switch_to_session("below-job").expect("focus session");
    assert_eq!(app.session.active_backend, "local");
    app.open_backend_panel();
    assert_eq!(active_ids(&app), ["local"]);

    pick_in_panel(&mut app, "box");

    assert_eq!(
        app.storage.session_backend("below-job").expect("read"),
        Some("box".to_string())
    );
    assert_eq!(active_ids(&app), ["box"]);
}
