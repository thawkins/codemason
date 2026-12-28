//! The Auto-fix panel's view (`codemason_app_core::autofix_panel`): which
//! requests are listed, how they are ordered, and what the watcher section
//! reports. The pure builder is exercised with hand-made bindings, so no
//! database or network is involved; one test reads a real `App`'s stored view
//! to prove the panel is emptied and refilled through `App` alone.

use chrono::{Duration, TimeZone, Utc};
use codemason_agent::autofix::{TriggerKind, WatcherHeartbeat, request_label};
use codemason_agent::project::RemoteKind;
use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::{
    AutofixMode, AutofixPanelView, AutofixWatcherView, MORE_WAKEUPS, NO_PROJECT_LABEL, NO_WAKEUPS,
    READ_ERROR_TEXT, WAKEUP_LIMIT, WAKEUPS_LABEL, autofix_view,
};
use codemason_app_core::status_text;
use codemason_storage::{AutofixBinding, AutofixState, AutofixWakeup, SessionRequest};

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
            forge_status: None,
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

/// `binding` rebound to `session`, keeping its number and its Auto-fix state,
/// so one session can hold several requests.
fn on(binding: AutofixBinding, session: &str) -> AutofixBinding {
    AutofixBinding {
        request: SessionRequest {
            session_id: session.to_string(),
            ..binding.request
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

/// No wake-up recorded, the reader [`autofix_view`] asks for: a test that is
/// not about the wake-up list passes this.
fn no_wakeups(_: &AutofixBinding) -> Vec<AutofixWakeup> {
    Vec::new()
}

#[test]
fn test_autofix_panel_row_is_paused_agrees_with_the_binding_it_was_built_from() {
    // A row carries no binding, so its `is_paused` re-states the storage
    // predicate over the fields it does carry. The two field sets can only drift
    // silently, so the parity is pinned here: every combination a merged or
    // closed request, an archived session and a pause can make.
    let states = ["open", "merged", "closed"];
    for state in states {
        for archived in [false, true] {
            for paused in [false, true] {
                let mut subject = binding(1, RemoteKind::GitHub);
                subject.request.state = state.to_string();
                subject.archived = archived;
                subject.state.paused = paused;
                let expected = subject.is_paused();
                let view = autofix_view(vec![subject.clone()], None, now(), |_, _| 0, no_wakeups);
                let row = view.rows.first().expect("an engaged request is listed");
                assert_eq!(
                    row.is_paused(),
                    expected,
                    "state {state}, archived {archived}, paused {paused}: the row and the binding \
                     disagree about whether the user is being waited on"
                );
            }
        }
    }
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
        no_wakeups,
    );
    assert_eq!(view.rows.len(), 2);
    assert_eq!(view.rows[0].label, "PR #1", "watching first");
    assert_eq!(view.rows[1].label, "MR !2", "paused second");
    assert_eq!(view.watched_count, 1);
    assert_eq!(view.paused_count, 1);
    assert_eq!(view.counts(), "1 watched, 1 paused");
}

#[test]
fn test_autofix_panel_session_summary_counts_the_focused_session() {
    // The status bar has one line for the session in front of the user: its
    // own bindings, not the whole panel's.
    let view = autofix_view(
        vec![
            on(binding(1, RemoteKind::GitHub), "session-a"),
            on(binding(2, RemoteKind::GitHub), "session-a"),
            on(paused(binding(3, RemoteKind::GitLab)), "session-a"),
            on(binding(4, RemoteKind::GitHub), "session-b"),
        ],
        None,
        now(),
        |_, _| 0,
        |_| Vec::new(),
    );
    assert_eq!(
        view.session_summary("session-a").as_deref(),
        Some("Auto-fix: 2 watched, 1 paused")
    );
    assert_eq!(
        view.session_summary("session-b").as_deref(),
        Some("Auto-fix: 1 watched"),
        "each session is summarized on its own"
    );
    assert_eq!(
        view.session_summary("session-c"),
        None,
        "a session with nothing bound says nothing"
    );
}

#[test]
fn test_autofix_panel_session_summary_says_paused_when_nothing_is_watched() {
    // A paused binding is work waiting on the user, which is the one fact the
    // line exists to carry; a count of paused ones would bury it.
    let view = autofix_view(
        vec![
            on(paused(binding(3, RemoteKind::GitLab)), "session-a"),
            on(paused(binding(5, RemoteKind::GitLab)), "session-a"),
        ],
        None,
        now(),
        |_, _| 0,
        |_| Vec::new(),
    );
    assert_eq!(
        view.session_summary("session-a").as_deref(),
        Some("Auto-fix: paused")
    );
}

#[test]
fn test_autofix_panel_row_reports_its_engagement() {
    let view = autofix_view(
        vec![paused(binding(9, RemoteKind::GitLab))],
        None,
        now(),
        |_, _| 0,
        no_wakeups,
    );
    let row = &view.rows[0];
    assert_eq!(row.mode, AutofixMode::Paused);
    assert_eq!(row.mode.word(), "paused");
    assert!(!row.watched, "a paused request is not polled");
    assert!(!paused(binding(9, RemoteKind::GitLab)).is_watched());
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
        no_wakeups,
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
    // The plain text carries each heading above its own rows. None of these was
    // ever woken, so none has a wake-up section, here or in the pane.
    let lines = view.text_lines(now());
    assert_eq!(lines[2], "codemason");
    assert!(
        !lines
            .iter()
            .any(|line| line == WAKEUPS_LABEL || line == NO_WAKEUPS)
    );
    assert_eq!(lines[5], "zeta");
    assert_eq!(lines[6], "PR #2 - Fix 2 [on open]");
}

#[test]
fn test_autofix_panel_forgets_a_row_the_app_removed_itself() {
    // Remove takes the card out of the pane with the dialog that answered it,
    // and the counts follow: the pane is not left saying it watches one more
    // request than it lists.
    let mut view = autofix_view(
        vec![
            binding(1, RemoteKind::GitHub),
            paused(binding(2, RemoteKind::GitHub)),
        ],
        None,
        now(),
        |_, _| 0,
        |_| Vec::new(),
    );
    assert_eq!(view.counts(), "1 watched, 1 paused");

    view.forget_session("session-2");

    assert_eq!(view.rows.len(), 1, "the removed row is gone");
    assert_eq!(view.rows[0].label, "PR #1", "and the other row stays");
    assert_eq!(view.watched_count, 1);
    assert_eq!(view.paused_count, 0, "the paused count is the rows' own");
    assert_eq!(view.counts(), "1 watched");

    view.forget_session("session-2");
    assert_eq!(
        view.rows.len(),
        1,
        "forgetting a row twice is not a failure"
    );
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
    let view = autofix_view(vec![orphan], None, now(), |_, _| 0, no_wakeups);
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
    let view = autofix_view(vec![nameless, named], None, now(), |_, _| 0, no_wakeups);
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
    let view = autofix_view(vec![there, here], None, now(), |_, _| 0, no_wakeups);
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
    let view = autofix_view(vec![orphan, real], None, now(), |_, _| 0, no_wakeups);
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
    let mut view = autofix_view(
        vec![first, other, second],
        None,
        now(),
        |_, _| 0,
        no_wakeups,
    );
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
        no_wakeups,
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
        no_wakeups,
    );
    assert_eq!(
        view.rows[0].attempts,
        [
            (TriggerKind::Ci, 2),
            (TriggerKind::Conflict, 0),
            (TriggerKind::Review, 0)
        ]
    );
    assert_eq!(view.rows[0].attempts_text(), "ci 2");
}

/// The label a row shows for `binding`: the shared label applied to its forge
/// and number, as `autofix_view` does.
fn label(binding: &AutofixBinding) -> String {
    request_label(
        RemoteKind::parse(&binding.request.forge),
        binding.request.number,
    )
}

/// A wake-up recorded at `fired_at`, stored the way the watcher stores it:
/// the summary starts with the request label.
fn wakeup(label: &str, kind: &str, fired_at: &str, reason: &str) -> AutofixWakeup {
    AutofixWakeup {
        head_sha: "0123456789abcdef".to_string(),
        kind: kind.to_string(),
        fired_at: fired_at.to_string(),
        reason: format!("{label} {reason}"),
    }
}

#[test]
fn test_autofix_panel_lists_each_wakeup_with_its_reason() {
    // The card lists its request's wake-ups, newest first, each with why it
    // fired. The stored summary's request label is cut from its front: the
    // card's status line already names the request.
    let view = autofix_view(
        vec![binding(1, RemoteKind::GitHub)],
        None,
        now(),
        |_, _| 0,
        |_| {
            vec![
                wakeup(
                    "PR #1",
                    "review",
                    "2026-05-05T10:00:00Z",
                    "auto-fix: new review comments (attempt 2/3)",
                ),
                wakeup(
                    "PR #1",
                    "ci",
                    "2026-05-05T09:30:00Z",
                    "auto-fix: CI failed (attempt 1/3)",
                ),
            ]
        },
    );
    assert_eq!(
        view.rows[0].wakeup_lines(now()),
        [
            "1m - auto-fix: new review comments (attempt 2/3)",
            "31m - auto-fix: CI failed (attempt 1/3)",
        ]
    );
    // `text_lines` carries them under the row, which is what bounds the pane's
    // scroll offset.
    let lines = view.text_lines(now());
    assert!(
        lines.iter().any(|line| line.contains("CI failed")),
        "the plain text holds the wake-ups: {lines:?}"
    );
}

#[test]
fn test_autofix_panel_caps_the_wakeups_it_lists_and_says_so() {
    // A long history cannot grow a card without bound, and the card says that
    // earlier wake-ups are not listed rather than ending silently at the cap.
    let view = autofix_view(
        vec![binding(1, RemoteKind::GitHub)],
        None,
        now(),
        |_, _| 0,
        |_| {
            (0..=WAKEUP_LIMIT)
                .map(|n| {
                    wakeup(
                        "PR #1",
                        "ci",
                        "2026-05-05T10:00:00Z",
                        &format!("auto-fix: CI failed (attempt {n})"),
                    )
                })
                .collect()
        },
    );
    let lines = view.rows[0].wakeup_lines(now());
    assert_eq!(lines.len(), WAKEUP_LIMIT + 1, "the cap plus the last line");
    assert_eq!(lines.last(), Some(&MORE_WAKEUPS.to_string()));
    assert!(view.rows[0].more_wakeups);
}

#[test]
fn test_autofix_panel_names_a_wakeup_recorded_without_a_reason() {
    // A row written before the reason was stored carries none: the kind says
    // what it was about, rather than leaving a bare age on the line.
    let view = autofix_view(
        vec![binding(1, RemoteKind::GitHub)],
        None,
        now(),
        |_, _| 0,
        |_| {
            vec![AutofixWakeup {
                head_sha: "0123456789abcdef".to_string(),
                kind: "conflict".to_string(),
                fired_at: "2026-05-05T10:00:00Z".to_string(),
                reason: String::new(),
            }]
        },
    );
    assert_eq!(view.rows[0].wakeup_lines(now()), ["1m - merge conflict"]);
}

#[test]
fn test_autofix_panel_labels_a_gitlab_request_with_its_own_noun() {
    let gitlab = label(&binding(5, RemoteKind::GitLab));
    assert_eq!(gitlab, "MR !5");
    let github = label(&binding(12, RemoteKind::GitHub));
    assert_eq!(github, "PR #12");
    let mut unknown = binding(3, RemoteKind::GitHub);
    unknown.request.forge = "unknown".to_string();
    assert_eq!(label(&unknown), "request #3");
}

#[test]
fn test_autofix_panel_reports_a_never_started_watcher() {
    let view = autofix_view(Vec::new(), None, now(), |_, _| 0, no_wakeups);
    assert_eq!(view.watcher.state(), "never_started");
    assert_eq!(view.watcher.summary(), "Watcher never started");
    assert_eq!(view.counts(), "Nothing watched");
}

#[test]
fn test_autofix_panel_reports_a_live_watcher() {
    let beat = heartbeat(now());
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0, no_wakeups);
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
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0, no_wakeups);
    assert!(!view.watcher.running);
    assert_eq!(view.watcher.state(), "stopped");
}

