//! The `load_tools` meta-tool: append deferred tools or whole bundles to the
//! session's adopted set (spec `metatoolspec` FR-006, FR-010, FR-019).
//!
//! `load_tools` is the loading half of lazy tool loading. A call names `tools`
//! (an array of tool names) and/or `bundles` (an array of bundle names); each
//! entry is resolved against the session's frozen bundle catalogue, and the
//! definitions not yet adopted are appended to the end of the adopted set - one
//! contiguous, name-sorted block per bundle - so the next request's tool array
//! is a strict extension of this one (FR-008, FR-021).
//!
//! Validation comes before any change (FR-010): an unknown tool or bundle, a
//! tool this session's filters withhold (a forge family the checkout is not on,
//! a denied allowlist entry, a loop tool set, the sub-agent interactive-tool
//! block), or an alias spelling that resolves onto such a tool fails the whole
//! call with an error naming the offending entry and the reason, and the
//! adopted set is left untouched.
//!
//! An entry that names a tool already advertised (base set, pinned, or loaded
//! earlier this epoch) succeeds and is reported as `already_loaded`; nothing is
//! appended and the outbound array is unchanged (FR-019).
//!
//! The session's adopted set is read and appended through
//! `ctx.tool_registry.adopted_sets()`, the same store the agent loop builds the
//! outbound array from.

use anyhow::Result;
use serde_json::{Value, json};

use super::alias_table::AliasTable;
use super::lazy_load::AdoptedSet;
use super::{Tool, ToolContext, ToolOutput};

/// Machine-readable reason for a call whose arguments are missing, empty or of
/// the wrong JSON type (FR-006).
pub const REASON_INVALID_ARGUMENTS: &str = "invalid_arguments";
/// Machine-readable reason for a `tools` entry naming no registered tool
/// (FR-010).
pub const REASON_UNKNOWN_TOOL: &str = "unknown_tool";
/// Machine-readable reason for a `bundles` entry naming no catalogue bundle
/// (FR-010).
pub const REASON_UNKNOWN_BUNDLE: &str = "unknown_bundle";
/// Machine-readable reason for an entry the session's filters withhold (FR-010).
pub const REASON_WITHHELD: &str = "withheld";
/// Machine-readable reason for a call while lazy loading has not started for
/// the session (lazy mode `off`).
pub const REASON_LAZY_LOAD_INACTIVE: &str = "lazy_load_inactive";

/// Loads deferred tools or whole bundles into the advertised tool set.
pub struct LoadToolsTool;

