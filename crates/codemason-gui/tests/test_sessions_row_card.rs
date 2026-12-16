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
    use codemason_gui::panels::sessions::{REQUEST_ENTRY_HEIGHT, REQUESTS_LABEL};

    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    // The card's requests are Material list items: each is one row of the
    // labelled list at the card's own entry height, and its accessible name
    // carries the state, the diff size and the Auto-fix watch the painted parts
    // show.
    let list = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::List, REQUESTS_LABEL);
    for number in [1, 2] {
        let name = entry_label(number);
        let item = list.get_by_label_contains(&name);
        assert!(
            (item.rect().height() - REQUEST_ENTRY_HEIGHT).abs() < 0.5,
            "a request fills one entry of the card: {} vs {REQUEST_ENTRY_HEIGHT}",
            item.rect().height()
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
fn test_sessions_card_is_the_material_rich_tooltip() {
    // The card is the Material rich tooltip, not a plain one: it sits on
    // `surface_container` with the medium corner radius and elevation 2, and
    // its heading is drawn in `on_surface` - the role checked against the
    // surfaces - where the plain tooltip's card used `inverse_on_surface` on
    // `inverse_surface`. A rule in `outline_variant` parts the row's facts from
    // the request list.
    let mut rig = rig();
    let palette = codemason_gui::palette::palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    let shapes = painted_shapes(rig.harness.output());
    // The card's own fill, at the medium radius rich tooltip. It is pinned to
    // the card that contains this row's heading: a fill of that colour and
    // radius somewhere else on the window would not prove what this card is.
    let fill = codemason_gui::palette::rgb(palette.m3.surface_container);
    let radius = egui::CornerRadius::same(codemason_gui::metrics::radius::MD);
    let heading = format!("Session {}", rig.title);
    let heading_rect = rig.harness.get_by_label(&heading).rect();
    let card = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Rect(rect)
                if rect.fill == fill
                    && rect.corner_radius == radius
                    && rect.rect.contains_rect(heading_rect) =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("no surface_container card at the medium radius around {heading_rect:?}")
        });
    // The heading takes on_surface, not the plain tooltip's inverse ink.
    let colour = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.job.text == heading => Some(text.fallback_color),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{heading} was not painted"));
    assert_eq!(
        colour,
        codemason_gui::palette::rgb(palette.m3.on_surface),
        "the heading is drawn in on_surface"
    );
    assert_ne!(
        colour,
        codemason_gui::palette::rgb(palette.m3.inverse_on_surface),
        "the card is not the plain tooltip's inverse surface"
    );
    // A rule in outline_variant, across the card's content width, parts the
    // facts from the requests.
    let rule = codemason_gui::palette::rgb(palette.m3.outline_variant);
    let content = card.shrink(codemason_gui::material::feedback::CARD_MARGIN_X);
    assert!(
        shapes.iter().any(|shape| matches!(
            shape,
            egui::Shape::LineSegment { points, stroke }
                if stroke.color == rule
                    && card.contains(points[0]) && card.contains(points[1])
                    && points[0].x <= content.left() + 1.0
                    && points[1].x >= content.right() - 1.0
        )),
        "a divider across the card parts the facts from the requests"
    );
}

/// The painted shapes of the last frame, flattened out of their clip groups.
fn painted_shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Vec(inner) => shapes.extend(inner.iter().cloned()),
            shape => shapes.push(shape.clone()),
        }
    }
    shapes
}

#[test]
fn test_sessions_card_each_request_names_why_it_cannot_land() {
    // A request that cannot land carries the reason beside its state, where the
    // row's red badge is explained: the reason is in the row's accessible name
    // and in its description, and it is painted in the error container rather
    // than left to the row badge alone.
    let mut rig = rig();
    rig.harness
        .state_mut()
        .app_mut()
        .sidebar
        .request_problems
        .insert(
            ("github.com".to_string(), "acme/app".to_string(), 2),
            codemason_storage::RequestProblem {
                conflict: false,
                ci_failed: true,
            },
        );
    let palette = codemason_gui::palette::palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    let label = entry_label(2);
    let item = rig.harness.get_by_label_contains(&label);
    let node = item.accesskit_node();
    let name = node.label().unwrap_or_default().to_string();
    assert!(name.contains("cannot land: CI failed"), "{name}");
    let description = node.description().unwrap_or_default().to_string();
    assert!(description.contains("CI failed"), "{description}");

    // The reason is a badge of its own, filled with the error container.
    let (fill, _) = codemason_gui::material::badge::badge_colours(
        &palette,
        codemason_gui::material::badge::BadgeTone::Error,
    );
    assert!(
        painted_shapes(rig.harness.output())
            .iter()
            .any(|shape| matches!(
                shape,
                egui::Shape::Rect(rect) if rect.fill == fill
            )),
        "the reason is drawn as an error badge"
    );
}

