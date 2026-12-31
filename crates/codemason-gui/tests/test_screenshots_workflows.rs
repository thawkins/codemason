//! The pictures of `docs/howtos/WORKFLOWS.md`. See `screenshots.rs` for how
//! pictures are made.
//!
//! They go to `target/temp/screenshots/workflows`. After a visible change of the
//! window, make them again and copy them over the ones of the manual:
//!
//! ```text
//! cargo nextest run -p codemason-gui --features screenshots -E 'test(test_screenshots_workflows::)'
//! cp target/temp/screenshots/workflows/*.png docs/howtos/images/workflows/
//! ```
//!
//! Each test does what the manual tells its reader to do. The workflows are read
//! from the manual itself, and they really run: the agents change files and the
//! commands test them. Only the model is made up ([`Script`]).

#[path = "support/mod.rs"]
mod support;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::task::AgentManager;
use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource};
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_app_core::workflow_pane::ItemText;
use codemason_config::{Capabilities, Cost};
use codemason_gui::Shell;
use codemason_gui::bridge::spawn_event_bridge;
use codemason_gui::dialogs::permission::ALLOW_ONCE;
use codemason_gui::dialogs::workflow_cancel::KEEP_RUN;
use codemason_gui::dialogs::workflow_editor::START;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow::{APPROVE, CANCEL_RUN, NOTE_LABEL, OPEN_SESSION};
use codemason_gui::panels::workflow_editor::dry_run::{RESULT, WOULD_COMPLETE};
use codemason_gui::panels::workflow_editor::proposal::{ACCEPT, SHOW_ON_CANVAS};
use codemason_gui::panels::workflow_editor::settings::{COMMAND, MESSAGE};
use codemason_gui::panels::workflow_editor::{
    ADD_APPROVAL, ADD_COMMAND, CREATE, DRY_RUN, NAME_LABEL, RUN, SAVE,
};
use codemason_gui::panels::workflow_widget::SHOW;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

/// The manual, whose workflows are the ones that run here.
const MANUAL: &str = include_str!("../../../docs/howtos/WORKFLOWS.md");

/// The window's size in points: high enough for the details of a step.
const SIZE: egui::Vec2 = egui::vec2(1280.0, 1130.0);

/// Pixels per point: sharp in the manual, and still a small file.
const SCALE: f32 = 1.5;

/// The margin of the harness, in pixels.
const MARGIN: u32 = 12;

/// `Ctrl` as the window reports it on Linux.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// The text of the block in the manual that has `mark` in it.
fn block(mark: &str) -> String {
    let mut blocks = MANUAL.split("\n```").skip(1).step_by(2);
    let found = blocks.find(|block| block.contains(mark));
    let (_, text) = found
        .and_then(|block| block.split_once('\n'))
        .unwrap_or_else(|| panic!("the manual has no block with {mark}"));
    format!("{text}\n")
}

// ------------------------------------------------------------------ the model

