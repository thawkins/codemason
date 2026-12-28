//! The `Config > Setup > Websearch` dialog: every search engine `mf_search`
//! can query, with its on/off switch, its API key and the OpenAlex polite-pool
//! address.
//!
//! One Material card per engine, in the order
//! [`codemason_config::SEARCH_ENGINES`] gives them, so the list reads the same
//! way the tool reports it and the `exclude_engines` parameter names it. A card
//! carries the engine's name, what it searches, an **Enabled** checkbox, an API
//! key field where the engine needs one, and the polite-pool address field where
//! it accepts one. Every field shows the value already stored, so the dialog
//! answers "what is set?" as well as "what should be set?"; a key field's eye
//! opens the key for reading and masks it again, and its supporting line names
//! the environment variable that overrides the stored value where there is one.
//!
//! Save writes the snapshot through
//! [`App::save_websearch_settings`](codemason_app_core::app::App::save_websearch_settings),
//! which merges into the user-global `codemason.json` and leaves every key the
//! dialog does not own alone. A refusal (no config file to write, an unreadable
//! one, a failed write) stays in the dialog with its reason rather than closing
//! it and losing the edits. Cancel, the headline's close and Esc close without
//! writing.
//!
//! Whether it is open and the draft are GUI state (egui memory), not App state:
//! no other frontend draws this dialog. Its buttons act locally rather than
//! sending app-core keys, which is why it is one of the overlays
//! [`crate::dialogs::overlay_open`] reports: while it is up the shell sends no
//! keys to the App, so the form's own text fields get the typing. An app-core
//! modal drawn over it owns the keyboard instead, so the dialog is not drawn
//! while one is up ([`crate::dialogs::locks_prompt`]) and the draft waits in the
//! context until that modal closes.
//!
//! Dependencies: `codemason-app-core` (the App and its settings snapshot),
//! `egui`, and this crate's Material components and palette.

use codemason_app_core::app::{App, WebsearchEngineSettings, WebsearchSettings};
use egui::Id;

use crate::dialogs::{body_height, locks_prompt, material_hint, material_modal_closable, saved_in};
use crate::material::button::{ButtonKind, button};
use crate::material::card::{CardKind, card_frame};
use crate::material::checkbox::checkbox;
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::material::text_field::{
    outlined_revealable_secret_field_with_id, outlined_text_field_with_id,
};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Web search";

/// The button that stores the draft.
pub const SAVE: &str = "Save";

/// The button that closes the dialog without storing it.
pub const CANCEL: &str = "Cancel";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// The label of each card's on/off checkbox.
pub const ENABLED: &str = "Enabled";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// The share of the window's height the engine cards may take.
const CARDS_SHARE: f32 = 0.6;

/// The points the rest of the dialog needs: its headline, the hint above the
/// cards and the action row.
const CHROME: f32 = 210.0;

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The settings as they were read, which [`State::draft`] is compared
    /// against to know whether there is anything to save.
    original: WebsearchSettings,
    /// The settings being edited.
    draft: WebsearchSettings,
    /// The ids of the engines whose key the reader opened with the eye.
    revealed: Vec<&'static str>,
    /// What the last save refused with, shown above the cards.
    error: Option<String>,
}

impl State {
    /// Whether the draft differs from what the config file holds.
    fn is_dirty(&self) -> bool {
        self.draft.differs_from(&self.original)
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_websearch_dialog")
}

/// Open the dialog on `settings`.
///
/// The settings are passed in rather than read here so that a caller decides
/// which config the snapshot came from: the window reads its session's
/// ([`App::websearch_settings`](codemason_app_core::app::App::websearch_settings)),
/// a test hands over one it built.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `settings` - the settings the draft starts as, which Save is compared
///   against to know whether anything changed.
pub fn open(ctx: &egui::Context, settings: WebsearchSettings) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                original: settings.clone(),
                draft: settings,
                revealed: Vec::new(),
                error: None,
            },
        );
    });
}

