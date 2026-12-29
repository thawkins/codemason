//! Status-bar indicators of the GUI ([`codemason_gui::panels::status_bar`]).
//!
//! Ported from the terminal UI's status-bar rendering tests when the TUI was
//! removed (`test_autopilot_alt_o`, `test_codeindex_indicators`,
//! `test_backend_command` in the former `codemason-tui`): the same App state
//! must surface the same indicators in the GUI's status bar. Each test drives
//! the whole [`Shell`] frame and finds the indicator by its label.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, UiCommand};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::status_bar::{Service, status_bar_ui};
use craft_keymap::Platform;
use egui::accesskit::Toggled;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window: the runtime it was built on and the harness.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
}

/// A shell over an App `configure` prepared, drawn once.
fn rig(configure: impl FnOnce(&tokio::runtime::Runtime, &mut App)) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    configure(&runtime, &mut app);
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    // The core draws glyphs (status icons, box drawing) that egui's bundled
    // fonts lack; these tests are about the status bar.
    let harness = Harness::builder()
        .with_size(egui::vec2(1600.0, 800.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        _runtime: runtime,
        harness,
    };
    rig.harness.run();
    rig
}

/// Press Alt+O through app-core's key handler (the autopilot toggle).
fn press_alt_o(runtime: &tokio::runtime::Runtime, app: &mut App) {
    runtime.block_on(app.handle_key(KeyInput {
        key: Key::Char('o'),
        mods: Modifiers::ALT,
    }));
}

/// Open the status bar's Details popup.
fn open_details(rig: &mut Rig) {
    rig.harness
        .get_by_label(codemason_gui::panels::status_bar::DETAILS_LABEL)
        .click();
    rig.harness.run();
}

/// Whether the chip labelled `label` is selected (its service on).
fn chip_on(harness: &Harness<'static, Shell>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().toggled() == Some(Toggled::True)
}

#[test]
fn test_status_bar_shows_autopilot_off_only_in_details() {
    let mut rig = rig(|_, app| assert!(!app.session.autopilot_enabled));
    // The bar shows the autopilot chip only while autopilot is on.
    assert!(rig.harness.query_by_label("AUTO").is_none());

    open_details(&mut rig);
    assert!(!chip_on(&rig.harness, "AUTO"));
}

#[test]
fn test_status_bar_is_one_row_with_service_tags_in_details() {
    let mut rig = rig(|_, _| {});
    // None of the service chips or identity fields is in the bar itself.
    for hidden in ["GCF", "CDX", "LOG", "EDIT"] {
        assert!(rig.harness.query_by_label(hidden).is_none(), "{hidden}");
    }
    assert!(
        rig.harness
            .query_by_label(&format!("codemason v{}", env!("CARGO_PKG_VERSION")))
            .is_none()
    );
    rig.harness.get_by_label_contains("Agent: ");

    open_details(&mut rig);
    rig.harness
        .get_by_label(&format!("codemason v{}", env!("CARGO_PKG_VERSION")));
    // Every service has its chip in Details; YOLO also keeps its
    // always-visible toggle beside the zoom control.
    for service in Service::ALL {
        let expected = if service == Service::Yolo { 2 } else { 1 };
        assert_eq!(
            rig.harness.get_all_by_label(service.label()).count(),
            expected,
            "{}",
            service.label()
        );
    }
}

#[test]
fn test_status_bar_shows_autopilot_on_after_alt_o() {
    let rig = rig(|runtime, app| {
        press_alt_o(runtime, app);
        assert!(app.session.autopilot_enabled, "Alt+O enables autopilot");
    });
    assert!(chip_on(&rig.harness, "AUTO"));
}

#[test]
fn test_status_bar_counts_down_the_autopilot_time_limit() {
    // Alt+O arms a 5000 s limit. The countdown is drawn from the start stamp,
    // so the stamp is taken again immediately before the frame that asserts it:
    // on a loaded machine a whole second can pass between arming autopilot and
    // the frame that drew it, which turned the full 01:23:20 into 01:23:19.
    let mut rig = rig(press_alt_o);
    rig.harness
        .state_mut()
        .app_mut()
        .session
        .autopilot_started_at = Some(std::time::Instant::now());
    rig.harness.run();
    rig.harness.get_by_label("[01:23:20]");
}

