//! Tests for the Research menu's backend: the `/research create` option list a
//! dialog draws ([`CREATE_OPTIONS`]), the values the dialog hands over
//! ([`ResearchCreate`]), and the command and invocation line they name.
//!
//! The dialog's own drawing is `codemason-gui`'s to test; what is pinned here is
//! that every option the command documents is in the list, that a value the
//! command would refuse is refused with the command's own words, and that what
//! the dialog leaves blank stays blank - so a run's configured defaults still
//! apply to every option a person did not fill in.

use codemason_app_core::app::research_menu::{
    CREATE_OPTIONS, Choice, CreateContext, GROUPS, Integer, Kind, ResearchCreate, ResearchKind,
    cutoff_line, option, suggest_kind, valid_research_name,
};
use codemason_research::cli::ResearchCliCommand;
use codemason_research::{Depth, ResearchRunRequest, build_session_config};

/// A `ResearchCreate` with the two positionals filled and no option set.
fn bare() -> ResearchCreate {
    let mut create = ResearchCreate::default();
    create.name = "rust-async".to_string();
    create.topic = "Rust async patterns".to_string();
    create
}

/// Set `flag` to `value` on `create`.
fn set(create: &mut ResearchCreate, flag: &'static str, value: &str) {
    *create.text_mut(flag) = value.to_string();
}

/// The `Create` arm `create` converts to, panicking for any other command.
fn create_command(create: &ResearchCreate) -> ResearchCliCommand {
    match create.to_command() {
        Ok(command @ ResearchCliCommand::Create { .. }) => command,
        Ok(other) => panic!("expected a create command, got {other:?}"),
        Err(reason) => panic!("the values name no command: {reason}"),
    }
}

#[test]
fn test_create_options_cover_every_flag_the_help_block_documents() {
    // The help block's "Common create flags", which is what the dialog must
    // offer. A flag added to the command without a row here is invisible in
    // the dialog, and a row here the command does not take would be dropped on
    // the way to the backend, so the two lists have to agree.
    let documented = [
        "--depth",
        "--tier",
        "--chapter-count",
        "--mode",
        "--format",
        "--iterations",
        "--brief",
        "--collection",
        "--tag",
        "--from-url",
        "--from-file",
        "--sources-dir",
        "--template",
        "--age",
        "--site",
        "--exclude-site",
        "--prefer-sites",
        "--use-local",
        "--use-specs",
        "--use-low-relevance",
        "--papers",
        "--oa-enable",
        "--summarization-model",
        "--research-model",
        "--compression-model",
        "--final-report-model",
        "--max-concurrent-research-units",
        "--fetch-concurrency",
        "--local-concurrently",
        "--fetch-timeout-secs",
        "--web-phase-timeout-secs",
        "--local-phase-timeout-secs",
        "--search-max-retries",
        "--search-retry-base-delay-ms",
        "--max-web-results",
        "--max-search-calls",
        "--max-queries",
        "--max-local-sources",
        "--max-synthesis-sources",
        "--max-concepts",
        "--max-findings",
        "--clarify",
        "--review-plan",
        "--evaluate",
        "--url-cloak",
    ];
    let flags: Vec<&str> = CREATE_OPTIONS.iter().map(|spec| spec.flag).collect();
    assert_eq!(
        flags, documented,
        "the dialog offers what the command takes"
    );
    // Every row belongs to a group the dialog draws, or it would be unreachable.
    for spec in CREATE_OPTIONS {
        assert!(
            GROUPS.contains(&spec.group),
            "{} is in no drawn group",
            spec.flag
        );
        assert_eq!(
            option(spec.flag).map(|found| found.flag),
            Some(spec.flag),
            "{} is found by its flag",
            spec.flag
        );
        // The groups are drawn in one pass each, so a group's options have to
        // be contiguous in the list.
        assert!(!spec.label.is_empty() && !spec.hint.is_empty());
    }
    for window in CREATE_OPTIONS.windows(2) {
        let (first, second) = (&window[0], &window[1]);
        if first.group != second.group {
            let first_at = GROUPS.iter().position(|g| *g == first.group);
            let second_at = GROUPS.iter().position(|g| *g == second.group);
            assert!(
                first_at < second_at,
                "{} comes before {} in the list but after it in the groups",
                first.flag,
                second.flag
            );
        }
    }
}

