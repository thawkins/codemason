//! A status-history append never re-creates a team directory.
//!
//! `set_member_status` writes `config.json` under the team's exclusive lock and
//! releases it before appending the history line, so an append can arrive after
//! `/team delete`, `/team cleanup` or the Cleanup dialog's forced pass removed
//! the folder. The history is observability rather than a gate, so that append
//! must end the log rather than resurrect a directory whose removal has already
//! been reported (and make the removal itself fail with `ENOTEMPTY` when it
//! races the other way).

use std::path::Path;

use codemason_agent::team::status_history::{
    StatusHistoryEntry, read_status_history, try_record_status_transition,
};
use codemason_agent::team::{MemberStatus, TransitionCause};

/// One recorded transition, for a team directory that may or may not exist.
fn entry() -> StatusHistoryEntry {
    StatusHistoryEntry::new(
        "tm-001",
        "member-0",
        MemberStatus::Working,
        MemberStatus::Idle,
        TransitionCause::ReportedIdle,
    )
}

#[test]
fn test_status_history_refuses_a_removed_team_directory() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let team_dir = tmp.path().join("removed-team");

    let error = try_record_status_transition(&team_dir, &entry())
        .expect_err("a directory that is gone ends the history");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    assert!(
        !team_dir.exists(),
        "the append must not re-create a team folder that was removed"
    );
}

#[test]
fn test_status_history_still_appends_into_a_live_team_directory() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let team_dir: &Path = &tmp.path().join("live-team");
    std::fs::create_dir_all(team_dir).expect("team dir");

    try_record_status_transition(team_dir, &entry()).expect("appends into a live team");
    assert_eq!(read_status_history(team_dir).len(), 1);

    // A second line is appended, not substituted: the file is the rolling window
    // `team_status` reports from.
    try_record_status_transition(team_dir, &entry()).expect("appends again");
    assert_eq!(read_status_history(team_dir).len(), 2);
}
