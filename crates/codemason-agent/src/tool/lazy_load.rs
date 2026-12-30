//! Lazy tool loading: the bundle catalogue the deferred surface is grouped by
//! (spec `metatoolspec` FR-015).
//!
//! A tool is never deferred on its own: [`ToolCatalogue`] places every
//! registered tool in exactly one coarse, stable bundle, and `load_tools`
//! appends the whole bundle in one call so a load costs one round trip and one
//! prompt-cache mutation (`specs/metatoolspec/SPEC.md` FR-006, FR-015).
//!
//! Bundles are derived from the registry, never hand-maintained:
//!
//! - the always-sent `core` bundle ([`CORE_TOOLS`], named by
//!   [`codemason_config::CORE_BUNDLE_NAME`]);
//! - one bundle per permission family, the leading segment of
//!   [`Tool::permission_category`] (`file:read` -> `file`, `team:manage` ->
//!   `team`); the family is read from the live `Tool`, never from the tool's
//!   name, because `team_wait` reports `agent:spawn` while its name says
//!   `team_*`;
//! - `mcp:<server-id>` per bridged MCP server, from
//!   [`Tool::mcp_wrapper_info`] (the authoritative source `/tools list`'s
//!   `Source` column uses - a server id containing `_` cannot be recovered from
//!   the mangled tool name);
//! - `plugin:<plugin-id>` per plugin (`plugin_<plugin-id>_<tool>`);
//! - `other` for a tool whose permission category has no leading segment.
//!
//! Section order is `core` first, then the families in alphabetical order, then
//! `mcp:*`, then `plugin:*`; the tools inside a bundle are sorted by name. The
//! catalogue is an immutable snapshot built from one [`ToolRegistry`] read, so a
//! caller that holds it for a cache epoch has frozen bundle membership: a tool
//! registered afterwards is not in the held catalogue (FR-015).
//!
//! Depends on `codemason-config` (the shared `core` bundle name) and the tool
//! registry types in this module.
//!
//! [`ToolCatalogue`]: crate::tool::lazy_load::ToolCatalogue

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use codemason_config::CORE_BUNDLE_NAME;
use tracing::warn;

use crate::llm::ToolDefinition;

use super::{Tool, ToolRegistry};

/// The two meta-tools advertised in the base set while lazy mode is active
/// (FR-005, FR-006): `tool_search` and `load_tools`.
///
/// They are part of the base set whether or not the registry holds them yet (a
/// definition the session may not advertise - a withheld filter - is skipped
/// like any other), so a caller building an [`AdoptedSet`] does not have to
/// thread a second list of names through.
pub const META_TOOLS: &[&str] = &["load_tools", "tool_search"];

/// The tools advertised in the always-sent `core` bundle (FR-003, FR-015).
///
/// The everyday file/shell/search tools a session needs before it can decide
/// anything else - `read`, `Write`, `Edit`, `Bash`, `Glob`, `Grep`, `list` -
/// plus `AskUserQuestion`, which the agent uses to clarify a request instead of
/// guessing, `Skill`, which the system prompt's skill list tells it to call,
/// `agent_complete`, which every sub-agent must call to end its run, and
/// `list_agents` and `wait_agents`, with which an agent follows its sub-agents.
/// Sorted by name (ASCII order, the same order a bundle's tool list
/// uses). A tool named here that is not registered simply contributes nothing.
pub const CORE_TOOLS: &[&str] = &[
    "AskUserQuestion",
    "Bash",
    "Edit",
    "Glob",
    "Grep",
    "Skill",
    "Write",
    "agent_complete",
    "list",
    "list_agents",
    "read",
    "wait_agents",
];

/// Bundle-name prefix of a tool bridged from an MCP server (`mcp:<server-id>`).
pub const MCP_BUNDLE_PREFIX: &str = "mcp:";

/// Bundle-name prefix of a tool registered by a plugin (`plugin:<plugin-id>`).
pub const PLUGIN_BUNDLE_PREFIX: &str = "plugin:";

/// Bundle for a tool whose permission category has no leading segment.
pub const OTHER_BUNDLE_NAME: &str = "other";

/// Bundle name of the code-index tools (the `codeindex` permission family).
pub const CODEINDEX_BUNDLE_NAME: &str = "codeindex";

/// The bundles whose tools join the base set while their subsystem is enabled,
/// independent of `tools.lazy_load.always_load`.
///
/// The code-index tools are a session's everyday search surface while the code
/// index is enabled, so they are advertised from the first request in lazy mode
/// exactly as the core tools are (FR-003). With `code_index.enabled` false the
/// bundle stays deferred like any other.
///
/// # Arguments
///
/// * `config` - the effective configuration for the session.
///
/// # Returns
///
/// The bundle names to add to the base set, in the order they are applied.
#[must_use]
pub fn built_in_base_bundles(config: &codemason_config::Config) -> Vec<String> {
    if config.code_index.enabled {
        vec![CODEINDEX_BUNDLE_NAME.to_string()]
    } else {
        Vec::new()
    }
}

/// One bundle of the deferred catalogue (FR-015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolBundle {
    /// The bundle's name: `core`, a permission family (`file`, `git`, ...),
    /// `mcp:<server-id>` or `plugin:<plugin-id>`.
    pub name: String,
    /// The registered tool names in the bundle, sorted by name.
    pub tools: Vec<String>,
}

impl ToolBundle {
    /// `true` when `tool` is one of the bundle's tools.
    #[must_use]
    pub fn contains(&self, tool: &str) -> bool {
        self.tools.iter().any(|name| name == tool)
    }
}

/// The bundle catalogue: every registered tool placed in exactly one bundle
/// (FR-015).
///
/// Built once from one [`ToolRegistry`] snapshot ([`ToolCatalogue::build`]) and
/// immutable afterwards. Holding it for a session's cache epoch is what freezes
/// bundle membership: a tool registered later is absent from the held catalogue
/// and needs a fresh one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCatalogue {
    /// The bundles in section order (`core`, families, `mcp:*`, `plugin:*`).
    bundles: Vec<ToolBundle>,
    /// Tool name to its index in `bundles`, for [`ToolCatalogue::bundle_of`].
    index: BTreeMap<String, usize>,
}

