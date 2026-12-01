//! The Auto-fix panel's requests as the pane draws them
//! (`codemason_gui::panels::autofix`): each request is a link that opens its
//! page in the browser, and the rows are sectioned by the project their
//! session belongs to.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::{AUTOFIX_LABEL, EMPTY_TEXT};
use codemason_storage::{SessionRequest, Storage};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window over an App with the Auto-fix pane in front.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
}

/// A request `number` of `session` in `repo`, open, on GitHub.
fn request(session: &str, repo: &str, number: u64) -> SessionRequest {
    SessionRequest {
        session_id: session.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: repo.to_string(),
        number,
        title: format!("Fix {number}"),
        web_url: format!("https://github.com/{repo}/pull/{number}"),
        head_branch: format!("fix/{number}"),
        state: "open".to_string(),
    }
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
    assert_eq!(
        rig.harness
            .query_all_by_label_contains("github.com/acme/app - fix/1")
            .count(),
        0,
        "the details are announced once, as the link's description"
    );
}

#[test]
fn test_autofix_panel_paused_entry_keeps_the_mode_in_its_column() {
    // `paused` sits in the row's one fixed-width trailing column, which every
    // other row shares. Spelling out what it means there - `paused (waiting on
    // you)` - made the value wider than the column and painted it straight
    // under a long title, so the mode column carries the word alone and the
    // explanation leads the supporting line, which has the pane's width.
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
    assert!(
        label.contains("paused"),
        "the column says the mode: {label}"
    );
    assert!(
        !label.contains("waiting on you"),
        "the column holds the mode alone, never an explanation: {label}"
    );
    assert!(
        description.starts_with("waiting on you"),
        "the explanation leads the supporting line: {description}"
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
