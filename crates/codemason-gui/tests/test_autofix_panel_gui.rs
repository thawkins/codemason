//! The Auto-fix panel's requests as the pane draws them
//! (`codemason_gui::panels::autofix`): each request is a link that opens its
//! page in the browser, and the rows are sectioned by the project their
//! session belongs to.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::{
    AUTOFIX_LABEL, AUTOMERGE_FACT, CARD_HEIGHT, CHECK_NOW, EMPTY_TEXT, NO_WAKEUPS, REMOVE,
    WAKEUPS_LABEL,
};
use codemason_storage::{DedupScope, SessionRequest, Storage};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window over an App with the Auto-fix pane in front.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
}

/// A request `number` of `session` in `repo`, open, on GitHub, titled `title`.
fn request_titled(session: &str, repo: &str, number: u64, title: &str) -> SessionRequest {
    SessionRequest {
        session_id: session.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: repo.to_string(),
        number,
        title: title.to_string(),
        web_url: format!("https://github.com/{repo}/pull/{number}"),
        head_branch: format!("fix/{number}"),
        state: "open".to_string(),
    }
}

/// A request `number` of `session` in `repo`, open, on GitHub.
fn request(session: &str, repo: &str, number: u64) -> SessionRequest {
    request_titled(session, repo, number, &format!("Fix {number}"))
}

/// The text painted in the last frame, as `(text, rect)`.
fn painted_texts(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.job.text.clone(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect()
}

/// A scratch checkout named `name`: an empty directory with a `.git`
/// directory, so it is a project root of its own.
fn checkout(name: &str) -> String {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-gui-autofix-panel")
        .join(name);
    std::fs::create_dir_all(dir.join(".git")).expect("create scratch checkout");
    dir.display().to_string()
}

/// Bind `requests` to sessions in two projects, `alpha` then `beta`.
fn bind_all(storage: &Storage, requests: &[(String, String, SessionRequest)]) {
    for (session, directory, request) in requests {
        storage.create_session(session, directory).expect("session");
        storage.set_session_request(request).expect("bind");
        storage.set_session_autofix(session, true).expect("autofix");
    }
}

/// A shell over `app`.
fn rig_of(runtime: tokio::runtime::Runtime, app: App) -> Rig {
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    Rig {
        _runtime: runtime,
        harness,
    }
}

/// A window whose Auto-fix pane lists two requests in `alpha` and one in
/// `beta`.
fn rig() -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("alpha");
    let beta = checkout("beta");
    bind_all(
        &app.storage,
        &[
            (
                "s-a1".to_string(),
                alpha.clone(),
                request("s-a1", "acme/app", 1),
            ),
            ("s-b".to_string(), beta, request("s-b", "acme/lib", 2)),
            ("s-a2".to_string(), alpha, request("s-a2", "acme/app", 3)),
        ],
    );
    // The browser launch is recorded rather than spawned, so a click is
    // observable without opening a page in the test process.
    app.sidebar.launch_log = Some(Vec::new());
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    // The first frames build the dock's left column and front the Auto-fix tab.
    rig.harness.run_steps(3);
    rig
}

#[test]
fn test_autofix_panel_rows_open_the_request_in_a_browser() {
    let mut rig = rig();
    // The panel's list holds the requests.
    rig.harness.get_by_role_and_label(Role::List, AUTOFIX_LABEL);
    // A row is a link, not a static list entry, so assistive technology
    // hears it as something that goes somewhere; its name carries the mode.
    let row = rig.harness.get_by_label_contains("PR #1 - Fix 1");
    assert_eq!(row.accesskit_node().role(), Role::Link);
    assert!(
        row.accesskit_node()
            .label()
            .unwrap_or_default()
            .contains("on"),
        "the row names its Auto-fix mode"
    );
    row.click();
    rig.harness.run();
    let log = rig
        .harness
        .state()
        .app()
        .sidebar
        .launch_log
        .clone()
        .expect("the launch log");
    assert_eq!(log.len(), 1, "one click opens one page");
    assert_eq!(log[0].args, ["https://github.com/acme/app/pull/1"]);
}

