//! The Tasks and Memory panes draw their rows as Material cards
//! (`codemason_gui::panels::item_card`): an outlined surface per row, a state
//! badge and the row's facts on its first line, its name in the window's bold
//! proportional type, and the facts that qualify it under it.
//!
//! The tests read the frame the way the window draws it - the painted galleys
//! and their fonts, the card rectangles accesskit publishes, and the colours
//! the cards are filled and inked with - so a regression to a monospace column
//! of padded words, or to one flat list without cards, fails here.

#[path = "support/mod.rs"]
mod support;
#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::app::App;
use codemason_gui::fonts::BOLD_FAMILY;
use codemason_gui::palette::{Palette, rgb};
use codemason_gui::panels::memory::{DELETE, EDIT, memory_ui};
use codemason_gui::panels::tasks::tasks_ui;
use egui::FontFamily;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The painted text of the last frame, as `(text, font, colour)`.
fn painted(output: &egui::FullOutput) -> Vec<(String, egui::FontId, egui::Color32)> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => {
                let format = &text.galley.job.sections.first()?.format;
                Some((
                    text.galley.job.text.clone(),
                    format.font_id.clone(),
                    format.color,
                ))
            }
            _ => None,
        })
        .collect()
}

/// The font the last frame painted `text` in.
fn painted_font(output: &egui::FullOutput, text: &str) -> egui::FontId {
    painted(output)
        .into_iter()
        .find(|(painted, _, _)| painted == text)
        .unwrap_or_else(|| panic!("{text} was not painted"))
        .1
}

/// The colour the last frame painted `text` in.
fn painted_colour(output: &egui::FullOutput, text: &str) -> egui::Color32 {
    painted(output)
        .into_iter()
        .find(|(painted, _, _)| painted == text)
        .unwrap_or_else(|| panic!("{text} was not painted"))
        .2
}

/// Whether the last frame painted `text` at all.
fn was_painted(output: &egui::FullOutput, text: &str) -> bool {
    painted(output)
        .iter()
        .any(|(painted, _, _)| painted == text)
}

/// Whether the last frame cut `text` short with an ellipsis, or drew it whole.
///
/// A cut galley keeps its whole text in `job.text` and only lays out the part
/// that fits, so the two cases are told apart by `elided`, not by the text.
fn was_cut(output: &egui::FullOutput, text: &str) -> Vec<bool> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => Some(shape.galley.elided),
            _ => None,
        })
        .collect()
}

/// Whether the last frame drew the whole of `text`, uncut, somewhere.
fn was_whole(output: &egui::FullOutput, text: &str) -> bool {
    was_cut(output, text).iter().any(|elided| !elided)
}

/// A stored session id, so the Tasks pane has a session whose rows it lists.
const SESSION: &str = "session-under-test";

/// An App with one stored task per `(title, status, active form)`.
fn app_with_tasks(tasks: &[(&str, &str, &str)]) -> App {
    let mut app = support::make_app();
    let dir = app.cwd_path.display().to_string();
    app.storage
        .create_session(SESSION, &dir)
        .expect("store session");
    app.session.session_id = Some(SESSION.to_string());
    for (index, (title, status, active)) in tasks.iter().enumerate() {
        let active = (!active.is_empty()).then_some(*active);
        app.storage
            .create_task(
                &format!("t-{index}"),
                SESSION,
                title,
                "",
                status,
                active,
                None,
                "{}",
                &[],
            )
            .expect("store task");
    }
    app
}

/// An App with one pending task titled `Write the parser`, owned by `owner`.
fn app_with_task_owned_by(owner: &str) -> App {
    let mut app = support::make_app();
    let dir = app.cwd_path.display().to_string();
    app.storage
        .create_session(SESSION, &dir)
        .expect("store session");
    app.session.session_id = Some(SESSION.to_string());
    app.storage
        .create_task(
            "t-0",
            SESSION,
            "Write the parser",
            "",
            "pending",
            None,
            Some(owner),
            "{}",
            &[],
        )
        .expect("store task");
    app
}