#[test]
fn test_autofix_panel_lists_the_watcher_problems() {
    let mut beat = heartbeat(now());
    beat.problems = vec!["github.com: no credentials".to_string()];
    let view = autofix_view(Vec::new(), Some(&beat), now(), |_, _| 0, no_wakeups);
    assert_eq!(view.watcher.problems.len(), 1);
    let lines = view.text_lines(now());
    assert_eq!(lines[0], view.watcher.summary());
    assert_eq!(lines[2], "problem: github.com: no credentials");
}

#[tokio::test]
async fn test_autofix_panel_view_refreshes_whether_or_not_the_panel_is_shown() {
    // The status bar reads the same view for the focused session, so app-core
    // fills it with the panel hidden too: Auto-fix switched on and nothing
    // pending has no wake-up to report, and that is the case the bar exists
    // for.
    let mut app = support::make_app();
    app.execute_slash_command("/session list").await;
    let id = app.session.session_id.clone().expect("session");
    let request = SessionRequest {
        session_id: id.clone(),
        forge: "gitlab".to_string(),
        host: "gitlab.example.com".to_string(),
        repo: "group/project".to_string(),
        number: 5,
        title: "Fix the thing".to_string(),
        web_url: "https://gitlab.example.com/group/project/-/merge_requests/5".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    };
    app.storage.set_session_request(&request).expect("bind");
    app.storage.set_session_autofix(&id, true).expect("on");

    assert!(!app.show_autofix_panel);
    support::read_autofix_panel(&mut app);
    assert_eq!(
        app.autofix_panel.rows.len(),
        1,
        "read with the panel hidden"
    );
    assert_eq!(app.autofix_panel.counts(), "1 watched");
    assert_eq!(
        app.autofix_status_line().as_deref(),
        Some("Auto-fix: 1 watched"),
        "the bar speaks for the binding with nothing pending"
    );

    app.set_autofix_panel_shown(true);
    assert!(app.show_autofix_panel);
    app.set_autofix_panel_shown(false);
    assert!(!app.show_autofix_panel);
}

