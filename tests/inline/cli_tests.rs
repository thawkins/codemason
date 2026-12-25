//! Inline tests for `cli.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use clap::Parser;

use super::ResearchCommands;

/// Wrapper so `ResearchCommands` can be parsed as a standalone CLI in tests.
#[derive(Parser, Debug)]
struct TestCli {
    #[command(subcommand)]
    command: ResearchCommands,
}

/// Wrapper so `SpecCommands` can be parsed as a standalone CLI in tests.
#[derive(Parser, Debug)]
struct SpecCli {
    #[command(subcommand)]
    command: super::SpecCommands,
}

#[test]
fn govcreate_to_token_string_rebuilds_positionals_and_flags() {
    let cli = SpecCli::parse_from([
        "spec",
        "govcreate",
        "my-spec",
        "docs/arch.md",
        "./target-dir",
        "--language",
        "rust",
        "--type",
        "cmdline",
        "--stack",
        "axum",
        "--github",
        "--force",
    ]);
    let super::SpecCommands::GovCreate(args) = cli.command else {
        panic!("expected govcreate");
    };
    assert_eq!(
        args.to_token_string(),
        "my-spec docs/arch.md ./target-dir --language rust --type cmdline \
         --stack axum --github --force"
    );
}

#[test]
fn govcreate_to_token_string_omits_unset_optional_flags() {
    let cli = SpecCli::parse_from([
        "spec",
        "govcreate",
        "my-spec",
        "https://example.gov/docs",
        "/tmp/out",
        "--language",
        "python",
        "--type",
        "library",
    ]);
    let super::SpecCommands::GovCreate(args) = cli.command else {
        panic!("expected govcreate");
    };
    assert_eq!(
        args.to_token_string(),
        "my-spec https://example.gov/docs /tmp/out --language python --type library"
    );
}

#[test]
fn govcreate_github_gitlab_conflict_is_rejected_by_clap() {
    let err = SpecCli::try_parse_from([
        "spec",
        "govcreate",
        "my-spec",
        "docs/arch.md",
        "./out",
        "--language",
        "rust",
        "--type",
        "cmdline",
        "--github",
        "--gitlab",
    ])
    .expect_err("conflicting hosting flags must be rejected");
    assert!(
        err.to_string().contains("gitlab"),
        "error should name the conflicting flag: {err}"
    );
}

#[test]
fn govcreate_token_round_trip_through_shared_parser() {
    // FR-020: the rebuilt tokens must parse through the single shared
    // `SpecCommand::parse` into the same GovCreate variant fields.
    use codemason_specs::SpecCommand;
    let cli = SpecCli::parse_from([
        "spec",
        "govcreate",
        "payments-arch",
        "https://docs.example.gov/payments",
        "./payments-svc",
        "--language",
        "rust",
        "--type",
        "cmdline",
        "--force",
    ]);
    let super::SpecCommands::GovCreate(args) = cli.command else {
        panic!("expected govcreate");
    };
    let parsed = SpecCommand::parse(&format!("govcreate {}", args.to_token_string()));
    let SpecCommand::GovCreate {
        spec_id,
        content_ref,
        target_folder,
        scaffold,
        force,
    } = parsed
    else {
        panic!("expected GovCreate, got {parsed:?}");
    };
    assert_eq!(spec_id, "payments-arch");
    assert_eq!(content_ref, "https://docs.example.gov/payments");
    assert_eq!(target_folder, "./payments-svc");
    assert!(force);
    assert_eq!(
        scaffold.language().as_str(),
        "rust",
        "shared parser must accept the rebuilt language flag"
    );
}

#[test]
fn govcreate_invalid_spec_id_surfaces_usage_variant_via_shared_parser() {
    use codemason_specs::SpecCommand;
    let cli = SpecCli::parse_from([
        "spec",
        "govcreate",
        "bad$id",
        "docs/arch.md",
        "./out",
        "--language",
        "rust",
        "--type",
        "cmdline",
    ]);
    let super::SpecCommands::GovCreate(args) = cli.command else {
        panic!("expected govcreate");
    };
    let parsed = SpecCommand::parse(&format!("govcreate {}", args.to_token_string()));
    assert!(
        matches!(parsed, SpecCommand::GovCreateUsage(_)),
        "invalid spec id must produce the usage variant: {parsed:?}"
    );
}

