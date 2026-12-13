//! A small window keeps the Material dialogs and the sessions popup menu
//! inside it: a tall dialog scrolls instead of running past the window's
//! edges, and a long menu scrolls instead of leaving items off-screen.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::ProviderSetupStep;
use codemason_app_core::geometry::Area;
use codemason_app_core::input_field::InputField;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::session_menu::{MenuAction, MenuItem, MenuTarget, SessionMenu};
use codemason_gui::Shell;
use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::menu::{DENSE_ITEM_HEIGHT, SURFACE_PADDING};
use codemason_gui::metrics::space;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A window this size is shorter than the long menu below.
const WINDOW: egui::Vec2 = egui::vec2(900.0, 360.0);

/// A shell in a small window over an App set up by `configure`.
fn rig(
    configure: impl FnOnce(&mut codemason_app_core::app::App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig_sized(WINDOW, configure)
}

/// A shell in a window of `size` over an App set up by `configure`.
fn rig_sized(
    size: egui::Vec2,
    configure: impl FnOnce(&mut codemason_app_core::app::App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(size)
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness)
}

/// Whether `rect` lies inside the window.
fn inside_window(rect: egui::Rect) -> bool {
    egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW)
        .expand(0.5)
        .contains_rect(rect)
}

#[test]
fn test_dialog_bounds_tall_material_dialog_stays_in_a_small_window() {
    let gitlab = |app: &mut codemason_app_core::app::App| {
        app.provider_setup = Some(ProviderSetupStep::GitLabSetup {
            url: InputField::with_text("https://gitlab.example.com"),
            token: InputField::new(),
            active_field: 0,
            error: Some("The instance did not answer; check the URL and try again.".to_string()),
        });
    };
    // Measure the dialog where it has room, then show it in a window shorter
    // than that, so the check below is about a dialog that does not fit.
    let (_rt, mut roomy) = rig_sized(egui::vec2(900.0, 1200.0), gitlab);
    roomy.run();
    let natural = roomy
        .get_by_role_and_label(Role::Dialog, "GitLab setup")
        .rect()
        .height();
    let small = egui::vec2(900.0, (natural - 40.0).max(120.0));
    assert!(
        small.y < natural,
        "the window must be shorter than the dialog"
    );
    let (_rt, mut harness) = rig_sized(small, gitlab);
    harness.run();
    let dialog = harness
        .get_by_role_and_label(Role::Dialog, "GitLab setup")
        .rect();
    assert!(
        egui::Rect::from_min_size(egui::Pos2::ZERO, small)
            .expand(0.5)
            .contains_rect(dialog),
        "dialog {dialog:?} in window {small:?}"
    );
}

#[test]
fn test_dialog_bounds_long_session_menu_stays_in_a_small_window() {
    let items = (0..40)
        .map(|i| MenuItem {
            label: format!("Section {i}"),
            accel: None,
            action: MenuAction::ClearSelection,
            group: 0,
            danger: false,
            enabled: true,
        })
        .collect();
    let (_rt, mut harness) = rig(|app| {
        app.sidebar.selected.insert("s-a".to_string());
        app.sidebar.menu = Some(SessionMenu {
            target: MenuTarget::Selection,
            row_y: 0,
            items,
            cursor: 39,
            area: Area::default(),
            scroll: 0,
            submenu: None,
        });
    });
    harness.run();
    let menu = harness
        .get_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
        .rect();
    assert!(inside_window(menu), "menu {menu:?} in window {WINDOW:?}");
    // The highlighted last item is scrolled into view.
    let last = harness.get_by_label("Section 39").rect();
    assert!(inside_window(last), "item {last:?} in window {WINDOW:?}");
}

/// The 14 items a bound session's menu lists: `Open PR`, `Auto-fix` and
/// `PR/MRs` in the leading group, then the base items. Five groups add four
/// rules.
fn session_menu_items() -> Vec<MenuItem> {
    let item = |label: &str, accel: Option<char>, action: MenuAction, group: u8| MenuItem {
        label: label.to_string(),
        accel,
        action,
        group,
        danger: false,
        enabled: true,
    };
    vec![
        item("Open PR", Some('g'), MenuAction::OpenRequest, 0),
        item("Auto-fix: off", Some('x'), MenuAction::ToggleAutofix, 0),
        item("PR/MRs (2)", None, MenuAction::Requests, 0),
        item("Open in", None, MenuAction::OpenIn, 0),
        item("Pin", Some('p'), MenuAction::TogglePin, 1),
        item("Mark as unread", Some('u'), MenuAction::ToggleUnread, 1),
        item("Rename", Some('r'), MenuAction::Rename, 1),
        item("Fork", Some('f'), MenuAction::Fork, 1),
        item("Move to section", None, MenuAction::MoveTo, 2),
        item("Pause", None, MenuAction::ToggleRun, 3),
        item("Reset", None, MenuAction::Reset, 3),
        item("Archive", Some('a'), MenuAction::Archive, 3),
        item("Delete", Some('d'), MenuAction::Delete, 3),
        item("Terminal", Some('t'), MenuAction::Terminal, 4),
    ]
}