#[test]
fn test_a_blank_option_is_the_option_left_out() {
    let create = bare();
    assert_eq!(create.problem(), None);
    assert_eq!(
        create.invocation(),
        "/research create rust-async \"Rust async patterns\""
    );
    let ResearchCliCommand::Create {
        name,
        topic,
        from_urls,
        from_files,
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
        local_concurrency,
        use_local,
        use_specs,
        use_low_relevance,
        papers,
        use_pdf,
        oa_recovery,
        fetch_timeout_secs,
        web_phase_timeout_secs,
        local_phase_timeout_secs,
        search_max_retries,
        search_retry_base_delay_ms,
        max_web_results,
        max_search_calls,
        max_queries,
        max_local_sources,
        max_synthesis_sources,
        max_concepts,
        max_findings,
        brief,
        evaluate,
        review_plan,
        collection,
        tags,
        url_cloak,
        chapter_count: _,
        max_age,
        domain_filter,
        research_type,
        alternatives,
        properties,
        no_review,
    } = create_command(&create)
    else {
        unreachable!("filtered above");
    };
    assert!(research_type.is_none() && alternatives.is_empty());
    assert!(properties.is_empty() && !no_review);
    assert_eq!(name, "rust-async");
    assert_eq!(topic, "Rust async patterns");
    // Nothing filled in: the configured default applies to every one of these,
    // exactly as it does when the flag is omitted from a typed command.
    assert!(from_urls.is_empty() && from_files.is_empty());
    assert!(
        iterations.is_none()
            && depth.is_none()
            && tier.is_none()
            && mode.is_none()
            && summarization_model.is_none()
            && research_model.is_none()
            && compression_model.is_none()
            && final_report_model.is_none()
            && max_concurrent_research_units.is_none()
            && format.is_none()
            && sources_dir.is_none()
            && template.is_none()
            && fetch_concurrency.is_none()
            && local_concurrency.is_none()
            && fetch_timeout_secs.is_none()
            && web_phase_timeout_secs.is_none()
            && local_phase_timeout_secs.is_none()
            && search_max_retries.is_none()
            && search_retry_base_delay_ms.is_none()
            && max_web_results.is_none()
            && max_search_calls.is_none()
            && max_queries.is_none()
            && max_local_sources.is_none()
            && max_synthesis_sources.is_none()
            && max_concepts.is_none()
            && max_findings.is_none()
            && brief.is_none()
            && max_age.is_none()
            && oa_recovery.is_none()
            && clarify.is_none(),
        "a blank field set no option"
    );
    assert!(!use_local && !use_specs && !use_low_relevance && !papers && !use_pdf);
    assert!(!evaluate && !review_plan && !url_cloak);
    assert!(collection.is_none() && tags.is_empty());
    assert!(domain_filter.is_empty() && !domain_filter.prefer);
}

#[test]
fn test_every_option_reaches_the_command_it_names() {
    let mut create = bare();
    set(&mut create, "--depth", "deep");
    set(&mut create, "--tier", "light");
    set(&mut create, "--mode", "supervisor");
    set(&mut create, "--format", "imrad");
    set(&mut create, "--iterations", "7");
    set(&mut create, "--brief", "compare two runtimes");
    set(
        &mut create,
        "--from-url",
        "https://example.com/a, https://example.com/b",
    );
    set(&mut create, "--from-file", "docs/a.md\ndocs/b.md");
    set(&mut create, "--sources-dir", "src");
    set(&mut create, "--template", "brief");
    set(&mut create, "--age", "6m");
    set(&mut create, "--summarization-model", "openai:gpt-4.1-mini");
    set(&mut create, "--research-model", "openai:gpt-4.1");
    set(&mut create, "--compression-model", "openai:gpt-4.1-mini");
    set(
        &mut create,
        "--final-report-model",
        "anthropic:claude-sonnet-4",
    );
    set(&mut create, "--max-concurrent-research-units", "3");
    set(&mut create, "--fetch-concurrency", "4");
    set(&mut create, "--local-concurrently", "5");
    set(&mut create, "--fetch-timeout-secs", "60");
    set(&mut create, "--web-phase-timeout-secs", "90");
    set(&mut create, "--local-phase-timeout-secs", "30");
    set(&mut create, "--search-max-retries", "1");
    set(&mut create, "--search-retry-base-delay-ms", "250");
    set(&mut create, "--max-web-results", "12");
    set(&mut create, "--max-search-calls", "8");
    set(&mut create, "--max-queries", "6");
    set(&mut create, "--max-local-sources", "9");
    set(&mut create, "--max-synthesis-sources", "10");
    set(&mut create, "--max-concepts", "4");
    set(&mut create, "--max-findings", "11");
    create.set_on("--use-local", true);
    create.set_on("--use-specs", true);
    create.set_on("--use-low-relevance", true);
    create.set_on("--papers", true);
    create.set_tri("--oa-enable", Some(false));
    create.set_on("--clarify", true);
    create.set_on("--evaluate", true);
    create.set_on("--url-cloak", true);
    assert_eq!(create.problem(), None);
    let ResearchCliCommand::Create {
        from_urls,
        from_files,
        iterations,
        depth,
        tier,
        mode,
        max_concurrent_research_units,
        clarify,
        format,
        fetch_concurrency,
        local_concurrency,
        use_local,
        use_specs,
        use_low_relevance,
        papers,
        use_pdf,
        oa_recovery,
        fetch_timeout_secs,
        web_phase_timeout_secs,
        local_phase_timeout_secs,
        search_max_retries,
        search_retry_base_delay_ms,
        max_web_results,
        max_search_calls,
        max_queries,
        max_local_sources,
        max_synthesis_sources,
        max_concepts,
        max_findings,
        brief,
        evaluate,
        url_cloak,
        max_age,
        ..
    } = create_command(&create)
    else {
        unreachable!("checked above")
    };
    // A repeatable option takes one value per line, or several on one line
    // separated by commas, and each becomes its own flag occurrence.
    assert_eq!(
        from_urls,
        ["https://example.com/a", "https://example.com/b"]
    );
    assert_eq!(from_files, ["docs/a.md", "docs/b.md"]);
    // Numbers keep their flag's own width, so the value the dialog accepted is
    // one the command can hold.
    assert_eq!(iterations, Some(7_u32));
    assert_eq!(max_concurrent_research_units, Some(3_usize));
    assert_eq!(fetch_concurrency, Some(4_usize));
    assert_eq!(local_concurrency, Some(5_usize));
    assert_eq!(fetch_timeout_secs, Some(60_u64));
    assert_eq!(web_phase_timeout_secs, Some(90_u64));
    assert_eq!(local_phase_timeout_secs, Some(30_u64));
    assert_eq!(search_max_retries, Some(1_u32));
    assert_eq!(search_retry_base_delay_ms, Some(250_u64));
    assert_eq!(max_web_results, Some(12_usize));
    assert_eq!(max_search_calls, Some(8_usize));
    assert_eq!(max_queries, Some(6_usize));
    assert_eq!(max_local_sources, Some(9_usize));
    assert_eq!(max_synthesis_sources, Some(10_usize));
    assert_eq!(max_concepts, Some(4_usize));
    assert_eq!(max_findings, Some(11_usize));
    assert_eq!(depth.as_deref(), Some("deep"));
    assert_eq!(tier.as_deref(), Some("light"));
    assert_eq!(mode.as_deref(), Some("supervisor"));
    assert_eq!(format.as_deref(), Some("imrad"));
    assert_eq!(brief.as_deref(), Some("compare two runtimes"));
    assert_eq!(
        max_age,
        Some(codemason_research::AgeSpan::parse("6m").unwrap())
    );
    // A switch is on, and the open-access choice is the answer that was picked
    // rather than the configuration's.
    assert!(use_local && use_specs && use_low_relevance && papers && !use_pdf);
    assert!(evaluate && url_cloak);
    assert_eq!(clarify, Some(true));
    assert_eq!(oa_recovery, Some(false));
}