/// One answer of the made-up model: a call of this tool, or with [`SAY`] a text that
/// ends the turn.
struct Answer(&'static str, Value);

/// The "tool" of an answer that is a text.
const SAY: &str = "";

/// In the input of a tool: the revision that `workflow_read` gave last.
const REVISION: &str = "<revision>";

/// The answers of the made-up model: those to a prompt that has the first text in
/// it, in order.
type Script = Vec<(&'static str, Vec<Answer>)>;

/// The answers that are left, by the text in the prompt.
type Answers = Arc<Mutex<Vec<(&'static str, VecDeque<Answer>)>>>;

/// A model that follows a [`Script`]. Each answer takes one permit of `gate`.
#[derive(Clone)]
struct Model {
    answers: Answers,
    gate: Arc<Semaphore>,
}

/// The events of an answer that is only `text`.
fn say(text: &str) -> Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>> {
    let events = vec![
        StreamEvent::TextDelta {
            text: text.to_string(),
        },
        StreamEvent::Finish {
            reason: LlmFinishReason::Stop,
        },
    ];
    Box::pin(futures::stream::iter(events))
}

#[async_trait::async_trait]
impl LlmClient for Model {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.gate.acquire().await?.forget();
        let asked = serde_json::to_string(&request.messages)?;
        if request.tools.is_empty() {
            // It is asked for a title.
            return Ok(say("Greeter"));
        }
        let answer = {
            let mut answers = self.answers.lock().expect("answers");
            let mut scripts = answers.iter_mut();
            let script = scripts.find(|(mark, _)| asked.contains(mark));
            script.and_then(|(_, answers)| answers.pop_front())
        };
        let Some(Answer(name, input)) = answer else {
            anyhow::bail!("the script has no answer to {asked}");
        };
        if name == SAY {
            return Ok(say(input.as_str().expect("a text")));
        }
        let revision = asked.rsplit("Revision: ").next().unwrap_or_default();
        let end = revision.find(|it: char| !it.is_ascii_alphanumeric());
        let revision = &revision[..end.unwrap_or(revision.len())];
        let input = input.to_string().replace(REVISION, revision);
        let id = format!("call_{}", asked.len());
        let events = vec![
            StreamEvent::ToolCallStart {
                id: id.clone(),
                name: name.to_string(),
            },
            StreamEvent::ToolCallDelta {
                id: id.clone(),
                args_json: input,
            },
            StreamEvent::ToolCallEnd { id },
            StreamEvent::Finish {
                reason: LlmFinishReason::ToolUse,
            },
        ];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for Model {
    /// This one needs no key.
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Anthropic"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "claude-sonnet-5-6".to_string(),
            provider_id: "ollama".to_string(),
            name: "Claude Sonnet 5.6".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 200_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: None,
        }]
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(self.clone()))
    }
}

// ----------------------------------------------------------------- the window

/// The window of a person who follows the manual.
struct Window {
    harness: Harness<'static, Shell>,
    runtime: tokio::runtime::Runtime,
    project: PathBuf,
    gate: Arc<Semaphore>,
    _scratch: support::Scratch,
    _config: support::ScratchGlobalConfig,
}

/// A window over the project `greeter` of the manual with these workflows, whose
/// model follows `script`.
fn window(workflows: &[&str], script: Script) -> Window {
    let config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let inside = runtime.enter();
    let scratch = support::Scratch::new();
    let root = scratch.dir().canonicalize().expect("folder");
    let project = root.join("greeter");
    std::fs::create_dir_all(project.join(".codemason/workflows")).expect("folder");
    let git = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&project)
        .status();
    assert!(git.expect("git").success());
    std::fs::write(project.join("greet.sh"), block("echo \"Hello, $1!\"")).expect("greet.sh");
    std::fs::write(project.join("test.sh"), block("check() {")).expect("test.sh");
    for name in workflows {
        let path = project.join(format!(".codemason/workflows/{name}.json"));
        std::fs::write(path, block(&format!("\"name\": \"{name}\""))).expect("workflow");
    }

    let answers = script.into_iter().map(|(mark, it)| (mark, it.into()));
    let gate = Arc::new(Semaphore::new(1000));
    let mut providers = ProviderRegistry::new();
    providers.register(Box::new(Model {
        answers: Arc::new(Mutex::new(answers.collect())),
        gate: Arc::clone(&gate),
    }));
    let mut app = support::make_app_with(providers);
    app.offer_workflow_drafting();
    let processor = &app.session_processor;
    let manager = AgentManager::new(
        Arc::clone(&processor.event_bus),
        Arc::clone(processor),
        4,
        600,
    );
    assert!(processor.agent_manager.set(Arc::new(manager)).is_ok());
    app.cwd_path = project.clone();
    app.cwd = "~/greeter".to_string();
    app.launch_root = project.display().to_string();
    let sessions = Arc::clone(&app.session_processor.session_manager);
    let session = sessions.create_session(project.clone()).expect("session");
    app.storage
        .update_session(&session.id, "Greeter")
        .expect("title");
    app.load_session(&session.id)
        .expect("the session is loaded");
    app.session.directory = project.clone();
    app.configured_provider = Some(ConfiguredProvider {
        id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        source: ProviderSource::EnvVar,
    });
    app.session.selected_model = Some("anthropic/claude-sonnet-5-6".to_string());
    app.session.provider_health.store(1, Ordering::Relaxed);
    app.status = "Ready".to_string();
    // Room for the graph.
    app.sidebar.visible = false;
    app.theme = ThemeSelection::Named("document-dark".to_string());

    let bus = app.event_bus.subscribe();
    let lag = Arc::clone(&app.tui_event_lag);
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(SCALE)
        .allow_missing_glyphs()
        .with_context_setup(|ctx| {
            // As the app's window does it (`main_thread`).
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
        })
        .wgpu()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    // It ends with the runtime.
    drop(spawn_event_bridge(bus, harness.ctx.clone(), events_tx, lag));
    drop(inside);
    let mut window = Window {
        harness,
        runtime,
        project,
        gate,
        _scratch: scratch,
        _config: config,
    };
    window.harness.run_steps(5);
    window
}

