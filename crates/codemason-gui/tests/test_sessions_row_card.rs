//! The Sessions pane's row card (`codemason_gui::panels::sessions`): one card
//! describes every session row, whether or not it has pull/merge requests. It
//! opens with its top-left corner at the point the pointer meets the row, says
//! what the row is doing and, when the session has requests, lists them newest
//! first under those facts - each one's diff size when it is known, and an eye
//! on the one Auto-fix is watching. A click in the list opens that request's
//! page.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_storage::SessionRequest;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window: its runtime, harness and the requested session's title.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    title: String,
}

/// Request `number` of session `session`, in `state`.
fn request(session: &str, number: u64, state: &str) -> SessionRequest {
    SessionRequest {
        session_id: session.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "acme/app".to_string(),
        number,
        title: format!("Change {number}"),
        web_url: format!("https://github.com/acme/app/pull/{number}"),
        head_branch: format!("b{number}"),
        state: state.to_string(),
    }
}

/// A window with the sessions sidebar shown and the open session having had
/// requests #1 (merged) and then #2 (open).
fn rig() -> Rig {
    rig_with_requests(2)
}

/// A window with the sessions sidebar shown and the open session having had
/// `count` requests: #1 merged, then #2 onward open, newest last.
fn rig_with_requests(count: u64) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.sidebar.visible = true;
    app.sidebar.launch_log = Some(Vec::new());
    runtime.block_on(app.execute_slash_command("/session new"));
    let id = app.session.session_id.clone().expect("a session");
    for number in 1..=count {
        let state = if number == 1 { "merged" } else { "open" };
        app.storage
            .set_session_request(&request(&id, number, state))
            .unwrap_or_else(|e| panic!("request {number}: {e}"));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The session is bound to the last one recorded, with Auto-fix on.
    assert!(app.storage.set_session_autofix(&id, true).expect("autofix"));
    // Only #1's diff size has been read.
    app.storage
        .set_request_diff_stats("github.com", "acme/app", 1, 30, 4)
        .expect("stats");
    app.sidebar.dirty = true;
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

/// The accessible name the card gives request `number`.
fn entry_label(number: u64) -> String {
    format!("acme/app #{number}: Change {number}")
}

#[test]
fn test_sessions_card_row_describes_its_requests() {
    let rig = rig();
    let row = rig.harness.get_by_label(&rig.title);
    let description = row
        .accesskit_node()
        .description()
        .unwrap_or_default()
        .to_string();
    assert!(
        description.contains("Requests: 2 (one bound)"),
        "{description}"
    );
    // Nothing is listed until the pointer rests on the row.
    assert!(rig.harness.query_by_label_contains("acme/app #").is_none());
}

#[test]
fn test_sessions_card_lists_and_opens_requests() {
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    let rest = row.center();
    rig.harness.hover_at(rest);
    // Rest on the row past the tooltip delay.
    rig.harness.run_steps(60);
    let newest = rig.harness.get_by_label_contains(&entry_label(2)).rect();
    let older = rig.harness.get_by_label_contains(&entry_label(1)).rect();
    assert!(newest.top() < older.top(), "newest first");
    // The card's top-left corner sits at the point the pointer meets the row,
    // not beside it: its first line (the row's heading, which heads the card)
    // starts just inside that corner, and each request's title starts at the
    // card's left edge plus its padding.
    let heading = rig
        .harness
        .get_by_label(&format!("Session {}", rig.title))
        .rect();
    assert!(
        heading.top() >= rest.y - 1.0 && heading.top() <= rest.y + 16.0,
        "the card opens at the pointer's height: {} vs {}",
        heading.top(),
        rest.y
    );
    let pad = codemason_gui::material::feedback::CARD_MARGIN_X;
    assert!(
        (newest.left() - (rest.x + pad)).abs() < 2.0,
        "the card's left edge is at the pointer: {} vs {}",
        newest.left(),
        rest.x
    );
    // The diff size shows where it is known, and nothing where it is not.
    rig.harness
        .get_by_label_contains(&format!("{} (merged, 30 added, 4 removed)", entry_label(1)));
    rig.harness
        .get_by_label_contains(&format!("{} (open, watched by Auto-fix)", entry_label(2)));
    let older_label = rig
        .harness
        .get_by_label_contains(&entry_label(1))
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(!older_label.contains("watched"), "{older_label}");

    // Move onto the card: it stays open, and a click opens the request.
    rig.harness.hover_at(older.center());
    rig.harness.run();
    rig.harness.get_by_label_contains(&entry_label(1)).click();
    rig.harness.run();
    let log = rig
        .harness
        .state()
        .app()
        .sidebar
        .launch_log
        .clone()
        .expect("log");
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].args, ["https://github.com/acme/app/pull/1"]);

    // Leaving both closes it.
    rig.harness.hover_at(egui::pos2(900.0, 850.0));
    rig.harness.run();
    assert!(rig.harness.query_by_label_contains("acme/app #").is_none());
}

#[test]
fn test_sessions_card_rows_are_material_list_items() {
    use codemason_gui::material::list::TWO_LINE_HEIGHT;
    use codemason_gui::panels::sessions::REQUESTS_LABEL;

    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    // The card's requests are two-line Material list items: each is one row of
    // the labelled list, and its accessible name carries the state, the diff
    // size and the Auto-fix watch the painted parts show.
    let list = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::List, REQUESTS_LABEL);
    for number in [1, 2] {
        let name = entry_label(number);
        let item = list.get_by_label_contains(&name);
        assert!(
            (item.rect().height() - TWO_LINE_HEIGHT).abs() < 0.5,
            "a request is a two-line item"
        );
        // The supporting line and the trailing diff size are painted, so the
        // item reports them as its description.
        let description = item
            .accesskit_node()
            .description()
            .unwrap_or_default()
            .to_string();
        assert!(
            description.starts_with(if number == 1 { "Merged" } else { "Open" }),
            "{description}"
        );
        assert!(
            description.contains(&format!("acme/app #{number}")),
            "{description}"
        );
    }
    // The watched request says so, and the older one does not.
    let watched = list
        .get_by_label_contains(&entry_label(2))
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(watched.contains("watched by Auto-fix"), "{watched}");
    let older = list
        .get_by_label_contains(&entry_label(1))
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(!older.contains("watched"), "{older}");
    assert!(older.contains("30 added, 4 removed"), "{older}");
}

