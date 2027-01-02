//! The MCP management dialog (spec `mcpmanage`): one wide Material modal with
//! an `Installed` / `Discover` / `Add` tab bar.
//!
//! `Installed` lists every server the session has (configured and bridged) as
//! selectable rows with their status word, transport, tool count and source,
//! and a details pane for the highlighted one: its endpoint, the file that
//! declares it, its owner, its tool names and the credential names its
//! definition declares - never their values (FR-006, FR-023). `Discover` lists
//! what the scan proposed, with whether each row is on. `Add` is the form that
//! writes a new `mcp.<id>` entry (FR-016 - FR-020).
//!
//! app-core owns the state and the keys (`input::handle_key` routes every key
//! to `app::mcp_servers::handle_mcp_servers_key` while this is open). Drawing
//! therefore only *selects*: a click on a row or a field moves the App's own
//! selection, while a click that performs an action - enable, disable, remove,
//! submit, change tab - sends the key it stands for, so the action runs on the
//! one code path the keyboard uses (FR-021). That is the same split the
//! `/mcp discover` dialog uses.
//!
//! Dependencies: `codemason-app-core` (the dialog state and its actions),
//! `codemason-agent` (`McpStatus`, `McpDiscoverySource`), `egui`, and this
//! crate's `material` components, palette and the shared store-detail helpers.

use codemason_agent::mcp::McpDiscoverySource;
use codemason_app_core::app::App;
use codemason_app_core::app::mcp_servers::{
    McpAddField, McpServerRow, McpServersState, McpServersTab,
};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use egui::{RichText, Vec2};

use crate::dialogs::stores::frame::{detail_field, detail_heading};
use crate::dialogs::{material_hint, material_modal_closable, plain, send_key};
use crate::material::button::{ButtonKind, button};
use crate::material::list::{DENSE_HEIGHT, dense_item_option_sized};
use crate::material::tabs::primary_tabs;
use crate::material::text_field::{ValueCursor, outlined_editable_value};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "MCP servers";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// The width of the dialog, in points.
const WIDTH: f32 = 920.0;

/// The height of a tab's list area, in points.
const LIST_HEIGHT: f32 = 340.0;

/// Width of the details pane, in points.
const DETAILS_WIDTH: f32 = 320.0;

/// The share of the dialog's width the add form's fields take.
const FORM_SHARE: f32 = 0.62;

/// What an empty Installed list says.
pub const NO_SERVERS: &str = "No MCP servers yet.";

/// The hint above an empty Installed list: where a server comes from.
pub const NO_SERVERS_HINT: &str = "Press Tab to reach Discover or Add, or run /mcp add.";

/// What an empty Discover list says, naming what the scan searched (FR-015).
pub const NO_DISCOVERED: &str =
    "Nothing found on PATH, in the npm global packages or in ~/.config/codemason/servers/.";

/// The key legend under the Installed list.
pub const INSTALLED_HINT: &str =
    "Up/Down select  Space enable/disable  r remove  Tab change tab  Esc close";

/// The key legend under the Discover list.
pub const DISCOVER_HINT: &str = "Up/Down select  Space enable/disable  Tab change tab  Esc close";

/// The key legend under the add form.
pub const ADD_HINT: &str = "Tab/Up/Down move  Space cycle transport  Enter add  Esc close";

/// The button that switches the highlighted server on or off.
pub const TOGGLE: &str = "Enable / disable";

/// The button that removes the highlighted configured server.
pub const REMOVE: &str = "Remove";

/// The button that submits the add form.
pub const ADD: &str = "Add server";

