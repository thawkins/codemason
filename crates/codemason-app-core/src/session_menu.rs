//! Context menus of the sidebar (spec SESSIONMENU): one for a session row,
//! one for a project heading, and one for the multi-selection.
//!
//! Opened with `m` or `Shift+F10` while the sidebar has focus, or with a
//! right-click: on a session row it acts on that session, on a selected
//! session (with more than one selected) on the whole selection, and on a
//! project heading on that project. It lists the actions that apply, each
//! with a one-letter accelerator, in groups separated by a rule; an action
//! that cannot run now is greyed out and does nothing. `Open in` and `Move
//! to section` open a submenu (`Right`, `Enter` or a click); `Left`/`Esc`
//! close one level. While it is open it consumes every key; a click outside
//! it closes it.
//!
//! Frontend-neutral: painting and placement live in the terminal frontend's
//! `session_menu_render` module.
//!
//! The menu only dispatches: each action calls the same `App` method as the
//! sidebar's single-key shortcut or `/session` subcommand, so the paths
//! cannot drift apart.

use crate::geometry::Area;
use crate::input_event::{Key, KeyInput};

use std::path::PathBuf;

use crate::app::App;
use crate::open_in::{LaunchEnv, OpenTarget};

use crate::autofix_panel::AutofixMode;

/// What an open menu acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuTarget {
    /// One session, by id.
    Session(String),
    /// A project heading, by project id.
    Project(String),
    /// The sessions in the sidebar's multi-selection.
    Selection,
    /// An agent row other than a session: a sub-agent, leader, teammate
    /// or shell task.
    Agent(crate::agent_rows::AgentTarget),
}

/// What a menu item does to its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Open the bound pull/merge request in the browser (`Open PR` /
    /// `Open MR`, shown only when the session is bound).
    OpenRequest,
    /// Turn Auto-fix on or off for the bound request (`Auto-fix: on/off`,
    /// shown only when the session is bound).
    ToggleAutofix,
    /// Turn Auto-merge on or off for the bound request (`Auto-merge: on/off`,
    /// shown only when the session is bound): merge it once Auto-fix finds it
    /// ready.
    ToggleAutomerge,
    /// Open the `PR/MRs` submenu: every pull/merge request the session has
    /// had (shown when it has had one).
    Requests,
    /// Open a web URL in the default browser (`PR/MRs` submenu).
    OpenUrl(String),
    /// Open the `Open in` submenu.
    OpenIn,
    /// Open a system terminal at the session's directory (`Terminal`).
    Terminal,
    /// Pin or unpin the session (same as `p`).
    TogglePin,
    /// Mark the session unread, or read again (same as `u`).
    ToggleUnread,
    /// Open the `Rename session` dialog (same as `F2`).
    Rename,
    /// Copy the transcript into a new session (same as `f`).
    Fork,
    /// Open the `Move to section` submenu.
    MoveTo,
    /// Remove the session's whole transcript after a confirmation, leaving
    /// the session itself in place and unused.
    Reset,
    /// Archive the session (same as `a`).
    Archive,
    /// Delete the session after a confirmation (same as `D`).
    Delete,
    /// Open the session's directory in a program (`Open in` submenu).
    Launch(OpenTarget),
    /// Move the session to a section id, or back to its project with `None`
    /// (`Move to section` submenu).
    MoveToSection(Option<String>),
    /// Focus the session and prefill `/session section new` (`Move to
    /// section` submenu).
    NewSection,
    /// Start a session in the project (same as `n` on its heading).
    NewSession,
    /// Prefill the command that starts a session on its own branch (same
    /// as `b` on a project heading).
    NewSessionOnBranch,
    /// Prefill `/project rename` for the project.
    RenameProject,
    /// Open the project's `Properties` dialog.
    Properties,
    /// Move the project one place up in the sidebar.
    MoveUp,
    /// Move the project one place down in the sidebar.
    MoveDown,
    /// Select every session listed under the project.
    SelectAll,
    /// Empty the selection.
    ClearSelection,
    /// Collapse every sidebar section.
    CollapseAll,
    /// Expand every sidebar section.
    ExpandAll,
    /// Pause or run the agent, after a confirmation (the row's run/pause
    /// toggle, `Space`).
    ToggleRun,
    /// Open the agent row's session (as a click on the row does).
    OpenAgent,
    /// Approve the plan a teammate is waiting on.
    ApprovePlan,
    /// Reject the plan a teammate is waiting on.
    RejectPlan,
}

impl MenuAction {
    /// Whether the item opens a submenu instead of running.
    #[doc(hidden)]
    pub fn opens_submenu(&self) -> bool {
        matches!(self, Self::Requests | Self::OpenIn | Self::MoveTo)
    }