#[test]
fn test_autofix_panel_sections_its_rows_by_project() {
    let rig = rig();
    // Each project heads its own rows, naming how many are listed under it.
    let alpha = rig.harness.get_by_label("alpha (2)").rect();
    let beta = rig.harness.get_by_label("beta (1)").rect();
    assert!(alpha.top() < beta.top(), "the projects are in name order");
    let in_alpha = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    let in_beta = rig.harness.get_by_label_contains("PR #2 - Fix 2").rect();
    assert!(
        in_alpha.top() > alpha.top() && in_alpha.top() < beta.top(),
        "alpha's request sits under alpha's heading"
    );
    assert!(
        in_beta.top() > beta.top(),
        "beta's request sits under beta's heading"
    );
}

#[test]
fn test_autofix_panel_draws_no_links_when_nothing_is_watched() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.set_autofix_panel_shown(true);
    let rig = rig_of(runtime, app);
    rig.harness.get_by_label_contains(EMPTY_TEXT);
    assert_eq!(
        rig.harness.query_all_by_role(Role::Link).count(),
        0,
        "an empty panel has no request to open"
    );
    assert!(
        rig.harness.query_by_label(CHECK_NOW).is_none(),
        "a scan is offered only once there is a request to poll"
    );
}

#[test]
fn test_autofix_panel_entry_second_line_describes_the_link_without_repeating_it() {
    // The entry is one link and one supporting line. The supporting line is
    // the link's description, so the row keeps one name and one action, and
    // it carries only what the first line does not: the first line already
    // says the request's title and its Auto-fix mode, so the second line adds
    // where the request is and nothing the reader has just read.
    let rig = rig();
    let row = rig.harness.get_by_label_contains("PR #1 - Fix 1");
    let label = row.accesskit_node().label().unwrap_or_default();
    let description = row.accesskit_node().description().unwrap_or_default();
    assert!(
        description.contains("github.com/acme/app - fix/1"),
        "the supporting line says where the request is: {description}"
    );
    assert!(
        !description.contains("Fix 1"),
        "the supporting line does not repeat the title: {description}"
    );
    assert!(
        !description.contains("waiting on you"),
        "a request Auto-fix runs is not waiting on anyone: {description}"
    );
    assert!(
        label.contains("PR #1 - Fix 1"),
        "the name is the first line"
    );
}

#[test]
fn test_autofix_panel_supporting_line_is_painted_not_a_second_announcement() {
    // The supporting line's words are the link's description. Painting it as
    // a label as well would put the same text in the accessibility tree twice,
    // and browse navigation would read every request's details out a second
    // time after the link.
    let rig = rig();
    // Every request on the pane, not just one: the duplicate would be the
    // panel's own rule, so one request escaping it is one too many.
    let details = rig
        .harness
        .state()
        .app()
        .autofix_panel
        .rows
        .iter()
        .map(|row| format!("{} - {}", row.repo, row.branch))
        .collect::<Vec<_>>();
    assert_eq!(details.len(), 3, "the pane lists all three requests");
    for detail in &details {
        assert_eq!(
            rig.harness.query_all_by_label_contains(detail).count(),
            0,
            "{detail} is announced once, as its link's description"
        );
    }
    // Nothing is lost: the details are still painted under their headline, and
    // still reach a screen reader as the link's description.
    let texts = painted_texts(rig.harness.output());
    for detail in &details {
        assert!(
            texts.iter().any(|(text, _)| text.starts_with(detail)),
            "{detail} is painted"
        );
    }
    let row = rig.harness.get_by_label_contains("PR #1 - Fix 1");
    assert!(
        row.accesskit_node()
            .description()
            .unwrap_or_default()
            .contains(&details[0]),
        "the painted line is the link's description"
    );
}

