//! `--type` and its companions: parsing, refusals, the recorded type and the
//! run-time guard for types that have no pipeline yet.

use std::sync::{Arc, Mutex};

use codemason_research::cli::{ResearchCliCommand, recorded_slash_invocation};
use codemason_research::collection::{Collection, CollectionDefaults, apply_to_request};
use codemason_research::recipe::{ResearchKind, continue_refusal};
use codemason_research::{
    NoopAnalysisEngine, ResearchIo, ResearchItem, ResearchManager, ResearchName,
    ResearchRunRequest, ResearchSession, SessionConfig, SessionEvent, SessionObserver,
    build_session_config,
};

/// Every flag spec section 11 says steers only the report pipeline, with a
/// value where it takes one.
const REPORT_ONLY: &[&str] = &[
    "--mode tiered",
    "--tier full",
    "--format imrad",
    "--iterations 2",
    "--chapter-count 3",
    "--template t",
    "--brief b",
    "--review-plan",
    "--clarify",
    "--max-queries 4",
    "--max-findings 5",
    "--from-url https://example.com/a",
    "--from-file a.md",
    "--use-local",
    "--use-specs",
    "--sources-dir docs",
    "--max-local-sources 3",
    "--local-concurrently 2",
    "--local-phase-timeout-secs 9",
];

fn invalid(line: &str) -> String {
    match ResearchCliCommand::parse(line) {
        ResearchCliCommand::Invalid(message) => message,
        other => panic!("`{line}` was not refused: {other:?}"),
    }
}

fn request(line: &str) -> ResearchRunRequest {
    ResearchRunRequest::from_invocation(&format!("/research {line}"))
        .unwrap_or_else(|e| panic!("`{line}`: {e}"))
}

#[test]
fn test_compare_refuses_a_report_only_flag_by_name() {
    let message = invalid("create suvs small SUVs --type compare --tier full");
    assert!(
        message.contains("--tier") && message.contains("--type compare"),
        "{message}"
    );
}

#[test]
fn test_every_report_only_flag_is_refused() {
    for kind in ["compare", "track"] {
        for flag in REPORT_ONLY {
            let message = invalid(&format!("create s topic --type {kind} {flag}"));
            let name = flag.split(' ').next().unwrap_or_default();
            assert!(
                message.contains(name) && message.contains(&format!("--type {kind}")),
                "{flag} with {kind}: {message}"
            );
        }
    }
}

/// The command line and a request name the same options, so that no front end
/// lets one through.
#[test]
fn test_a_request_names_the_report_only_flags_the_command_line_does() {
    for flag in REPORT_ONLY {
        let name = flag.split(' ').next().unwrap_or_default();
        let given = request(&format!("create s topic {flag}")).report_only_flags();
        assert_eq!(given, [name]);
    }
    let all = REPORT_ONLY.join(" ");
    let given = request(&format!("create s topic {all}")).report_only_flags();
    let refused = invalid(&format!("create s topic --type track {all}"));
    assert!(refused.contains(&given.join("`, `")), "{refused}");
}

#[test]
fn test_report_still_takes_every_report_only_flag() {
    for flag in REPORT_ONLY {
        let cmd = ResearchCliCommand::parse(&format!("create s topic {flag}"));
        assert!(matches!(cmd, ResearchCliCommand::Create { .. }), "{flag}");
    }
}

#[test]
fn test_search_flags_are_honoured_for_every_type() {
    let flags = "--depth deep --age 6m --site example.com --exclude-site x.com --prefer-sites \
                 --papers --use-pdf --web-time 60 --max-search-calls 9 --fetch-concurrency 3 \
                 --fetch-timeout-secs 5 --search-max-retries 1 --search-retry-base-delay-ms 10 \
                 --research-model a:b --tag t --collection c --no-clarify";
    for kind in ["report", "compare", "track"] {
        let req = request(&format!("create s topic --type {kind} {flags}"));
        assert_eq!(req.recipe.kind.as_str(), kind);
        assert_eq!(req.depth.as_deref(), Some("deep"));
        assert_eq!(req.web_phase_timeout_secs, Some(60));
    }
}

