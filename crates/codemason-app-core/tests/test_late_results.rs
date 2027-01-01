//! A result that arrives after the person selected another session, or closed
//! the one that asked, goes to the session it was started for and never to
//! the selected one (`app/late_results.rs`).
//!
//! Every job is delivered through the field or the event its background task
//! fills, so no test needs a network. The start-up reports are in
//! `test_startup_services.rs`, next to the scratch project they need.

use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::message::Message;
use codemason_app_core::app::check_it::{CHECK_IT_PROMPT, CheckItCheck, CheckItResult};
use codemason_app_core::app::merge_it::{MergeCheck, MergeResult};
use codemason_app_core::app::research_plan::{AppPlanGate, PlanNotice};
use codemason_app_core::app::wrap_it::{WRAP_IT_PROMPT, WrapCheck, WrapVerdict};
use codemason_app_core::app::{
    self, App, ConnectorCatalogueInstallResult, ContextPartitionSnapshot, DeviceFlowKind,
    GithubLogin, LogLevel, MessageOrigin, PluginStoreInstallResult, ProviderSetupStep, QueuedInput,
    SessionView, StoreProbeReport, WebsearchReport,
};
use codemason_app_core::status_text;
use codemason_plugins::StoreKind;
use codemason_research::{PlanDecision, PlanGate, PlanProposal};
use codemason_storage::SessionKind;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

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
            assert_eq!(
                app.status,
                status_text::NEW_SCAFFOLDED,
                "the status line is final"
            );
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
            assert_eq!(app.status, status_text::spec_govcreate("failed"));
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
            assert_eq!(app.status, status_text::BENCH_DONE);
        },
    )
    .await;
}