/// Draw the MCP management dialog while the App shows it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `mcp_manager` is drawn.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    // The state is taken out for the draw: the closure needs `&mut App` for a
    // selection change, which cannot coexist with a borrow of the slot.
    let Some(mut state) = app.mcp_manager.take() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    let mut keys: Vec<KeyInput> = Vec::new();

    let (_, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_mcp_servers",
        TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            let mut selected = state.tab.index();
            let labels: Vec<&str> = McpServersTab::ALL.iter().map(|tab| tab.label()).collect();
            if primary_tabs(ui, &palette, &labels, &mut selected).changed() {
                // A tab is a key press so any work the switch needs (the
                // discovery scan) runs on app-core's path, not here.
                keys.extend(tab_keys(state.tab, McpServersTab::ALL[selected]));
            }
            ui.add_space(space::SM);
            match state.tab {
                McpServersTab::Installed => installed_tab(ui, &palette, &mut state, &mut keys),
                McpServersTab::Discover => discover_tab(ui, &palette, &mut state, &mut keys),
                McpServersTab::Add => add_tab(ui, &palette, &mut state, &mut keys),
            }
            ui.add_space(space::MD);
            if let Some(feedback) = &state.feedback {
                material_hint(ui, &palette, feedback);
            }
            ui.add_space(space::SM);
            let hint = match state.tab {
                McpServersTab::Installed => INSTALLED_HINT,
                McpServersTab::Discover => DISCOVER_HINT,
                McpServersTab::Add => ADD_HINT,
            };
            material_hint(ui, &palette, hint);
        },
    );

    app.mcp_manager = Some(state);
    if close {
        keys.push(plain(Key::Esc));
    }
    for key in keys {
        send_key(ctx, key);
    }
    true
}

/// Control held, for the tab keys.
///
/// `Ctrl+Tab` is the tab key because it cannot be typed: reserving `[`/`]`
/// instead would make an IPv6 URL literal or a bracketed argument impossible to
/// enter in the add form.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    alt: false,
    shift: false,
    cmd: false,
};

/// The keys that move the tab bar from `from` to `to`, taking the shorter way.
fn tab_keys(from: McpServersTab, to: McpServersTab) -> Vec<KeyInput> {
    let count = McpServersTab::ALL.len();
    let forward = (to.index() + count - from.index()) % count;
    let backward = count - forward;
    let key = if forward <= backward {
        Key::Tab
    } else {
        Key::BackTab
    };
    vec![KeyInput { key, mods: CTRL }; forward.min(backward)]
}

/// Draw the Installed tab (FR-005, FR-006).
fn installed_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut McpServersState,
    keys: &mut Vec<KeyInput>,
) {
    if state.rows.is_empty() {
        material_hint(ui, palette, NO_SERVERS);
        material_hint(ui, palette, NO_SERVERS_HINT);
        return;
    }
    let height = LIST_HEIGHT;
    let list_width = (ui.available_width() - DETAILS_WIDTH - space::MD).max(200.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(list_width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("codemason_mcp_servers_rows")
                    .max_height(height)
                    .show(ui, |ui| {
                        // Only the rows intersecting the viewport are laid out
                        // (NFR-002): egui culls painting, not layout, so a machine
                        // whose scans found hundreds of servers would otherwise
                        // lay out every row on every frame.
                        let clip = ui.clip_rect();
                        for (index, row) in state.rows.iter().enumerate() {
                            let top = ui.cursor().top();
                            if top + DENSE_HEIGHT < clip.top() || top > clip.bottom() {
                                ui.add_space(DENSE_HEIGHT);
                                continue;
                            }
                            let response = dense_item_option_sized(
                                ui,
                                palette,
                                space::XS,
                                &row_headline(row),
                                index == state.selected,
                                DENSE_HEIGHT,
                            );
                            if response.clicked() {
                                state.selected = index;
                            }
                        }
                    });
            },
        );
        ui.add_space(space::MD);
        ui.allocate_ui_with_layout(
            Vec2::new(DETAILS_WIDTH, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("codemason_mcp_servers_details")
                    .max_height(height)
                    .show(ui, |ui| {
                        if let Some(row) = state.rows.get(state.selected) {
                            details(ui, palette, row);
                        }
                    });
            },
        );
    });
    ui.add_space(space::SM);
    if let Some(pending) = &state.pending_remove {
        // Removing an entry deletes the credentials inside it, so the prompt says
        // so, and a second press is what confirms it (FR-009).
        crate::material::dialog::dialog_error(
            ui,
            palette,
            &format!(
                "Remove `{pending}`? Its credentials are deleted with it, and there is no undo. \
                 Press r to confirm, Esc to cancel."
            ),
        );
    }
    ui.horizontal(|ui| {
        if button(ui, palette, ButtonKind::Filled, None, TOGGLE).clicked() {
            keys.push(plain(Key::Char(' ')));
        }
        let removable = state
            .rows
            .get(state.selected)
            .is_some_and(|row| !row.is_bridged());
        let removed = ui
            .add_enabled_ui(removable, |ui| {
                button(ui, palette, ButtonKind::Outlined, None, REMOVE)
            })
            .inner
            .clicked();
        if removed {
            keys.push(plain(Key::Char('r')));
        }
    });
}

