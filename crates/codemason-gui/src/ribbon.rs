//! The word-processor style command frame: a title strip with a quick
//! access toolbar, and a ribbon of tabbed, grouped commands.
//!
//! Every command is one the window already has: a UI operation run through
//! [`App::run_ui_command`] ([`MenuAction::Command`]), a key press such as Esc
//! ([`MenuAction::Key`]), or a file dialog ([`RibbonAction::Files`]). The
//! ribbon only collects them in one place; [`crate::shell`] runs the
//! [`RibbonAction`] a click returns, the same way it runs the native menu's.
//!
//! The left column's panels (Sessions, Context, Auto-fix, Log, Tasks,
//! Memory) are their own dock tabs, so the ribbon carries no panel toggles: the
//! tabs and their chords are the one place a panel is opened.
//!
//! A command never travels as `/<command>` text: a click runs the backend
//! directly, so it takes effect at once instead of being queued behind a
//! running turn. A command that needs more data opens its own dialog (the
//! Template and Swarm items do), and the dialog's answer is handed to the
//! backend as a value.
//!
//! The frame is drawn on every theme, in that theme's Material roles
//! ([`crate::palette::Palette::m3`]).
//!
//! The tab strip is laid out with craft-ui's [`craft_ui::tabs`]: tabs keep
//! their natural width ([`fit_whole`]), and each is a [`Tab`] with the
//! accessible tab role. Buttons use [`crate::material`]'s state layers.
//!
//! The band spans the window's width on every tab, so switching tabs never
//! changes its size, and each button is as wide as its label needs. In a
//! window too narrow for a tab's groups the band scrolls sideways.
//!
//! When the app draws the window frame ([`crate::title_bar`]), the title
//! strip is also the window's title bar, with the caption buttons.
//!
//! Whether the ribbon is collapsed is kept in `gui-ribbon.json` in the
//! codemason config directory ([`load_ribbon`], [`save_ribbon`]).
//!
//! Dependencies: `egui`, `craft-ui` (tabs), `craft-window` (the title bar),
//! `serde`/`serde_json` and `codemason-config` (the saved state),
//! `codemason-app-core` (key presses), and this crate's material
//! components, icons, menus and file dialogs.

use std::path::{Path, PathBuf};

use codemason_app_core::app::{App, UiCommand};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use craft_ui::tabs::{Tab, fit_whole};
use craft_window::Button;
use craft_window::policy::Frame;
use egui::{CornerRadius, Rect, Response, Role, Sense, Stroke, Vec2, WidgetInfo};
use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::material::feedback::{plain_tooltip, rested_for_tooltip};
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::{
    content_colour, icon_galley, label_large, motion_time, paint_focus_ring, paint_state_layer,
    standard_easing, text_galley,
};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};
use crate::platform::files::FileIntent;
use crate::platform::menu::MenuAction;
use crate::title_bar::{app_drawn, caption_buttons};

/// Height of the title strip, in points.
pub const TITLE_STRIP_HEIGHT: f32 = 40.0;

/// Height of the ribbon's tab strip, in points.
pub const TAB_HEIGHT: f32 = 36.0;

/// Height of the band of grouped commands under the tabs, in points: a
/// button over its group's caption.
pub const BAND_HEIGHT: f32 = 72.0;

/// Vertical padding of the band, in points.
const BAND_MARGIN: f32 = 4.0;

/// Narrowest a ribbon command button gets, in points; wider labels widen it.
const BUTTON_MIN_WIDTH: f32 = 56.0;

/// Height of a ribbon command button, in points: its icon over its label.
const BUTTON_HEIGHT: f32 = 52.0;

/// Size of a ribbon command's icon, in points.
const BUTTON_ICON: f32 = 24.0;

/// Horizontal padding of a tab label, in points.
const TAB_PADDING: f32 = 16.0;

/// The most of the tab strip's width the turn's progress line may take.
const STATUS_LINE_SHARE: f32 = 0.4;

/// The accessible name of the button listing the tabs that do not fit.
pub const MORE_TABS_LABEL: &str = "More ribbon tabs";

/// The tab the ribbon opens on: Home, which follows File and Config.
pub const HOME_TAB: usize = 2;

/// What a ribbon or quick access command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonAction {
    /// A key press or slash command, run as the native menu runs it.
    Menu(MenuAction),
    /// A file dialog, whose answer the shell applies.
    Files(FileIntent),
}