/// The one log line of a run that was detached says after how long, also when
/// its session is closed.
#[tokio::test]
async fn a_detached_bench_run_is_logged_with_its_times() {
    for closed in [false, true] {
        let (mut app, a, _b) = app_in_a().await;
        app.active_bench_task_id = Some("wedged".to_string());
        app.active_bench_started_at = Some(chrono::Utc::now() - chrono::Duration::hours(2));
        app.bench_origin_session = Some(a);
        if closed {
            app.close_focused_session().expect("close A");
        }
        let before = app.log_entries.len();
        app.poll_pending_bench();
        let lines: Vec<&str> = app
            .log_entries
            .iter()
            .skip(before)
            .map(|entry| entry.message.as_str())
            .collect();
        assert_eq!(lines.len(), 1, "closed: {closed}: {lines:?}");
        assert!(
            lines[0].contains("30 minute"),
            "closed: {closed}: {lines:?}"
        );
        assert!(lines[0].contains("720"), "closed: {closed}: {lines:?}");
    }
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
            assert_eq!(app.status, status_text::WEBSEARCH_TESTED);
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
            assert!(app.status.starts_with(&status_text::spawn_failed("")));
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
            assert_eq!(app.status, status_text::PLUGINS_CHECKED);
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

/// The same for the check of a GitLab token, which Esc does not stop either.
/// Its error is not lost: the status line and the log have it.
#[tokio::test]
async fn the_end_of_a_gitlab_setup_leaves_another_dialog_open() {
    let others = [
        ProviderSetupStep::OfferCodexImport {
            path: "typed.json".to_string(),
            error: None,
        },
        ProviderSetupStep::gitlab_setup(
            "https://typed.example".to_string(),
            "typed".to_string(),
            None,
        ),
    ];
    for other in others {
        for success in [true, false] {
            let (mut app, _a, _b) = app_in_a().await;
            app.provider_setup = Some(other.clone());
            app.handle_event(Event::GitLabSetupComplete {
                success,
                error: (!success).then(|| "token rejected".to_string()),
            })
            .await;
            assert_eq!(
                format!("{:?}", app.provider_setup),
                format!("{:?}", Some(&other))
            );
            if !success {
                assert!(app.status.contains("token rejected"), "{}", app.status);
                assert_eq!(logged(&app, "token rejected"), 1);
            }
        }
    }
}

/// Its own dialog closes, or shows the form with the error.
#[tokio::test]
async fn the_end_of_a_gitlab_setup_ends_its_own_dialog() {
    for success in [true, false] {
        let (mut app, _a, _b) = app_in_a().await;
        app.provider_setup = Some(ProviderSetupStep::GitLabValidating {
            instance_url: "https://gitlab.example".to_string(),
            token: "typed".to_string(),
        });
        app.handle_event(Event::GitLabSetupComplete {
            success,
            error: (!success).then(|| "token rejected".to_string()),
        })
        .await;
        if success {
            assert!(app.provider_setup.is_none());
            continue;
        }
        let Some(ProviderSetupStep::GitLabSetup {
            url, token, error, ..
        }) = &app.provider_setup
        else {
            panic!("the form is shown again");
        };
        assert_eq!(url.text(), "https://gitlab.example");
        assert_eq!(token.text(), "typed");
        assert_eq!(error.as_deref(), Some("token rejected"));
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
    assert_eq!(app.status, status_text::editor_session_closed(true));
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
/// only; the session of an app job is one a person can open, and shows it.
#[tokio::test]
async fn an_error_of_an_agent_session_is_not_kept() {
    let (mut app, a, _b) = app_in_a().await;
    for (kind, lines, notices) in [
        (SessionKind::Subagent, 0, 0),
        (SessionKind::Teammate, 0, 0),
        (SessionKind::Workflow, 0, 0),
        (SessionKind::Skill, 1, 0),
        (SessionKind::ScheduledRun, 1, 0),
        (SessionKind::Scheduled, 1, 1),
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

// ---------------------------------------------------------------------------
// Wrap it, Merge it and Check it
// ---------------------------------------------------------------------------

/// The finished check of one ribbon command, delivered as its worker does.
type Deliver = fn(&mut App, &str);

fn deliver_wrap(app: &mut App, id: &str, verdict: WrapVerdict) {
    *app.wrap_it_check.lock().expect("slot") = Some(WrapCheck {
        session_id: id.to_string(),
        verdict,
        target: None,
        force: false,
    });
    assert!(app.poll_wrap_it_result());
}

fn deliver_merge(app: &mut App, id: &str, result: MergeResult) {
    *app.merge_it_check.lock().expect("slot") = Some(MergeCheck {
        session_id: id.to_string(),
        result,
    });
    assert!(app.poll_merge_it_result());
}

fn deliver_check(app: &mut App, id: &str, result: CheckItResult) {
    *app.check_it_check.lock().expect("slot") = Some(CheckItCheck {
        session_id: id.to_string(),
        result,
    });
    assert!(app.poll_check_it_result());
}

fn wrap_allowed(app: &mut App, id: &str) {
    let verdict = WrapVerdict::Wrap {
        branch: "feature/x".to_string(),
        default_branch: Some("trunk".to_string()),
    };
    deliver_wrap(app, id, verdict);
}

fn merged(app: &mut App, id: &str) {
    let result = MergeResult::Merged {
        label: "PR #12".to_string(),
        url: "https://example.invalid/pull/12".to_string(),
        head_sha: "abcdef0123456789".to_string(),
        note: Some("The branch was kept.".to_string()),
    };
    deliver_merge(app, id, result);
}

fn check_accepted(app: &mut App, id: &str) {
    let result = CheckItResult::Accepted {
        notice: "Checking PR #12 in owner/name.".to_string(),
        url: "https://example.invalid/pull/12".to_string(),
    };
    deliver_check(app, id, result);
}

/// The three commands with a check that lets them go on: what the turn's
/// prompt contains, and the status line of the running check.
const ACCEPTED: [(&str, Deliver, &str); 3] = [
    (
        WRAP_IT_PROMPT,
        wrap_allowed,
        "wrap it: checking the branch...",
    ),
    (
        "Merged PR #12 at abcdef0",
        merged,
        "merge it: checking the request...",
    ),
    (
        CHECK_IT_PROMPT,
        check_accepted,
        "check it: reading the request...",
    ),
];

/// The three commands with a check that refuses.
const REFUSED: [Deliver; 3] = [
    |app, id| {
        let status = format!("[warn] wrap it: {REPORT}");
        deliver_wrap(app, id, WrapVerdict::Refuse { status });
    },
    |app, id| {
        let message = REPORT.to_string();
        deliver_merge(app, id, MergeResult::Refuse { message });
    },
    |app, id| {
        let message = REPORT.to_string();
        deliver_check(app, id, CheckItResult::Refuse { message });
    },
];

/// The text of the last message a person or a command sent in `view`.
fn last_prompt(view: &SessionView) -> Option<String> {
    view.messages
        .iter()
        .rev()
        .find(|message| message.role == codemason_agent::message::Role::User)
        .map(|message| message.text_content())
}

/// An app with A parked, working in a project folder of its own, and B
/// selected. The turns A starts find no provider, so nothing is sent.
async fn a_parked_in_its_project() -> (Box<App>, String, String, tempfile::TempDir) {
    let (mut app, a, b) = app_in_a().await;
    let dir = crate::test_temp_dir().expect("temp dir");
    app.session.directory = dir.path().to_path_buf();
    app.session.selected_model = Some("unregistered-test-model".to_string());
    app.switch_to_session(&b).expect("select B");
    (app, a, b, dir)
}

#[tokio::test]
async fn a_branch_check_lands_in_its_session() {
    for (prompt, deliver, checking) in ACCEPTED {
        let (mut app, a, b, _dir) = a_parked_in_its_project().await;
        app.status = checking.to_string();
        let (cwd, before) = (app.cwd_path.clone(), transcript(&app.session));

        deliver(&mut app, &a);

        assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
        assert_eq!(transcript(&app.session), before, "{prompt}: B is unchanged");
        assert!(app.session.cancel_flag.is_none(), "{prompt}: no turn in B");
        assert_eq!(app.cwd_path, cwd, "{prompt}");
        assert!(!app.notice_open, "{prompt}: no dialog over B");
        assert_ne!(app.status, checking, "the check is not running any more");
        let in_a = last_prompt(parked(&app, &a)).expect("the turn's prompt");
        assert!(in_a.contains(prompt), "{in_a}");
        assert!(
            parked(&app, &a).cancel_flag.is_some(),
            "{prompt}: a turn runs in A"
        );
    }
}

/// The status line in the window of the session `id`.
fn window_status(app: &mut App, id: &str) -> String {
    let entered = app.enter_session(id).expect("it has a window");
    let status = app.status.clone();
    app.leave_session(entered);
    status
}

/// Sets the status line in the window of the session `id`.
fn set_window_status(app: &mut App, id: &str, status: &str) {
    let entered = app.enter_session(id).expect("it has a window");
    app.status = status.to_string();
    app.leave_session(entered);
}

/// A window that started a check does not show it as running for good, and the
/// main window's line is left alone.
#[tokio::test]
async fn a_check_ends_in_the_window_that_started_it() {
    // A refusal starts no turn, whose status would replace the line.
    let refused = ACCEPTED
        .into_iter()
        .zip(REFUSED)
        .map(|((prompt, _, checking), refuse)| (prompt, refuse, checking));
    for (prompt, deliver, checking) in ACCEPTED.into_iter().chain(refused) {
        for selected in [false, true] {
            let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
            if selected {
                app.switch_to_session(&a).expect("select A");
            }
            app.open_session_window(&a).expect("window");
            set_window_status(&mut app, &a, checking);
            app.status = "main".to_string();
            deliver(&mut app, &a);
            let shown = window_status(&mut app, &a);
            assert_ne!(shown, checking, "{prompt}, selected: {selected}");
            if selected {
                assert_eq!(app.status, "main", "{prompt}");
            }
        }
    }
}

/// What a check of the selected session says on the status line is said in its
/// window.
#[tokio::test]
async fn the_outcome_of_a_check_is_shown_in_the_window() {
    let (mut app, a, _b) = app_in_a().await;
    app.open_session_window(&a).expect("window");
    app.status = "main".to_string();
    REFUSED[0](&mut app, &a);
    let said = format!("[warn] wrap it: {REPORT}");
    assert_eq!(window_status(&mut app, &a), said);
    assert_eq!(app.status, "main");

    app.input_queue_capacity = 0;
    app.session.is_processing = true;
    merged(&mut app, &a);
    let shown = window_status(&mut app, &a);
    assert!(
        shown.contains(&status_text::merge_it_done("PR #12", "abcdef0")),
        "{shown}"
    );
    assert_eq!(app.status, "main");
}

/// Records what a turn asks the model.
struct RecordingModel(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl codemason_agent::llm::LlmClient for RecordingModel {
    async fn chat(
        &self,
        request: codemason_agent::llm::ChatRequest,
    ) -> anyhow::Result<
        std::pin::Pin<Box<dyn futures::Stream<Item = codemason_agent::llm::StreamEvent> + Send>>,
    > {
        self.0
            .lock()
            .expect("requests")
            .push(format!("{request:?}"));
        anyhow::bail!("the request is all this test needs")
    }
}

#[async_trait::async_trait]
impl codemason_agent::provider::Provider for RecordingModel {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Recording model"
    }

    fn default_models(&self) -> Vec<codemason_agent::provider::ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &std::collections::HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn codemason_agent::llm::LlmClient>> {
        Ok(Box::new(Self(self.0.clone())))
    }
}

/// The turn works in the folder of A, not in the one of the selected session.
#[tokio::test]
async fn the_turn_after_a_branch_check_uses_the_folder_of_its_session() {
    for (prompt, deliver, _) in ACCEPTED {
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = Box::new(RecordingModel(requests.clone()));
        let mut app = Box::new(support::make_app_with_provider(provider));
        let [in_a, in_b] = [(); 2].map(|()| crate::test_temp_dir().expect("temp dir"));
        app.open_new_session_in(in_a.path().to_path_buf())
            .expect("session A");
        app.session.selected_model = Some("ollama/any".to_string());
        let a = app.session.session_id.clone().expect("session A");
        app.open_new_session_in(in_b.path().to_path_buf())
            .expect("session B");

        deliver(&mut app, &a);

        let first_line = prompt.lines().next().expect("a prompt");
        let deadline = Instant::now() + Duration::from_secs(30);
        let asked = loop {
            let requests = requests.lock().expect("requests").clone();
            if let Some(asked) = requests.into_iter().find(|r| r.contains(first_line)) {
                break asked;
            }
            assert!(Instant::now() < deadline, "{prompt}: the turn asks");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        // The request is `Debug` text, which has each backslash of a path twice.
        let names = |dir: &tempfile::TempDir| {
            let path = format!("{:?}", dir.path().to_string_lossy());
            asked.contains(path.trim_matches('"'))
        };
        assert!(names(&in_a), "{prompt}: {asked}");
        assert!(!names(&in_b), "{prompt}: {asked}");
        assert_eq!(app.cwd_path, in_b.path(), "B is still selected");
    }
}

/// What the check resolved is kept in A, for the check when the instruction
/// leaves the queue; B's is its own.
#[tokio::test]
async fn a_branch_check_behind_a_running_turn_is_queued_in_its_session() {
    for (prompt, deliver, _) in ACCEPTED {
        let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
        let index = app.background.position(&a).expect("A is parked");
        app.background.view_mut_for_test(index).is_processing = true;
        deliver(&mut app, &a);
        assert!(app.session.input_queue.is_empty(), "{prompt}: not in B");
        let view = parked(&app, &a);
        assert_eq!(view.input_queue.len(), 1, "{prompt}");
        assert!(view.input_queue[0].text.contains(prompt));
        if prompt == WRAP_IT_PROMPT {
            assert_eq!(view.wrap_it_default_branch.as_deref(), Some("trunk"));
            assert_eq!(app.session.wrap_it_default_branch, None);
            assert!(transcript(view).contains("queued"), "{}", transcript(view));
        }
    }
}

#[tokio::test]
async fn an_accepted_check_says_so_in_its_session() {
    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    check_accepted(&mut app, &a);
    let in_a = transcript(parked(&app, &a));
    assert!(in_a.contains("Checking PR #12 in owner/name."), "{in_a}");
    assert!(in_a.contains("https://example.invalid/pull/12"), "{in_a}");
}

#[tokio::test]
async fn a_refused_branch_check_is_reported_in_its_session() {
    for refuse in REFUSED {
        lands_in_its_session(
            |_, _| {},
            async |app, a| {
                refuse(app, a);
                assert!(!app.notice_open, "no dialog over B");
            },
        )
        .await;
    }
}

/// Nothing is started and nothing is queued, and A says why. A merge that was
/// done is a fact, so it is told with its commit.
#[tokio::test]
async fn a_full_queue_is_reported_in_its_session() {
    let done = status_text::merge_it_done("PR #12", "abcdef0");
    let said = ["queue is full", done.as_str(), "queue is full"];
    for ((prompt, deliver, _), said) in ACCEPTED.into_iter().zip(said) {
        let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
        app.input_queue_capacity = 0;
        let index = app.background.position(&a).expect("A is parked");
        app.background.view_mut_for_test(index).is_processing = true;
        deliver(&mut app, &a);
        let view = parked(&app, &a);
        assert!(view.input_queue.is_empty(), "{prompt}");
        assert!(transcript(view).contains(said), "{}", transcript(view));
        assert!(view.unread, "{prompt}");
        assert!(!app.notice_open, "{prompt}");
    }
}

/// The same for a merge of the selected session: first that it was done.
#[tokio::test]
async fn a_done_merge_is_reported_when_the_queue_is_full() {
    let (mut app, a, _b) = app_in_a().await;
    app.input_queue_capacity = 0;
    app.session.is_processing = true;
    merged(&mut app, &a);
    for shown in [app.status.clone(), transcript(&app.session)] {
        let done = shown.find(&status_text::merge_it_done("PR #12", "abcdef0"));
        let full = shown.find("queue is full");
        assert!(done.is_some() && done < full, "{shown}");
    }
    assert!(app.session.input_queue.is_empty());
}

#[tokio::test]
async fn an_accepted_check_starts_nothing_in_a_closed_session() {
    for (deliver, name) in [
        (wrap_allowed as Deliver, "wrap it"),
        (check_accepted, "check it"),
    ] {
        let (mut app, a, _b) = app_in_a().await;
        app.close_focused_session().expect("close A");
        let before = transcript(&app.session);
        deliver(&mut app, &a);
        assert_eq!(transcript(&app.session), before, "{name}: B is unchanged");
        assert!(app.session.cancel_flag.is_none(), "{name}: no turn in B");
        assert!(app.background.is_empty(), "{name}: A is not opened");
        assert!(!app.notice_open, "{name}");
        app.switch_to_session(&a).expect("open A again");
        let in_a = transcript(&app.session);
        let line = format!("[warn] {name}: not started, because the session was closed");
        assert_eq!(in_a.matches(&line).count(), 1, "{in_a}");
        assert_eq!(last_prompt(&app.session), None, "{name}: no turn in A");
    }
}

#[tokio::test]
async fn a_done_merge_is_reported_for_a_closed_session() {
    let (mut app, a, _b) = app_in_a().await;
    app.close_focused_session().expect("close A");
    let before = transcript(&app.session);
    merged(&mut app, &a);
    assert_eq!(transcript(&app.session), before, "B is unchanged");
    assert_eq!(app.status, status_text::merge_it_done("PR #12", "abcdef0"));
    app.switch_to_session(&a).expect("open A again");
    let in_a = transcript(&app.session);
    let done = status_text::merge_it_done("PR #12", "abcdef0");
    for part in [
        done.as_str(),
        "https://example.invalid/pull/12",
        "The branch was kept.",
    ] {
        assert_eq!(in_a.matches(part).count(), 1, "{part}: {in_a}");
    }
    assert_eq!(last_prompt(&app.session), None, "no turn was started");
}

// ---------------------------------------------------------------------------
// /new and /spec govcreate, one run at a time
// ---------------------------------------------------------------------------

const NEW: &str = "/new --language rust --type cmdline";

fn govcreate_command(dir: &std::path::Path) -> String {
    let source = dir.join("architecture.md");
    std::fs::write(&source, "# Payments\n\nThe ledger stores payments.\n").expect("source");
    format!(
        "/spec govcreate payments {} {} --language rust --type cmdline",
        source.display(),
        dir.join("out").display()
    )
}

#[tokio::test]
async fn a_second_new_is_refused() {
    let (mut app, a, b) = app_in_a().await;
    app.newproj_running = true;
    app.newproj_origin_session = Some(a.clone());
    app.newproj_progress_slug = Some("Scaffolding 'demo'...".to_string());
    app.switch_to_session(&b).expect("select B");
    let dir = crate::test_temp_dir().expect("temp dir");
    app.cwd_path = dir.path().to_path_buf();
    let before = transcript(&app.session);

    app.execute_slash_command(NEW).await;

    assert_eq!(app.status, status_text::NEW_RUNNING);
    assert_eq!(transcript(&app.session), before);
    assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0);

    app.newproj_progress
        .lock()
        .expect("progress")
        .push("[ ok ] a step".to_string());
    *app.newproj_result.lock().expect("result") = Some(Ok((REPORT.to_string(), String::new())));
    app.poll_newproj_result();
    assert_eq!(transcript(&app.session), before, "B is unchanged");
    let in_a = transcript(parked(&app, &a));
    assert!(in_a.contains("Scaffolding 'demo'...\n[ ok ] a step"));
    assert!(in_a.contains(REPORT), "{in_a}");
    assert!(!app.newproj_running, "the next one may start");
}

#[tokio::test]
async fn a_second_govcreate_is_refused() {
    use codemason_tools_extended::archdoc::{GovCreateOutcome, GovCreateRunReport};
    let (mut app, a, b) = app_in_a().await;
    app.govcreate_running = true;
    app.govcreate_origin_session = Some(a.clone());
    app.govcreate_progress_slug = Some("Govcreate 'demo'...".to_string());
    app.switch_to_session(&b).expect("select B");
    app.session.selected_model = Some("none/none".to_string());
    let dir = crate::test_temp_dir().expect("temp dir");
    let before = transcript(&app.session);

    app.execute_slash_command(&govcreate_command(dir.path()))
        .await;

    assert_eq!(app.status, status_text::SPEC_GOVCREATE_RUNNING);
    assert_eq!(transcript(&app.session), before);
    assert!(!dir.path().join("out").exists(), "nothing is written");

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
    assert_eq!(transcript(&app.session), before, "B is unchanged");
    let in_a = transcript(parked(&app, &a));
    assert!(in_a.contains("Govcreate 'demo'...\n[ .. ] guard"), "{in_a}");
    assert!(in_a.contains(REPORT), "{in_a}");
    assert!(!app.govcreate_running, "the next one may start");
}

/// A provider whose client panics, as a defect in a run would.
struct PanickingProvider;

#[async_trait::async_trait]
impl codemason_agent::provider::Provider for PanickingProvider {
    fn id(&self) -> &'static str {
        "router"
    }

    fn name(&self) -> &'static str {
        "Panicking provider"
    }

    fn default_models(&self) -> Vec<codemason_agent::provider::ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &std::collections::HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn codemason_agent::llm::LlmClient>> {
        panic!("a defect in the run")
    }
}

/// Without a result the flag would stay set and refuse every later run.
#[tokio::test]
async fn a_govcreate_that_panics_ends() {
    let (mut app, _a, _b) = app_in_a().await;
    let mut registry = codemason_agent::provider::ProviderRegistry::new();
    registry.register(Box::new(PanickingProvider));
    app.provider_registry = std::sync::Arc::new(registry);
    app.session.selected_model = Some("router/any".to_string());
    let dir = crate::test_temp_dir().expect("temp dir");
    app.cwd_path = dir.path().to_path_buf();
    app.execute_slash_command(&govcreate_command(dir.path()))
        .await;
    assert!(app.govcreate_running, "{}", app.status);
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.govcreate_running {
        assert!(Instant::now() < deadline, "the run ends");
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_govcreate_result();
    }
    assert_eq!(app.status, status_text::spec_govcreate("failed"));
    let shown = transcript(&app.session);
    assert!(shown.contains("ended without a result"), "{shown}");
}

/// The same for the worker of `/new`, whose steps no test can make panic.
#[test]
fn a_job_that_panics_leaves_a_result() {
    let slot = std::sync::Mutex::new(None);
    app::deposit_result_for_tests(&slot, || "lost", || panic!("a defect in the job"));
    assert_eq!(slot.lock().expect("slot").take(), Some("lost"));
    app::deposit_result_for_tests(&slot, || "lost", || "done");
    assert_eq!(slot.lock().expect("slot").take(), Some("done"));
}

// ---------------------------------------------------------------------------
// Polls of a parked session
// ---------------------------------------------------------------------------

fn queued(text: &str, origin: MessageOrigin) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin,
    }
}

/// Let the running compaction of the parked session `id` end, with `entries`
/// queued behind it.
async fn end_compaction(app: &mut App, id: &str, entries: Vec<QueuedInput>) {
    let index = app.background.position(id).expect("parked");
    let view = app.background.view_mut_for_test(index);
    view.input_queue.extend(entries);
    view.compact_in_progress = true;
    *view.compact_result.lock().expect("slot") = Some(Ok(Vec::new()));
    app.poll_background_sessions().await;
}

#[tokio::test]
async fn a_parked_queue_goes_on_after_compaction() {
    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    app.session.input = "draft of B".to_string();
    let before = transcript(&app.session);
    let entries = vec![
        queued("go on", MessageOrigin::User),
        queued("/status", MessageOrigin::User),
    ];
    end_compaction(&mut app, &a, entries).await;
    let view = parked(&app, &a);
    assert_eq!(last_prompt(view).as_deref(), Some("go on"));
    assert_eq!(view.input_queue.len(), 1, "the command waits for the turn");
    assert!(view.cancel_flag.is_some(), "a turn runs in A");
    assert_eq!(transcript(&app.session), before, "B is unchanged");
    assert_eq!(app.session.input, "draft of B");
}

/// Autopilot and the queue both go on after a compaction. A turn that was
/// started but has not answered yet is a turn: the queue waits for its end.
#[tokio::test]
async fn autopilot_and_the_queue_start_one_turn() {
    let arm = |view: &mut SessionView| {
        view.selected_model = Some("unregistered-test-model".to_string());
        view.autopilot_enabled = true;
        view.autopilot_pending_continue = Some("continue".to_string());
    };
    let one_turn = |view: &SessionView| {
        assert_eq!(last_prompt(view).as_deref(), Some("continue"));
        assert_eq!(view.input_queue.len(), 1, "the entry waits for the turn");
    };
    let entry = || queued("go on", MessageOrigin::User);

    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    let index = app.background.position(&a).expect("A is parked");
    arm(app.background.view_mut_for_test(index));
    end_compaction(&mut app, &a, vec![entry()]).await;
    one_turn(parked(&app, &a));

    arm(&mut app.session);
    app.session.input_queue.push_back(entry());
    app.session.queue_awaits_drain = true;
    app::poll_autopilot_continue_for_tests(&mut app);
    app.resume_queue_after_compaction().await;
    one_turn(&app.session);
}

/// One whole housekeeping pass, also right after another one.
async fn whole_pass(app: &mut App) {
    app.jobs_last_poll = Instant::now()
        .checked_sub(app::HOUSEKEEPING_INTERVAL)
        .expect("uptime");
    let processor = std::sync::Arc::clone(&app.session_processor);
    app.housekeeping(&processor).await;
}

/// Session A with autopilot and a window. `/log` and "hello" were queued behind its
/// turn, which has ended, and the main window has shown the log.
async fn autopilot_behind_a_request() -> (Box<App>, String, tempfile::TempDir) {
    let (mut app, a, _b, dir) = a_parked_in_its_project().await;
    app.open_session_window(&a).expect("window");
    app::with_open_session_for_tests(&mut app, &a, |app| {
        let view = &mut app.session;
        view.is_processing = true;
        view.autopilot_enabled = true;
        for text in ["/log", "hello"] {
            view.input_queue
                .push_back(queued(text, MessageOrigin::User));
        }
    });
    message_end(&mut app, &a, "m").await;
    let requests = app.take_main_requests();
    assert_eq!(requests.len(), 1);
    for request in requests {
        app.run_main_request(request).await;
    }
    assert!(app.is_current_session(&a), "the log of A is shown");
    assert_eq!(app.session.input_queue.len(), 1);
    (app, a, dir)
}

/// The pass that lets a stopped queue go on starts the turn of autopilot first. The
/// queue waits for it, however it ends.
#[tokio::test]
async fn a_stopped_queue_waits_for_the_turn_of_autopilot() {
    use codemason_agent::event::FinishReason;

    for end in [
        Some(FinishReason::Stop),
        Some(FinishReason::Cancelled),
        None,
    ] {
        let (mut app, a, _dir) = autopilot_behind_a_request().await;
        whole_pass(&mut app).await;
        let prompt = last_prompt(&app.session).expect("a prompt");
        assert!(prompt.starts_with("Continue working"), "{prompt}");
        assert_eq!(app.session.input_queue.len(), 1, "one turn");
        app.handle_event(Event::MessageStart {
            session_id: a.clone(),
            message_id: "m2".to_string(),
        })
        .await;
        whole_pass(&mut app).await;
        assert_eq!(app.session.input_queue.len(), 1, "it runs");

        match &end {
            Some(reason) => {
                app.handle_event(Event::MessageEnd {
                    session_id: a.clone(),
                    message_id: "m2".to_string(),
                    reason: reason.clone(),
                })
                .await;
            }
            None => {
                // An error ends a turn only once its task has let go of the flag. The
                // real one tries again for a while, so nobody holds this flag.
                app.session.cancel_flag = Some(std::sync::Arc::default());
                agent_error(&mut app, &a, "no answer").await;
            }
        }
        if !app.session.input_queue.is_empty() {
            app.history_dirty = false;
            assert!(app.has_pending_work(), "{end:?}: a pass is asked for");
            whole_pass(&mut app).await;
        }
        assert!(app.session.input_queue.is_empty(), "{end:?}");
        assert_eq!(last_prompt(&app.session).as_deref(), Some("hello"));
    }
}

/// A turn whose prompt cannot be stored ends without any event.
#[tokio::test]
async fn a_stopped_queue_goes_on_after_a_turn_that_never_started() {
    let (mut app, _a, _dir) = autopilot_behind_a_request().await;
    app.storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE messages;")
        .expect("drop");
    whole_pass(&mut app).await;
    assert_eq!(app.session.input_queue.len(), 1, "one turn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !app.session.input_queue.is_empty() {
        assert!(Instant::now() < deadline, "the queue goes on");
        app.history_dirty = false;
        assert!(app.has_pending_work(), "no event wakes the app");
        tokio::time::sleep(Duration::from_millis(10)).await;
        whole_pass(&mut app).await;
    }
    assert_eq!(last_prompt(&app.session).as_deref(), Some("hello"));
}

/// How the automatic compaction before a prompt ends without a history.
#[derive(Clone, Copy, PartialEq, Debug)]
enum CompactionEnd {
    /// Only its result says so.
    Failed,
    /// Its client could not be prepared: the events of that arrive first.
    EventsThenFailed,
    /// The same, with the result polled before the events arrive.
    FailedThenEvents,
}

const COMPACTION_ENDS: [CompactionEnd; 3] = [
    CompactionEnd::Failed,
    CompactionEnd::EventsThenFailed,
    CompactionEnd::FailedThenEvents,
];

/// An app with session A, selected or parked. In A a prompt with a picture
/// waits for an automatic compaction, with `behind` queued after it, and
/// `draft` was typed meanwhile.
async fn waiting_for_a_compaction(
    selected: bool,
    draft: &str,
    behind: &str,
) -> (Box<App>, String, tempfile::TempDir) {
    let (mut app, a, _b, dir) = a_parked_in_its_project().await;
    if selected {
        app.switch_to_session(&a).expect("select A");
    }
    app::with_open_session_for_tests(&mut app, &a, |app| {
        let view = &mut app.session;
        view.auto_compact_in_progress = true;
        view.compact_in_progress = true;
        view.pending_send_after_compact =
            Some(("the prompt".to_string(), vec!["first.png".into()]));
        view.input_queue
            .push_back(queued(behind, MessageOrigin::User));
        view.input = draft.to_string();
        view.input_cursor = 1.min(draft.len());
        if !draft.is_empty() {
            view.pending_attachments = vec!["second.png".into()];
        }
    });
    (app, a, dir)
}

/// The polls of one housekeeping pass that start turns, in its order.
async fn one_pass(app: &mut App) {
    app.session.autopilot_continued_this_wake = false;
    app.poll_compaction_result();
    app::poll_autopilot_continue_for_tests(app);
    app.resume_queue_after_focus().await;
    app.resume_queue_after_compaction().await;
    app.poll_background_sessions().await;
}

/// Run housekeeping until the window may sleep: a wait for the person must not
/// keep it awake.
async fn sleeps(app: &mut App) {
    let processor = std::sync::Arc::clone(&app.session_processor);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.jobs_last_poll = Instant::now()
            .checked_sub(app::HOUSEKEEPING_INTERVAL)
            .expect("uptime");
        app.housekeeping(&processor).await;
        app.history_dirty = false;
        if !app.has_pending_work() {
            return;
        }
        assert!(Instant::now() < deadline, "nothing to wake for");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn agent_error(app: &mut App, id: &str, error: &str) {
    app.handle_event(Event::AgentError {
        session_id: id.to_string(),
        error: error.to_string(),
    })
    .await;
}

async fn message_end(app: &mut App, id: &str, message_id: &str) {
    app.handle_event(Event::MessageEnd {
        session_id: id.to_string(),
        message_id: message_id.to_string(),
        reason: codemason_agent::event::FinishReason::Stop,
    })
    .await;
}

/// What `prepare_client` publishes when it fails for a compaction.
async fn compaction_error_events(app: &mut App, id: &str) {
    agent_error(app, id, "no answer").await;
    message_end(app, id, "compaction").await;
}

fn deposit_compaction(app: &App, id: &str, result: Result<Vec<Message>, String>) {
    *view_of(app, id).compact_result.lock().expect("slot") = Some(result);
}

/// Let the compaction of the session `id` fail in the way `end`, with a
/// housekeeping pass after each step.
async fn end_without_a_history(app: &mut App, id: &str, end: CompactionEnd) {
    if end == CompactionEnd::EventsThenFailed {
        compaction_error_events(app, id).await;
        one_pass(app).await;
    }
    deposit_compaction(app, id, Err("no answer".to_string()));
    one_pass(app).await;
    if end == CompactionEnd::FailedThenEvents {
        compaction_error_events(app, id).await;
        one_pass(app).await;
    }
}

/// [`waiting_for_a_compaction`], and then it fails.
async fn fail_the_compaction(
    selected: bool,
    draft: &str,
    behind: &str,
    end: CompactionEnd,
) -> (Box<App>, String) {
    let (mut app, a, _dir) = waiting_for_a_compaction(selected, draft, behind).await;
    end_without_a_history(&mut app, &a, end).await;
    (app, a)
}

/// The open session `id`, selected or parked.
fn view_of<'a>(app: &'a App, id: &str) -> &'a SessionView {
    if app.session.session_id.as_deref() == Some(id) {
        &app.session
    } else {
        parked(app, id)
    }
}

