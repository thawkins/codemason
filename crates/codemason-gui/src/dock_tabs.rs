//! The dock's tab strips: the titles that fit them, and the menu of a tab.
//!
//! # Titles that fit
//!
//! A tab too narrow for its title is cut by craft-ui, which turned the left
//! column's six tabs into `Sess...`, `Cont...`, `Auto...`. [`TabTitles`] is told
//! the strip's width before the tabs are measured: when the titles do not all
//! fit on one line it draws each count under its pane's name instead
//! ([`split_count`]), which takes no width. The accessible name stays the full
//! title.
//!
//! # Dragging a tab out
//!
//! A tab that is let go outside the window gets a window of its own. Where the
//! release outside never arrives (X11, Windows), leaving the window is enough.
//! craft-ui asks about every drag through [`DockContent::resolve_drag`]. For that,
//! the tabs of the left column and the transcript are drawn as if they could be
//! moved (`permissions`), and a drop of one inside the window does nothing. The tab of
//! the transcript stays also when it is let go outside: the selected session gets the
//! window. So does that of the workflow, which gets the window and leaves an empty tab.
//!
//! # The menu of a tab
//!
//! A tab whose pane can have a window of its own
//! ([`crate::dock::PaneId::can_ask_for_window`]) has the entry [`MOVE_TO_WINDOW`] in its
//! menu. [`TabTitles::with_tear_off`] puts it above craft-ui's entries.
//!
//! craft-ui's docking renderer opens a tab menu on every tab
//! (`craft_ui::docking`'s `render::group`, `response.context_menu(...)`), and
//! that menu is not switchable: [`craft_ui::docking::Permissions`] gates its
//! Float, Move and Close items but not the menu itself, and
//! [`craft_ui::docking::DockStyle::close_menu_items`] only drops the Close
//! items, so Minimize and Collapse to Icons remain for a pinned tab.
//!
//! The left column's tabs are fixed: they cannot be closed, moved or floated
//! at all ([`crate::dock::PaneId::permissions`]), so a menu offering their
//! group actions says nothing useful and offers the one gesture that would
//! pull the strip apart. This module takes the secondary button away from the
//! strip, and the shell opens a menu with the one entry there instead
//! ([`take_strip_right_click`]). The tab of the transcript is as fixed and gets the
//! same menu (`note_transcript_tab`); the tabs beside it keep craft-ui's.
//!
//! The mechanism is the one [`crate::dialogs::context_menu`] already uses to
//! keep a right-press off the transcript: an [`egui::plugin::Plugin`] whose
//! [`egui::plugin::Plugin::input_hook`] drops the press and its release before
//! egui turns them into [`egui::Response::secondary_clicked`]. The strip's
//! rectangle is recorded each frame by the dock renderer
//! ([`set_strip`]) and read by the hook on the next pass.
//!
//! Only the strip and that tab are covered. The panes' bodies keep their own right-click
//! menus (the log and memory panes' Cut/Copy/Paste), and the dock's other
//! groups keep craft-ui's menu.
//!
//! Dependencies: `egui` (plugin hooks and input events), `craft-ui` (the
//! dock's content trait), [`crate::dock`] for the panes, [`crate::panel_windows`]
//! for the request for a window, [`crate::panels::workflow_canvas`] for the record
//! of a drag that `Esc` ends, and this crate's Material menu and drag label.

use std::cell::RefCell;

use craft_ui::docking::{
    Action, DockContent, DockStyle, DropFeedback, DropRequest, Layout, Permissions, cancel_drag,
    is_dragging,
};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Id, Pos2, Rect, WidgetText};

use crate::dock::{PaneId, drawn_permissions, is_floating};
use crate::material::feedback::drag_tooltip;
use crate::material::menu::{menu_frame, menu_item_selected};
use crate::metrics::text_size;
use crate::palette::Palette;
use crate::panel_windows::TearOff;
use crate::panels::workflow_canvas::note_drag;

/// Padding craft-ui puts around a tab's title, both sides together.
const TAB_PADDING: f32 = 24.0;

/// The part of the strip craft-ui keeps free for dragging the group, in
/// points. Its default of 40 cut titles that had room.
pub const DRAG_BAR_WIDTH: f32 = 8.0;

/// The entry of a tab's menu that shows the pane in a window of its own.
pub const MOVE_TO_WINDOW: &str = "Move to own window";