impl ToolCatalogue {
    /// Build the catalogue from every tool registered in `registry`.
    ///
    /// Section order is `core` first, then the permission families in
    /// alphabetical order, then `mcp:*`, then `plugin:*`; the tools inside a
    /// bundle are sorted by name and no bundle is ever empty (FR-015).
    ///
    /// # Arguments
    ///
    /// * `registry` - the registry to partition; every tool it holds lands in
    ///   exactly one bundle.
    ///
    /// # Returns
    ///
    /// The frozen catalogue.
    #[must_use]
    pub fn build(registry: &ToolRegistry) -> Self {
        let mut by_bundle: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for tool in registry.all_tools() {
            by_bundle
                .entry(tool_bundle_name(&*tool))
                .or_default()
                .push(tool.name().to_string());
        }
        let mut bundles: Vec<ToolBundle> = by_bundle
            .into_iter()
            .map(|(name, mut tools)| {
                tools.sort();
                ToolBundle { name, tools }
            })
            .collect();
        bundles.sort_by(|a, b| {
            bundle_section_rank(&a.name)
                .cmp(&bundle_section_rank(&b.name))
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut index = BTreeMap::new();
        for (position, bundle) in bundles.iter().enumerate() {
            for tool in &bundle.tools {
                index.insert(tool.clone(), position);
            }
        }
        Self { bundles, index }
    }

    /// The bundles, in section order: `core`, the families alphabetically, then
    /// `mcp:*`, then `plugin:*`.
    #[must_use]
    pub fn bundles(&self) -> &[ToolBundle] {
        &self.bundles
    }

    /// The name of the bundle that owns `tool`, or `None` when `tool` is not in
    /// this catalogue.
    #[must_use]
    pub fn bundle_of(&self, tool: &str) -> Option<&str> {
        let position = *self.index.get(tool)?;
        self.bundles
            .get(position)
            .map(|bundle| bundle.name.as_str())
    }

    /// The bundle named `name`, or `None` when the catalogue has no such
    /// bundle.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ToolBundle> {
        self.bundles.iter().find(|bundle| bundle.name == name)
    }

    /// `true` when `tool` is in this catalogue.
    #[must_use]
    pub fn contains(&self, tool: &str) -> bool {
        self.index.contains_key(tool)
    }

    /// The number of tools across every bundle.
    #[must_use]
    pub fn tool_count(&self) -> usize {
        self.index.len()
    }

    /// `true` when the catalogue holds no tool at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

/// The bundle `tool` belongs to (FR-015).
///
/// - a core tool ([`CORE_TOOLS`]) joins `core`;
/// - a bridged MCP tool joins `mcp:<server-id>`, from [`Tool::mcp_wrapper_info`];
/// - a plugin tool (`plugin_<plugin-id>_<tool>`) joins `plugin:<plugin-id>`;
/// - every other tool joins its permission family, the leading segment of
///   [`Tool::permission_category`], or [`OTHER_BUNDLE_NAME`] when the category
///   has no leading segment.
///
/// The Context panel groups its tool lists by this same bundle, so the group
/// headings there name exactly the groups `tool_search` and `/tools list` use.
#[must_use]
pub fn tool_bundle_name(tool: &dyn Tool) -> String {
    let name = tool.name();
    if CORE_TOOLS.contains(&name) {
        return CORE_BUNDLE_NAME.to_string();
    }
    if let Some((server_id, _tool)) = tool.mcp_wrapper_info() {
        return format!("{MCP_BUNDLE_PREFIX}{server_id}");
    }
    if let Some(rest) = name.strip_prefix("plugin_") {
        let plugin_id = rest.split_once('_').map_or(rest, |(id, _tool)| id);
        return format!("{PLUGIN_BUNDLE_PREFIX}{plugin_id}");
    }
    family_of(tool.permission_category()).to_string()
}

/// The leading segment of a permission category (`"file:read"` -> `"file"`), or
/// [`OTHER_BUNDLE_NAME`] when it has none.
fn family_of(category: &str) -> &str {
    let family = category.split(':').next().unwrap_or(category).trim();
    if family.is_empty() {
        OTHER_BUNDLE_NAME
    } else {
        family
    }
}

/// The section rank of a bundle: `core` first, then the permission families,
/// then `mcp:*`, then `plugin:*`.
///
/// The Context panel uses the same rank to order its tool groups, so its groups
/// appear in the order `/tools list` prints their sections.
#[must_use]
pub fn bundle_section_rank(bundle: &str) -> u8 {
    if bundle == CORE_BUNDLE_NAME {
        0
    } else if bundle.starts_with(MCP_BUNDLE_PREFIX) {
        2
    } else if bundle.starts_with(PLUGIN_BUNDLE_PREFIX) {
        3
    } else {
        1
    }
}

// ---------------------------------------------------------------------------
// The session's adopted set (FR-003, FR-004, FR-008)
// ---------------------------------------------------------------------------

/// Why a session's cache epoch was started (FR-016).
///
/// Only an epoch reset may rebuild the advertised array; the reason is carried
/// on the [`AdoptedSet`] so the log line of a reset names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochReason {
    /// The session's first request.
    SessionStart,
    /// `/tools lazy` changed the mode.
    ModeChanged,
    /// `/tools lazy refresh` was run.
    Refresh,
    /// The history was compacted (`/compact`).
    Compaction,
}

impl EpochReason {
    /// The reason's log label: `"session start"`, `"mode changed"`,
    /// `"refresh"` or `"compaction"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SessionStart => "session start",
            Self::ModeChanged => "mode changed",
            Self::Refresh => "refresh",
            Self::Compaction => "compaction",
        }
    }
}

/// The advertised/deferred accounting of one session's adopted set (spec
/// `metatoolspec` FR-018).
///
/// Produced by [`AdoptedSet::accounting`] and read by every surface that
/// reports the advertised, deferred and loaded counts (`tool_info`, the
/// Context panel and `/tools lazy show`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ToolAccounting {
    /// Advertised definitions: the base set plus every tool loaded this epoch.
    pub advertised: usize,
    /// Deferred definitions: deferrable and not adopted.
    pub deferred: usize,
    /// Tools appended to the adopted set by a load this epoch.
    pub loaded: usize,
    /// Estimated bytes of the advertised definitions.
    pub advertised_bytes: u64,
    /// Estimated bytes of the deferred definitions.
    pub deferred_bytes: u64,
}

/// The status an [`AdoptedSet`] gives a tool (FR-017).
///
/// The fifth status of `/tools list`, `not sent`, is a property of the
/// session's *filters* rather than of this set: a tool the session may not
/// advertise is absent from the definitions the set was built from, so
/// [`AdoptedSet::status_of`] returns `None` for it instead of a variant here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptedStatus {
    /// In the base set as a core tool or a meta-tool.
    Sent,
    /// In the base set because its bundle is pinned (`always_load`).
    Pinned,
    /// Appended this epoch by a load.
    Loaded,
    /// Reachable through a load, not advertised.
    Deferred,
}