    /// Whether the item destroys data; drawn in red.
    fn is_danger(&self) -> bool {
        matches!(self, Self::Delete | Self::Reset)
    }
}

/// One selectable menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// Text shown for the item.
    pub label: String,
    /// Accelerator key, shown upper-case and matched case-insensitively.
    pub accel: Option<char>,
    /// The action the item runs.
    pub action: MenuAction,
    /// Group number; a rule is drawn between items of different groups.
    pub group: u8,
    /// Whether the item destroys data; drawn in red.
    pub danger: bool,
    /// Whether the item can run now; a disabled one is greyed out and
    /// does nothing.
    pub enabled: bool,
}

/// An open context menu, or an open submenu of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMenu {
    /// What the menu acts on.
    pub target: MenuTarget,
    /// Screen row the menu is anchored to: the sidebar row for the menu,
    /// the parent item's line for a submenu.
    pub row_y: u16,
    /// Selectable items, in display order.
    pub items: Vec<MenuItem>,
    /// Index into `items` of the highlighted item.
    pub cursor: usize,
    /// Area painted last frame; zero-sized before the first paint.
    pub area: Area,
    /// First painted line when the items do not all fit on screen; kept so
    /// the highlighted item is always visible.
    pub scroll: usize,
    /// The open submenu, if any.
    pub submenu: Option<Box<Self>>,
}

impl SessionMenu {
    /// Index of the painted line (inside the border) showing item `index`,
    /// counting the rule lines between groups.
    fn line_of(&self, index: usize) -> usize {
        let rules = self
            .items
            .windows(2)
            .take(index)
            .filter(|pair| pair[0].group != pair[1].group)
            .count();
        index + rules
    }

    /// Number of painted lines inside the border.
    #[doc(hidden)]
    pub fn line_count(&self) -> usize {
        self.items
            .len()
            .checked_sub(1)
            .map_or(0, |last| self.line_of(last) + 1)
    }
}

/// Builds an enabled item; `Delete` is the only dangerous one.
fn item(label: &str, accel: Option<char>, action: MenuAction, group: u8) -> MenuItem {
    MenuItem {
        label: label.to_string(),
        accel,
        danger: action.is_danger(),
        action,
        group,
        enabled: true,
    }
}

/// Builds an item that is greyed out unless `enabled`.
fn item_if(
    enabled: bool,
    label: &str,
    accel: Option<char>,
    action: MenuAction,
    group: u8,
) -> MenuItem {
    MenuItem {
        enabled,
        ..item(label, accel, action, group)
    }
}

/// The directory `Open in` opens for `target`: the session's, or the
/// project's worktree.
fn target_directory(app: &App, target: &MenuTarget) -> Option<PathBuf> {
    match target {
        MenuTarget::Session(id) => app.session_directory(id),
        MenuTarget::Project(id) => app
            .sidebar
            .groups
            .iter()
            .find(|g| g.project_id == *id)
            .map(|g| PathBuf::from(&g.project.worktree)),
        MenuTarget::Selection | MenuTarget::Agent(_) => None,
    }
}

/// The `Open in` targets this machine can start for `target`.
fn open_in_items(app: &App, target: &MenuTarget) -> Vec<MenuItem> {
    let Some(dir) = target_directory(app, target) else {
        return Vec::new();
    };
    let env = LaunchEnv::current();
    [
        OpenTarget::Editor,
        OpenTarget::FileManager,
        OpenTarget::Terminal,
    ]
    .into_iter()
    .filter(|t| crate::open_in::launch_spec(*t, &dir, &env).is_some())
    .map(|t| item(t.label(), None, MenuAction::Launch(t), 0))
    .collect()
}

/// Whether the top-level `Terminal` item applies to session `session_id`: this
/// machine knows how to start a terminal for the session's directory.
///
/// The check is deliberately about the *machine*, not the directory: a session
/// whose worktree has been removed still offers the item, so choosing it can
/// report the missing worktree instead of leaving the user with a menu entry
/// that silently vanished.
fn terminal_available(app: &App, session_id: &str) -> bool {
    let Some(dir) = app.session_directory(session_id) else {
        return false;
    };
    crate::open_in::launch_spec(OpenTarget::Terminal, &dir, &LaunchEnv::current()).is_some()
}

/// The `PR/MRs` choices: each pull/merge request session `target` has had,
/// newest first, as `PR #12 [open] title`; choosing one opens its URL.
fn request_items(app: &App, target: &MenuTarget) -> Vec<MenuItem> {
    let MenuTarget::Session(id) = target else {
        return Vec::new();
    };
    let history = match app.storage.session_request_history(id) {
        Ok(history) => history,
        Err(e) => {
            tracing::warn!(error = %e, "could not read PR/MR history");
            Vec::new()
        }
    };
    history
        .iter()
        .map(|r| {
            let title = crate::sessions_sidebar_state::fit(&r.title, REQUEST_TITLE_WIDTH);
            let label = format!("{} [{}] {title}", crate::app::autofix::label_of(r), r.state);
            item(&label, None, MenuAction::OpenUrl(r.web_url.clone()), 0)
        })
        .collect()
}

