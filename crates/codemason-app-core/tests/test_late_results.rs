//! A result that arrives after the person selected another session, or closed
//! the one that asked, goes to the session it was started for and never to
//! the selected one (`app/late_results.rs`).
//!
//! Every job is delivered through the field or the event its background task
//! fills, so no test needs a network. The start-up reports are in
//! `test_startup_services.rs`, next to the scratch project they need.

use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::{
    self, App, ConnectorCatalogueInstallResult, DeviceFlowKind, GithubLogin, LogLevel,
    PluginStoreInstallResult, ProviderSetupStep, SessionView, StoreProbeReport, WebsearchReport,
};
use codemason_plugins::StoreKind;
use codemason_storage::SessionKind;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;

/// The text every job of this file reports.
const REPORT: &str = "late-result-marker";

/// An app with sessions A and B, both stored; A is selected. Boxed, because
/// the futures of these tests would be large with an [`App`] inside.
async fn app_in_a() -> (Box<App>, String, String) {
    let mut app = Box::new(support::make_app());
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("session B");
    let a = app
        .background
        .iter()
        .next()
        .and_then(|view| view.session_id.clone())
        .expect("session A");
    app.switch_to_session(&a).expect("select A");
    (app, a, b)
}

/// Concatenated text of every message in a view.
fn transcript(view: &SessionView) -> String {
    view.messages
        .iter()
        .map(|message| message.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The parked view with id `id`.
fn parked<'a>(app: &'a App, id: &str) -> &'a SessionView {
    app.background
        .iter()
        .find(|view| view.session_id.as_deref() == Some(id))
        .expect("the session is parked")
}

fn logged(app: &App, text: &str) -> usize {
    app.log_entries
        .iter()
        .filter(|entry| entry.message.contains(text))
        .count()
}

/// Run `start` in A and `deliver` after B was selected, once with A parked and
/// once with A closed.
///
/// `start` records what the command records when it starts in the selected
/// session; `deliver` hands the finished result over.
async fn lands_in_its_session(
    start: impl Fn(&mut App, &str),
    deliver: impl AsyncFn(&mut App, &str),
) {
    // A is parked: the text is in A, which is marked unread, and not in B.
    let (mut app, a, b) = app_in_a().await;
    start(&mut app, &a);
    app.switch_to_session(&b).expect("select B");
    app.slash_menu = Some(codemason_app_core::app::SlashMenuState {
        matches: Vec::new(),
        selected: 0,
        filter: "he".to_string(),
    });
    let (cwd, before) = (app.cwd_path.clone(), transcript(&app.session));
    deliver(&mut app, &a).await;
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(transcript(&app.session), before, "parked: B is unchanged");
    let in_a = transcript(parked(&app, &a));
    assert_eq!(in_a.matches(REPORT).count(), 1, "parked: in A once: {in_a}");
    assert!(parked(&app, &a).unread, "parked: A is marked unread");
    assert!(app.slash_menu.is_some(), "the open menu of B stays");
    assert_eq!(app.cwd_path, cwd);

    // A is closed: B is unchanged, the log has it, and A shows it once.
    let (mut app, a, b) = app_in_a().await;
    start(&mut app, &a);
    app.close_focused_session().expect("close A");
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    let (before, lines) = (transcript(&app.session), app.log_entries.len());
    deliver(&mut app, &a).await;
    assert_eq!(transcript(&app.session), before, "closed: B is unchanged");
    assert_eq!(app.log_entries.len(), lines + 1, "closed: one log line");
    assert!(app.background.is_empty(), "closed: A is not opened");
    assert_eq!(logged(&app, REPORT), 1, "closed: the log has it once");
    app.switch_to_session(&a).expect("open A again");
    let in_a = transcript(&app.session);
    assert_eq!(in_a.matches(REPORT).count(), 1, "closed: in A once: {in_a}");
}

