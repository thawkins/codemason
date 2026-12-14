//! Auto-fix dedup (spec SESSIONMENU FR-17, R2): the write path decides dedup
//! atomically under `DedupScope::Ever`, and the recorded history belongs to
//! one binding rather than to the session.

use std::path::{Path, PathBuf};

use codemason_storage::{DedupScope, SessionRequest, Storage};

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn request(host: &str) -> SessionRequest {
    SessionRequest {
        session_id: "s".to_string(),
        forge: "gitlab".to_string(),
        host: host.to_string(),
        repo: "group/project".to_string(),
        number: 7,
        title: "Fix".to_string(),
        web_url: format!("https://{host}/group/project/-/merge_requests/7"),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    }
}

/// Binds `s` to `request(host)` with Auto-fix on, as a fresh binding.
fn bound(host: &str) -> Storage {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/work/project")
        .expect("session");
    storage
        .set_session_request(&request(host))
        .expect("bind request");
    assert!(storage.set_session_autofix("s", true).expect("on"));
    storage
}

/// A fresh, empty database file unique to `name`, under the git-ignored
/// `target/temp/` tree so a test run leaves the repository untouched.
fn db_path(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/autofix_dedup")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

fn note(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

#[test]
fn test_autofix_dedup_ever_is_rejected_at_the_write_path_on_a_new_commit() {
    // The preliminary read in `new_autofix_items` cannot be the only gate: two
    // polls landing either side of a push both see the comment as fresh, and a
    // per-head primary key would then let both inserts through. The write path
    // applies the same scope inside one immediate transaction, which is what
    // this pins - a different head commit must not buy a second wake-up.
    let storage = bound("gitlab.example");

    let first = storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");
    assert_eq!(
        first,
        note("note:501"),
        "the first wake-up records the note"
    );

    let second = storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_B,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");
    assert!(
        second.is_empty(),
        "a new commit does not make an already recorded note fresh again: {second:?}"
    );

    // The rejection is the scope's, not the table's: the same id is a new item
    // under per-commit dedup, which is what CI and conflict need.
    let per_commit = storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_B,
            "ci",
            &note("note:501"),
            "x",
            DedupScope::HeadCommit,
        )
        .expect("record");
    assert_eq!(per_commit, note("note:501"), "per-commit dedup still fires");

    assert!(
        storage
            .new_autofix_items("s", SHA_B, "review", &note("note:501"), DedupScope::Ever)
            .expect("read")
            .is_empty(),
        "the read agrees with what the write path recorded"
    );
}

#[test]
fn test_autofix_dedup_ever_records_an_item_once_per_call() {
    // Two items in one wake-up, then the same two again: the `NOT EXISTS` sees
    // this transaction's own insert, so a repeated id is not recorded twice and
    // the returned subset is what the caller must report.
    let storage = bound("gitlab.example");
    let items = vec!["note:501".to_string(), "note:501".to_string()];

    let recorded = storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &items,
            "x",
            DedupScope::Ever,
        )
        .expect("record");
    assert_eq!(recorded, note("note:501"), "recorded once: {recorded:?}");

    let again = storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &items,
            "x",
            DedupScope::Ever,
        )
        .expect("record");
    assert!(again.is_empty(), "a replay records nothing: {again:?}");
}