#[test]
fn test_the_invocation_line_replays_the_values_it_names() {
    let mut create = bare();
    set(&mut create, "--depth", "deep");
    set(&mut create, "--iterations", "7");
    create.set_on("--use-local", true);
    create.set_tri("--oa-enable", Some(false));
    set(
        &mut create,
        "--from-url",
        "https://example.com/a,https://example.com/b",
    );
    let line = create.invocation();
    assert_eq!(
        line,
        "/research create rust-async \"Rust async patterns\" --depth deep --iterations 7 \
         --from-url https://example.com/a --from-url https://example.com/b --use-local --no-oa"
    );
    // The line is what `/research update` replays, so reading it back has to
    // name the same run: the replay parser is the judge of that, and it is the
    // one `/research update` itself uses.
    let replayed = ResearchRunRequest::from_invocation(&line).expect("the line must replay");
    assert_eq!(replayed.name, "rust-async");
    assert_eq!(replayed.topic, "Rust async patterns");
    assert_eq!(replayed.depth.as_deref(), Some("deep"));
    assert_eq!(replayed.iterations, Some(7));
    assert_eq!(
        replayed.from_urls,
        vec!["https://example.com/a", "https://example.com/b"]
    );
    assert!(replayed.use_local);
    assert_eq!(replayed.open_access_recovery, Some(false));
}

#[test]
fn test_the_invocation_line_replays_a_topic_that_holds_quotes() {
    // A quote is a character the tokenizer gives meaning to, so recording it
    // bare would replay `Why Rust now`: the value is quoted and its own quotes
    // escaped, which is the form recorded parsing reads back unchanged.
    let mut create = bare();
    create.topic = "Why \"Rust\" now".to_string();
    let line = create.invocation();
    assert_eq!(line, "/research create rust-async \"Why \\\"Rust\\\" now\"");
    let replayed = ResearchRunRequest::from_invocation(&line).expect("the line must replay");
    assert_eq!(replayed.topic, "Why \"Rust\" now");
}

#[test]
fn test_the_invocation_line_replays_a_flag_like_topic() {
    // A topic that names a switch would otherwise be read as that switch, and
    // the run would replay with no topic at all. Recorded parsing reads a
    // quoted token as a literal, so quoting the topic is what keeps it a topic.
    for topic in ["--use-local", "--no-oa", "-x"] {
        let mut create = bare();
        create.topic = topic.to_string();
        let line = create.invocation();
        assert_eq!(line, format!("/research create rust-async \"{topic}\""));
        let replayed = ResearchRunRequest::from_invocation(&line).expect("the line must replay");
        assert_eq!(replayed.topic, topic, "{line} must keep its topic");
        assert!(!replayed.use_local, "{line} must not set a switch");
        assert_eq!(replayed.open_access_recovery, None);
    }
}

