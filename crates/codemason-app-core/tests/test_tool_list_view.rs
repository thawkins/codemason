//! Tests for the grouped `/tools list` table view (spec `metatoolspec`
//! FR-034, FR-035, FR-041).

use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::ToolCatalogue;
use codemason_app_core::message_blocks::{ToolListRow, ToolModelStatus};
use codemason_app_core::styled::ThemeColor;
use codemason_app_core::tool_list_view::{StatusCounts, ToolStatus, ToolTableView};

/// One report row for every tool of the default registry, with the bundle from
/// the catalogue and a status spread across the five words.
fn registry_rows() -> Vec<ToolListRow> {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    registry
        .definitions()
        .iter()
        .map(|definition| {
            let status = match definition.name.as_str() {
                "read" | "Bash" => ToolModelStatus::Sent,
                "git_status" => ToolModelStatus::Pinned,
                "webfetch" => ToolModelStatus::Loaded,
                name if name.starts_with("gitlab_") => ToolModelStatus::NotSent,
                _ => ToolModelStatus::Deferred,
            };
            ToolListRow {
                name: definition.name.clone(),
                status,
                sent_to_model: status.sent_to_model(),
                bundle: catalogue.bundle_of(&definition.name).map(str::to_string),
                source: "internal".to_string(),
                description: definition.description.clone(),
            }
        })
        .collect()
}

/// A row with a chosen status and no bundle.
fn bare_row(name: &str, status: ToolModelStatus, source: &str) -> ToolListRow {
    ToolListRow {
        name: name.to_string(),
        status,
        sent_to_model: status.sent_to_model(),
        bundle: None,
        source: source.to_string(),
        description: format!("{name} does something."),
    }
}

#[test]
fn test_table_view_groups_rows_into_ordered_non_empty_sections() {
    let rows = registry_rows();
    let view = ToolTableView::build(&rows);

    assert_eq!(view.total, rows.len(), "every row is counted");
    assert_eq!(
        view.counts.total(),
        view.total,
        "the status counts sum to the total"
    );
    assert!(
        view.sections.iter().all(|section| !section.rows.is_empty()),
        "no section is empty"
    );

    // Every row is in exactly one section.
    let mut placed: Vec<String> = view
        .sections
        .iter()
        .flat_map(|section| section.rows.iter().map(|row| row.name.clone()))
        .collect();
    let mut expected: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
    placed.sort();
    expected.sort();
    assert_eq!(placed, expected, "every row appears in exactly one section");

    // `core` first, then families alphabetically, then `mcp:*`, then `plugin:*`.
    let rank = |name: &str| -> u8 {
        if name == "core" {
            0
        } else if name.starts_with("mcp:") {
            2
        } else if name.starts_with("plugin:") {
            3
        } else {
            1
        }
    };
    assert_eq!(
        view.sections.first().map(|section| section.name.as_str()),
        Some("core"),
        "the core bundle opens the table"
    );
    for pair in view.sections.windows(2) {
        assert!(
            rank(&pair[0].name) <= rank(&pair[1].name),
            "section order holds: {} before {}",
            pair[0].name,
            pair[1].name
        );
        if rank(&pair[0].name) == rank(&pair[1].name) {
            assert!(
                pair[0].name <= pair[1].name,
                "sections of one rank are alphabetical: {} before {}",
                pair[0].name,
                pair[1].name
            );
        }
    }

    // Rows inside a section are ordered by name.
    for section in &view.sections {
        let names: Vec<&str> = section.rows.iter().map(|row| row.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "section `{}` rows are sorted", section.name);
    }

    // The counts agree with the rows' own statuses (FR-041 by construction).
    let mut recounted = StatusCounts::default();
    for row in view.sections.iter().flat_map(|section| section.rows.iter()) {
        match row.status {
            ToolStatus::Sent => recounted.sent += 1,
            ToolStatus::Pinned => recounted.pinned += 1,
            ToolStatus::Loaded => recounted.loaded += 1,
            ToolStatus::Deferred => recounted.deferred += 1,
            ToolStatus::NotSent => recounted.not_sent += 1,
        }
    }
    assert_eq!(view.counts, recounted);
    assert_eq!(view.counts.sent, 2);
    assert_eq!(view.counts.pinned, 1);
    assert_eq!(view.counts.loaded, 1);
    assert_eq!(view.counts.not_sent, 21);

    // A section heading names the bundle and its row count (FR-034).
    let git = view
        .sections
        .iter()
        .find(|section| section.name == "git")
        .expect("the git bundle has a section");
    assert_eq!(git.rows.len(), 19);
    assert_eq!(git.heading(), "git - 19 tools");
    // The summary cell is the FR-038 summary, one line.
    assert!(
        git.rows.iter().all(|row| !row.summary.contains('\n')),
        "every summary cell is one line"
    );
    assert!(
        git.rows.iter().all(|row| !row.description.is_empty()),
        "the full description travels beside the summary"
    );
}

