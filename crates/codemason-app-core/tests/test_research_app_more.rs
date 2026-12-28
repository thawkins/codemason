//! Additional `/research` coverage reachable through the PUBLIC
//! `execute_slash_command` entry point.
//!
//! The `/research` dispatch lives in the `pub(crate)` `App::handle_research_command`
//! (`src/app/research.rs`), so it is only reachable via the slash command. These
//! tests exercise the subcommands and validation arms the existing
//! `test_widgets_and_events_extra.rs` / `test_research_cluster.rs` suites do not
//! cover: `resume`, `export`, `import`, `config`, `update`, `unknown`, the
//! `cluster` no-model / invalid-name guards, and the list/open/search/show/archive
//! synchronous status lines against a populated store.
//!
//! Tests only - no production logic is touched.

use codemason_app_core::app::App;
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

fn app_with_session(session: &str) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(session.to_string());
    app
}

fn joined_text(app: &App) -> String {
    app.session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            codemason_agent::message::MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = crate::test_temp_root().join(format!(
        "codemason-tui-research-more-{}-{}-{}",
        std::process::id(),
        tag,
        n
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// ---------------------------------------------------------------------------
// Removed stubs (R-21)
// ---------------------------------------------------------------------------

/// `export` and `import` were stubs; they are unknown commands until they
/// exist, rather than commands that say they do nothing. `export` now exists
/// (gap G2), so it is a known verb; `import` is still unknown.
#[tokio::test]
async fn research_export_and_import_are_unknown() {
    let mut app = app_with_session("s1");
    app.execute_slash_command("/research import some/path.json")
        .await;
    let text = joined_text(&app);
    assert!(text.contains("unknown subcommand"), "import: {text}");

    let mut app = app_with_session("s1");
    app.execute_slash_command("/research export topic-a --format odt")
        .await;
    let text = joined_text(&app);
    assert!(!text.contains("unknown subcommand"), "export: {text}");
    assert!(text.contains("--format odt"), "export: {text}");
}

/// `--update` reaches the exporter: a report has no newsletter to export.
#[tokio::test]
async fn research_export_update_asks_for_the_newsletter() {
    let dir = temp_dir("export-update");
    let item = dir.join("research/topic-a");
    std::fs::create_dir_all(&item).expect("item dir");
    std::fs::write(
        item.join("RESEARCH-2026-12-22.md"),
        "---\nname: topic-a\ntitle: A\ntopic: A\nstatus: complete\n\
         created: 2026-12-22T09:00:00Z\nmodified: 2026-12-22T09:00:00Z\n---\n\n# A\n",
    )
    .expect("report");
    let mut app = app_with_session("s1");
    app.cwd_path = dir.clone();
    app.session.directory = dir.clone();
    let mut bus = app.event_bus.clone().subscribe();
    app.execute_slash_command("/research export topic-a --update --format html")
        .await;
    let said = report_of(&mut bus, "export").await;
    assert!(said.contains("has no newsletter"), "{said}");
    assert!(!item.join("export").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn research_config_describes_defaults_source() {
    let mut app = app_with_session("s1");
    app.execute_slash_command("/research config").await;
    let text = joined_text(&app);
    assert!(text.contains("codemason.json"), "got: {text}");
}

// ---------------------------------------------------------------------------
// Unknown / invalid grammar
// ---------------------------------------------------------------------------

#[tokio::test]
async fn research_unknown_subcommand_reports_error() {
    let mut app = app_with_session("s1");
    app.execute_slash_command("/research bogus-verb").await;
    let text = joined_text(&app);
    assert!(text.contains("unknown subcommand"), "got: {text}");
    assert!(text.contains("bogus-verb"), "got: {text}");
}

#[tokio::test]
async fn research_invalid_flag_reports_error() {
    let mut app = app_with_session("s1");
    app.execute_slash_command("/research create mytopic topic --iterations notanumber")
        .await;
    // The refusal is the run's own card, ended as failed with the reason.
    let text = joined_text(&app);
    assert!(
        text.contains("[research] Research Progress - `mytopic`"),
        "got: {text}"
    );
    assert!(text.contains("expected an integer"), "got: {text}");
    assert!(
        app.research_progress
            .iter()
            .any(|p| p.name == "mytopic" && !p.is_running()),
        "the refusal card is ended"
    );
}

// ---------------------------------------------------------------------------
// cluster validation guards
// ---------------------------------------------------------------------------

#[tokio::test]
async fn research_cluster_invalid_name_is_refused() {
    let mut app = app_with_session("s1");
    app.execute_slash_command("/research cluster Bad_Name")
        .await;
    assert_eq!(app.status, status_text::RESEARCH_CLUSTER_INVALID_NAME);
    assert!(joined_text(&app).contains("invalid research name"));
}

#[tokio::test]
async fn research_cluster_without_a_selected_model_is_refused() {
    let dir = temp_dir("cluster-no-model");
    let sources = dir.join("research/kilo/sources");
    std::fs::create_dir_all(&sources).expect("create sources dir");
    std::fs::write(sources.join("web-01.md"), "body").expect("write source");

    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.session.selected_model = None;
    app.execute_slash_command("/research cluster kilo").await;
    assert_eq!(
        app.status,
        status_text::research_cluster_refused("kilo", "no model selected"),
        "got: {}",
        app.status
    );
}

#[tokio::test]
async fn research_cluster_missing_folder_is_refused() {
    let dir = temp_dir("cluster-missing");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.execute_slash_command("/research cluster nofolder")
        .await;
    assert_eq!(
        app.status,
        status_text::research_cluster_refused("nofolder", "folder missing")
    );
}

// ---------------------------------------------------------------------------
// update - progress tracking, no status line
// ---------------------------------------------------------------------------

#[tokio::test]
async fn research_update_seeds_progress_without_touching_the_status_line() {
    let dir = temp_dir("update");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    let status_before = app.status.clone();
    app.execute_slash_command("/research update topic-x").await;

    assert!(
        app.research_progress.iter().any(|p| p.name == "topic-x"),
        "the update seeds a progress tracker"
    );
    assert_eq!(
        app.status, status_before,
        "the run's card reports it, never the status line"
    );
}

// ---------------------------------------------------------------------------
// delete --yes drives the async path
// ---------------------------------------------------------------------------

#[tokio::test]
async fn research_delete_with_yes_sets_deleting_status() {
    let dir = temp_dir("delete-yes");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.execute_slash_command("/research delete topic-a --yes")
        .await;
    assert!(
        app.status.contains("deleting 'topic-a'"),
        "got: {}",
        app.status
    );
}

/// R-09: deleting an item whose run is still live would pull its directory
/// out from under the run, so the delete is refused.
#[tokio::test]
async fn research_delete_refuses_a_live_run() {
    let dir = temp_dir("delete-live");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.research_live_runs
        .lock()
        .unwrap()
        .insert("topic-a".to_string());
    app.execute_slash_command("/research delete topic-a --yes")
        .await;
    assert!(
        !app.status.contains("deleting"),
        "a live run must not be deleted; got: {}",
        app.status
    );
    assert!(
        app.status.contains("running"),
        "the status names the live run; got: {}",
        app.status
    );
}

// ---------------------------------------------------------------------------
// list / open / search / show / archive status lines with a store root
// ---------------------------------------------------------------------------

#[tokio::test]
async fn research_subcommands_with_all_flag_set_status_line() {
    let dir = temp_dir("all-flag");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;

    app.execute_slash_command("/research list --all").await;
    assert!(
        app.status.contains("including archived"),
        "got: {}",
        app.status
    );

    app.execute_slash_command("/research show topic-a").await;
    assert!(app.status.contains("showing"), "got: {}", app.status);
}

/// R-10: trackers are app-wide but each belongs to one session. Starting a
/// same-named run in session `s1` must leave session `s2`'s live tracker
/// alone instead of retiring it by name.
#[tokio::test]
async fn begin_research_progress_keeps_another_sessions_same_named_run() {
    let mut app = app_with_session("s1");
    let mut other = codemason_app_core::research_progress::ResearchProgress::new("notes", "topic");
    other.session_id = Some("s2".to_string());
    app.research_progress.push(other);

    app.begin_research_progress(
        codemason_app_core::research_progress::ResearchProgress::new("notes", "topic"),
    );

    let owners: Vec<Option<&str>> = app
        .research_progress
        .iter()
        .filter(|p| p.name == "notes")
        .map(|p| p.session_id.as_deref())
        .collect();
    assert!(
        owners.contains(&Some("s2")),
        "s2's tracker must survive; got {owners:?}"
    );
    assert!(
        owners.contains(&Some("s1")),
        "s1's tracker is added; got {owners:?}"
    );
}

/// R-10b: a create with no topic, URL or file has nothing to research. The
/// CLI already refused it; the slash command (and the GUI dialog, which
/// dispatches through it) must refuse it too instead of starting a run. The
/// refusal is the run's own card, ended as failed, like other refusals.
#[tokio::test]
async fn research_create_without_topic_or_seed_is_refused() {
    let dir = temp_dir("create-empty");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.execute_slash_command("/research create empty-topic")
        .await;
    assert!(
        !app.research_progress
            .iter()
            .any(|p| p.name == "empty-topic" && p.is_running()),
        "no run may start without a topic"
    );
    assert!(
        joined_text(&app).contains("needs a topic"),
        "the refusal says what is missing; got: {}",
        joined_text(&app)
    );
}

/// Wait for the `/research <verb>` query's report on the bus.
async fn report_of(
    bus: &mut tokio::sync::broadcast::Receiver<codemason_agent::event::Event>,
    verb: &str,
) -> String {
    let prefix = format!("From: /research {verb}");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, bus.recv()).await {
            Ok(Ok(codemason_agent::event::Event::ReportBlock { text, .. }))
                if text.starts_with(&prefix) =>
            {
                return text;
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => panic!("event bus closed: {e}"),
            Err(elapsed) => panic!("no `/research {verb}` report within 10s: {elapsed}"),
        }
    }
}

/// R-18: `/research list` is a read; it must not write `INDEX.md` or
/// `.index.json`. `/research reindex` is the explicit rebuild.
#[tokio::test]
async fn research_list_is_read_only_and_reindex_rebuilds() {
    let dir = temp_dir("list-read-only");
    let research = dir.join("research");
    let item = research.join("alpha");
    std::fs::create_dir_all(&item).unwrap();
    std::fs::write(
        item.join("RESEARCH.md"),
        "---\nname: alpha\ntitle: Alpha\ntopic: Alpha\nstatus: complete\n\
         created: 2025-01-01T00:00:00Z\nmodified: 2025-01-01T00:00:00Z\n---\n\nBody.\n",
    )
    .unwrap();
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    let mut bus = app.event_bus.subscribe();

    app.execute_slash_command("/research list").await;
    let report = report_of(&mut bus, "list").await;
    assert!(report.contains("alpha"), "got: {report}");
    assert!(!research.join("INDEX.md").exists(), "list wrote INDEX.md");
    assert!(
        !research.join(".index.json").exists(),
        "list wrote .index.json"
    );

    app.execute_slash_command("/research reindex").await;
    report_of(&mut bus, "reindex").await;
    let index = std::fs::read_to_string(research.join("INDEX.md")).unwrap();
    assert!(index.contains("alpha"), "got: {index}");
}

/// R-23: starting runs under many names keeps at most 16 finished trackers,
/// dropping the oldest, and never drops a running one.
#[tokio::test]
async fn begin_research_progress_prunes_old_finished_trackers() {
    use codemason_app_core::research_progress::ResearchProgress;
    let mut app = app_with_session("s1");
    let mut running = ResearchProgress::new("still-running", "topic");
    running.session_id = Some("s1".to_string());
    app.research_progress.push(running);
    for i in 0..30 {
        app.begin_research_progress(ResearchProgress::new(format!("run-{i:02}"), "topic"));
        if let Some(last) = app.research_progress.last_mut() {
            last.fail();
        }
    }
    app.begin_research_progress(ResearchProgress::new("latest", "topic"));

    let finished: Vec<&str> = app
        .research_progress
        .iter()
        .filter(|p| p.done)
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(finished.len(), 16);
    assert_eq!(
        finished.first(),
        Some(&"run-14"),
        "the oldest finished go first"
    );
    assert!(
        app.research_progress
            .iter()
            .any(|p| p.name == "still-running")
    );
    assert!(app.research_progress.iter().any(|p| p.name == "latest"));
}

/// R-23 review: runs that start together and then finish are pruned when they
/// finish, and a completed deck run counts as finished.
#[tokio::test]
async fn finished_deck_runs_are_pruned_when_they_end() {
    use codemason_app_core::deck_progress::{DeckTracker, DecodedDeckProgress};
    use codemason_app_core::research_progress::ResearchProgress;
    use codemason_research::deck_progress::{DeckStage, DeckStepStatus};
    let mut app = app_with_session("s1");
    for i in 0..30 {
        let mut progress = ResearchProgress::new(format!("deck-{i:02}"), "topic");
        progress.deck = Some(DeckTracker::new());
        app.begin_research_progress(progress);
    }
    for i in 0..30 {
        app.apply_deck_progress(DecodedDeckProgress {
            name: format!("deck-{i:02}"),
            stage: DeckStage::Export,
            status: DeckStepStatus::Done,
            detail: "written".to_string(),
            completed: 0,
            total: None,
        });
    }
    assert_eq!(app.research_progress.len(), 16);
    assert!(app.research_progress.iter().all(|p| !p.is_running()));
    assert_eq!(
        app.research_progress.first().map(|p| p.name.as_str()),
        Some("deck-14"),
        "the oldest finished go first"
    );
}

/// PR #242 review: a deck the List found but that cannot be read any more is
/// reported in the session's transcript rather than only logged.
#[tokio::test]
async fn research_open_deck_that_cannot_be_read_reports_the_error() {
    let mut app = app_with_session("deck-read");
    let mut bus = app.event_bus.clone().subscribe();
    let missing = temp_dir("deck-read-missing").join("DECK-2025-01-01.md");
    app.research_open_deck_from_menu("gone", &missing);
    let report = report_of(&mut bus, "open").await;
    assert!(
        report.contains("**Error:** failed to read the deck"),
        "the failure is reported; got: {report}"
    );
}

/// The View changes action opens a tracker's newsletter, whose frontmatter is
/// not for reading.
#[tokio::test]
async fn research_opened_newsletter_shows_no_frontmatter() {
    let dir = temp_dir("open-newsletter");
    let path = dir.join("UPDATE-2026-12-22.md");
    let text = "---\nedition: 2026-12-22\ncounts: 1 added\n---\n\n# News\n\nText.\n";
    std::fs::write(&path, text).expect("newsletter");
    let mut app = app_with_session("s1");
    let mut bus = app.event_bus.clone().subscribe();
    app.research_open_deck_from_menu("topic-a", &path);
    let wait = std::time::Duration::from_secs(20);
    let shown = tokio::time::timeout(wait, async {
        loop {
            if let codemason_types::event::Event::OpenResearchView { markdown, .. } =
                bus.recv().await.expect("an event")
            {
                break markdown;
            }
        }
    });
    assert_eq!(shown.await.expect("it opens"), "# News\n\nText.\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// PR 244 review: a second create of a name whose run is live (its directory
/// already made) says the run is in progress, not that the name exists.
#[tokio::test]
async fn research_create_while_running_says_already_running() {
    let dir = temp_dir("create-live");
    std::fs::create_dir_all(dir.join("research/lima/sources")).expect("create item dir");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.research_live_runs
        .lock()
        .expect("live runs")
        .insert("lima".to_string());
    app.execute_slash_command("/research create lima rust async")
        .await;
    assert_eq!(app.status, status_text::research_already_running("lima"));
}

/// PR 244 review: the refusal of an existing name says how to re-run or
/// remove the item.
#[tokio::test]
async fn research_create_existing_name_names_continue_and_delete() {
    let dir = temp_dir("create-exists-hint");
    std::fs::create_dir_all(dir.join("research/mike/sources")).expect("create item dir");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.execute_slash_command("/research create mike rust async")
        .await;
    let text = joined_text(&app);
    assert!(text.contains("/research update mike"), "got: {text}");
    assert!(text.contains("/research delete mike"), "got: {text}");
}

/// R-49: creating a name already on disk is refused before the run is
/// claimed or logged, instead of failing inside the spawned run.
#[tokio::test]
async fn research_create_existing_name_is_refused_before_the_run() {
    let dir = temp_dir("create-exists");
    std::fs::create_dir_all(dir.join("research/kilo/sources")).expect("create item dir");
    let mut app = app_with_session("s1");
    app.cwd_path = dir;
    app.execute_slash_command("/research create kilo rust async")
        .await;
    assert_eq!(app.status, status_text::RESEARCH_NAME_EXISTS);
    let text = joined_text(&app);
    assert!(text.contains("already exists"), "got: {text}");
    assert!(
        app.research_progress
            .iter()
            .all(|p| p.name != "kilo" || !p.is_running()),
        "no run of kilo is left running"
    );
}
