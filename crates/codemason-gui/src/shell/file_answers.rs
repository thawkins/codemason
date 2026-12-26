//! What was chosen in a file dialog, or dropped on a window, on its way to the session
//! that asked.
//!
//! While a dialog is open, a person can select another session, close the window
//! that asked, or close its session. So an answer goes to the session that is named
//! in its request, wherever that is by then. It waits while that session cannot take
//! it: while its prompt is out in the external editor, whose text will replace the
//! draft, and while the question whether to trust a folder has no window to be in.
//!
//! Dependencies: `egui`, `codemason-app-core` for the sessions, and
//! [`crate::platform::files`] for the dialogs.

use std::path::PathBuf;

use codemason_app_core::app::{LogLevel, OriginPlace, SessionOrigin};

use super::Shell;
use crate::dialogs::{self, trust_folder};
use crate::panel_windows::WindowKey;
use crate::platform::files::{self, FileIntent};

/// What was chosen in a file dialog, or dropped on a window.
#[derive(Debug)]
pub(super) struct FileAnswer {
    intent: FileIntent,
    asker: SessionOrigin,
    /// At least one.
    paths: Vec<PathBuf>,
    /// Whether the log says that it waits for its session to be shown.
    is_announced: bool,
    /// Whether its folder was found to be outside every permitted root. That reads
    /// the disk, and an answer that waits is looked at in every pass.
    is_outside: bool,
}

impl Shell {
    /// Hand what was chosen in the file dialogs to the sessions that asked, and show
    /// the dialogs that were asked for. The dialogs wake the main window through `ctx`
    /// when they answer. Without attached sources there is no runtime, so the answers
    /// wait. Call it when no session is entered.
    pub(super) fn apply_file_answers(&mut self, ctx: &egui::Context) {
        self.files.bind(ctx);
        // A panel asked for a dialog while drawing (the prompt's `+` menu), so
        // it is queued here, where the window's dialogs live.
        for request in files::take_requested(ctx) {
            self.files.ask(request);
        }
        if self.sources.is_some() {
            for (request, answer) in self.files.take_answers() {
                if let Some(paths) = files::chosen_paths(&mut self.app, answer) {
                    self.file_answers.push(FileAnswer {
                        intent: request.intent,
                        asker: request.asker,
                        paths,
                        is_announced: false,
                        is_outside: false,
                    });
                }
                ctx.request_repaint();
            }
            for answer in std::mem::take(&mut self.file_answers) {
                if let Some(answer) = self.apply_file_answer(ctx, answer) {
                    self.file_answers.push(answer);
                }
            }
        }
        self.files.show_pending_of_windows(&self.app);
    }

    /// Hand the files that were dropped on the window being drawn to its session, which
    /// is current. They wait for the external editor as what was chosen does.
    pub(super) fn queue_dropped_files(&mut self, ctx: &egui::Context) {
        for (intent, path) in files::take_dropped(ctx, &self.app) {
            self.file_answers.push(FileAnswer {
                intent,
                asker: self.app.session_origin(),
                paths: vec![path],
                is_announced: false,
                is_outside: false,
            });
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    /// Do what `answer` asks for.
    ///
    /// # Returns
    ///
    /// The answer, if its session cannot take it yet.
    fn apply_file_answer(
        &mut self,
        ctx: &egui::Context,
        mut answer: FileAnswer,
    ) -> Option<FileAnswer> {
        let FileAnswer {
            intent,
            asker,
            paths,
            is_announced: _,
            is_outside,
        } = &answer;
        let folder = paths.first()?;
        match intent {
            FileIntent::Attach | FileIntent::AttachFiles | FileIntent::AttachFolder => {
                if self.app.is_origin_in_editor(asker) {
                    return Some(answer);
                }
                let act = |app: &mut _| files::attach(app, *intent, paths);
                if self.app.with_origin(asker, act).is_none() {
                    self.log_closed_asker(paths);
                }
            }
            FileIntent::AddRoot => files::add_root(ctx, &mut self.app, folder),
            FileIntent::OpenProject | FileIntent::NewProjectDir => {
                // A folder the launch directory or a configured root already permits
                // needs no trust: run it at once. Only a folder outside every
                // permitted root is asked about, so trusting it adds a root that was
                // not covered when the folder was first looked at.
                if *is_outside || !self.app.session_path_permitted(folder) {
                    answer.is_outside = true;
                    return self.ask_to_trust(ctx, answer);
                }
                let act = |app: &mut _| files::run_trusted(app, *intent, folder);
                if *intent == FileIntent::NewProjectDir {
                    // The new session is in the main window, whoever has asked for it.
                    act(&mut self.app);
                } else if self.app.with_origin(asker, act).is_none() {
                    self.log_closed_asker(paths);
                }
            }
        }
        ctx.request_repaint();
        None
    }

    /// Ask whether to trust the folder of `answer`, in the window that shows the
    /// session which has chosen it.
    ///
    /// # Returns
    ///
    /// The answer, if no window shows that session, or another dialog is open. It is
    /// asked later then.
    fn ask_to_trust(&mut self, ctx: &egui::Context, mut answer: FileAnswer) -> Option<FileAnswer> {
        let folder = answer.paths.first()?;
        let home = match self.app.place_of_origin(&answer.asker) {
            OriginPlace::Closed => {
                self.log_closed_asker(&answer.paths);
                return None;
            }
            OriginPlace::Parked => {
                if !std::mem::replace(&mut answer.is_announced, true) {
                    let title = self.app.title_of_origin(&answer.asker);
                    let line = format!(
                        "[files] \"{title}\" asks whether to trust the folder {}. \
                         Select that session to answer.",
                        folder.display()
                    );
                    self.app.push_log(LogLevel::Warn, line, None);
                }
                return Some(answer);
            }
            OriginPlace::Main => None,
            OriginPlace::Window(id) => Some(WindowKey::Session(id)),
        };
        let is_there = home.as_ref().is_none_or(|key| self.is_there(key));
        if !is_there || dialogs::blocks_other_windows(ctx, &self.app) {
            return Some(answer);
        }
        trust_folder::open(ctx, folder, answer.intent);
        if let Some(key) = home {
            self.windows.call_for(ctx, &key);
            self.windows.follow_raised(ctx);
            // It is called for already, so nothing else comes to the front.
            self.blocked_windows = true;
            self.open_dialog_home(ctx, &key);
        }
        ctx.request_repaint();
        None
    }

    /// Say in the log that nothing was done with `paths`.
    fn log_closed_asker(&mut self, paths: &[PathBuf]) {
        let paths: Vec<String> = paths.iter().map(|it| it.display().to_string()).collect();
        let paths = paths.join(", ");
        self.app.push_log(
            LogLevel::Warn,
            format!("[files] the session that asked was closed, so nothing was done with: {paths}"),
            None,
        );
    }
}