/// Store a memory of `category`, with the tags and source the pane lists.
fn remember(app: &App, content: &str, category: &str, tags: &[&str]) -> i64 {
    let dir = app.cwd_path.display().to_string();
    let tags: Vec<String> = tags.iter().map(|tag| (*tag).to_string()).collect();
    app.storage
        .create_memory(
            content,
            category,
            "the agent",
            0.9,
            &dir,
            &app.storage.memory_scope(&app.cwd_path).project_id,
            "",
            &tags,
        )
        .expect("store memory")
}

/// Draw `panel` over `app` with the window's fonts installed, then run
/// `check` against the harness that drew it.
///
/// The harness borrows `app`, so it cannot be returned from here: every
/// assertion about the drawing is made inside `check`.
fn draw<R>(
    app: &mut App,
    panel: impl Fn(&mut egui::Ui, &mut App, &Palette) + 'static,
    check: impl FnOnce(&mut Harness<'_, ()>) -> R,
) -> R {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(360.0, 640.0))
        .build_ui(move |ui| panel(ui, app, &palette));
    harness.run();
    check(&mut harness)
}

/// Draw the Memory panel over `app`, which the harness keeps as its state, so
/// a test can change the App between frames.
fn draw_stateful(app: App, check: impl FnOnce(&mut Harness<'static, App>)) {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(360.0, 640.0))
        .build_ui_state(move |ui, app: &mut App| memory_ui(ui, app, &palette), app);
    harness.run();
    check(&mut harness);
}

/// Right-click on `pos`: press the secondary button, then release it a frame
/// later. egui only registers a click when the release lands within its click
/// window of the press, so the gap between the two is one step, not several.
fn right_click(harness: &mut Harness<'static, App>, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.run();
    harness.input_mut().events.push(button(true));
    harness.step();
    harness.input_mut().events.push(button(false));
    harness.run();
}

#[test]
fn test_task_card_names_itself_with_its_state_and_title() {
    let mut app = app_with_tasks(&[
        ("Write the parser", "pending", ""),
        ("Ship the release", "completed", ""),
    ]);
    draw(&mut app, tasks_ui, |harness| {
        // The pane is one list of cards, and each card is one item whose name
        // is its state badge followed by its title.
        let card = harness.get_by_label_contains("To do, Write the parser");
        assert_eq!(card.accesskit_node().role(), Role::ListItem);
        harness.get_by_label_contains("Done, Ship the release");
    });
}

#[test]
fn test_task_card_draws_its_state_as_a_badge_and_its_title_as_body_type() {
    let mut app = app_with_tasks(&[("Write the parser", "pending", "")]);
    draw(&mut app, tasks_ui, |harness| {
        let output = harness.output();
        // The state is its own painted pill, not a word padded into a column in
        // front of the title.
        assert!(
            was_painted(output, "To do"),
            "the state badge was not painted"
        );
        // The title is the window's bold proportional body type, as a Material
        // card's headline is, rather than the monospace grid the pane drew, and
        // it is set larger than the badge's caption beside it.
        let title = painted_font(output, "Write the parser");
        assert_eq!(
            title.family,
            FontFamily::Name(BOLD_FAMILY.into()),
            "the task title is not in the bold UI family"
        );
        assert!(
            title.size > painted_font(output, "To do").size,
            "the task title is not larger than the badge's caption: {:?}",
            title.size
        );
    });
}

#[test]
fn test_task_cards_are_laid_out_as_cards_with_room_between_them() {
    let mut app = app_with_tasks(&[
        ("Write the parser", "pending", ""),
        ("Ship the release", "in_progress", "Shipping the release"),
        ("Update the docs", "pending", ""),
    ]);
    draw(&mut app, tasks_ui, |harness| {
        let first = harness.get_by_label_contains("Write the parser").rect();
        let second = harness.get_by_label_contains("Ship the release").rect();
        let third = harness.get_by_label_contains("Update the docs").rect();
        // A card reserves card-sized room: two insets and its first line at
        // least, where a plain row of text was one line high.
        let least = 2.0 * f32::from(codemason_gui::material::card::PADDING);
        assert!(
            first.height() >= least,
            "the card is not card-sized: {first:?}"
        );
        // The cards are stacked in order, the active task first, each starting
        // below the one before
        // and never overlapping it: the height each reserves is the room it
        // draws in.
        assert!(
            second.bottom() <= first.top() && first.bottom() <= third.top(),
            "cards overlap or are out of order: {first:?} {second:?} {third:?}"
        );
        // A task in progress has its active form under its title.
        assert!(was_painted(harness.output(), "-> Shipping the release"));
    });
}

#[test]
fn test_task_card_paints_its_title_when_its_facts_are_cut() {
    // An owner's name longer than the room beside the badge is cut with an
    // ellipsis. The title is a different block on the card, so it is drawn
    // whatever happened to the first line: a card whose facts did not fit used
    // to be left with an empty headline line.
    let owner = "the release-engineering rotation that owns the parser rewrite, \
                the release that ships it, and every backport cut from the \
                release branch";
    let mut app = app_with_task_owned_by(owner);
    draw(&mut app, tasks_ui, |harness| {
        let output = harness.output();
        assert!(
            was_cut(output, &format!("#1 - {owner}")).contains(&true),
            "the owner name was not cut, so the test proves nothing"
        );
        assert!(
            was_painted(output, "Write the parser"),
            "the title was dropped because the facts beside it were cut"
        );
    });
}

#[test]
fn test_memory_card_draws_its_content_as_body_text_over_its_tags() {
    let mut app = app_with_tasks(&[]);
    remember(&app, "uses nextest for tests", "fact", &["testing"]);
    draw(&mut app, memory_ui, |harness| {
        let output = harness.output();
        // The category is a badge and the content is the card's body text, in
        // the window's proportional body type - not a monospace line of padded
        // fields.
        assert!(
            was_painted(output, "Fact"),
            "the category badge was not painted"
        );
        let body = painted_font(output, "uses nextest for tests");
        assert_eq!(body.family, FontFamily::Proportional);
        // The facts under the content are supporting text: smaller than the
        // body.
        let tags = painted_font(output, "tags: testing");
        assert!(
            tags.size < body.size,
            "the supporting text is not smaller than the body: {tags:?} vs {body:?}"
        );
        // The id, confidence and size ride at the right edge of the badge line.
        assert!(was_painted(output, "#1 - 0.90 - 22 B"));
    });
}

#[test]
fn test_selected_memory_card_leaves_its_badge_visible() {
    // A `preference` memory is the only one, so the cursor is on it: the card
    // is filled with `secondary_container`, and nothing else on it may be. A
    // badge drawn in the `Secondary` tone fills with that same role and would
    // vanish into the card under it.
    let mut app = app_with_tasks(&[]);
    remember(&app, "prefers tabs", "preference", &["style"]);
    let palette = support_material::palette();
    draw(&mut app, memory_ui, |harness| {
        let selection = rgb(palette.m3.secondary_container);
        let filled: Vec<egui::Rect> = harness
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == selection => Some(rect.rect),
                _ => None,
            })
            .collect();
        assert_eq!(
            filled.len(),
            1,
            "something beside the card is filled with the selection role: {filled:?}"
        );
        assert!(was_painted(harness.output(), "Preference"));
    });
}

