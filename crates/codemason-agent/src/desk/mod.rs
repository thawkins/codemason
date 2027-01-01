//! The windows that a person shares with the models, and who may look at them.
//!
//! The person chooses each window in a dialog of the desktop and gives it a name;
//! the desktop does not tell the title. The capture of a window stays open until the
//! person stops it, closes the window or ends the app. Whether models may look at
//! all is the `DESK` switch, `codemason_config::desk`.
//!
//! [`desk`] is the list of this process. The capture is behind [`DeskCapture`], so
//! tests use windows made up in memory; [`helper`] is the real one.
//!
//! Dependencies: `codemason-storage` (the kind and the parent of a session).

pub mod helper;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::Result;
use codemason_storage::storage::{SessionKind, Storage};
use codemason_types::desk::Action;

/// The tool that looks, and the permission it needs.
pub const TOOL: &str = "desk_look";

/// Why a session may not look.
pub const REFUSAL: &str = "'desk_look' is not available: DESK is off, or nobody works with this \
                           session in the desktop app. Only the person can turn DESK on. \
                           Continue without it";

/// The most characters of a window's name.
pub const MAX_NAME: usize = 60;

/// How many parents of a session are looked at.
const MAX_PARENTS: usize = 16;

/// Captures windows that a person chooses.
#[async_trait::async_trait]
pub trait DeskCapture: Send + Sync {
    /// Let the person choose one window. `None` when they cancel.
    async fn add(&self) -> Result<Option<u32>>;

    /// A PNG of the window as it is now. `None` when there is nothing to see, as
    /// with a minimised window.
    async fn look(&self, window: u32) -> Result<Option<Vec<u8>>>;

    /// End the capture of a window.
    async fn stop(&self, window: u32) -> Result<()>;

    /// Do `action` in a window. The caller has had the person confirm it.
    ///
    /// # Errors
    ///
    /// It was not done, or this capture can only look.
    async fn act(&self, _window: u32, _action: &Action) -> Result<()> {
        anyhow::bail!("this capture can only look")
    }

    /// Whether the capture of the window is still open.
    fn is_open(&self, window: u32) -> bool;

    /// End every capture.
    async fn end(&self);
}

/// A window that the person shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedWindow {
    /// Its number, not used twice.
    pub id: u32,
    /// The name that the person gave it, unique without regard to case.
    pub name: String,
}

/// Why there is no picture.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LookError {
    /// The person shares no window.
    #[error("no window is shared")]
    NoWindows,
    /// No shared window has this name.
    #[error("no shared window has this name; shared are: {}", names.join(", "))]
    Unknown {
        /// The names there are.
        names: Vec<String>,
    },
    /// The window was closed.
    #[error("the window was closed")]
    Closed,
    /// The capture failed.
    #[error("the window cannot be captured: {0}")]
    Capture(String),
}

/// The shared windows, and the sessions that the person works with in the app.
pub struct Desk {
    capture: Arc<dyn DeskCapture>,
    windows: Mutex<Vec<SharedWindow>>,
    /// The names of windows that were closed, until a look has said so.
    closed: Mutex<Vec<String>>,
    watched: Mutex<HashSet<String>>,
    /// Sessions whose latest turn a client of the HTTP server asked for. It can do so
    /// in any session, also in a sub-agent's of a chat that is watched.
    outside: Mutex<HashSet<String>>,
}

tokio::task_local! {
    /// Set during a turn that the desktop app started.
    static IN_APP: ();
}

/// Run the turn `fut`, which the desktop app starts for the person in front of it.
/// The latest turn of a session decides whether it may look, so a turn that is started
/// in any other way takes that away.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
pub fn in_app<F: Future>(fut: F) -> impl Future<Output = F::Output> {
    // Boxed, because the future of a turn is large.
    IN_APP.scope((), Box::pin(fut))
}

/// Whether `session` may not look now: `DESK` is off, or see [`Desk::may_look`].
#[must_use]
pub fn is_withheld(session: &str, storage: &Storage) -> bool {
    !codemason_config::desk::is_on() || !desk().may_look(session, storage)
}

static DESK: OnceLock<Desk> = OnceLock::new();

/// The shared windows of this process.
pub fn desk() -> &'static Desk {
    DESK.get_or_init(|| Desk::new(Arc::new(helper::Helper::default())))
}

/// Has [`desk`] use `capture`. Only before its first use; for tests.
#[doc(hidden)]
pub fn use_capture(capture: Arc<dyn DeskCapture>) -> bool {
    DESK.set(Desk::new(capture)).is_ok()
}

/// Whether this system can have a capture at all.
#[must_use]
pub const fn is_supported() -> bool {
    cfg!(target_os = "linux")
}

/// `mutex`, also after a panic elsewhere: both lists stay valid at every step.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether two names count as the same.
fn is_same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

impl Desk {
    /// An empty list whose windows come from `capture`.
    #[must_use]
    pub fn new(capture: Arc<dyn DeskCapture>) -> Self {
        Self {
            capture,
            windows: Mutex::default(),
            closed: Mutex::default(),
            watched: Mutex::default(),
            outside: Mutex::default(),
        }
    }

    /// The shared windows, in the order in which they were added.
    pub fn windows(&self) -> Vec<SharedWindow> {
        let mut windows = lock(&self.windows);
        windows.retain(|it| {
            let is_open = self.capture.is_open(it.id);
            if !is_open {
                lock(&self.closed).push(it.name.clone());
            }
            is_open
        });
        windows.clone()
    }