/// Longest request title shown in the `PR/MRs` submenu.
const REQUEST_TITLE_WIDTH: usize = 48;

/// The `Move to section` choices. For one session its current place is
/// marked and `New section...` is offered; for the selection nothing is
/// marked and new sections are made with `/session section new` first.
fn move_to_items(app: &App, target: &MenuTarget) -> Vec<MenuItem> {
    let current = match target {
        MenuTarget::Session(id) => Some(app.sidebar.session_section.get(id)),
        MenuTarget::Project(_) | MenuTarget::Selection | MenuTarget::Agent(_) => None,
    };
    let mark = |here: bool, name: &str| format!("{} {name}", if here { "*" } else { " " });
    let mut items = vec![item(
        &mark(current == Some(None), "Project (default)"),
        None,
        MenuAction::MoveToSection(None),
        0,
    )];
    items.extend(app.sidebar.sections.iter().map(|s| {
        item(
            &mark(current == Some(Some(&s.id)), &s.name),
            None,
            MenuAction::MoveToSection(Some(s.id.clone())),
            1,
        )
    }));
    if current.is_some() {
        items.push(item("  New section...", None, MenuAction::NewSection, 2));
    }
    items
}

/// Builds the top-level items that apply to `session_id`.
fn build_items(app: &App, session_id: &str) -> Vec<MenuItem> {
    let pin = if app.sidebar.pinned.contains(session_id) {
        "Unpin"
    } else {
        "Pin"
    };
    let unread = if is_unread(app, session_id) {
        "Mark as read"
    } else {
        "Mark as unread"
    };
    let mut items = Vec::new();
    if let Some(request) = app.session_request_logged(session_id) {
        let short = codemason_agent::project::RemoteKind::parse(&request.forge)
            .map_or("request", |kind| kind.noun().short);
        items.push(item(
            &format!("Open {short}"),
            Some('g'),
            MenuAction::OpenRequest,
            0,
        ));
        let state = match app.storage.session_autofix(&request.session_id) {
            Ok(state) => state,
            Err(e) => {
                tracing::warn!(error = %e, "could not read Auto-fix state");
                None
            }
        };
        // A paused binding is waiting on the user; the row resumes it. The
        // word comes from the one definition so the menu cannot disagree with
        // the pane or `/autofix status`.
        let mode = state.as_ref().map_or(AutofixMode::Off, |state| {
            AutofixMode::of(state.enabled, state.paused)
        });
        let label = if mode == AutofixMode::Paused {
            format!("Auto-fix: {} (resume)", mode.word())
        } else {
            format!("Auto-fix: {}", mode.word())
        };
        items.push(item(&label, Some('x'), MenuAction::ToggleAutofix, 0));
        // Auto-merge merges on the watcher's ready verdict, so with Auto-fix
        // off or paused it is on in name only; the row says so rather than
        // promising a merge that cannot happen.
        let automerge = match (state.is_some_and(|state| state.automerge), mode) {
            (false, _) => "Auto-merge: off",
            (true, AutofixMode::On) => "Auto-merge: on",
            (true, AutofixMode::Paused | AutofixMode::Off) => {
                "Auto-merge: on (held until Auto-fix runs)"
            }
        };
        items.push(item(automerge, Some('e'), MenuAction::ToggleAutomerge, 0));
    }
    let total = app
        .sidebar
        .request_totals
        .get(session_id)
        .copied()
        .unwrap_or(0);
    if total > 0 {
        items.push(item(
            &format!("PR/MRs ({total})"),
            None,
            MenuAction::Requests,
            0,
        ));
    }
    if !open_in_items(app, &MenuTarget::Session(session_id.to_string())).is_empty() {
        items.push(item("Open in", None, MenuAction::OpenIn, 0));
    }
    items.extend([
        item(pin, Some('p'), MenuAction::TogglePin, 1),
        item(unread, Some('u'), MenuAction::ToggleUnread, 1),
        item("Rename", Some('r'), MenuAction::Rename, 1),
        item("Fork", Some('f'), MenuAction::Fork, 1),
        item("Move to section", None, MenuAction::MoveTo, 2),
        toggle_item(
            app,
            &crate::agent_rows::AgentTarget::Session {
                session_id: session_id.to_string(),
            },
            3,
        ),
        item("Reset", None, MenuAction::Reset, 3),
        item("Archive", Some('a'), MenuAction::Archive, 3),
        item("Delete", Some('d'), MenuAction::Delete, 3),
    ]);
    // The top-level `Terminal` entry closes the menu: this machine can start a
    // terminal for the session's directory. It is appended last so the items
    // above keep the positions and accelerator keys users already know. The
    // item is never greyed out for a missing worktree - choosing it is what
    // reports the absence, and a greyed-out row would say nothing about why.
    if terminal_available(app, session_id) {
        items.push(item("Terminal", Some('t'), MenuAction::Terminal, 4));
    }
    items
}

