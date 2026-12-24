//! The right-click context menu, over `App::context_menu`: Cut / Copy /
//! Paste on the prompt, Copy / Copy as Markdown / Quote in reply on the
//! transcript.
//!
//! A right-click on the prompt or the transcript opens it through app-core
//! ([`open`] calls `App::open_context_menu`), which decides, as in the TUI,
//! which items are enabled: Cut with a selection in the input, Copy with a
//! selection in the pane, Paste in the input with text on the clipboard. On
//! the transcript ([`open_transcript`]), Copy is enabled with a text
//! selection in it, and Copy as Markdown and Quote in reply when the menu
//! opened over a message; app-core runs those two itself.
//!
//! Copy on the transcript copies the text the user last selected there.
//! egui restarts its label selection on any press, the right-click that
//! opens this menu included, and while a button is held on a label it moves
//! the selection's end to the pointer. So [`TranscriptSelection`] takes a
//! right-press on the transcript (and its release) out of egui's input
//! before egui sees it, and reports the click to the shell
//! ([`take_transcript_right_click`]) to open the menu: the selection stays
//! highlighted, whole, while the menu is open, and clears only when an item
//! is chosen, Esc is pressed or the user clicks elsewhere. It also keeps the last settled
//! selection's text (egui reports it with `OutputCommand::TextSelectionSettled`)
//! until a primary press starts a new one. The menu snapshots that text when
//! it opens (the press that picks Copy starts a new selection) and Copy
//! copies the snapshot; with none kept, Copy is disabled. Once the menu
//! closes, [`clear_selection_after_menu`] clears the selection.
//!
//! While it is open app-core owns the keyboard (the menu is an input lock):
//! Up/Down move the highlight past disabled items and Esc closes, through
//! the router, as in the TUI. A left click outside the menu closes it, as
//! in the TUI.
//!
//! The menu is drawn on a Material menu surface ([`menu_frame`]) with one
//! [`menu_item`] per action: the action's icon leads, its label follows and
//! its shortcut trails, and the row app-core's cursor is on is drawn as the
//! menu's selected item. An item app-core disabled is drawn disabled, as
//! before.
//!
//! Running an item is the one GUI step: the selection the items act on is
//! the egui prompt editor's, which app-core does not see (its
//! `execute_context_action` leaves Copy and Cut to the frontend). So Enter
//! ([`prepare`] takes it before the router) or a click closes the menu
//! through app-core (Esc) and queues the item; the next frame, before the
//! prompt reads input, [`apply_pending`] puts back the prompt's selection
//! from when the menu opened (egui collapses it when the prompt loses the
//! keyboard), gives the prompt the keyboard and hands it the matching egui
//! event (`Copy`, `Cut`, or `Paste` with the
//! clipboard text), so the prompt editor cuts, copies or pastes its own
//! selection exactly as for Ctrl+X/C/V. A disabled item only closes the
//! menu, as app-core's Enter does.
//!
//! Dependencies: `codemason-app-core` (the menu state, the clipboard),
//! `egui`, and this crate's Material menu.

use codemason_app_core::app::{App, ContextAction, SelectionPane};
use codemason_app_core::input_event::Key;
use egui::Id;

use super::{plain, send_key};
use crate::icons::Icon;
use crate::material::menu::{menu_frame, menu_item, menu_item_selected};
use crate::palette::palette_for;
use crate::panels::prompt::prompt_id;

/// Accessible label of the menu.
pub const CONTEXT_MENU_LABEL: &str = "Context menu";

/// Narrowest the menu surface is drawn, in points: a menu is wider than the
/// label that opened it, so its items do not crowd the pointer.
const SURFACE_MIN_WIDTH: f32 = 180.0;

/// The item labels, as the TUI shows them.
#[must_use]
pub fn item_label(action: ContextAction) -> &'static str {
    match action {
        ContextAction::Cut => "Cut",
        ContextAction::Copy => "Copy",
        ContextAction::Paste => "Paste",
        ContextAction::CopyMarkdown => "Copy as Markdown",
        ContextAction::QuoteReply => "Quote in reply",
    }
}

/// The action's leading icon, or `None` for one with no icon in the bundled
/// face.
#[must_use]
pub fn item_icon(action: ContextAction) -> Option<Icon> {
    match action {
        ContextAction::Cut => Some(Icon::Cut),
        ContextAction::Copy => Some(Icon::Copy),
        ContextAction::Paste => Some(Icon::Paste),
        ContextAction::CopyMarkdown => Some(Icon::Markdown),
        ContextAction::QuoteReply => Some(Icon::Quote),
    }
}

