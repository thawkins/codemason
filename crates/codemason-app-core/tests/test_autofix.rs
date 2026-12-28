//! `/autofix` pull/merge request binding, the browser opener and Auto-fix
//! trigger routing (spec SESSIONMENU M4-M5, T4.3-T4.4, T5.2-T5.3).
//!
//! No network: binding rows are written straight to storage, the one
//! command that would look a request up is run against a project without a
//! remote, which is refused before any lookup, and triggers are fed to the
//! app as events (the watcher itself is not started).

use std::path::PathBuf;

use codemason_agent::event::{Event, RequestIdentity};
use codemason_agent::project::requests::{BindOutcome, RequestInfo, RequestState};
use codemason_agent::project::{ProjectRemote, RemoteKind};
use codemason_app_core::app::App;
use codemason_app_core::app::autofix::{bind_message, parse_request_ref};
use codemason_app_core::open_in::{LaunchEnv, url_spec};
use codemason_app_core::status_text;
use codemason_storage::SessionRequest;

#[path = "support/mod.rs"]
mod support;

fn remote(kind: RemoteKind, repo_path: &str) -> ProjectRemote {
    let host = match kind {
        RemoteKind::GitHub => "github.com",
        RemoteKind::GitLab => "gitlab.example.com",
    };
    ProjectRemote {
        kind,
        host: host.to_string(),
        path: repo_path.to_string(),
        url: String::new(),
        remote_name: "origin".to_string(),
        default_branch: None,
    }
}

/// An app with one open session; returns its id.
async fn app_with_session() -> (App, String) {
    let mut app = support::make_app();
    app.execute_slash_command("/session list").await;
    let id = app.session.session_id.clone().expect("session");
    (app, id)
}

fn binding(session_id: &str) -> SessionRequest {
    SessionRequest {
        session_id: session_id.to_string(),
        forge: "gitlab".to_string(),
        host: "gitlab.example.com".to_string(),
        repo: "group/project".to_string(),
        number: 5,
        title: "Fix the thing".to_string(),
        web_url: "https://gitlab.example.com/group/project/-/merge_requests/5".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    }
}

fn last_message(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default()
}

/// A fresh git checkout without a remote, unique to `name`. It must be a
/// checkout of its own: a plain directory under `target/temp` belongs to
/// this repository's work tree and would resolve to its real remote.
fn checkout_without_remote(name: &str) -> PathBuf {
    support::scratch_checkout("autofix", name)
}

/// [`checkout_without_remote`] with `branch` checked out, so only `git` can say
/// which branch the directory is on.
fn checkout_on_branch(name: &str, branch: &str) -> PathBuf {
    let dir = checkout_without_remote(name);
    let status = std::process::Command::new("git")
        .args(["checkout", "--quiet", "-b", branch])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("git checkout");
    assert!(status.success(), "git checkout -b {branch}");
    dir
}