impl AdoptedStatus {
    /// The status word `/tools list` prints: `"sent"`, `"pinned"`, `"loaded"`
    /// or `"deferred"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Pinned => "pinned",
            Self::Loaded => "loaded",
            Self::Deferred => "deferred",
        }
    }
}

/// One bundle appended to the adopted set by a load this epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedBlock {
    /// The bundle the tools came from (`git`, `mcp:files`, ...), as the load
    /// named it.
    pub bundle: String,
    /// The tool names this load appended, sorted by name (FR-003).
    pub tools: Vec<String>,
}

/// One session's adopted tool set within a cache epoch (FR-003, FR-004,
/// FR-008).
///
/// The adopted set is the single source of the outbound order: the base set in
/// registry-name order, then one contiguous, name-sorted block per load, in load
/// order. Appending is *only ever* appending - a name already adopted is
/// skipped rather than moved or duplicated - so every rebuild keeps the
/// previous array as its prefix (FR-008).
///
/// The set is built from the definitions the *filters* allow a session to
/// advertise (the same array the eager path would send), so a tool those
/// filters withhold can never be adopted by a load (FR-010).
#[derive(Debug, Clone)]
pub struct AdoptedSet {
    /// The cache epoch this set belongs to, assigned by its creator (FR-016).
    epoch: u64,
    /// Why the epoch started.
    reason: EpochReason,
    /// The frozen bundle catalogue this epoch uses (FR-015).
    catalogue: Arc<ToolCatalogue>,
    /// Every definition this session may advertise, indexed by `index`.
    definitions: Arc<Vec<ToolDefinition>>,
    /// Tool name to its position in `definitions`.
    index: BTreeMap<String, usize>,
    /// The base set: sent + pinned names, sorted (registry-name order).
    base: Vec<String>,
    /// Every adopted name (sent, pinned and loaded) with its status.
    statuses: BTreeMap<String, AdoptedStatus>,
    /// One block per load, in load order.
    loaded: Vec<LoadedBlock>,
    /// The resolved definitions, in outbound order (base then loads).
    resolved: Arc<Vec<ToolDefinition>>,
    /// The base set's definitions in outbound order: the epoch's frozen
    /// advertised surface. The system prompt's tool reference is built from it
    /// so a load cannot change the prompt (FR-009).
    base_definitions: Arc<Vec<ToolDefinition>>,
    /// The deferred-bundle manifest, computed once for the epoch (FR-009):
    /// bundle names and tool counts only, never a tool name.
    manifest: String,
    /// Tools already reported as gone from the registry this epoch, so a
    /// mid-epoch disappearance is logged once per tool (FR-021, T-014).
    warned_unregistered: Arc<parking_lot::Mutex<BTreeSet<String>>>,
}

impl AdoptedSet {
    /// Build a session's adopted set for a new cache epoch.
    ///
    /// The base set is the core bundle's tools, the two meta-tools
    /// ([`META_TOOLS`]), the tools of every built-in base bundle
    /// ([`built_in_base_bundles`]) and the tools of every pinned bundle,
    /// restricted to the names `definitions` holds and sorted by name (FR-003,
    /// FR-004, FR-011). A core, meta or built-in base tool that a pinned bundle
    /// also contains stays `sent`, not `pinned`.
    ///
    /// # Arguments
    ///
    /// * `epoch` - the epoch number for this set (FR-016).
    /// * `reason` - why the epoch started.
    /// * `definitions` - the session's advertisable definitions, i.e. the
    ///   array the eager path would send after every filter.
    /// * `catalogue` - the frozen bundle catalogue for this epoch.
    /// * `pinned_bundles` - bundle names from `tools.lazy_load.always_load`; a
    ///   name the catalogue does not have is skipped.
    /// * `built_in_bundles` - bundle names whose tools are always sent while the
    ///   bundle's subsystem is enabled (the code index's `codeindex` bundle).
    ///
    /// # Returns
    ///
    /// The new set, with no loaded blocks yet.
    #[must_use]
    pub fn new(
        epoch: u64,
        reason: EpochReason,
        definitions: Arc<Vec<ToolDefinition>>,
        catalogue: Arc<ToolCatalogue>,
        pinned_bundles: &[String],
        built_in_bundles: &[String],
    ) -> Self {
        let index: BTreeMap<String, usize> = definitions
            .iter()
            .enumerate()
            .map(|(position, definition)| (definition.name.clone(), position))
            .collect();

        // Core tools: the always-sent bundle's members this session may
        // advertise.
        let mut sent: BTreeSet<String> = BTreeSet::new();
        if let Some(core) = catalogue.get(CORE_BUNDLE_NAME) {
            for tool in &core.tools {
                if index.contains_key(tool) {
                    sent.insert(tool.clone());
                }
            }
        }
        for tool in META_TOOLS {
            if index.contains_key(*tool) {
                sent.insert((*tool).to_string());
            }
        }
        // Built-in base bundles (the enabled code index's tools): always sent
        // while the subsystem is on, exactly like the core tools.
        for bundle_name in built_in_bundles {
            let Some(bundle) = catalogue.get(bundle_name.trim()) else {
                continue;
            };
            for tool in &bundle.tools {
                if index.contains_key(tool) {
                    sent.insert(tool.clone());
                }
            }
        }

        // Pinned bundles (FR-011): a tool already in the base stays `sent`.
        let mut pinned: BTreeSet<String> = BTreeSet::new();
        for bundle_name in pinned_bundles {
            let Some(bundle) = catalogue.get(bundle_name.trim()) else {
                continue;
            };
            for tool in &bundle.tools {
                if index.contains_key(tool) && !sent.contains(tool) {
                    pinned.insert(tool.clone());
                }
            }
        }

        let mut statuses: BTreeMap<String, AdoptedStatus> = BTreeMap::new();
        for tool in sent {
            statuses.insert(tool, AdoptedStatus::Sent);
        }
        for tool in pinned {
            statuses.insert(tool, AdoptedStatus::Pinned);
        }
        // A `BTreeMap` iterates by key, so the base set is in registry-name
        // order (FR-004).
        let base: Vec<String> = statuses.keys().cloned().collect();

        let mut set = Self {
            epoch,
            reason,
            catalogue,
            definitions,
            index,
            base,
            statuses,
            loaded: Vec::new(),
            resolved: Arc::new(Vec::new()),
            base_definitions: Arc::new(Vec::new()),
            manifest: String::new(),
            warned_unregistered: Arc::new(parking_lot::Mutex::new(BTreeSet::new())),
        };
        set.rebuild();
        // The epoch's frozen prompt-side inputs (FR-009): the base surface the
        // tool reference lists and the bundle-level manifest. Neither changes
        // when a later load appends to `resolved`.
        set.base_definitions = Arc::clone(&set.resolved);
        set.manifest = deferred_manifest(&set);
        set
    }

