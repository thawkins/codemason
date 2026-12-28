//! The pictures of the whole window that README.md shows. See `screenshots.rs`
//! for how pictures are made.
//!
//! They go to `target/temp/screenshots/readme`. After a visible change of the
//! window, make them again and copy them over the ones in `assets/screens`:
//!
//! ```text
//! cargo nextest run -p codemason-gui --features screenshots -E 'test(test_screenshots_readme::)'
//! cp target/temp/screenshots/readme/*.png assets/screens/
//! ```
//!
//! The project, its sessions and the conversation are made up.

#[path = "support_research_items.rs"]
mod items;
#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use codemason_agent::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSetupStep, ProviderSource};
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_app_core::transcript_prefs::Verbosity;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::palette::{Palette, rgb};
use codemason_gui::panel_windows::{TearOff, viewport_id};
use codemason_gui::theme::ThemeApplier;
use codemason_gui::{SharedShell, Shell};
use codemason_research::recipe::compare::{CellState, Comparison, Reason, render_report};
use codemason_types::event::Event;
use craft_ui::docking::{Action, Node};
use craft_ui::layout::SplitSize;
use egui_kittest::Harness;

/// The window's size in points at 100 per cent zoom. README.md shows it at
/// about half of its pixels.
const SIZE: egui::Vec2 = egui::vec2(1280.0, 840.0);

/// The margin of the harness, in pixels.
const MARGIN: u32 = 16;

/// The interface zoom the pictures are taken at, as the status bar's zoom
/// slider sets it: at 20 per cent the window shows more of itself in one
/// picture than it does at 100.
const ZOOM: f32 = 0.20;

const OLD: &str = "pub async fn get_parcel(id: ParcelId, db: Db) -> Result<Json<Parcel>> {
    let parcel = db.parcel(id).await?;
    Ok(Json(parcel))
}
";

const NEW: &str =
    "pub async fn get_parcel(id: ParcelId, db: Db, limit: Limiter) -> Result<Json<Parcel>> {
    limit.check(id.client()).await?;
    let parcel = db.parcel(id).await?;
    Ok(Json(parcel))
}
";

/// The workflow in the editor.
const WORKFLOW: &str = r#"{
  "version": 1,
  "name": "implement-and-review",
  "inputs": { "goal": { "required": true } },
  "roles": { "builder": { "agent": "general" }, "reviewer": { "agent": "general" } },
  "steps": {
    "build": { "type": "agent", "role": "builder", "prompt": "Implement: {{inputs.goal}}" },
    "test": { "type": "command", "run": "cargo nextest run" },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Does the change meet the goal? {{steps.build.output}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": { "type": "approval", "message": "Accept this change?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ]
}"#;

/// A finished call of `tool`.
fn call(tool: &str, input: serde_json::Value, output: &str) -> MessagePart {
    MessagePart::ToolCall {
        tool: tool.to_string(),
        call_id: format!("{tool}-{}", input.to_string().len()),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input,
            output: Some(
                serde_json::json!({ "output": output, "line_count": output.lines().count() }),
            ),
            error: None,
            duration_ms: Some(840),
        }),
    }
}

fn text(text: &str) -> MessagePart {
    MessagePart::Text {
        text: text.to_string(),
    }
}

/// The conversation of the session that is shown.
fn conversation(session: &str) -> Vec<Message> {
    let edit = serde_json::json!({
        "file_path": "src/routes/parcels.rs", "old_string": OLD, "new_string": NEW,
    });
    let test =
        serde_json::json!({ "command": "cargo nextest run", "description": "Run the tests" });
    vec![
        Message::user_text(
            session,
            "Add a rate limit to the parcel lookup: 60 requests a minute for each client.",
        ),
        Message::new(
            session,
            Role::Assistant,
            vec![
                text(
                    "The lookup has no limit yet. I check the client before the database is read.",
                ),
                call("Edit", edit, "Edited src/routes/parcels.rs"),
                call("Bash", test, "Starting 42 tests\n42 tests run: 42 passed"),
                text(
                    "The lookup now answers **429** above the limit, and all 42 tests pass.\n\n\
                     | Requests in a minute | Answer |\n| --- | --- |\n\
                     | 1 to 60 | `200` |\n| 61 and more | `429`, with `Retry-After` |",
                ),
            ],
        ),
    ]
}