/// Said beside a tab that is dragged out of the window.
pub const LET_GO: &str = "Let go to open in its own window";

/// The least width of the menu of a fixed tab, in points.
const MENU_MIN_WIDTH: f32 = 180.0;

/// The id of the dock.
#[must_use]
pub fn dock_id() -> Id {
    Id::unique("codemason_dock")
}

/// The id that craft-ui gives the tab of `pane`.
fn tab_id(pane: PaneId) -> Id {
    dock_id().with(("tab", &pane))
}

/// Where the tab of `pane` is drawn.
///
/// # Arguments
///
/// * `ctx` - the context of the main window.
/// * `pane` - the pane.
///
/// # Returns
///
/// The tab's rectangle, or `None` while the dock does not draw it.
pub(crate) fn tab_rect(ctx: &egui::Context, pane: PaneId) -> Option<Rect> {
    ctx.read_response(tab_id(pane)).map(|tab| tab.rect)
}

/// `title` as the two lines of a narrow tab: the pane's name, and its count in
/// its parentheses.
///
/// # Arguments
///
/// * `title` - a full tab title, e.g. `Context (42%)`.
///
/// # Returns
///
/// The name and the count (`("Context", "(42%)")`); an empty count for a title
/// that has none.
#[must_use]
pub fn split_count(title: &str) -> (&str, &str) {
    match title.rfind(" (") {
        Some(at) if title.ends_with(')') => (&title[..at], &title[at + 1..]),
        _ => (title, ""),
    }
}

/// The dock's content: `body` draws the panes, and the tab titles are laid
/// out to fit their strip.
pub struct TabTitles<'a, F> {
    /// The full title of a pane.
    title: &'a dyn Fn(&PaneId) -> String,
    /// Draws a pane.
    body: F,
    /// The panes of the strip being drawn and the room for their tabs.
    strip: RefCell<(Vec<PaneId>, f32)>,
    /// Where a tab leaves the request for a window, and the colours of what is
    /// said while one is dragged out.
    tear_off: Option<(&'a RefCell<Option<TearOff>>, &'a Palette)>,
}

impl<F> std::fmt::Debug for TabTitles<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TabTitles")
            .field("strip", &self.strip)
            .finish_non_exhaustive()
    }
}

impl<'a, F> TabTitles<'a, F> {
    /// Titles from `title` over panes drawn by `body`.
    ///
    /// # Arguments
    ///
    /// * `title` - the full title of a pane, which stays its accessible name.
    /// * `body` - draws a pane.
    ///
    /// # Returns
    ///
    /// The content to give the dock.
    pub fn new(title: &'a dyn Fn(&PaneId) -> String, body: F) -> Self {
        Self {
            title,
            body,
            strip: RefCell::new((Vec::new(), 0.0)),
            tear_off: None,
        }
    }

    /// Let the tabs ask for a window of their own.
    ///
    /// # Arguments
    ///
    /// * `asked` - gets the request, to be carried out when the dock is drawn.
    /// * `palette` - the colours of [`LET_GO`].
    ///
    /// # Returns
    ///
    /// The content, with [`MOVE_TO_WINDOW`] in the menus of the tabs, whose tabs
    /// can be dragged out. Without this, a tab let go outside stays.
    #[must_use]
    pub fn with_tear_off(
        mut self,
        asked: &'a RefCell<Option<TearOff>>,
        palette: &'a Palette,
    ) -> Self {
        self.tear_off = Some((asked, palette));
        self
    }
}

