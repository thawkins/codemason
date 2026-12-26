//! The dialog of `Delete project`: the list of what is deleted, that it scrolls
//! while the question and its answers stay, and what a click answers.

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;

use codemason_app_core::app::{App, JobToDelete, ProjectContents, RowAction, SessionToDelete};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::{
    CANCEL, DELETED_CAPTION, DELETED_LABEL, SCROLL_HINT, row_action_question_for_test,
};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The smallest window the app allows.
const SMALLEST: egui::Vec2 = egui::vec2(640.0, 420.0);

const QUESTION: &str = "Delete project?";

fn session(name: &str, below: usize) -> SessionToDelete {
    SessionToDelete {
        id: format!("id of {name}"),
        name: name.to_string(),
        below: (0..below).map(|n| format!("{name}-{n}")).collect(),
        workspace_days: None,
    }
}

fn job(id: &str, schedule: &str, is_paused: bool) -> JobToDelete {
    JobToDelete {
        id: id.to_string(),
        schedule: schedule.to_string(),
        is_paused,
        created_at: Default::default(),
    }
}

/// The question about a project with `contents`; the second one if
/// `asks_sessions`.
fn question(contents: ProjectContents, asks_sessions: bool) -> RowAction {
    RowAction::DeleteProject {
        project_id: "p".to_string(),
        name: "parcels".to_string(),
        contents: Arc::new(contents),
        asks_sessions,
        round: u64::from(asks_sessions),
    }
}

/// A window of `size` that asks about a project with `contents`.
fn asking(
    size: egui::Vec2,
    contents: ProjectContents,
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    window(size, |app| app.open_row_action(question(contents, false)))
}

/// A window of `size` over an app that `ask` has changed.
fn window(
    size: egui::Vec2,
    ask: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app: App = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        ask(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(4);
    (runtime, harness)
}

/// The names of the items in the dialog's list, in order.
fn items(harness: &Harness<'static, Shell>, list: &str) -> Vec<String> {
    let list = harness.get_by_role_and_label(Role::List, list);
    list.query_all_by_role(Role::ListItem)
        .map(|item| item.accesskit_node().label().unwrap_or_default())
        .collect()
}

#[test]
fn every_group_lists_its_entries_by_name() {
    let contents = ProjectContents {
        active: vec![session("Fix the tides", 2), session("**bold** `x`", 0)],
        archived: vec![session("Old plan", 1)],
        config_runs: vec![session("untitled 1234abcd", 0)],
        other: vec![session("helper", 0)],
        jobs: vec![
            job("nightly", "every 1d", false),
            job("weekly", "every 7d", true),
        ],
        kept: ["the run history in /cron log"].into(),
        left_days: [].into(),
    };
    let (_runtime, harness) = asking(egui::vec2(1000.0, 800.0), contents);

    for (group, entries) in [
        (
            "Active sessions (2)",
            &["Fix the tides  2 sub-sessions", "**bold** `x`"][..],
        ),
        ("Archived sessions (1)", &["Old plan  1 sub-session"]),
        ("Sessions of config jobs (1)", &["untitled 1234abcd"]),
        ("Other sessions (1)", &["helper"]),
        (
            "Scheduled runs (2)",
            &["nightly  every 1d", "weekly  paused, every 7d"],
        ),
    ] {
        assert_eq!(items(&harness, group), entries, "{group}");
    }
    assert_eq!(items(&harness, DELETED_LABEL).len(), 7);
    harness.get_by_label(DELETED_CAPTION);
    harness.get_by_label("Kept: the project's folder and the run history in /cron log");
    assert!(harness.query_by_label_contains("Kubernetes").is_none());
    assert!(harness.query_by_label_contains(SCROLL_HINT).is_none());
}

#[test]
fn a_group_without_entries_is_left_out() {
    let contents = ProjectContents {
        jobs: vec![job("nightly", "every 1d", false)],
        ..ProjectContents::default()
    };
    let (_runtime, harness) = asking(egui::vec2(1000.0, 800.0), contents);

    assert_eq!(items(&harness, DELETED_LABEL), ["nightly  every 1d"]);
    let list = harness.get_by_role_and_label(Role::List, DELETED_LABEL);
    assert_eq!(list.query_all_by_role(Role::List).count(), 1);

    let (_runtime, harness) = asking(egui::vec2(1000.0, 800.0), ProjectContents::default());
    assert!(harness.query_by_label(DELETED_LABEL).is_none());
    assert!(harness.query_by_label(DELETED_CAPTION).is_none());
    harness.get_by_role_and_label(Role::Dialog, QUESTION);
}

#[test]
fn a_long_list_scrolls_between_the_question_and_its_answers() {
    let long = "a name that is much too long for the width of this dialog ".repeat(4);
    let mut active: Vec<_> = (0..60).map(|n| session(&format!("work {n}"), 0)).collect();
    active.push(session(long.trim(), 3));
    let contents = ProjectContents {
        active,
        jobs: vec![job("nightly", "every 1d", false)],
        ..ProjectContents::default()
    };
    let (_runtime, mut harness) = asking(SMALLEST, contents);
    assert_eq!(items(&harness, DELETED_LABEL).len(), 62, "all are listed");

    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, SMALLEST);
    let fixed = |harness: &Harness<'static, Shell>| {
        let dialog = harness.get_by_role_and_label(Role::Dialog, QUESTION);
        assert!(window.contains_rect(dialog.rect()), "{:?}", dialog.rect());
        let text = dialog.get_by_label_contains("parcels is removed").rect();
        let [delete, cancel] = ["Delete", CANCEL].map(|label| {
            let button = dialog.get_by_role_and_label(Role::Button, label);
            button.rect()
        });
        for rect in [text, delete, cancel] {
            assert!(dialog.rect().contains_rect(rect), "{rect:?}");
        }
        (text, delete, cancel)
    };
    let before = fixed(&harness);
    let row = |harness: &Harness<'static, Shell>, label: &str| {
        harness.get_by_role_and_label(Role::ListItem, label).rect()
    };
    let room = before.0.bottom()..before.1.top();
    assert!(room.contains(&row(&harness, "work 0").center().y));
    assert!(!room.contains(&row(&harness, "nightly  every 1d").center().y));

    let last = harness.get_by_role_and_label(Role::ListItem, "nightly  every 1d");
    last.scroll_to_me();
    harness.run_steps(30);

    assert!(room.contains(&row(&harness, "nightly  every 1d").center().y));
    assert!(!room.contains(&row(&harness, "work 0").center().y));
    assert_eq!(fixed(&harness), before, "only the list moves");
}

