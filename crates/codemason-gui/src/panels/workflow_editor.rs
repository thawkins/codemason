//! The `Edit` side of the Workflow tab ([`super::workflow_tab`]): change a
//! workflow file without writing JSON.
//!
//! From top to bottom, below the tab's own header: what is to know about the
//! workflow, the buttons for the whole document, and then the palette that adds steps, the
//! list of steps, the graph ([`super::workflow_canvas`]) and the settings of what is
//! selected. In a wide pane these four are side by side; else they are stacked
//! and scroll. Without a document the pane is a start screen, and while a dry run is
//! open that takes the place of the editor ([`dry_run`]). Changes that an agent proposes
//! are above either of them ([`proposal`]).
//!
//! The pane draws `App::workflow_editor` and changes nothing while it draws:
//! what a person asks for is collected as `Command`s and done afterwards. A
//! frame reads no file. While a question is open nothing in the pane can be used.
//!
//! Only a person's press gives a command. No tool, event or timer may.
//!
//! Names and messages come from a file and are drawn literally: no Markdown, no
//! links, no images.
//!
//! Dependencies: `egui`, `codemason-app-core` for the document, and
//! [`crate::material`].

pub mod dry_run;
mod keyboard;
pub mod proposal;
mod scroll_box;
pub mod settings;

use codemason_agent::workflow::Scope;
use codemason_app_core::app::App;
use codemason_app_core::workflow_dry_run::{DryRunView, Shown};
use codemason_app_core::workflow_editor::{
    Document, Edit, EditError, Field, Issue, Named, Selection, Severity, StepKind, Unfinished,
};
use codemason_app_core::workflow_pane::{Exit, Link, card_kind};
use egui::{Id, Key, Rect, Response, ScrollArea, Sense, Vec2, ViewportId};

use dry_run::dry_run_ui;
pub(crate) use keyboard::{drop_waiting_input, has_waiting_input, take_pane_keys};
use keyboard::{list_id, name_id};
use proposal::proposal_ui;
use settings::{Change, settings_ui};

use super::item_card::empty_state;
use super::workflow::{APART_HEIGHT, StepList};
use super::workflow_canvas::{self, Canvas, CanvasEvent, canvas};
use super::workflow_tab::keyboard::{keep, pane_id, takes_keyboard};
use super::workflow_tab::{header as tab_header, no_active_workflow};
use crate::dialogs::is_multiple_click;
use crate::icons::{Icon, icon_label};
use crate::material::button::{ButtonKind, HEIGHT, button, focusable_small_button};
use crate::material::card::labelled_box;
use crate::material::feedback::error_banner;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::list::list_item;
use crate::material::step_card::{ROW_HEIGHT, StepCard, StepTone};
use crate::material::strip::{Weight, line, paragraph};
use crate::material::text_field::outlined_text_field_with_id;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::panel_windows::frame_nr;
use crate::workflow_slot::workflow_slot;

/// The name under which the graph keeps its view.
const CANVAS: &str = "editor";

/// The button that takes the last change back. The window's toolbar has an
/// `Undo` of its own, for the prompt.
pub const UNDO: &str = "Undo edit";

/// The button that makes an undone change again.
pub const REDO: &str = "Redo edit";

/// The button that has the steps arranged automatically.
pub const ARRANGE: &str = "Arrange";

/// The button that shows the whole graph.
pub const FIT: &str = "Fit";

/// The button that saves the workflow.
pub const SAVE: &str = "Save";

/// The button that asks whether to run the workflow.
pub const RUN: &str = "Run";

/// The button that starts a dry run, in which nothing is run.
pub const DRY_RUN: &str = "Dry run";

/// The label of the box with the buttons that add a step.
pub const ADD_BOX: &str = "Add";

/// The accessible name of the button that adds an agent step; its text leaves out what
/// [`ADD_BOX`] says, as that of the other buttons there.
pub const ADD_AGENT: &str = "Add agent";

/// The button that adds a command step.
pub const ADD_COMMAND: &str = "Add command";

/// The button that adds a check step.
pub const ADD_CHECK: &str = "Add check";

/// The button that adds a condition step.
pub const ADD_CONDITION: &str = "Add condition";

/// The button that adds a step that does the same for every item of a list.
pub const ADD_FOREACH: &str = "Add for each";

/// The button that adds a step with a form.
pub const ADD_ASK: &str = "Add ask";

/// The button that adds an approval step.
pub const ADD_APPROVAL: &str = "Add approval";

/// The button that adds a team step.
pub const ADD_TEAM: &str = "Add team";

/// The button that adds a desktop step.
pub const ADD_DESKTOP: &str = "Add desktop";

/// Accessible name of the list of steps.
pub const STEPS_LABEL: &str = "Steps to edit";

/// Heading of the settings of what is selected.
pub const SETTINGS_LABEL: &str = "Settings";