/// How many user messages a view shows.
fn prompts(view: &SessionView) -> usize {
    view.messages
        .iter()
        .filter(|message| message.role == codemason_agent::message::Role::User)
        .count()
}

/// Send what is in the input of the selected session, as Enter does.
async fn press_enter(app: &mut App) {
    app.configured_provider = Some(app::ConfiguredProvider {
        id: "test".to_string(),
        name: "test".to_string(),
        source: app::ProviderSource::Database,
    });
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key_event(enter).await;
}

/// The prompt is back in the input of `id`, nothing was sent and the queue
/// waits.
fn assert_prompt_waits(app: &App, id: &str, input: &str, case: &str) {
    let view = view_of(app, id);
    assert_eq!(view.input, input, "{case}");
    assert_eq!(view.input_queue.len(), 1, "{case}: the queue waits");
    assert_eq!(prompts(view), 0, "{case}: nothing was sent");
    assert!(view.cancel_flag.is_none(), "{case}: no turn runs");
}

/// The prompt that waited for a compaction is not lost when that fails, and
/// what was queued after it does not go out before it.
#[tokio::test]
async fn a_failed_compaction_gives_the_waiting_prompt_back() {
    let cases = [
        ("", "the prompt", vec!["first.png"]),
        (
            "typed since",
            "the prompt\n\ntyped since",
            vec!["first.png", "second.png"],
        ),
    ];
    for end in COMPACTION_ENDS {
        for selected in [true, false] {
            for (draft, input, pictures) in &cases {
                let case = format!("{end:?}, selected {selected}, draft {draft:?}");
                let (mut app, a) = fail_the_compaction(selected, draft, "go on", end).await;
                assert_prompt_waits(&app, &a, input, &case);
                let view = view_of(&app, &a);
                assert_eq!(view.input_cursor, input.chars().count(), "{case}");
                let kept: Vec<_> = pictures.iter().map(std::path::PathBuf::from).collect();
                assert_eq!(view.pending_attachments, kept, "{case}");
                assert!(view.pending_send_after_compact.is_none(), "{case}");
                let said = "your prompt is back in the input";
                if selected {
                    assert!(app.status.contains(said), "{case}: {}", app.status);
                } else {
                    let shown = transcript(view);
                    assert_eq!(shown.matches(said).count(), 1, "{case}: {shown}");
                    assert!(view.unread, "{case}");
                    assert_eq!(app.session.input, "", "{case}: not in B");
                }

                // Sending it goes on with the queue after it.
                app.switch_to_session(&a).expect("select A");
                press_enter(&mut app).await;
                one_pass(&mut app).await;
                let sent = last_prompt(&app.session).expect("a prompt");
                assert!(sent.ends_with(input), "{case}: {sent}");
                assert_eq!(app.session.input_queue.len(), 1, "{case}: after its turn");
                message_end(&mut app, &a, "m").await;
                assert_eq!(
                    last_prompt(&app.session).as_deref(),
                    Some("go on"),
                    "{case}"
                );
                assert_eq!(prompts(&app.session), 2, "{case}");
            }
        }
    }
}

