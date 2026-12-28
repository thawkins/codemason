//! Tests for the slash-command status auto-expiry mechanism.
//!
//! After a slash command completes, the status indicator shows the command's
//! status (e.g. "help", "tools: teams on") for a short grace period and then
//! auto-transitions to "ready" so the user can see the system is ready for the
//! next interaction. These tests verify the arming, polling, and guard logic.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::status_text;

/// A test [`App`] built on the shared crate-wide fixture.
fn make_app() -> App {
    support::make_app()
}

/// A slash command that sets a specific status should keep it immediately after
/// execution (the grace period hasn't elapsed yet).
#[tokio::test]
async fn test_slash_status_preserved_immediately_after_command() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    app.execute_slash_command("/help").await;

    // Right after the command, the status is the command-specific value.
    assert_eq!(app.status, status_text::HELP);
    // The expiry timer should be armed.
    assert!(app.status_set_at.is_some());
}

/// After the grace period elapses (and the status hasn't changed), the status
/// should transition to "ready".
#[tokio::test]
async fn test_slash_status_expires_to_ready() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    app.execute_slash_command("/help").await;
    assert_eq!(app.status, status_text::HELP);

    // Simulate the grace period having elapsed by backdating the armed instant.
    app.status_set_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("now - 5s is representable"),
    );

    app.poll_status_expiry();

    assert_eq!(app.status, status_text::READY);
    assert!(app.status_set_at.is_none());
}

/// If something else changes the status during the grace period, the timer
/// should NOT overwrite the new status.
#[tokio::test]
async fn test_slash_status_expiry_skips_if_status_changed() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    app.execute_slash_command("/help").await;
    assert_eq!(app.status, status_text::HELP);

    // Simulate the agent starting to process and setting a "busy" status.
    app.status = "busy - wait for the current turn to finish".to_string();
    // Backdate the timer so the grace period has elapsed.
    app.status_set_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("now - 5s is representable"),
    );

    app.poll_status_expiry();

    // The timer is cleared but the busy status is preserved.
    assert_eq!(app.status, status_text::BUSY);
    assert!(app.status_set_at.is_none());
}

/// A slash command that leaves the status line alone (a panel toggle) must
/// also leave its expiry state alone.
///
/// Arming a timer here would snapshot a status the command does not own and
/// `poll_status_expiry` would then replace an untimed hint with "ready". An
/// immediate status comparison cannot see that delayed overwrite, so this test
/// starts from a non-ready status with no timer and checks both the status and
/// the timer state.
#[tokio::test]
async fn test_panel_toggle_slash_command_does_not_arm_the_status_timer() {
    const HINT: &str = "Press Ctrl+C first, then Ctrl+D to quit";

    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());
    app.status = HINT.to_string();
    assert!(
        app.status_set_at.is_none(),
        "the hint starts untimed, which is the case under test"
    );

    app.execute_slash_command("/task").await;

    assert_eq!(app.status, HINT, "the panel toggle leaves the status alone");
    assert!(
        app.status_set_at.is_none(),
        "a command that leaves the status alone must not start an expiry timer"
    );
    // Nothing is pending, so a poll cannot overwrite the hint later either.
    app.poll_status_expiry();
    assert_eq!(app.status, HINT);
}

/// Every panel-only slash command spelling leaves an untimed status untimed,
/// so no panel toggle can quietly expire a hint that was meant to stay.
#[tokio::test]
async fn test_every_panel_only_slash_command_preserves_the_status_timer() {
    const HINT: &str = "Press Ctrl+C first, then Ctrl+D to quit";

    for command in ["/task", "/log", "/memory show"] {
        let mut app = make_app();
        app.session.session_id = Some("s1".to_string());
        app.status = HINT.to_string();

        app.execute_slash_command(command).await;

        assert_eq!(app.status, HINT, "{command} changed the status line");
        assert!(
            app.status_set_at.is_none(),
            "{command} armed an expiry timer for a status it did not set"
        );
    }
}

/// A slash command that does set a status still arms the timer as before, so
/// the fix above does not stop the ordinary "ready" transition.
#[tokio::test]
async fn test_status_set_by_a_slash_command_still_arms_the_timer() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());
    app.status = "ready".to_string();
    assert!(app.status_set_at.is_none());

    app.execute_slash_command("/help").await;

    assert_eq!(app.status, status_text::HELP);
    assert!(
        app.status_set_at.is_some(),
        "a command that set the status must still arm its expiry"
    );
}

/// The expiry timer should not be armed for async-in-progress () statuses.
#[test]
fn test_slash_status_expiry_not_armed_for_async() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    // Simulate a slash command that sets an async status.
    app.status = "[wait] opt/co_star: optimizing…".to_string();
    app.arm_status_expiry();

    assert!(app.status_set_at.is_none());
    assert_eq!(app.status, "[wait] opt/co_star: optimizing…");
}

/// The expiry timer should not be armed for error () statuses.
#[test]
fn test_slash_status_expiry_not_armed_for_error() {
    let mut app = make_app();

    app.status = "[warn] Please provide a task ID prefix: /cancel <id>".to_string();
    app.arm_status_expiry();

    assert!(app.status_set_at.is_none());
}