#[test]
fn test_autofix_panel_paused_entry_keeps_the_mode_in_its_badge() {
    // The card's status line carries the mode as a badge and the word alone;
    // what it *means* leads the card's supporting line, which has the card's
    // width. Spelling it out in the badge - `paused (waiting on you)` - would
    // make the badge wider than the card and push it over the label beside it.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("paused-alpha");
    bind_all(
        &app.storage,
        &[(
            "s-paused".to_string(),
            alpha,
            request("s-paused", "acme/app", 7),
        )],
    );
    // Paused after too many tries: waiting on the reader, not doing anything.
    app.storage
        .set_autofix_paused("s-paused", true)
        .expect("pause the request");
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    let row = rig.harness.get_by_label_contains("PR #7 - Fix 7");
    let label = row.accesskit_node().label().unwrap_or_default();
    let description = row.accesskit_node().description().unwrap_or_default();
    assert!(label.contains("paused"), "the card says the mode: {label}");
    assert!(
        !label.contains("waiting on you"),
        "the card holds the mode alone, never an explanation: {label}"
    );
    assert!(
        description.starts_with("waiting on you"),
        "the explanation leads the card's description: {description}"
    );
}

#[test]
fn test_autofix_panel_card_layout_keeps_the_mode_off_a_long_title() {
    // The layout the card exists to fix: the badge sits at the card's right
    // edge on the *status* line, beside the request's label, so the title has
    // the card's whole width on the line below it. Neither the label nor a
    // long title can run under the badge, whatever their length.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("paused-long-title");
    // A title far wider than the narrow pane, so it is cut at the card's edge.
    let title = "Repair the connector catalogue's pagination and its retry budget";
    bind_all(
        &app.storage,
        &[(
            "s-paused-long".to_string(),
            alpha,
            request_titled("s-paused-long", "acme/app", 7, title),
        )],
    );
    app.storage
        .set_autofix_paused("s-paused-long", true)
        .expect("pause the request");
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    // The card is the one link on the pane.
    let card = rig.harness.get_by_label_contains("PR #7 - Repair").rect();
    let texts = painted_texts(rig.harness.output());
    // Only the card's own lines: the section heading above it also starts with
    // a word the card repeats (`paused-long-title (1)`).
    let rect_of = |prefix: &str| {
        texts
            .iter()
            .find(|(text, rect)| text.starts_with(prefix) && card.contains_rect(*rect))
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("{prefix} is painted in the card"))
    };
    let label = rect_of("PR #7");
    let mode = rect_of("paused");
    let headline = rect_of("Repair the connector");
    // The badge is on the status line, to the right of the label.
    assert!(
        label.right() <= mode.left(),
        "the mode badge {mode:?} starts where the label {label:?} ends"
    );
    assert!(
        (label.top() - mode.top()).abs() < mode.height(),
        "the badge sits on the label's line"
    );
    // The title has the line under the status line and the card's full width.
    assert!(
        headline.top() >= mode.bottom(),
        "the title {headline:?} is under the status line {mode:?}"
    );
    assert!(
        headline.left() <= label.left() + 0.5,
        "the title starts at the card's inset, not indented past it: {headline:?}"
    );
    assert!(
        headline.right() <= card.right() + 0.5,
        "the title {headline:?} is cut inside the card {card:?}"
    );
    // The card is a real surface: it is taller than one line and the painted
    // lines sit inside it.
    assert!(
        card.height() > 3.0 * mode.height(),
        "the card is a multi-line surface: {card:?}"
    );
    // It is exactly the tallest card, the one with every line it can have: a
    // paused request with no title would be shorter, so this card pins the
    // height `CARD_HEIGHT` claims. `SCROLL_UNIT` is half of it, so a card
    // counted twice here would scroll a scan past the request it aimed at.
    assert!(
        (card.height() - CARD_HEIGHT).abs() < 0.5,
        "the card allocates CARD_HEIGHT ({CARD_HEIGHT}): {card:?}"
    );
    let badge_is_painted = texts
        .iter()
        .any(|(text, rect)| text.starts_with("paused") && card.contains_rect(*rect));
    assert!(badge_is_painted, "the badge is inside the card");
}