/// Autopilot does not send its own message over the prompt that came back,
/// and goes on with the turn of that prompt.
#[tokio::test]
async fn autopilot_waits_for_the_prompt_that_came_back() {
    for end in COMPACTION_ENDS {
        for selected in [true, false] {
            let case = format!("{end:?}, selected {selected}");
            let (mut app, a, _dir) = waiting_for_a_compaction(selected, "", "go on").await;
            app::with_open_session_for_tests(&mut app, &a, |app| {
                app.session.autopilot_enabled = true;
            });
            end_without_a_history(&mut app, &a, end).await;
            assert_prompt_waits(&app, &a, "the prompt", &case);

            // The end of another turn arms it, and it still waits.
            message_end(&mut app, &a, "other").await;
            one_pass(&mut app).await;
            assert_prompt_waits(&app, &a, "the prompt", &case);
            sleeps(&mut app).await;
            assert_prompt_waits(&app, &a, "the prompt", &case);

            app.switch_to_session(&a).expect("select A");
            press_enter(&mut app).await;
            one_pass(&mut app).await;
            assert_eq!(prompts(&app.session), 1, "{case}: one turn");
        }
    }
}

/// Pick the next queued entry in the queue menu, or with `/queue next` from the
/// palette, which puts the input back after the command.
async fn pick_next(app: &mut App, command: bool) {
    if command {
        let input = app.session.input.clone();
        app.execute_slash_command("/queue next").await;
        app.session.input = input;
    } else {
        app.queue_menu_select_next().await;
    }
}

