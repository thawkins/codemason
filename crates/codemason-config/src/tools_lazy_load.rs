//! Lazy tool loading configuration (`tools.lazy_load`, spec `metatoolspec`).
//!
//! The `tools.lazy_load` block of `codemason.json` decides whether a session
//! advertises the whole tool registry on every request or starts with a small
//! base set and loads the rest on demand (`specs/metatoolspec/SPEC.md` FR-001,
//! FR-015). It is inert at its default: a config file with no `tools.lazy_load`
//! key means `mode = "off"` and every request keeps sending the full filtered
//! registry.
//!
//! ```jsonc
//! {
//!   "tools": {
//!     "lazy_load": {
//!       "mode": "on",
//!       "always_load": ["git"],
//!       "auto_threshold_percent": 10,
//!       "search_results": 8
//!     }
//!   }
//! }
//! ```
//!
//! - [`ToolsLazyLoadConfig::mode`] selects `off`, `on` or `auto`.
//! - [`ToolsLazyLoadConfig::always_load`] names bundles to advertise from the
//!   session's first request (the pinned bundles of FR-011); [`CORE_BUNDLE_NAME`]
//!   is the always-sent bundle.
//! - [`ToolsLazyLoadConfig::auto_threshold_percent`] is the share of the model's
//!   context window above which `auto` defers, and
//!   [`ToolsLazyLoadConfig::search_results`] caps what `tool_search` returns.
//!   Both are clamped when the file is parsed, so an out-of-range number can
//!   never reach the loader.
//!
//! The block carries no privilege rule of its own: it names tools and
//! schedules, not capabilities, and the permission layer, the loop restriction
//! and the 7-layer bash validation still apply to every loaded tool.

use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::Context as _;
use serde::de::{Error as _, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Name of the always-sent bundle (spec `metatoolspec` FR-015).
///
/// The membership of the bundle lives in the agent crate, which builds the
/// bundle catalogue from the registry; the name is shared here so configuration,
/// the catalogue and the `/tools` surface cannot spell it differently.
pub const CORE_BUNDLE_NAME: &str = "core";

/// Context-window share, in percent, above which `mode = "auto"` defers.
pub const DEFAULT_AUTO_THRESHOLD_PERCENT: u8 = 10;

/// Default cap on the candidates `tool_search` returns.
pub const DEFAULT_SEARCH_RESULTS: usize = 8;

/// Smallest accepted `search_results`.
pub const MIN_SEARCH_RESULTS: usize = 1;

/// Largest accepted `search_results`.
pub const MAX_SEARCH_RESULTS: usize = 20;

/// Whether a session advertises the whole registry or defers tools
/// (`specs/metatoolspec/SPEC.md` FR-001).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LazyLoadMode {
    /// Advertise the full filtered registry, exactly as before lazy loading
    /// existed (the default, FR-012).
    #[default]
    Off,
    /// Advertise the base set and load the rest on demand (FR-003).
    On,
    /// Decide once per session from the model's context window (FR-013).
    Auto,
}

impl LazyLoadMode {
    /// The mode's configuration spelling: `"off"`, `"on"` or `"auto"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
}

impl std::fmt::Display for LazyLoadMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for LazyLoadMode {
    /// Parse `"off"`, `"on"` or `"auto"`, naming the config key in the error so
    /// a typo sends the reader to `tools.lazy_load.mode`.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ModeVisitor;

        impl Visitor<'_> for ModeVisitor {
            type Value = LazyLoadMode;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("`tools.lazy_load.mode` to be \"off\", \"on\" or \"auto\"")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "off" => Ok(LazyLoadMode::Off),
                    "on" => Ok(LazyLoadMode::On),
                    "auto" => Ok(LazyLoadMode::Auto),
                    other => Err(E::custom(format!(
                        "tools.lazy_load.mode must be \"off\", \"on\" or \"auto\" (got {other:?})"
                    ))),
                }
            }
        }

        deserializer.deserialize_str(ModeVisitor)
    }
}

/// The `tools.lazy_load` block of `codemason.json` (FR-001).
///
/// Every field defaults to the inert value, the whole block is omitted from a
/// serialised config while it is at those defaults, and the numeric fields are
/// clamped as the block is parsed so an out-of-range value from a config file
/// cannot reach the loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsLazyLoadConfig {
    /// Lazy-load mode. Default: [`LazyLoadMode::Off`].
    pub mode: LazyLoadMode,
    /// Bundles advertised from the session's first request without a search
    /// round trip (FR-011). Default: empty.
    pub always_load: Vec<String>,
    /// Share of the model's context window, 0-100, above which `auto` defers.
    /// Default: 10; clamped to 0-100 on load.
    pub auto_threshold_percent: u8,
    /// Maximum candidates `tool_search` returns. Default: 8; clamped to 1-20
    /// on load.
    pub search_results: usize,
}

impl Default for ToolsLazyLoadConfig {
    fn default() -> Self {
        Self {
            mode: LazyLoadMode::Off,
            always_load: Vec::new(),
            auto_threshold_percent: DEFAULT_AUTO_THRESHOLD_PERCENT,
            search_results: DEFAULT_SEARCH_RESULTS,
        }
    }
}

