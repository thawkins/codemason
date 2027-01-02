//! The view text and its rules
//! (`codemason_app_core::scheduled_panel`).
//!
//! The dialog draws what these functions return and disables its Create button
//! on what they refuse, so each case here is a line a person reads or a name the
//! dialog will not accept.

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use codemason_agent::scheduled::{JobDefinition, ListedJob};
use codemason_app_core::scheduled_panel::{
    DurationUnit, KEEP_SESSION, MAX_ID_LEN, NEVER_RUN, NO_NEXT_RUN, PROMPT_PREVIEW_CHARS,
    RESET_SESSION, SCHEDULE_REQUIRED, ScheduleDraft, ScheduleKind, card_zone, due_summary,
    last_run_summary, local_start, local_zone, next_run_summary, nonexistent_start_message,
    prompt_summary, schedule_in_words, schedule_problem, schedule_summary, session_behaviour,
    session_summary, valid_job_id,
};
use codemason_types::AppJob;

/// The instant `text`.
fn at(text: &str) -> DateTime<Utc> {
    text.parse().expect("a valid instant")
}

/// A stored row: `every 30m` by default, due `due` and never run.
fn row(due: &str) -> AppJob {
    AppJob {
        next_due: at(due),
        ..scheduled("every 30m")
    }
}