#[test]
fn test_autofix_dedup_history_belongs_to_the_binding_not_the_session() {
    // `note:501` is only unique inside one request. Rebinding `s` from one
    // GitLab instance to another must therefore start a new dedup history, or
    // the second instance's genuinely new note is suppressed by the first
    // instance's id - and its attempt streak, which is keyed the same way.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");

    storage
        .set_session_request(&request("gitlab.internal"))
        .expect("rebind");

    assert_eq!(
        storage
            .new_autofix_items("s", SHA_A, "review", &note("note:501"), DedupScope::Ever)
            .expect("read"),
        note("note:501"),
        "the other instance's note of the same id is new"
    );
    assert_eq!(
        storage
            .autofix_attempts("s", SHA_A, "review")
            .expect("attempts"),
        0,
        "the old binding's attempt streak does not carry over"
    );

    // Record the second instance's note, so re-binding can be shown to keep it.
    storage
        .record_autofix_wakeup(
            &request("gitlab.internal"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");

    // Rebinding to the request already bound keeps the history: that is a
    // refresh of the same binding (title, state, head branch), not a new one.
    storage
        .set_session_request(&request("gitlab.internal"))
        .expect("rebind same");
    assert!(
        storage
            .new_autofix_items("s", SHA_A, "review", &note("note:501"), DedupScope::Ever)
            .expect("read")
            .is_empty(),
        "re-binding the same request keeps what it already acted on"
    );
}

#[test]
fn test_autofix_dedup_unbind_drops_the_history() {
    // Unbinding is the other way a binding ends, so it drops the history for
    // the same reason a rebind does: the rows describe one binding, and a
    // session with no binding must not keep any. The read is taken right after
    // the unbind, because that is where the leftover is visible - a later
    // rebind would delete the rows anyway (it sees no previous binding and
    // starts clean), and would hide the leak rather than prove its absence.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");

    storage.clear_session_request("s").expect("unbind");

    assert_eq!(
        storage
            .new_autofix_items("s", SHA_A, "review", &note("note:501"), DedupScope::Ever)
            .expect("read"),
        note("note:501"),
        "an unbound session keeps none of the old binding's dedup history"
    );
}

#[test]
fn test_autofix_dedup_reset_reaches_the_write_path() {
    // The rows the rebind drops are the ones `Ever` consults, so the reset has
    // to reach the *write* path too - that is where a wake-up is published. The
    // second GitLab instance's `note:501` arrives on a different commit, so the
    // old binding's row would still match it (scope keys on
    // `(session_id, kind, item_id)` and ignores the head commit) and the note
    // would be suppressed for good rather than for one commit. Removing the
    // `DELETE FROM autofix_events` in `set_session_request` fails this.
    //
    // Unbinding is deliberately not looped in here: it drops the rows as well,
    // but any later bind deletes them again, so a bind-then-record assertion
    // cannot tell whether `clear_session_request` did its own delete.
    // `test_autofix_dedup_unbind_drops_the_history` reads right after the unbind
    // for that reason.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record");

    storage
        .set_session_request(&request("gitlab.internal"))
        .expect("rebind");

    assert_eq!(
        storage
            .record_autofix_wakeup(
                &request("gitlab.internal"),
                SHA_B,
                "review",
                &note("note:501"),
                "x",
                DedupScope::Ever,
            )
            .expect("record"),
        note("note:501"),
        "the second instance's note is published on a new commit"
    );
}

#[test]
fn test_autofix_dedup_ever_is_atomic_across_connections() {
    // The reviewer's scenario: two codemason processes poll one binding
    // across a push, so each holds its own connection and each takes its own
    // `Ever` read. An in-memory `Storage` cannot show this - one handle
    // serialises every call on its `Mutex<Connection>`, so the transaction
    // is never entered concurrently. Two file-backed handles are two real
    // connections on one database (WAL, separate writer locks), which is what
    // makes the read-then-insert window reachable.
    //
    // `a` records the note at the old head; `b`, which started from the same
    // clean state and takes its own read at a new head, must be refused. With
    // the `Ever` arm's plain `INSERT OR IGNORE` and the per-head primary key,
    // `b`'s insert lands under its own `head_sha` and the note wakes the
    // session twice - the `NOT EXISTS` in the same immediate transaction is
    // what makes the second one see the first.
    let path = db_path("across_connections");
    let a = Storage::open(&path).expect("open a");
    a.create_session("s", "/work/project").expect("session");
    a.set_session_request(&request("gitlab.example"))
        .expect("bind");
    assert!(a.set_session_autofix("s", true).expect("on"));

    // The second "process": its own connection on the same file.
    let b = Storage::open(&path).expect("open b");

    assert_eq!(
        a.record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record a"),
        note("note:501"),
        "the first process records the note"
    );
    assert!(
        b.record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_B,
            "review",
            &note("note:501"),
            "x",
            DedupScope::Ever,
        )
        .expect("record b")
        .is_empty(),
        "a second connection on a new commit must not record the same note"
    );

    // And the other connection sees exactly one row, so the refusal is the
    // recorded history rather than a lost write.
    assert!(
        b.new_autofix_items("s", SHA_B, "review", &note("note:501"), DedupScope::Ever)
            .expect("read")
            .is_empty(),
        "the note is recorded once, for both connections"
    );
}

#[test]
fn test_autofix_dedup_ever_survives_both_reads_before_either_write() {
    // The reviewer's ordering, stated exactly: a push lands between the two
    // polls, so `a` reads the note as fresh at the old head and `b` reads the
    // same note as fresh at the new head - *both preliminary reads happen
    // before either process writes*. The read cannot be the gate for that,
    // because the two reads are at different `head_sha` values and each one
    // is honestly empty at the moment it is taken. The per-head primary key
    // would then accept both inserts and the session would wake twice.
    //
    // What refuses `b` is the `Ever` arm's `NOT EXISTS`, evaluated inside the
    // publishing transaction against the rows `a` has just committed; with a
    // plain `INSERT OR IGNORE` both inserts land and this test fails. What it
    // adds over `test_autofix_dedup_ever_is_atomic_across_connections` is the
    // *reads*: there `b` goes straight to the write path, so the test would
    // pass even if the caller were allowed to trust its read. Here both reads
    // genuinely return the note as fresh and only one poll may publish, which
    // is the reviewer's "both read the same comment as fresh at different
    // SHAs" ordering.
    let path = db_path("both_reads_first");
    let a = Storage::open(&path).expect("open a");
    a.create_session("s", "/work/project").expect("session");
    a.set_session_request(&request("gitlab.example"))
        .expect("bind");
    assert!(a.set_session_autofix("s", true).expect("on"));
    let b = Storage::open(&path).expect("open b");

    // Both polls see the comment as fresh: `a` before the push, `b` after it.
    let read_by_a = a
        .new_autofix_items("s", SHA_A, "review", &note("note:501"), DedupScope::Ever)
        .expect("read a");
    let read_by_b = b
        .new_autofix_items("s", SHA_B, "review", &note("note:501"), DedupScope::Ever)
        .expect("read b");
    assert_eq!(read_by_a, note("note:501"), "a reads it as fresh");
    assert_eq!(read_by_b, note("note:501"), "b reads it as fresh too");

    // `a` publishes first; `b` then publishes on the strength of its own,
    // now stale, read.
    assert_eq!(
        a.record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "review",
            &read_by_a,
            "x",
            DedupScope::Ever,
        )
        .expect("record a"),
        note("note:501"),
        "the first poll to publish wakes the session"
    );
    assert!(
        b.record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_B,
            "review",
            &read_by_b,
            "x",
            DedupScope::Ever,
        )
        .expect("record b")
        .is_empty(),
        "the second poll's stale read is not a licence to record the note again"
    );
}

