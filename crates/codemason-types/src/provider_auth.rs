//! Read access to stored provider credentials (#10, LC-08) and the write sink
//! a provider uses to persist a credential it rotates itself (spec `codexauth`
//! D-5).
//!
//! `codemason-llm` needs two things from the credential store: the API key
//! saved for a provider id, and - for an OAuth provider whose refresh token
//! rotates mid-turn - a way to write the refreshed document back. Depending on
//! these traits instead of `codemason_storage::Storage` keeps the
//! `llm -> storage` crate edge out of the graph; `codemason-storage` implements
//! both for `Storage`.

use std::sync::{Arc, OnceLock, RwLock};

/// A source of stored provider API keys.
pub trait ProviderAuthSource: Send + Sync {
    /// Return the API key stored for `provider_id`.
    ///
    /// # Arguments
    ///
    /// * `provider_id` - the provider identifier, e.g. `"openrouter"`.
    ///
    /// # Returns
    ///
    /// `Ok(Some(key))` when a key is stored, `Ok(None)` when none is.
    ///
    /// # Errors
    ///
    /// Returns an error when the store cannot be read or a stored value
    /// cannot be decoded.
    fn get_provider_auth(&self, provider_id: &str) -> anyhow::Result<Option<String>>;

    /// Return a non-credential provider setting stored for `key`.
    ///
    /// Providers that need their configured endpoint during discovery read it
    /// through this method; a source that stores only credentials returns
    /// `Ok(None)`.
    fn get_setting(&self, _key: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
}

/// A destination for provider credentials that a provider rotates itself.
///
/// A provider refreshes an expiring OAuth access token from inside its client,
/// where no storage handle is available; installing one process-wide sink lets
/// such a refresh persist the rotated refresh token (spec `codexauth` D-5) so
/// the next resolution does not present a spent token.
pub trait ProviderAuthSink: Send + Sync {
    /// Replace the stored credential document for `provider_id`.
    ///
    /// # Arguments
    ///
    /// * `provider_id` - the provider identifier, e.g. `"openai_account"`.
    /// * `credential` - the complete credential document to store.
    ///
    /// # Errors
    ///
    /// Returns an error when the store cannot be written.
    fn set_provider_auth(&self, provider_id: &str, credential: &str) -> anyhow::Result<()>;
}

/// The process-wide credential sink, installed by entry points.
static PROVIDER_AUTH_SINK: OnceLock<RwLock<Option<Arc<dyn ProviderAuthSink>>>> = OnceLock::new();

fn sink_slot() -> &'static RwLock<Option<Arc<dyn ProviderAuthSink>>> {
    PROVIDER_AUTH_SINK.get_or_init(|| RwLock::new(None))
}

/// Install or clear the process-wide [`ProviderAuthSink`].
///
/// Entry points install their `Storage` as the sink; passing `None` clears it
/// (used by tests to restore the process state).
pub fn set_provider_auth_sink(sink: Option<Arc<dyn ProviderAuthSink>>) {
    let mut slot = sink_slot()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = sink;
}

/// Return the installed process-wide [`ProviderAuthSink`], if any.
#[must_use]
pub fn provider_auth_sink() -> Option<Arc<dyn ProviderAuthSink>> {
    sink_slot()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}