/// Opens the menu for `session_id`, anchored to the sidebar row painted at
/// screen row `row_y`.
///
/// # Arguments
///
/// * `app` - the application; the menu is stored in `app.sidebar.menu`.
/// * `session_id` - the session the menu acts on.
/// * `row_y` - screen row of that session's sidebar row.
pub fn open(app: &mut App, session_id: &str, row_y: u16) {
    let items = build_items(app, session_id);
    show(
        app,
        MenuTarget::Session(session_id.to_string()),
        row_y,
        items,
    );
}

/// The `Pause` / `Run` item of an agent row's menu, greyed out when the
/// row's toggle is disabled.
fn toggle_item(app: &App, target: &crate::agent_rows::AgentTarget, group: u8) -> MenuItem {
    let toggle = crate::agent_rows::toggle_of(app, target);
    let label = match toggle.verb {
        crate::agent_rows::AgentVerb::Pause => "Pause",
        crate::agent_rows::AgentVerb::Run | crate::agent_rows::AgentVerb::Delete => "Run",
    };
    item_if(
        toggle.enabled,
        label,
        Some('s'),
        MenuAction::ToggleRun,
        group,
    )
}

/// Builds the items of an agent row's menu: `Open` (where the row has a
/// session), `Pause` / `Run`, `Approve plan` / `Reject plan` while a
/// teammate waits on one, and `Delete` (`Kill` / `Remove` for a shell
/// task).
fn agent_items(app: &App, target: &crate::agent_rows::AgentTarget) -> Vec<MenuItem> {
    use crate::agent_rows::AgentTarget;
    let mut items = Vec::new();
    let openable = match target {
        AgentTarget::Session { .. }
        | AgentTarget::SubAgent { .. }
        | AgentTarget::FinishedSubAgent { .. }
        | AgentTarget::Leader { .. } => true,
        AgentTarget::Teammate {
            leader_session_id,
            team_name,
            agent_id,
        } => {
            app.sidebar
                .leaders
                .iter()
                .filter(|l| &l.session_id == leader_session_id && &l.team_name == team_name)
                .flat_map(|l| l.teammates.iter())
                .any(|m| &m.agent_id == agent_id && m.session_id.is_some())
                || app
                    .team_sections()
                    .into_iter()
                    .find(|s| &s.name == team_name && &s.lead_session_id == leader_session_id)
                    .and_then(|s| s.members.into_iter().find(|m| &m.agent_id == agent_id))
                    .is_some_and(|m| m.session_id.is_some())
        }
        AgentTarget::Shell { .. } => false,
    };
    if openable {
        items.push(item("Open", Some('o'), MenuAction::OpenAgent, 0));
    }
    items.push(toggle_item(app, target, 1));
    if let AgentTarget::Teammate {
        leader_session_id,
        team_name,
        agent_id,
    } = target
    {
        let pending = app
            .sidebar
            .leaders
            .iter()
            .filter(|l| &l.session_id == leader_session_id && &l.team_name == team_name)
            .flat_map(|l| l.teammates.iter())
            .any(|m| {
                &m.agent_id == agent_id
                    && m.status == codemason_agent::team::MemberStatus::PlanPending
            });
        if pending {
            items.push(item("Approve plan", Some('a'), MenuAction::ApprovePlan, 2));
            items.push(item("Reject plan", Some('j'), MenuAction::RejectPlan, 2));
        }
    }
    let delete = crate::agent_rows::confirm_label(crate::agent_rows::AgentVerb::Delete, target);
    items.push(item(delete, Some('d'), MenuAction::Delete, 3));
    items
}

/// Opens the menu of an agent row (sub-agent, leader, teammate or shell
/// task), anchored to its row painted at screen row `row_y`.
///
/// # Arguments
///
/// * `app` - the application; the menu is stored in `app.sidebar.menu`.
/// * `target` - the row the menu acts on.
/// * `row_y` - screen row of that row.
pub fn open_agent(app: &mut App, target: crate::agent_rows::AgentTarget, row_y: u16) {
    let items = agent_items(app, &target);
    show(app, MenuTarget::Agent(target), row_y, items);
}

