//! The cursor of a text field comes to rest.
//!
//! A blinking cursor costs two frames of its whole window every second, for as long as
//! the field has the keyboard. So when nothing was typed or clicked in a window for
//! [`REST_AFTER`] seconds, its cursor stays on the screen without blinking, and starts
//! to blink again with the next input.
//!
//! egui has one style for all windows, and asks it whether cursors blink while it
//! draws a field. So the style is set for each window before its pass begins, which
//! holds for every text field, in dialogs too.
//!
//! Dependencies: `egui` (its plugin hooks).

use egui::{Event, ViewportIdMap};

/// How long a cursor blinks after the last input in its window, in seconds.
pub const REST_AFTER: f64 = 10.0;

/// Sets for each pass whether cursors blink.
#[derive(Debug, Default)]
struct RestingCursor {
    /// When the last input came in each window, or when it was first drawn.
    last_input: ViewportIdMap<f64>,
    /// Whether the style was changed here. A style that never blinks is left alone.
    is_off: bool,
}

impl egui::plugin::Plugin for RestingCursor {
    fn debug_name(&self) -> &'static str {
        "codemason_resting_text_cursor"
    }

    // Before the pass begins, as each layer takes its style from the context.
    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let _app = crate::display_loss::app_code();
        let window = input.viewport_id;
        // As egui counts the time itself when the backend does not.
        let now = input
            .time
            .unwrap_or_else(|| ctx.input_for(window, |i| i.time) + f64::from(input.predicted_dt));
        let last = self.last_input.entry(window).or_insert(now);
        if input.events.iter().any(is_input) {
            *last = now;
        }
        let rests = now - *last >= REST_AFTER;
        if rests && ctx.global_style().visuals.text_cursor.blink {
            set_blink(ctx, false);
            self.is_off = true;
        } else if !rests && self.is_off {
            set_blink(ctx, true);
            self.is_off = false;
        }
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        let _app = crate::display_loss::app_code();
        // Forget the windows that were closed.
        self.last_input
            .retain(|window, _| output.viewport_output.contains_key(window));
    }
}

/// Let the cursors blink or not, in the dark and the light style.
fn set_blink(ctx: &egui::Context, blink: bool) {
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = blink);
}

/// Whether a person has typed, pasted or pressed something. Moving the pointer or
/// scrolling is none of it, nor is letting a key or a button go.
fn is_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::PasteImage(_)
            | Event::MiddleClickPaste { .. }
            | Event::PointerButton { pressed: true, .. }
            | Event::Touch {
                phase: egui::TouchPhase::Start,
                ..
            }
    )
}

/// Let the text cursors of all windows come to rest; later calls do nothing.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
pub fn install(ctx: &egui::Context) {
    if ctx.with_plugin::<RestingCursor, _>(|_| ()).is_none() {
        ctx.add_plugin(RestingCursor::default());
    }
}
