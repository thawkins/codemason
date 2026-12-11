//! Cancellation of a research run (R-20).
//!
//! A [`RunCancel`] is shared between the task running a research session and
//! whoever may stop it (the `/research cancel` command, the card's Stop
//! button, the server's cancel route, the CLI's Ctrl-C). Cancelling drops the
//! running session future at its next await point, so the pipeline stops
//! between phases and inside the fetch loop without each step polling a flag.
//! Work already handed to a blocking thread finishes there and is discarded.

use std::sync::Arc;

use tokio::sync::watch;

/// A cloneable handle that stops one research run.
#[derive(Debug, Clone)]
pub struct RunCancel {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for RunCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl RunCancel {
    /// A handle that has not been cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tx: Arc::new(watch::Sender::new(false)),
        }
    }

    /// Ask the run to stop. Calling it again does nothing.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// Whether [`Self::cancel`] has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolve once the run is cancelled (at once if it already is).
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        // The sender lives in `self`, so `wait_for` cannot see it closed.
        let _ = rx.wait_for(|cancelled| *cancelled).await; // INTENTIONAL: sender is held by self
    }
}
