//! The Spec menu's Create dialog: the options `/spec create` takes, asked for
//! instead of typed.
//!
//! The Spec tab's **Create** (and the native menu's **Spec > Create**) opens
//! it ([`open`]). [`show`] draws a Material dialog with the two options
//! `/spec create` requires, in its own order (**Name**, then **Requirement**),
//! plus the two optional ones (**From research** and **Target folder**), each
//! with the supporting text the usage block gives it, so the dialog is the
//! command's option list in one place.
//!
//! The two optional ones are dropdowns over what the window can see rather than
//! fields that take typed text: **From research** offers the project's research
//! items ([`research_index`]) and **Target folder** offers the projects the
//! window knows, each with the entry that leaves the option out (`None`,
//! `This project`) preselected. The lists are read once when the dialog opens,
//! so it never changes under the reader.
//!
//! Ok (or Enter) closes it and hands the shell the values ([`SpecCreate`]),
//! which passes them to
//! [`codemason_app_core::app::App::spec_create_from_menu`] - the same backend
//! `/spec create` reaches, but with the name and the requirement as values
//! rather than as command text, so a requirement carrying quotes or a leading
//! `--` is exactly the requirement it names. Ok stays disabled until the name
//! is a well-formed spec ID and the requirement is not blank, which is the
//! rule `/spec create` applies when it refuses an invocation.
//!
//! Cancel, Esc or a click outside closes it and runs nothing. While it is open
//! the shell sends no keys or menu commands to the App ([`is_open`]), so
//! typing goes to the fields.
//!
//! Whether it is open and what has been typed are GUI state (egui memory),
//! not App state: no other frontend draws this dialog.
//!
//! Dependencies: `egui`, `codemason-app-core` (the spec-ID rule and the two
//! index reads), and this crate's Material components and palette.

use codemason_app_core::app::App;
use codemason_app_core::app::spec_menu::{research_index, valid_spec_id};
use egui::Id;

use crate::dialogs::material_modal_response;
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::material::dropdown::dropdown;
use crate::material::text_field::{outlined_text_field, outlined_text_field_with_id};
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const SPEC_CREATE_TITLE: &str = "Create specification";

/// Label of the spec name field, also its accessible name.
pub const NAME_LABEL: &str = "Name";

/// Label of the requirement field, also its accessible name.
pub const REQUIREMENT_LABEL: &str = "Requirement";

/// Label of the research-link dropdown, also its accessible name.
pub const FROM_RESEARCH_LABEL: &str = "From research";

/// Label of the target-folder dropdown, also its accessible name.
pub const FOLDER_LABEL: &str = "Target folder";

/// The entry that leaves the `--from-research` link out, preselected.
pub const NO_RESEARCH: &str = "None";

/// The entry that leaves the `--folder` target out, preselected: the spec
/// lands in the project being worked in, exactly as when the flag is omitted.
pub const THIS_PROJECT: &str = "This project";

/// Supporting text under the name field.
const NAME_HINT: &str = "The spec's directory name: letters, digits, - and _";

/// Supporting text under the requirement field.
const REQUIREMENT_HINT: &str = "What the feature shall do, in plain words";

/// Supporting text under the research dropdown.
const FROM_RESEARCH_HINT: &str = "Optional: a research artifact to link the spec to";

/// Supporting text under the folder dropdown.
const FOLDER_HINT: &str = "Optional: the project whose specs/ root receives the spec";

/// The button that starts the generation. It is not just "Create": the
/// ribbon's Spec tab keeps its own Create button behind the dialog, and two
/// buttons with one accessible name are ambiguous to a screen reader as well
/// as to a test.
pub const OK_CREATE: &str = "Create spec";

/// The button that closes the dialog without creating anything.
pub const CANCEL_CREATE: &str = "Cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// What the Create dialog hands over: the `/spec create` options, as values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecCreate {
    /// The spec identifier (`<specname>`).
    pub name: String,
    /// The feature description.
    pub requirement: String,
    /// The `--from-research <name>` link, when one was given.
    pub from_research: Option<String>,
    /// The `--folder <path>` target, when one was given.
    pub folder: Option<String>,
}