/// The queue goes on when the person picks its next entry. The prompt is then
/// still in the input, also when autopilot goes on after that.
#[tokio::test]
async fn the_next_entry_can_be_picked_before_the_prompt_that_came_back() {
    for command in [false, true] {
        let (mut app, a) = fail_the_compaction(true, "", "go on", CompactionEnd::Failed).await;
        app.session.autopilot_enabled = true;
        pick_next(&mut app, command).await;
        one_pass(&mut app).await;
        assert_eq!(last_prompt(&app.session).as_deref(), Some("go on"));
        assert_eq!(prompts(&app.session), 1, "command {command}: one turn");
        message_end(&mut app, &a, "m").await;
        one_pass(&mut app).await;
        assert_eq!(prompts(&app.session), 2, "autopilot goes on");
        assert_eq!(app.session.input, "the prompt", "command {command}");
    }
}

/// `Next` picked while another turn runs is done when that ends.
#[tokio::test]
async fn next_during_another_turn_runs_before_the_prompt_that_came_back() {
    for command in [false, true] {
        let (mut app, a) = fail_the_compaction(true, "", "go on", CompactionEnd::Failed).await;
        app.session.is_processing = true;
        pick_next(&mut app, command).await;
        assert_eq!(prompts(&app.session), 0, "command {command}");
        message_end(&mut app, &a, "other").await;
        assert_eq!(last_prompt(&app.session).as_deref(), Some("go on"));
        assert_eq!(app.session.input, "the prompt", "command {command}");
    }
}