/// One command button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonItem {
    /// The button's label, also its accessible name.
    pub label: &'static str,
    /// The button's icon.
    pub icon: Icon,
    /// What a click runs.
    pub action: RibbonAction,
    /// One sentence describing what the entry does, shown once the pointer
    /// rests on it by the ribbon band's buttons; the title strip's
    /// quick-access buttons keep their `icon_button` label hover and show no
    /// tooltip.
    pub tooltip: &'static str,
}

/// A labelled group of commands in a tab's band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonGroup {
    /// The group's caption, drawn under its buttons.
    pub label: &'static str,
    /// The group's commands, left to right.
    pub items: &'static [RibbonItem],
}

/// One ribbon tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonTab {
    /// The tab's label.
    pub label: &'static str,
    /// The tab's groups, left to right.
    pub groups: &'static [RibbonGroup],
}

/// A ribbon item running a UI operation directly (no slash-command text).
const fn command(
    label: &'static str,
    icon: Icon,
    command: UiCommand,
    tooltip: &'static str,
) -> RibbonItem {
    RibbonItem {
        label,
        icon,
        action: RibbonAction::Menu(MenuAction::Command(command)),
        tooltip,
    }
}

/// A ribbon item opening a file dialog.
const fn files(
    label: &'static str,
    icon: Icon,
    intent: FileIntent,
    tooltip: &'static str,
) -> RibbonItem {
    RibbonItem {
        label,
        icon,
        action: RibbonAction::Files(intent),
        tooltip,
    }
}

/// Stop the running turn: the Esc key press.
const STOP: RibbonItem = RibbonItem {
    label: "Stop",
    icon: Icon::Stop,
    action: RibbonAction::Menu(MenuAction::Key(KeyInput {
        key: Key::Esc,
        mods: Modifiers::NONE,
    })),
    tooltip: "Stop the running turn (Esc).",
};

/// The quick access toolbar in the title strip.
pub const QUICK_ACCESS: &[RibbonItem] = &[
    command(
        "New session",
        Icon::Add,
        UiCommand::NewSession,
        "Start a new session in the current project.",
    ),
    command(
        "Undo",
        Icon::Undo,
        UiCommand::Undo,
        "Remove the last turn and the files it changed.",
    ),
    command(
        "Copy transcript",
        Icon::Copy,
        UiCommand::CopyTranscript,
        "Copy the rendered transcript to the clipboard.",
    ),
    STOP,
    command(
        "Resume",
        Icon::Resume,
        UiCommand::Resume,
        "Continue a halted agent.",
    ),
];

