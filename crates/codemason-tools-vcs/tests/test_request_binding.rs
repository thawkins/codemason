//! Binding a request the agent just created to its session (spec
//! SESSIONMENU T4.3).

use std::path::PathBuf;
use std::sync::Arc;

use codemason_storage::{SessionKind, SessionRequest, Storage};
use codemason_tools_vcs::ToolContext;
use codemason_tools_vcs::binding::{
    bind_created, bind_from_shell, request_from_shell, web_url_host,
};

fn created(number: u64, web_url: &str) -> SessionRequest {
    SessionRequest {
        session_id: String::new(),
        forge: "github".to_string(),
        host: String::new(),
        repo: "acme/app".to_string(),
        number,
        title: "New".to_string(),
        web_url: web_url.to_string(),
        head_branch: "feature".to_string(),
        state: "open".to_string(),
    }
}

fn ctx(session_id: &str, storage: Option<Arc<Storage>>) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: PathBuf::from("/nonexistent"),
        storage: storage.map(|s| s as Arc<dyn codemason_tools_vcs::storage::StorageBackend>),
        config: None,
    }
}

#[test]
fn test_request_binding_web_url_host() {
    assert_eq!(
        web_url_host("https://GitHub.com/acme/app/pull/1").as_deref(),
        Some("github.com")
    );
    assert_eq!(
        web_url_host("https://gitlab.example.com:8443/g/p/-/merge_requests/2").as_deref(),
        Some("gitlab.example.com:8443")
    );
    assert_eq!(web_url_host("not a url"), None);
}

#[test]
fn test_request_binding_created_request_binds_top_level_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("lead", "/nonexistent")
        .expect("lead");
    storage
        .create_session_with("sub", "/nonexistent", Some("lead"), SessionKind::Subagent)
        .expect("sub");

    bind_created(
        &ctx("sub", Some(Arc::clone(&storage))),
        created(7, "https://github.com/acme/app/pull/7"),
    );

    let bound = storage
        .session_request("lead")
        .expect("read")
        .expect("bound to the top-level session");
    assert_eq!(bound.number, 7);
    assert_eq!(bound.host, "github.com");
    assert_eq!(bound.session_id, "lead");
}

#[test]
fn test_request_binding_skipped_without_storage_or_number() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("s", "/nonexistent").expect("s");
    // No storage: nothing to do, and no panic.
    bind_created(
        &ctx("s", None),
        created(1, "https://github.com/acme/app/pull/1"),
    );
    // A create response without a number is not bound.
    bind_created(
        &ctx("s", Some(Arc::clone(&storage))),
        created(0, "https://github.com/acme/app/pull/0"),
    );
    assert!(storage.session_request("s").expect("read").is_none());
}

#[test]
fn test_request_binding_reads_gh_pr_create() {
    let command = "cd /w/feature && gh pr create --base main --head feature \
                   --title \"Removable thumbnails\" --body \"$(cat <<'EOF'\nbody\nEOF\n)\"";
    let output = "Exit code: 0\nremote: https://github.com/acme/app/pull/new/feature\n\
                  https://github.com/acme/app/pull/77\n";
    let request = request_from_shell(command, output).expect("a created PR");
    assert_eq!(request.forge, "github");
    assert_eq!(request.repo, "acme/app");
    assert_eq!(request.number, 77);
    assert_eq!(request.web_url, "https://github.com/acme/app/pull/77");
    assert_eq!(request.title, "Removable thumbnails");
    assert_eq!(request.head_branch, "feature");
    assert_eq!(request.state, "open");
}

#[test]
fn test_request_binding_reads_glab_mr_create() {
    let command = "glab mr create -t 'Fix it' -s fix --yes";
    let output = "!5 Fix it (fix)\n https://gitlab.example.com/g/sub/p/-/merge_requests/5\n";
    let request = request_from_shell(command, output).expect("a created MR");
    assert_eq!(request.forge, "gitlab");
    assert_eq!(request.repo, "g/sub/p");
    assert_eq!(request.number, 5);
    assert_eq!(request.title, "Fix it");
    assert_eq!(request.head_branch, "fix");
}

#[test]
fn test_request_binding_ignores_other_commands() {
    let url = "https://github.com/acme/app/pull/7";
    assert!(request_from_shell("gh pr view 7 --json url", url).is_none());
    assert!(request_from_shell("echo gh pr", url).is_none());
    // Printing an example create command runs no `gh`.
    assert!(request_from_shell(&format!("echo gh pr create {url}"), url).is_none());
    assert!(request_from_shell("# gh pr create\nls", url).is_none());
    // A create that printed no request URL (it failed) binds nothing.
    assert!(request_from_shell("gh pr create --fill", "error: no commits").is_none());
}

#[test]
fn test_request_binding_shell_create_binds_top_level_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("lead", "/nonexistent")
        .expect("lead");
    storage
        .create_session_with("sub", "/nonexistent", Some("lead"), SessionKind::Subagent)
        .expect("sub");

    bind_from_shell(
        &ctx("sub", Some(Arc::clone(&storage))),
        "gh pr create --fill",
        "https://github.com/acme/app/pull/9\n",
    );

    let bound = storage
        .session_request("lead")
        .expect("read")
        .expect("bound to the top-level session");
    assert_eq!(bound.number, 9);
    assert_eq!(bound.host, "github.com");
    assert_eq!(
        storage
            .session_request_history("lead")
            .expect("history")
            .len(),
        1
    );
}