/// Both questions say it, in the smallest window too.
#[test]
fn files_that_are_deleted_on_kubernetes_are_in_sight() {
    let mut contents = ProjectContents {
        active: (0..30).map(|n| session(&format!("work {n}"), 0)).collect(),
        left_days: [7].into(),
        ..ProjectContents::default()
    };
    for it in &mut contents.active[..2] {
        it.workspace_days = Some(7);
    }
    let window_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, SMALLEST);
    for asks_sessions in [false, true] {
        let asked = question(contents.clone(), asks_sessions);
        let (_runtime, mut harness) = window(SMALLEST, |app| app.open_row_action(asked));
        for text in [
            "Workspace files of 2 sessions on Kubernetes are deleted too, after 7 days",
            "Any files left on Kubernetes are deleted too, after 7 days",
            CANCEL,
        ] {
            let rect = harness.get_by_label(text).rect();
            assert!(window_rect.contains_rect(rect), "{text}: {rect:?}");
        }
        // The list needs the room: the line that may not apply takes one row.
        let [left, kept] = ["Any files left on Kubernetes", "Kept:"]
            .map(|text| harness.get_by_label_contains(text).rect().height());
        assert!(left < 1.5 * kept, "{left} for one row of {kept}");
        for _ in 0..20 {
            harness.key_press(egui::Key::PageDown);
            harness.run_steps(30);
        }
        let rect = harness.get_by_label("Kept: the project's folder").rect();
        assert!(window_rect.contains_rect(rect), "Kept: {rect:?}");
    }
}

/// A project with every line and group the dialog can show, and `active`
/// sessions.
fn everything(active: usize) -> ProjectContents {
    let mut contents = ProjectContents {
        active: (0..active)
            .map(|n| session(&format!("work {n}"), 0))
            .collect(),
        archived: vec![session("Old plan", 1)],
        config_runs: vec![session("untitled 1234abcd", 0)],
        other: vec![session("helper", 0)],
        jobs: vec![job("nightly", "every 1d", false)],
        kept: [
            "the run history in /automation runs",
            "the run history in /cron log",
            "the worktrees of its sessions",
        ]
        .into(),
        left_days: [7].into(),
    };
    contents.active[0].workspace_days = Some(7);
    contents
}

