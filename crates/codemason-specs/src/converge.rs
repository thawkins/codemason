//! Convergence: does the code meet the spec? (`/spec converge`).
//!
//! `/spec impl` ends when the agent marks its own tasks completed; nothing
//! re-reads the code. `/spec converge` has the agent check every requirement
//! against the code changed since implementation started. When something is
//! unmet it appends `Converge: ...` rows to the end of PLAN.md's task table
//! (so `/spec impl` runs them next); either way it appends a row to
//! `specs/<id>/CONVERGENCE.md`:
//!
//! ```markdown
//! | Date | Result | Unmet requirements |
//! |------|--------|--------------------|
//! | 2026-12-14 | Not converged | FR-003, NFR-001 |
//! ```
//!
//! The last row is the spec's verdict. `/spec status <id> verified` warns,
//! without blocking, unless it is "Converged".

use std::sync::LazyLock;

use regex::Regex;

use crate::spec::Spec;

/// The convergence log's file name inside a spec directory.
pub const CONVERGENCE_FILE: &str = "CONVERGENCE.md";

/// The verdict of one `/spec converge` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every requirement is met by the code.
    Converged,
    /// These requirements are not met.
    NotConverged(Vec<String>),
}

static RE_LOG_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\|\s*\d{4}-\d{2}-\d{2}\s*\|\s*(not converged|converged)\s*\|([^|]*)\|")
        .expect("valid convergence regex") // no-panic-ok: literal pattern, covered by tests
});

static RE_TASK_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\|\s*T-(\d+)\s*\|").expect("valid convergence regex") // no-panic-ok: literal pattern, covered by tests
});

static RE_REQ_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bN?FR-\d+\b").expect("valid convergence regex") // no-panic-ok: literal pattern, covered by tests
});

/// The verdict of the last row of a convergence log, or `None` when the log
/// has no dated row.
pub fn last_verdict(log: &str) -> Option<Verdict> {
    let caps = log
        .lines()
        .rev()
        .find_map(|l| RE_LOG_ROW.captures(l.trim()))?;
    if caps[1].eq_ignore_ascii_case("converged") {
        return Some(Verdict::Converged);
    }
    let unmet = RE_REQ_ID
        .find_iter(&caps[2])
        .map(|m| m.as_str().to_string())
        .collect();
    Some(Verdict::NotConverged(unmet))
}

/// The task ID after the highest `T-NNN` in PLAN.md's task rows, zero-padded
/// to three digits; `T-001` when there is none.
pub fn next_task_id(plan_md: &str) -> String {
    let max = plan_md
        .lines()
        .filter_map(|l| RE_TASK_ID.captures(l.trim()))
        .filter_map(|c| c[1].parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("T-{:03}", max + 1)
}

/// When implementation last started: the time of the spec's most recent
/// transition to `in_progress`, as Unix seconds.
pub fn implementation_start(spec: &Spec) -> Option<u64> {
    spec.audit_trail
        .iter()
        .rev()
        .find(|(_, _, to, _)| to == "in_progress")
        .map(|(time, ..)| *time)
}

/// The warning `/spec status <id> verified` prints, or `None` when the last
/// convergence verdict is "Converged".
///
/// # Arguments
/// * `spec_id` - Spec identifier, for the suggested command.
/// * `log` - `CONVERGENCE.md`'s content, `None` when the file is missing.
pub fn verify_warning(spec_id: &str, log: Option<&str>) -> Option<String> {
    let advice = format!("run `/spec converge {spec_id}` to check the code against the spec");
    match log.and_then(last_verdict) {
        Some(Verdict::Converged) => None,
        Some(Verdict::NotConverged(unmet)) => Some(format!(
            "[warn] `{spec_id}`'s last convergence check found unmet requirements \
             ({}); {advice}.",
            unmet.join(", ")
        )),
        None => Some(format!(
            "[warn] `{spec_id}` has never been checked for convergence; {advice}."
        )),
    }
}
