//! Asking the model for JSON, and why a recipe stops.
//!
//! [`RecipeModel::ask_json`] is the one way a recipe calls the model. It says
//! on the progress card what it is waiting for, stops at once when the run is
//! cancelled, and asks a second time when the reply is not the JSON wanted.
//!
//! Depends on [`crate::ask::AskModel`] for the call and `serde_json`.

use std::sync::{Arc, Mutex, PoisonError};

use serde::de::DeserializeOwned;

use crate::ask::AskModel;
use crate::cancel::RunCancel;
use crate::manager::ResearchError;
use crate::recipe::events::RecipeEvent;
use crate::session::{SessionEvent, SessionObserver};

/// Added to the prompt of the second ask.
const RETRY_NOTE: &str = "Your previous reply was not valid JSON in the form asked for. \
Reply again with only that JSON: no text before or after it, and nothing left out.";

/// Why a comparison or tracker run, or a step of one, stopped.
#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
    /// The run has no model, and its type cannot work without one.
    #[error("this type of research needs a model: select one and run it again")]
    NoModel,
    /// The model replied twice, and neither reply was the JSON asked for.
    #[error("{stage}: the model did not reply with usable JSON, also when asked again")]
    BadReply {
        /// What the ask was for: its `waiting_for` text.
        stage: String,
    },
    /// The model call itself failed: no reply came back.
    #[error("{stage}: the model call failed: {message}")]
    Model {
        /// What the ask was for: its `waiting_for` text.
        stage: String,
        /// The provider's message.
        message: String,
    },
    /// No page could be read.
    #[error("no pages could be read")]
    NoPages,
    /// Every page found was outside the `--age` time span.
    #[error("no pages were published since {since}")]
    NothingInWindow {
        /// The first day of the time span.
        since: String,
    },
    /// The run was stopped.
    #[error("research run cancelled")]
    Cancelled,
    /// A tracker's earlier snapshot could not be read.
    #[error("could not read {file}")]
    Snapshot {
        /// The snapshot file.
        file: String,
    },
    /// The item's `plan.json` could not be used.
    #[error("could not use {file}: {reason}")]
    Plan {
        /// The plan file, from the research root.
        file: String,
        /// What is wrong with it.
        reason: String,
    },
    /// Reading or writing the item failed.
    #[error("{0}")]
    Io(#[from] ResearchError),
}

/// The asks that are open, oldest first, as `(id, what it waits for)`.
#[derive(Default)]
struct OpenAsks {
    next_id: u64,
    open: Vec<(u64, String)>,
}

/// The model of one recipe run.
///
/// Get one from
/// [`ResearchSession::recipe_model`](crate::session::ResearchSession::recipe_model),
/// which gives it the run's cancel handle. Clones share the run's "now" line,
/// so asks may run side by side.
#[derive(Clone)]
pub struct RecipeModel {
    model: Arc<dyn AskModel>,
    observer: Arc<dyn SessionObserver>,
    cancel: RunCancel,
    asks: Arc<Mutex<OpenAsks>>,
}

impl std::fmt::Debug for RecipeModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecipeModel").finish_non_exhaustive()
    }
}

impl RecipeModel {
    /// A recipe's access to `model`.
    ///
    /// # Arguments
    /// * `model` - the model to ask.
    /// * `observer` - receives a [`RecipeEvent::Now`] while an ask waits.
    /// * `cancel` - ends a waiting ask when the run is stopped.
    #[must_use]
    pub fn new(
        model: Arc<dyn AskModel>,
        observer: Arc<dyn SessionObserver>,
        cancel: RunCancel,
    ) -> Self {
        Self {
            model,
            observer,
            cancel,
            asks: Arc::default(),
        }
    }