#[test]
fn test_the_invocation_line_replays_a_backslash_and_a_flag_like_value() {
    // Both characters the tokenizer reserves survive, in a value as well as in
    // the topic: a recorded line is read by the parser that understands the
    // escapes, and nothing else is.
    let mut create = bare();
    create.name = "windows-paths".to_string();
    create.topic = r"C:\notes\a b".to_string();
    set(&mut create, "--brief", "--use-local and a \"quote\"");
    set(&mut create, "--from-file", r"C:\notes\a.md");
    let line = create.invocation();
    let replayed = ResearchRunRequest::from_invocation(&line).expect("the line must replay");
    assert_eq!(replayed.name, "windows-paths");
    assert_eq!(replayed.topic, r"C:\notes\a b");
    assert_eq!(
        replayed.brief.as_deref(),
        Some("--use-local and a \"quote\""),
        "{line}"
    );
    assert_eq!(replayed.from_files, vec![r"C:\notes\a.md"], "{line}");
}

#[test]
fn test_a_comma_inside_a_repeatable_value_is_written_backslash_comma() {
    // A source URL and a file name may both hold a comma, which is otherwise
    // the separator between two values of the same repeatable option.
    let mut create = bare();
    set(
        &mut create,
        "--from-url",
        r"https://example.com/search?q=rust\,async, https://example.com/plain",
    );
    set(
        &mut create,
        "--from-file",
        r"notes\,2026.md, docs\a.md, C:\notes\b c.md",
    );
    let ResearchCliCommand::Create {
        from_urls,
        from_files,
        ..
    } = create_command(&create)
    else {
        panic!("expected a create command");
    };
    assert_eq!(
        from_urls,
        vec![
            "https://example.com/search?q=rust,async",
            "https://example.com/plain"
        ]
    );
    // `\,` is a comma that belongs to the value; a backslash before anything
    // else is itself, so a Windows path is not mangled.
    assert_eq!(
        from_files,
        vec!["notes,2026.md", r"docs\a.md", r"C:\notes\b c.md"]
    );
}

#[test]
fn test_a_doubled_backslash_names_one_backslash() {
    let mut create = bare();
    set(&mut create, "--from-file", r"one\\two, three");
    set(&mut create, "--from-url", "one\\two");
    // `\\` is an escape only in `Kind::Lines` fields, where the escape scheme
    // applies; every other text field is taken verbatim.
    let ResearchCliCommand::Create {
        from_files,
        from_urls,
        ..
    } = create_command(&create)
    else {
        panic!("expected a create command");
    };
    assert_eq!(from_files, vec![r"one\two", "three"]);
    assert_eq!(from_urls, vec![r"one\two"]);
}

#[test]
fn test_a_value_the_command_would_refuse_is_refused_in_its_own_words() {
    // Each case is a value the typed command rejects; the dialog shows the same
    // message, so a refusal reads the same whichever way it was entered.
    let cases = [
        (
            "--iterations",
            "3x",
            "invalid value for `--iterations 3x`: expected an integer",
        ),
        (
            "--max-findings",
            "-1",
            "invalid value for `--max-findings -1`: expected an integer",
        ),
        (
            "--depth",
            "sideways",
            "invalid value for `--depth sideways`: expected one of shallow, standard, deep",
        ),
        (
            "--format",
            "tweet",
            "invalid value for `--format tweet`: expected one of report, executive-summary, \
             comparison-table, source-bibliography, imrad, newsletter",
        ),
        (
            "--age",
            "3w",
            "invalid value for `--age 3w`: expected a span such as 30d, 6m or 2y",
        ),
    ];
    for (flag, value, message) in cases {
        let mut create = bare();
        set(&mut create, flag, value);
        assert_eq!(create.problem().as_deref(), Some(message), "{flag} {value}");
        assert_eq!(create.to_command(), Err(message.to_string()), "{flag}");
    }
}

#[test]
fn test_a_choice_opens_on_the_value_the_run_uses_without_the_flag() {
    // A dropdown nobody touched sends nothing to the backend, so the value it
    // opens on has to be the one the run resolves the omitted flag to. The proof
    // is the backend itself: the same request run with the flag set to
    // `default_value` has to end up with the same setting as one that omits it.
    let topic = "Rust async patterns";
    let omitted = build_session_config(&ResearchRunRequest::new("rust-async", topic), None);
    for choice in [Choice::Depth, Choice::Tier, Choice::Mode, Choice::Format] {
        let mut request = ResearchRunRequest::new("rust-async", topic);
        let value = choice.default_value();
        match choice {
            Choice::Depth => request.depth = Some(value.to_string()),
            Choice::Tier => request.tier = Some(value.to_string()),
            Choice::Mode => request.mode = Some(value.to_string()),
            Choice::Format => request.output_format = Some(value.to_string()),
        }
        let named = build_session_config(&request, None);
        match choice {
            // An omitted `--depth` reads as `standard` at its use sites, not as
            // `Depth::default()`'s `shallow`.
            Choice::Depth => assert_eq!(
                named.analysis.depth.unwrap_or(Depth::Standard),
                omitted.analysis.depth.unwrap_or(Depth::Standard),
                "--depth {value} is what an omitted --depth runs"
            ),
            Choice::Tier => assert_eq!(
                named.engine.tier, omitted.engine.tier,
                "--tier {value} is what an omitted --tier runs"
            ),
            Choice::Mode => assert_eq!(
                named.engine.mode, omitted.engine.mode,
                "--mode {value} is what an omitted --mode runs"
            ),
            Choice::Format => assert_eq!(
                named.output.output_format, omitted.output.output_format,
                "--format {value} is what an omitted --format runs"
            ),
        }
        assert!(
            choice.accepts(value),
            "{value} is a value the command accepts"
        );
    }
}

