//! Material Design 3 list items, in a dense size for desktop lists.
//!
//! [`list_item`] draws one row: a headline, an optional supporting line
//! under it and optional trailing text at the right edge. A selected item
//! is filled with `secondary_container`; hovering or pressing one draws the
//! state layer.
//!
//! [`dense_item`] draws a compact legend row for breakdowns: an optional
//! disclosure triangle, an optional colour swatch, a headline and trailing
//! value columns aligned at the right edge. An expandable row is clickable.
//!
//! [`dense_item_option`] draws the same row as one option of a list box: it
//! is clickable and reports whether it is the selected one.
//! [`dense_table_option`] draws such an option as a two-column table row, so a
//! list of names and descriptions reads straight down both columns.
//!
//! [`avatar_list_item`] draws a taller, three-line row for browsing
//! entries: a letter avatar, the headline with a muted subtitle, a one-line
//! supporting text, a meta line the caller fills (chips, badges), and a
//! trailing slot (an action button). The selected item is filled with
//! `secondary_container` and carries a leading `primary` accent bar.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

use egui::{
    Align, Align2, Color32, CornerRadius, Label, Layout, Rect, Response, RichText, Role, Sense,
    Shape, Stroke, UiBuilder, Vec2, WidgetInfo,
};

use super::feedback::{SWATCH_RADIUS, SWATCH_SIZE, swatch_rect};
use super::{
    content_colour, elided_galley, label_large, paint_state_layer, state_opacity, supporting_role,
    text_galley,
};
use crate::icons::Icon;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// Height of a one-line item, in points.
pub const ONE_LINE_HEIGHT: f32 = 40.0;

/// Height of a two-line item (headline and supporting text), in points.
pub const TWO_LINE_HEIGHT: f32 = 56.0;

/// Horizontal padding inside an item, in points.
const PADDING: f32 = 16.0;

/// Smallest gap between the text and the trailing text, in points.
const TRAILING_GAP: f32 = 16.0;

/// Height of a [`dense_item`], in points.
pub const DENSE_HEIGHT: f32 = 22.0;

/// Height of a roomy [`dense_item_option_sized`] row, in points: twice
/// [`DENSE_HEIGHT`], for a list the pointer drives - the prompt's completion
/// popup - where each option should be a comfortable target rather than a
/// legend row.
pub const ROOMY_HEIGHT: f32 = 2.0 * DENSE_HEIGHT;

/// Width of each trailing value column of a [`dense_item`], in points.
pub const DENSE_COLUMN: f32 = 52.0;

/// The font a dense row's text is drawn in: one point above
/// [`text_size::SMALL`], so a legend of many rows stays readable.
fn row_font() -> egui::FontId {
    egui::FontId::proportional(text_size::SMALL + 1.0)
}

/// Width of the disclosure triangle's slot in a [`dense_item`], in points.
const DISCLOSURE_SLOT: f32 = 14.0;

/// Gap between a [`dense_item`]'s leading parts, in points.
const DENSE_GAP: f32 = 6.0;

/// Size of a dense row's leading icon, in points.
const ROW_ICON_SIZE: f32 = 16.0;

/// Space a dense row's leading icon takes before its headline: the icon and
/// the gap after it, in points.
const ICON_SLOT: f32 = ROW_ICON_SIZE + DENSE_GAP;

/// Space before a `dense_row`'s headline, in points: the disclosure slot
/// and the swatch, whether or not the row has either.
///
/// A caller that draws a second line under a dense row indents it by
/// this so the line starts under the headline rather than ragged to the left
/// of it.
pub const HEADLINE_INDENT: f32 = DISCLOSURE_SLOT + SWATCH_SIZE + DENSE_GAP;

/// Whether a [`dense_item`] opens to show rows under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disclosure {
    /// The row has nothing under it; it is not clickable.
    None,
    /// The row has rows under it, hidden; a click shows them.
    Collapsed,
    /// The row has rows under it, shown; a click hides them.
    Expanded,
}

/// Draw a list item.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the item fills its available width.
/// * `palette` - the colours.
/// * `headline` - the item's text, also its accessible name.
/// * `supporting` - an optional second line under the headline.
/// * `trailing` - optional trailing text, e.g. a size or a price.
/// * `selected` - whether the item is the selected one.
///
/// # Returns
///
/// The item's response; `clicked()` and `double_clicked()` report clicks.
pub fn list_item(
    ui: &mut egui::Ui,
    palette: &Palette,
    headline: &str,
    supporting: Option<&str>,
    trailing: Option<&str>,
    selected: bool,
) -> Response {
    list_item_with(
        ui,
        palette,
        headline,
        supporting,
        trailing,
        selected,
        |_| (),
    )
    .0
}