impl<F: FnMut(&mut egui::Ui, &PaneId)> DockContent<PaneId> for TabTitles<'_, F> {
    fn body(&mut self, ui: &mut egui::Ui, panel: &PaneId) {
        (self.body)(ui, panel);
    }

    /// Reserves nothing: it is the call that names a strip's panes and width,
    /// made before craft-ui asks for their labels.
    fn group_header_width(
        &self,
        panels: &[PaneId],
        _active: &PaneId,
        _floating: bool,
        strip_width: f32,
    ) -> f32 {
        *self.strip.borrow_mut() = (panels.to_vec(), strip_width - DRAG_BAR_WIDTH);
        0.0
    }

    /// Drawn above craft-ui's own entries, and like them.
    ///
    /// A deliberate exception to the Material-first rule (AGENTS.md): craft-ui draws
    /// the other entries of this menu as plain egui buttons, and a
    /// `material::menu::menu_item` among them would be taller and look out of place.
    fn panel_menu(&mut self, ui: &mut egui::Ui, panel: &PaneId) {
        let Some((asked, _)) = self.tear_off.filter(|_| panel.can_ask_for_window()) else {
            return;
        };
        if ui.button(MOVE_TO_WINDOW).clicked() {
            *asked.borrow_mut() = Some(TearOff {
                pane: *panel,
                pointer: None,
            });
            ui.close();
        }
    }

    /// `Some` keeps the tab or the group where it is; `None` leaves it to craft-ui.
    fn resolve_drag(
        &mut self,
        ctx: &egui::Context,
        _style: &DockStyle,
        request: &DropRequest<'_, PaneId>,
    ) -> Option<DropFeedback> {
        let pane = *request.panel;
        // What is dragged is a tab, an icon of a collapsed column, or the bar of a
        // group, each with an id of its own.
        note_drag(ctx, ctx.dragged_id().unwrap_or_else(|| tab_id(pane)));
        if request.whole_group {
            return is_fixed_group(request).then(DropFeedback::default);
        }
        if !pane.can_ask_for_window() || !is_outside(ctx, request.pointer) {
            return pane.is_fixed_tab().then(DropFeedback::default);
        }
        if let Some((asked, palette)) = self.tear_off {
            if request.released {
                *asked.borrow_mut() = Some(TearOff {
                    pane,
                    pointer: Some(request.pointer),
                });
            } else {
                let id = Id::unique("codemason_tab_drag_label");
                drag_tooltip(ctx, palette, id, request.pointer, LET_GO);
            }
        }
        Some(DropFeedback::default())
    }

    fn label(
        &mut self,
        ui: &egui::Ui,
        panel: &PaneId,
        logical: &str,
        font: &FontId,
        color: Color32,
    ) -> WidgetText {
        let strip = self.strip.borrow();
        if !strip.0.contains(panel) {
            return logical.into();
        }
        let width = |text: &str| {
            let line = ui
                .painter()
                .layout_no_wrap(text.to_string(), font.clone(), color);
            line.size().x + TAB_PADDING
        };
        let titles: Vec<String> = strip.0.iter().map(self.title).collect();
        let whole: f32 = titles.iter().map(|title| width(title)).sum();
        let names: f32 = titles.iter().map(|title| width(split_count(title).0)).sum();
        // With no room for the names either, craft-ui cuts the widest titles to
        // one line, so the others stay on one line beside them.
        if whole <= strip.1 || names > strip.1 {
            return logical.into();
        }
        let (name, count) = split_count(logical);
        // A tab with no count keeps a blank second line, so every name in the
        // strip sits at one height.
        let count = if count.is_empty() { " " } else { count };
        let count_font = FontId::new(text_size::SMALL, font.family.clone());
        let count_width = ui
            .painter()
            .layout_no_wrap(count.to_string(), count_font.clone(), color)
            .size()
            .x;
        // Centred under the name, not in the tab.
        let indent = ((width(name) - TAB_PADDING - count_width) / 2.0).max(0.0);
        let mut job = LayoutJob::default();
        job.append(
            &format!("{name}\n"),
            0.0,
            TextFormat::simple(font.clone(), color),
        );
        job.append(count, indent, TextFormat::simple(count_font, color));
        // Laid out here, because craft-ui lays plain text out on one line.
        ui.painter().layout_job(job).into()
    }
}

/// Whether a tab dragged to `pointer` is outside the main window.
fn is_outside(ctx: &egui::Context, pointer: Pos2) -> bool {
    // Without a pointer, the position is the last one inside. After a release the
    // pointer can be lost too, on a touch screen always: then the position counts.
    let has_left = ctx.input(|i| !i.pointer.has_pointer() && i.pointer.primary_down());
    has_left || !ctx.content_rect().contains(pointer)
}

/// Whether the group being dragged has to stay: that of the sidebar, and any
/// other with a tab that cannot be moved.
fn is_fixed_group(request: &DropRequest<'_, PaneId>) -> bool {
    let first = *request.panel;
    let mut groups = request.targets.iter().map(|target| &target.tabs);
    let group = groups.find(|tabs| tabs.iter().any(|(pane, _)| *pane == first));
    first.is_fixed_tab()
        || group.is_some_and(|tabs| tabs.iter().any(|(pane, _)| !pane.permissions().movable))
}

