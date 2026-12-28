//! Coverage for [`AppJob`]: what a new job holds and how its schedule text is
//! read again.

use chrono::{DateTime, TimeDelta, Utc};
use codemason_types::{AppJob, ScheduleForm};

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn job(schedule: &str) -> AppJob {
    AppJob::new(
        "tides".into(),
        "general".into(),
        "check the tides".into(),
        "/work".into(),
        schedule,
        now(),
    )
    .unwrap()
}

#[test]
fn a_clock_time_keeps_its_day() {
    let job = job("at 5pm");
    assert_eq!(job.schedule, "at 5pm");
    let parsed = job.parsed_schedule().unwrap();
    assert_eq!(parsed.form, ScheduleForm::OneShot);
    assert_eq!(parsed.start_at, Some(job.next_due));
}

#[test]
fn a_repeating_job_keeps_its_start() {
    let mut job = job("from 5pm every 1h");
    let first = job.start_at.unwrap();
    // Reading the text on a later day would give another 5pm.
    job.created_at = now() + TimeDelta::days(3);
    let parsed = job.parsed_schedule().unwrap();
    assert_eq!(parsed.form, ScheduleForm::RepeatFrom);
    assert_eq!(parsed.start_at, Some(first));
    assert_eq!(parsed.duration_secs, Some(3600));
}

#[test]
fn a_new_job_is_enabled_and_restarts_its_session() {
    let job = job("every 1h");
    assert!(job.enabled && job.reset_session && !job.stateful);
    assert_eq!(job.session_id, None);
    assert_eq!(job.last_fired, None);
    assert_eq!(job.start_at, None);
    assert_eq!(job.next_due, now() + TimeDelta::hours(1));
    assert_eq!(job.created_at, now());
}

#[test]
fn a_bad_schedule_is_refused() {
    let refused = AppJob::new(
        "tides".into(),
        "general".into(),
        "p".into(),
        "/work".into(),
        "sometimes",
        now(),
    );
    assert!(refused.is_err());
}