/// Whether the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Open the dialog on the settings `app` would save.
///
/// The read is fallible, and its failure is shown rather than hidden: the
/// dialog opens with no cards, nothing to edit and Save disabled, because the
/// snapshot it would otherwise fall back to carries the compiled defaults - every
/// engine on, no keys - and saving one checkbox from that would overwrite the
/// credentials the unreadable file still holds.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose settings file is read.
pub fn open_for_app(ctx: &egui::Context, app: &App) {
    match app.websearch_settings() {
        Ok(settings) => open(ctx, settings),
        Err(reason) => {
            let empty = WebsearchSettings {
                engines: Vec::new(),
            };
            ctx.data_mut(|d| {
                d.insert_temp(
                    state_id(),
                    State {
                        original: empty.clone(),
                        draft: empty,
                        revealed: Vec::new(),
                        error: Some(format!(
                            "{reason}. Nothing can be edited or saved until the file \
                             reads again; close this and open it once it does."
                        )),
                    },
                );
            });
        }
    }
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App the draft is saved through.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` while the dialog is open (it reports `false` on the frame that closes
/// it).
pub fn show(ctx: &egui::Context, app: &mut App, palette: &Palette) -> bool {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return false;
    };
    // A modal of the App's own drawn over this one owns the keyboard: it is on
    // top, so it is drawn in place of this dialog rather than sharing the frame
    // with it, and the draft waits in the context until it closes.
    if locks_prompt(app) {
        return true;
    }
    let mut save = false;
    let mut cancel = false;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_websearch_modal",
        TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            material_hint(
                ui,
                palette,
                // A snapshot that could not be read has no cards, so the hint
                // about them would describe nothing.
                &if state.draft.engines.is_empty() {
                    "The search settings could not be read.".to_string()
                } else {
                    format!(
                        "Every enabled engine answers a search. A key is stored in {}.",
                        saved_in()
                    )
                },
            );
            ui.add_space(space::MD);
            if let Some(error) = state.error.as_deref() {
                dialog_error(ui, palette, error);
            }
            let height = body_height(ui.ctx(), CARDS_SHARE, CHROME);
            let State {
                draft, revealed, ..
            } = &mut state;
            egui::ScrollArea::vertical()
                .id_salt("codemason_websearch_cards")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for engine in &mut draft.engines {
                        engine_card(ui, palette, engine, revealed);
                        ui.add_space(space::MD);
                    }
                });
            ui.add_space(space::LG);
            // Nothing to store while the draft is what the file holds, so Save
            // says so rather than writing the same values back.
            let ready = state.is_dirty();
            dialog_actions(ui, |ui| {
                save = ui
                    .add_enabled_ui(ready, |ui| {
                        button(ui, palette, ButtonKind::Filled, None, SAVE)
                    })
                    .inner
                    .clicked();
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL).clicked();
            });
        },
    );
    let dismissed = headline_closed || modal.should_close();
    if save {
        match app.save_websearch_settings(&state.draft) {
            Ok(()) => {
                ctx.data_mut(|d| d.remove::<State>(state_id()));
                return false;
            }
            Err(message) => state.error = Some(message),
        }
    } else if cancel || dismissed {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    true
}

/// Draw one engine's card: its name, what it searches, its switch and the
/// fields it needs.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `engine` - the engine's draft settings, which the controls edit.
/// * `revealed` - the engines whose key is drawn in clear text; the eye adds or
///   removes `engine`'s id.
fn engine_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    engine: &mut WebsearchEngineSettings,
    revealed: &mut Vec<&'static str>,
) {
    let m3 = &palette.m3;
    card_frame(CardKind::Outlined, palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(engine.name)
                .size(text_size::TITLE)
                .color(rgb(m3.on_surface)),
        );
        ui.label(
            egui::RichText::new(engine.blurb)
                .size(text_size::SMALL)
                .color(rgb(m3.on_surface_variant)),
        );
        ui.add_space(space::SM);
        if checkbox(ui, palette, engine.enabled, ENABLED).clicked() {
            engine.enabled = !engine.enabled;
        }
        if engine.needs_api_key {
            ui.add_space(space::SM);
            // The field is named for its engine, so a reader (or a screen
            // reader) can tell seven key fields apart.
            let label = format!("{} API key", engine.name);
            let id = Id::unique(("codemason_websearch_key", engine.id));
            let hint = engine.env_var.map(credential_hint);
            let mut shown = revealed.contains(&engine.id);
            outlined_revealable_secret_field_with_id(
                ui,
                palette,
                id,
                &label,
                &mut engine.api_key,
                hint.as_deref(),
                false,
                &mut shown,
            );
            if shown && !revealed.contains(&engine.id) {
                revealed.push(engine.id);
            } else if !shown {
                revealed.retain(|id| *id != engine.id);
            }
        }
        if engine.needs_contact_email {
            ui.add_space(space::SM);
            let label = format!("{} polite-pool email", engine.name);
            let id = Id::unique(("codemason_websearch_email", engine.id));
            outlined_text_field_with_id(
                ui,
                palette,
                id,
                &label,
                &mut engine.contact_email,
                Some("Optional: joins the OpenAlex polite pool."),
                false,
            );
        }
    });
}

/// The supporting line of a credential field: the variable that overrides it.
///
/// # Arguments
///
/// * `env_var` - the variable's name.
///
/// # Returns
///
/// The line, which says the variable wins over the value in the field.
#[must_use]
fn credential_hint(env_var: &'static str) -> String {
    format!("{env_var} in the environment overrides this key.")
}