/// Clearing the queue ends the wait: a message queued later is not held.
#[tokio::test]
async fn a_cleared_queue_does_not_wait_for_the_prompt_that_came_back() {
    let (mut app, a) = fail_the_compaction(true, "", "go on", CompactionEnd::Failed).await;
    app.clear_input_queue();
    app.session
        .input_queue
        .push_back(queued("later", MessageOrigin::User));
    message_end(&mut app, &a, "other").await;
    assert_eq!(last_prompt(&app.session).as_deref(), Some("later"));
    assert_eq!(app.session.input, "the prompt");
}

/// A person who erases the prompt does not want to send it: nothing is left
/// to wait for.
#[tokio::test]
async fn erasing_the_prompt_that_came_back_lets_the_queue_go_on() {
    for selected in [true, false] {
        let (mut app, a) = fail_the_compaction(selected, "", "go on", CompactionEnd::Failed).await;
        sleeps(&mut app).await;
        app::with_open_session_for_tests(&mut app, &a, |app| {
            app.session.input = " \n".to_string();
            app.session.input_cursor = 2;
        });
        assert!(app.has_pending_work(), "selected {selected}: a pass runs");
        one_pass(&mut app).await;
        let view = view_of(&app, &a);
        assert_eq!(last_prompt(view).as_deref(), Some("go on"));
        assert_eq!(prompts(view), 1, "selected {selected}");
    }
}

/// Sent while another turn runs, the prompt goes to the front of the queue.
#[tokio::test]
async fn the_prompt_that_came_back_is_queued_before_what_waits_for_it() {
    let (mut app, a) = fail_the_compaction(true, "", "go on", CompactionEnd::Failed).await;
    app.session.is_processing = true;
    press_enter(&mut app).await;
    let texts: Vec<_> = app.session.input_queue.iter().map(|e| &e.text).collect();
    assert_eq!(texts, ["the prompt", "go on"]);
    message_end(&mut app, &a, "other").await;
    let sent = last_prompt(&app.session).expect("a prompt");
    assert!(sent.ends_with("the prompt"), "{sent}");
}

/// A command typed in place of the prompt waits its turn.
#[tokio::test]
async fn a_command_in_place_of_the_prompt_that_came_back_is_queued_last() {
    let (mut app, _a) = fail_the_compaction(true, "", "go on", CompactionEnd::Failed).await;
    app.session.is_processing = true;
    app.session.input = "/status".to_string();
    app.session.input_cursor = 7;
    press_enter(&mut app).await;
    let texts: Vec<_> = app.session.input_queue.iter().map(|e| &e.text).collect();
    assert_eq!(texts, ["go on", "/status"]);
}

