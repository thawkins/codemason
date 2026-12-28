//! The text selected in labels, kept apart for each window.
//!
//! egui keeps the label selections of all windows in one plugin,
//! [`LabelSelectionState`], which can only tell whether any window has one. A
//! selection in a panel window would then count for the main window as well:
//! its Ctrl+C and Ctrl+X would be withheld from the App, and text selected in
//! the prompt taken for the transcript's. A window that is closed with a
//! selection even leaves it there for good.
//!
//! So each window gets a [`LabelSelectionState`] of its own. egui's plugin holds
//! the one of the main window, and that of another window only while that window
//! is drawn. What egui does with it, and what [`has_selection`] and
//! `LabelSelectionState::clear_selection` see, is then the window being drawn.
//!
//! Dependencies: `egui` (its plugin hooks, which run in pairs around each pass,
//! also when a window is drawn inside the pass of another one).

use egui::text_selection::LabelSelectionState;
use egui::{ViewportId, ViewportIdMap};

/// Swaps the selection of a window in while that window is drawn.
#[derive(Debug, Default)]
struct SelectionPerWindow {
    /// The selections of the windows that are not being drawn, except that of
    /// the main window.
    kept: ViewportIdMap<LabelSelectionState>,
    /// The passes that have begun and not ended, the innermost last.
    passes: Vec<Pass>,
}

/// A pass that has begun.
#[derive(Debug)]
struct Pass {
    window: ViewportId,
    /// What egui's plugin held before; `None` for the main window, whose
    /// selection is there already.
    outer: Option<LabelSelectionState>,
}

/// Put `state` in egui's plugin.
///
/// # Returns
///
/// What was there before.
fn swap(ctx: &egui::Context, state: LabelSelectionState) -> LabelSelectionState {
    ctx.with_plugin::<LabelSelectionState, _>(|current| std::mem::replace(current, state))
        .unwrap_or_default()
}

impl egui::plugin::Plugin for SelectionPerWindow {
    fn debug_name(&self) -> &'static str {
        "codemason_label_selection_per_window"
    }

    // The input hook and not the begin of the pass, which egui's plugin sees
    // first.
    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let _app = crate::display_loss::app_code();
        let window = input.viewport_id;
        let outer = (window != ViewportId::ROOT)
            .then(|| swap(ctx, self.kept.remove(&window).unwrap_or_default()));
        self.passes.push(Pass { window, outer });
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let _app = crate::display_loss::app_code();
        // There is none for the pass in which this plugin was added.
        if let Some(Pass { window, outer }) = self.passes.pop()
            && let Some(outer) = outer
        {
            self.kept.insert(window, swap(ctx, outer));
        }
        // Forget the windows that were closed.
        self.kept
            .retain(|window, _| output.viewport_output.contains_key(window));
    }
}

/// Keep the label selections of the windows apart; later calls do nothing.
///
/// Call it before another window is drawn.
///
/// # Arguments
///
/// * `ctx` - the context that all windows share.
pub fn install(ctx: &egui::Context) {
    if ctx.with_plugin::<SelectionPerWindow, _>(|_| ()).is_none() {
        ctx.add_plugin(SelectionPerWindow::default());
    }
}

/// Whether text of a label is selected in the window being drawn, or in the main
/// window between frames. A click on a label counts: it leaves an empty
/// selection.
///
/// # Arguments
///
/// * `ctx` - the context, after [`install`].
///
/// # Returns
///
/// `true` while that window has a selection, whatever the others have.
#[must_use]
pub fn has_selection(ctx: &egui::Context) -> bool {
    ctx.with_plugin::<LabelSelectionState, _>(|state| state.has_selection())
        .unwrap_or(false)
}
