//! The research viewer's Updates tab: the editions of a tracker, newest first,
//! beside the newsletter of the open one.
//!
//! The first run of a tracker writes the list of what there is and no newsletter.
//! The tab then says so, and leads to the Report tab, which has the list.
//!
//! The viewer reads the files ([`ResearchDocuments`]) and draws the newsletter, as
//! it draws a report. This tab draws the list and what there is to say while there
//! is no newsletter to show.
//!
//! Dependencies: `codemason-app-core` (the editions), `egui`, and this crate's
//! Material components.

use codemason_app_core::app::research_documents::{Edition, Reading, ResearchDocuments};
use codemason_app_core::app::research_review_edit::plain_text;

use crate::dialogs::material_hint;
use crate::dialogs::research_view_tabs::{TabAction, show_report_button};
use crate::material::feedback::{error_banner, linear_progress};
use crate::material::list::dense_item_option;
use crate::metrics::space;
use crate::palette::Palette;

/// The title of the list of editions.
pub const EDITIONS_LABEL: &str = "Editions";

/// What the tab says after the first run of a tracker.
pub const NO_EDITIONS: &str = "There is no newsletter yet. The first run of a tracker writes the \
     current list, which is in the Report tab. The next run writes the first newsletter, with \
     what was added, changed or removed since.";

/// What the tab says while the files are read.
pub const READING_UPDATES: &str = "Reading the newsletters";

/// The width of the list of editions, in points.
const LIST_WIDTH: f32 = 150.0;

/// An edition as a reader sees it: its day, and which run of that day when it is
/// not the first.
#[must_use]
pub fn edition_label(edition: &Edition) -> String {
    match edition.run {
        0 | 1 => edition.date.clone(),
        run => format!("{}, run {run}", edition.date),
    }
}

/// Draw the tab.
///
/// # Arguments
///
/// * `ui` - the body's ui.
/// * `palette` - the colours.
/// * `documents` - the editions and the open newsletter.
/// * `newsletter` - draws the text of the open newsletter.
///
/// # Returns
///
/// What the tab asked for this frame, if anything.
pub fn updates_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    documents: &ResearchDocuments,
    newsletter: impl FnOnce(&mut egui::Ui, &str),
) -> Option<TabAction> {
    let editions = match &documents.editions {
        Reading::Ready(editions) => editions,
        Reading::NotAsked | Reading::Waiting => {
            material_hint(ui, palette, READING_UPDATES);
            linear_progress(ui, palette, None);
            return None;
        }
        Reading::Failed(why) => return unreadable(ui, palette, why),
    };
    if editions.is_empty() {
        material_hint(ui, palette, NO_EDITIONS);
        ui.add_space(space::SM);
        return show_report_button(ui, palette);
    }
    let mut action = None;
    let full = ui.available_rect_before_wrap();
    let mut list = full;
    list.set_width(LIST_WIDTH);
    let mut text = full;
    text.min.x = list.right() + space::MD;
    let down = |rect| {
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min))
    };
    let mut list_ui = ui.new_child(down(list));
    material_hint(&mut list_ui, palette, EDITIONS_LABEL);
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_view_editions")
        .show(&mut list_ui, |ui| {
            for edition in editions {
                let on = documents.edition.as_ref() == Some(edition);
                let label = edition_label(edition);
                if dense_item_option(ui, palette, 0.0, &label, on).clicked() && !on {
                    action = Some(TabAction::OpenEdition(edition.clone()));
                }
            }
        });
    let mut text_ui = ui.new_child(down(text));
    match &documents.newsletter {
        Reading::Ready(text) => newsletter(&mut text_ui, text),
        Reading::NotAsked | Reading::Waiting => {
            material_hint(&mut text_ui, palette, READING_UPDATES);
            linear_progress(&mut text_ui, palette, None);
        }
        Reading::Failed(why) => action = unreadable(&mut text_ui, palette, why).or(action),
    }
    action
}

/// Say `why` a file cannot be read, and lead to the report.
fn unreadable(ui: &mut egui::Ui, palette: &Palette, why: &str) -> Option<TabAction> {
    let why = plain_text(why);
    let banner = error_banner(ui, palette, &why, |ui| show_report_button(ui, palette));
    banner.inner
}