#[tokio::test]
async fn new_reports_to_its_session() {
    lands_in_its_session(
        |app, a| {
            app.newproj_running = true;
            app.newproj_origin_session = Some(a.to_string());
            app.newproj_progress_slug = Some("Scaffolding 'demo'...".to_string());
        },
        async |app, _| {
            app.newproj_progress
                .lock()
                .expect("progress")
                .push("[ ok ] a step".to_string());
            app.poll_newproj_result();
            assert_eq!(logged(app, "a step"), 0, "progress is not logged");
            *app.newproj_result.lock().expect("result") =
                Some(Ok((REPORT.to_string(), String::new())));
            app.poll_newproj_result();
            assert_eq!(app.status, "new: scaffolded", "the status line is final");
        },
    )
    .await;
}

#[tokio::test]
async fn govcreate_reports_to_its_session() {
    use codemason_tools_extended::archdoc::{GovCreateOutcome, GovCreateRunReport};
    lands_in_its_session(
        |app, a| {
            app.govcreate_running = true;
            app.govcreate_origin_session = Some(a.to_string());
            app.govcreate_progress_slug = Some("Govcreate 'demo'...".to_string());
        },
        async |app, _| {
            app.govcreate_progress
                .lock()
                .expect("progress")
                .push("[ .. ] guard".to_string());
            *app.govcreate_result.lock().expect("result") = Some(GovCreateRunReport {
                completed: Vec::new(),
                outcome: GovCreateOutcome::StageFailed {
                    stage: "extract",
                    cause: REPORT.to_string(),
                },
            });
            app.poll_govcreate_result();
            assert_eq!(logged(app, "[ .. ] guard"), 0, "progress is not logged");
            assert_eq!(app.status, "spec govcreate: failed");
        },
    )
    .await;
}

#[tokio::test]
async fn bench_reports_to_its_session() {
    lands_in_its_session(
        |app, a| {
            app.active_bench_task_id = Some("bench-1".to_string());
            app.active_bench_started_at = Some(chrono::Utc::now());
            app.bench_origin_session = Some(a.to_string());
        },
        async |app, _| {
            *app.bench_result.lock().expect("result") =
                Some(Ok(codemason_bench::BenchRunOutcome {
                    message: REPORT.to_string(),
                    workbook_paths: Vec::new(),
                    summaries: Vec::new(),
                }));
            app.poll_pending_bench();
            assert_eq!(app.status, "bench: done");
        },
    )
    .await;
}

#[tokio::test]
async fn websearch_reports_to_its_session() {
    lands_in_its_session(
        |_, _| {},
        async |app, a| {
            app.websearch_test_result
                .lock()
                .expect("queue")
                .push(WebsearchReport {
                    origin_session: Some(a.to_string()),
                    status: "websearch: engine test complete",
                    report: REPORT.to_string(),
                });
            app.poll_websearch_test_result();
            assert_eq!(app.status, "websearch: engine test complete");
        },
    )
    .await;
}

#[tokio::test]
async fn codeindex_reports_to_its_session() {
    lands_in_its_session(
        |app, a| {
            app.code_index_reindex_spawned = true;
            app.code_index_origin_session = Some(a.to_string());
        },
        async |app, _| {
            *app.code_index_bg_result.lock().expect("result") =
                Some(Ok((REPORT.to_string(), "codeindex: done".to_string())));
            app.poll_codeindex_bg_result();
            assert_eq!(app.status, "codeindex: done");
        },
    )
    .await;
}

