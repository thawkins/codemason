//! Full-surface integration tests for the `codemason research` hand parser and
//! rendering helpers in `crates/codemason-research/src/cli.rs`.
//!
//! These exercise every verb arm, every `create` flag (including the numeric
//! validation failures), the render helpers, and the search/output-format
//! helpers. Pure logic only - no network or filesystem access.

use codemason_research::cli::{
    ResearchCliCommand, build_index_name_map, parse_depth, parse_mode, parse_output_format,
    parse_search_filters, parse_tier, render_list_output, render_list_output_json,
    render_search_output, render_search_output_json, render_show_output, render_show_output_json,
};
use codemason_research::run_config::{Depth, OutputFormat, ResearchMode, Tier};

// -- Verb dispatch ---------------------------------------------------------

#[test]
fn parse_empty_is_help() {
    assert_eq!(ResearchCliCommand::parse(""), ResearchCliCommand::Help);
}

#[test]
fn parse_list_all_and_json() {
    assert_eq!(
        ResearchCliCommand::parse("list --all --json"),
        ResearchCliCommand::List {
            all: true,
            json: true
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("list"),
        ResearchCliCommand::List {
            all: false,
            json: false
        }
    );
}

#[test]
fn parse_show_name_and_json() {
    assert_eq!(
        ResearchCliCommand::parse("show my-item --json"),
        ResearchCliCommand::Show {
            name: "my-item".to_string(),
            json: true
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("show"),
        ResearchCliCommand::Invalid("`show` requires a research item name".to_string())
    );
}

#[test]
fn parse_search_joins_and_detects_json() {
    assert_eq!(
        ResearchCliCommand::parse("search rust async --json"),
        ResearchCliCommand::Search {
            query: "rust async".to_string(),
            json: true
        }
    );
}

#[test]
fn parse_open_delete_archive_resume() {
    assert_eq!(
        ResearchCliCommand::parse("open thing"),
        ResearchCliCommand::Open {
            name: "thing".to_string()
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("delete thing --yes"),
        ResearchCliCommand::Delete {
            name: "thing".to_string(),
            yes: true
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("archive thing"),
        ResearchCliCommand::Archive {
            name: "thing".to_string()
        }
    );
    // R-21: `resume` is `continue` under its other name.
    assert_eq!(
        ResearchCliCommand::parse("resume thing"),
        ResearchCliCommand::parse("continue thing")
    );
}

#[test]
fn parse_continue_with_message() {
    assert_eq!(
        ResearchCliCommand::parse("continue thing --message go on"),
        ResearchCliCommand::Continue {
            name: "thing".to_string(),
            message: Some("go".to_string())
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("continue thing"),
        ResearchCliCommand::Continue {
            name: "thing".to_string(),
            message: None
        }
    );
}

#[test]
fn parse_update_cluster_export_import() {
    assert_eq!(
        ResearchCliCommand::parse("update thing"),
        ResearchCliCommand::Update {
            name: "thing".to_string()
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("cluster thing --force"),
        ResearchCliCommand::Cluster {
            name: "thing".to_string(),
            force: true
        }
    );
}

#[test]
fn parse_config_and_help() {
    assert_eq!(
        ResearchCliCommand::parse("config"),
        ResearchCliCommand::Config
    );
    assert_eq!(ResearchCliCommand::parse("help"), ResearchCliCommand::Help);
    assert_eq!(
        ResearchCliCommand::parse("--help"),
        ResearchCliCommand::Help
    );
    assert_eq!(ResearchCliCommand::parse("-h"), ResearchCliCommand::Help);
}

#[test]
fn parse_unknown_verb_reports_name() {
    assert_eq!(
        ResearchCliCommand::parse("frobnicate"),
        ResearchCliCommand::Unknown("frobnicate".to_string())
    );
}

// -- create: every flag ---------------------------------------------------

#[test]
fn parse_create_sets_every_typed_flag() {
    let cmd = ResearchCliCommand::parse(
        "create my-item my topic --iterations 7 --depth deep --tier full --mode supervisor \
         --summarization-model ollama:sum --research-model ollama:res --compression-model ollama:cmp \
         --final-report-model ollama:fin --max-concurrent-research-units 4 --fetch-concurrently 3 \
         --local-concurrently 2 --fetch-timeout-secs 45 --web-phase-timeout-secs 90 \
         --local-phase-timeout-secs 60 --search-max-retries 5 --search-retry-base-delay-ms 300 \
         --max-web-results 40 --max-search-calls 12 --max-local-sources 9 --max-synthesis-sources 8 \
         --max-concepts 6 --max-findings 11 --format imrad --sources-dir /extra --template tpl \
         --brief \"a brief\" --clarify --use-local --use-specs --use-low-relevance --papers \
         --use-pdf --oa-enable --evaluate --url-cloak",
    );
    match cmd {
        ResearchCliCommand::Create {
            name,
            topic,
            iterations,
            depth,
            tier,
            mode,
            summarization_model,
            research_model,
            compression_model,
            final_report_model,
            max_concurrent_research_units,
            clarify,
            format,
            sources_dir,
            template,
            fetch_concurrency,
            fetch_timeout_secs,
            local_concurrency,
            web_phase_timeout_secs,
            local_phase_timeout_secs,
            search_max_retries,
            search_retry_base_delay_ms,
            max_web_results,
            max_search_calls,
            max_local_sources,
            max_synthesis_sources,
            max_concepts,
            max_findings,
            brief,
            use_local,
            use_specs,
            use_low_relevance,
            papers,
            use_pdf,
            oa_recovery,
            evaluate,
            url_cloak,
            ..
        } => {
            assert_eq!(name, "my-item");
            assert_eq!(topic, "my topic");
            assert_eq!(iterations, Some(7));
            assert_eq!(depth.as_deref(), Some("deep"));
            assert_eq!(tier.as_deref(), Some("full"));
            assert_eq!(mode.as_deref(), Some("supervisor"));
            assert_eq!(summarization_model.as_deref(), Some("ollama:sum"));
            assert_eq!(research_model.as_deref(), Some("ollama:res"));
            assert_eq!(compression_model.as_deref(), Some("ollama:cmp"));
            assert_eq!(final_report_model.as_deref(), Some("ollama:fin"));
            assert_eq!(max_concurrent_research_units, Some(4));
            assert_eq!(clarify, Some(true));
            assert_eq!(format.as_deref(), Some("imrad"));
            assert_eq!(sources_dir.as_deref(), Some("/extra"));
            assert_eq!(template.as_deref(), Some("tpl"));
            assert_eq!(fetch_concurrency, Some(3));
            assert_eq!(fetch_timeout_secs, Some(45));
            assert_eq!(local_concurrency, Some(2));
            assert_eq!(web_phase_timeout_secs, Some(90));
            assert_eq!(local_phase_timeout_secs, Some(60));
            assert_eq!(search_max_retries, Some(5));
            assert_eq!(search_retry_base_delay_ms, Some(300));
            assert_eq!(max_web_results, Some(40));
            assert_eq!(max_search_calls, Some(12));
            assert_eq!(max_local_sources, Some(9));
            assert_eq!(max_synthesis_sources, Some(8));
            assert_eq!(max_concepts, Some(6));
            assert_eq!(max_findings, Some(11));
            assert_eq!(brief.as_deref(), Some("a brief"));
            assert!(use_local && use_specs && use_low_relevance && papers && use_pdf);
            assert_eq!(oa_recovery, Some(true));
            assert!(evaluate && url_cloak);
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn parse_create_web_time_alias_sets_timeout() {
    match ResearchCliCommand::parse("create t topic --web-time 120") {
        ResearchCliCommand::Create {
            web_phase_timeout_secs,
            ..
        } => {
            assert_eq!(web_phase_timeout_secs, Some(120));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn parse_create_no_clarify_and_no_oa() {
    match ResearchCliCommand::parse("create t topic --no-clarify --no-oa") {
        ResearchCliCommand::Create {
            clarify,
            oa_recovery,
            ..
        } => {
            assert_eq!(clarify, Some(false));
            assert_eq!(oa_recovery, Some(false));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn parse_create_from_url_and_file_repeatable() {
    match ResearchCliCommand::parse(
        "create t topic --from-url https://a.example --from-urls https://b.example \
         --from-file /a.md --from-files /b.md",
    ) {
        ResearchCliCommand::Create {
            from_urls,
            from_files,
            ..
        } => {
            assert_eq!(from_urls, vec!["https://a.example", "https://b.example"]);
            assert_eq!(from_files, vec!["/a.md", "/b.md"]);
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn parse_create_invalid_numeric_is_rejected() {
    for line in [
        "create t topic --fetch-concurrently x",
        "create t topic --local-concurrently x",
        "create t topic --fetch-timeout-secs x",
        "create t topic --web-phase-timeout-secs x",
        "create t topic --local-phase-timeout-secs x",
        "create t topic --search-max-retries x",
        "create t topic --search-retry-base-delay-ms x",
        "create t topic --max-web-results x",
        "create t topic --max-search-calls x",
        "create t topic --max-local-sources x",
        "create t topic --max-synthesis-sources x",
        "create t topic --iterations x",
        "create t topic --max-concurrent-research-units x",
        "create t topic --max-concepts x",
        "create t topic --max-findings x",
    ] {
        match ResearchCliCommand::parse(line) {
            ResearchCliCommand::Invalid(msg) => {
                assert!(msg.contains("expected an integer"), "line {line}: {msg}");
            }
            other => panic!("line {line}: expected Invalid, got {other:?}"),
        }
    }
}

#[test]
fn parse_create_without_name_names_the_problem() {
    assert_eq!(
        ResearchCliCommand::parse("create --depth deep"),
        ResearchCliCommand::Invalid("`create` requires a research item name".to_string())
    );
}

#[test]
fn parse_create_flag_without_value_is_rejected() {
    // A trailing value flag with no value is reported, not silently dropped.
    assert_eq!(
        ResearchCliCommand::parse("create t topic --depth"),
        ResearchCliCommand::Invalid("`--depth` requires a value".to_string())
    );
}

// -- split_args quoting (via search query) --------------------------------

#[test]
fn parse_respects_quoted_arguments() {
    match ResearchCliCommand::parse("create \"my item\" \"a topic phrase\"") {
        ResearchCliCommand::Create { name, topic, .. } => {
            assert_eq!(name, "my item");
            assert_eq!(topic, "a topic phrase");
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

// -- render helpers --------------------------------------------------------

#[test]
fn render_list_output_truncates_long_fields() {
    let items = vec![(
        "n".repeat(30),
        "t".repeat(40),
        "topic".to_string(),
        "complete".to_string(),
        "2024-01-01T00:00:00Z".to_string(),
        "2024-01-02T00:00:00Z".to_string(),
    )];
    let out = render_list_output(&items);
    assert!(out.contains("NAME"));
    assert!(
        out.contains("..."),
        "long fields should be ellipsised: {out}"
    );
    assert!(render_list_output(&[]).contains("no research items"));
}

#[test]
fn render_list_output_json_is_parseable_object() {
    let items = vec![(
        "a".to_string(),
        "b".to_string(),
        "c".to_string(),
        "d".to_string(),
        "e".to_string(),
        "f".to_string(),
    )];
    let json = render_list_output_json(&items);
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
    assert_eq!(parsed[0]["name"], "a");
    assert_eq!(parsed[0]["modified"], "f");
}

#[test]
fn render_search_output_lists_and_handles_empty() {
    let results = vec![("id".to_string(), "Title".to_string(), "snip".to_string())];
    let out = render_search_output(&results);
    assert!(out.contains("* id - Title"));
    assert!(out.contains("snip"));
    assert!(render_search_output(&[]).contains("no matches"));
}

#[test]
fn render_search_output_json_includes_path() {
    let results = vec![(
        "id".to_string(),
        "Title".to_string(),
        "snip".to_string(),
        "/p".to_string(),
    )];
    let parsed: serde_json::Value =
        serde_json::from_str(&render_search_output_json(&results)).expect("valid json");
    assert_eq!(parsed[0]["path"], "/p");
}

#[test]
fn render_show_output_includes_and_omits_preview() {
    let sources = vec![
        (
            "1".to_string(),
            "https://a".to_string(),
            "A".to_string(),
            "web".to_string(),
            Some("prev".to_string()),
        ),
        (
            "2".to_string(),
            "/p".to_string(),
            "P".to_string(),
            "local".to_string(),
            None,
        ),
    ];
    let human = render_show_output("n", "t", "top", "complete", "c", "m", &sources);
    assert!(human.contains("Research item: n"));
    assert!(human.contains("preview: prev"));
    let json: serde_json::Value = serde_json::from_str(&render_show_output_json(
        "n", "t", "top", "complete", "c", "m", &sources,
    ))
    .expect("valid json");
    assert_eq!(json["sources"][0]["preview"], "prev");
    assert!(json["sources"][1].get("preview").is_none());
}

// -- small parsers ---------------------------------------------------------

#[test]
fn parse_search_filters_extracts_and_defaults() {
    let f = parse_search_filters("status:archived name:foo bar baz");
    assert_eq!(f.status.as_deref(), Some("archived"));
    assert_eq!(f.name.as_deref(), Some("foo"));
    assert_eq!(f.text, vec!["bar", "baz"]);
    let empty = parse_search_filters("");
    assert!(empty.status.is_none() && empty.name.is_none() && empty.text.is_empty());
}

#[test]
fn build_index_name_map_parses_bullet_lines() {
    let content = "- alpha: desc\nnoise\n- beta: other\n";
    let map = build_index_name_map(content);
    assert_eq!(map.get("alpha"), Some(&0));
    assert_eq!(map.get("beta"), Some(&1));
    assert_eq!(map.len(), 2);
}

#[test]
fn output_format_depth_tier_mode_parsers() {
    assert_eq!(
        parse_output_format("executive-summary"),
        OutputFormat::ExecutiveSummary
    );
    assert_eq!(parse_output_format("nonsense"), OutputFormat::Report);
    assert_eq!(parse_depth("shallow"), Some(Depth::Shallow));
    assert_eq!(parse_depth("nonsense"), None);
    assert_eq!(parse_tier("full"), Some(Tier::Full));
    assert_eq!(parse_tier("nonsense"), None);
    assert_eq!(parse_mode("supervisor"), Some(ResearchMode::Supervisor));
    assert_eq!(parse_mode("nonsense"), None);
}

/// R-45: one primary spelling per flag, the other surfaces' spellings kept as
/// aliases, so a command copied between the CLI and the slash command parses.
#[test]
fn parse_create_accepts_both_spellings_of_age_and_fetch_concurrency() {
    for line in [
        "create t topic --fetch-concurrency 3 --age 30d",
        "create t topic --fetch-concurrently 3 --max-age 30d",
    ] {
        match ResearchCliCommand::parse(line) {
            ResearchCliCommand::Create {
                fetch_concurrency,
                max_age,
                topic,
                ..
            } => {
                assert_eq!(fetch_concurrency, Some(3), "{line}");
                assert!(max_age.is_some(), "{line}");
                assert_eq!(topic, "topic", "{line}");
            }
            other => panic!("{line}: expected Create, got {other:?}"),
        }
    }
}

/// R-45: help names the binary the user runs.
#[test]
fn help_names_the_cdmn_binary() {
    let help = ResearchCliCommand::build_help_message();
    assert!(help.contains("`cdmn research`"), "{help}");
    assert!(help.contains("--fetch-concurrency N"), "{help}");
}

/// R-46: every verb completion offers is one the parser knows.
#[test]
fn completion_verbs_all_parse() {
    use codemason_research::cli::VERBS;
    for verb in VERBS {
        let parsed = ResearchCliCommand::parse(&format!("{verb} item"));
        assert!(
            !matches!(parsed, ResearchCliCommand::Unknown(_)),
            "`{verb}` is not a verb the parser knows: {parsed:?}"
        );
    }
}

/// R-46: every flag completion offers is accepted by some verb, and every
/// `create` value flag (aliases aside) is offered, so the table cannot drift
/// from the parser.
#[test]
fn completion_flags_match_the_parser() {
    use codemason_research::cli::{COMPLETION_FLAGS, CREATE_VALUE_FLAGS, FLAG_ALIASES};
    let commands = [
        "create item topic",
        "list",
        "show item",
        "delete item",
        "continue item",
        "cluster item",
        "deck item",
    ];
    let values = ["", " 3", " 30d", " 2025-01-01", " concepts", " x"];
    for flag in COMPLETION_FLAGS {
        let accepted = commands.iter().any(|command| {
            values.iter().any(|value| {
                !matches!(
                    ResearchCliCommand::parse(&format!("{command} {flag}{value}")),
                    ResearchCliCommand::Invalid(_) | ResearchCliCommand::Unknown(_)
                )
            })
        });
        assert!(accepted, "no verb accepts `{flag}`");
        assert!(
            !FLAG_ALIASES.contains(flag),
            "`{flag}` is an alias, not a primary name"
        );
    }
    for flag in CREATE_VALUE_FLAGS {
        assert!(
            COMPLETION_FLAGS.contains(flag) || FLAG_ALIASES.contains(flag),
            "`{flag}` is missing from completion"
        );
    }
}

/// R-49: list, show and delete refuse a flag they do not take instead of
/// ignoring it.
#[test]
fn list_show_and_delete_refuse_unknown_flags() {
    for line in [
        "list --archived",
        "show item --yaml",
        "delete item --force",
        "list -a",
        "show item -j",
        "delete item --yes -n",
    ] {
        match ResearchCliCommand::parse(line) {
            ResearchCliCommand::Invalid(message) => {
                assert!(message.contains("unknown flag"), "{line}: {message}");
            }
            other => panic!("{line}: expected Invalid, got {other:?}"),
        }
    }
    assert!(matches!(
        ResearchCliCommand::parse("list --all --json"),
        ResearchCliCommand::List {
            all: true,
            json: true
        }
    ));
}

/// R-55: the slash column of the lifecycle parity table. Every action with a
/// command form is a completed verb, and `/research <verb> <name>` parses to
/// that action for that item rather than to a usage error.
#[test]
fn lifecycle_actions_parse_as_slash_commands() {
    use codemason_research::cli::{LIFECYCLE_ACTIONS, VERBS};
    for action in LIFECYCLE_ACTIONS {
        let Some(verb) = action.slash else {
            continue;
        };
        assert!(VERBS.contains(&verb), "{verb} is not a completed verb");
        let line = if verb == "delete" {
            format!("{verb} item --yes")
        } else {
            format!("{verb} item")
        };
        let parsed = ResearchCliCommand::parse(&line);
        let debug = format!("{parsed:?}");
        assert!(
            debug.contains("\"item\""),
            "/research {line} does not name the item: {debug}"
        );
        assert!(
            !matches!(
                parsed,
                ResearchCliCommand::Help
                    | ResearchCliCommand::Invalid(..)
                    | ResearchCliCommand::Unknown(_)
            ),
            "/research {line} is not a command: {debug}"
        );
    }
}

#[test]
fn test_cli_parser_schedule_takes_a_cadence_or_a_schedule() {
    use codemason_research::cli::ResearchCliCommand;
    assert_eq!(
        ResearchCliCommand::parse("schedule ai-tools weekly"),
        ResearchCliCommand::Schedule {
            name: "ai-tools".to_string(),
            schedule: "weekly".to_string(),
            notify_always: false,
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("schedule ai-tools every 2d --notify-always"),
        ResearchCliCommand::Schedule {
            name: "ai-tools".to_string(),
            schedule: "every 2d".to_string(),
            notify_always: true,
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("unschedule ai-tools"),
        ResearchCliCommand::Unschedule {
            name: "ai-tools".to_string(),
        }
    );
}

#[test]
fn test_cli_parser_schedule_refuses_missing_parts_and_unknown_flags() {
    use codemason_research::cli::ResearchCliCommand;
    let ResearchCliCommand::Invalid(no_when) = ResearchCliCommand::parse("schedule ai-tools")
    else {
        panic!("a schedule without a cadence must be refused");
    };
    assert!(no_when.contains("a schedule"), "{no_when}");
    assert!(matches!(
        ResearchCliCommand::parse("schedule"),
        ResearchCliCommand::Invalid(_)
    ));
    assert!(matches!(
        ResearchCliCommand::parse("unschedule"),
        ResearchCliCommand::Invalid(_)
    ));
    let ResearchCliCommand::Invalid(flag) =
        ResearchCliCommand::parse("schedule ai-tools daily --force")
    else {
        panic!("an unknown flag must be refused");
    };
    assert!(flag.contains("--force"), "{flag}");
}

#[test]
fn test_cli_parser_ask_takes_the_rest_as_the_question() {
    use codemason_research::cli::ResearchCliCommand;
    assert_eq!(
        ResearchCliCommand::parse("ask runtimes how fast was tokio?"),
        ResearchCliCommand::Ask {
            name: "runtimes".to_string(),
            question: "how fast was tokio?".to_string(),
        }
    );
    let ResearchCliCommand::Invalid(missing) = ResearchCliCommand::parse("ask runtimes") else {
        panic!("a question is required");
    };
    assert!(missing.contains("a question"), "{missing}");
}

#[test]
fn test_cli_parser_plan_and_review_plan_flag() {
    use codemason_research::cli::ResearchCliCommand;
    assert_eq!(
        ResearchCliCommand::parse("plan approve runtimes"),
        ResearchCliCommand::Plan {
            name: "runtimes".to_string(),
            approve: true,
        }
    );
    assert_eq!(
        ResearchCliCommand::parse("plan cancel runtimes"),
        ResearchCliCommand::Plan {
            name: "runtimes".to_string(),
            approve: false,
        }
    );
    assert!(matches!(
        ResearchCliCommand::parse("plan maybe runtimes"),
        ResearchCliCommand::Invalid(_)
    ));
    let ResearchCliCommand::Create { review_plan, .. } =
        ResearchCliCommand::parse("create runtimes rust async --review-plan")
    else {
        panic!("create parses");
    };
    assert!(review_plan);
    let req = codemason_research::ResearchRunRequest::from_invocation(
        "/research create runtimes rust async --review-plan",
    )
    .expect("replays");
    assert!(req.review_plan, "the recorded flag replays");
}

#[test]
fn test_cli_parser_collection_move_and_create_flags() {
    use codemason_research::cli::{CollectionAction, ResearchCliCommand};
    assert_eq!(
        ResearchCliCommand::parse("collection create science Prefer reviews"),
        ResearchCliCommand::Collection(CollectionAction::Create {
            name: "science".to_string(),
            instructions: "Prefer reviews".to_string(),
        })
    );
    assert_eq!(
        ResearchCliCommand::parse("collection"),
        ResearchCliCommand::Collection(CollectionAction::List)
    );
    assert!(matches!(
        ResearchCliCommand::parse("collection show"),
        ResearchCliCommand::Invalid(_)
    ));
    assert_eq!(
        ResearchCliCommand::parse("move runtimes none"),
        ResearchCliCommand::Move {
            name: "runtimes".to_string(),
            collection: None,
        }
    );
    let ResearchCliCommand::Create {
        collection, tags, ..
    } = ResearchCliCommand::parse(
        "create runtimes rust --collection science --tag rust,perf --tag io",
    )
    else {
        panic!("create parses");
    };
    assert_eq!(collection.as_deref(), Some("science"));
    assert_eq!(tags, ["rust", "perf", "io"]);
}

#[test]
fn test_cli_parser_extract() {
    use codemason_research::cli::ResearchCliCommand;
    assert_eq!(
        ResearchCliCommand::parse(
            r#"extract trial --column "Sample size: how many" --column Dose"#
        ),
        ResearchCliCommand::Extract {
            name: "trial".to_string(),
            columns: vec!["Sample size: how many".to_string(), "Dose".to_string()],
            rerun: false,
        }
    );
    assert!(matches!(
        ResearchCliCommand::parse("extract trial --rerun"),
        ResearchCliCommand::Extract { rerun: true, .. }
    ));
    assert!(matches!(
        ResearchCliCommand::parse("extract trial"),
        ResearchCliCommand::Invalid(_)
    ));
}