/// Runs an agent row menu `action` on `target`.
fn dispatch_agent(
    app: &mut App,
    target: &crate::agent_rows::AgentTarget,
    action: MenuAction,
) -> Result<(), String> {
    use crate::agent_rows::{AgentTarget, RowRequest};
    match action {
        MenuAction::ToggleRun => {
            crate::agent_rows::request(app, target.clone(), RowRequest::Toggle)
        }
        MenuAction::Delete => crate::agent_rows::request(app, target.clone(), RowRequest::Delete),
        MenuAction::ApprovePlan | MenuAction::RejectPlan => {
            if let AgentTarget::Teammate {
                leader_session_id,
                team_name,
                agent_id,
            } = target
            {
                crate::agent_rows::answer_plan(
                    app,
                    leader_session_id,
                    team_name,
                    agent_id,
                    action == MenuAction::ApprovePlan,
                );
            }
        }
        MenuAction::OpenAgent => {
            let session = match target {
                AgentTarget::Session { session_id }
                | AgentTarget::SubAgent { session_id, .. }
                | AgentTarget::FinishedSubAgent { session_id, .. }
                | AgentTarget::Leader { session_id, .. } => Some(session_id.clone()),
                AgentTarget::Teammate {
                    leader_session_id,
                    team_name,
                    agent_id,
                } => app
                    .sidebar
                    .leaders
                    .iter()
                    .filter(|l| &l.session_id == leader_session_id && &l.team_name == team_name)
                    .flat_map(|l| l.teammates.iter())
                    .find(|m| &m.agent_id == agent_id)
                    .and_then(|m| m.session_id.clone())
                    .or_else(|| {
                        app.team_sections()
                            .into_iter()
                            .find(|s| {
                                &s.name == team_name && &s.lead_session_id == leader_session_id
                            })
                            .and_then(|s| s.members.into_iter().find(|m| &m.agent_id == agent_id))
                            .and_then(|m| m.session_id)
                    }),
                AgentTarget::Shell { .. } => None,
            };
            if let Some(id) = session {
                app.switch_to_session(&id)?;
                app.sidebar.focused = false;
            }
        }
        MenuAction::OpenRequest
        | MenuAction::ToggleAutofix
        | MenuAction::ToggleAutomerge
        | MenuAction::Requests
        | MenuAction::OpenUrl(_)
        | MenuAction::OpenIn
        | MenuAction::Terminal
        | MenuAction::TogglePin
        | MenuAction::ToggleUnread
        | MenuAction::Rename
        | MenuAction::Fork
        | MenuAction::MoveTo
        | MenuAction::Reset
        | MenuAction::Archive
        | MenuAction::Launch(_)
        | MenuAction::MoveToSection(_)
        | MenuAction::NewSection
        | MenuAction::NewSession
        | MenuAction::NewSessionOnBranch
        | MenuAction::RenameProject
        | MenuAction::Properties
        | MenuAction::MoveUp
        | MenuAction::MoveDown
        | MenuAction::SelectAll
        | MenuAction::ClearSelection
        | MenuAction::CollapseAll
        | MenuAction::ExpandAll => {}
    }
    Ok(())
}

/// Builds the items of project `project_id`'s menu.
fn project_items(app: &App, project_id: &str) -> Vec<MenuItem> {
    let target = MenuTarget::Project(project_id.to_string());
    let listed = crate::sessions_sidebar_state::project_session_ids(app, project_id).len();
    let (up, down) = crate::sessions_sidebar_state::project_moves(app, project_id);
    let keys = crate::sessions_sidebar_state::section_keys(app);
    let collapsed = &app.sidebar.collapsed;
    let any_open = keys.iter().any(|k| !collapsed.contains(k));
    let any_collapsed = keys.iter().any(|k| collapsed.contains(k));
    let mut items = vec![
        item("New session", Some('n'), MenuAction::NewSession, 0),
        item(
            "New session on branch",
            Some('b'),
            MenuAction::NewSessionOnBranch,
            0,
        ),
    ];
    if !open_in_items(app, &target).is_empty() {
        items.push(item("Open in", None, MenuAction::OpenIn, 0));
    }
    items.extend([
        item("Rename project", Some('r'), MenuAction::RenameProject, 1),
        item("Properties...", Some('p'), MenuAction::Properties, 1),
        item_if(up, "Move up", Some('k'), MenuAction::MoveUp, 1),
        item_if(down, "Move down", Some('j'), MenuAction::MoveDown, 1),
        item_if(
            listed > 0,
            "Select all",
            Some('s'),
            MenuAction::SelectAll,
            2,
        ),
        item_if(
            any_open,
            "Collapse all",
            Some('c'),
            MenuAction::CollapseAll,
            2,
        ),
        item_if(
            any_collapsed,
            "Expand all",
            Some('e'),
            MenuAction::ExpandAll,
            2,
        ),
        item_if(
            listed > 0,
            &format!("Archive all ({listed})"),
            Some('a'),
            MenuAction::Archive,
            3,
        ),
        item_if(
            listed > 0,
            &format!("Delete all sessions ({listed})"),
            Some('d'),
            MenuAction::Delete,
            3,
        ),
    ]);
    items
}