/// Another turn that ends, or fails, in that session is not the prompt.
#[tokio::test]
async fn another_turn_does_not_run_the_queue_before_the_prompt_that_came_back() {
    for selected in [true, false] {
        for fails in [false, true] {
            let case = format!("selected {selected}, fails {fails}");
            let (mut app, a) =
                fail_the_compaction(selected, "", "go on", CompactionEnd::Failed).await;
            if fails {
                agent_error(&mut app, &a, "another failure").await;
            } else {
                message_end(&mut app, &a, "other").await;
            }
            one_pass(&mut app).await;
            assert_prompt_waits(&app, &a, "the prompt", &case);
        }
    }
}

/// `/update` and others report through an error event of the session. It says
/// nothing about the compaction that runs.
#[tokio::test]
async fn an_unrelated_error_does_not_end_an_automatic_compaction() {
    for selected in [true, false] {
        let case = format!("selected {selected}");
        let (mut app, a, _dir) = waiting_for_a_compaction(selected, "", "go on").await;
        agent_error(&mut app, &a, "update: no release found").await;
        one_pass(&mut app).await;
        let view = view_of(&app, &a);
        assert!(view.pending_send_after_compact.is_some(), "{case}");
        assert!(view.compact_in_progress, "{case}: it still runs");
        assert_eq!(view.input, "", "{case}: not given back");
        assert_eq!(view.input_queue.len(), 1, "{case}");
        assert_eq!(prompts(view), 0, "{case}");
        let shown = transcript(view);
        assert!(!shown.contains("compact failed"), "{case}: {shown}");

        deposit_compaction(&app, &a, Ok(Vec::new()));
        one_pass(&mut app).await;
        one_pass(&mut app).await;
        let view = view_of(&app, &a);
        let sent = last_prompt(view).expect("a prompt");
        assert!(sent.ends_with("the prompt"), "{case}: {sent}");
        assert_eq!(prompts(view), 1, "{case}: sent once");
        assert_eq!(view.input_queue.len(), 1, "{case}: after its turn");
    }
}

/// No prompt waits for a `/compact`, so its failure holds up nothing.
#[tokio::test]
async fn the_queue_goes_on_after_a_manual_compaction_that_fails() {
    for end in COMPACTION_ENDS {
        for selected in [true, false] {
            let case = format!("{end:?}, selected {selected}");
            let (mut app, a, _dir) = waiting_for_a_compaction(selected, "draft", "go on").await;
            app::with_open_session_for_tests(&mut app, &a, |app| {
                app.session.auto_compact_in_progress = false;
                app.session.pending_send_after_compact = None;
            });
            end_without_a_history(&mut app, &a, end).await;
            let view = view_of(&app, &a);
            assert_eq!(last_prompt(view).as_deref(), Some("go on"), "{case}");
            assert_eq!(prompts(view), 1, "{case}");
            assert_eq!(view.input, "draft", "{case}");
        }
    }
}

/// A compaction whose task ends without a result has failed too.
#[tokio::test]
async fn a_compaction_that_panics_gives_the_waiting_prompt_back() {
    let mut app = Box::new(support::make_app_with_provider(Box::new(PanickingProvider)));
    app.execute_slash_command("/session new").await;
    let id = app.session.session_id.clone().expect("a session");
    let dir = crate::test_temp_dir().expect("temp dir");
    app.cwd_path = dir.path().to_path_buf();
    app.session.selected_model = Some("router/any".to_string());
    app.session.messages.push(Message::user_text(&id, "before"));
    app.execute_slash_command("/compact").await;
    assert!(app.session.compact_in_progress, "{}", app.status);
    app.session.auto_compact_in_progress = true;
    app.session.pending_send_after_compact = Some(("the prompt".to_string(), Vec::new()));
    let deadline = Instant::now() + Duration::from_secs(20);
    while app.session.compact_in_progress {
        assert!(Instant::now() < deadline, "the compaction ends");
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_compaction_result();
    }
    assert_eq!(app.session.input, "the prompt");
    assert!(
        app.status.contains(status_text::COMPACTION_NO_RESULT),
        "{}",
        app.status
    );
}

/// What was typed before the person looked through the history is kept too: it
/// is nowhere else.
#[tokio::test]
async fn a_prompt_given_back_keeps_the_draft_behind_the_history() {
    let (mut app, _a, _b) = app_in_a().await;
    app.session.compact_in_progress = true;
    app.session.auto_compact_in_progress = true;
    app.session.pending_send_after_compact = Some(("the prompt".to_string(), Vec::new()));
    app.session.history_index = Some(0);
    app.session.history_draft = "typed since".to_string();
    app.session.input = "recalled".to_string();
    *app.session.compact_result.lock().expect("slot") = Some(Err("no answer".to_string()));
    app.poll_compaction_result();
    assert_eq!(app.session.input, "the prompt\n\ntyped since\n\nrecalled");
    assert_eq!(app.session.history_index, None);
}

/// Selecting the session does not run a command that is queued after the
/// prompt either.
#[tokio::test]
async fn a_failed_compaction_keeps_a_queued_command_waiting() {
    let (mut app, a) = fail_the_compaction(false, "", "/status", CompactionEnd::Failed).await;
    app.switch_to_session(&a).expect("select A");
    app.resume_queue_after_focus().await;
    app.resume_queue_after_compaction().await;
    assert_eq!(app.session.input_queue.len(), 1);
}

/// As before, a command waits until its session is selected.
#[tokio::test]
async fn a_parked_command_waits_after_compaction() {
    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    let entries = vec![queued("/status", MessageOrigin::User)];
    end_compaction(&mut app, &a, entries).await;
    assert_eq!(parked(&app, &a).input_queue.len(), 1);
    app.switch_to_session(&a).expect("select A");
    app.resume_queue_after_focus().await;
    assert!(app.session.input_queue.is_empty(), "the command ran");
}

/// A queued `Check it` whose request is gone is dropped, and A says so.
#[tokio::test]
async fn a_parked_instruction_that_is_dropped_is_reported() {
    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    let entries = vec![queued(CHECK_IT_PROMPT, MessageOrigin::CheckIt)];
    end_compaction(&mut app, &a, entries).await;
    let view = parked(&app, &a);
    assert!(view.input_queue.is_empty());
    let in_a = transcript(view);
    assert!(in_a.contains("instruction was dropped"), "{in_a}");
    assert!(view.unread, "A is marked unread");
}

#[tokio::test]
async fn a_parked_context_snapshot_is_adopted() {
    let (mut app, a, _b) = app_in_a().await;
    app.session.context_refresh_inflight = true;
    let snapshot = ContextPartitionSnapshot {
        memory_message_count: app.session.messages.len(),
        ..ContextPartitionSnapshot::default()
    };
    *app.session.context_snapshot_result.lock().expect("slot") = Some(snapshot.clone());
    let b = app
        .background
        .iter()
        .next()
        .and_then(|view| view.session_id.clone());
    app.switch_to_session(&b.expect("B")).expect("select B");
    app.poll_background_sessions().await;
    let view = parked(&app, &a);
    assert_eq!(view.context_snapshot_cache, Some(snapshot));
    assert!(!view.context_refresh_inflight, "the next one may start");
}