/// The ribbon's tabs.
pub const TABS: &[RibbonTab] = &[
    RibbonTab {
        label: "File",
        groups: &[
            RibbonGroup {
                label: "Project",
                items: &[
                    files(
                        "Open",
                        Icon::FolderOpen,
                        FileIntent::OpenProject,
                        "Open an existing project folder as a project.",
                    ),
                    files(
                        "New",
                        Icon::NewFolder,
                        FileIntent::NewProjectDir,
                        "Create a new folder to open as a project.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Application",
                items: &[command(
                    "Quit",
                    Icon::Quit,
                    UiCommand::Quit,
                    "Close the window and exit codemason.",
                )],
            },
        ],
    },
    RibbonTab {
        label: "Config",
        groups: &[
            RibbonGroup {
                label: "Setup",
                items: &[
                    RibbonItem {
                        label: "Websearch",
                        icon: Icon::Search,
                        action: RibbonAction::Menu(MenuAction::Websearch),
                        tooltip: "Choose which search engines web search uses and keep their API keys.",
                    },
                    RibbonItem {
                        label: "Dirs",
                        icon: Icon::FolderOpen,
                        action: RibbonAction::Menu(MenuAction::Dirs),
                        tooltip: "List the permitted root directories and add a folder to them.",
                    },
                ],
            },
            RibbonGroup {
                label: "Test",
                items: &[RibbonItem {
                    label: "Websearch test",
                    icon: Icon::Check,
                    action: RibbonAction::Menu(MenuAction::WebsearchTest),
                    tooltip: "Probe every configured search engine and report what it returns.",
                }],
            },
        ],
    },
    RibbonTab {
        label: "Home",
        groups: &[
            RibbonGroup {
                label: "Session",
                items: &[
                    command(
                        "New session",
                        Icon::Add,
                        UiCommand::NewSession,
                        "Start a new session in the current project.",
                    ),
                    command(
                        "Sessions",
                        Icon::Sessions,
                        UiCommand::ListSessions,
                        "List the open sessions in the message window.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Edit",
                items: &[
                    command(
                        "Undo",
                        Icon::Undo,
                        UiCommand::Undo,
                        "Remove the last turn and the files it changed.",
                    ),
                    command(
                        "Redo",
                        Icon::Redo,
                        UiCommand::Redo,
                        "Put back the last undone turn.",
                    ),
                    command(
                        "Copy transcript",
                        Icon::Copy,
                        UiCommand::CopyTranscript,
                        "Copy the rendered transcript to the clipboard.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Turn",
                items: &[
                    STOP,
                    command(
                        "Compact",
                        Icon::Compact,
                        UiCommand::Compact,
                        "Compact the conversation now to free context space.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Resources",
                items: &[RibbonItem {
                    label: "CodeIndex",
                    icon: Icon::Database,
                    action: RibbonAction::Menu(MenuAction::CodeIndex),
                    tooltip: "Report the code index's state, size and graph.",
                }],
            },
        ],
    },
    RibbonTab {
        label: "Insert",
        groups: &[RibbonGroup {
            label: "Attach",
            items: &[
                files(
                    "Images",
                    Icon::Image,
                    FileIntent::Attach,
                    "Attach images to the next message.",
                ),
                command(
                    "Template",
                    Icon::Template,
                    UiCommand::Template,
                    "Pick a prompt template and fill in its arguments.",
                ),
            ],
        }],
    },
    RibbonTab {
        label: "Agent",
        groups: &[
            RibbonGroup {
                label: "Setup",
                items: &[
                    command(
                        "Provider",
                        Icon::Provider,
                        UiCommand::Provider,
                        "Open the provider setup dialog.",
                    ),
                    command(
                        "Model",
                        Icon::Model,
                        UiCommand::Model,
                        "Open the model picker for this session.",
                    ),
                    command(
                        "Agent",
                        Icon::Agent,
                        UiCommand::Agent,
                        "Open the agent profile picker.",
                    ),
                    RibbonItem {
                        label: "Reviews",
                        icon: Icon::Search,
                        action: RibbonAction::Menu(MenuAction::Reviews),
                        tooltip: "Set the review model and whether automatic reviews are on.",
                    },
                ],
            },
            RibbonGroup {
                label: "Run",
                items: &[
                    command(
                        "Loop",
                        Icon::Loop,
                        UiCommand::Loop,
                        "Open the loop setup form to run a goal until it is met.",
                    ),
                    RibbonItem {
                        label: "Swarm",
                        icon: Icon::Agent,
                        action: RibbonAction::Menu(MenuAction::Swarm),
                        tooltip: "Start a swarm of agents working on one goal.",
                    },
                    command(
                        "Resume",
                        Icon::Resume,
                        UiCommand::Resume,
                        "Continue a halted agent.",
                    ),
                    command(
                        "Wrap it",
                        Icon::Clapper,
                        UiCommand::WrapIt,
                        "Commit this session's work, push the branch and open a pull request with Auto-fix on.",
                    ),
                    command(
                        "Review it",
                        Icon::Search,
                        UiCommand::ReviewIt,
                        "Review the pull request this session is bound to.",
                    ),
                    command(
                        "Check it",
                        Icon::Search,
                        UiCommand::CheckIt,
                        "Check the pull request this session is bound to and say what it finds.",
                    ),
                    command(
                        "Merge it",
                        Icon::Merge,
                        UiCommand::MergeIt,
                        "Merge the pull request this session is bound to once it is ready.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Addons",
                items: &[
                    command(
                        "Plugins",
                        Icon::Plugins,
                        UiCommand::Plugins,
                        "Open the plugin catalogue to install and manage plugins.",
                    ),
                    command(
                        "Connectors",
                        Icon::Connectors,
                        UiCommand::Connectors,
                        "Open the connector catalogue to set up external services.",
                    ),
                    command(
                        "MCP Servers",
                        Icon::Mcp,
                        UiCommand::McpDiscover,
                        "Scan for Model Context Protocol servers and manage them.",
                    ),
                ],
            },
            RibbonGroup {
                label: "Maintenance",
                items: &[RibbonItem {
                    label: "Cleanup",
                    icon: Icon::Delete,
                    action: RibbonAction::Menu(MenuAction::Cleanup),
                    tooltip: "Remove leftover worktrees, swarm folders and team folders.",
                }],
            },
            // Last on the tab: the scheduled agent runs are managed on their
            // own, after the tools that build and tidy the session.
            RibbonGroup {
                label: "Schedule",
                items: &[RibbonItem {
                    label: "Cron",
                    icon: Icon::Loop,
                    action: RibbonAction::Menu(MenuAction::Cron),
                    tooltip: "Schedule agent runs and manage the scheduled ones.",
                }],
            },
        ],
    },
    RibbonTab {
        label: "View",
        groups: &[RibbonGroup {
            label: "Look",
            items: &[command(
                "Theme",
                Icon::Theme,
                UiCommand::Theme,
                "Pick the window's colour theme.",
            )],
        }],
    },
    RibbonTab {
        label: "Review",
        groups: &[RibbonGroup {
            label: "Usage",
            items: &[
                command(
                    "Cost",
                    Icon::Cost,
                    UiCommand::Cost,
                    "Show the focused session's cost summary.",
                ),
                command(
                    "Stats",
                    Icon::Stats,
                    UiCommand::Stats,
                    "Show usage across sessions.",
                ),
                command(
                    "Doctor",
                    Icon::Doctor,
                    UiCommand::Doctor,
                    "Run the environment diagnostics.",
                ),
            ],
        }],
    },
    RibbonTab {
        label: "Spec",
        groups: &[RibbonGroup {
            label: "Specification",
            items: &[
                RibbonItem {
                    label: "Create",
                    icon: Icon::Add,
                    action: RibbonAction::Menu(MenuAction::SpecCreate),
                    tooltip: "Create a specification from a name and a requirement.",
                },
                RibbonItem {
                    label: "List",
                    icon: Icon::Tasks,
                    action: RibbonAction::Menu(MenuAction::SpecList),
                    tooltip: "List this project's specifications.",
                },
                RibbonItem {
                    label: "Implement",
                    icon: Icon::Resume,
                    action: RibbonAction::Menu(MenuAction::SpecImplement),
                    tooltip: "Implement a specification's tasks with the agent.",
                },
            ],
        }],
    },
    RibbonTab {
        label: "Research",
        groups: &[RibbonGroup {
            label: "Research",
            items: &[
                RibbonItem {
                    label: "Create",
                    icon: Icon::Add,
                    action: RibbonAction::Menu(MenuAction::ResearchCreate),
                    tooltip: "Start a research run on a topic.",
                },
                RibbonItem {
                    label: "List",
                    icon: Icon::Tasks,
                    action: RibbonAction::Menu(MenuAction::ResearchList),
                    tooltip: "Browse this project's research items.",
                },
                // "Stop", like the run card's button: a "Cancel" here would
                // share its accessible name with the Create dialog's Cancel.
                RibbonItem {
                    label: "Stop",
                    icon: Icon::Stop,
                    action: RibbonAction::Menu(MenuAction::ResearchCancel),
                    tooltip: "Stop the running research run.",
                },
            ],
        }],
    },
    RibbonTab {
        label: "Help",
        groups: &[RibbonGroup {
            label: "Help",
            items: &[RibbonItem {
                label: "About",
                icon: Icon::Info,
                action: RibbonAction::Menu(MenuAction::About),
                tooltip: "Show the version and the repository link.",
            }],
        }],
    },
];

/// What the ribbon remembers between frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonState {
    /// The index into [`TABS`] of the open tab.
    pub tab: usize,
    /// Whether only the tab strip is shown.
    pub collapsed: bool,
}

impl Default for RibbonState {
    fn default() -> Self {
        Self {
            tab: HOME_TAB,
            collapsed: false,
        }
    }
}

/// Draw the title strip: the window title, the quick access toolbar at the
/// right, and, when the app draws the window frame, the caption buttons and
/// the drag area that makes the strip the window's title bar.
///
/// # Arguments
///
/// * `ui` - the strip's ui.
/// * `palette` - the colours.
/// * `title` - the title, e.g. `codemason - <project>`.
/// * `enabled` - whether the quick access toolbar can be used (not while an
///   app-core modal owns the window); the caption buttons always can.
/// * `frame` - who draws the window frame ([`crate::title_bar`]).
///
/// # Returns
///
/// The quick access command clicked this frame, if any.
pub fn title_strip_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    enabled: bool,
    frame: &Frame,
) -> Option<RibbonAction> {
    let mut chosen = None;
    strip_ui(ui, palette, title, frame, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            for item in QUICK_ACCESS.iter().rev() {
                let response = icon_button(
                    ui,
                    palette,
                    IconButtonKind::Standard,
                    item.icon,
                    item.label,
                    None,
                );
                if response.clicked() {
                    chosen = Some(item.action);
                }
            }
        });
    });
    chosen
}

/// The strip of a panel window: title, caption buttons, empty part that moves it.
///
/// # Arguments
///
/// * `ui` - the strip's ui.
/// * `palette` - the colours.
/// * `title` - the title of the window.
/// * `frame` - who draws the window frame ([`crate::title_bar`]).
pub fn window_strip_ui(ui: &mut egui::Ui, palette: &Palette, title: &str, frame: &Frame) {
    strip_ui(ui, palette, title, frame, |_| ());
}

/// A title strip with `controls`, laid out from the right, beside the caption
/// buttons.
fn strip_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    frame: &Frame,
    controls: impl FnOnce(&mut egui::Ui),
) {
    let strip = Rect::from_min_size(
        ui.available_rect_before_wrap().min,
        Vec2::new(ui.available_width(), TITLE_STRIP_HEIGHT),
    );
    // The empty part of the strip moves the window; the controls drawn after
    // it keep their own clicks.
    if app_drawn(frame) {
        craft_window::title_bar::empty_area(ui, strip);
    }
    let (left, right): (&[Button], &[Button]) = match frame {
        Frame::Integrated(captions) => (&captions.layout.left, &captions.layout.right),
        Frame::Native | Frame::Inset(_) => (&[], &[]),
    };
    ui.set_height(TITLE_STRIP_HEIGHT);
    ui.horizontal_centered(|ui| {
        if let Frame::Inset(inset) = frame {
            ui.add_space(inset.leading);
        }
        // Outermost last: the leftmost button is the last of the list.
        let left: Vec<Button> = left.iter().rev().copied().collect();
        caption_buttons(ui, palette, &left);
        // The buttons at the right are laid out first, so a long title is
        // shortened with an ellipsis in the room left, never pushing them
        // out of the window.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let right: Vec<Button> = right.iter().rev().copied().collect();
            caption_buttons(ui, palette, &right);
            if !right.is_empty() {
                ui.add_space(space::LG);
            }
            controls(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(title)
                            .size(text_size::BODY)
                            .color(rgb(palette.m3.on_surface_variant)),
                    )
                    .truncate(),
                );
            });
        });
    });
}