#[test]
fn test_autofix_panel_states_a_read_it_could_not_make() {
    // E-09: a bindings read that failed was a `debug!` line and nothing else, so
    // the pane went on drawing the read before it - or, once those rows had
    // gone, "Nothing watched" - both of which are claims it cannot check.
    let watcher = AutofixWatcherView::read(Some(&heartbeat(now())), now());
    let view = AutofixPanelView::unreadable(watcher.clone(), "database is locked".to_string());
    assert!(
        view.rows.is_empty(),
        "no row outlives the read that produced it"
    );
    assert_eq!(view.watched_count, 0);
    assert_eq!(view.paused_count, 0);
    assert_eq!(
        view.session_summary("session-1"),
        None,
        "the status bar claims nothing for a session it could not read"
    );
    assert_eq!(
        view.watcher, watcher,
        "the watcher's heartbeat is a different read, and it stands"
    );
    let lines = view.text_lines(now());
    assert_eq!(lines[0], watcher.summary());
    assert_eq!(
        lines[1],
        format!("{READ_ERROR_TEXT}: database is locked"),
        "the view says what could not be read and why"
    );
    assert!(
        !lines.iter().any(|line| line == "Nothing watched"),
        "an unreadable pane never reports an empty one: {lines:?}"
    );
}

#[tokio::test]
async fn test_autofix_status_summary_is_dropped_when_the_binding_stops_being_true() {
    // E-09: a summary describes the moment a wake-up fired (`CI failed: 3
    // attempts`). It was cleared in exactly three places - bind, unbind and
    // Auto-fix on/off - so a request merged by someone else, or a session
    // archived, left the bar reporting it until the binding was replaced.
    let mut app = support::make_app();
    app.execute_slash_command("/session list").await;
    let focused = app.session.session_id.clone().expect("session");
    let directory = app.session.directory.display().to_string();
    let second = "session-summary-merge".to_string();
    app.storage
        .create_session(&second, &directory)
        .expect("second session");
    for session in [&focused, &second] {
        app.storage
            .set_session_request(&SessionRequest {
                session_id: session.clone(),
                forge: "github".to_string(),
                host: "github.com".to_string(),
                repo: "owner/repo".to_string(),
                number: 7,
                title: "Fix the thing".to_string(),
                web_url: "https://github.com/owner/repo/pull/7".to_string(),
                head_branch: "fix".to_string(),
                state: "open".to_string(),
            })
            .expect("bind");
        app.storage.set_session_autofix(session, true).expect("on");
        app.autofix_status
            .insert(session.clone(), "CI failed: 3 attempts".to_string());
    }
    support::read_autofix_panel(&mut app);
    assert_eq!(
        app.autofix_status_line().as_deref(),
        Some("CI failed: 3 attempts"),
        "the summary stands while the request is open"
    );

    // The session is archived and the other request is merged, neither of which
    // anyone here pressed a key for.
    app.storage.archive_session(&focused).expect("archive");
    app.storage
        .set_session_request(&SessionRequest {
            session_id: second.clone(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "owner/repo".to_string(),
            number: 7,
            title: "Fix the thing".to_string(),
            web_url: "https://github.com/owner/repo/pull/7".to_string(),
            head_branch: "fix".to_string(),
            state: "merged".to_string(),
        })
        .expect("merge");
    support::read_autofix_panel(&mut app);

    assert!(
        app.autofix_status.is_empty(),
        "every spent summary is dropped: {:?}",
        app.autofix_status
    );
    assert_ne!(
        app.autofix_status_line().as_deref(),
        Some("CI failed: 3 attempts"),
        "the bar no longer reports a wake-up that has been resolved"
    );
}

#[test]
fn test_autofix_status_line_prefers_the_wakeup_over_the_count() {
    // A wake-up summary names what happened; the count only says Auto-fix is
    // on. With both available the bar keeps the specific one, and drops it
    // when it would only repeat the bar's own status text.
    let mut app = support::make_app();
    app.session.session_id = Some("session-a".to_string());
    app.autofix_panel = autofix_view(
        vec![on(binding(1, RemoteKind::GitHub), "session-a")],
        None,
        now(),
        |_, _| 0,
        |_| Vec::new(),
    );
    assert_eq!(
        app.autofix_status_line().as_deref(),
        Some("Auto-fix: 1 watched")
    );

    app.autofix_status
        .insert("session-a".to_string(), "CI failed: 3 attempts".to_string());
    assert_eq!(
        app.autofix_status_line().as_deref(),
        Some("CI failed: 3 attempts")
    );

    app.status = "CI failed: 3 attempts".to_string();
    assert_eq!(
        app.autofix_status_line().as_deref(),
        Some("Auto-fix: 1 watched"),
        "never the same words twice in one bar"
    );

    app.session.session_id = None;
    assert_eq!(app.autofix_status_line(), None, "no session, no line");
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
    let content = u16::try_from(app.autofix_panel.text_lines(now()).len()).expect("small");
    assert!(
        app.autofix_scroll_offset <= content + 4,
        "bounded by the pane's content: {}",
        app.autofix_scroll_offset
    );
}

#[tokio::test]
async fn test_autofix_panel_scroll_reaches_the_last_card_of_a_long_list() {
    use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
    // The pane draws, for each request woken once, the card's two dense rows
    // (title and supporting line) plus the wake-up section's caption and the
    // wake-up's own line, under one section heading. Counting the request's
    // two rows alone stopped Ctrl+PageDown well short of the last card, so the
    // bound must measure the rows the pane really draws.
    const REQUESTS: usize = 20;
    const DRAWN_ROWS: usize = 1 + REQUESTS * 4;
    let mut app = support::make_app();
    app.set_autofix_panel_shown(true);
    // The view below is the one the keys act on: wait out the read the show
    // started, so it cannot land on top of it.
    support::wait_for_autofix_panel_read(&mut app);
    app.autofix_panel = autofix_view(
        (1..=REQUESTS as u64).map(|n| binding(n, RemoteKind::GitHub)),
        Some(&heartbeat(now())),
        now(),
        |_, _| 0,
        |_| vec![wakeup("PR #1", "ci", "2026-05-05T10:00:00Z", "CI failed")],
    );
    for _ in 0..40 {
        app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL))
            .await;
    }
    assert!(
        app.autofix_scroll_offset >= u16::try_from(DRAWN_ROWS).expect("small"),
        "the last card's rows must be reachable ({DRAWN_ROWS} drawn): {}",
        app.autofix_scroll_offset
    );
}

