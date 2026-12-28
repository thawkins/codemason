//! The macOS app menu, built with craft-menu.
//!
//! On macOS the window gets a native menu bar (`install`, `cfg(target_os =
//! "macos")`): the app menu (About codemason, Services, Hide, Hide Others,
//! Show All, Quit codemason with Cmd+Q), and AppKit's Window and Help menus.
//! Elsewhere the window's own ribbon ([`crate::ribbon`]) carries the commands
//! and nothing here is installed; the model ([`menu_bar`]), its Mac layout
//! ([`mac_menu_layout`]) and the command mapping ([`menu_action`]) are
//! platform-free, so they build and are tested everywhere.
//!
//! The left column's panels are the window's own dock tabs, so there is no
//! View menu: a panel is opened by its tab or by its chord (`Alt+L` and
//! friends), which the key router runs directly.
//!
//! What each item runs:
//!
//! - **Quit** (Cmd+Q) is craft-menu's built-in Quit, which asks the window
//!   to close (`craft_quit::on_menu_event`): the shell's close path decides,
//!   asking first while an agent turn runs ([`super::window`]).
//! - **About** opens the About dialog ([`crate::dialogs::about`]).
//! - **Spec > Create** opens the spec Create dialog
//!   ([`crate::dialogs::spec_create`]), **Spec > List** lists the specs in the
//!   message window, and **Spec > Implement** opens the Implement picker
//!   ([`crate::dialogs::spec_implement`]); the Spec menu sits before Help on
//!   every platform, and the window's ribbon carries the same three entries.
//! - **Research > Create** opens the research Create dialog
//!   ([`crate::dialogs::research_create`]) and **Research > List** lists the
//!   research items in the message window. The Research menu sits after Spec
//!   and before Help, and the ribbon's Research tab carries the same two
//!   entries.
//!
//! Dependencies: `craft-menu` (model, Mac layout, driver; muda backend on
//! macOS), `craft-keymap` (the shortcuts) and `codemason-app-core`.

use codemason_app_core::app::UiCommand;
use codemason_app_core::input_event::KeyInput;
use craft_keymap::{CommandRef, Keymap};
use craft_menu::{Item, ItemRole, Layout, LayoutOptions, Menu, MenuBar, MenuRole, Node};

use crate::keys::command_key_input;

/// The app's name in the menu ("About codemason", "Quit codemason").
pub const APP_NAME: &str = "codemason";

/// The command of the About item.
pub const ABOUT_COMMAND: &str = "app.about";

/// The Spec menu's title, and the prefix of its items' commands.
pub const SPEC_MENU: &str = "Spec";

/// The command of the Spec menu's Create item.
pub const SPEC_CREATE_COMMAND: &str = "spec.create";

/// The command of the Spec menu's List item.
pub const SPEC_LIST_COMMAND: &str = "spec.list";

/// The command of the Spec menu's Implement item.
pub const SPEC_IMPLEMENT_COMMAND: &str = "spec.implement";

/// The Research menu's title, and the prefix of its items' commands.
pub const RESEARCH_MENU: &str = "Research";

/// The command of the Research menu's Create item.
pub const RESEARCH_CREATE_COMMAND: &str = "research.create";

/// The command of the Research menu's List item.
pub const RESEARCH_LIST_COMMAND: &str = "research.list";

/// What a menu command runs in the App.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// Send this key press through `App::handle_key`.
    Key(KeyInput),
    /// Run this UI operation through `App::run_ui_command`, which calls the
    /// backend directly instead of parsing command text.
    Command(UiCommand),
    /// Open the About dialog ([`crate::dialogs::about`]).
    About,
    /// Open the Code Index dialog ([`crate::dialogs::code_index`]).
    CodeIndex,
    /// Open the Swarm prompt dialog ([`crate::dialogs::swarm`]).
    Swarm,
    /// Open the Cleanup dialog ([`crate::dialogs::cleanup`]).
    Cleanup,
    /// Open the Spec menu's Create dialog ([`crate::dialogs::spec_create`]).
    SpecCreate,
    /// List the specs in the message window, as `/spec list` does.
    SpecList,
    /// Open the Spec menu's Implement picker
    /// ([`crate::dialogs::spec_implement`]).
    SpecImplement,
    /// Open the Research menu's Create dialog
    /// ([`crate::dialogs::research_create`]).
    ResearchCreate,
    /// List the research items in the message window, as `/research list`
    /// does.
    ResearchList,
    /// Stop this session's newest research run in progress, as
    /// `/research cancel <name>` does (R-20).
    ResearchCancel,
    /// Open the Scheduled dialog ([`crate::dialogs::scheduled`]): the scheduled
    /// jobs and their history, with adding, pausing, running and deleting one.
    Scheduled,
    /// Open the Websearch dialog ([`crate::dialogs::websearch`]): the search
    /// engines' switches, API keys and the OpenAlex polite-pool address.
    Websearch,
    /// Open the Dirs dialog ([`crate::dialogs::dirs`]): the permitted root
    /// directories, with a folder picker to add one.
    Dirs,
    /// Open the Websearch test dialog ([`crate::dialogs::websearch_test`]): what
    /// `/websearch test` reports, one read-only card per engine.
    WebsearchTest,
    /// Open the Reviews dialog ([`crate::dialogs::reviews`]): the model
    /// reviews run on and the Auto-Review switch.
    Reviews,
}