/// Draw the ribbon: the tab strip, and unless collapsed, the open tab's
/// band of grouped commands.
///
/// The right end of the tab strip carries the turn's progress line (the
/// status text, or `Ready`), so it sits beside the commands rather than in
/// the status bar.
///
/// # Arguments
///
/// * `ui` - the ribbon's ui.
/// * `palette` - the colours.
/// * `state` - the open tab and collapsed flag; a tab click opens that tab
///   (and expands a collapsed ribbon), the chevron at the right collapses
///   or expands it.
/// * `app` - the App whose status the strip shows.
///
/// # Returns
///
/// The command clicked this frame, if any.
pub fn ribbon_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut RibbonState,
    app: &App,
) -> Option<RibbonAction> {
    tab_strip(ui, palette, state, app);
    // The band slides open and shut: its height follows the openness, and
    // what does not fit yet is clipped.
    let ctx = ui.ctx().clone();
    let openness = ctx.animate_bool_with_time_and_easing(
        ui.scope_id().with("ribbon_band_open"),
        !state.collapsed,
        motion_time(&ctx),
        standard_easing,
    );
    if openness <= 0.0 {
        return None;
    }
    let tab = TABS.get(state.tab).or_else(|| TABS.first())?;
    let full = BAND_MARGIN.mul_add(2.0, BAND_HEIGHT) + band_bar_room(&ctx);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let (visible, _) = ui.allocate_exact_size(Vec2::new(width, full * openness), Sense::hover());
    let mut band_ui = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(top, Vec2::new(width, full))),
    );
    band_ui.set_clip_rect(visible.intersect(ui.clip_rect()));
    band(&mut band_ui, palette, tab)
}

