//! Isolation coverage for the cron-event lifecycle
//! (`set_cron_event_enabled`, `update_cron_event_next_due`,
//! `list_disabled_due_cron_events`, `list_due_cron_events`,
//! `delete_cron_event`).
//!
//! The existing `test_cron_events_table.rs` covers the round-trip; this file
//! targets the scheduler-driving branches: the enabled/disabled due split and
//! the next-due touch.

use chrono::{DateTime, Duration, Utc};
use codemason_storage::storage::Storage;
use codemason_types::{CronEvent, CronSchedule};

fn ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn one_shot(id: &str, at: &str) -> CronEvent {
    let schedule = CronSchedule::one_shot(ts(at));
    CronEvent::new(
        id.to_string(),
        "general".to_string(),
        format!("run {id}"),
        schedule,
        format!("at {at}"),
        ts(at),
    )
}

#[test]
fn enabled_and_disabled_due_split() {
    let storage = Storage::open_in_memory().expect("storage");
    let past = "2020-01-01T00:00:00Z";
    let future = "2999-01-01T00:00:00Z";
    storage
        .insert_cron_event(&one_shot("due-enabled", past))
        .expect("e1");
    storage
        .insert_cron_event(&one_shot("due-disabled", past))
        .expect("e2");
    storage
        .insert_cron_event(&one_shot("future-enabled", future))
        .expect("e3");

    assert!(
        storage
            .set_cron_event_enabled("due-disabled", false)
            .expect("disable")
    );

    let now = Utc::now();
    let due = storage.list_due_cron_events(&now).expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, "due-enabled");

    let disabled = storage
        .list_disabled_due_cron_events(&now)
        .expect("disabled due");
    assert_eq!(disabled.len(), 1);
    assert_eq!(disabled[0].id, "due-disabled");
    assert!(!disabled[0].enabled);

    // Re-enabling moves the row back into the enabled set.
    assert!(
        storage
            .set_cron_event_enabled("due-disabled", true)
            .expect("enable")
    );
    assert_eq!(
        storage.list_due_cron_events(&now).expect("due again").len(),
        2
    );
    assert!(
        storage
            .list_disabled_due_cron_events(&now)
            .expect("disabled again")
            .is_empty()
    );

    // Toggling an unknown id is a no-op, not an error.
    assert!(
        !storage
            .set_cron_event_enabled("nope", false)
            .expect("unknown")
    );
}

#[test]
fn update_cron_event_next_due_and_delete() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .insert_cron_event(&one_shot("c1", "2020-01-01T00:00:00Z"))
        .expect("insert");

    let fired = ts("2020-01-01T00:00:00Z");
    let next = fired + Duration::seconds(600);
    assert!(
        storage
            .update_cron_event_next_due("c1", &next, Some(&fired))
            .expect("update")
    );
    let row = storage.get_cron_event("c1").expect("get").expect("row");
    assert!(row.next_due.starts_with("2020-01-01T00:10:00"));
    assert!(
        row.last_fired
            .as_deref()
            .unwrap_or("")
            .starts_with("2020-01-01T00:00:00")
    );

    // Updating a missing id reports false.
    assert!(
        !storage
            .update_cron_event_next_due("missing", &next, None)
            .expect("missing")
    );

    assert!(storage.delete_cron_event("c1").expect("delete"));
    assert!(storage.get_cron_event("c1").expect("get").is_none());
    assert!(!storage.delete_cron_event("c1").expect("delete again"));
}
