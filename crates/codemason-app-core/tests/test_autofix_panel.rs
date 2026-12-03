//! The Auto-fix panel's view (`codemason_app_core::autofix_panel`): which
//! requests are listed, how they are ordered, and what the watcher section
//! reports. The pure builder is exercised with hand-made bindings, so no
//! database or network is involved; one test reads a real `App`'s stored view
//! to prove the panel is emptied and refilled through `App` alone.

use chrono::{Duration, TimeZone, Utc};
use codemason_agent::autofix::WatcherHeartbeat;
use codemason_agent::project::RemoteKind;
use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::{
    AutofixMode, AutofixWatcherView, NO_PROJECT_LABEL, autofix_view, is_watched, request_label,
};
use codemason_storage::{AutofixBinding, AutofixState, SessionRequest};

#[path = "support/mod.rs"]
mod support;

/// A binding numbered `number` on a GitHub or GitLab forge, open, Auto-fix
/// on and not paused.
fn binding(number: u64, forge: RemoteKind) -> AutofixBinding {
    let (name, host, sigil_branch) = match forge {
        RemoteKind::GitHub => ("github", "github.com", "gh"),
        RemoteKind::GitLab => ("gitlab", "gitlab.example.com", "gl"),
    };
    AutofixBinding {
        request: SessionRequest {
            session_id: format!("session-{number}"),
            forge: name.to_string(),
            host: host.to_string(),
            repo: "owner/repo".to_string(),
            number,
            title: format!("Fix {number}"),
            web_url: format!("https://{host}/owner/repo/pull/{number}"),
            head_branch: format!("fix/{sigil_branch}"),
            state: "open".to_string(),
        },
        state: AutofixState {
            enabled: true,
            paused: false,
            head_sha: Some("0123456789abcdef".to_string()),
            last_polled_at: Some("2026-05-05T10:00:00Z".to_string()),
            last_trigger: None,
            automerge: false,
        },
        archived: false,
        session_title: format!("Session {number}"),
        project_id: "project-codemason".to_string(),
        project_name: "codemason".to_string(),
    }
}

/// `binding` with Auto-fix paused after too many attempts.
fn paused(binding: AutofixBinding) -> AutofixBinding {
    AutofixBinding {
        state: AutofixState {
            paused: true,
            ..binding.state
        },
        ..binding
    }
}

/// `binding` with Auto-fix turned off.
fn off(binding: AutofixBinding) -> AutofixBinding {
    AutofixBinding {
        state: AutofixState {
            enabled: false,
            ..binding.state
        },
        ..binding
    }
}

/// A live heartbeat for the given tick.
fn heartbeat(now: chrono::DateTime<Utc>) -> WatcherHeartbeat {
    WatcherHeartbeat {
        pid: 4242,
        started_at: (now - Duration::minutes(10)).to_rfc3339(),
        last_tick_at: now.to_rfc3339(),
        poll_secs: 60,
        max_attempts: 3,
        watched: 2,
        triggered: 1,
        problems: Vec::new(),
    }
}

/// The `now` the tests build at.
fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 5, 5, 10, 1, 0)
        .single()
        .expect("a valid instant")
}

#[test]
fn test_autofix_panel_lists_only_engaged_requests() {
    // An `off` binding is not watched at all, so it is left out; a paused one
    // is still a request Auto-fix is engaged with and stays listed.
    let view = autofix_view(
        vec![
            binding(1, RemoteKind::GitHub),
            paused(binding(2, RemoteKind::GitLab)),
            off(binding(3, RemoteKind::GitHub)),
        ],
        None,
        now(),
        |_, _| 0,
    );
    assert_eq!(view.rows.len(), 2);
    assert_eq!(view.rows[0].label, "PR #1", "watching first");
    assert_eq!(view.rows[1].label, "MR !2", "paused second");
    assert_eq!(view.watched_count, 1);
    assert_eq!(view.paused_count, 1);
    assert_eq!(view.counts(), "1 watched, 1 paused");
}

