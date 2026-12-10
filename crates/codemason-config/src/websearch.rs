//! Web-search engine configuration: the `websearch` section of codemason's
//! configuration file.
//!
//! `mf_search` queries several backends in parallel: the keyless `openalex`
//! and `wikipedia` indexes, and the `langsearch`, `tavily`, `perplexity`,
//! `exa` and `serper` APIs, each of which is added only when its API key is
//! configured (see `MfSearchTool::build_orchestrator`). This section records
//! which of them the reader switched **off**: an engine named here is not
//! queried even when its key is set, so a stored key can be kept while its
//! engine rests.
//!
//! The API keys themselves are the flat `langsearch_api_key`,
//! `tavily_api_key`, `perplexity_api_key`, `exa_api_key` and `serper_api_key`
//! fields of [`Config`](crate::Config), and the OpenAlex polite-pool address is
//! `openalex_email`; this section adds only the switches, so a config written
//! before it existed keeps working unchanged and an engine it never mentions
//! runs exactly as before.
//!
//! ```json
//! { "websearch": { "disabled_engines": ["wikipedia"] } }
//! ```
//!
//! Dependencies: `serde`.

use serde::{Deserialize, Serialize};

/// The names `mf_search` gives its engines, which are the names that appear in
/// [`WebsearchConfig::disabled_engines`] and in the tool's `engine` and
/// `exclude_engines` parameters.
///
/// A config naming an engine outside this list disables nothing: an unknown
/// name is kept as written so a newer codemason's switch is not lost by an
/// older one, but no engine of this build answers to it.
pub const SEARCH_ENGINES: &[&str] = &[
    "openalex",
    "wikipedia",
    "langsearch",
    "tavily",
    "perplexity",
    "exa",
    "serper",
];

/// The `websearch` section: which search engines run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsearchConfig {
    /// Engines switched off, by the name [`SEARCH_ENGINES`] gives them.
    ///
    /// An engine that is not named here runs, so the section is absent from a
    /// serialised config until something is switched off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_engines: Vec<String>,
}

impl WebsearchConfig {
    /// `true` while the section is at its default state (nothing switched off).
    ///
    /// Used by `Config`'s serialisation to omit the `websearch` key and by its
    /// merge to leave a lower-precedence section alone when the overlay never
    /// mentions one, so a config that has not touched a switch round-trips
    /// unchanged.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.disabled_engines.is_empty()
    }

    /// Whether engine `engine` runs.
    ///
    /// # Arguments
    ///
    /// * `engine` - the engine's name, as [`SEARCH_ENGINES`] gives it.
    ///
    /// # Returns
    ///
    /// `true` unless the config switched the engine off.
    #[must_use]
    pub fn is_enabled(&self, engine: &str) -> bool {
        !self.disabled_engines.iter().any(|off| off == engine)
    }

    /// Switch engine `engine` on or off, keeping the list sorted and free of
    /// duplicates so two writes of the same switch produce the same file.
    ///
    /// # Arguments
    ///
    /// * `engine` - the engine's name, as [`SEARCH_ENGINES`] gives it.
    /// * `enabled` - whether the engine should run.
    pub fn set_enabled(&mut self, engine: &str, enabled: bool) {
        self.disabled_engines.retain(|off| off != engine);
        if !enabled {
            self.disabled_engines.push(engine.to_string());
            self.disabled_engines.sort();
        }
    }
}