#[test]
fn test_autofix_parse_request_ref_numbers_and_urls() {
    let github = remote(RemoteKind::GitHub, "acme/app");
    let gitlab = remote(RemoteKind::GitLab, "group/sub/project");
    assert_eq!(parse_request_ref("12", &github), Ok(12));
    assert_eq!(parse_request_ref("#12", &github), Ok(12));
    assert_eq!(parse_request_ref("!7", &gitlab), Ok(7));
    assert_eq!(
        parse_request_ref("https://github.com/acme/app/pull/34/files", &github),
        Ok(34)
    );
    assert_eq!(
        parse_request_ref(
            "https://gitlab.example.com/group/sub/project/-/merge_requests/8#note_1",
            &gitlab
        ),
        Ok(8)
    );
    assert!(parse_request_ref("0", &github).is_err());
    assert!(
        parse_request_ref("https://github.com/acme/app/pull/0", &github).is_err(),
        "the forges number their requests from 1, so `/pull/0` names nothing and must not \
         be looked up and bound"
    );
    assert!(
        parse_request_ref(
            "https://gitlab.example.com/group/sub/project/-/merge_requests/0",
            &gitlab
        )
        .is_err(),
        "nor is `/-/merge_requests/0` a merge request"
    );
    assert!(parse_request_ref("abc", &github).is_err());
    let other_repo = parse_request_ref("https://github.com/other/app/pull/1", &github);
    assert!(
        other_repo.is_err_and(|e| e.contains("acme/app")),
        "a URL of another repository is refused"
    );
    assert!(
        parse_request_ref("https://github.com/x/acme/app/pull/12", &github).is_err(),
        "the repository is the whole path, not a suffix of it: this URL merely *ends* \
         with `/acme/app` and names `x/acme/app`"
    );
    assert!(
        parse_request_ref("https://github.com/acme/app/sub/pull/12", &github).is_err(),
        "and a sub-path of the repository is not the repository either"
    );
    assert!(
        parse_request_ref("https://github.com/acme/app/issues/3", &github).is_err(),
        "an issue URL is not a pull request"
    );
    let enterprise = ProjectRemote {
        host: "github.example.com".to_string(),
        ..remote(RemoteKind::GitHub, "acme/app")
    };
    assert_eq!(
        parse_request_ref("https://github.example.com/acme/app/pull/5", &enterprise),
        Ok(5)
    );
    let other_host = parse_request_ref("https://github.com/acme/app/pull/5", &enterprise);
    assert!(
        other_host.is_err_and(|e| e.contains("github.example.com")),
        "a URL on another host is refused even with the same owner/repo"
    );
}

#[test]
fn test_autofix_url_spec_opens_only_web_urls() {
    let env = |os: &str| LaunchEnv {
        os: os.to_string(),
        vars: std::collections::HashMap::new(),
        path: Vec::new(),
    };
    let url = "https://github.com/acme/app/pull/1";
    for (os, program) in [
        ("linux", "xdg-open"),
        ("macos", "open"),
        ("windows", "explorer"),
    ] {
        let spec = url_spec(url, &env(os)).expect(os);
        assert_eq!(spec.program, program, "{os}");
        assert_eq!(spec.args, [url], "{os}");
    }
    assert!(url_spec("file:///etc/passwd", &env("linux")).is_none());
    assert!(url_spec("--help", &env("linux")).is_none());
}

#[tokio::test]
async fn test_autofix_status_shows_binding_and_unbind_clears_it() {
    let (mut app, id) = app_with_session().await;
    app.storage
        .set_session_request(&binding(&id))
        .expect("bind");

    app.execute_slash_command("/autofix status").await;
    let status = last_message(&app);
    assert!(status.contains("MR !5"), "{status}");
    assert!(status.contains("Fix the thing"), "{status}");
    assert!(status.contains("merge_requests/5"), "{status}");

    app.execute_slash_command("/autofix unbind").await;
    assert!(last_message(&app).contains("Unbound from MR !5"));
    assert!(app.storage.session_request(&id).expect("read").is_none());

    app.execute_slash_command("/autofix unbind").await;
    assert!(last_message(&app).contains("not bound"));
}

#[tokio::test]
async fn test_autofix_status_does_not_read_the_checked_out_branch_itself() {
    // D-01: `/autofix status` resolved the session's branch before it answered.
    // For a session with no checkout record the answer is in the directory, and
    // reading it is a `git symbolic-ref` process - run, until this was fixed, on
    // the thread that took the key. The command therefore cannot name a branch
    // it has not read: it speaks of "this session's branch", and the worker that
    // does read it names it in its notice.
    let mut app = support::make_app();
    let dir = checkout_on_branch("deferred-branch", "autofix-deferred");
    app.storage
        .create_session("s-deferred", &dir.display().to_string())
        .expect("session");
    app.session.session_id = Some("s-deferred".to_string());
    app.session.directory = dir;
    assert!(
        app.storage
            .session_checkout("s-deferred")
            .expect("read")
            .and_then(|checkout| checkout.branch)
            .is_none(),
        "the fixture's session has no recorded branch"
    );

    app.execute_slash_command("/autofix status").await;
    let status = last_message(&app);
    assert!(
        status.contains("this session's branch"),
        "the reply cannot name a branch it has not read: {status}"
    );
    assert!(
        !status.contains("autofix-deferred"),
        "the reply named the checked-out branch, so it read git before answering: {status}"
    );
}

