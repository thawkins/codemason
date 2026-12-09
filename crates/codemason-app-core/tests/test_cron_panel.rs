//! The Cron dialog's view text and its rules
//! (`codemason_app_core::cron_panel`).
//!
//! The dialog draws what these functions return and disables its Create button
//! on what they refuse, so each case here is a line a person reads or a name the
//! dialog will not accept.

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use codemason_app_core::cron_panel::{
    DurationUnit, KEEP_SESSION, MAX_ID_LEN, NEVER_RUN, PROMPT_PREVIEW_CHARS, RESET_SESSION,
    SCHEDULE_REQUIRED, ScheduleDraft, ScheduleKind, card_zone, due_summary, last_run_summary,
    local_start, local_zone, prompt_summary, schedule_problem, schedule_summary, session_behaviour,
    session_summary, valid_cron_id,
};
use codemason_storage::CronEventRow;

/// A stored row: `every 30m` by default, due `due` and never run.
fn row(due: &str) -> CronEventRow {
    CronEventRow {
        id: "nightly".to_string(),
        agent_type: "general".to_string(),
        prompt: "Run the tests".to_string(),
        schedule_form: "repeat_now".to_string(),
        start_at: None,
        duration_secs: Some(1_800),
        schedule_raw: "every 30m".to_string(),
        enabled: true,
        next_due: due.to_string(),
        created_at: "2026-01-01T00:00:00+00:00".to_string(),
        last_fired: None,
        stateful: false,
        reset_session: true,
    }
}

/// An instant in the tests' own clock, well away from the real one.
fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, 9, 0, 0)
        .single()
        .expect("a valid instant")
}

/// A zone one hour east of UTC, so every rendered instant differs from the UTC
/// one the row stores and a conversion that did not happen is visible.
fn hour_east() -> FixedOffset {
    FixedOffset::east_opt(3_600).expect("a valid offset")
}

/// The same zone as `FixedOffset::east_opt(0)`, for the UTC rendering.
fn utc_zone() -> FixedOffset {
    FixedOffset::east_opt(0).expect("a valid offset")
}

/// A wall-clock date and time, for comparing against what a field reads back.
fn wall_clock(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> chrono::NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .expect("a valid wall clock")
}

#[test]
fn test_valid_cron_id_accepts_a_readable_name() {
    for name in [
        "nightly",
        "nightly-tests",
        "nightly_2",
        "v1.2",
        "  padded  ",
    ] {
        assert!(valid_cron_id(name), "{name} should be usable");
    }
}

#[test]
fn test_valid_cron_id_refuses_what_cannot_be_read_back() {
    for name in [
        "",
        "   ",
        "two words",
        "slash/name",
        "quote\"name",
        "tab\tname",
    ] {
        assert!(!valid_cron_id(name), "{name:?} should be refused");
    }
    // The limit is on characters, and one over it is refused.
    let exactly = "a".repeat(MAX_ID_LEN);
    assert!(valid_cron_id(&exactly));
    let over = "a".repeat(MAX_ID_LEN + 1);
    assert!(!valid_cron_id(&over));
}

#[test]
fn test_schedule_problem_accepts_the_grammar() {
    for expr in [
        "every 30m",
        "at 2026-01-02T09:00:00Z",
        "at 17:00",
        "from 2026-01-02T09:00:00Z every 1h",
    ] {
        assert_eq!(schedule_problem(expr, now()), None, "{expr} should parse");
    }
}

#[test]
fn test_schedule_problem_names_the_reason_it_refuses() {
    // A blank schedule is its own message; anything else is the parser's own
    // words, so the dialog and `/cron add` refuse in one vocabulary.
    assert_eq!(
        schedule_problem("  ", now()).as_deref(),
        Some(SCHEDULE_REQUIRED)
    );
    let unknown = schedule_problem("sometimes", now()).expect("an unknown keyword is refused");
    assert!(unknown.contains("sometimes"), "{unknown} names the word");
    assert!(
        schedule_problem("every", now()).is_some(),
        "a missing duration is refused"
    );
    assert!(
        schedule_problem("at not-a-time", now()).is_some(),
        "a bare word is not a timestamp"
    );
}