/// Opens the menu for project `project_id`, anchored to its heading painted
/// at screen row `row_y`.
///
/// # Arguments
///
/// * `app` - the application; the menu is stored in `app.sidebar.menu`.
/// * `project_id` - the project the menu acts on.
/// * `row_y` - screen row of the project's heading.
pub fn open_project(app: &mut App, project_id: &str, row_y: u16) {
    let items = project_items(app, project_id);
    show(
        app,
        MenuTarget::Project(project_id.to_string()),
        row_y,
        items,
    );
}

/// Whether session `id` carries the unread mark, the state `Mark as
/// unread` / `Mark as read` toggles. A storage failure reads as not unread.
fn is_unread(app: &App, id: &str) -> bool {
    unread_marks(app).contains(id)
}

/// Ids of the sessions carrying the unread mark, read once. A storage
/// failure reads as none.
fn unread_marks(app: &App) -> std::collections::HashSet<String> {
    app.unread_marks().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "unread marks not read");
        std::collections::HashSet::new()
    })
}

/// Builds the items of the selection's menu. `Pin` and `Mark as unread`
/// apply to every selected session unless all already have that state, in
/// which case they read `Unpin` and `Mark as read`.
fn selection_items(app: &App) -> Vec<MenuItem> {
    let selected = crate::sessions_sidebar_state::selected_ids(app);
    let n = selected.len();
    let all_pinned = selected.iter().all(|id| app.sidebar.pinned.contains(id));
    let marks = unread_marks(app);
    let all_unread = selected.iter().all(|id| marks.contains(id));
    vec![
        item(
            &format!("{} ({n})", if all_pinned { "Unpin" } else { "Pin" }),
            Some('p'),
            MenuAction::TogglePin,
            0,
        ),
        item(
            if all_unread {
                "Mark as read"
            } else {
                "Mark as unread"
            },
            Some('u'),
            MenuAction::ToggleUnread,
            0,
        ),
        item("Move to section", None, MenuAction::MoveTo, 0),
        item("Clear selection", Some('c'), MenuAction::ClearSelection, 1),
        item(&format!("Archive ({n})"), Some('a'), MenuAction::Archive, 2),
        item(&format!("Delete ({n})"), Some('d'), MenuAction::Delete, 2),
    ]
}

/// Opens the menu for the sessions in the selection, anchored to the
/// sidebar row painted at screen row `row_y`.
///
/// # Arguments
///
/// * `app` - the application; the menu is stored in `app.sidebar.menu`.
/// * `row_y` - screen row of the selected session the menu was opened on.
pub fn open_selection(app: &mut App, row_y: u16) {
    let items = selection_items(app);
    show(app, MenuTarget::Selection, row_y, items);
}

/// Stores a new top-level menu.
fn show(app: &mut App, target: MenuTarget, row_y: u16, items: Vec<MenuItem>) {
    app.sidebar.menu = Some(SessionMenu {
        target,
        row_y,
        items,
        cursor: 0,
        area: Area::default(),
        scroll: 0,
        submenu: None,
    });
}

/// Opens the submenu of the item at `index` of the open menu.
fn open_submenu(app: &mut App, index: usize) {
    let Some(menu) = app.sidebar.menu.as_ref() else {
        return;
    };
    let target = menu.target.clone();
    let items = match menu.items.get(index).map(|i| &i.action) {
        Some(MenuAction::Requests) => request_items(app, &target),
        Some(MenuAction::OpenIn) => open_in_items(app, &target),
        Some(MenuAction::MoveTo) => move_to_items(app, &target),
        _ => return,
    };
    let Some(menu) = app.sidebar.menu.as_mut() else {
        return;
    };
    let line = menu.line_of(index).saturating_sub(menu.scroll);
    let row_y = menu.area.y + 1 + u16::try_from(line).unwrap_or(0);
    menu.cursor = index;
    menu.submenu = Some(Box::new(SessionMenu {
        target,
        row_y,
        items,
        cursor: 0,
        area: Area::default(),
        scroll: 0,
        submenu: None,
    }));
}

/// Closes the menu and runs `action` on `target`.
fn dispatch(app: &mut App, target: &MenuTarget, action: MenuAction) {
    app.sidebar.menu = None;
    let result = match target {
        MenuTarget::Session(id) => dispatch_session(app, id, action),
        MenuTarget::Project(id) => dispatch_project(app, id, action),
        MenuTarget::Selection => dispatch_selection(app, action),
        MenuTarget::Agent(agent) => dispatch_agent(app, agent, action),
    };
    crate::sessions_sidebar_state::report(app, result);
}

