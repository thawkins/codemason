//! The Workflow tab: which side of it is shown, who asked for it, and what its
//! title says while something in it waits.
//!
//! The two sides are the workflow editor ([`super::workflow_editor`]) and the
//! live view of a run ([`crate::workflow_pane`]). A frontend asks
//! [`App::take_workflow_tab_request`] whether to bring the tab to the front, and
//! tells [`App::note_workflow_tab_front`] whether it is there: a side that
//! nobody sees reads nothing. [`App::take_transcript_request`] is the way back to
//! the transcript, beside which the tab is.
//!
//! Dependencies: the state of the two sides.

use super::App;
use crate::workflow_pane::WorkflowSide;

/// That the transcript is to come to the front, because a person has opened or
/// selected a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptRequest {
    /// Whether the prompt gets the keyboard in any case, because the person has
    /// just asked for the session. One that is made in the background can be
    /// ready when they already type in the workflow, and the rest of a word and
    /// Enter must not become a prompt.
    pub gets_keyboard: bool,
}

/// That the Workflow tab is to come to the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowTabRequest {
    /// Whether it gets the keyboard, because a person has just asked for it.
    /// They can be busy elsewhere when something comes up by itself.
    pub gets_keyboard: bool,
}

impl App {
    /// Take the request to bring the transcript to the front, if there is one: a
    /// person has opened or selected a session, and wants to see it.
    ///
    /// # Returns
    ///
    /// The request, once.
    pub fn take_transcript_request(&mut self) -> Option<TranscriptRequest> {
        self.transcript_request.take()
    }

    /// Whether a person waits for the transcript: there is a request that gives the
    /// keyboard to the prompt, and nobody has taken it.
    ///
    /// # Returns
    ///
    /// `true` until [`Self::take_transcript_request`].
    #[must_use]
    pub fn is_transcript_wanted(&self) -> bool {
        self.transcript_request
            .is_some_and(|request| request.gets_keyboard)
    }

    /// Whether a person waits for the Workflow tab: they have asked for it, and
    /// nobody has taken the request.
    ///
    /// # Returns
    ///
    /// `true` until [`Self::take_workflow_tab_request`].
    #[must_use]
    pub fn is_workflow_tab_wanted(&self) -> bool {
        let (editor, pane) = (&self.workflow_editor, &self.workflow_pane);
        (editor.raise && editor.asked_for) || (pane.raise && pane.asked_for)
    }

    /// Take the request to bring the Workflow tab to the front, if there is one,
    /// and choose the side that it is about.
    ///
    /// # Returns
    ///
    /// The request, once.
    pub fn take_workflow_tab_request(&mut self) -> Option<WorkflowTabRequest> {
        let (editor, pane) = (&mut self.workflow_editor, &mut self.workflow_pane);
        let edit = std::mem::take(&mut editor.raise);
        let run = std::mem::take(&mut pane.raise);
        let asked_to_edit = std::mem::take(&mut editor.asked_for);
        let asked_to_run = std::mem::take(&mut pane.asked_for);
        // Opening a run clears a request of the editor, so with both of them the
        // editor's is the later one.
        let (side, gets_keyboard) = if edit {
            (WorkflowSide::Edit, asked_to_edit)
        } else if run {
            (WorkflowSide::Run, asked_to_run)
        } else {
            return None;
        };
        self.workflow_side = side;
        Some(WorkflowTabRequest { gets_keyboard })
    }

    /// Say whether the Workflow tab can be seen. Call it in every frame, after
    /// the side was chosen. What has just come into view is read.
    ///
    /// # Arguments
    ///
    /// * `is_front` - whether the tab is in front, wherever it is.
    pub fn note_workflow_tab_front(&mut self, is_front: bool) {
        let (shows_editor, shows_run) = match self.workflow_side {
            WorkflowSide::Edit => (is_front, false),
            WorkflowSide::Run => (false, is_front),
        };
        if std::mem::replace(&mut self.workflow_pane.shown, shows_run) != shows_run && shows_run {
            self.refresh_workflow_pane();
        }
        self.note_workflow_editor_shown(shows_editor);
    }

    /// What the title of the Workflow tab says in addition, because something in
    /// it waits for a person who may not see it.
    ///
    /// # Returns
    ///
    /// A few words, or `None` when nothing waits.
    #[must_use]
    pub fn workflow_tab_notice(&self) -> Option<&'static str> {
        let editor = &self.workflow_editor;
        let pane = &self.workflow_pane;
        let run = pane.run.as_ref().filter(|_| pane.shown);
        let run_on_screen = run.map(|view| &view.report.run.run_session_id);
        let is_unseen = |(run, _): &(String, String)| Some(run) != run_on_screen;
        if editor.question.is_some() && !editor.shown {
            Some("answer needed")
        } else if self.workflow_approvals.iter().any(is_unseen) {
            Some("approval waiting")
        } else if editor.error.is_some() && !editor.shown {
            Some("error")
        } else {
            None
        }
    }
}
