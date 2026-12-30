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