#[test]
fn test_status_bar_omits_the_countdown_without_a_time_limit() {
    let rig = rig(|runtime, app| {
        runtime.block_on(app.execute_slash_command("/autopilot on"));
        assert!(app.session.autopilot_enabled);
        assert!(app.session.autopilot_time_limit_secs.is_none());
    });
    assert!(chip_on(&rig.harness, "AUTO"));
    assert!(
        rig.harness.query_by_label_contains("[00:").is_none()
            && rig.harness.query_by_label_contains("[01:").is_none(),
        "an unbounded autopilot run has no countdown"
    );
}

#[test]
fn test_status_bar_shows_code_index_busy_indicators() {
    let rig = rig(|_, app| {
        app.code_index_busy = true;
        app.code_index_graph_busy = true;
        // No index is attached, so a refresh would clear both flags: after one
        // second, which a loaded machine can take to draw the first frame.
        app.code_index_stats_last_refresh += std::time::Duration::from_secs(3600);
    });
    rig.harness.get_by_label("BUSY:cdx-idx");
    rig.harness.get_by_label("BUSY:cdx-graph");
}

#[test]
fn test_status_bar_hides_code_index_indicators_when_idle() {
    let rig = rig(|_, app| {
        app.code_index_busy = false;
        app.code_index_graph_busy = false;
    });
    assert!(rig.harness.query_by_label("BUSY:cdx-idx").is_none());
    assert!(rig.harness.query_by_label("BUSY:cdx-graph").is_none());
}

#[test]
fn test_status_bar_surfaces_the_default_local_backend() {
    let mut rig = rig(|_, app| {
        assert_eq!(
            app.session.active_backend, "local",
            "FR-019 default backend"
        );
    });
    // The default backend is listed in Details; only a non-default one is
    // shown in the bar itself.
    assert!(rig.harness.query_by_label("Backend:local").is_none());
    open_details(&mut rig);
    rig.harness.get_by_label("Backend:local");
}

#[test]
fn test_status_bar_shows_a_spinner_only_while_a_turn_runs() {
    use codemason_gui::panels::status_bar::BUSY_LABEL;
    use egui::accesskit::Role;

    let idle = rig(|_, _| {});
    assert!(idle.harness.query_by_label(BUSY_LABEL).is_none());

    // `rig` runs the harness to rest: the spinner must not keep it awake by
    // asking for an immediate repaint every frame.
    let busy = rig(|_, app| app.session.is_processing = true);
    busy.harness
        .get_by_role_and_label(Role::ProgressIndicator, BUSY_LABEL);
}

#[test]
fn test_status_bar_keeps_a_non_default_backend_in_view() {
    let rig = rig(|_, app| app.session.active_backend = "docker".to_string());
    rig.harness.get_by_label("Backend:docker");
}

/// The tallest a one-line status-bar row gets, in points (a dense chip).
const DETAILS_MAX_ROW_HEIGHT: f32 = codemason_gui::material::chip::DENSE_HEIGHT;

#[test]
fn test_status_bar_summary_never_overlaps_the_zoom_control() {
    let mut rig = rig(|_, _| {});
    // Every 20 pt from 1000 down to 500, plus a wide window: the summary
    // wraps at a different item at each, the Details button among them.
    let widths =
        std::iter::once(1600.0).chain((0..=25).map(|step| (step as f32).mul_add(-20.0, 1000.0)));
    for width in widths {
        rig.harness.set_size(egui::vec2(width, 800.0));
        rig.harness.run();
        let details = rig.harness.get_by_label("Details").rect();
        // Wrapped as a whole onto the next row, never squeezed into the
        // width left on the current one (its text broken over several lines).
        assert!(
            details.height() < 2.0 * DETAILS_MAX_ROW_HEIGHT,
            "at {width} pt, Details is squeezed: {details:?}"
        );
        let zoom = rig
            .harness
            .get_by_label(codemason_gui::panels::status_bar::ZOOM_LABEL)
            .rect();
        let percent = rig.harness.get_by_label("100%").rect();
        for (name, rect) in [("slider", zoom), ("percentage", percent)] {
            assert!(
                !details.intersects(rect),
                "at {width} pt, Details {details:?} overlaps the zoom {name} {rect:?}"
            );
        }
    }
}