#[test]
fn test_schedule_summary_describes_the_stored_form() {
    let mut repeating = row("2026-01-02T09:30:00+00:00");
    assert_eq!(schedule_summary(&repeating, hour_east()), "every 30m");

    repeating.schedule_form = "one_shot".to_string();
    repeating.start_at = Some("2026-01-02T09:30:00+00:00".to_string());
    repeating.duration_secs = None;
    // The stored instant is UTC; the words are the reader's clock, at the offset
    // they are drawn in. Both are the same moment.
    assert_eq!(
        schedule_summary(&repeating, hour_east()),
        "at 2026-01-02T10:30:00+01:00"
    );
    assert_eq!(
        schedule_summary(&repeating, utc_zone()),
        "at 2026-01-02T09:30:00+00:00"
    );

    repeating.schedule_form = "repeat_from".to_string();
    repeating.duration_secs = Some(3_600);
    assert_eq!(
        schedule_summary(&repeating, hour_east()),
        "every 1h from 2026-01-02T10:30:00+01:00"
    );
}

#[test]
fn test_due_summary_counts_the_wait_forward_and_back() {
    let due_at = row("2026-01-02T14:30:00+00:00");
    assert_eq!(
        due_summary(&due_at, now(), hour_east()),
        "next 2026-01-02 15:30 +01:00 (in 5h30m)"
    );
    // The wait is the same in every zone; only the stamp moves.
    assert_eq!(
        due_summary(&due_at, now(), utc_zone()),
        "next 2026-01-02 14:30 +00:00 (in 5h30m)"
    );

    let overdue = row("2026-01-02T08:00:00+00:00");
    assert_eq!(
        due_summary(&overdue, now(), hour_east()),
        "next 2026-01-02 09:00 +01:00 (overdue 1h)"
    );
}

#[test]
fn test_due_summary_says_a_paused_run_would_run() {
    // A paused run is skipped, so "next" would promise a run that does not
    // happen; the line says when it *would* run instead.
    let mut paused = row("2026-01-02T14:30:00+00:00");
    paused.enabled = false;
    assert_eq!(
        due_summary(&paused, now(), hour_east()),
        "paused - would run 2026-01-02 15:30 +01:00"
    );
}

#[test]
fn test_last_run_summary_narrates_never_and_last() {
    let fresh = row("2026-01-02T14:30:00+00:00");
    assert_eq!(last_run_summary(&fresh, hour_east()), NEVER_RUN);

    let mut fired = fresh;
    fired.last_fired = Some("2026-01-02T08:30:00+00:00".to_string());
    assert_eq!(
        last_run_summary(&fired, hour_east()),
        "last run 2026-01-02 09:30 +01:00"
    );
}

#[test]
fn test_card_zone_follows_the_next_due_instant() {
    // The card is drawn in the zone of the instant it is counting down to, so a
    // run across a daylight-saving change reads at the wall clock it will fire
    // at - and a damaged row still falls back to a zone rather than failing.
    let due = row("2026-01-02T14:30:00+00:00");
    let due_at = DateTime::parse_from_rfc3339("2026-01-02T14:30:00+00:00")
        .expect("a valid instant")
        .with_timezone(&Utc);
    assert_eq!(card_zone(&due, now()), local_zone(due_at));

    let damaged = row("not a time");
    assert_eq!(card_zone(&damaged, now()), local_zone(now()));
}

