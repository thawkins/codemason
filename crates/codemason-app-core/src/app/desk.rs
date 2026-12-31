//! The dialog of the `DESK` switch and `/desk`: which windows models may look at.
//!
//! Only [`App::turn_desk_on`] turns the switch on, and only the dialog's button calls
//! it: a command, a key, a chip or a loop can open the dialog but not more. Turning it
//! off works from anywhere and ends the sharing.
//!
//! The dialog of the desktop, where the person chooses a window, and the pictures are
//! waited for in tasks, whose results [`App::poll_desk`] takes over.
//!
//! Dependencies: `codemason_agent::desk` (the shared windows),
//! `codemason_config::desk` (the switch) and the proof in the storage.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use codemason_agent::desk::{SharedWindow, desk, is_supported};
use codemason_config::desk::{self as switch, DeskConfig, Started};

use super::{App, LogLevel};

/// The title of the notice about a saved switch that nobody turned on.
const UNPROVEN_TITLE: &str = " DESK is off ";

/// Its text.
const UNPROVEN: &str = "The config file says that DESK is on, but this app did not write that. \
                        Models cannot look at windows. To allow it, turn DESK on again.";

/// Why there is no dialog.
const UNSUPPORTED: &str = "Sharing windows with models works on Linux only.";

/// What `/desk help` shows.
const HELP: &str = "From: /desk help\n\n## /desk - let models look at windows\n\n\
                    | Form | What it does |\n|---|---|\n\
                    | `/desk` | Show whether DESK is on, and the shared windows |\n\
                    | `/desk on` | Open the dialog, where you can turn it on |\n\
                    | `/desk windows` | Open the dialog, where you choose the windows |\n\
                    | `/desk off` | Turn it off and stop sharing every window |\n\
                    | `/desk help` | Show this help |\n";

/// The picture of a window in the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskPicture {
    /// A PNG, and a number that no other picture has.
    Png(u64, Arc<[u8]>),
    /// There is nothing to see, as with a minimized window.
    Nothing,
}

/// A shared window as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskWindow {
    /// Its number.
    pub id: u32,
    /// The name that models use.
    pub name: String,
    /// How it looked when it was added or the dialog was opened. `None` until then.
    pub picture: Option<DeskPicture>,
}

/// What the open dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskView {
    /// Whether `DESK` is on.
    pub is_on: bool,
    /// Whether the person is choosing a window in the dialog of the desktop.
    pub is_choosing: bool,
    /// The shared windows.
    pub windows: Vec<DeskWindow>,
    /// What went wrong last.
    pub problem: Option<String>,
}

/// What a task has found out.
enum Found {
    /// The dialog of the desktop is closed.
    Chosen(anyhow::Result<Option<SharedWindow>>),
    /// How a window looks.
    Picture(u32, Option<Vec<u8>>),
}

/// What the App keeps for the dialog.
#[derive(Default)]
pub(super) struct DeskDialog {
    is_open: bool,
    is_choosing: bool,
    problem: Option<String>,
    pictures: HashMap<u32, DeskPicture>,
    /// How many pictures there have been.
    count: u64,
    found: Arc<Mutex<Vec<Found>>>,
    /// Set by tests, which run on every system.
    is_supported: Option<bool>,
}

impl App {
    /// Whether windows can be shared on this system.
    #[must_use]
    pub fn is_desk_supported(&self) -> bool {
        self.desk_dialog.is_supported.unwrap_or(is_supported())
    }

    /// Has the app think that this system can, or cannot, share windows.
    #[doc(hidden)]
    pub fn set_desk_supported(&mut self, is_supported: bool) {
        self.desk_dialog.is_supported = Some(is_supported);
    }

    /// Take over the saved switch when the app starts. One that this app did not
    /// save counts as off; the person is told once, and it is removed.
    ///
    /// # Arguments
    ///
    /// * `saved` - `desk` of the loaded config.
    pub fn start_desk(&mut self, saved: &DeskConfig) {
        let is_proven = saved.on && self.storage.is_desk_proof(&saved.proof);
        match switch::start(saved, is_proven) {
            Started::On | Started::Off => {}
            Started::Unproven => {
                self.push_log_no_agent(LogLevel::Warn, UNPROVEN.to_string());
                self.open_notice(UNPROVEN_TITLE, UNPROVEN.to_string(), None);
                if let Err(error) = switch::turn_off() {
                    tracing::warn!(%error, "the unproven DESK switch stays in the config");
                }
            }
        }
    }