/// Makes an empty Git repository, so that its sessions are a project of its own.
fn repository(folder: &Path) {
    std::fs::create_dir_all(folder).expect("folder");
    let git = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(folder)
        .status();
    assert!(git.expect("git").success());
}

/// Draws the window in the dark theme over the made-up project after `set_up`, and writes the picture
/// `<name>.png`.
/// What a picture shows besides the window itself.
#[derive(Default)]
struct Shot {
    /// The pane brought to the front in the dock.
    pane: Option<PaneId>,
    /// The dialog opened over the window.
    dialog: Option<fn(&egui::Context)>,
    /// The pane torn off into a window of its own: the picture is that window.
    tear: Option<PaneId>,
}

fn picture(name: &str, set_up: impl FnOnce(&mut App), is_ready: fn(&App) -> bool) {
    picture_of(name, Shot::default(), set_up, is_ready);
}

/// Draw the window for `name`, with what `shot` adds to it.
fn picture_of(name: &str, shot: Shot, set_up: impl FnOnce(&mut App), is_ready: fn(&App) -> bool) {
    let _config = support::scratch_global_config("{}");
    // The pictures show the LAZY status-bar chip: lazy tool loading on.
    codemason_config::tools_lazy_load::set_mode(
        codemason_config::tools_lazy_load::LazyLoadMode::On,
    );
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let scratch = support::Scratch::new();
    let root = scratch.dir().canonicalize().expect("folder");
    let (project, other) = (root.join("parcel-tracker"), root.join("docs-site"));
    repository(&project);
    repository(&other);
    let workflows = project.join(".codemason/workflows");
    std::fs::create_dir_all(&workflows).expect("folder");
    std::fs::write(workflows.join("implement-and-review.json"), WORKFLOW).expect("workflow");

    let mut app = support::make_app();
    app.cwd_path = project.clone();
    app.cwd = "~/parcel-tracker".to_string();
    app.launch_root = project.display().to_string();
    let sessions = app.session_processor.session_manager.clone();
    let mut session = String::new();
    // The last one is the newest.
    for (folder, title) in [
        (&other, "Rewrite the install guide"),
        (&project, "Research: message queues"),
        (&project, "Fix the flaky import test"),
        (&project, "Rate limit for parcel lookup"),
    ] {
        session = sessions.create_session(folder.clone()).expect("session").id;
        app.storage.update_session(&session, title).expect("title");
        std::thread::sleep(Duration::from_millis(5));
    }
    app.storage
        .create_messages(&conversation(&session))
        .expect("messages");
    app.load_session(&session).expect("the session is loaded");
    app.session.directory = project;
    app.configured_provider = Some(ConfiguredProvider {
        id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        source: ProviderSource::EnvVar,
    });
    app.session.selected_model = Some("anthropic/claude-sonnet-5-6".to_string());
    // The registry does not list this model, so the Context panel needs its size.
    app.session.selected_model_ctx_window = Some(1_000_000);
    app.session.provider_health.store(1, Ordering::Relaxed);
    app.status = "Ready".to_string();
    app.transcript_prefs.verbosity = Verbosity::High;
    app.sidebar.visible = true;
    app.theme = ThemeSelection::Named("document-dark".to_string());
    set_up(&mut app);

    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    // The left column is narrower here than by default: at this zoom its tabs
    // have room enough, and the transcript shows more of itself.
    let mut layout = default_layout();
    let Some(Node::Split { size, .. }) = &mut layout.root else {
        panic!("the left column is split off at the root");
    };
    *size = SplitSize::Ratio(0.20);
    if let Some(panel) = shot.pane {
        layout
            .apply(Action::Activate { panel })
            .expect("the panel in front");
    }
    let layout_file = scratch.dir().join("gui-layout.json");
    save_dock(&layout_file, &layout, &HiddenPanes::new()).expect("the layout is saved");
    let dialog = shot.dialog;
    let shell = Shell::new(app)
        .with_sources(events, logs, runtime.handle().clone())
        .with_layout_file(layout_file);
    let about = name == "about";
    let mut harness = Harness::builder()
        // At the zoom the window shows this many points, and the picture the
        // same number of pixels as it does at 100 per cent.
        .with_size(SIZE / ZOOM)
        .with_pixels_per_point(2.0)
        .allow_missing_glyphs()
        .with_context_setup(move |ctx| {
            // The interface scale, as `main_thread` sets it before the first
            // frame when the window restores the zoom the user chose.
            ctx.set_zoom_factor(ZOOM);
            // As the app's window does it (`main_thread`).
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
            // The dialog is state of the window, not of the App.
            if about {
                codemason_gui::dialogs::about::open(ctx);
            }
            if let Some(dialog) = dialog {
                dialog(ctx);
            }
        })
        .wgpu()
        .build_ui_state(
            |ui, shell: &mut SharedShell| shell.update(ui),
            SharedShell::new(shell),
        );
    let windows = shot
        .tear
        .map(|_| support::windows::FakeWindows::install(&harness.ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !is_ready(harness.state().shell().borrow().app()) {
        assert!(Instant::now() < deadline, "{name}: never ready");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.event(egui::Event::PointerGone);
    harness.run_steps(20);
    if let (Some(pane), Some(windows)) = (shot.tear, windows) {
        let ctx = harness.ctx.clone();
        harness.state().shell().borrow_mut().tear_off(
            &ctx,
            TearOff {
                pane,
                pointer: None,
            },
        );
        harness.run_steps(6);
        let window = windows.drawing(viewport_id(pane));
        torn_window_picture(name, move |ui| window(ui));
        return;
    }
    let image = harness.render().expect("the window is rendered");
    // Without the margin that the harness leaves around the window.
    let (width, height) = (image.width() - 2 * MARGIN, image.height() - 2 * MARGIN);
    let image = image::imageops::crop_imm(&image, MARGIN, MARGIN, width, height).to_image();
    let folder = crate::test_temp_root().join("screenshots/readme");
    std::fs::create_dir_all(&folder).expect("folder");
    let path = folder.join(format!("codemason-gui-{name}.png"));
    image.save(&path).expect("the picture is written");
}

/// The picture of a panel drawn in a window of its own.
///
/// # Arguments
///
/// * `name` - the file name, after `codemason-gui-`.
/// * `draw` - draws the panel, as the shell draws it in its window.
fn torn_window_picture(name: &str, draw: impl Fn(&mut egui::Ui) + 'static) {
    let tokens = Arc::new(
        ThemeCatalog::builtin()
            .get("document-dark")
            .expect("a built-in theme"),
    );
    let palette = Palette::from_tokens(&tokens);
    // The window's own size: a torn-off fixed tab opens 480 by 640 points, so
    // the picture is that window, not the main one at the interface zoom.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(480.0, 640.0))
        .with_pixels_per_point(2.0)
        .allow_missing_glyphs()
        .with_context_setup(move |ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
            ThemeApplier::default().sync(ctx, &tokens);
        })
        .wgpu()
        .build_ui(move |ui| {
            let window = ui.ctx().content_rect();
            ui.ctx()
                .layer_painter(egui::LayerId::background())
                .rect_filled(window, 0.0, rgb(palette.m3.surface));
            draw(ui);
        });
    harness.run_steps(20);
    harness.event(egui::Event::PointerGone);
    harness.run_steps(8);
    let image = harness.render().expect("the window is rendered");
    let (width, height) = (image.width() - 2 * MARGIN, image.height() - 2 * MARGIN);
    let image = image::imageops::crop_imm(&image, MARGIN, MARGIN, width, height).to_image();
    let folder = crate::test_temp_root().join("screenshots/readme");
    std::fs::create_dir_all(&folder).expect("folder");
    image
        .save(folder.join(format!("codemason-gui-{name}.png")))
        .expect("the picture is written");
}

/// The session map: every active session, what works and what waits.
#[test]
fn test_picture_readme_session_map() {
    picture_of(
        "session-map",
        Shot {
            pane: Some(PaneId::SessionMap),
            ..Shot::default()
        },
        |app| {
            let map = codemason_app_core::session_map::snapshot(
                app,
                codemason_app_core::session_map::Filters::default(),
            );
            app.session_map.snapshot = Some(Arc::new(map));
        },
        |_| true,
    );
}

/// The Code Index dialog over the window.
#[test]
fn test_picture_readme_code_index() {
    picture_of(
        "code-index",
        Shot {
            dialog: Some(codemason_gui::dialogs::code_index::open),
            ..Shot::default()
        },
        |app| {
            let root = app.cwd_path.clone();
            std::fs::write(
                root.join("rate_limit.rs"),
                "pub struct Limiter;\n\npub fn check(id: u64) -> bool {\n    id > 0\n}\n",
            )
            .expect("a source file");
            let config = codemason_codeindex::types::CodeIndexConfig {
                enabled: true,
                project_root: root.clone(),
                index_dir: root.join(".codemason").join("codeindex"),
                ..codemason_codeindex::types::CodeIndexConfig::default()
            };
            let index = codemason_codeindex::CodeIndex::open_in_memory(&config)
                .expect("an in-memory index");
            index
                .index_file(&root.join("rate_limit.rs"))
                .expect("the file is indexed");
            app.code_index = Some(Arc::new(index));
            app.code_index_enabled = true;
        },
        |_| true,
    );
}

/// A panel in a window of its own: the Context panel torn off.
#[test]
fn test_picture_readme_tear_off() {
    picture_of(
        "tear-off",
        Shot {
            tear: Some(PaneId::Context),
            ..Shot::default()
        },
        |app| codemason_gui::dock::set_flag(app, PaneId::Context, true),
        |app| app.show_context_panel && !app.session.context_refresh_inflight,
    );
}

/// The picture at the top of README.md: the About dialog over the window.
#[test]
fn test_picture_readme_about() {
    picture("about", |_| {}, |_| true);
}

#[test]
fn test_picture_readme_main() {
    picture("main", |_| {}, |_| true);
}

#[test]
fn test_picture_readme_workflow() {
    picture(
        "workflow",
        |app| {
            // Room for the canvas.
            app.sidebar.visible = false;
            app.edit_workflow("implement-and-review".to_string());
        },
        |app| app.workflow_editor.document.is_some() && !app.workflow_editor_busy(),
    );
}

#[test]
fn test_picture_readme_context() {
    picture(
        "context",
        |app| codemason_gui::dock::set_flag(app, PaneId::Context, true),
        |app| app.show_context_panel && !app.session.context_refresh_inflight,
    );
}

#[test]
fn test_picture_readme_provider() {
    let open = |app: &mut App| {
        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
            selected: 0,
            force_key_entry: false,
        });
    };
    picture("provider", open, |_| true);
}