#[test]
fn test_autofix_panel_card_tooltip_reveals_a_cut_headline() {
    // A title too wide for the card is cut, so hovering must show it whole.
    // The card's *name* is the only place the full headline lives - the facts
    // that make up its description never repeat it - so the tooltip carries
    // the name and the description both.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("cut-headline");
    let title = "Repair the connector catalogue's pagination and its retry budget";
    bind_all(
        &app.storage,
        &[(
            "s-cut".to_string(),
            alpha,
            request_titled("s-cut", "acme/app", 7, title),
        )],
    );
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    let full = format!("PR #7 - {title}");
    let location = "github.com/acme/app - fix/7";
    // Before hovering there is no tooltip: the card's own lines are painted
    // apart (its label, its cut title), so nothing carries the two together.
    let tooltip = |rig: &Rig| {
        painted_texts(rig.harness.output())
            .into_iter()
            .map(|(text, _)| text)
            .find(|text| text.starts_with(&full) && text.contains(location))
    };
    assert_eq!(tooltip(&rig), None, "the card opens no tooltip at rest");
    let card = rig.harness.get_by_label_contains("PR #7 - Repair").rect();
    rig.harness.hover_at(card.center());
    // Rest on the card past the tooltip delay.
    rig.harness.run_steps(60);
    let shown = tooltip(&rig).expect("hovering the cut card reveals its headline");
    assert!(
        shown.starts_with(&full),
        "the tooltip leads with the whole headline: {shown}"
    );
    assert!(
        shown.contains(location),
        "the tooltip keeps the card's facts too: {shown}"
    );
}

#[test]
fn test_autofix_panel_header_is_three_named_strips_that_fit_the_pane() {
    // The header used to be one long sentence (`Watcher running - last poll
    // .. - every 60s - pauses after 3 - last poll: 2 watched, 1 triggered`),
    // which wrapped over ragged lines in the narrow pane. It is now three
    // named strips, each of which fits the pane's width.
    let rig = rig();
    let list = rig.harness.get_by_role_and_label(Role::List, AUTOFIX_LABEL);
    let pane = list.rect();
    for caption in ["Watcher", "Last poll", "Requests"] {
        let strip = rig.harness.get_by_label(caption);
        assert!(
            strip.rect().right() <= pane.right() + 0.5,
            "{caption} stays inside the pane"
        );
        assert!(
            strip.rect().top() >= pane.top() - 0.5 && strip.rect().bottom() <= pane.bottom() + 0.5,
            "{caption} stays inside the pane vertically"
        );
    }
    // The strips are three rows, not one sentence: each starts below the one
    // before it.
    let watcher = rig.harness.get_by_label("Watcher").rect();
    let poll = rig.harness.get_by_label("Last poll").rect();
    let requests = rig.harness.get_by_label("Requests").rect();
    assert!(
        watcher.top() < poll.top(),
        "the poll strip is under the state"
    );
    assert!(poll.top() < requests.top(), "the counts are under the poll");
}

#[test]
fn test_autofix_panel_check_now_is_withheld_when_no_request_can_be_polled() {
    // The watcher reads `autofix_watch_list`, which skips a paused, archived,
    // merged or closed binding. A pane holding only those would offer a scan
    // that polls nothing and then report it as done, so the button follows
    // what can be polled, not what is listed; the counts strip still describes
    // the rows there are.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("paused-check-now");
    bind_all(
        &app.storage,
        &[(
            "s-paused-scan".to_string(),
            alpha,
            request("s-paused-scan", "acme/app", 9),
        )],
    );
    app.storage
        .set_autofix_paused("s-paused-scan", true)
        .expect("pause the request");
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    // The paused request is listed, and its count strip is drawn...
    rig.harness.get_by_label_contains("PR #9 - Fix 9");
    rig.harness.get_by_label("Requests");
    // ...but there is nothing for a scan to poll.
    assert!(
        rig.harness.query_by_label(CHECK_NOW).is_none(),
        "a scan is withheld while every listed request is skipped by the watcher"
    );
}

