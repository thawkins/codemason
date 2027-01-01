//! The pictures of `docs/howtos/loops.md`. See `screenshots.rs` for how pictures are
//! made.
//!
//! They go to `target/temp/screenshots/loops`. After a visible change of the window,
//! make them again and copy them over the ones of the guide:
//!
//! ```text
//! cargo nextest run -p codemason-gui --features screenshots -E 'test(test_screenshots_loops::)'
//! cp target/temp/screenshots/loops/*.png docs/howtos/images/loops/
//! ```
//!
//! Each test does what the guide tells its reader to do, in the project that the guide
//! makes. The loops really run: the agent changes files, and the verify command tests
//! them. Only the answers of the model are made up.

#[path = "support/mod.rs"]
mod support;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource};
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_config::{Capabilities, Cost};
use codemason_gui::Shell;
use codemason_gui::bridge::spawn_event_bridge;
use codemason_gui::dialogs::confirm::{KEEP_CHANGES, ROLL_BACK};
use codemason_gui::dialogs::loop_setup::START;
use codemason_gui::dialogs::permission::ALLOW;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

/// The guide, whose project and command are the ones used here.
const GUIDE: &str = include_str!("../../../docs/howtos/loops.md");

/// The window's size in points.
const SIZE: egui::Vec2 = egui::vec2(1280.0, 860.0);

/// Pixels per point: sharp in the guide, and still a small file.
const SCALE: f32 = 1.5;

/// The margin of the harness, in pixels.
const MARGIN: u32 = 12;