/// Shown while there are unsaved changes.
pub const UNSAVED: &str = "Unsaved changes";

/// Shown while the checks find nothing.
pub const NO_PROBLEMS: &str = "No problems";

/// Shown while the workflow has no steps.
pub const NO_STEPS: &str = "No steps yet. Add the first one above.";

/// Label of the field with the name of a new workflow.
pub const NAME_LABEL: &str = "Name of a new workflow";

/// The button that makes a new workflow.
pub const CREATE: &str = "Create";

/// Shown while files are read.
pub const READING: &str = "Reading...";

/// The least width inside the margins of the pane, in points, at which its
/// regions are side by side.
const WIDE: f32 = 760.0;

/// The width of the palette and the step list, and of the settings, beside the
/// graph.
const LIST_WIDTH: f32 = 200.0;
const SETTINGS_WIDTH: f32 = 280.0;

/// The least height of the regions that are side by side.
const MIN_HEIGHT: f32 = 320.0;

/// The most rows of the step list on screen at once, when it is stacked.
const LIST_ROWS: usize = 6;

/// The height of the graph for its width, when it is stacked, and its bounds.
const GRAPH_ASPECT: f32 = 0.75;
const GRAPH_HEIGHT: egui::Rangef = egui::Rangef {
    min: 200.0,
    max: 420.0,
};

/// The most of the pane's height that the [`notices`] take; more of them scroll.
const MAX_NOTICES: f32 = 0.5;

/// The most characters of an error on screen.
const ERROR_CHARS: usize = 600;

/// What a person asked for in one frame, done after the pane is drawn.
#[derive(Debug, Clone, PartialEq)]
enum Command {
    Undo,
    Redo,
    Arrange,
    Fit,
    Save,
    Run,
    Add(StepKind),
    /// Delete the selected step or link.
    Delete,
    /// Move the selected card by this much. A key that is held repeats it.
    Nudge {
        by: [f64; 2],
        is_repeat: bool,
    },
    Select(Selection),
    /// Select a step and put its card there.
    Move(String, [f64; 2]),
    Connect(Link),
    /// Open the workflow of this name.
    Open(String),
    /// Make a workflow of this name.
    New(String),
    /// Something was typed in a field: the change it makes, or what cannot be
    /// stored and why.
    Type(Field, Result<Change, Unfinished>),
    /// A setting was changed with one press.
    Set(Change),
    /// A name was typed, which is not used yet.
    TypeName(Named, String),
    /// The typed name is complete. After Enter the field of `stay` keeps the
    /// keyboard.
    UseName {
        stay: Option<Named>,
    },
    /// Have a check or the work on an item done by an agent, or else by a command.
    SwitchWorker {
        id: String,
        by_agent: bool,
    },
    /// Remove a link that is not selected.
    Unlink(Link),
    /// Delete an input or a role.
    Remove(Edit),
    AddInput,
    AddRole,
    /// Give the workflow the name of its file.
    UseFileName,
    StartDryRun,
    CloseDryRun,
    /// Say how the selected step of the dry run ends. After a key the first result
    /// of the next one gets the keyboard.
    Choose {
        exit: Exit,
        by_key: bool,
    },
    /// Take the last result back.
    Back,
    /// Take all results back.
    Restart,
    /// Select a row of the path.
    ShowInPath(Shown),
    /// Select what the card of this step stands for.
    ShowStep(String),
    /// The value of an input of the dry run was typed.
    TypeInput(String, String),
    /// Make the changes of the proposal with this number.
    Accept(u64),
    /// Let go of the changes of the proposal with this number.
    Refuse(u64),
    /// Have the graph show the result of the changes, or the present workflow.
    ShowProposal(bool),
}

/// What the graph and the results of a dry run do once, in the next frame.
#[derive(Debug, Clone, Copy, Default)]
struct View {
    /// Show all of it.
    fit: bool,
    /// Bring the selected card into view.
    reveal: bool,
    /// The window and its frame in which the first result gets the keyboard, and in
    /// no later one: the person can have gone elsewhere by then.
    focus_result: Option<(ViewportId, u64)>,
}

impl View {
    /// The egui memory slot of the request.
    fn slot(ctx: &egui::Context) -> Id {
        workflow_slot(ctx, Id::unique("codemason_workflow_editor_view"))
    }
}

/// What the pane shows, for [`takes_click`].
#[derive(Debug, Clone, Copy)]
struct Side {
    /// Whether that is a dry run, or else the editor.
    is_dry_run: bool,
    /// The proposal above it, which moves it down.
    proposal: Option<u64>,
    /// Whether a click that began on this side has come since it is shown.
    has_own_click: bool,
}

impl Side {
    /// The egui memory slot of the side that was drawn last.
    fn slot(ctx: &egui::Context) -> Id {
        workflow_slot(ctx, Id::unique("codemason_workflow_editor_side"))
    }
}

