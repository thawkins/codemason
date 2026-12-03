//! The Sessions pane's row tooltip (`codemason_gui::panels::sessions`): a row
//! with no pull/merge requests describes itself in a plain tooltip, and that
//! tooltip opens with its top-left corner at the point the pointer meets the
//! row - not at the row's bottom-left corner, which on a row that fills the
//! pane is the pane's own left edge.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window: its runtime, harness and the open session's title.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    title: String,
}

/// A window with the sessions sidebar shown and one session that has no
/// pull/merge requests, so its row shows the plain tooltip.
fn rig() -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.sidebar.visible = true;
    runtime.block_on(app.execute_slash_command("/session new"));
    let id = app.session.session_id.clone().expect("a session");
    assert!(
        !app.sidebar.request_history.contains_key(&id),
        "the session has no requests, so its row shows the tooltip"
    );
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let title = build_rows(&app)
        .iter()
        .find_map(|row| match row {
            SidebarRow::Session {
                id: row_id, title, ..
            } if *row_id == id => Some(title.clone()),
            _ => None,
        })
        .expect("the session's row");
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    Rig {
        _runtime: runtime,
        harness,
        title,
    }
}

#[test]
fn test_sessions_row_tooltip_opens_at_the_pointer() {
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    // A point on the row's text, well right of the pane's left edge and clear
    // of the trailing controls.
    let rest = egui::pos2(row.width().mul_add(0.6, row.left()), row.center().y);
    rig.harness.hover_at(rest);
    // Rest on the row past the tooltip delay.
    rig.harness.run_steps(60);

    // The card's own heading is what locates it: the row's title, headed by
    // `Session `. The heading sits inside the card's own padding, so the card's
    // own left edge is that far left of it.
    let pad = codemason_gui::material::feedback::CARD_MARGIN_X;
    let pad_y = codemason_gui::material::feedback::CARD_MARGIN_Y;
    let tooltip = rig
        .harness
        .get_by_label(&format!("Session {}", rig.title))
        .rect();
    assert!(
        (tooltip.left() - (rest.x + pad)).abs() < 2.0,
        "the tooltip's left edge is at the pointer: {} vs {} (the row starts at {})",
        tooltip.left(),
        rest.x + pad,
        row.left()
    );
    assert!(
        (tooltip.top() - (rest.y + pad_y)).abs() < 2.0,
        "the tooltip opens at the pointer's height: {} vs {}",
        tooltip.top(),
        rest.y + pad_y
    );
    // The old anchor - the row's bottom-left corner - is the pane's edge, and
    // is where this tooltip no longer starts.
    assert!(
        tooltip.left() > row.left() + 20.0,
        "the tooltip is not drawn at the pane's left edge: {} vs {}",
        tooltip.left(),
        row.left()
    );
}