#[test]
fn test_sessions_card_shows_every_reason_beside_the_diff_and_the_watch() {
    // The worst case the card draws: a request that cannot land for both
    // reasons at once, with its diff size read and Auto-fix watching it. Every
    // one of those has to be on the row - neither failure badge may be dropped
    // to make room, and the repository and number must still be drawn in full
    // beside them.
    let mut rig = rig();
    let app = rig.harness.state_mut().app_mut();
    // #2 is the bound request, so Auto-fix watches it; give it a diff size too.
    app.storage
        .set_request_diff_stats("github.com", "acme/app", 2, 12, 3)
        .expect("stats");
    app.sidebar.dirty = true;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    // The reasons are read out of storage on refresh, so they go in after it.
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "acme/app".to_string(), 2),
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: true,
        },
    );
    let palette = codemason_gui::palette::palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    let label = entry_label(2);
    let item = rig.harness.get_by_label_contains(&label);
    let entry = item.rect();
    let name = item
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(
        name.contains("cannot land: CI failed, merge conflict"),
        "{name}"
    );
    assert!(name.contains("12 added, 3 removed"), "{name}");
    assert!(name.contains("watched by Auto-fix"), "{name}");

    let shapes = painted_shapes(rig.harness.output());
    // Both reasons are painted as their own badge, inside the entry: one badge
    // per reason, neither pushed off the row.
    let (error, _) = codemason_gui::material::badge::badge_colours(
        &palette,
        codemason_gui::material::badge::BadgeTone::Error,
    );
    let badges = shapes
        .iter()
        .filter(|shape| {
            matches!(
                shape,
                egui::Shape::Rect(rect)
                    if rect.fill == error && entry.contains_rect(rect.rect)
            )
        })
        .count();
    assert_eq!(
        badges, 2,
        "both reasons are drawn as badges inside the entry"
    );
    // The number is drawn whole: the layout reserves its slot before the reasons
    // are placed, so the row never elides it away to make the badges fit.
    let place = shapes.iter().find_map(|shape| match shape {
        egui::Shape::Text(text) if text.galley.job.text == "acme/app #2" => Some(text),
        _ => None,
    });
    let place = place.unwrap_or_else(|| {
        panic!("the repository and number are drawn whole, not elided around the badges")
    });
    assert!(!place.galley.elided, "the number is not elided");
    let drawn = place.galley.rect.translate(place.pos.to_vec2());
    assert!(
        entry.contains_rect(drawn),
        "the repository and number stay inside the entry: {drawn:?} in {entry:?}"
    );
    // The diff size keeps its own colours, and the Auto-fix icon is still drawn
    // in the trailing column beside it.
    for colour in [palette.diff_added, palette.diff_removed] {
        assert!(
            shapes.iter().any(|shape| matches!(
                shape,
                egui::Shape::Text(text)
                    if text.fallback_color == colour
                        && entry.contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
            )),
            "the diff size is drawn in its own colour"
        );
    }
    let icon = shapes.iter().find_map(|shape| match shape {
        egui::Shape::Text(text)
            if text.fallback_color == codemason_gui::palette::rgb(palette.m3.primary)
                && text.pos.x > entry.right() - 40.0
                && entry.contains_rect(text.galley.rect.translate(text.pos.to_vec2())) =>
        {
            Some(text)
        }
        _ => None,
    });
    assert!(
        icon.is_some(),
        "the Auto-fix icon is drawn in the trailing column, at the entry's right edge"
    );
}