#[tokio::test]
async fn test_autofix_on_and_off_mark_the_panel_stale() {
    // The panel re-reads its rows every couple of seconds; `/autofix on|off`
    // changes them, so it must ask for a re-read now, as the Auto-merge toggle
    // does, rather than show the old state until the next periodic read.
    let (mut app, id) = app_with_session().await;
    app.storage
        .set_session_request(&binding(&id))
        .expect("bind");
    for command in ["/autofix on", "/autofix off"] {
        app.autofix_panel_read_at = Some(std::time::Instant::now());
        app.execute_slash_command(command).await;
        assert!(
            app.autofix_panel_read_at.is_none(),
            "{command} leaves the panel's last read current"
        );
    }
}

#[tokio::test]
async fn test_autofix_trigger_after_autofix_off_is_dropped() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    // The watcher published this wake-up just before the user turned
    // Auto-fix off; it must not start a turn now.
    app.storage
        .set_session_autofix(&id, false)
        .expect("autofix off");
    app.session.is_processing = true;
    app.handle_event(trigger(&id, "ci", "PR auto-fix: CI failed", "Fix CI."))
        .await;
    assert!(app.session.input_queue.is_empty(), "nothing is sent");
}

#[tokio::test]
async fn test_autofix_queued_wake_up_is_dropped_when_autofix_goes_off() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    // The wake-up waits behind a running turn, and a user message behind it.
    app.session.is_processing = true;
    app.handle_event(trigger(&id, "ci", "PR auto-fix: CI failed", "Fix CI."))
        .await;
    app.session
        .input_queue
        .push_back(codemason_app_core::app::QueuedInput {
            text: "/status".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    assert_eq!(app.session.input_queue.len(), 2);

    // Auto-fix is turned off before the turn ends.
    app.storage
        .set_session_autofix(&id, false)
        .expect("autofix off");
    app.session.is_processing = false;
    app.advance_input_queue().await;
    assert!(
        app.session.input_queue.is_empty(),
        "the stale wake-up is dropped and the user's entry still runs"
    );
    assert!(
        !app.session
            .messages
            .iter()
            .any(|m| m.text_content().contains("Fix CI.")),
        "the stale wake-up never became a turn"
    );
}

#[tokio::test]
async fn test_autofix_unbind_forgets_the_status_summary() {
    let (mut app, id) = app_with_session().await;
    app.storage
        .set_session_request(&binding(&id))
        .expect("bind");
    app.handle_event(trigger(&id, "paused", "MR !5 auto-fix paused", ""))
        .await;
    assert!(app.autofix_status.contains_key(&id));

    app.execute_slash_command("/autofix unbind").await;
    assert!(
        !app.autofix_status.contains_key(&id),
        "the status bar must not keep describing a request that is no longer bound"
    );
}

#[tokio::test]
async fn test_autofix_bind_without_remote_and_unknown_subcommand() {
    let (mut app, _id) = app_with_session().await;
    app.session.directory = checkout_without_remote("no_remote");

    app.execute_slash_command("/autofix bind 3").await;
    let failure = last_message(&app);
    assert!(
        failure.contains("[err]") && failure.contains("no GitHub or GitLab remote"),
        "a failed bind says why in the transcript, not only in a status line that expires: \
         {failure}"
    );
    assert_eq!(
        app.status,
        status_text::autofix("bind"),
        "the status line names the command"
    );

    app.execute_slash_command("/autofix frobnicate").await;
    assert!(
        last_message(&app).contains(&status_text::subcommand_unknown("autofix", "frobnicate")),
        "{}",
        last_message(&app)
    );

    app.execute_slash_command("/autofix help").await;
    assert!(last_message(&app).contains("/autofix bind"));
}

#[tokio::test]
async fn test_autofix_help_takes_an_argument_and_other_arms_refuse_one() {
    let (mut app, id) = app_with_session().await;
    app.storage
        .set_session_request(&binding(&id))
        .expect("bind");

    // `/autofix help me` asks for help about `me`, and gets the help text
    // rather than `unknown subcommand`.
    app.execute_slash_command("/autofix help me").await;
    assert!(
        last_message(&app).contains("/autofix unbind"),
        "{}",
        last_message(&app)
    );

    // A word the subcommand cannot use is refused, not silently dropped.
    for command in ["/autofix unbind now", "/autofix on please"] {
        app.execute_slash_command(command).await;
        let reply = last_message(&app);
        assert!(
            reply.contains("[err]") && reply.contains("takes no argument"),
            "{command}: {reply}"
        );
    }
    assert!(
        app.storage.session_request(&id).expect("read").is_some(),
        "`/autofix unbind now` must not have unbound anything"
    );
    assert!(
        app.storage
            .session_autofix(&id)
            .expect("read")
            .is_none_or(|state| !state.enabled),
        "and `/autofix on please` must not have turned anything on"
    );
}

#[tokio::test]
async fn test_autofix_status_reports_an_archived_session() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);

    app.execute_slash_command("/autofix status").await;
    assert!(
        !last_message(&app).contains("archived"),
        "a live session is not reported as archived: {}",
        last_message(&app)
    );

    app.storage.archive_session(&id).expect("archive");
    app.execute_slash_command("/autofix status").await;
    let status = last_message(&app);
    assert!(
        status.contains("Session archived"),
        "the watcher skips an archived session's binding, so `Auto-fix: on` alone is \\\n         the wrong answer: {status}"
    );
}