/// The command itself records the session, for a reindex and a graph build.
#[tokio::test]
async fn codeindex_records_the_session_that_asked() {
    use codemason_codeindex::types::{CodeIndexConfig, ScanConfig};
    for command in ["/codeindex reindex", "/codeindex graph build"] {
        let (mut app, a, b) = app_in_a().await;
        let dir = crate::test_temp_dir().expect("temp dir");
        let config = CodeIndexConfig {
            enabled: true,
            project_root: dir.path().to_path_buf(),
            index_dir: dir.path().join(".codemason/codeindex"),
            scan_config: ScanConfig::default(),
        };
        app.code_index = Some(std::sync::Arc::new(
            codemason_codeindex::CodeIndex::open_in_memory(&config).expect("index"),
        ));
        app.execute_slash_command(command).await;
        assert_eq!(app.code_index_origin_session.as_deref(), Some(a.as_str()));

        app.switch_to_session(&b).expect("select B");
        let before = transcript(&app.session);
        let deadline = Instant::now() + Duration::from_mins(1);
        while app.code_index_bg_result.lock().expect("result").is_none() {
            assert!(Instant::now() < deadline, "{command} finishes");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        app.poll_codeindex_bg_result();
        assert_eq!(transcript(&app.session), before, "{command}: not in B");
        assert!(parked(&app, &a).unread, "{command}: reported in A");
    }
}

#[tokio::test]
async fn detached_sub_agent_reports_to_its_session() {
    lands_in_its_session(
        |app, _| app::seed_spawn_outcome_for_tests(app, Err(REPORT.to_string())),
        async |app, _| {
            app::poll_spawn_result_for_tests(app);
            assert!(app.status.starts_with("[warn] spawn failed"));
        },
    )
    .await;
}

fn plugin_result(origin: &str, report: &str) -> PluginStoreInstallResult {
    PluginStoreInstallResult {
        origin_session: Some(origin.to_string()),
        kind: StoreKind::Codex,
        id: "weather".to_string(),
        notice: "install failed".to_string(),
        report: report.to_string(),
        succeeded: false,
    }
}

#[tokio::test]
async fn plugin_install_reports_to_its_session() {
    lands_in_its_session(
        |_, _| {},
        async |app, a| {
            app.plugin_store_install_result
                .lock()
                .expect("queue")
                .push(plugin_result(a, REPORT));
            app.poll_plugin_store_install_result();
        },
    )
    .await;
}

/// The second result used to overwrite the first in the one place there was.
#[tokio::test]
async fn two_plugin_installs_between_polls_are_both_reported() {
    let (mut app, a, b) = app_in_a().await;
    app.plugin_store_install_result
        .lock()
        .expect("queue")
        .extend([plugin_result(&a, "first"), plugin_result(&b, "second")]);
    app.poll_plugin_store_install_result();
    let (in_a, in_b) = (transcript(&app.session), transcript(parked(&app, &b)));
    assert!(in_a.contains("first") && !in_a.contains("second"), "{in_a}");
    assert!(in_b.contains("second") && !in_b.contains("first"), "{in_b}");
}

#[tokio::test]
async fn connector_install_reports_to_its_session() {
    lands_in_its_session(
        |_, _| {},
        async |app, a| {
            app.connector_catalogue_install_result
                .lock()
                .expect("queue")
                .push(ConnectorCatalogueInstallResult {
                    origin_session: Some(a.to_string()),
                    id: "github".to_string(),
                    notice: "install failed".to_string(),
                    report: REPORT.to_string(),
                    succeeded: false,
                });
            app.poll_connector_catalogue_install_result();
        },
    )
    .await;
}

#[tokio::test]
async fn store_check_reports_to_its_session() {
    lands_in_its_session(
        |_, _| {},
        async |app, a| {
            app.plugin_store_probe_result
                .lock()
                .expect("queue")
                .push(StoreProbeReport {
                    origin_session: Some(a.to_string()),
                    report: REPORT.to_string(),
                });
            app.poll_plugin_store_probe_result();
            assert_eq!(app.status, "plugins: store check complete");
        },
    )
    .await;
}

/// A login that waits for its code, started in `origin`.
fn github_login(origin: &str) -> GithubLogin {
    GithubLogin {
        origin_session: Some(origin.to_string()),
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://example.invalid/device".to_string(),
        expires_at: Instant::now() + Duration::from_mins(15),
    }
}

#[tokio::test]
async fn github_login_reports_to_its_session() {
    lands_in_its_session(
        |app, a| app.github_login = Some(github_login(a)),
        async |app, _| {
            app.handle_event(Event::GithubDeviceFlowComplete {
                success: false,
                error: Some(REPORT.to_string()),
            })
            .await;
            assert!(app.github_login.is_none(), "the login is over");
        },
    )
    .await;
}

/// Esc closes the dialog, not the login: a second `/github login` shows the
/// running one again, and the outcome stays with the session that started it.
#[tokio::test]
async fn a_second_github_login_reopens_the_dialog_of_the_running_one() {
    let (mut app, a, b) = app_in_a().await;
    let login = github_login(&a);
    app.github_login = Some(login.clone());
    let dialog = ProviderSetupStep::DeviceFlowPending {
        flow: DeviceFlowKind::GitHub,
        user_code: login.user_code.clone(),
        verification_uri: login.verification_uri.clone(),
        error: None,
    };
    app.provider_setup = Some(dialog.clone());
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    crate::term_events::handle_key(&mut app, esc).await;
    assert!(app.provider_setup.is_none(), "dismissed");
    app.switch_to_session(&b).expect("select B");
    let before = transcript(&app.session);

    app.execute_slash_command("/github login").await;

    assert_eq!(
        format!("{:?}", app.provider_setup),
        format!("{:?}", Some(dialog))
    );
    assert_eq!(app.github_login, Some(login), "still the first login");
    assert_eq!(transcript(&app.session), before, "no refusal");

    app.handle_event(Event::GithubDeviceFlowComplete {
        success: false,
        error: Some(REPORT.to_string()),
    })
    .await;
    assert!(app.provider_setup.is_none(), "the dialog is closed");
    assert_eq!(transcript(&app.session), before);
    assert!(transcript(parked(&app, &a)).contains(REPORT));
}

/// Another setup dialog is not replaced; the text says how to go on.
#[tokio::test]
async fn a_second_github_login_is_refused_while_another_dialog_is_open() {
    let (mut app, a, _b) = app_in_a().await;
    let login = github_login(&a);
    app.github_login = Some(login.clone());
    let other = ProviderSetupStep::OfferCodexImport {
        path: "auth.json".to_string(),
        error: None,
    };
    app.provider_setup = Some(other.clone());

    app.execute_slash_command("/github login").await;

    let in_a = transcript(&app.session);
    assert!(in_a.contains("already running"), "{in_a}");
    assert!(in_a.contains("ABCD-1234"), "the code is shown: {in_a}");
    assert_eq!(app.github_login, Some(login));
    assert_eq!(
        format!("{:?}", app.provider_setup),
        format!("{:?}", Some(other))
    );
}

/// Esc closes the login's dialog and the person may open another one. The end
/// of the login leaves that one, with what was typed in it, alone.
#[tokio::test]
async fn the_end_of_a_github_login_leaves_another_dialog_open() {
    let others = [
        ProviderSetupStep::OfferCodexImport {
            path: "typed.json".to_string(),
            error: None,
        },
        ProviderSetupStep::DeviceFlowPending {
            flow: DeviceFlowKind::Copilot,
            user_code: "WXYZ-9876".to_string(),
            verification_uri: "https://example.invalid/copilot".to_string(),
            error: None,
        },
    ];
    for other in others {
        for success in [true, false] {
            let (mut app, a, _b) = app_in_a().await;
            app.github_login = Some(github_login(&a));
            app.provider_setup = Some(other.clone());
            app.handle_event(Event::GithubDeviceFlowComplete {
                success,
                error: None,
            })
            .await;
            assert_eq!(
                format!("{:?}", app.provider_setup),
                format!("{:?}", Some(&other))
            );
            assert!(app.github_login.is_none(), "the login is over");
        }
    }
}

/// Jobs that write a log line of their own do not log a failure twice.
#[tokio::test]
async fn a_failure_for_a_closed_session_is_logged_once() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    let failures: [(&str, fn(&mut App, String)); 3] = [
        ("bench", |app, a| {
            app.active_bench_task_id = Some("bench-1".to_string());
            app.active_bench_started_at = Some(chrono::Utc::now());
            app.bench_origin_session = Some(a);
            *app.bench_result.lock().expect("result") = Some(Err(REPORT.to_string()));
            app.poll_pending_bench();
        }),
        ("codeindex", |app, a| {
            app.code_index_origin_session = Some(a);
            *app.code_index_bg_result.lock().expect("result") = Some(Err(REPORT.to_string()));
            app.poll_codeindex_bg_result();
        }),
        ("new", |app, a| {
            app.newproj_running = true;
            app.newproj_origin_session = Some(a);
            *app.newproj_result.lock().expect("result") = Some(Err(REPORT.to_string()));
            app.poll_newproj_result();
        }),
    ];
    for (job, fail) in failures {
        let lines = app.log_entries.len();
        fail(&mut app, a.clone());
        assert_eq!(app.log_entries.len(), lines + 1, "{job}: one line");
        let entry = app.log_entries.last().expect("a line");
        assert!(entry.message.contains(REPORT), "{job}: {}", entry.message);
        assert_ne!(entry.level, LogLevel::Info, "{job}");
    }
}