impl ToolsLazyLoadConfig {
    /// `true` when every field is at its default, so the `lazy_load` key can be
    /// omitted from a serialised config (FR-001).
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.mode == LazyLoadMode::Off
            && self.always_load.is_empty()
            && self.auto_threshold_percent == DEFAULT_AUTO_THRESHOLD_PERCENT
            && self.search_results == DEFAULT_SEARCH_RESULTS
    }

    /// Hold every field inside its documented range and normalise the pinned
    /// bundle list (trimmed, empty entries dropped, duplicates removed, order
    /// preserved).
    pub fn clamp(&mut self) {
        self.auto_threshold_percent = self.auto_threshold_percent.min(100);
        self.search_results = self
            .search_results
            .clamp(MIN_SEARCH_RESULTS, MAX_SEARCH_RESULTS);
        let mut bundles: Vec<String> = Vec::with_capacity(self.always_load.len());
        for bundle in &self.always_load {
            let name = bundle.trim();
            if !name.is_empty() && !bundles.iter().any(|kept| kept == name) {
                bundles.push(name.to_string());
            }
        }
        self.always_load = bundles;
    }

    /// [`ToolsLazyLoadConfig::clamp`] as a builder, used by the deserialiser.
    #[must_use]
    fn clamped(mut self) -> Self {
        self.clamp();
        self
    }

    /// Merge `other` (the higher-precedence overlay) into `self`.
    ///
    /// Each field the overlay sets - i.e. leaves at a value other than its
    /// default - replaces the inherited one, so a project file can raise the
    /// threshold, repin bundles or switch the mode on without discarding the
    /// user-global values it does not mention. A field the overlay leaves at
    /// its default keeps the inherited value: an unrelated overlay that never
    /// mentions `lazy_load` deserialises to `mode = "off"` and must not switch
    /// a lower layer's `on` off (the same guard the `websearch` section uses,
    /// and the reason the opt-in booleans of this section OR).
    pub fn merge(&mut self, other: &Self) {
        if other.mode != LazyLoadMode::Off {
            self.mode = other.mode;
        }
        if !other.always_load.is_empty() {
            self.always_load.clone_from(&other.always_load);
        }
        if other.auto_threshold_percent != DEFAULT_AUTO_THRESHOLD_PERCENT {
            self.auto_threshold_percent = other.auto_threshold_percent;
        }
        if other.search_results != DEFAULT_SEARCH_RESULTS {
            self.search_results = other.search_results;
        }
    }
}

/// The parsed shape of the block, read before the range clamp.
#[derive(Deserialize)]
struct RawToolsLazyLoadConfig {
    #[serde(default)]
    mode: LazyLoadMode,
    #[serde(default)]
    always_load: Vec<String>,
    #[serde(default = "default_auto_threshold_percent")]
    auto_threshold_percent: i64,
    #[serde(default = "default_search_results_i64")]
    search_results: i64,
}

/// `serde` default for `auto_threshold_percent`.
const fn default_auto_threshold_percent() -> i64 {
    10
}

/// `serde` default for `search_results`.
const fn default_search_results_i64() -> i64 {
    8
}

impl<'de> Deserialize<'de> for ToolsLazyLoadConfig {
    /// Parse the block, then clamp the numeric fields (FR-001) so an
    /// out-of-range number cannot reach the loader.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawToolsLazyLoadConfig::deserialize(deserializer)?;
        Ok(Self {
            mode: raw.mode,
            always_load: raw.always_load,
            auto_threshold_percent: u8::try_from(raw.auto_threshold_percent.clamp(0, 100))
                .map_err(D::Error::custom)?,
            search_results: usize::try_from(raw.search_results.clamp(1, 20))
                .map_err(D::Error::custom)?,
        }
        .clamped())
    }
}

impl Serialize for ToolsLazyLoadConfig {
    /// Serialise the block field by field, omitting every field that holds its
    /// default so a file that names only `mode` round-trips as it was written.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeMap as _;

        let len = usize::from(self.mode != LazyLoadMode::Off)
            + usize::from(!self.always_load.is_empty())
            + usize::from(self.auto_threshold_percent != DEFAULT_AUTO_THRESHOLD_PERCENT)
            + usize::from(self.search_results != DEFAULT_SEARCH_RESULTS);
        let mut map = serializer.serialize_map(Some(len))?;
        if self.mode != LazyLoadMode::Off {
            map.serialize_entry("mode", &self.mode)?;
        }
        if !self.always_load.is_empty() {
            map.serialize_entry("always_load", &self.always_load)?;
        }
        if self.auto_threshold_percent != DEFAULT_AUTO_THRESHOLD_PERCENT {
            map.serialize_entry("auto_threshold_percent", &self.auto_threshold_percent)?;
        }
        if self.search_results != DEFAULT_SEARCH_RESULTS {
            map.serialize_entry("search_results", &self.search_results)?;
        }
        map.end()
    }
}

// ---------------------------------------------------------------------------
// Process-wide runtime mode (FR-002, FR-012, FR-013)
// ---------------------------------------------------------------------------