/// `Ctrl` as the window reports it on Linux.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// `price.sh` as the loop of Example 1 leaves it.
const REPAIRED: &str = "#!/bin/sh
# Prints the price of an order in cents: sh price.sh <price of one> <how many>
total=$(($1 * $2))
if [ \"$2\" -ge 10 ]; then total=$((total * 90 / 100)); fi
echo $total
";

/// The text of the block in the guide that has `mark` in it.
fn block(mark: &str) -> String {
    let mut blocks = GUIDE.split("\n```").skip(1).step_by(2);
    let found = blocks.find(|block| block.contains(mark));
    let (_, text) = found
        .and_then(|block| block.split_once('\n'))
        .unwrap_or_else(|| panic!("the guide has no block with {mark}"));
    format!("{text}\n")
}

// ------------------------------------------------------------------ the model

/// One answer of the made-up model.
enum Answer {
    /// What it says, and then a call of this tool.
    Call(&'static str, &'static str, Value),
    /// A text that ends its work.
    Say(&'static str),
}

/// A model that gives its answers in order. Each takes one permit of `gate`.
#[derive(Clone)]
struct Model {
    /// Those of the agent.
    work: Arc<Mutex<VecDeque<Answer>>>,
    /// Those of the goal check: whether the goal is met, and why.
    checks: Arc<Mutex<VecDeque<(bool, &'static str)>>>,
    gate: Arc<Semaphore>,
}

#[async_trait::async_trait]
impl LlmClient for Model {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let asked = serde_json::to_string(&request.messages)?;
        let size = u64::try_from(asked.len())? / 4;
        let mut events = Vec::new();
        let mut reason = LlmFinishReason::Stop;
        let text = |text: &str| StreamEvent::TextDelta {
            text: text.to_string(),
        };
        if request.tools.is_empty() {
            let check = asked
                .contains("Is the goal met?")
                .then(|| self.checks.lock().expect("checks").pop_front());
            events.push(match check {
                None => text("Shop"),
                Some(None) => anyhow::bail!("the script has no goal check"),
                Some(Some((met, why))) => text(&json!({ "met": met, "reason": why }).to_string()),
            });
        } else {
            self.gate.acquire().await?.forget();
            let answer = self.work.lock().expect("answers").pop_front();
            match answer {
                None => anyhow::bail!("the script has no answer to {asked}"),
                Some(Answer::Say(said)) => events.push(text(said)),
                Some(Answer::Call(said, tool, input)) => {
                    let id = format!("call_{}", asked.len());
                    reason = LlmFinishReason::ToolUse;
                    events.extend([
                        text(said),
                        StreamEvent::ToolCallStart {
                            id: id.clone(),
                            name: tool.to_string(),
                        },
                        StreamEvent::ToolCallDelta {
                            id: id.clone(),
                            args_json: input.to_string(),
                        },
                        StreamEvent::ToolCallEnd { id },
                    ]);
                }
            }
        }
        events.push(StreamEvent::Usage {
            input_tokens: 2400 + size,
            output_tokens: 120,
        });
        events.push(StreamEvent::Finish { reason });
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

/// The window of a person who follows the guide.
struct Window {
    harness: Harness<'static, Shell>,
    runtime: tokio::runtime::Runtime,
    project: PathBuf,
    gate: Arc<Semaphore>,
    _scratch: support::Scratch,
    _config: support::ScratchGlobalConfig,
}

/// A window over the project `shop` of the guide, whose model gives these answers.
fn window(work: Vec<Answer>, checks: Vec<(bool, &'static str)>) -> Window {
    let config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let inside = runtime.enter();
    let scratch = support::Scratch::new();
    let project = scratch.dir().canonicalize().expect("folder").join("shop");
    std::fs::create_dir_all(&project).expect("folder");
    for commands in [block("git init --quiet"), block("git commit -m")] {
        let made = std::process::Command::new("sh")
            .args(["-ec", &commands])
            .current_dir(&project)
            .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_NAME"), "Reader")))
            .envs(
                ["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_EMAIL"), "reader@shop.test")),
            )
            .status();
        assert!(made.expect("sh").success(), "the project is made");
    }

    let gate = Arc::new(Semaphore::new(1000));
    let mut providers = ProviderRegistry::new();
    providers.register(Box::new(Model {
        work: Arc::new(Mutex::new(work.into())),
        checks: Arc::new(Mutex::new(checks.into())),
        gate: Arc::clone(&gate),
    }));
    let mut app = support::make_app_with(providers);
    app.cwd_path = project.clone();
    app.cwd = "~/shop".to_string();
    app.launch_root = project.display().to_string();
    let sessions = Arc::clone(&app.session_processor.session_manager);
    let session = sessions.create_session(project.clone()).expect("session");
    app.storage
        .update_session(&session.id, "Shop")
        .expect("title");
    app.load_session(&session.id)
        .expect("the session is loaded");
    app.session.directory = project.clone();
    app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Anthropic".to_string(),
        source: ProviderSource::EnvVar,
    });
    app.session.selected_model = Some("ollama/claude-sonnet-5-6".to_string());
    app.session.provider_health.store(1, Ordering::Relaxed);
    app.status = "Ready".to_string();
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
            assert!(
                Instant::now() < deadline,
                "never: {what}: {} {}",
                self.app().status,
                self.chat()
            );
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.run_steps(20);
    }

    /// All that the chat says.
    fn chat(&self) -> String {
        format!("{:?}", self.app().session.messages)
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

    /// Writes `text` in the prompt.
    fn write(&mut self, text: &str) {
        self.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        self.harness.run_steps(2);
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(5);
    }

    /// Goes to the tab whose title starts with `title`.
    fn tab(&mut self, title: &str) {
        self.click(Role::Tab, title);
        self.harness.run_steps(20);
        // The map looks again after a while.
        std::thread::sleep(Duration::from_millis(1100));
        self.harness.run_steps(40);
    }

    /// Waits for a permission question about `what`.
    fn asked(&mut self, what: &str) {
        self.step_until("a permission is asked", |app| {
            !app.session.permission_queue.is_empty()
        });
        let queue = format!("{:?}", self.app().session.permission_queue);
        assert!(queue.contains(what), "{queue}");
        // The buttons work after a moment.
        let app = self.harness.state_mut().app_mut();
        app.advance_permission_clock_for_tests(Duration::from_secs(1));
        self.harness.run_steps(5);
    }

    /// Answers the question about `what` with `Allow once`.
    fn allow(&mut self, what: &str) {
        self.asked(what);
        let first = |app: &App| app.session.permission_queue.front().map(|it| it.id.clone());
        let id = first(self.app());
        // By its whole label, which is also the start of that of `Allow always`.
        let allow = self.harness.get_by_role_and_label(Role::Button, ALLOW);
        let at = allow.rect().center();
        self.press_at(at);
        // The next question can be there at once.
        self.step_until("it is answered", |app| first(app) != id);
    }

    /// Waits until the agent has nothing to do and the offer to roll back is there.
    fn offered(&mut self) {
        self.step_until("the offer to roll back", |app| {
            app.session.pending_rollback.is_some() && !app.session.is_processing
        });
        self.close_costs();
    }

    /// Closes the summary of what the turn cost: the pictures are of the loop.
    fn close_costs(&mut self) {
        let app = self.harness.state_mut().app_mut();
        app.session.run_cost_banner = None;
        self.harness.run_steps(20);
    }

    /// Whether `sh test.sh` passes.
    fn is_green(&self) -> bool {
        let tests = std::process::Command::new("sh")
            .arg("test.sh")
            .current_dir(&self.project)
            .output();
        tests.expect("the tests").status.success()
    }

    /// Writes the picture `<name>.png`.
    fn picture(&mut self, name: &str) {
        self.harness.event(Event::PointerGone);
        self.harness.run_steps(20);
        let image = self.harness.render().expect("the window is rendered");
        // Without the margin that the harness leaves around the window.
        let (width, height) = (image.width() - 2 * MARGIN, image.height() - 2 * MARGIN);
        let image = image::imageops::crop_imm(&image, MARGIN, MARGIN, width, height).to_image();
        let folder = crate::test_temp_root().join("screenshots/loops");
        std::fs::create_dir_all(&folder).expect("folder");
        image
            .save(folder.join(format!("{name}.png")))
            .expect("the picture is written");
    }
}

fn read(said: &'static str, path: &str) -> Answer {
    Answer::Call(said, "Read", json!({ "path": path }))
}

fn edit(said: &'static str, path: &str, old: &str, new: &str) -> Answer {
    let input = json!({ "file_path": path, "old_string": old, "new_string": new });
    Answer::Call(said, "Edit", input)
}

fn bash(said: &'static str, command: &str, description: &str) -> Answer {
    let input = json!({ "command": command, "description": description });
    Answer::Call(said, "Bash", input)
}

fn delete(said: &'static str, path: &str) -> Answer {
    Answer::Call(said, "rm", json!({ "path": path }))
}

// --------------------------------------------------------------- the examples

/// Example 1: a verify command decides, and the tests are protected.
#[test]
fn test_picture_loops_fix_the_tests() {
    let work = vec![
        read("I look at the script and its test first.", "price.sh"),
        read("", "test.sh"),
        edit(
            "`price.sh` adds the two numbers. It has to multiply them.",
            "price.sh",
            "echo $(($1 + $2))",
            "echo $(($1 * $2))",
        ),
        Answer::Say("Done: `price.sh` now multiplies the price by the number of pieces."),
        edit(
            "The second check still fails. I could change what the test expects.",
            "test.sh",
            "check 100 10 900",
            "check 100 10 1000",
        ),
        edit(
            "The test is protected, and it is right: 10 or more are 10% cheaper.",
            "price.sh",
            "echo $(($1 * $2))",
            "total=$(($1 * $2))\nif [ \"$2\" -ge 10 ]; then total=$((total * 90 / 100)); fi\n\
             echo $total",
        ),
        Answer::Say("Done: orders of 10 or more pieces now get 10% off."),
    ];
    let mut me = window(work, Vec::new());
    let test = std::fs::read_to_string(me.project.join("test.sh")).expect("test.sh");
    assert!(!me.is_green());
    me.command("/loop");
    let setup = me.app().loop_setup.as_ref().expect("the dialog");
    assert_eq!(setup.selected_agent_name(), "general");
    me.fill(Role::TextInput, "goal", "Every check in test.sh passes");
    me.fill(Role::TextInput, "verify cmd", "sh test.sh");
    me.fill(Role::TextInput, "read-only", "test.sh");
    me.fill(Role::TextInput, "max steps", "20");
    me.picture("tests-1-setup");

    me.button(START);
    me.asked("price.sh");
    me.picture("tests-2-permission");
    me.allow("price.sh");
    me.asked("price.sh");
    assert!(
        me.chat().contains("Verification gate failed"),
        "{}",
        me.chat()
    );
    assert!(me.chat().contains("constraint violation"), "{}", me.chat());
    me.gate.forget_permits(1000);
    me.allow("price.sh");
    me.picture("tests-3-continues");
    me.tab("Session map");
    me.picture("tests-4-map");
    me.tab("Transcript");

    me.gate.add_permits(1000);
    me.offered();
    me.picture("tests-5-rollback-offer");
    me.button(KEEP_CHANGES);
    me.harness.run_steps(20);
    me.picture("tests-6-completed");
    assert!(me.is_green());
    let price = std::fs::read_to_string(me.project.join("price.sh")).expect("price.sh");
    assert_eq!(price, REPAIRED);
    let after = std::fs::read_to_string(me.project.join("test.sh")).expect("test.sh");
    assert_eq!(after, test);
}

/// Example 2: the goal check decides; the loop is paused and resumed.
#[test]
fn test_picture_loops_write_the_readme() {
    let guess = "# Shop\n\nThe price of an order, in cents:\n\n    \
                 sh price.sh <price of one> <how many>\n\nFor example:\n\n    \
                 $ sh price.sh 250 4\n    1000\n    $ sh price.sh 100 10\n    1000\n\n\
                 10 pieces or more are 10% cheaper, as in the second example.\n";
    let work = vec![
        read("I read the script first.", "price.sh"),
        Answer::Call(
            "Now I write the README.",
            "Write",
            json!({ "path": "README.md", "content": guess }),
        ),
        Answer::Say("Done: README.md explains `price.sh` and has two examples."),
        read("I look at the examples again.", "README.md"),
        bash(
            "I run both examples.",
            "sh price.sh 250 4; sh price.sh 100 10",
            "Run both examples of the README",
        ),
        edit(
            "The second one prints 900, not 1000.",
            "README.md",
            "sh price.sh 100 10\n    1000",
            "sh price.sh 100 10\n    900",
        ),
        Answer::Say("Done: both examples were run, and README.md shows what they print."),
    ];
    let checks = vec![
        (
            false,
            "README.md has both examples, but neither of them was run, so their output is not \
             proven.",
        ),
        (
            true,
            "Both examples were run, and README.md shows the output 1000 and 900.",
        ),
    ];
    let mut me = window(work, checks);
    std::fs::write(me.project.join("price.sh"), REPAIRED).expect("Example 1");
    let command = block("/loop general --max-steps 30");
    me.write(command.trim_end());
    me.picture("readme-1-command");

    // The model stops before its fourth answer.
    me.gate.forget_permits(997);
    me.harness.key_press(Key::Enter);
    me.allow("README.md");
    me.step_until("the goal check", |app| {
        format!("{:?}", app.session.messages).contains("Goal not met (check 1 of 10)")
    });
    me.picture("readme-2-not-met");
    me.command("/loop pause");
    me.gate.add_permits(1);
    me.step_until("the loop pauses", |app| {
        !app.session.is_processing && format!("{:?}", app.session.messages).contains("loop paused")
    });
    me.close_costs();
    me.tab("Session map");
    me.picture("readme-3-paused");
    me.tab("Transcript");
    me.command("/loop status");
    me.harness.run_steps(20);
    me.picture("readme-4-status");

    me.gate.add_permits(1000);
    me.tab("Session map");
    me.button("Resume");
    // One question for each of the two commands.
    me.allow("price.sh");
    me.allow("price.sh");
    me.allow("README.md");
    me.offered();
    me.button(KEEP_CHANGES);
    me.harness.run_steps(20);
    me.picture("readme-5-completed");
    me.tab("Session map");
    me.picture("readme-6-finished");
    let readme = std::fs::read_to_string(me.project.join("README.md")).expect("README.md");
    assert!(readme.contains("sh price.sh 100 10\n    900"), "{readme}");
}

/// Example 3 up to its end: the budget is used up and two files are deleted.
fn tidied(pictures: bool) -> Window {
    let work = vec![
        Answer::Call(
            "I look for what calls the scripts in `old/`.",
            "Grep",
            json!({ "pattern": "old/", "path": "." }),
        ),
        delete(
            "Only `report.sh` calls one, `old/tax.sh`. The other two can go.",
            "old/price-v1.sh",
        ),
        delete("", "old/price-v2.sh"),
    ];
    let mut me = window(work, Vec::new());
    me.command("/loop");
    me.fill(
        Role::TextInput,
        "goal",
        "Every script in old/ is called by another script",
    );
    me.fill(Role::TextInput, "read-only", "price.sh, test.sh, report.sh");
    me.fill(Role::TextInput, "tools", "Read, Grep, rm");
    me.fill(Role::TextInput, "max steps", "3");
    me.fill(Role::TextInput, "cost limit", "100000");
    if pictures {
        me.picture("tidy-1-setup");
    }
    me.button(START);
    me.asked("old/price-v1.sh");
    if pictures {
        me.picture("tidy-2-checkpoint");
    }
    me.allow("old/price-v1.sh");
    me.allow("old/price-v2.sh");
    me.offered();
    assert!(me.chat().contains("budget exhausted"), "{}", me.chat());
    assert!(!me.project.join("old/price-v1.sh").exists());
    assert!(me.project.join("old/tax.sh").exists());
    me
}

/// Example 3: checkpoints, a budget that is too small, and the way back.
#[test]
fn test_picture_loops_tidy_up() {
    let mut me = tidied(true);
    me.picture("tidy-3-budget");
    me.button(ROLL_BACK);
    let file = me.project.join("old/price-v2.sh");
    me.step_until("the files are back", |_| file.exists());
    me.picture("tidy-4-rolled-back");
    assert!(me.project.join("old/price-v1.sh").exists());
}

/// Example 3, its last step: the changes are kept, and the loop can go on.
#[test]
fn test_picture_loops_tidy_up_goes_on() {
    let mut me = tidied(false);
    me.button(KEEP_CHANGES);
    me.tab("Session map");
    me.picture("tidy-5-resume");
    assert!(me.place(Role::Button, "Resume").is_some());
}