impl Window {
    fn app(&self) -> &App {
        self.harness.state().app()
    }

    /// Draws frames until `done`.
    fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done(self.app()) {
            assert!(Instant::now() < deadline, "never: {what}: {}", self.run());
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.run_steps(20);
    }

    /// How the steps of the run on screen stand.
    fn run(&self) -> String {
        let run = self.app().workflow_pane.run.as_ref();
        run.map_or_else(String::new, |run| format!("{:?}", run.report))
    }

    /// Draws frames until the editor has nothing left to do.
    fn settle(&mut self) {
        self.harness.run_steps(3);
        self.step_until("the editor is done", |app| {
            let looks_up = app
                .edited_workflow_can_run()
                .is_err_and(|why| why.contains("Looking up"));
            !app.workflow_editor_busy() && !looks_up
        });
    }

    /// Where the usable control with this role and label is. A dialog can have a
    /// button of the same name as the pane behind it, and comes last.
    fn place(&self, role: Role, label: &str) -> Option<Pos2> {
        let mut nodes = self.harness.query_all_by_role(role).filter(|node| {
            let node = node.accesskit_node();
            !node.is_disabled() && node.label().is_some_and(|it| it.starts_with(label))
        });
        nodes.next_back().map(|node| node.rect().center())
    }

    fn press_at(&mut self, at: Pos2) {
        self.harness.hover_at(at);
        self.harness.drag_at(at);
        self.harness.drop_at(at);
        self.harness.run_steps(5);
    }

    /// Clicks the control whose label starts with `label`.
    fn click(&mut self, role: Role, label: &str) {
        let at = self.place(role, label);
        self.press_at(at.unwrap_or_else(|| panic!("{label} cannot be used")));
    }

    fn button(&mut self, label: &str) {
        self.click(Role::Button, label);
    }

