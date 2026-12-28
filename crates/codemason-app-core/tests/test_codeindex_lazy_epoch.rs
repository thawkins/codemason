//! `/codeindex on|off` against lazy tool loading: the code-index bundle joins
//! the base set while the index is enabled and leaves it when disabled, for
//! every session in the project.
//!
//! The handler rebuilds the focused session's adopted set immediately and drops
//! the rest of the store, because the toggle is project-wide. On the
//! save-failure path the config file still holds the old value, so no epoch is
//! reset and the set keeps matching the config `start_epoch` reads.

#![allow(unsafe_code)]
// The isolation harness holds a process-global mutex across the async test body.
#![allow(clippy::await_holding_lock)]

use codemason_agent::tool::lazy_load::AdoptedStatus;
use codemason_app_core::status_text;
use codemason_config::LazyLoadMode;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

#[cfg(unix)]
use slash_support::last_message;
use slash_support::{app_with_session, enter_project};

/// Restores the process-wide lazy mode to `off` when dropped.
struct LazyModeReset;

impl Drop for LazyModeReset {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_codeindex_off_and_on_flip_the_focused_sessions_lazy_base_set() {
    let (_guard, _env, _temp) =
        enter_project(r#"{"defaultAgent":"general","code_index":{"enabled":true}}"#);
    let _mode = LazyModeReset;
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
    let mut app = app_with_session();
    let session_id = app.session.session_id.clone().expect("session id");

    app.execute_slash_command("/tools lazy on").await;
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the session has an adopted set");
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Sent),
        "with the code index enabled its tools are in the lazy base set"
    );
    assert!(set.names().contains(&"codeindex_search"));

    app.execute_slash_command("/codeindex off").await;
    assert_eq!(app.status, status_text::CODEINDEX_OFF);
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the toggle rebuilt the focused session's set");
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Deferred),
        "disabling the code index takes its tools out of the base set"
    );
    assert!(
        !set.names().contains(&"codeindex_search"),
        "the advertised definitions lose the codeindex tools: {:?}",
        set.names()
    );

    app.execute_slash_command("/codeindex on").await;
    assert_eq!(app.status, status_text::CODEINDEX_ON);
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("the toggle rebuilt the focused session's set");
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Sent),
        "enabling the code index puts its tools back in the base set"
    );
    assert!(
        set.names().contains(&"codeindex_search"),
        "the advertised definitions gain the codeindex tools: {:?}",
        set.names()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_codeindex_toggle_drops_other_sessions_sets_in_the_project() {
    let (_guard, _env, _temp) =
        enter_project(r#"{"defaultAgent":"general","code_index":{"enabled":true}}"#);
    let _mode = LazyModeReset;
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
    let mut app = app_with_session();
    let focused = app.session.session_id.clone().expect("session id");
    app.execute_slash_command("/tools lazy on").await;
    let other = app
        .session_processor
        .session_manager
        .create_session(app.cwd_path.clone())
        .expect("second session")
        .id;
    app.session_processor.reset_epoch(
        &other,
        codemason_agent::tool::lazy_load::EpochReason::SessionStart,
    );
    assert!(
        app.session_processor.adopted_sets().get(&other).is_some(),
        "precondition: the other session has a stale set"
    );

    app.execute_slash_command("/codeindex off").await;

    assert!(
        app.session_processor.adopted_sets().get(&other).is_none(),
        "the project-wide toggle drops every session's set; it rebuilds on its next request"
    );
    assert!(
        app.session_processor.adopted_sets().get(&focused).is_some(),
        "the focused session rebuilds at once"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_codeindex_unsaved_toggle_leaves_the_lazy_base_set_alone() {
    if !crate::permission_bits_enforced() {
        eprintln!("skipping: permission bits are not enforced for this user (root?)");
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;

    let (_guard, _env, temp) =
        enter_project(r#"{"defaultAgent":"general","code_index":{"enabled":true}}"#);
    let _mode = LazyModeReset;
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
    let mut app = app_with_session();
    let session_id = app.session.session_id.clone().expect("session id");
    app.execute_slash_command("/tools lazy on").await;
    let epoch = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("set")
        .epoch();

    let codemason_dir = temp.path().join(".codemason");
    let original = std::fs::metadata(&codemason_dir)
        .expect("stat .codemason")
        .permissions();
    std::fs::set_permissions(&codemason_dir, std::fs::Permissions::from_mode(0o500))
        .expect("chmod .codemason");
    app.execute_slash_command("/codeindex off").await;
    std::fs::set_permissions(&codemason_dir, original).expect("restore .codemason mode");

    assert_eq!(app.status, status_text::CODEINDEX_OFF_UNSAVED);
    assert!(last_message(&app).contains("saving config failed"));
    let set = app
        .session_processor
        .adopted_sets()
        .get(&session_id)
        .expect("set kept");
    assert_eq!(
        set.epoch(),
        epoch,
        "an unsaved toggle does not reset the epoch"
    );
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Sent),
        "the set still matches the config `start_epoch` reads"
    );
}