    /// Whether a window called `name` was closed and no look has said so yet.
    fn take_closed(&self, name: &str) -> bool {
        let mut closed = lock(&self.closed);
        let before = closed.len();
        closed.retain(|it| it != name);
        closed.len() < before
    }

    /// Let the person choose one more window.
    ///
    /// # Returns
    ///
    /// The window with its first name, or `None` when they cancel.
    ///
    /// # Errors
    ///
    /// The capture does not work here.
    pub async fn add(&self) -> Result<Option<SharedWindow>> {
        let Some(id) = self.capture.add().await? else {
            return Ok(None);
        };
        self.windows();
        let mut windows = lock(&self.windows);
        // One number more than there are windows, so one is free.
        let count = windows.len();
        let name = (count + 1..=2 * count + 1)
            .map(|number| format!("Window {number}"))
            .find(|name| !windows.iter().any(|it| is_same(&it.name, name)))
            .unwrap_or_default();
        let window = SharedWindow { id, name };
        windows.push(window.clone());
        Ok(Some(window))
    }

    /// Give a window another name. One that is taken gets a number behind it.
    ///
    /// # Returns
    ///
    /// `false` when there is no such window, or `name` is empty, longer than
    /// [`MAX_NAME`] or has a control character.
    pub fn rename(&self, id: u32, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(char::is_control) {
            return false;
        }
        let mut windows = lock(&self.windows);
        let is_taken = |wanted: &str| {
            windows
                .iter()
                .any(|it| it.id != id && is_same(&it.name, wanted))
        };
        let name = std::iter::once(name.to_string())
            .chain((2..=windows.len() + 1).map(|number| format!("{name} {number}")))
            .find(|it| !is_taken(it))
            .unwrap_or_default();
        let Some(window) = windows.iter_mut().find(|it| it.id == id) else {
            return false;
        };
        window.name = name;
        true
    }

    /// The capture behind the windows.
    pub(crate) fn capture(&self) -> &Arc<dyn DeskCapture> {
        &self.capture
    }

    /// The shared window called `name`.
    ///
    /// # Errors
    ///
    /// See [`LookError`]; never [`LookError::Capture`].
    pub fn find(&self, name: &str) -> Result<SharedWindow, LookError> {
        let open = self.windows();
        // To the letter, because permission rules go by the name in the call.
        if let Some(window) = open.iter().find(|it| it.name == name) {
            return Ok(window.clone());
        }
        Err(if self.take_closed(name) {
            LookError::Closed
        } else if open.is_empty() {
            LookError::NoWindows
        } else {
            LookError::Unknown {
                names: open.into_iter().map(|it| it.name).collect(),
            }
        })
    }

    /// A PNG of the window called `name` as it is now, or `None` when there is
    /// nothing to see.
    ///
    /// # Errors
    ///
    /// See [`LookError`].
    pub async fn look(&self, name: &str) -> Result<Option<Vec<u8>>, LookError> {
        let window = self.find(name)?;
        let looked = self.capture.look(window.id).await;
        looked.map_err(|error| {
            if self.capture.is_open(window.id) {
                LookError::Capture(format!("{error:#}"))
            } else {
                LookError::Closed
            }
        })
    }

    /// Stop sharing a window.
    pub async fn stop(&self, id: u32) {
        lock(&self.windows).retain(|it| it.id != id);
        if let Err(error) = self.capture.stop(id).await {
            // Nothing may stay open that the person has stopped.
            tracing::warn!(%error, "a shared window could not be stopped alone; ending all");
            self.stop_all().await;
        }
    }

    /// Stop sharing every window.
    pub async fn stop_all(&self) {
        lock(&self.windows).clear();
        lock(&self.closed).clear();
        self.capture.end().await;
    }

    /// Note who started the turn of `session` that begins now ([`in_app`]).
    pub(crate) fn begin_turn(&self, session: &str) {
        if IN_APP.try_with(|()| ()).is_ok() {
            self.watch(session);
        } else {
            self.unwatch(session);
            if crate::session::permissions::is_turn_of_server() {
                lock(&self.outside).insert(session.to_string());
            }
        }
    }

    /// Note that the person has started the latest turn of `session` in the app.
    pub fn watch(&self, session: &str) {
        lock(&self.outside).remove(session);
        lock(&self.watched).insert(session.to_string());
    }

    /// Note that the latest turn of `session` came from outside the app.
    pub fn unwatch(&self, session: &str) {
        lock(&self.watched).remove(session);
    }

    /// Whether `session` may look at the shared windows: the person works with it in
    /// the app, or it was started by such a session. Nobody watches a scheduled job,
    /// so neither it nor what it starts may look.
    pub fn may_look(&self, session: &str, storage: &Storage) -> bool {
        let mut id = session.to_string();
        for _ in 0..MAX_PARENTS {
            if lock(&self.outside).contains(&id) {
                return false;
            }
            let kind = match storage.session_kind(&id) {
                Ok(Some(kind)) => kind,
                Ok(None) => return false,
                Err(error) => {
                    tracing::warn!(%error, "the kind of a session is unknown; it may not look");
                    return false;
                }
            };
            match kind {
                SessionKind::Scheduled | SessionKind::ScheduledRun => return false,
                // One with a parent is a fork, which is a conversation of its own.
                SessionKind::Interactive => return lock(&self.watched).contains(&id),
                SessionKind::Subagent
                | SessionKind::Teammate
                | SessionKind::Skill
                | SessionKind::Workflow => {}
            }
            match storage.get_session(&id) {
                Ok(Some(row)) => match row.parent_id {
                    Some(parent) => id = parent,
                    None => return false,
                },
                Ok(None) | Err(_) => return false,
            }
        }
        false
    }
}
