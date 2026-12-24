//! The list dialogs: `/mcp discover` (`App::mcp_discover`), `/plugins list`
//! (`App::plugins_list`) and the `/backend` switcher (`App::backend_panel`).
//!
//! app-core runs all three from the keyboard (`input::handle_key`):
//! - `/mcp discover` and `/plugins list`: Up/Down (or k/j) and Home/End move
//!   the highlight, Space toggles the highlighted server or plugin (the
//!   result is shown as a feedback line), Esc closes;
//! - `/backend`: Up/Down move the highlight, Enter switches to the
//!   highlighted backend, Esc closes.
//!
//! The keys reach the App through the router, as in the TUI. These dialogs
//! draw the rows as Material list items (`super::pickers::entry_list_with`,
//! shared with the pickers); a click moves the highlight (the state the
//! arrows move), and the action row sends the key that does the same thing:
//! Toggle sends Space, Switch sends Enter, and the headline's close ("X")
//! button sends Esc. The `/backend` dialog's Sandboxes button opens the
//! Sandboxes dialog (`super::sandboxes`) in its place. The `/backend` rows carry
//! a `badge` on the active backend.
//!
//! Dependencies: `codemason-app-core`, `codemason-agent`, `egui` and this
//! crate's Material list, badge and palette.

use codemason_agent::mcp::McpDiscoverySource;
use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;

use super::pickers::entry_list_with;
use super::{action_row, material_hint, material_modal_closable, plain, send_key};
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::ButtonKind;
use crate::material::dialog::dialog_error;
use crate::material::feedback::error_banner;
use crate::metrics::space;
use crate::palette::palette_for;

/// Title of the `/mcp discover` dialog, as the TUI's heading.
pub const MCP_DISCOVER_TITLE: &str = "MCP Server Discovery";

/// Title of the `/plugins list` dialog, as the TUI's border title.
pub const PLUGINS_LIST_TITLE: &str = "/plugins list";

/// Accessible label of the `/mcp discover` server list.
pub const SERVERS_LABEL: &str = "Servers";

/// Accessible label of the `/plugins list` rows.
pub const PLUGINS_LABEL: &str = "Plugins";

/// Accessible label of the `/backend` rows.
pub const BACKENDS_LABEL: &str = "Backends";

/// The badge the active `/backend` row carries.
pub const ACTIVE_MARK: &str = "Active";

/// The button that toggles the highlighted row (Space).
pub const TOGGLE: &str = "Toggle";

/// The button that switches to the highlighted backend (Enter).
pub const SWITCH: &str = "Switch";

/// The button that opens the Sandboxes dialog instead.
pub const SANDBOXES: &str = "Sandboxes";

/// The accessible name (and hover text) of each dialog's close button (Esc).
pub const CLOSE: &str = "Close";

/// Width of a list dialog's content, in points.
const WIDTH: f32 = 440.0;

/// The `/backend` title, naming the active backend's kind. It is short because a
/// headline is one line, which is cut at the close button.
#[must_use]
pub fn backend_title(active_kind: &str) -> String {
    format!("Backend - active: {active_kind}")
}

/// The TUI's source label of a discovered server.
fn source_label(source: &McpDiscoverySource) -> &'static str {
    match source {
        McpDiscoverySource::SystemPath => "PATH",
        McpDiscoverySource::NpmGlobal { .. } => "npm global",
        McpDiscoverySource::McpRegistry { .. } => "MCP registry",
        McpDiscoverySource::Plugin { .. } => "plugin",
        McpDiscoverySource::Connector { .. } => "connector",
    }
}

/// Draw the `/mcp discover` dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `mcp_discover` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show_mcp_discover(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(state) = app.mcp_discover.as_ref() else {
        return false;
    };
    let rows: Vec<String> = state
        .servers
        .iter()
        .enumerate()
        .map(|(i, srv)| {
            let marker = if state.enabled.get(i).copied().unwrap_or(false) {
                "[x]"
            } else {
                "[ ]"
            };
            let source = match &srv.definition_file {
                Some(path) => format!("{} [{}]", source_label(&srv.source), path.display()),
                None => source_label(&srv.source).to_string(),
            };
            format!("{marker} {}  {}  {source}", srv.id, srv.name)
        })
        .collect();
    let hints = vec![None; rows.len()];
    let selected = state.selected;
    let feedback = state.feedback.clone();
    let palette = palette_for(app, ctx);
    let mut clicked = None;
    let (_, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_mcp_discover",
        MCP_DISCOVER_TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            if rows.is_empty() {
                material_hint(ui, &palette, "No MCP servers detected.");
                ui.add_space(space::SM);
                material_hint(
                    ui,
                    &palette,
                    "Install MCP servers via npm (e.g. \
                     @modelcontextprotocol/servers/server-filesystem) or place configs in \
                     ~/.config/codemason/servers/ and retry.",
                );
            } else {
                clicked = entry_list_with(
                    ui,
                    &palette,
                    SERVERS_LABEL,
                    &rows,
                    &hints,
                    selected,
                    super::pickers::LIST_SHARE,
                    |_, _| (),
                );
            }
            if let Some(feedback) = &feedback {
                ui.add_space(space::SM);
                material_hint(ui, &palette, feedback);
            }
            ui.add_space(space::LG);
            action_row(
                ui,
                &palette,
                &[(
                    TOGGLE,
                    ButtonKind::Filled,
                    &[plain(Key::Char(' '))],
                    !rows.is_empty(),
                )],
            );
            ui.add_space(space::MD);
            material_hint(
                ui,
                &palette,
                "Up/Down navigate  Space enable/disable  Esc close",
            );
        },
    );
    // The headline's close button is Esc's click.
    if close {
        send_key(ctx, plain(Key::Esc));
    }
    if let Some((i, _)) = clicked
        && let Some(state) = app.mcp_discover.as_mut()
    {
        state.selected = i;
    }
    true
}

