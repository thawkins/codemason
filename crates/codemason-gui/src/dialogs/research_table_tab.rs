//! The research viewer's Table tab (gap G7): an extraction table with one
//! row per captured source and one column per question.
//!
//! - The column bar has a chip per column; clicking one edits its name and
//!   instruction below the bar (**Save column**, **Remove column**).
//!   **+ Column** adds one, and **Suggest columns** offers the report's own
//!   section headings as chips that add themselves when clicked.
//! - **Extract table** extracts every source with the columns; a progress bar
//!   shows `done/total sources` while it runs.
//! - The grid's first column is the source (`[#N] title`), which opens that
//!   source in the Sources tab. Hovering a cell shows its supporting quote;
//!   a value whose quote was not found in the source carries an
//!   **unverified** badge. A click on a heading sorts by that column.
//! - **Export CSV** writes the table to the item's `export/` folder and shows
//!   the path; every extract also writes a CSV beside the report.
//!
//! The tab only draws and reports what was asked
//! ([`TabAction`]); the viewer runs it.
//!
//! Dependencies: `codemason-app-core` (the extraction state and table),
//! `egui`, and this crate's Material components.

use codemason_app_core::agent_rows::{RowTip, TipField, TipTone};
use codemason_app_core::app::research_extract::{ExtractColumn, ResearchExtractState, TableRow};

use crate::dialogs::research_view_tabs::TabAction;
use crate::material::badge::{BadgeTone, badge_at, badge_size};
use crate::material::button::{ButtonKind, button};
use crate::material::chip::{ChipKind, chip_dense};
use crate::material::feedback::{card_tooltip, error_banner, linear_progress};
use crate::material::table::{
    TableColumn, TableSort, column_widths, follow_focus, table_header, table_row, table_rows,
};
use crate::material::text_field::outlined_text_field;
use crate::metrics::space;
use crate::palette::Palette;

/// The chip that adds a column.
pub const ADD_COLUMN: &str = "+ Column";

/// The button that offers the report's headings as columns.
pub const SUGGEST_COLUMNS: &str = "Suggest columns";

/// The button that runs the extraction.
pub const EXTRACT_BUTTON: &str = "Extract table";

/// The button that writes the table as a CSV under the item's `export/`
/// folder.
pub const EXPORT_CSV: &str = "Export CSV";

/// The column editor's name field.
pub const COLUMN_NAME: &str = "Column name";

/// The column editor's instruction field.
pub const COLUMN_INSTRUCTION: &str = "What to extract from each source";

/// The column editor's save button.
pub const SAVE_COLUMN: &str = "Save column";

/// The column editor's remove button.
pub const REMOVE_COLUMN: &str = "Remove column";

/// The badge on a value whose quote was not found in its source.
pub const UNVERIFIED: &str = "unverified";

/// The grid's first heading.
pub const SOURCE_HEADING: &str = "Source";

/// What the tab says before the first extraction.
pub const TABLE_HINT: &str = "Add the columns to extract, then Extract table: each source \
becomes a row, and each cell is backed by a quote from its source.";

/// What the tab offers when the report has no headings to suggest.
pub const NO_SUGGESTIONS: &str = "The report has no section headings to suggest.";

/// The Table tab's own state, kept by the viewer.
#[derive(Debug, Clone, Default)]
pub struct TableDraft {
    /// The item the draft belongs to.
    pub item: String,
    /// The columns the next extraction uses.
    pub columns: Vec<ExtractColumn>,
    /// The column being edited: an index into `columns`, or `columns.len()`
    /// for a new one.
    pub editing: Option<usize>,
    /// The editor's fields.
    pub name: String,
    /// The editor's instruction field.
    pub instruction: String,
    /// Columns offered by Suggest columns, once asked for.
    pub suggestions: Option<Vec<ExtractColumn>>,
    /// The grid's sort.
    pub sort: Option<TableSort>,
}

impl TableDraft {
    /// Start the draft for `state`'s item from its saved columns.
    pub fn sync(&mut self, state: &ResearchExtractState) {
        if self.item == state.name {
            return;
        }
        *self = Self {
            item: state.name.clone(),
            columns: state
                .table
                .as_ref()
                .map(|table| table.columns.clone())
                .unwrap_or_default(),
            ..Self::default()
        };
    }

    /// Open the editor on column `index` (`columns.len()` for a new one).
    fn edit(&mut self, index: usize) {
        let column = self.columns.get(index);
        self.name = column.map(|c| c.name.clone()).unwrap_or_default();
        self.instruction = column.map(|c| c.instruction.clone()).unwrap_or_default();
        self.editing = Some(index);
    }