/// The level comes from the marker a report starts with, not from any text
/// it quotes.
#[tokio::test]
async fn a_report_that_mentions_an_error_is_not_a_warning() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    for (text, level) in [
        ("From: /x\n\nall well; one line said [err]", LogLevel::Info),
        ("From: /x\n\n[err] broken", LogLevel::Warn),
        ("[warn] careful", LogLevel::Warn),
    ] {
        app.handle_event(Event::ReportBlock {
            session_id: a.clone(),
            text: text.to_string(),
        })
        .await;
        let entry = app.log_entries.last().expect("a line");
        assert_eq!(entry.level, level, "{text}");
    }
}

/// A job that started while no session had an id has nobody to report to.
#[tokio::test]
async fn a_result_without_an_origin_goes_to_the_log() {
    let (mut app, _a, _b) = app_in_a().await;
    let before = transcript(&app.session);
    app.websearch_test_result
        .lock()
        .expect("queue")
        .push(WebsearchReport {
            origin_session: None,
            status: "websearch: engine test complete",
            report: REPORT.to_string(),
        });
    app.poll_websearch_test_result();
    assert_eq!(transcript(&app.session), before);
    assert_eq!(logged(&app, REPORT), 1);
}

#[tokio::test]
async fn a_closed_sessions_editor_text_replaces_no_draft() {
    let (mut app, a, b) = app_in_a().await;
    app.session.input = "draft of A".to_string();
    assert_eq!(app.begin_external_edit().as_deref(), Some("draft of A"));
    app.close_focused_session().expect("close A");
    app.session.input = "draft of B".to_string();

    app.finish_external_edit(Ok(REPORT.to_string()));

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(app.session.input, "draft of B");
    assert!(!app.is_input_locked());
    assert!(
        app.status.contains("shown when it is opened again"),
        "{}",
        app.status
    );
    assert_eq!(logged(&app, REPORT), 1);
    app.switch_to_session(&a).expect("open A again");
    assert!(transcript(&app.session).contains(REPORT));
}