#[test]
fn test_summary_line_states_the_total_and_only_present_statuses() {
    let rows = vec![
        bare_row("a", ToolModelStatus::Sent, "internal"),
        bare_row("b", ToolModelStatus::Sent, "internal"),
        bare_row("c", ToolModelStatus::Deferred, "internal"),
    ];
    let view = ToolTableView::build(&rows);
    assert_eq!(
        view.summary_line(),
        "3 tools - 2 sent, 1 deferred",
        "zero-count statuses are omitted"
    );
    assert!(
        !view.summary_line().starts_with("Tools ("),
        "the summary line never begins with the FR-030 header prefix"
    );

    let all = vec![
        bare_row("a", ToolModelStatus::Sent, "internal"),
        bare_row("b", ToolModelStatus::Pinned, "internal"),
        bare_row("c", ToolModelStatus::Loaded, "internal"),
        bare_row("d", ToolModelStatus::Deferred, "internal"),
        bare_row("e", ToolModelStatus::NotSent, "internal"),
    ];
    assert_eq!(
        ToolTableView::build(&all).summary_line(),
        "5 tools - 1 sent, 1 pinned, 1 loaded, 1 deferred, 1 not sent"
    );

    let single = ToolTableView::build(&[bare_row("a", ToolModelStatus::Sent, "internal")]);
    assert_eq!(single.summary_line(), "1 tool - 1 sent");
}

#[test]
fn test_a_row_with_no_bundle_falls_back_to_its_source_or_other() {
    let rows = vec![
        bare_row("mcp_tool", ToolModelStatus::Deferred, "mcp:files"),
        bare_row("plugin_tool", ToolModelStatus::Deferred, "plugin:gitlab"),
        bare_row("internal_tool", ToolModelStatus::Sent, "internal"),
    ];
    let view = ToolTableView::build(&rows);
    let names: Vec<&str> = view
        .sections
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["other", "mcp:files", "plugin:gitlab"],
        "a bundled-less row falls into the section its source implies, else `other`"
    );
    assert_eq!(view.total, 3);
    assert!(
        view.sections.iter().all(|section| section.rows.len() == 1),
        "nothing is lost when a row carries no bundle"
    );
}

#[test]
fn test_status_labels_and_theme_colors_follow_fr017() {
    assert_eq!(ToolStatus::Sent.label(), "sent");
    assert_eq!(ToolStatus::Pinned.label(), "pinned");
    assert_eq!(ToolStatus::Loaded.label(), "loaded");
    assert_eq!(ToolStatus::Deferred.label(), "deferred");
    assert_eq!(ToolStatus::NotSent.label(), "not sent");

    assert_eq!(ToolStatus::Sent.theme_color(), None);
    assert_eq!(ToolStatus::Pinned.theme_color(), Some(ThemeColor::Muted));
    assert_eq!(ToolStatus::Loaded.theme_color(), Some(ThemeColor::Muted));
    assert_eq!(
        ToolStatus::Deferred.theme_color(),
        Some(ThemeColor::Warning)
    );
    assert_eq!(ToolStatus::NotSent.theme_color(), Some(ThemeColor::Error));
}

// ---------------------------------------------------------------------------
// FR-036: the filter forms
// ---------------------------------------------------------------------------