#[async_trait::async_trait]
impl Tool for LoadToolsTool {
    fn name(&self) -> &'static str {
        "load_tools"
    }

    /// Returns the generated description of the tool (FR-016).
    ///
    /// It names every property in [`Self::parameters_schema`];
    /// `test_tool_descriptions` asserts that each one appears here.
    fn description(&self) -> &'static str {
        "Load deferred tools so you can call them. Only available while lazy tool loading is \
         on: the session advertises a small core set and keeps the rest of the registered tools \
         in a deferred catalogue. Call this with `tools` (an array of tool names, for example \
         [\"git_status\"]) and/or `bundles` (an array of bundle names, for example [\"git\"] \
         or [\"file\"]) - at least one of the two. Each bundle is appended as one contiguous \
         block in registry-name order, at the END of the tool array, so the prompt prefix \
         stays stable; the loaded tools are callable on the very next step. Names not yet \
         loaded are appended; a tool that is already advertised (base set, pinned, or loaded \
         earlier this session) is reported as `already loaded` and changes nothing. Call \
         `tool_search` first when you do not know the exact tool or bundle name. An unknown \
         name, or a tool this session's filters withhold (for example the GitHub tools on a \
         GitLab checkout), fails the whole call and loads nothing. A parameter this schema \
         does not declare is refused, not ignored."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "tools": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Tool names to load (for example [\"git_status\"])"
                },
                "bundles": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Bundle names to load in one block (for example [\"git\"])"
                }
            },
            "additionalProperties": false
        })
    }

    /// Loading is bookkeeping over the session's own adopted set: it changes
    /// nothing outside the session and needs no permission prompt, so it is
    /// classified `none` like `tool_search` and `tool_info`.
    fn permission_category(&self) -> &'static str {
        "none"
    }

    /// Validates `input` and appends the requested tools to the session's
    /// adopted set (FR-006, FR-010, FR-019).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The call carries a property the schema does not declare
    /// - Neither `tools` nor `bundles` holds an entry, or either is not an
    ///   array of strings (`reason_code: invalid_arguments`)
    /// - A `tools` entry names no registered tool (`reason_code: unknown_tool`)
    /// - A `bundles` entry names no catalogue bundle (`reason_code:
    ///   unknown_bundle`)
    /// - A tool or bundle is withheld by the session's filters (forge family,
    ///   agent allowlist, loop tool set, sub-agent interactive block)
    ///   (`reason_code: withheld`)
    /// - Lazy loading has not started for this session (`reason_code:
    ///   lazy_load_inactive`)
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let schema = self.parameters_schema();
        super::param_schema::validate_tool_input(&schema, &input)?;

        let requested_tools = string_array(&input, "tools")?;
        let requested_bundles = string_array(&input, "bundles")?;
        if requested_tools.is_empty() && requested_bundles.is_empty() {
            return Err(super::param_schema::reason_error(
                REASON_INVALID_ARGUMENTS,
                "`load_tools` needs at least one `tools` entry or one `bundles` entry (for example \
                 {\"bundles\": [\"git\"]} or {\"tools\": [\"git_status\"]}).",
            ));
        }

        let Some(set) = ctx.tool_registry.adopted_sets().get(&ctx.session_id) else {
            return Err(super::param_schema::reason_error(
                REASON_LAZY_LOAD_INACTIVE,
                "Lazy tool loading is not active for this session: every registered tool is \
                 already advertised, so there is nothing to load.",
            ));
        };

        let alias_table = ctx
            .config
            .as_ref()
            .map_or_else(AliasTable::default, |config| {
                AliasTable::from_tools_config(&config.tools)
            });
        let forge = session_forge(ctx).await;

        // Validation phase: nothing is appended until every entry has passed
        // (FR-010: a refused call leaves the adopted set unchanged). Each block
        // is one bundle's tools, in first-appearance order.
        let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
        for requested in &requested_tools {
            let name = validate_tool(&set, &alias_table, forge, requested)?;
            let bundle = set
                .catalogue()
                .bundle_of(&name)
                .unwrap_or(super::lazy_load::OTHER_BUNDLE_NAME)
                .to_string();
            push_block_entry(&mut blocks, &bundle, name);
        }
        for requested in &requested_bundles {
            let (bundle, tools) = validate_bundle(&set, &alias_table, forge, requested)?;
            for name in tools {
                push_block_entry(&mut blocks, &bundle, name);
            }
        }

        // Append phase: one `AdoptedSetStore::append` per bundle, so each
        // bundle lands as one contiguous, name-sorted block (FR-003, FR-006).
        let store = ctx.tool_registry.adopted_sets();
        let mut loaded: Vec<(String, String)> = Vec::new();
        let mut already_loaded: Vec<String> = Vec::new();
        for (bundle, mut names) in blocks {
            names.sort();
            names.dedup();
            let mut fresh: Vec<String> = Vec::new();
            for name in names {
                if set.contains(&name) {
                    already_loaded.push(name);
                } else {
                    fresh.push(name);
                }
            }
            if fresh.is_empty() {
                continue;
            }
            for name in store
                .append(&ctx.session_id, &bundle, fresh)
                .unwrap_or_default()
            {
                loaded.push((name, bundle.clone()));
            }
        }
        already_loaded.sort();
        already_loaded.dedup();

        let appended = loaded.len();
        let mut content = if appended > 0 {
            format!(
                "Loaded {appended} tool(s), appended to the end of the tool array for the next \
                 step:\n"
            )
        } else {
            "Nothing new to load: every requested tool is already advertised.\n".to_string()
        };
        for (name, bundle) in &loaded {
            content.push_str(&format!("- `{name}` (bundle `{bundle}`)\n"));
        }
        if !already_loaded.is_empty() {
            let names = already_loaded
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ");
            content.push_str(&format!("Already loaded (unchanged): {names}.\n"));
        }
        if appended > 0 {
            content.push_str("Call the loaded tool(s) directly on the next step.");
        }

        Ok(ToolOutput {
            content,
            metadata: Some(json!({
                "loaded": loaded
                    .iter()
                    .map(|(name, bundle)| json!({ "name": name, "bundle": bundle }))
                    .collect::<Vec<_>>(),
                "already_loaded": already_loaded,
                "appended": appended,
            })),
        })
    }
}

/// Read an optional array-of-strings parameter.
fn string_array(input: &Value, key: &str) -> Result<Vec<String>> {
    let Some(value) = input.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(array) = value.as_array() else {
        return Err(super::param_schema::reason_error(
            REASON_INVALID_ARGUMENTS,
            format!("`{key}` must be an array of strings."),
        ));
    };
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let Some(text) = item.as_str() else {
            return Err(super::param_schema::reason_error(
                REASON_INVALID_ARGUMENTS,
                format!("`{key}` must be an array of strings; got {item}."),
            ));
        };
        out.push(text.to_string());
    }
    Ok(out)
}

/// Add `name` to the block for `bundle`, creating the block on first use.
fn push_block_entry(blocks: &mut Vec<(String, Vec<String>)>, bundle: &str, name: String) {
    match blocks.iter_mut().find(|(existing, _)| existing == bundle) {
        Some((_, names)) => names.push(name),
        None => blocks.push((bundle.to_string(), vec![name])),
    }
}