#[tokio::test]
async fn test_autofix_panel_scroll_stops_at_the_pane_measured_bottom() {
    use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
    // E-10: the bound was an estimate of the pane's height in rows, so a list
    // that fits in fewer rows than the estimate let Ctrl+PageDown walk past the
    // end for several presses while nothing moved. The GUI measures the pane
    // every frame it draws it, and that measurement is the bound.
    let mut app = support::make_app();
    app.set_autofix_panel_shown(true);
    support::wait_for_autofix_panel_read(&mut app);
    app.autofix_panel = autofix_view(
        (1..=20).map(|n| binding(n, RemoteKind::GitHub)),
        Some(&heartbeat(now())),
        now(),
        |_, _| 0,
        |_| Vec::new(),
    );
    app.autofix_scroll_max = Some(7);
    for _ in 0..20 {
        app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL))
            .await;
    }
    assert_eq!(
        app.autofix_scroll_offset, 7,
        "the key stops where the pane stops, on the press that reaches it"
    );
    // The row estimate is no longer what bounds it: that would be two rows per
    // request or more, well past a pane this tall.
    let estimate = app.autofix_panel.text_lines(now()).len() + 4;
    assert!(
        usize::from(app.autofix_scroll_offset) < estimate,
        "the estimate no longer bounds the offset: {estimate}"
    );
}