    /// Open the dialog, or say why there is none. It turns nothing on.
    pub fn open_desk(&mut self) {
        if !self.is_desk_supported() {
            self.append_assistant_text(&format!("From: /desk\n\n{UNSUPPORTED}\n"));
            self.status = crate::status_text::desk("not available");
            return;
        }
        if self.desk_dialog.is_open {
            return;
        }
        self.desk_dialog.is_open = true;
        self.desk_dialog.problem = None;
        for window in desk().windows() {
            self.picture_desk_window(window);
        }
    }

    /// Close the dialog. The windows stay shared.
    pub fn close_desk(&mut self) {
        self.desk_dialog.is_open = false;
        self.desk_dialog.pictures.clear();
    }

    /// Whether the dialog is open.
    #[must_use]
    pub const fn is_desk_open(&self) -> bool {
        self.desk_dialog.is_open
    }

    /// What the dialog shows, or `None` while it is closed.
    #[must_use]
    pub fn desk_view(&self) -> Option<DeskView> {
        let dialog = &self.desk_dialog;
        let window = |it: SharedWindow| DeskWindow {
            picture: dialog.pictures.get(&it.id).cloned(),
            id: it.id,
            name: it.name,
        };
        dialog.is_open.then(|| DeskView {
            is_on: switch::is_on(),
            is_choosing: dialog.is_choosing,
            windows: desk().windows().into_iter().map(window).collect(),
            problem: dialog.problem.clone(),
        })
    }

    /// Turn `DESK` on. Call it only for a person's press on the dialog's button; it
    /// does nothing while the dialog is closed.
    pub fn turn_desk_on(&mut self) {
        if !self.desk_dialog.is_open {
            return;
        }
        let saved = match self.storage.new_desk_proof() {
            Ok(Some(proof)) => switch::turn_on(&proof),
            Ok(None) => Err(anyhow::anyhow!("there is no key to sign it with")),
            Err(error) => Err(error),
        };
        self.desk_dialog.problem = saved.err().map(|error| {
            switch::turn_on_for_now();
            tracing::warn!(%error, "the DESK switch was not saved");
            format!("DESK is on until the app ends. It could not be saved: {error:#}")
        });
        self.push_log_no_agent(LogLevel::Warn, "DESK is on".to_string());
        self.status = crate::status_text::desk("on");
    }

