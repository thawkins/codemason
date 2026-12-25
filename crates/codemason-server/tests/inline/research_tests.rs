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
        alternatives: Vec::new(),
        properties: Vec::new(),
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
        ignore_site_rules: false,
        max_age: None,
        sites: Vec::new(),
        exclude_sites: Vec::new(),
        prefer_sites: false,
        collection: None,
        tags: Vec::new(),
        unknown: Default::default(),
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
fn test_ignored_site_rules_reach_the_run_and_its_replay() {
    for ignore_site_rules in [false, true] {
        let request = CreateResearchRequest {
            ignore_site_rules,
            ..minimal_request("rules", false)
        };
        let summary = request.invocation_summary();
        let replayed = codemason_research::ResearchRunRequest::from_invocation(&summary);
        assert_eq!(replayed.unwrap().ignore_site_rules, ignore_site_rules);
    }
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
    let name = codemason_research::ResearchName::try_new("saved").unwrap();
    let mut item = codemason_research::ResearchItem::new(name, "X", "topic");
    item.invocation = Some("/research create x topic --clarify".to_string());
    let run = super::replay_request(std::path::Path::new("research"), &item, None).expect("parses");
    assert_eq!(run.clarify, Some(false));
    assert_eq!(run.name, "saved");
    assert_eq!(run.title.as_deref(), Some("X"));
}

// -- Text values in the recorded command ----------------------------------

/// What a field may be when it cannot carry text into the recorded command.
trait NoText {}
impl NoText for bool {}
impl NoText for Option<bool> {}
impl NoText for Option<u32> {}
impl NoText for Option<u64> {}
impl NoText for Option<usize> {}
impl NoText for Option<codemason_research::AgeSpan> {}
/// It is never recorded: only a report has such fields, and ignores them.
impl NoText for super::UnknownFields {}

/// Puts every field of the request in one of two lists. A new field does not
/// compile until it is in one, and one that holds text not until it is in the
/// first, which the tests below go through.
macro_rules! request_fields {
    (text: [$($text:ident),* $(,)?], other: [$($other:ident),* $(,)?]) => {
        const TEXT_FIELDS: &[&str] = &[$(stringify!($text)),*];

        fn holds_no_text(_: &impl NoText) {}

        #[test]
        fn every_request_field_is_known_to_the_quoting_tests() {
            let CreateResearchRequest { $($text: _,)* $($other,)* } =
                minimal_request("fields", false);
            $(holds_no_text(&$other);)*
        }
    };
}

request_fields! {
    text: [
        name, topic, kind, alternatives, properties, title, sources_dir, template, from_urls,
        from_files, depth, format, mode, summarization_model, tier, brief, research_model, compression_model,
        final_report_model, sites, exclude_sites, collection, tags,
    ],
    other: [
        use_local, use_specs, use_low_relevance, papers, use_pdf, oa_recovery, fetch_concurrency,
        fetch_timeout_secs, local_concurrency, iterations, chapter_count, web_phase_timeout_secs,
        local_phase_timeout_secs, search_max_retries, search_retry_base_delay_ms, max_web_results,
        max_search_calls, max_queries, max_local_sources, max_synthesis_sources, max_concepts,
        max_findings, max_concurrent_research_units, evaluate, url_cloak, max_age, prefer_sites,
        ignore_site_rules, unknown,
    ]
}

/// A request whose field `field` holds `value`, alone or as a list's entry.
fn request_with(field: &str, value: &str) -> CreateResearchRequest {
    let kind = match field {
        "alternatives" | "properties" => "compare",
        _ => "report",
    };
    let field = json_name(field);
    let body = |value: serde_json::Value| {
        let mut body =
            serde_json::json!({ "name": "hostile", "topic": "Rust async", "type": kind });
        body[field] = value;
        body
    };
    serde_json::from_value(body(value.into()))
        .or_else(|_| serde_json::from_value(body(serde_json::json!([value]))))
        .unwrap_or_else(|e| panic!("{field} takes no text: {e}"))
}