#[test]
fn test_autofix_panel_row_reports_its_engagement() {
    let view = autofix_view(
        vec![paused(binding(9, RemoteKind::GitLab))],
        None,
        now(),
        |_, _| 0,
    );
    let row = &view.rows[0];
    assert_eq!(row.mode, AutofixMode::Paused);
    assert_eq!(row.mode.label(), "paused");
    assert!(!row.watched, "a paused request is not polled");
    assert!(!is_watched(&paused(binding(9, RemoteKind::GitLab))));
    assert_eq!(row.headline(), "MR !9 - Fix 9");
    assert_eq!(
        row.details(),
        "gitlab.example.com/owner/repo - fix/gl",
        "the repo, the branch and no wake-up yet"
    );
}

#[test]
fn test_autofix_panel_sections_the_rows_by_project() {
    // Two requests in one project and one in another: each project gets its
    // own section, the projects in name order and each section's rows keeping
    // their watching-first order.
    let mut second = binding(2, RemoteKind::GitHub);
    second.project_id = "project-zeta".to_string();
    second.project_name = "zeta".to_string();
    let mut third = binding(3, RemoteKind::GitHub);
    third.project_id = "project-zeta".to_string();
    third.project_name = "zeta".to_string();
    let view = autofix_view(
        vec![paused(third), binding(1, RemoteKind::GitHub), second],
        None,
        now(),
        |_, _| 0,
    );
    let sections = view.sections();
    assert_eq!(sections.len(), 2, "one section per project");
    assert_eq!(sections[0].project, "codemason");
    let first: Vec<&str> = sections[0]
        .rows
        .iter()
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(first, ["PR #1"]);
    assert_eq!(sections[1].project, "zeta");
    let second: Vec<&str> = sections[1]
        .rows
        .iter()
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(second, ["PR #2", "PR #3"], "watching first, then paused");
    // The plain text carries each heading above its own rows.
    let lines = view.text_lines();
    assert_eq!(lines[2], "codemason");
    assert_eq!(lines[5], "zeta");
    assert_eq!(lines[6], "PR #2 - Fix 2 [on open]");
}

#[test]
fn test_autofix_panel_lists_a_projectless_session_under_no_project() {
    // A session whose project record is gone still has a request: it is
    // listed under `No project` rather than dropped or given a blank heading.
    let orphan = AutofixBinding {
        project_id: String::new(),
        project_name: String::new(),
        ..binding(5, RemoteKind::GitHub)
    };
    let view = autofix_view(vec![orphan], None, now(), |_, _| 0);
    assert_eq!(view.rows[0].section(), NO_PROJECT_LABEL);
    let sections = view.sections();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].project, NO_PROJECT_LABEL);

    // A named project sorts before the rows that have none, so the section
    // without a name is always the last one.
    let named = AutofixBinding {
        project_id: "project-alpha".to_string(),
        project_name: "alpha".to_string(),
        ..binding(6, RemoteKind::GitHub)
    };
    let nameless = AutofixBinding {
        project_id: String::new(),
        project_name: String::new(),
        ..binding(7, RemoteKind::GitHub)
    };
    let view = autofix_view(vec![nameless, named], None, now(), |_, _| 0);
    let projects: Vec<&str> = view.sections().iter().map(|s| s.project).collect();
    assert_eq!(projects, ["alpha", NO_PROJECT_LABEL]);
}

#[test]
fn test_autofix_panel_keeps_same_named_projects_apart() {
    // Two projects can share a display name (`/work/app` and `/other/app`), so
    // the section is decided by the project id: one heading each, a count each.
    let here = AutofixBinding {
        project_id: "project-app-here".to_string(),
        project_name: "app".to_string(),
        ..binding(8, RemoteKind::GitHub)
    };
    let there = AutofixBinding {
        project_id: "project-app-there".to_string(),
        project_name: "app".to_string(),
        ..binding(9, RemoteKind::GitHub)
    };
    let view = autofix_view(vec![there, here], None, now(), |_, _| 0);
    let sections = view.sections();
    assert_eq!(sections.len(), 2, "two projects, not one merged section");
    assert_eq!(sections[0].project, "app");
    assert_eq!(sections[1].project, "app");
    assert_ne!(
        sections[0].key, sections[1].key,
        "the headings are told apart by id"
    );
    assert_eq!(sections[0].rows.len(), 1);
    assert_eq!(sections[1].rows.len(), 1);
}