#[test]
fn test_request_binding_flags_come_from_the_create_command_only() {
    let url = "https://github.com/acme/app/pull/3\n";
    let request = request_from_shell(
        "GH_PROMPT_DISABLED=1 gh pr create --fill; echo --title Other --head other",
        url,
    )
    .expect("a created PR after an env assignment");
    assert_eq!(request.number, 3);
    assert_eq!(request.title, "");
    assert_eq!(request.head_branch, "");
    let request = request_from_shell("git push && gh pr create -t 'T' -H b | cat", url)
        .expect("a created PR between other commands");
    assert_eq!(request.title, "T");
    assert_eq!(request.head_branch, "b");
}

#[test]
fn test_request_binding_created_request_turns_autofix_on() {
    // A request the agent just created is watched: no config at all is the
    // default, and the default watches.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("s", "/nonexistent").expect("s");
    bind_created(
        &ctx("s", Some(Arc::clone(&storage))),
        created(7, "https://github.com/acme/app/pull/7"),
    );
    assert!(
        storage
            .session_autofix("s")
            .expect("read")
            .expect("bound")
            .enabled,
        "a PR the agent opened is watched without the user asking"
    );

    // `vcs.autofix.default_on = false` binds it unwatched.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("t", "/nonexistent").expect("t");
    let mut vcs_ctx = ctx("t", Some(Arc::clone(&storage)));
    vcs_ctx.config = Some(Arc::new(codemason_config::Config::default()));
    bind_created(&vcs_ctx, created(8, "https://github.com/acme/app/pull/8"));
    assert!(
        storage
            .session_autofix("t")
            .expect("read")
            .expect("bound")
            .enabled,
        "a default config watches"
    );

    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("u", "/nonexistent").expect("u");
    let mut off = codemason_config::Config::default();
    off.vcs.autofix.default_on = Some(false);
    let mut vcs_ctx = ctx("u", Some(Arc::clone(&storage)));
    vcs_ctx.config = Some(Arc::new(off));
    bind_created(&vcs_ctx, created(9, "https://github.com/acme/app/pull/9"));
    assert!(
        !storage
            .session_autofix("u")
            .expect("read")
            .expect("bound")
            .enabled,
        "the config can keep a created request unwatched"
    );
}

#[test]
fn test_request_binding_rebind_keeps_autofix_off() {
    // Turning Auto-fix off must survive a later bind of the same session: a
    // rebind does not silently re-enable it.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("s", "/nonexistent").expect("s");
    bind_created(
        &ctx("s", Some(Arc::clone(&storage))),
        created(7, "https://github.com/acme/app/pull/7"),
    );
    storage.set_session_autofix("s", false).expect("off");
    bind_created(
        &ctx("s", Some(Arc::clone(&storage))),
        created(9, "https://github.com/acme/app/pull/9"),
    );
    assert!(
        !storage
            .session_autofix("s")
            .expect("read")
            .expect("bound")
            .enabled,
        "a session bound again keeps the user's Auto-fix setting"
    );
}

#[test]
fn test_request_binding_default_off_applies_to_every_created_request() {
    // `vcs.autofix.default_on = false` covers each request a session creates,
    // not only its first, and never stops the user turning Auto-fix on by hand.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage.create_session("s", "/nonexistent").expect("s");
    let mut off = codemason_config::Config::default();
    off.vcs.autofix.default_on = Some(false);
    let mut vcs_ctx = ctx("s", Some(Arc::clone(&storage)));
    vcs_ctx.config = Some(Arc::new(off));
    let enabled = || {
        storage
            .session_autofix("s")
            .expect("read")
            .expect("bound")
            .enabled
    };

    let first = || created(7, "https://github.com/acme/app/pull/7");
    bind_created(&vcs_ctx, first());
    assert!(!enabled(), "the first request starts with Auto-fix off");
    assert!(storage.set_session_autofix("s", true).expect("on"));
    assert!(enabled(), "Auto-fix can be turned on by hand");
    bind_created(&vcs_ctx, first());
    assert!(enabled(), "binding the same request keeps the user's on");
    bind_created(&vcs_ctx, created(8, "https://github.com/acme/app/pull/8"));
    assert!(!enabled(), "the next created request starts off again");
}

#[test]
fn test_request_binding_default_back_on_watches_the_next_created_request() {
    // Off because of the setting is not the user's own `/autofix off`: once the
    // setting is on again the next created request is watched, while an explicit
    // off stays in force whatever the setting did in between.
    for user_turned_it_off in [false, true] {
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));
        storage.create_session("s", "/nonexistent").expect("s");
        let with_default = |on: bool| {
            let mut config = codemason_config::Config::default();
            config.vcs.autofix.default_on = Some(on);
            let mut vcs_ctx = ctx("s", Some(Arc::clone(&storage)));
            vcs_ctx.config = Some(Arc::new(config));
            vcs_ctx
        };
        let pull = |n: u64| created(n, &format!("https://github.com/acme/app/pull/{n}"));
        let enabled = || {
            storage
                .session_autofix("s")
                .expect("read")
                .expect("bound")
                .enabled
        };

        if user_turned_it_off {
            bind_created(&with_default(true), pull(6));
            assert!(storage.set_session_autofix("s", false).expect("off"));
        }
        bind_created(&with_default(false), pull(7));
        bind_created(&with_default(false), pull(8));
        assert!(!enabled(), "the setting keeps new requests unwatched");
        bind_created(&with_default(true), pull(8));
        assert!(!enabled(), "binding the same request changes nothing");
        bind_created(&with_default(true), pull(9));
        assert_eq!(
            enabled(),
            !user_turned_it_off,
            "user turned it off: {user_turned_it_off}"
        );
    }
}
