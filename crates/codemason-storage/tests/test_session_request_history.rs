//! Per-session pull/merge request history (spec SESSIONMENU): every
//! request bound to a session is kept, counted and listed newest first.

use codemason_storage::{DiffStats, SessionRequest, Storage};

fn request(session: &str, number: u64, state: &str) -> SessionRequest {
    SessionRequest {
        session_id: session.to_string(),
        forge: "gitlab".to_string(),
        host: "gitlab.example.com".to_string(),
        repo: "group/app".to_string(),
        number,
        title: format!("MR {number}"),
        web_url: format!("https://gitlab.example.com/group/app/-/merge_requests/{number}"),
        head_branch: format!("b{number}"),
        state: state.to_string(),
    }
}

#[test]
fn test_session_request_history_keeps_every_binding() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/history")
        .expect("s");
    storage
        .create_session("t", "/nonexistent/history")
        .expect("t");

    storage
        .set_session_request(&request("s", 1, "open"))
        .expect("1");
    std::thread::sleep(std::time::Duration::from_millis(5));
    storage
        .set_session_request(&request("s", 2, "open"))
        .expect("2");
    // Rebinding the same request updates it, it is not counted twice.
    storage
        .set_session_request(&request("s", 2, "merged"))
        .expect("2 again");
    storage
        .set_session_request(&request("t", 9, "open"))
        .expect("9");
    storage.clear_session_request("s").expect("unbind");

    let history = storage.session_request_history("s").expect("history");
    let seen: Vec<(u64, &str)> = history
        .iter()
        .map(|r| (r.number, r.state.as_str()))
        .collect();
    assert_eq!(seen, [(2, "merged"), (1, "open")]);
    // Every session's history at once, in the same order.
    let all = storage.session_request_histories().expect("histories");
    assert_eq!(all.len(), 2);
    assert_eq!(all.get("s"), Some(&history));
    let t: Vec<u64> = all["t"].iter().map(|r| r.number).collect();
    assert_eq!(t, [9]);
}

#[test]
fn test_session_request_history_goes_with_a_deleted_session() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/history")
        .expect("s");
    storage
        .set_session_request(&request("s", 1, "open"))
        .expect("1");

    storage.delete_session("s").expect("delete");

    assert_eq!(
        storage.session_request_history("s").expect("history"),
        Vec::new()
    );
    assert!(storage.session_request_histories().expect("all").is_empty());
}

#[test]
fn test_session_request_history_ignores_a_dropped_poll() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/history")
        .expect("s");
    let bound = request("s", 1, "open");
    storage.set_session_request(&bound).expect("bind");

    // Auto-fix is off, so the poll is dropped and nothing is written.
    let kept = storage
        .record_autofix_poll(&bound, "merged", "changed", "abc")
        .expect("poll");

    assert!(!kept);
    let history = storage.session_request_history("s").expect("history");
    assert_eq!(history[0].state, "open");
    assert_eq!(history[0].title, "MR 1");
}

#[test]
fn test_session_request_history_open_rows_and_state_update() {
    let storage = Storage::open_in_memory().expect("storage");
    for id in ["s", "t", "old"] {
        storage
            .create_session(id, "/nonexistent/history")
            .expect("session");
    }
    // One request seen by two sessions, one already merged, one in an
    // archived session.
    storage
        .set_session_request(&request("s", 1, "open"))
        .expect("s1");
    storage
        .set_session_request(&request("t", 1, "open"))
        .expect("t1");
    storage
        .set_session_request(&request("s", 2, "merged"))
        .expect("s2");
    storage
        .set_session_request(&request("old", 3, "open"))
        .expect("old3");
    storage.archive_session("old").expect("archive");

    let open: Vec<u64> = storage
        .open_request_history()
        .expect("open")
        .iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(open, [1], "one row per request, live sessions only");

    let changed = storage
        .set_request_history_state("gitlab.example.com", "group/app", 1, "merged", "Done")
        .expect("update");
    assert_eq!(changed, 2, "every session's row");
    assert_eq!(
        storage
            .set_request_history_state("gitlab.example.com", "group/app", 1, "merged", "Done")
            .expect("again"),
        0,
        "unchanged rows are not rewritten"
    );
    assert_eq!(storage.open_request_history().expect("open"), Vec::new());
    assert_eq!(
        storage.session_request_history("t").expect("t")[0].title,
        "Done"
    );
}