#[test]
fn test_autofix_panel_keeps_a_project_named_no_project_apart() {
    // A real project may be called `No project`; the rows whose session has no
    // project still get their own last section, not merged into it.
    let real = AutofixBinding {
        project_id: "project-literally-called-no-project".to_string(),
        project_name: NO_PROJECT_LABEL.to_string(),
        ..binding(10, RemoteKind::GitHub)
    };
    let orphan = AutofixBinding {
        project_id: String::new(),
        project_name: String::new(),
        ..binding(11, RemoteKind::GitHub)
    };
    let view = autofix_view(vec![orphan, real], None, now(), |_, _| 0);
    let sections = view.sections();
    assert_eq!(sections.len(), 2, "the names collide, the keys do not");
    assert_eq!(sections[0].key, Some("project-literally-called-no-project"));
    assert_eq!(
        sections[1].key, None,
        "the orphaned rows have no project id"
    );
    assert_eq!(sections[0].rows[0].label, "PR #10");
    assert_eq!(sections[1].rows[0].label, "PR #11");
}

#[test]
fn test_autofix_panel_groups_by_key_whatever_the_row_order() {
    // `AutofixPanelView::rows` is public, so a caller can hand over rows the
    // builder did not order. A section is decided by the project id, not by
    // which rows happen to sit next to each other, so one project split into
    // two non-adjacent stretches is still one section - the same merge Copilot
    // reported would otherwise come back by the side door.
    let first = AutofixBinding {
        project_id: "project-a".to_string(),
        project_name: "app".to_string(),
        ..binding(20, RemoteKind::GitHub)
    };
    let other = AutofixBinding {
        project_id: "project-b".to_string(),
        project_name: "app".to_string(),
        ..binding(21, RemoteKind::GitHub)
    };
    let second = AutofixBinding {
        project_id: "project-a".to_string(),
        project_name: "app".to_string(),
        ..binding(22, RemoteKind::GitHub)
    };
    let mut view = autofix_view(vec![first, other, second], None, now(), |_, _| 0);
    // Built order is `20, 22, 21` (name, then id, then label); interleave the
    // two projects into `20, 21, 22` so no project's rows are contiguous.
    let mut rows = std::mem::take(&mut view.rows);
    let position = |rows: &[codemason_app_core::autofix_panel::AutofixRow], label: &str| {
        rows.iter()
            .position(|row| row.label == label)
            .expect("the row is listed")
    };
    let middle = rows.remove(position(&rows, "PR #21"));
    let last = rows.remove(position(&rows, "PR #22"));
    rows.insert(1, middle);
    rows.push(last);
    view.rows = rows;

    let sections = view.sections();
    assert_eq!(
        sections.len(),
        2,
        "one project, one section, whatever the order"
    );
    assert_eq!(sections[0].key, Some("project-a"));
    assert_eq!(
        sections[0].rows.len(),
        2,
        "both of project-a's rows together"
    );
    assert_eq!(sections[1].key, Some("project-b"));
    assert_eq!(sections[1].rows.len(), 1);
}

#[test]
fn test_autofix_panel_orders_watching_then_paused_then_archived() {
    let archived = AutofixBinding {
        archived: true,
        ..binding(4, RemoteKind::GitHub)
    };
    let view = autofix_view(
        vec![
            archived,
            paused(binding(3, RemoteKind::GitHub)),
            binding(2, RemoteKind::GitHub),
            binding(1, RemoteKind::GitLab),
        ],
        None,
        now(),
        |_, _| 0,
    );
    let labels: Vec<&str> = view.rows.iter().map(|row| row.label.as_str()).collect();
    // Watching first (by label), then the archived one Auto-fix is still
    // turned on for - it is not polled - and the paused one last.
    assert_eq!(labels, ["MR !1", "PR #2", "PR #4", "PR #3"]);
    let archived_row = &view.rows[2];
    assert!(archived_row.archived);
    assert!(!archived_row.watched, "an archived session is not polled");
    assert_eq!(archived_row.mode, AutofixMode::On, "Auto-fix is still on");
    assert_eq!(
        archived_row.details().split(" - ").nth(2),
        Some("session archived")
    );
    assert_eq!(view.watched_count, 2);
}

