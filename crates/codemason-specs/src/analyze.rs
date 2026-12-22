//! Read-only cross-artifact analysis for `/spec analyze`.
//!
//! `/spec validate` checks each file on its own terms (EARS syntax, sections,
//! gate checkboxes). This module checks that `SPEC.md`, `PLAN.md` and
//! `TASKS.md` still agree with each other: every requirement has a task,
//! every task cites a real requirement, `TASKS.md` lists the same tasks as
//! `PLAN.md`, no clarification is left open, and the plan honours the
//! constitution. It is a pure function over the file contents and never
//! writes, so it is safe to run at any point, including before `/spec impl`.
//!
//! Depends on [`crate::plan_parser`] for the task table,
//! [`crate::validate()`] for requirements, markers and constitution checks.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::constitution::Constitution;
use crate::plan_parser::PlanParser;
use crate::spec::Spec;
use crate::validate::{
    Category, Report, Severity, detect_clarification_markers, parse_requirements,
    validate_constitution,
};

/// How much a finding matters, most severe first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FindingSeverity {
    /// The artifacts contradict each other or the constitution; implementing
    /// now would build the wrong thing.
    Critical,
    /// Something the spec asks for is unplanned or still undecided.
    High,
    /// The derived `TASKS.md` has drifted from `PLAN.md`.
    Medium,
    /// Housekeeping: a task that traces to no requirement.
    Low,
}

impl fmt::Display for FindingSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        };
        f.write_str(name)
    }
}

/// One problem found across the spec's artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisFinding {
    /// How much it matters.
    pub severity: FindingSeverity,
    /// What is wrong and, where it helps, which command fixes it.
    pub message: String,
}

impl AnalysisFinding {
    fn new(severity: FindingSeverity, message: String) -> Self {
        Self { severity, message }
    }
}

/// Analyse a spec's artifacts for gaps, conflicts and drift.
///
/// # Arguments
///
/// * `spec` - The spec, with `spec_md` and `plan_md` loaded.
/// * `tasks_md` - The contents of `TASKS.md`, or `None` when it does not
///   exist (the drift check is then skipped).
/// * `constitution` - The project constitution; pass
///   [`Constitution::empty`] to skip the constitution check.
///
/// # Returns
///
/// The findings, most severe first. An empty list means the artifacts agree.
#[must_use]
pub fn analyze_spec(
    spec: &Spec,
    tasks_md: Option<&str>,
    constitution: &Constitution,
) -> Vec<AnalysisFinding> {
    let mut findings = Vec::new();

    let mut report = Report::new();
    validate_constitution(spec, constitution, &mut report);
    findings.extend(
        report
            .issues
            .into_iter()
            .filter(|i| i.category == Category::Constitution)
            .map(|i| {
                // A broken article is critical; a plan that predates the
                // constitution (a warning) only needs replanning.
                let severity = match i.severity {
                    Severity::Error => FindingSeverity::Critical,
                    Severity::Warning | Severity::Info => FindingSeverity::High,
                };
                AnalysisFinding::new(severity, i.message)
            }),
    );

    findings.extend(detect_clarification_markers(&spec.spec_md).into_iter().map(|m| {
        AnalysisFinding::new(
            FindingSeverity::High,
            format!(
                "SPEC.md line {} is still undecided: [NEEDS CLARIFICATION: {}]; run /spec clarify",
                m.line, m.question
            ),
        )
    }));

    // A missing or unreadable task table makes every coverage check below
    // meaningless, so report it once instead of once per requirement.
    let tasks = PlanParser::parse(&spec.plan_md).unwrap_or_default();
    if tasks.is_empty() {
        findings.push(AnalysisFinding::new(
            FindingSeverity::High,
            "PLAN.md has no task table; run /spec plan".to_string(),
        ));
        findings.sort_by_key(|f| f.severity);
        return findings;
    }

    let requirement_ids: BTreeSet<String> = parse_requirements(&spec.spec_md)
        .into_iter()
        .map(|r| r.id)
        .collect();
    let mut covered = BTreeSet::new();
    for task in &tasks {
        let cited = requirement_refs(&task.requirement);
        if cited.is_empty() {
            findings.push(AnalysisFinding::new(
                FindingSeverity::Low,
                format!("{} ({}) traces to no requirement", task.id, task.title),
            ));
        }
        for id in cited {
            if requirement_ids.contains(&id) {
                covered.insert(id);
            } else {
                findings.push(AnalysisFinding::new(
                    FindingSeverity::Critical,
                    format!(
                        "{} ({}) cites {id}, which SPEC.md does not define",
                        task.id, task.title
                    ),
                ));
            }
        }
    }
    findings.extend(requirement_ids.difference(&covered).map(|id| {
        AnalysisFinding::new(
            FindingSeverity::High,
            format!("{id} has no task in PLAN.md; run /spec plan or /spec update"),
        )
    }));

    if let Some(tasks_md) = tasks_md {
        let plan_ids: BTreeSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        let listed_ids = task_ids_in_table(tasks_md);
        findings.extend(plan_ids.difference(&listed_ids).map(|id| {
            AnalysisFinding::new(
                FindingSeverity::Medium,
                format!("{id} is in PLAN.md but not in TASKS.md; run /spec tasks"),
            )
        }));
        findings.extend(listed_ids.difference(&plan_ids).map(|id| {
            AnalysisFinding::new(
                FindingSeverity::Medium,
                format!("{id} is in TASKS.md but not in PLAN.md; run /spec tasks"),
            )
        }));
    }

    findings.sort_by_key(|f| f.severity);
    findings
}