    /// Ask for a `T` as JSON.
    ///
    /// The reply may be bare JSON, JSON in a code fence, or JSON with text
    /// around it. A reply that is cut off, malformed or of another shape is
    /// asked for once more. An empty list is a valid reply: whether it is
    /// acceptable is for the caller to say.
    ///
    /// `T` must be an object or a list. Give its fields `#[serde(default)]`
    /// only where a missing value is acceptable: a missing required field is
    /// what gets the second ask.
    ///
    /// # Arguments
    /// * `waiting_for` - the activity, as the card shows it and as errors name
    ///   it: "scoring Boot space". Clean any name in it that came from a page.
    /// * `system` - the system prompt.
    /// * `prompt` - the user prompt, which must describe the JSON wanted. Page
    ///   text in it must come from
    ///   [`fenced_page`](crate::recipe::evidence::fenced_page).
    ///
    /// # Errors
    /// [`RecipeError::BadReply`] after two unusable replies,
    /// [`RecipeError::Model`] when a call fails (it is not repeated), and
    /// [`RecipeError::Cancelled`] as soon as the run is stopped.
    pub async fn ask_json<T: DeserializeOwned>(
        &self,
        waiting_for: &str,
        system: &str,
        prompt: &str,
    ) -> Result<T, RecipeError> {
        let _shown = ShownAsk::open(self, waiting_for);
        let retry = format!("{prompt}\n\n{RETRY_NOTE}");
        for prompt in [prompt, retry.as_str()] {
            let reply = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(RecipeError::Cancelled),
                reply = self.model.complete(system, prompt) => reply,
            }
            .map_err(|e| RecipeError::Model {
                stage: waiting_for.to_string(),
                message: format!("{e:#}"),
            })?;
            if let Some(value) = read_json(&reply) {
                return Ok(value);
            }
            tracing::debug!(
                waiting_for,
                "research: the model's reply was not usable JSON"
            );
        }
        Err(RecipeError::BadReply {
            stage: waiting_for.to_string(),
        })
    }

    /// Change the open asks and show the oldest one left, if any.
    fn update_asks<R>(&self, change: impl FnOnce(&mut OpenAsks) -> R) -> R {
        let mut asks = self.asks.lock().unwrap_or_else(PoisonError::into_inner);
        let result = change(&mut asks);
        let oldest = asks.open.first().map(|(_, text)| text.clone());
        // Sent under the lock, so the line always matches the open asks.
        self.observer
            .on_event(SessionEvent::Recipe(RecipeEvent::Now {
                waiting: oldest.is_some(),
                text: oldest.unwrap_or_default(),
            }));
        result
    }
}

/// An ask shown on the "now" line until it is dropped, which also covers an
/// ask whose future is dropped before the model answers.
struct ShownAsk<'a> {
    model: &'a RecipeModel,
    id: u64,
}

impl<'a> ShownAsk<'a> {
    fn open(model: &'a RecipeModel, waiting_for: &str) -> Self {
        let id = model.update_asks(|asks| {
            let id = asks.next_id;
            asks.next_id += 1;
            asks.open.push((id, waiting_for.to_string()));
            id
        });
        Self { model, id }
    }
}

impl Drop for ShownAsk<'_> {
    fn drop(&mut self) {
        self.model
            .update_asks(|asks| asks.open.retain(|(id, _)| *id != self.id));
    }
}

/// The first `T` among the JSON objects and lists in `reply`.
///
/// Only whole, outermost values count. When one is cut off or malformed the
/// reply is refused: a complete piece inside it ("the first of the options")
/// must not pass for the answer. A `[` that opens ordinary text, such as
/// `[see below]`, is passed over.
fn read_json<T: DeserializeOwned>(reply: &str) -> Option<T> {
    let mut rest = reply;
    while let Some(start) = rest.find(['{', '[']) {
        rest = &rest[start..];
        let mut values =
            serde_json::Deserializer::from_str(rest).into_iter::<serde::de::IgnoredAny>();
        match values.next() {
            Some(Ok(_)) => {
                let (value, after) = rest.split_at(values.byte_offset());
                if let Ok(value) = serde_json::from_str(value) {
                    return Some(value);
                }
                rest = after;
            }
            Some(Err(_)) if opens_json(rest) => return None,
            Some(Err(_)) | None => rest = &rest[1..],
        }
    }
    None
}

/// Whether `text`, which starts with a bracket, was meant as JSON: an object,
/// or a list of texts, objects or lists.
fn opens_json(text: &str) -> bool {
    text.starts_with('{') || text[1..].trim_start().starts_with(['"', '{', '['])
}