#[test]
fn test_autofix_panel_check_now_sits_under_the_last_poll_and_scans_on_click() {
    // **Check now** polls the watched requests at once instead of waiting for
    // the watcher's next scheduled tick. It sits directly under the last-poll
    // strip, in the pane, and presses into a scan request.
    let mut rig = rig();
    let poll = rig.harness.get_by_label("Last poll").rect();
    let button = rig.harness.get_by_label(CHECK_NOW);
    let rect = button.rect();
    assert_eq!(button.accesskit_node().role(), Role::Button);
    assert!(
        rect.top() > poll.top(),
        "the button is under the last-poll strip"
    );
    assert!(
        rect.top() < rig.harness.get_by_label("Requests").rect().top(),
        "the button sits between the poll strip and the counts"
    );
    assert!(
        rect.right()
            <= rig
                .harness
                .get_by_role_and_label(Role::List, AUTOFIX_LABEL)
                .rect()
                .right(),
        "the button fits the pane's width"
    );
    // Nothing has started a watcher here, so the press starts one and asks it
    // for the scan; the status line says which happened.
    assert!(rig.harness.state().app().autofix_wake.is_none());
    button.click();
    rig.harness.run();
    let app = rig.harness.state().app();
    assert!(
        app.autofix_wake.is_some(),
        "the press leaves a watcher to perform the scan"
    );
    assert!(
        app.status
            .starts_with("autofix: checking the watched requests now"),
        "the status names the scan, got {:?}",
        app.status
    );
}

#[test]
fn test_autofix_panel_card_shows_auto_merge() {
    // A request that will be merged without asking says so on its card,
    // first among its facts so a narrow pane never cuts it away; one without
    // Auto-merge says nothing about it.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let dir = checkout("automerge");
    bind_all(
        &app.storage,
        &[
            (
                "s-m".to_string(),
                dir.clone(),
                request("s-m", "acme/app", 1),
            ),
            ("s-n".to_string(), dir, request("s-n", "acme/app", 2)),
        ],
    );
    assert!(app.storage.set_session_automerge("s-m", true).expect("on"));
    let mut app = app;
    app.sidebar.launch_log = Some(Vec::new());
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);

    let merged = rig.harness.get_by_label_contains("PR #1 - Fix 1");
    let description = merged.accesskit_node().description().unwrap_or_default();
    assert!(
        description.starts_with(AUTOMERGE_FACT),
        "the card leads with its Auto-merge indicator: {description}"
    );
    let plain = rig.harness.get_by_label_contains("PR #2 - Fix 2");
    let description = plain.accesskit_node().description().unwrap_or_default();
    assert!(!description.contains(AUTOMERGE_FACT), "{description}");
}

/// Right-click on `pos`: press the secondary button, then release it a frame
/// later. egui only registers a click when the release lands within its click
/// window of the press, so the gap between the two is one step, not several.
fn right_click(rig: &mut Rig, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    rig.harness.run();
    rig.harness.input_mut().events.push(button(true));
    rig.harness.step();
    rig.harness.input_mut().events.push(button(false));
    rig.harness.run();
}

#[test]
fn test_autofix_panel_card_menu_offers_only_remove() {
    // A card's menu is one verb. Remove is the panel's own word for
    // `/autofix unbind`: opening the page is what the card's click already
    // does, so repeating it here would offer nothing new.
    let mut rig = rig();
    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, card.center());

    let item = rig.harness.get_by_role_and_label(Role::MenuItem, REMOVE);
    assert_eq!(
        rig.harness.query_all_by_role(Role::MenuItem).count(),
        1,
        "the card's menu holds one item"
    );
    assert!(
        item.rect().top() >= card.top() - 1.0,
        "the menu opens at the card it belongs to"
    );
    assert!(
        rig.harness.state().app().row_action_confirm.is_none(),
        "opening the menu arms nothing"
    );
}