/// The egui memory slot of where the menu opens.
fn anchor_id() -> Id {
    Id::unique("codemason_context_menu_anchor")
}

/// The egui memory slot of the prompt editor's state when the menu opened.
fn saved_state_id() -> Id {
    Id::unique("codemason_context_menu_prompt_state")
}

/// The egui memory slot of the item to run next frame.
fn pending_id() -> Id {
    Id::unique("codemason_context_menu_pending")
}

/// Open the context menu over `pane` at the pointer.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `open_context_menu` builds the items.
/// * `pane` - the pane right-clicked (`Input` for the prompt).
/// * `has_selection` - whether that pane's text field holds a selection.
pub fn open(ctx: &egui::Context, app: &mut App, pane: SelectionPane, has_selection: bool) {
    let at = ctx
        .input(|i| i.pointer.interact_pos())
        .unwrap_or_else(|| ctx.content_rect().center());
    ctx.data_mut(|d| d.insert_temp(anchor_id(), at));
    // The prompt loses the keyboard while the menu is open, and egui then
    // collapses its selection; keep it for the item to act on.
    let saved = matches!(pane, SelectionPane::Input)
        .then(|| egui::TextEdit::load_state(ctx, prompt_id()))
        .flatten();
    ctx.data_mut(|d| match saved {
        Some(state) => {
            d.insert_temp(saved_state_id(), state);
        }
        None => d.remove::<egui::text_edit::TextEditState>(saved_state_id()),
    });
    app.open_context_menu(0, 0, pane, has_selection);
}

/// Open the context menu over the transcript at the pointer.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `open_transcript_context_menu` builds the items.
/// * `message` - the text of the message under the pointer, if any.
pub fn open_transcript(ctx: &egui::Context, app: &mut App, message: Option<String>) {
    let at = ctx
        .input(|i| i.pointer.interact_pos())
        .unwrap_or_else(|| ctx.content_rect().center());
    ctx.data_mut(|d| {
        d.insert_temp(anchor_id(), at);
        d.remove::<egui::text_edit::TextEditState>(saved_state_id());
    });
    // Snapshot the text now: the press that picks Copy starts a new
    // selection before its click lands.
    let text = selected_transcript_text(ctx);
    let has_selection = text.is_some();
    ctx.data_mut(|d| d.insert_temp(copy_text_id(), text));
    app.open_transcript_context_menu(has_selection, message);
}

/// The egui memory slot of the transcript text Copy copies.
fn copy_text_id() -> Id {
    Id::unique("codemason_context_menu_copy_text")
}

/// Copy the transcript text snapshotted when the menu opened and close the
/// menu.
fn copy_transcript_selection(ctx: &egui::Context) {
    let text = ctx.data_mut(|d| d.remove_temp::<Option<String>>(copy_text_id()));
    if let Some(text) = text.flatten() {
        ctx.copy_text(text);
    }
    send_key(ctx, plain(Key::Esc));
}

/// Keeps the transcript's text selection across the right-click that opens
/// the menu (see the module docs).
///
/// Registered after egui's `LabelSelectionState`, so its end-of-pass hook
/// runs after egui's and sees the selection egui reported in the same pass.
#[derive(Debug, Default)]
pub struct TranscriptSelection {
    /// The selected text, until a primary press starts a new selection.
    text: Option<String>,
    /// Where the transcript was drawn last frame: its layer and visible
    /// rect ([`set_transcript_area`]).
    area: Option<(egui::LayerId, egui::Rect)>,
    /// A right-press on the transcript was taken from egui and its release
    /// has not come yet.
    holding: bool,
    /// A right-click on the transcript completed, for the shell to take.
    clicked: bool,
}

impl TranscriptSelection {
    /// Whether a press at `pos` lands on the transcript: inside its rect and
    /// on its layer, not on a window or popup drawn over it.
    fn over_transcript(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        self.area
            .is_some_and(|(layer, rect)| rect.contains(pos) && ctx.layer_id_at(pos) == Some(layer))
    }
}