/// The app's menus, before the platform layout: the app menu, holding About.
///
/// The left column's panels are the window's own dock tabs, so the menu bar
/// carries no View menu of panel toggles: the tabs and their chords are the
/// one place a panel is opened.
///
/// # Arguments
///
/// * `keymap` - the window's keymap, user overrides included.
///
/// # Returns
///
/// The menu bar craft-menu lays out.
#[must_use]
pub fn menu_bar(keymap: &Keymap) -> MenuBar {
    let mut bar = MenuBar {
        menus: vec![
            Menu::new(
                APP_NAME,
                vec![Node::Item(
                    Item::new(CommandRef::new(ABOUT_COMMAND), "About").role(ItemRole::About),
                )],
            )
            .role(MenuRole::App),
            spec_menu(),
            research_menu(),
        ],
        documents: Vec::new(),
    };
    craft_menu::apply_keymap(&mut bar, keymap);
    bar
}

/// The Spec menu: Create, List and Implement.
///
/// It sits before Help wherever it is laid out, and is carried here so the
/// macOS menu bar and the window's ribbon ([`crate::ribbon`]) offer the same
/// three entries; a click reports one of [`SPEC_CREATE_COMMAND`],
/// [`SPEC_LIST_COMMAND`] or [`SPEC_IMPLEMENT_COMMAND`].
///
/// # Returns
///
/// The menu, with no role so the platform layout leaves it where it is.
#[must_use]
pub fn spec_menu() -> Menu {
    Menu::new(
        SPEC_MENU,
        vec![
            Node::Item(Item::new(CommandRef::new(SPEC_CREATE_COMMAND), "Create")),
            Node::Item(Item::new(CommandRef::new(SPEC_LIST_COMMAND), "List")),
            Node::Item(Item::new(
                CommandRef::new(SPEC_IMPLEMENT_COMMAND),
                "Implement",
            )),
        ],
    )
}

/// The Research menu: Create and List.
///
/// It sits after Spec and before Help wherever it is laid out, and is carried
/// here so the macOS menu bar and the window's ribbon ([`crate::ribbon`]) offer
/// the same two entries; a click reports one of [`RESEARCH_CREATE_COMMAND`] or
/// [`RESEARCH_LIST_COMMAND`].
///
/// # Returns
///
/// The menu, with no role so the platform layout leaves it where it is.
#[must_use]
pub fn research_menu() -> Menu {
    Menu::new(
        RESEARCH_MENU,
        vec![
            Node::Item(Item::new(
                CommandRef::new(RESEARCH_CREATE_COMMAND),
                "Create",
            )),
            Node::Item(Item::new(CommandRef::new(RESEARCH_LIST_COMMAND), "List")),
        ],
    )
}

/// [`menu_bar`] laid out the macOS way (`craft_menu::mac_layout`): the app
/// menu gains Services, Hide, Hide Others, Show All and the built-in Quit
/// (Cmd+Q), and the Window and Help menus are added.
///
/// # Arguments
///
/// * `keymap` - the window's keymap.
///
/// # Returns
///
/// The layout the native menu shows.
#[must_use]
pub fn mac_menu_layout(keymap: &Keymap) -> Layout {
    craft_menu::mac_layout(&menu_bar(keymap), &LayoutOptions::new(APP_NAME))
}

/// What choosing the item of `command` runs.
///
/// # Arguments
///
/// * `command` - the command a menu click reported.
///
/// # Returns
///
/// The action, or `None` for a command the menu does not hold.
#[must_use]
pub fn menu_action(command: &CommandRef) -> Option<MenuAction> {
    if *command == CommandRef::new(ABOUT_COMMAND) {
        return Some(MenuAction::About);
    }
    if *command == CommandRef::new(SPEC_CREATE_COMMAND) {
        return Some(MenuAction::SpecCreate);
    }
    if *command == CommandRef::new(SPEC_LIST_COMMAND) {
        return Some(MenuAction::SpecList);
    }
    if *command == CommandRef::new(SPEC_IMPLEMENT_COMMAND) {
        return Some(MenuAction::SpecImplement);
    }
    if *command == CommandRef::new(RESEARCH_CREATE_COMMAND) {
        return Some(MenuAction::ResearchCreate);
    }
    if *command == CommandRef::new(RESEARCH_LIST_COMMAND) {
        return Some(MenuAction::ResearchList);
    }
    command_key_input(command).map(MenuAction::Key)
}

/// Install the native menu bar. Call it once, on the main thread, in the
/// eframe creator closure (winit builds its default menu before that).
///
/// # Arguments
///
/// * `ctx` - the window's context; the built-in Quit asks it to close.
/// * `keymap` - the window's keymap.
///
/// # Returns
///
/// The driver the shell runs each frame, or `None` when AppKit refused the
/// menus (winit's default menu then stays, whose Quit does not ask).
#[cfg(target_os = "macos")]
#[must_use]
pub fn install(ctx: &egui::Context, keymap: &Keymap) -> Option<craft_menu::NativeMenu> {
    craft_menu::mac::install(ctx, &mac_menu_layout(keymap).bar)
}
