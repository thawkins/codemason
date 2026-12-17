//! Web-search engine settings: the read model behind `Config > Setup >
//! Websearch` and the write that saves it.
//!
//! `mf_search` queries up to seven backends (see
//! [`codemason_config::SEARCH_ENGINES`]). Each one is configured here: whether
//! it runs (the `websearch.disabled_engines` switch, owned by this crate so the
//! dialog and the tool cannot disagree about it), its API key where it needs
//! one, and the OpenAlex polite-pool address where it accepts one.
//!
//! [`App::websearch_settings`] reads that one config file into a
//! [`WebsearchSettings`] snapshot: the dialog edits the snapshot, so nothing
//! half-written reaches the live config and Cancel simply drops it. It is the
//! same file the save rewrites and only that file - never the layered config,
//! whose other layers this dialog does not write (see [`Config::load_file`]) -
//! and a file that cannot be read is reported rather than replaced with the
//! compiled defaults, so a failed read can never be saved over the credentials
//! the file still holds.
//! [`App::save_websearch_settings`] writes the snapshot back to the user-global
//! `codemason.json` (or the `--config` file in that mode) with
//! [`atomic_config_update`](crate::app::state::atomic_config_update), which
//! merges into the file's JSON and so preserves every key this dialog does not
//! own, then invalidates the session processor's config cache so the next turn
//! searches with the new switches.
//!
//! The destination is never the project-local `.codemason/codemason.json`: the
//! loader strips the search API keys and the `websearch` switches from a project
//! overlay (repository content must not spend the user's key or decide which
//! engines their queries reach), so a save written there would be discarded on
//! the next load.
//!
//! Dependencies: `codemason-config` (the typed config and its engine names),
//! `serde_json` (the raw-JSON write) and `codemason-account`'s `App` state.

use std::path::PathBuf;

use serde_json::{Map, Value};

use codemason_config::Config;

use crate::app::state::App;

/// The config file this module reads and writes: the explicit `--config` file
/// when the process registered one, else the user-global `codemason.json`.
///
/// The snapshot and the save both go through this one function, so a draft can
/// never be read from a different file than the save rewrites (see
/// [`Config::load_file`]).
#[must_use]
pub(crate) fn config_file() -> Option<PathBuf> {
    Config::config_write_target().or_else(Config::global_config_path)
}

/// The config key an engine's API key is stored under, or `None` for a keyless
/// engine.
///
/// # Arguments
///
/// * `id` - the engine's name, as [`codemason_config::SEARCH_ENGINES`] gives it.
///
/// # Returns
///
/// The flat `Config` field's JSON name, which is also the name the tool reads.
#[must_use]
fn api_key_field(id: &str) -> Option<&'static str> {
    match id {
        "langsearch" => Some("langsearch_api_key"),
        "tavily" => Some("tavily_api_key"),
        "perplexity" => Some("perplexity_api_key"),
        "exa" => Some("exa_api_key"),
        "serper" => Some("serper_api_key"),
        _ => None,
    }
}

/// The `codemason.json` key holding the API key of engine `id`.
///
/// A keyed engine is one the tool adds only when this key is set, so a keyless
/// engine ([`api_key_field`] returns `None`) never has one.
///
/// # Arguments
///
/// * `id` - the engine's name.
///
/// # Returns
///
/// The stored key, or `None` when it is unset.
#[must_use]
fn stored_api_key(config: &Config, id: &str) -> Option<String> {
    let key = match id {
        "langsearch" => config.langsearch_api_key.as_ref(),
        "tavily" => config.tavily_api_key.as_ref(),
        "perplexity" => config.perplexity_api_key.as_ref(),
        "exa" => config.exa_api_key.as_ref(),
        "serper" => config.serper_api_key.as_ref(),
        _ => None,
    };
    key.filter(|value| !value.is_empty()).cloned()
}

/// The environment variable that, when set, overrides an engine's stored
/// credential.
///
/// The dialog names it under the field rather than reading it: a value supplied
/// from the environment is not the file's to show or overwrite, and the tool
/// gives it precedence over the stored one.
///
/// # Arguments
///
/// * `id` - the engine's name.
///
/// # Returns
///
/// The variable's name, or `None` for an engine with no credential.
#[must_use]
fn credential_env_var(id: &str) -> Option<&'static str> {
    match id {
        "openalex" => Some("OPENALEX_EMAIL"),
        "langsearch" => Some("LANGSEARCH_API_KEY"),
        "tavily" => Some("TAVILY_API_KEY"),
        "perplexity" => Some("PERPLEXITY_API_KEY"),
        "exa" => Some("EXA_API_KEY"),
        "serper" => Some("SERPER_API_KEY"),
        _ => None,
    }
}