/// The one line that identifies a row: id, status word, transport, tool count
/// and source.
///
/// One string rather than several columns so the row keeps a single accessible
/// name (NFR-005), and the status is a word, never only a colour.
fn row_headline(row: &McpServerRow) -> String {
    let switched_off = if row.enabled { "" } else { " (off)" };
    format!(
        "{}  -  {}{switched_off}  -  {}  -  {} tool(s)  -  {}",
        row.id, row.status, row.transport, row.tool_count, row.source
    )
}

/// Draw the details pane for `row` (FR-006, FR-023).
fn details(ui: &mut egui::Ui, palette: &Palette, row: &McpServerRow) {
    detail_heading(ui, palette, &row.id);
    detail_field(ui, palette, "Status", &row.status.to_string());
    detail_field(
        ui,
        palette,
        "Enabled",
        if row.enabled { "yes" } else { "no" },
    );
    detail_field(ui, palette, "Transport", &row.transport);
    // FR-023: a credential can sit in a command argument or in the URL
    // (`?token=...`, or user info), so the endpoint is redacted like `env` and
    // `headers` are, and shown with any URL user info stripped.
    let endpoint = codemason_agent::sanitize::mask_url_credentials(
        &codemason_agent::sanitize::redact_secrets(&row.endpoint),
    );
    detail_field(
        ui,
        palette,
        if row.transport == "stdio" {
            "Command"
        } else {
            "URL"
        },
        &endpoint,
    );
    detail_field(ui, palette, "Source", &row.source);
    if let Some(declaration) = &row.declaration {
        detail_field(ui, palette, "Defined in", declaration);
    }
    if let Some((label, owner)) = &row.owner {
        detail_field(ui, palette, "Owner", &format!("{label} {owner}"));
    }
    if !row.credential_names.is_empty() {
        // The names only: a value is never drawn (FR-023).
        detail_field(ui, palette, "Credentials", &row.credential_names.join(", "));
    }
    detail_heading(ui, palette, "Tools");
    if row.tool_names.is_empty() {
        ui.label(
            RichText::new("None advertised")
                .size(text_size::SMALL)
                .color(rgb(palette.m3.on_surface_variant)),
        );
    } else {
        for name in &row.tool_names {
            ui.label(
                RichText::new(name)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface)),
            );
        }
    }
}

