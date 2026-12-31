//! The Ollama Cloud account in `/cost`: when it is asked for its figures, and
//! where they are shown.
//!
//! `/cost` never waits for them. They come over a channel that housekeeping
//! drains, go to the sessions that asked, and are used again for a minute, since
//! Ollama takes 10 requests a minute.
//!
//! Dependencies: `codemason_agent::cost::ollama_account` (the request and the
//! text), `tokio` (the channel).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use codemason_agent::cost::ollama_account::{self, OLLAMA_CLOUD_URL, UNAVAILABLE};
use codemason_agent::session::processor::env_or_stored_key;
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;

use super::App;
use crate::cost_report::CostReport;

/// The provider whose requests the account pays for.
const PROVIDER: &str = "ollama_cloud";

/// The longest time for all requests together.
const LIMIT: Duration = Duration::from_secs(5);

/// How long an answer is used again.
const REUSE: Duration = Duration::from_mins(1);

/// Tells the answers for one key from those for another, without the key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyHash(u64);

impl KeyHash {
    fn of(key: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// An answer that has come.
#[derive(Debug)]
struct Known {
    key: KeyHash,
    at: Instant,
    /// The lines for `/cost`, also those that say there are no figures.
    lines: String,
}

/// A request that is on its way.
#[derive(Debug)]
struct Asked {
    key: KeyHash,
    lines: oneshot::Receiver<String>,
}

/// The answer about the account, or the wait for it. It never holds the key.
#[derive(Debug, Default)]
pub(super) struct AccountCheck {
    /// The server to ask; `None`: nobody is asked.
    base: Option<String>,
    last: Option<Known>,
    asked: Option<Asked>,
    /// The sessions that get them.
    waiting: Vec<String>,
}

impl App {
    /// Lets `/cost` ask the server at `base` for the figures of the user's Ollama
    /// Cloud account.
    ///
    /// Without this call nobody is asked. Only `main` names the real server, so a
    /// test cannot reach Ollama.
    pub fn ask_ollama_account_at(&mut self, base: String) {
        self.ollama_account.base = Some(base);
    }

    /// Returns the lines about the account when they are known already. Otherwise
    /// asks for them if the session used Ollama Cloud, and
    /// [`Self::poll_ollama_account`] shows them later.
    ///
    /// Must be called inside a tokio runtime.
    pub(super) fn ollama_account_lines(&mut self, report: &CostReport) -> Option<String> {
        if !report.parts.iter().any(|part| part.provider_id == PROVIDER) {
            return None;
        }
        let base = self.ollama_account.base.clone()?;
        let session_id = self.session.session_id.clone()?;
        // The key of the turns: another one could be of another account.
        let key = env_or_stored_key(&self.storage, PROVIDER)?;
        if !self.uses_ollamas_own_server() {
            return None;
        }
        let hash = KeyHash::of(&key);
        let check = &mut self.ollama_account;
        // A request with a key that was replaced since is dropped: its answer can
        // be about another account.
        if check.asked.as_ref().is_none_or(|asked| asked.key != hash) {
            if let Some(last) = &check.last
                && last.key == hash
                && last.at.elapsed() < REUSE
            {
                return Some(last.lines.clone());
            }
            let (sender, lines) = oneshot::channel();
            tokio::spawn(async move {
                let result = ollama_account::fetch(&key, &base, LIMIT).await;
                if let Err(error) = &result {
                    tracing::warn!(%error, "the Ollama account figures are not available");
                }
                let _ = sender.send(ollama_account::render(&result)); // INTENTIONAL: the App may be gone
            });
            check.asked = Some(Asked { key: hash, lines });
        }
        if !check.waiting.contains(&session_id) {
            check.waiting.push(session_id);
        }
        None
    }

    /// Whether the config leaves Ollama Cloud at its own address. Otherwise, and
    /// maybe also while the config cannot be read, the key is for another server.
    fn uses_ollamas_own_server(&self) -> bool {
        let config = match self.session_processor.load_config_in_force() {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(%error, "the Ollama account is not asked without the config");
                return false;
            }
        };
        let api = config.provider.get(PROVIDER).and_then(|p| p.api.as_ref());
        api.and_then(|api| api.base_url.as_deref())
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .is_none_or(|url| url.trim_end_matches('/') == OLLAMA_CLOUD_URL)
    }

    /// Shows the lines about the account, once they are there, in the sessions
    /// that asked. Called from housekeeping.
    pub(super) fn poll_ollama_account(&mut self) {
        let check = &mut self.ollama_account;
        let Some(asked) = check.asked.as_mut() else {
            return;
        };
        let lines = match asked.lines.try_recv() {
            Ok(lines) => {
                check.last = Some(Known {
                    key: asked.key,
                    at: Instant::now(),
                    lines: lines.clone(),
                });
                lines
            }
            Err(TryRecvError::Empty) => return,
            // The request ended early. That is no answer to use again.
            Err(TryRecvError::Closed) => UNAVAILABLE.to_string(),
        };
        check.asked = None;
        for session_id in std::mem::take(&mut check.waiting) {
            self.report_to_session(&session_id, &format!("From: /cost\n{lines}"));
        }
    }

    /// Whether an answer about the account is on its way.
    #[doc(hidden)]
    #[must_use]
    pub fn ollama_account_pending(&self) -> bool {
        self.ollama_account.asked.is_some()
    }

    /// Forgets the last answer, as if a minute had passed. For the tests only.
    #[doc(hidden)]
    pub fn expire_ollama_account(&mut self) {
        self.ollama_account.last = None;
    }
}