#[test]
fn test_autofix_panel_card_menu_opens_from_the_supporting_line_too() {
    // The card is a multi-line surface and every line is the request, so a
    // right-click near its lower edge - over a supporting line rather than
    // over the headline - is the same gesture on the same request. A menu hung
    // off the link's text alone would leave the rest of the card dead.
    let mut rig = rig();
    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    // On the card's last line, well below the title it leads with.
    let line = egui::pos2(card.center().x, card.bottom() - 4.0);
    assert!(
        line.y > card.center().y,
        "the point is below the card's first line: {card:?}"
    );
    right_click(&mut rig, line);
    rig.harness.get_by_role_and_label(Role::MenuItem, REMOVE);
}

#[test]
fn test_autofix_panel_card_menu_remove_asks_and_then_unbinds() {
    // Remove stops Auto-fix watching the request, so it asks first; the
    // confirming button then clears the binding and the card leaves the pane
    // in the same frame, and the request itself is untouched (nothing is
    // merged or closed).
    let mut rig = rig();
    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, card.center());
    rig.harness
        .get_by_role_and_label(Role::MenuItem, REMOVE)
        .click();
    rig.harness.run();

    {
        let app = rig.harness.state().app();
        assert!(
            app.row_action_confirm_open(),
            "Remove asks before it stops watching"
        );
        assert!(!app.row_action_confirm_is_yes(), "the default answer is No");
        let title = codemason_gui::dialogs::confirm::row_action_title(app).expect("a question");
        assert!(
            title.contains("PR #1"),
            "the question names the request: {title}"
        );
        assert!(
            app.storage.session_request("s-a1").expect("read").is_some(),
            "asking changes nothing"
        );
    }

    // The dialog's confirming button, not a keystroke: the GUI path a reader
    // takes. The menu closed when its item was chosen, so this label is the
    // dialog's alone.
    rig.harness.get_by_label(REMOVE).click();
    rig.harness.run_steps(3);

    let app = rig.harness.state().app();
    assert!(!app.row_action_confirm_open(), "the dialog is answered");
    assert!(
        app.storage.session_request("s-a1").expect("read").is_none(),
        "the request is no longer watched"
    );
    assert!(
        app.autofix_panel
            .rows
            .iter()
            .all(|row| row.session_id != "s-a1"),
        "its card has left the pane"
    );
    assert_eq!(
        app.autofix_panel.rows.len(),
        2,
        "the other two requests stay listed"
    );
    let log = app.sidebar.launch_log.clone().expect("the launch log");
    assert!(log.is_empty(), "removing a request opens nothing: {log:?}");
}

#[test]
fn test_autofix_panel_card_menu_remove_no_leaves_the_card() {
    let mut rig = rig();
    let card = rig.harness.get_by_label_contains("PR #2 - Fix 2").rect();
    right_click(&mut rig, card.center());
    rig.harness
        .get_by_role_and_label(Role::MenuItem, REMOVE)
        .click();
    rig.harness.run();
    assert!(rig.harness.state().app().row_action_confirm_open());

    // `Cancel` is the dialog's cancelling button, beside the verb.
    rig.harness.get_by_label("Cancel").click();
    rig.harness.run_steps(3);

    let app = rig.harness.state().app();
    assert!(!app.row_action_confirm_open());
    assert!(
        app.storage.session_request("s-b").expect("read").is_some(),
        "No leaves the binding in place"
    );
    assert!(
        rig.harness
            .query_by_label_contains("PR #2 - Fix 2")
            .is_some(),
        "and the card stays on the pane"
    );
}