/// Draw the Discover tab (FR-013 - FR-015).
fn discover_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut McpServersState,
    keys: &mut Vec<KeyInput>,
) {
    if state.discover.is_empty() {
        material_hint(
            ui,
            palette,
            if state.discover_scanned {
                NO_DISCOVERED
            } else {
                "Scanning for MCP servers..."
            },
        );
        return;
    }
    let height = LIST_HEIGHT;
    egui::ScrollArea::vertical()
        .id_salt("codemason_mcp_servers_discover")
        .max_height(height)
        .show(ui, |ui| {
            // Virtualised for the same reason as the Installed rows (NFR-002):
            // a PATH + npm + registry scan can propose hundreds of servers.
            let clip = ui.clip_rect();
            for (index, server) in state.discover.iter().enumerate() {
                let top = ui.cursor().top();
                if top + DENSE_HEIGHT < clip.top() || top > clip.bottom() {
                    ui.add_space(DENSE_HEIGHT);
                    continue;
                }
                let marker = if state.discover_enabled.get(index).copied().unwrap_or(false) {
                    "[x]"
                } else {
                    "[ ]"
                };
                let source = match &server.definition_file {
                    Some(path) => {
                        format!("{} [{}]", source_label(&server.source), path.display())
                    }
                    None => source_label(&server.source).to_string(),
                };
                let headline = format!("{marker} {}  -  {}  -  {source}", server.id, server.name);
                let response = dense_item_option_sized(
                    ui,
                    palette,
                    space::XS,
                    &headline,
                    index == state.discover_selected,
                    DENSE_HEIGHT,
                );
                if response.clicked() {
                    state.discover_selected = index;
                }
            }
        });
    ui.add_space(space::SM);
    ui.horizontal(|ui| {
        // The same pointer control the Installed tab gives the same action: a
        // row click only selects, so without this the action needs Space.
        if button(ui, palette, ButtonKind::Filled, None, TOGGLE).clicked() {
            keys.push(plain(Key::Char(' ')));
        }
    });
}

/// The short source label a discovered row prints.
fn source_label(source: &McpDiscoverySource) -> &'static str {
    match source {
        McpDiscoverySource::SystemPath => "PATH",
        McpDiscoverySource::NpmGlobal { .. } => "npm global",
        McpDiscoverySource::McpRegistry { .. } => "MCP registry",
        McpDiscoverySource::Plugin { .. } => "plugin",
        McpDiscoverySource::Connector { .. } => "connector",
    }
}

/// The fields the add form shows for `transport`, in display order (FR-016).
fn shown_fields(transport: &codemason_config::McpTransport) -> Vec<McpAddField> {
    McpAddField::ALL
        .into_iter()
        .filter(|field| field.applies_to(transport.clone()))
        .collect()
}

/// Draw the Add tab (FR-016 - FR-019).
fn add_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut McpServersState,
    keys: &mut Vec<KeyInput>,
) {
    let transport = state.form.transport.clone();
    let field_width = (ui.available_width() * FORM_SHARE).max(240.0);
    let mut focus: Option<McpAddField> = None;
    // A fixed height: inside the modal's scrolling body `available_height` is 0,
    // which would lay the fields out in a zero-height area and clip them.
    ui.allocate_ui_with_layout(
        Vec2::new(field_width, LIST_HEIGHT),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            for field in shown_fields(&transport) {
                let active = state.form_field == field;
                let (value, cursor, supporting) = if field == McpAddField::Transport {
                    (
                        transport.to_string(),
                        None,
                        "Space or Left/Right cycles stdio, http, sse",
                    )
                } else {
                    match state.form.field_ref(field) {
                        Some(text) => (
                            text.text().to_string(),
                            Some(ValueCursor::of(text)),
                            field.placeholder(),
                        ),
                        None => continue,
                    }
                };
                let response = outlined_editable_value(
                    ui,
                    palette,
                    field.label(),
                    &value,
                    active,
                    Some(supporting),
                    state.form_error.is_some(),
                    cursor,
                );
                if response.clicked() {
                    focus = Some(field);
                }
                ui.add_space(space::SM);
            }
            if let Some(error) = &state.form_error {
                // The shared component, not a hand-styled label: every dialog's
                // error text looks and reads the same (test_material_dialog).
                crate::material::dialog::dialog_error(ui, palette, error);
                ui.add_space(space::SM);
            }
            if button(ui, palette, ButtonKind::Filled, None, ADD).clicked() {
                keys.push(plain(Key::Enter));
            }
        },
    );
    if let Some(field) = focus {
        state.form_field = field;
    }
}
