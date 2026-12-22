//! The `tool_search` meta-tool: keyword ranking over the deferred catalogue
//! (spec `metatoolspec` FR-005).
//!
//! When lazy tool loading is active a session advertises a small base set and
//! defers the rest of the registry (`specs/metatoolspec/SPEC.md` FR-003).
//! `tool_search` is the discovery half of that mode: given a free-text `query`
//! it ranks the session's *deferrable* tools - the catalogue's tools this
//! session may advertise, whether already adopted or not - and returns the best
//! [`limit`] candidates with their name,
//! bundle, a one-line summary and whether the tool is already advertised.
//!
//! It never returns a parameter schema: loading (`load_tools`, FR-006) is what
//! appends a definition to the outbound array, and this tool must not change
//! the advertised set (FR-005).
//!
//! The ranking is BM25 over the tool's name (weighted 3), its bundle name
//! (weighted 2) and its one-line summary (weighted 1), ties broken by name, so
//! a search for "merge requests" finds `gitlab_list_mrs` and `github_list_prs`
//! without the model having to know the exact spelling.
//!
//! The session's adopted set is read from
//! `ctx.tool_registry.adopted_sets()`, the store the agent loop builds its
//! outbound array from, so the `loaded` flag and the candidate pool can never
//! disagree with what the request carries.
//!
//! [`limit`]: codemason_config::tools_lazy_load::ToolsLazyLoadConfig::search_results

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{Value, json};

use codemason_config::tools_lazy_load::{
    DEFAULT_SEARCH_RESULTS, MAX_SEARCH_RESULTS, MIN_SEARCH_RESULTS,
};

use super::lazy_load::{AdoptedSet, summary};
use super::{Tool, ToolContext, ToolOutput};

/// Machine-readable reason for a `query` that is missing or blank (FR-005).
pub const REASON_INVALID_QUERY: &str = "invalid_query";
/// Machine-readable reason for a `limit` that is not a positive integer (FR-005).
pub const REASON_INVALID_LIMIT: &str = "invalid_limit";
/// Machine-readable reason for a search that matched no tool (FR-005).
pub const REASON_NO_MATCHES: &str = "no_matches";
/// Machine-readable reason for a call made while lazy loading has not started
/// for the session (lazy mode is `off`).
pub const REASON_LAZY_LOAD_INACTIVE: &str = "lazy_load_inactive";

/// BM25 term-frequency saturation.
const K1: f64 = 1.2;
/// BM25 document-length normalisation.
const B: f64 = 0.75;
/// Weight of a token found in the tool's name.
const NAME_WEIGHT: f64 = 3.0;
/// Weight of a token found in the tool's bundle name.
const BUNDLE_WEIGHT: f64 = 2.0;
/// Weight of a token found in the tool's one-line summary.
const SUMMARY_WEIGHT: f64 = 1.0;

/// One ranked candidate, as returned to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ranked {
    /// The registered tool name.
    name: String,
    /// The bundle the tool belongs to (`git`, `mcp:files`, ...).
    bundle: String,
    /// The one-line summary of the description (never a schema).
    summary: String,
    /// `true` when the session has already adopted the tool (base set or a load),
    /// so calling `load_tools` for it is a no-op.
    loaded: bool,
}

/// A searchable tool: its public fields plus the BM25 document built from them.
struct SearchDocument {
    rank: Ranked,
    /// Token to weighted term frequency.
    terms: BTreeMap<String, f64>,
    /// Weighted document length.
    length: f64,
}

/// Ranks the deferred catalogue by keyword relevance to `query` (FR-005).
///
/// The candidate pool is every tool in the session's frozen catalogue that this
/// session may advertise (`AdoptedSet::definition` is present), so a tool a
/// filter withholds is never offered. A tool scoring zero for every query term
/// is omitted; ties break by tool name so the order is deterministic.
pub struct ToolSearchTool;