impl egui::plugin::Plugin for TranscriptSelection {
    fn debug_name(&self) -> &'static str {
        "codemason_transcript_selection"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // The transcript is in the main window; the plugin sees every window's
        // input.
        if input.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        // egui's label selection reacts to a press of any button, so a
        // right-press on the transcript never reaches it.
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
            if *pressed && self.over_transcript(ctx, *pos) {
                self.holding = true;
                return false;
            }
            if !*pressed && self.holding {
                self.holding = false;
                self.clicked = true;
                ctx.request_repaint();
                return false;
            }
            true
        });
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        if ctx.input(|i| i.pointer.primary_pressed()) {
            self.text = None;
        }
        // The prompt's TextEdit reports its selection the same way; keep
        // only a report made while a label (transcript) selection exists.
        let label_selected = ctx
            .with_plugin::<egui::text_selection::LabelSelectionState, _>(|s| s.has_selection())
            .unwrap_or(false);
        if !label_selected {
            return;
        }
        let settled = ctx.output(|o| {
            o.commands.iter().rev().find_map(|cmd| match cmd {
                egui::OutputCommand::TextSelectionSettled(text) => Some(text.clone()),
                _ => None,
            })
        });
        if let Some(text) = settled {
            self.text = Some(text);
        }
    }
}

/// Record where the transcript was drawn this frame, for the next frame's
/// right-press check.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `layer` - the transcript's layer.
/// * `rect` - its visible rect.
pub fn set_transcript_area(ctx: &egui::Context, layer: egui::LayerId, rect: egui::Rect) {
    ctx.with_plugin::<TranscriptSelection, _>(|s| s.area = Some((layer, rect)));
}

/// Say that the transcript is not drawn, for example behind another tab. No
/// right-click is kept for it, and what was selected in it is no longer in sight.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn clear_transcript_area(ctx: &egui::Context) {
    let was_drawn = ctx
        .with_plugin::<TranscriptSelection, _>(|s| s.area.take().is_some())
        .unwrap_or(false);
    if was_drawn {
        ctx.with_plugin::<egui::text_selection::LabelSelectionState, _>(|s| s.clear_selection());
    }
}

/// Take the right-click on the transcript that [`TranscriptSelection`] kept
/// from egui, if one completed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// `true` once per completed right-click.
pub fn take_transcript_right_click(ctx: &egui::Context) -> bool {
    ctx.with_plugin::<TranscriptSelection, _>(|s| std::mem::take(&mut s.clicked))
        .unwrap_or(false)
}

/// The egui memory slot of the pane whose menu was open last frame.
fn open_pane_id() -> Id {
    Id::unique("codemason_context_menu_open_pane")
}

/// Clear the transcript selection once its menu has closed, by an item, Esc
/// or a click elsewhere: the selection outlives the right-click (see
/// [`TranscriptSelection`]) only until the menu is done with it. Esc reaches
/// app-core, not egui, while the menu is open, so egui never clears it on
/// its own.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `context_menu` is watched.
pub fn clear_selection_after_menu(ctx: &egui::Context, app: &App) {
    let open = app.context_menu.as_ref().map(|menu| menu.pane);
    let was_open = ctx.data_mut(|d| {
        let was = d.get_temp::<SelectionPane>(open_pane_id());
        match open {
            Some(pane) => {
                d.insert_temp(open_pane_id(), pane);
            }
            None => {
                d.remove::<SelectionPane>(open_pane_id());
            }
        }
        was
    });
    if open.is_none() && was_open == Some(SelectionPane::Messages) {
        ctx.with_plugin::<egui::text_selection::LabelSelectionState, _>(|s| s.clear_selection());
    }
}

/// Register [`TranscriptSelection`] on `ctx`; later calls do nothing.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn install(ctx: &egui::Context) {
    if ctx.with_plugin::<TranscriptSelection, _>(|_| ()).is_none() {
        ctx.add_plugin(TranscriptSelection::default());
    }
}

/// The transcript text the user last selected, if any.
///
/// # Arguments
///
/// * `ctx` - the window's context.
///
/// # Returns
///
/// The kept selection, or `None` when there is none or the plugin is not
/// installed.
#[must_use]
pub fn selected_transcript_text(ctx: &egui::Context) -> Option<String> {
    ctx.with_plugin::<TranscriptSelection, _>(|s| s.text.clone())
        .flatten()
}

/// Close the menu through app-core (Esc) and queue `action` for the next
/// frame when it is enabled.
fn choose(ctx: &egui::Context, action: ContextAction, enabled: bool) {
    send_key(ctx, plain(Key::Esc));
    if enabled {
        ctx.data_mut(|d| d.insert_temp(pending_id(), action));
    }
}