#[test]
fn test_memory_card_under_the_cursor_takes_the_selection_roles() {
    let mut app = app_with_tasks(&[]);
    remember(&app, "uses nextest for tests", "fact", &["testing"]);
    remember(&app, "prefers tabs", "preference", &["style"]);
    let palette = support_material::palette();
    draw(&mut app, memory_ui, |harness| {
        let output = harness.output();
        // The cache is ordered by category then id, so `fact` is the first card
        // and the cursor starts there: it is filled with `secondary_container`
        // and its content takes `on_secondary_container`, as a selected list
        // item does.
        let selected = rgb(palette.m3.secondary_container);
        assert!(
            output.shapes.iter().any(|clipped| matches!(
                &clipped.shape,
                egui::Shape::Rect(rect) if rect.fill == selected
            )),
            "the selected card was not filled with secondary_container"
        );
        assert_eq!(
            painted_colour(output, "uses nextest for tests"),
            rgb(palette.m3.on_secondary_container),
        );
        // The card the cursor is not on keeps the surface's own roles.
        assert_eq!(
            painted_colour(output, "prefers tabs"),
            rgb(palette.m3.on_surface)
        );
    });
}

#[test]
fn test_selected_memory_card_draws_its_supporting_lines_in_its_own_ink() {
    // The cursor is on the only memory, so its card is filled with
    // `secondary_container`. `on_surface_variant` is not checked against that
    // fill, and neither is the tertiary accent the tags take, so every line
    // under the content takes the ink that card's own text takes.
    let mut app = app_with_tasks(&[]);
    remember(&app, "prefers tabs", "preference", &["style"]);
    let palette = support_material::palette();
    draw(&mut app, memory_ui, |harness| {
        let ink = rgb(palette.m3.on_secondary_container);
        let output = harness.output();
        assert_eq!(
            painted_colour(output, "tags: style"),
            ink,
            "the selected card's tags are not in the ink its fill is checked \
             against"
        );
        assert_eq!(
            painted_colour(output, "source: the agent"),
            ink,
            "the selected card's source is not in the ink its fill is checked \
             against"
        );
        assert_ne!(ink, rgb(palette.m3.on_surface_variant));
    });
}