/// The permissions that the dock draws `pane` with now: [`drawn_permissions`], or
/// [`PaneId::permissions`] where a tab that can be moved would offer more than to
/// drag it out. That is in an open menu, which would list groups to move it to,
/// and in a floating pane window, which could then be moved and resized. Every pane in
/// such a window can be closed, which docks it again, so that the window has the button
/// for it.
///
/// # Arguments
///
/// * `ctx` - the context of the main window.
/// * `layout` - the layout being drawn.
/// * `pane` - the pane.
///
/// # Returns
///
/// The permissions.
pub(crate) fn permissions(
    ctx: &egui::Context,
    layout: &Layout<PaneId>,
    pane: PaneId,
) -> Permissions {
    let floats = is_floating(layout, pane);
    let permissions = if pane.is_fixed_tab() && (egui::Popup::is_any_open(ctx) || floats) {
        pane.permissions()
    } else {
        drawn_permissions(pane)
    };
    Permissions {
        closable: permissions.closable || floats,
        ..permissions
    }
}

/// Whether a tab or a group is being dragged.
///
/// # Arguments
///
/// * `ctx` - the context of the main window.
pub(crate) fn has_drag(ctx: &egui::Context) -> bool {
    is_dragging::<PaneId>(ctx, dock_id())
}

/// Where the floating pane window with `pane` is.
///
/// # Arguments
///
/// * `layout` - the layout.
/// * `pane` - a pane in the window.
///
/// # Returns
///
/// The action that puts the window there again, or `None` when the pane does not
/// float.
pub(crate) fn place_of_window(layout: &Layout<PaneId>, pane: PaneId) -> Option<Action<PaneId>> {
    let mut windows = layout.floating.iter();
    let window = windows.find(|window| window.contains(&pane))?;
    Some(Action::MoveFloating {
        panel: pane,
        rect: window.rect,
    })
}

/// End the drag of a tab or a group, which goes back to its place. Without one,
/// nothing happens. A floating pane window moves while it is dragged and stays
/// where it is ([`place_of_window`]).
///
/// # Arguments
///
/// * `ctx` - the context of the main window.
pub(crate) fn end_drag(ctx: &egui::Context) {
    // `cancel_drag` alone would also end the resizing of a pane.
    if has_drag(ctx) {
        cancel_drag::<PaneId>(ctx, dock_id());
    }
}

/// Where the left column's tab strip and the tab of the transcript were drawn last
/// frame, and the menu of the fixed tabs.
#[derive(Debug, Default)]
pub struct StripMenuGuard {
    /// The strip's layer and rectangle, while the strip is drawn.
    strip: Option<(egui::LayerId, egui::Rect)>,
    /// The same for the tab of the transcript.
    transcript: Option<(egui::LayerId, egui::Rect)>,
    /// A secondary press landed on the strip and its release has not come
    /// yet, so the release is taken even if the pointer has since left.
    holding: bool,
    /// Where a right-click on the strip was released, for the shell to take.
    clicked: Option<Pos2>,
    /// The tab whose menu is open, and where it opened.
    menu: Option<(PaneId, Pos2)>,
    /// What had the keyboard focus when it opened.
    focused: Option<Id>,
}

impl StripMenuGuard {
    /// Whether `pos` lies on the recorded strip or tab and on its layer, so a menu
    /// drawn over it (or a floating pane window) keeps its own
    /// right-clicks.
    fn over_strip(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        let mut places = self.strip.into_iter().chain(self.transcript);
        places.any(|(layer, rect)| rect.contains(pos) && ctx.layer_id_at(pos) == Some(layer))
    }
}

