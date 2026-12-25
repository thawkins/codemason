//! Tests for `/research update` invocation replay.
//!
//! The recorded frontmatter `invocation` string is written in three
//! front-end grammars (CLI argv, TUI slash command, HTTP summary).
//! [`codemason_research::ResearchRunRequest::from_invocation`] must rebuild a
//! replayable request from each of them, and the shared
//! [`codemason_research::cli::ResearchCliCommand`] parser must accept the new
//! `update <name>` verb.

use codemason_research::cli::ResearchCliCommand;
use codemason_research::{InvocationParseError, ResearchRunRequest};

// -- CLI argv form ---------------------------------------------------------

#[test]
fn from_invocation_parses_cli_argv_form() {
    let recorded = r#"target/debug/cdmn research create rust-async "Rust async patterns" --tier full --use-local --format imrad"#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("CLI form must parse");
    assert_eq!(req.name, "rust-async");
    assert_eq!(req.topic, "Rust async patterns");
    assert_eq!(req.tier.as_deref(), Some("full"));
    assert_eq!(req.output_format.as_deref(), Some("imrad"));
    assert!(req.use_local);
    // The replayed request keeps the recorded command so the re-run re-stamps
    // the original invocation rather than the update command.
    assert_eq!(req.invocation.as_deref(), Some(recorded));
}

#[test]
fn from_invocation_parses_cli_argv_with_plural_clap_flags() {
    // clap derives `--from-urls`/`--from-files` from the field names; the
    // shared parser must accept both spellings.
    let recorded =
        "codemason research create seeded --from-urls https://example.com/a --from-files docs/x.md";
    let req = ResearchRunRequest::from_invocation(recorded).expect("plural flags must parse");
    assert_eq!(req.name, "seeded");
    assert_eq!(req.from_urls, vec!["https://example.com/a"]);
    assert_eq!(req.from_files, vec!["docs/x.md"]);
}

#[test]
fn from_invocation_preserves_model_and_concurrency_flags() {
    let recorded = "codemason research create deep-dive topic --mode supervisor \
                    --max-concurrent-research-units 4 --summarization-model openai:gpt-4.1-mini \
                    --clarify --papers --evaluate";
    let req = ResearchRunRequest::from_invocation(recorded).expect("flags must parse");
    assert_eq!(req.mode.as_deref(), Some("supervisor"));
    assert_eq!(req.max_concurrent_research_units, Some(4));
    assert_eq!(
        req.summarization_model.as_deref(),
        Some("openai:gpt-4.1-mini")
    );
    assert_eq!(req.clarify, Some(true));
    assert!(req.papers);
    assert_eq!(req.evaluate, Some(true));
}

// -- TUI slash form --------------------------------------------------------

#[test]
fn from_invocation_parses_tui_slash_form() {
    let recorded = r#"/research create rust-async "Rust async patterns" --tier full"#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("TUI form must parse");
    assert_eq!(req.name, "rust-async");
    assert_eq!(req.topic, "Rust async patterns");
    assert_eq!(req.tier.as_deref(), Some("full"));
    assert_eq!(req.invocation.as_deref(), Some(recorded));
}

// -- HTTP summary form -----------------------------------------------------

#[test]
fn from_invocation_parses_http_summary_form() {
    let recorded = r#"POST /research api-topic "Rust lifetimes" --tier full --use-local --brief "focus on drop rules""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("HTTP form must parse");
    assert_eq!(req.name, "api-topic");
    assert_eq!(req.topic, "Rust lifetimes");
    assert_eq!(req.tier.as_deref(), Some("full"));
    assert!(req.use_local);
    assert_eq!(req.brief.as_deref(), Some("focus on drop rules"));
    assert_eq!(req.invocation.as_deref(), Some(recorded));
}

#[test]
fn from_invocation_parses_http_summary_with_flags() {
    let recorded = "POST /research http-run \"topic\" --mode competitive --format comparison-table \
                    --from-url https://example.com --iterations 2";
    let req = ResearchRunRequest::from_invocation(recorded).expect("HTTP flags must parse");
    assert_eq!(req.name, "http-run");
    assert_eq!(req.mode.as_deref(), Some("competitive"));
    assert_eq!(req.output_format.as_deref(), Some("comparison-table"));
    assert_eq!(req.from_urls, vec!["https://example.com"]);
    assert_eq!(req.iterations, Some(2));
}