#[test]
fn test_filtered_matches_a_bundle_name_whole_and_case_insensitively() {
    let rows = registry_rows();
    let view = ToolTableView::build(&rows);

    let git = view
        .filtered("git")
        .expect("`git` matches the git bundle section");
    assert_eq!(
        git.total, view.total,
        "the total still names the unfiltered report size"
    );
    assert_eq!(git.filter.as_deref(), Some("git"));
    assert_eq!(git.sections.len(), 1, "a bundle filter keeps one section");
    assert_eq!(git.sections[0].name, "git");
    assert_eq!(git.sections[0].heading(), "git - 19 tools");
    assert_eq!(git.counts.total(), 19);
    assert!(
        git.sections[0]
            .rows
            .iter()
            .all(|row| row.name.contains("git") || row.name == "autofix_add"),
        "the whole git bundle is kept: {:?}",
        git.sections[0].rows
    );
    assert!(
        git.summary_line()
            .starts_with(&format!("Showing 19 of {} tools - ", view.total)),
        "the summary line states the match count: {}",
        git.summary_line()
    );

    // The bundle name is matched case-insensitively.
    let upper = view.filtered("GIT").expect("bundle match ignores case");
    assert_eq!(upper.sections, git.sections);
    assert_eq!(upper.counts, git.counts);

    // A bundle no row belongs to matches nothing.
    assert!(view.filtered("mcp:files").is_none());
}

#[test]
fn test_filtered_matches_a_status_word_and_drops_empty_sections() {
    let rows = registry_rows();
    let view = ToolTableView::build(&rows);

    let deferred = view
        .filtered("deferred")
        .expect("`deferred` matches the deferred rows");
    assert_eq!(deferred.total, view.total);
    assert_eq!(deferred.counts.total(), deferred.counts.deferred);
    assert_eq!(deferred.counts.sent, 0);
    for section in &deferred.sections {
        assert!(!section.rows.is_empty(), "empty sections are dropped");
        for row in &section.rows {
            assert_eq!(row.status, ToolStatus::Deferred);
        }
    }
    let names: Vec<&str> = deferred
        .sections
        .iter()
        .flat_map(|section| section.rows.iter().map(|row| row.name.as_str()))
        .collect();
    assert!(names.contains(&"git_log"), "git_log is deferred");
    assert!(names.contains(&"pdf_read"), "pdf_read is deferred");
    assert!(
        deferred.summary_line().starts_with(&format!(
            "Showing {} of {} tools - ",
            deferred.counts.total(),
            view.total
        )),
        "{}",
        deferred.summary_line()
    );
    assert!(!deferred.summary_line().contains("sent"));

    // A status word with a space in it is one phrase.
    let withheld = view
        .filtered("not sent")
        .expect("`not sent` matches the withheld rows");
    assert_eq!(withheld.counts.total(), withheld.counts.not_sent);
    assert!(
        withheld
            .sections
            .iter()
            .all(|section| section.name == "gitlab"),
        "the withheld rows keep their gitlab section"
    );
    assert_eq!(withheld.counts.total(), 21);

    // `sent` selects exactly the sent rows.
    let sent = view.filtered("sent").expect("`sent` matches the sent rows");
    assert_eq!(sent.counts.total(), sent.counts.sent);
    assert_eq!(sent.counts.total(), 2);
}

#[test]
fn test_filtered_matches_a_tool_name_substring_and_rejects_nothing_matching() {
    let rows = registry_rows();
    let view = ToolTableView::build(&rows);

    let log = view
        .filtered("log")
        .expect("`log` matches a tool-name substring");
    let names: Vec<&str> = log
        .sections
        .iter()
        .flat_map(|section| section.rows.iter().map(|row| row.name.as_str()))
        .collect();
    assert!(names.contains(&"git_log"), "{names:?}");
    assert!(names.contains(&"gitlab_get_job_log"), "{names:?}");
    assert!(
        names
            .iter()
            .all(|name| name.to_ascii_lowercase().contains("log")),
        "every matched row's name contains the substring: {names:?}"
    );
    let sections: Vec<&str> = log
        .sections
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(
        sections,
        vec!["git", "gitlab"],
        "matched rows keep their sections"
    );
    assert!(
        log.summary_line()
            .starts_with(&format!("Showing 2 of {} tools - ", view.total)),
        "{}",
        log.summary_line()
    );

    // The substring match ignores case.
    let upper = view.filtered("LOG").expect("substring match ignores case");
    assert_eq!(upper.sections, log.sections);

    for miss in ["extra", "", "   ", "no-such-bundle"] {
        assert!(
            view.filtered(miss).is_none(),
            "`{miss}` matches nothing and must return None"
        );
    }
}