#[test]
fn test_alternative_needs_compare() {
    for line in [
        "create s topic --alternative Golf",
        "create s topic --type track --alternative Golf",
    ] {
        let message = invalid(line);
        assert!(message.contains("--alternative"), "{message}");
        assert!(message.contains("--type compare"), "{message}");
    }
}

#[test]
fn test_property_needs_compare_or_track() {
    let message = invalid("create s topic --property price");
    assert!(message.contains("--property"), "{message}");
    let message = invalid("create s topic --no-review");
    assert!(message.contains("--no-review"), "{message}");
    for kind in ["compare", "track"] {
        let req = request(&format!(
            "create s topic --type {kind} --property price --no-review"
        ));
        assert_eq!(req.recipe.properties, ["price"]);
        assert!(req.recipe.no_review);
    }
}

#[test]
fn test_unknown_type_names_the_choices() {
    let message = invalid("create s topic --type versus");
    for word in ["versus", "report", "compare", "track"] {
        assert!(message.contains(word), "{message}");
    }
}

#[test]
fn test_repeated_alternatives_keep_order() {
    let req = request(
        "create s topic --type compare --alternative \"Ford Puma\" --alternative Golf \
         --alternative \"Acme, Inc.\"",
    );
    assert_eq!(req.recipe.alternatives, ["Ford Puma", "Golf", "Acme, Inc."]);
}

#[test]
fn test_type_is_recorded_and_absent_means_report() {
    let mut item = ResearchItem::new(ResearchName::try_new("suvs").unwrap(), "t", "t");
    assert!(!item.render_frontmatter().contains("type:"));
    item.kind = ResearchKind::Compare;
    let text = item.render_frontmatter();
    assert!(text.contains("type: compare"));
}

#[test]
fn test_frontmatter_type_round_trips() {
    for kind in [
        ResearchKind::Report,
        ResearchKind::Compare,
        ResearchKind::Track,
    ] {
        let mut item = ResearchItem::new(ResearchName::try_new("suvs").unwrap(), "t", "t");
        item.kind = kind;
        let parsed = ResearchItem::from_frontmatter(&item.render_frontmatter()).unwrap();
        assert_eq!(parsed.kind, kind);
    }
}

#[test]
fn test_unknown_frontmatter_type_reads_as_report() {
    let item = ResearchItem::from_frontmatter("name: suvs\ntitle: t\ntype: versus\n").unwrap();
    assert_eq!(item.kind, ResearchKind::Report);
}

#[test]
fn test_continue_refusal_points_to_update() {
    assert_eq!(continue_refusal(ResearchKind::Report, "s"), None);
    for kind in [ResearchKind::Compare, ResearchKind::Track] {
        let message = continue_refusal(kind, "s").unwrap();
        assert!(message.contains("/research update s"), "{message}");
    }
}

#[tokio::test]
async fn test_continue_is_refused_and_points_to_update() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let dir = tmp.path().to_path_buf();
    let manager = ResearchManager::new(dir.clone());
    manager.create("suvs", "t", "t").await.unwrap();
    let path = ResearchIo::item_dir(&dir, &ResearchName::try_new("suvs").unwrap());
    let report = std::fs::read_dir(&path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("RESEARCH-") && name.ends_with(".md")
        })
        .unwrap();
    let text = std::fs::read_to_string(&report).unwrap();
    let typed = text.replacen("---\n", "---\ntype: track\n", 1);
    std::fs::write(&report, &typed).unwrap();

    let err = manager.continue_item("suvs", None).await.unwrap_err();

    assert!(err.to_string().contains("/research update suvs"), "{err}");
    assert_eq!(std::fs::read_to_string(&report).unwrap(), typed);
}

fn collection() -> Collection {
    Collection {
        name: "c".to_string(),
        instructions: "be brief".to_string(),
        pinned_sources: vec!["https://example.com/a".to_string(), "a.md".to_string()],
        defaults: CollectionDefaults {
            depth: Some("deep".to_string()),
            tier: Some("light".to_string()),
            mode: Some("supervisor".to_string()),
            format: Some("imrad".to_string()),
        },
    }
}