/// Runs a project menu `action` on project `project_id`.
fn dispatch_project(app: &mut App, project_id: &str, action: MenuAction) -> Result<(), String> {
    let project = app
        .sidebar
        .groups
        .iter()
        .find(|g| g.project_id == project_id)
        .map(|g| g.project.clone())
        .ok_or_else(|| "that project is no longer listed".to_string())?;
    let listed = || crate::sessions_sidebar_state::project_session_ids(app, project_id);
    match action {
        MenuAction::NewSession => {
            crate::new_session_dialog::open(app, project_id, false)?;
        }
        MenuAction::NewSessionOnBranch => {
            crate::new_session_dialog::open(app, project_id, true)?;
        }
        MenuAction::RenameProject => crate::sessions_sidebar_state::prefill_input(
            app,
            &format!("/project rename --project {project_id} {}", project.name),
        ),
        MenuAction::Properties => crate::project_properties::open(app, project_id)?,
        MenuAction::MoveUp | MenuAction::MoveDown => {
            crate::sessions_sidebar_state::move_project(
                app,
                project_id,
                action == MenuAction::MoveUp,
            );
        }
        MenuAction::SelectAll => {
            let ids = listed();
            app.sidebar.selected = ids.into_iter().collect();
        }
        MenuAction::CollapseAll | MenuAction::ExpandAll => {
            crate::sessions_sidebar_state::set_all_collapsed(
                app,
                action == MenuAction::CollapseAll,
            );
        }
        MenuAction::Archive => {
            let ids = listed();
            app.archive_sessions_by_id(&ids)?;
        }
        MenuAction::Delete => {
            let ids = listed();
            app.request_delete_sessions(ids, &project.name)?;
        }
        MenuAction::Launch(open) => {
            let dir = PathBuf::from(&project.worktree);
            app.open_directory_in(&dir, open)?;
        }
        MenuAction::OpenIn
        | MenuAction::Terminal
        | MenuAction::MoveTo
        | MenuAction::Requests
        | MenuAction::OpenUrl(_)
        | MenuAction::OpenRequest
        | MenuAction::ToggleAutofix
        | MenuAction::ToggleAutomerge
        | MenuAction::TogglePin
        | MenuAction::ToggleUnread
        | MenuAction::Rename
        | MenuAction::Fork
        | MenuAction::Reset
        | MenuAction::MoveToSection(_)
        | MenuAction::NewSection
        | MenuAction::ClearSelection
        | MenuAction::ToggleRun
        | MenuAction::OpenAgent
        | MenuAction::ApprovePlan
        | MenuAction::RejectPlan => {}
    }
    Ok(())
}

/// Runs a selection menu `action` on every selected session the sidebar
/// lists. Every session is tried; the status line counts the ones done.
fn dispatch_selection(app: &mut App, action: MenuAction) -> Result<(), String> {
    let ids = crate::sessions_sidebar_state::selected_ids(app);
    match action {
        MenuAction::TogglePin => {
            let pin = !ids.iter().all(|id| app.sidebar.pinned.contains(id));
            let verb = if pin { "pinned" } else { "unpinned" };
            app.for_each_session(&ids, verb, |app, id| {
                if app.sidebar.pinned.contains(id) == pin {
                    return Ok(());
                }
                app.toggle_session_pin(id)
            })?;
        }
        MenuAction::ToggleUnread => {
            let marks = unread_marks(app);
            let unread = !ids.iter().all(|id| marks.contains(id));
            let verb = if unread {
                "marked unread"
            } else {
                "marked read"
            };
            app.for_each_session(&ids, verb, |app, id| {
                if marks.contains(id) == unread {
                    return Ok(());
                }
                app.set_session_unread_mark(id, unread)
            })?;
        }
        MenuAction::MoveToSection(section) => {
            app.for_each_session(&ids, "moved", |app, id| {
                app.move_session_to_section(id, section.as_deref())
            })?;
        }
        MenuAction::ClearSelection => app.sidebar.selected.clear(),
        MenuAction::Archive => app.archive_sessions_by_id(&ids)?,
        MenuAction::Delete => app.request_delete_sessions(ids, "the selection")?,
        MenuAction::OpenIn
        | MenuAction::Terminal
        | MenuAction::MoveTo
        | MenuAction::Requests
        | MenuAction::OpenUrl(_)
        | MenuAction::OpenRequest
        | MenuAction::ToggleAutofix
        | MenuAction::ToggleAutomerge
        | MenuAction::Rename
        | MenuAction::Fork
        | MenuAction::Reset
        | MenuAction::Launch(_)
        | MenuAction::NewSection
        | MenuAction::NewSession
        | MenuAction::NewSessionOnBranch
        | MenuAction::RenameProject
        | MenuAction::Properties
        | MenuAction::MoveUp
        | MenuAction::MoveDown
        | MenuAction::SelectAll
        | MenuAction::CollapseAll
        | MenuAction::ExpandAll
        | MenuAction::ToggleRun
        | MenuAction::OpenAgent
        | MenuAction::ApprovePlan
        | MenuAction::RejectPlan => {}
    }
    Ok(())
}

