//! Tests for the `/research` run lifecycle in the TUI: a new run under a name
//! already tracked gets its own tracker and message, and a failed run ends its
//! tracker and leaves the `[wait]` status behind.

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::deck_progress::DeckTracker;
use codemason_app_core::research_progress::{
    ResearchProgress, SessionPhase, encode_cluster_progress_event,
};
use codemason_research::deck_progress::{DeckEvent, DeckStage};

#[path = "support/mod.rs"]
mod support;

/// The first text part of every assistant message in the window.
fn assistant_texts(app: &App) -> Vec<String> {
    app.session
        .messages
        .iter()
        .filter(|message| message.role == codemason_types::message::Role::Assistant)
        .filter_map(|message| message.parts.first())
        .filter_map(|part| match part {
            codemason_types::message::MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn app_with_session() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app
}

#[test]
fn test_second_run_with_same_name_gets_its_own_tracker_and_message() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "first topic"));
    app.begin_research_progress(ResearchProgress::new("item", "second topic"));

    let trackers: Vec<&ResearchProgress> = app
        .research_progress
        .iter()
        .filter(|p| p.name == "item")
        .collect();
    assert_eq!(trackers.len(), 1, "the superseded tracker is dropped");
    assert_eq!(trackers[0].topic, "second topic");

    let texts = assistant_texts(&app);
    let live = texts
        .iter()
        .filter(|t| t.lines().next() == Some("[research] Research Progress - `item`"))
        .count();
    let retired = texts
        .iter()
        .filter(|t| t.lines().next() == Some("[research] Research Progress - `item` (earlier run)"))
        .count();
    assert_eq!(live, 1, "one live message; window: {texts:?}");
    assert_eq!(
        retired, 1,
        "the earlier run stays visible; window: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("second topic")),
        "the live message tracks the new run: {texts:?}"
    );
}

#[tokio::test]
async fn test_failed_run_ends_tracker_and_leaves_the_status_line_alone() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "topic"));
    let status_before = app.status.clone();

    app.handle_event(Event::AgentNotice {
        session_id: "s1".to_string(),
        message: encode_cluster_progress_event(
            "item",
            "item",
            SessionPhase::Finalize,
            "error",
            "item failed: clarification cancelled",
        ),
    })
    .await;

    assert_eq!(
        app.status, status_before,
        "a run reports on its card, never the status line"
    );
    let tracker = app
        .research_progress
        .iter()
        .find(|p| p.name == "item")
        .expect("tracker");
    assert!(tracker.done, "a failed run is no longer running");
    assert!(tracker.web_phase_deadline.is_none());
    let card = assistant_texts(&app).join("\n");
    assert!(
        card.contains("clarification cancelled"),
        "the card carries the failure: {card}"
    );
}

#[test]
fn test_failed_deck_renders_failure_not_complete() {
    let mut tracker = DeckTracker::new();
    tracker.apply(&DeckEvent::started(DeckStage::Select, "looking up item"));
    tracker.fail("research item `x` not found");
    let rendered = tracker.render("x");
    assert!(rendered.contains("[err] Failed: research item `x` not found"));
    assert!(!rendered.contains("[ok] Complete"), "{rendered}");
}

#[tokio::test]
async fn test_continue_runs_and_reports_a_missing_item() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();
    let mut rx = app.event_bus.subscribe();

    app.execute_slash_command("/research continue ghost dig deeper")
        .await;
    assert!(
        app.research_progress.iter().any(|p| p.name == "ghost"),
        "the continue seeds the run's card"
    );
    assert!(
        !app.status.starts_with("[wait]"),
        "the run reports on its card, not the status line: {}",
        app.status
    );

    // The failure is reported in the run's card only: no text is streamed
    // into the transcript beside it.
    let mut stray_text = None;
    let mut failure_report = false;
    for _ in 0..100 {
        match tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv()).await {
            Ok(Ok(Event::TextDelta { text, .. })) => stray_text = Some(text),
            Ok(Ok(Event::AgentNotice { message, .. })) if message.contains("ghost failed:") => {
                failure_report = true;
                break;
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
        }
    }
    assert!(
        failure_report,
        "the run's tracker is ended by a failure report"
    );
    assert_eq!(stray_text, None, "the run writes outside its card");
}