#[tokio::test]
async fn a_report_block_for_a_closed_session_is_kept() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    let before = transcript(&app.session);
    app.handle_event(Event::ReportBlock {
        session_id: a.clone(),
        text: REPORT.to_string(),
    })
    .await;
    assert_eq!(transcript(&app.session), before);
    assert_eq!(logged(&app, REPORT), 1);
    app.switch_to_session(&a).expect("open A again");
    assert_eq!(transcript(&app.session).matches(REPORT).count(), 1);
}

#[tokio::test]
async fn an_error_for_a_closed_session_is_kept() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    app.session.is_processing = true;
    let before = transcript(&app.session);
    app.handle_event(Event::AgentError {
        session_id: a.clone(),
        error: REPORT.to_string(),
    })
    .await;
    assert_eq!(transcript(&app.session), before);
    assert!(app.session.is_processing, "the turn of B goes on");
    let entry = app
        .log_entries
        .iter()
        .find(|entry| entry.message.contains(REPORT))
        .expect("logged");
    assert_eq!(entry.level, LogLevel::Warn);
    assert_eq!(entry.session_id.as_deref(), Some(a.as_str()));
    app.switch_to_session(&a).expect("open A again");
    assert_eq!(transcript(&app.session).matches(REPORT).count(), 1);
}