#[test]
fn test_sessions_card_heads_the_requests_with_the_row_facts() {
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    // One card says both: the row's heading and state, then the requests.
    rig.harness.get_by_label(&format!("Session {}", rig.title));
    rig.harness.get_by_label("idle");
    let heading = rig
        .harness
        .get_by_label(&format!("Session {}", rig.title))
        .rect();
    let newest = rig.harness.get_by_label_contains(&entry_label(2)).rect();
    assert!(
        heading.top() < newest.top(),
        "the facts head the list: {heading:?} vs {newest:?}"
    );
}

#[test]
fn test_sessions_card_follows_its_row_while_the_pointer_is_on_the_card() {
    // The pointer walks onto the card to scroll its list or click a request,
    // and the row it came from carries on: it can start running, ask for
    // permission or finish while the pointer sits there. The card states the
    // row as it is now, not as it was when the card opened.
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    // The session is idle, and the card says so.
    rig.harness.get_by_label("idle");
    let oldest = rig.harness.get_by_label_contains(&entry_label(1)).rect();
    rig.harness.hover_at(oldest.center());
    rig.harness.run();

    // The session starts working while the pointer is on the card.
    rig.harness.state_mut().app_mut().session.is_processing = true;
    rig.harness.run_steps(3);

    // The card is still open - the pointer has not left it - and its state
    // line has moved on with the row.
    rig.harness.get_by_label_contains(&entry_label(1));
    rig.harness.get_by_label("running");
    assert!(
        rig.harness.query_by_label("idle").is_none(),
        "the card no longer states the state it opened with"
    );
}

#[test]
fn test_sessions_card_closes_when_its_row_goes() {
    // A row can leave the sidebar while its card is open - a filter hides it,
    // its project is archived - and there is then nothing left to describe, so
    // the card closes rather than keeping the vanished row's facts on screen.
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    let oldest = rig.harness.get_by_label_contains(&entry_label(1)).rect();
    rig.harness.hover_at(oldest.center());
    rig.harness.run();
    rig.harness.get_by_label_contains(&entry_label(1));

    // A filter that matches no session takes the row out of the sidebar.
    rig.harness.state_mut().app_mut().sidebar.filter = "no session matches this".to_string();
    rig.harness.run_steps(3);

    assert!(
        rig.harness.query_by_label_contains("acme/app #").is_none(),
        "the card closes with the row it described"
    );
    assert!(
        rig.harness
            .query_by_label(&format!("Session {}", rig.title))
            .is_none(),
        "and draws no card at all"
    );
}

#[test]
fn test_sessions_card_opens_for_a_row_with_no_requests() {
    // Every session row opens the same card, so a row with no requests says
    // what it is doing in it rather than opening a different surface.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.sidebar.visible = true;
    runtime.block_on(app.execute_slash_command("/session new"));
    let id = app.session.session_id.clone().expect("a session");
    assert!(!app.sidebar.request_history.contains_key(&id));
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
    let row = harness.get_by_label(&title).rect();
    harness.hover_at(row.center());
    harness.run_steps(60);
    harness.get_by_label(&format!("Session {title}"));
    // No list: the card says what the row is doing and nothing more.
    assert!(
        harness
            .query_by_role_and_label(
                egui::accesskit::Role::List,
                codemason_gui::panels::sessions::REQUESTS_LABEL
            )
            .is_none(),
        "a row with no requests lists none"
    );
}

#[test]
fn test_sessions_card_shows_the_latest_five_of_a_long_list() {
    // Five requests are shown whole and the rest scroll: the list is capped at
    // `VISIBLE_REQUESTS` entries tall however many the session has had.
    use codemason_gui::material::list::TWO_LINE_HEIGHT;
    use codemason_gui::panels::sessions::REQUESTS_LABEL;

    let mut rig = rig_with_requests(9);
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    let list = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::List, REQUESTS_LABEL)
        .rect();
    // Five whole entries, not the nine the session has had.
    let needed = 5.0 * TWO_LINE_HEIGHT;
    assert!(
        (list.height() - needed).abs() < 1.0,
        "five requests are shown whole and the rest scroll: {} vs {needed}",
        list.height()
    );
    // The five newest are in view, whole, and the older ones are not.
    for number in 5..=9 {
        let rect = rig
            .harness
            .get_by_label_contains(&entry_label(number))
            .rect();
        assert!(
            (rect.height() - TWO_LINE_HEIGHT).abs() < 0.5,
            "request {number} is a whole two-line entry: {}",
            rect.height()
        );
        assert!(
            rect.top() >= list.top() - 1.0 && rect.bottom() <= list.bottom() + 1.0,
            "request {number} is in view: {rect:?} in {list:?}"
        );
    }
    for number in 1..=4 {
        let rect = rig
            .harness
            .get_by_label_contains(&entry_label(number))
            .rect();
        assert!(
            rect.bottom() > list.bottom() + 1.0,
            "request {number} is scrolled out of view: {rect:?} in {list:?}"
        );
    }
}