/// Draw a list item with a trailing slot for a widget (a badge, an action
/// button) beside the text.
///
/// The text column stops before the slot, so a row with a wide slot cuts
/// its headline with an ellipsis instead of running under it. The slot's
/// widgets are drawn after the item, so a click on one is the slot's, not
/// the item's.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the item fills its available width.
/// * `palette` - the colours.
/// * `headline` - the item's text, also its accessible name.
/// * `supporting` - an optional second line under the headline.
/// * `trailing` - optional trailing text, left of the slot.
/// * `selected` - whether the item is the selected one.
/// * `slot` - draws the trailing slot; its value is returned.
///
/// # Returns
///
/// The item's response (`clicked()` and `double_clicked()` report clicks on
/// the item), and what `slot` returned.
pub fn list_item_with<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    headline: &str,
    supporting: Option<&str>,
    trailing: Option<&str>,
    selected: bool,
    slot: impl FnOnce(&mut egui::Ui) -> R,
) -> (Response, R) {
    list_item_inked(
        ui,
        palette,
        headline,
        supporting,
        trailing,
        selected,
        ListColors::for_state(palette, selected),
        slot,
    )
}

/// The colours a list item is drawn in, when it does not sit on one of the
/// Material surfaces its usual roles belong to.
#[derive(Debug, Clone, Copy)]
pub struct ListColors {
    /// The headline's colour.
    pub content: Color32,
    /// The supporting line's, the trailing text's and the state layer's.
    pub variant: Color32,
    /// The fill of a selected item, when there is one.
    pub selected_fill: Option<Color32>,
}

impl ListColors {
    /// The colours of an item on the window's own surfaces: `on_surface` (or
    /// `on_secondary_container` when selected) for the headline, the
    /// supporting role for the second line, and `secondary_container` for a
    /// selected item's fill.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// The colours of an ordinary item; selected-ness is [`Self::selected`].
    #[must_use]
    pub fn normal(palette: &Palette) -> Self {
        Self {
            content: rgb(palette.m3.on_surface),
            variant: rgb(palette.m3.on_surface_variant),
            selected_fill: Some(rgb(palette.m3.secondary_container)),
        }
    }

    /// A selected item's colours: `on_secondary_container` for both the
    /// headline and the supporting line, on `secondary_container`.
    ///
    /// Both lines take `on_secondary_container`, as
    /// [`supporting_role`] gives it, rather than keeping `on_surface_variant`:
    /// that role is checked against the `surface` roles, and on
    /// `secondary_container` it falls below AA in several themes.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// The colours for a selected item.
    #[must_use]
    pub fn selected(palette: &Palette) -> Self {
        Self {
            content: rgb(palette.m3.on_secondary_container),
            variant: rgb(palette.m3.on_secondary_container),
            selected_fill: Some(rgb(palette.m3.secondary_container)),
        }
    }

    /// The colours of an item on the window's own surfaces, selected or not.
    ///
    /// This is what [`list_item`] and [`list_item_with`] draw with, so a
    /// selected row takes its own ink rather than the ordinary one.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    /// * `selected` - whether the item is the selected one.
    ///
    /// # Returns
    ///
    /// [`Self::selected`] for the selected row, [`Self::normal`] otherwise.
    #[must_use]
    pub fn for_state(palette: &Palette, selected: bool) -> Self {
        if selected {
            Self::selected(palette)
        } else {
            Self::normal(palette)
        }
    }
}