#[test]
fn test_autofix_dedup_ready_notice_is_refused_when_a_wakeup_landed_first() {
    // The ready notice's "the session was already woken about this commit" test
    // is a check-then-write like any other, and the window between the two is
    // reachable: the watcher reads the attempts, and another process polling the
    // same binding records a CI wake-up for the same commit before the notice is
    // inserted. A notice recorded then tells the user to land a commit the agent
    // is in the middle of changing. The absence of any other wake-up is therefore
    // decided inside the recording transaction, which is what this pins - the
    // check has to see `a`'s committed row and refuse `b`.
    let path = db_path("ready_after_wakeup");
    let a = Storage::open(&path).expect("open a");
    a.create_session("s", "/work/project").expect("session");
    a.set_session_request(&request("gitlab.example"))
        .expect("bind");
    assert!(a.set_session_autofix("s", true).expect("on"));
    let b = Storage::open(&path).expect("open b");

    // `b` takes the read the notice used to be gated on, and finds no attempt.
    assert_eq!(
        b.autofix_attempts("s", SHA_A, "ci").expect("attempts"),
        0,
        "before anything is recorded the commit looks untouched"
    );

    // `a` records a CI wake-up for that commit, as the other process would.
    assert_eq!(
        a.record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "ci",
            &note("job:301"),
            "CI failed",
            DedupScope::HeadCommit,
        )
        .expect("record a"),
        note("job:301"),
        "the wake-up is recorded"
    );

    // `b`'s notice must now be refused, on the strength of the row `a` committed
    // after `b`'s read.
    assert!(
        !b.record_autofix_ready_notice(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "ready",
            "ready to merge",
        )
        .expect("record notice"),
        "a commit the session was woken about is not a commit to announce"
    );

    // A commit nobody was woken about is announced, so the refusal above is the
    // wake-up rather than the notice path being broken.
    assert!(
        b.record_autofix_ready_notice(
            &request("gitlab.example"),
            SHA_B,
            "ready",
            "ready",
            "ready to merge",
        )
        .expect("record notice"),
        "an untouched commit is announced"
    );
    assert!(
        !b.record_autofix_ready_notice(
            &request("gitlab.example"),
            SHA_B,
            "ready",
            "ready",
            "ready to merge",
        )
        .expect("record notice"),
        "and it is announced once"
    );
}

