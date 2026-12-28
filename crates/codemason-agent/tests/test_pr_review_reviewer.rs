//! `PrReviewer` (spec `prreview`, T-008: FR-005, FR-013, FR-018, FR-019,
//! FR-020, FR-022, FR-025, FR-026, FR-034, NFR-002, NFR-003).
//!
//! Every test drives a real review up to (not including) posting against a
//! local mock GitHub API (wiremock) and a scripted model provider, in a git
//! repository with a real bare origin so the review worktree is fetched,
//! created at the pull request's head commit and removed again. No external
//! network call is made (NFR-004).

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

#[path = "support/project_fixture.rs"]
mod project_fixture;

#[path = "support/scripted_llm.rs"]
mod scripted_llm;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatContent, ChatRequest, ContentPart, LlmClient, LlmFinishReason};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::pr_review::{PrReviewer, REVIEW_TIME_LIMIT_SECS, ReviewFailure, ReviewTarget};
use codemason_agent::project::requests::RequestSource;
use codemason_agent::project::worktree::{list_worktrees, review_worktree_path};
use codemason_agent::project::{Project, ProjectRemote, RemoteKind};
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::task::AgentManager;
use codemason_agent::tool;
use codemason_config::Config as CodemasonConfig;
use codemason_storage::{PrReviewClaimMode, PrReviewState, Storage};
use codemason_tools_vcs::github::client::GitHubClient;
use codemason_tools_vcs::gitlab::GitLabClient;
use project_fixture::{fixture_dir, git, init_repo};
use scripted_llm::{ScriptedProvider, ScriptedReply};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A review answer that reports nothing: a valid answer (`findings: []`).
const ANSWER_EMPTY: &str = r#"{"summary":"No problems found.","findings":[],"not_reviewed":[]}"#;

/// A review answer with one finding on line 2 of `src/lib.rs`.
const ANSWER_LINE_2: &str = r#"{"summary":"Adds an off-by-one error.","findings":[{"path":"src/lib.rs","line":2,"severity":"high","body":"The sum is off by one; it should be a + b."}],"not_reviewed":[]}"#;

/// An answer that is not JSON at all: the model did not follow the format.
const NOT_JSON: &str = "I could not finish the review, sorry.";

/// The source the pull request's head commit adds to `src/lib.rs`.
const LIB_SOURCE: &str = "pub fn add(a: u32, b: u32) -> u32 {\n    a + b + 1\n}\n";

/// The GitHub `patch` for `src/lib.rs` added as a new file (line 2 is an added
/// line, so it is a commentable line on the RIGHT side).
const LIB_PATCH: &str =
    "@@ -0,0 +1,3 @@\n+pub fn add(a: u32, b: u32) -> u32 {\n+    a + b + 1\n+}\n";

/// The content of the file the pull request's head commit adds.
const FORK_FILE_CONTENT: &str = "checked out at the head commit";

/// A repository with a bare origin, a base commit on `main`, and a fork clone
/// holding the pull request's head commit.
struct RepoFixture {
    project: Project,
    base_sha: String,
    head_sha: String,
    fork: PathBuf,
    trees: PathBuf,
}

/// Builds the repository fixture with `head_files` added by the head commit.
fn review_repo(name: &str, head_files: &[(&str, &str)]) -> RepoFixture {
    let base = fixture_dir(name);
    let seed = base.join("seed");
    init_repo(&seed);
    let base_sha = git(&seed, &["rev-parse", "HEAD"]);
    git(&base, &["clone", "--quiet", "--bare", "seed", "origin.git"]);
    let repo = base.join("repo");
    git(&base, &["clone", "--quiet", "origin.git", "repo"]);
    let fork = base.join("fork");
    git(&base, &["clone", "--quiet", "origin.git", "fork"]);
    for (relative, content) in head_files {
        let file = fork.join(relative);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).expect("create the head file's directory");
        }
        std::fs::write(&file, content).expect("write the head file");
    }
    git(&fork, &["add", "."]);
    git(&fork, &["commit", "--quiet", "-m", "pull request change"]);
    let head_sha = git(&fork, &["rev-parse", "HEAD"]);
    let project = Project {
        id: format!("project-{name}"),
        name: "app".to_string(),
        worktree: repo.canonicalize().expect("canonical project checkout"),
        base_model: None,
        remote: Some(ProjectRemote {
            kind: RemoteKind::GitHub,
            host: "github.com".to_string(),
            path: "acme/app".to_string(),
            url: "https://github.com/acme/app.git".to_string(),
            remote_name: "origin".to_string(),
            default_branch: Some("main".to_string()),
        }),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
        archived_at: None,
    };
    RepoFixture {
        project,
        base_sha,
        head_sha,
        fork,
        trees: base.join("trees"),
    }
}

impl RepoFixture {
    /// Publishes the fork's head commit as `refs/pull/{number}/head`, as GitHub
    /// exposes a pull request's head.
    fn publish_pull(&self, number: u64) {
        git(
            &self.fork,
            &[
                "push",
                "--quiet",
                "origin",
                &format!("HEAD:refs/pull/{number}/head"),
            ],
        );
    }

    /// The path the review worktree for `number` would occupy.
    fn worktree_for(&self, number: u64) -> PathBuf {
        review_worktree_path(&self.trees, &self.project, number, &self.head_sha)
    }
}

/// A provider that is registered but has no environment variable and no stored
/// key, used to test a provider that has no key (FR-026).
struct StubProvider {
    id: &'static str,
}

#[async_trait::async_trait]
impl Provider for StubProvider {
    fn id(&self) -> &'static str {
        self.id
    }

    fn name(&self) -> &'static str {
        "Stub provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        anyhow::bail!("the stub provider cannot create a client")
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }
}

/// The reviewer plus the handles a test inspects it through.
#[derive(Clone)]
struct Harness {
    reviewer: Arc<PrReviewer>,
    storage: Arc<Storage>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    session_id: String,
    events: Arc<EventBus>,
}