#[tokio::test]
async fn test_autofix_trigger_for_a_replaced_binding_is_dropped() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    // The watcher read MR !5 and published this a moment ago. In the meantime
    // the agent opened a pull request, which rebound the session.
    let stale = identity_of(&id);
    app.storage
        .set_session_request(&github_binding(&id))
        .expect("rebind");
    app.storage
        .set_session_autofix(&id, true)
        .expect("autofix on");
    app.session.is_processing = true;

    app.handle_event(trigger_for(
        &id,
        stale,
        "ci",
        "MR !5 auto-fix: CI failed",
        "Fix the CI of MR !5.",
    ))
    .await;

    assert!(
        app.session.input_queue.is_empty(),
        "the previous request's prompt must not be delivered into a turn about the new one"
    );
    assert!(
        !app.session
            .messages
            .iter()
            .any(|m| m.text_content().contains("MR !5")),
        "and it must not appear in the transcript either"
    );

    // The same wake-up for the request the session *is* bound to is delivered.
    let current = RequestIdentity {
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "acme/app".to_string(),
        number: 12,
    };
    app.handle_event(trigger_for(
        &id,
        current,
        "ci",
        "PR #12 auto-fix: CI failed",
        "Fix the CI of PR #12.",
    ))
    .await;
    assert_eq!(
        app.session.input_queue.front().map(|q| q.text.as_str()),
        Some("Fix the CI of PR #12.")
    );
}

#[tokio::test]
async fn test_autofix_bind_of_a_merged_request_warns_that_nothing_will_watch_it() {
    let merged = RequestInfo {
        number: 12,
        title: "Add menu".to_string(),
        web_url: "https://github.com/acme/app/pull/12".to_string(),
        source_branch: "menu".to_string(),
        target_branch: "main".to_string(),
        state: RequestState::Merged,
        diff_stats: None,
        problem: codemason_storage::RequestProblem::default(),
        ci_known: true,
        head_sha: None,
    };
    let notice = bind_message(
        RemoteKind::GitHub,
        None,
        &BindOutcome::Bound(merged.clone()),
    );
    assert!(notice.contains("Bound to PR #12"), "{notice}");
    assert!(
        notice.contains("It is merged, so there is nothing to watch."),
        "the same words `/autofix on` uses: {notice}"
    );

    // An open request reads as a plain success.
    let open = RequestInfo {
        state: RequestState::Open,
        ..merged
    };
    let notice = bind_message(RemoteKind::GitHub, None, &BindOutcome::Bound(open));
    assert!(notice.contains("Bound to PR #12"), "{notice}");
    assert!(!notice.contains("nothing to watch"), "{notice}");
}