#[test]
fn test_autofix_dedup_ready_notice_is_cleared_by_turning_autofix_on() {
    // The wake-up window the notice respects is the one `autofix_attempts`
    // counts, `autofix_resumed_at` and all: `/autofix on` clears the attempt
    // history, so it must clear this refusal too. Otherwise re-enabling Auto-fix
    // on a request that was paused mid-work would leave the commit silent for
    // good.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "ci",
            &note("job:301"),
            "CI failed",
            DedupScope::HeadCommit,
        )
        .expect("record wake-up");
    assert!(
        !storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "ready to merge",
            )
            .expect("record notice"),
        "the commit was woken about, so it is not announced"
    );

    assert!(storage.set_session_autofix("s", false).expect("off"));
    assert!(storage.set_session_autofix("s", true).expect("on"));

    assert!(
        storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "ready to merge",
            )
            .expect("record notice"),
        "turning Auto-fix back on clears the history the refusal is read from"
    );
}

#[test]
fn test_autofix_dedup_ready_notice_needs_a_live_binding() {
    // The notice is a statement about a request this session is still watching,
    // so the same "still bound, still on, not paused" guard the wake-up write
    // applies has to cover it: a poll that finishes after `/autofix off` must not
    // publish.
    let storage = bound("gitlab.example");
    assert!(storage.set_session_autofix("s", false).expect("off"));
    assert!(
        !storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "ready to merge",
            )
            .expect("record notice"),
        "Auto-fix is off, so there is nothing to announce"
    );

    assert!(storage.set_session_autofix("s", true).expect("on"));
    storage.set_autofix_paused("s", true).expect("pause");
    assert!(
        !storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "ready to merge",
            )
            .expect("record notice"),
        "a paused binding is not announced either"
    );
}

#[test]
fn test_autofix_dedup_a_cancelled_merge_claim_can_be_withdrawn() {
    // The merge claim is one attempt per head commit, so a claim that bought an
    // attempt the forge never saw would retire the commit for good: the request
    // would report "ready to merge" and Auto-merge would never run again for
    // it. The cancel path releases the claim so a re-armed merge can go ahead.
    let storage = bound("gitlab.example");
    let claim = |s: &Storage| {
        s.claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
    };

    let first = claim(&storage).expect("the first merge attempt is claimed");
    assert!(
        claim(&storage).is_none(),
        "and only claimed once per commit"
    );

    // Cancelled before the forge call: the claim goes, and the attempt can be
    // claimed again - that is the whole point.
    assert!(
        storage.release_autofix_claim(&first).expect("release"),
        "the claim is withdrawn"
    );
    assert!(
        claim(&storage).is_some(),
        "a cancelled merge does not burn the commit's one attempt"
    );

    // A claim that is already gone cannot be withdrawn twice.
    assert!(
        !storage.release_autofix_claim(&first).expect("release"),
        "an already withdrawn claim is a no-op"
    );
}

#[test]
fn test_autofix_dedup_withdrawing_a_claim_leaves_another_watchers_claim_alone() {
    // A rebind clears the history, so a second watcher can claim the newly
    // bound request at the same head SHA while the first poll's merge is still
    // in flight. When the first poll's merge is cancelled it must withdraw only
    // its own claim: deleting by the item id would remove the new claim and let
    // a third poll merge the same commit again.
    let storage = bound("gitlab.example");
    let stale = storage
        .claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
        .expect("the first poll's claim");

    // The rebind drops the history and the new binding's poll claims the same
    // commit under the same ids. Rebinding away and back is a rebind each way,
    // so both writes clear `autofix_events`.
    assert!(
        storage
            .set_session_request(&request("other.example"))
            .is_ok()
    );
    storage
        .set_session_request(&request("gitlab.example"))
        .expect("rebind back");
    assert!(storage.set_session_autofix("s", true).expect("on"));
    let live = storage
        .claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
        .expect("the new binding's claim");

    assert_ne!(stale.token, live.token, "each claim has its own token");
    assert!(
        !storage.release_autofix_claim(&stale).expect("release"),
        "the superseded claim is not standing, so nothing is withdrawn"
    );
    assert!(
        storage.release_autofix_claim(&live).expect("release"),
        "the live claim is still the one this watcher took"
    );
}