#[test]
fn govcreate_usage_message_drops_tui_header_and_rewrites_surface_name() {
    let body = super::govcreate_usage_message();
    assert!(
        !body.contains("From: /spec govcreate"),
        "CLI usage must not carry the TUI From header: {body}"
    );
    assert!(body.contains("Usage:"), "usage block kept: {body}");
    let rewritten = body.replace("/spec govcreate", "codemason spec govcreate");
    assert!(
        rewritten.contains("codemason spec govcreate <specid>"),
        "surface name rewritten: {rewritten}"
    );
}

#[test]
fn split_authored_sections_no_markers_treats_body_as_spec() {
    let (spec, plan, testplan) =
        codemason_tools_extended::archdoc::split_authored_sections("# The spec body\n");
    assert_eq!(spec, "# The spec body\n");
    assert!(plan.contains("to be filled"));
    assert!(testplan.contains("to be filled"));
}

#[test]
fn split_authored_sections_three_markers_assign_files() {
    let body = "1. `out/specs/x/SPEC.md`\nspec body\n2. `out/specs/x/PLAN.md`\nplan body\n3. `out/specs/x/TESTPLAN.md`\ntest body\n";
    let (spec, plan, testplan) = codemason_tools_extended::archdoc::split_authored_sections(body);
    assert!(spec.contains("spec body"), "spec section: {spec}");
    assert!(plan.contains("plan body"), "plan section: {plan}");
    assert!(testplan.contains("test body"), "testplan: {testplan}");
}