/// The bar's own row height at `width`, over an App whose Auto-fix line for
/// the focused session is `line`, or none when `line` is `None`.
fn bar_height_with_autofix(width: f32, line: Option<&str>) -> f32 {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.session.session_id = Some("session-a".to_string());
    // The bar's height is what this measures, and the model label is the
    // widest item on it: one is long enough to wrap at these widths, and which
    // one a fresh `App` resolves depends on a config cache the first App in the
    // process fills. Pin it, so the measurement is about the Auto-fix line.
    app.session.selected_model = Some("pinned/model".to_string());
    if let Some(line) = line {
        app.autofix_status
            .insert("session-a".to_string(), line.to_string());
    }
    let mut harness = bar_harness(app);
    // A frame at the harness's own size first, then the one that is measured:
    // egui settles its fonts and the bar's item sizes over the first frames,
    // so a height read from a cold frame is not the bar's settled height.
    harness.run();
    harness.set_size(egui::vec2(width, 400.0));
    harness.run_steps(3);
    harness
        .get_by_label(codemason_gui::panels::status_bar::STATUS_BAR_LABEL)
        .rect()
        .height()
}

#[test]
fn test_status_bar_autofix_line_never_grows_the_bar() {
    // A wake-up summary quotes a forge's own words, which can be any length.
    // The bar is laid out wrapped, so a longer line would take room from the
    // items after it and push them onto a row of their own; the line has a
    // fixed slot, so what it says cannot cost the bar a row.
    //
    // Rows, not points: the same rows can be a few points taller or shorter
    // depending on which item is the tallest on them, so half a row is the
    // tolerance and a whole one is the failure.
    let long = "CI failed on the review-thread check of pull request 12345 after three \
                attempts, and the branch also conflicts with its target";
    let short = "Auto-fix: 1 watched";
    for width in [520.0, 700.0, 1600.0] {
        let brief = bar_height_with_autofix(width, Some(short));
        let quoted = bar_height_with_autofix(width, Some(long));
        assert!(
            (quoted - brief).abs() < DETAILS_MAX_ROW_HEIGHT / 2.0,
            "at {width} pt a long Auto-fix line made the bar {quoted} pt \
             against {brief} pt for a short one"
        );
    }
}

#[test]
fn test_status_bar_shows_a_watched_request_with_nothing_pending() {
    // Auto-fix on with no wake-up yet used to show nothing at all: the bar
    // only ever carried the last trigger. The binding itself is the fact, so
    // a watched request with nothing pending says so.
    use codemason_agent::autofix::TriggerKind;
    use codemason_app_core::autofix_panel::{AutofixMode, AutofixPanelView, AutofixRow};
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.session.session_id = Some("session-a".to_string());
    app.autofix_panel = AutofixPanelView {
        watched_count: 1,
        paused_count: 0,
        rows: vec![AutofixRow {
            session_id: "session-a".to_string(),
            session_title: "Session".to_string(),
            project_id: "project".to_string(),
            project: "codemason".to_string(),
            label: "PR #1".to_string(),
            title: "Fix the thing".to_string(),
            url: "https://github.com/owner/repo/pull/1".to_string(),
            repo: "github.com/owner/repo".to_string(),
            branch: "fix".to_string(),
            state: "open".to_string(),
            mode: AutofixMode::On,
            watched: true,
            archived: false,
            last_trigger: None,
            automerge: false,
            attempts: TriggerKind::all().map(|kind| (kind, 0)),
            wakeups: Vec::new(),
            more_wakeups: false,
            history_unreadable: false,
            forge_status: None,
        }],
        watcher: Default::default(),
        read_error: None,
    };
    assert!(app.autofix_status.is_empty(), "no wake-up to report");
    let mut harness = bar_harness(app);
    harness.run();
    harness.get_by_label("Auto-fix: 1 watched");
}

