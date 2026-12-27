//! Quitting while workflows have windows of their own.
//!
//! With only the main tab having unsaved changes, or a save or start that runs, it is
//! asked about them there ([`Next::Quit`]), as without any windows. In every other
//! case the quit is one of the whole app: it waits until no save and no start runs,
//! then asks one question about all unsaved changes ([`QuitWorkflows`]), and then the
//! quit confirmation follows.
//!
//! While one of the two is open no workflow asks anything. Its own question is set
//! aside, and is asked again when the app goes on after all ([`App::stop_quit`]).
//!
//! A save or start that fails ends the quit, once all others are done. Each workflow
//! that failed shows its reason or its question. After `Save all` the first of them
//! comes to the front with the keyboard, as the person has just asked for that, and the
//! others call for attention. After a quit that waited all of them only call for
//! attention: the person can be typing.
//!
//! What a quit asks after it has waited comes up by itself. It is asked where the person
//! has quit ([`App::take_dialog_opener`]).
//!
//! Dependencies: `workflow_editor.rs` and `workflow_windows.rs`.

use super::App;
use super::dialog_opener::DialogOpener;
use super::workflow_editor::Next;
use super::workflow_windows::WorkflowId;

/// The question about all workflows with unsaved changes, before quitting. Answer it
/// with [`App::answer_quit_workflows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuitWorkflows {
    /// Their names, the main tab first, then in the order of the windows.
    pub names: Vec<String>,
    /// Whether they are being saved. It takes no other answer meanwhile.
    pub is_saving: bool,
    /// Which question this is. It differs each time one is asked.
    pub number: u64,
}

/// An answer to [`QuitWorkflows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitWorkflowsAnswer {
    /// Save each of them, then go on.
    SaveAll,
    /// Go on without saving.
    DiscardAll,
    /// Do not quit.
    Cancel,
}

/// How far a quit is that concerns more than the main tab. Neither the question of
/// the main tab alone nor the quit confirmation is part of it.
#[derive(Debug, Default)]
pub(super) enum Quitting {
    /// There is none.
    #[default]
    No,
    /// It goes on once no save and no start runs. The person has quit in this window.
    Waiting(DialogOpener),
    /// It asks, or saves what it has asked about.
    Asking {
        question: QuitWorkflows,
        /// The workflows that `question` names. An answer counts for no other.
        named: Vec<WorkflowId>,
    },
}

impl App {
    /// The question about all workflows with unsaved changes that is open, if any.
    /// The quit confirmation follows it.
    #[must_use]
    pub const fn quit_workflows(&self) -> Option<&QuitWorkflows> {
        match &self.quitting {
            Quitting::Asking { question, .. } => Some(question),
            Quitting::No | Quitting::Waiting(_) => None,
        }
    }

    /// Whether a quit goes on only once a workflow is saved or its run is started. No
    /// dialog is open meanwhile, so a frontend has to say it.
    #[must_use]
    pub const fn is_quit_waiting(&self) -> bool {
        matches!(self.quitting, Quitting::Waiting(_))
    }

    /// Answer [`Self::quit_workflows`]. Ignored without that question, and while the
    /// workflows are being saved.
    ///
    /// When a save fails, or a file has changed on disk, the app goes on. What was
    /// saved stays so, and each workflow that was not shows
    /// [`WorkflowEditor::error`](super::workflow_editor::WorkflowEditor::error) or its
    /// question. The first of them, with the main tab before the windows, comes to the
    /// front with the keyboard. The others call for attention.
    ///
    /// # Arguments
    ///
    /// * `answer` - what the person chose.
    pub fn answer_quit_workflows(&mut self, answer: QuitWorkflowsAnswer) {
        let Quitting::Asking { question, named } = &mut self.quitting else {
            return;
        };
        if question.is_saving {
            return;
        }
        let named = named.clone();
        match answer {
            QuitWorkflowsAnswer::Cancel => self.stop_quit(),
            QuitWorkflowsAnswer::DiscardAll => {
                self.with_every_workflow(|app| {
                    if named.contains(&app.workflow_id()) {
                        app.workflow_editor.agree_to_discard();
                    }
                });
                self.go_on_to_quit();
            }
            QuitWorkflowsAnswer::SaveAll => {
                question.is_saving = true;
                self.with_every_workflow(|app| {
                    app.workflow_editor.take_failure();
                    if !named.contains(&app.workflow_id()) {
                        return;
                    }
                    app.save_workflow();
                    if !app.workflow_editor.is_committed() {
                        // Such as for an unfinished field.
                        app.workflow_editor.note_failed_save();
                    }
                });
                self.go_on_with_quit();
            }
        }
    }