/// Draw a list item in `colours` rather than in the roles an item on a
/// Material surface takes.
///
/// A surface whose fill is not one of the `surface` roles - a tooltip's
/// `inverse_surface`, say - cannot use those roles for its text: only
/// `inverse_on_surface` and `inverse_primary` are checked against
/// `inverse_surface` for contrast. The item is otherwise exactly
/// [`list_item_with`]'s: same height, same trailing slot, same accessible
/// name, description and selected state.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the item fills its available width.
/// * `palette` - the colours (for the disabled state's opacity).
/// * `headline` - the item's text, also its accessible name.
/// * `supporting` - an optional second line under the headline.
/// * `trailing` - optional trailing text, left of the slot.
/// * `selected` - whether the item is the selected one.
/// * `colours` - the ink the item is drawn in.
/// * `slot` - draws the trailing slot; its value is returned.
///
/// # Returns
///
/// The item's response and what `slot` returned.
pub fn list_item_inked<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    headline: &str,
    supporting: Option<&str>,
    trailing: Option<&str>,
    selected: bool,
    colours: ListColors,
    slot: impl FnOnce(&mut egui::Ui) -> R,
) -> (Response, R) {
    let height = if supporting.is_some() {
        TWO_LINE_HEIGHT
    } else {
        ONE_LINE_HEIGHT
    };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(Role::ListItem, ui.is_enabled(), selected, headline));
    // egui passes `selected` on for tabs and options only; a list item
    // states it itself, so assistive technology hears the selected row.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(selected);
        // The painted second line and trailing text, for screen readers.
        let description: Vec<&str> = [supporting, trailing].into_iter().flatten().collect();
        if !description.is_empty() {
            node.set_description(description.join(", "));
        }
    });
    // The fill and the state layer go under the text and the slot; they are
    // painted last, once the slot's width is known.
    let background = ui.painter().add(Shape::Noop);
    // The slot is laid out first, for its width, in a right-to-left ui at
    // the row's right edge.
    let mut slot_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(rect.center().x, rect.top()),
                egui::pos2(rect.right() - PADDING, rect.bottom()),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let trailed = slot(&mut slot_ui);
    let slot_rect = slot_ui.min_rect();
    // An empty slot leaves its ui's min rect at the right edge, zero-sized.
    let slot_width = if slot_rect.size() == Vec2::ZERO {
        0.0
    } else {
        (rect.right() - PADDING - slot_rect.left()).max(0.0) + TRAILING_GAP
    };
    if !ui.is_rect_visible(rect) {
        return (response, trailed);
    }
    let content = content_colour(ui, palette, colours.content);
    // The supporting and trailing text sits on the row's own fill, so a
    // selected row takes the same content colour as its headline when the
    // caller has no variant of its own: the variant colour is only checked
    // against the surfaces, and on `secondary_container` it falls below AA in
    // several themes.
    let variant = content_colour(ui, palette, colours.variant);
    let trail =
        trailing.map(|t| text_galley(ui, t, egui::FontId::proportional(text_size::SMALL), variant));
    let trail_width = trail.as_ref().map_or(0.0, |t| t.size().x + TRAILING_GAP);
    let text_right = rect.right() - PADDING - slot_width - trail_width;
    let clip = rect.with_max_x(text_right.max(rect.left()));
    // Text wider than the row is cut with an ellipsis, and hovering shows
    // it whole.
    let text_width = clip.width() - PADDING;
    let head = elided_galley(
        ui,
        headline,
        egui::FontId::proportional(text_size::BODY),
        content,
        text_width,
    );
    let sub = supporting.map(|s| {
        elided_galley(
            ui,
            s,
            egui::FontId::proportional(text_size::SMALL),
            variant,
            text_width,
        )
    });
    let cut = head.elided || sub.as_ref().is_some_and(|s| s.elided);
    let block = head.size().y + sub.as_ref().map_or(0.0, |s| s.size().y);
    let mut y = rect.center().y - block / 2.0;
    let x = rect.left() + PADDING;
    let painter = ui.painter().with_clip_rect(clip);
    let head_height = head.size().y;
    painter.galley(egui::pos2(x, y), head, content);
    y += head_height;
    if let Some(sub) = sub {
        painter.galley(egui::pos2(x, y), sub, variant);
    }
    if let Some(trail) = trail {
        let pos = egui::pos2(
            rect.right() - PADDING - slot_width - trail.size().x,
            rect.center().y - trail.size().y / 2.0,
        );
        ui.painter().galley(pos, trail, variant);
    }
    let corner = CornerRadius::same(radius::SM);
    let mut shapes = Vec::new();
    if selected && let Some(fill) = colours.selected_fill {
        shapes.push(Shape::rect_filled(rect, corner, fill));
    }
    let opacity = state_opacity(&response);
    if opacity > 0.0 && ui.is_enabled() {
        shapes.push(Shape::rect_filled(
            rect,
            corner,
            content.gamma_multiply(opacity),
        ));
    }
    ui.painter().set(background, Shape::Vec(shapes));
    let response = if cut && !ui.is_tooltip() {
        // A row of a tooltip card opens no tooltip of its own: the card it is
        // drawn in already names it, and hovering would stack one on the
        // other.
        let full = supporting.map_or_else(|| headline.to_owned(), |s| format!("{headline}\n{s}"));
        response.on_hover_text(full)
    } else {
        response
    };
    (response, trailed)
}