/// Request `number` on GitHub, in session `session`.
fn github(session: &str, number: u64, state: &str) -> SessionRequest {
    SessionRequest {
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "acme/app".to_string(),
        ..request(session, number, state)
    }
}

#[test]
fn test_session_request_history_diff_stats() {
    let storage = Storage::open_in_memory().expect("storage");
    for id in ["s", "t", "old"] {
        storage
            .create_session(id, "/nonexistent/history")
            .expect("session");
    }
    storage
        .set_session_request(&github("s", 1, "merged"))
        .expect("s1");
    storage
        .set_session_request(&github("t", 1, "merged"))
        .expect("t1");
    storage
        .set_session_request(&github("s", 2, "open"))
        .expect("s2");
    storage
        .set_session_request(&request("s", 3, "merged"))
        .expect("gitlab 3");
    storage
        .set_session_request(&github("old", 4, "merged"))
        .expect("old4");
    storage.archive_session("old").expect("archive");

    // GitHub requests of live sessions without counts, one row each; GitLab
    // has no counts to read, and archived sessions are not read.
    let missing: Vec<u64> = storage
        .request_history_missing_stats()
        .expect("missing")
        .iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(missing, [1, 2]);
    assert!(storage.request_diff_stats().expect("stats").is_empty());

    let changed = storage
        .set_request_diff_stats("github.com", "acme/app", 1, 120, 7)
        .expect("set");
    assert_eq!(changed, 2, "every session's row");
    assert_eq!(
        storage
            .set_request_diff_stats("github.com", "acme/app", 1, 120, 7)
            .expect("again"),
        0,
        "unchanged rows are not rewritten"
    );
    let stats = storage.request_diff_stats().expect("stats");
    let key = ("github.com".to_string(), "acme/app".to_string(), 1);
    assert_eq!(
        stats.get(&key),
        Some(&DiffStats {
            additions: 120,
            deletions: 7
        })
    );
    assert_eq!(stats.len(), 1);
    let missing: Vec<u64> = storage
        .request_history_missing_stats()
        .expect("missing")
        .iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(missing, [2]);
}

/// A schema 13 database (no diff-size columns) gains them on open.
#[test]
fn test_session_request_history_migrates_a_v13_database() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/session_request_history/migrate_v13");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let path = dir.join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        storage
            .create_session("s", "/nonexistent/history")
            .expect("s");
        storage
            .set_session_request(&github("s", 1, "merged"))
            .expect("1");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(
                "ALTER TABLE session_request_history DROP COLUMN additions;
                 ALTER TABLE session_request_history DROP COLUMN deletions;
                 UPDATE settings SET value = '13' WHERE key = 'schema_version';",
            )
            .expect("rewind to a v13 schema");
    }

    let storage = Storage::open(&path).expect("migrate");

    let missing = storage
        .request_history_missing_stats()
        .expect("columns exist");
    assert_eq!(missing.len(), 1);
    storage
        .set_request_diff_stats("github.com", "acme/app", 1, 5, 2)
        .expect("stats");
    assert_eq!(storage.request_diff_stats().expect("stats").len(), 1);
}

/// An Auto-fix poll that closes a request drops its diff size, so the
/// backfill reads the final one; a poll that keeps it open leaves it.
#[test]
fn test_session_request_history_autofix_close_clears_diff_stats() {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/history")
        .expect("s");
    let bound = github("s", 1, "open");
    storage.set_session_request(&bound).expect("bind");
    assert!(storage.set_session_autofix("s", true).expect("autofix"));
    storage
        .set_request_diff_stats("github.com", "acme/app", 1, 120, 7)
        .expect("stats");

    assert!(
        storage
            .record_autofix_poll(&bound, "open", "MR 1", "abc")
            .expect("open poll")
    );
    assert_eq!(storage.request_diff_stats().expect("stats").len(), 1);

    assert!(
        storage
            .record_autofix_poll(&bound, "merged", "MR 1", "abc")
            .expect("merge poll")
    );
    assert!(storage.request_diff_stats().expect("stats").is_empty());
    let missing: Vec<u64> = storage
        .request_history_missing_stats()
        .expect("missing")
        .iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(missing, [1]);
}

