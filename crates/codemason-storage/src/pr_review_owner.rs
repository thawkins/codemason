//! Which process owns a claimed pull-request review (spec `prreview` FR-017).
//!
//! A `running` row in `pr_reviews` is the claim one review holds. It records the
//! process that claimed it so a row left behind by a process that has since
//! ended (a crash, a kill, a closed window) is recognised as abandoned at once
//! instead of refusing another review of the pull request until
//! [`PR_REVIEW_ABANDONED_AFTER_MINS`] has passed.
//!
//! The owner identity is `<hostname>:<user>:<pid>:<start time>`. The pid alone
//! is not enough because a later process reuses it; the start time tells a
//! reused pid from the same process; the host name keeps a database shared
//! between machines from taking another machine's live claim for a dead one;
//! and the user tells our own process, which this process can always inspect,
//! from another local user's process, which it may not be allowed to inspect at
//! all (macOS refuses `proc_pidinfo` for another user, and a `hidepid` `/proc`
//! hides the directory on Linux) and which would otherwise look exactly like a
//! dead one. An owner this process cannot check falls back on the abandonment
//! window alone - never on a guess.

use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::storage::{PR_REVIEW_ABANDONED_AFTER_MINS, PrReview, PrReviewState};

/// The identity this process writes on every review it claims:
/// `<hostname>:<user>:<pid>:<start time>`.
///
/// Computed once: a process's own host name, user, pid and start time do not
/// change while it runs.
#[must_use]
pub fn current_process_owner() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(|| {
        format!(
            "{}:{}:{}:{}",
            current_host(),
            current_user(),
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

/// The id of the user this process runs as, as a string, cached; empty when
/// the host does not report it.
///
/// Written through `Display`, not `Debug`: on Windows the uid wraps a SID whose
/// `Debug` is `Sid { sid: [...] }` and carries a colon, which would break the
/// colon-separated owner identity. `Display` is the bare id on every platform
/// (`1000` on Unix, `S-1-5-...` on Windows).
fn current_user() -> &'static str {
    static USER: OnceLock<String> = OnceLock::new();
    USER.get_or_init(|| {
        with_process(std::process::id(), |process| {
            process.user_id().map(|uid| format!("{}", **uid))
        })
        .flatten()
        .unwrap_or_default()
    })
}

/// What [`owner_is_alive`] and [`process_start_time`] read from a process: its
/// start time and its owning user. Neither needs memory, cpu or exe details.
fn process_refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing().with_user(UpdateKind::Always)
}

/// Reads `f` from the process `pid`, when this process can see it.
fn with_process<T>(pid: u32, f: impl FnOnce(&sysinfo::Process) -> T) -> Option<T> {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        process_refresh_kind(),
    );
    system.process(pid).map(f)
}

/// The epoch second this process started at, when the host reports it.
fn process_start_time() -> Option<u64> {
    with_process(std::process::id(), sysinfo::Process::start_time).filter(|secs| *secs > 0)
}

/// Whether the process an owner identity names is still running.
///
/// Returns `None` when the identity cannot be checked from here - empty,
/// malformed, naming another host or another user, or built by a host that
/// reports no start time - so the caller falls back on the abandonment window.
/// A process of another local user is never reported gone: this process may be
/// refused a read of it (macOS `EPERM`, Linux `hidepid`), which looks the same
/// as a dead pid. A process of our own user that exists under the same pid but
/// started at another time is a reused pid, not the owner, and counts as gone.
#[must_use]
pub fn owner_is_alive(owner: &str) -> Option<bool> {
    let (host, user, pid, started) = parse_owner(owner)?;
    if host != current_host() || started == 0 {
        return None;
    }
    let ours = current_user();
    if user.is_empty() || ours.is_empty() || user != ours {
        return None;
    }
    // Own user, same host: this process can always read the process, so a pid
    // that is not there names a process that is gone, and one that is there
    // with a start time at another second is a reused pid.
    match with_process(pid, sysinfo::Process::start_time) {
        Some(observed) if observed != 0 => Some(observed.abs_diff(started) <= 1),
        // The process is there but the host reports no start time: unknown.
        Some(_) => None,
        None => Some(false),
    }
}

/// Splits an owner identity into `(host, user, pid, start time)`.
fn parse_owner(owner: &str) -> Option<(&str, &str, u32, u64)> {
    let mut parts = owner.rsplitn(4, ':');
    let started = parts.next()?.parse().ok()?;
    let pid = parts.next()?.parse().ok()?;
    let user = parts.next()?;
    let host = parts.next()?;
    if host.is_empty() {
        return None;
    }
    Some((host, user, pid, started))
}

/// Whether a review recorded as `running` is abandoned: the process that
/// claimed it is gone, or it has been running longer than
/// [`PR_REVIEW_ABANDONED_AFTER_MINS`].
///
/// A row that is not `running` is never abandoned, and a row whose owner cannot
/// be checked (one written before owners were recorded, or owned by another
/// host or another user) falls back on the age window alone. An unreadable
/// start time counts as live, the safe side: a running review is not taken over
/// on a guess.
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