/// A comparison of three made-up products.
fn queues() -> Comparison {
    let names = ["Lantern Queue", "Harbor Stream", "Pigeon Bus"];
    let properties = [("Throughput", 5), ("Running cost", 4), ("Replay", 3)];
    let mut comparison = items::comparison_of(&names, &properties);
    comparison.topic = "message queues for a small team".to_string();
    comparison.plan.item_kind = "message queue".to_string();
    let rows = [
        ["80,000 a second", "$40 a month", "7 days"],
        ["250,000 a second", "$190 a month", "30 days"],
        ["35,000 a second", "$15 a month", "no"],
    ];
    let cell = |value: &str| {
        let found = |site: &str| items::said(value, value, site, "queues");
        let pages = vec![found("maker.example"), found("magazine.example")];
        items::cell(CellState::Agreed, pages)
    };
    comparison.cells = rows.map(|row| row.map(cell).into()).into();
    comparison.scores = [[7, 8, 8], [10, 4, 10], [5, 10, 2]]
        .map(|row| row.map(Some).into())
        .into();
    comparison.verdict.reasons = vec![Reason {
        alternative: 0,
        text: "It is fast enough for a small team and costs a fifth of Harbor Stream.".to_string(),
    }];
    comparison
}

#[test]
fn test_picture_readme_research() {
    let open = |app: &mut App| {
        let item = app.cwd_path.join("research/message-queues");
        std::fs::create_dir_all(&item).expect("item");
        let json = serde_json::to_string(&queues()).expect("a comparison");
        std::fs::write(item.join("COMPARISON-2026-12-22.json"), json).expect("comparison");
        let markdown = render_report(&queues());
        let report = format!(
            "---\nname: message-queues\ntitle: Message queues\ntopic: message queues\n\
             status: complete\ntype: compare\ncreated: 2026-12-22T09:00:00Z\n\
             modified: 2026-12-22T09:00:00Z\n---\n\n{markdown}\n"
        );
        let path = item.join("RESEARCH-2026-12-22.md");
        std::fs::write(&path, report).expect("report");
        let opened = app.handle_event(Event::OpenResearchView {
            name: "message-queues".to_string(),
            path,
            markdown,
        });
        tokio::runtime::Handle::current().block_on(opened);
    };
    picture("research", open, |app| app.research_view.is_some());
}