/// The tab strip with the collapse chevron at its right end, and the turn's
/// progress line to the left of it.
fn tab_strip(ui: &mut egui::Ui, palette: &Palette, state: &mut RibbonState, app: &App) {
    let m3 = &palette.m3;
    let size = Vec2::new(ui.available_width(), TAB_HEIGHT);
    let (strip, _) = ui.allocate_exact_size(size, Sense::hover());
    let font = label_large(ui.ctx());
    let natural: Vec<f32> = TABS
        .iter()
        .map(|tab| {
            text_galley(ui, tab.label, font.clone(), rgb(m3.on_surface))
                .size()
                .x
        })
        .map(|width| TAB_PADDING.mul_add(2.0, width))
        .collect();
    let chevron = crate::material::icon_button::SIZE;
    // The progress line takes the width it needs, up to a share of the strip,
    // so a narrow window keeps most of its room for the tabs.
    let room = ((strip.width() - chevron).max(0.0) * STATUS_LINE_SHARE).max(0.0);
    let status_width = crate::panels::status_bar::status_line_width(ui, app, palette, room);
    let status_rect = Rect::from_min_size(
        egui::pos2(
            strip.right() - chevron - space::MD - status_width,
            strip.top(),
        ),
        Vec2::new(status_width, TAB_HEIGHT),
    );
    // Tabs that do not fit go behind an overflow button, so every tab stays
    // reachable in a narrow window (the integrated frame has no native menu
    // to fall back on).
    let fit = fit_whole(
        &natural,
        state.tab,
        status_rect.left() - space::MD - strip.left(),
        chevron,
    );
    let mut x = strip.left();
    let mut underline = None;
    for (index, width) in fit.shown {
        let Some(tab) = TABS.get(index) else { continue };
        let rect = Rect::from_min_size(egui::pos2(x, strip.top()), Vec2::new(width, TAB_HEIGHT));
        x += width;
        let on = state.tab == index && !state.collapsed;
        let id = ui.scope_id().with(("ribbon_tab", index));
        let response = Tab::new(id, tab.label, on)
            .focus_stroke(Stroke::new(2.0, rgb(m3.secondary)))
            .show_at(ui, rect, |ui, response| {
                let text_width = paint_tab(ui, palette, response, tab.label, on);
                if on {
                    underline = Some((rect.center().x, text_width));
                }
            });
        if response.clicked() {
            state.tab = index;
            state.collapsed = false;
        }
    }
    // The open tab's underline glides to the tab that opens.
    if let Some((centre, width)) = underline {
        let ctx = ui.ctx().clone();
        let time = motion_time(&ctx);
        let id = ui.scope_id().with("ribbon_underline");
        let centre = ctx.animate_value_with_time(id.with("x"), centre, time);
        let width = ctx.animate_value_with_time(id.with("w"), width, time);
        let bar = Rect::from_center_size(
            egui::pos2(centre, strip.bottom() - 1.5),
            Vec2::new(width, 3.0),
        );
        ui.painter().rect_filled(bar, 1.5, rgb(m3.primary));
    }
    if !fit.overflow.is_empty() {
        let more_rect = Rect::from_min_size(
            egui::pos2(x, strip.center().y - chevron / 2.0),
            Vec2::splat(chevron),
        );
        let more = ui
            .scope_builder(egui::UiBuilder::new().max_rect(more_rect), |ui| {
                icon_button(
                    ui,
                    palette,
                    IconButtonKind::Standard,
                    Icon::ChevronRight,
                    MORE_TABS_LABEL,
                    None,
                )
            })
            .inner;
        let picked = egui::Popup::menu(&more)
            .frame(crate::material::menu::menu_frame(palette))
            .show(|ui| {
                let mut picked = None;
                for &index in &fit.overflow {
                    let Some(tab) = TABS.get(index) else { continue };
                    if crate::material::menu::menu_item(ui, palette, None, tab.label, None)
                        .clicked()
                    {
                        picked = Some(index);
                    }
                }
                picked
            })
            .and_then(|inner| inner.inner);
        if let Some(index) = picked {
            state.tab = index;
            state.collapsed = false;
        }
    }
    let chevron_rect = Rect::from_min_size(
        egui::pos2(strip.right() - chevron, strip.center().y - chevron / 2.0),
        Vec2::splat(chevron),
    );
    let (icon, label) = if state.collapsed {
        (Icon::ChevronDown, "Expand the ribbon")
    } else {
        (Icon::ChevronUp, "Collapse the ribbon")
    };
    let toggled = ui
        .scope_builder(egui::UiBuilder::new().max_rect(chevron_rect), |ui| {
            icon_button(ui, palette, IconButtonKind::Standard, icon, label, None).clicked()
        })
        .inner;
    if toggled {
        state.collapsed = !state.collapsed;
    }
    if status_width > 0.0 {
        let status = ui.scope_builder(egui::UiBuilder::new().max_rect(status_rect), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::panels::status_bar::status_line_ui(ui, app, palette);
            });
        });
        status.response.widget_info(|| {
            WidgetInfo::labeled(
                Role::Status,
                true,
                crate::panels::status_bar::STATUS_LINE_LABEL,
            )
        });
    }
}