/// Draw a dense legend row.
///
/// The row reads, left to right: `indent`, the disclosure triangle (its
/// slot is kept for [`Disclosure::None`] too, so headlines line up), the
/// `swatch` square when given, the headline (cut at the columns) and the
/// `trailing` values, each right-aligned in a [`DENSE_COLUMN`]-wide column
/// at the right edge. The accessible name is the headline followed by the
/// values.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width.
/// * `palette` - the colours.
/// * `indent` - space before the row's content, in points.
/// * `disclosure` - whether the row opens; an openable row is clickable.
/// * `swatch` - the colour of the leading swatch, if any.
/// * `headline` - the row's text.
/// * `trailing` - the value columns, left to right.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on an openable row.
pub fn dense_item(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    disclosure: Disclosure,
    swatch: Option<Color32>,
    headline: &str,
    trailing: &[&str],
) -> Response {
    dense_row(
        ui,
        palette,
        indent,
        disclosure,
        swatch,
        false,
        None,
        headline,
        trailing,
        DENSE_HEIGHT,
        RowKind::Plain,
    )
}

/// Draw a [`dense_item`] that keeps the swatch's slot whether or not it has a
/// swatch, so a list mixing rows with a leading colour and rows without one
/// starts every headline at the same point.
///
/// [`dense_item`] spends the slot only on a row that fills it, which suits a
/// list whose rows all carry a swatch or none of them do. A breakdown that
/// names its partitions with a colour and then states a total without one
/// leaves the second kind of row 16 points to the left of the first.
///
/// # Arguments
///
/// The arguments of [`dense_item`].
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on an openable row.
pub fn dense_item_aligned(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    disclosure: Disclosure,
    swatch: Option<Color32>,
    headline: &str,
    trailing: &[&str],
) -> Response {
    dense_row(
        ui,
        palette,
        indent,
        disclosure,
        swatch,
        true,
        None,
        headline,
        trailing,
        DENSE_HEIGHT,
        RowKind::Plain,
    )
}

/// Draw a compact row that is only read: the headline, cut at the detail, and
/// the detail at the right edge, which takes at most half of the row.
///
/// The row reports [`Role::ListItem`] with both texts as its accessible name,
/// and hovering shows them whole when one is cut.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width.
/// * `palette` - the colours.
/// * `indent` - space before the headline and after the detail, in points.
/// * `headline` - the row's text.
/// * `detail` - what is said about it; may be empty.
///
/// # Returns
///
/// The row's response; it takes no clicks.
pub fn dense_detail_item(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    headline: &str,
    detail: &str,
) -> Response {
    let size = Vec2::new(ui.available_width(), DENSE_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let name = if detail.is_empty() {
        headline.to_owned()
    } else {
        format!("{headline}  {detail}")
    };
    response.widget_info(|| WidgetInfo::labeled(Role::ListItem, ui.is_enabled(), &name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let content = content_colour(ui, palette, rgb(palette.m3.on_surface));
    let variant = content_colour(ui, palette, rgb(palette.m3.on_surface_variant));
    let row = rect.shrink2(Vec2::new(indent, 0.0));
    let detail = elided_galley(ui, detail, row_font(), variant, row.width() / 2.0);
    let detail_x = row.right() - detail.size().x;
    let headline = elided_galley(
        ui,
        headline,
        row_font(),
        content,
        detail_x - DENSE_GAP - row.left(),
    );
    let cut = headline.elided || detail.elided;
    let top = |galley: &egui::Galley| row.center().y - galley.size().y / 2.0;
    let at = egui::pos2(row.left(), top(&headline));
    ui.painter().galley(at, headline, content);
    let at = egui::pos2(detail_x, top(&detail));
    ui.painter().galley(at, detail, variant);
    if cut {
        return response.on_hover_text(name);
    }
    response
}

/// Draw a compact group heading inside a [`dense_item`] list, e.g.
/// `git - 19 tools` above the tools of that permission family.
///
/// The heading is one [`DENSE_HEIGHT`] row tall, indented like the rows it
/// groups, drawn in the palette's strong text colour with no trailing values,
/// and reports [`Role::Label`] with the heading as its accessible name.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `indent` - space before the heading's text, in points.
/// * `heading` - the group's heading, `<group> - <n> tool(s)`.
///
/// # Returns
///
/// The heading's response.
pub fn dense_group_heading(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    heading: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), DENSE_HEIGHT),
        Sense::hover(),
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), heading));
    if ui.is_rect_visible(rect) {
        ui.painter().text(
            egui::pos2(rect.left() + indent, rect.center().y),
            Align2::LEFT_CENTER,
            heading,
            egui::FontId::proportional(text_size::SMALL),
            palette.text,
        );
    }
    response
}