#[test]
fn test_autofix_watcher_view_defaults_to_never_started() {
    // `App` stores the view, so the type must be nameable from the app crate
    // path the GUI uses; the default view and the app's own field are pinned
    // here once rather than in a second, re-export-only test.
    let view = AutofixWatcherView::default();
    assert_eq!(view.state(), "never_started");
    assert_eq!(view.summary(), "Watcher never started");

    let mut app: App = support::make_app();
    app.autofix_panel = autofix_view(Vec::new(), None, now(), |_, _| 0, no_wakeups);
    assert_eq!(
        app.autofix_panel.text_lines(now())[0],
        "Watcher never started"
    );
}

// ---------------------------------------------------------------------------
// The panel's Remove row action
// ---------------------------------------------------------------------------

/// An `App` watching request `number` for session `session`, from a scratch
/// checkout named after it, with the panel in front.
fn app_watching(session: &str, directory: &str, number: u64) -> App {
    let mut app = support::make_app();
    app.storage
        .create_session(session, &checkout(directory))
        .expect("session");
    let mut request = binding(number, RemoteKind::GitHub).request;
    request.session_id = session.to_string();
    app.storage.set_session_request(&request).expect("bind");
    app.storage
        .set_session_autofix(session, true)
        .expect("autofix on");
    app.set_autofix_panel_shown(true);
    support::read_autofix_panel(&mut app);
    app
}

