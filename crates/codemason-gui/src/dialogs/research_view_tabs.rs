//! The research viewer's tabs, and its Sources and Ask tabs (gap G4).
//!
//! The viewer ([`super::research_view`]) draws primary tabs over its body:
//! **Report** (the report itself), **Sources**, **Ask** and **Table**. A comparison
//! has **Comparison** before them, and a tracker **Updates** ([`viewer_tabs`]).
//!
//! - **Sources** lists the item's captured web sources by the `[#N]` the
//!   report cites them with, its title and host, and whether the report cites
//!   it. A row shows that source's captured text under the list.
//! - **Ask** is the item's question thread
//!   ([`App::research_ask`](codemason_app_core::app::App::research_ask)): each
//!   question and answer as a chat bubble. An answer's citations are chips
//!   that open the cited source in the Sources tab; a citation to a source
//!   the answer was not given is drawn as a caution chip. An answer the
//!   sources do not cover is an error banner. Every answer offers **Research
//!   this further**, which continues the item with the question as its
//!   follow-up. The composer at the foot sends a new question; a progress bar
//!   shows while it is answered.
//!
//! The tabs only draw and report what was asked ([`TabAction`]); the viewer
//! runs it once the dialog is drawn.
//!
//! Dependencies: `codemason-app-core` (the Ask state, the source metadata),
//! `egui`, and this crate's Material components.

use codemason_app_core::app::research_ask::{AskTurn, ResearchAskState, WebSourceMeta};
use codemason_app_core::app::research_documents::Edition;
use codemason_app_core::app::research_menu::ResearchKind;

use crate::material::button::{ButtonKind, button, focusable_small_button};
use crate::material::card::{BubbleRole, chat_bubble};
use crate::material::chip::{ChipKind, chip_dense};
use crate::material::feedback::{error_banner, linear_progress};
use crate::material::list::dense_item_option;
use crate::material::text_field::outlined_text_area;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// A tab of the viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewerTab {
    /// The ranking and the grid of a comparison.
    Comparison,
    /// The newsletters of a tracker.
    Updates,
    /// The report itself.
    #[default]
    Report,
    /// The item's captured sources.
    Sources,
    /// The item's questions.
    Ask,
    /// The item's extraction table (gap G7).
    Table,
}

impl ViewerTab {
    /// The tab's label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Comparison => "Comparison",
            Self::Updates => "Updates",
            Self::Report => "Report",
            Self::Sources => "Sources",
            Self::Ask => "Ask",
            Self::Table => "Table",
        }
    }
}

/// The tabs of an item of type `kind`, left to right. The first one opens first.
#[must_use]
pub const fn viewer_tabs(kind: ResearchKind) -> &'static [ViewerTab] {
    use ViewerTab::{Ask, Comparison, Report, Sources, Table, Updates};
    match kind {
        ResearchKind::Report => &[Report, Sources, Ask, Table],
        ResearchKind::Compare => &[Comparison, Report, Sources, Ask, Table],
        ResearchKind::Track => &[Updates, Report, Sources, Ask, Table],
    }
}

/// The labels of [`viewer_tabs`].
#[must_use]
pub fn tab_labels(kind: ResearchKind) -> Vec<&'static str> {
    viewer_tabs(kind).iter().map(|tab| tab.label()).collect()
}

/// The button of another tab that leads to the Report tab.
pub const SHOW_REPORT: &str = "Show the report";

/// The composer's label.
pub const ASK_FIELD_LABEL: &str = "Ask about this report";

/// The composer's send button.
pub const ASK_BUTTON: &str = "Send question";

/// An answer's action that continues the item with its question.
pub const RESEARCH_FURTHER: &str = "Research this further";

/// The banner on an answer the sources do not cover.
pub const NOT_COVERED: &str = "The sources do not cover this question.";

/// What the Sources tab says when the item captured no web sources.
pub const NO_SOURCES: &str = "This item has no captured web sources.";

/// What the Ask tab says above an empty thread.
pub const ASK_HINT: &str =
    "Answers come only from this item's captured sources and cite them as [#N].";

/// The composer's height, in points.
const COMPOSER_HEIGHT: f32 = 72.0;

/// What a tab asked for, run by the viewer once it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabAction {
    /// Send this question.
    Ask(String),
    /// Continue the item with this question as its follow-up.
    ResearchFurther(String),
    /// Show source `[#N]` in the Sources tab.
    ShowSource(usize),
    /// Extract the item's table with these columns (gap G7).
    Extract(Vec<codemason_app_core::app::research_extract::ExtractColumn>),
    /// Offer the report's section headings as columns (gap G7).
    SuggestColumns,
    /// Write the table as a CSV under the item's `export/` folder (gap G7).
    ExportCsv,
    /// Open the newsletter of this edition.
    OpenEdition(Edition),
    /// Open what this link of a document leads to.
    OpenLink(String),
    /// Go to the Report tab.
    ShowReport,
}

/// Draw the button that leads to the Report tab.
pub(super) fn show_report_button(ui: &mut egui::Ui, palette: &Palette) -> Option<TabAction> {
    let pressed = focusable_small_button(ui, palette, SHOW_REPORT, None).clicked();
    pressed.then_some(TabAction::ShowReport)
}

/// The host of `url`, or the URL itself when it has none.
fn host(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(url)
}

