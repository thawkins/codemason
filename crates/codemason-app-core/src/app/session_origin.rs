//! Which session asked for something that a frontend does meanwhile: a file dialog,
//! or the external editor.
//!
//! The answer goes to that session, whatever is selected by then and in whichever
//! window it is shown. An id is not enough for that, because a session has none until
//! something needs it: it can be stored while the dialog is open.
//!
//! Dependencies: the swap of `session_windows.rs`.

use super::session_view::SessionView;
use super::state::App;

/// The session that asked for something ([`App::session_origin`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOrigin {
    /// Its id, if it had one then.
    id: Option<String>,
    /// Its [`SessionView::serial`], to find a session that had no id.
    serial: u64,
}

impl SessionOrigin {
    /// The session of `view`.
    pub(super) fn of(view: &SessionView) -> Self {
        Self {
            id: view.session_id.clone(),
            serial: view.serial,
        }
    }

    /// Its id, if it had one when it asked.
    pub(crate) fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Whether `view` shows this session. One that was closed and opened again has
    /// another view.
    fn is(&self, view: &SessionView) -> bool {
        match &self.id {
            Some(id) => view.session_id.as_ref() == Some(id),
            None => view.serial == self.serial,
        }
    }
}

/// Where the session is that asked for something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginPlace {
    /// In a window of its own; the session has this id.
    Window(String),
    /// In the main window.
    Main,
    /// Open, but not shown.
    Parked,
    /// It is closed.
    Closed,
}

impl App {
    /// The current session, as the one that asks for something.
    #[must_use]
    pub fn session_origin(&self) -> SessionOrigin {
        SessionOrigin::of(&self.session)
    }

    /// Where the session `origin` is now.
    ///
    /// # Arguments
    ///
    /// * `origin` - the session that asked.
    #[must_use]
    pub fn place_of_origin(&self, origin: &SessionOrigin) -> OriginPlace {
        let Some(view) = self.view_of_origin(origin) else {
            return OriginPlace::Closed;
        };
        match view.session_id.as_deref() {
            Some(id) if self.has_session_window(id) => OriginPlace::Window(id.to_string()),
            id if self.selected_session() == id => OriginPlace::Main,
            _ => OriginPlace::Parked,
        }
    }

    /// The name of the session `origin` in the session list. It is read from the
    /// storage, so not for every frame.
    ///
    /// # Arguments
    ///
    /// * `origin` - the session that asked.
    #[must_use]
    pub fn title_of_origin(&self, origin: &SessionOrigin) -> String {
        let view = self.view_of_origin(origin);
        let id = view.and_then(|view| view.session_id.as_deref());
        let id = id.or(origin.id()).unwrap_or_default();
        crate::sessions_sidebar_state::display_title(id, &self.session_title(id))
    }

    /// Do `act` with the session `origin` as the current one. Which session is
    /// selected does not change. What `act` leaves on the status line is lost for a
    /// session that is not shown.
    ///
    /// Call it when no session is entered.
    ///
    /// # Arguments
    ///
    /// * `origin` - the session that asked.
    /// * `act` - what to do.
    ///
    /// # Returns
    ///
    /// What `act` returned, or `None`, with nothing done, when the session is closed.
    pub fn with_origin<R>(
        &mut self,
        origin: &SessionOrigin,
        act: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        match self.view_of_origin(origin)?.session_id.clone() {
            Some(id) => self.with_open_session(&id, act),
            // Only the selected session can be without an id.
            None => origin.is(&self.session).then(|| act(self)),
        }
    }

    /// Whether the prompt of the session `origin` is out in the external editor.
    ///
    /// # Arguments
    ///
    /// * `origin` - the session that asked.
    #[must_use]
    pub fn is_origin_in_editor(&self, origin: &SessionOrigin) -> bool {
        self.view_of_origin(origin)
            .is_some_and(|view| self.is_in_external_editor(view))
    }

    /// Whether the prompt of the current session is out in the external editor.
    pub(crate) fn is_prompt_in_editor(&self) -> bool {
        self.is_in_external_editor(&self.session)
    }

    fn is_in_external_editor(&self, view: &SessionView) -> bool {
        let owner = self.external_editor_owner.as_ref();
        self.external_editor_open && owner.is_some_and(|owner| owner.is(view))
    }

    /// `origin` with the id that its session has by now, if it is open.
    pub(super) fn renewed_origin(&self, origin: &SessionOrigin) -> Option<SessionOrigin> {
        self.view_of_origin(origin).map(SessionOrigin::of)
    }

    /// The view of the session `origin`, if it is open.
    fn view_of_origin(&self, origin: &SessionOrigin) -> Option<&SessionView> {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .find(|view| origin.is(view))
    }
}