/// Render findings as the `/spec analyze` report.
///
/// # Arguments
///
/// * `spec_id` - The spec identifier, for the heading.
/// * `findings` - The findings from [`analyze_spec`], most severe first.
#[must_use]
pub fn format_analysis(spec_id: &str, findings: &[AnalysisFinding]) -> String {
    let mut out = format!("## Analysis: `{spec_id}`\n\n");
    if findings.is_empty() {
        out.push_str("No issues found: SPEC.md, PLAN.md and TASKS.md agree.\n");
        return out;
    }
    let count = |s: FindingSeverity| findings.iter().filter(|f| f.severity == s).count();
    out.push_str(&format!(
        "{} critical, {} high, {} medium, {} low\n\n| Severity | Finding |\n|---|---|\n",
        count(FindingSeverity::Critical),
        count(FindingSeverity::High),
        count(FindingSeverity::Medium),
        count(FindingSeverity::Low),
    ));
    for f in findings {
        out.push_str(&format!(
            "| {} | {} |\n",
            f.severity,
            f.message.replace('|', "\\|")
        ));
    }
    out
}

/// Largest requirement range expanded ID by ID; wider ranges keep only their
/// endpoints, matching the bound used for task-dependency ranges.
const MAX_RANGE_EXPANSION: u32 = 1_000;

/// Inclusive requirement range such as `FR-005-FR-009`, `FR-005..FR-009` or
/// `NFR-001 through NFR-003`, the separators PLAN.md files use.
static RE_REQUIREMENT_RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(N?FR)-(\d+)\s*(?:[-\u{2013}\u{2014}]|\.{2,}|\bthrough\b|\bto\b)\s*(N?FR)-(\d+)$")
        .expect("valid requirement range regex") // no-panic-ok: literal pattern, covered by tests
});

/// Extract the `FR-NNN` / `NFR-NNN` IDs from a task's Requirement cell.
///
/// Ranges are expanded so every ID inside one counts as covered and an
/// unknown ID inside one is reported. A range wider than
/// [`MAX_RANGE_EXPANSION`], a descending range, or one mixing `FR` and `NFR`
/// keeps only its endpoints.
fn requirement_refs(cell: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for part in cell.split(',').map(str::trim) {
        if let Some(caps) = RE_REQUIREMENT_RANGE.captures(part) {
            let (prefix, first, last) = (&caps[1], &caps[2], &caps[4]);
            let bounds = first.parse::<u32>().ok().zip(last.parse::<u32>().ok());
            match bounds {
                Some((lo, hi))
                    if prefix == &caps[3] && lo <= hi && hi - lo < MAX_RANGE_EXPANSION =>
                {
                    let width = first.len();
                    ids.extend((lo..=hi).map(|n| format!("{prefix}-{n:0width$}")));
                }
                _ => {
                    ids.push(format!("{prefix}-{first}"));
                    ids.push(format!("{}-{last}", &caps[3]));
                }
            }
            continue;
        }
        ids.extend(
            part.split_whitespace()
                .filter(|tok| is_requirement_id(tok))
                .map(str::to_string),
        );
    }
    ids
}

fn is_requirement_id(tok: &str) -> bool {
    let digits = tok.strip_prefix("NFR-").or_else(|| tok.strip_prefix("FR-"));
    digits.is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
}

/// Collect the task IDs (`T-NNN`) from the first cell of each table row.
///
/// `TASKS.md` uses a `## Task Table` heading that [`PlanParser`] does not
/// read, and only the IDs are needed for the drift check.
fn task_ids_in_table(md: &str) -> BTreeSet<&str> {
    md.lines()
        .filter_map(|line| line.trim().strip_prefix('|'))
        .filter_map(|rest| rest.split('|').next())
        .map(str::trim)
        .filter(|cell| {
            cell.strip_prefix("T-")
                .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
        })
        .collect()
}