#[test]
fn test_sessions_card_supporting_line_never_drops_a_reason() {
    // The card's row of facts is laid out, not truncated: the number's slot is
    // reserved first, and a reason that does not fit beside the state badge
    // moves down a row rather than being dropped where it cannot be read.
    use codemason_gui::panels::sessions::{REQUEST_ENTRY_MAX_SUPPORTING_ROWS, supporting_line};

    let gap = 6.0;
    let pill = 44.0;
    let place = 78.0;
    // A column that holds the state, both reasons and the number on one row.
    let wide = supporting_line(340.0, pill, &[70.0, 100.0], place, gap);
    assert_eq!(wide.rows, 1);
    assert_eq!(wide.labels.len(), 2, "every reason is placed");
    assert!(
        wide.labels[0].left + wide.labels[0].width <= wide.place.left,
        "{wide:?}"
    );
    assert!(wide.place.left + wide.place.width <= 340.0, "{wide:?}");
    // A narrower column: the reasons that no longer fit beside the number wrap
    // under it, and the number keeps its own room on the first row.
    let narrow = supporting_line(200.0, pill, &[70.0, 100.0], place, gap);
    assert_eq!(narrow.labels.len(), 2, "every reason is still placed");
    assert_eq!(narrow.rows, 2, "the reasons wrap: {narrow:?}");
    assert_eq!(narrow.place.row, 0, "the number keeps the first row");
    assert!(
        narrow.place.left + narrow.place.width <= 200.0,
        "the number is not pushed out of the row: {narrow:?}"
    );
    assert!(
        narrow.labels.iter().all(|run| run.row == 1),
        "the reasons moved down together, neither was dropped: {narrow:?}"
    );
    assert!(
        narrow.rows <= REQUEST_ENTRY_MAX_SUPPORTING_ROWS,
        "a row of the request list stays inside the entry: {narrow:?}"
    );
}

#[test]
fn test_sessions_card_supporting_line_stops_at_the_rows_the_entry_has() {
    // E-13: `REQUEST_ENTRY_MAX_SUPPORTING_ROWS` is a guarantee - the entry's
    // height holds the headline and two rows of facts - but the layout kept
    // wrapping, so two reasons in a narrow column reached a third row, drew
    // outside `REQUEST_ENTRY_HEIGHT` and overlapped the request below. A reason
    // that does not fit the last row is left to the ellipsis instead.
    use codemason_gui::panels::sessions::{REQUEST_ENTRY_MAX_SUPPORTING_ROWS, supporting_line};

    let width = 120.0;
    let line = supporting_line(width, 44.0, &[70.0, 100.0], 78.0, 6.0);
    assert_eq!(
        line.rows, REQUEST_ENTRY_MAX_SUPPORTING_ROWS,
        "the line never grows past the rows the entry has room for: {line:?}"
    );
    assert!(
        line.labels.iter().all(|run| run.row < line.rows),
        "every placed run is on one of those rows: {line:?}"
    );
    assert_eq!(line.labels.len(), 1, "the reason that fits is placed");
    assert_eq!(line.elided, 1, "the one that does not is counted as cut");
    assert!(
        line.place.left + line.place.width <= width,
        "the number stays inside the line: {line:?}"
    );
    assert!(
        line.labels.iter().all(|run| run.left + run.width <= width),
        "every placed reason stays inside the line: {line:?}"
    );

    // A column narrower than badge + gap + number cannot fit both side by
    // side; neither run may be drawn past the line's right edge.
    let tiny_width = 60.0;
    let tiny = supporting_line(tiny_width, 44.0, &[70.0, 100.0], 78.0, 6.0);
    assert!(
        tiny.place.left + tiny.place.width <= tiny_width,
        "the number is clamped: {tiny:?}"
    );
    assert!(
        tiny.labels
            .iter()
            .all(|run| run.left + run.width <= tiny_width),
        "every placed reason is clamped: {tiny:?}"
    );
}

#[test]
fn test_sessions_row_count_column_is_sized_from_the_widest_count() {
    // E-12: the column was sized from "88", so a three- or four-digit count
    // started at the same place a two-digit one did and ran past the column
    // into the backend icon beside it. It is sized from the widest count the
    // list shows, so the widest number starts further left and is drawn whole.
    let narrow = count_position(2);
    let wide = count_position(1234);
    assert!(
        wide < narrow - 4.0,
        "the four-digit column starts further left than the two-digit one: {wide} vs {narrow}"
    );
}

