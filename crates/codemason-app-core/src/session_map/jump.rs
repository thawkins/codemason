//! Going from the session map to a session: which one is asked for, and which one
//! shows what waits.
//!
//! The map only asks. The frontend goes there once the map is drawn
//! ([`App::take_reveal_request`]), as it alone knows which window shows a session.
//! Nothing here answers, resumes or acknowledges anything.
//!
//! Dependencies: the parent module for the map's state, and the App's open sessions.

use super::{ClockKey, Waiting};
use crate::app::{App, SessionView};

/// Whether `view` holds a permission request or a question of session `id`.
fn holds_question_of(view: &SessionView, id: &str) -> bool {
    super::asking_sessions(view).any(|asking| asking == id)
}

impl App {
    /// Asks the frontend to show session `session_id`, wherever it is shown. The
    /// last one asked for counts.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the full id of the session, open or stored.
    pub fn request_reveal(&mut self, session_id: &str) {
        self.session_map.reveal = Some(session_id.to_string());
    }

    /// Takes the session that was asked for with [`Self::request_reveal`].
    ///
    /// # Returns
    ///
    /// Its full id, once.
    pub fn take_reveal_request(&mut self) -> Option<String> {
        self.session_map.reveal.take()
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
        let place = |gone: &Waiting| {
            let key = ClockKey::from(gone);
            waiting.iter().position(|it| ClockKey::from(it) == key)
        };
        // What waited before the last one is before the next one too.
        let last = self.session_map.gone_to.iter().rev().find_map(place);
        let next = last.map_or(0, |at| (at + 1) % waiting.len());
        let Some(wait) = waiting.get(next) else {
            return;
        };
        self.session_map.gone_to = waiting[..=next].to_vec();
        let session = self.answering_session(wait.session_id());
        self.request_reveal(&session);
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