    /// Types `text` in the place of what a field holds.
    fn fill(&mut self, role: Role, label: &str, text: &str) {
        self.click(role, label);
        self.harness.key_press_modifiers(CTRL, Key::A);
        self.harness.run_steps(2);
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    /// Runs a slash command.
    fn command(&mut self, command: &str) {
        let app = self.harness.state_mut().app_mut();
        self.runtime.block_on(app.execute_slash_command(command));
        self.harness.run_steps(5);
    }

    /// Clicks the last control with exactly this label.
    fn click_last(&mut self, role: Role, label: &str) {
        let nodes = self.harness.query_all_by_role_and_label(role, label);
        let last = nodes.last();
        let at = last.unwrap_or_else(|| panic!("{label} is not there"));
        let at = at.rect().center();
        self.press_at(at);
        self.harness.run_steps(20);
    }

    /// Sends `message` in the chat and waits for the end of the turn.
    fn say(&mut self, message: &str) {
        self.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        self.harness.run_steps(2);
        if self.app().session.run_cost_banner.is_some() {
            // The first key closes the summary of the turn before.
            self.harness.key_press(Key::Escape);
            self.harness.run_steps(2);
        }
        let before = self.app().session.workflow_cards.len();
        self.harness.event(Event::Text(message.into()));
        self.harness.run_steps(3);
        self.harness.key_press(Key::Enter);
        self.step_until("the agent hands it over", |app| {
            app.session.workflow_cards.len() > before && !app.session.is_processing
        });
        if self.app().session.run_cost_banner.is_some() {
            // The picture is of the chat, not of what the turn cost.
            self.harness.key_press(Key::Escape);
            self.harness.run_steps(20);
        }
    }

    /// Opens a workflow in the editor.
    fn edit(&mut self, name: &str) {
        self.command(&format!("/workflow edit {name}"));
        self.step_until("the workflow opens", |app| {
            app.workflow_editor.document.is_some()
        });
        self.settle();
    }

    /// Allows the commands that ask, until the run is `status`.
    fn allow_until(&mut self, status: DisplayStatus) {
        let is_there = move |app: &App| {
            let run = app.workflow_pane.run.as_ref();
            run.is_some_and(|run| run.report.status == status)
        };
        loop {
            self.step_until("the run goes on", |app| {
                is_there(app) || !app.session.permission_queue.is_empty()
            });
            if is_there(self.app()) {
                return;
            }
            self.allow();
        }
    }

    /// Answers `Allow once`.
    fn allow(&mut self) {
        let app = self.harness.state_mut().app_mut();
        app.advance_permission_clock_for_tests(Duration::from_secs(1));
        self.harness.run_steps(3);
        self.button(ALLOW_ONCE);
        self.harness.run_steps(3);
    }

    /// Selects a step of the run on its card.
    fn card(&mut self, step: &str) {
        self.button(&format!("{step}, "));
        self.harness.run_steps(20);
    }

    /// Turns the mouse wheel down, far, over the button that starts with `label`.
    fn scroll_down_at(&mut self, label: &str) {
        let at = self
            .harness
            .query_all_by_label_contains(label)
            .next_back()
            .expect("what the pointer is over")
            .rect()
            .center();
        self.harness.event(Event::PointerMoved(at));
        self.harness.run_steps(2);
        self.harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        self.harness.run_steps(20);
    }

    /// Writes the picture `<name>.png`.
    fn picture(&mut self, name: &str) {
        self.harness.event(Event::PointerGone);
        self.harness.run_steps(20);
        let image = self.harness.render().expect("the window is rendered");
        // Without the margin that the harness leaves around the window.
        let (width, height) = (image.width() - 2 * MARGIN, image.height() - 2 * MARGIN);
        let image = image::imageops::crop_imm(&image, MARGIN, MARGIN, width, height).to_image();
        let folder = crate::test_temp_root().join("screenshots/workflows");
        std::fs::create_dir_all(&folder).expect("folder");
        image
            .save(folder.join(format!("{name}.png")))
            .expect("the picture is written");
    }
}

/// The tests of the project pass.
fn is_green(project: &Path) -> bool {
    let tests = std::process::Command::new("sh")
        .arg("test.sh")
        .current_dir(project)
        .output();
    tests.expect("the tests").status.success()
}

fn read(path: &str) -> Answer {
    Answer("Read", json!({ "file_path": path }))
}

fn edit(path: &str, old: &str, new: &str) -> Answer {
    let input = json!({ "file_path": path, "old_string": old, "new_string": new });
    Answer("Edit", input)
}

/// The last answer of an agent, which ends its step.
fn done(summary: &str) -> Answer {
    Answer("agent_complete", json!({ "summary": summary }))
}

/// How often the step `id` of the run on screen was tried.
fn attempts(app: &App, id: &str) -> usize {
    let run = app.workflow_pane.run.as_ref().expect("a run");
    let tries = run.report.steps.iter().filter(|it| it.step == id);
    tries.count()
}

// --------------------------------------------------------------- the examples

/// Example 1: made in the editor with the mouse, with no model.
#[test]
fn test_picture_workflows_release_check() {
    let mut me = window(&[], Vec::new());
    me.harness.key_press_modifiers(Modifiers::ALT, Key::Num2);
    me.settle();
    me.fill(Role::TextInput, NAME_LABEL, "release-check");
    me.picture("release-check-1-name");

    me.button(CREATE);
    me.step_until("the editor opens", |app| {
        app.workflow_editor.document.is_some()
    });
    me.settle();
    me.button(ADD_COMMAND);
    me.button(ADD_APPROVAL);
    me.settle();
    me.picture("release-check-2-steps");

    me.card("command-1");
    me.fill(Role::MultilineTextInput, COMMAND, "sh test.sh");
    me.settle();
    me.picture("release-check-3-command");

    let from = me.harness.get_by_label("done, exit").rect().center();
    let to = me.place(Role::Button, "approval-1, ").expect("the card");
    me.harness.hover_at(from);
    me.harness.drag_at(from);
    for part in [0.3, 0.6, 1.0] {
        me.harness.hover_at(from.lerp(to, part));
    }
    me.harness.run_steps(2);
    me.harness.drop_at(to);
    me.harness.run_steps(5);
    me.card("approval-1");
    me.fill(
        Role::MultilineTextInput,
        MESSAGE,
        "The tests passed. Release it?",
    );
    me.button(SAVE);
    me.settle();
    me.picture("release-check-4-saved");

    me.button(RUN);
    me.settle();
    me.picture("release-check-5-start");
    me.button(START);
    me.step_until("the permission is asked", |app| {
        !app.session.permission_queue.is_empty()
    });
    me.harness
        .state_mut()
        .app_mut()
        .advance_permission_clock_for_tests(Duration::from_secs(1));
    me.picture("release-check-6-permission");
    me.allow_until(DisplayStatus::Waiting);
    me.card("approval-1");
    me.picture("release-check-7-approval");
    me.button(APPROVE);
    me.allow_until(DisplayStatus::Completed);
    me.picture("release-check-8-completed");
}

/// Example 2: a loop between a builder and a reviewer.
#[test]
// `${1:-stranger}` is shell, not a format string.
#[allow(clippy::literal_string_with_formatting_args)]
fn test_picture_workflows_build_and_review() {
    let script = vec![
        (
            "Make this change",
            vec![
                read("greet.sh"),
                edit("greet.sh", "$1", "${1:-stranger}"),
                done("greet.sh now greets a stranger when it gets no name."),
                read("test.sh"),
                edit(
                    "test.sh",
                    "check Ada \"Hello, Ada!\"\n",
                    "check Ada \"Hello, Ada!\"\ncheck \"\" \"Hello, stranger!\"\n",
                ),
                done("test.sh now also checks the greeting without a name."),
            ],
        ),
        (
            "Is this goal met",
            vec![
                read("test.sh"),
                done(
                    r#"{"verdict": "contradicted", "reason": "greet.sh is right, but test.sh does not check a call without a name."}"#,
                ),
                read("test.sh"),
                done(
                    r#"{"verdict": "confirmed", "reason": "greet.sh says \"Hello, stranger!\" without a name, and test.sh checks it."}"#,
                ),
            ],
        ),
    ];
    let mut me = window(&["build-and-review"], script);
    me.edit("build-and-review");
    me.picture("build-and-review-1-editor");
    me.card("review");
    me.picture("build-and-review-2-check");

    me.button(RUN);
    me.settle();
    me.fill(
        Role::TextInput,
        "goal",
        "say \"Hello, stranger!\" when there is no name",
    );
    me.picture("build-and-review-3-start");
    me.button(START);
    me.allow_until(DisplayStatus::Waiting);
    assert!(is_green(&me.project));
    assert_eq!(attempts(me.app(), "review"), 2);
    me.card("review");
    me.button("Attempt 1");
    me.scroll_down_at("Attempt 1");
    let reason = me
        .harness
        .query_all_by_label_contains("test.sh does not check")
        .next_back()
        .expect("the reason of the first attempt")
        .rect();
    assert!(me.harness.ctx.content_rect().contains_rect(reason));
    me.picture("build-and-review-4-review");
    me.button(OPEN_SESSION);
    me.harness.run_steps(20);
    me.picture("build-and-review-5-session");
    me.harness.key_press_modifiers(Modifiers::ALT, Key::Num2);
    me.harness.run_steps(20);
    me.card("accept");
    me.fill(Role::MultilineTextInput, NOTE_LABEL, "Looks good");
    me.picture("build-and-review-6-approval");
    me.button(APPROVE);
    me.allow_until(DisplayStatus::Completed);
}

/// Example 3: agents at the same time, and one that waits for all of them.
#[test]
fn test_picture_workflows_project_audit() {
    let script = vec![
        (
            "Combine these three reports",
            vec![done(
                "1. greet.sh:2 - an empty name gives \"Hello, !\". No test covers it.\n\
                 2. greet.sh:1 - there is no usage text.\n\
                 3. No security problems were found.",
            )],
        ),
        (
            "Look for security problems",
            vec![
                read("greet.sh"),
                done("No problems: greet.sh:2 quotes the name."),
            ],
        ),
        (
            "Look for behaviour without a test",
            vec![
                read("test.sh"),
                done("greet.sh:2: an empty name gives \"Hello, !\" and is not tested."),
            ],
        ),
        (
            "Look for missing or wrong documentation",
            vec![
                read("greet.sh"),
                done("greet.sh:1: nothing says how to call the script."),
            ],
        ),
    ];
    let mut me = window(&["project-audit"], script);
    me.edit("project-audit");
    me.picture("project-audit-1-editor");
    // The model takes its time.
    me.gate.forget_permits(1000);
    me.button(RUN);
    me.settle();
    me.picture("project-audit-2-start");
    me.button(START);
    me.step_until("three agents run", |app| {
        let run = app.workflow_pane.run.as_ref();
        run.is_some_and(|run| {
            let running = run.steps.iter().filter(|it| it.state.as_str() == "running");
            running.count() == 3
        })
    });
    me.picture("project-audit-3-parallel");
    me.button(CANCEL_RUN);
    me.picture("project-audit-4-cancel");
    me.button(KEEP_RUN);
    me.gate.add_permits(1000);
    me.allow_until(DisplayStatus::Completed);
    me.card("summary");
    me.picture("project-audit-5-summary");
}

/// Example 4: a loop around a command, which ends well.
#[test]
fn test_picture_workflows_fix_until_green() {
    let script = vec![
        (
            "fix greet.sh so that it passes",
            vec![
                read("greet.sh"),
                edit("greet.sh", "Hello $1", "Hello, $1"),
                done("Added the comma that was missing in greet.sh."),
                read("greet.sh"),
                edit("greet.sh", "$1\"", "$1!\""),
                done("Added the exclamation mark that was missing in greet.sh."),
            ],
        ),
        (
            "Write a commit message",
            vec![done("fix: greet with \"Hello, <name>!\" again")],
        ),
    ];
    let mut me = window(&["fix-until-green"], script);
    me.edit("fix-until-green");
    me.picture("fix-until-green-1-editor");
    std::fs::write(
        me.project.join("greet.sh"),
        "#!/bin/sh\necho \"Hello $1\"\n",
    )
    .expect("break");
    assert!(!is_green(&me.project));
    me.command("/workflow run fix-until-green");
    me.allow_until(DisplayStatus::Completed);
    assert!(is_green(&me.project));
    assert_eq!(attempts(me.app(), "verify"), 2);
    me.card("verify");
    me.picture("fix-until-green-2-completed");
}

/// Example 4 again, when no attempt succeeds.
#[test]
fn test_picture_workflows_fix_until_green_hands_over() {
    let failing = || done("I could not find the cause.");
    let script = vec![(
        "fix greet.sh so that it passes",
        vec![failing(), failing(), failing()],
    )];
    let mut me = window(&["fix-until-green"], script);
    std::fs::write(
        me.project.join("greet.sh"),
        "#!/bin/sh\necho \"Hello $1\"\n",
    )
    .expect("break");
    me.command("/workflow run fix-until-green");
    me.allow_until(DisplayStatus::Waiting);
    assert_eq!(attempts(me.app(), "verify"), 3);
    me.card("handover");
    me.picture("fix-until-green-3-handover");
}

/// The commands in the prompt, and what the editor says about a mistake.
#[test]
fn test_picture_workflows_commands_and_problems() {
    let names = ["build-and-review", "project-audit", "fix-until-green"];
    let mut me = window(&names, Vec::new());
    me.command("/workflow list");
    me.command("/workflow show fix-until-green");
    me.picture("commands-1-list");

    let path = me
        .project
        .join(".codemason/workflows/build-and-review.json");
    let text = std::fs::read_to_string(&path).expect("workflow");
    let wrong = text.replace(r#""role": "reviewer""#, r#""role": "revewer""#);
    assert_ne!(text, wrong);
    std::fs::write(&path, wrong).expect("workflow");
    me.edit("build-and-review");
    me.card("review");
    me.picture("problems-1-role");
}

/// Example 5: the agent drafts a workflow in the chat, and then proposes changes.
#[test]
fn test_picture_workflows_ask_the_agent() {
    let draft = json!({
        "version": 1,
        "name": "test-and-review",
        "description": "Run the tests, have them reviewed, then ask me.",
        "roles": { "reviewer": { "agent": "explore" } },
        "steps": {
            "test": { "type": "command", "run": "sh test.sh" },
            "review": {
                "type": "check",
                "role": "reviewer",
                "prompt": "Read greet.sh and test.sh. Does test.sh test enough?\n\
                           The tests printed:\n{{steps.test.output}}",
            },
            "accept": { "type": "approval", "message": "Release it?" },
        },
        "links": [
            { "from": "test", "on": "done", "to": "review" },
            { "from": "review", "on": "confirmed", "to": "accept" },
        ],
    });
    let changes = json!([
        { "op": "add_step", "id": "syntax", "step": {
            "type": "command", "run": "sh -n greet.sh",
        } },
        { "op": "add_link", "from": "syntax", "on": "done", "to": "test" },
        { "op": "set_step", "id": "accept", "step": {
            "type": "approval",
            "message": "Release it? The reviewer said:\n{{steps.review.output}}",
        } },
    ]);
    let script = vec![(
        "Draft a workflow named test-and-review",
        vec![
            Answer("workflow_read", json!({ "format": true })),
            Answer(
                "workflow_draft",
                json!({ "name": "test-and-review", "workflow": draft }),
            ),
            Answer(
                SAY,
                json!("I drafted it: the tests run, a reviewer judges them, and then you decide."),
            ),
            Answer("workflow_read", json!({ "name": "test-and-review" })),
            Answer(
                "workflow_propose",
                json!({ "name": "test-and-review", "revision": REVISION, "changes": changes }),
            ),
            Answer(
                SAY,
                json!("I proposed three changes. They wait for you above the editor."),
            ),
        ],
    )];
    let mut me = window(&[], script);
    // The one provider that is registered here.
    let app = me.harness.state_mut().app_mut();
    app.session.selected_model = Some("ollama/claude-sonnet-5-6".to_string());
    if let Some(provider) = &mut app.configured_provider {
        provider.id = "ollama".to_string();
    }
    let text = |me: &Window| {
        let open = me.app().workflow_editor.document.as_ref();
        open.expect("an open workflow").text().to_string()
    };

    // The manual says it in these words.
    let asked = block("Draft a workflow named test-and-review");
    me.say(asked.trim_end());
    me.picture("ask-the-agent-1-chat");
    me.click_last(Role::Button, SHOW);
    me.settle();
    me.picture("ask-the-agent-2-draft");
    let file = me.project.join(".codemason/workflows/test-and-review.json");
    assert!(!file.exists(), "only the person saves");
    me.button(SAVE);
    me.settle();
    assert!(file.exists());

    me.harness.key_press_modifiers(Modifiers::ALT, Key::Num1);
    me.harness.run_steps(20);
    let drafted = text(&me);
    me.say(block("Check the syntax of greet.sh first").trim_end());
    me.click_last(Role::Button, SHOW);
    me.settle();
    assert!(
        me.harness
            .query_by_label_contains("The agent proposes 3 changes")
            .is_some()
    );
    me.picture("ask-the-agent-3-changes");
    me.click_last(Role::CheckBox, SHOW_ON_CANVAS);
    me.settle();
    me.picture("ask-the-agent-4-canvas");
    assert_eq!(text(&me), drafted, "nothing changes before Accept");
    me.button(ACCEPT);
    me.settle();
    assert!(text(&me).contains("sh -n greet.sh"));
    me.picture("ask-the-agent-5-accepted");
}

/// A dry run of example 2, with one round of its loop.
#[test]
fn test_picture_workflows_dry_run() {
    let mut me = window(&["build-and-review"], Vec::new());
    me.edit("build-and-review");
    me.button(DRY_RUN);
    me.settle();
    for result in ["done", "done", "contradicted", "done", "done"] {
        me.click_last(Role::Button, result);
    }
    assert!(me.harness.query_by_label_contains(RESULT).is_some());
    assert!(
        me.harness
            .query_by_label_contains("attempt 2 of 3")
            .is_some()
    );
    me.picture("dry-run-1-second-attempt");
    me.click_last(Role::Button, "confirmed");
    me.click_last(Role::Button, "approved");
    let mut ends = me.harness.query_all_by_label_contains(WOULD_COMPLETE);
    assert!(ends.next().is_some());
    drop(ends);
    me.picture("dry-run-2-end");
    let runs = me.app().storage.workflow_runs(10).expect("runs");
    assert!(runs.is_empty(), "nothing was started");
}

/// The items of a For each step, of which one failed, dark and light.
#[test]
fn test_picture_workflows_for_each() {
    let mut me = window(&[], Vec::new());
    let files = r#"["README.md","docs/install.md","docs/usage.md","docs/faq.md","LICENSE"]"#;
    let workflow = json!({
        "version": 2,
        "name": "check-files",
        "inputs": { "files": { "default": files } },
        "steps": {
            "check": {
                "type": "foreach", "items": "{{inputs.files}}", "max_items": 20,
                "run": "echo \"Checking $CODEMASON_ITEM\" && test \"$CODEMASON_ITEM\" != docs/install.md",
            },
            "report": { "type": "approval", "message": "One file has mistakes. Go on?" },
        },
        "links": [{ "from": "check", "on": "failed", "to": "report" }],
    });
    let path = me.project.join(".codemason/workflows/check-files.json");
    std::fs::write(path, workflow.to_string()).expect("workflow");
    me.command("/workflow run check-files");
    me.command("/workflow view");
    me.allow_until(DisplayStatus::Waiting);
    me.card("check");
    me.click(Role::ListBoxOption, "2 docs/install.md");
    me.step_until("the output is read", |app| {
        app.workflow_pane.item_output() != ItemText::NotRead
    });
    me.picture("for-each-1-dark");
    let app = me.harness.state_mut().app_mut();
    app.theme = ThemeSelection::Named("document-light".to_string());
    me.harness.run_steps(20);
    me.picture("for-each-2-light");
}