#[test]
fn test_collection_report_defaults_are_ignored_with_a_note() {
    let mut req = request("create s topic --type compare");
    apply_to_request(&collection(), &mut req);
    assert_eq!(req.depth.as_deref(), Some("deep"));
    assert_eq!((req.tier, req.mode, req.output_format), (None, None, None));
    assert_eq!(req.brief, None);
    assert!(req.from_urls.is_empty() && req.from_files.is_empty());
    assert_eq!(
        req.ignored_settings,
        [
            "--brief",
            "--from-url",
            "--from-file",
            "--tier",
            "--mode",
            "--format"
        ]
    );

    let mut report = request("create s topic");
    apply_to_request(&collection(), &mut report);
    assert_eq!(report.tier.as_deref(), Some("light"));
    assert_eq!(report.ignored_settings, Vec::<String>::new());
}

#[derive(Default)]
struct Events(Mutex<Vec<SessionEvent>>);

impl SessionObserver for Events {
    fn on_event(&self, event: SessionEvent) {
        self.0.lock().unwrap().push(event);
    }
}

fn session(dir: &std::path::Path) -> ResearchSession {
    ResearchSession::new(
        ResearchManager::new(dir.to_path_buf()),
        None,
        None,
        Arc::new(NoopAnalysisEngine),
    )
}

#[tokio::test]
async fn test_a_type_that_cannot_run_fails_before_any_item_is_made() {
    for kind in ["compare", "track"] {
        let tmp = crate::test_temp_dir().expect("temp dir");
        let dir = tmp.path().to_path_buf();
        let mut req = request(&format!("create suvs topic --type {kind}"));
        apply_to_request(&collection(), &mut req);
        let config: SessionConfig = build_session_config(&req, None);
        let events = Arc::new(Events::default());

        let err = session(&dir)
            .run("suvs", "t", &config, events.clone())
            .await
            .unwrap_err();

        // This session has no model, which neither type can work without.
        assert!(err.to_string().contains("needs a model"), "{err}");
        assert!(!dir.join("suvs").exists(), "{kind} made an item folder");
        let events = events.0.lock().unwrap();
        assert!(
            events.iter().any(|e| matches!(
                e,
                SessionEvent::RunStep { detail: Some(d), .. } if d.contains("--tier")
            )),
            "the run's log names the dropped settings: {events:?}"
        );
    }
}

#[test]
fn test_help_starts_with_types_and_keeps_old_flags_under_expert_options() {
    let help = ResearchCliCommand::build_help_message();
    let types = help.find("Types (").expect("types block");
    let verbs = help.find("  create <name>").expect("verbs");
    assert!(types < verbs, "{help}");
    let (common, expert) = help.split_once("Expert options:").expect("expert block");
    for flag in [
        "--type",
        "--depth",
        "--age",
        "--alternative",
        "--property",
        "--no-review",
    ] {
        assert!(common.contains(flag), "{flag}");
    }
    assert!(expert.contains("--tier") && expert.contains("--mode"));
    assert!(expert.contains("(see --type compare)"));
}

/// Record the typed `/research <args>` line as the app does, store it in an
/// item's frontmatter, and replay what comes back.
fn replay_of_typed(args: &str) -> ResearchRunRequest {
    let mut item = ResearchItem::new(ResearchName::try_new("suvs").unwrap(), "t", "t");
    item.invocation = Some(recorded_slash_invocation(args));
    let stored = ResearchItem::from_frontmatter(&item.render_frontmatter())
        .unwrap()
        .invocation
        .unwrap();
    ResearchRunRequest::from_invocation(&stored).unwrap_or_else(|e| panic!("{stored}: {e}"))
}

#[test]
fn test_typed_quotes_and_backslashes_replay_to_the_same_options() {
    for args in [
        r#"create s topic --type compare --property "a\" --alternative "b --tier full""#,
        r#"create s topic --type compare --property "a\" --no-review --alternative "b""#,
        r"create s topic --type compare --alternative \\srv\share",
    ] {
        let typed = ResearchCliCommand::parse(args);
        let expected = typed.recipe_options().unwrap();
        assert!(matches!(typed, ResearchCliCommand::Create { .. }), "{args}");

        let replayed = replay_of_typed(args);

        assert_eq!(replayed.recipe, expected, "{args}");
        assert_eq!(replayed.tier, None, "{args}");
        assert_eq!(replayed.topic, "topic", "{args}");
    }
}