    /// Store the editor's column, then close the editor.
    fn save(&mut self) {
        let Some(index) = self.editing else {
            return;
        };
        let text = format!("{}: {}", self.name.trim(), self.instruction.trim());
        if let Some(column) = ExtractColumn::parse(&text) {
            if let Some(slot) = self.columns.get_mut(index) {
                *slot = column;
            } else {
                self.columns.push(column);
            }
        }
        self.editing = None;
    }
}

/// The value of `row`'s cell in grid column `column` (0 is the source).
fn sort_key(row: &TableRow, column: usize) -> String {
    match column.checked_sub(1) {
        None => format!("{:08}", row.source),
        Some(cell) => row
            .cells
            .get(cell)
            .map(|c| c.value.to_lowercase())
            .unwrap_or_default(),
    }
}

/// Draw the column bar, the suggestions and the column editor.
fn column_bar(ui: &mut egui::Ui, palette: &Palette, draft: &mut TableDraft) -> Option<TabAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        for index in 0..draft.columns.len() {
            let label = draft.columns[index].name.clone();
            let on = draft.editing == Some(index);
            if chip_dense(ui, palette, ChipKind::Filter { selected: on }, None, &label).clicked() {
                draft.edit(index);
            }
        }
        if chip_dense(ui, palette, ChipKind::Assist, None, ADD_COLUMN).clicked() {
            draft.edit(draft.columns.len());
        }
        if button(ui, palette, ButtonKind::Text, None, SUGGEST_COLUMNS).clicked() {
            action = Some(TabAction::SuggestColumns);
        }
    });
    if let Some(suggestions) = draft.suggestions.as_mut() {
        ui.add_space(space::SM);
        if suggestions.is_empty() {
            crate::dialogs::material_hint(ui, palette, NO_SUGGESTIONS);
        }
        let mut taken = None;
        ui.horizontal_wrapped(|ui| {
            for (index, column) in suggestions.iter().enumerate() {
                let label = format!("+ {}", column.name);
                if chip_dense(ui, palette, ChipKind::Assist, None, &label).clicked() {
                    taken = Some(index);
                }
            }
        });
        if let Some(index) = taken {
            let column = suggestions.remove(index);
            if !draft.columns.iter().any(|c| c.name == column.name) {
                draft.columns.push(column);
            }
        }
    }
    if let Some(index) = draft.editing {
        ui.add_space(space::SM);
        outlined_text_field(ui, palette, COLUMN_NAME, &mut draft.name, None, false);
        ui.add_space(space::SM);
        outlined_text_field(
            ui,
            palette,
            COLUMN_INSTRUCTION,
            &mut draft.instruction,
            None,
            false,
        );
        ui.add_space(space::SM);
        ui.horizontal(|ui| {
            if button(ui, palette, ButtonKind::Text, None, "Cancel").clicked() {
                draft.editing = None;
            }
            if index < draft.columns.len()
                && button(ui, palette, ButtonKind::Text, None, REMOVE_COLUMN).clicked()
            {
                draft.columns.remove(index);
                draft.editing = None;
            }
            if button(ui, palette, ButtonKind::Filled, None, SAVE_COLUMN).clicked() {
                draft.save();
            }
        });
    }
    action
}

