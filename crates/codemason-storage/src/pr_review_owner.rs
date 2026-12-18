//! Which process owns a claimed pull-request review (spec `prreview` FR-017).
//!
//! A `running` row in `pr_reviews` is the claim one review holds. It records the
//! process that claimed it so a row left behind by a process that has since
//! ended (a crash, a kill, a closed window) is recognised as abandoned at once
//! instead of refusing another review of the pull request until
//! [`PR_REVIEW_ABANDONED_AFTER_MINS`] has passed.
//!
//! The owner identity is `<hostname>:<pid>:<start time>`: the pid alone is not
//! enough because a later process reuses it, and the host name keeps a database
//! shared between machines from taking another machine's live claim for a dead
//! one (a foreign host is never judged, only the abandonment window applies).

use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::storage::{PR_REVIEW_ABANDONED_AFTER_MINS, PrReview, PrReviewState};

/// The identity this process writes on every review it claims.
///
/// Computed once: a process's own host name, pid and start time do not change
/// while it runs.
#[must_use]
pub fn current_process_owner() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(|| {
        format!(
            "{}:{}:{}",
            current_host(),
            std::process::id(),
            process_start_time().unwrap_or(0)
        )
    })
}

/// The host name of the machine this process runs on, cached.
fn current_host() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| System::host_name().unwrap_or_default())
}

/// The epoch second this process started at, when the host reports it.
fn process_start_time() -> Option<u64> {
    let pid = Pid::from_u32(std::process::id());
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    system
        .process(pid)
        .map(sysinfo::Process::start_time)
        .filter(|secs| *secs > 0)
}

/// Whether the process an owner identity names is still running.
///
/// Returns `None` when the identity cannot be checked from here - empty,
/// malformed, naming another host, or built by a host that reports no start
/// time - so the caller falls back on the abandonment window. A process that
/// exists under the same pid but started at another time is a reused pid, not
/// the owner, and counts as gone.
#[must_use]
pub fn owner_is_alive(owner: &str) -> Option<bool> {
    let (host, pid, started) = parse_owner(owner)?;
    if host != current_host() || started == 0 {
        return None;
    }
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    match system.process(pid) {
        None => Some(false),
        Some(process) => {
            let observed = process.start_time();
            (observed != 0).then(|| observed.abs_diff(started) <= 1)
        }
    }
}

/// Splits an owner identity into `(host, pid, start time)`.
fn parse_owner(owner: &str) -> Option<(&str, u32, u64)> {
    let mut parts = owner.rsplitn(3, ':');
    let started = parts.next()?.parse().ok()?;
    let pid = parts.next()?.parse().ok()?;
    let host = parts.next()?;
    if host.is_empty() {
        return None;
    }
    Some((host, pid, started))
}

/// Whether a review recorded as `running` is abandoned: the process that
/// claimed it is gone, or it has been running longer than
/// [`PR_REVIEW_ABANDONED_AFTER_MINS`].
///
/// A row that is not `running` is never abandoned, and a row whose owner cannot
/// be checked (one written before owners were recorded, or by another host)
/// falls back on the age window alone. An unreadable start time counts as live,
/// the safe side: a running review is not taken over on a guess.
#[must_use]
pub fn review_is_abandoned(review: &PrReview, now: DateTime<Utc>) -> bool {
    if review.state != PrReviewState::Running {
        return false;
    }
    if owner_is_alive(&review.owner) == Some(false) {
        return true;
    }
    match DateTime::parse_from_rfc3339(&review.started_at) {
        Ok(started) => {
            now - started.with_timezone(&Utc)
                >= chrono::Duration::minutes(PR_REVIEW_ABANDONED_AFTER_MINS)
        }
        Err(_) => false,
    }
}