/// Note which side is drawn now, and say whether a click of this frame is for it.
///
/// The second click of a double click is not, when the first one made the switch:
/// it was meant for the button that was there. It would save the file where
/// [`dry_run::CLOSE_DRY_RUN`] or [`proposal::ACCEPT`] was. Other double clicks are as
/// everywhere.
fn takes_click(ctx: &egui::Context, is_dry_run: bool, proposal: Option<u64>) -> bool {
    let slot = Side::slot(ctx);
    let is_repeated = is_multiple_click(ctx);
    let is_own = ctx.input(|i| i.pointer.primary_clicked()) && !is_repeated;
    let last: Option<Side> = ctx.data(|d| d.get_temp(slot));
    let is_same = |it: &Side| it.is_dry_run == is_dry_run && it.proposal == proposal;
    let had_own = last.is_none_or(|it| is_same(&it) && it.has_own_click);
    let side = Side {
        is_dry_run,
        proposal,
        has_own_click: had_own || is_own,
    };
    ctx.data_mut(|d| d.insert_temp(slot, side));
    side.has_own_click || !is_repeated
}

/// Draw the `Edit` side of the Workflow tab, filling `ui`, and do what was asked for in it.
///
/// # Arguments
///
/// * `ui` - the pane's ui.
/// * `app` - the App whose `workflow_editor` is shown.
/// * `palette` - the colours.
pub fn workflow_editor_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    settings::use_document(ui.ctx(), app.workflow_editor.document_number());
    // Before anything is drawn: a save, undo or redo can have renamed something.
    if let Some(document) = &mut app.workflow_editor.document {
        for (from, to) in document.take_renames() {
            settings::renamed(ui.ctx(), &from, &to);
        }
    }
    proposal::follow_text(ui.ctx(), app);
    let home = keyboard::home(ui.ctx(), app);
    if home.control == pane_id() {
        // Nothing else can have the keyboard, and it must not go to the prompt.
        let pane = ui.interact(ui.max_rect(), pane_id(), Sense::click());
        takes_keyboard(ui, &pane);
    }
    let middle = ui.max_rect().center().y;
    let document = app.workflow_editor.document.as_ref();
    let name = document.map_or("", |document| &document.file().name);
    let header = tab_header(ui, app, palette, name);
    notices(ui, app, palette);
    let mut commands = Vec::new();
    let document = app.workflow_editor.document.as_ref();
    let dry_run = document.and_then(|it| Some((it, it.dry_run()?)));
    let proposal = document.and_then(Document::proposal);
    let number = proposal.map(|view| view.number);
    let takes_click = takes_click(ui.ctx(), dry_run.is_some(), number);
    let mut proposed = Vec::new();
    if let Some(view) = proposal {
        proposal_ui(ui, app, view, palette, &mut proposed);
    }
    // With an id that does not depend on what is above: whoever has the keyboard in it
    // keeps it when a proposal comes or goes.
    let below = egui::UiBuilder::new().scope_id(ui.scope_id().with("below the proposal"));
    ui.scope_builder(below, |ui| {
        if let Some((document, view)) = dry_run {
            dry_run_ui(ui, app, document, view, palette, &mut commands);
            return;
        }
        let top = ui.cursor().top() + space::SM;
        ScrollArea::vertical()
            .id_salt("workflow_editor_pane")
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(space::SM as i8))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
                        pane_body(ui, app, palette, (top, middle), &mut commands);
                    });
            });
    });
    // After what was typed in the same frame.
    commands.append(&mut proposed);
    keep(ui, app, home);
    if !takes_click {
        commands.clear();
    }

    if let Some(pressed) = header.pressed {
        pressed.perform(ui.ctx(), app);
    }
    let mut done = keyboard::pressed_commands(ui.ctx());
    done.append(&mut commands);
    if done.is_empty() || app.workflow_editor_blocked() {
        return;
    }
    let mut view = View::default();
    // A typed name is complete when the person does something else.
    let goes_on = done
        .iter()
        .any(|it| !matches!(it, Command::TypeName(..) | Command::Undo | Command::Redo))
        // Accepting uses it by itself. Used after that, it would take away the reason
        // why nothing was accepted.
        && !done.iter().any(|it| matches!(it, Command::Accept(_)));
    // Each command names things as they were drawn. So a typed name is used only
    // after all of them: the press that ends the typing still finds its step.
    // Why one of them was refused stays, whatever comes after it.
    app.workflow_editor.refused = None;
    let mut refused: Vec<String> = Vec::new();
    let mut note = |app: &App| {
        let why = app.workflow_editor.refused.iter();
        let new: Vec<_> = why.filter(|why| !refused.contains(why)).cloned().collect();
        refused.extend(new);
    };
    for command in done {
        perform(ui.ctx(), app, command, &mut view);
        note(app);
    }
    if goes_on {
        use_name(app);
        note(app);
    }
    if !refused.is_empty() {
        app.workflow_editor.refused = Some(refused.join("\n"));
    }
    let slot = View::slot(ui.ctx());
    ui.data_mut(|d| d.insert_temp(slot, view));
    // Parts of the window that show what has changed are already drawn.
    ui.ctx().request_repaint();
}