#[test]
fn test_a_format_choice_opens_on_the_value_the_selected_mode_runs() {
    // `--mode competitive` makes the backend produce a comparison table unless a
    // format is named, so the format field's default is the mode's, not a fixed
    // `report`. Reading a fixed one would show a format the run will not produce,
    // and would take an explicit `--format report` back as if it were the flag
    // left out - leaving no way to ask for a report of a competitive run.
    let topic = "Rust async patterns";
    let mut competitive = bare();
    set(&mut competitive, "--mode", "competitive");
    let opened_on = Choice::Format.default_value_in(&competitive);
    assert_eq!(
        opened_on, "comparison-table",
        "the format field opens on the format a competitive run produces"
    );
    let mut request = ResearchRunRequest::new("rust-async", topic);
    request.mode = Some("competitive".to_string());
    let omitted = build_session_config(&request, None);
    assert_eq!(
        omitted.output.output_format.as_str(),
        opened_on,
        "the format the field opens on is the one an omitted --format runs"
    );
    // A named format still wins over what the mode implies, which is why the
    // dialog has to write `report` here instead of leaving it to the mode.
    request.output_format = Some("report".to_string());
    let named = build_session_config(&request, None);
    assert_eq!(
        named.output.output_format.as_str(),
        "report",
        "an explicit --format report survives competitive mode"
    );
    // Only `--format` moves with the mode.
    assert_eq!(
        Choice::Depth.default_value_in(&competitive),
        "standard",
        "the mode moves the format default alone"
    );
}

#[test]
fn test_an_option_the_command_accepts_under_an_alias_is_accepted() {
    // The command's own parsers decide, so a dialog refuses only what the
    // typed command refuses: `tier` and `diss` are aliases it accepts.
    for (flag, value) in [("--mode", "tier"), ("--tier", "diss"), ("--depth", "Deep")] {
        let mut create = bare();
        set(&mut create, flag, value);
        assert_eq!(create.problem(), None, "{flag} {value} is an alias");
        assert!(create.to_command().is_ok(), "{flag} {value}");
    }
}

#[test]
fn test_a_line_option_keeps_a_commas_and_newlines_apart() {
    let mut create = bare();
    set(&mut create, "--from-file", " a.md , \n b.md \n\n");
    let ResearchCliCommand::Create { from_files, .. } = create_command(&create) else {
        unreachable!("checked above")
    };
    assert_eq!(from_files, ["a.md", "b.md"]);
}

#[test]
fn test_an_integer_option_takes_only_what_its_field_can_hold() {
    // The dialog marks a field the command would refuse, so the check has to be
    // the width the field is parsed as - not "all digits".
    assert!(Integer::U32.accepts("7"));
    assert!(!Integer::U32.accepts("4294967296"), "past u32");
    assert!(Integer::U64.accepts("4294967296"), "inside u64");
    assert!(!Integer::U64.accepts("-1"));
    assert!(!Integer::Usize.accepts("3.5"));
    assert!(matches!(
        option("--iterations").map(|spec| spec.kind),
        Some(Kind::Integer(Integer::U32))
    ));
}

#[test]
fn test_a_research_name_is_the_commands_own_rule() {
    // The dialog's Start is gated on this, so it has to be the rule the command
    // applies when it refuses an invocation.
    assert!(valid_research_name("rust-async"));
    assert!(valid_research_name("  rust-async  "), "trimmed, as typed");
    assert!(!valid_research_name("Rust-Async"), "lowercase only");
    assert!(!valid_research_name("1rust"), "starts with a letter");
    assert!(!valid_research_name("ru"), "at least three characters");
    assert!(!valid_research_name("rust async"), "no spaces");
    assert!(!valid_research_name(""), "not empty");
}

/// R-36: a name is suggested from the topic, and every suggestion from a
/// topic with a letter or digit is a valid research name.
#[test]
fn test_research_menu_suggests_a_valid_name_from_the_topic() {
    use codemason_app_core::app::research_menu::{suggest_research_name, valid_research_name};
    assert_eq!(
        suggest_research_name("Rust async: runtimes & executors"),
        "rust-async-runtimes-executors"
    );
    assert_eq!(suggest_research_name("2025 trends"), "r-2025-trends");
    assert_eq!(suggest_research_name("AI"), "ai-run");
    assert_eq!(suggest_research_name("  -- "), "");
    for topic in ["x", "9", "a b", &"word ".repeat(40), "C++ and Rust"] {
        let name = suggest_research_name(topic);
        assert!(valid_research_name(&name), "{topic:?} -> {name:?}");
    }
}