/// Draw the Table tab.
///
/// # Arguments
///
/// * `ui` - the body's ui.
/// * `palette` - the colours.
/// * `state` - the item's extraction state.
/// * `draft` - the tab's own state.
///
/// # Returns
///
/// What was asked for this frame, if anything.
pub fn table_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &ResearchExtractState,
    draft: &mut TableDraft,
) -> Option<TabAction> {
    draft.sync(state);
    let mut action = column_bar(ui, palette, draft);
    ui.add_space(space::SM);
    if let Some((done, total)) = state.running {
        #[allow(clippy::cast_precision_loss)] // source counts are small
        let share = (total > 0).then_some(done as f32 / total as f32);
        linear_progress(ui, palette, share);
        crate::dialogs::material_hint(ui, palette, &format!("{done}/{total} sources"));
    } else {
        let ready = !draft.columns.is_empty() && draft.editing.is_none();
        let clicked = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, EXTRACT_BUTTON).clicked()
            })
            .inner;
        if clicked {
            action = Some(TabAction::Extract(draft.columns.clone()));
        }
    }
    if let Some(error) = &state.error {
        ui.add_space(space::SM);
        error_banner(ui, palette, error, |_| {});
    }
    ui.add_space(space::SM);
    let Some(table) = state.table.as_ref().filter(|t| !t.rows.is_empty()) else {
        crate::dialogs::material_hint(ui, palette, TABLE_HINT);
        return action;
    };
    ui.horizontal(|ui| {
        let busy = state.running.is_some();
        let clicked = ui
            .add_enabled_ui(!busy, |ui| {
                button(ui, palette, ButtonKind::Outlined, None, EXPORT_CSV).clicked()
            })
            .inner;
        if clicked {
            action = Some(TabAction::ExportCsv);
        }
        if let Some(csv) = &state.csv {
            crate::dialogs::material_hint(ui, palette, &format!("Saved as {csv}"));
        }
    });
    let mut columns = vec![TableColumn {
        label: SOURCE_HEADING,
        share: 1.5,
        min_width: 160.0,
        sortable: true,
    }];
    columns.extend(table.columns.iter().map(|column| TableColumn {
        label: column.name.as_str(),
        share: 1.0,
        min_width: 140.0,
        sortable: true,
    }));
    let widths = column_widths(&columns, ui.available_width());
    let mut order: Vec<&TableRow> = table.rows.iter().collect();
    if let Some(sort) = draft.sort {
        order.sort_by_cached_key(|row| sort_key(row, sort.column));
        if !sort.ascending {
            order.reverse();
        }
    }
    let height = ui.available_height();
    egui::ScrollArea::horizontal()
        .id_salt("codemason_research_table_grid")
        .show(ui, |ui| {
            if let Some(column) = table_header(ui, palette, &columns, &widths, draft.sort) {
                let ascending = draft
                    .sort
                    .is_none_or(|s| s.column != column || !s.ascending);
                draft.sort = Some(TableSort { column, ascending });
            }
            let rows_height = (height - crate::material::table::HEADER_HEIGHT).max(0.0);
            table_rows(
                ui,
                "codemason_research_table_rows",
                rows_height,
                order.len(),
                |ui, i| {
                    let row = order[i];
                    table_row(ui, palette, &widths, false, |ui, column| {
                        if let Some(picked) = cell(ui, palette, table, row, column) {
                            action = Some(picked);
                        }
                    });
                },
            );
        });
    action
}

/// Draw grid cell `column` of `row`.
fn cell(
    ui: &mut egui::Ui,
    palette: &Palette,
    table: &codemason_app_core::app::research_extract::ExtractTable,
    row: &TableRow,
    column: usize,
) -> Option<TabAction> {
    let Some(index) = column.checked_sub(1) else {
        let label = format!("[#{}] {}", row.source, row.title);
        let source = button(ui, palette, ButtonKind::Text, None, &label);
        follow_focus(ui, &source);
        return (source.clicked()).then_some(TabAction::ShowSource(row.source));
    };
    let value = row.cells.get(index).cloned().unwrap_or_default();
    let unverified = !value.value.is_empty() && !value.verified;
    let shown = if value.value.is_empty() {
        row.error
            .clone()
            .map_or_else(|| "-".to_string(), |e| format!("({e})"))
    } else {
        value.value.clone()
    };
    let rect = ui.max_rect();
    let badge = if unverified {
        badge_size(ui, UNVERIFIED).x + space::SM
    } else {
        0.0
    };
    ui.set_max_width((rect.width() - badge).max(0.0));
    let response = ui.add(
        egui::Label::new(shown.as_str())
            .truncate()
            .sense(egui::Sense::hover()),
    );
    if unverified {
        // The badge is painted, so the cell's name says it for a screen
        // reader.
        let name = format!("{shown}, {UNVERIFIED}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        badge_at(
            ui,
            palette,
            BadgeTone::Error,
            UNVERIFIED,
            rect.right(),
            rect.center().y,
        );
    }
    if response.hovered()
        && !value.quote.is_empty()
        && let Some(pointer) = ui.ctx().pointer_hover_pos()
    {
        let tip = RowTip {
            heading: table
                .columns
                .get(index)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            state: if value.verified {
                "quote found in the source".to_string()
            } else {
                "quote not found in the source".to_string()
            },
            tone: if value.verified {
                TipTone::Resting
            } else {
                TipTone::Alert
            },
            fields: vec![TipField {
                label: "Quote",
                value: value.quote.clone(),
            }],
            hint: None,
        };
        card_tooltip(ui.ctx(), &tip, pointer, palette);
    }
    None
}