/// Forget what the noted workflow has left in egui's memory, as it is closed.
pub(super) fn forget(ctx: &egui::Context) {
    keyboard::forget(ctx);
    settings::forget(ctx);
    workflow_canvas::forget(ctx, CANVAS);
    workflow_canvas::forget(ctx, dry_run::CANVAS);
    workflow_canvas::forget(ctx, proposal::CANVAS);
    proposal::forget(ctx);
    let (view, side) = (View::slot(ctx), Side::slot(ctx));
    ctx.data_mut(|d| {
        d.remove::<View>(view);
        d.remove::<Side>(side);
    });
}

/// Give what a name was typed for that name.
fn use_name(app: &mut App) {
    let document = app.workflow_editor.document.as_ref();
    if document.and_then(Document::typed_name).is_some() {
        app.change_workflow(|document| document.finish_name().map(|_| ()));
    }
}

/// Store a changed setting. `field` is the one it was typed in, if any.
fn set(document: &mut Document, change: Change, field: Option<&Field>) -> Result<(), EditError> {
    let gone = change.field_that_goes();
    if let Some(edit) = change.edit(document.workflow()) {
        document.edit(&edit, field)?;
    }
    for field in field.into_iter().chain(&gone) {
        document.set_unfinished(field, None);
    }
    Ok(())
}

/// Do what was asked for.
fn perform(ctx: &egui::Context, app: &mut App, command: Command, view: &mut View) {
    match command {
        Command::Undo | Command::Redo => {
            app.change_workflow(|document| {
                if command == Command::Undo {
                    document.undo();
                } else {
                    document.redo();
                }
                Ok(())
            });
            view.reveal = true;
        }
        Command::Arrange => {
            view.fit |= app.change_workflow(|document| document.edit(&Edit::Arrange, None));
        }
        Command::Fit => view.fit = true,
        Command::Save => app.save_workflow(),
        Command::Run => app.run_edited_workflow(),
        Command::Add(kind) => {
            app.change_workflow(|document| document.add_step(kind));
        }
        Command::Delete => {
            app.change_workflow(|document| {
                let delete = match document.selection() {
                    Selection::Workflow => return Ok(()),
                    Selection::Step(id) => Edit::DeleteStep { id: id.clone() },
                    Selection::Link(link) => Edit::DeleteLink(link.clone()),
                };
                document.edit(&delete, None)
            });
        }
        Command::Nudge { by, is_repeat } => {
            view.reveal |= app.change_workflow(|document| {
                let Selection::Step(id) = document.selection().clone() else {
                    return Ok(());
                };
                document.nudge_step(&id, by, is_repeat)
            });
        }
        Command::Select(selection) => {
            app.change_workflow(|document| {
                document.select(selection);
                Ok(())
            });
        }
        Command::Move(id, to) => {
            app.change_workflow(|document| {
                document.move_step(&id, to)?;
                document.select(Selection::Step(id));
                Ok(())
            });
        }
        Command::Connect(link) => {
            app.change_workflow(|document| document.edit(&Edit::AddLink(link), None));
        }
        Command::Open(name) => app.edit_workflow(name),
        Command::New(name) => app.new_workflow(name),
        Command::Type(field, typed) => {
            app.change_workflow(|document| match typed {
                Ok(change) => set(document, change, Some(&field)),
                Err(unfinished) => {
                    document.set_unfinished(&field, Some(unfinished));
                    Ok(())
                }
            });
        }
        Command::Set(change) => {
            app.change_workflow(|document| set(document, change, None));
        }
        Command::TypeName(named, text) => {
            app.change_workflow(|document| {
                // Its field was left in this same frame.
                let is_other = document.typed_name().is_some_and(|(it, _)| *it != named);
                let used = if is_other {
                    document.finish_name().map(|_| ())
                } else {
                    Ok(())
                };
                document.type_name(named, text);
                used
            });
        }
        // The name itself is used after every other command.
        Command::UseName { stay } => {
            if let Some(named) = stay {
                let field = settings::name_field_id(ctx, &named);
                ctx.memory_mut(|m| m.request_focus(field));
            }
        }
        Command::SwitchWorker { id, by_agent } => {
            app.change_workflow(|document| {
                if let Some(edit) = settings::switch_worker(document.workflow(), &id, by_agent) {
                    document.edit(&edit, None)?;
                }
                for label in [settings::PROMPT, settings::COMMAND] {
                    document.set_unfinished(&settings::step_field(&id, label), None);
                }
                Ok(())
            });
        }
        Command::Unlink(link) => {
            app.change_workflow(|document| document.edit(&Edit::DeleteLink(link), None));
        }
        Command::Remove(edit) => {
            app.change_workflow(|document| {
                // Also drops its unfinished name.
                document.edit(&edit, None)
            });
        }
        // Its name field gets the focus when it is drawn.
        Command::AddInput | Command::AddRole => {
            let is_role = command == Command::AddRole;
            app.change_workflow(|document| {
                let (named, edit) = settings::new_entry(document, is_role);
                document.edit(&edit, None)?;
                settings::go_to_name(ctx, &named);
                Ok(())
            });
        }
        Command::UseFileName => {
            app.change_workflow(|document| {
                let name = document.file().name.clone();
                document.edit(&Edit::SetName(name), None)
            });
        }
        Command::StartDryRun => {
            // Each one begins with the whole graph in view.
            workflow_canvas::forget(ctx, dry_run::CANVAS);
            app.start_workflow_dry_run();
        }
        Command::CloseDryRun => app.close_workflow_dry_run(),
        Command::Choose { exit, by_key } => app.change_workflow_dry_run(|dry_run| {
            if dry_run.choose(exit) && by_key {
                view.focus_result = Some((ctx.viewport_id(), frame_nr(ctx) + 1));
            }
        }),
        Command::Back => app.change_workflow_dry_run(|view| {
            view.back();
        }),
        Command::Restart => app.change_workflow_dry_run(DryRunView::restart),
        Command::ShowInPath(shown) => app.change_workflow_dry_run(|view| view.select(shown)),
        Command::ShowStep(id) => app.change_workflow_dry_run(|view| view.select_step(&id)),
        Command::TypeInput(name, value) => app.set_dry_run_input(&name, value),
        Command::Accept(number) => {
            app.accept_workflow_proposal(number);
        }
        Command::Refuse(number) => {
            app.refuse_workflow_proposal(number);
        }
        Command::ShowProposal(on) => app.show_workflow_proposal_on_canvas(on),
    }
}