/// R-37: a group reports an option the command would refuse, and how many of
/// its options hold a value, leaving out the flags it is told to skip.
#[test]
fn test_research_menu_group_status_counts_errors_and_changes() {
    use codemason_app_core::app::research_menu::{GROUP_RUN, PRIMARY_OPTIONS, ResearchCreate};
    let mut create = ResearchCreate::default();
    assert_eq!(create.group_status(GROUP_RUN, PRIMARY_OPTIONS), (false, 0));
    *create.text_mut("--depth") = "deep".to_string();
    assert_eq!(
        create.group_status(GROUP_RUN, PRIMARY_OPTIONS),
        (false, 0),
        "a skipped flag is not counted"
    );
    *create.text_mut("--iterations") = "3x".to_string();
    assert_eq!(create.group_status(GROUP_RUN, PRIMARY_OPTIONS), (true, 1));
    let (spec, _) = create.problem_at().expect("a problem");
    assert_eq!(spec.flag, "--iterations");
}

/// R-40: the viewer's metadata comes from the report's frontmatter (status,
/// the recorded source count, update time, command) and the deck beside it.
#[test]
fn test_research_menu_view_meta_reads_the_frontmatter_and_deck() {
    use codemason_app_core::app::research_menu::research_view_meta;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/research-view-meta")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).expect("dir");
    let report = dir.join("RESEARCH-2025-02-14.md");
    std::fs::write(
        &report,
        "---\nname: meta-item\ntitle: \"Meta\"\ntopic: \"A topic\"\nstatus: complete\n\
         created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T10:30:00Z\nsources: 12\n\
         invocation: \"/research meta-item A topic\"\n---\n\n# Meta\n",
    )
    .expect("report");
    let meta = research_view_meta(&report).expect("meta");
    assert_eq!(meta.status, "complete");
    assert_eq!(meta.sources, 12);
    assert_eq!(meta.updated, "2025-02-14 10:30 UTC");
    assert_eq!(meta.topic, "A topic");
    assert_eq!(
        meta.invocation.as_deref(),
        Some("/research meta-item A topic")
    );
    assert_eq!(meta.deck, None);
    std::fs::write(dir.join("DECK-2025-02-14.md"), "# deck\n").expect("deck");
    assert_eq!(
        research_view_meta(&report).and_then(|meta| meta.deck),
        Some(dir.join("DECK-2025-02-14.md"))
    );
    assert!(research_view_meta(&dir.join("missing.md")).is_none());
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// R-46: every option the Create dialog offers is offered by `/research`
/// completion too, from the one table.
#[test]
fn test_research_menu_every_create_option_is_completed() {
    let completion = codemason_research::cli::COMPLETION_FLAGS;
    for spec in CREATE_OPTIONS {
        assert!(
            completion.contains(&spec.flag),
            "{} is not offered by completion",
            spec.flag
        );
    }
}

/// R-47: a knob set in `research.limits` (and the summarisation model) is the
/// value a blank Create field takes, so the dialog shows it.
#[test]
fn test_research_menu_defaults_show_configured_tuning_knobs() {
    let mut research = codemason_config::ResearchConfig::default();
    research.limits.fetch_concurrency = Some(3);
    research.limits.max_web_results = Some(40);
    research.models.summarization_model = Some("a:sum".to_string());
    let defaults = codemason_app_core::app::research_menu::create_defaults(&research);
    assert_eq!(
        defaults.get("--fetch-concurrency").map(String::as_str),
        Some("3")
    );
    assert_eq!(
        defaults.get("--max-web-results").map(String::as_str),
        Some("40")
    );
    assert_eq!(
        defaults.get("--summarization-model").map(String::as_str),
        Some("a:sum")
    );
    assert!(
        !defaults.contains_key("--search-max-retries"),
        "unset knobs stay blank"
    );
}

/// PR 244 review: Clarify first has three answers, so an explicit Off sends
/// `--no-clarify` and overrides `research.clarify`; unset leaves it to the
/// configuration.
#[test]
fn test_research_menu_clarify_off_overrides_the_configuration() {
    use codemason_research::cli::ResearchCliCommand;
    let mut create = ResearchCreate::default();
    create.name = "rust-async".to_string();
    create.topic = "rust async".to_string();
    assert!(matches!(
        option("--clarify").map(|spec| spec.kind),
        Some(Kind::TriSwitch { .. })
    ));
    create.set_tri("--clarify", Some(false));
    assert!(
        create.invocation().contains("--no-clarify"),
        "{}",
        create.invocation()
    );
    match create.to_command() {
        Ok(ResearchCliCommand::Create { clarify, .. }) => assert_eq!(clarify, Some(false)),
        other => panic!("expected Create, got {other:?}"),
    }
    create.set_tri("--clarify", None);
    match create.to_command() {
        Ok(ResearchCliCommand::Create { clarify, .. }) => assert_eq!(clarify, None),
        other => panic!("expected Create, got {other:?}"),
    }
}

/// PR 244 review: a configured `research.clarify` is the answer the Create
/// dialog's unset Clarify gives, so the dialog shows it.
#[test]
fn test_research_menu_defaults_show_configured_clarify() {
    let mut research = codemason_config::ResearchConfig::default();
    let defaults = codemason_app_core::app::research_menu::create_defaults(&research);
    assert!(!defaults.contains_key("--clarify"), "unset stays blank");
    research.clarify = Some(true);
    let defaults = codemason_app_core::app::research_menu::create_defaults(&research);
    assert_eq!(defaults.get("--clarify").map(String::as_str), Some("on"));
}

#[test]
fn test_site_filter_options_reach_the_command_and_replay() {
    let mut create = bare();
    set(&mut create, "--site", "a.com, https://www.b.org/x");
    set(&mut create, "--exclude-site", "c.net");
    create.set_on("--prefer-sites", true);
    assert_eq!(create.problem(), None);
    let ResearchCliCommand::Create { domain_filter, .. } = create_command(&create) else {
        unreachable!("checked above")
    };
    assert_eq!(domain_filter.include, ["a.com", "b.org"]);
    assert_eq!(domain_filter.exclude, ["c.net"]);
    assert!(domain_filter.prefer);
    // The recorded line replays to the same filter, so `/research update`
    // keeps the sites.
    let replayed = ResearchRunRequest::from_invocation(&create.invocation())
        .expect("the dialog's command line replays");
    assert_eq!(replayed.domain_filter, domain_filter);
}

/// Gaps G1/G6: `set_lines` writes values so `lines` reads the same values
/// back, a comma or backslash inside one included; the chip fields rely on it.
#[test]
fn test_set_lines_round_trips_through_lines() {
    let mut create = bare();
    let values = vec![
        "rust".to_string(),
        "a,b".to_string(),
        r"C:\notes\a.md".to_string(),
        r"back\,slash".to_string(),
    ];
    create.set_lines("--tag", &values);
    assert_eq!(create.lines("--tag"), values);
    create.set_lines("--tag", &[]);
    assert_eq!(create.lines("--tag"), Vec::<String>::new());
}

/// A create of type `kind` with every field of the Create screen filled in.
fn typed(kind: ResearchKind) -> ResearchCreate {
    let mut create = ResearchCreate::default();
    create.kind = kind;
    create.name = "small-suvs-uk".to_string();
    create.topic = "compare the top 5 small SUVs".to_string();
    create.alternatives = vec!["Ford Puma".to_string()];
    create.properties = vec!["boot size".to_string()];
    create.set_on("--use-local", true);
    create
}

/// The type and what it takes are written; what the type does not show is kept
/// in the form and is not sent.
#[test]
fn test_a_type_sends_only_the_fields_it_shows() {
    let topic = "/research create small-suvs-uk \"compare the top 5 small SUVs\"";
    for (kind, tail) in [
        (ResearchKind::Report, " --use-local"),
        (
            ResearchKind::Compare,
            " --type compare --alternative \"Ford Puma\" --property \"boot size\"",
        ),
        (
            ResearchKind::Track,
            " --type track --property \"boot size\"",
        ),
    ] {
        let create = typed(kind);
        assert_eq!(create.invocation(), format!("{topic}{tail}"));
        let recipe = create_command(&create)
            .recipe_options()
            .expect("the type takes what is sent");
        assert_eq!(recipe.kind, kind);
        assert_eq!(create.alternatives, ["Ford Puma"], "kept in the form");
    }
}

/// Whatever is typed, the recorded command reads back as the same values.
#[test]
fn test_nasty_values_survive_the_command() {
    let long = "an \"odd\" \\ topic ".repeat(800);
    let nasty = [
        "--type track",
        "-5 % \"off\"",
        "back\\slash at the end\\",
        "\\\"",
        "\"",
        "two\nlines\r\n--depth deep",
        "tab\there",
        "caf\u{e9} \u{1f697}\u{200d}\u{1f4a8} \u{a0}wide",
        "a=b --no-review=1",
        "'single' `tick` $HOME | ; && #",
        "comma, separated\\, list",
        long.trim(),
    ];
    for kind in [
        ResearchKind::Report,
        ResearchKind::Compare,
        ResearchKind::Track,
    ] {
        for value in nasty {
            let mut create = typed(kind);
            create.topic = value.to_string();
            create.alternatives = nasty.iter().map(ToString::to_string).collect();
            create.properties = vec![value.to_string(), "price".to_string()];
            *create.text_mut("--depth") = "deep".to_string();
            *create.text_mut("--age") = "45d".to_string();
            let line = create.invocation();
            let read = ResearchRunRequest::from_invocation(&line).expect("the line replays");
            let sent = create_command(&create).recipe_options().expect("valid");
            assert_eq!(read.name, "small-suvs-uk");
            assert_eq!(read.topic, value.trim());
            assert_eq!(read.recipe, sent, "{value:?}");
            assert_eq!(read.depth.as_deref(), Some("deep"));
            assert_eq!(
                read.max_age.map(|age| age.to_string()).as_deref(),
                Some("45d")
            );
            assert_eq!(read.use_local, kind == ResearchKind::Report);
            if kind == ResearchKind::Compare {
                assert_eq!(read.recipe.alternatives, nasty);
            }
        }
    }
}

/// The type is hinted at from whole words of the topic.
#[test]
fn test_suggest_kind_words() {
    for topic in [
        "compare the top 5 small SUVs",
        "Top 5 laptops",
        "tokio vs. async-std",
        "Postgres versus MySQL",
        "a comparison of vector databases",
        "the best headphones under 200",
        "compare what's new in Rust and Go",
        "alternatives to Slack",
    ] {
        assert_eq!(suggest_kind(topic), Some(ResearchKind::Compare), "{topic}");
    }
    for topic in [
        "What's new in Rust",
        "what\u{2019}s new with the best phones",
        "what is new in CSS",
        "track GPU prices",
        "Keep track of model releases",
        "changes to the UK tax rules",
    ] {
        assert_eq!(suggest_kind(topic), Some(ResearchKind::Track), "{topic}");
    }
    for topic in [
        "",
        "   ",
        "asbestos in old houses",
        "how a film soundtrack is made",
        "the race track at Spa",
        "best practices for error handling",
        "VS Code extensions",
        "incomparable numbers",
        "stop 5 trains",
        "top management styles",
        "exchanges and their fees",
    ] {
        assert_eq!(suggest_kind(topic), None, "{topic}");
    }
}

/// The number of alternatives and details a run takes is checked in the form,
/// counted as the run counts them: a name twice is one.
#[test]
fn test_too_many_names_are_refused_before_the_start() {
    let names = |count: usize| (0..count).map(|n| format!("Model {n}")).collect::<Vec<_>>();
    let mut create = typed(ResearchKind::Compare);
    create.alternatives = names(12);
    create.alternatives.push("model 3".to_string());
    assert_eq!(create.alternatives_problem(), None);
    create.alternatives = names(14);
    assert_eq!(
        create.alternatives_problem().as_deref(),
        Some("A comparison holds up to 12 alternatives. Remove 2.")
    );
    create.properties = names(20);
    assert_eq!(
        create.properties_problem(),
        None,
        "a comparison keeps every property it is given"
    );
    create.kind = ResearchKind::Track;
    assert_eq!(create.alternatives_problem(), None, "they are not sent");
    assert_eq!(
        create.properties_problem().as_deref(),
        Some("A tracker records up to 5 details. Remove 15.")
    );
    create.kind = ResearchKind::Report;
    assert_eq!(create.properties_problem(), None);
}

/// The cut-off is the date the run itself uses, in its calendar, so it moves
/// at midnight UTC; a bad span gives the parser's own words.
#[test]
fn test_cutoff_line_is_the_runs_own_date() {
    use codemason_research::{AgeSpan, AgeWindow};
    let at = |text: &str| -> chrono::DateTime<chrono::Utc> { text.parse().expect("a time") };
    let evening = at("2026-12-22T23:59:59Z");
    assert_eq!(
        cutoff_line("6m", evening).as_deref(),
        Ok("Since 25 June 2026. Pages without a date are left out.")
    );
    let window = AgeWindow {
        span: AgeSpan::parse("6m").expect("a span"),
        now: evening,
    };
    assert_eq!(window.cutoff_date(), "2026-06-25");
    assert_eq!(
        cutoff_line(" 6M ", at("2026-12-23T00:00:00Z")).as_deref(),
        Ok("Since 26 June 2026. Pages without a date are left out.")
    );
    assert_eq!(
        cutoff_line("999999999y", evening).as_deref(),
        Ok("Pages of any age. Pages without a date are left out.")
    );
    for bad in ["", "45", "0d", "3w", "6\u{e9}", "d"] {
        let words = AgeSpan::parse(bad).expect_err("no span").to_string();
        assert_eq!(cutoff_line(bad, evening), Err(words), "{bad}");
    }
}

/// The cost line reads the configuration the run reads, and only the fields
/// that are sent.
#[test]
fn test_create_context_states_the_cost_of_the_run() {
    let mut context = CreateContext::default();
    let mut create = typed(ResearchKind::Compare);
    assert_eq!(
        context.cost_line(&create),
        "Up to 23 searches and 52 pages. Web search stops at 5 min."
    );
    create.alternatives = (0..7).map(|n| format!("Model {n}")).collect();
    assert_eq!(
        context.cost_line(&create),
        "Up to 31 searches and 68 pages. Web search stops at 5 min."
    );
    create.kind = ResearchKind::Report;
    context.research.limits.web_phase_timeout_secs = Some(600);
    *create.text_mut("--depth") = "shallow".to_string();
    assert_eq!(
        context.cost_line(&create),
        "Up to 5 searches and 15 pages. Web search stops at 10 min."
    );
}