/// The width of a row's request-count column, when the widest count in the list
/// is `count`: where its count is painted, measured from the window's left edge
/// (a wider column starts further left).
fn count_position(count: usize) -> f32 {
    let mut rig = rig();
    let app = rig.harness.state_mut().app_mut();
    let id = app.session.session_id.clone().expect("a session");
    app.sidebar.request_totals.insert(id.clone(), count);
    // Keep the count this test set: a refresh would re-read the two requests
    // the session really has.
    app.sidebar.dirty = false;
    let _title = build_rows(app)
        .iter()
        .find_map(|row| match row {
            SidebarRow::Session {
                id: row_id, title, ..
            } if *row_id == id => Some(title.clone()),
            _ => None,
        })
        .expect("the session's row");
    rig.harness.run();
    let painted = painted_shapes(rig.harness.output());
    let count = painted
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.job.text == count.to_string() => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the count `{count}` is painted"));
    assert!(
        !count.galley.elided,
        "the count's own column holds it whole: {}",
        count.galley.job.text
    );
    count.pos.x
}

#[test]
fn test_sessions_row_count_room_is_its_own_column() {
    // E-12's other half: the count is painted into its own column, so a column
    // too narrow for the number elides it instead of letting it run over the
    // backend icon beside it.
    use codemason_gui::panels::sessions::count_room;

    let slot = egui::Rect::from_min_size(egui::pos2(100.0, 0.0), egui::vec2(30.0, 14.0));
    let icon = egui::Rect::from_min_size(slot.min, egui::Vec2::splat(slot.height()));
    assert!(
        (count_room(slot, icon) - 14.0).abs() < 0.01,
        "the room is what the icon and its gap leave: {}",
        count_room(slot, icon)
    );
    // A column with no room past its icon has nothing to paint into.
    let tight = egui::Rect::from_min_size(slot.min, egui::Vec2::splat(14.0));
    assert_eq!(
        count_room(tight, icon),
        0.0,
        "a squeezed column never gives the count a negative width"
    );
}

#[test]
fn test_sessions_card_paused_request_keeps_the_autofix_icon() {
    // E-14: the Auto-fix icon was drawn only while the watcher polled the
    // request, so a paused binding - Auto-fix on, waiting on the user - drew
    // nothing at all, which is the one place the card could have said "on, but
    // waiting" and said nothing. It is drawn for a paused binding too, in a
    // Material role rather than the window's accent.
    let mut rig = rig();
    let palette = codemason_gui::palette::palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let app = rig.harness.state_mut().app_mut();
    let id = app.session.session_id.clone().expect("a session");
    app.storage
        .set_autofix_paused(&id, true)
        .expect("pause the binding");
    app.sidebar.dirty = true;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    assert!(
        app.sidebar.watched_requests.is_empty() && !app.sidebar.paused_requests.is_empty(),
        "a paused binding is not polled, but it is still Auto-fix work"
    );

    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    let label = entry_label(2);
    let item = rig.harness.get_by_label_contains(&label);
    let entry = item.rect();
    let name = item
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(
        name.contains("Auto-fix paused, waiting on you"),
        "the row says Auto-fix is waiting on the user: {name}"
    );

    let paused = codemason_gui::palette::rgb(palette.m3.tertiary);
    let icon = painted_shapes(rig.harness.output())
        .iter()
        .any(|shape| match shape {
            egui::Shape::Text(text) => {
                text.fallback_color == paused
                    && text.pos.x > entry.right() - 40.0
                    && entry.contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
            }
            _ => false,
        });
    assert!(
        icon,
        "the Auto-fix icon is drawn for a paused binding, in the theme's tertiary role"
    );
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
    use codemason_gui::panels::sessions::{REQUEST_ENTRY_HEIGHT, REQUESTS_LABEL};

    let mut rig = rig_with_requests(9);
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    let list = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::List, REQUESTS_LABEL)
        .rect();
    // Five whole entries, not the nine the session has had.
    let needed = 5.0 * REQUEST_ENTRY_HEIGHT;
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
            (rect.height() - REQUEST_ENTRY_HEIGHT).abs() < 0.5,
            "request {number} is a whole entry: {}",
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