    /// Append one bundle's tools to the adopted set (FR-004, FR-006).
    ///
    /// The incoming names are reduced to the ones this session can advertise
    /// (present in `definitions`), not already adopted, sorted by name and
    /// appended as one contiguous block at the end. Names that are unknown,
    /// withheld, duplicated or already adopted are dropped, so appending the
    /// same bundle twice adds nothing the second time and never moves,
    /// duplicates or re-encodes an entry (FR-019).
    ///
    /// # Arguments
    ///
    /// * `bundle` - the bundle the load named, recorded on the block.
    /// * `tools` - the tool names the bundle expands to.
    ///
    /// # Returns
    ///
    /// The names newly appended, sorted; empty when nothing was added (the
    /// resolved array is then untouched, `Arc` and all).
    pub fn append(&mut self, bundle: &str, tools: Vec<String>) -> Vec<String> {
        let mut added: Vec<String> = tools
            .into_iter()
            .filter(|name| self.index.contains_key(name) && !self.statuses.contains_key(name))
            .collect();
        added.sort();
        added.dedup();
        if added.is_empty() {
            return Vec::new();
        }
        for name in &added {
            self.statuses.insert(name.clone(), AdoptedStatus::Loaded);
        }
        self.loaded.push(LoadedBlock {
            bundle: bundle.to_string(),
            tools: added.clone(),
        });
        // Prefix-preserving by construction: `rebuild` walks `base` then each
        // block in push order, and `append` only ever pushes a block at the end.
        self.rebuild();
        added
    }

    /// Rebuild `resolved` from `base` then the loaded blocks, in order.
    fn rebuild(&mut self) {
        let mut resolved: Vec<ToolDefinition> = Vec::new();
        for name in &self.base {
            self.push_definition(name, &mut resolved);
        }
        for block in &self.loaded {
            for name in &block.tools {
                self.push_definition(name, &mut resolved);
            }
        }
        self.resolved = Arc::new(resolved);
    }

    /// Push the definition called `name` onto `out`, when this session has one.
    fn push_definition(&self, name: &str, out: &mut Vec<ToolDefinition>) {
        if let Some(position) = self.index.get(name) {
            out.push(self.definitions[*position].clone());
        }
    }

    /// The cache epoch this set belongs to (FR-016).
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Why the epoch started.
    #[must_use]
    pub fn reason(&self) -> EpochReason {
        self.reason
    }

    /// The base set's names, in registry-name order (FR-003).
    #[must_use]
    pub fn base(&self) -> &[String] {
        &self.base
    }

    /// The blocks loaded this epoch, in load order (FR-003).
    #[must_use]
    pub fn loaded(&self) -> &[LoadedBlock] {
        &self.loaded
    }

    /// The catalogue this epoch's bundles come from (FR-015).
    #[must_use]
    pub fn catalogue(&self) -> &Arc<ToolCatalogue> {
        &self.catalogue
    }

    /// The definitions to advertise, in outbound order: base then loads
    /// (FR-003, FR-004).
    ///
    /// Shared behind an `Arc`, so a steady-state request clones a pointer, not
    /// the definitions (NFR-002).
    #[must_use]
    pub fn resolved(&self) -> Arc<Vec<ToolDefinition>> {
        Arc::clone(&self.resolved)
    }

    /// The outbound definitions for this epoch, with any adopted entry whose
    /// tool the registry no longer holds dropped (FR-015, FR-021; the
    /// unregistered-tool-mid-epoch policy of `specs/metatoolspec/SPEC.md`).
    ///
    /// A tool that disappears from the registry mid-epoch (an MCP server
    /// disconnecting) keeps its position in the adopted set: `base`, `loaded`
    /// and `statuses` are unchanged, so a tool registered again within the same
    /// epoch comes back in the same slot. Only the outbound array omits it, and
    /// one warning per tool per epoch names it and its bundle.
    ///
    /// When every adopted entry is still registered - the steady state - this
    /// returns the cached `Arc` without allocating (NFR-002).
    #[must_use]
    pub fn resolved_live(&self, registry: &ToolRegistry) -> Arc<Vec<ToolDefinition>> {
        let missing: BTreeSet<&str> = self
            .resolved
            .iter()
            .map(|definition| definition.name.as_str())
            .filter(|name| registry.get(name).is_none())
            .collect();
        if missing.is_empty() {
            return Arc::clone(&self.resolved);
        }
        for name in &missing {
            self.warn_once_unregistered(name);
        }
        let live: Vec<ToolDefinition> = self
            .resolved
            .iter()
            .filter(|definition| !missing.contains(definition.name.as_str()))
            .cloned()
            .collect();
        Arc::new(live)
    }

    /// Warn once per epoch that `tool` has left the registry and its definition
    /// is dropped from the outbound array (FR-021's permitted removal).
    fn warn_once_unregistered(&self, tool: &str) {
        let fresh = {
            let mut warned = self.warned_unregistered.lock();
            warned.insert(tool.to_string())
        };
        if !fresh {
            return;
        }
        let bundle = self.catalogue.bundle_of(tool).unwrap_or(OTHER_BUNDLE_NAME);
        warn!(
            tool,
            bundle,
            epoch = self.epoch,
            "adopted tool is no longer registered: dropping its definition from the outbound \
             array and keeping its position (FR-021 permitted removal)"
        );
    }

    /// The base set's definitions in outbound order: the epoch's frozen
    /// advertised surface. The system prompt's tool reference is built from it
    /// so a load cannot change the prompt (spec `metatoolspec` FR-009).
    #[must_use]
    pub fn base_definitions(&self) -> Arc<Vec<ToolDefinition>> {
        Arc::clone(&self.base_definitions)
    }

    /// The deferred-bundle manifest for this epoch (spec `metatoolspec`
    /// FR-009): bundle names and tool counts only, computed once when the epoch
    /// started, so a load cannot change it. Empty when nothing is deferred.
    #[must_use]
    pub fn manifest(&self) -> &str {
        &self.manifest
    }

