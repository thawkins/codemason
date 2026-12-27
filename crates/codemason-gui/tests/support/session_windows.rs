//! Several session transcripts in windows of one `egui::Context`, for the
//! bench `bench_session_windows` and the test `test_messages_windows`. The
//! transcripts themselves are also those of the bench's whole `Shell`.
//!
//! Each window has a viewport of its own, so egui keeps a cache of laid-out
//! text for each, as it does in the app. A window has an [`App`] of its own, so
//! that a frame is only the transcripts, without a swap of sessions.
//!
//! Dependencies: `egui`, `codemason-app-core` and [`MessagesView`].

use std::time::Instant;

use codemason_agent::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use codemason_app_core::app::App;
use codemason_app_core::message_lines::MESSAGE_STREAM_MIN_INTERVAL;
use codemason_gui::fonts;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::theme::{ThemeApplier, active_tokens};
use craft_ui::fonts::SystemFonts;
use egui::{RawInput, ViewportId, ViewportInfo};

/// The size of a session window, in points.
const WINDOW_SIZE: egui::Vec2 = egui::Vec2::new(720.0, 800.0);

/// What the streamed reply grows by in one step: 40 characters.
pub const DELTA: &str = "the reply goes on with **more** words. \n";

/// How far the streamed reply grows before it is cut back, in bytes, so that
/// a long run of steps measures a reply of an ordinary length.
pub const STREAM_LIMIT: usize = 4000;

/// One session and the view that draws it.
struct SessionWindow {
    app: App,
    view: MessagesView,
    id: ViewportId,
}

/// Transcripts in windows that share one context.
pub struct SessionWindows {
    ctx: egui::Context,
    theme: ThemeApplier,
    windows: Vec<SessionWindow>,
    /// The time of the next frame, in seconds.
    time: f64,
    /// The views' clock for the streaming throttle.
    clock: Instant,
    /// The length the first window's reply is cut back to.
    base_len: usize,
}

impl SessionWindows {
    /// `count` windows, each with a session of `messages` messages that shows
    /// its end. The first session is processing, as while it streams. The
    /// windows are drawn until their layout is stable.
    pub fn new(count: usize, messages: usize) -> Self {
        let ctx = egui::Context::default();
        fonts::install(&ctx, SystemFonts::AfterCraft);
        let windows: Vec<SessionWindow> = (0..count)
            .map(|index| {
                let sid = format!("s{index}");
                let mut app = super::make_app();
                app.session.messages = transcript(&sid, messages);
                app.session.session_id = Some(sid);
                app.session.is_processing = index == 0;
                SessionWindow {
                    app,
                    view: MessagesView::default(),
                    id: ViewportId::from_hash_of(("session window", index)),
                }
            })
            .collect();
        let base_len = windows.first().map_or(0, |w| reply(&w.app).len());
        let mut this = Self {
            ctx,
            theme: ThemeApplier::default(),
            windows,
            time: 0.0,
            clock: Instant::now(),
            base_len,
        };
        // egui makes the main viewport on its first pass and drops the children
        // that pass did not show, so it runs before any window exists.
        let input = this.input(ViewportId::ROOT);
        let mut output = this.ctx.run_ui(input, |_| {});
        output.textures_delta.clear();
        for _ in 0..10 {
            this.frame();
        }
        this
    }

    /// The view of window `index`.
    pub fn view(&self, index: usize) -> &MessagesView {
        &self.windows[index].view
    }

    /// Whether window `index` drew the last message of its session in its
    /// last frame, so that it shows the end of the transcript.
    pub fn shows_end(&self, index: usize) -> bool {
        let window = &self.windows[index];
        let messages = &window.app.session.messages;
        let first = window
            .view
            .first_visible_id()
            .and_then(|id| messages.iter().position(|message| message.id == id));
        first.is_some_and(|first| first + window.view.layout_count() == messages.len())
    }

    /// Append 40 characters to the last reply of window `index`, the way a
    /// streamed text delta does.
    pub fn stream(&mut self, index: usize) {
        let app = &mut self.windows[index].app;
        if let Some(MessagePart::Text { text }) = app
            .session
            .messages
            .last_mut()
            .and_then(|message| message.parts.last_mut())
            && text.len() > self.base_len + STREAM_LIMIT
        {
            text.truncate(self.base_len);
        }
        app.append_assistant_text(DELTA);
    }

    /// One frame: one pass for each window, without tessellation. The views'
    /// clock moves past the streaming throttle first, so an edited reply is
    /// rendered in this frame.
    pub fn frame(&mut self) {
        self.time += 1.0 / 60.0;
        self.clock += MESSAGE_STREAM_MIN_INTERVAL;
        for index in 0..self.windows.len() {
            let input = self.input(self.windows[index].id);
            let window = &mut self.windows[index];
            let theme = &mut self.theme;
            window.view.set_clock(self.clock);
            let mut output = self.ctx.run_ui(input, |ui| {
                theme.sync(ui.ctx(), &active_tokens(&window.app, ui.ctx()));
                let palette = palette_for(&window.app, ui.ctx());
                window.view.show(ui, &mut window.app, &palette);
                window.view.apply_actions(ui.ctx(), &mut window.app);
            });
            // Nothing is painted.
            output.textures_delta.clear();
        }
    }

    /// The input of the next pass of viewport `id`.
    fn input(&self, id: ViewportId) -> RawInput {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW_SIZE);
        let viewports = std::iter::once(ViewportId::ROOT)
            .chain(self.windows.iter().map(|window| window.id))
            .map(|id| (id, ViewportInfo::default()))
            .collect();
        RawInput {
            viewport_id: id,
            viewports,
            screen_rect: Some(screen),
            time: Some(self.time),
            ..RawInput::default()
        }
    }
}

/// The text of the last part of the last message.
fn reply(app: &App) -> &str {
    match app.session.messages.last().and_then(|m| m.parts.last()) {
        Some(MessagePart::Text { text }) => text,
        _ => "",
    }
}

/// `count` messages of session `sid`: prompts, replies with a code block and
/// replies with a tool call, in turn. The last one is a reply that ends in
/// text.
pub fn transcript(sid: &str, count: usize) -> Vec<Message> {
    let text_reply = |i: usize| {
        Message::new(
            sid,
            Role::Assistant,
            vec![MessagePart::Text {
                text: format!(
                    "## Step {i}\n\nThe change is in `src/lib.rs`:\n\n- it reads the file\n\
                     - it writes the result\n\n```rust\nfn step_{i}(input: &str) -> usize {{\n    \
                     input.lines().filter(|line| !line.is_empty()).count()\n}}\n```\n\n\
                     That keeps the callers as they were."
                ),
            }],
        )
    };
    let tool_reply = |i: usize| {
        Message::new(
            sid,
            Role::Assistant,
            vec![MessagePart::ToolCall {
                tool: "bash".to_string(),
                call_id: format!("call-{i}"),
                state: Box::new(ToolCallState {
                    status: ToolCallStatus::Completed,
                    input: serde_json::json!({ "command": format!("cargo check -p step_{i}") }),
                    output: Some(serde_json::json!("Finished")),
                    error: None,
                    duration_ms: Some(1200),
                }),
            }],
        )
    };
    (0..count)
        .map(|i| {
            if i + 1 == count {
                return text_reply(i);
            }
            match i % 3 {
                0 => Message::user_text(sid, format!("Please do step {i} of the plan.")),
                1 => text_reply(i),
                _ => tool_reply(i),
            }
        })
        .collect()
}