/// Paint one tab: its state layer and label (in `primary` when it is open).
///
/// # Returns
///
/// The label's width, which the open tab's underline takes.
fn paint_tab(ui: &egui::Ui, palette: &Palette, response: &Response, label: &str, on: bool) -> f32 {
    let m3 = &palette.m3;
    let rect = response.rect;
    let colour = content_colour(
        ui,
        palette,
        if on {
            rgb(m3.primary)
        } else {
            rgb(m3.on_surface_variant)
        },
    );
    paint_state_layer(ui, response, CornerRadius::ZERO, colour);
    let text = text_galley(ui, label, label_large(ui.ctx()), colour);
    let text_width = text.size().x;
    ui.painter()
        .galley(rect.center() - text.size() / 2.0, text, colour);
    text_width
}

/// The open tab's band, as wide as the window: each group's buttons over
/// its caption, groups separated by `outline_variant` dividers.
fn band(ui: &mut egui::Ui, palette: &Palette, tab: &RibbonTab) -> Option<RibbonAction> {
    let m3 = &palette.m3;
    let mut chosen = None;
    egui::Frame::new()
        .fill(rgb(m3.surface_container))
        .corner_radius(CornerRadius::same(crate::metrics::radius::MD))
        .inner_margin(egui::Margin::symmetric(8, BAND_MARGIN as i8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // In a window too narrow for the groups the band scrolls
            // sideways (a plain mouse wheel scrolls it too), so no command
            // is cut off; at full width nothing scrolls. While it scrolls,
            // a solid bar shows that more groups lie past the edge, on a
            // row of its own below the captions rather than over them.
            let bar_room = band_bar_room(ui.ctx());
            if bar_room > 0.0 {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            }
            ui.set_height(BAND_HEIGHT + bar_room);
            ui.style_mut().always_scroll_the_only_direction = true;
            let output = egui::ScrollArea::horizontal()
                .id_salt("ribbon_band_scroll")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (index, group) in tab.groups.iter().enumerate() {
                            if index > 0 {
                                divider(ui, palette);
                            }
                            if let Some(action) = band_group(ui, palette, group) {
                                chosen = Some(action);
                            }
                        }
                    });
                });
            let overflows = output.content_size.x > output.inner_rect.width() + 0.5;
            let ctx = ui.ctx().clone();
            if overflows != (bar_room > 0.0) {
                ctx.data_mut(|d| d.insert_temp(band_overflows_id(), overflows));
                ctx.request_discard("ribbon band overflow changed");
            }
        });
    chosen
}