#[test]
fn test_an_ordinary_typed_line_is_recorded_as_typed() {
    for args in [
        "create s  small SUVs --type compare --depth deep",
        "create s topic --tag a,b --age 6m",
    ] {
        assert_eq!(recorded_slash_invocation(args), format!("/research {args}"));
    }
    let quoted = r#"create s "small SUVs" --type compare --alternative "Ford Puma""#;
    assert_eq!(
        recorded_slash_invocation(quoted),
        format!("/research {quoted}")
    );
}

/// A recorded line gives the command that the typed line gave.
#[test]
fn test_an_escaped_line_parses_as_it_was_typed() {
    for args in [
        "create x plain words --type compare",
        r#"create x "two words" --type compare --property "boot space""#,
        r#"create x "C:\tools\" and \\srv"#,
    ] {
        let line = recorded_slash_invocation(args);
        let again = line.strip_prefix("/research ").expect("a command");
        let typed = ResearchCliCommand::parse(args);
        assert!(matches!(typed, ResearchCliCommand::Create { .. }), "{args}");
        assert_eq!(ResearchCliCommand::parse_escaped(again), typed, "{line}");
    }
    // And it is as strict.
    for args in ["create x y --bogus 1", r#"create x "y"#, r#"create x "y\""#] {
        let parsed = ResearchCliCommand::parse_escaped(args);
        assert!(matches!(parsed, ResearchCliCommand::Invalid(_)), "{args}");
    }
}

/// A quoted token that starts with `--` is the value that was recorded, and a
/// line that a person types reads as before.
#[test]
fn test_an_escaped_line_keeps_values_that_look_like_flags() {
    let escaped = |args| match ResearchCliCommand::parse_escaped(args) {
        ResearchCliCommand::Create {
            topic,
            alternatives,
            properties,
            brief,
            use_local,
            ..
        } => (topic, alternatives, properties, brief, use_local),
        other => panic!("{args}: {other:?}"),
    };
    let (topic, alternatives, properties, brief, use_local) = escaped(
        r#"create x "--use-local or not" --type compare --alternative "--fast" --alternative Puma --property "--price""#,
    );
    assert_eq!(topic, "--use-local or not");
    assert_eq!(alternatives, ["--fast", "Puma"]);
    assert_eq!(properties, ["--price"]);
    assert_eq!((brief, use_local), (None, false));
    let (topic, .., brief, use_local) = escaped(r#"create x "--use-local" --brief "--short""#);
    assert_eq!((topic.as_str(), use_local), ("--use-local", false));
    assert_eq!(brief.as_deref(), Some("--short"));
    // A flag that is not quoted is still a flag.
    assert!(escaped("create x topic --use-local").4);
    for args in [
        "create x topic --property --use-local",
        "create x topic --bogus",
    ] {
        let parsed = ResearchCliCommand::parse_escaped(args);
        assert!(matches!(parsed, ResearchCliCommand::Invalid(_)), "{args}");
    }

    let updated = ResearchCliCommand::parse_escaped(
        r#"update x --type track --property "--price" --no-review"#,
    );
    let ResearchCliCommand::Update {
        name,
        track: Some(track),
    } = updated
    else {
        panic!("{updated:?}");
    };
    assert_eq!((name.as_str(), track.no_review), ("x", true));
    assert_eq!(track.properties, ["--price"]);

    // What a person types: quoting groups words, and a flag is still a flag.
    for args in [
        r#"create x topic --property "--price""#,
        r#"create x "--bogus words""#,
        r#"update x --type track --property "--price""#,
    ] {
        let typed = ResearchCliCommand::parse(args);
        assert!(matches!(typed, ResearchCliCommand::Invalid(_)), "{args}");
    }
    assert!(matches!(
        ResearchCliCommand::parse(r#"create x topic "--use-local""#),
        ResearchCliCommand::Create { use_local: true, topic, .. } if topic == "topic"
    ));
}

/// What a person typed with quotes round a flag is recorded as the flag it was.
#[test]
fn test_a_quoted_flag_that_was_typed_is_recorded_as_a_flag() {
    let typed = r#"create x topic "--use-local""#;
    let line = recorded_slash_invocation(typed);
    let again = line.strip_prefix("/research ").expect("a command");
    assert_eq!(
        ResearchCliCommand::parse_escaped(again),
        ResearchCliCommand::parse(typed),
        "{line}"
    );
}