#[test]
fn test_text_after_a_progress_message_starts_its_own_message() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("alpha", "topic"));
    app.append_assistant_text("From: /research create\n\n[ok] result for beta");
    // A refresh of the alpha run must not erase the text that followed it.
    app.refresh_research_progress_message("alpha");
    let texts = assistant_texts(&app);
    assert!(
        texts.iter().any(|t| t.contains("result for beta")),
        "the result survives the progress refresh: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.starts_with("[research] Research Progress") && t.contains("result for beta")),
        "the result is not inside the progress message: {texts:?}"
    );
}

#[tokio::test]
async fn test_second_run_for_a_live_name_is_refused() {
    let mut app = app_with_session();
    app.research_live_runs
        .lock()
        .expect("lock")
        .insert("busy".to_string());
    app.begin_research_progress(ResearchProgress::new("busy", "the live run"));

    app.execute_slash_command("/research update busy").await;

    // The refusal is a line on the live run's card, not a message of its own,
    // and the card is neither replaced nor ended.
    let texts = assistant_texts(&app);
    assert_eq!(texts.len(), 1, "only the live run's card: {texts:?}");
    assert!(
        texts[0].starts_with("[research] Research Progress - `busy`"),
        "{texts:?}"
    );
    assert!(
        texts[0].contains("a research run for `busy` is already in progress"),
        "{texts:?}"
    );
    let cards: Vec<&ResearchProgress> = app
        .research_progress
        .iter()
        .filter(|p| p.name == "busy")
        .collect();
    assert_eq!(
        cards.len(),
        1,
        "the refused command must not seed a tracker"
    );
    assert_eq!(cards[0].topic, "the live run", "the live card is kept");
    assert!(
        cards[0].is_running(),
        "the refusal must not end the live run"
    );
    assert!(!app.status.starts_with("[wait]"), "{}", app.status);
}

#[tokio::test]
async fn test_finished_run_frees_its_name() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();

    app.execute_slash_command("/research continue ghost").await;
    assert!(
        app.research_live_runs
            .lock()
            .expect("lock")
            .contains("ghost"),
        "the run holds its name while it runs"
    );
    // The item does not exist, so the run fails quickly and its task ends.
    let mut freed = false;
    for _ in 0..100 {
        if !app
            .research_live_runs
            .lock()
            .expect("lock")
            .contains("ghost")
        {
            freed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(freed, "the name is released when the run's task ends");
}

/// A run records the session that owns it, so a transcript can tell this run's
/// tracker from another session's run of the same name.
#[tokio::test]
async fn test_a_run_records_the_session_that_owns_it() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "item"));
    assert_eq!(item_tracker(&app).session_id.as_deref(), Some("s1"));

    // A run whose first notice arrives before its tracker was seeded belongs to
    // the same session, or its message could not be resolved back to it.
    let mut app = app_with_session();
    cluster_report(&mut app, SessionPhase::Setup, "done", "workspace ready").await;
    assert_eq!(item_tracker(&app).session_id.as_deref(), Some("s1"));
}

/// Publish one cluster-style progress report for run `item`.
async fn cluster_report(app: &mut App, phase: SessionPhase, status: &str, detail: &str) {
    app.handle_event(Event::AgentNotice {
        session_id: "s1".to_string(),
        message: encode_cluster_progress_event("item", "item", phase, status, detail),
    })
    .await;
}

/// The tracker of run `item`.
fn item_tracker(app: &App) -> &ResearchProgress {
    app.research_progress
        .iter()
        .find(|p| p.name == "item")
        .expect("tracker")
}