/// An app with two sessions, `a` in the background and `b` focused.
async fn app_with_two_sessions() -> (App, String, String) {
    let (mut app, a) = app_with_session().await;
    std::thread::sleep(std::time::Duration::from_millis(5));
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("session B");
    (app, a, b)
}

fn github_binding(session_id: &str) -> SessionRequest {
    SessionRequest {
        session_id: session_id.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "acme/app".to_string(),
        number: 12,
        title: "Add menu".to_string(),
        web_url: "https://github.com/acme/app/pull/12".to_string(),
        head_branch: "menu".to_string(),
        state: "open".to_string(),
    }
}

/// Binds session `id` with Auto-fix on, as it is for every trigger the
/// watcher publishes.
fn watch(app: &App, id: &str) {
    app.storage.set_session_request(&binding(id)).expect("bind");
    app.storage
        .set_session_autofix(id, true)
        .expect("autofix on");
}

/// The identity a wake-up carries: `watch` binds [`binding`], so that is the
/// request the watcher would have published it for.
fn identity_of(session_id: &str) -> RequestIdentity {
    let bound = binding(session_id);
    RequestIdentity {
        forge: bound.forge,
        host: bound.host,
        repo: bound.repo,
        number: bound.number,
    }
}

fn trigger(session_id: &str, kind: &str, summary: &str, prompt: &str) -> Event {
    trigger_for(session_id, identity_of(session_id), kind, summary, prompt)
}

/// A wake-up for an explicitly named request, so a test can publish one the
/// session is no longer bound to.
fn trigger_for(
    session_id: &str,
    request: RequestIdentity,
    kind: &str,
    summary: &str,
    prompt: &str,
) -> Event {
    Event::AutofixTrigger {
        session_id: session_id.to_string(),
        kind: kind.to_string(),
        summary: summary.to_string(),
        prompt: prompt.to_string(),
        request,
    }
}

#[tokio::test]
async fn test_autofix_on_off_and_status() {
    let (mut app, id) = app_with_session().await;
    app.execute_slash_command("/autofix on").await;
    assert!(
        last_message(&app).contains("[err]") && last_message(&app).contains("not bound"),
        "{}",
        last_message(&app)
    );

    app.storage
        .set_session_request(&github_binding(&id))
        .expect("bind");
    app.execute_slash_command("/autofix on").await;
    assert!(last_message(&app).contains("Auto-fix on for PR #12"));
    assert!(
        app.storage
            .session_autofix(&id)
            .expect("read")
            .expect("bound")
            .enabled
    );

    app.execute_slash_command("/autofix status").await;
    let status = last_message(&app);
    assert!(status.contains("Auto-fix: on"), "{status}");

    app.execute_slash_command("/autofix off").await;
    assert!(last_message(&app).contains("Auto-fix off for PR #12"));
    assert!(
        !app.storage
            .session_autofix(&id)
            .expect("read")
            .expect("bound")
            .enabled
    );
}