#[test]
fn test_autofix_panel_counts_only_the_wake_ups_that_fired() {
    let view = autofix_view(
        vec![binding(7, RemoteKind::GitHub)],
        None,
        now(),
        |_, kind| if kind == "ci" { 2 } else { 0 },
    );
    assert_eq!(
        view.rows[0].attempts,
        [("ci", 2), ("conflict", 0), ("review", 0)]
    );
    assert_eq!(view.rows[0].attempts_text(), "ci 2");
}

#[test]
fn test_autofix_panel_labels_a_gitlab_request_with_its_own_noun() {
    let gitlab = request_label(&binding(5, RemoteKind::GitLab));
    assert_eq!(gitlab, "MR !5");
    let github = request_label(&binding(12, RemoteKind::GitHub));
    assert_eq!(github, "PR #12");
    let mut unknown = binding(3, RemoteKind::GitHub);
    unknown.request.forge = "unknown".to_string();
    assert_eq!(request_label(&unknown), "request #3");
}

#[test]
fn test_autofix_panel_reports_a_never_started_watcher() {
    let view = autofix_view(Vec::new(), None, now(), |_, _| 0);
    assert_eq!(view.watcher.state(), "never_started");
    assert_eq!(view.watcher.summary(), "Watcher never started");
    assert_eq!(view.counts(), "Nothing watched");
}

#[test]
fn test_autofix_panel_reports_a_live_watcher() {
    let beat = heartbeat(now());
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0);
    assert!(view.watcher.running);
    assert_eq!(view.watcher.state(), "running");
    let summary = view.watcher.summary();
    assert!(summary.contains("every 60s"), "{summary}");
    assert!(summary.contains("pauses after 3"), "{summary}");
    assert!(summary.contains("2 watched, 1 triggered"), "{summary}");
}

#[test]
fn test_autofix_panel_reports_a_stopped_watcher() {
    // Older than two poll intervals: the process that wrote it is gone.
    let beat = heartbeat(now() - Duration::minutes(5));
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0);
    assert!(!view.watcher.running);
    assert_eq!(view.watcher.state(), "stopped");
}

#[test]
fn test_autofix_panel_lists_the_watcher_problems() {
    let mut beat = heartbeat(now());
    beat.problems = vec!["github.com: no credentials".to_string()];
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0);
    assert_eq!(view.watcher.problems.len(), 1);
    let lines = view.text_lines();
    assert_eq!(lines[0], view.watcher.summary());
    assert_eq!(lines[2], "problem: github.com: no credentials");
}

#[test]
fn test_autofix_panel_view_is_empty_until_the_panel_is_shown() {
    // The panel's stored view is what the frame draws, and app-core only
    // fills it while the panel is shown.
    let mut app = support::make_app();
    assert_eq!(app.autofix_panel.rows.len(), 0);
    assert!(!app.show_autofix_panel);
    app.refresh_autofix_panel();
    assert_eq!(app.autofix_panel.rows.len(), 0);

    app.set_autofix_panel_shown(true);
    assert!(app.show_autofix_panel);
    assert_eq!(app.autofix_panel.counts(), "Nothing watched");
    app.set_autofix_panel_shown(false);
    assert!(!app.show_autofix_panel);
}