#[async_trait::async_trait]
impl Tool for ToolSearchTool {
    fn name(&self) -> &'static str {
        "tool_search"
    }

    /// Returns the generated description of the tool (FR-016).
    ///
    /// It names every property in [`Self::parameters_schema`];
    /// `test_tool_descriptions` asserts that each one appears here.
    fn description(&self) -> &'static str {
        "Search the tools this session is NOT currently carrying, so you can find one \
         to load before calling it. Only available while lazy tool loading is on: the \
         session advertises a small core set and keeps the rest of the registered tools \
         in a deferred catalogue. A call with `query` (what you want to do, in words - \
         for example \"merge requests\", \"read a PDF\", \"send a Slack message\") \
         ranks that catalogue over tool names, bundle names and one-line descriptions \
         and returns the best matches: each result carries the tool's name, its bundle \
         name, a one-line summary and whether it is already loaded. An optional `limit` \
         caps how many candidates come back (1-20; default from \
         `tools.lazy_load.search_results`). The result NEVER contains a parameter \
         schema, and searching does not load or advertise anything - call `load_tools` \
         with the tool name or bundle name to append the definition to the request, \
         then call the tool. A parameter this schema does not declare is refused, not \
         ignored."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "What you want to do, in words (for example \
                                    \"merge requests\" or \"read a PDF\")"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of candidates to return, 1-20 \
                                    (defaults to tools.lazy_load.search_results)"
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    /// Searching is read-only introspection: it changes nothing the model is
    /// sent, needs no permission prompt, and is classified `none` like
    /// `tool_info` (FR-005).
    fn permission_category(&self) -> &'static str {
        "none"
    }

    /// Ranks the session's deferrable tools for `query` (FR-005).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The call carries a property the schema does not declare
    /// - `query` is missing or blank (`reason_code: invalid_query`)
    /// - `limit` is given and is not a positive integer (`reason_code: invalid_limit`)
    /// - Lazy loading has not started for this session (`reason_code:
    ///   lazy_load_inactive`), i.e. no adopted set exists for the calling session
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        // FR-004 / FR-038 (agentssetup): an undeclared property is refused.
        let schema = self.parameters_schema();
        super::param_schema::validate_tool_input(&schema, &input)?;

        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if query.is_empty() {
            return Err(super::param_schema::reason_error(
                REASON_INVALID_QUERY,
                "`query` is required and must be a non-empty string describing what you want \
                 to do (for example \"merge requests\").",
            ));
        }

        let configured = ctx
            .config
            .as_ref()
            .map_or(DEFAULT_SEARCH_RESULTS, |config| {
                config.tools.lazy_load.search_results
            });
        let limit = match input.get("limit") {
            None | Some(Value::Null) => configured,
            Some(value) => match value.as_u64() {
                Some(n) => usize::try_from(n)
                    .unwrap_or(MAX_SEARCH_RESULTS)
                    .max(MIN_SEARCH_RESULTS),
                None => {
                    return Err(super::param_schema::reason_error(
                        REASON_INVALID_LIMIT,
                        format!(
                            "`limit` must be a positive integer (got {value}); omit it to use \
                                 tools.lazy_load.search_results ({configured})."
                        ),
                    ));
                }
            },
        }
        .clamp(MIN_SEARCH_RESULTS, MAX_SEARCH_RESULTS);

        let Some(set) = ctx.tool_registry.adopted_sets().get(&ctx.session_id) else {
            return Err(super::param_schema::reason_error(
                REASON_LAZY_LOAD_INACTIVE,
                "Lazy tool loading is not active for this session, so every registered tool is \
                 already advertised and there is nothing to search. Call the tool directly - \
                 or turn lazy loading on with `tools.lazy_load.mode = \"on\"` (or `/tools lazy \
                 on` in the GUI) and start a new session.",
            ));
        };

        let matches = rank(&set, query, limit);
        if matches.is_empty() {
            return Ok(ToolOutput {
                content: format!(
                    "No tool in the deferred catalogue matched `{query}`. Try a broader word \
                     (a verb and a noun, for example \"merge request\" or \"read file\"), or a \
                     bundle name such as `git` or `file`."
                ),
                metadata: Some(super::param_schema::with_reason(
                    Some(json!({ "query": query, "count": 0, "candidates": [] })),
                    REASON_NO_MATCHES,
                )),
            });
        }

        let mut content = format!(
            "Found {} tool(s) for `{query}` in the deferred catalogue (showing {}):\n",
            matches.len(),
            matches.len()
        );
        for candidate in &matches {
            content.push_str(&format!(
                "- `{}` (bundle `{}`, {}) - {}\n",
                candidate.name,
                candidate.bundle,
                if candidate.loaded {
                    "already loaded"
                } else {
                    "not loaded"
                },
                candidate.summary
            ));
        }
        content.push_str(
            "Call `load_tools` with a tool name or bundle name to make a tool callable; a \
             parameter schema is returned only after it is loaded.",
        );

        Ok(ToolOutput {
            content,
            metadata: Some(json!({
                "query": query,
                "count": matches.len(),
                "candidates": matches
                    .iter()
                    .map(|candidate| json!({
                        "name": candidate.name,
                        "bundle": candidate.bundle,
                        "summary": candidate.summary,
                        "loaded": candidate.loaded,
                    }))
                    .collect::<Vec<_>>(),
            })),
        })
    }
}