/// The part of the dialog that scrolls, as far as it can be seen: from its
/// caption to the space above the buttons.
fn in_sight(harness: &Harness<'static, Shell>) -> egui::Rect {
    let caption = harness.get_by_label(DELETED_CAPTION).rect();
    let cancel = harness.get_by_role_and_label(Role::Button, CANCEL).rect();
    let gap = harness.ctx.global_style().spacing.item_spacing.y;
    let bottom = cancel.top() - codemason_gui::metrics::space::LG - gap;
    let width = harness.ctx.content_rect().x_range();
    egui::Rect::from_x_y_ranges(width, caption.bottom()..=bottom)
}

/// What is deleted can be read at once, however many lines there are, and the
/// rest is reached with the keys.
#[test]
fn rows_are_in_sight_in_the_smallest_window() {
    for asks_sessions in [false, true] {
        let asked = question(everything(3), asks_sessions);
        let (_runtime, mut harness) = window(SMALLEST, |app| app.open_row_action(asked));
        let rect = |harness: &Harness<'static, Shell>, text: &str| {
            harness.get_by_label_contains(text).rect()
        };
        let row = |harness: &Harness<'static, Shell>, label: &str| {
            harness.get_by_role_and_label(Role::ListItem, label).rect()
        };
        let seen = in_sight(&harness);
        let shown = [
            rect(&harness, "Workspace files of 1 session on Kubernetes"),
            rect(&harness, "Any files left on Kubernetes"),
            // The heading of its group is the row above it.
            row(&harness, "work 0"),
        ];
        for (n, rect) in shown.iter().enumerate() {
            assert!(seen.contains_rect(*rect), "{n}: {rect:?} in {seen:?}");
        }
        assert!(shown.is_sorted_by(|a, b| a.bottom() <= b.top()));
        let [.., left, first] = shown;
        assert!(first.top() - left.bottom() >= first.height(), "the heading");
        harness.get_by_label_contains(SCROLL_HINT);
        let buttons = |harness: &Harness<'static, Shell>| {
            ["Delete", CANCEL].map(|label| {
                let button = harness.get_by_role_and_label(Role::Button, label);
                button.rect()
            })
        };
        let fixed = buttons(&harness);
        let window_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, SMALLEST);
        assert!(fixed.iter().all(|it| window_rect.contains_rect(*it)));
        assert!(!seen.contains_rect(rect(&harness, "Kept:")));

        for _ in 0..10 {
            harness.key_press(egui::Key::PageDown);
            harness.run_steps(30);
        }

        let kept = rect(&harness, "Kept:");
        assert!(seen.contains_rect(kept), "{kept:?} in {seen:?}");
        assert!(row(&harness, "nightly  every 1d").bottom() <= kept.top());
        assert_eq!(buttons(&harness), fixed);
        assert_eq!(in_sight(&harness), seen);
    }
}

#[test]
fn a_large_window_shows_everything_without_scrolling() {
    let (_runtime, harness) = asking(egui::vec2(1200.0, 900.0), everything(3));

    let seen = in_sight(&harness);
    let list = harness.get_by_role_and_label(Role::List, DELETED_LABEL);
    let rows = list.query_all_by_role(Role::ListItem).map(|it| it.rect());
    let lines = ["Workspace files of", "Any files left", "Kept:"]
        .map(|text| harness.get_by_label_contains(text).rect());
    let all: Vec<_> = rows.chain(lines).collect();
    assert_eq!(all.len(), 10);
    for rect in &all {
        assert!(seen.contains_rect(*rect), "{rect:?} in {seen:?}");
    }
    let [workspaces, left, kept] = lines;
    assert!(workspaces.bottom() <= left.top());
    for row in &all[..7] {
        assert!(left.bottom() <= row.top() && row.bottom() <= kept.top());
    }
    assert!(harness.query_by_label_contains(SCROLL_HINT).is_none());
}

/// The second question lists the same, and names the scheduled runs.
#[test]
fn the_list_is_below_the_second_question_too() {
    let contents = ProjectContents {
        active: vec![session("Fix the tides", 0)],
        jobs: vec![job("nightly", "every 1d", false)],
        ..ProjectContents::default()
    };
    let asked = question(contents, true);
    let size = egui::vec2(1000.0, 800.0);
    let (_runtime, harness) = window(size, |app| app.open_row_action(asked));

    let title = "Delete its 1 active session too?";
    let dialog = harness.get_by_role_and_label(Role::Dialog, title);
    let text = "parcels, all its sessions and its 1 scheduled run are deleted; cannot be undone. \
                Its folder is kept";
    let [text, caption] = [text, DELETED_CAPTION].map(|it| dialog.get_by_label(it).rect());
    let list = dialog.get_by_role_and_label(Role::List, DELETED_LABEL);
    assert!(text.bottom() <= caption.top() && caption.bottom() <= list.rect().top());
    assert_eq!(
        items(&harness, DELETED_LABEL),
        ["Fix the tides", "nightly  every 1d"]
    );
}

