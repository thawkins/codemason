//! The report of `/spec coverage` on an ended spec run, over the session map.
//!
//! The map opens it with a report that is already read, and draws it in its own
//! window. Its state is in egui memory. Esc, the backdrop and `Close` close it.
//!
//! Dependencies: `egui`, the Material dialog of [`super`], and the transcript's
//! markdown.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Id, ViewportId};
use egui_commonmark::CommonMarkCache;

use super::{Headline, material_modal_framed};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::palette::Palette;
use crate::panel_windows::frame_nr;
use crate::panels::messages::markdown_document;

/// Width of the dialog, in points.
const WIDTH: f32 = 640.0;

/// The open dialog.
#[derive(Clone)]
struct Open {
    title: String,
    /// The report as Markdown, or why there is none.
    report: Arc<Result<String, String>>,
    markdown: Arc<Mutex<CommonMarkCache>>,
    /// The window it is in.
    viewport: ViewportId,
    /// The frame it was last drawn in.
    frame: u64,
}

/// The egui memory slot of the [`Open`] dialog.
fn slot() -> Id {
    Id::unique("codemason_spec_coverage")
}

/// Whether the dialog is open and can be seen in the window being drawn.
///
/// # Arguments
///
/// * `ctx` - the context of the window.
///
/// # Returns
///
/// `false` also while the map that shows it is hidden, so that it takes no key
/// then.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    let open = ctx.data(|d| d.get_temp::<Open>(slot()));
    // Each window counts its own frames, so no other one can be asked about.
    open.is_some_and(|open| open.viewport == ctx.viewport_id() && open.frame + 1 >= frame_nr(ctx))
}

/// Open the dialog.
///
/// # Arguments
///
/// * `ctx` - the context of the window with the map.
/// * `spec_id` - the spec.
/// * `report` - the report as Markdown, or why there is none.
pub fn open(ctx: &egui::Context, spec_id: &str, report: Result<String, String>) {
    let open = Open {
        title: format!("Coverage of {spec_id}"),
        report: Arc::new(report),
        markdown: Arc::default(),
        viewport: ctx.viewport_id(),
        frame: frame_nr(ctx),
    };
    ctx.data_mut(|d| d.insert_temp(slot(), open));
    ctx.request_repaint();
}

/// Draw the dialog if it is open.
///
/// # Arguments
///
/// * `ctx` - the context of the window with the map.
/// * `palette` - the colours.
pub fn show(ctx: &egui::Context, palette: &Palette) {
    let Some(mut open) = ctx.data(|d| d.get_temp::<Open>(slot())) else {
        return;
    };
    let mut is_closed = false;
    let (modal, _) = material_modal_framed(
        ctx,
        palette,
        "codemason_spec_coverage_dialog",
        &open.title,
        WIDTH,
        Headline::Plain,
        &mut is_closed,
        |ui, _| match open.report.as_ref() {
            // The report links to no file, so no folder is needed.
            Ok(report) => {
                let mut cache = open.markdown.lock().unwrap_or_else(PoisonError::into_inner);
                markdown_document(ui, &mut cache, report, Path::new(""));
            }
            Err(e) => {
                let text = format!("The report could not be made: {e}");
                ui.label(egui::RichText::new(text).color(palette.error));
            }
        },
        |ui, is_closed| {
            dialog_actions(ui, |ui| {
                *is_closed = button(ui, palette, ButtonKind::Text, None, "Close").clicked();
            });
        },
    );
    if is_closed || modal.should_close() {
        ctx.data_mut(|d| d.remove::<Open>(slot()));
        ctx.request_repaint();
        return;
    }
    open.viewport = ctx.viewport_id();
    open.frame = frame_nr(ctx);
    ctx.data_mut(|d| d.insert_temp(slot(), open));
}