/// Build the searchable documents for `set`'s deferrable catalogue.
///
/// Only catalogue tools the session may advertise are included: a tool a filter
/// withholds has no definition in the set, so it cannot become a candidate.
fn documents(set: &AdoptedSet) -> Vec<SearchDocument> {
    let mut documents = Vec::new();
    for bundle in set.catalogue().bundles() {
        for name in &bundle.tools {
            let Some(definition) = set.definition(name) else {
                continue;
            };
            let summary = summary(&definition.description);
            let mut terms: BTreeMap<String, f64> = BTreeMap::new();
            for (text, weight) in [
                (name.as_str(), NAME_WEIGHT),
                (bundle.name.as_str(), BUNDLE_WEIGHT),
                (summary.as_str(), SUMMARY_WEIGHT),
            ] {
                for token in tokenize(text) {
                    *terms.entry(token).or_insert(0.0) += weight;
                }
            }
            let length: f64 = terms.values().sum();
            documents.push(SearchDocument {
                rank: Ranked {
                    name: name.clone(),
                    bundle: bundle.name.clone(),
                    summary,
                    loaded: set.contains(name),
                },
                terms,
                length,
            });
        }
    }
    documents
}

/// Split `text` into lowercase alphanumeric tokens.
fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Rank `set`'s deferrable catalogue for `query`, best first (FR-005).
///
/// BM25 over the documents' weighted term frequencies; a tool with no query
/// term in it scores zero and is dropped; ties break by tool name so the order
/// is deterministic. At most `limit` candidates are returned.
fn rank(set: &AdoptedSet, query: &str, limit: usize) -> Vec<Ranked> {
    let mut query_tokens = tokenize(query);
    query_tokens.sort();
    query_tokens.dedup();
    if query_tokens.is_empty() || limit == 0 {
        return Vec::new();
    }

    let docs = documents(set);
    if docs.is_empty() {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let count = docs.len() as f64;
    let average_length = (docs.iter().map(|doc| doc.length).sum::<f64>() / count).max(1.0);

    let mut scored: Vec<(f64, &SearchDocument)> = docs
        .iter()
        .filter_map(|doc| {
            let mut score = 0.0;
            for token in &query_tokens {
                let Some(&tf) = doc.terms.get(token) else {
                    continue;
                };
                #[allow(clippy::cast_precision_loss)]
                let frequency = docs
                    .iter()
                    .filter(|other| other.terms.contains_key(token))
                    .count() as f64;
                let idf = ((count - frequency + 0.5) / (frequency + 0.5)).ln_1p();
                let denominator = K1.mul_add(1.0 - B + B * doc.length / average_length, tf);
                score += idf * tf * (K1 + 1.0) / denominator;
            }
            (score > 0.0).then_some((score, doc))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.rank.name.cmp(&b.1.rank.name))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, doc)| doc.rank.clone())
        .collect()
}
