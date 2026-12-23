//! Inline tests for `research.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::{CreateResearchRequest, SessionEvent, terminal_step};

#[test]
fn to_run_request_maps_new_mode_and_summarization_and_evaluate() {
    let req = CreateResearchRequest {
        topic: "Compare A and B".into(),
        format: Some("comparison-table".into()),
        mode: Some("competitive".into()),
        summarization_model: Some("ollama:phi4".into()),
        tier: Some("light".into()),
        research_model: Some("anthropic:claude-sonnet-4".into()),
        max_concurrent_research_units: Some(3),
        evaluate: Some(true),
        ..minimal_request("compete", false)
    };

    let run = req.to_run_request();
    assert_eq!(run.mode, Some("competitive".into()));
    assert_eq!(run.output_format, Some("comparison-table".into()));
    assert_eq!(run.summarization_model, Some("ollama:phi4".into()));
    assert_eq!(run.evaluate, Some(true));
    assert_eq!(run.tier, Some("light".into()));
    assert_eq!(run.research_model, Some("anthropic:claude-sonnet-4".into()));
    assert_eq!(run.max_concurrent_research_units, Some(3));
}

#[test]
fn to_run_request_preserves_defaults_when_optional_fields_omitted() {
    let req = CreateResearchRequest {
        topic: "Rust".into(),
        ..minimal_request("plain", false)
    };

    let run = req.to_run_request();
    assert!(run.mode.is_none());
    assert!(run.summarization_model.is_none());
    // Omitted means "use research.evaluate.enabled" (#39), not an explicit off.
    assert_eq!(run.evaluate, None);
}