/// Runs a session menu `action` on `session_id`.
fn dispatch_session(app: &mut App, session_id: &str, action: MenuAction) -> Result<(), String> {
    match action {
        MenuAction::Requests | MenuAction::OpenIn | MenuAction::MoveTo => Ok(()),
        MenuAction::OpenUrl(url) => app.open_url(&url),
        MenuAction::OpenRequest => app.open_session_request(session_id),
        MenuAction::ToggleAutofix => app
            .toggle_session_autofix(session_id)
            .map(|message| app.status = format!("autofix: {message}")),
        MenuAction::ToggleAutomerge => app
            .toggle_session_automerge(session_id)
            .map(|message| app.status = format!("automerge: {message}")),
        MenuAction::TogglePin => app.toggle_session_pin(session_id),
        MenuAction::ToggleUnread => app.toggle_session_unread(session_id),
        MenuAction::Rename => crate::rename_dialog::open(app, session_id),
        MenuAction::Fork => app.fork_session_by_id(session_id),
        MenuAction::Reset => app.request_reset_session(session_id),
        MenuAction::Archive => app.archive_session_by_id(session_id),
        MenuAction::Delete => app.request_delete_session(session_id),
        MenuAction::Launch(target) => app.open_session_in(session_id, target),
        MenuAction::Terminal => app.open_session_terminal(session_id),
        MenuAction::MoveToSection(section) => {
            app.move_session_to_section(session_id, section.as_deref())
        }
        MenuAction::NewSection => {
            crate::sessions_sidebar_state::begin_prefill(app, session_id, "/session section new ");
            Ok(())
        }
        MenuAction::NewSession
        | MenuAction::NewSessionOnBranch
        | MenuAction::RenameProject
        | MenuAction::Properties
        | MenuAction::MoveUp
        | MenuAction::MoveDown
        | MenuAction::SelectAll
        | MenuAction::ClearSelection
        | MenuAction::CollapseAll
        | MenuAction::ExpandAll
        | MenuAction::OpenAgent
        | MenuAction::ApprovePlan
        | MenuAction::RejectPlan => Ok(()),
        MenuAction::ToggleRun => {
            crate::agent_rows::request(
                app,
                crate::agent_rows::AgentTarget::Session {
                    session_id: session_id.to_string(),
                },
                crate::agent_rows::RowRequest::Toggle,
            );
            Ok(())
        }
    }
}

/// Runs the item at `index` of the open menu (`in_submenu` false) or of its
/// submenu (`true`); an item with a submenu opens it instead.
fn activate(app: &mut App, index: usize, in_submenu: bool) {
    let Some(menu) = app.sidebar.menu.as_ref() else {
        return;
    };
    let level = if in_submenu {
        match menu.submenu.as_deref() {
            Some(sub) => sub,
            None => return,
        }
    } else {
        menu
    };
    let Some(item) = level.items.get(index) else {
        return;
    };
    if !item.enabled {
        return;
    }
    if item.action.opens_submenu() {
        open_submenu(app, index);
        return;
    }
    let (target, action) = (menu.target.clone(), item.action.clone());
    dispatch(app, &target, action);
}

/// Handles a key while the menu is open.
///
/// # Returns
///
/// `true` when the menu is open (it consumes every key), `false` otherwise.
pub fn handle_key(app: &mut App, key: KeyInput) -> bool {
    let Some(menu) = app.sidebar.menu.as_mut() else {
        return false;
    };
    let in_submenu = menu.submenu.is_some();
    let level: &mut SessionMenu = match menu.submenu.as_deref_mut() {
        Some(sub) => sub,
        None => menu,
    };
    let last = level.items.len().saturating_sub(1);
    match key.key {
        Key::Up => level.cursor = level.cursor.saturating_sub(1),
        Key::Down => level.cursor = (level.cursor + 1).min(last),
        Key::Home => level.cursor = 0,
        Key::End => level.cursor = last,
        Key::Enter => {
            let index = level.cursor;
            activate(app, index, in_submenu);
        }
        Key::Right if !in_submenu => {
            let index = level.cursor;
            open_submenu(app, index);
        }
        Key::Esc | Key::Left => {
            if let Some(menu) = app.sidebar.menu.as_mut()
                && in_submenu
            {
                menu.submenu = None;
            } else {
                app.sidebar.menu = None;
            }
        }
        Key::Char(c) => {
            let c = c.to_ascii_lowercase();
            if let Some(index) = level.items.iter().position(|item| item.accel == Some(c)) {
                activate(app, index, in_submenu);
            }
        }
        _ => {}
    }
    true
}