    /// The advertised/deferred accounting of this adopted set (spec
    /// `metatoolspec` FR-018).
    ///
    /// Every surface that reports a count - `tool_info`, the Context panel and
    /// `/tools lazy show` - reads this one derivation, so none of them
    /// re-derives membership on its own. `advertised` is the resolved array
    /// (base set plus loaded tools), `deferred` is the deferrable tools not
    /// adopted, `loaded` is the tools a load appended this epoch, and the two
    /// byte figures are the same estimate the request-size path uses.
    #[must_use]
    pub fn accounting(&self) -> ToolAccounting {
        let deferred: Vec<&ToolDefinition> = self
            .catalogue
            .bundles()
            .iter()
            .flat_map(|bundle| bundle.tools.iter())
            .filter(|name| self.status_of(name) == Some(AdoptedStatus::Deferred))
            .filter_map(|name| self.definition(name))
            .collect();
        ToolAccounting {
            advertised: self.resolved.len(),
            deferred: deferred.len(),
            loaded: self
                .statuses
                .values()
                .filter(|status| **status == AdoptedStatus::Loaded)
                .count(),
            advertised_bytes: crate::session::history::estimate_tool_definition_bytes(
                self.resolved.as_slice(),
            ),
            deferred_bytes: deferred
                .iter()
                .map(|definition| {
                    crate::session::history::estimate_tool_definition_bytes(std::slice::from_ref(
                        *definition,
                    ))
                })
                .sum(),
        }
    }

    /// The advertised tool names, in outbound order.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.resolved
            .iter()
            .map(|definition| definition.name.as_str())
            .collect()
    }

    /// `true` when `tool` is adopted - in the base set or loaded this epoch.
    #[must_use]
    pub fn contains(&self, tool: &str) -> bool {
        self.statuses.contains_key(tool)
    }

    /// The status of `tool` in this set, or `None` when it is not in the
    /// catalogue, withheld by a filter, or unknown (FR-017).
    ///
    /// `Some(AdoptedStatus::Deferred)` means the tool is in the catalogue and
    /// this session may advertise it, but it has not been adopted yet.
    #[must_use]
    pub fn status_of(&self, tool: &str) -> Option<AdoptedStatus> {
        if let Some(status) = self.statuses.get(tool) {
            return Some(*status);
        }
        (self.index.contains_key(tool) && self.catalogue.contains(tool))
            .then_some(AdoptedStatus::Deferred)
    }

    /// `true` when `tool` is in the catalogue and this session may advertise
    /// it, but it has not been adopted yet.
    #[must_use]
    pub fn is_deferrable(&self, tool: &str) -> bool {
        !self.contains(tool) && self.index.contains_key(tool) && self.catalogue.contains(tool)
    }

    /// The advertisable definition for `tool`, or `None` when this session has
    /// none (unknown, or withheld by a filter).
    #[must_use]
    pub fn definition(&self, tool: &str) -> Option<&ToolDefinition> {
        let position = *self.index.get(tool)?;
        self.definitions.get(position)
    }
}

/// Build the deferred-bundle manifest for `set` (spec `metatoolspec` FR-009).
///
/// One row per catalogue bundle (never `core`) that still has tools deferred in
/// `set`, naming the bundle and how many of its tools are deferred - never an
/// individual tool, so loading a tool cannot change the manifest.
fn deferred_manifest(set: &AdoptedSet) -> String {
    let bundles: Vec<(&str, usize)> = set
        .catalogue
        .bundles()
        .iter()
        .filter(|bundle| bundle.name != CORE_BUNDLE_NAME)
        .filter_map(|bundle| {
            let deferred = bundle
                .tools
                .iter()
                .filter(|name| set.status_of(name) == Some(AdoptedStatus::Deferred))
                .count();
            (deferred > 0).then_some((bundle.name.as_str(), deferred))
        })
        .collect();
    crate::session::prompt_builders::build_deferred_manifest_section(&bundles)
}

/// Maximum length of a tool's one-line summary, in characters (FR-005, FR-038).
pub const SUMMARY_MAX_CHARS: usize = 80;

/// The summary shown for a tool whose description is empty (FR-038).
pub const NO_DESCRIPTION: &str = "(no description)";