#[test]
fn test_sessions_card_request_row_shows_the_focus_ring() {
    // Finding E-03: a request row in the card is a focusable list item, but
    // nothing drew its focus, so a keyboard reader could not see which request
    // `Enter` opens. It draws the Material focus ring now.
    let mut rig = rig();
    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);

    let name = entry_label(2);
    rig.harness.get_by_label_contains(&name).focus();
    rig.harness.run();
    assert!(
        rig.harness.get_by_label_contains(&name).is_focused(),
        "Tab reaches a request in the card"
    );

    let item = rig.harness.get_by_label_contains(&name).rect();
    let palette = codemason_gui::palette::palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let secondary = codemason_gui::palette::rgb(palette.m3.secondary);
    // The Material focus ring is the theme's `secondary` stroke grown around the
    // control's own rect, so it is matched to this request rather than to any
    // stroke of the same colour elsewhere in the card.
    let ring = painted_shapes(&rig.harness.output())
        .iter()
        .any(|shape| match shape {
            egui::Shape::Rect(rect) => {
                rect.stroke.color == secondary
                    && rect.stroke.width > 0.0
                    && (rect.rect.center() - item.center()).length() < 1.0
                    && (rect.rect.width() - item.width()).abs() > 1.0
            }
            _ => false,
        });
    assert!(ring, "the focused request draws the focus ring");
}

#[test]
fn test_sessions_row_badge_puts_a_paused_binding_before_a_failing_one() {
    // A paused binding is work waiting on the user, and that is what they have
    // to act on; the same request read as a plain CI failure gives them
    // nothing to do. The amber badge hides nothing either: the row's card
    // still names why the request cannot land, so both facts are there.
    let mut rig = rig();
    let id = rig
        .harness
        .state()
        .app()
        .session
        .session_id
        .clone()
        .expect("the session");
    let app = rig.harness.state_mut().app_mut();
    app.storage.set_autofix_paused(&id, true).expect("pause");
    app.sidebar.dirty = true;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    // The reasons are read out of storage on refresh, so they go in after it.
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "acme/app".to_string(), 2),
        codemason_storage::RequestProblem {
            conflict: false,
            ci_failed: true,
        },
    );

    let app = rig.harness.state().app();
    let palette = codemason_gui::palette::palette_for(app, &rig.harness.ctx);
    let badge = codemason_gui::panels::sessions::request_badge(app, &id);
    assert_eq!(
        badge.state,
        codemason_gui::panels::sessions::RequestState::Paused,
        "paused outranks a request that cannot land"
    );
    assert_eq!(
        codemason_gui::panels::sessions::request_colour(badge.state, &palette),
        palette.warning,
        "amber: the work is waiting on the user"
    );

    // The tooltip the row's card is built from says both facts on its
    // Requests line, so the amber badge drops no reason: the same line names
    // the pause and why the request cannot land.
    let details = codemason_gui::panels::sessions::session_details(
        rig.harness.state().app(),
        &id,
        "2026-12-05T00:00:00Z",
        None,
        None,
    );
    let requests = details
        .iter()
        .find(|line| line.starts_with("Requests:"))
        .unwrap_or_else(|| panic!("the card describes the requests: {details:?}"));
    assert!(
        requests.contains("Auto-fix waiting on you"),
        "the pause is named: {requests}"
    );
    assert!(
        requests.contains("cannot land: CI failed"),
        "the reason it cannot land is named too: {requests}"
    );
}

#[test]
fn test_sessions_card_merged_request_ignores_a_stale_problem() {
    let mut rig = rig_with_requests(1);
    let id = rig
        .harness
        .state()
        .app()
        .session
        .session_id
        .clone()
        .expect("the session");
    rig.harness
        .state_mut()
        .app_mut()
        .sidebar
        .request_problems
        .insert(
            ("github.com".to_string(), "acme/app".to_string(), 1),
            codemason_storage::RequestProblem {
                conflict: false,
                ci_failed: true,
            },
        );
    rig.harness.run();
    let app = rig.harness.state().app();
    assert_eq!(
        codemason_gui::panels::sessions::request_landing(app, &id),
        codemason_gui::panels::sessions::RequestLanding::Clean,
        "a merged request keeps no stale CI failure"
    );

    let row = rig.harness.get_by_label(&rig.title).rect();
    rig.harness.hover_at(row.center());
    rig.harness.run_steps(60);
    let wanted = entry_label(1);
    let entry = rig.harness.get_by_label_contains(&wanted);
    let label = entry
        .accesskit_node()
        .label()
        .unwrap_or_default()
        .to_string();
    assert!(
        !label.contains("cannot land"),
        "a merged request must not read as unable to land: {label}"
    );
}