#[tokio::test]
async fn test_autofix_merge_on_and_off() {
    // Auto-merge had a menu entry and no command, and the help said merging
    // needs Auto-merge on without saying how to turn it on.
    let (mut app, id) = app_with_session().await;
    app.storage
        .set_session_request(&github_binding(&id))
        .expect("bind");
    let automerge = |app: &App| {
        app.storage
            .session_autofix(&id)
            .expect("read")
            .expect("bound")
            .automerge
    };

    app.execute_slash_command("/autofix merge on").await;
    assert!(
        last_message(&app).contains("Auto-merge on for PR #12"),
        "{}",
        last_message(&app)
    );
    assert!(automerge(&app));
    // `on` twice is still on: the command sets, the menu entry toggles.
    app.execute_slash_command("/autofix merge on").await;
    assert!(automerge(&app));

    app.execute_slash_command("/autofix merge off").await;
    assert!(last_message(&app).contains("Auto-merge off for PR #12"));
    assert!(!automerge(&app));

    app.execute_slash_command("/autofix merge sideways").await;
    assert!(
        last_message(&app).contains("[err]") && last_message(&app).contains("merge on"),
        "{}",
        last_message(&app)
    );
    app.execute_slash_command("/autofix help").await;
    assert!(last_message(&app).contains("/autofix merge on"));
}

#[tokio::test]
async fn test_autofix_trigger_queues_for_busy_background_session() {
    let (mut app, a, b) = app_with_two_sessions().await;
    watch(&app, &a);
    let index = app.background.position(&a).expect("A in background");
    app.background.view_mut_for_test(index).is_processing = true;
    app.status = "typing".to_string();

    let prompt = "Auto-fix: CI failed on PR #12. Fix it, commit and push.";
    app.handle_event(trigger(
        &a,
        "ci",
        "PR #12 auto-fix: CI failed (attempt 1/3)",
        prompt,
    ))
    .await;

    assert_eq!(
        app.session.session_id.as_deref(),
        Some(b.as_str()),
        "B stays focused"
    );
    assert_eq!(app.status, "typing", "the focused status line is untouched");
    assert!(app.session.permission_queue.is_empty(), "no dialog over B");
    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("A still open");
    assert_eq!(
        view.input_queue.front().map(|q| q.text.as_str()),
        Some(prompt),
        "the busy session gets the prompt queued"
    );
    assert!(view.unread, "A is marked for attention");
    assert!(
        app.storage
            .unread_session_ids()
            .expect("unread")
            .contains(&a)
    );
    assert_eq!(
        app.autofix_status.get(&a).map(String::as_str),
        Some("PR #12 auto-fix: CI failed (attempt 1/3)")
    );
}

/// A wake-up is shown in the window of its session, which is unread unless
/// that window has the keyboard. The main window's line stays, also when the
/// session is the selected one.
#[tokio::test]
async fn test_autofix_trigger_is_shown_in_the_window_of_its_session() {
    for (parked, focused) in [(true, false), (true, true), (false, false), (false, true)] {
        let (mut app, a, b) = app_with_two_sessions().await;
        let id = if parked { &a } else { &b };
        watch(&app, id);
        app.open_session_window(id).expect("window");
        let entered = app.enter_session(id).expect("enter");
        app.session.is_processing = true;
        app.leave_session(entered);
        app.note_focused_window(focused.then_some(id.as_str()));
        app.status = "typing".to_string();

        app.handle_event(trigger(id, "ci", "PR #12 auto-fix: CI failed", "Fix it."))
            .await;

        assert_eq!(app.status, "typing");
        let entered = app.enter_session(id).expect("enter");
        assert_eq!(app.status, "PR #12 auto-fix: CI failed");
        assert_eq!(app.session.unread, !focused);
        app.leave_session(entered);
    }
}

#[tokio::test]
async fn test_autofix_trigger_queues_for_busy_background_session_but_not_past_the_cap() {
    // A busy session takes the wake-up in its input queue, which is capped
    // (spec `inputqueue` FR-004/FR-015). The wake-up must obey the same cap the
    // user's own submissions do: otherwise an unresponsive session collects
    // wake-ups without bound and each later runs as a turn.
    let (mut app, a, _b) = app_with_two_sessions().await;
    watch(&app, &a);
    let index = app.background.position(&a).expect("A in background");
    app.background.view_mut_for_test(index).is_processing = true;
    app.input_queue_capacity = 1;

    for attempt in 1..=2 {
        app.handle_event(trigger(
            &a,
            "ci",
            "PR #12 auto-fix: CI failed",
            &format!("Auto-fix: CI failed (attempt {attempt})"),
        ))
        .await;
    }

    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("A still open");
    assert_eq!(
        view.input_queue.len(),
        1,
        "the queue stops at the configured capacity"
    );
    assert_eq!(
        view.input_queue.front().map(|q| q.text.as_str()),
        Some("Auto-fix: CI failed (attempt 1)"),
        "the first wake-up is the one kept"
    );
    assert!(
        app.autofix_status
            .get(&a)
            .is_some_and(|s| s.contains("input queue is full")),
        "the dropped wake-up is visible rather than silent: {:?}",
        app.autofix_status.get(&a)
    );
}