#[test]
fn page_keys_scroll_a_long_list() {
    let contents = ProjectContents {
        active: (0..60).map(|n| session(&format!("work {n}"), 0)).collect(),
        ..ProjectContents::default()
    };
    let (_runtime, mut harness) = asking(SMALLEST, contents);
    harness.get_by_label_contains(SCROLL_HINT);
    let top = |harness: &Harness<'static, Shell>| {
        let first = harness.get_by_role_and_label(Role::ListItem, "work 0");
        first.rect().top()
    };
    let start = top(&harness);
    let mut press = |key| {
        harness.key_press(key);
        harness.run_steps(30);
        top(&harness)
    };

    let one = press(egui::Key::PageDown);
    assert!(one < start - 20.0, "{start} to {one}");
    let two = press(egui::Key::PageDown);
    assert!(two < one - 20.0, "{one} to {two}");
    assert!((press(egui::Key::PageUp) - one).abs() < 1.0);
    assert!((press(egui::Key::PageUp) - start).abs() < 1.0);
    let app = harness.state().app();
    assert!(app.row_action_confirm_open() && !app.row_action_confirm_is_yes());
}

/// Press and release the button at `at` while the time stands at `now`.
fn click(harness: &mut Harness<'static, Shell>, at: egui::Pos2, now: f64) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.input_mut().time = Some(now);
    harness.run_steps(3);
}

/// A job was added, so the first click brings the same question up again. The
/// second click of a double click is not its answer.
#[test]
fn a_double_click_does_not_answer_the_question_asked_again() {
    let mut project = String::new();
    let (runtime, mut harness) = window(egui::vec2(1000.0, 800.0), |app| {
        let storage = &app.storage;
        project = storage.ensure_project("/nonexistent/gone").expect("p").id;
        storage.ensure_project("/nonexistent/other").expect("p");
        app.open_row_action(RowAction::DeleteProject {
            project_id: project.clone(),
            name: "gone".to_string(),
            contents: Arc::new(ProjectContents {
                jobs: vec![job("weekly", "every 7d", false)],
                ..ProjectContents::default()
            }),
            asks_sessions: false,
            round: 0,
        });
        let new = codemason_types::AppJob::new(
            "nightly".to_string(),
            "general".to_string(),
            "check the tides".to_string(),
            "/nonexistent/gone".to_string(),
            "every 1d",
            chrono::Utc::now(),
        );
        let added = app.storage.insert_app_job(&new.expect("schedule"));
        assert!(added.expect("insert"));
    });
    let _enter = runtime.enter();
    assert_eq!(items(&harness, DELETED_LABEL), ["weekly  every 7d"]);
    let dialog = harness.get_by_role_and_label(Role::Dialog, QUESTION);
    let delete = dialog.get_by_role_and_label(Role::Button, "Delete").rect();
    harness.hover_at(delete.center());
    harness.run_steps(2);
    let now = harness.ctx.input(|i| i.time) + 2.0;

    for _ in 0..3 {
        click(&mut harness, delete.center(), now);
        assert_eq!(items(&harness, DELETED_LABEL), ["nightly  every 1d"]);
        assert_eq!(row_action_question_for_test(&harness.ctx), Some(1));
    }
    let jobs = |harness: &Harness<'static, Shell>| {
        let jobs = harness.state().app().storage.list_app_jobs();
        jobs.expect("jobs").len()
    };
    assert_eq!(jobs(&harness), 1);

    click(&mut harness, delete.center(), now + 5.0);
    assert_eq!(jobs(&harness), 0, "{}", harness.state().app().status);
    assert!(!harness.state().app().row_action_confirm_open());
}

/// Else it would take the first click at once, as if it had been read.
#[test]
fn a_dialog_that_is_closed_is_forgotten() {
    let (_runtime, mut harness) = asking(SMALLEST, ProjectContents::default());
    assert_eq!(row_action_question_for_test(&harness.ctx), Some(0));

    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);

    assert!(!harness.state().app().row_action_confirm_open());
    assert_eq!(row_action_question_for_test(&harness.ctx), None);
}