    /// Ask what has to be asked before the quit confirmation, or open that, because a
    /// person has just done something for it. Waits first for the saves and starts
    /// that run. Does nothing while the workflows are being saved for a quit.
    pub(super) fn ask_to_quit(&mut self) {
        self.ask_to_quit_with(Self::ask_to_leave_workflow);
    }

    /// [`Self::ask_to_quit`], where `leave` asks the main tab when only that has to be
    /// asked about.
    fn ask_to_quit_with(&mut self, leave: fn(&mut Self, Next)) {
        if self.quit_workflows().is_some_and(|it| it.is_saving) {
            return;
        }
        let concerns_window = self
            .every_workflow()
            .filter(|it| it.has_window())
            .any(|it| it.editor.is_committed() || it.editor.has_unsaved_changes());
        if !concerns_window {
            self.stop_quit();
            self.with_main_workflow(|app| leave(app, Next::Quit));
            return;
        }
        // The main tab can have been asked alone before.
        self.with_every_workflow(|app| app.workflow_editor.withdraw_quit());
        if self.every_workflow().any(|it| it.editor.is_committed()) {
            self.wait_to_quit();
            return;
        }
        let (mut names, mut named) = (Vec::new(), Vec::new());
        self.with_every_workflow(|app| {
            app.set_workflow_aside_to_quit();
            if let Some(name) = app.workflow_editor.unsaved_name() {
                names.push(name.to_string());
                named.push(app.workflow_id());
            }
        });
        self.quit_questions += 1;
        let question = QuitWorkflows {
            names,
            is_saving: false,
            number: self.quit_questions,
        };
        self.quitting = Quitting::Asking { question, named };
    }

    /// Go on with the quit once no save and no start runs. The person has quit in the
    /// window of the current session.
    pub(super) fn wait_to_quit(&mut self) {
        if !self.is_quit_waiting() {
            self.with_every_workflow(|app| {
                app.workflow_editor.take_failure();
            });
        }
        self.quitting = Quitting::Waiting(self.quit_opener());
    }

    /// Open the quit confirmation, and nothing else: what could ask something of its
    /// own is dropped or set aside. When somewhere else something has to be asked
    /// first, that is done instead.
    pub(super) fn go_on_to_quit(&mut self) {
        if self.must_ask_to_quit() {
            self.ask_to_quit();
            return;
        }
        self.with_every_workflow(Self::set_workflow_aside_to_quit);
        self.quitting = Quitting::No;
        self.open_quit_confirmation();
    }

    /// Whether a workflow has a save or a start that runs, or changes that the person
    /// has not agreed to lose.
    pub(super) fn must_ask_to_quit(&self) -> bool {
        self.every_workflow().any(|it| it.editor.must_ask_to_quit())
    }

    /// Take the next step of a quit that waited for saves and starts, if they are
    /// done. Called at the end of the housekeeping pass, which adopts them.
    pub(super) fn go_on_with_quit(&mut self) {
        // While it saves, the dialog is open and has its place.
        let (is_waiting, opener) = match &self.quitting {
            Quitting::No => (false, None),
            Quitting::Waiting(opener) => (true, Some(opener.clone())),
            Quitting::Asking { question, .. } => (question.is_saving, None),
        };
        if !is_waiting || self.has_committed_workflow_work() {
            return;
        }
        let was_just_asked = opener.is_none();
        let mut has_failed = false;
        self.with_every_workflow(|app| {
            if app.workflow_editor.take_failure() {
                app.workflow_editor.show();
                if was_just_asked && !has_failed {
                    app.workflow_editor.asked_for = true;
                }
                has_failed = true;
            }
        });
        if has_failed {
            self.stop_quit();
        } else {
            // It does not save any more.
            self.quitting = Quitting::Waiting(self.quit_opener());
            // Something can have been typed since. The question comes up by itself, so
            // it does not take the keyboard.
            self.ask_to_quit_with(Self::leave_workflow);
            if opener.is_some() && self.has_app_dialog() {
                self.session_windows.dialog_opener = opener;
            }
        }
    }

    /// The app goes on after all: close what asks about quitting, forget what was
    /// agreed to be lost by it, and ask again what every workflow asked before.
    pub(super) fn stop_quit(&mut self) {
        // Also a second question can follow `DiscardAll`.
        let had_agreed = self.quit_confirm_open || !matches!(self.quitting, Quitting::No);
        self.quit_confirm_open = false;
        self.quit_confirm_selected = crate::app::QUIT_CONFIRM_CANCEL;
        self.quitting = Quitting::No;
        self.with_every_workflow(|app| {
            app.workflow_editor.ask_again_after_quit(had_agreed);
        });
    }
}