#[test]
fn evaluate_json_distinguishes_omitted_from_explicit_false() {
    let omitted: CreateResearchRequest =
        serde_json::from_str(r#"{"name":"a","topic":"t"}"#).expect("parses");
    let off: CreateResearchRequest =
        serde_json::from_str(r#"{"name":"a","topic":"t","evaluate":false}"#).expect("parses");
    let on: CreateResearchRequest =
        serde_json::from_str(r#"{"name":"a","topic":"t","evaluate":true}"#).expect("parses");
    assert_eq!(omitted.to_run_request().evaluate, None);
    assert_eq!(off.to_run_request().evaluate, Some(false));
    assert_eq!(on.to_run_request().evaluate, Some(true));
}

/// Build a minimal request with every optional field defaulted, for the
/// scholarly-exclusion invocation tests (FR-009).
fn minimal_request(name: &str, papers: bool) -> CreateResearchRequest {
    CreateResearchRequest {
        name: name.into(),
        topic: "Rust async".into(),
        kind: None,
        title: None,
        sources_dir: None,
        template: None,
        from_urls: Vec::new(),
        from_files: Vec::new(),
        use_local: false,
        use_specs: false,
        use_low_relevance: false,
        papers,
        use_pdf: false,
        oa_recovery: None,
        fetch_concurrency: None,
        fetch_timeout_secs: None,
        local_concurrency: None,
        depth: None,
        iterations: None,
        format: None,
        mode: None,
        summarization_model: None,
        tier: None,
        chapter_count: None,
        web_phase_timeout_secs: None,
        local_phase_timeout_secs: None,
        search_max_retries: None,
        search_retry_base_delay_ms: None,
        max_web_results: None,
        max_search_calls: None,
        max_queries: None,
        max_local_sources: None,
        max_synthesis_sources: None,
        max_concepts: None,
        max_findings: None,
        brief: None,
        research_model: None,
        compression_model: None,
        final_report_model: None,
        max_concurrent_research_units: None,
        evaluate: None,
        url_cloak: false,
        max_age: None,
        sites: Vec::new(),
        exclude_sites: Vec::new(),
        prefer_sites: false,
        collection: None,
        tags: Vec::new(),
    }
}

#[test]
fn invocation_summary_emits_canonical_papers_spelling() {
    // FR-005/FR-009: the server must emit the canonical `--papers`
    // spelling so the recorded invocation replays on every front-end.
    let req = minimal_request("excl-on", true);
    let summary = req.invocation_summary();
    assert!(
        summary.contains("--papers"),
        "summary should carry the canonical flag: {summary}"
    );
    assert!(
        !summary.contains("--no-papers"),
        "summary should not emit the legacy exclusion flag: {summary}"
    );
    // The recorded invocation must round-trip through the shared parser.
    let replayed = codemason_research::ResearchRunRequest::from_invocation(&summary)
        .expect("canonical summary must replay");
    assert!(replayed.papers);
}

#[test]
fn invocation_summary_omits_flag_when_exclusion_off() {
    let req = minimal_request("excl-off", false);
    let summary = req.invocation_summary();
    assert!(
        !summary.contains("--papers"),
        "summary should not carry the flag when disabled: {summary}"
    );
}

#[test]
fn to_run_request_forwards_scholarly_exclusion() {
    let req = minimal_request("forward", true);
    let run = req.to_run_request();
    assert!(run.papers);
}

#[test]
fn to_run_request_forwards_concept_and_finding_limits() {
    // FR-012: the HTTP limits must reach the shared run request.
    let req = CreateResearchRequest {
        max_concepts: Some(2),
        max_findings: Some(3),
        ..minimal_request("limits", false)
    };
    let run = req.to_run_request();
    assert_eq!(run.max_concepts, Some(2));
    assert_eq!(run.max_findings, Some(3));
}

#[test]
fn invocation_summary_round_trips_concept_and_finding_limits() {
    // FR-013: the summary emits the flags only when set, and the recorded
    // invocation replays through the hand parser.
    let req = CreateResearchRequest {
        max_concepts: Some(2),
        max_findings: Some(3),
        ..minimal_request("limits-rt", false)
    };
    let summary = req.invocation_summary();
    assert!(
        summary.contains("--max-concepts 2"),
        "summary missing concept limit: {summary}"
    );
    assert!(
        summary.contains("--max-findings 3"),
        "summary missing finding limit: {summary}"
    );
    let replayed = codemason_research::ResearchRunRequest::from_invocation(&summary)
        .expect("summary with limits must replay");
    assert_eq!(replayed.max_concepts, Some(2));
    assert_eq!(replayed.max_findings, Some(3));
}

#[test]
fn invocation_summary_omits_limits_when_unset() {
    let summary = minimal_request("limits-off", false).invocation_summary();
    assert!(
        !summary.contains("--max-concepts") && !summary.contains("--max-findings"),
        "summary must omit the limits when unset: {summary}"
    );
}

#[test]
fn to_run_request_forwards_the_source_age_span() {
    let req = CreateResearchRequest {
        max_age: codemason_research::AgeSpan::parse("6m").ok(),
        ..minimal_request("age", false)
    };
    assert_eq!(
        req.to_run_request().max_age.map(|s| s.to_string()),
        Some("6m".to_string())
    );
}

#[test]
fn invocation_summary_round_trips_the_source_age_span() {
    let req = CreateResearchRequest {
        max_age: codemason_research::AgeSpan::parse("30d").ok(),
        ..minimal_request("age-rt", false)
    };
    let summary = req.invocation_summary();
    assert!(
        summary.contains("--age 30d"),
        "summary missing the age span: {summary}"
    );
    let replayed = codemason_research::ResearchRunRequest::from_invocation(&summary)
        .expect("summary with an age span must replay");
    assert_eq!(
        replayed.max_age.map(|s| s.to_string()),
        Some("30d".to_string())
    );
}

/// PR 263 review: a tag with a space or a quote replays as one tag; it used
/// to be written bare, so `machine learning` replayed as the tag `machine`
/// with `learning` added to the topic.
#[test]
fn invocation_summary_round_trips_tags_with_spaces_and_quotes() {
    let req = CreateResearchRequest {
        tags: vec!["machine learning".into(), "say \"hi\"".into()],
        ..minimal_request("tags-rt", false)
    };
    let summary = req.invocation_summary();
    let replayed = codemason_research::ResearchRunRequest::from_invocation(&summary)
        .expect("summary with tags must replay");
    assert_eq!(
        replayed.tags,
        vec!["machine learning".to_string(), "say \"hi\"".to_string()],
        "{summary}"
    );
    assert_eq!(replayed.topic, "Rust async", "{summary}");
}

#[test]
fn invocation_summary_omits_the_age_span_when_unset() {
    let summary = minimal_request("age-off", false).invocation_summary();
    assert!(
        !summary.contains("--age"),
        "summary must omit the age span when unset: {summary}"
    );
}

/// R-20: a cancelled run's stream ends with a `cancelled` step, not `failed`.
#[test]
fn terminal_step_reports_a_cancel_as_cancelled() {
    let status = |e: &codemason_research::ResearchError| match terminal_step("run", e) {
        SessionEvent::RunStep { status, .. } => status,
        other => panic!("expected a run step, got {other:?}"),
    };
    assert_eq!(
        status(&codemason_research::ResearchError::Cancelled),
        "cancelled"
    );
    assert_eq!(
        status(&codemason_research::ResearchError::EngineRunFailed(
            "x".into()
        )),
        "failed"
    );
}

/// R-22: a subscriber that falls behind the live channel is told how many
/// events it missed, as JSON, and the stream still ends on the terminal one.
#[tokio::test]
async fn run_event_stream_reports_a_lag_as_json() {
    use futures::StreamExt;
    let (tx, rx) = tokio::sync::broadcast::channel(2);
    let event = |id, kind| super::RunEvent {
        id,
        kind,
        data: std::sync::Arc::from("{}"),
    };
    for id in 1..=4 {
        tx.send(event(id, super::RESEARCH_EVENT)).unwrap();
    }
    tx.send(event(5, super::DONE_EVENT)).unwrap();
    let frames: Vec<String> = super::run_event_stream(Vec::new(), rx)
        .map(|frame| format!("{:?}", frame.unwrap()))
        .collect()
        .await;
    assert!(
        frames[0].contains("lagged") && frames[0].contains("missed\\\":3"),
        "{frames:?}"
    );
    assert!(frames.last().unwrap().contains("done"), "{frames:?}");
}

/// PR 244 review: the server cannot answer a clarifying question, so an HTTP
/// create runs with clarification off even when `research.clarify` is on.
#[test]
fn to_run_request_turns_clarification_off() {
    let run = minimal_request("plain", false).to_run_request();
    assert_eq!(run.clarify, Some(false));
}

/// PR 244 review: an HTTP update replays the recorded invocation but still
/// cannot answer a clarifying question, so a recorded `--clarify` is dropped.
#[test]
fn replay_request_turns_clarification_off() {
    let run =
        super::replay_request("/research create x topic --clarify", "x", "X").expect("parses");
    assert_eq!(run.clarify, Some(false));
    assert_eq!(run.name, "x");
    assert_eq!(run.title.as_deref(), Some("X"));
}