/// The hosting system of the session's checkout, for the forge filter
/// (FR-010); `None` when it is not a GitHub or GitLab checkout.
async fn session_forge(ctx: &ToolContext) -> Option<crate::project::RemoteKind> {
    let dir = ctx.working_dir.clone();
    let gitlab_host = ctx
        .config
        .as_ref()
        .and_then(|config| config.gitlab.instance_url.clone());
    let github_hosts = ctx
        .config
        .as_ref()
        .map_or_else(Vec::new, |config| config.vcs.github.hosts.clone());
    tokio::task::spawn_blocking(move || {
        crate::project::detect_remote_kind_with_hosts(&dir, gitlab_host.as_deref(), &github_hosts)
    })
    .await
    .ok()
    .flatten()
}

/// The display name of a forge kind.
const fn forge_label(kind: crate::project::RemoteKind) -> &'static str {
    match kind {
        crate::project::RemoteKind::GitHub => "GitHub",
        crate::project::RemoteKind::GitLab => "GitLab",
    }
}

/// The display name of the checkout's forge, for a refusal message.
const fn checkout_label(kind: Option<crate::project::RemoteKind>) -> &'static str {
    match kind {
        Some(kind) => forge_label(kind),
        None => "not on GitHub or GitLab",
    }
}

/// Validate one `tools` entry and return the catalogue name to load (FR-010).
///
/// An alias spelling resolving onto a registered tool is validated as that
/// tool, so an alias cannot smuggle in a withheld tool.
fn validate_tool(
    set: &AdoptedSet,
    alias_table: &AliasTable,
    forge: Option<crate::project::RemoteKind>,
    requested: &str,
) -> Result<String> {
    if requested.trim().is_empty() {
        return Err(super::param_schema::reason_error(
            REASON_UNKNOWN_TOOL,
            "a `tools` entry is an empty string; name a registered tool.",
        ));
    }
    let catalogue = set.catalogue();
    let name = if catalogue.contains(requested) {
        requested.to_string()
    } else if let Some(canonical) = alias_table
        .resolve(requested)
        .filter(|canonical| catalogue.contains(canonical))
    {
        canonical.to_string()
    } else {
        return Err(super::param_schema::reason_error(
            REASON_UNKNOWN_TOOL,
            format!(
                "`{requested}` is not a registered tool. Call `tool_search` with a description of \
                 what you need to find the right tool name, then load that name."
            ),
        ));
    };

    if !super::forge_allows_tool(&name, forge, alias_table) {
        let family = super::forge_tool_kind(&name).map_or("forge", forge_label);
        let suffix = if name == requested {
            String::new()
        } else {
            format!(" (an alias spelling of `{name}`)")
        };
        return Err(super::param_schema::reason_error(
            REASON_WITHHELD,
            format!(
                "`{requested}`{suffix} is withheld by this session's tool filters: it is one of \
                 the {family} tools, and this checkout is {}.",
                checkout_label(forge)
            ),
        ));
    }

    // The session's other filters (agent allowlist, loop tool set, sub-agent
    // interactive block) are applied when the epoch's advertisable definitions
    // are built, so a tool with no definition in the set is withheld.
    if set.definition(&name).is_none() {
        return Err(super::param_schema::reason_error(
            REASON_WITHHELD,
            format!(
                "`{requested}` is withheld by this session's tool filters (the agent's allowlist, \
                 the active loop's tool set or the sub-agent interactive-tool filter), so it \
                 cannot be advertised or loaded."
            ),
        ));
    }
    Ok(name)
}

/// Validate one `bundles` entry and return its advertisable tools (FR-010).
fn validate_bundle(
    set: &AdoptedSet,
    alias_table: &AliasTable,
    forge: Option<crate::project::RemoteKind>,
    requested: &str,
) -> Result<(String, Vec<String>)> {
    let catalogue = set.catalogue();
    let Some(bundle) = catalogue.get(requested.trim()) else {
        let available: Vec<String> = catalogue
            .bundles()
            .iter()
            .map(|bundle| format!("`{}`", bundle.name))
            .collect();
        return Err(super::param_schema::reason_error(
            REASON_UNKNOWN_BUNDLE,
            format!(
                "`{requested}` is not a bundle. The bundles this session knows are: {}. Call \
                 `tool_search` to find the bundle a tool belongs to.",
                available.join(", ")
            ),
        ));
    };
    let tools: Vec<String> = bundle
        .tools
        .iter()
        .filter(|name| {
            set.definition(name).is_some() && super::forge_allows_tool(name, forge, alias_table)
        })
        .cloned()
        .collect();
    if tools.is_empty() {
        let forge_only = !bundle.tools.is_empty()
            && bundle
                .tools
                .iter()
                .all(|name| !super::forge_allows_tool(name, forge, alias_table));
        let reason = if forge_only {
            let family = bundle
                .tools
                .first()
                .and_then(|name| super::forge_tool_kind(name))
                .map_or("forge", forge_label);
            format!(
                "bundle `{}` is withheld: every tool in it is one of the {family} tools, and \
                 this checkout is {}.",
                bundle.name,
                checkout_label(forge)
            )
        } else {
            format!(
                "bundle `{}` has no tool this session may advertise: its tools are withheld by \
                 this session's tool filters.",
                bundle.name
            )
        };
        return Err(super::param_schema::reason_error(REASON_WITHHELD, reason));
    }
    Ok((bundle.name.clone(), tools))
}