/// What a menu of 14 items in five groups needs: 14 rows, the four rules
/// between the groups, and the surface's padding above and below.
fn session_menu_height() -> f32 {
    [
        14.0 * DENSE_ITEM_HEIGHT,
        4.0 * space::SM,
        2.0 * SURFACE_PADDING,
    ]
    .into_iter()
    .sum()
}

#[test]
fn test_dialog_bounds_session_menu_shows_every_item_without_scrolling() {
    let needed = session_menu_height();
    let items = session_menu_items();
    let labels: Vec<String> = items.iter().map(|item| item.label.clone()).collect();
    let pointer = egui::pos2(600.0, 120.0);
    let (_rt, mut harness) = rig_sized(egui::vec2(1200.0, 800.0), |app| {
        app.sidebar.selected.insert("s-a".to_string());
        app.sidebar.menu = Some(SessionMenu {
            target: MenuTarget::Selection,
            row_y: 0,
            items,
            cursor: 0,
            area: Area::default(),
            scroll: 0,
            submenu: None,
        });
    });
    codemason_gui::dialogs::session_menu::note_pointer(&harness.ctx, pointer);
    harness.run();
    let menu = harness
        .get_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
        .rect();
    // The menu opens with its top-left corner at the pointer, where there is
    // room for it.
    assert_eq!(menu.min, pointer, "menu {menu:?}");
    assert!(
        menu.height() >= needed,
        "menu {menu:?} is shorter than the {needed} points its items need"
    );
    // Every item is drawn, at full height, inside the surface: none was
    // clipped away by a scroll bar the surface did not need.
    for label in &labels {
        let item = harness.get_by_label(label).rect();
        assert_eq!(item.height(), DENSE_ITEM_HEIGHT, "item {label} {item:?}");
        assert!(
            menu.contains_rect(item),
            "item {label} {item:?} outside the menu {menu:?}"
        );
    }
}

#[test]
fn test_dialog_bounds_session_menu_flips_above_a_pointer_with_no_room_below() {
    let height = session_menu_height();
    // Near the bottom of a window too short to hold the menu below the
    // pointer, but tall enough to hold it above, so it opens upwards from
    // the pointer's bottom edge.
    let pointer = egui::pos2(600.0, 560.0);
    let items = session_menu_items();
    let (_rt, mut harness) = rig_sized(egui::vec2(1200.0, 600.0), |app| {
        app.sidebar.selected.insert("s-a".to_string());
        app.sidebar.menu = Some(SessionMenu {
            target: MenuTarget::Selection,
            row_y: 0,
            items,
            cursor: 0,
            area: Area::default(),
            scroll: 0,
            submenu: None,
        });
    });
    codemason_gui::dialogs::session_menu::note_pointer(&harness.ctx, pointer);
    harness.run();
    let menu = harness
        .get_by_role_and_label(Role::Menu, SESSION_MENU_TITLE)
        .rect();
    // Its bottom edge rests on the pointer, so it opened upwards from it.
    assert_eq!(menu.max.y, pointer.y, "menu {menu:?}");
    assert_eq!(
        menu.min.x, pointer.x,
        "menu {menu:?} did not keep the pointer's x"
    );
    assert_eq!(menu.height(), height, "menu {menu:?} lost items");
}

#[test]
fn test_dialog_bounds_long_notice_detail_keeps_ok_in_a_small_window() {
    let (_rt, mut harness) = rig(|app| {
        app.notice_open = true;
        app.notice_title = "Error".to_string();
        app.notice_message = "Something failed".to_string();
        app.notice_detail = Some(
            (0..200)
                .map(|i| format!("    at frame {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    });
    harness.run();
    let ok = harness.get_by_role_and_label(Role::Button, "OK").rect();
    assert!(inside_window(ok), "OK {ok:?} in window {WINDOW:?}");
}

#[test]
fn test_dialog_bounds_long_picker_list_keeps_its_actions_in_a_small_window() {
    use codemason_app_core::app::HistoryPickerState;
    use codemason_gui::dialogs::pickers::{CLOSE, HISTORY_TITLE};
    let (_rt, mut harness) = rig(|app| {
        app.history_picker = Some(HistoryPickerState {
            entries: (0..60).map(|i| format!("entry {i}")).collect(),
            selected: 59,
            scroll_offset: 0,
        });
    });
    harness.run();
    let dialog = harness
        .get_by_role_and_label(Role::Dialog, HISTORY_TITLE)
        .rect();
    assert!(inside_window(dialog), "dialog {dialog:?} in {WINDOW:?}");
    let close = harness.get_by_role_and_label(Role::Button, CLOSE).rect();
    assert!(inside_window(close), "Close {close:?} in {WINDOW:?}");
}