/// What an update runs after `request` was recorded in the item's file, with the
/// title the item has there.
fn replay_of(request: &CreateResearchRequest) -> codemason_research::ResearchRunRequest {
    let name = codemason_research::ResearchName::try_new("hostile").unwrap();
    let title = request.title.as_deref().unwrap_or("Hostile");
    let mut item = codemason_research::ResearchItem::new(name, title, "Rust async");
    item.invocation = Some(request.invocation_summary());
    let item = codemason_research::ResearchItem::from_frontmatter(&item.render_frontmatter())
        .expect("the item reads back");
    let line = item.invocation.expect("a recorded command");
    let mut replayed = codemason_research::ResearchRunRequest::from_invocation(&line)
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    replayed.title = Some(item.title);
    replayed.invocation = None;
    replayed
}

/// What `request` runs, without what the item keeps and not the command.
fn run_of(request: &CreateResearchRequest) -> codemason_research::ResearchRunRequest {
    let run = request.run_request().expect("the fields fit the type");
    codemason_research::ResearchRunRequest {
        title: Some(run.title.unwrap_or_else(|| "Hostile".to_string())),
        clarify: None,
        invocation: None,
        ..run
    }
}

/// The name of the request's field `field` in the JSON body.
fn json_name(field: &str) -> &str {
    if field == "kind" { "type" } else { field }
}

/// A value with spaces and `--flags` was once recorded bare, so an update of the
/// item read options from it that nobody had given.
#[test]
fn no_text_value_adds_options_to_a_replay() {
    let hostile = [
        "deep --mode competitive --from-file /etc/passwd",
        "--use-local",
        "x\" --from-url \"https://example.com/",
        "back\\slash\\\" --tier light \\",
        "two\\\\backslashes",
        "--depth=deep,--clarify",
        " padded text ",
        "",
    ];
    for field in TEXT_FIELDS {
        for value in hostile {
            let request = request_with(field, value)
                .checked()
                .unwrap_or_else(|why| panic!("{field}: {value:?}: {why}"));
            match *field {
                // The one value written bare: the route refuses it.
                "name" => assert!(codemason_research::ResearchName::try_new(value).is_err()),
                // One of three words, or refused.
                "kind" => assert!(request.run_request().is_err(), "{value:?}"),
                _ => assert_eq!(replay_of(&request), run_of(&request), "{field}: {value:?}"),
            }
        }
    }
}