/// A scratch checkout named `name`, so the session is a project root of its
/// own rather than a directory of this repository's work tree.
fn checkout(name: &str) -> String {
    support::scratch_checkout("codemason-app-core-autofix-panel", name)
        .display()
        .to_string()
}

#[tokio::test]
async fn test_autofix_panel_remove_arms_a_confirmation_naming_the_request() {
    // Remove is destructive, so it asks first: the menu only arms the dialog,
    // and the dialog names the request it would stop watching.
    let mut app = app_watching("s-remove", "remove", 4);
    assert_eq!(app.autofix_panel.rows.len(), 1);

    app.open_autofix_remove("s-remove");

    assert!(app.row_action_confirm_open(), "Remove asks first");
    assert!(
        !app.row_action_confirm_is_yes(),
        "the default answer is No, so a stray Enter removes nothing"
    );
    let pending = app.row_action_confirm.as_ref().expect("armed");
    assert_eq!(
        pending.action.title().trim(),
        "Remove PR #4 from Auto-fix?",
        "the question names the request, not just the verb"
    );
    assert_eq!(pending.action.confirm_label(), "Remove");
    assert!(
        pending.action.body().contains("left open"),
        "the body says the request itself survives: {}",
        pending.action.body()
    );
}

#[tokio::test]
async fn test_autofix_panel_remove_no_keeps_the_request_watched() {
    let mut app = app_watching("s-keep", "keep", 5);
    app.open_autofix_remove("s-keep");

    app.row_action_confirm_cancel();

    assert!(!app.row_action_confirm_open());
    assert!(
        app.storage
            .session_request("s-keep")
            .expect("read")
            .is_some(),
        "No leaves the binding in place"
    );
    assert_eq!(app.autofix_panel.rows.len(), 1, "and the row stays listed");
}