// ---------------------------------------------------------------------------
// FR-038: the Summary cell rules
// ---------------------------------------------------------------------------

#[test]
fn test_summary_cell_is_one_line_first_sentence_capped_at_eighty() {
    use codemason_app_core::tool_list_view::summary_cell;

    // A one-line description is unchanged.
    assert_eq!(
        summary_cell("Read a file and return its contents."),
        "Read a file and return its contents."
    );

    // A multi-sentence description is cut to its first sentence.
    assert_eq!(
        summary_cell("First sentence. Second sentence that goes on and on."),
        "First sentence."
    );

    // A description carrying a newline, tab or `|` collapses to one line.
    assert_eq!(
        summary_cell("line one\nline two\twith|bar"),
        "line one line two with bar"
    );
    assert_eq!(
        summary_cell("line one\nline two\twith|bar").lines().count(),
        1
    );

    // A 400-character description is cut at 80 characters with `…`.
    let long = "a".repeat(400);
    let capped = summary_cell(&long);
    assert!(
        capped.ends_with('…'),
        "a long cell ends in an ellipsis: {capped:?}"
    );
    assert_eq!(
        capped.chars().count(),
        81,
        "80 characters plus the trailing ellipsis: {capped:?}"
    );
    assert_eq!(capped.trim_end_matches('…'), "a".repeat(80));

    // Empty and whitespace-only descriptions carry the placeholder.
    assert_eq!(summary_cell(""), "(no description)");
    assert_eq!(summary_cell("  \n\t "), "(no description)");

    // The table view's rows carry the summary cell built by the same rule.
    let rows = vec![bare_row("empty", ToolModelStatus::Sent, "internal")];
    let view = ToolTableView::build(&rows);
    assert_eq!(
        view.sections[0].rows[0].summary,
        summary_cell("empty does something.")
    );
}

// ---------------------------------------------------------------------------
// FR-039: fixed-width plain-text columns
// ---------------------------------------------------------------------------