/// Why a request cannot land is stored per request, shared across the
/// sessions that had it, and only the failing ones come back from
/// [`Storage::request_problems`].
#[test]
fn test_session_request_history_records_why_a_request_cannot_land() {
    use codemason_storage::RequestProblem;

    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/history")
        .expect("s");
    storage
        .create_session("t", "/nonexistent/history")
        .expect("t");
    storage
        .set_session_request(&github("s", 1, "open"))
        .expect("1");
    storage
        .set_session_request(&github("t", 1, "open"))
        .expect("1 again");

    // A request whose problem has not been read is not listed at all, so a
    // caller reads a missing key as clean.
    assert!(storage.request_problems().expect("problems").is_empty());

    let ci_failed = RequestProblem {
        conflict: false,
        ci_failed: true,
    };
    assert_eq!(
        storage
            .set_request_problems("github.com", "acme/app", 1, ci_failed)
            .expect("record"),
        2,
        "every session's row"
    );
    let problems = storage.request_problems().expect("problems");
    assert_eq!(
        problems
            .get(&("github.com".to_string(), "acme/app".to_string(), 1))
            .copied(),
        Some(ci_failed)
    );
    // The same value is not rewritten, so a poll that changes nothing does
    // not wake the sidebar.
    assert_eq!(
        storage
            .set_request_problems("github.com", "acme/app", 1, ci_failed)
            .expect("again"),
        0
    );

    // Both problems at once, then back to clean once the request is fixed.
    let both = RequestProblem {
        conflict: true,
        ci_failed: true,
    };
    assert_eq!(
        storage
            .set_request_problems("github.com", "acme/app", 1, both)
            .expect("both"),
        2
    );
    assert_eq!(storage.request_problems().expect("problems").len(), 1);
    assert_eq!(
        storage
            .set_request_problems("github.com", "acme/app", 1, RequestProblem::default())
            .expect("fixed"),
        2
    );
    assert!(
        storage.request_problems().expect("problems").is_empty(),
        "a fixed request is no longer listed"
    );
}

/// A database written before the problem columns existed gains them on open,
/// with every existing row reading as "no problem reported" rather than as a
/// failure.
#[test]
fn test_session_request_history_migrates_a_v14_database() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/session_request_history/migrate_v14");
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let path = dir.join("codemason.db");
    {
        let storage = Storage::open(&path).expect("open");
        storage
            .create_session("s", "/nonexistent/history")
            .expect("s");
        storage
            .set_session_request(&github("s", 1, "open"))
            .expect("1");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(
                "ALTER TABLE session_request_history DROP COLUMN ci_failed;
                 ALTER TABLE session_request_history DROP COLUMN merge_conflict;
                 UPDATE settings SET value = '14' WHERE key = 'schema_version';",
            )
            .expect("rewind to a v14 schema");
    }

    let storage = Storage::open(&path).expect("migrate");

    // The columns exist and read clean, so a row from before the feature is
    // not mistaken for a failing request.
    assert!(
        storage
            .request_problems()
            .expect("columns exist")
            .is_empty(),
        "a pre-existing row reports no problem"
    );
    storage
        .set_request_problems(
            "github.com",
            "acme/app",
            1,
            codemason_storage::RequestProblem {
                conflict: false,
                ci_failed: true,
            },
        )
        .expect("write");
    assert_eq!(storage.request_problems().expect("read").len(), 1);
}

#[test]
fn test_session_request_history_bindings_read_the_sessions_project() {
    // The Auto-fix panel sections its rows by project, so every binding
    // carries the name of the project its session belongs to.
    let alpha = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-storage-request-project")
        .join("alpha");
    let beta = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-storage-request-project")
        .join("beta");
    for dir in [&alpha, &beta] {
        std::fs::create_dir_all(dir.join(".git")).expect("create checkout");
    }
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("a", &alpha.display().to_string())
        .expect("a");
    storage
        .create_session("b", &beta.display().to_string())
        .expect("b");
    storage
        .set_session_request(&request("a", 1, "open"))
        .expect("a's request");
    storage
        .set_session_request(&request("b", 2, "open"))
        .expect("b's request");

    let bindings = storage.autofix_bindings().expect("bindings");
    assert_eq!(bindings.len(), 2);
    // Ordered by session id, so `a` comes first.
    assert_eq!(bindings[0].request.session_id, "a");
    assert_eq!(bindings[0].project_name, "alpha");
    assert_eq!(bindings[1].project_name, "beta");
    // The id comes along too: it, not the name, is what tells two projects
    // apart.
    assert!(!bindings[0].project_id.is_empty(), "the project id is read");
    assert_ne!(
        bindings[0].project_id, bindings[1].project_id,
        "two checkouts are two projects"
    );
}

