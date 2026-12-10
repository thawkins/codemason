//! The rows the `Config > Test > Websearch test` dialog is built from.
//!
//! The live probe is a network test, so it is not run here: the test drives
//! [`rows`], which is the whole mapping from what the tool reports to what the
//! dialog draws - which engine is on, which one was actually queried, what it
//! returned and what it refused with. The probe itself is the same call
//! `/websearch test` makes, so a row that agrees with these reports agrees with
//! the command.

use codemason_app_core::app::WebsearchEngineProbe;
use codemason_app_core::app::websearch_probe::rows;
use codemason_tools_extended::masterfetch::tools::search_tool::{EngineStatus, EngineTestResult};

/// One engine's status, as `MfSearchTool::engine_status` reports it.
fn status(name: &'static str, switched_on: bool, in_use: bool) -> EngineStatus {
    EngineStatus {
        name,
        switched_on,
        enabled: in_use,
        in_use,
        failed: switched_on && !in_use,
    }
}

/// The row for engine `name`, which every engine in the catalogue has.
fn row<'a>(rows: &'a [WebsearchEngineProbe], name: &str) -> &'a WebsearchEngineProbe {
    rows.iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("no row for {name}; got {rows:?}"))
}

#[test]
fn test_every_engine_gets_a_row_in_catalogue_order() {
    let built = rows(&[], &[]);
    let names: Vec<&str> = built.iter().map(|row| row.name).collect();
    assert_eq!(
        names,
        [
            "OpenAlex",
            "Wikipedia",
            "LangSearch",
            "Tavily",
            "Perplexity",
            "Exa",
            "Serper"
        ],
        "the dialog draws the same seven engines the switch dialog edits"
    );
    for row in &built {
        assert!(
            !row.switched_on,
            "{}: nothing said it is switched on",
            row.name
        );
        assert!(!row.available, "{}: nothing said it was probed", row.name);
        assert_eq!(row.result_count, 0, "{}: nothing was counted", row.name);
        assert!(row.error.is_empty(), "{}: nothing errored", row.name);
        assert!(
            !row.blurb.is_empty(),
            "{}: every card explains itself",
            row.name
        );
    }
}

#[test]
fn test_a_probed_engine_carries_its_count() {
    let statuses = [status("OpenAlex", true, true)];
    let tested = [EngineTestResult {
        name: "openalex".to_string(),
        returned_results: true,
        result_count: 5,
        error: String::new(),
    }];
    let built = rows(&statuses, &tested);
    let openalex = row(&built, "OpenAlex");
    assert!(openalex.switched_on, "the switch leaves OpenAlex on");
    assert!(openalex.available, "it was wired into the orchestrator");
    assert_eq!(openalex.result_count, 5, "the probe's own count is shown");
    assert!(openalex.error.is_empty(), "it answered without an error");
    assert_eq!(
        openalex.id, "openalex",
        "the row keeps the tool's engine id"
    );
}

#[test]
fn test_a_switched_off_engine_reads_off_and_unqueried() {
    let statuses = [status("Wikipedia", false, false)];
    let built = rows(&statuses, &[]);
    let wikipedia = row(&built, "Wikipedia");
    assert!(!wikipedia.switched_on, "the switch turned Wikipedia off");
    assert!(
        !wikipedia.available,
        "a switched-off engine is never wired in"
    );
    assert_eq!(wikipedia.result_count, 0);
}

#[test]
fn test_an_engine_that_is_on_without_a_key_reads_enabled_but_unprobed() {
    // A keyed engine with no key: the switch is on, so the card must not claim
    // the reader turned it off, and it must not claim a count either.
    let statuses = [status("Tavily", true, false)];
    let built = rows(&statuses, &[]);
    let tavily = row(&built, "Tavily");
    assert!(
        tavily.switched_on,
        "the reader left Tavily on, so the card says Enabled"
    );
    assert!(
        !tavily.available,
        "with no key stored Tavily is not wired in, so nothing was queried"
    );
    assert_eq!(tavily.result_count, 0);
    assert!(
        tavily.error.is_empty(),
        "a missing key is not the probe's error: the card says it was not probed"
    );
}

#[test]
fn test_an_engine_that_refused_carries_its_error() {
    let statuses = [status("Serper", true, true)];
    let tested = [EngineTestResult {
        name: "serper".to_string(),
        returned_results: false,
        result_count: 0,
        error: "blocked: HTTP 429".to_string(),
    }];
    let built = rows(&statuses, &tested);
    let serper = row(&built, "Serper");
    assert!(serper.available, "Serper was wired in and queried");
    assert_eq!(serper.result_count, 0);
    assert_eq!(
        serper.error, "blocked: HTTP 429",
        "the probe's own words reach the card, so the reason is readable"
    );
}

#[test]
fn test_a_result_naming_an_engine_with_no_row_is_ignored() {
    // `engine_test` reports by id: a result for an engine this build has no row
    // for must not shift the others' counts or invent a row.
    let tested = [EngineTestResult {
        name: "duckduckgo".to_string(),
        returned_results: true,
        result_count: 9,
        error: String::new(),
    }];
    let built = rows(&[], &tested);
    assert_eq!(built.len(), 7, "no extra row appears");
    assert!(
        built.iter().all(|row| row.result_count == 0),
        "no row takes another engine's count: {built:?}"
    );
}
