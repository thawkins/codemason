//! The live web-search engine diagnostic the `Config > Test > Websearch test`
//! dialog shows: one row per engine `mf_search` can query, carrying the
//! reader's switch, whether the engine is actually wired into the search
//! orchestrator, the number of results its probe returned and the error it
//! answered with.
//!
//! This is the same probe `/websearch test` runs ([`MfSearchTool::engine_test`]
//! over the same detached [`ToolContext`](super::slash::websearch_diag_ctx)), so
//! the dialog and the command never disagree about an engine. The difference is
//! the shape: the command renders a table of the engines that were probed, while
//! a row here is built for every engine in
//! [`SEARCH_ENGINES`](codemason_config::SEARCH_ENGINES) - an engine that never
//! ran (switched off, or keyed and missing its key) still gets a row, saying so
//! through [`WebsearchEngineProbe::switched_on`] and
//! [`WebsearchEngineProbe::available`], because "not listed" is not an answer a
//! reader can act on.
//!
//! [`rows`] is pure: it maps the two reports the tool answers with onto the
//! dialog's rows, so the mapping is tested without a network request.
//!
//! Dependencies: `codemason-tools-extended` (the probe and its reports),
//! `codemason-config` (the engine names) and this crate's engine catalogue
//! (the display names and blurbs).

use std::panic::AssertUnwindSafe;

use codemason_tools_extended::masterfetch::tools::search_tool::{
    EngineStatus, EngineTestResult, MfSearchTool,
};
use futures::FutureExt;

use super::websearch_settings::{engine_blurb, engine_name};

/// One search engine's diagnostic row, as the `Websearch test` dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsearchEngineProbe {
    /// The engine's name, as `mf_search` reports it and `disabled_engines`
    /// records it.
    pub id: &'static str,
    /// The name the row is headed with.
    pub name: &'static str,
    /// One line saying what the engine searches, or what it needs.
    pub blurb: &'static str,
    /// Whether the `websearch` config switch leaves the engine on.
    ///
    /// This is the reader's own choice: a keyed engine with the switch on but no
    /// key stored is still `true` here, and [`Self::available`] is what says it
    /// could not run.
    pub switched_on: bool,
    /// Whether the engine was wired into the orchestrator, so the probe
    /// actually queried it.
    pub available: bool,
    /// The number of results the probe returned; `0` when it was not queried or
    /// returned none.
    pub result_count: usize,
    /// The error the probe answered with, or the blocked message; empty when the
    /// engine answered with none.
    pub error: String,
}

/// Probe every search engine `mf_search` can query with a fixed diagnostic
/// query, as `/websearch test` does.
///
/// This is a live network test, so it can take several seconds on a slow
/// connection. It runs the engines in parallel (the orchestrator's own
/// per-engine path), and a panic inside a probe is reported as an error rather
/// than left to kill the caller: a task that died would leave a dialog waiting
/// on a result that never arrives.
///
/// # Returns
///
/// One row per engine, in
/// [`SEARCH_ENGINES`](codemason_config::SEARCH_ENGINES) order, or the reason the
/// probe could not be trusted to finish - including a configuration that cannot
/// be read, which is reported without querying anything.
pub async fn probe_websearch_engines() -> Result<Vec<WebsearchEngineProbe>, String> {
    let probe = AssertUnwindSafe(probe_engines()).catch_unwind();
    match probe.await {
        Ok(outcome) => outcome,
        Err(_) => Err(
            "The engine probe failed unexpectedly. Try `/websearch test` \
                        in the message window to see what it reports."
                .to_string(),
        ),
    }
}

/// Run the tool's two diagnostics against the configuration `/websearch` uses.
///
/// Split from [`probe_websearch_engines`] so its panic guard wraps exactly the
/// work that can panic, and so the row mapping ([`rows`]) stays a pure function.
///
/// # Errors
///
/// Returns the configuration's own error, which is checked *before* any engine
/// is queried: probing the compiled defaults would send requests to engines the
/// reader's unreadable file had switched off.
async fn probe_engines() -> Result<Vec<WebsearchEngineProbe>, String> {
    let ctx = super::slash::websearch_diag_ctx()?;
    let statuses = MfSearchTool::engine_status(&ctx);
    let tested = MfSearchTool::engine_test(&ctx).await;
    Ok(rows(&statuses, &tested))
}

/// Build the dialog's rows from what the tool reports about each engine.
///
/// A row is emitted for every engine in
/// [`SEARCH_ENGINES`](codemason_config::SEARCH_ENGINES), including one the tool
/// said nothing about: an engine missing from `statuses` is drawn as switched
/// off and not queried rather than dropped, so the list a reader sees is always
/// the same set of engines.
///
/// # Arguments
///
/// * `statuses` - [`MfSearchTool::engine_status`]'s report: the switch, and
///   whether each engine is wired in.
/// * `tested` - [`MfSearchTool::engine_test`]'s report: the engines that were
///   queried, with their result counts and errors. It names engines by id, which
///   is how a row finds its own result.
///
/// # Returns
///
/// One row per engine, in `SEARCH_ENGINES` order.
#[must_use]
pub fn rows(statuses: &[EngineStatus], tested: &[EngineTestResult]) -> Vec<WebsearchEngineProbe> {
    codemason_config::SEARCH_ENGINES
        .iter()
        .map(|id| {
            let name = engine_name(id);
            // `engine_status` names engines by display name, `engine_test` by
            // id: each report is looked up the way it writes them.
            let status = statuses.iter().find(|status| status.name == name);
            let result = tested.iter().find(|result| result.name == *id);
            WebsearchEngineProbe {
                id,
                name,
                blurb: engine_blurb(id),
                switched_on: status.is_some_and(|status| status.switched_on),
                available: status.is_some_and(|status| status.in_use),
                result_count: result.map_or(0, |result| result.result_count),
                error: result
                    .map(|result| result.error.clone())
                    .unwrap_or_default(),
            }
        })
        .collect()
}