#[test]
fn test_status_bar_autofix_state_is_a_chip_that_opens_the_pane() {
    // M6.4: the state was a bare muted string, so the bar stated Auto-fix's
    // condition in the same grey as any other aside. It is an assist chip now:
    // chip height, a button to a screen reader, and pressing it shows the pane
    // that carries the same facts in full - an assist chip that did nothing
    // when pressed would be the button-that-lies this plan keeps removing.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.session.session_id = Some("session-a".to_string());
    let line = "Auto-fix: 1 watched";
    app.autofix_status
        .insert("session-a".to_string(), line.to_string());
    app.set_autofix_panel_shown(false);
    let mut harness = bar_harness(app);
    harness.run();
    let chip = harness.get_by_label(line);
    assert_eq!(
        chip.accesskit_node().role(),
        egui::accesskit::Role::Button,
        "the Auto-fix state is a control, not a line of text"
    );
    assert!(
        (chip.rect().height() - codemason_gui::material::chip::DENSE_HEIGHT).abs() < 0.5,
        "it is a dense chip: {:?}",
        chip.rect()
    );
    chip.click();
    harness.run();
    assert_eq!(
        harness.state().1,
        Some(UiCommand::AutofixPanel),
        "a press asks for the pane that holds the same facts in full"
    );
    assert!(
        !harness.state().0.show_autofix_panel,
        "the bar asks; running the command is the shell's job"
    );
}

/// The status bar alone over `app`, keeping the command the last frame
/// returned, so a chip's click is seen without running (and persisting) it.
fn bar_harness(app: App) -> Harness<'static, (App, Option<UiCommand>)> {
    let palette = codemason_gui::palette::Palette::from_tokens(
        &codemason_app_core::theme_tokens::ThemeCatalog::builtin()
            .get("document-light")
            .expect("built-in"),
    );
    Harness::builder()
        .with_size(egui::vec2(1600.0, 400.0))
        .allow_missing_glyphs()
        .build_ui_state(
            move |ui, (app, command): &mut (App, Option<UiCommand>)| {
                if let Some(chosen) = status_bar_ui(ui, app, &palette) {
                    *command = Some(chosen);
                }
            },
            (app, None),
        )
}

#[test]
fn test_status_bar_autopilot_chip_click_asks_to_turn_it_off() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.session.autopilot_enabled = true;
    let mut harness = bar_harness(app);
    harness.run();
    harness.get_by_label("AUTO").click();
    harness.run();
    assert_eq!(harness.state().1, Some(UiCommand::Autopilot(false)));
}

#[test]
fn test_status_bar_details_chips_ask_for_their_toggle_and_stay_open() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.code_index_enabled = false;
    let mut harness = bar_harness(app);
    harness.run();
    harness
        .get_by_label(codemason_gui::panels::status_bar::DETAILS_LABEL)
        .click();
    harness.run();
    assert_eq!(
        harness.get_by_label("CDX").accesskit_node().toggled(),
        Some(Toggled::False)
    );
    harness.get_by_label("CDX").click();
    harness.run();
    assert_eq!(harness.state().1, Some(UiCommand::CodeIndex(true)));
    // The popup stays open, so another service can be flipped at once.
    harness.get_by_label("EDIT");
}

#[test]
fn test_status_bar_service_commands_turn_each_service_on_and_off() {
    for service in Service::ALL {
        // The chip runs a UI operation directly, so a click reaches the
        // backend instead of being queued as `/<command> on|off` text.
        assert_ne!(service.command(true), service.command(false));
        // The tooltip still names the equivalent typed command.
        let on = service.command_label(true);
        let off = service.command_label(false);
        assert!(on.ends_with(" on") && off.ends_with(" off"), "{on} / {off}");
        assert_eq!(on.trim_end_matches(" on"), off.trim_end_matches(" off"));
    }
}