/// Draw a dense row as one option of a list box: [`dense_item`]'s row, made
/// clickable and marked when it is the selected option (filled with
/// `secondary_container`, as a selected [`list_item`] is).
///
/// The row reports [`Role::ListBoxOption`], so a list of them reads as the
/// options of the list box the caller labels.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width.
/// * `palette` - the colours.
/// * `indent` - space before the row's content, in points.
/// * `headline` - the row's text, also its accessible name.
/// * `selected` - whether the row is the option the list box has selected.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on it.
pub fn dense_item_option(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    headline: &str,
    selected: bool,
) -> Response {
    dense_item_option_sized(ui, palette, indent, headline, selected, DENSE_HEIGHT)
}

/// Draw a [`dense_item_option`] `height` points tall.
///
/// A caller whose list is the window's main interaction - the prompt's
/// completion popup - passes [`ROOMY_HEIGHT`] so each option is a comfortable
/// pointer target, and leaves the legend rows of a breakdown at
/// [`DENSE_HEIGHT`].
///
/// # Arguments
///
/// The arguments of [`dense_item_option`], and:
///
/// * `height` - the row's height, in points.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on it.
pub fn dense_item_option_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    headline: &str,
    selected: bool,
    height: f32,
) -> Response {
    dense_icon_option(ui, palette, indent, None, headline, selected, height)
}

/// Draw a [`dense_item_option`] `height` points tall with a leading icon.
///
/// The icon is what tells one kind of row from another in a list that mixes
/// them - the `@` picker's folders, files and parent-directory rows - and it
/// is decorative: the row's accessible name is its headline, so a screen
/// reader hears the path and not the picture.
///
/// # Arguments
///
/// The arguments of [`dense_item_option_sized`], and:
///
/// * `icon` - the row's leading icon, if any.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on it.
pub fn dense_icon_option(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    icon: Option<Icon>,
    headline: &str,
    selected: bool,
    height: f32,
) -> Response {
    dense_row(
        ui,
        palette,
        indent,
        Disclosure::None,
        None,
        false,
        icon,
        headline,
        &[],
        height,
        RowKind::Option(selected),
    )
}

/// Gap between the columns of a [`dense_table_option`], in points.
const COLUMN_GAP: f32 = 12.0;

/// Space a [`dense_table_option`] keeps at both ends of its row, in points.
///
/// A menu surface has no horizontal padding of its own (a menu item brings
/// its own), so a table's first column starts and its last column stops by
/// this much inside the surface's edge.
pub const TABLE_INDENT: f32 = 12.0;

/// One row of a two-column option table, as [`dense_table_option`] draws it.
///
/// The lead column is `lead_width` wide in every row of the table, so the
/// column's values line up; take `lead_width` from [`table_lead_width`].
#[derive(Clone, Copy, Debug)]
pub struct TableOption<'a> {
    /// The leading column's text.
    pub lead: &'a str,
    /// The text after the lead column.
    pub detail: &'a str,
    /// The lead column's text width, in points, shared by the whole table.
    pub lead_width: f32,
    /// Whether the row is the option the list box has selected.
    pub selected: bool,
    /// The row's height, in points.
    pub height: f32,
}

/// The width the lead column of a [`dense_table_option`] table needs to show
/// every one of `labels` whole, at most `max`, in points.
///
/// The labels are measured in the rows' own font, so the column is exactly as
/// wide as the widest value it holds and no wider: a table of short values
/// leaves the rest of its width to the second column.
///
/// # Arguments
///
/// * `ui` - the ui the table is drawn in, for its fonts.
/// * `labels` - every value the lead column holds.
/// * `max` - the widest the column may be, in points.
///
/// # Returns
///
/// The widest label's width, capped at `max`.
#[must_use]
pub fn table_lead_width(ui: &egui::Ui, labels: &[&str], max: f32) -> f32 {
    let font = row_font();
    labels
        .iter()
        .map(|label| {
            // The colour does not change a galley's size, and measuring paints
            // no pixel, so it must not be a theme literal either.
            text_galley(ui, label, font.clone(), Color32::TRANSPARENT)
                .size()
                .x
        })
        .fold(0.0_f32, f32::max)
        .min(max.max(0.0))
}