#[test]
fn test_autofix_dedup_releasing_the_merge_claim_keeps_the_ready_notice() {
    // The notice and the claim are separate rows of the same kind: withdrawing
    // the claim must not re-publish the "ready to merge" notice the user has
    // already been told about.
    let storage = bound("gitlab.example");
    assert!(
        storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "MR !7 ready to merge",
            )
            .expect("notice"),
        "the notice is published"
    );
    let claim = storage
        .claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
        .expect("the claim is separate");
    assert!(storage.release_autofix_claim(&claim).expect("release"));
    // Re-claiming the merge works; republishing the notice does not.
    assert!(
        storage
            .claim_autofix_merge(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "merge",
                "MR !7 auto-merge started",
            )
            .expect("claim")
            .is_some(),
        "the merge can be attempted again"
    );
    assert!(
        !storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "ready",
                "MR !7 ready to merge",
            )
            .expect("notice"),
        "the notice stays published once"
    );
}

#[test]
fn test_autofix_dedup_a_stale_merge_claim_can_be_reclaimed() {
    // A process killed between claiming the merge and withdrawing it leaves the
    // claim standing, and with no recovery path the head commit could never be
    // merged again: every poll finds the claim and says nothing. The sweep
    // withdraws it once it is older than the poll interval.
    let storage = bound("gitlab.example");
    let claim = |s: &Storage| {
        s.claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
    };
    assert!(claim(&storage).is_some(), "the first attempt is claimed");
    assert!(
        claim(&storage).is_none(),
        "and only claimed once while it stands"
    );

    // Young claims are not stale, so the sweep leaves them alone.
    assert!(
        !storage
            .reclaim_stale_autofix_claim(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "merge",
                chrono::Duration::minutes(5),
            )
            .expect("sweep"),
        "a fresh claim is not a crash survivor"
    );
    assert!(claim(&storage).is_none(), "the fresh claim still stands");

    // Once the claim is older than the interval it is withdrawn, and the commit
    // can be attempted again.
    assert!(
        storage
            .reclaim_stale_autofix_claim(
                &request("gitlab.example"),
                SHA_A,
                "ready",
                "merge",
                chrono::Duration::zero(),
            )
            .expect("sweep"),
        "an old claim is withdrawn"
    );
    assert!(
        claim(&storage).is_some(),
        "a crashed attempt does not retire the commit"
    );
}

#[test]
fn test_autofix_dedup_a_stale_claim_at_an_old_commit_is_left_alone() {
    // The sweep only recovers the *head* commit's claim. Claims at older
    // commits are history: withdrawing one would let a poll merge a commit the
    // request has moved on from.
    let storage = bound("gitlab.example");
    storage
        .claim_autofix_merge(
            &request("gitlab.example"),
            SHA_A,
            "ready",
            "merge",
            "MR !7 auto-merge started",
        )
        .expect("claim")
        .expect("the claim");
    assert!(
        !storage
            .reclaim_stale_autofix_claim(
                &request("gitlab.example"),
                SHA_B,
                "ready",
                "merge",
                chrono::Duration::zero(),
            )
            .expect("sweep"),
        "another commit's claim is not this commit's to withdraw"
    );
}

// ---------------------------------------------------------------------------
// Pruning the Auto-fix bookkeeping.
// ---------------------------------------------------------------------------

/// Records one CI wake-up at `sha` for `storage`'s binding.
fn wake(storage: &Storage, host: &str, sha: &str, item: &str) {
    storage
        .new_autofix_items("s", sha, "ci", &note(item), DedupScope::HeadCommit)
        .expect("preliminary read");
    storage
        .record_autofix_wakeup(
            &request(host),
            sha,
            "ci",
            &note(item),
            "woke",
            DedupScope::HeadCommit,
        )
        .expect("record");
}