/// What a person must see, wherever the pane is scrolled to: that an answer is
/// needed, and what went wrong.
fn notices(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    let editor = &app.workflow_editor;
    // A question shows the error itself.
    let error = editor.error.as_ref();
    let error = error.filter(|_| app.workflow_question().is_none());
    if error.is_none() && editor.refused.is_none() {
        return;
    }
    ScrollArea::vertical()
        .id_salt("workflow_editor_notices")
        .auto_shrink([false, true])
        .max_height(ui.available_height() * MAX_NOTICES)
        .show(ui, |ui| {
            let margin = egui::Margin {
                bottom: 0,
                ..egui::Margin::same(space::SM as i8)
            };
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
                for error in error.into_iter().chain(&editor.refused) {
                    banner(ui, palette, error);
                }
            });
        });
}

/// The pane from top to bottom, below the [`notices`]. `place` is where it begins
/// and where the middle of the tab is, for [`no_active_workflow`].
fn pane_body(
    ui: &mut egui::Ui,
    app: &App,
    palette: &Palette,
    place: (f32, f32),
    commands: &mut Vec<Command>,
) {
    let editor = &app.workflow_editor;
    ui.add_enabled_ui(!app.workflow_editor_blocked(), |ui| {
        if let Some(document) = &editor.document {
            let name = name_id(ui.ctx());
            ui.data_mut(|d| d.remove::<String>(name));
            // What is scrolled or focused belongs to one file.
            ui.push_id(&document.file().path, |ui| {
                header(ui, app, document, palette, commands);
                regions(ui, document, palette, commands);
            });
        } else if app.workflow_editor_reading() {
            paragraph(
                ui,
                READING,
                text_size::BODY,
                rgb(palette.m3.on_surface_variant),
            );
        } else {
            let (top, middle) = place;
            no_active_workflow(ui, palette, top, middle);
            start_screen(ui, app, palette, commands);
        }
    });
}

/// `text` in the pane's banner, whole on hover when it is cut.
fn banner(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let mut shown: String = text.chars().take(ERROR_CHARS).collect();
    let is_cut = shown.len() < text.len();
    if is_cut {
        shown.push_str("...");
    }
    let response = error_banner(ui, palette, &shown, |_| ()).response;
    if is_cut {
        response.on_hover_text(text);
    }
}

/// `text` on one line after `icon`.
fn icon_line(ui: &mut egui::Ui, palette: &Palette, icon: Icon, text: &str, weight: Weight) {
    let colour = rgb(palette.m3.on_surface);
    ui.horizontal(|ui| {
        ui.label(icon_label(ui.ctx(), icon, text_size::LARGE, colour));
        line(ui, palette, text, text_size::BODY, colour, weight);
    });
}

/// A button of the pane.
fn pane_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    kind: ButtonKind,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> Response {
    // Not in a ui of its own, which would not wrap to the next row.
    let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
        button(ui, palette, kind, icon, label)
    });
    takes_keyboard(ui, &response);
    response
}

// ------------------------------------------------------------ the start screen