#[test]
fn test_status_bar_chip_keeps_the_draft_and_the_details_popup_open() {
    let mut rig = rig(|_, app| {
        assert!(!app.session.autopilot_enabled);
        app.session.input = "half-written message".to_string();
        app.session.input_cursor = 4;
    });
    open_details(&mut rig);
    // Turning autopilot on adds the AUTO chip to the bar, before the Details
    // button: the popup must stay open regardless.
    rig.harness
        .get_all_by_label("AUTO")
        .next()
        .expect("AUTO chip")
        .click();
    rig.harness.run();
    let app = rig.harness.state().app();
    assert!(app.session.autopilot_enabled, "the chip ran /autopilot on");
    assert_eq!(app.session.input, "half-written message");
    assert_eq!(app.session.input_cursor, 4);
    assert_eq!(
        rig.harness.get_all_by_label("AUTO").count(),
        2,
        "the bar's AUTO chip and the still-open popup's"
    );
    rig.harness.get_by_label("EDIT");
}

/// A config write target in `target/temp`, so a YOLO toggle in a test never
/// writes the developer's real `~/.config/codemason/codemason.json`.
///
/// The target is preferred over the global file by
/// `Config::set_global_bool_key`, and it is cleared on drop. The write target
/// and the YOLO runtime flag are process-globals, so the guard holds the
/// binary-wide environment lock for as long as it lives.
struct ConfigWriteTarget {
    _lock: std::sync::MutexGuard<'static, ()>,
    _temp: tempfile::TempDir,
}

impl ConfigWriteTarget {
    fn enter(name: &str) -> Self {
        let lock = crate::global_env_lock();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
        let _ = std::fs::create_dir_all(&root); // INTENTIONAL: the scratch root may not exist yet
        let temp = tempfile::Builder::new()
            .prefix(name)
            .tempdir_in(&root)
            .expect("config scratch dir");
        codemason_config::Config::set_config_write_target(Some(temp.path().join("codemason.json")));
        Self {
            _lock: lock,
            _temp: temp,
        }
    }
}

impl Drop for ConfigWriteTarget {
    fn drop(&mut self) {
        codemason_config::Config::set_config_write_target(None);
        codemason_config::yolo::set_enabled(false);
        codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    }
}

#[test]
fn test_status_bar_details_lazy_tools_chip_shows_and_toggles_the_mode() {
    let _target = ConfigWriteTarget::enter("status-bar-lazy-tools");
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Off);
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let mut harness = bar_harness(app);
    harness.run();
    harness
        .get_by_label(codemason_gui::panels::status_bar::DETAILS_LABEL)
        .click();
    harness.run();

    // Off: the chip is a dense toggle in the off state and clicking asks for on.
    let chip = harness.get_by_label("LAZY");
    assert_eq!(chip.accesskit_node().toggled(), Some(Toggled::False));
    assert!(
        (chip.rect().height() - codemason_gui::material::chip::DENSE_HEIGHT).abs() < 0.5,
        "the LAZY chip is a dense chip: {:?}",
        chip.rect()
    );
    chip.click();
    harness.run();
    assert_eq!(harness.state().1, Some(UiCommand::LazyTools(true)));

    // On: the same chip reads on and clicking asks for off.
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::On);
    harness.run();
    assert_eq!(
        harness.get_by_label("LAZY").accesskit_node().toggled(),
        Some(Toggled::True)
    );
    harness.get_by_label("LAZY").click();
    harness.run();
    assert_eq!(harness.state().1, Some(UiCommand::LazyTools(false)));

    // Auto counts as enabled, since a session may be deferring.
    codemason_config::tools_lazy_load::set_mode(codemason_config::LazyLoadMode::Auto);
    harness.run();
    assert_eq!(
        harness.get_by_label("LAZY").accesskit_node().toggled(),
        Some(Toggled::True)
    );
}

#[test]
fn test_status_bar_yolo_toggle_is_a_chip_after_the_zoom_control() {
    let _target = ConfigWriteTarget::enter("status-bar-yolo");
    codemason_config::yolo::set_enabled(true);
    let rig = rig(|_, _| {});
    let chip = rig
        .harness
        .get_by_label(codemason_gui::panels::status_bar::YOLO_LABEL)
        .rect();
    let zoom = rig
        .harness
        .get_by_label(codemason_gui::panels::status_bar::ZOOM_LABEL)
        .rect();
    // The bar is laid out right to left, so the toggle sits to the zoom
    // control's left rather than where the summary text is.
    assert!(
        chip.right() <= zoom.left(),
        "YOLO chip {chip:?} is not left of the zoom control {zoom:?}"
    );
    assert!(
        chip.height() <= codemason_gui::material::chip::DENSE_HEIGHT + 0.5,
        "the toggle must not grow the bar: {chip:?}"
    );
}