#[test]
fn test_local_start_pins_a_time_with_no_zone_to_the_local_clock() {
    for typed in ["2026-01-02T09:00:00", "2026-01-02 09:00"] {
        let written = local_start(typed);
        // The zone is spelled out, so the grammar never has to assume one...
        let at = DateTime::parse_from_rfc3339(&written)
            .unwrap_or_else(|e| panic!("{typed:?} wrote {written:?}: {e}"));
        // ...and it is the reader's own clock, not UTC, at the time they typed.
        let intended = wall_clock(2026, 1, 2, 9, 0);
        assert_eq!(at.naive_local(), intended, "{typed:?} wrote {written:?}");
        let resolved = chrono::Local
            .from_local_datetime(&intended)
            .earliest()
            .expect("a local instant");
        assert_eq!(
            at.with_timezone(&Utc),
            resolved.with_timezone(&Utc),
            "{typed:?} wrote {written:?}"
        );
    }
}

#[test]
fn test_local_start_leaves_explicit_and_natural_times_alone() {
    // A time that names its own offset is already unambiguous.
    for typed in ["2026-01-02T09:00:00Z", "2026-01-02T09:00:00+05:00"] {
        assert_eq!(local_start(typed), typed);
    }
    // The natural-language forms are the grammar's own, and it resolves them
    // against the local zone itself; text that is not a time is left for
    // `schedule_problem` to refuse in the grammar's words.
    for typed in ["5pm tomorrow", "09:00", "not a time", ""] {
        assert_eq!(local_start(typed), typed);
    }
    assert_eq!(
        local_start("  5pm  "),
        "5pm",
        "surrounding space is not part of it"
    );
}

#[test]
fn test_schedule_draft_writes_the_local_start_it_reads() {
    let mut draft = ScheduleDraft {
        kind: ScheduleKind::From,
        amount: "2".to_string(),
        unit: DurationUnit::Hours,
        start: "2030-01-02T09:00:00".to_string(),
    };
    // A start with no zone is written with one, at the wall clock it named.
    let expression = draft.expression();
    assert!(
        expression.starts_with("from 2030-01-02T09:00:00"),
        "{expression}"
    );
    assert!(expression.ends_with(" every 2h"), "{expression}");
    assert_eq!(draft.problem(now()), None, "{expression} is a schedule");

    // A start that names its own offset is carried through as typed.
    draft.start = "2030-01-02T09:00:00Z".to_string();
    assert_eq!(draft.expression(), "from 2030-01-02T09:00:00Z every 2h");
}

#[test]
fn test_prompt_summary_collapses_whitespace() {
    assert_eq!(
        prompt_summary("  Run\n the   tests\tnow  "),
        "Run the tests now"
    );
}

#[test]
fn test_prompt_summary_cuts_a_long_prompt() {
    let long = "word ".repeat(PROMPT_PREVIEW_CHARS);
    let summary = prompt_summary(&long);
    assert!(summary.ends_with("..."), "{summary} is marked cut");
    let body = summary.trim_end_matches("...").chars().count();
    // The cut is at the preview length, less the one space trimming the fold
    // can remove before the marker.
    assert!(
        body <= PROMPT_PREVIEW_CHARS && body + 1 >= PROMPT_PREVIEW_CHARS,
        "the body is the preview length, not {body}"
    );
    // A prompt of exactly the preview length is not cut at all.
    let exact = "a".repeat(PROMPT_PREVIEW_CHARS);
    assert_eq!(prompt_summary(&exact), exact);
}

/// The session option's own line: what every run starts from.
///
/// A schedule keeps one session, so the option is what that session's history
/// means from one run to the next - and the card, `/cron list` and `cron_list`
/// all say which it is rather than leaving it to be guessed.
#[test]
fn test_session_summary_names_what_each_run_starts_from() {
    assert_eq!(session_behaviour(true), RESET_SESSION);
    assert_eq!(session_behaviour(false), KEEP_SESSION);
    let mut stored = row("2026-01-02T09:30:00+00:00");
    assert_eq!(
        session_summary(&stored),
        RESET_SESSION,
        "a run that restarts its session says so"
    );
    stored.reset_session = false;
    assert_eq!(
        session_summary(&stored),
        KEEP_SESSION,
        "a run that keeps its history says so"
    );
}