/// What the dialog holds while it is open: the four fields, in the order
/// `/spec create` documents them, and the entries the two dropdowns offer.
#[derive(Debug, Clone, Default)]
struct State {
    /// The spec identifier.
    name: String,
    /// The feature description.
    requirement: String,
    /// The research artifact linked to the spec, `""` for none.
    from_research: String,
    /// The target folder's root, `""` for the project being worked in.
    folder: String,
    /// The entries **From research** offers, [`NO_RESEARCH`] first.
    research: Vec<Entry>,
    /// The entries **Target folder** offers, [`THIS_PROJECT`] first.
    folders: Vec<Entry>,
}

/// One entry of a dropdown: what it reads as, and the value it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// The text the dropdown shows for it.
    label: String,
    /// The value handed over when it is chosen; `""` leaves the option out.
    value: String,
}

impl Entry {
    /// An entry reading as `label` and standing for `value`.
    ///
    /// # Arguments
    ///
    /// * `label` - the text the dropdown shows.
    /// * `value` - the value chosen with it.
    fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// One entry per project, labelled by name and, where two projects share that
/// name, by worktree as well.
///
/// Storage derives a project's name from the last component of its path (its
/// `default_project_name`), so `/work/client/app` and `/work/server/app` are
/// both `app`. Two rows reading `app` would leave the reader unable to tell
/// which checkout receives the spec, so a shared name carries the path that
/// separates them - and only a shared one, so the usual row stays short.
///
/// # Arguments
///
/// * `projects` - each project's name and worktree, in the order to offer them.
///
/// # Returns
///
/// The entries, in that order.
fn disambiguated(projects: impl IntoIterator<Item = (String, String)>) -> Vec<Entry> {
    let projects: Vec<(String, String)> = projects.into_iter().collect();
    // A name is shared when another project carries it too. The list is the
    // projects one window knows, tens at most, so the square comparison is
    // cheaper here than the map it would take to avoid it.
    let shared: Vec<bool> = projects
        .iter()
        .map(|(name, _)| projects.iter().filter(|(other, _)| other == name).count() > 1)
        .collect();
    projects
        .into_iter()
        .zip(shared)
        .map(|((name, worktree), shared)| {
            if shared {
                Entry::new(format!("{name} ({worktree})"), worktree)
            } else {
                Entry::new(name, worktree)
            }
        })
        .collect()
}

/// A blank option field is no value; a filled one is its trimmed text.
///
/// # Arguments
///
/// * `text` - the field's contents.
///
/// # Returns
///
/// `Some(text)` when the field holds anything but whitespace.
#[must_use]
fn optional(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

impl State {
    /// The state a freshly opened dialog starts in: every field empty and both
    /// dropdowns built from what the window can see.
    ///
    /// # Arguments
    ///
    /// * `app` - the window's app, for the project's `research/` directory and
    ///   the projects the window knows.
    ///
    /// # Returns
    ///
    /// The state, with **From research** offering the project's research items
    /// and **Target folder** the projects, each after the entry that leaves the
    /// option out.
    fn opened(app: &App) -> Self {
        let mut research = vec![Entry::new(NO_RESEARCH, "")];
        research.extend(
            research_index(&app.cwd_path.join("research"))
                .into_iter()
                .map(|name| Entry::new(name.clone(), name)),
        );
        let mut folders = vec![Entry::new(THIS_PROJECT, "")];
        folders.extend(disambiguated(
            app.storage
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .map(|project| (project.name, project.worktree)),
        ));
        Self {
            research,
            folders,
            ..Self::default()
        }
    }

    /// The values to hand over, or `None` while the dialog is not ready.
    ///
    /// # Returns
    ///
    /// The pick once the name is a well-formed spec ID and the requirement is
    /// not blank.
    fn pick(&self) -> Option<SpecCreate> {
        let name = self.name.trim();
        let requirement = self.requirement.trim();
        if !valid_spec_id(name) || requirement.is_empty() {
            return None;
        }
        Some(SpecCreate {
            name: name.to_string(),
            requirement: requirement.to_string(),
            from_research: optional(&self.from_research),
            folder: optional(&self.folder),
        })
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_spec_create_dialog")
}

/// The egui memory slot set by [`open`] until [`show`] focuses the first field.
fn focus_id() -> Id {
    Id::unique("codemason_spec_create_dialog_focus")
}

/// Open the Create dialog with every field empty, the name focused.
///
/// The two dropdowns' entries are read here, once, so the lists do not change
/// under the reader while the dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the window's app, which the entries are read from.
pub fn open(ctx: &egui::Context, app: &App) {
    ctx.data_mut(|d| d.insert_temp(state_id(), State::opened(app)));
    ctx.data_mut(|d| d.insert_temp(focus_id(), true));
}

/// Whether the Create dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// The options to create a spec from when Ok was chosen with a usable name
/// and requirement this frame (the dialog is then closed), else `None`.
#[must_use = "the pick must be run"]
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<SpecCreate> {
    let mut state = ctx.data(|d| d.get_temp::<State>(state_id()))?;
    let mut ok = false;
    let mut cancel = false;
    let focused = ctx
        .data_mut(|d| d.remove_temp::<bool>(focus_id()))
        .is_some();
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_spec_create_modal",
        SPEC_CREATE_TITLE,
        WIDTH,
        |ui| {
            // A name that is typed but not a spec ID is the error state, not a
            // hint: `/spec create` would refuse it.
            let bad_name = !state.name.trim().is_empty() && !valid_spec_id(&state.name);
            let name = outlined_text_field(
                ui,
                palette,
                NAME_LABEL,
                &mut state.name,
                Some(NAME_HINT),
                bad_name,
            );
            if focused {
                name.request_focus();
            }
            ui.add_space(space::LG);
            // The second option carries its own id: the two fields are drawn at
            // once and the label alone would collide with any other
            // "Requirement" field a later dialog draws.
            let requirement = outlined_text_field_with_id(
                ui,
                palette,
                Id::unique("codemason_spec_create_requirement"),
                REQUIREMENT_LABEL,
                &mut state.requirement,
                Some(REQUIREMENT_HINT),
                false,
            );
            ui.add_space(space::LG);
            // The two optional options are choices out of what the window can
            // see, so they are dropdowns: a typed research name or folder path
            // is one the command would take but nothing checked.
            draw_choice(
                ui,
                palette,
                FROM_RESEARCH_LABEL,
                &state.research,
                &mut state.from_research,
                FROM_RESEARCH_HINT,
            );
            ui.add_space(space::LG);
            draw_choice(
                ui,
                palette,
                FOLDER_LABEL,
                &state.folders,
                &mut state.folder,
                FOLDER_HINT,
            );
            ui.add_space(space::LG);
            let ready = state.pick().is_some();
            // Enter in any field submits, as the module docs say. Each is a
            // single-line editor, so Enter ends its edit instead of inserting a
            // newline; without this it would only drop the focus and create
            // nothing. `swarm::show` reads its one field the same way.
            let entered = [&name, &requirement].iter().any(|field| field.lost_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            dialog_actions(ui, |ui| {
                let create = ui
                    .add_enabled_ui(ready, |ui| {
                        button(ui, palette, ButtonKind::Filled, None, OK_CREATE)
                    })
                    .inner;
                ok = (create.clicked() || entered) && ready;
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL_CREATE).clicked();
            });
        },
    );
    // Esc or a click outside cancels too.
    if ok || cancel || modal.should_close() {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return if ok { state.pick() } else { None };
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}

/// Draw one dropdown over `entries`, keeping `value` the value of the entry it
/// shows selected.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `label` - the dropdown's label, also its accessible name.
/// * `entries` - the entries to offer, the one standing for `""` first.
/// * `value` - the chosen value; set when another entry is chosen.
/// * `hint` - the supporting text under the dropdown.
fn draw_choice(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    entries: &[Entry],
    value: &mut String,
    hint: &str,
) {
    let labels: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
    let mut selected = entries
        .iter()
        .position(|entry| entry.value == *value)
        .unwrap_or(0);
    if dropdown(
        ui,
        palette,
        label,
        &labels,
        &mut selected,
        Some(hint),
        false,
    )
    .changed()
    {
        *value = entries
            .get(selected)
            .map(|entry| entry.value.clone())
            .unwrap_or_default();
    }
}