/// Draw one row of a two-column option table as an option of a list box:
/// [`dense_item_option`]'s row, with a lead column of `option.lead_width`
/// points and the detail text after it.
///
/// Both columns are cut with an ellipsis at their own edge, so a table of
/// commands reads straight down both columns however long a value is;
/// hovering a cut row shows it whole. The row reports
/// [`Role::ListBoxOption`] with the lead and detail as its name, and whether
/// it is the selected option, so a table reads as the options of the list box
/// the caller labels.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the row fills its available width.
/// * `palette` - the colours.
/// * `indent` - space before the row's content, in points.
/// * `option` - the row's two texts, its column width, height and state.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click on it.
pub fn dense_table_option(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    option: &TableOption<'_>,
) -> Response {
    let m3 = &palette.m3;
    let size = Vec2::new(ui.available_width(), option.height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let name: String = [option.lead, option.detail]
        .into_iter()
        // An empty column adds nothing to the name, so the row does not
        // report trailing whitespace to a screen reader.
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("  ");
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), option.selected, &name)
    });
    // egui passes `selected` on for tabs and options only; a list-box option
    // states it itself, so assistive technology hears it.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(option.selected);
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let content = content_colour(ui, palette, rgb(m3.on_surface));
    let variant = content_colour(ui, palette, rgb(supporting_role(m3, option.selected)));
    if option.selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(radius::XS),
            rgb(m3.secondary_container),
        );
    }
    paint_state_layer(ui, &response, CornerRadius::same(radius::XS), content);
    let centre_y = rect.center().y;
    let font = row_font();
    let x = rect.left() + indent;
    let lead = elided_galley(ui, option.lead, font.clone(), content, option.lead_width);
    let mut cut = lead.elided;
    let painter = ui.painter();
    painter.galley(egui::pos2(x, centre_y - lead.size().y / 2.0), lead, content);
    // The detail column takes what the lead column and the row's right
    // padding leave.
    let detail_x = x + option.lead_width + COLUMN_GAP;
    let detail_width = (rect.right() - indent - detail_x).max(0.0);
    let detail = elided_galley(ui, option.detail, font, variant, detail_width);
    cut |= detail.elided;
    painter.galley(
        egui::pos2(detail_x, centre_y - detail.size().y / 2.0),
        detail,
        variant,
    );
    if cut {
        return response.on_hover_text(name);
    }
    response
}

/// How [`dense_row`] reports and behaves: a static row or an option of a list
/// box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    /// A static legend row ([`dense_item`]), clickable only when it opens.
    Plain,
    /// One option of a list box, carrying whether it is selected.
    Option(bool),
}

impl RowKind {
    /// Whether the row reacts to a click.
    fn clickable(self, disclosure: Disclosure) -> bool {
        matches!(self, Self::Option(_)) || disclosure != Disclosure::None
    }

    /// Whether the row is the selected list-box option.
    fn selected(self) -> bool {
        matches!(self, Self::Option(true))
    }
}