/// The one-line summary of a tool's description (FR-005, FR-038).
///
/// The description's first sentence is taken - up to the first `.`, `!` or `?`
/// that ends a sentence (followed by the end of the text, or by whitespace and
/// an uppercase letter, so `e.g.` and mid-word dots do not cut it short) -
/// newlines, tabs and `|` are collapsed to single spaces, runs of whitespace
/// become one space, and the result is capped at [`SUMMARY_MAX_CHARS`]
/// characters with a trailing `…`. A description with nothing to show yields
/// [`NO_DESCRIPTION`].
///
/// `tool_search` returns this as a candidate's summary (never the full
/// description, never a schema), and the `/tools list` Summary column is the
/// same cell (FR-038).
#[must_use]
pub fn summary(description: &str) -> String {
    let collapsed = description
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' | '|' => ' ',
            other => other,
        })
        .collect::<String>();
    let flat = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return NO_DESCRIPTION.to_string();
    }

    let chars: Vec<(usize, char)> = flat.char_indices().collect();
    let mut end = flat.len();
    for (position, &(index, c)) in chars.iter().enumerate() {
        if !matches!(c, '.' | '!' | '?') {
            continue;
        }
        let ends_sentence = match chars.get(position + 1) {
            None => true,
            Some(&(next_index, next)) if next.is_whitespace() => {
                let rest = flat[next_index..].trim_start();
                rest.is_empty() || rest.chars().next().is_some_and(char::is_uppercase)
            }
            Some(_) => false,
        };
        if ends_sentence {
            end = index + c.len_utf8();
            break;
        }
    }

    let sentence = &flat[..end];
    if sentence.chars().count() <= SUMMARY_MAX_CHARS {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(SUMMARY_MAX_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// The catalogue bundles named by `tools.lazy_load.always_load` that this
/// catalogue knows, and the names it does not (spec `metatoolspec` FR-011).
///
/// The known names (trimmed, in config order) are the bundles to pin; an
/// unknown name is *ignored* by the loader - a typo in a pin must never fail
/// the session - and returned separately so the caller logs one warning per
/// unknown name at epoch reset.
///
/// # Arguments
///
/// * `catalogue` - the epoch's frozen bundle catalogue.
/// * `requested` - the raw `tools.lazy_load.always_load` list.
///
/// # Returns
///
/// `(known, unknown)` - the bundle names the catalogue has and the ones it does
/// not.
#[must_use]
pub fn resolve_pinned_bundles(
    catalogue: &ToolCatalogue,
    requested: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for name in requested {
        let trimmed = name.trim();
        if catalogue.get(trimmed).is_some() {
            known.push(trimmed.to_string());
        } else {
            unknown.push(name.clone());
        }
    }
    (known, unknown)
}

/// A call to a deferred tool the session has not loaded (spec `metatoolspec`
/// FR-020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredTool {
    /// The deferred tool the model called.
    pub tool: String,
    /// The bundle that owns it in the session's frozen catalogue.
    pub bundle: String,
}

/// The refusal for a call to a deferred tool the session has not loaded
/// (FR-020), or `None` when the call is fine to run.
///
/// A call is refused when lazy loading is active for the session, the tool is
/// in the session's frozen catalogue *and* its advertisable definitions, and the
/// adopted set does not advertise it - i.e. it is deferrable and not loaded.
/// With lazy mode `off` (no adopted set) nothing is deferred, so this never
/// refuses; a tool outside the catalogue, or one a filter withholds, is left to
/// the existing unknown-tool path.
///
/// This only reads the adopted set: the refusal leaves it, and the advertised
/// array, unchanged.
#[must_use]
pub fn deferred_tool_call(
    registry: &ToolRegistry,
    session_id: &str,
    name: &str,
) -> Option<DeferredTool> {
    let set = registry.adopted_sets().get(session_id)?;
    if !set.is_deferrable(name) {
        return None;
    }
    let bundle = set
        .catalogue()
        .bundle_of(name)
        .unwrap_or(OTHER_BUNDLE_NAME)
        .to_string();
    Some(DeferredTool {
        tool: name.to_string(),
        bundle,
    })
}

/// Per-session adopted tool sets, keyed by session id (FR-003, FR-004).
///
/// One store lives on the [`SessionProcessor`](crate::session::processor::SessionProcessor);
/// every session has at most one [`AdoptedSet`], replaced only by an epoch
/// reset (FR-016). Reads hand back a cheap clone (the set's heavy fields are
/// `Arc`s), so a caller can inspect a set without holding the lock.
#[derive(Debug, Default)]
pub struct AdoptedSetStore {
    sets: parking_lot::RwLock<HashMap<String, AdoptedSet>>,
    /// Per-session `auto` mode decision (spec `metatoolspec` FR-013): `true`
    /// defers the tool definitions, `false` sends the eager array. Taken once
    /// at the session's first request and never re-taken, so a session cannot
    /// flip between the two on later turns.
    auto_decisions: parking_lot::RwLock<HashMap<String, bool>>,
    /// Sessions already warned about a lazy-load resolution failure in the
    /// current epoch (spec `metatoolspec` FR-014): the fail-open notice is
    /// emitted once per session per epoch, never on every turn.
    failure_warned: parking_lot::RwLock<HashSet<String>>,
    /// Sessions whose sets are built without the tools that hand a workflow to
    /// the editor, so that neither the deferred list, `tool_search` nor
    /// `load_tools` has them, nor `tool_info` lists them. Kept when a set is
    /// dropped: it says something about the session, whatever the mode. Only
    /// [`Self::remove`] forgets it.
    without_editor_tools: parking_lot::RwLock<HashSet<String>>,
    /// The sessions whose sets have `desk_look`, kept as long and for the same reason.
    with_desk_tool: parking_lot::RwLock<HashSet<String>>,
    /// The sessions whose agent has a tool limit, kept as long and for the same
    /// reason as `without_editor_tools`.
    tool_limits: parking_lot::RwLock<HashMap<String, crate::agent::ToolLimit>>,
    /// The rules of the sessions whose agent has some, for a tool that runs other
    /// tools ([`Self::refusal`]).
    agent_rules: parking_lot::RwLock<
        HashMap<String, std::sync::Arc<crate::session::permissions::AgentRules>>,
    >,
}

/// Test seam for the lazy-load fail-open path (spec `metatoolspec` FR-014).
///
/// When armed, the lazy stages of a turn report this failure instead of
/// resolving the session's set, so a test can exercise the fallback. It is
/// never armed in production.
static RESOLVE_FAILURE: OnceLock<parking_lot::RwLock<Option<String>>> = OnceLock::new();

/// The failure-injection slot.
fn resolve_failure_slot() -> &'static parking_lot::RwLock<Option<String>> {
    RESOLVE_FAILURE.get_or_init(|| parking_lot::RwLock::new(None))
}

/// Arm (or disarm with `None`) the lazy-resolution failure used by tests of the
/// fail-open path (spec `metatoolspec` FR-014).
///
/// Never armed in production: the slot is `None` and the lazy stages resolve
/// normally.
#[doc(hidden)]
pub fn set_resolve_failure(reason: Option<&str>) {
    *resolve_failure_slot().write() = reason.map(str::to_string);
}

/// The armed lazy-resolution failure, if any (spec `metatoolspec` FR-014).
#[must_use]
pub fn resolve_failure() -> Option<String> {
    resolve_failure_slot().read().clone()
}