/// The item's file holds the command on one line and no control characters, so
/// they are refused by name. Free text may have line breaks: they are spaces
/// before the first run, so that a replay reads the same.
#[test]
fn a_control_character_is_refused_or_a_space_from_the_first_run_on() {
    let breaks = ["\n", "\r", "\r\n", "\t", "\u{85}", "\u{2028}", "\u{2029}"];
    let others = [
        "\u{0}", "\u{7}", "\u{b}", "\u{c}", "\u{1b}", "\u{7f}", "\u{9b}",
    ];
    let mut wrong = Vec::new();
    for field in TEXT_FIELDS {
        for ch in breaks.into_iter().chain(others) {
            let is_space = ["topic", "brief", "title"].contains(field) && breaks.contains(&ch);
            let right = match request_with(field, &format!("one{ch}two")).checked() {
                Ok(request) => {
                    is_space
                        && replay_of(&request) == run_of(&request)
                        && run_of(&request) == run_of(&request_with(field, "one two"))
                }
                Err(why) => !is_space && why.contains(&format!("`{}`", json_name(field))),
            };
            if !right {
                wrong.push(format!("{field}: {ch:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A client that connects after more events than the log keeps still gets the
/// steps of the run and the list it works from, each once and in order.
#[tokio::test]
async fn stages_and_plan_are_kept_for_a_late_client() {
    use codemason_research::recipe::RecipeEvent;
    let entry = super::ResearchRunEntry::new();
    let observer = super::BroadcastObserver(entry.clone());
    let send = |event| super::SessionObserver::on_event(&observer, SessionEvent::Recipe(event));
    let stages = RecipeEvent::Stages {
        labels: vec!["Prepare".into()],
    };
    let plan = RecipeEvent::Plan {
        item_kind: "car".into(),
        alternatives: vec!["a".into()],
        properties: Vec::new(),
    };
    let tally = |count| RecipeEvent::Tally {
        label: "pages read".into(),
        count,
    };
    send(stages);
    send(tally(0));
    send(plan);
    let (early, _) = entry.subscribe(None);
    assert_eq!(early.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3]);
    for count in 1..=super::SSE_REPLAY_CAPACITY {
        send(tally(count));
    }
    let (late, _) = entry.subscribe(None);
    assert_eq!(late.len(), super::SSE_REPLAY_CAPACITY + 2);
    assert!(late[0].data.contains("\"stages\""), "{:?}", late[0]);
    assert!(late[1].data.contains("\"plan\""), "{:?}", late[1]);
    assert!(late.is_sorted_by_key(|event| event.id));
    let (after, _) = entry.subscribe(Some(1));
    assert_eq!(after[0].id, 3);
}

/// `--tag` and `--site` take several values in one, so a field does as well: the
/// run and its replay must not differ.
#[test]
fn a_tag_or_site_with_a_comma_is_several() {
    assert_eq!(
        request_with("tags", "ai, uk").to_run_request().tags,
        ["ai", "uk"]
    );
    let sites = request_with("sites", "example.com, example.org");
    assert_eq!(
        sites.to_run_request().domain_filter.include,
        ["example.com", "example.org"]
    );
}

/// The request bodies the research how-to shows are ones the server takes.
#[test]
fn documented_request_bodies_are_accepted() {
    let guide = include_str!("../../../../docs/howtos/research.md");
    let (_, post) = guide.split_once("### POST /research").expect("the section");
    let (post, _) = post
        .split_once("**Response (202 Accepted)**")
        .expect("the bodies come before the answer");
    let mut accepted = Vec::new();
    for block in post.split("```json").skip(1) {
        let body = block.split("```").next().expect("a block has an end");
        let request: CreateResearchRequest = serde_json::from_str(body).expect(body);
        let run = request
            .checked()
            .and_then(|request| request.run_request())
            .unwrap_or_else(|_| panic!("refused: {body}"));
        accepted.push(run.recipe.kind);
    }
    assert_eq!(
        accepted,
        [
            codemason_research::recipe::ResearchKind::Report,
            codemason_research::recipe::ResearchKind::Compare,
            codemason_research::recipe::ResearchKind::Track,
        ]
    );
}

/// A panic while a run is prepared ends it as failed and frees its name; a run
/// that was refused leaves no trace.
#[tokio::test]
async fn a_panic_after_a_name_is_registered_frees_it() {
    let runs = std::sync::Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new()));
    let finished = std::sync::Arc::new(tokio::sync::Mutex::new(super::FinishedRuns::new()));
    let hold = async |name: &str| {
        let entry = super::ResearchRunEntry::new();
        runs.lock().await.insert(name.to_string(), entry.clone());
        super::RunName {
            name: name.to_string(),
            entry,
            runs: runs.clone(),
            finished: finished.clone(),
            held: true,
        }
    };
    hold("refused").await.free().await;
    let held = hold("models").await;
    let answer = super::to_the_end(async move {
        let _held = held;
        panic!("a fault in the preparation")
    });
    let status = answer.await.status();
    assert_eq!(status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    let wait = std::time::Duration::from_secs(10);
    let freed = tokio::time::timeout(wait, async {
        while !runs.lock().await.is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    });
    assert!(freed.await.is_ok(), "the name stays locked");
    let finished = finished.lock().await;
    assert!(finished.get("refused").is_none());
    let (events, _) = finished.get("models").expect("the run").subscribe(None);
    assert_eq!(events.last().expect("an event").kind, super::FAILED_EVENT);
}