/// Draw a dense row: [`dense_item`]'s layout, reported and behaving as
/// `kind` says.
///
/// # Arguments
///
/// The arguments of [`dense_item`], plus:
///
/// * `reserve_swatch` - keep the swatch's slot even though `swatch` is `None`,
///   for a list that mixes swatched and unswatched rows.
/// * `height` - the row's height, in points.
/// * `kind` - how the row reports and behaves.
///
/// # Returns
///
/// The row's response; `clicked()` reports a click when `kind` is clickable.
fn dense_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    indent: f32,
    disclosure: Disclosure,
    swatch: Option<Color32>,
    reserve_swatch: bool,
    icon: Option<Icon>,
    headline: &str,
    trailing: &[&str],
    height: f32,
    kind: RowKind,
) -> Response {
    let m3 = &palette.m3;
    let sense = if kind.clickable(disclosure) {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), sense);
    let name: String = std::iter::once(headline)
        .chain(trailing.iter().copied())
        // An empty column (a blank value slot) adds nothing to the name, so
        // the row does not report trailing whitespace to a screen reader.
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("  ");
    match kind {
        RowKind::Option(selected) => response.widget_info(|| {
            WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), selected, &name)
        }),
        RowKind::Plain => {
            response.widget_info(|| WidgetInfo::labeled(Role::ListItem, ui.is_enabled(), &name))
        }
    }
    if disclosure != Disclosure::None {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_expanded(disclosure == Disclosure::Expanded);
        });
    }
    if matches!(kind, RowKind::Option(_)) {
        // egui passes `selected` on for tabs and options only; a list-box
        // option states it itself, so assistive technology hears it.
        let selected = kind.selected();
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_selected(selected);
        });
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let content = content_colour(ui, palette, rgb(m3.on_surface));
    let variant = content_colour(ui, palette, rgb(supporting_role(m3, kind.selected())));
    if kind.selected() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(radius::XS),
            rgb(m3.secondary_container),
        );
    }
    if kind.clickable(disclosure) {
        paint_state_layer(ui, &response, CornerRadius::same(radius::XS), content);
    }
    let centre_y = rect.center().y;
    let mut x = rect.left() + indent;
    let painter = ui.painter();
    let size = 4.0;
    let tip = egui::pos2(x + DISCLOSURE_SLOT / 2.0, centre_y);
    let points = match disclosure {
        Disclosure::None => Vec::new(),
        Disclosure::Collapsed => vec![
            tip + Vec2::new(-size / 2.0, -size),
            tip + Vec2::new(size, 0.0),
            tip + Vec2::new(-size / 2.0, size),
        ],
        Disclosure::Expanded => vec![
            tip + Vec2::new(-size, -size / 2.0),
            tip + Vec2::new(size, -size / 2.0),
            tip + Vec2::new(0.0, size),
        ],
    };
    if !points.is_empty() {
        painter.add(Shape::convex_polygon(points, variant, Stroke::NONE));
    }
    x += DISCLOSURE_SLOT;
    if let Some(colour) = swatch {
        let square = swatch_rect(egui::pos2(x, centre_y - SWATCH_SIZE / 2.0));
        painter.rect_filled(square, CornerRadius::same(SWATCH_RADIUS), colour);
    }
    if swatch.is_some() || reserve_swatch {
        x += SWATCH_SIZE + DENSE_GAP;
    }
    if let Some(icon) = icon {
        let glyph = super::icon_galley(ui, icon, ROW_ICON_SIZE, variant);
        painter.galley(
            egui::pos2(x, centre_y - glyph.size().y / 2.0),
            glyph,
            variant,
        );
        x += ICON_SLOT;
    }
    let columns_left = DENSE_COLUMN.mul_add(-(trailing.len() as f32), rect.right());
    let font = row_font();
    let clip = rect.with_max_x((columns_left - DENSE_GAP).max(x));
    // A long name is cut with an ellipsis, and hovering shows it whole.
    let head = elided_galley(ui, headline, font.clone(), content, clip.right() - x);
    let mut cut = head.elided;
    painter.with_clip_rect(clip).galley(
        egui::pos2(x, centre_y - head.size().y / 2.0),
        head,
        content,
    );
    for (index, value) in trailing.iter().enumerate() {
        // A value wider than its column is cut too: it is right-aligned, so an
        // unclipped one grows left past the column before it and into the
        // headline, which is what a packed cell (`19 tools  12.3k`) did.
        let galley = elided_galley(ui, value, font.clone(), variant, DENSE_COLUMN - DENSE_GAP);
        cut |= galley.elided;
        let right = DENSE_COLUMN.mul_add((index + 1) as f32, columns_left);
        let pos = egui::pos2(right - galley.size().x, centre_y - galley.size().y / 2.0);
        painter.galley(pos, galley, variant);
    }
    if cut {
        return response.on_hover_text(&name);
    }
    response
}

/// Height of an avatar list item, in points: the 4 pt top and bottom insets
/// around the headline, the supporting line and a meta line of 20 pt dense
/// chips (about 63 pt of content), with a little room to spare.
pub const AVATAR_ITEM_HEIGHT: f32 = 72.0;

/// Diameter of an avatar list item's letter avatar, in points.
const AVATAR_SIZE: f32 = 40.0;

/// Width of the selected avatar item's leading accent bar, in points.
const ACCENT_WIDTH: f32 = 3.0;

/// Smallest gap between an avatar item's text and its trailing slot, in
/// points.
const AVATAR_TRAILING_GAP: f32 = 12.0;

/// Gap between an avatar item's text lines, in points.
const LINE_GAP: f32 = 2.0;

/// The text of an [`avatar_list_item`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvatarItem<'a> {
    /// The item's name, also its accessible name; its first letter is the
    /// avatar.
    pub headline: &'a str,
    /// Muted text after the headline (e.g. a version or a category),
    /// truncated to fit.
    pub subtitle: &'a str,
    /// The second line (e.g. a description), truncated to one line.
    pub supporting: &'a str,
    /// Whether the item is the selected one.
    pub selected: bool,
}