impl AdoptedSetStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The session's adopted set, if it has one.
    #[must_use]
    pub fn get(&self, session_id: &str) -> Option<AdoptedSet> {
        self.sets.read().get(session_id).cloned()
    }

    /// Install `set` as the session's adopted set.
    ///
    /// A set with a new epoch is an epoch reset and replaces the current one
    /// outright (FR-016). A replacement within the *same* epoch is checked
    /// against FR-021: if it would remove, reorder or re-encode an entry
    /// already advertised, the change is refused, the previous array is kept
    /// and one warning names the entry and the attempted change.
    ///
    /// # Returns
    ///
    /// `true` when `set` was installed, `false` when the guard refused it.
    pub fn install(&self, session_id: &str, set: AdoptedSet) -> bool {
        self.install_with(session_id, set, &|_| true)
    }

    /// Install `set` as the session's adopted set, with the FR-021 guard told
    /// which tool names the registry still holds.
    ///
    /// A same-epoch replacement that drops an entry whose tool is no longer
    /// registered is a *permitted* removal (FR-021's exception, T-014): the
    /// change is accepted, one warning names the entry, and the remaining
    /// entries keep their order. Any other removal, reorder or re-encoding is
    /// still refused and the previous array kept.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose set is being replaced.
    /// * `set` - the replacement set.
    /// * `is_registered` - whether a tool name is still in the registry; pass
    ///   `&|_| true` when no registry is at hand ([`Self::install`]).
    ///
    /// # Returns
    ///
    /// `true` when `set` was installed, `false` when the guard refused it.
    pub fn install_with(
        &self,
        session_id: &str,
        set: AdoptedSet,
        is_registered: &dyn Fn(&str) -> bool,
    ) -> bool {
        let mut sets = self.sets.write();
        if let Some(current) = sets.get(session_id)
            && current.epoch() == set.epoch()
            && let Some(violation) =
                prefix_violation_with(&current.resolved, &set.resolved, is_registered)
        {
            warn!(
                session_id,
                entry = %violation.entry,
                change = violation.change.label(),
                "refusing a lazy-load change that would have {} an adopted tool; the previous tool array is kept (FR-021)",
                violation.change.label()
            );
            return false;
        }
        sets.insert(session_id.to_string(), set);
        true
    }

    /// Rebuild the session's adopted set as a new cache epoch (FR-016).
    ///
    /// This is the one operation permitted to replace the advertised array
    /// outright (FR-021): it starts the next epoch (the previous epoch + 1, or
    /// 1 for a session with no set), builds a fresh [`AdoptedSet`] from
    /// `definitions`, `catalogue`, `pinned_bundles` and `built_in_bundles`, and
    /// installs it. The caller logs the reset naming `reason`.
    ///
    /// # Returns
    ///
    /// The new set, as installed.
    pub fn reset(
        &self,
        session_id: &str,
        reason: EpochReason,
        definitions: Arc<Vec<ToolDefinition>>,
        catalogue: Arc<ToolCatalogue>,
        pinned_bundles: &[String],
        built_in_bundles: &[String],
    ) -> AdoptedSet {
        let mut sets = self.sets.write();
        let epoch = sets
            .get(session_id)
            .map_or(1, |set| set.epoch().saturating_add(1));
        let set = AdoptedSet::new(
            epoch,
            reason,
            definitions,
            catalogue,
            pinned_bundles,
            built_in_bundles,
        );
        // A new epoch may warn about a lazy-load failure again (FR-014).
        self.failure_warned.write().remove(session_id);
        sets.insert(session_id.to_string(), set.clone());
        set
    }

    /// The session's recorded `auto` decision (FR-013), once its first request
    /// has run: `Some(true)` defers the tool definitions, `Some(false)` sends
    /// the eager array, `None` before the first request.
    #[must_use]
    pub fn auto_decision(&self, session_id: &str) -> Option<bool> {
        self.auto_decisions.read().get(session_id).copied()
    }

    /// Record the session's `auto` decision (FR-013).
    ///
    /// Only the first decision for a session is kept: a later call is ignored
    /// and returns `false`, so the session's choice cannot flip between
    /// deferring and eager on later turns.
    ///
    /// # Returns
    ///
    /// `true` when this call recorded the decision, `false` when one was
    /// already recorded.
    pub fn set_auto_decision(&self, session_id: &str, defer: bool) -> bool {
        let mut decisions = self.auto_decisions.write();
        if decisions.contains_key(session_id) {
            return false;
        }
        decisions.insert(session_id.to_string(), defer);
        true
    }

    /// Set whether the session's next sets go without the tools that hand a
    /// workflow to the editor.
    ///
    /// # Returns
    ///
    /// `true` when that changed, so the current set must be rebuilt.
    pub fn withhold_editor_tools(&self, session_id: &str, withheld: bool) -> bool {
        let mut sessions = self.without_editor_tools.write();
        if withheld {
            sessions.insert(session_id.to_string())
        } else {
            sessions.remove(session_id)
        }
    }

    /// Whether the session goes without the tools that hand a workflow to the
    /// editor ([`Self::withhold_editor_tools`]).
    #[must_use]
    pub fn editor_tools_withheld(&self, session_id: &str) -> bool {
        self.without_editor_tools.read().contains(session_id)
    }

    /// Set whether the session's next sets have `desk_look`.
    ///
    /// # Returns
    ///
    /// `true` when that changed, so the current set must be rebuilt.
    pub fn offer_desk_tool(&self, session_id: &str, offered: bool) -> bool {
        let mut sessions = self.with_desk_tool.write();
        if offered {
            sessions.insert(session_id.to_string())
        } else {
            sessions.remove(session_id)
        }
    }

    /// Whether the session's sets have `desk_look` ([`Self::offer_desk_tool`]).
    #[must_use]
    pub fn offers_desk_tool(&self, session_id: &str) -> bool {
        self.with_desk_tool.read().contains(session_id)
    }

    /// Set the tool limit of the session's agent for its next sets.
    ///
    /// # Returns
    ///
    /// `true` when that changed, so the current set must be rebuilt.
    pub fn limit_tools(&self, session_id: &str, limit: crate::agent::ToolLimit) -> bool {
        let mut limits = self.tool_limits.write();
        let before = if limit == crate::agent::ToolLimit::None {
            limits.remove(session_id)
        } else {
            limits.insert(session_id.to_string(), limit)
        };
        before.unwrap_or_default() != limit
    }

    /// The tool limit of the session's agent ([`Self::limit_tools`]).
    #[must_use]
    pub fn tool_limit(&self, session_id: &str) -> crate::agent::ToolLimit {
        let limits = self.tool_limits.read();
        limits.get(session_id).copied().unwrap_or_default()
    }

    /// Set the rules of the session's agent.
    pub fn set_agent_rules(
        &self,
        session_id: &str,
        rules: Option<std::sync::Arc<crate::session::permissions::AgentRules>>,
    ) {
        let mut all = self.agent_rules.write();
        match rules {
            Some(rules) => all.insert(session_id.to_string(), rules),
            None => all.remove(session_id),
        };
    }

    /// Why the session's agent may not make this call, by its tool limit
    /// ([`Self::limit_tools`]) and its rules ([`Self::set_agent_rules`]). For a tool
    /// that runs other tools: those calls do not pass the dispatch.
    #[must_use]
    pub fn refusal(
        &self,
        session_id: &str,
        permission: &str,
        tool_name: &str,
        input: &serde_json::Value,
    ) -> Option<String> {
        let limit = self.tool_limit(session_id);
        if !limit.allows(tool_name) {
            return Some(limit.refusal(tool_name, "the agent of this session"));
        }
        let rules = self.agent_rules.read().get(session_id).cloned()?;
        rules
            .deny(permission, tool_name, input)
            .then(|| rules.refusal(tool_name))
    }

    /// Forget the session, which is over, returning its adopted set if it had one.
    ///
    /// Its `auto` decision is dropped with it: a closed session's choice is no
    /// longer needed, and a new session starts undecided. So is what
    /// [`Self::withhold_editor_tools`] and [`Self::limit_tools`] have noted. Should the session go on all the
    /// same, its next turn notes that again and builds its set anew.
    pub fn remove(&self, session_id: &str) -> Option<AdoptedSet> {
        self.without_editor_tools.write().remove(session_id);
        self.with_desk_tool.write().remove(session_id);
        self.tool_limits.write().remove(session_id);
        self.agent_rules.write().remove(session_id);
        self.end_epoch(session_id)
    }

    /// Drop the adopted set and the `auto` decision of a session that goes on,
    /// because the lazy mode is off, returning the set if there was one.
    pub fn end_epoch(&self, session_id: &str) -> Option<AdoptedSet> {
        self.auto_decisions.write().remove(session_id);
        self.failure_warned.write().remove(session_id);
        self.sets.write().remove(session_id)
    }

    /// Drop the session's adopted set but keep its `auto` decision (FR-013) and
    /// its fail-open warning record (FR-014).
    ///
    /// Used when the session is not deferring right now (an `auto` session
    /// that chose the eager array): the decision must not be forgotten, or the
    /// session would be re-decided on its next turn.
    pub fn remove_set(&self, session_id: &str) -> Option<AdoptedSet> {
        self.sets.write().remove(session_id)
    }

    /// Record that `session_id` has been warned about a lazy-load failure in
    /// the current epoch (FR-014).
    ///
    /// # Returns
    ///
    /// `true` the first time for a session in an epoch - the caller should emit
    /// the notice - and `false` on every later call.
    pub fn mark_failure_warned(&self, session_id: &str) -> bool {
        self.failure_warned.write().insert(session_id.to_string())
    }

    /// Drop every session's adopted set and `auto` decision. The sessions go on, so
    /// those without the tools of the workflow editor stay without them.
    pub fn clear(&self) {
        self.auto_decisions.write().clear();
        self.failure_warned.write().clear();
        self.sets.write().clear();
    }

    /// Append a bundle to the session's adopted set under the store's write
    /// lock, returning the newly added names, or `None` when the session has no
    /// set.
    ///
    /// The change is checked against FR-021: if appending would not leave the
    /// previous array as the new array's prefix - which [`AdoptedSet::append`]
    /// rules out by construction, so this is the runtime check on any future
    /// change to that method - the change is refused, the previous array is
    /// kept, one warning names the entry and the attempted change, and the
    /// result is empty.
    pub fn append(
        &self,
        session_id: &str,
        bundle: &str,
        tools: Vec<String>,
    ) -> Option<Vec<String>> {
        let mut sets = self.sets.write();
        let set = sets.get_mut(session_id)?;
        let previous = set.clone();
        let added = set.append(bundle, tools);
        if let Some(violation) = prefix_violation(&previous.resolved, &set.resolved) {
            warn!(
                session_id,
                entry = %violation.entry,
                change = violation.change.label(),
                bundle,
                "refusing a bundle load that would have {} an adopted tool; the previous tool array is kept (FR-021)",
                violation.change.label()
            );
            *set = previous;
            return Some(Vec::new());
        }
        Some(added)
    }

    /// How many sessions currently have an adopted set.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sets.read().len()
    }

    /// `true` when no session has an adopted set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sets.read().is_empty()
    }
}