/// One search engine's settings, as the dialog shows and edits them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsearchEngineSettings {
    /// The engine's name, as `mf_search` reports it and `disabled_engines`
    /// records it.
    pub id: &'static str,
    /// The name the card is headed with.
    pub name: &'static str,
    /// One line saying what the engine searches, or what it needs.
    pub blurb: &'static str,
    /// Whether the engine runs. `false` records `id` in
    /// `websearch.disabled_engines`.
    pub enabled: bool,
    /// Whether the card carries an API key field.
    pub needs_api_key: bool,
    /// The API key as stored in the config file; empty when unset.
    pub api_key: String,
    /// Whether the card carries the OpenAlex polite-pool address field.
    pub needs_contact_email: bool,
    /// The polite-pool address as stored in the config file; empty when unset.
    pub contact_email: String,
    /// The environment variable that overrides the field above, if any.
    pub env_var: Option<&'static str>,
}

impl WebsearchEngineSettings {
    /// Whether any of this engine's editable values differ from `other`'s.
    ///
    /// # Arguments
    ///
    /// * `other` - the same engine's settings as they were read.
    ///
    /// # Returns
    ///
    /// `true` when the switch, the key or the polite-pool address changed.
    #[must_use]
    pub fn differs_from(&self, other: &Self) -> bool {
        self.enabled != other.enabled
            || self.api_key != other.api_key
            || self.contact_email != other.contact_email
    }
}

/// Every search engine's settings: what the dialog edits and what a save
/// writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsearchSettings {
    /// The engines, in [`codemason_config::SEARCH_ENGINES`]'s order.
    pub engines: Vec<WebsearchEngineSettings>,
}

impl WebsearchSettings {
    /// Read the settings out of a loaded config.
    ///
    /// # Arguments
    ///
    /// * `config` - the merged config the session runs with.
    ///
    /// # Returns
    ///
    /// One entry per engine, carrying its switch, its stored key and its stored
    /// polite-pool address.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        let engines = codemason_config::SEARCH_ENGINES
            .iter()
            .map(|id| {
                let needs_api_key = api_key_field(id).is_some();
                let needs_contact_email = *id == "openalex";
                WebsearchEngineSettings {
                    id,
                    name: engine_name(id),
                    blurb: engine_blurb(id),
                    enabled: config.websearch.is_enabled(id),
                    needs_api_key,
                    api_key: stored_api_key(config, id).unwrap_or_default(),
                    needs_contact_email,
                    contact_email: if needs_contact_email {
                        config.openalex_email.clone().unwrap_or_default()
                    } else {
                        String::new()
                    },
                    env_var: credential_env_var(id),
                }
            })
            .collect();
        Self { engines }
    }

    /// Whether these settings differ from `other` anywhere.
    ///
    /// # Arguments
    ///
    /// * `other` - the settings as they were read.
    ///
    /// # Returns
    ///
    /// `true` when anything a save would write has changed.
    #[must_use]
    pub fn differs_from(&self, other: &Self) -> bool {
        self.engines.len() != other.engines.len()
            || self
                .engines
                .iter()
                .zip(&other.engines)
                .any(|(a, b)| a.differs_from(b))
    }

    /// Write these settings into a config file's raw JSON, keeping every key
    /// this module does not own.
    ///
    /// An empty field removes its key rather than storing an empty string, so
    /// clearing a key means "no key" to the tool (which treats a blank value as
    /// unset) and leaves the file as a never-configured one looks.
    ///
    /// The `websearch` section is edited in place rather than rebuilt from the
    /// snapshot: a name in `disabled_engines` that this build has no row for
    /// belongs to an engine a newer codemason knows, and dropping it here would
    /// silently switch that engine back on for the build that does - which is
    /// exactly what the section's own contract promises not to do.
    ///
    /// # Arguments
    ///
    /// * `root` - the config file's root object.
    ///
    /// # Errors
    ///
    /// Returns an error message when the root is not a JSON object.
    pub fn write_json(&self, root: &mut Map<String, Value>) -> Result<(), String> {
        let mut section = match root.get("websearch") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        let drawn: Vec<&str> = self.engines.iter().map(|engine| engine.id).collect();
        let mut disabled: Vec<String> = section
            .get("disabled_engines")
            .and_then(Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|id| !drawn.contains(id))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        for engine in &self.engines {
            if !engine.enabled {
                disabled.push(engine.id.to_string());
            }
            if let Some(field) = api_key_field(engine.id) {
                set_or_remove(root, field, &engine.api_key);
            }
            if engine.needs_contact_email {
                set_or_remove(root, "openalex_email", &engine.contact_email);
            }
        }
        if disabled.is_empty() {
            section.remove("disabled_engines");
        } else {
            disabled.sort();
            section.insert(
                "disabled_engines".to_string(),
                Value::Array(disabled.into_iter().map(Value::String).collect()),
            );
        }
        // Only a section left with nothing in it goes: a key a newer build added
        // beside the switches keeps the section alive.
        if section.is_empty() {
            root.remove("websearch");
        } else {
            root.insert("websearch".to_string(), Value::Object(section));
        }
        Ok(())
    }
}