#[test]
fn test_autofix_prune_keeps_the_current_binding_and_drops_older_commits() {
    // A binding accumulates one row per item per commit for ever, so the prune
    // has to bound it - without ever dropping the rows of the commit the
    // binding is on now, because those are what stop the poll re-waking the
    // session about work it already has.
    let storage = bound("gitlab.example.com");
    wake(&storage, "gitlab.example.com", SHA_A, "job:1");
    wake(&storage, "gitlab.example.com", SHA_B, "job:2");
    // The binding moved on to SHA_B, which is what protects it.
    storage
        .record_autofix_poll(&request("gitlab.example.com"), "open", "Fix", SHA_B)
        .expect("poll");

    // A zero window expires every row on age alone, so only the protections can
    // keep anything: the commit window of 1 and the current binding's commit.
    let (events, _) = storage
        .prune_autofix_history(chrono::Duration::zero(), 1)
        .expect("prune");
    assert_eq!(events, 1, "the older commit's rows are expired");

    // The current commit's row survives, so the item is still deduped.
    assert!(
        storage
            .new_autofix_items("s", SHA_B, "ci", &note("job:2"), DedupScope::HeadCommit)
            .expect("preliminary read")
            .is_empty(),
        "the commit the binding is on keeps its rows whatever the window"
    );
    // And the expired commit's row is gone, so nothing claims it is settled.
    assert!(
        !storage
            .new_autofix_items("s", SHA_A, "ci", &note("job:1"), DedupScope::HeadCommit)
            .expect("preliminary read")
            .is_empty(),
        "an expired row no longer claims its item was acted on"
    );
}

#[test]
fn test_autofix_wakeups_list_each_wakeup_with_its_reason() {
    // The Auto-fix panel lists a request's wake-ups under its card, so each
    // recorded wake-up carries the summary it was recorded with, and the items
    // one wake-up covered are one entry rather than one per item.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "ci",
            &["check:1".to_string(), "check:2".to_string()],
            "MR !7 auto-fix: CI failed (attempt 1/3)",
            DedupScope::HeadCommit,
        )
        .expect("record the CI wake-up");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_B,
            "review",
            &note("note:501"),
            "MR !7 auto-fix: new review comments (attempt 2/3)",
            DedupScope::Ever,
        )
        .expect("record the review wake-up");
    // A ready notice is not a wake-up: it wakes nothing and carries no prompt.
    // It is recorded at a commit the session was not woken about, which is the
    // only commit the notice is published for.
    assert!(
        storage
            .record_autofix_ready_notice(
                &request("gitlab.example"),
                "cccccccccccccccccccccccccccccccccccccccc",
                "ready",
                "ready",
                "MR !7 ready to merge",
            )
            .expect("notice"),
        "the notice is published"
    );

    let wakeups = storage
        .autofix_wakeups(&request("gitlab.example"), 10)
        .expect("read the wake-ups");
    let reasons: Vec<&str> = wakeups
        .iter()
        .map(|wakeup| wakeup.reason.as_str())
        .collect();
    assert_eq!(
        reasons,
        [
            "MR !7 auto-fix: new review comments (attempt 2/3)",
            "MR !7 auto-fix: CI failed (attempt 1/3)",
        ],
        "newest first, one entry per wake-up, and no ready notice"
    );
    assert_eq!(wakeups[0].kind, "review");
    assert_eq!(wakeups[0].head_sha, SHA_B);
    assert_eq!(wakeups[1].kind, "ci");
    assert_eq!(wakeups[1].head_sha, SHA_A);

    // The cap is the reader's: a card asking for the newest one gets only it.
    let newest = storage
        .autofix_wakeups(&request("gitlab.example"), 1)
        .expect("read one");
    assert_eq!(newest.len(), 1);
    assert_eq!(newest[0].kind, "review");
}

#[test]
fn test_autofix_wakeups_are_dropped_with_the_binding_they_describe() {
    // The history describes one binding: rebinding the session to another
    // request clears it, so the panel never lists one request's wake-ups under
    // another's card.
    let storage = bound("gitlab.example");
    storage
        .record_autofix_wakeup(
            &request("gitlab.example"),
            SHA_A,
            "ci",
            &note("check:1"),
            "MR !7 auto-fix: CI failed (attempt 1/3)",
            DedupScope::HeadCommit,
        )
        .expect("record");
    assert_eq!(
        storage
            .autofix_wakeups(&request("gitlab.example"), 10)
            .expect("read")
            .len(),
        1
    );

    let mut rebound = request("gitlab.example");
    rebound.number = 8;
    storage.set_session_request(&rebound).expect("rebind");
    assert!(
        storage
            .autofix_wakeups(&rebound, 10)
            .expect("read")
            .is_empty(),
        "the new binding starts with no wake-ups of its own"
    );
}