#[test]
fn test_to_text_pads_columns_caps_cells_and_keeps_the_section_order() {
    use codemason_app_core::tool_list_view::{
        SOURCE_COLUMN_CAP, STATUS_COLUMN_CAP, SUMMARY_COLUMN_CAP, TOOL_COLUMN_CAP,
    };

    let rows = registry_rows();
    let view = ToolTableView::build(&rows);
    let text = view.to_text(usize::MAX);
    let lines: Vec<&str> = text.lines().collect();

    // The FR-035 summary line opens the text.
    assert_eq!(lines[0], view.summary_line());

    // No line is wider than the four caps and the three two-character gaps.
    let cap_sum = TOOL_COLUMN_CAP + STATUS_COLUMN_CAP + SOURCE_COLUMN_CAP + SUMMARY_COLUMN_CAP + 6;
    assert!(
        lines.iter().all(|line| line.chars().count() <= cap_sum),
        "a line runs past the caps: {:?}",
        lines.iter().max_by_key(|line| line.chars().count())
    );

    // One heading per section, in FR-034 order, then its rows in order. Every
    // row line starts with the tool's name padded to the Tool column, so the
    // Status column begins at the same character in every row.
    let tool_width = view
        .sections
        .iter()
        .flat_map(|section| section.rows.iter())
        .map(|row| row.name.chars().count().min(TOOL_COLUMN_CAP))
        .max()
        .unwrap_or(0)
        .max("Tool".len());
    let status_col = tool_width + 2;
    let mut rest = lines[1..].iter().copied().filter(|line| !line.is_empty());
    for section in &view.sections {
        assert_eq!(
            rest.next(),
            Some(section.heading().as_str()),
            "the section heading line"
        );
        for row in &section.rows {
            let line = rest.next().expect("one line per row");
            assert_eq!(
                &line[..status_col],
                format!("{:<tool_width$}  ", row.name),
                "the Tool column is padded to its widest cell: {line:?}"
            );
            assert!(
                line[status_col..].starts_with(row.status.label()),
                "the Status column starts at {status_col}: {line:?}"
            );
        }
    }
    assert!(rest.next().is_none(), "no lines beyond the rows");

    // A cell longer than its cap is cut with `…` rather than widening the
    // column.
    let long_name = "a".repeat(40);
    let long = bare_row(&long_name, ToolModelStatus::Sent, "internal");
    let wide = ToolTableView::build(&[long]);
    let wide_text = wide.to_text(usize::MAX);
    let row_line = wide_text
        .lines()
        .find(|line| line.starts_with("aaa"))
        .expect("the long row's line");
    let first = row_line.split_whitespace().next().unwrap_or_default();
    assert!(first.ends_with('…'), "the Tool cell is cut: {first:?}");
    assert_eq!(first.chars().count(), TOOL_COLUMN_CAP);

    // A narrow width narrows the columns instead of wrapping a row.
    let narrow_text = view.to_text(80);
    let narrow: Vec<&str> = narrow_text.lines().collect();
    assert_eq!(narrow.len(), lines.len(), "one line per row, none wrapped");
    assert!(
        narrow.iter().skip(1).all(|line| line.chars().count() <= 80),
        "a narrow line: {:?}",
        narrow
            .iter()
            .skip(1)
            .max_by_key(|line| line.chars().count())
    );

    // Even at the columns' floors the rows stay one line each: 40 characters
    // is the narrowest the four columns and their gaps can be drawn in.
    let tight_text = view.to_text(40);
    let tight: Vec<&str> = tight_text.lines().collect();
    assert_eq!(tight.len(), lines.len(), "still one line per row");
    assert!(
        tight.iter().skip(1).all(|line| line.chars().count() <= 40),
        "a tight line: {:?}",
        tight.iter().skip(1).max_by_key(|line| line.chars().count())
    );
}

/// A row that carries a bundle from the catalogue.
fn bundled_row(name: &str, bundle: &str, status: ToolModelStatus, source: &str) -> ToolListRow {
    ToolListRow {
        name: name.to_string(),
        status,
        sent_to_model: status.sent_to_model(),
        bundle: Some(bundle.to_string()),
        source: source.to_string(),
        description: format!("{name} does something."),
    }
}

#[test]
fn test_section_order_runs_core_families_alphabetically_then_mcp_then_plugin() {
    let rows = vec![
        bundled_row(
            "plugin_tool",
            "plugin:gitlab",
            ToolModelStatus::Deferred,
            "plugin:gitlab",
        ),
        bundled_row(
            "mcp_tool",
            "mcp:files",
            ToolModelStatus::Deferred,
            "mcp:files",
        ),
        bundled_row("websearch", "web", ToolModelStatus::Sent, "internal"),
        bundled_row("git_status", "git", ToolModelStatus::Sent, "internal"),
        bundled_row("agent_tool", "agent", ToolModelStatus::Sent, "internal"),
        bundled_row("read", "core", ToolModelStatus::Sent, "internal"),
    ];
    let view = ToolTableView::build(&rows);
    let names: Vec<&str> = view
        .sections
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["core", "agent", "git", "web", "mcp:files", "plugin:gitlab"],
        "core first, families alphabetically, then mcp:*, then plugin:*"
    );

    // Each heading names its bundle and its count, singular for one tool.
    let headings: Vec<String> = view
        .sections
        .iter()
        .map(|section| section.heading())
        .collect();
    assert_eq!(
        headings,
        vec![
            "core - 1 tool",
            "agent - 1 tool",
            "git - 1 tool",
            "web - 1 tool",
            "mcp:files - 1 tool",
            "plugin:gitlab - 1 tool",
        ]
    );
    // The summary line's numbers are the rows' own statuses.
    assert_eq!(view.counts.sent, 4);
    assert_eq!(view.counts.deferred, 2);
    assert_eq!(view.summary_line(), "6 tools - 4 sent, 2 deferred");
}