// ---------------------------------------------------------------------------
// The prefix guard and the epoch reset (FR-016, FR-021)
// ---------------------------------------------------------------------------

/// What an adopted-set change did to an entry already advertised this epoch
/// (FR-021).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixChange {
    /// The entry is no longer in the array.
    Removed,
    /// The entry moved to a different position.
    Reordered,
    /// The entry's name stayed in place but its definition changed.
    Reencoded,
}

impl PrefixChange {
    /// The change's label for the warning a refusal logs: `"removed"`,
    /// `"reordered"` or `"re-encoded"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::Reordered => "reordered",
            Self::Reencoded => "re-encoded",
        }
    }
}

/// The first way a change to the adopted set broke the append-only rule
/// (FR-021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixViolation {
    /// The name of the first entry of the previous array the change touched.
    pub entry: String,
    /// What the change did to it.
    pub change: PrefixChange,
}

/// The first way `next` fails to extend `previous` (FR-021), treating the
/// removal of a tool the registry no longer holds as permitted.
///
/// `None` means `previous` reaches `next` by appending: every previous entry
/// that is still registered appears in the same order, unchanged (name,
/// description and parameter schema identical), and the only entries absent
/// from `next` are ones `is_registered` reports as gone from the registry. An
/// entry removed, reordered or re-encoded while still registered yields the
/// offending entry and what happened to it.
///
/// # Arguments
///
/// * `previous` - the array a previous request established.
/// * `next` - the array the change would send.
/// * `is_registered` - whether a tool name is still in the registry.
#[must_use]
pub fn prefix_violation_with(
    previous: &[ToolDefinition],
    next: &[ToolDefinition],
    is_registered: &dyn Fn(&str) -> bool,
) -> Option<PrefixViolation> {
    let same_definition = |left: &ToolDefinition, right: &ToolDefinition| {
        left.name == right.name
            && left.description == right.description
            && left.parameters == right.parameters
    };
    let mut next_index = 0;
    for old in previous {
        if let Some(candidate) = next.get(next_index) {
            if same_definition(old, candidate) {
                next_index += 1;
                continue;
            }
            if old.name == candidate.name {
                return Some(PrefixViolation {
                    entry: old.name.clone(),
                    change: PrefixChange::Reencoded,
                });
            }
        }
        if !is_registered(&old.name) {
            // Permitted removal (FR-021's exception): the tool left the
            // registry mid-epoch, so its entry is dropped from the outbound
            // array and every later entry keeps its position.
            continue;
        }
        let change = if next[next_index..]
            .iter()
            .any(|definition| definition.name == old.name)
        {
            PrefixChange::Reordered
        } else {
            PrefixChange::Removed
        };
        return Some(PrefixViolation {
            entry: old.name.clone(),
            change,
        });
    }
    None
}

/// The first way `next` fails to extend `previous` (FR-021).
///
/// `None` means `previous` is a prefix of `next` entry for entry: same names
/// in the same order, and every one of them unchanged (name, description and
/// parameter schema identical), so a request built from `next` keeps the
/// prompt-cache prefix a request built from `previous` established. Any
/// removal, reorder or re-encoding yields the offending entry and what
/// happened to it.
///
/// This is [`prefix_violation_with`] with every tool treated as registered;
/// [`AdoptedSetStore::install_with`] is the registry-aware entry point that
/// permits a mid-epoch disappearance.
#[must_use]
pub fn prefix_violation(
    previous: &[ToolDefinition],
    next: &[ToolDefinition],
) -> Option<PrefixViolation> {
    prefix_violation_with(previous, next, &|_| true)
}
