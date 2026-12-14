//! Requirement definitions in the formats the repository's existing specs
//! use (the legacy-format fix on PR #266). Each fixture is copied from the
//! shape of a real `specs/<name>/SPEC.md`; the parser must find every
//! definition, carry its text for the EARS checks, and must not mistake a
//! reference to a requirement for a definition.

use codemason_specs::validate::parse_requirements;

/// (spec the shape comes from, SPEC.md fragment) pairs that each define
/// FR-001 and FR-002 with "shall" text.
const FORMATS: &[(&str, &str)] = &[
    (
        "pluginstores",
        "**FR-001** - The system shall keep a registry of stores.\n\n\
         **FR-002** - The system shall list stores.\n",
    ),
    (
        "connectors",
        "**FR-001** \u{2014} The system shall maintain a connector store under the project\n\
         `.codemason/connectors/` directory.\n\n\
         **FR-002** \u{2014} The system shall normalise descriptors.\n",
    ),
    (
        "compact",
        "FR-001: The compaction subsystem **shall** always provide a summary.\n\n\
         FR-002: Every turn **shall** estimate request token usage.\n",
    ),
    (
        "otel",
        "- **FR-001** The system shall provide a telemetry crate.\n\
         - **FR-002** The system shall read telemetry configuration.\n",
    ),
    (
        "gcodekit5",
        "**FR-001 (Ubiquitous)** The system shall be organized as a workspace.\n\n\
         **FR-002 (Ubiquitous)** The system shall provide library crates.\n",
    ),
    (
        "maka",
        "**FR-001 (Ubiquitous)**\nThe system shall load the model.\n\n\
         **FR-002 (Ubiquitous)**\nThe system shall save the model.\n",
    ),
    (
        "agentchron",
        "**FR-001** (ubiquitous)\nThe system shall record each turn.\n\n\
         **FR-002** (ubiquitous)\nThe system shall show the timeline.\n",
    ),
    (
        "openalex",
        "FR-001 (ubiquitous) \u{2014} The tool shall expose metadata.\n\n\
         FR-002 (ubiquitous) \u{2014} The engine shall implement search.\n",
    ),
    (
        "contextpanel",
        "### FR-001 (Ubiquitous)\n\nThe panel shall show usage.\n\n\
         ### FR-002 (Event-driven)\n\nWhen a turn ends, the panel shall refresh.\n",
    ),
    (
        "todo2tasks",
        "### FR-001 (Ubiquitous) \u{2014} Session scoping\n\nThe system shall scope todos.\n\n\
         ### FR-002 (Event-driven) \u{2014} Import\n\nWhen asked, the system shall import todos.\n",
    ),
    (
        "reversegitlab",
        "### FR-001\n\nThe system shall accept GitLab URLs.\n\n\
         ### FR-002\n\nThe system shall fetch the tree.\n",
    ),
    (
        "agentssetup",
        "**FR-001 - One tool, three contracts.** The tool shall run in three modes.\n\n\
         **FR-002 - Every parameter is honoured.** The tool shall refuse unknown ones.\n",
    ),
];

#[test]
fn test_requirement_formats_every_legacy_style_defines_both_ids() {
    for (name, md) in FORMATS {
        let reqs = parse_requirements(md);
        let ids: Vec<&str> = reqs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["FR-001", "FR-002"], "format from {name}");
        for r in &reqs {
            assert!(
                r.ears_text.contains("shall"),
                "format from {name}: {} text {:?}",
                r.id,
                r.ears_text
            );
            assert!(
                !r.ears_text.contains("**"),
                "format from {name}: {:?}",
                r.ears_text
            );
        }
    }
}

#[test]
fn test_requirement_formats_wrapped_text_is_joined() {
    let reqs = parse_requirements(FORMATS[1].1);
    assert_eq!(
        reqs[0].ears_text,
        "The system shall maintain a connector store under the project \
         `.codemason/connectors/` directory."
    );
}

#[test]
fn test_requirement_formats_references_are_not_definitions() {
    let md = "\
Sorting follows spec `catnav` FR-001, and FR-002 and FR-003 are related.
(see FR-004)
| FR-005 | covered by T-001 |
FR-006 and FR-007 share a cache.

```
**FR-008** - inside a code fence
```
";
    assert_eq!(parse_requirements(md), Vec::new());
}

#[test]
fn test_requirement_formats_first_definition_wins_over_later_mention() {
    let md = "\
### FR-001 - Save

`When the user saves, the system shall write the file.`

## Traceability

**FR-001** - covered by T-001.
";
    let reqs = parse_requirements(md);
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(
        reqs[0].ears_text,
        "When the user saves, the system shall write the file."
    );
}

#[test]
fn test_requirement_formats_canonical_heading_unchanged() {
    let md = "### FR-001 - Login\n\n`When a user logs in, the system shall respond.`\n";
    let reqs = parse_requirements(md);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].title, "Login");
    assert_eq!(reqs[0].header_line, 1);
    assert_eq!(reqs[0].ears_line, 3);
}

#[test]
fn test_requirement_formats_heading_with_plain_paragraph() {
    // Shape of specs/agentloop and specs/agentreach: canonical heading, but
    // the requirement is a plain (bold-marked) paragraph, not backticks.
    let md = "\
### FR-001 \u{2014} `/loop` command availability (ubiquitous)

The system **shall** register a `/loop` slash command
and **shall** accept both forms.

> Ubiquitous: always active.

### FR-002 \u{2014} Ubiquitous

The system **shall** expose a switch.
";
    let reqs = parse_requirements(md);
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    assert_eq!(
        reqs[0].ears_text,
        "The system shall register a `/loop` slash command and shall accept both forms."
    );
    assert_eq!(reqs[0].ears_line, 3);
    assert_eq!(reqs[1].ears_text, "The system shall expose a switch.");
}

#[test]
fn test_requirement_formats_heading_with_blockquote() {
    // Shape of specs/zoeygap and specs/exasearch.
    let md = "\
### FR-001: Configuration Field (State-Driven)

> **When** the key is set, the orchestrator
> **shall** include the engine.

### FR-002 - Plain

Rationale only.
";
    let reqs = parse_requirements(md);
    assert_eq!(
        reqs[0].ears_text,
        "When the key is set, the orchestrator shall include the engine."
    );
    assert_eq!(reqs[1].ears_text, "");
}

#[test]
fn test_requirement_formats_table_row_with_shall() {
    // Shape of specs/teamssetup's NFR table; a traceability row is not one.
    let md = "\
| ID | Requirement |
|----|-------------|
| NFR-003 | The claim path (FR-025) shall keep the exclusive lock. |
| NFR-004 | The ledger **shall** be append-only. |
| FR-009 | covered by T-001 |
";
    let reqs = parse_requirements(md);
    let got: Vec<(&str, &str)> = reqs
        .iter()
        .map(|r| (r.id.as_str(), r.ears_text.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "NFR-003",
                "The claim path (FR-025) shall keep the exclusive lock."
            ),
            ("NFR-004", "The ledger shall be append-only."),
        ]
    );
}