/// The memory slot holding whether the band's groups overflowed its width
/// last frame.
fn band_overflows_id() -> egui::Id {
    egui::Id::unique("codemason_ribbon_band_overflows")
}

/// The extra height the band takes for its solid scroll bar: the bar's
/// width while the groups overflow the band, else zero.
fn band_bar_room(ctx: &egui::Context) -> f32 {
    let overflows = ctx.data(|d| d.get_temp::<bool>(band_overflows_id()).unwrap_or(false));
    if overflows {
        egui::style::ScrollStyle::solid().allocated_width()
    } else {
        0.0
    }
}

/// A divider between two groups, inset from the band's edges.
fn divider(ui: &mut egui::Ui, palette: &Palette) {
    let width = space::SM.mul_add(2.0, 1.0);
    let rect = ui
        .allocate_exact_size(Vec2::new(width, BAND_HEIGHT), Sense::hover())
        .0;
    ui.painter().vline(
        rect.center().x,
        rect.y_range().shrink(space::SM),
        Stroke::new(1.0, rgb(palette.m3.outline_variant)),
    );
}

/// One group: its buttons in a row, each as wide as its label needs, and
/// its caption centred under them.
fn band_group(ui: &mut egui::Ui, palette: &Palette, group: &RibbonGroup) -> Option<RibbonAction> {
    let m3 = &palette.m3;
    let font = egui::FontId::proportional(text_size::SMALL);
    let label_colour = content_colour(ui, palette, rgb(m3.on_surface));
    let widths: Vec<f32> = group
        .items
        .iter()
        .map(|item| {
            let text = text_galley(ui, item.label, font.clone(), label_colour)
                .size()
                .x;
            space::SM.mul_add(2.0, text).max(BUTTON_MIN_WIDTH)
        })
        .collect();
    let caption_colour = content_colour(ui, palette, rgb(m3.on_surface_variant));
    let caption = text_galley(ui, group.label, font, caption_colour);
    let gaps = widths.len().saturating_sub(1) as f32;
    let row: f32 = space::XS.mul_add(gaps, widths.iter().sum::<f32>());
    let width = row.max(space::SM.mul_add(2.0, caption.size().x));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, BAND_HEIGHT), Sense::hover());
    let mut chosen = None;
    let mut x = rect.center().x - row / 2.0;
    for (item, item_width) in group.items.iter().zip(widths) {
        let button = Rect::from_min_size(
            egui::pos2(x, rect.top()),
            Vec2::new(item_width, BUTTON_HEIGHT),
        );
        x += item_width + space::XS;
        if ribbon_button(ui, palette, item, button).clicked() {
            chosen = Some(item.action);
        }
    }
    let caption_pos = egui::pos2(
        rect.center().x - caption.size().x / 2.0,
        rect.bottom() - caption.size().y,
    );
    ui.painter().galley(caption_pos, caption, caption_colour);
    chosen
}

