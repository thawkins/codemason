//! Going from the session map to a session or a workflow run: which one is asked for,
//! and which session shows what waits.
//!
//! The map only asks. The frontend goes there once the map is drawn
//! ([`App::take_reveal_request`], [`App::take_run_reveal_request`]), as it alone knows
//! which window shows what. Nothing here answers, approves or acknowledges anything; only
//! [`App::request_loop_resume`] asks for more than to be shown something.
//!
//! Dependencies: the parent module for the map's state, and the App's open sessions.

use std::time::Instant;

use super::{ClockKey, Reveal, SessionMapState, Snapshot, Waiting};
use crate::app::{App, SessionView};

/// Whether `view` holds a permission request or a question of session `id`.
fn holds_question_of(view: &SessionView, id: &str) -> bool {
    super::asking_sessions(view).any(|asking| asking == id)
}

impl SessionMapState {
    /// Remembers since when all that waits in `map` does, which is read now.
    pub(super) fn keep_wait_starts(&mut self, map: &Snapshot) {
        let starts = map.waiting.iter().filter_map(|wait| {
            let key = ClockKey::from(wait);
            let (_, since) = self.clock.get(&key)?;
            Some((key, *since))
        });
        self.wait_starts = starts.collect();
    }

    /// Tells `wait` apart from all others, also from an earlier one of the same session.
    fn identity(&self, wait: &Waiting) -> (ClockKey, Option<Instant>) {
        let key = ClockKey::from(wait);
        let since = self.wait_starts.get(&key).copied();
        (key, since)
    }
}

impl App {
    /// Asks the frontend to show session `session_id`, wherever it is shown. The
    /// last one asked for counts.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the full id of the session, open or stored.
    pub fn request_reveal(&mut self, session_id: &str) {
        self.session_map.reveal = Some(Reveal::Session(session_id.to_string()));
    }

    /// Asks the frontend to show a workflow run, wherever it is shown. The last one
    /// asked for counts, session or run.
    ///
    /// # Arguments
    ///
    /// * `run_id` - the full id of the run.
    pub fn request_run_reveal(&mut self, run_id: &str) {
        self.session_map.reveal = Some(Reveal::WorkflowRun(run_id.to_string()));
    }

    /// Takes the session that was asked for with [`Self::request_reveal`].
    ///
    /// # Returns
    ///
    /// Its full id, once.
    pub fn take_reveal_request(&mut self) -> Option<String> {
        let reveal = &mut self.session_map.reveal;
        match reveal.take_if(|it| matches!(it, Reveal::Session(_)))? {
            Reveal::Session(id) => Some(id),
            Reveal::Loop(_) | Reveal::WorkflowRun(_) => None,
        }
    }

    /// Takes the workflow run that was asked for with [`Self::request_run_reveal`].
    ///
    /// # Returns
    ///
    /// Its full id, once.
    pub fn take_run_reveal_request(&mut self) -> Option<String> {
        let reveal = &mut self.session_map.reveal;
        match reveal.take_if(|it| matches!(it, Reveal::WorkflowRun(_)))? {
            Reveal::WorkflowRun(id) => Some(id),
            Reveal::Loop(_) | Reveal::Session(_) => None,
        }
    }

    /// Asks the frontend to show session `session_id` and then to go on with its loop,
    /// which is for [`Self::resume_shown_loop`]. The last one asked for counts.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the full id of the session, open or stored.
    pub fn request_loop_resume(&mut self, session_id: &str) {
        self.session_map.reveal = Some(Reveal::Loop(session_id.to_string()));
    }

    /// Takes the session that was asked for with [`Self::request_loop_resume`].
    ///
    /// # Returns
    ///
    /// Its full id, once.
    pub fn take_loop_resume_request(&mut self) -> Option<String> {
        let reveal = &mut self.session_map.reveal;
        match reveal.take_if(|it| matches!(it, Reveal::Loop(_)))? {
            Reveal::Loop(id) => Some(id),
            Reveal::Session(_) | Reveal::WorkflowRun(_) => None,
        }
    }

    /// The open session in whose view the question of `id` can be answered.
    ///
    /// # Arguments
    ///
    /// * `id` - a session, or the session of a sub-agent or a teammate.
    ///
    /// # Returns
    ///
    /// The session that holds its question; without one `id` itself when it is open,
    /// else the open session that it works for; `id` itself when there is none.
    #[must_use]
    pub fn answering_session(&self, id: &str) -> String {
        let mut views = std::iter::once(&self.session).chain(self.background.iter());
        let holder = views
            .find(|view| holds_question_of(view, id))
            .and_then(|view| view.session_id.clone());
        if let Some(holder) = holder {
            return holder;
        }
        if self.is_open_session(id) {
            return id.to_string();
        }
        self.subagent_open_ancestor(id)
            .or_else(|| self.session_with_member(id))
            .unwrap_or_else(|| id.to_string())
    }

    /// Asks the frontend to show what waits next on the map as last read: the longest
    /// wait first, then the one after the last one this went to, and the first again
    /// after the last. When that one waits no more, it goes on where it was.
    pub fn reveal_next_waiting(&mut self) {
        let Some(map) = self.session_map.snapshot.clone() else {
            return;
        };
        let waiting = &map.waiting;
        let mut ids: Vec<_> = (waiting.iter())
            .map(|wait| self.session_map.identity(wait))
            .collect();
        let place = |gone: &(ClockKey, Option<Instant>)| ids.iter().position(|it| it == gone);
        // What waited before the last one is before the next one too, but not what was
        // answered and asks again: that waits since then.
        let last = self.session_map.gone_to.iter().rev().find_map(place);
        let next = last.map_or(0, |at| (at + 1) % waiting.len());
        let Some(wait) = waiting.get(next) else {
            return;
        };
        ids.truncate(next + 1);
        self.session_map.gone_to = ids;
        match wait {
            Waiting::WorkflowRun { run_id, .. } => self.request_run_reveal(run_id),
            Waiting::Session { .. }
            | Waiting::SpecRun { .. }
            | Waiting::LoopEnd { .. }
            | Waiting::LoopPaused { .. }
            | Waiting::Request { .. } => {
                let session = self.answering_session(wait.session_id());
                self.request_reveal(&session);
            }
        }
    }

    /// The open session that shows the team in which the session `id` works.
    fn session_with_member(&self, id: &str) -> Option<String> {
        let mut views = std::iter::once(&self.session).chain(self.background.iter());
        let has_member = |view: &&SessionView| {
            let mut members = view.team_members.iter();
            members.any(|member| member.session_id.as_deref() == Some(id))
        };
        views.find(has_member)?.session_id.clone()
    }
}