// -- Round trip: create -> invocation -> replay ------------------------------

#[test]
fn replayed_request_builds_the_same_session_config() {
    use codemason_research::build_session_config;

    let recorded = r#"codemason research create roundtrip "some topic" --tier full --use-local --mode supervisor"#;
    let original = ResearchRunRequest::from_invocation(recorded).expect("must parse");
    let replayed = ResearchRunRequest::from_invocation(&original.invocation.clone().unwrap())
        .expect("replay must parse");
    assert_eq!(original, replayed, "replay of the replay must be stable");
    // Both map to equivalent session configs.
    let a = build_session_config(&original, None);
    let b = build_session_config(&replayed, None);
    assert_eq!(a.engine.mode, b.engine.mode);
    assert_eq!(a.engine.tier, b.engine.tier);
    assert_eq!(a.local.disable_local, b.local.disable_local);
}

// -- Error cases -----------------------------------------------------------

#[test]
fn from_invocation_rejects_empty_string() {
    let err = ResearchRunRequest::from_invocation("   ").expect_err("empty must fail");
    assert!(matches!(err, InvocationParseError::Empty));
}

#[test]
fn from_invocation_rejects_non_create_verbs() {
    let err = ResearchRunRequest::from_invocation("codemason research list --all")
        .expect_err("non-create must fail");
    assert!(matches!(err, InvocationParseError::NotCreate(_)));
    let err = ResearchRunRequest::from_invocation("/research delete doomed")
        .expect_err("delete must fail");
    assert!(matches!(err, InvocationParseError::NotCreate(_)));
}

#[test]
fn from_invocation_rejects_create_without_name() {
    let err = ResearchRunRequest::from_invocation("codemason research create")
        .expect_err("missing name must fail");
    assert!(matches!(err, InvocationParseError::MissingName));
}

// -- `update` verb in the shared parser ------------------------------------

#[test]
fn parse_update_takes_first_positional_name() {
    match ResearchCliCommand::parse("update my-research") {
        ResearchCliCommand::Update { name, .. } => assert_eq!(name, "my-research"),
        other => panic!("expected Update, got {other:?}"),
    }
}

#[test]
fn parse_update_tolerates_extra_arguments() {
    // Recorded CLI/TUI/HTTP update invocations may carry stray arguments;
    // they are tolerated and ignored so replay stays simple.
    match ResearchCliCommand::parse("update my-research --flag value") {
        ResearchCliCommand::Update { name, .. } => assert_eq!(name, "my-research"),
        other => panic!("expected Update, got {other:?}"),
    }
}

#[test]
fn parse_update_without_name_is_a_usage_error() {
    assert_eq!(
        ResearchCliCommand::parse("update"),
        ResearchCliCommand::Invalid("`update` requires a research item name".to_string())
    );
}

#[test]
fn help_message_lists_update() {
    let help = ResearchCliCommand::build_help_message();
    assert!(
        help.contains("update <name>"),
        "help table must document the update verb; got:\n{help}"
    );
}

// -- Recorded-form quoting and escapes ------------------------------------
//
// A recorded line is written from values, not typed, so it is read by the
// recorded tokenizer: a quoted token is a literal rather than a flag, and `\"`
// and `\\` stand for the two characters a value may itself hold. Typed input
// keeps its own reading - quoting groups words, but a flag is still a flag.

#[test]
fn recorded_parse_reads_a_quoted_token_as_a_literal_not_a_flag() {
    // A topic naming a switch would otherwise set the switch and leave the run
    // without the topic it was recorded from.
    let recorded = r#"create my-research "--use-local""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(req.name, "my-research");
    assert_eq!(req.topic, "--use-local");
    assert!(!req.use_local, "a quoted token is not a switch");

    let recorded = r#"create my-research "--no-oa""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(req.topic, "--no-oa");
    assert_eq!(req.open_access_recovery, None);
}

#[test]
fn recorded_parse_keeps_escaped_quotes_and_backslashes() {
    let recorded = r#"create my-research "Why \"Rust\" now""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(req.topic, "Why \"Rust\" now");

    let recorded = r#"create my-research "C:\\notes\\a b""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(req.topic, r"C:\notes\a b");

    // A backslash before anything but a quote or backslash is itself, so a
    // Windows path that happens to hold one is not rewritten.
    let recorded = r#"create my-research "C:\notes\a""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(req.topic, r"C:\notes\a");
}

