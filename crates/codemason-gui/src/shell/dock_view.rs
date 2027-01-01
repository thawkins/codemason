//! The dock as it is drawn: the panes of the main window, their tabs and their
//! Material style, and what the person does with them there.
//!
//! Dependencies: `egui`, `craft-ui` for the dock, `codemason-app-core` for the
//! App, [`crate::dock`] for the panes, and the panels of [`crate::panels`].

use std::cell::RefCell;
use std::collections::BTreeMap;

use codemason_app_core::app::App;
use codemason_app_core::input_event::KeyInput;
use craft_ui::docking::{Action, DockArea, DockStyle, Layout, PanelLimits, PanelState};

use super::Shell;
use super::panel_windows::{panel_body, tab_title};
use super::session_windows::{main_messages_ui, main_prompt_ui};
use crate::dialogs;
use crate::dock::{self, PaneId};
use crate::page::{PageStyle, page_ui};
use crate::palette::Palette;
use crate::panels::messages::MessagesView;

impl Shell {
    /// Draw the dock and apply what the user did to it; returns the
    /// sessions sidebar's rectangle when it was drawn.
    pub(super) fn show_dock(&mut self, ui: &mut egui::Ui, palette: &Palette) -> Option<egui::Rect> {
        let mut style = DockStyle::from_ui(ui);
        m3_dock_style(&mut style, palette);
        // The tab row is the top of the dock, so the turn banner starts below it
        // and does not cover the tabs.
        dialogs::banner::set_content_top(ui.ctx(), ui.max_rect().top() + style.tab_height);
        let mut sessions_rect = None;
        let now = ui.input(|i| i.time);
        let fade = crate::material::motion_time(ui.ctx());
        // The left column's tabs do not get craft-ui's menu: their strip is
        // recorded again below, from whichever of its panes draws a body. Nor does
        // the tab of the transcript, which is recorded when the dock is drawn.
        crate::dock_tabs::install(ui.ctx());
        crate::dock_tabs::clear_strip(ui.ctx());
        let raised = self.raised.take();
        // Under a dialog no tab gets a window.
        let can_tear_off = !dialogs::replaces_tab_menu(ui.ctx(), &self.app);
        let mut go_to = None;
        let mut note_choice = None;
        let Self {
            app,
            messages,
            sessions,
            layout,
            opened,
            ..
        } = self;
        // Every title is built here, once per frame, because the dock asks for a
        // label through an `Fn` closure.
        let is_covered = layout.panel_state(&PaneId::Messages) != PanelState::Front;
        let titles: BTreeMap<PaneId, String> = PaneId::ALL
            .into_iter()
            .map(|pane| (pane, tab_title(app, pane, is_covered)))
            .collect();
        let title = |pane: &PaneId| titles.get(pane).cloned().unwrap_or_default();
        let dock_layer = ui.layer_id();
        let asked = RefCell::new(None);
        let mut content =
            crate::dock_tabs::TabTitles::new(&title, |ui: &mut egui::Ui, pane: &PaneId| {
                // The strip is the tab row above the body craft-ui gives the
                // shown pane, so only the panes of the left column record it.
                if *pane == PaneId::Sessions || pane.is_left_tab() {
                    let body = ui.max_rect();
                    crate::dock_tabs::set_strip(
                        ui.ctx(),
                        ui.layer_id(),
                        egui::Rect::from_min_max(
                            egui::pos2(body.left(), body.top() - style.tab_height),
                            egui::pos2(body.right(), body.top()),
                        ),
                    );
                }
                // A pane that has just come back fades in.
                if let Some(&start) = opened.get(pane) {
                    match crate::material::fade_in_opacity(now - start, fade) {
                        Some(opacity) => {
                            ui.set_opacity(opacity);
                            ui.ctx().request_repaint();
                        }
                        None => {
                            opened.remove(pane);
                        }
                    }
                }
                match pane {
                    PaneId::Messages => {
                        note_choice = page_ui(ui, palette, PageStyle::Page, |ui| {
                            main_messages_ui(ui, app, messages, palette)
                        });
                    }
                    PaneId::Prompt => {
                        main_prompt_ui(ui, app, palette);
                    }
                    PaneId::Sessions => {
                        crate::material::sheet::drawer_style(ui.style_mut(), palette);
                        sessions.show(ui, app, palette);
                        sessions_rect = Some(ui.max_rect());
                    }
                    PaneId::Queue => placeholder(ui, *pane),
                    PaneId::Workflow | PaneId::SessionMap => {
                        // What a field clears its border with, behind its label.
                        let surface = if ui.layer_id() == dock_layer {
                            palette.m3.surface_container_low
                        } else {
                            palette.m3.surface_container_high
                        };
                        ui.visuals_mut().panel_fill = crate::palette::rgb(surface);
                        panel_body(ui, app, *pane, palette);
                        // What it has just read can change its title, which was
                        // drawn already.
                        if titles.get(pane) != Some(&tab_title(app, *pane, is_covered)) {
                            ui.ctx().request_repaint();
                        }
                    }
                    PaneId::Log
                    | PaneId::Tasks
                    | PaneId::Memory
                    | PaneId::Context
                    | PaneId::Autofix
                    | PaneId::Diff => panel_body(ui, app, *pane, palette),
                }
            });
        if can_tear_off {
            content = content.with_tear_off(&asked, palette);
        }
        let ctx = ui.ctx().clone();
        let mut area = DockArea::new(crate::dock_tabs::dock_id());
        if let Some(pane) = raised {
            area = area.raise_panel(pane);
        }
        let output = area.show_customized(
            ui,
            layout,
            &style,
            title,
            |pane: &PaneId| crate::dock_tabs::permissions(&ctx, layout, *pane),
            |_| PanelLimits::default(),
            &mut content,
        );
        if let Some(err) = output.error {
            tracing::warn!(%err, "dock layout not drawn");
        }
        crate::dock_tabs::note_transcript_tab(ui.ctx());
        // The prompt pane is as tall as its field, so the field's bottom
        // stays level with the panes beside it and only its top moves.
        if let Some(height) = crate::page::field_height(ui.ctx())
            && dock::fit_prompt(&mut self.layout, height)
        {
            self.layout_dirty = true;
            ui.ctx().request_repaint();
        }
        for action in output.actions {
            match action {
                // Closing a floating window docks what is in it.
                Action::CloseWindow { panel }
                | Action::CloseGroup { panel }
                | Action::CloseOthers { panel }
                    if dock::is_floating(&self.layout, panel) =>
                {
                    self.dock_closed(ui.ctx(), &action);
                }
                Action::Close { panel }
                    if dock::is_floating(&self.layout, panel) && !panel.permissions().closable =>
                {
                    self.dock_closed(ui.ctx(), &action);
                }
                // The App's flag owns visibility: hide the pane through
                // app-core, and the next sync hides it where it is.
                Action::Close { panel } => {
                    if let Some(key) = dock::close_in_app(&mut self.app, panel) {
                        self.close_keys.push(key);
                    }
                    ui.ctx().request_repaint();
                }
                other => {
                    let activated = match other {
                        Action::Activate { panel } => Some(panel),
                        _ => None,
                    };
                    if let Action::MoveFloating { panel, .. } = &other
                        && self.window_drag.is_none()
                    {
                        self.window_drag = crate::dock_tabs::place_of_window(&self.layout, *panel);
                    }
                    // The dock draws the fixed tabs as if they could be moved.
                    // With the real permissions, a drop on the top or bottom edge
                    // makes a row in the centre column only, as its preview shows.
                    // With craft-ui's defaults the row went over the whole window,
                    // the sidebar included.
                    let before = self.layout.clone();
                    match self
                        .layout
                        .apply_with_permissions(other, |pane| pane.permissions())
                    {
                        Ok(_) => {
                            self.layout_dirty = true;
                            self.note_docked_places(&before);
                        }
                        Err(err) => tracing::debug!(%err, "dock action rejected"),
                    }
                    // A tab picked in the left column turns its panel on (or,
                    // picked for the sidebar, turns the panel off) in the same
                    // frame, so the panel the user is looking at is the one the
                    // flags say. See `sync_pinned_tabs` for the hide side
                    // effects the toggle chords carry.
                    if let Some(PaneId::Messages | PaneId::Workflow | PaneId::SessionMap) =
                        activated
                    {
                        go_to = activated;
                    }
                    if activated.is_some() {
                        self.left_tab_keys
                            .push(tab_click_keys(&self.layout, &self.app));
                    }
                }
            }
        }
        if let Some(tab) = go_to {
            self.go_to_tab(ui.ctx(), tab);
        }
        if let Some(choice) = note_choice {
            self.follow_note(ui.ctx(), choice);
        }
        if let Some(tear) = asked.take() {
            self.open_own_window(ui.ctx(), tear);
        }
        sessions_rect
    }