#[tokio::test]
async fn test_autofix_panel_remove_yes_clears_the_binding_and_the_row() {
    let mut app = app_watching("s-gone", "gone", 6);
    app.open_autofix_remove("s-gone");
    assert!(app.row_action_confirm_open(), "the dialog is armed");

    app.row_action_confirm_accept();

    assert!(!app.row_action_confirm_open(), "the dialog is answered");
    assert!(
        app.storage
            .session_request("s-gone")
            .expect("read")
            .is_none(),
        "the request is no longer watched"
    );
    assert!(
        !app.autofix_status.contains_key("s-gone"),
        "the status bar stops describing a request nothing watches"
    );
    assert!(
        app.autofix_panel.rows.is_empty(),
        "the card leaves the pane at once rather than at the next refresh"
    );
    assert_eq!(
        app.status,
        status_text::autofix_removed("PR #6"),
        "the status line says what was removed: {}",
        app.status
    );
    assert!(app.sidebar.dirty, "the sidebar's watch list is re-read");
}

#[tokio::test]
async fn test_autofix_panel_remove_on_an_unbound_session_arms_nothing() {
    // The pane draws the bindings it read a moment ago, so the session can be
    // unbound before the menu is answered. It then arms nothing and says so,
    // rather than asking about a request that is already gone.
    let mut app = app_watching("s-late", "late", 7);
    app.storage.clear_session_request("s-late").expect("unbind");

    app.open_autofix_remove("s-late");

    assert!(!app.row_action_confirm_open(), "nothing to confirm");
    assert_eq!(
        app.status,
        status_text::AUTOFIX_NOT_BOUND,
        "the refusal says why: {}",
        app.status
    );
}

#[tokio::test]
async fn test_autofix_panel_remove_leaves_a_replacement_binding_alone() {
    // A background bind can replace the session's request while the dialog is
    // open: `gh pr create` in a Bash call binds the new request and forgets the
    // old one. The dialog named PR #8, so answering it must not unbind PR #9,
    // which the reader never saw.
    let mut app = app_watching("s-swap", "swap", 8);
    app.open_autofix_remove("s-swap");
    let armed = app.row_action_confirm.as_ref().expect("armed");
    assert!(
        armed.action.title().contains("PR #8"),
        "the dialog named the request that was on the card: {}",
        armed.action.title()
    );

    // The binding is replaced behind the dialog's back.
    let mut replacement = binding(9, RemoteKind::GitHub).request;
    replacement.session_id = "s-swap".to_string();
    app.storage
        .set_session_request(&replacement)
        .expect("replace the binding");

    app.row_action_confirm_accept();

    let live = app
        .storage
        .session_request("s-swap")
        .expect("read")
        .expect("the replacement is still bound");
    assert_eq!(live.number, 9, "the replacement is untouched");
    assert_eq!(
        app.status,
        status_text::AUTOFIX_BINDING_CHANGED,
        "the answer says the confirmation was stale: {}",
        app.status
    );
    assert!(
        app.autofix_panel
            .rows
            .iter()
            .any(|row| row.session_id == "s-swap"),
        "and the session is still listed in the pane"
    );
}