#[test]
fn test_autofix_prune_keeps_the_newest_commits_by_age_window() {
    // The commit window is what keeps a quiet binding's recent history: with a
    // generous age window nothing is old enough to be a candidate at all.
    let storage = bound("gitlab.example.com");
    for sha in [SHA_A, SHA_B] {
        wake(&storage, "gitlab.example.com", sha, "job:1");
    }
    let (events, _) = storage
        .prune_autofix_history(chrono::Duration::days(30), 1)
        .expect("prune");
    assert_eq!(events, 0, "nothing is older than the window");
}

#[test]
fn test_autofix_prune_does_not_remove_a_live_binding_or_its_history() {
    let storage = bound("gitlab.example.com");
    wake(&storage, "gitlab.example.com", SHA_A, "job:1");
    let before = storage.session_request_history("s").expect("history").len();
    assert_eq!(before, 1, "binding the request recorded it in the history");

    let (_, history) = storage
        .prune_autofix_history(chrono::Duration::zero(), 0)
        .expect("prune");
    assert_eq!(history, 0, "a request a binding still references is kept");
    assert!(
        storage.session_autofix("s").expect("read").is_some(),
        "and the binding itself is untouched"
    );
    assert_eq!(
        storage.session_request_history("s").expect("history").len(),
        before,
        "the history row a live binding owns is not pruned"
    );
}

#[test]
fn test_autofix_wakeups_are_not_read_under_a_request_the_session_left() {
    // The Auto-fix panel reads the bindings first and each request's wake-ups
    // afterwards. A rebind in between must not put the replacement request's
    // wake-ups on the card drawn for the old one, so the lookup compares the
    // binding in the same statement as the events rather than trusting the
    // caller's session id. Deleting the old history during the rebind does not
    // close that window on its own: it says nothing about the events recorded
    // for the request that replaced it.
    let storage = bound("gitlab.example");
    let old = request("gitlab.example");
    storage
        .record_autofix_wakeup(
            &old,
            SHA_A,
            "ci",
            &note("check:1"),
            "MR !7 auto-fix: CI failed (attempt 1/3)",
            DedupScope::HeadCommit,
        )
        .expect("record the old request's wake-up");

    let mut rebound = request("gitlab.example");
    rebound.number = 8;
    storage.set_session_request(&rebound).expect("rebind");
    let recorded = storage
        .record_autofix_wakeup(
            &rebound,
            SHA_B,
            "review",
            &note("note:900"),
            "MR !8 auto-fix: new review comments (attempt 1/3)",
            DedupScope::Ever,
        )
        .expect("record the replacement request's wake-up");
    assert_eq!(recorded, note("note:900"), "the rebind is live");

    assert!(
        storage.autofix_wakeups(&old, 10).expect("read").is_empty(),
        "the card drawn for the request the session left gets no wake-ups"
    );
    let current = storage
        .autofix_wakeups(&rebound, 10)
        .expect("read the replacement's wake-ups");
    assert_eq!(
        current.len(),
        1,
        "the bound request reads its own: {current:?}"
    );
    assert_eq!(current[0].kind, "review");
    assert_eq!(
        current[0].reason,
        "MR !8 auto-fix: new review comments (attempt 1/3)"
    );
}

#[test]
fn test_autofix_rebind_clears_the_forge_status_of_the_old_request() {
    // The card's status line belongs to the request that was polled: a session
    // rebound to another request must not show the old one's merge verdict.
    let storage = bound("gitlab.example.com");
    let status = r#"{"merge_state":"CLEAN","mergeable":true}"#;
    let read = |storage: &Storage| {
        storage
            .session_autofix("s")
            .expect("read")
            .expect("bound")
            .forge_status
    };
    storage
        .record_autofix_forge_status(&request("gitlab.example.com"), status)
        .expect("record");
    storage
        .set_session_request(&request("gitlab.example.com"))
        .expect("rebind the same request");
    assert_eq!(
        read(&storage).as_deref(),
        Some(status),
        "same request keeps it"
    );
    let other = SessionRequest {
        number: 8,
        ..request("gitlab.example.com")
    };
    storage.set_session_request(&other).expect("rebind");
    assert_eq!(read(&storage), None, "another request starts without one");
}