#[tokio::test]
async fn test_cluster_run_is_done_after_its_finalize_step() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "item").completing_at_finalize());
    let status_before = app.status.clone();

    cluster_report(
        &mut app,
        SessionPhase::Synthesize,
        "done",
        "LLM returned 9 bytes",
    )
    .await;
    cluster_report(
        &mut app,
        SessionPhase::Finalize,
        "started",
        "writing CONCEPTS.md...",
    )
    .await;
    assert!(item_tracker(&app).is_running(), "still writing");
    assert!(!item_tracker(&app).done);

    cluster_report(
        &mut app,
        SessionPhase::Finalize,
        "done",
        "wrote CONCEPTS.md (9 bytes)",
    )
    .await;
    let tracker = item_tracker(&app);
    assert!(tracker.done, "a cluster run ends at its finalize step");
    assert!(!tracker.is_running());
    assert_eq!(
        app.status, status_before,
        "the run's card reports it, never the status line"
    );
}

#[tokio::test]
async fn test_tier_done_does_not_end_a_session_run() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "topic"));

    // A session run reports its pipeline's "tier done" in the finalize phase
    // before the final source count.
    cluster_report(
        &mut app,
        SessionPhase::Finalize,
        "tier done",
        "pipeline complete: 5 completed, 0 skipped, 0 failed",
    )
    .await;
    let tracker = item_tracker(&app);
    assert!(!tracker.done, "the source count has not arrived yet");
    assert!(tracker.is_running());
    assert!(
        !app.status.contains("extraction complete"),
        "{}",
        app.status
    );
}

/// The launch count only ever grows: a run finishing must not decrement it.
///
/// [`App::execute_slash_command`] compares the count before and after a command
/// to know whether *that* command launched a run. A set of live run names cannot
/// stand in for it - a run ending during an unrelated command shrinks the set, so
/// the unrelated command would look like a launcher and lose its `Finished` log
/// entry and status-expiry setup.
#[tokio::test]
async fn test_a_finished_run_does_not_decrement_the_launch_count() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();
    assert_eq!(app.research_runs_launched(), 0);

    app.execute_slash_command("/research update ghost").await;
    assert_eq!(
        app.research_runs_launched(),
        1,
        "launching a run records the launch"
    );

    // The run's task ends - the item does not exist, so it fails quickly - and
    // frees its name.
    for _ in 0..100 {
        if app.research_live_runs.lock().expect("lock").is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        app.research_runs_launched(),
        1,
        "a finished run leaves the count alone, so a later command is not \
         mistaken for a launcher"
    );
}

/// A second command refused in one session never touches another session's
/// live run of the same name: the refusal gets a card in this session, and the
/// other session's card keeps its log out of this transcript.
#[tokio::test]
async fn test_refusal_does_not_touch_another_sessions_run() {
    let mut app = app_with_session();
    app.research_live_runs
        .lock()
        .expect("lock")
        .insert("shared".to_string());
    let mut other = ResearchProgress::new("shared", "session A's run");
    other.session_id = Some("session-a".to_string());
    app.research_progress.push(other);

    app.execute_slash_command("/research update shared").await;

    let theirs = app
        .research_progress
        .iter()
        .find(|p| p.session_id.as_deref() == Some("session-a"))
        .expect("session A's tracker is kept");
    assert!(theirs.notes.is_empty(), "session A's card is not modified");
    assert!(theirs.is_running(), "session A's run is not ended");
    let ours = app
        .research_progress
        .iter()
        .find(|p| p.name == "shared" && p.session_id.as_deref() == Some("s1"))
        .expect("the refusal has a card in this session");
    assert!(
        ours.notes.iter().any(|n| n.contains("already in progress")),
        "{:?}",
        ours.notes
    );
    let texts = assistant_texts(&app);
    assert!(
        !texts.iter().any(|t| t.contains("session A's run")),
        "session A's log must not be copied here: {texts:?}"
    );
}