#[tokio::test]
async fn test_autofix_panel_shares_the_left_column_one_tab_at_a_time() {
    // The Auto-fix, Context and side panels are tabs of one group that fronts
    // the first flagged one (Context, then Auto-fix). A side panel turned on
    // must clear the pinned tabs or it stays hidden behind them.
    let mut app = support::make_app();
    app.set_autofix_panel_shown(true);
    app.execute_slash_command("/log").await;
    assert!(app.show_log);
    assert!(
        !app.show_autofix_panel,
        "turning the Log on must not leave Auto-fix in front of it"
    );

    // A pinned tab sits over a side panel and leaves it on, to hand the
    // front back when closed.
    app.set_autofix_panel_shown(true);
    assert!(app.show_log);

    app.set_context_panel_shown(true);
    assert!(app.show_context_panel);
    assert!(
        !app.show_autofix_panel,
        "Context and Auto-fix share the column"
    );
}

#[tokio::test]
async fn test_autofix_panel_scroll_keys_move_the_front_tab_the_right_way() {
    use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
    // The Auto-fix tab sits over the Log, so it is the pane the keys scroll.
    // Its offset counts rows from the top: "up" lowers it.
    let mut app = support::make_app();
    app.show_log = true;
    app.set_autofix_panel_shown(true);
    app.autofix_scroll_offset = 6;
    app.handle_key_event(KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL))
        .await;
    assert_eq!(app.autofix_scroll_offset, 3, "Ctrl+PageUp scrolls up");
    assert_eq!(app.log_scroll_offset, 0, "the hidden Log is not scrolled");

    // An empty panel holds only its header lines, so the offset stays
    // bounded however often Ctrl+PageDown is pressed.
    for _ in 0..10 {
        app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL))
            .await;
    }
    let content = u16::try_from(app.autofix_panel.text_lines().len()).expect("small");
    assert!(
        app.autofix_scroll_offset <= content + 4,
        "bounded by the pane's content: {}",
        app.autofix_scroll_offset
    );
}

#[tokio::test]
async fn test_autofix_panel_scroll_reaches_the_last_card_of_a_long_list() {
    use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
    // Each request draws two dense rows under a section heading, so a bound
    // of one row per request stopped Ctrl+PageDown halfway down a long list.
    let mut app = support::make_app();
    app.set_autofix_panel_shown(true);
    app.autofix_panel = autofix_view(
        (1..=20).map(|n| binding(n, RemoteKind::GitHub)),
        Some(&heartbeat(now())),
        now(),
        |_, _| 0,
    );
    for _ in 0..40 {
        app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL))
            .await;
    }
    assert!(
        app.autofix_scroll_offset >= 40,
        "two rows per request must be reachable: {}",
        app.autofix_scroll_offset
    );
}

#[test]
fn test_autofix_watcher_view_defaults_to_never_started() {
    let view = AutofixWatcherView::default();
    assert_eq!(view.state(), "never_started");
    assert_eq!(view.summary(), "Watcher never started");
}

#[test]
fn test_autofix_panel_helpers_are_reachable_from_the_app_module() {
    // `App` stores the view, so the type must be nameable from the app crate
    // path the GUI uses.
    let mut app: App = support::make_app();
    app.autofix_panel = autofix_view(Vec::new(), None, now(), |_, _| 0);
    assert_eq!(app.autofix_panel.text_lines()[0], "Watcher never started");
}

#[test]
fn test_autofix_panel_and_status_tool_agree_on_what_watched_means() {
    // The panel and the `autofix_status` tool both report "watched". They used
    // to carry a copy of the predicate each, so a change to one left a request
    // listed in the panel and missing from the tool (or the reverse). Both now
    // ask `AutofixBinding::is_watched`, and this pins the four conditions that
    // definition is made of.
    let open_on = binding(3, RemoteKind::GitHub);
    assert!(is_watched(&open_on), "on, open and live is polled");
    assert!(open_on.is_watched(), "the shared definition agrees");

    assert!(
        !is_watched(&paused(open_on.clone())),
        "a paused request is not polled"
    );

    let mut off = open_on.clone();
    off.state.enabled = false;
    assert!(!is_watched(&off), "Auto-fix off is not polled");

    let mut merged = open_on.clone();
    merged.request.state = "merged".to_string();
    assert!(
        !is_watched(&merged),
        "a merged request is not polled: nothing is left to watch"
    );

    let mut archived = open_on.clone();
    archived.archived = true;
    assert!(!is_watched(&archived), "an archived session is not polled");
}