#[test]
fn test_status_bar_yolo_toggle_switches_the_mode() {
    let _target = ConfigWriteTarget::enter("status-bar-yolo-click");
    codemason_config::yolo::set_enabled(false);
    let mut rig = rig(|_, _| {});
    let label = codemason_gui::panels::status_bar::YOLO_LABEL;
    assert_eq!(
        rig.harness.get_by_label(label).accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::False)
    );

    rig.harness.get_by_label(label).click();
    rig.harness.run();
    assert!(
        codemason_config::yolo::is_enabled(),
        "a click turns YOLO on"
    );
    assert!(
        rig.harness
            .state()
            .app()
            .status
            .contains(&status_text::yolo_mode(true))
    );
    assert_eq!(
        rig.harness.get_by_label(label).accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );

    rig.harness.get_by_label(label).click();
    rig.harness.run();
    assert!(
        !codemason_config::yolo::is_enabled(),
        "a second click turns it off"
    );
    assert!(
        rig.harness
            .state()
            .app()
            .status
            .contains(&status_text::yolo_mode(false))
    );
}

/// The turn's progress line lives at the right end of the ribbon's tab strip,
/// not in the status bar: the bar describes the window, the ribbon the turn.
#[test]
fn test_status_line_is_in_the_ribbon_not_the_status_bar() {
    const STATUS_LINE_LABEL: &str = codemason_gui::panels::status_bar::STATUS_LINE_LABEL;
    const STATUS_BAR_LABEL: &str = codemason_gui::panels::status_bar::STATUS_BAR_LABEL;
    let rig = rig(|_, app| app.status = "compacting...".to_string());
    let line = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::Status, STATUS_LINE_LABEL)
        .rect();
    let bar = rig
        .harness
        .get_by_role_and_label(egui::accesskit::Role::Status, STATUS_BAR_LABEL)
        .rect();
    assert!(
        line.bottom() <= bar.top(),
        "the status line {line:?} sits in the ribbon, above the bar {bar:?}"
    );
    // Drawn once: the bar no longer repeats the status text.
    assert_eq!(
        rig.harness.get_all_by_label("compacting...").count(),
        1,
        "the status text is drawn once, in the ribbon"
    );
}

/// A running research tracker named `name`, owned by session `session`, in
/// the web phase with a minute left.
fn live_run(name: &str, session: &str) -> codemason_app_core::research_progress::ResearchProgress {
    use codemason_app_core::research_progress::{ResearchProgress, SessionPhase, StepStatus};
    let mut run = ResearchProgress::new(name, "a topic");
    run.session_id = Some(session.to_string());
    run.apply(SessionPhase::Setup, StepStatus::Done, "ready");
    run.apply(
        SessionPhase::Web,
        StepStatus::Started,
        "web_phase_start (web phase deadline: 90s)",
    );
    run
}

/// R-39: the chip names the newest live run's phase, the web phase's time
/// left, and how many runs are going; nothing shows with none going.
#[test]
fn test_status_bar_research_chip_says_phase_and_count() {
    use codemason_gui::panels::status_bar::research_chip;
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    assert!(research_chip(&app, std::time::Instant::now()).is_none());
    app.research_progress.push(live_run("first", "a"));
    let mut done = live_run("done", "a");
    done.fail();
    app.research_progress.push(done);
    app.research_progress.push(live_run("second", "b"));
    let chip = research_chip(&app, std::time::Instant::now()).expect("a chip");
    assert!(chip.label.starts_with("Research: Web 1:"), "{}", chip.label);
    assert!(chip.label.ends_with(" - 2 running"), "{}", chip.label);
    assert_eq!(chip.name, "second");
    assert_eq!(chip.session_id.as_deref(), Some("b"));
}