#[test]
fn test_memory_card_gives_back_a_cut_supporting_line_on_hover() {
    // A tag list wider than the pane is cut with an ellipsis. The supporting
    // lines are not the row's name, but their whole text still has to be
    // recoverable: the card's tooltip carries every line it had to cut, not
    // only the first.
    let tags = [
        "testing",
        "nextest",
        "cargo",
        "rust",
        "performance",
        "ci",
        "coverage",
        "profiling",
        "benchmarks",
        "release",
        "toolchain",
        "formatting",
        "linting",
        "guards",
        "security",
        "audits",
        "dependencies",
        "packaging",
    ];
    let mut app = app_with_tasks(&[]);
    remember(&app, "prefers tabs", "preference", &tags);
    // The pane lists a memory's tags in their own order, not the order they were
    // stored in.
    let mut ordered = tags.to_vec();
    ordered.sort_unstable();
    let whole = format!("tags: {}", ordered.join(", "));
    draw(&mut app, memory_ui, |harness| {
        assert!(
            was_cut(harness.output(), &whole).contains(&true),
            "the tags line was not cut, so the test proves nothing"
        );
        let card = harness.get_by_label_contains("prefers tabs").rect();
        harness.hover_at(card.center());
        harness.run();
        assert!(
            was_whole(harness.output(), &whole),
            "hovering the card did not give the cut tags line back"
        );
    });
}