#[tokio::test]
async fn test_autofix_trigger_opens_closed_session_and_reports_merge() {
    let (mut app, a, b) = app_with_two_sessions().await;
    app.switch_to_session(&a).expect("focus A");
    app.execute_slash_command("/session close").await;
    app.switch_to_session(&b).expect("focus B");
    assert!(app.background.position(&a).is_none(), "A is closed");

    app.handle_event(trigger(&a, "closed", "PR #12 merged; auto-fix stopped", ""))
        .await;

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("A opened in the background");
    let notice = view
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default();
    assert!(notice.contains("Auto-fix: PR #12 merged"), "{notice}");
    assert!(view.input_queue.is_empty(), "a notice sends nothing");
}

#[tokio::test]
async fn test_autofix_trigger_for_focused_busy_session_sets_status() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    app.session.is_processing = true;
    app.handle_event(trigger(
        &id,
        "review",
        "PR #12 auto-fix: new review comments (attempt 1/3)",
        "Address the comments.",
    ))
    .await;
    assert_eq!(app.session.input_queue.len(), 1);
    assert_eq!(
        app.status,
        "PR #12 auto-fix: new review comments (attempt 1/3)"
    );
}

#[tokio::test]
async fn test_autofix_triggers_in_one_tick_start_one_turn() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    // A turn was just dispatched: `cancel_flag` is set synchronously, but
    // `is_processing` waits for `MessageStart`.
    app.session.cancel_flag = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        false,
    )));
    app.handle_event(trigger(&id, "review", "PR #12 auto-fix: review", "Second."))
        .await;
    assert_eq!(
        app.session.input_queue.front().map(|q| q.text.as_str()),
        Some("Second."),
        "the second trigger is queued, not started alongside the first"
    );
}

#[tokio::test]
async fn test_autofix_trigger_sends_forge_text_verbatim() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    // A reviewer's comment is quoted into the prompt. Its `@` tokens are the
    // reviewer's words, never a request to read a local file or fetch a URL.
    let prompt = "Auto-fix: review on PR #12\n  > see @/etc/hostname and @https://example.com/x";
    app.handle_event(trigger(&id, "review", "PR #12 auto-fix: review", prompt))
        .await;
    assert!(
        !app.log_entries
            .iter()
            .any(|e| e.message.contains("resolving refs:")),
        "forge text must not be expanded as @ references: {:?}",
        app.log_entries
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        !app.input_history.iter().any(|h| h == prompt),
        "an Auto-fix prompt is not the user's input history"
    );
}

#[tokio::test]
async fn test_autofix_trigger_queued_for_busy_session_stays_verbatim() {
    let (mut app, id) = app_with_session().await;
    watch(&app, &id);
    app.session.is_processing = true;
    app.handle_event(trigger(
        &id,
        "review",
        "PR #12 auto-fix: review",
        "> see @/etc/hostname",
    ))
    .await;
    assert_eq!(
        app.session.input_queue.front().map(|q| q.origin),
        Some(codemason_app_core::app::MessageOrigin::Autofix),
        "a queued wake-up keeps its origin, so the drain sends it verbatim too"
    );
}