/// R-39: a click on the chip scrolls the transcript to the run's card.
#[test]
fn test_status_bar_research_chip_click_scrolls_to_the_card() {
    let mut rig = rig(|_, app| {
        app.session.session_id = Some("s".to_string());
        let run = live_run("chip-run", "s");
        app.session.force_new_message = true;
        app.append_assistant_text(&run.render());
        app.research_progress.push(run);
        for line in 0..80 {
            // One message per line, so the transcript is long.
            app.session.force_new_message = true;
            app.append_assistant_text(&format!("filler message {line}"));
        }
    });
    rig.harness.run_steps(5);
    let card = "Codemason Research Tool: chip-run";
    assert!(
        rig.harness.query_all_by_label(card).next().is_none(),
        "the card starts scrolled out of view"
    );
    rig.harness.get_by_label_contains("Research: Web").click();
    rig.harness.run_steps(5);
    assert!(
        rig.harness.query_all_by_label(card).next().is_some(),
        "the click brought the card into view"
    );
}

#[path = "support_research_runs.rs"]
mod runs;

/// The chip counts the same steps as the card, and says how many runs go on
/// only when there is more than one.
#[test]
fn test_status_chip_shows_the_step() {
    use codemason_gui::panels::status_bar::research_chip;
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let label = |app: &App| {
        let chip = research_chip(app, std::time::Instant::now());
        chip.expect("a chip").label
    };
    app.research_progress.push(runs::comparison());
    assert_eq!(label(&app), "Research: 4 of 7");
    app.research_progress.push(runs::tracker());
    assert_eq!(label(&app), "Research: 4 of 6 - 2 running", "the newest");

    // A run that waits for the reader comes first, however old it is.
    app.research_reviews.push(waiting("small-suvs-uk"));
    assert_eq!(label(&app), "Research: waiting for your check - 2 running");
    let chip = research_chip(&app, std::time::Instant::now()).expect("a chip");
    assert_eq!((chip.name.as_str(), chip.review), ("small-suvs-uk", true));
    app.research_reviews.clear();

    let asked = codemason_research::recipe::RecipeEvent::stage(
        3,
        codemason_research::recipe::StageState::Failed,
        "clarification needed",
    );
    app.research_progress[0].apply_recipe(asked);
    assert_eq!(label(&app), "Research: 4 of 6 - 2 running", "it is ending");
    app.research_progress[0].apply_recipe(codemason_research::recipe::RecipeEvent::Question);
    assert_eq!(label(&app), "Research: waiting for your answer - 2 running");
    app.research_progress = vec![runs::stopped(runs::comparison())];
    assert!(research_chip(&app, std::time::Instant::now()).is_none());
}

/// The list of the run `name`, in session `s`, waiting to be checked.
fn waiting(name: &str) -> codemason_app_core::app::research_review::PendingReview {
    use codemason_app_core::app::research_review_edit::{
        Alternative, Property, RecipePlan, ResearchKind,
    };
    codemason_app_core::app::research_review::PendingReview {
        name: name.to_string(),
        topic: "small SUVs".to_string(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: String::new(),
            alternatives: vec![Alternative {
                name: "Ford Puma".to_string(),
                sites: 2,
                yours: false,
                named_by: Vec::new(),
            }],
            also_seen: Vec::new(),
            item_kind: String::new(),
            properties: vec![Property::named("Price")],
        },
        deadline: None,
        session_id: Some("s".to_string()),
    }
}

/// While a list waits, the chip opens it.
#[test]
fn test_status_chip_opens_the_waiting_check() {
    use codemason_gui::dialogs::research_review::COMPARE_TITLE;
    let mut rig = rig(|_, app| {
        app.session.session_id = Some("s".to_string());
        app.research_progress.push(runs::comparison());
        // Something typed keeps the screen from opening by itself.
        app.session.input = "a message".to_string();
        app.research_reviews.push(waiting("small-suvs-uk"));
    });
    rig.harness.run_steps(5);
    let open = |rig: &Rig| {
        rig.harness
            .query_all_by_label(COMPARE_TITLE)
            .next()
            .is_some()
    };
    assert!(!open(&rig));
    rig.harness
        .get_by_label("Research: waiting for your check")
        .click();
    rig.harness.run_steps(5);
    assert!(open(&rig));
}
