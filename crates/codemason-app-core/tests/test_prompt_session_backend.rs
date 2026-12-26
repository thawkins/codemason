//! `/prompt` and the Context panel describe the prompt of the session's own
//! backend, not that of the general config.

mod support;

use codemason_app_core::app::App;

/// An app in an empty folder, on a session with `backend` as its own.
fn app_on(folder: &std::path::Path, backend: &str) -> App {
    let mut app = support::make_app();
    app.cwd_path = folder.to_path_buf();
    app.cwd = folder.display().to_string();
    app.storage
        .create_session("own-backend", &app.cwd)
        .expect("create session");
    app.storage
        .set_session_backend("own-backend", Some(backend))
        .expect("set backend");
    app.session.session_id = Some("own-backend".to_string());
    app
}

/// The text `/prompt general` shows in a session on `backend`, and the folder.
async fn report(backend: &str) -> (String, String) {
    let folder = tempfile::tempdir().expect("tempdir");
    let mut app = app_on(folder.path(), backend);
    app.execute_slash_command("/prompt general").await;
    let text = app
        .session
        .messages
        .last()
        .expect("a report")
        .text_content();
    (text, app.cwd.clone())
}

// `/prompt` uses `block_in_place`, which needs the multi-threaded runtime.
#[tokio::test(flavor = "multi_thread")]
async fn prompt_shows_the_sandbox_of_the_session() {
    let (text, folder) = report("docker").await;
    assert!(text.contains("You are operating in: /projects\n"), "{text}");
    assert!(!text.contains(&folder), "the host folder is named: {text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn prompt_of_a_local_session_names_the_project_folder() {
    let (text, folder) = report("local").await;
    assert!(
        text.contains(&format!("You are operating in: {folder}\n")),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn prompt_says_when_the_backend_of_the_session_is_gone() {
    let (text, _) = report("no-such-entry").await;
    assert!(text.contains("[err]"), "{text}");
    assert!(text.contains("`no-such-entry`"), "{text}");
    assert!(!text.contains("You are operating in"), "{text}");
}

#[tokio::test]
async fn context_sizes_are_those_of_the_session() {
    let folder = tempfile::tempdir().expect("tempdir");
    // Outside a git repository the sandbox section is the main difference.
    let local = app_on(folder.path(), "local").system_prompt_token_count();
    let mut app = app_on(folder.path(), "docker");
    let sandbox = app.system_prompt_token_count();
    assert!(sandbox > local, "{sandbox} is not above {local}");
    assert_panel_shows(&mut app, sandbox).await;
}

#[tokio::test]
async fn context_sizes_before_the_first_message_are_those_of_the_project() {
    let folder = tempfile::tempdir().expect("tempdir");
    let mut app = app_on(folder.path(), "local");
    let local = app.system_prompt_token_count();
    app.session.session_id = None;
    let project = app
        .storage
        .project_for_directory(&app.cwd)
        .expect("project");
    app.storage
        .set_project_backend(&project.id, Some("docker"))
        .expect("set backend");

    let sandbox = app.system_prompt_token_count();
    assert!(sandbox > local, "{sandbox} is not above {local}");
    assert_panel_shows(&mut app, sandbox).await;
}

/// Both ways the panel gets its sizes give `tokens` for the system prompt.
async fn assert_panel_shows(app: &mut App, tokens: u64) {
    assert_eq!(
        app.context_partition_snapshot().system_prompt_tokens,
        tokens
    );

    // The panel itself reads a snapshot made in the background.
    app.show_context_panel = true;
    app.schedule_context_snapshot_refresh();
    for _ in 0..500 {
        app.poll_context_snapshot_refresh();
        if app.session.context_snapshot_cache.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let shown = app
        .session
        .context_snapshot_cache
        .as_ref()
        .expect("a snapshot");
    assert_eq!(shown.system_prompt_tokens, tokens);
}