/// Builds a reviewer over a scripted model provider.
fn harness(
    repo: &RepoFixture,
    replies: Vec<ScriptedReply>,
    config_json: &str,
    extra_providers: &[&'static str],
) -> Harness {
    harness_custom(
        repo,
        replies,
        config_json,
        extra_providers,
        None,
        None,
        None,
    )
}

/// Builds a reviewer with the scripted provider's delay, chat notification and
/// an optional review time limit.
fn harness_custom(
    repo: &RepoFixture,
    replies: Vec<ScriptedReply>,
    config_json: &str,
    extra_providers: &[&'static str],
    chat_delay: Option<Duration>,
    notify_chat: Option<UnboundedSender<()>>,
    time_limit_secs: Option<u64>,
) -> Harness {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        call_count: Arc::new(AtomicU32::new(0)),
        shared_captured: Arc::clone(&captured),
        chat_delay,
        notify_chat,
        ..Default::default()
    }));
    for id in extra_providers {
        registry.register(Box::new(StubProvider { id }));
    }
    let events = Arc::new(EventBus::new(512));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let sessions = Arc::new(SessionManager::new(
        Arc::clone(&storage),
        Arc::clone(&events),
    ));
    let config: CodemasonConfig = serde_json::from_str(config_json).expect("valid config JSON");
    let processor = Arc::new(processor_fixture::processor(
        sessions,
        Arc::new(registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        Arc::clone(&events),
        Some(config),
    ));
    let manager = Arc::new(AgentManager::new(
        Arc::clone(&events),
        Arc::clone(&processor),
        4,
        300,
    ));
    assert!(
        processor.agent_manager.set(Arc::clone(&manager)).is_ok(),
        "the processor's agent_manager slot was already set"
    );
    let session = processor
        .session_manager
        .create_session(repo.project.worktree.clone())
        .expect("parent session");
    let mut reviewer =
        PrReviewer::new(Arc::clone(&storage), manager).with_worktree_root(repo.trees.clone());
    if let Some(secs) = time_limit_secs {
        reviewer = reviewer.with_time_limit_secs(secs);
    }
    Harness {
        reviewer: Arc::new(reviewer),
        storage,
        captured,
        session_id: session.id,
        events,
    }
}

/// A review target for pull request `number` against the mock server.
fn target(
    repo: &RepoFixture,
    harness: &Harness,
    server: &MockServer,
    number: u64,
    main_model: Option<&str>,
    mode: PrReviewClaimMode,
) -> ReviewTarget {
    ReviewTarget {
        project: repo.project.clone(),
        remote: repo
            .project
            .remote
            .clone()
            .expect("the fixture has a remote"),
        source: RequestSource::GitHub(GitHubClient::with_base_url(
            server.uri(),
            "test-token".to_string(),
        )),
        number,
        session_id: harness.session_id.clone(),
        main_model: main_model.map(str::to_string),
        mode,
    }
}

/// The GitHub pull request object for `number`.
fn pull_json(number: u64, state: &str, merged: bool, base_sha: &str, head_sha: &str) -> Value {
    json!({
        "number": number,
        "state": state,
        "merged": merged,
        "title": "Add the feature",
        "body": "This pull request adds the feature.",
        "head": {"sha": head_sha, "ref": "feature"},
        "base": {"sha": base_sha, "ref": "main"},
        "html_url": format!("https://github.com/acme/app/pull/{number}"),
    })
}

/// Mounts the pull request and its first changed-files page on `server`.
async fn mount_pull(server: &MockServer, number: u64, pull: Value, files: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/app/pulls/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/app/pulls/{number}/files")))
        .and(query_param("page", "1"))
        .and(query_param("per_page", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(files))
        .mount(server)
        .await;
}

/// A changed-file entry for the source file with a commentable line 2.
fn lib_file() -> Value {
    json!({"filename": "src/lib.rs", "patch": LIB_PATCH})
}

/// A changed-file entry for the file only the head commit carries.
fn fork_file() -> Value {
    json!({
        "filename": "fork.txt",
        "patch": format!("@@ -0,0 +1,1 @@\n+{FORK_FILE_CONTENT}"),
    })
}

/// Mounts an open pull request `number` adding `src/lib.rs`.
async fn mount_open_pull(repo: &RepoFixture, server: &MockServer, number: u64) {
    repo.publish_pull(number);
    mount_pull(
        server,
        number,
        pull_json(number, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file()],
    )
    .await;
}

/// Every POST request the mock server received (none may be a review post when
/// the review fails).
async fn posts(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|request| request.method.as_str() == "POST")
        .map(|request| request.url.path().to_string())
        .collect()
}

