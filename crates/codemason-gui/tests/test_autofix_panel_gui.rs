//! The Auto-fix panel's requests as the pane draws them
//! (`codemason_gui::panels::autofix`): each request is a link that opens its
//! page in the browser, and the rows are sectioned by the project their
//! session belongs to.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::NO_WAKEUPS;
use codemason_app_core::autofix_panel::{AutofixPanelView, AutofixWatcherView, READ_ERROR_TEXT};
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::{
    AUTOFIX_LABEL, AUTOMERGE_FACT, CHECK_NOW, CHECKING_NOW, EMPTY_ACTION, EMPTY_RESUME_ACTION,
    EMPTY_TEXT, OPEN_SESSION, REMOVE, RESUME, WAKEUPS_LABEL, card_max_height,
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

/// Where the text `needle` was painted, in the last frame: its top edge, or
/// `None` when it was not painted at all.
fn painted_top(rig: &Rig, needle: &str) -> Option<f32> {
    painted_texts(rig.harness.output())
        .into_iter()
        .find(|(text, _)| text == needle)
        .map(|(_, rect)| rect.top())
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
///
/// The App's Auto-fix panel is read before the window is built: the read runs
/// on a worker thread (`App::refresh_autofix_panel`), so a fixture that bound
/// its requests a moment ago would otherwise be drawn from a read that has not
/// landed, and the pane's first frames would show the state before it.
fn rig_of(runtime: tokio::runtime::Runtime, mut app: App) -> Rig {
    support::read_autofix_panel(&mut app);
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

/// A window whose Auto-fix pane lists one request in a project called `name`.
fn rig_with_project(name: &str) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let session = format!("s-{}", name.len());
    bind_all(
        &app.storage,
        &[(
            session.clone(),
            checkout(name),
            request(&session, "acme/app", 1),
        )],
    );
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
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
    // A polled request also has the forge-status line, so this is the card
    // with every line it can have.
    app.storage
        .record_autofix_forge_status(
            &request_titled("s-paused-long", "acme/app", 7, title),
            r#"{"merge_state":"CLEAN","mergeable":true,"unresolved_threads":0}"#,
        )
        .expect("record the forge status");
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
    // height `card_max_height` claims. The pane's scroll unit is half of it, so
    // a card counted twice here would scroll a scan past the request it aimed
    // at. The height is measured from the window's type size rather than
    // written down, so it is asked of the same context that drew the card.
    let tallest = card_max_height(&rig.harness.ctx);
    assert!(
        (card.height() - tallest).abs() < 0.5,
        "the card allocates the tallest card's height ({tallest}): {card:?}"
    );
    let badge_is_painted = texts
        .iter()
        .any(|(text, rect)| text.starts_with("paused") && card.contains_rect(*rect));
    assert!(badge_is_painted, "the badge is inside the card");
}

#[test]
fn test_autofix_panel_card_grows_with_the_text_size() {
    // M6.2: the card's lines were four raw point constants, so a window whose
    // text is set larger drew its text in rows sized for the scale as written
    // and the rows either crowded the text or left it adrift. Every height is
    // now measured from the fonts the card draws with, so the same geometry
    // assertion holds at a larger text size, and the card is taller for it.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout("larger-text");
    bind_all(
        &app.storage,
        &[(
            "s-paused-large".to_string(),
            alpha,
            request_titled("s-paused-large", "acme/app", 7, "Fix the thing"),
        )],
    );
    app.storage
        .set_autofix_paused("s-paused-large", true)
        .expect("pause the request");
    // A polled request also has the forge-status line, so this is the card
    // with every line it can have.
    app.storage
        .record_autofix_forge_status(
            &request_titled("s-paused-large", "acme/app", 7, "Fix the thing"),
            r#"{"merge_state":"CLEAN","mergeable":true,"unresolved_threads":0}"#,
        )
        .expect("record the forge status");
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    let brief = card_max_height(&rig.harness.ctx);

    // A body text style far larger than the M3 body size the pane is written
    // against: the reader's own text size, in effect.
    rig.harness.ctx.all_styles_mut(|style| {
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::proportional(2.0 * codemason_gui::metrics::text_size::BODY),
        );
    });
    rig.harness.run_steps(3);
    let larger = card_max_height(&rig.harness.ctx);
    assert!(
        larger > brief + 1.0,
        "the card's height follows the text size: {brief} pt at the M3 scale, \
         {larger} pt with the body text at twice it"
    );
    // The pane agrees with the measurement: it lays one paused request out as
    // the taller card, so the layout and the drawn surface are still one rule.
    let card = rig.harness.get_by_label_contains("PR #7").rect();
    assert!(
        (card.height() - larger).abs() < 0.5,
        "the drawn card is the height the taller scale claims ({larger}): {card:?}"
    );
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
fn test_autofix_panel_paused_card_says_auto_merge_is_held() {
    // A paused binding never merges - Auto-merge acts on the watcher's ready
    // verdict - so its card must not promise "auto-merge on".
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let dir = checkout("automerge-held");
    bind_all(
        &app.storage,
        &[("s-h".to_string(), dir, request("s-h", "acme/app", 1))],
    );
    assert!(app.storage.set_session_automerge("s-h", true).expect("on"));
    app.storage.set_autofix_paused("s-h", true).expect("pause");
    let mut app = app;
    app.sidebar.launch_log = Some(Vec::new());
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);

    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1");
    let description = card.accesskit_node().description().unwrap_or_default();
    assert!(description.contains("auto-merge held"), "{description}");
    assert!(!description.contains(AUTOMERGE_FACT), "{description}");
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

/// A time of the last read that keeps the pane from reading its rows again
/// during a test, also when a busy machine draws a frame slower than the two
/// seconds between two reads.
fn refresh_held_off() -> Option<std::time::Instant> {
    std::time::Instant::now().checked_add(std::time::Duration::from_secs(3600))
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
fn test_autofix_panel_card_menu_offers_open_session_and_remove() {
    // A watched card's menu holds the session behind it and Remove, the
    // panel's own word for `/autofix unbind`. Opening the page is what the
    // card's click already does, so it is not repeated here. (The menu held
    // Remove alone until the card could also reach its session.)
    let mut rig = rig();
    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, card.center());

    let item = rig.harness.get_by_role_and_label(Role::MenuItem, REMOVE);
    rig.harness
        .get_by_role_and_label(Role::MenuItem, OPEN_SESSION);
    assert_eq!(
        rig.harness.query_all_by_role(Role::MenuItem).count(),
        2,
        "a watched card offers no Resume"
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
        app.autofix_panel_read_at = refresh_held_off();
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

/// Press `key` with `modifiers`, as egui-winit sends a press and release.
fn press(rig: &mut Rig, key: egui::Key, modifiers: egui::Modifiers) {
    for pressed in [true, false] {
        rig.harness.event(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
    }
    rig.harness.run();
}

#[test]
fn test_autofix_panel_check_now_is_reachable_from_the_keyboard() {
    // Finding E-01: the pane's only button was a click-only `small_button`, so
    // nothing reached it without a pointer. It takes the focus now, and the pane
    // records it, so the `Enter` that presses it presses nothing else: without
    // that record the same press also sends the prompt's draft.
    let mut rig = rig();
    // A draft the App would run if the press reached it: forwarded, this `Enter`
    // would execute `/help` and leave its help text in the transcript.
    rig.harness.state_mut().app_mut().session.input = "/help".to_string();
    rig.harness.run();

    rig.harness.get_by_label(CHECK_NOW).focus();
    rig.harness.run();
    assert!(
        rig.harness.get_by_label(CHECK_NOW).is_focused(),
        "Tab reaches the pane's one action"
    );
    // It is a Tab ring, not a one-off placement: Tab walks off the button and
    // Shift+Tab walks back to it.
    press(&mut rig, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(
        !rig.harness.get_by_label(CHECK_NOW).is_focused(),
        "Tab walks past the button"
    );
    press(&mut rig, egui::Key::Tab, egui::Modifiers::SHIFT);
    assert!(
        rig.harness.get_by_label(CHECK_NOW).is_focused(),
        "Shift+Tab walks back to it"
    );

    press(&mut rig, egui::Key::Enter, egui::Modifiers::NONE);
    let app = rig.harness.state().app();
    assert!(
        app.autofix_wake.is_some(),
        "Enter starts the scan the button offers"
    );
    assert!(
        app.status
            .starts_with("autofix: checking the watched requests now"),
        "the status names the scan, got {:?}",
        app.status
    );
    assert!(
        app.session.messages.is_empty(),
        "the Enter that pressed the button did not also run the prompt's draft"
    );
    assert_eq!(
        app.session.input, "/help",
        "and it left the draft where it was"
    );
}

#[test]
fn test_autofix_panel_enter_on_a_divider_keeps_the_draft() {
    let mut rig = rig();
    rig.harness.state_mut().app_mut().session.input = "/help".to_string();
    rig.harness.run();
    rig.harness.get_by_label(CHECK_NOW).focus();
    rig.harness.run();
    let on_a_divider = |rig: &Rig| {
        let mut dividers = rig.harness.query_all_by_role(Role::Splitter);
        dividers.any(|divider| divider.is_focused())
    };
    for _ in 0..50 {
        if on_a_divider(&rig) {
            break;
        }
        press(&mut rig, egui::Key::Tab, egui::Modifiers::NONE);
    }
    assert!(on_a_divider(&rig), "Tab reaches a divider");

    press(&mut rig, egui::Key::Enter, egui::Modifiers::NONE);
    let session = &rig.harness.state().app().session;
    assert!(session.messages.is_empty(), "{:?}", session.messages);
    assert_eq!(session.input, "/help");
}

#[test]
fn test_autofix_panel_check_now_says_when_a_scan_is_running() {
    // A click while a poll runs is folded into the running tick or dropped, so
    // a button that still reads **Check now** and still takes a press looks
    // like it did nothing. It is disabled and says what it is doing instead.
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut rig = rig();
    let polling = Arc::new(AtomicBool::new(true));
    rig.harness.state_mut().app_mut().autofix_polling = Some(Arc::clone(&polling));
    rig.harness.run();
    assert!(
        rig.harness
            .get_by_label(CHECKING_NOW)
            .accesskit_node()
            .is_disabled(),
        "no second scan mid-tick"
    );
    assert!(
        rig.harness.query_by_label(CHECK_NOW).is_none(),
        "the label says what it is doing"
    );

    // The watcher parks again, and the pane offers the scan once more.
    polling.store(false, Ordering::SeqCst);
    rig.harness.run();
    assert!(
        !rig.harness
            .get_by_label(CHECK_NOW)
            .accesskit_node()
            .is_disabled(),
        "a parked watcher can be asked for a scan"
    );
    assert!(
        rig.harness.query_by_label(CHECKING_NOW).is_none(),
        "and the button is its own name again"
    );
}

#[test]
fn test_autofix_panel_check_now_names_the_real_cause_when_it_cannot_scan() {
    // A press with no async runtime to run the watcher on used to report "no
    // watcher is running", which names a watcher that may well be running and
    // sends the reader to the wrong place. The mapping from what the scan did
    // to what the bar says is asserted here rather than through a frame: every
    // window this harness can drive supplies a runtime, so the refusing branch
    // is unreachable from one.
    let refused = codemason_gui::panels::autofix::check_now_status(false);
    assert!(
        refused.contains("no async runtime"),
        "the line names the missing runtime, got {refused:?}"
    );
    assert!(
        !refused.contains("no watcher"),
        "it does not name a watcher that may be running: {refused:?}"
    );
    let asked = codemason_gui::panels::autofix::check_now_status(true);
    assert!(
        asked.starts_with("autofix: checking the watched requests now"),
        "the other outcome still names the scan, got {asked:?}"
    );
}

#[test]
fn test_autofix_panel_card_menu_open_session_focuses_the_session() {
    // The card's click opens the request's page; its session - where the
    // fixing happens - was reachable only from the sessions sidebar.
    let mut rig = rig();
    // The workflow covers the transcript.
    rig.harness
        .key_press_modifiers(egui::Modifiers::ALT, egui::Key::Num2);
    rig.harness.run_steps(3);
    let front = |rig: &Rig, pane| {
        let layout = rig.harness.state().layout();
        layout.panel_state(&pane) == craft_ui::docking::PanelState::Front
    };
    assert!(front(&rig, codemason_gui::dock::PaneId::Workflow));
    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, card.center());
    rig.harness
        .get_by_role_and_label(Role::MenuItem, OPEN_SESSION)
        .click();
    rig.harness.run_steps(3);
    let app = rig.harness.state().app();
    assert_eq!(app.session.session_id.as_deref(), Some("s-a1"));
    let log = app.sidebar.launch_log.clone().expect("the launch log");
    assert!(log.is_empty(), "opening the session opens no page: {log:?}");
    assert!(front(&rig, codemason_gui::dock::PaneId::Messages));
}

#[test]
fn test_autofix_panel_paused_card_menu_resumes_auto_fix() {
    // A paused request waits on the user, and the card that says so offered
    // no way to resume it.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let dir = checkout("resume");
    bind_all(
        &app.storage,
        &[("s-p".to_string(), dir, request("s-p", "acme/app", 1))],
    );
    app.storage.set_autofix_paused("s-p", true).expect("pause");
    let mut app = app;
    app.sidebar.launch_log = Some(Vec::new());
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);

    let card = rig.harness.get_by_label_contains("PR #1 - Fix 1").rect();
    right_click(&mut rig, card.center());
    rig.harness
        .get_by_role_and_label(Role::MenuItem, RESUME)
        .click();
    rig.harness.run_steps(3);
    let state = rig
        .harness
        .state()
        .app()
        .storage
        .session_autofix("s-p")
        .expect("read")
        .expect("bound");
    assert!(state.enabled && !state.paused, "{state:?}");
}

#[test]
fn test_autofix_panel_card_menu_opens_from_the_keyboard() {
    // Finding E-02: `Remove` existed only behind a right-click, so the pane's
    // only mutating action was mouse-only. `Shift+F10` on the focused card opens
    // the same menu the right-click opens, its item takes the focus, `Enter`
    // chooses it (which asks first) and `Esc` cancels the question.
    let mut rig = rig();
    rig.harness.get_by_label_contains("PR #1 - Fix 1").focus();
    rig.harness.run();
    assert!(
        rig.harness
            .get_by_label_contains("PR #1 - Fix 1")
            .is_focused(),
        "precondition: the card the menu belongs to holds the keyboard"
    );

    press(&mut rig, egui::Key::F10, egui::Modifiers::SHIFT);
    assert_eq!(
        rig.harness.query_all_by_role(Role::MenuItem).count(),
        2,
        "the keyboard opens the same menu as the pointer"
    );
    assert!(
        rig.harness
            .get_by_role_and_label(Role::MenuItem, OPEN_SESSION)
            .is_focused(),
        "the menu the keyboard opened gives its first item the focus"
    );
    rig.harness
        .get_by_role_and_label(Role::MenuItem, REMOVE)
        .focus();
    rig.harness.run();

    press(&mut rig, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        rig.harness.state().app().row_action_confirm.is_some(),
        "Enter chooses Remove, which asks before it acts"
    );
    assert!(
        rig.harness
            .state()
            .app()
            .storage
            .session_request("s-a1")
            .expect("read the binding")
            .is_some(),
        "choosing Remove has decided nothing yet"
    );

    press(&mut rig, egui::Key::Escape, egui::Modifiers::NONE);
    let app = rig.harness.state().app();
    assert!(app.row_action_confirm.is_none(), "Esc cancels the question");
    assert!(
        app.storage
            .session_request("s-a1")
            .expect("read the binding")
            .is_some(),
        "a cancelled question leaves the request watched"
    );
}

#[test]
fn test_autofix_panel_card_opens_from_the_keyboard() {
    // Finding E-03: the card is focusable and announced as a link, but its only
    // activation path was the pointer. `Enter` on the focused card now opens the
    // request, and the pane records the card so that the same `Enter` does not
    // also send the prompt's draft.
    let mut rig = rig();
    // A draft the App would run if the press reached it: forwarded, this `Enter`
    // would execute `/help` and leave its help text in the transcript.
    rig.harness.state_mut().app_mut().session.input = "/help".to_string();
    rig.harness.get_by_label_contains("PR #1 - Fix 1").focus();
    rig.harness.run();
    assert!(
        rig.harness
            .get_by_label_contains("PR #1 - Fix 1")
            .is_focused(),
        "Tab reaches a request card"
    );

    press(&mut rig, egui::Key::Enter, egui::Modifiers::NONE);
    let app = rig.harness.state().app();
    let log = app.sidebar.launch_log.clone().expect("the launch log");
    assert_eq!(log.len(), 1, "Enter on the focused card opens one page");
    assert_eq!(log[0].args, ["https://github.com/acme/app/pull/1"]);
    assert!(
        app.session.messages.is_empty(),
        "the Enter that opened the request did not also run the prompt's draft"
    );
    assert_eq!(
        app.session.input, "/help",
        "and it left the draft where it was"
    );
}

#[test]
fn test_autofix_panel_header_value_gives_the_whole_number_on_hover() {
    // Finding E-07: a header value is cut at the pane's edge with nothing to say
    // what it cut, so a narrow pane loses the counts unrecoverably.
    let mut rig = rig();
    let counts = rig.harness.state().app().autofix_panel.counts();
    assert_eq!(
        rig.harness.query_all_by_label(&counts).count(),
        1,
        "the strip states the counts once"
    );
    let value = rig.harness.get_by_label(&counts).rect();
    rig.harness.hover_at(value.center());
    rig.harness.run();
    assert_eq!(
        rig.harness.query_all_by_label(&counts).count(),
        2,
        "hovering the value repeats it whole"
    );
}

#[test]
fn test_autofix_panel_cadence_omits_an_unknown_attempt_cap() {
    // E-07: `cadence` printed `pauses after 0` when the cap was not known,
    // which is a setting the watcher never had.
    use codemason_app_core::autofix_panel::AutofixWatcherView;
    let running = |max_attempts| AutofixWatcherView {
        running: true,
        poll_secs: Some(60),
        max_attempts,
        ..Default::default()
    };
    assert_eq!(
        codemason_gui::panels::autofix::cadence(&running(Some(3))),
        "every 60s, pauses after 3"
    );
    assert_eq!(
        codemason_gui::panels::autofix::cadence(&running(None)),
        "every 60s",
        "an unknown cap is not a cap of zero"
    );
    assert_eq!(
        codemason_gui::panels::autofix::cadence(&AutofixWatcherView::default()),
        "",
        "a watcher that never ran has no cadence"
    );
}

#[test]
fn test_autofix_panel_header_reserves_room_for_its_value() {
    // E-07: the caption was never elided, so at a narrow width it kept its
    // room and the value - the fact the strip exists to state - truncated to
    // nothing. The caption now gives way to a minimum for the value.
    use codemason_gui::material::strip::{VALUE_MIN_WIDTH, caption_room};
    let wide = caption_room(300.0, 8.0);
    assert!(
        (300.0 - wide - 8.0 - VALUE_MIN_WIDTH).abs() < 0.001,
        "a roomy strip leaves the value its minimum, got {wide} for the caption"
    );
    let narrow = caption_room(80.0, 8.0);
    assert!(
        80.0 - narrow - 8.0 >= 40.0,
        "a pane too narrow for both splits what it has, got {narrow} for the caption"
    );
    assert_eq!(
        caption_room(10.0, 8.0),
        0.0,
        "a caption never takes a negative room"
    );
}

/// The height of the section heading whose text starts with `prefix`.
fn heading_height(rig: &Rig, prefix: &str) -> f32 {
    painted_texts(rig.harness.output())
        .into_iter()
        .find(|(text, _)| text.starts_with(prefix))
        .map(|(_, rect)| rect.height())
        .unwrap_or_else(|| panic!("no painted text starts with {prefix}"))
}

#[test]
fn test_autofix_panel_section_heading_stays_on_one_line() {
    // E-07: a long project name wrapped the section heading over two or more
    // lines and broke the rhythm between sections. It is cut with an ellipsis
    // instead, and the hover gives it back whole.
    const LONG: &str = "a-project-whose-name-is-far-too-long-for-this-narrow-pane";
    let short = rig_with_project("shorty");
    let mut long = rig_with_project(LONG);
    let one_line = heading_height(&short, "shorty");
    let cut = heading_height(&long, "a-project-");
    assert!(
        (cut - one_line).abs() < 1.0,
        "the heading is one line: {cut} pt against {one_line} pt"
    );

    // Nothing is lost by the cut: the heading's name is the whole of it, and
    // the hover repeats it.
    let heading = long.harness.get_by_label_contains(LONG).rect();
    assert_eq!(
        long.harness.get_all_by_label_contains(LONG).count(),
        1,
        "the heading states its name once"
    );
    long.harness.hover_at(heading.center());
    long.harness.run();
    assert_eq!(
        long.harness.get_all_by_label_contains(LONG).count(),
        2,
        "hovering the cut heading repeats it whole"
    );
}

/// A window whose Auto-fix pane lists `count` requests of one project, so the
/// body is taller than the pane and scrolls.
fn rig_with_requests(count: u64) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let alpha = checkout(&format!("many-{count}"));
    let requests = (1..=count)
        .map(|number| {
            let session = format!("s-many-{number}");
            (
                session.clone(),
                alpha.clone(),
                request(&session, "acme/app", number),
            )
        })
        .collect::<Vec<_>>();
    bind_all(&app.storage, &requests);
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig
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

/// Scroll the Auto-fix pane's list `pages` pages, the wheel sitting over the
/// middle of the pane.
fn scroll_pages(rig: &mut Rig, pages: f32) {
    let list = rig
        .harness
        .get_by_role_and_label(Role::List, AUTOFIX_LABEL)
        .rect();
    rig.harness.hover_at(list.center());
    rig.harness.run_steps(3);
    rig.harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Page,
        delta: egui::vec2(0.0, -pages),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    // The scroll area animates towards its new offset (and its scroll bar keeps
    // asking for frames while it does), so run the frames it asks for rather
    // than waiting for a still one.
    rig.harness.run_steps(30);
}

#[test]
fn test_autofix_panel_header_stays_at_the_top_while_the_list_scrolls() {
    // E-08: the header (the watcher's state and the pane's only button) used to
    // be drawn inside the scroll area, so it scrolled out of sight exactly when
    // the reader was looking at a long list. It is pinned above the list now.
    let mut rig = rig_with_requests(30);
    let watcher = rig.harness.get_by_label("Watcher").rect();
    let check = rig.harness.get_by_label(CHECK_NOW).rect();
    assert!(
        rig.harness.state().app().autofix_panel.rows.len() > 10,
        "the list is taller than the pane, so it scrolls"
    );
    let before = painted_top(&rig, "PR #1").expect("the first card's label is painted");
    scroll_pages(&mut rig, 100.0);
    // The list itself moved: the first card is no longer painted where it was.
    // The painted position is the measure rather than the accessibility tree,
    // because a scrolled-out card is dropped from the tree by the virtualised
    // body and by the un-virtualised one alike, which would pass this half of
    // the test without the list having moved at all.
    let after = painted_top(&rig, "PR #1");
    assert!(
        after.is_none_or(|top| top < before - 1.0),
        "the list did not scroll: the first card is still at {after:?}, was at {before}"
    );
    rig.harness.get_by_label("Last poll");
    // ...and the header, with the pane's only button under it, has not moved.
    assert_eq!(
        rig.harness.get_by_label("Watcher").rect(),
        watcher,
        "the watcher strip stays where it was"
    );
    assert_eq!(
        rig.harness.get_by_label(CHECK_NOW).rect(),
        check,
        "Check now stays where it was"
    );
    assert!(
        check.top() > watcher.top(),
        "the button is still under the state it belongs to"
    );
}

#[test]
fn test_autofix_panel_lays_out_only_the_cards_on_screen() {
    // E-08: the body drew every card each frame. Two hundred requests laid out
    // two hundred cards to show the ten that fit; only the entries the viewport
    // shows are drawn now.
    let mut rig = rig_with_requests(200);
    let rows = rig.harness.state().app().autofix_panel.rows.len();
    assert_eq!(rows, 200, "the pane holds every watched request");
    let laid = rig.harness.query_all_by_label_contains("PR #").count();
    assert!(laid >= 1, "the pane draws the cards it can show");
    assert!(
        laid <= 40,
        "{laid} of 200 cards were laid out: the pane draws the whole list"
    );
    // The far end of the list is not drawn until it is scrolled to, which is
    // the other half of the claim: the pane is not merely drawing its first
    // few cards.
    let last = rig
        .harness
        .state()
        .app()
        .autofix_panel
        .rows
        .last()
        .expect("two hundred rows")
        .headline();
    assert!(
        rig.harness.query_by_label_contains(&last).is_none(),
        "{last} is at the far end of the list, off screen"
    );
    scroll_pages(&mut rig, 100_000.0);
    rig.harness.get_by_label_contains(&last);
    let after = rig.harness.query_all_by_label_contains("PR #").count();
    assert!(
        after <= 40,
        "{after} cards were laid out after scrolling to the last one"
    );
}

#[test]
fn test_autofix_panel_scroll_keys_continue_from_the_wheel() {
    // E-10: the wheel and `App::autofix_scroll_offset` were two independent
    // positions, reconciled only when app-core moved one. After a wheel scroll
    // the first Ctrl+PageDown jumped back to where the keyboard thought it was,
    // and at the bottom the key walked an estimate for several presses while
    // nothing moved.
    let mut rig = rig_with_requests(30);
    let room = rig
        .harness
        .state()
        .app()
        .autofix_scroll_max
        .expect("the pane measured itself as it drew");
    assert!(room > 0, "the list is taller than the pane: {room}");

    // The wheel moves the list, and the pane reports where it left it.
    let before = painted_top(&rig, "PR #1").expect("the first card is painted");
    scroll_pages(&mut rig, 2.0);
    let wheeled = rig.harness.state().app().autofix_scroll_offset;
    assert!(
        wheeled > 0,
        "the wheel's position is the pane's offset, not app-core's last one"
    );
    let after = painted_top(&rig, "PR #1");
    assert!(
        after.is_none_or(|top| top < before - 1.0),
        "the wheel moved the list: {after:?} vs {before}"
    );

    // A page down carries on from there rather than from where the keyboard last
    // was: one step, measured from the wheel's position.
    press(&mut rig, egui::Key::PageDown, egui::Modifiers::CTRL);
    let stepped = rig.harness.state().app().autofix_scroll_offset;
    assert!(
        stepped > wheeled,
        "Ctrl+PageDown continues from the wheel: {stepped} after {wheeled}"
    );
    let top = painted_top(&rig, "PR #1");
    assert!(
        top.is_none_or(|top| top < after.unwrap_or(f32::MAX) - 1.0),
        "and the list moved on from where the wheel left it: {top:?}"
    );

    // Walking to the bottom stops on the press that reaches it.
    for _ in 0..20 {
        press(&mut rig, egui::Key::PageDown, egui::Modifiers::CTRL);
    }
    let bottom = rig.harness.state().app().autofix_scroll_offset;
    let room = rig
        .harness
        .state()
        .app()
        .autofix_scroll_max
        .expect("measured");
    let last = rig
        .harness
        .state()
        .app()
        .autofix_panel
        .rows
        .last()
        .expect("rows")
        .label
        .clone();
    assert!(room > 0, "the list still scrolls: {room}");
    assert_eq!(bottom, room, "the key stops at the pane's own bottom");
    // The last card is on screen there: the list reached its end, not a
    // fraction of it.
    rig.harness.get_by_label_contains(&last);
}

#[test]
fn test_autofix_panel_states_a_read_it_could_not_make() {
    // E-09: a bindings read that failed was a `debug!` line, so the pane went on
    // drawing the read before it - or, with no rows to draw, the empty state,
    // which claims nothing is watched. It states what it could not read instead.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig.harness.get_by_label_contains(EMPTY_TEXT);

    // The next read fails. The housekeeping pass would re-read and succeed, so
    // the next read is held off: the pane is drawing an unreadable view,
    // which is what this test is about.
    let app = rig.harness.state_mut().app_mut();
    app.autofix_panel = AutofixPanelView::unreadable(
        AutofixWatcherView::default(),
        "database is locked".to_string(),
    );
    app.autofix_panel_read_at = refresh_held_off();
    rig.harness.run_steps(2);

    rig.harness.get_by_label_contains(READ_ERROR_TEXT);
    rig.harness.get_by_label_contains("database is locked");
    assert!(
        rig.harness.query_by_label_contains(EMPTY_TEXT).is_none(),
        "an unreadable pane is not an empty one"
    );
}

#[test]
fn test_autofix_panel_empty_state_offers_its_one_action() {
    // E-08: the empty pane was two instruction labels with nothing to press.
    // It offers the command its own hint names, as a Material chip that puts it
    // in the prompt, leaving the sending to the reader.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig.harness.get_by_label_contains(EMPTY_TEXT);
    let action = rig.harness.get_by_label(EMPTY_ACTION);
    assert_eq!(
        action.accesskit_node().role(),
        Role::Button,
        "the empty state's action is a control, not a line of text"
    );
    assert!(
        action.rect().top() > rig.harness.get_by_label_contains(EMPTY_TEXT).rect().top(),
        "the action sits under the lines that explain it"
    );
    action.click();
    rig.harness.run();
    let app = rig.harness.state().app();
    assert_eq!(
        app.session.input, EMPTY_ACTION,
        "the action puts its command in the prompt"
    );
    assert!(
        app.session.messages.is_empty(),
        "the action stages the command rather than running it"
    );
}

#[test]
fn test_autofix_panel_empty_state_offers_bind_to_an_unbound_session() {
    // `/autofix on` refuses a session with no bound request, and an empty pane
    // is usually exactly that session: the chip offered a command that failed.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    runtime.block_on(app.execute_slash_command("/session list"));
    assert!(app.session.session_id.is_some(), "a session is open");
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig.harness.get_by_label("/autofix bind");
    assert!(
        rig.harness.query_by_label(EMPTY_RESUME_ACTION).is_none(),
        "an unbound session is not offered `/autofix on`"
    );
}

#[test]
fn test_autofix_panel_empty_state_offers_on_to_a_bound_session_with_autofix_off() {
    // A bound session with Auto-fix off is not listed either; binding it again
    // would not turn Auto-fix on, so the chip offers `/autofix on` instead.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    runtime.block_on(app.execute_slash_command("/session list"));
    let id = app.session.session_id.clone().expect("session");
    app.storage
        .set_session_request(&request(&id, "acme/app", 7))
        .expect("bind");
    app.sidebar.dirty = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    rig.harness.get_by_label_contains(EMPTY_TEXT);
    let action = rig.harness.get_by_label(EMPTY_RESUME_ACTION);
    action.click();
    rig.harness.run();
    assert_eq!(rig.harness.state().app().session.input, "/autofix on");
}

#[test]
fn test_autofix_panel_row_swatch_speaks_in_the_m3_state_roles() {
    // M6.1: the row's state swatch used the legacy semantic colours, so a
    // theme's Material roles never reached it. It now names the same three
    // roles the sessions sidebar paints the same Auto-fix states in: the
    // primary role while the watcher polls, the tertiary role while Auto-fix
    // waits on the reader, and `on_surface_variant` once nothing is watching.
    use codemason_app_core::theme_tokens::ThemeCatalog;
    use codemason_gui::palette::{Palette, rgb};
    use codemason_gui::panels::autofix::row_colour;

    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("listed theme"));
        assert_eq!(
            row_colour(true, false, false, &palette),
            rgb(palette.m3.primary),
            "{name}: a watched request is drawn in the primary role"
        );
        assert_eq!(
            row_colour(true, true, false, &palette),
            rgb(palette.m3.tertiary),
            "{name}: a paused request is drawn in the tertiary role"
        );
        assert_eq!(
            row_colour(false, false, false, &palette),
            rgb(palette.m3.on_surface_variant),
            "{name}: an unwatched request is drawn in the muted role"
        );
        assert_eq!(
            row_colour(true, false, true, &palette),
            rgb(palette.m3.on_surface_variant),
            "{name}: a request whose session is archived is drawn muted"
        );
    }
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
fn test_autofix_panel_draws_no_wakeup_section_for_a_request_never_woken() {
    // The standard window's three requests have never been woken. The same
    // caption and "none yet" line under every card said nothing three times.
    let rig = rig();
    assert_eq!(rig.harness.query_all_by_label(NO_WAKEUPS).count(), 0);
    assert_eq!(rig.harness.query_all_by_label(WAKEUPS_LABEL).count(), 0);
}

#[test]
fn test_autofix_panel_badges_a_merged_request_with_its_state() {
    // The Auto-fix mode outlives the merge, so a merged request used to read
    // `on` beside a watcher that no longer polls it.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let dir = checkout("merged-badge");
    let mut merged = request("s-merged", "acme/app", 1);
    merged.state = "merged".to_string();
    bind_all(
        &app.storage,
        &[
            ("s-merged".to_string(), dir.clone(), merged),
            ("s-open".to_string(), dir, request("s-open", "acme/app", 2)),
        ],
    );
    app.sidebar.visible = true;
    app.set_autofix_panel_shown(true);
    let mut rig = rig_of(runtime, app);
    rig.harness.run_steps(3);
    let merged = rig.harness.get_by_label("PR #1 - Fix 1  Merged");
    let description = merged.accesskit_node().description().unwrap_or_default();
    assert!(
        !description.contains("merged"),
        "the badge says it, so the facts do not repeat it: {description}"
    );
    rig.harness.get_by_label("PR #2 - Fix 2  on");
}
