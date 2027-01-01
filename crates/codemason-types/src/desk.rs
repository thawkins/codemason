//! The lines between the app and `cdmn-desk`, the program that captures the
//! windows a person shares: one JSON object for each.
//!
//! The app writes an [`Ask`]; an [`Answer`] with the same number follows, not
//! always in the same order, because adding a window waits for the person. An
//! answer without a number tells of something that happened by itself.

use serde::{Deserialize, Serialize};

/// What the app asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    /// Let the person choose one more window.
    Add,
    /// A picture of a window as it is now.
    Look {
        /// The number from [`Reply::Added`].
        window: u32,
    },
    /// End the capture of a window.
    Stop {
        /// The number from [`Reply::Added`].
        window: u32,
    },
    /// Do one action in a window. The app has had the person confirm it first.
    Act {
        /// The number from [`Reply::Added`].
        window: u32,
        /// What to do.
        action: Action,
    },
}

/// One action in a captured window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Action {
    /// A click with the left button at a point of the window, in its pixels from the
    /// top left.
    Click {
        /// Horizontal position.
        x: u32,
        /// Vertical position.
        y: u32,
    },
    /// Type this text.
    Type {
        /// The text; see [`Action::check`] for its limits.
        text: String,
    },
    /// Press one key, by its name in [`KEYS`].
    Key {
        /// The name, such as `Return`.
        name: String,
    },
    /// Scroll the wheel; positive moves down.
    Scroll {
        /// Notches, between `-MAX_SCROLL` and `MAX_SCROLL`, not zero.
        notches: i32,
    },
    /// Do `action` at a point of the window. Text and keys go to whatever window has the
    /// focus, and a scroll to the one under the pointer, which no program can ask for. So
    /// the point is clicked first, or for a scroll the pointer is moved there.
    At {
        /// Horizontal position, as of a click.
        x: u32,
        /// Vertical position, as of a click.
        y: u32,
        /// A text, a key or a scroll.
        action: Box<Self>,
    },
}

/// The keys an action may press.
pub const KEYS: &[&str] = &[
    "Return",
    "Escape",
    "Tab",
    "BackSpace",
    "Delete",
    "Up",
    "Down",
    "Left",
    "Right",
    "Home",
    "End",
    "Page_Up",
    "Page_Down",
];

/// The longest text one [`Action::Type`] may carry, in characters.
pub const MAX_TEXT: usize = 500;

/// The most notches one [`Action::Scroll`] may scroll.
pub const MAX_SCROLL: i32 = 10;

impl Action {
    /// Whether this action names the point of the window that it is for. One that does not
    /// can end up in another window, so it is not done.
    #[must_use]
    pub const fn is_aimed(&self) -> bool {
        matches!(self, Self::Click { .. } | Self::At { .. })
    }

    /// The point of the window this action is for, when it names one.
    #[must_use]
    pub const fn point(&self) -> Option<(u32, u32)> {
        match self {
            Self::Click { x, y } | Self::At { x, y, .. } => Some((*x, *y)),
            Self::Type { .. } | Self::Key { .. } | Self::Scroll { .. } => None,
        }
    }

    /// Whether this action may be done at all. It says why not when it may not; the
    /// position of a click is checked against the window by the program that does it.
    ///
    /// # Errors
    ///
    /// A text that is empty, longer than [`MAX_TEXT`] or holds a control character;
    /// a key that is not in [`KEYS`]; a scroll of zero or beyond [`MAX_SCROLL`]; an
    /// [`Action::At`] with something else than these.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Self::Click { .. } => Ok(()),
            Self::At { action, .. } => {
                if action.is_aimed() {
                    return Err("only a text, a key or a scroll is done at a point".to_string());
                }
                action.check()
            }
            Self::Type { text } => {
                if text.is_empty() {
                    return Err("the text is empty".to_string());
                }
                if text.chars().count() > MAX_TEXT {
                    return Err(format!("the text is longer than {MAX_TEXT} characters"));
                }
                if text.chars().any(char::is_control) {
                    return Err("the text holds a control character".to_string());
                }
                Ok(())
            }
            Self::Key { name } => {
                if KEYS.contains(&name.as_str()) {
                    Ok(())
                } else {
                    Err(format!("the key `{name}` is not allowed"))
                }
            }
            Self::Scroll { notches } => {
                if *notches != 0 && (-MAX_SCROLL..=MAX_SCROLL).contains(notches) {
                    Ok(())
                } else {
                    Err(format!(
                        "scroll must be 1 to {MAX_SCROLL} notches either way"
                    ))
                }
            }
        }
    }
}

/// A [`Request`] with its number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// Comes back in the [`Answer`].
    pub id: u64,
    /// What is asked.
    #[serde(flatten)]
    pub request: Request,
}

/// What `cdmn-desk` says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Reply {
    /// The first line, unasked.
    Ready {
        /// Whether this desktop lets a program capture a window.
        supported: bool,
    },
    /// The person chose a window.
    Added {
        /// Its number, which is not used twice.
        window: u32,
    },
    /// The person closed the dialog without a choice.
    Cancelled,
    /// The window as it is now.
    Picture {
        /// The PNG, in base64.
        png: String,
    },
    /// The desktop gave a picture with nothing in it, as of a minimised window.
    Empty,
    /// The capture has ended, as asked.
    Stopped,
    /// The action was done in the window.
    Acted,
    /// The capture of a window ended by itself; comes unasked.
    Closed {
        /// Its number.
        window: u32,
    },
    /// It did not work.
    Failed {
        /// Why, for the person.
        reason: String,
    },
}

/// A [`Reply`], with the number of the [`Ask`] it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The number of the request; `None` for what comes unasked.
    pub id: Option<u64>,
    /// What is said.
    #[serde(flatten)]
    pub reply: Reply,
}