    /// Turn `DESK` off, from anywhere, and stop sharing every window.
    pub fn turn_desk_off(&mut self) {
        // The switch first: a window that is being chosen now is then not kept.
        let saved = switch::turn_off();
        let forgotten = self.storage.forget_desk_proof();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn(desk().stop_all())),
            Err(error) => tracing::error!(%error, "shared windows could not be stopped"),
        }
        self.desk_dialog.pictures.clear();
        // Either of the two is enough to keep it off at the next start.
        self.desk_dialog.problem = match (saved, forgotten) {
            (Err(error), Err(_)) => Some(format!(
                "DESK is off, but that could not be saved: {error:#}. It is on again when \
                 the app starts."
            )),
            (Ok(()) | Err(_), Ok(())) | (Ok(()), Err(_)) => None,
        };
        self.push_log_no_agent(LogLevel::Info, "DESK is off".to_string());
        self.status = crate::status_text::desk("off");
    }

    /// Let the person choose one more window in the dialog of the desktop. The app
    /// stays usable meanwhile.
    pub fn add_desk_window(&mut self) {
        if !switch::is_on() || self.desk_dialog.is_choosing {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("a window was to be shared outside the runtime");
            return;
        };
        self.desk_dialog.is_choosing = true;
        self.desk_dialog.problem = None;
        let found = Arc::clone(&self.desk_dialog.found);
        runtime.spawn(async move {
            let mut chosen = desk().add().await;
            if let Ok(Some(window)) = &chosen
                && !switch::is_on()
            {
                desk().stop(window.id).await;
                chosen = Ok(None);
            }
            push(&found, Found::Chosen(chosen));
        });
    }

    /// Give a shared window another name. One that is taken gets a number behind it.
    ///
    /// # Returns
    ///
    /// `false` when the name cannot be used, or the window is gone.
    pub fn rename_desk_window(&mut self, id: u32, name: &str) -> bool {
        desk().rename(id, name)
    }

    /// Stop sharing a window.
    pub fn stop_desk_window(&mut self, id: u32) {
        self.desk_dialog.pictures.remove(&id);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("a window was to be stopped outside the runtime");
            return;
        };
        runtime.spawn(desk().stop(id));
    }

    /// Take over what the tasks of the dialog have found out. Called from
    /// housekeeping.
    pub fn poll_desk(&mut self) {
        let found = std::mem::take(
            &mut *self
                .desk_dialog
                .found
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for found in found {
            match found {
                Found::Chosen(chosen) => {
                    self.desk_dialog.is_choosing = false;
                    match chosen {
                        Ok(Some(window)) => self.picture_desk_window(window),
                        Ok(None) => {}
                        Err(error) => {
                            let problem = format!("The window cannot be shared: {error:#}");
                            self.push_log_no_agent(LogLevel::Error, problem.clone());
                            self.desk_dialog.problem = Some(problem);
                        }
                    }
                }
                // One that comes after the dialog was closed is not kept.
                Found::Picture(id, png) => {
                    if self.desk_dialog.is_open {
                        self.desk_dialog.count += 1;
                        let number = self.desk_dialog.count;
                        let picture = png.map_or(DeskPicture::Nothing, |png| {
                            DeskPicture::Png(number, png.into())
                        });
                        self.desk_dialog.pictures.insert(id, picture);
                    }
                }
            }
        }
    }

    /// Get a picture of `window` for the dialog.
    fn picture_desk_window(&self, window: SharedWindow) {
        if !self.desk_dialog.is_open {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let found = Arc::clone(&self.desk_dialog.found);
        runtime.spawn(async move {
            let png = desk().look(&window.name).await.unwrap_or_else(|error| {
                tracing::debug!(%error, "no picture of a shared window for the dialog");
                None
            });
            push(&found, Found::Picture(window.id, png));
        });
    }

    /// Run `/desk <args>`.
    pub(super) async fn handle_desk_command(&mut self, args: &str) {
        let sub = args.split_whitespace().next().unwrap_or_default();
        match sub.to_lowercase().as_str() {
            "on" | "windows" => self.open_desk(),
            "off" => {
                self.turn_desk_off();
                // Also awaited here, so that the answer is true.
                desk().stop_all().await;
                let problem = self.desk_dialog.problem.clone();
                let text = problem
                    .unwrap_or_else(|| "DESK is off. No window is shared with models.".to_string());
                self.append_assistant_text(&format!("From: /desk off\n\n{text}\n"));
            }
            "" | "status" => {
                let mut text = String::from("From: /desk\n\n");
                if switch::is_on() {
                    text.push_str("DESK is on: models can look at the windows you share.\n\n");
                    let windows = desk().windows();
                    if windows.is_empty() {
                        text.push_str("No window is shared. `/desk windows` opens the dialog.\n");
                    }
                    for window in windows {
                        text.push_str(&format!("- {}\n", window.name));
                    }
                    self.status = crate::status_text::desk("on");
                } else {
                    text.push_str("DESK is off: models cannot look at windows.\n");
                    self.status = crate::status_text::desk("off");
                }
                self.append_assistant_text(&text);
            }
            "help" | "--help" | "-h" => {
                self.append_assistant_text(HELP);
                self.status = crate::status_text::desk("help");
            }
            other => {
                self.append_assistant_text(&format!(
                    "From: /desk\n\nUnknown subcommand `{other}`. \
                     Usage: `/desk [on|off|windows|status|help]`"
                ));
                self.status = crate::status_text::desk("usage");
            }
        }
    }
}

/// Leave `found` for [`App::poll_desk`].
fn push(list: &Mutex<Vec<Found>>, found: Found) {
    list.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(found);
}