/// Take this frame's Enter before the router: it runs the highlighted
/// item (see the module docs).
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the router reads input.
/// * `app` - the App whose menu is open.
pub fn prepare(ctx: &egui::Context, app: &App) {
    let Some(menu) = app.context_menu.as_ref() else {
        return;
    };
    let Some(&(action, enabled)) = menu.items.get(menu.selected) else {
        return;
    };
    // app-core runs Copy as Markdown and Quote in reply on its own Enter.
    if matches!(
        action,
        ContextAction::CopyMarkdown | ContextAction::QuoteReply
    ) {
        return;
    }
    let enter = ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    ..
                }
            )
        });
        input.events.len() != before
    });
    if !enter {
        return;
    }
    if enabled && action == ContextAction::Copy && menu.pane == SelectionPane::Messages {
        copy_transcript_selection(ctx);
    } else {
        choose(ctx, action, enabled);
    }
}

/// Run the item chosen last frame on the prompt editor, before the prompt
/// reads this frame's input: focus the prompt and add the egui event that
/// does the same as the item.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before any widget reads input.
pub fn apply_pending(ctx: &egui::Context) {
    let Some(action) = ctx.data_mut(|d| {
        let action = d.get_temp::<ContextAction>(pending_id());
        d.remove::<ContextAction>(pending_id());
        action
    }) else {
        return;
    };
    let event = match action {
        ContextAction::Cut => Some(egui::Event::Cut),
        ContextAction::Copy => Some(egui::Event::Copy),
        // Pasted through the window's own clipboard: the `Event::Paste`
        // arrives next frame, into the prompt focused below. An `arboard`
        // read here froze the window on Wayland, where the window serves its
        // own selection from this thread.
        ContextAction::Paste => None,
        // Never queued: app-core runs these at once.
        ContextAction::CopyMarkdown | ContextAction::QuoteReply => return,
    };
    let saved = ctx.data_mut(|d| {
        let state = d.get_temp::<egui::text_edit::TextEditState>(saved_state_id());
        d.remove::<egui::text_edit::TextEditState>(saved_state_id());
        state
    });
    if let Some(state) = saved {
        state.store(ctx, prompt_id());
    }
    ctx.memory_mut(|m| m.request_focus(prompt_id()));
    match event {
        Some(event) => ctx.input_mut(|input| input.events.push(event)),
        None => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
    }
}

/// Draw the context menu while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `context_menu` is drawn.
///
/// # Returns
///
/// `true` while the menu is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(menu) = app.context_menu.as_ref() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    let at = ctx
        .data(|d| d.get_temp::<egui::Pos2>(anchor_id()))
        .unwrap_or_else(|| ctx.content_rect().center());
    let mut chosen = None;
    let area = egui::Area::new(Id::unique("codemason_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| {
            // The actions are a Material menu: an icon and label per row,
            // with the row the keyboard is on drawn as the selected item, as
            // the plain selectable buttons were.
            menu_frame(&palette).show(ui, |ui| {
                ui.set_min_width(SURFACE_MIN_WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                let inner = ui.vertical(|ui| {
                    for (i, &(action, enabled)) in menu.items.iter().enumerate() {
                        let icon = item_icon(action);
                        let label = item_label(action);
                        let clicked = ui
                            .add_enabled_ui(enabled, |ui| {
                                if i == menu.selected {
                                    menu_item_selected(ui, &palette, icon, label, None).clicked()
                                } else {
                                    menu_item(ui, &palette, icon, label, None).clicked()
                                }
                            })
                            .inner;
                        if clicked {
                            chosen = Some((action, enabled));
                        }
                    }
                });
                inner.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::MenuListPopup, true, CONTEXT_MENU_LABEL)
                });
            });
        });
    let outside_click = ctx.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| !area.response.rect.contains(pos))
    });
    let pane = menu.pane;
    if let Some((action, enabled)) = chosen {
        match action {
            ContextAction::CopyMarkdown | ContextAction::QuoteReply if enabled => {
                app.execute_context_action(action);
                if action == ContextAction::QuoteReply {
                    ctx.memory_mut(|m| m.request_focus(prompt_id()));
                }
            }
            ContextAction::Copy if enabled && pane == SelectionPane::Messages => {
                copy_transcript_selection(ctx);
            }
            _ => choose(ctx, action, enabled),
        }
    } else if outside_click {
        send_key(ctx, plain(Key::Esc));
    }
    true
}
