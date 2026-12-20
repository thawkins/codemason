//! A status-bar toggle reports exactly what its typed `/command` reports
//! (deep-refactor audit 2026-12-05, AC-06). The six `UiCommand` toggles kept
//! their own copies of the slash arms and drifted: `telemetry: on` against
//! `telemetry: enabled`, and the YOLO notice lost its last line.
//!
//! Each case persists its choice, so the test runs in an empty scratch
//! project with a scratch `XDG_CONFIG_HOME`, holding the crate-wide
//! `global_env_lock` for its whole length.

#![allow(unsafe_code)]
// The guard is held across `.await`; nextest runs each test in its own
// process and the future is polled on one thread (see test_telemetry_slash).
#![allow(clippy::await_holding_lock)]

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::UiCommand;

fn last_message_text(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(|m| {
            m.parts
                .iter()
                .filter_map(|p| match p {
                    codemason_agent::message::MessagePart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Restores the process-global cwd and config env vars on drop.
struct EnvRestore {
    keys: Vec<(&'static str, Option<String>)>,
    cwd: std::path::PathBuf,
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (key, value) in &self.keys {
            match value {
                Some(v) => unsafe { std::env::set_var(key, v) },
                None => unsafe { std::env::remove_var(key) },
            }
        }
        std::env::set_current_dir(&self.cwd).ok();
    }
}

/// Enter an empty scratch project under `target/temp` with no global config.
fn enter_isolated_project(tag: &str) -> (std::sync::MutexGuard<'static, ()>, EnvRestore) {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_ui_command_toggle_parity")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let project = scratch.join("project");
    std::fs::create_dir_all(&project).expect("create scratch project");

    let guard = crate::global_env_lock();
    let keys = [
        "XDG_CONFIG_HOME",
        "CODEMASON_CONFIG",
        "CODEMASON_CONFIG_CONTENT",
    ]
    .into_iter()
    .map(|k| (k, std::env::var(k).ok()))
    .collect();
    let restore = EnvRestore {
        keys,
        cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    };
    std::env::set_current_dir(&project).expect("enter scratch project");
    unsafe {
        std::env::remove_var("CODEMASON_CONFIG");
        std::env::remove_var("CODEMASON_CONFIG_CONTENT");
        std::env::set_var("XDG_CONFIG_HOME", scratch.join("xdg"));
    }
    (guard, restore)
}

/// A fresh app with an open session, so its reports reach the transcript.
fn app_with_session() -> App {
    let mut app = support::make_app();
    let id = app
        .session_processor
        .session_manager
        .create_session(app.cwd_path.clone())
        .expect("session")
        .id;
    app.session.session_id = Some(id);
    app
}

/// Run `typed` and then `click` on fresh apps and compare what each reports.
async fn assert_parity(typed: &str, click: UiCommand) {
    let mut by_slash = app_with_session();
    by_slash.execute_slash_command(typed).await;
    let mut by_click = app_with_session();
    by_click.run_ui_command(click).await;
    assert!(
        !last_message_text(&by_slash).is_empty(),
        "`{typed}` reports in the transcript"
    );

    assert_eq!(
        last_message_text(&by_click),
        last_message_text(&by_slash),
        "{click:?} reports what `{typed}` reports"
    );
    assert_eq!(by_click.status, by_slash.status, "{click:?} status");
}

#[tokio::test]
async fn test_ui_command_toggle_parity_matches_the_typed_commands() {
    let (_guard, _restore) = enter_isolated_project("all");
    let cases: [(&str, fn(bool) -> UiCommand); 5] = [
        ("gcf", UiCommand::Gcf),
        ("alog", UiCommand::ActivityLog),
        ("autopilot", UiCommand::Autopilot),
        ("editlog", UiCommand::EditLog),
        ("yolo", UiCommand::Yolo),
    ];
    for (command, variant) in cases {
        for on in [true, false] {
            let sub = if on { "on" } else { "off" };
            Box::pin(assert_parity(&format!("/{command} {sub}"), variant(on))).await;
        }
    }
}

#[tokio::test]
async fn test_ui_command_lazy_tools_parity_matches_the_typed_commands() {
    let (_guard, _restore) = enter_isolated_project("lazy-parity");
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    Box::pin(assert_parity("/tools lazy on", UiCommand::LazyTools(true))).await;
    Box::pin(assert_parity(
        "/tools lazy off",
        UiCommand::LazyTools(false),
    ))
    .await;
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
}

#[tokio::test]
async fn test_ui_command_lazy_tools_toggle_persists_the_mode_between_runs() {
    let (_guard, _restore) = enter_isolated_project("lazy-persist");
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    let mut app = app_with_session();

    app.run_ui_command(UiCommand::LazyTools(true)).await;
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::On,
        "the chip turns lazy tool loading on at once"
    );
    // A new process reads the written config back and the startup fan-out
    // installs the persisted mode, so the last choice survives a restart.
    let reloaded = codemason_config::Config::load().expect("reload the persisted config");
    assert_eq!(
        reloaded.tools.lazy_load.mode,
        codemason_config::LazyLoadMode::On,
        "tools.lazy_load.mode was persisted as on"
    );
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    codemason_config::sync_runtime_flags(&reloaded);
    assert_eq!(
        codemason_config::tools_lazy_load::mode(),
        codemason_config::LazyLoadMode::On,
        "startup sync installs the persisted mode"
    );

    app.run_ui_command(UiCommand::LazyTools(false)).await;
    let reloaded = codemason_config::Config::load().expect("reload the persisted config");
    assert_eq!(
        reloaded.tools.lazy_load.mode,
        codemason_config::LazyLoadMode::Off,
        "turning it off persists off"
    );
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
}