/// Whether the field for the name of a new workflow has text, for the workflow that is
/// noted. What an input method is composing is part of it.
///
/// The keyboard alone does not count: going to the tab gives it to the field, and
/// whoever only looks at the tab types nothing.
///
/// # Arguments
///
/// * `ctx` - the frame's context, once the pane is drawn.
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub), so keep pub(crate) and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn is_name_typed(ctx: &egui::Context) -> bool {
    let id = name_id(ctx);
    ctx.data(|d| d.get_temp::<String>(id))
        .is_some_and(|it| !it.is_empty())
}

/// A new workflow, or one of those that were found.
fn start_screen(ui: &mut egui::Ui, app: &App, palette: &Palette, commands: &mut Vec<Command>) {
    let supporting = rgb(palette.m3.on_surface_variant);
    let id = name_id(ui.ctx());
    let mut name: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    // The label sits on the field's top edge.
    ui.add_space(space::XS);
    let field = outlined_text_field_with_id(ui, palette, id, NAME_LABEL, &mut name, None, false);
    takes_keyboard(ui, &field);
    let trimmed = name.trim();
    let create = pane_button(
        ui,
        palette,
        ButtonKind::Filled,
        None,
        CREATE,
        !trimmed.is_empty(),
    );
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if (create.clicked() || entered) && !trimmed.is_empty() {
        commands.push(Command::New(trimmed.to_string()));
    }
    ui.data_mut(|d| d.insert_temp(id, name));

    let editor = &app.workflow_editor;
    if editor.found.is_empty() {
        empty_state(
            ui,
            palette,
            "No workflows here yet",
            "A workflow runs agents, commands, checks and approvals in the order that you give them.",
        );
    } else {
        paragraph(ui, "Open a workflow", text_size::BODY, supporting);
        for workflow in &editor.found {
            let about = Some(workflow.description.as_str()).filter(|text| !text.is_empty());
            let whose = match workflow.scope {
                Scope::Project => "this project",
                Scope::User => "all projects",
            };
            let row = ui
                .push_id(&workflow.name, |ui| {
                    list_item(ui, palette, &workflow.name, about, Some(whose), false)
                })
                .inner;
            takes_keyboard(ui, &row);
            if row.clicked() {
                commands.push(Command::Open(workflow.name.clone()));
            }
        }
    }
    for unreadable in &editor.unreadable {
        banner(ui, palette, unreadable);
    }
}

// ------------------------------------------------------------- the open document

/// How many problems there are, in words. `None` without any.
fn count<'a>(issues: impl Iterator<Item = &'a Issue>) -> Option<(Severity, String)> {
    let (mut errors, mut warnings) = (0, 0);
    for issue in issues {
        match issue.severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
        }
    }
    let some = |count: usize, what: &str| match count {
        0 => None,
        1 => Some(format!("1 {what}")),
        _ => Some(format!("{count} {what}s")),
    };
    let severity = if errors > 0 {
        Severity::Error
    } else {
        Severity::Warning
    };
    let parts: Vec<String> = [some(errors, "error"), some(warnings, "warning")]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| (severity, parts.join(", ")))
}

/// The icon of a problem.
const fn severity_icon(severity: Severity) -> Icon {
    match severity {
        Severity::Error => Icon::Cross,
        Severity::Warning => Icon::Warning,
    }
}

/// How the workflow stands, and the buttons for all of it.
fn header(
    ui: &mut egui::Ui,
    app: &App,
    document: &Document,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    let facts = |ui: &mut egui::Ui| {
        let (icon, text) = count(document.issues().iter()).map_or_else(
            || (Icon::Check, NO_PROBLEMS.to_string()),
            |(severity, text)| (severity_icon(severity), text),
        );
        icon_line(ui, palette, icon, &text, Weight::Regular);
        if app.workflow_editor.has_unsaved_changes() {
            icon_line(ui, palette, Icon::Edit, UNSAVED, Weight::Regular);
        }
    };
    if ui.available_width() < WIDE {
        facts(ui);
    } else {
        ui.horizontal(facts);
    }

    let can_save = document.can_save();
    let can_dry_run = app.edited_workflow_can_dry_run();
    let can_run = app.edited_workflow_can_run();
    ui.horizontal_wrapped(|ui| {
        ui.set_row_height(HEIGHT);
        for (icon, label, enabled, command) in [
            (Icon::Undo, UNDO, document.can_undo(), Command::Undo),
            (Icon::Redo, REDO, document.can_redo(), Command::Redo),
        ] {
            let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
                icon_button(ui, palette, IconButtonKind::Standard, icon, label, None)
            });
            takes_keyboard(ui, &response);
            if response.clicked() {
                commands.push(command);
            }
        }
        let text = ButtonKind::Text;
        for (kind, label, enabled, command) in [
            (text, ARRANGE, true, Command::Arrange),
            (text, FIT, true, Command::Fit),
            (ButtonKind::Tonal, SAVE, can_save.is_ok(), Command::Save),
            (text, DRY_RUN, can_dry_run.is_ok(), Command::StartDryRun),
            (ButtonKind::Filled, RUN, can_run.is_ok(), Command::Run),
        ] {
            if pane_button(ui, palette, kind, None, label, enabled).clicked() {
                commands.push(command);
            }
        }
    });
    // A tooltip would need a mouse.
    let reason = match (&can_save, &can_run) {
        (Err(why), _) => Some(format!("{SAVE} and {RUN} are not available: {why}")),
        (Ok(()), Err(why)) => Some(format!("{RUN} is not available: {why}")),
        (Ok(()), Ok(())) => None,
    };
    let dry_run_reason = can_dry_run.err();
    let dry_run_reason = dry_run_reason.map(|why| format!("{DRY_RUN} is not available: {why}"));
    for reason in reason.into_iter().chain(dry_run_reason) {
        let supporting = rgb(palette.m3.on_surface_variant);
        paragraph(ui, &reason, text_size::SMALL, supporting);
    }
}