/// All the text a chat request carries: every message's text, tool use and
/// tool results.
fn request_text(request: &ChatRequest) -> String {
    let mut text = String::new();
    for message in request.messages.iter() {
        match &message.content {
            ChatContent::Text(body) => text.push_str(body),
            ChatContent::Parts(parts) => {
                for part in parts {
                    match part {
                        ContentPart::Text { text: body } => text.push_str(body),
                        ContentPart::ToolResult { content, .. } => text.push_str(content),
                        ContentPart::ToolUse { name, input, .. } => {
                            text.push_str(name);
                            text.push_str(&input.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
        text.push('\n');
    }
    text
}

/// The first user message of a chat request: the task prompt.
fn first_user_text(request: &ChatRequest) -> String {
    request
        .messages
        .first()
        .map(|message| match &message.content {
            ChatContent::Text(body) => body.clone(),
            ChatContent::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(""),
        })
        .unwrap_or_default()
}

/// The recorded review of pull request `number` of `acme/app`.
fn last_review(harness: &Harness, number: u64) -> Option<codemason_storage::PrReview> {
    harness
        .storage
        .last_pr_review("github.com", "acme/app", number)
        .expect("the review lookup succeeds")
}

/// The LLM requests the scripted provider received.
fn captured(harness: &Harness) -> Vec<ChatRequest> {
    harness
        .captured
        .lock()
        .expect("captured requests lock")
        .clone()
}

/// The reason of a failed review, panicking with the unexpected success.
fn failure_reason(result: Result<impl std::fmt::Debug, ReviewFailure>) -> String {
    match result {
        Ok(value) => panic!("the review should have failed, got {value:?}"),
        Err(failure) => failure.reason().to_string(),
    }
}

/// The review JSON may arrive in the sub-agent completion tool's `summary`
/// (the completion protocol requires it there) rather than as plain text.
/// Reading only `text_content()` dropped it and sent the model to the
/// context-free restatement prompt.
#[tokio::test]
async fn test_reviewer_reads_json_from_agent_complete_summary() {
    let repo = review_repo(
        "pr_review_reviewer_agent_complete",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    repo.publish_pull(7);
    let server = MockServer::start().await;
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file()],
    )
    .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::ToolCallNamed {
            name: "agent_complete",
            args: json!({ "summary": ANSWER_LINE_2 }).to_string(),
        }],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review parses the agent_complete summary");

    assert_eq!(prepared.review.findings, 1);
    assert_eq!(prepared.review.comments.len(), 1);
    assert!(
        prepared.review.body.contains("Adds an off-by-one error."),
        "the summary comes from the agent_complete payload: {}",
        prepared.review.body
    );
    assert_eq!(
        captured(&harness).len(),
        1,
        "a parsed agent_complete answer must not trigger the restatement call"
    );
}

/// An empty review answer must fail without calling the context-free
/// restatement model or posting a bogus no-findings review.
#[tokio::test]
async fn test_reviewer_rejects_an_empty_answer_without_restating_or_posting() {
    let repo = review_repo(
        "pr_review_reviewer_empty_answer",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    repo.publish_pull(7);
    let server = MockServer::start().await;
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file()],
    )
    .await;
    let harness = harness(&repo, vec![ScriptedReply::TextOnly("")], "{}", &[]);
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let failure = harness
        .reviewer
        .prepare(&target)
        .await
        .expect_err("an empty review answer must fail without posting");
    let reason = failure.reason().to_string();
    assert!(
        reason.contains("empty answer"),
        "the failure names the empty answer: {reason}"
    );
    assert_eq!(
        captured(&harness).len(),
        1,
        "an empty answer must not trigger a restatement call"
    );
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-005, FR-013, FR-034, FR-019: the review runs the built-in `general` agent
/// with its tools in a detached worktree at the head commit, on the main model,
/// and the worktree is removed when the review ends.
#[tokio::test]
async fn test_reviewer_runs_general_agent_with_bash_in_review_worktree_at_head() {
    let repo = review_repo(
        "pr_review_reviewer_head",
        &[
            ("fork.txt", &format!("{FORK_FILE_CONTENT}\n")),
            ("src/lib.rs", LIB_SOURCE),
        ],
    );
    repo.publish_pull(7);
    let server = MockServer::start().await;
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file(), fork_file()],
    )
    .await;
    let harness = harness(
        &repo,
        vec![
            // The agent reads the head commit's file from its working directory.
            ScriptedReply::ToolCallNamed {
                name: "Bash",
                args: r#"{"command":"cat fork.txt"}"#.to_string(),
            },
            ScriptedReply::TextOnly(ANSWER_LINE_2),
        ],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review runs and composes");

    assert_eq!(prepared.review.commit_id, repo.head_sha);
    assert_eq!(prepared.review.event, "COMMENT");
    assert_eq!(prepared.review.findings, 1);
    assert_eq!(prepared.review.body_findings, 0);
    assert_eq!(prepared.review.comments.len(), 1);
    assert_eq!(prepared.review.comments[0].path, "src/lib.rs");
    assert_eq!(prepared.review.comments[0].line, 2);
    assert_eq!(prepared.review.comments[0].side, "RIGHT");
    assert!(
        prepared.review.body.contains("ollama/qwen3:latest"),
        "the summary names the model used: {}",
        prepared.review.body
    );
    assert!(
        prepared.review.body.contains(&repo.head_sha[..7]),
        "the summary names the short commit: {}",
        prepared.review.body
    );
    // The claim stays running for the posting step (T-009).
    assert_eq!(prepared.claim.state, PrReviewState::Running);
    assert_eq!(prepared.claim.model, "ollama/qwen3:latest");
    assert_eq!(prepared.claim.head_sha, repo.head_sha);

    // FR-005: the scripted agent called Bash, and its result came back to it.
    // The short JSON answer after the tool call is a structured deliverable,
    // not narration, so the sub-agent summary nudge must not replace it with
    // another request.
    let requests = captured(&harness);
    assert_eq!(
        requests.len(),
        2,
        "the tool step is followed by exactly one answer request (no summary nudge)"
    );
    assert_eq!(requests[0].model, "qwen3:latest");
    assert!(
        !requests[0].tools.is_empty(),
        "the reviewing agent has tools"
    );
    let tool_names: Vec<&str> = requests[0]
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert!(
        tool_names.len() <= 30,
        "the review must offer only the focused review tool surface, got {} tools: {tool_names:?}",
        tool_names.len()
    );
    for required in ["Bash", "read", "Glob", "Grep", "git_diff", "agent_complete"] {
        assert!(
            tool_names.contains(&required),
            "the review tool surface must keep {required}: {tool_names:?}"
        );
    }
    let review_system = requests[0].system.as_deref().unwrap_or_default();
    assert!(
        review_system.contains("## Available Tools"),
        "the review prompt still lists its available tools"
    );
    assert!(
        !review_system.contains("### `Bash`"),
        "the review prompt must use the compact tool reference, not the detailed duplicate"
    );
    assert!(
        request_text(&requests[0]).contains("pull request #7"),
        "the prompt names the pull request"
    );
    assert!(
        request_text(&requests[1]).contains(FORK_FILE_CONTENT),
        "the Bash result reading the head commit's file is returned to the agent: {}",
        request_text(&requests[1])
    );

    // FR-034: the review worktree is gone and the project's checkout untouched.
    assert!(
        !repo.worktree_for(7).exists(),
        "the review worktree is removed"
    );
    assert!(
        list_worktrees(&repo.project)
            .expect("list worktrees")
            .is_empty(),
        "no review worktree is left registered"
    );
    assert_eq!(
        git(
            &repo.project.worktree,
            &["rev-parse", "--abbrev-ref", "HEAD"]
        ),
        "main"
    );
    assert_eq!(git(&repo.project.worktree, &["status", "--porcelain"]), "");
    // T-008 does not post; the review is posted by the next step.
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-013: every page of the changed files is read, so a finding on a file
/// listed on a later page still anchors inline.
#[tokio::test]
async fn test_reviewer_reads_every_page_of_changed_files() {
    let repo = review_repo("pr_review_reviewer_pages", &[("src/lib.rs", LIB_SOURCE)]);
    repo.publish_pull(7);
    let server = MockServer::start().await;
    let first_page: Vec<Value> = (0..100)
        .map(|index| json!({"filename": format!("assets/file-{index:03}.bin")}))
        .collect();
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        first_page,
    )
    .await;
    // The second page holds the only file the finding can anchor to.
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/7/files"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![lib_file()]))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_LINE_2)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review reads page 2 and composes");

    assert_eq!(
        prepared.review.comments.len(),
        1,
        "the finding on the second page's file is an inline comment"
    );
    assert_eq!(prepared.review.body_findings, 0);
    let prompt = first_user_text(&captured(&harness)[0]);
    assert!(
        prompt.contains("Changed files (101)"),
        "every page's files are in the prompt: {prompt}"
    );
    assert!(prompt.contains("assets/file-000.bin"));
    assert!(prompt.contains("src/lib.rs"));
}

/// FR-018: `vcs.review.model` takes the review over the main model.
#[tokio::test]
async fn test_reviewer_uses_configured_model_over_main_model() {
    let repo = review_repo(
        "pr_review_reviewer_chosen_model",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        r#"{"vcs":{"review":{"enabled":true,"model":{"provider_id":"ollama","model_id":"chosen-model"}}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/main-model"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review runs");

    assert_eq!(prepared.claim.model, "ollama/chosen-model");
    assert_eq!(captured(&harness)[0].model, "chosen-model");
    assert!(
        prepared.review.body.contains("ollama/chosen-model"),
        "the summary names the chosen model: {}",
        prepared.review.body
    );
}

/// FR-019: with no `vcs.review.model`, the review runs on the main model.
#[tokio::test]
async fn test_reviewer_defaults_to_main_model_when_no_review_model_is_set() {
    let repo = review_repo(
        "pr_review_reviewer_main_model",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/main-model"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review runs");

    assert_eq!(prepared.claim.model, "ollama/main-model");
    assert_eq!(captured(&harness)[0].model, "main-model");
    assert!(prepared.review.body.contains("ollama/main-model"));
}

/// FR-019 (automatic review): with no main model from the caller, the stored
/// `selected_model` setting is the main model.
#[tokio::test]
async fn test_reviewer_automatic_review_uses_selected_model_setting() {
    let repo = review_repo("pr_review_reviewer_selected", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    harness
        .storage
        .set_setting("selected_model", "ollama/stored-model")
        .expect("store the selected model");
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        None,
        PrReviewClaimMode::Automatic,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the automatic review runs");

    assert_eq!(prepared.claim.model, "ollama/stored-model");
    assert_eq!(captured(&harness)[0].model, "stored-model");
}

/// FR-020: the head commit's AGENTS.md is loaded and the prompt names
/// `.github/copilot-instructions.md` when the head commit carries it.
#[tokio::test]
async fn test_reviewer_prompt_names_copilot_instructions_and_loads_agents_md_from_head() {
    let repo = review_repo(
        "pr_review_reviewer_guidelines",
        &[
            ("AGENTS.md", "GUIDELINES-FROM-HEAD: always run the tests.\n"),
            (
                "README.md",
                "README-FROM-HEAD-SHOULD-NOT-BE-IN-REVIEW-SYSTEM\n",
            ),
            (
                ".github/copilot-instructions.md",
                "COPILOT-FROM-HEAD: keep functions small.\n",
            ),
            ("src/lib.rs", LIB_SOURCE),
        ],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review runs");

    let requests = captured(&harness);
    let system = requests[0].system.as_deref().unwrap_or_default();
    assert!(
        system.contains("GUIDELINES-FROM-HEAD"),
        "the head commit's AGENTS.md is loaded as project guidelines"
    );
    assert!(
        !system.contains("README-FROM-HEAD-SHOULD-NOT-BE-IN-REVIEW-SYSTEM"),
        "the review sub-agent omits the README preview to keep the request small"
    );
    assert!(
        !system.contains("## Project Structure"),
        "the review sub-agent omits the file-tree preview to keep the request small"
    );
    let prompt = first_user_text(&requests[0]);
    assert!(
        prompt.contains(".github/copilot-instructions.md"),
        "the prompt names the Copilot instructions present in the head commit: {prompt}"
    );
}

/// FR-020: when the head commit has no Copilot instructions, the prompt does
/// not claim that it does.
#[tokio::test]
async fn test_reviewer_prompt_without_copilot_instructions_does_not_name_them() {
    let repo = review_repo(
        "pr_review_reviewer_no_copilot",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review runs");

    let prompt = first_user_text(&captured(&harness)[0]);
    assert!(
        !prompt.contains(".github/copilot-instructions.md"),
        "the prompt must not name a Copilot file the head commit lacks: {prompt}"
    );
}

/// FR-022: an answer that does not parse is restated once by the same model,
/// and the restated answer is used without running the review again.
#[tokio::test]
async fn test_reviewer_restates_unparseable_answer_once() {
    let repo = review_repo("pr_review_reviewer_restate", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![
            ScriptedReply::TextOnly(NOT_JSON),
            ScriptedReply::TextOnly(ANSWER_LINE_2),
        ],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the restated answer composes");

    assert_eq!(prepared.review.findings, 1);
    assert_eq!(prepared.review.comments.len(), 1);
    let requests = captured(&harness);
    assert_eq!(requests.len(), 2, "the agent run and one restatement");
    let restate = &requests[1];
    assert_eq!(restate.model, "qwen3:latest", "the same model restates it");
    assert!(
        restate.tools.is_empty(),
        "the restatement is a one-shot call with no tools"
    );
    let restate_text = first_user_text(restate);
    assert!(
        restate_text.contains("could not be parsed"),
        "the restatement says what went wrong: {restate_text}"
    );
    assert!(
        restate_text.contains(NOT_JSON),
        "the restatement holds the first answer: {restate_text}"
    );
    assert!(restate_text.contains("Answer with one JSON object"));
}

/// An answer that was cut off can still parse, and then lacks findings.
#[tokio::test]
async fn test_reviewer_fails_without_posting_when_the_answer_is_cut_off() {
    let repo = review_repo("pr_review_reviewer_cut_off", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let cut = ScriptedReply::Ends(ANSWER_LINE_2, LlmFinishReason::ContextWindow);
    let harness = harness(&repo, vec![cut], "{}", &[]);
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(reason.contains("cut off"), "{reason}");
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// The same for the restated answer: it parses, and may lack findings.
#[tokio::test]
async fn test_reviewer_fails_without_posting_when_the_restated_answer_is_cut_off() {
    let repo = review_repo(
        "pr_review_reviewer_restate_cut_off",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let replies = vec![
        ScriptedReply::TextOnly(NOT_JSON),
        ScriptedReply::Ends(ANSWER_LINE_2, LlmFinishReason::Length),
    ];
    let harness = harness(&repo, replies, "{}", &[]);
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(reason.contains("cut off"), "{reason}");
    assert_eq!(captured(&harness).len(), 2, "exactly one restatement");
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-022, FR-034: when the restated answer does not parse either, the review
/// ends as failed without posting and the worktree is removed.
#[tokio::test]
async fn test_reviewer_fails_without_posting_when_restated_answer_does_not_parse() {
    let repo = review_repo(
        "pr_review_reviewer_restate_fails",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    // The scripted provider repeats its last reply, so both answers are invalid.
    let harness = harness(&repo, vec![ScriptedReply::TextOnly(NOT_JSON)], "{}", &[]);
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(
        reason.contains("did not parse") && reason.contains("restated answer did not parse"),
        "the failure says the restated answer did not parse: {reason}"
    );
    assert_eq!(captured(&harness).len(), 2, "exactly one restatement");
    let claim = last_review(&harness, 7).expect("the claim is recorded");
    assert_eq!(claim.state, PrReviewState::Failed);
    assert!(
        claim.detail.contains("did not parse"),
        "detail: {}",
        claim.detail
    );
    assert!(claim.finished_at.is_some());
    assert!(
        !repo.worktree_for(7).exists(),
        "the review worktree is removed on failure"
    );
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-025: a GitLab merge request is refused with that reason before any read
/// or claim.
#[tokio::test]
async fn test_reviewer_refuses_gitlab_merge_request() {
    let repo = review_repo("pr_review_reviewer_gitlab", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = ReviewTarget {
        project: repo.project.clone(),
        remote: ProjectRemote {
            kind: RemoteKind::GitLab,
            host: "gitlab.com".to_string(),
            path: "group/project".to_string(),
            url: "https://gitlab.com/group/project.git".to_string(),
            remote_name: "origin".to_string(),
            default_branch: Some("main".to_string()),
        },
        source: RequestSource::GitLab(GitLabClient::with_credentials(
            server.uri(),
            "test-token".to_string(),
        )),
        number: 7,
        session_id: harness.session_id.clone(),
        main_model: Some("ollama/qwen3:latest".to_string()),
        mode: PrReviewClaimMode::OnDemand,
    };

    let failure = harness
        .reviewer
        .prepare(&target)
        .await
        .expect_err("a GitLab merge request cannot be reviewed");
    assert!(
        matches!(failure, ReviewFailure::NotStarted { .. }),
        "nothing is claimed: {failure:?}"
    );
    assert!(
        failure.reason().contains("GitLab") && failure.reason().contains("!7"),
        "{}",
        failure.reason()
    );
    assert!(captured(&harness).is_empty());
    assert!(last_review(&harness, 7).is_none());
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-025: a closed or merged pull request is refused with that reason and
/// nothing is claimed.
#[tokio::test]
async fn test_reviewer_refuses_closed_and_merged_pull_requests() {
    let repo = review_repo("pr_review_reviewer_closed", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_json(
            7,
            "closed",
            false,
            &repo.base_sha,
            &repo.head_sha,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_json(
            8,
            "closed",
            true,
            &repo.base_sha,
            &repo.head_sha,
        )))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );

    let closed = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let reason = failure_reason(harness.reviewer.prepare(&closed).await);
    assert!(
        reason.contains("not open") && reason.contains("closed"),
        "{reason}"
    );

    let merged = target(
        &repo,
        &harness,
        &server,
        8,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let reason = failure_reason(harness.reviewer.prepare(&merged).await);
    assert!(reason.contains("already merged"), "{reason}");

    assert!(captured(&harness).is_empty(), "no model is asked");
    assert!(last_review(&harness, 7).is_none());
    assert!(last_review(&harness, 8).is_none());
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-025: a pull request that does not exist is refused with that reason.
#[tokio::test]
async fn test_reviewer_refuses_missing_pull_request() {
    let repo = review_repo("pr_review_reviewer_missing", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/999"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        999,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let failure = harness
        .reviewer
        .prepare(&target)
        .await
        .expect_err("a missing pull request cannot be reviewed");

    assert!(matches!(failure, ReviewFailure::NotStarted { .. }));
    assert!(
        failure.reason().contains("pull request #999") && failure.reason().contains("404"),
        "the reason names the pull request and the 404: {}",
        failure.reason()
    );
    assert!(captured(&harness).is_empty());
    assert!(last_review(&harness, 999).is_none());
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-025, FR-034: when the head commit cannot be fetched, the review fails,
/// records the failure and leaves no worktree.
#[tokio::test]
async fn test_reviewer_reports_head_commit_that_cannot_be_checked_out() {
    // The fork commit is never pushed as a pull ref, so the fetch cannot find it.
    let repo = review_repo(
        "pr_review_reviewer_unfetchable",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file()],
    )
    .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(
        reason.contains("could not fetch pull request #7"),
        "the failure says the change could not be fetched: {reason}"
    );
    let claim = last_review(&harness, 7).expect("the claim is recorded");
    assert_eq!(claim.state, PrReviewState::Failed);
    assert!(claim.detail.contains("could not fetch pull request #7"));
    assert!(captured(&harness).is_empty(), "no model is asked");
    assert!(!repo.worktree_for(7).exists());
    assert!(
        list_worktrees(&repo.project)
            .expect("list worktrees")
            .is_empty(),
        "no review worktree is left registered"
    );
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-026, FR-027: an unregistered reviewing provider ends the review as
/// failed, recorded, and never falls back to the main model's provider.
#[tokio::test]
async fn test_reviewer_fails_when_provider_is_not_registered() {
    let repo = review_repo(
        "pr_review_reviewer_no_provider",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        r#"{"vcs":{"review":{"enabled":true,"model":{"provider_id":"nosuchprovider","model_id":"model-x"}}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::Automatic,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(
        reason.contains("nosuchprovider") && reason.contains("not registered"),
        "the failure names the missing provider: {reason}"
    );
    assert!(
        !reason.contains("ollama"),
        "the review is not run on the main model's provider: {reason}"
    );
    assert!(captured(&harness).is_empty(), "no fallback model is called");
    let claim = last_review(&harness, 7).expect("the failed review is recorded");
    assert_eq!(claim.state, PrReviewState::Failed);
    assert_eq!(claim.model, "nosuchprovider/model-x");
    assert!(claim.detail.contains("nosuchprovider"));
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-026: a registered provider with no usable key ends the review as failed
/// without asking any model and without posting.
#[tokio::test]
async fn test_reviewer_fails_when_provider_has_no_key() {
    let repo = review_repo("pr_review_reviewer_no_key", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        r#"{"vcs":{"review":{"enabled":true,"model":{"provider_id":"review_test_provider","model_id":"m"}}}}"#,
        &["review_test_provider"],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(
        reason.contains("review_test_provider") && reason.contains("no usable key"),
        "the failure names the provider and its missing key: {reason}"
    );
    assert!(captured(&harness).is_empty(), "no model is called");
    let claim = last_review(&harness, 7).expect("the failed review is recorded");
    assert_eq!(claim.state, PrReviewState::Failed);
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// FR-017: while a review of a pull request is running, another is refused
/// without starting work.
#[tokio::test]
async fn test_reviewer_refuses_second_review_of_running_pull_request() {
    let repo = review_repo("pr_review_reviewer_running", &[("src/lib.rs", LIB_SOURCE)]);
    repo.publish_pull(7);
    let server = MockServer::start().await;
    mount_pull(
        &server,
        7,
        pull_json(7, "open", false, &repo.base_sha, &repo.head_sha),
        vec![lib_file()],
    )
    .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
    );
    harness
        .storage
        .claim_pr_review(
            "github.com",
            "acme/app",
            7,
            &repo.head_sha,
            "ollama/qwen3:latest",
            PrReviewClaimMode::OnDemand,
        )
        .expect("claim")
        .expect("the pull request is free");
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );

    let failure = harness
        .reviewer
        .prepare(&target)
        .await
        .expect_err("a second review is refused while the first runs");

    assert!(matches!(failure, ReviewFailure::NotStarted { .. }));
    assert!(
        failure.reason().contains("already running"),
        "{}",
        failure.reason()
    );
    assert!(captured(&harness).is_empty(), "no model is asked");
    let claim = last_review(&harness, 7).expect("the running row stays");
    assert_eq!(claim.state, PrReviewState::Running);
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// NFR-002: a review run is bounded and ends as failed when the bound passes.
#[tokio::test]
async fn test_reviewer_times_out_a_hung_review() {
    assert_eq!(REVIEW_TIME_LIMIT_SECS, 30 * 60);
    let repo = review_repo("pr_review_reviewer_timeout", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness_custom(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
        Some(Duration::from_secs(30)),
        None,
        Some(1),
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let started = std::time::Instant::now();

    let reason = failure_reason(harness.reviewer.prepare(&target).await);

    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the review ended at its 1-second bound"
    );
    assert!(
        reason.contains("timed out"),
        "the failure names the bound: {reason}"
    );
    let claim = last_review(&harness, 7).expect("the failed review is recorded");
    assert_eq!(claim.state, PrReviewState::Failed);
    assert!(claim.detail.contains("timed out"));
    assert!(
        !repo.worktree_for(7).exists(),
        "the review worktree is removed when the run times out"
    );
    assert!(posts(&server).await.is_empty(), "nothing may be posted");
}

/// NFR-002: at most one review runs at a time in the process; the second claim
/// waits for the one-permit semaphore instead of running alongside the first.
#[tokio::test]
async fn test_reviewer_runs_one_review_at_a_time() {
    let repo = review_repo(
        "pr_review_reviewer_one_at_a_time",
        &[("src/lib.rs", LIB_SOURCE)],
    );
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    mount_open_pull(&repo, &server, 9).await;
    let (notify_tx, mut notify_rx) = tokio::sync::mpsc::unbounded_channel();
    let harness = harness_custom(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        "{}",
        &[],
        Some(Duration::from_secs(2)),
        Some(notify_tx),
        None,
    );

    let first_target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let first_reviewer = Arc::clone(&harness.reviewer);
    let first = tokio::spawn(async move { first_reviewer.prepare(&first_target).await });
    // Wait until the first review is inside its model call.
    tokio::time::timeout(Duration::from_secs(20), notify_rx.recv())
        .await
        .expect("the first review reaches the model")
        .expect("the notification channel is open");
    assert_eq!(captured(&harness).len(), 1);

    let second_target = target(
        &repo,
        &harness,
        &server,
        9,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let second_reviewer = Arc::clone(&harness.reviewer);
    let second = tokio::spawn(async move { second_reviewer.prepare(&second_target).await });

    // The second review claims its row, then must wait for the one permit.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if last_review(&harness, 9).is_some() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the second review never recorded its claim"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The claim as it stands while the review is queued behind the permit.
    let queued = last_review(&harness, 9).expect("the second review's claim");
    assert_eq!(
        captured(&harness).len(),
        1,
        "the second review must not call the model while the first holds the permit"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        captured(&harness).len(),
        1,
        "the second review is still waiting for the permit"
    );

    let first_prepared = first
        .await
        .expect("the first task joins")
        .expect("the first review runs");
    let second_prepared = second
        .await
        .expect("the second task joins")
        .expect("the second review runs");
    assert_eq!(first_prepared.review.commit_id, repo.head_sha);
    assert_eq!(second_prepared.review.commit_id, repo.head_sha);
    // FR-017, NFR-002: the abandonment window runs from the moment the review
    // began, not from when it queued behind another: `prepare` moved the row's
    // `started_at` once it held the permit, so a review that waited its turn is
    // never taken for one whose process died.
    let started = last_review(&harness, 9).expect("the second review's row");
    assert_eq!(started.state, PrReviewState::Running);
    let queued_at = chrono::DateTime::parse_from_rfc3339(&queued.started_at).expect("queued time");
    let started_at = chrono::DateTime::parse_from_rfc3339(&started.started_at).expect("start time");
    assert!(
        started_at > queued_at,
        "the queued claim's start time was moved to when the review actually began: {} -> {}",
        queued.started_at,
        started.started_at
    );
    assert_eq!(
        captured(&harness).len(),
        2,
        "the second review ran after the first finished"
    );
    assert!(!repo.worktree_for(7).exists());
    assert!(!repo.worktree_for(9).exists());
}

/// Drains the events already published to `rx`, returning the notice messages
/// sent to the harness's session.
fn notices(harness: &Harness, rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    let mut messages = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(Event::AgentNotice {
                session_id,
                message,
            }) if session_id == harness.session_id => messages.push(message),
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
    messages
}

/// Every POST the mock server received, with its parsed JSON body.
async fn post_bodies(server: &MockServer) -> Vec<Value> {
    let mut bodies = Vec::new();
    for request in server.received_requests().await.unwrap_or_default() {
        if request.method.as_str() == "POST" {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            bodies.push(body);
        }
    }
    bodies
}

/// FR-003, FR-012, FR-014: the composed review is posted as one `COMMENT`
/// review on the head commit, exactly the JSON that was composed; the recorded
/// row carries the forge's id, the URL and the finding counts; and one notice in
/// the session that started the review gives the count and the review URL.
#[tokio::test]
async fn test_reviewer_posts_comment_review_records_outcome_and_announces_url() {
    const REVIEW_ID: u64 = 4242;
    const REVIEW_URL: &str = "https://github.com/acme/app/pull/7#pullrequestreview-4242";
    let repo = review_repo("pr_review_post", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": REVIEW_ID,
            "html_url": REVIEW_URL,
        })))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_LINE_2)],
        r#"{"vcs":{"review":{"enabled":true}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let mut rx = harness.events.subscribe();

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review composes");
    let composed_json = prepared.review.to_json();
    let posted = harness
        .reviewer
        .post(&target, prepared)
        .await
        .expect("the review posts");

    assert_eq!(posted.review_id, REVIEW_ID);
    assert_eq!(posted.url, REVIEW_URL);
    assert_eq!(posted.findings, 1);
    assert_eq!(posted.body_findings, 0);
    assert!(!posted.body_only);

    // FR-003: one POST of exactly the composed review, as a COMMENT review on
    // the head commit that was reviewed.
    let bodies = post_bodies(&server).await;
    assert_eq!(bodies.len(), 1, "one review post: {bodies:?}");
    let sent = &bodies[0];
    assert_eq!(
        sent, &composed_json,
        "the posted JSON is the composed review"
    );
    assert_eq!(sent["event"], "COMMENT");
    assert_eq!(sent["commit_id"], repo.head_sha.as_str());
    assert_eq!(
        sent["comments"].as_array().map(Vec::len),
        Some(1),
        "the finding is one inline comment: {sent}"
    );

    // FR-012: the row records the posted review.
    let row = last_review(&harness, 7).expect("the posted review is recorded");
    assert_eq!(row.state, PrReviewState::Posted);
    assert_eq!(row.review_id, Some(REVIEW_ID));
    assert_eq!(row.findings, 1);
    assert_eq!(row.body_findings, 0);
    assert_eq!(row.detail, REVIEW_URL);
    assert!(row.finished_at.is_some(), "the row is finished");

    // FR-014: one notice in the session that started the review.
    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("review posted"),
        "the notice says the review posted: {}",
        messages[0]
    );
    assert!(
        messages[0].contains("1 finding"),
        "the notice gives the finding count: {}",
        messages[0]
    );
    assert!(
        messages[0].contains(REVIEW_URL),
        "the notice gives the review URL: {}",
        messages[0]
    );
}

/// FR-024: when GitHub answers the review post with 422, the review is posted
/// once more with every finding in the body and no inline comments, and the
/// row records every finding as a body finding.
#[tokio::test]
async fn test_reviewer_posts_body_only_review_when_github_answers_422() {
    const REVIEW_ID: u64 = 77;
    const REVIEW_URL: &str = "https://github.com/acme/app/pull/7#pullrequestreview-77";
    let repo = review_repo("pr_review_post_422", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    // The first answer refuses the inline comments; the second accepts the
    // body-only review.
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "message": "Unprocessable Entity",
            "errors": [{"resource": "PullRequestReview", "field": "comments", "code": "invalid"}],
        })))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": REVIEW_ID,
            "html_url": REVIEW_URL,
        })))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_LINE_2)],
        r#"{"vcs":{"review":{"enabled":true}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let mut rx = harness.events.subscribe();

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review composes");
    let posted = harness
        .reviewer
        .post(&target, prepared)
        .await
        .expect("the body-only fallback posts");

    assert!(posted.body_only, "the review was posted body only");
    assert_eq!(posted.review_id, REVIEW_ID);
    assert_eq!(posted.url, REVIEW_URL);
    assert_eq!(posted.findings, 1);
    assert_eq!(
        posted.body_findings, 1,
        "the finding is reported in the body"
    );

    let bodies = post_bodies(&server).await;
    assert_eq!(
        bodies.len(),
        2,
        "the review is posted once more: {bodies:?}"
    );
    let first = &bodies[0];
    let second = &bodies[1];
    assert_eq!(
        first["comments"].as_array().map(Vec::len),
        Some(1),
        "the first post carried the inline comment: {first}"
    );
    assert!(
        second.get("comments").is_none(),
        "the retry carries no inline comments: {second}"
    );
    assert_eq!(second["event"], "COMMENT");
    assert_eq!(second["commit_id"], repo.head_sha.as_str());
    let body = second["body"].as_str().unwrap_or_default().to_string();
    assert!(
        body.contains("`src/lib.rs`:2"),
        "the finding's heading is in the body: {body}"
    );
    assert!(
        body.contains("The sum is off by one"),
        "the finding's text is in the body: {body}"
    );

    let row = last_review(&harness, 7).expect("the posted review is recorded");
    assert_eq!(row.state, PrReviewState::Posted);
    assert_eq!(row.review_id, Some(REVIEW_ID));
    assert_eq!(row.findings, 1);
    assert_eq!(
        row.body_findings, 1,
        "every finding is recorded as a body finding"
    );

    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("review posted") && messages[0].contains(REVIEW_URL),
        "the notice says the review posted and gives its URL: {}",
        messages[0]
    );
    assert!(
        messages[0].contains("inline comments"),
        "the notice says the inline comments were rejected: {}",
        messages[0]
    );
}

/// FR-024: any error other than 422 ends the review as failed and is not
/// retried - after a lost connection the first post may have succeeded - and
/// the notice gives the reason and names `/review <number>` (FR-014, FR-027).
#[tokio::test]
async fn test_reviewer_does_not_retry_a_review_post_after_a_server_error() {
    let repo = review_repo("pr_review_post_500", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/app/pulls/7/reviews"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({"message": "Server Error"})))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_LINE_2)],
        r#"{"vcs":{"review":{"enabled":true}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let mut rx = harness.events.subscribe();

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review composes");
    let reason = failure_reason(harness.reviewer.post(&target, prepared).await);

    assert!(
        reason.contains("could not post the review"),
        "the reason says the post failed: {reason}"
    );
    let bodies = post_bodies(&server).await;
    assert_eq!(bodies.len(), 1, "a failed post is not retried: {bodies:?}");
    let row = last_review(&harness, 7).expect("the failed review is recorded");
    assert_eq!(row.state, PrReviewState::Failed);
    assert_eq!(row.review_id, None);
    assert!(
        row.detail.contains("could not post the review"),
        "the row carries the reason: {}",
        row.detail
    );

    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("review failed"),
        "the notice says the review failed: {}",
        messages[0]
    );
    assert!(
        messages[0].contains("Run `/review 7` to try again"),
        "the notice names the way to try again (FR-027): {}",
        messages[0]
    );
}

/// FR-028: when `vcs.review.enabled` is false as the review is ready to post,
/// the review is discarded: nothing is posted, the row is recorded as failed
/// and the notice says so.
#[tokio::test]
async fn test_reviewer_discards_review_when_feature_turned_off_before_posting() {
    let repo = review_repo("pr_review_post_off", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    // `vcs.review.enabled` is false when the review is ready to post: the
    // feature was turned off while it ran.
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_LINE_2)],
        "{}",
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let mut rx = harness.events.subscribe();

    let prepared = harness
        .reviewer
        .prepare(&target)
        .await
        .expect("the review composes");
    let reason = failure_reason(harness.reviewer.post(&target, prepared).await);

    assert!(reason.contains("turned off"), "{reason}");
    assert!(
        posts(&server).await.is_empty(),
        "a discarded review is posted nowhere"
    );
    let row = last_review(&harness, 7).expect("the discarded review is recorded");
    assert_eq!(row.state, PrReviewState::Failed);
    assert_eq!(row.review_id, None);
    assert!(
        row.detail.contains("vcs.review.enabled"),
        "the row says why it was discarded: {}",
        row.detail
    );

    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("discarded"),
        "the notice says the review was discarded: {}",
        messages[0]
    );
    assert!(
        !messages[0].contains("review posted"),
        "the notice does not claim it was posted: {}",
        messages[0]
    );
}

/// FR-014, FR-025: a review that is refused before it starts still publishes
/// one notice with the reason, and posts nothing.
#[tokio::test]
async fn test_reviewer_run_announces_a_refused_review_without_posting() {
    let repo = review_repo("pr_review_run_refused", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_json(
            7,
            "closed",
            false,
            &repo.base_sha,
            &repo.head_sha,
        )))
        .mount(&server)
        .await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        r#"{"vcs":{"review":{"enabled":true}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::OnDemand,
    );
    let mut rx = harness.events.subscribe();

    let reason = failure_reason(harness.reviewer.run(&target).await);

    assert!(reason.contains("not open"), "{reason}");
    assert!(
        posts(&server).await.is_empty(),
        "a refused review is posted nowhere"
    );
    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("review not started") && messages[0].contains("not open"),
        "the notice gives the reason: {}",
        messages[0]
    );
    assert!(
        !messages[0].contains("Run `/review"),
        "a review that never started has nothing to retry: {}",
        messages[0]
    );
}

/// FR-014, FR-027: a review that fails after it was claimed publishes one
/// notice naming the reason and `/review <number>`, and posts nothing.
#[tokio::test]
async fn test_reviewer_run_announces_a_failed_review_with_retry_hint() {
    let repo = review_repo("pr_review_run_failed", &[("src/lib.rs", LIB_SOURCE)]);
    let server = MockServer::start().await;
    mount_open_pull(&repo, &server, 7).await;
    let harness = harness(
        &repo,
        vec![ScriptedReply::TextOnly(ANSWER_EMPTY)],
        r#"{"vcs":{"review":{"enabled":true,"model":{"provider_id":"nosuchprovider","model_id":"model-x"}}}}"#,
        &[],
    );
    let target = target(
        &repo,
        &harness,
        &server,
        7,
        Some("ollama/qwen3:latest"),
        PrReviewClaimMode::Automatic,
    );
    let mut rx = harness.events.subscribe();

    let reason = failure_reason(harness.reviewer.run(&target).await);

    assert!(reason.contains("nosuchprovider"), "{reason}");
    assert!(
        posts(&server).await.is_empty(),
        "a failed review is posted nowhere"
    );
    let messages = notices(&harness, &mut rx);
    assert_eq!(messages.len(), 1, "one notice: {messages:?}");
    assert!(
        messages[0].contains("nosuchprovider") && messages[0].contains("not registered"),
        "the notice names the reason: {}",
        messages[0]
    );
    assert!(
        messages[0].contains("Run `/review 7` to try again"),
        "the notice names the way to try again: {}",
        messages[0]
    );
}