/// The run that holds an item can be a scheduled one, which is in no session.
#[tokio::test]
async fn test_a_refusal_does_not_place_the_other_run_in_this_session() {
    let mut app = app_with_session();
    let root = app.cwd_path.join("research");
    let held = codemason_research::run_claim::ItemRunClaim::try_claim(&root, "scheduled-one");
    let _held = held.expect("claim");
    app.execute_slash_command("/research update scheduled-one")
        .await;
    let ours = app.research_progress.last().expect("the refusal's card");
    let notes = ours.notes.join("\n");
    assert!(notes.contains("already in progress"), "{notes}");
    assert!(!notes.contains("in this session"), "{notes}");
}

/// R-20: `/research cancel` stops the named live run through its handle, and
/// says so when no run of that name is in progress.
#[tokio::test]
async fn test_research_cancel_command_stops_the_named_run() {
    let mut app = app_with_session();
    let cancel = codemason_research::RunCancel::new();
    app.research_cancels
        .lock()
        .expect("lock")
        .insert("item".to_string(), cancel.clone());

    app.execute_slash_command("/research cancel item").await;
    assert!(cancel.is_cancelled(), "the run's handle was cancelled");

    app.execute_slash_command("/research cancel other").await;
    let texts = assistant_texts(&app).join("\n");
    assert!(
        texts.contains("No research run for `other` is in progress"),
        "{texts}"
    );
}

/// R-20: a cancelled run's card is closed without a failure.
#[tokio::test]
async fn test_cancelled_run_ends_its_tracker_without_failing() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "topic"));
    cluster_report(
        &mut app,
        SessionPhase::Finalize,
        "skipped",
        "item cancelled; sources gathered so far are kept",
    )
    .await;

    let tracker = item_tracker(&app);
    assert!(tracker.done, "a cancelled run is no longer running");
    let card = assistant_texts(&app).join("\n");
    assert!(card.contains("item cancelled"), "{card}");
    assert!(
        !card.contains("failed"),
        "a cancel is not a failure: {card}"
    );
}

/// R-20: the ribbon's Research > Cancel stops this session's newest running
/// run, and leaves a finished one alone.
#[tokio::test]
async fn test_cancel_latest_research_run_stops_the_newest_running_run() {
    let mut app = app_with_session();
    let mut older = ResearchProgress::new("older", "topic");
    older.session_id = Some("s1".to_string());
    app.research_progress.push(older);
    let mut newest = ResearchProgress::new("newest", "topic");
    newest.session_id = Some("s1".to_string());
    app.research_progress.push(newest);
    let mut finished = ResearchProgress::new("finished", "topic");
    finished.session_id = Some("s1".to_string());
    finished.fail();
    app.research_progress.push(finished);
    let handles: Vec<_> = ["older", "newest", "finished"]
        .iter()
        .map(|name| {
            let cancel = codemason_research::RunCancel::new();
            app.research_cancels
                .lock()
                .expect("lock")
                .insert((*name).to_string(), cancel.clone());
            cancel
        })
        .collect();

    assert!(app.cancel_latest_research_run());
    let cancelled: Vec<bool> = handles.iter().map(|c| c.is_cancelled()).collect();
    assert_eq!(cancelled, [false, true, false]);
}

/// R-20 review: stopping a run while its clarifying question waits settles
/// the question, ends the run as cancelled and frees its name.
#[tokio::test]
async fn test_cancel_during_clarification_ends_the_run() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();
    let mut rx = app.event_bus.subscribe();

    app.execute_slash_command("/research create vague rust --clarify")
        .await;
    let mut asked = None;
    for _ in 0..100 {
        match tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv()).await {
            Ok(Ok(Event::QuestionRequested { request_id, .. })) => {
                asked = Some(request_id);
                break;
            }
            Ok(Ok(Event::AgentNotice { message, .. })) if message.contains("vague failed:") => {
                panic!("the run failed before asking: {message}");
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
        }
    }
    let asked = asked.expect("the run asks its clarifying question");

    assert!(app.cancel_research_run("vague"));
    let mut settled = false;
    let mut cancelled = false;
    for _ in 0..100 {
        match tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv()).await {
            Ok(Ok(Event::QuestionAnswered { request_id, .. })) if request_id == asked => {
                settled = true;
            }
            Ok(Ok(Event::AgentNotice { message, .. })) if message.contains("vague cancelled") => {
                cancelled = true;
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
        }
        if settled && cancelled && app.research_live_runs.lock().expect("lock").is_empty() {
            break;
        }
    }
    assert!(settled, "the pending question is settled");
    assert!(cancelled, "the card ends as cancelled");
    assert!(
        app.research_live_runs.lock().expect("lock").is_empty(),
        "the run's name is freed"
    );
}