/// Draw a three-line list item with a letter avatar and a trailing slot.
///
/// The row is [`AVATAR_ITEM_HEIGHT`] points high and fills the available
/// width. Its first line is the headline and subtitle, the second the
/// supporting text, the third whatever `meta` draws (in a horizontal ui,
/// clipped to the text column). `trailing` draws at the right edge,
/// vertically centred, in a right-to-left ui. A click on the meta line
/// (a chip or badge in it) counts as a click on the item; a click on the
/// trailing slot does not.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `item` - the text and selected state.
/// * `meta` - draws the third line.
/// * `trailing` - draws the trailing slot; its value is returned.
///
/// # Returns
///
/// The item's response (`clicked()` and `double_clicked()` report clicks on
/// the item, the meta line included), and what `trailing` returned.
pub fn avatar_list_item<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    item: &AvatarItem<'_>,
    meta: impl FnOnce(&mut egui::Ui),
    trailing: impl FnOnce(&mut egui::Ui) -> R,
) -> (Response, R) {
    let m3 = &palette.m3;
    let size = Vec2::new(ui.available_width(), AVATAR_ITEM_HEIGHT);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::ListItem,
            ui.is_enabled(),
            item.selected,
            item.headline,
        )
    });
    // egui passes `selected` on for tabs and options only; the item states
    // it itself, so assistive technology hears the selected row.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_selected(item.selected);
        let description: Vec<&str> = [item.subtitle, item.supporting]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect();
        if !description.is_empty() {
            node.set_description(description.join(", "));
        }
    });
    // The fill and state layer go under everything; they are painted last,
    // once the meta line's clicks are known.
    let background = ui.painter().add(Shape::Noop);
    let content = rgb(if item.selected {
        m3.on_secondary_container
    } else {
        m3.on_surface
    });
    let variant = rgb(supporting_role(m3, item.selected));

    let centre = egui::pos2(rect.left() + PADDING + AVATAR_SIZE / 2.0, rect.center().y);
    let (avatar_fill, avatar_text) = if item.selected {
        (rgb(m3.primary_container), rgb(m3.on_primary_container))
    } else {
        (rgb(m3.secondary_container), rgb(m3.on_secondary_container))
    };
    ui.painter()
        .circle_filled(centre, AVATAR_SIZE / 2.0, avatar_fill);
    let letter: String = item
        .headline
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .collect();
    ui.painter().text(
        centre,
        Align2::CENTER_CENTER,
        letter,
        label_large(ui.ctx()),
        avatar_text,
    );

    // The trailing slot is laid out first, for its width, but its widgets
    // go on top of the item's, so its clicks stay its own.
    let mut slot = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(rect.center().x, rect.top()),
                egui::pos2(rect.right() - PADDING, rect.bottom()),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let trailed = trailing(&mut slot);
    let text_left = rect.left() + PADDING + AVATAR_SIZE + PADDING;
    let text_right = (slot.min_rect().left() - AVATAR_TRAILING_GAP).max(text_left);
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, rect.top() + space::XS),
        egui::pos2(text_right, rect.bottom() - space::XS),
    );
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text.set_clip_rect(text_rect.intersect(ui.clip_rect()));
    text.style_mut().interaction.selectable_labels = false;
    text.spacing_mut().item_spacing = Vec2::new(space::SM, LINE_GAP);
    text.horizontal(|ui| {
        // The headline identifies the row: it keeps the width first, cut
        // with an ellipsis (hover shows it whole) when the trailing slot is
        // wide.
        ui.add(Label::new(RichText::new(item.headline).strong().color(content)).truncate());
        ui.add(
            Label::new(
                RichText::new(item.subtitle)
                    .size(text_size::SMALL)
                    .color(variant),
            )
            .truncate(),
        );
    });
    text.add(Label::new(RichText::new(item.supporting).color(variant)).truncate());
    let meta_rect = text.horizontal(meta).response.rect;
    // Registered after the meta line's widgets, so it takes their clicks:
    // a chip in a row selects the row.
    let meta_hit = ui.interact(
        meta_rect.intersect(text_rect),
        response.id.with("avatar_item_meta"),
        Sense::click(),
    );
    response = response.union(meta_hit);
    if ui.is_rect_visible(rect) {
        let mut shapes = Vec::new();
        if item.selected {
            shapes.push(Shape::rect_filled(
                rect,
                CornerRadius::ZERO,
                rgb(m3.secondary_container),
            ));
            shapes.push(Shape::rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(ACCENT_WIDTH, AVATAR_ITEM_HEIGHT)),
                CornerRadius::ZERO,
                rgb(m3.primary),
            ));
        }
        let opacity = state_opacity(&response);
        if opacity > 0.0 && ui.is_enabled() {
            shapes.push(Shape::rect_filled(
                rect,
                CornerRadius::ZERO,
                content.gamma_multiply(opacity),
            ));
        }
        ui.painter().set(background, Shape::Vec(shapes));
    }
    (response, trailed)
}