/// One ribbon command in `rect`: its icon over its label.
fn ribbon_button(ui: &mut egui::Ui, palette: &Palette, item: &RibbonItem, rect: Rect) -> Response {
    let m3 = &palette.m3;
    let id = ui.scope_id().with(("ribbon_button", item.label));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), item.label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let corner = CornerRadius::same(crate::metrics::radius::SM);
    let content = content_colour(ui, palette, rgb(m3.on_surface));
    let icon_colour = content_colour(ui, palette, rgb(m3.primary));
    paint_state_layer(ui, &response, corner, content);
    let glyph = icon_galley(ui, item.icon, BUTTON_ICON, icon_colour);
    let icon_pos = egui::pos2(
        rect.center().x - glyph.size().x / 2.0,
        rect.top() + space::SM,
    );
    let icon_bottom = icon_pos.y + glyph.size().y;
    ui.painter().galley(icon_pos, glyph, icon_colour);
    let text = text_galley(
        ui,
        item.label,
        egui::FontId::proportional(text_size::SMALL),
        content,
    );
    let text_pos = egui::pos2(
        rect.center().x - text.size().x / 2.0,
        icon_bottom + space::XS,
    );
    ui.painter().galley(text_pos, text, content);
    paint_focus_ring(ui, &response, corner, palette);
    // Rest-gated like the sessions pane's row cards and egui's own tooltips:
    // sweeping the pointer across a tab's band must not flash a tooltip under
    // every entry it crosses.
    if rested_for_tooltip(ui.ctx()) {
        plain_tooltip(response, palette, item.tooltip)
    } else {
        response
    }
}

/// File name of the persisted ribbon state inside the codemason config
/// directory.
const RIBBON_FILE: &str = "gui-ribbon.json";

/// What `gui-ribbon.json` holds: whether the ribbon is collapsed.
#[derive(Debug, Serialize, Deserialize)]
struct RibbonFile {
    collapsed: bool,
}

/// The ribbon state file: `<config_dir>/codemason/gui-ribbon.json`.
///
/// # Returns
///
/// `None` when the platform config directory cannot be determined.
#[must_use]
pub fn ribbon_path() -> Option<PathBuf> {
    codemason_config::config::Config::global_config_dir().map(|dir| dir.join(RIBBON_FILE))
}

/// Load the ribbon state saved at `path`.
///
/// # Returns
///
/// The saved collapsed flag, on the Home tab; the default state (expanded)
/// when the file is missing, and with a warning when it cannot be read.
#[must_use]
pub fn load_ribbon(path: &Path) -> RibbonState {
    let collapsed = match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<RibbonFile>(&text) {
            Ok(file) => file.collapsed,
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "invalid ribbon state; using default");
                false
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "cannot read ribbon state; using default");
            false
        }
    };
    RibbonState {
        collapsed,
        ..RibbonState::default()
    }
}

/// Save `state`'s collapsed flag to `path`, creating its directory.
///
/// # Errors
///
/// Returns the I/O or serialization error.
pub fn save_ribbon(path: &Path, state: &RibbonState) -> anyhow::Result<()> {
    use anyhow::Context as _;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(&RibbonFile {
        collapsed: state.collapsed,
    })
    .context("serializing ribbon state")?;
    std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))
}