/// The palette, the step list, the graph and the settings.
///
/// Tab goes from the list to the settings before the graph, which is therefore
/// drawn last: a card that gets the focus is selected, and what was chosen in the
/// list would no longer be when Tab reached its settings.
fn regions(ui: &mut egui::Ui, document: &Document, palette: &Palette, commands: &mut Vec<Command>) {
    let states = states(document);
    let steps = document.workflow().steps.len();
    if ui.available_width() < WIDE {
        add_buttons(ui, palette, commands);
        let rows = (steps + 1).min(LIST_ROWS);
        step_list(
            ui,
            document,
            &states,
            palette,
            ROW_HEIGHT.mul_add(rows as f32, APART_HEIGHT),
            commands,
        );
        let width = ui.available_width();
        let size = Vec2::new(width, GRAPH_HEIGHT.clamp(width * GRAPH_ASPECT));
        let (_, place) = ui.allocate_space(size);
        settings_ui(ui, document, palette, commands);
        graph(ui, document, &states, palette, place, commands);
        return;
    }
    let bottom = ui.clip_rect().bottom() - space::SM;
    let height = (bottom - ui.cursor().top()).max(MIN_HEIGHT);
    let column = egui::Layout::top_down(egui::Align::Min);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(LIST_WIDTH, height), column, |ui| {
            ui.set_width(LIST_WIDTH);
            let top = ui.cursor().top();
            add_buttons(ui, palette, commands);
            let left = height - (ui.cursor().top() - top);
            step_list(
                ui,
                document,
                &states,
                palette,
                left.max(ROW_HEIGHT),
                commands,
            );
        });
        let width = ui.available_width() - SETTINGS_WIDTH - space::SM;
        let (_, place) = ui.allocate_space(Vec2::new(width, height));
        ui.allocate_ui_with_layout(Vec2::new(SETTINGS_WIDTH, height), column, |ui| {
            ui.set_width(SETTINGS_WIDTH);
            ScrollArea::vertical()
                // Each selection begins at its top.
                .id_salt(settings::scroll_id(ui.ctx(), document.selection()))
                .auto_shrink(false)
                .max_height(height)
                .show(ui, |ui| {
                    // For the bar, and the focus ring at the edge.
                    ui.set_max_width(ui.available_width() - space::SM);
                    settings_ui(ui, document, palette, commands);
                });
        });
        graph(ui, document, &states, palette, place, commands);
    });
}

/// The buttons that add a step, in a box that says so.
fn add_buttons(ui: &mut egui::Ui, palette: &Palette, commands: &mut Vec<Command>) {
    labelled_box(ui, palette, ADD_BOX, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (text, name, kind) in [
                ("Agent", ADD_AGENT, StepKind::Agent),
                ("Command", ADD_COMMAND, StepKind::Command),
                ("Check", ADD_CHECK, StepKind::Check),
                ("Condition", ADD_CONDITION, StepKind::Condition),
                ("For each", ADD_FOREACH, StepKind::Foreach),
                ("Team", ADD_TEAM, StepKind::Team),
                ("Desktop", ADD_DESKTOP, StepKind::Desktop),
                ("Ask", ADD_ASK, StepKind::Ask),
                ("Approval", ADD_APPROVAL, StepKind::Approval),
            ] {
                let response = focusable_small_button(ui, palette, text, None);
                // A screen reader gives the button without its box.
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_label(name));
                takes_keyboard(ui, &response);
                if response.clicked() {
                    commands.push(Command::Add(kind));
                }
            }
        });
    });
}

/// How something stands: its worst problem, and all of them counted.
type State = (Option<Severity>, String);