/// Discriminant of [`LazyLoadMode::Off`] in [`TOOLS_LAZY_MODE`].
const MODE_OFF: u8 = 0;
/// Discriminant of [`LazyLoadMode::On`] in [`TOOLS_LAZY_MODE`].
const MODE_ON: u8 = 1;
/// Discriminant of [`LazyLoadMode::Auto`] in [`TOOLS_LAZY_MODE`].
const MODE_AUTO: u8 = 2;

/// The process-wide lazy-load mode, synchronised from the config at startup and
/// after `/tools lazy` (FR-002). Starts `off`, so a process that never loaded a
/// config - a unit test, or a library caller - sends the full registry (FR-012).
static TOOLS_LAZY_MODE: AtomicU8 = AtomicU8::new(MODE_OFF);

/// The atomic form of `mode`.
const fn mode_to_u8(mode: LazyLoadMode) -> u8 {
    match mode {
        LazyLoadMode::Off => MODE_OFF,
        LazyLoadMode::On => MODE_ON,
        LazyLoadMode::Auto => MODE_AUTO,
    }
}

/// `mode_to_u8`'s inverse; an unknown discriminant reads as `off`, the inert
/// default (FR-012).
fn mode_from_u8(value: u8) -> LazyLoadMode {
    match value {
        MODE_ON => LazyLoadMode::On,
        MODE_AUTO => LazyLoadMode::Auto,
        _ => LazyLoadMode::Off,
    }
}

/// The process-wide lazy-load mode (FR-002, FR-012).
///
/// Every caller that decides whether to advertise the base set or the whole
/// registry reads this value; with [`LazyLoadMode::Off`] the request is built
/// exactly as it was before lazy loading existed (FR-012).
#[must_use]
pub fn mode() -> LazyLoadMode {
    mode_from_u8(TOOLS_LAZY_MODE.load(Ordering::Relaxed))
}

/// Set the process-wide lazy-load mode without persisting it.
pub fn set_mode(mode: LazyLoadMode) {
    TOOLS_LAZY_MODE.store(mode_to_u8(mode), Ordering::Relaxed);
}

/// Update the process-wide mode from a config value that was already loaded,
/// avoiding a redundant disk read (the `sync_from_config_value` shape the other
/// runtime toggles in this crate use).
pub fn sync_from_config_value(mode: LazyLoadMode) {
    set_mode(mode);
}

/// Load the config and take `tools.lazy_load.mode` from it, falling back to
/// [`LazyLoadMode::Off`] - the inert default (FR-012) - when the config cannot
/// be read.
pub fn sync_from_config() {
    let mode = crate::config::Config::load()
        .map(|config| config.tools.lazy_load.mode)
        .unwrap_or(LazyLoadMode::Off);
    set_mode(mode);
}

/// Persist `mode` to the config source the process loaded and make it the
/// process-wide mode (FR-002).
///
/// The write goes through `Config::set_source_value(&["tools", "lazy_load",
/// "mode"], ...)`, so only that one key changes and the file written is the
/// one the process loaded - the loaded project `.codemason/codemason.json` when
/// it exists, else the user-global config - never a re-serialised merged config
/// that would copy every other layer's values into it. The write also drops the
/// config load cache, so the next [`Config::load`](crate::Config::load) sees it.
///
/// # Arguments
///
/// * `mode` - the mode to persist and to install as the process-wide value.
///
/// # Errors
///
/// Returns an error when the config cannot be loaded or the source file cannot
/// be written; the process-wide mode is left unchanged in that case.
pub fn persist_mode(mode: LazyLoadMode) -> anyhow::Result<()> {
    let config = crate::config::Config::load()
        .context("failed to load config before persisting tools.lazy_load.mode")?;
    config
        .set_source_value(
            &["tools", "lazy_load", "mode"],
            serde_json::json!(mode.as_str()),
        )
        .context("failed to persist tools.lazy_load.mode")?;
    set_mode(mode);
    Ok(())
}

/// Persist the `auto` threshold percent to the config source the process
/// loaded (spec `metatoolspec` FR-002, FR-013).
///
/// `/tools lazy auto:N` writes this beside the mode through
/// `Config::set_source_value(&["tools", "lazy_load", "auto_threshold_percent"],
/// ...)`, so only that key changes. `percent` is the share of the model's
/// context window above which `auto` defers; it is clamped to `0..=100` to
/// match the config parse.
///
/// # Arguments
///
/// * `percent` - the threshold percentage to persist.
///
/// # Errors
///
/// Returns an error when the config cannot be loaded or the source file cannot
/// be written.
pub fn persist_auto_threshold_percent(percent: u8) -> anyhow::Result<()> {
    let config = crate::config::Config::load().context(
        "failed to load config before persisting tools.lazy_load.auto_threshold_percent",
    )?;
    config
        .set_source_value(
            &["tools", "lazy_load", "auto_threshold_percent"],
            serde_json::json!(percent.min(100)),
        )
        .context("failed to persist tools.lazy_load.auto_threshold_percent")?;
    Ok(())
}