#[test]
fn web_time_alias_parses_to_web_phase_timeout() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "--web-time",
        "90",
        "my-name",
        "my topic",
    ]);
    match cli.command {
        ResearchCommands::Create {
            web_phase_timeout_secs,
            ..
        } => assert_eq!(web_phase_timeout_secs, Some(90)),
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn web_time_zero_disables_deadline() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "--web-time",
        "0",
        "my-name",
        "my topic",
    ]);
    match cli.command {
        ResearchCommands::Create {
            web_phase_timeout_secs,
            ..
        } => assert_eq!(web_phase_timeout_secs, Some(0)),
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn long_form_web_phase_timeout_still_parses() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "--web-phase-timeout-secs",
        "120",
        "my-name",
        "my topic",
    ]);
    match cli.command {
        ResearchCommands::Create {
            web_phase_timeout_secs,
            ..
        } => assert_eq!(web_phase_timeout_secs, Some(120)),
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn oa_flags_parse_independently() {
    // Neither flag leaves the per-run override unset.
    let cli = TestCli::parse_from(["research", "create", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create {
            oa_enable, no_oa, ..
        } => {
            assert!(!oa_enable);
            assert!(!no_oa);
        }
        other => panic!("expected Create, got {other:?}"),
    }

    let cli = TestCli::parse_from(["research", "create", "--oa-enable", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create {
            oa_enable, no_oa, ..
        } => {
            assert!(oa_enable);
            assert!(!no_oa);
        }
        other => panic!("expected Create, got {other:?}"),
    }

    let cli = TestCli::parse_from(["research", "create", "--no-oa", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create {
            oa_enable, no_oa, ..
        } => {
            assert!(!oa_enable);
            assert!(no_oa);
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn papers_flag_defaults_to_excluding_scholarly() {
    // FR-005: scholarly engines are excluded by default; `--papers` opts
    // them back in.
    let cli = TestCli::parse_from(["research", "create", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create { papers, .. } => assert!(!papers),
        other => panic!("expected Create, got {other:?}"),
    }

    let cli = TestCli::parse_from(["research", "create", "--papers", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create { papers, .. } => assert!(papers),
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn output_limit_flags_parse_and_default_to_none() {
    // FR-006 / FR-007: both limits are optional; omitting them leaves the
    // decision to the config/default resolution downstream.
    let cli = TestCli::parse_from(["research", "create", "my-name", "my topic"]);
    match cli.command {
        ResearchCommands::Create {
            max_concepts,
            max_findings,
            ..
        } => {
            assert_eq!(max_concepts, None);
            assert_eq!(max_findings, None);
        }
        other => panic!("expected Create, got {other:?}"),
    }

    let cli = TestCli::parse_from([
        "research",
        "create",
        "--max-concepts",
        "3",
        "--max-findings",
        "9",
        "my-name",
        "my topic",
    ]);
    match cli.command {
        ResearchCommands::Create {
            max_concepts,
            max_findings,
            ..
        } => {
            assert_eq!(max_concepts, Some(3));
            assert_eq!(max_findings, Some(9));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn output_limit_zero_is_preserved_as_unbounded() {
    // FR-016: `0` is a meaningful "unbounded" sentinel, so it must parse
    // as `Some(0)` rather than collapsing to `None`.
    let cli = TestCli::parse_from([
        "research",
        "create",
        "--max-concepts",
        "0",
        "--max-findings",
        "0",
        "my-name",
        "my topic",
    ]);
    match cli.command {
        ResearchCommands::Create {
            max_concepts,
            max_findings,
            ..
        } => {
            assert_eq!(max_concepts, Some(0));
            assert_eq!(max_findings, Some(0));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

#[test]
fn output_limit_rejects_non_numeric_value() {
    // FR-019: a malformed value is rejected by clap rather than silently
    // defaulting.
    let err = TestCli::try_parse_from([
        "research",
        "create",
        "--max-concepts",
        "abc",
        "my-name",
        "my topic",
    ])
    .expect_err("non-numeric --max-concepts must be rejected");
    assert!(
        err.to_string().contains("max-concepts"),
        "error should name the offending flag: {err}"
    );
}

#[test]
fn output_limit_help_lists_both_flags() {
    let mut command = <TestCli as clap::CommandFactory>::command();
    let create = command
        .find_subcommand_mut("create")
        .expect("create subcommand exists");
    let help = create.render_long_help().to_string();
    assert!(help.contains("--max-concepts"), "{help}");
    assert!(help.contains("--max-findings"), "{help}");
}

/// Regression (#24): a flag after the topic is parsed as a flag, not folded
/// into the topic text.
#[test]
fn flags_after_the_topic_are_parsed_as_flags() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "my-name",
        "rust async runtimes",
        "--depth",
        "deep",
    ]);
    match cli.command {
        ResearchCommands::Create { topic, depth, .. } => {
            assert_eq!(topic, vec!["rust async runtimes".to_string()]);
            assert_eq!(depth.as_deref(), Some("deep"));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// Regression (#24): an unknown flag after the topic is an error, not topic
/// text.
#[test]
fn unknown_flag_after_the_topic_is_an_error() {
    let result = TestCli::try_parse_from(["research", "create", "my-name", "topic", "--bogusflag"]);
    assert!(result.is_err(), "unknown flag must be rejected: {result:?}");
}

/// Multi-word topics given as separate words still join in order.
#[test]
fn multi_word_topic_words_are_collected() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "my-name",
        "rust",
        "async",
        "--iterations",
        "2",
    ]);
    match cli.command {
        ResearchCommands::Create {
            topic, iterations, ..
        } => {
            assert_eq!(topic, vec!["rust", "async"]);
            assert_eq!(iterations, Some(2));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// `codemason spec status <id> [<status>]` parses (#40).
#[test]
fn spec_status_parses_with_and_without_a_new_status() {
    let show = SpecCli::parse_from(["spec", "status", "001-auth"]);
    let super::SpecCommands::Status { spec_id, status } = show.command else {
        panic!("expected status");
    };
    assert_eq!(spec_id, "001-auth");
    assert_eq!(status, None);

    let mv = SpecCli::parse_from(["spec", "status", "001-auth", "in_review"]);
    let super::SpecCommands::Status { status, .. } = mv.command else {
        panic!("expected status");
    };
    assert_eq!(status.as_deref(), Some("in_review"));
}

/// R-20 review: Ctrl-C at the clarification prompt ends the wait even though
/// the read itself cannot be interrupted.
#[tokio::test]
async fn read_answer_or_cancel_returns_none_on_cancel() {
    let cancel = codemason_research::RunCancel::new();
    let (_hold, release) = std::sync::mpsc::channel::<()>();
    let blocked_read = move || {
        // Never answers: the receiver waits until the test is over.
        let _ = release.recv();
        Ok(String::from("too late"))
    };
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        trigger.cancel();
    });
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::read_answer_or_cancel(blocked_read, &cancel),
    )
    .await
    .expect("the cancel ends the wait")
    .expect("no read error");
    assert_eq!(answer, None);
}

/// R-20 review: an answer typed before any cancel is returned.
#[tokio::test]
async fn read_answer_or_cancel_returns_the_answer() {
    let cancel = codemason_research::RunCancel::new();
    let answer = super::read_answer_or_cancel(|| Ok(String::from("tokio\n")), &cancel)
        .await
        .expect("no read error");
    assert_eq!(answer.as_deref(), Some("tokio\n"));
}

/// R-40b: `--json` asks for the event stream on create, continue and update,
/// and is off by default.
#[test]
fn json_flag_selects_the_event_stream() {
    let json_of = |args: &[&str]| match TestCli::parse_from(args).command {
        ResearchCommands::Create { json, .. }
        | ResearchCommands::Continue { json, .. }
        | ResearchCommands::Update { json, .. } => json,
        other => panic!("expected a session command, got {other:?}"),
    };
    assert!(!json_of(&["research", "create", "my-name", "my topic"]));
    assert!(json_of(&[
        "research", "create", "my-name", "my topic", "--json"
    ]));
    assert!(json_of(&["research", "continue", "--json", "my-name"]));
    assert!(json_of(&["research", "update", "my-name", "--json"]));
    assert!(!json_of(&["research", "update", "my-name"]));
}

/// R-44: every create option the slash command and the GUI take reaches the
/// run from the CLI too, mapped one-to-one.
#[test]
fn research_create_maps_every_model_cap_brief_and_evaluate_flag() {
    use codemason_research::cli::ResearchCliCommand;
    let cli = TestCli::parse_from([
        "research",
        "create",
        "my-name",
        "my topic",
        "--summarization-model",
        "a:sum",
        "--research-model",
        "a:res",
        "--compression-model",
        "a:comp",
        "--final-report-model",
        "a:fin",
        "--max-web-results",
        "7",
        "--max-local-sources",
        "8",
        "--max-synthesis-sources",
        "9",
        "--brief",
        "for operators",
        "--evaluate",
    ]);
    match super::research_cli_command(cli.command).expect("maps") {
        ResearchCliCommand::Create {
            summarization_model,
            research_model,
            compression_model,
            final_report_model,
            max_web_results,
            max_local_sources,
            max_synthesis_sources,
            brief,
            evaluate,
            clarify,
            ..
        } => {
            assert_eq!(summarization_model.as_deref(), Some("a:sum"));
            assert_eq!(research_model.as_deref(), Some("a:res"));
            assert_eq!(compression_model.as_deref(), Some("a:comp"));
            assert_eq!(final_report_model.as_deref(), Some("a:fin"));
            assert_eq!(max_web_results, Some(7));
            assert_eq!(max_local_sources, Some(8));
            assert_eq!(max_synthesis_sources, Some(9));
            assert_eq!(brief.as_deref(), Some("for operators"));
            assert!(evaluate);
            assert_eq!(clarify, None, "no clarify flag leaves the default");
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// R-44: `--clarify` is a plain switch, so the word after it is topic text.
#[test]
fn research_create_clarify_takes_no_value() {
    use codemason_research::cli::ResearchCliCommand;
    let cli = TestCli::parse_from(["research", "create", "my-name", "--clarify", "rust"]);
    match super::research_cli_command(cli.command).expect("maps") {
        ResearchCliCommand::Create { topic, clarify, .. } => {
            assert_eq!(topic, "rust");
            assert_eq!(clarify, Some(true));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// R-45: the slash spellings are the CLI's primary ones, and the old CLI
/// spellings still parse as aliases.
#[test]
fn research_create_accepts_both_spellings_of_renamed_flags() {
    for args in [
        [
            "--from-url",
            "https://a.example",
            "--age",
            "30d",
            "--fetch-concurrency",
            "3",
        ],
        [
            "--from-urls",
            "https://a.example",
            "--max-age",
            "30d",
            "--fetch-concurrently",
            "3",
        ],
    ] {
        let mut argv = vec!["research", "create", "my-name"];
        argv.extend(args);
        let cli = TestCli::parse_from(argv);
        match cli.command {
            ResearchCommands::Create {
                from_urls,
                max_age,
                fetch_concurrency,
                ..
            } => {
                assert_eq!(from_urls, vec!["https://a.example".to_string()]);
                assert_eq!(max_age.as_deref(), Some("30d"));
                assert_eq!(fetch_concurrency, Some(3));
            }
            other => panic!("expected Create, got {other:?}"),
        }
    }
}

/// R-47: `-h` shows the flags most runs need and leaves the tuning knobs to
/// `--help`, which still lists every flag.
#[test]
fn research_create_short_help_hides_tuning_flags() {
    let mut command = <TestCli as clap::CommandFactory>::command();
    let create = command
        .find_subcommand_mut("create")
        .expect("create subcommand exists");
    let short = create.render_help().to_string();
    let long = create.render_long_help().to_string();
    for shown in [
        "--from-url",
        "--depth",
        "--format",
        "--brief",
        "--age",
        "--clarify",
    ] {
        assert!(short.contains(shown), "{shown} missing from -h:\n{short}");
    }
    for tuning in [
        "--fetch-concurrency",
        "--search-retry-base-delay-ms",
        "--max-synthesis-sources",
        "--research-model",
    ] {
        assert!(!short.contains(tuning), "{tuning} is in -h:\n{short}");
        assert!(long.contains(tuning), "{tuning} missing from --help");
    }
    let flags = short
        .lines()
        .filter(|l| l.trim_start().starts_with("--"))
        .count();
    assert!(flags <= 16, "-h lists {flags} flags:\n{short}");
}

/// R-48: `cdmn research config` parses and maps to the config command, whose
/// handler was unreachable without the subcommand.
#[test]
fn research_config_subcommand_is_reachable() {
    use codemason_research::cli::ResearchCliCommand;
    let cli = TestCli::parse_from(["research", "config"]);
    assert!(matches!(
        super::research_cli_command(cli.command).expect("maps"),
        ResearchCliCommand::Config
    ));
}

/// R-44 review: every create option the CLI parses reaches the run request,
/// including the ones the execution arm used to drop with `..`.
#[test]
fn research_create_forwards_every_option_to_the_run_request() {
    let cli = TestCli::parse_from([
        "research",
        "create",
        "my-name",
        "my topic",
        "--summarization-model",
        "a:sum",
        "--oa-enable",
        "--max-queries",
        "4",
        "--max-concepts",
        "3",
        "--max-findings",
        "9",
        "--brief",
        "for operators",
        "--evaluate",
    ]);
    let command = super::research_cli_command(cli.command).expect("maps");
    let req = super::create_run_request(command, Some("argv".to_string())).expect("create");
    assert_eq!(req.summarization_model.as_deref(), Some("a:sum"));
    assert_eq!(req.open_access_recovery, Some(true));
    assert_eq!(req.max_queries, Some(4));
    assert_eq!(req.max_concepts, Some(3));
    assert_eq!(req.max_findings, Some(9));
    assert_eq!(req.brief.as_deref(), Some("for operators"));
    assert_eq!(req.evaluate, Some(true));
    assert_eq!(req.invocation.as_deref(), Some("argv"));
}

/// PR 244 review: the recorded CLI invocation quotes values, so a multi-word
/// `--brief` replays whole instead of as its first word.
#[test]
fn record_cli_invocation_keeps_multi_word_values() {
    let argv = [
        "cdmn",
        "research",
        "create",
        "x",
        "rust async",
        "--brief",
        "for senior engineers",
        "--mode=supervisor",
        "--sources-dir=my docs",
    ]
    .map(String::from);
    let recorded = super::record_cli_invocation(argv);
    let req = codemason_research::ResearchRunRequest::from_invocation(&recorded).expect("parses");
    assert_eq!(req.name, "x");
    assert_eq!(req.topic, "rust async");
    assert_eq!(req.brief.as_deref(), Some("for senior engineers"));
    assert_eq!(req.mode.as_deref(), Some("supervisor"));
    assert_eq!(req.sources_dir.as_deref(), Some("my docs"));
}

/// PR 244 review: `--clarify=false` still parses and turns clarification off.
#[test]
fn research_create_clarify_accepts_equals_bool() {
    use codemason_research::cli::ResearchCliCommand;
    let cli = TestCli::parse_from(["research", "create", "--clarify=false", "x", "rust"]);
    match super::research_cli_command(cli.command).expect("maps") {
        ResearchCliCommand::Create {
            name,
            topic,
            clarify,
            ..
        } => {
            assert_eq!(name, "x");
            assert_eq!(topic, "rust");
            assert_eq!(clarify, Some(false));
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

/// PR 244 review: the old `--clarify false` spelling is refused wherever the
/// flag sits, rather than read as a name or topic word with clarification on;
/// `--clarify rust` (R-44) and a literal after `--` are not.
#[test]
fn spaced_clarify_value_is_detected_by_position() {
    let argv = |args: &[&str]| args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
    for refused in [
        argv(&[
            "cdmn",
            "research",
            "create",
            "--clarify",
            "false",
            "x",
            "rust",
        ]),
        argv(&[
            "cdmn",
            "research",
            "create",
            "x",
            "--clarify",
            "true",
            "rust",
        ]),
        argv(&[
            "cdmn",
            "research",
            "create",
            "x",
            "rust",
            "--clarify",
            "false",
        ]),
    ] {
        assert!(
            super::spaced_clarify_value(&refused),
            "{refused:?} must be refused"
        );
    }
    for allowed in [
        argv(&["cdmn", "research", "create", "x", "--clarify", "rust"]),
        argv(&[
            "cdmn",
            "research",
            "create",
            "x",
            "false",
            "memories",
            "--clarify",
        ]),
        argv(&["cdmn", "research", "create", "x", "--clarify=false", "rust"]),
        argv(&[
            "cdmn",
            "research",
            "create",
            "x",
            "rust",
            "--",
            "--clarify",
            "false",
        ]),
    ] {
        assert!(
            !super::spaced_clarify_value(&allowed),
            "{allowed:?} must be allowed"
        );
    }
}

/// PR 246 review: an empty value (`--brief=`) replays as empty instead of
/// handing its slot to the next flag.
#[test]
fn record_cli_invocation_keeps_empty_values() {
    let argv = [
        "cdmn",
        "research",
        "create",
        "x",
        "topic",
        "--brief=",
        "--evaluate",
    ]
    .map(String::from);
    let recorded = super::record_cli_invocation(argv);
    let req = codemason_research::ResearchRunRequest::from_invocation(&recorded).expect("parses");
    assert_eq!(req.brief.as_deref(), Some(""));
    assert_eq!(req.evaluate, Some(true));
    assert_eq!(req.topic, "topic");
}

/// PR 246 review: after `--` every argument is a literal, so a topic that
/// looks like a flag replays as topic text, not as an option.
#[test]
fn record_cli_invocation_keeps_literals_after_terminator() {
    let argv = ["cdmn", "research", "create", "x", "--", "--mode=supervisor"].map(String::from);
    let recorded = super::record_cli_invocation(argv);
    let req = codemason_research::ResearchRunRequest::from_invocation(&recorded).expect("parses");
    assert_eq!(req.topic, "--mode=supervisor");
    assert_eq!(req.mode, None);
}

/// PR 244 review: `cdmn research create` refuses a name already on disk, as
/// the app and `POST /research` do, and says how to re-run or remove it.
#[test]
fn existing_item_refusal_refuses_a_name_on_disk() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/temp/cli-existing-item-refusal")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(root.join("kilo/sources")).expect("item dir");
    let refusal = super::existing_item_refusal(&root, "kilo").expect("refused");
    assert!(refusal.contains("already exists"), "got: {refusal}");
    assert!(
        refusal.contains("cdmn research update kilo"),
        "got: {refusal}"
    );
    assert!(super::existing_item_refusal(&root, "free-name").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// The CLI takes the research-type flags, and its recording replays them,
/// names with spaces and quotes included.
#[test]
fn research_type_flags_reach_the_command_and_replay() {
    let argv = [
        "cdmn",
        "research",
        "create",
        "suvs",
        "small SUVs",
        "--type",
        "compare",
        "--alternative",
        "Ford Puma",
        "--alternative=the \"sport\" one",
        "--property",
        "boot space",
        "--no-review",
    ]
    .map(String::from);
    let cli = TestCli::parse_from(argv[1..].iter());
    let command = super::research_cli_command(cli.command).expect("maps");
    let typed = command.recipe_options().expect("options");

    let req = super::create_run_request(command, Some(super::record_cli_invocation(argv)))
        .expect("request");
    let replayed = codemason_research::ResearchRunRequest::from_invocation(
        req.invocation.as_deref().expect("recorded"),
    )
    .expect("replays");

    assert_eq!(req.recipe, typed);
    assert_eq!(replayed.recipe, typed);
    assert_eq!(typed.alternatives, ["Ford Puma", "the \"sport\" one"]);
    assert_eq!(typed.properties, ["boot space"]);
    assert!(typed.no_review);
}

#[test]
fn research_export_takes_update() {
    use codemason_research::cli::ResearchCliCommand;
    for (args, wanted) in [
        (&["research", "export", "models"][..], false),
        (&["research", "export", "models", "--update"][..], true),
    ] {
        let cli = TestCli::parse_from(args);
        match super::research_cli_command(cli.command).expect("maps") {
            ResearchCliCommand::Export { update, .. } => assert_eq!(update, wanted),
            other => panic!("expected Export, got {other:?}"),
        }
    }
}

/// `research update --type track` takes what the slash command takes, and
/// nothing else becomes a tracker.
#[test]
fn research_update_takes_type_track_and_its_options() {
    let parse = |options: &[&str]| {
        let line = ["research", "update", "cars"].into_iter();
        let cli = TestCli::parse_from(line.chain(options.iter().copied()));
        super::research_cli_command(cli.command)
    };
    let update = |track| codemason_research::ResearchCliCommand::Update {
        name: "cars".to_string(),
        track,
    };
    assert_eq!(parse(&[]).expect("plain"), update(None));
    let from = codemason_research::TrackFrom {
        properties: vec!["price".to_string(), "release date".to_string()],
        no_review: true,
    };
    let options = [
        "--type",
        "track",
        "--property",
        "price",
        "--property",
        "release date",
        "--no-review",
    ];
    assert_eq!(parse(&options).expect("track"), update(Some(from)));
    for refused in [
        &["--type", "compare"][..],
        &["--type", "report"],
        &["--type", "news"],
        &["--property", "price"],
        &["--no-review"],
    ] {
        assert!(parse(refused).is_err(), "{refused:?}");
    }
}

/// Every `cdmn research` line in the documents is one the command line takes.
#[test]
fn documented_research_commands_parse() {
    let documents = [
        include_str!("../../QUICKSTART.md"),
        include_str!("../../docs/howtos/research.md"),
    ];
    let mut refused = Vec::new();
    let mut parsed = 0;
    for line in documents.iter().flat_map(|text| text.lines()) {
        let line = line.trim().trim_start_matches("$ ");
        let Some(command) = line.strip_prefix("cdmn research ") else {
            continue;
        };
        let command = command.split(" | ").next().unwrap_or(command);
        let command = command.split("  #").next().unwrap_or(command);
        let command = command.trim().trim_end_matches(" 2>&1");
        // What is between two quotes is one word.
        let words = command.split('"').enumerate().flat_map(|(at, part)| {
            if at % 2 == 1 {
                vec![part]
            } else {
                part.split_whitespace().collect()
            }
        });
        let words = std::iter::once("research").chain(words);
        match TestCli::try_parse_from(words).map(|cli| super::research_cli_command(cli.command)) {
            Ok(Ok(_)) => parsed += 1,
            Err(help) if help.kind() == clap::error::ErrorKind::DisplayHelp => parsed += 1,
            Ok(Err(why)) => refused.push(format!("{command}: {why}")),
            Err(why) => refused.push(format!("{command}: {why}")),
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
    assert!(parsed > 30, "only {parsed} commands were found");
}