/// R-20 review: a cancelled deck run stops running and says Cancelled, not
/// Complete.
#[tokio::test]
async fn test_cancelled_deck_run_stops_and_reads_cancelled() {
    let mut app = app_with_session();
    let mut seeded = ResearchProgress::new("item", "item");
    seeded.deck = Some(DeckTracker::new());
    app.begin_research_progress(seeded);
    cluster_report(
        &mut app,
        SessionPhase::Finalize,
        "skipped",
        "item cancelled",
    )
    .await;

    let tracker = item_tracker(&app);
    assert!(!tracker.is_running(), "the deck card stops spinning");
    let deck = tracker.deck.as_ref().expect("deck");
    assert!(deck.cancelled);
    let rendered = deck.render("item");
    assert!(rendered.contains("Cancelled"), "{rendered}");
    assert!(!rendered.contains("Complete"), "{rendered}");
}

/// R-24: a burst of per-page and per-file events is counted, and rewrites
/// the run's message a handful of times rather than once per event; the
/// next phase still reaches the message at once.
#[tokio::test]
async fn test_research_progress_refresh_is_throttled() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "item"));
    let before = item_tracker(&app).message_refreshes;
    for i in 0..250 {
        cluster_report(
            &mut app,
            SessionPhase::Web,
            "captured",
            &format!("captured https://example.com/{i} - page {i}"),
        )
        .await;
        cluster_report(
            &mut app,
            SessionPhase::Local,
            "captured",
            &format!("captured src/file{i}.rs (score 3)"),
        )
        .await;
    }
    let tracker = item_tracker(&app);
    assert_eq!(tracker.fetched_count, 250);
    assert_eq!(tracker.local_count, 250);
    assert!(
        tracker.steps.len() < 10,
        "per-file events are counted, not logged: {} steps",
        tracker.steps.len()
    );
    let burst = tracker.message_refreshes - before;
    assert!(burst <= 20, "500 events rewrote the message {burst} times");

    cluster_report(
        &mut app,
        SessionPhase::Synthesize,
        "started",
        "synthesising",
    )
    .await;
    let message = app
        .session
        .messages
        .iter()
        .rev()
        .find_map(|m| match m.parts.first() {
            Some(codemason_agent::message::MessagePart::Text { text })
                if text.contains("Research Progress") =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("the run's message");
    assert!(message.contains("synthesising"), "{message}");
    assert!(message.contains("250 file(s)"), "{message}");
}

/// The run's progress message text.
fn progress_message(app: &App) -> String {
    app.session
        .messages
        .iter()
        .rev()
        .find_map(|m| match m.parts.first() {
            Some(codemason_agent::message::MessagePart::Text { text })
                if text.contains("Research Progress") =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("the run's message")
}

/// R-24 review: a counter update the throttle held back reaches the message
/// once the interval passes, without waiting for another event.
#[tokio::test]
async fn test_research_progress_held_update_is_flushed() {
    let mut app = app_with_session();
    app.begin_research_progress(ResearchProgress::new("item", "item"));
    cluster_report(
        &mut app,
        SessionPhase::Web,
        "captured",
        "captured https://a.example - A",
    )
    .await;
    cluster_report(
        &mut app,
        SessionPhase::Web,
        "captured",
        "captured https://b.example - B",
    )
    .await;
    assert!(
        !progress_message(&app).contains("2 fetched"),
        "the second capture was held back"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    app.flush_research_progress();
    let message = progress_message(&app);
    assert!(message.contains("2 fetched"), "{message}");
    assert!(!item_tracker(&app).refresh_pending);
}

/// The first run notice that reports `name` failed.
async fn failure_notice(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    name: &str,
) -> Option<String> {
    let marker = format!("{name} failed:");
    for _ in 0..100 {
        if let Ok(Ok(Event::AgentNotice { message, .. })) =
            tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv()).await
            && message.contains(&marker)
        {
            return Some(message);
        }
    }
    None
}

/// A comparison without a model must not run as a report, and `continue` on
/// such an item points to `update`.
#[tokio::test]
async fn test_compare_create_needs_a_model_and_continue_points_to_update() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();
    app.session.agent_info.model = None;
    let mut rx = app.event_bus.subscribe();

    app.execute_slash_command("/research create suvs small SUVs --type compare")
        .await;
    let notice = failure_notice(&mut rx, "suvs").await.expect("run fails");
    assert!(notice.contains("needs a model"), "{notice}");
    assert!(!dir.path().join("research").join("suvs").exists());

    let manager = codemason_research::ResearchManager::new(dir.path().join("research"));
    manager.create("cars", "t", "t").await.expect("create");
    let report = std::fs::read_dir(dir.path().join("research").join("cars"))
        .expect("item dir")
        .map(|e| e.expect("entry").path())
        .find(|p| {
            let name = p.file_name().expect("file name").to_string_lossy();
            name.starts_with("RESEARCH-") && name.ends_with(".md")
        })
        .expect("report");
    let text = std::fs::read_to_string(&report).expect("read");
    std::fs::write(&report, text.replacen("---\n", "---\ntype: compare\n", 1)).expect("write");

    app.execute_slash_command("/research continue cars").await;
    let notice = failure_notice(&mut rx, "cars").await.expect("run fails");
    assert!(notice.contains("/research update cars"), "{notice}");
}

/// `--type track` is settled from the item on disk, and the other types are not
/// taken.
#[tokio::test]
async fn test_update_with_type_track_turns_only_a_finished_report() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = app_with_session();
    app.cwd_path = dir.path().to_path_buf();
    app.session.agent_info.model = None;
    let mut rx = app.event_bus.subscribe();
    let root = dir.path().join("research");
    let manager = codemason_research::ResearchManager::new(&root);
    let item_of = |kind: &str, status: &str| {
        format!(
            "---\nname: cars\ntitle: \"Cars\"\ntopic: \"New cars\"\n{kind}status: {status}\n\
             created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
             invocation: \"/research create cars cars --tier full\"\n---\n\n# Cars\n"
        )
    };
    manager
        .create("cars", "Cars", "New cars")
        .await
        .expect("create");
    for entry in std::fs::read_dir(root.join("cars")).expect("item dir") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            std::fs::remove_file(path).expect("remove");
        }
    }
    let report = root.join("cars").join("RESEARCH-2026-12-01.md");

    for (kind, status, line, expected) in [
        ("", "draft", "--type track", "is not finished"),
        (
            "type: compare\n",
            "complete",
            "--type track",
            "only a report",
        ),
        // It is taken on as a tracker, which needs a model.
        (
            "",
            "complete",
            "--type track --property price",
            "needs a model",
        ),
    ] {
        let text = item_of(kind, status);
        // In a later clock tick than the text before. An item is read again only when
        // its file time changed, and the clock of Windows ticks about every 16 ms.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        std::fs::write(&report, &text).expect("write");
        app.execute_slash_command(&format!("/research update cars {line}"))
            .await;
        let notice = failure_notice(&mut rx, "cars").await.expect("run fails");
        assert!(notice.contains(expected), "{line}: {notice}");
        assert_eq!(std::fs::read_to_string(&report).expect("read"), text);
    }

    let before = app.research_progress.len();
    app.execute_slash_command("/research update cars --type compare")
        .await;
    assert_eq!(app.research_progress.len(), before, "no run was started");
}