/// The expiry timer should not be armed when the status is already "ready".
#[test]
fn test_slash_status_expiry_not_armed_for_ready() {
    let mut app = make_app();

    app.status = "ready".to_string();
    app.arm_status_expiry();

    assert!(app.status_set_at.is_none());
}

/// Before the grace period elapses, polling should keep the timer armed and
/// the status unchanged.
#[tokio::test]
async fn test_slash_status_expiry_keeps_timer_before_grace_period() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    app.execute_slash_command("/help").await;
    assert_eq!(app.status, status_text::HELP);

    // Poll immediately - the grace period hasn't elapsed.
    app.poll_status_expiry();

    assert_eq!(app.status, status_text::HELP);
    assert!(app.status_set_at.is_some());
}

/// A slash command that errors ( status) should not arm the expiry timer.
#[tokio::test]
async fn test_slash_error_status_not_armed() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    // /cancel with no argument produces an error status.
    app.execute_slash_command("/cancel").await;

    assert!(app.status.starts_with("[warn]"));
    assert!(
        app.status_set_at.is_none(),
        "error statuses should not arm the expiry timer"
    );
}

/// `/research create` runs its analysis in a background tokio task. Its status
/// must use the `` async-in-progress prefix so [`App::arm_status_expiry`]
/// (called at the end of [`App::execute_slash_command`]) does NOT auto-clear it
/// to "ready" while the final analysis is still running.
///
/// This test reproduces the regression where the status flipped to "ready"
/// before the background research completed.
#[test]
fn test_research_create_status_is_async_in_progress() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    // Simulate an async-in-progress status, as `/bench run` and `/new` set
    // while their background work runs (a `/research` run writes none: its
    // card reports it).
    app.status = "[wait] research: my-topic…".to_string();
    // execute_slash_command calls arm_status_expiry after the inner handler
    // returns; replicate that here.
    app.arm_status_expiry();

    // The expiry timer must NOT be armed for an async-in-progress status.
    assert!(
        app.status_set_at.is_none(),
        "research create status should be async-in-progress (⏳) and not armed for auto-expiry"
    );
    assert_eq!(app.status, "[wait] research: my-topic…");

    // Even after the grace period elapses, the status must remain unchanged.
    app.status_set_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("now - 5s is representable"),
    );
    app.poll_status_expiry();
    assert_eq!(
        app.status, "[wait] research: my-topic…",
        "async-in-progress research status must not auto-expire to ready"
    );
}

/// The live per-phase status updated by the research progress event handler
/// also uses the `` prefix, so it stays visible (and is not auto-cleared)
/// while the background research is still running.
#[test]
fn test_research_progress_status_is_async_in_progress() {
    let mut app = make_app();

    // Simulate the per-phase running status set by the AgentNotice progress
    // handler while the research session is mid-run.
    app.status = "[wait] research: my-topic — web (▶) — running".to_string();
    app.arm_status_expiry();
    assert!(
        app.status_set_at.is_none(),
        "running research phase status should not arm the auto-expiry timer"
    );

    // Once the final progress event arrives, the handler sets a terminal
    // (non-) completion status and arms expiry - that one SHOULD expire.
    app.status = "research: my-topic complete — 7 sources".to_string();
    app.arm_status_expiry();
    assert!(
        app.status_set_at.is_some(),
        "terminal research completion status should arm the auto-expiry timer"
    );
    app.status_set_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("now - 5s is representable"),
    );
    app.poll_status_expiry();
    assert_eq!(app.status, status_text::READY);
}

/// `/help` followed by a `/research create` must still let the "help" line
/// expire, and must not leave it on screen for good.
///
/// A research run leaves the status line alone - its card reports it - while the
/// command wrapper takes the status snapshot out before dispatch. Handing the
/// empty snapshot back left [`App::poll_status_expiry`] unable to recognise the
/// line it still owned: it dropped the timer without clearing the status, and
/// because the run no longer rewrites that line either, "help" stayed on screen
/// indefinitely.
#[tokio::test]
async fn test_research_launch_leaves_a_previous_status_to_expire() {
    let mut app = make_app();
    app.session.session_id = Some("s1".to_string());

    app.execute_slash_command("/help").await;
    assert_eq!(app.status, status_text::HELP);

    app.execute_slash_command("/research create statusrun a topic about rust")
        .await;

    // The run reports on its own card, so the line it found is still on screen...
    assert_eq!(app.status, status_text::HELP, "a run writes no status line");
    // ...and it must still be the line whose expiry the timer owns.
    assert_eq!(
        app.status_snapshot, "help",
        "the wrapper hands back the snapshot it took"
    );
    assert!(app.status_set_at.is_some(), "the timer is still armed");

    // Backdate the timer so the grace period has elapsed.
    app.status_set_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("now - 5s is representable"),
    );
    app.poll_status_expiry();

    assert_eq!(
        app.status,
        status_text::READY,
        "the stale help line is cleared"
    );
}