/// Draw the `/plugins list` dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `plugins_list` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show_plugins_list(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(state) = app.plugins_list.as_ref() else {
        return false;
    };
    let rows = state.view.body.clone();
    let header = state.view.header.clone();
    let heading = state.heading.clone();
    let attribution = state.view.attribution.clone();
    let hints = vec![None; rows.len()];
    let selected = state.selected;
    let feedback = state.feedback.clone();
    let palette = palette_for(app, ctx);
    let mut clicked = None;
    let (_, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_plugins_list",
        PLUGINS_LIST_TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            if let Some(heading) = &heading {
                material_hint(ui, &palette, heading);
            }
            if !attribution.is_empty() {
                material_hint(ui, &palette, &attribution);
            }
            if let Some(header) = &header {
                ui.monospace(header);
            }
            ui.add_space(space::SM);
            clicked = entry_list_with(
                ui,
                &palette,
                PLUGINS_LABEL,
                &rows,
                &hints,
                selected,
                super::pickers::LIST_SHARE,
                |_, _| (),
            );
            if let Some(feedback) = &feedback {
                ui.add_space(space::SM);
                material_hint(ui, &palette, feedback);
            }
            ui.add_space(space::LG);
            action_row(
                ui,
                &palette,
                &[(
                    TOGGLE,
                    ButtonKind::Filled,
                    &[plain(Key::Char(' '))],
                    !rows.is_empty(),
                )],
            );
            ui.add_space(space::MD);
            material_hint(
                ui,
                &palette,
                "Up/Down navigate  Space enable/disable  Esc close",
            );
        },
    );
    // The headline's close button is Esc's click.
    if close {
        send_key(ctx, plain(Key::Esc));
    }
    if let Some((i, _)) = clicked
        && let Some(state) = app.plugins_list.as_mut()
    {
        state.selected = i;
    }
    true
}

/// Draw the `/backend` switcher while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `backend_panel` is drawn.
///
/// # Returns
///
/// `true` while the panel is open.
pub fn show_backend_panel(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(state) = app.backend_panel.as_ref() else {
        return false;
    };
    let active_kind = state
        .rows
        .iter()
        .find(|row| row.active)
        .map_or("none", |row| row.kind);
    let rows: Vec<String> = state
        .rows
        .iter()
        .map(|row| {
            let detail = row
                .detail
                .as_deref()
                .map(|d| format!(" - {d}"))
                .unwrap_or_default();
            format!(
                "{}  {}  {}  {}{detail}",
                row.id, row.kind, row.health, row.connection
            )
        })
        .collect();
    let active: Vec<bool> = state.rows.iter().map(|row| row.active).collect();
    let hints = vec![None; rows.len()];
    let selectable = state
        .rows
        .get(state.cursor)
        .is_some_and(|row| row.is_selectable());
    let cursor = state.cursor;
    // The row has one line, which is often too short for it.
    let reason = state.rows.get(cursor).and_then(|row| row.detail.clone());
    let warning = state.warning.clone();
    let title = backend_title(active_kind);
    let palette = palette_for(app, ctx);
    let mut clicked = None;
    let mut sandboxes = false;
    let (_, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_backend_panel",
        &title,
        WIDTH,
        CLOSE,
        |ui| {
            if let Some(warning) = &warning {
                error_banner(ui, &palette, warning, |_| {});
                ui.add_space(space::MD);
            }
            clicked = entry_list_with(
                ui,
                &palette,
                BACKENDS_LABEL,
                &rows,
                &hints,
                cursor,
                super::pickers::LIST_SHARE,
                |i, ui| {
                    if active[i] {
                        badge(ui, &palette, BadgeTone::Primary, ACTIVE_MARK);
                    }
                },
            );
            if let Some(reason) = &reason {
                ui.add_space(space::MD);
                dialog_error(ui, &palette, reason);
            }
            ui.add_space(space::LG);
            // No key stands for Sandboxes, so it sends none.
            let buttons = action_row(
                ui,
                &palette,
                &[
                    (SWITCH, ButtonKind::Filled, &[plain(Key::Enter)], selectable),
                    (SANDBOXES, ButtonKind::Text, &[], true),
                ],
            );
            sandboxes = buttons.last().is_some_and(egui::Response::clicked);
            ui.add_space(space::MD);
            material_hint(ui, &palette, "Up/Down move  Enter switch  Esc close");
        },
    );
    // The headline's close button is Esc's click.
    if close {
        send_key(ctx, plain(Key::Esc));
    }
    if let Some((i, _)) = clicked
        && let Some(state) = app.backend_panel.as_mut()
    {
        state.cursor = i;
    }
    if sandboxes {
        app.close_backend_panel();
        app.open_sandbox_panel();
        ctx.request_repaint();
    }
    true
}