/// Store `value` under `key`, or remove the key when the value is blank.
///
/// # Arguments
///
/// * `root` - the config file's root object.
/// * `key` - the top-level key to write.
/// * `value` - the value; surrounding whitespace is not part of a credential.
fn set_or_remove(root: &mut Map<String, Value>, key: &str, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        root.remove(key);
    } else {
        root.insert(key.to_string(), Value::String(trimmed.to_string()));
    }
}

/// The card's heading for engine `id`.
///
/// # Arguments
///
/// * `id` - the engine's name.
///
/// # Returns
///
/// The heading, which is also the card's accessible name.
#[must_use]
pub(crate) fn engine_name(id: &str) -> &'static str {
    match id {
        "openalex" => "OpenAlex",
        "wikipedia" => "Wikipedia",
        "langsearch" => "LangSearch",
        "tavily" => "Tavily",
        "perplexity" => "Perplexity",
        "exa" => "Exa",
        "serper" => "Serper",
        _ => "Unknown engine",
    }
}

/// The card's one-line description of engine `id`.
///
/// # Arguments
///
/// * `id` - the engine's name.
///
/// # Returns
///
/// What the engine searches, and what it needs to do it.
#[must_use]
pub(crate) fn engine_blurb(id: &str) -> &'static str {
    match id {
        "openalex" => "Scholarly works. No key: an address joins the OpenAlex polite pool.",
        "wikipedia" => "Encyclopedia summaries from the English Wikipedia REST API. No key.",
        "langsearch" => "Web Search API. Needs an API key.",
        "tavily" => "Search API built for agents. Needs an API key.",
        "perplexity" => "Sonar chat-completions search. Needs an API key.",
        "exa" => "Neural web search. Needs an API key.",
        "serper" => "Google results through Serper. Needs an API key.",
        _ => "An engine this build does not know.",
    }
}

impl App {
    /// The web-search engine settings the `Config > Setup > Websearch` dialog
    /// edits, read from the config file a save would rewrite.
    ///
    /// The file is re-read (rather than taken from a cache or from the layered
    /// config) so the dialog shows what a save would replace, and so a key another
    /// window added is visible. The loaded file is the one
    /// [`config_file`] names - see [`Config::load_file`] for why the layered load
    /// would be the wrong source here.
    ///
    /// # Returns
    ///
    /// One entry per engine, in `SEARCH_ENGINES` order, or the reason the file
    /// could not be read. A caller must not offer an editable snapshot when this
    /// fails: the compiled defaults it would fall back to switch every engine on
    /// and carry no keys, so saving one of them would overwrite the credentials
    /// the unreadable file still holds.
    ///
    /// # Errors
    ///
    /// Returns a message naming the file and the cause when it exists but cannot
    /// be read or parsed.
    pub fn websearch_settings(&self) -> Result<WebsearchSettings, String> {
        let Some(path) = config_file() else {
            // No config file can be resolved at all, so nothing is stored yet:
            // the compiled defaults are what a first save would start from.
            return Ok(WebsearchSettings::from_config(&Config::default()));
        };
        if !path.exists() {
            return Ok(WebsearchSettings::from_config(&Config::default()));
        }
        let config =
            Config::load_file(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Ok(WebsearchSettings::from_config(&config))
    }

    /// Save the dialog's web-search engine settings.
    ///
    /// # Arguments
    ///
    /// * `settings` - the snapshot the dialog edited.
    ///
    /// # Errors
    ///
    /// Returns a message naming the cause when there is no config file to write,
    /// when the directory cannot be created, or when the write itself fails. The
    /// file is left as it was on every error: the update reads, merges and
    /// renames atomically.
    pub fn save_websearch_settings(&mut self, settings: &WebsearchSettings) -> Result<(), String> {
        let path = config_file()
            .ok_or_else(|| "no config file to save the search settings to".to_string())?;
        // A first save may be the first write to the user-global config.
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        crate::app::state::atomic_config_update(&path, |json| {
            let root = json
                .as_object_mut()
                .ok_or_else(|| "the config file is not a JSON object".to_string())?;
            settings.write_json(root)
        })?;
        // The next turn resolves the search engines from the freshly-saved file;
        // without this the session keeps the config it cached at startup.
        self.session_processor.invalidate_config_cache();
        Ok(())
    }
}