#[tokio::test]
async fn test_autofix_panel_remove_unbinds_the_request_it_named() {
    // The identity check must not stop the ordinary case: a binding that did
    // not move is removed, and its label is reported.
    let mut app = app_watching("s-same", "same", 10);
    app.open_autofix_remove("s-same");

    app.row_action_confirm_accept();

    assert!(
        app.storage
            .session_request("s-same")
            .expect("read")
            .is_none(),
        "the request the dialog named is unbound"
    );
    assert_eq!(
        app.status,
        status_text::autofix_removed("PR #10"),
        "the status line says what was removed: {}",
        app.status
    );
}

#[test]
fn test_autofix_panel_and_status_tool_agree_on_what_watched_means() {
    // The panel and the `autofix_status` tool both report "watched". They used
    // to carry a copy of the predicate each, so a change to one left a request
    // listed in the panel and missing from the tool (or the reverse). Both now
    // ask `AutofixBinding::is_watched`, and this pins the four conditions that
    // definition is made of.
    let open_on = binding(3, RemoteKind::GitHub);
    assert!(open_on.is_watched(), "the shared definition agrees");

    assert!(
        !paused(open_on.clone()).is_watched(),
        "a paused request is not polled"
    );

    let mut off = open_on.clone();
    off.state.enabled = false;
    assert!(!off.is_watched(), "Auto-fix off is not polled");

    let mut merged = open_on.clone();
    merged.request.state = "merged".to_string();
    assert!(
        !merged.is_watched(),
        "a merged request is not polled: nothing is left to watch"
    );

    let mut archived = open_on.clone();
    archived.archived = true;
    assert!(!archived.is_watched(), "an archived session is not polled");
}

#[test]
fn test_autofix_panel_row_shows_the_forge_status_of_an_open_request() {
    // The card's status line: the merge state, the checks and the open review
    // threads the watcher's last poll read.
    let with_status = |mut b: AutofixBinding, json: &str| {
        b.state.forge_status = Some(json.to_string());
        b
    };
    let clean = r#"{"merge_state":"CLEAN","mergeable":true,
        "checks":{"passed":13,"running":0,"failed":0},"unresolved_threads":0}"#;
    let blocked = r#"{"merge_state":"BLOCKED","mergeable":true,
        "checks":{"passed":11,"running":2,"failed":0},"unresolved_threads":0}"#;
    let mut merged = with_status(binding(3, RemoteKind::GitHub), clean);
    merged.request.state = "merged".to_string();
    let view = autofix_view(
        vec![
            with_status(binding(1, RemoteKind::GitHub), clean),
            with_status(binding(2, RemoteKind::GitHub), blocked),
            merged,
            binding(4, RemoteKind::GitHub),
        ],
        None,
        now(),
        |_, _| 0,
        no_wakeups,
    );
    let facts = |label: &str| {
        view.rows
            .iter()
            .find(|row| row.label == label)
            .expect("listed")
            .status_facts()
    };
    assert_eq!(
        facts("PR #1"),
        [
            "CLEAN, mergeable",
            "checks 13/13 pass",
            "0 unresolved threads"
        ]
    );
    assert_eq!(
        facts("PR #2"),
        [
            "BLOCKED, mergeable",
            "checks 11 pass, 2 running",
            "0 unresolved threads"
        ]
    );
    assert!(
        facts("PR #3").is_empty(),
        "a merged request's last poll no longer describes anything waiting"
    );
    assert!(facts("PR #4").is_empty(), "not polled yet");
    assert!(
        view.text_lines(now())
            .contains(&"CLEAN, mergeable - checks 13/13 pass - 0 unresolved threads".to_string()),
        "the plain-text view carries the same line the card draws"
    );
}