impl egui::plugin::Plugin for StripMenuGuard {
    fn debug_name(&self) -> &'static str {
        "codemason_dock_strip_menu_guard"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let _app = crate::display_loss::app_code();
        // The strip is in the main window; the plugin sees every window's input.
        if input.viewport_id != egui::ViewportId::ROOT {
            // For the menu, a press there is one elsewhere.
            let is_press = |event: &egui::Event| {
                matches!(event, egui::Event::PointerButton { pressed: true, .. })
            };
            if input.events.iter().any(is_press) {
                self.menu = None;
            }
            return;
        }
        // A secondary press on the strip is not a tab menu's; the release that
        // completes it goes with it, so no widget sees a click either. The shell
        // gets it.
        input.events.retain(|event| {
            let egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                ..
            } = event
            else {
                return true;
            };
            if *pressed && self.over_strip(ctx, *pos) {
                self.holding = true;
                return false;
            }
            if !*pressed && self.holding {
                self.holding = false;
                self.clicked = Some(*pos);
                return false;
            }
            true
        });
    }
}

/// Record where the left column's tab strip was drawn this frame, for the
/// next frame's check.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `layer` - the strip's layer.
/// * `rect` - the strip's rectangle, the tab row only, not the pane's body.
pub fn set_strip(ctx: &egui::Context, layer: egui::LayerId, rect: egui::Rect) {
    ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.strip = Some((layer, rect)));
}

/// Record where the tab of the transcript was drawn this frame, for the next frame's
/// check. Call it when the dock is drawn.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(crate) fn note_transcript_tab(ctx: &egui::Context) {
    let tab = ctx.read_response(tab_id(PaneId::Messages));
    let tab = tab.map(|tab| (tab.layer_id, tab.interact_rect));
    ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.transcript = tab);
}

/// Forget the recorded strip, so no right-click is taken while the left
/// column is not drawn (the sidebar hidden with every panel off).
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn clear_strip(ctx: &egui::Context) {
    ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.strip = None);
}

/// Install the guard, once per context.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn install(ctx: &egui::Context) {
    if ctx.with_plugin::<StripMenuGuard, _>(|_| ()).is_none() {
        ctx.add_plugin(StripMenuGuard::default());
    }
}

/// Take the right-click on the left column's tab strip that the guard kept from
/// craft-ui.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// Where the button was released, once per click.
pub fn take_strip_right_click(ctx: &egui::Context) -> Option<Pos2> {
    ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.clicked.take())
        .flatten()
}

/// The menu of a fixed tab.
///
/// # Arguments
///
/// * `ctx` - the context of any window.
///
/// # Returns
///
/// The tab whose menu is open and where it opened, or `None` while none is open.
#[must_use]
pub fn open_menu(ctx: &egui::Context) -> Option<(PaneId, Pos2)> {
    ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.menu)
        .flatten()
}

/// Open the menu of a fixed tab, or close the one that is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `menu` - the tab and where its menu opens; `None` closes it.
pub(crate) fn set_menu(ctx: &egui::Context, menu: Option<(PaneId, Pos2)>) {
    let focused = ctx.memory(|m| m.focused());
    ctx.with_plugin::<StripMenuGuard, _>(|guard| {
        guard.menu = menu;
        guard.focused = focused;
    });
    ctx.request_repaint();
}

/// Close the menu of a fixed tab for `Esc`. egui drops the focus on every `Esc`;
/// it goes back to what had it when the menu opened.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(crate) fn escape_menu(ctx: &egui::Context) {
    let focused = ctx.with_plugin::<StripMenuGuard, _>(|guard| guard.focused);
    if let Some(focused) = focused.flatten() {
        ctx.memory_mut(|m| m.request_focus(focused));
    }
    set_menu(ctx, None);
}

/// Draw the menu of a fixed tab at `at`. A choice or a press elsewhere closes it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `at` - the menu's corner.
/// * `palette` - the colours.
///
/// # Returns
///
/// Whether [`MOVE_TO_WINDOW`] was chosen.
pub(crate) fn menu_ui(ctx: &egui::Context, at: Pos2, palette: &Palette) -> bool {
    let area = egui::Area::new(Id::unique("codemason_tab_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| {
            let menu = menu_frame(palette).show(ui, |ui| {
                ui.set_min_width(MENU_MIN_WIDTH);
                // The row that Enter chooses.
                menu_item_selected(ui, palette, None, MOVE_TO_WINDOW, None).clicked()
            });
            menu.inner
        });
    let is_elsewhere = ctx.input(|i| {
        let at = i.pointer.interact_pos();
        i.pointer.any_pressed() && at.is_some_and(|at| !area.response.rect.contains(at))
    });
    if area.inner || is_elsewhere {
        set_menu(ctx, None);
    }
    area.inner
}