#[test]
fn test_session_request_history_binding_without_a_session_has_no_project() {
    // A binding whose session row is gone (archived and pruned) still reads:
    // it lists, with no project rather than a missing row.
    let storage = Storage::open_in_memory().expect("storage");
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(
            "INSERT INTO session_requests \
             (session_id, forge, host, repo, number, title, web_url, head_branch, state, \
              updated_at) \
             VALUES ('gone', 'github', 'github.com', 'acme/app', 4, 'Fix', \
              'https://github.com/acme/app/pull/4', 'b4', 'open', '2026-05-05T10:00:00Z');",
        )
        .expect("insert an orphan binding");
    drop(guard);

    let bindings = storage.autofix_bindings().expect("bindings");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].project_name, "");
    assert_eq!(bindings[0].project_id, "", "no session, so no project id");
    assert_eq!(bindings[0].session_title, "");
}

#[test]
fn test_session_request_history_watched_bind_turns_autofix_on() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s", "/tmp/p").expect("session");
    // Bound before with Auto-fix off and a pause left over.
    storage
        .bind_session_request(&request("s", 1, "open"), false)
        .expect("first bind");
    storage.set_autofix_paused("s", true).expect("pause");

    let root = storage
        .bind_session_request_watched(&request("s", 2, "open"))
        .expect("watched bind");
    assert_eq!(root, "s");
    let state = storage.session_autofix("s").expect("read").expect("bound");
    assert!(state.enabled, "a watched bind turns Auto-fix on");
    assert!(!state.paused);
    assert_eq!(
        storage
            .session_request("s")
            .expect("read")
            .map(|r| r.number),
        Some(2)
    );
}

#[test]
fn test_session_request_history_default_on_applies_to_a_first_bind_only() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s", "/tmp/p").expect("session");
    storage
        .bind_session_request(&request("s", 1, "open"), true)
        .expect("first bind");
    assert!(
        storage
            .session_autofix("s")
            .expect("read")
            .expect("b")
            .enabled
    );
    storage.set_session_autofix("s", false).expect("off");
    storage
        .bind_session_request(&request("s", 2, "open"), true)
        .expect("rebind");
    assert!(
        !storage
            .session_autofix("s")
            .expect("read")
            .expect("b")
            .enabled,
        "a rebind keeps the user's off"
    );
}

#[test]
fn test_session_request_history_automerge_on_turns_autofix_on() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s", "/tmp/p").expect("session");
    assert!(
        !storage.set_session_automerge("s", true).expect("write"),
        "nothing to change on an unbound session"
    );
    storage
        .bind_session_request(&request("s", 1, "open"), false)
        .expect("bind");
    storage.set_autofix_paused("s", true).expect("pause");

    assert!(storage.set_session_automerge("s", true).expect("on"));
    let state = storage.session_autofix("s").expect("read").expect("bound");
    assert!(state.automerge);
    assert!(
        state.enabled,
        "auto-merge needs the watcher's ready verdict"
    );
    assert!(!state.paused);
    assert!(
        storage
            .autofix_bindings()
            .expect("bindings")
            .iter()
            .all(|b| b.state.automerge)
    );

    assert!(storage.set_session_automerge("s", false).expect("off"));
    let state = storage.session_autofix("s").expect("read").expect("bound");
    assert!(!state.automerge);
    assert!(state.enabled, "turning auto-merge off leaves Auto-fix on");
}