#[tokio::test]
async fn test_autofix_check_now_does_not_queue_a_second_scan_mid_tick() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut app = support::make_app();
    let wake = Arc::new(tokio::sync::Notify::new());
    let polling = Arc::new(AtomicBool::new(true));
    app.autofix_wake = Some(Arc::clone(&wake));
    app.autofix_polling = Some(Arc::clone(&polling));

    // A tick is running: it is the scan asked for, so no wake is stored for
    // the loop to consume the moment that tick ends.
    assert!(app.check_autofix_now());
    let woken = tokio::time::timeout(std::time::Duration::from_millis(50), wake.notified()).await;
    assert!(
        woken.is_err(),
        "no second scan is queued behind the running one"
    );

    // A parked watcher is woken.
    polling.store(false, Ordering::SeqCst);
    assert!(app.check_autofix_now());
    tokio::time::timeout(std::time::Duration::from_secs(1), wake.notified())
        .await
        .expect("a parked watcher is woken");
}

/// The watcher heartbeat [`codemason_agent::autofix::HEARTBEAT_KEY`] holds,
/// which every tick rewrites: its `last_tick_at` is what proves a tick ran.
fn heartbeat(app: &App) -> Option<String> {
    let json = app
        .storage
        .get_setting(codemason_agent::autofix::HEARTBEAT_KEY)
        .expect("read the heartbeat")?;
    let beat: serde_json::Value = serde_json::from_str(&json).expect("parse the heartbeat");
    beat.get("last_tick_at")
        .and_then(|at| at.as_str())
        .map(str::to_string)
}

/// Waits for the watcher to store a heartbeat whose `last_tick_at` is not
/// `before`, and returns it.
async fn next_heartbeat(app: &App, before: Option<&str>) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let beat = heartbeat(app);
        if beat.as_deref() != before && beat.is_some() {
            return beat.expect("a heartbeat");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the watcher did not poll; heartbeat stayed {before:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn test_autofix_check_now_starts_a_watcher_and_scans_once() {
    // The Auto-fix panel's **Check now** asks the watcher to poll at once
    // instead of at its next scheduled tick, and one click must cost one round
    // of forge calls. A watcher that has to be started is the case that gets
    // this wrong: `AutofixWatcher::spawn` runs `tick()` before its first wait,
    // so notifying it as well leaves a permit that the loop's next wait
    // consumes immediately - two full polls for one click.
    let (mut app, _id) = app_with_session().await;
    assert!(
        app.autofix_wake.is_none(),
        "a fresh app has no watcher until one is asked for"
    );
    let stale = heartbeat(&app);
    assert!(
        app.check_autofix_now(),
        "asking for a scan starts the watcher that performs it"
    );
    let wake = app
        .autofix_wake
        .as_ref()
        .expect("the watcher's wake handle")
        .clone();
    // No permit is left behind: were one stored, this await would complete at
    // once and the loop would tick a second time straight after its first.
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(250), wake.notified())
            .await
            .is_err(),
        "starting the watcher must not queue a second scan behind its own first poll"
    );
    // That first poll really ran: every tick stores the heartbeat.
    let first = next_heartbeat(&app, stale.as_deref()).await;

    // A watcher that is already running is notified, so its loop leaves the
    // wait and polls again - the click after the first one still works.
    assert!(
        app.check_autofix_now(),
        "the running watcher is asked for the scan"
    );
    assert!(
        std::sync::Arc::ptr_eq(&wake, app.autofix_wake.as_ref().expect("handle")),
        "the scan is asked of the running watcher, not a second one"
    );
    let second = next_heartbeat(&app, Some(&first)).await;
    assert_ne!(first, second, "the wake made the running watcher poll");
}

#[test]
fn test_autofix_check_now_reports_when_no_watcher_can_run() {
    // Outside a tokio runtime no watcher can be spawned, so the request must
    // report that it did not happen rather than claim a scan that never ran:
    // the panel says so in the status line instead of staying silent.
    let mut app = support::make_app();
    assert!(app.autofix_wake.is_none(), "there is no watcher to wake");
    assert!(
        !app.check_autofix_now(),
        "a scan that cannot run is reported as not asked for"
    );
    assert!(
        app.autofix_wake.is_none(),
        "a refused scan starts no watcher either"
    );
}
