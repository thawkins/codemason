//! Clock times of a schedule on the days the clocks change
//! (`codemason_types::schedule::resolve_wall_clock`).
//!
//! The tests use chrono's `Local`, as the parser does, with `TZ` set.

// `std::env::set_var` is unsafe in Rust 2024.
#![allow(unsafe_code)]
// `Local` reads `TZ` on Unix only.
#![cfg(unix)]

use chrono::{DateTime, Local, NaiveDateTime, Utc};
use codemason_types::schedule::resolve_wall_clock;

/// Central European time: UTC+1, and UTC+2 from the last Sunday of March to the
/// last Sunday of October, both at 01:00 UTC.
const CET: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

/// Checks that each clock time of `cases` in [`CET`] is that time in UTC.
fn assert_resolved(cases: &[(&str, &str)]) {
    let _env = crate::global_env_lock();
    let previous = std::env::var_os("TZ");
    // SAFETY: the binary-wide env lock is held for the whole mutation.
    unsafe { std::env::set_var("TZ", CET) };
    let clock_times: Vec<_> = cases.iter().map(|(clock, _)| parse(clock)).collect();
    // `Local` caches the zone per thread, so a new one reads `TZ` again.
    let resolved = std::thread::spawn(move || {
        let resolve = |time| resolve_wall_clock(&Local, time);
        clock_times.into_iter().map(resolve).collect::<Vec<_>>()
    })
    .join();
    // SAFETY: as above.
    match previous {
        Some(value) => unsafe { std::env::set_var("TZ", value) },
        None => unsafe { std::env::remove_var("TZ") },
    }
    let expected: Vec<Option<DateTime<Utc>>> = cases
        .iter()
        .map(|(_, utc)| Some(parse(utc).and_utc()))
        .collect();
    assert_eq!(resolved.expect("resolve"), expected);
}

fn parse(time: &str) -> NaiveDateTime {
    time.parse().expect("time")
}

#[test]
fn test_wall_clock_shown_once_is_that_moment() {
    assert_resolved(&[
        ("2026-01-10T02:30:00", "2026-01-10T01:30:00"),
        ("2026-07-10T02:30:00", "2026-07-10T00:30:00"),
        // Just before and after the hour that is shown twice.
        ("2026-10-25T01:59:59", "2026-10-24T23:59:59"),
        ("2026-10-25T03:00:00", "2026-10-25T02:00:00"),
    ]);
}

#[test]
fn test_wall_clock_shown_twice_is_the_earlier_moment() {
    assert_resolved(&[
        ("2026-10-25T02:00:00", "2026-10-25T00:00:00"),
        ("2026-10-25T02:30:00", "2026-10-25T00:30:00"),
    ]);
}

#[test]
fn test_wall_clock_skipped_is_one_hour_later() {
    assert_resolved(&[
        ("2026-03-29T02:00:00", "2026-03-29T01:00:00"),
        ("2026-03-29T02:30:00", "2026-03-29T01:30:00"),
    ]);
}