#[test]
fn test_session_request_history_conditional_clear_leaves_a_replacement_bound() {
    // The Auto-fix panel's Remove confirmation names a request the reader saw.
    // A background bind (`gh pr create` in a Bash call) can replace the binding
    // while the question is open, so the clear names the request it means to
    // remove: the check and the delete are one statement, and a binding that
    // moved on is left alone, with its events.
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session("s", "/nonexistent/conditional")
        .expect("s");
    storage
        .bind_session_request(&request("s", 1, "open"), true)
        .expect("bind 1");
    storage
        .record_autofix_wakeup(
            &request("s", 1, "open"),
            "0123456789abcdef",
            "review",
            &["note:501".to_string()],
            "x",
            codemason_storage::DedupScope::Ever,
        )
        .expect("record");

    // PR #2 replaces PR #1 behind the question's back.
    storage
        .bind_session_request(&request("s", 2, "open"), true)
        .expect("bind 2");

    assert!(
        !storage
            .clear_session_request_if("s", Some(("gitlab", "gitlab.example.com", "group/app", 1)))
            .expect("conditional clear"),
        "the request the dialog named is no longer bound"
    );
    let live = storage
        .session_request("s")
        .expect("read")
        .expect("the replacement stays bound");
    assert_eq!(live.number, 2, "the replacement is untouched");

    // The binding that did not move is removed, and takes its events with it.
    assert!(
        storage
            .clear_session_request_if("s", Some(("gitlab", "gitlab.example.com", "group/app", 2)))
            .expect("clear"),
        "the request the dialog named is removed"
    );
    assert!(
        storage.session_request("s").expect("read").is_none(),
        "and the session is unbound"
    );
    assert_eq!(
        storage
            .new_autofix_items(
                "s",
                "0123456789abcdef",
                "review",
                &["note:501".to_string()],
                codemason_storage::DedupScope::Ever,
            )
            .expect("read"),
        ["note:501".to_string()],
        "the removed binding's dedup history goes with it"
    );
}

/// Issue #78: a request opened from a session must show in that session's
/// sidebar count at once, not only after the next forge poll. Binding it
/// raises the branch's `pr_count` to the number of requests bound to the
/// session from that branch; it never lowers a larger polled count.
#[test]
fn test_session_request_history_bind_raises_branch_pr_count() {
    use codemason_storage::SessionCheckout;

    let storage = Storage::open_in_memory().expect("storage");
    let project = storage
        .ensure_project("/nonexistent/prcount")
        .expect("project");
    let checkout = SessionCheckout {
        branch: Some("b1".to_string()),
        worktree: None,
        pr_count: None,
    };
    for id in ["s", "t"] {
        storage
            .create_session_in_project(id, &project.id, "/nonexistent/prcount", &checkout)
            .expect("session");
    }
    let count = |id: &str| storage.session_checkouts().expect("all")[id].pr_count;

    storage
        .bind_session_request(&request("s", 1, "open"), false)
        .expect("bind");
    assert_eq!(count("s"), Some(1), "the binding session counts it");
    assert_eq!(count("t"), Some(1), "a session on the same branch too");

    // A request from another branch is not this branch's request.
    storage
        .bind_session_request(&request("s", 2, "open"), false)
        .expect("bind 2");
    assert_eq!(count("s"), Some(1));

    // A larger polled count is kept.
    storage
        .set_branch_pr_count(&project.id, "b1", Some(5))
        .expect("poll");
    storage
        .bind_session_request(&request("s", 1, "merged"), false)
        .expect("rebind");
    assert_eq!(count("s"), Some(5));
}

#[test]
fn test_a_request_keeps_its_target_branch() {
    let storage = Storage::open_in_memory().expect("storage");
    for session in ["s", "t"] {
        storage
            .create_session(session, "/nonexistent/history")
            .expect("session");
        storage
            .set_session_request(&github(session, 1, "open"))
            .expect("bind");
    }
    let key = ("github.com".to_string(), "acme/app".to_string(), 1);
    assert!(storage.request_bases().expect("bases").is_empty());

    let set = |base: &str| {
        storage
            .set_request_base("github.com", "acme/app", 1, base)
            .expect("set base")
    };
    assert_eq!(set("main"), 2, "every session's row");
    assert_eq!(
        storage.request_bases().expect("bases").get(&key),
        Some(&"main".to_string())
    );
    assert_eq!(set("main"), 0, "nothing changed");
    assert_eq!(set("release"), 2, "a retarget");
    assert_eq!(set(""), 0, "an unknown branch changes nothing");

    // Binding the same request again keeps the branch.
    storage
        .set_session_request(&github("s", 1, "open"))
        .expect("rebind");
    assert_eq!(
        storage.request_bases().expect("bases").get(&key),
        Some(&"release".to_string())
    );
}