    /// Remember where the panes were docked that float since `before`.
    fn note_docked_places(&mut self, before: &Layout<PaneId>) {
        for pane in PaneId::ALL {
            if dock::is_floating(&self.layout, pane)
                && !dock::is_floating(before, pane)
                && let Ok(place) = before.location(&pane)
            {
                self.docked_places.insert(pane, place);
            }
        }
    }

    /// Dock the floating panes that `close` would remove, where they were before.
    fn dock_closed(&mut self, ctx: &egui::Context, close: &Action<PaneId>) {
        let panes = self.layout.closed_by(close).unwrap_or_default();
        for pane in panes {
            let place = self.docked_places.remove(&pane);
            match dock::dock_floating(&mut self.layout, pane, place) {
                Ok(is_changed) => self.layout_dirty |= is_changed,
                Err(err) => tracing::debug!(?pane, %err, "floating pane not docked"),
            }
        }
        ctx.request_repaint();
    }
}

/// The toggle chords that turn the left column's panels on and off to match
/// the tab `layout` puts in front of the sessions sidebar's group.
///
/// Returns nothing when the front tab already agrees with the App's flags.
/// Otherwise the panel being left is turned off first: app-core's mutual
/// exclusion is applied by every turn-on, so sending them in the other order
/// would leave the panel the user just left flagged on behind the one they
/// picked. A front of `None` is the sessions sidebar, which has no flag of its
/// own, so showing it only turns the panel off.
pub(super) fn tab_click_keys(layout: &Layout<PaneId>, app: &App) -> Vec<KeyInput> {
    let front = PaneId::LEFT_TABS
        .into_iter()
        .find(|pane| layout.panel_state(pane) == PanelState::Front);
    let shown = dock::shown_left_tab(app);
    if front == shown {
        return Vec::new();
    }
    // A panel whose flag is already on needs no key; the one that is showing
    // but no longer in front is turned off first.
    let mut keys = Vec::new();
    if let Some(key) = shown
        .filter(|pane| dock::pane_is_flag_set(app, *pane))
        .and_then(dock::panel_command)
        .and_then(command_key)
    {
        keys.push(key);
    }
    if let Some(key) = front
        .filter(|pane| !dock::pane_is_flag_set(app, *pane))
        .and_then(dock::panel_command)
        .and_then(command_key)
    {
        keys.push(key);
    }
    keys
}