/// Nobody sees the snapshot of a parked session, so a new one is computed
/// when the session is selected.
#[tokio::test]
async fn a_context_snapshot_is_computed_for_the_selected_session_only() {
    let (mut app, a, b) = app_in_a().await;
    app.switch_to_session(&b).expect("select B");
    app.set_context_panel_shown(true);
    let index = app.background.position(&a).expect("A is parked");
    let view = app.background.view_mut_for_test(index);
    // One of before the last message: it is dropped.
    view.context_refresh_inflight = true;
    *view.context_snapshot_result.lock().expect("slot") = Some(ContextPartitionSnapshot {
        memory_message_count: view.messages.len() + 1,
        ..ContextPartitionSnapshot::default()
    });
    app.poll_background_sessions().await;
    assert!(!parked(&app, &a).context_refresh_inflight);
    app.switch_to_session(&a).expect("select A");
    assert!(
        app.session.context_refresh_inflight,
        "A is read when selected"
    );
}

#[tokio::test]
async fn a_parked_run_cost_banner_ends() {
    let (mut app, a, _b, _dir) = a_parked_in_its_project().await;
    app.status_set_at = None;
    assert_eq!(app.next_timer_due(), None, "nothing is armed");
    let index = app.background.position(&a).expect("A is parked");
    let view = app.background.view_mut_for_test(index);
    view.run_cost_banner = Some("run complete".to_string());
    view.run_cost_banner_at = Some(Instant::now());
    let due = app.next_timer_due().expect("the app wakes for it");
    assert!(due <= Duration::from_secs(15), "{due:?}");
    app.poll_background_sessions().await;
    assert!(parked(&app, &a).run_cost_banner.is_some(), "not yet");

    let shown_at = Instant::now().checked_sub(Duration::from_secs(16));
    app.background.view_mut_for_test(index).run_cost_banner_at = shown_at;
    app.poll_background_sessions().await;
    let view = parked(&app, &a);
    assert!(view.run_cost_banner.is_none() && view.run_cost_banner_at.is_none());
    assert_eq!(app.next_timer_due(), None);
}

// ---------------------------------------------------------------------------
// Research plans
// ---------------------------------------------------------------------------

/// A run of item `name` in `project` that waits for the review of its plan.
async fn waiting_plan(
    app: &mut App,
    project: &str,
    name: &str,
    query: &str,
) -> tokio::task::JoinHandle<PlanDecision> {
    let gate = AppPlanGate {
        gates: app.research_plan_gates.clone(),
        event_bus: app.event_bus.clone(),
        project: project.into(),
    };
    let proposal = PlanProposal {
        name: name.to_string(),
        topic: format!("topic of {name}"),
        queries: vec![query.to_string()],
    };
    let mut rx = app.event_bus.subscribe();
    let run = tokio::spawn(async move { gate.review(proposal).await });
    deliver_plan_notice(app, &mut rx, false).await;
    run
}

/// Hand the next plan notice with this `ended` to the app.
async fn deliver_plan_notice(
    app: &mut App,
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    ended: bool,
) {
    let notice = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = rx.recv().await.expect("the bus stays open");
            if let Event::AgentNotice { message, .. } = &event
                && PlanNotice::from_notice(message).is_some_and(|n| n.ended == ended)
            {
                break event;
            }
        }
    })
    .await
    .expect("the notice is published");
    app.handle_event(notice).await;
}

fn shown_queries(app: &App) -> Option<&str> {
    app.research_plan.as_ref().map(|plan| plan.queries.as_str())
}

#[tokio::test]
async fn two_research_plans_wait_in_turn() {
    let (mut app, _a, _b) = app_in_a().await;
    let first = waiting_plan(&mut app, "/p1", "runtimes", "tokio").await;
    app.research_plan.as_mut().expect("shown").queries = "edited".to_string();

    // The same name in another project, and a third plan.
    let second = waiting_plan(&mut app, "/p2", "runtimes", "smol").await;
    let third = waiting_plan(&mut app, "/p1", "parsers", "nom").await;
    assert_eq!(shown_queries(&app), Some("edited"), "the edits stay");

    app.research_plan_from_dialog(true);
    assert_eq!(
        first.await.expect("first"),
        PlanDecision::Approve(vec!["edited".to_string()])
    );
    assert_eq!(shown_queries(&app), Some("smol"));
    app.research_plan_from_dialog(false);
    assert_eq!(second.await.expect("second"), PlanDecision::Cancel);
    assert_eq!(shown_queries(&app), Some("nom"));
    app.research_plan_from_dialog(true);
    assert!(third.await.is_ok());
    assert_eq!(app.research_plan, None);
}

/// The plan on screen and one that waits both leave when their run ends.
#[tokio::test]
async fn a_research_plan_whose_run_ends_leaves_the_queue() {
    let (mut app, _a, _b) = app_in_a().await;
    let first = waiting_plan(&mut app, "/p1", "runtimes", "tokio").await;
    let second = waiting_plan(&mut app, "/p2", "runtimes", "smol").await;
    let third = waiting_plan(&mut app, "/p2", "parsers", "nom").await;
    let mut rx = app.event_bus.subscribe();

    second.abort();
    deliver_plan_notice(&mut app, &mut rx, true).await;
    assert_eq!(shown_queries(&app), Some("tokio"), "the other one stays");

    first.abort();
    deliver_plan_notice(&mut app, &mut rx, true).await;
    assert_eq!(shown_queries(&app), Some("nom"), "the ended one is skipped");
    app.research_plan_from_dialog(false);
    assert_eq!(third.await.expect("third"), PlanDecision::Cancel);
    assert_eq!(app.research_plan, None);
}

/// `/research plan` answers the run of the project it is typed in, also one
/// that waits behind the plan on screen.
#[tokio::test]
async fn a_research_plan_command_answers_its_own_project() {
    let (mut app, _a, _b) = app_in_a().await;
    let mut first = waiting_plan(&mut app, "/p1", "runtimes", "tokio").await;
    let here = app.cwd_path.display().to_string();
    let second = waiting_plan(&mut app, &here, "runtimes", "smol").await;
    app.research_plan_decide("runtimes", PlanDecision::Cancel)
        .expect("a run waits here");
    assert_eq!(second.await.expect("second"), PlanDecision::Cancel);
    assert_eq!(shown_queries(&app), Some("tokio"));
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut first)
            .await
            .is_err(),
        "the run of the other project still waits"
    );
    app.research_plan_from_dialog(false);
    assert!(first.await.is_ok());
    assert_eq!(app.research_plan, None, "the decided one is not shown");
}

/// The command answers a run of the current project only, so the status line
/// offers it for those and names the project of another.
#[tokio::test]
async fn the_status_line_of_a_research_plan_names_another_project() {
    let (mut app, _a, _b) = app_in_a().await;
    let _other = waiting_plan(&mut app, "/work/p1", "runtimes", "tokio").await;
    assert_eq!(
        app.status,
        status_text::research_plan_waits_elsewhere("runtimes", "/work/p1")
    );
    assert!(!app.status.contains("/research plan"), "{}", app.status);
    let here = app.cwd_path.display().to_string();
    let _own = waiting_plan(&mut app, &here, "runtimes", "smol").await;
    assert_eq!(app.status, status_text::research_plan_waits("runtimes"));
}
