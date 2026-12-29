//! `autofix_add` tool (spec SESSIONMENU): base-branch guess, push, opening
//! or reusing the branch's pull request, binding and Auto-fix on.
//!
//! No network: the checkout's `origin` fetch URL names github.com so remote
//! detection sees GitHub, but its push URL is a local bare repository, and
//! the API calls go to a local mock server.

#[path = "support/tool_context.rs"]
mod tool_context;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use codemason_agent::project::RemoteKind;
use codemason_agent::project::detect_remote_with_hosts;
use codemason_agent::project::requests::RequestSource;
use codemason_agent::tool::autofix_add::{
    AddOutcome, add_request, has_uncommitted_changes, mark_gitlab_draft, pick_base, render,
};
use codemason_agent::tool::{ToolContext, create_default_registry};
use codemason_storage::Storage;
use codemason_tools_vcs::github::client::GitHubClient;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Runs git in `dir` with no user or system config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        // A harness may export command-line-scope config, including
        // `safe.bareRepository=explicit`, which refuses to read the local bare
        // repositories these fixtures push to and inspect. Drop it so the test
        // sees the same config on every machine.
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, message: &str) {
    std::fs::write(dir.join(file), message).expect("write");
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// A checkout whose `origin` is github.com/acme/app for fetching and a
/// local bare repository for pushing, with `main` pushed. Returns
/// `(checkout, bare)`.
fn fixture(name: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/autofix-add")
        .join(name);
    let _ = std::fs::remove_dir_all(&root); // INTENTIONAL: may not exist yet
    let bare = root.join("remote.git");
    let work = root.join("work");
    std::fs::create_dir_all(&bare).expect("bare dir");
    std::fs::create_dir_all(&work).expect("work dir");
    git(&bare, &["init", "-q", "--bare"]);
    git(&work, &["init", "-q"]);
    git(
        &work,
        &["remote", "add", "origin", "https://github.com/acme/app.git"],
    );
    let bare_url = dunce::canonicalize(&bare).expect("bare path");
    git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            bare_url.to_str().expect("utf-8 path"),
        ],
    );
    commit(&work, "a.txt", "base");
    git(&work, &["push", "-q", "origin", "main"]);
    git(
        &work,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    (dunce::canonicalize(&work).expect("work path"), bare_url)
}

fn ctx(storage: Arc<Storage>, dir: PathBuf) -> ToolContext {
    tool_context::tool_context(storage, "s", dir)
}

fn storage() -> Arc<Storage> {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_session("s", "/nonexistent/autofix-add")
        .expect("session");
    storage
}

fn pull(number: u64, branch: &str) -> serde_json::Value {
    json!({
        "number": number, "state": "open", "title": format!("PR {number}"),
        "html_url": format!("https://github.com/acme/app/pull/{number}"), "merged_at": null,
        "head": { "ref": branch, "repo": { "full_name": "acme/app" } }
    })
}