#[test]
fn test_memory_card_menu_asks_to_delete_that_card() {
    // A right-click on a card offers `Edit` and `Delete`, and the menu belongs
    // to the card it was opened on: choosing `Delete` asks about that memory,
    // not about the one the cursor happens to be on, and nothing leaves the
    // store until the question is answered.
    let app = app_with_tasks(&[]);
    let fact = remember(&app, "uses nextest for tests", "fact", &["testing"]);
    let preference = remember(&app, "prefers tabs", "preference", &["style"]);
    draw_stateful(app, |harness| {
        // The cache is ordered by category then id, so the `fact` memory is the
        // first card and the cursor starts on it; the menu is opened on the
        // `preference` card below it.
        let card = harness.get_by_label_contains("prefers tabs").rect();
        right_click(harness, card.center());

        let item = harness.get_by_role_and_label(Role::MenuItem, DELETE);
        assert_eq!(
            harness.query_all_by_role(Role::MenuItem).count(),
            2,
            "the card's menu holds Edit and Delete"
        );
        harness.get_by_role_and_label(Role::MenuItem, EDIT);
        // The menu is a context menu: it opens at the pointer it was asked
        // from, so it belongs to the card under that pointer.
        assert!(
            item.rect().expand(12.0).contains(card.center()),
            "the menu did not open at the pointer it was asked from: item {:?} at {:?}",
            item.rect(),
            card.center()
        );
        assert!(
            harness.state().pending_memory_delete.is_none(),
            "opening the menu arms nothing"
        );

        harness
            .get_by_role_and_label(Role::MenuItem, DELETE)
            .click();
        harness.run();

        let pending = harness
            .state()
            .pending_memory_delete
            .as_ref()
            .expect("choosing Delete asks before it deletes");
        assert_eq!(
            pending.id, preference,
            "the question names the card the menu was opened on"
        );
        assert_ne!(pending.id, fact, "the question names the cursor's memory");
        assert!(
            pending.preview.contains("prefers tabs"),
            "the question does not show the memory's content: {}",
            pending.preview
        );
        assert!(
            harness
                .state()
                .storage
                .get_memory(preference)
                .expect("read")
                .is_some(),
            "asking deletes nothing"
        );
    });
}

#[test]
fn test_memory_card_menu_stays_with_its_memory_when_the_list_refreshes() {
    // A memory forgotten elsewhere while a card's menu is open makes every card
    // below it inherit the place of the one before. The menu belongs to the
    // memory it was opened on, so its Delete must still ask about that memory
    // rather than about the card that took its position in the list.
    let app = app_with_tasks(&[]);
    let alpha = remember(&app, "alpha memory", "fact", &[]);
    remember(&app, "beta memory", "fact", &[]);
    let gamma = remember(&app, "gamma memory", "fact", &[]);
    let delta = remember(&app, "delta memory", "fact", &[]);
    draw_stateful(app, |harness| {
        // One category ordered by id, so the menu is opened on the third card
        // and `delta`'s card sits in the position it will inherit.
        let card = harness.get_by_label_contains("gamma memory").rect();
        right_click(harness, card.center());
        harness.get_by_role_and_label(Role::MenuItem, DELETE);

        // Forget the first memory, as a tool call or another turn would, then
        // let the pane re-read the list: `gamma`'s card moves up to where
        // `beta`'s was, and `delta`'s card takes the position the menu was
        // opened in.
        harness
            .state_mut()
            .storage
            .delete_memory(alpha)
            .expect("forget the first memory");
        harness.state_mut().memory_cache_dirty = true;
        harness.run();

        assert_eq!(
            harness.query_all_by_role(Role::MenuItem).count(),
            2,
            "the refresh did not hand the open menu to a second card"
        );
        harness
            .get_by_role_and_label(Role::MenuItem, DELETE)
            .click();
        harness.run();

        let pending = harness
            .state()
            .pending_memory_delete
            .as_ref()
            .expect("choosing Delete asks before it deletes");
        assert_eq!(
            pending.id, gamma,
            "the question names the memory the menu was opened on"
        );
        assert_ne!(
            pending.id, delta,
            "the question names the memory that took the card's position"
        );
        assert!(
            pending.preview.contains("gamma memory"),
            "the question does not show the memory's content: {}",
            pending.preview
        );
    });
}

#[test]
fn test_memory_panel_follows_the_apps_scroll_offset() {
    // Twenty memories in a pane that shows the first few: app-core counts the
    // Ctrl+PageUp/PageDown offset in lines, and the pane nudges its scroll
    // area by one line's height for each, so the cards move up.
    let app = app_with_tasks(&[]);
    for index in 0..20 {
        remember(&app, &format!("memory number {index}"), "fact", &[]);
    }
    draw_stateful(app, |harness| {
        let before = harness.get_by_label_contains("memory number 0").rect();
        harness.state_mut().memory_scroll_offset = 5;
        harness.run();
        let after = harness.get_by_label_contains("memory number 0").rect();
        assert!(
            after.top() < before.top(),
            "the pane did not follow the offset: {before:?} then {after:?}"
        );
    });
}