/// A stored row with the schedule `schedule`.
fn scheduled(schedule: &str) -> AppJob {
    AppJob::new(
        "nightly".to_string(),
        "general".to_string(),
        "Run the tests".to_string(),
        "/work".to_string(),
        schedule,
        at("2026-01-01T00:00:00Z"),
    )
    .expect("a valid schedule")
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

/// A wall clock the machine's own zone skips, as the form would type it, or
/// `None` when the zone has no daylight-saving gap in the next two years.
///
/// It is found rather than hardcoded, because the gap belongs to whatever zone
/// the machine is set to and a test may not assume which one that is (no `TZ`
/// mutation, and chrono-tz is not a dependency): a zone with no gap - a UTC CI
/// runner, for one - returns `None`, and every caller says what it does then.
fn skipped_wall_clock() -> Option<String> {
    let first_day = Utc::now().date_naive();
    // Two years of half hours covers every gap a zone puts in a year, at any
    // hour, including the half-hour shifts some zones make.
    for day in 0..(2_u64 * 366) {
        let date = first_day.checked_add_days(chrono::Days::new(day))?;
        for hour in 0..24 {
            for minute in [0, 30] {
                let naive = date
                    .and_hms_opt(hour, minute, 0)
                    .expect("a valid wall clock");
                if matches!(
                    chrono::Local.from_local_datetime(&naive),
                    chrono::LocalResult::None
                ) {
                    return Some(naive.format("%Y-%m-%d %H:%M").to_string());
                }
            }
        }
    }
    None
}

#[test]
fn test_valid_job_id_accepts_a_readable_name() {
    for name in [
        "nightly",
        "nightly-tests",
        "nightly_2",
        "v1.2",
        "  padded  ",
    ] {
        assert!(valid_job_id(name), "{name} should be usable");
    }
}

#[test]
fn test_valid_job_id_refuses_what_cannot_be_read_back() {
    for name in [
        "",
        "   ",
        "two words",
        "slash/name",
        "quote\"name",
        "tab\tname",
    ] {
        assert!(!valid_job_id(name), "{name:?} should be refused");
    }
    // The limit is on characters, and one over it is refused.
    let exactly = "a".repeat(MAX_ID_LEN);
    assert!(valid_job_id(&exactly));
    let over = "a".repeat(MAX_ID_LEN + 1);
    assert!(!valid_job_id(&over));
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
    // words, so the dialog and `/scheduled add` refuse in one vocabulary.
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
    let repeating = row("2026-01-02T09:30:00+00:00");
    assert_eq!(schedule_summary(&repeating, hour_east()), "every 30m");

    let repeating = scheduled("at 2026-01-02T09:30:00Z");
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

    let repeating = scheduled("from 2026-01-02T09:30:00Z every 1h");
    assert_eq!(
        schedule_summary(&repeating, hour_east()),
        "every 1h from 2026-01-02T10:30:00+01:00"
    );

    // A row that a newer version wrote is still named.
    let unreadable = AppJob {
        schedule: "on tuesdays".to_string(),
        ..repeating
    };
    assert_eq!(schedule_summary(&unreadable, hour_east()), "on tuesdays");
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

/// A job as it is listed, due at 14:30.
fn listed(definition: JobDefinition, switched_on: bool) -> ListedJob {
    ListedJob {
        definition,
        directory: "/work".to_string(),
        next_due: Some(at("2026-01-02T14:30:00Z")),
        last_run: None,
        switched_on,
        running: false,
        waiting: false,
        waits_for_answer: false,
        repeated: false,
        backend: "local".to_string(),
        webhook_secret: None,
    }
}

/// A job of the config that `trigger` starts.
fn of_config(trigger: &str) -> JobDefinition {
    let job = format!(r#"{{ "id": "report", "prompt": "Write it", "trigger": {trigger} }}"#);
    JobDefinition::Config(serde_json::from_str(&job).expect("a valid job"))
}

#[test]
fn test_next_run_summary_of_both_sources() {
    let next = |job: &ListedJob| next_run_summary(job, now(), hour_east());
    let row = row("2026-01-02T14:30:00Z");
    let due = "2026-01-02 15:30 +01:00 (in 5h30m)";
    let app = listed(JobDefinition::App(row.clone()), true);
    assert_eq!(next(&app).as_deref(), Some(due));
    let row = AppJob {
        enabled: false,
        ..row
    };
    let paused = listed(JobDefinition::App(row), false);
    let would_run = "paused - would run 2026-01-02 15:30 +01:00";
    assert_eq!(next(&paused).as_deref(), Some(would_run));

    let schedule = r#"{ "kind": "schedule", "schedule": "every 1h" }"#;
    let on = listed(of_config(schedule), true);
    assert_eq!(next(&on).as_deref(), Some(due));
    // The stored time of a job that is off is no promise.
    let off = listed(of_config(schedule), false);
    assert_eq!(next(&off).as_deref(), Some(NO_NEXT_RUN));

    let webhook = listed(of_config(r#"{ "kind": "webhook" }"#), true);
    assert_eq!(next(&webhook), None, "a webhook has no time");
}

/// The words for the schedule `text` of an app job, one hour east of UTC.
fn words(text: &str) -> String {
    let job = listed(JobDefinition::App(scheduled(text)), true);
    schedule_in_words(&job, hour_east())
}

#[test]
fn test_schedule_in_words_spells_out_each_unit() {
    for (typed, shown) in [
        ("every 1m", "every minute"),
        ("every 30m", "every 30 minutes"),
        ("every 60m", "every hour"),
        ("every 2h", "every 2 hours"),
        ("every 1d", "every day"),
        ("every 10d", "every 10 days"),
        ("every 7d", "every week"),
        ("every 2w", "every 2 weeks"),
        ("every 1mo", "every month"),
        ("every 3mo", "every 3 months"),
        // Lengths that are not whole weeks or months are counted in days.
        ("every 36h", "every 1 day 12 hours"),
        ("every 90m", "every 1 hour 30 minutes"),
        ("every 1501m", "every 1 day 1 hour 1 minute"),
        ("every 1081h", "every 45 days 1 hour"),
    ] {
        assert_eq!(words(typed), shown, "{typed}");
    }
}

#[test]
fn test_schedule_in_words_shows_the_start() {
    let once = "once, at 2026-01-05 10:00 +01:00";
    assert_eq!(words("at 2026-01-05T09:00:00Z"), once);
    let repeating = "every 30 minutes, starting 2026-01-05 10:00 +01:00";
    let typed = "from 2026-01-05T09:00:00Z every 30m";
    assert_eq!(words(typed), repeating);

    // It stays when the job has run, and while it is paused.
    let ran = AppJob {
        next_due: at("2026-02-01T09:30:00Z"),
        last_fired: Some(at("2026-02-01T09:00:00Z")),
        enabled: false,
        ..scheduled(typed)
    };
    let job = listed(JobDefinition::App(ran), false);
    assert_eq!(schedule_in_words(&job, hour_east()), repeating);
}

#[test]
fn test_schedule_in_words_of_config_jobs() {
    let of = |schedule: &str| {
        let trigger = format!(r#"{{ "kind": "schedule", "schedule": "{schedule}" }}"#);
        listed(of_config(&trigger), false)
    };
    let shown = |job: &ListedJob| schedule_in_words(job, hour_east());
    let dated = "every 2 weeks, starting 2026-01-05 10:00 +01:00";
    assert_eq!(shown(&of("from 2026-01-05T09:00:00Z every 14d")), dated);

    // The stored time of a clock time moves on with each run, so it is not
    // what was asked for.
    for typed in ["from 5pm every 1d", "at 5pm"] {
        let mut job = of(typed);
        for switched_on in [false, true] {
            job.switched_on = switched_on;
            job.next_due = None;
            job.last_run = None;
            assert_eq!(shown(&job), typed, "before the timer is made");
            job.next_due = Some(at("2026-01-02T16:00:00Z"));
            assert_eq!(shown(&job), typed, "before the first run");
            job.next_due = Some(at("2026-02-01T16:00:00Z"));
            job.last_run = Some(at("2026-01-31T16:00:00Z"));
            assert_eq!(shown(&job), typed, "after a run");
        }
    }

    assert_eq!(shown(&of("now and then")), "now and then");
    let webhook = listed(of_config(r#"{ "kind": "webhook" }"#), true);
    let address = "none, runs on webhook /scheduled/report/webhook";
    assert_eq!(shown(&webhook), address);
}

#[test]
fn test_schedule_in_words_of_a_row_that_does_not_fit() {
    let unreadable = AppJob {
        schedule: "now and then".to_string(),
        ..scheduled("every 1d")
    };
    let job = listed(JobDefinition::App(unreadable), true);
    assert_eq!(schedule_in_words(&job, hour_east()), "now and then");
    let typed = "at 2026-01-05T09:00:00Z";
    let without_start = AppJob {
        start_at: None,
        ..scheduled(typed)
    };
    let job = listed(JobDefinition::App(without_start), true);
    assert_eq!(schedule_in_words(&job, hour_east()), typed);
}

#[test]
fn test_last_run_summary_narrates_never_and_last() {
    let fresh = row("2026-01-02T14:30:00+00:00");
    assert_eq!(last_run_summary(fresh.last_fired, hour_east()), NEVER_RUN);

    let mut fired = fresh;
    fired.last_fired = Some(at("2026-01-02T08:30:00+00:00"));
    assert_eq!(
        last_run_summary(fired.last_fired, hour_east()),
        "2026-01-02 09:30 +01:00"
    );
}

#[test]
fn test_card_zone_follows_the_next_due_instant() {
    // The card is drawn in the zone of the instant it is counting down to, so a
    // run across a daylight-saving change reads at the wall clock it will fire
    // at.
    let due = row("2026-01-02T14:30:00+00:00");
    let due_at = at("2026-01-02T14:30:00+00:00");
    assert_eq!(card_zone(&due), local_zone(due_at));
}

#[test]
fn test_local_start_pins_a_time_with_no_zone_to_the_local_clock() {
    for typed in ["2026-01-02T09:00:00", "2026-01-02 09:00"] {
        let written = local_start(typed).expect("nine in the morning exists everywhere");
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
        assert_eq!(local_start(typed), Ok(typed.to_string()));
    }
    // The natural-language forms are the grammar's own, and it resolves them
    // against the local zone itself; text that is not a time is left for
    // `schedule_problem` to refuse in the grammar's words.
    for typed in ["5pm tomorrow", "09:00", "not a time", ""] {
        assert_eq!(local_start(typed), Ok(typed.to_string()));
    }
    assert_eq!(
        local_start("  5pm  "),
        Ok("5pm".to_string()),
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
fn test_local_start_refuses_a_wall_clock_the_local_zone_skips() {
    let Some(typed) = skipped_wall_clock() else {
        // This machine's zone has no daylight-saving change in the next two
        // years (a UTC CI runner is one), so no wall clock can be skipped and
        // there is nothing to refuse: the scan found none, and the assertions
        // below only have teeth on a machine whose zone does have a gap.
        return;
    };
    // A wall clock the zone skips has no instant to be written as, so the time
    // is refused in words naming it, instead of being moved to the instant an
    // hour either side of it that the person never asked for.
    let message = local_start(&typed).expect_err("a skipped wall clock has no instant");
    assert!(message.contains(&typed), "{message}");
    assert!(message.contains("daylight-saving"), "{message}");
}

#[test]
fn test_schedule_draft_refuses_a_start_the_local_zone_skips() {
    let Some(typed) = skipped_wall_clock() else {
        // As above: a zone with no gap in the next two years has no skipped
        // wall clock to build a draft around, so this case is vacuous there.
        return;
    };
    let draft = ScheduleDraft {
        kind: ScheduleKind::From,
        amount: "2".to_string(),
        unit: DurationUnit::Hours,
        start: typed.clone(),
    };
    // The dialog marks the start field with the refusal, so Start stays refused
    // rather than a run being created for a neighbouring instant.
    assert_eq!(
        draft.problem(now()),
        Some(nonexistent_start_message(&typed))
    );
    // The expression is still well formed - the start is written as typed, so a
    // caller can show or copy it - and it carries no invented offset.
    assert_eq!(draft.expression(), format!("from {typed} every 2h"));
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
/// means from one run to the next - and the card, `/scheduled detail` and `scheduled_list`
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