/// The key press that runs the keymap command `command`, if it is bound.
///
/// # Arguments
///
/// * `command` - the keymap command id, e.g. `panel.log`.
///
/// # Returns
///
/// `None` when the command is unknown to the keymap.
fn command_key(command: &'static str) -> Option<KeyInput> {
    crate::keys::command_key_input(&craft_keymap::CommandRef::new(command))
}

/// Restyle the dock as Material side sheets (the word-processor layout):
/// panes on `surface_container_low` (the desk), tab strips on
/// `surface_container`, the open tab as a tonal (`secondary_container`)
/// tab, the accent in `primary` and dividers in `outline_variant`.
fn m3_dock_style(style: &mut DockStyle, palette: &Palette) {
    use crate::palette::rgb;

    let m3 = &palette.m3;
    style.background = rgb(m3.surface_container_low);
    style.tab_background = rgb(m3.surface_container);
    style.active_background = rgb(m3.secondary_container);
    style.text = rgb(m3.on_secondary_container);
    style.inactive_text = rgb(m3.on_surface_variant);
    style.accent = rgb(m3.primary);
    style.border = egui::Stroke::new(1.0, rgb(m3.outline_variant));
    style.tab_height = 32.0;
    style.drag_bar_width = crate::dock_tabs::DRAG_BAR_WIDTH;
    style.floating_background = rgb(m3.surface_container_high);
    style.floating_stroke = egui::Stroke::new(1.0, rgb(m3.outline_variant));
}

/// The Messages pane: the transcript, whose right-click opens the context
/// menu.
pub(super) fn messages_body(
    ui: &mut egui::Ui,
    app: &mut App,
    messages: &mut MessagesView,
    palette: &Palette,
) {
    dialogs::context_menu::install(ui.ctx());
    dialogs::context_menu::clear_selection_after_menu(ui.ctx(), app);
    if crate::panels::empty_state::is_empty_session(app) {
        crate::panels::empty_state::empty_state_ui(ui, app, palette);
    }
    // The focused session's pending questions are drawn in the transcript as
    // inline widgets (spec `userquestion` FR-001): the transcript is the one
    // surface for a pending question, so no window-modal dialog draws it.
    //
    // Drawing one is what starts its answer delay, so every pending question is
    // stamped now and gated on its own delay from this frame (FR-018). The
    // stamp is taken before the transcript borrows the list.
    let answerable = app.note_questions_shown();
    let transcript =
        messages.show_with_questions(ui, app, palette, &app.session.questions, &answerable);
    messages.apply_actions(ui.ctx(), app);
    dialogs::context_menu::set_transcript_area(
        ui.ctx(),
        transcript.layer_id,
        transcript.interact_rect,
    );
    // A right-click on the transcript is kept from egui (it would move the
    // text selection) and handed over here.
    let kept_click = dialogs::context_menu::take_transcript_right_click(ui.ctx());
    let right_click = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
    // `contains_pointer`, not `hovered`: the transcript's selectable text
    // sits on top of its hover-only node.
    // The overlays do not lock the prompt.
    let is_covered = dialogs::locks_prompt(app) || dialogs::overlay_open(ui.ctx());
    if (kept_click || (right_click && transcript.contains_pointer())) && !is_covered {
        let message = messages.message_at_pointer().map(str::to_string);
        dialogs::context_menu::open_transcript(ui.ctx(), app, message);
    }
}

/// A pane with no panel of its own (the queue, drawn above the prompt): its
/// name, so the pane is labelled.
fn placeholder(ui: &mut egui::Ui, pane: PaneId) {
    ui.weak(format!("{} panel", pane.label()));
}