#[test]
fn test_memory_panel_keeps_the_cursor_in_view() {
    // The last of twenty memories starts below the pane; moving the cursor to
    // it (as Up/Down do) scrolls it into view.
    let app = app_with_tasks(&[]);
    for index in 0..20 {
        remember(&app, &format!("memory number {index}"), "fact", &[]);
    }
    draw_stateful(app, |harness| {
        let pane = harness.ctx.input(|input| input.viewport_rect());
        let before = harness.get_by_label_contains("memory number 19").rect();
        assert!(
            before.top() > pane.bottom(),
            "the last card starts on screen, so the test proves nothing: {before:?}"
        );
        harness.state_mut().memory_cursor = 19;
        harness.run();
        let after = harness.get_by_label_contains("memory number 19").rect();
        assert!(
            after.top() >= pane.top() && after.bottom() <= pane.bottom(),
            "the cursor's card was not scrolled into view: {after:?} in {pane:?}"
        );
    });
}

/// An App with a finished, a blocked, a pending and an active task, stored in
/// that order. The blocked one waits on the finished and the pending one.
fn app_with_a_blocked_task() -> App {
    let app = app_with_tasks(&[("Read the spec", "completed", "")]);
    for (id, title, status, blocked_by) in [
        ("t-1", "Ship it", "pending", vec!["t-0", "t-2"]),
        ("t-2", "Write the docs", "pending", vec![]),
        ("t-3", "Fix the parser", "in_progress", vec![]),
    ] {
        let blocked_by: Vec<String> = blocked_by.into_iter().map(str::to_string).collect();
        app.storage
            .create_task(
                id,
                SESSION,
                title,
                "",
                status,
                None,
                None,
                "{}",
                &blocked_by,
            )
            .expect("store task");
    }
    app
}

#[test]
fn test_tasks_panel_lists_the_active_task_first_and_the_finished_last() {
    let mut app = app_with_a_blocked_task();
    draw(&mut app, tasks_ui, |harness| {
        let tops = [
            "Fix the parser",
            "Ship it",
            "Write the docs",
            "Read the spec",
        ]
        .map(|title| harness.get_by_label_contains(title).rect().top());
        assert!(tops.is_sorted(), "active, blocked, to do, done: {tops:?}");
        harness.get_by_label("1 of 4 done");
    });
}

#[test]
fn test_tasks_panel_numbers_its_cards_and_names_the_open_blocker() {
    let mut app = app_with_a_blocked_task();
    draw(&mut app, tasks_ui, |harness| {
        for number in ["#1", "#2", "#3", "#4"] {
            assert!(was_painted(harness.output(), number), "{number}");
        }
        // The finished dependency no longer holds it up, so it is not named.
        assert!(was_painted(
            harness.output(),
            "Blocked by #3 Write the docs"
        ));
    });
}

#[test]
fn test_tasks_panel_opens_at_its_first_card_and_follows_the_scroll_keys() {
    // More tasks than the pane shows. It used to open at the newest card,
    // which is the end of the list the active task is now at the top of.
    let mut tasks = vec![("Older task", "completed", ""); 20];
    tasks.push(("The active task", "in_progress", ""));
    let app = app_with_tasks(&tasks);
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(360.0, 640.0))
        .build_ui_state(move |ui, app: &mut App| tasks_ui(ui, app, &palette), app);
    harness.run();
    let top = |harness: &Harness<'static, App>| {
        harness
            .get_by_label_contains("The active task")
            .rect()
            .top()
    };
    let before = top(&harness);
    assert!((0.0..200.0).contains(&before), "not at the top: {before}");
    harness.state_mut().tasks_scroll_offset = 5;
    harness.run();
    assert!(top(&harness) < before, "the offset did not scroll the list");
}