#[test]
fn test_autofix_panel_card_menu_stays_with_its_request_when_cards_reorder() {
    // A card's ids are scoped to the request (`session_id` plus its URL), not
    // to where the card happens to sit in the pane. The watcher's poll re-reads
    // the rows every two seconds and orders them watching-first then
    // paused-first, so a poll can move a card while its menu is open. A
    // position-based scope would hand that open menu - and the id egui derives
    // its popup from - to whichever card slid into the slot.
    let mut rig = rig();
    let first = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, first.center());
    rig.harness.get_by_role_and_label(Role::MenuItem, REMOVE);

    // Reorder the pane under the open menu, exactly as a poll that found a new
    // mode or project would: the card PR #1 sat at now holds another request.
    // The pane's own refresh is held off, so the reorder survives the frames
    // below instead of being replaced by a fresh read.
    {
        let app = rig.harness.state_mut().app_mut();
        let rows = &mut app.autofix_panel.rows;
        let at = rows
            .iter()
            .position(|row| row.session_id == "s-a1")
            .expect("PR #1 is listed");
        let destination = rows.len() - 1;
        rows.swap(at, destination);
        app.autofix_panel_read_at = Some(std::time::Instant::now());
    }
    rig.harness.run_steps(2);
    assert!(
        rig.harness
            .get_by_label_contains("PR #3 - Fix 3")
            .rect()
            .top()
            < rig
                .harness
                .get_by_label_contains("PR #1 - Fix 1")
                .rect()
                .top(),
        "PR #1 now sits below the card that took its place"
    );

    // The menu belongs to PR #1, and PR #1 is no longer at that position, so
    // the popup's id no longer matches the one it was opened under and the menu
    // closes. A position-based scope kept the same id across the reorder and the
    // menu stayed open - over a different request, so its `Remove` would have
    // armed the wrong card. Either way, no menu is left that targets the
    // request which took the slot.
    assert_eq!(
        rig.harness.query_all_by_role(Role::MenuItem).count(),
        0,
        "no menu survives the reorder over the wrong card"
    );

    // What is left is the card the menu belonged to, wherever it now sits:
    // opening its menu asks about PR #1, and the request that moved is
    // untouched.
    let moved = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, moved.center());
    rig.harness
        .get_by_role_and_label(Role::MenuItem, REMOVE)
        .click();
    rig.harness.run();
    let app = rig.harness.state().app();
    let title = codemason_gui::dialogs::confirm::row_action_title(app).expect("a question");
    assert!(
        title.contains("PR #1"),
        "the menu targets the request it was opened on: {title}"
    );
    assert!(
        app.storage.session_request("s-a2").expect("read").is_some(),
        "the request that moved into the slot is untouched"
    );
}

/// A window whose Auto-fix pane lists one request `wakeup`ed once: the
/// watcher's own record, with the summary it stores.
fn rig_with_a_wakeup() -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("alpha-wakeup");
    let request = request("s-w", "acme/app", 4);
    bind_all(&app.storage, &[("s-w".to_string(), alpha, request.clone())]);
    let storage = app.storage.clone();
    storage
        .record_autofix_wakeup(
            &request,
            "0123456789abcdef",
            "ci",
            &["check:1".to_string()],
            "PR #4 auto-fix: CI failed (attempt 1/3)",
            DedupScope::HeadCommit,
        )
        .expect("record a wake-up");
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig
}

#[test]
fn test_autofix_panel_lists_the_wakeups_under_their_card() {
    // Each card is followed by the request's wake-ups with the reason each one
    // fired, so the pane says why Auto-fix woke the session and not only how
    // many times it did.
    let rig = rig_with_a_wakeup();
    let card = rig.harness.get_by_label_contains("PR #4 - Fix 4").rect();
    let caption = rig.harness.get_by_label(WAKEUPS_LABEL).rect();
    assert!(
        caption.top() > card.bottom(),
        "the wake-up list is under the card it belongs to"
    );
    let wakeup = rig
        .harness
        .get_by_label_contains("auto-fix: CI failed (attempt 1/3)");
    assert_eq!(
        wakeup.accesskit_node().role(),
        Role::ListItem,
        "a wake-up is a row of its own, not part of the card's link"
    );
    assert!(
        wakeup.rect().top() > caption.top(),
        "the wake-up is listed under the heading"
    );
}

#[test]
fn test_autofix_panel_says_when_a_request_has_no_wakeup_yet() {
    // The standard window's three requests have never been woken, and each card
    // says so rather than leaving its wake-up list looking truncated.
    let rig = rig();
    assert_eq!(
        rig.harness.get_all_by_label(NO_WAKEUPS).count(),
        3,
        "one per request"
    );
}