async fn no_open_pulls(server: &MockServer, branch: &str) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("head", format!("acme:{branch}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
}

fn source(server: &MockServer) -> RequestSource {
    RequestSource::GitHub(GitHubClient::with_base_url(server.uri(), "t".to_string()))
}

#[test]
fn test_autofix_add_tool_registered_as_git_write() {
    let registry = create_default_registry();
    let tool = registry.get("autofix_add").expect("registered");
    assert_eq!(tool.permission_category(), "git:write");
}

#[test]
fn test_autofix_add_pick_base() {
    let c = |pairs: &[(&str, u64)]| -> Vec<(String, u64)> {
        pairs.iter().map(|(n, a)| ((*n).to_string(), *a)).collect()
    };
    assert_eq!(
        pick_base(&c(&[("main", 5), ("develop", 2)]), Some("main")),
        Some("develop".to_string()),
        "the most recently diverged branch wins"
    );
    assert_eq!(
        pick_base(&c(&[("release", 2), ("main", 2)]), Some("main")),
        Some("main".to_string()),
        "a tie prefers the default branch"
    );
    assert_eq!(
        pick_base(&c(&[("main", 0), ("old", 0)]), Some("main")),
        Some("main".to_string()),
        "branches HEAD already belongs to are skipped; default is the fallback"
    );
    assert_eq!(pick_base(&[], None), None);
}

#[tokio::test]
async fn test_autofix_add_pushes_opens_and_binds() {
    let (work, bare) = fixture("opens");
    git(&work, &["checkout", "-q", "-b", "fix/thing"]);
    commit(&work, "b.txt", "Fix the thing");

    let server = MockServer::start().await;
    no_open_pulls(&server, "fix/thing").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .and(body_partial_json(json!({
            "head": "fix/thing", "base": "main", "title": "Fix the thing"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(42, "fix/thing")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("github remote");
    let outcome = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({}),
        &remote,
        &source(&server),
    )
    .await
    .expect("add");

    match &outcome {
        AddOutcome::Opened {
            info,
            base,
            pushed,
            dirty,
        } => {
            assert_eq!(info.number, 42);
            assert_eq!(base, "main");
            assert!(pushed);
            assert_eq!(
                dirty,
                &Some(false),
                "every change was committed before the request"
            );
        }
        other => panic!("expected a new PR, got {other:?}"),
    }
    assert_eq!(
        git(&bare, &["rev-parse", "fix/thing"]),
        git(&work, &["rev-parse", "HEAD"]),
        "the branch was pushed"
    );
    let bound = storage.session_request("s").expect("read").expect("bound");
    assert_eq!((bound.number, bound.repo.as_str()), (42, "acme/app"));
    assert!(
        storage
            .session_autofix("s")
            .expect("read")
            .expect("state")
            .enabled
    );
}

#[tokio::test]
async fn test_autofix_add_branch_named_like_a_tag() {
    // A tag of the same name makes `rev-parse --abbrev-ref HEAD` answer
    // `heads/fix` and a bare `git push origin fix` ambiguous; the tool must
    // still work on the branch `fix`.
    let (work, bare) = fixture("tag-named");
    git(&work, &["checkout", "-q", "-b", "fix"]);
    commit(&work, "b.txt", "Fix it");
    git(&work, &["tag", "fix", "main"]);

    let server = MockServer::start().await;
    no_open_pulls(&server, "fix").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .and(body_partial_json(json!({ "head": "fix", "base": "main" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(43, "fix")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("github remote");
    add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({ "base": "main" }),
        &remote,
        &source(&server),
    )
    .await
    .expect("add");
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/fix"]),
        git(&work, &["rev-parse", "HEAD"]),
        "the branch, not the tag, was pushed"
    );
}

#[tokio::test]
async fn test_autofix_add_guesses_the_branch_it_came_from() {
    let (work, bare) = fixture("guess");
    git(&work, &["checkout", "-q", "-b", "develop"]);
    commit(&work, "d.txt", "develop work");
    git(&work, &["push", "-q", "origin", "develop"]);
    git(&work, &["checkout", "-q", "-b", "feature"]);
    commit(&work, "f.txt", "Feature");
    // Pushed, then deleted on the remote: the local `origin/feature` still
    // matches HEAD, but the live remote lacks the branch.
    git(&work, &["push", "-q", "origin", "feature"]);
    git(&bare, &["branch", "-D", "feature"]);

    let server = MockServer::start().await;
    no_open_pulls(&server, "feature").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .and(body_partial_json(
            json!({ "head": "feature", "base": "develop" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(7, "feature")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(&ctx(storage, work), &json!({}), &remote, &source(&server))
        .await
        .expect("add");
    assert!(
        matches!(outcome, AddOutcome::Opened { ref base, pushed: true, .. } if base == "develop"),
        "{outcome:?}"
    );
    assert!(
        !git(&bare, &["branch", "--list", "feature"]).is_empty(),
        "the branch deleted on the remote is pushed again"
    );
}

#[tokio::test]
async fn test_autofix_add_guess_ignores_a_local_branch_named_like_a_remote_ref() {
    // A local branch literally named `origin/develop` made
    // `%(refname:short)` print `remotes/origin/develop` for the remote one,
    // which was then dropped as a candidate, and the base fell back to main.
    let (work, _bare) = fixture("refname");
    git(&work, &["checkout", "-q", "-b", "develop"]);
    commit(&work, "d.txt", "develop work");
    git(&work, &["push", "-q", "origin", "develop"]);
    git(&work, &["branch", "origin/develop", "main"]);
    git(&work, &["checkout", "-q", "-b", "feature", "develop"]);
    commit(&work, "f.txt", "Feature");

    let server = MockServer::start().await;
    no_open_pulls(&server, "feature").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .and(body_partial_json(
            json!({ "head": "feature", "base": "develop" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(8, "feature")))
        .expect(1)
        .mount(&server)
        .await;

    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(&ctx(storage(), work), &json!({}), &remote, &source(&server))
        .await
        .expect("add");
    assert!(
        matches!(outcome, AddOutcome::Opened { ref base, .. } if base == "develop"),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn test_autofix_add_binds_existing_open_request() {
    let (work, bare) = fixture("existing");
    git(&work, &["checkout", "-q", "-b", "wip"]);
    commit(&work, "w.txt", "wip");
    git(&work, &["push", "-q", "origin", "wip"]);
    // A follow-up commit not yet on the remote.
    commit(&work, "w2.txt", "follow-up");
    let work_head = work.clone();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("head", "acme:wip"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([pull(9, "wip")])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(
        &ctx(Arc::clone(&storage), work),
        &json!({}),
        &remote,
        &source(&server),
    )
    .await
    .expect("add");
    assert!(
        matches!(outcome, AddOutcome::Existing { ref info, pushed: true, .. } if info.number == 9),
        "the follow-up commit is pushed before reusing the PR: {outcome:?}"
    );
    assert_eq!(
        git(&bare, &["rev-parse", "wip"]),
        git(&work_head, &["rev-parse", "HEAD"]),
        "the existing PR's branch has the new commit"
    );
    assert_eq!(
        storage
            .session_request("s")
            .expect("read")
            .expect("bound")
            .number,
        9
    );
    assert!(
        storage
            .session_autofix("s")
            .expect("read")
            .expect("state")
            .enabled
    );
}

#[tokio::test]
async fn test_autofix_add_refuses_nothing_to_merge_and_detached_head() {
    let (work, _bare) = fixture("refuse");
    let server = MockServer::start().await;
    no_open_pulls(&server, "same").await;
    git(&work, &["checkout", "-q", "-b", "same"]);
    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");

    let err = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({ "base": "main" }),
        &remote,
        &source(&server),
    )
    .await
    .expect_err("nothing to merge");
    assert!(err.to_string().contains("nothing to merge"), "{err}");

    git(&work, &["checkout", "-q", "--detach"]);
    let err = add_request(
        &ctx(Arc::clone(&storage), work),
        &json!({}),
        &remote,
        &source(&server),
    )
    .await
    .expect_err("detached");
    assert!(err.to_string().contains("detached"), "{err}");
    assert!(storage.session_request("s").expect("read").is_none());
}

#[test]
fn test_autofix_add_gitlab_draft_prefix_is_added_once() {
    // GitLab marks a draft with the title prefix and reads both `Draft:` and
    // the older `WIP:`. A title that already carries one must not get a
    // second, which reads as "Draft: Draft: Fix it" on the merge request.
    for already in [
        "Draft: Fix it",
        "draft: Fix it",
        "DRAFT: Fix it",
        "WIP: Fix it",
    ] {
        assert_eq!(
            mark_gitlab_draft(already),
            already,
            "{already:?} is already a draft title"
        );
    }
    assert_eq!(mark_gitlab_draft("Fix it"), "Draft: Fix it");
    // Ordinary prose that happens to start with the word is not a marker.
    assert_eq!(
        mark_gitlab_draft("Drafting the plan"),
        "Draft: Drafting the plan"
    );
    assert_eq!(mark_gitlab_draft("Wipe the cache"), "Draft: Wipe the cache");
}

#[tokio::test]
async fn test_autofix_add_refuses_the_remote_default_branch() {
    // A request *from* the trunk merges the trunk into another branch, and
    // with Auto-fix on it would wake the session over the whole repository's
    // CI. It is refused before anything is pushed or opened.
    let (work, bare) = fixture("default-branch");
    let server = MockServer::start().await;
    no_open_pulls(&server, "main").await;
    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    assert_eq!(
        remote.default_branch.as_deref(),
        Some("main"),
        "the fixture's origin/HEAD names main"
    );

    let err = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({ "base": "develop" }),
        &remote,
        &source(&server),
    )
    .await
    .expect_err("the default branch is refused");
    let text = err.to_string();
    assert!(
        text.contains("default branch"),
        "the refusal names the reason: {text}"
    );
    // Nothing was created, bound or pushed.
    assert!(storage.session_request("s").expect("read").is_none());
    assert_eq!(
        git(
            &bare,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"]
        ),
        "main",
        "no branch was pushed"
    );
}

#[tokio::test]
async fn test_autofix_add_refuses_the_default_branch_with_an_open_request() {
    // The refusal is checked before the open-request lookup, so the `[one]` arm
    // cannot slip past it: an open request on the trunk used to be pushed to and
    // bound with Auto-fix on, which watches the whole repository's CI.
    let (work, bare) = fixture("default-branch-open");
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls"))
        .and(query_param("head", "acme:main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([pull(50, "main")])))
        .mount(&server)
        .await;
    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");

    let err = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({}),
        &remote,
        &source(&server),
    )
    .await
    .expect_err("the default branch is refused even with an open request");
    assert!(
        err.to_string().contains("default branch"),
        "the refusal names the reason: {err}"
    );
    assert!(
        storage.session_request("s").expect("read").is_none(),
        "nothing was bound"
    );
    assert_eq!(
        git(
            &bare,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"]
        ),
        "main",
        "the trunk was not pushed to"
    );
}

#[tokio::test]
async fn test_autofix_add_reports_uncommitted_changes() {
    // Only committed work is in the request, so an uncommitted edit has to be
    // said out loud; otherwise the caller believes its fix was pushed.
    let (work, bare) = fixture("dirty");
    git(&work, &["checkout", "-q", "-b", "fix/dirty"]);
    commit(&work, "c.txt", "Fix the thing");
    // A tracked file changed and not committed, plus an untracked file.
    std::fs::write(work.join("c.txt"), "changed and not committed").expect("write");
    std::fs::write(work.join("untracked.txt"), "not committed").expect("write");

    let server = MockServer::start().await;
    no_open_pulls(&server, "fix/dirty").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(44, "fix/dirty")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({ "base": "main" }),
        &remote,
        &source(&server),
    )
    .await
    .expect("add");
    assert!(
        matches!(
            outcome,
            AddOutcome::Opened {
                dirty: Some(true),
                ..
            }
        ),
        "the uncommitted change is reported: {outcome:?}"
    );
    // The pushed commit is the committed one only.
    assert_eq!(
        git(&bare, &["rev-parse", "fix/dirty"]),
        git(&work, &["rev-parse", "HEAD"]),
        "the committed change reached the remote"
    );
    assert!(
        !git(&bare, &["show", "refs/heads/fix/dirty:c.txt"]).contains("not committed"),
        "the uncommitted edit is not in the request"
    );
}

#[tokio::test]
async fn test_autofix_add_rejects_an_unknown_parameter() {
    // The schema is closed, so a misspelt parameter fails instead of silently
    // running with the default (spec `uniformtools`).
    let (work, _bare) = fixture("unknown-param");
    let registry = create_default_registry();
    let tool = registry.get("autofix_add").expect("registered");
    let err = tool
        .execute(json!({ "bass": "main" }), &ctx(storage(), work))
        .await
        .expect_err("an undeclared parameter is refused");
    let text = err.to_string();
    assert!(text.contains("bass"), "the offending key is named: {text}");
}

#[tokio::test]
async fn test_autofix_add_reports_untracked_files_despite_the_user_config() {
    // `status.showUntrackedFiles=no` in the user's config makes a bare
    // `git status --porcelain` say nothing about new files, so a checkout whose
    // only uncommitted work is untracked read as clean and the report claimed
    // nothing was missing from the request. The check passes
    // `--untracked-files=normal` explicitly, which outranks the config.
    let (work, _bare) = fixture("untracked-config");
    git(&work, &["checkout", "-q", "-b", "fix/untracked"]);
    commit(&work, "d.txt", "Fix the thing");
    git(&work, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(work.join("new-file.txt"), "never staged").expect("write");

    let server = MockServer::start().await;
    no_open_pulls(&server, "fix/untracked").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(45, "fix/untracked")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(
        &ctx(Arc::clone(&storage), work.clone()),
        &json!({ "base": "main" }),
        &remote,
        &source(&server),
    )
    .await
    .expect("add");
    assert!(
        matches!(
            outcome,
            AddOutcome::Opened {
                dirty: Some(true),
                ..
            }
        ),
        "the untracked file is reported despite the config: {outcome:?}"
    );
}

#[tokio::test]
async fn test_autofix_add_treats_an_unreadable_tree_as_unknown() {
    // The check runs after the push, so a git that cannot run must not abort the
    // call: that would leave the branch pushed and the request unopened. It
    // reports the tree as unknown instead.
    let (work, _bare) = fixture("unreadable-tree");
    assert_eq!(
        has_uncommitted_changes(&work.join("not-a-directory")).await,
        None,
        "a directory git cannot run in reads as unknown, not as clean"
    );
    assert!(
        has_uncommitted_changes(&work).await.is_some(),
        "the same check still answers for a real checkout"
    );
}

#[test]
fn test_autofix_add_report_names_what_did_not_reach_the_request() {
    // The report is the only place the caller learns that a push happened and
    // that uncommitted work stayed behind, so both lines are pinned here.
    let info = codemason_agent::project::requests::RequestInfo::from_github(&pull(42, "fix"))
        .expect("a pull request");
    let opened = AddOutcome::Opened {
        info: info.clone(),
        base: "main".to_string(),
        pushed: true,
        dirty: Some(true),
    };
    let out = render(RemoteKind::GitHub, &opened, true);
    assert!(
        out.content
            .contains("Pushed the branch's new commits first")
    );
    assert!(
        out.content.contains("NOT in the request"),
        "the uncommitted change is called out: {}",
        out.content
    );
    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["uncommitted_changes"], true);
    assert_eq!(meta["pushed"], true);
    assert_eq!(meta["action"], "opened");

    // A clean tree says nothing about changes that are not there.
    let clean = AddOutcome::Existing {
        info: info.clone(),
        pushed: false,
        dirty: Some(false),
    };
    let out = render(RemoteKind::GitHub, &clean, true);
    assert!(
        !out.content.contains("NOT in the request"),
        "{}",
        out.content
    );
    assert!(!out.content.contains("Pushed"), "{}", out.content);
    assert!(
        !out.content.contains("Could not read"),
        "a clean tree makes no claim beyond itself: {}",
        out.content
    );
    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["uncommitted_changes"], false);
    assert_eq!(meta["action"], "existing");
    assert_eq!(meta["autofix"], "on");

    // An unread working tree is `null`, never `false`: the tool does not claim
    // the tree is clean when it could not look.
    let unread = AddOutcome::Existing {
        info,
        pushed: false,
        dirty: None,
    };
    let out = render(RemoteKind::GitHub, &unread, true);
    assert!(
        out.content.contains("Could not read"),
        "an unread tree says so: {}",
        out.content
    );
    assert!(out.metadata.expect("metadata")["uncommitted_changes"].is_null());
}

#[tokio::test]
async fn test_autofix_add_leaves_autofix_off_when_the_config_says_so() {
    // `vcs.autofix.default_on = false` (the Reviews dialog's checkbox): the
    // request is opened and bound, but not watched until the user asks.
    let (work, _bare) = fixture("default-off");
    git(&work, &["checkout", "-q", "-b", "fix/off"]);
    commit(&work, "e.txt", "Fix the thing");
    let server = MockServer::start().await;
    no_open_pulls(&server, "fix/off").await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull(46, "fix/off")))
        .expect(1)
        .mount(&server)
        .await;

    let storage = storage();
    let mut config = codemason_config::Config::default();
    config.vcs.autofix.default_on = Some(false);
    let mut ctx = ctx(Arc::clone(&storage), work.clone());
    ctx.config = Some(Arc::new(config));
    let remote = detect_remote_with_hosts(&work, None, &[]).expect("remote");
    let outcome = add_request(&ctx, &json!({}), &remote, &source(&server))
        .await
        .expect("add");
    let bound = storage.session_request("s").expect("read").expect("bound");
    assert_eq!(bound.number, 46);
    let state = storage.session_autofix("s").expect("read").expect("state");
    assert!(!state.enabled, "the new request is not watched");

    let out = render(RemoteKind::GitHub, &outcome, state.enabled);
    assert!(out.content.contains("Auto-fix off"), "{}", out.content);
    assert_eq!(out.metadata.expect("metadata")["autofix"], "off");
}