/// The state of the workflow itself, and then of each step in their order.
fn states(document: &Document) -> Vec<State> {
    let of = |owner: Option<&str>| {
        let own = document.issues().iter();
        match count(own.filter(|issue| issue.step.as_deref() == owner)) {
            Some((severity, text)) => (Some(severity), text),
            None => (None, "ready".to_string()),
        }
    };
    let steps = document.workflow().steps.keys();
    std::iter::once(None)
        .chain(steps.map(|id| Some(id.as_str())))
        .map(of)
        .collect()
}

/// `title` as the graph and the list show it.
fn card_of<'a>(title: &'a str, kind: &'a str, state: &'a State, selected: bool) -> StepCard<'a> {
    let (icon, tone) = match state.0 {
        Some(Severity::Error) => (severity_icon(Severity::Error), StepTone::Bad),
        Some(Severity::Warning) => (severity_icon(Severity::Warning), StepTone::Idle),
        None => (Icon::Check, StepTone::Idle),
    };
    StepCard {
        title,
        kind,
        state: &state.1,
        icon,
        tone,
        selected,
    }
}

/// The workflow itself and every step as a row.
fn step_list(
    ui: &mut egui::Ui,
    document: &Document,
    states: &[State],
    palette: &Palette,
    height: f32,
    commands: &mut Vec<Command>,
) {
    let steps = &document.workflow().steps;
    if steps.is_empty() {
        let supporting = rgb(palette.m3.on_surface_variant);
        paragraph(ui, NO_STEPS, text_size::BODY, supporting);
    }
    let at = match document.selection() {
        Selection::Workflow => Some(0),
        Selection::Step(id) => steps.keys().position(|step| step == id).map(|at| at + 1),
        Selection::Link(_) => None,
    };
    let itself = format!("Workflow {}", document.file().name);
    let kinds: Vec<_> = steps.values().map(card_kind).collect();
    let titles = std::iter::once((itself.as_str(), "")).chain(
        steps
            .keys()
            .map(String::as_str)
            .zip(kinds.iter().map(AsRef::as_ref)),
    );
    let shown = document.file().path.display().to_string();
    let list = StepList {
        id: list_id(ui.ctx()),
        label: STEPS_LABEL,
        shown: &shown,
        rows: titles
            .zip(states)
            .enumerate()
            .map(|(row, ((title, kind), state))| card_of(title, kind, state, at == Some(row)))
            .collect(),
        at,
        first_is_apart: true,
        only_in_view: false,
        height,
    };
    let (response, to) = list.show(ui, palette);
    takes_keyboard(ui, &response);
    if let Some(to) = to {
        let step = to.checked_sub(1).and_then(|step| steps.keys().nth(step));
        let selection = step.map_or(Selection::Workflow, |id| Selection::Step(id.clone()));
        commands.push(Command::Select(selection));
    }
}

/// The graph in `place`, which can be changed with the mouse, or the result of the
/// changes that an agent proposes, if the person wants to see that.
fn graph(
    ui: &mut egui::Ui,
    document: &Document,
    states: &[State],
    palette: &Palette,
    place: Rect,
    commands: &mut Vec<Command>,
) {
    if let Some(view) = document.proposal().filter(|view| view.shows_result()) {
        proposal::graph(ui, document, view, palette, place);
        return;
    }
    let slot = View::slot(ui.ctx());
    let view: View = ui.data_mut(|d| d.remove_temp(slot)).unwrap_or_default();
    let steps = &document.workflow().steps;
    let (selected, selected_link) = match document.selection() {
        Selection::Workflow => (None, None),
        Selection::Step(id) => (Some(id.as_str()), None),
        Selection::Link(link) => (None, Some(link)),
    };
    let exits = selected
        .and_then(|id| steps.get(id))
        .map_or(&[][..], |step| step.exits());
    let shown = document.file().path.display().to_string();
    let kinds: Vec<_> = steps.values().map(card_kind).collect();
    let cards = steps.keys().zip(&kinds).zip(states.iter().skip(1));
    let canvas_shown = Canvas {
        slot: CANVAS,
        shown: &shown,
        graph: document.graph(),
        cards: cards
            .map(|((id, kind), state)| {
                let id = id.as_str();
                (id, card_of(id, kind, state, selected == Some(id)))
            })
            .collect(),
        selected,
        selected_link,
        fit: view.fit,
        reveal: view.reveal,
        keeps_arrows: true,
        exits: Some(exits),
    };
    let mut own = ui.new_child(egui::UiBuilder::new().max_rect(place));
    own.set_min_size(place.size());
    let event = canvas(&mut own, palette, &canvas_shown);
    commands.extend(event.map(|event| match event {
        CanvasEvent::Select(id) => Command::Select(Selection::Step(id)),
        CanvasEvent::SelectLink(link) => Command::Select(Selection::Link(link)),
        CanvasEvent::SelectNothing => Command::Select(Selection::Workflow),
        CanvasEvent::Move { id, to } => Command::Move(id, to),
        CanvasEvent::Connect { from, on, to } => Command::Connect(Link { from, on, to }),
    }));
}