/// Draw the Sources tab.
///
/// # Arguments
///
/// * `ui` - the body's ui.
/// * `palette` - the colours.
/// * `sources` - each source's metadata and captured text.
/// * `report` - the report's markdown, to tell which sources it cites.
/// * `selected` - the `[#N]` whose text is shown; a row's click sets it.
pub fn sources_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    sources: &[(WebSourceMeta, String)],
    report: &str,
    selected: &mut Option<usize>,
) {
    if sources.is_empty() {
        crate::dialogs::material_hint(ui, palette, NO_SOURCES);
        return;
    }
    let list_height = (ui.available_height() * 0.4).max(0.0);
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_view_sources")
        .max_height(list_height)
        .show(ui, |ui| {
            for (meta, _) in sources {
                let cited = report.contains(&format!("[#{}]", meta.index));
                let label = format!(
                    "[#{}] {} - {} - {}",
                    meta.index,
                    meta.title,
                    host(&meta.url),
                    if cited { "cited" } else { "not cited" }
                );
                let on = *selected == Some(meta.index);
                if dense_item_option(ui, palette, 0.0, &label, on).clicked() {
                    *selected = Some(meta.index);
                }
            }
        });
    ui.add_space(space::MD);
    let Some((_, body)) = selected.and_then(|n| sources.iter().find(|(m, _)| m.index == n)) else {
        return;
    };
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_view_source_body")
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(body)
                        .size(text_size::BODY)
                        .color(rgb(palette.m3.on_surface)),
                )
                .wrap(),
            );
        });
}

/// Draw one answer's citations as chips.
fn citation_chips(ui: &mut egui::Ui, palette: &Palette, turn: &AskTurn) -> Option<TabAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        for n in &turn.cited {
            let unknown = turn.unknown_citations.contains(n);
            let (kind, label) = if unknown {
                (
                    ChipKind::Status {
                        on: false,
                        caution: true,
                    },
                    format!("[#{n}] not in sources"),
                )
            } else {
                (ChipKind::Assist, format!("[#{n}]"))
            };
            if chip_dense(ui, palette, kind, None, &label).clicked() && !unknown {
                action = Some(TabAction::ShowSource(*n));
            }
        }
    });
    action
}

/// Draw text in a bubble.
fn bubble_text(ui: &mut egui::Ui, palette: &Palette, role: BubbleRole, text: &str) {
    let colour = match role {
        BubbleRole::User => palette.m3.on_secondary_container,
        BubbleRole::Assistant => palette.m3.on_surface,
    };
    chat_bubble(role, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .size(text_size::BODY)
                    .color(rgb(colour)),
            )
            .wrap(),
        );
    });
}

/// Draw the Ask tab.
///
/// # Arguments
///
/// * `ui` - the body's ui.
/// * `palette` - the colours.
/// * `ask` - the item's thread.
/// * `composer` - the question being typed.
///
/// # Returns
///
/// What the tab asked for this frame, if anything.
pub fn ask_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    ask: &ResearchAskState,
    composer: &mut String,
) -> Option<TabAction> {
    let mut action = None;
    let thread_height =
        (ui.available_height() - COMPOSER_HEIGHT - crate::material::button::HEIGHT - space::LG)
            .max(0.0);
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_view_ask")
        .max_height(thread_height)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if ask.turns.is_empty() && ask.pending.is_none() {
                crate::dialogs::material_hint(ui, palette, ASK_HINT);
            }
            for (i, turn) in ask.turns.iter().enumerate() {
                ui.push_id(i, |ui| {
                    bubble_text(ui, palette, BubbleRole::User, &turn.question);
                    ui.add_space(space::SM);
                    if turn.covered {
                        bubble_text(ui, palette, BubbleRole::Assistant, &turn.answer);
                    } else {
                        let further = error_banner(ui, palette, NOT_COVERED, |ui| {
                            button(ui, palette, ButtonKind::Text, None, RESEARCH_FURTHER).clicked()
                        });
                        if further.inner {
                            action = Some(TabAction::ResearchFurther(turn.question.clone()));
                        }
                        if !turn.answer.is_empty() {
                            bubble_text(ui, palette, BubbleRole::Assistant, &turn.answer);
                        }
                    }
                    if let Some(chosen) = citation_chips(ui, palette, turn) {
                        action = Some(chosen);
                    }
                    if turn.covered
                        && button(ui, palette, ButtonKind::Text, None, RESEARCH_FURTHER).clicked()
                    {
                        action = Some(TabAction::ResearchFurther(turn.question.clone()));
                    }
                    ui.add_space(space::MD);
                });
            }
            if let Some(question) = &ask.pending {
                bubble_text(ui, palette, BubbleRole::User, question);
                ui.add_space(space::SM);
                linear_progress(ui, palette, None);
            }
            if let Some(error) = &ask.error {
                error_banner(ui, palette, error, |_| {});
            }
        });
    ui.add_space(space::MD);
    outlined_text_area(
        ui,
        palette,
        egui::Id::unique("codemason_research_view_ask_composer"),
        ASK_FIELD_LABEL,
        composer,
        COMPOSER_HEIGHT,
        None,
        false,
    );
    ui.add_space(space::SM);
    let can_send = ask.pending.is_none() && !composer.trim().is_empty();
    let send = ui
        .add_enabled_ui(can_send, |ui| {
            button(ui, palette, ButtonKind::Filled, None, ASK_BUTTON)
        })
        .inner;
    if send.clicked() {
        action = Some(TabAction::Ask(std::mem::take(composer).trim().to_string()));
    }
    action
}