/// What started a sub-agent, teammate or workflow reports its failure. Nobody
/// opens the session of a scheduled run or a skill, so its error is logged
/// only; a cron session is one a person can open, and shows it.
#[tokio::test]
async fn an_error_of_an_agent_session_is_not_kept() {
    let (mut app, a, _b) = app_in_a().await;
    for (kind, lines, notices) in [
        (SessionKind::Subagent, 0, 0),
        (SessionKind::Teammate, 0, 0),
        (SessionKind::Workflow, 0, 0),
        (SessionKind::Skill, 1, 0),
        (SessionKind::ScheduledRun, 1, 0),
        (SessionKind::Cron, 1, 1),
        (SessionKind::Interactive, 1, 1),
    ] {
        let child = app
            .session_processor
            .session_manager
            .create_child_session(app.cwd_path.clone(), &a, kind)
            .expect("child session");
        assert_eq!(
            app.storage.session_kind(&child.id).expect("kind"),
            Some(kind)
        );
        let before = logged(&app, REPORT);
        app.handle_event(Event::AgentError {
            session_id: child.id.clone(),
            error: REPORT.to_string(),
        })
        .await;
        assert_eq!(logged(&app, REPORT) - before, lines, "{kind:?}");
        let kept = app.storage.take_session_notices(&child.id).expect("kept");
        assert_eq!(kept.len(), notices, "{kind:?}: {kept:?}");
    }
}

#[tokio::test]
async fn a_notice_for_a_closed_session_is_logged_and_not_kept() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    let before = transcript(&app.session);
    app.handle_event(Event::AgentNotice {
        session_id: a.clone(),
        message: REPORT.to_string(),
    })
    .await;
    assert_eq!(transcript(&app.session), before);
    assert_eq!(logged(&app, REPORT), 1);
    let kept = app.storage.take_session_notices(&a).expect("kept");
    assert!(kept.is_empty(), "{kept:?}");
}

/// Nobody can open a deleted session, so no notice is stored for it.
#[tokio::test]
async fn a_report_for_a_deleted_session_is_only_logged() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    app.storage.delete_session(&a).expect("delete A");
    app.handle_event(Event::ReportBlock {
        session_id: a.clone(),
        text: REPORT.to_string(),
    })
    .await;
    assert_eq!(logged(&app, REPORT), 1);
    let kept = app.storage.take_session_notices(&a).expect("kept");
    assert!(kept.is_empty(), "{kept:?}");
}

#[tokio::test]
async fn with_open_session_runs_nothing_for_a_closed_session() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    assert_eq!(app::with_open_session_for_tests(&mut app, &a, |_| ()), None);
}

/// The selected session is put back by its id, whatever `f` did.
#[tokio::test]
async fn with_open_session_restores_the_selected_session() {
    let (mut app, a, b) = app_in_a().await;
    app.open_new_session().expect("session C");
    let c = app.session.session_id.clone().expect("session C");
    app.status = "status of C".to_string();
    app.session.input = "draft of C".to_string();
    let cwd = app.cwd_path.clone();
    let open = |app: &App| {
        let mut ids: Vec<_> = std::iter::once(&app.session)
            .chain(app.background.iter())
            .filter_map(|view| view.session_id.clone())
            .collect();
        ids.sort();
        ids
    };
    let all = open(&app);

    // `f` selects a third session.
    let seen = app::with_open_session_for_tests(&mut app, &a, |app| {
        let current = app.session.session_id.clone();
        app.status = "status of A".to_string();
        app.switch_to_session(&b).expect("select B");
        current
    });
    assert_eq!(seen, Some(Some(a.clone())));
    assert_eq!(app.session.session_id.as_deref(), Some(c.as_str()));
    assert_eq!(app.session.input, "draft of C");
    assert_eq!(app.status, "status of C");
    assert_eq!(app.cwd_path, cwd);
    assert!(!app.in_background_swap);
    assert_eq!(open(&app), all, "every session is still open");

    // `f` closes the session it runs in.
    app::with_open_session_for_tests(&mut app, &a, |app| app.close_focused_session())
        .expect("A is open")
        .expect("close A");
    assert_eq!(app.session.session_id.as_deref(), Some(c.as_str()));
    assert_eq!(app.session.input, "draft of C");
    assert_eq!(app.status, "status of C");
    assert_eq!(app.background.len(), 1, "B is still open");
    assert!(app.background.position(&b).is_some());

    // `f` closes the selected session: the one it leaves current stays.
    app::with_open_session_for_tests(&mut app, &b, |app| {
        let index = app.background.position(&c).expect("C is parked");
        app.background.remove(index);
    })
    .expect("B is open");
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert!(!app.in_background_swap);
}