#[test]
fn recorded_escapes_apply_to_a_flag_value_too() {
    let recorded = r#"create my-research topic --brief "--use-local and a \"quote\"""#;
    let req = ResearchRunRequest::from_invocation(recorded).expect("recorded form must parse");
    assert_eq!(
        req.brief.as_deref(),
        Some("--use-local and a \"quote\""),
        "the value is the quoted token, not a switch"
    );
    assert!(!req.use_local);
}

#[test]
fn typed_parse_is_unchanged_by_the_recorded_escaping() {
    // The typed grammar has no escape, and quoting still groups words only, so
    // a typed quoted flag is a flag: only a recorded line is read the other way.
    match ResearchCliCommand::parse(r#"create my-research "--use-local""#) {
        ResearchCliCommand::Create {
            name,
            topic,
            use_local,
            ..
        } => {
            assert_eq!(name, "my-research");
            assert!(topic.is_empty(), "a typed quoted flag is still a flag");
            assert!(use_local, "a typed quoted flag still sets the switch");
        }
        other => panic!("expected Create, got {other:?}"),
    }
}

// -- research types --------------------------------------------------------

#[test]
fn test_type_options_survive_the_recording_round_trip() {
    use codemason_research::cli::quote_recorded_value;
    let alternatives = [
        "Ford Puma",
        "the \"sport\" model",
        "Acme, Inc.",
        "--no-review",
    ];
    let mut recorded = format!(
        "/research create suvs {} --type compare --property {} --no-review",
        quote_recorded_value("small SUVs"),
        quote_recorded_value("boot \\ space"),
    );
    for name in alternatives {
        recorded.push_str(&format!(" --alternative {}", quote_recorded_value(name)));
    }

    let req = ResearchRunRequest::from_invocation(&recorded).expect("must replay");

    assert_eq!(req.topic, "small SUVs");
    assert_eq!(req.recipe.kind.as_str(), "compare");
    assert_eq!(req.recipe.alternatives, alternatives);
    assert_eq!(req.recipe.properties, ["boot \\ space"]);
    assert!(req.recipe.no_review);
}

/// Reads the checked-in `research/` folder; never writes to it.
#[test]
fn test_every_recorded_invocation_still_parses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../research");
    let mut seen = 0;
    for item in std::fs::read_dir(&root).expect("research folder") {
        let dir = item.expect("entry").path();
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files {
            let path = file.expect("file").path();
            let report = path.extension().is_some_and(|e| e == "md")
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("RESEARCH"));
            if !report {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read report");
            let Some(line) = text.lines().find(|l| l.starts_with("invocation: ")) else {
                continue;
            };
            let block = format!("name: replay\ntitle: replay\n{line}\n");
            let recorded = codemason_research::ResearchItem::from_frontmatter(&block)
                .expect("frontmatter")
                .invocation
                .expect("invocation");
            ResearchRunRequest::from_invocation(&recorded)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            seen += 1;
        }
    }
    assert!(
        seen > 0,
        "no recorded invocation found under {}",
        root.display()
    );
}

// -- Flags of the program, not of the item ----------------------------------

#[test]
fn from_invocation_keeps_flags_of_the_program_out_of_the_topic() {
    for recorded in [
        "cdmn research create x --json heat pump grants",
        "cdmn research create --json x heat pump grants",
        "cdmn research create x heat pump grants --json --tier full",
        "cdmn research create x heat --yes pump --log grants --no-tui --dry-run",
        "cdmn research create x heat pump grants --log-level debug --model a:b",
        "cdmn research create x heat pump grants --log-level=debug --agent=general",
    ] {
        let req = ResearchRunRequest::from_invocation(recorded).expect(recorded);
        assert_eq!(
            (&*req.name, &*req.topic),
            ("x", "heat pump grants"),
            "{recorded}"
        );
    }
    let quoted = r#"cdmn research create x "--json" output of "--model" flags"#;
    let req = ResearchRunRequest::from_invocation(quoted).expect("quoted");
    assert_eq!(req.topic, "--json output of --model flags");
}

/// Typed at the slash command they are still refused.
#[test]
fn a_typed_create_refuses_flags_of_the_program() {
    let typed = ResearchCliCommand::parse("create x --json heat pumps");
    assert!(
        matches!(&typed, ResearchCliCommand::Invalid(why) if why.contains("--json")),
        "{typed:?}"
    );
}
