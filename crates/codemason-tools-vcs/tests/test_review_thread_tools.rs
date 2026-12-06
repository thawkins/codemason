//! The review follow-through tools: replying on a review conversation and
//! resolving it.
//!
//! These are the two steps Auto-fix's review wake-up treats as the end of the
//! job, so the properties that matter here are that they are registered (a tool
//! no registry lists is never offered to the agent) and that a malformed call
//! names the parameter it is missing **before** it asks for a credential - an
//! agent told "GitHub not authenticated" when it simply forgot `thread_id` goes
//! looking in the wrong place.

use std::path::PathBuf;
use std::sync::Arc;

use codemason_tools_vcs::Tool;
use codemason_tools_vcs::ToolContext;
use codemason_tools_vcs::github::{GitHubReplyReviewThreadTool, GitHubResolveReviewThreadTool};
use codemason_tools_vcs::gitlab::{GitLabReplyToDiscussionTool, GitLabResolveDiscussionTool};
use codemason_tools_vcs::registry::create_vcs_registry;
use serde_json::{Value, json};

/// A context whose working directory is never read: every test here stops at
/// the parameter check, before a client is built or a project is detected.
fn ctx() -> ToolContext {
    ToolContext {
        session_id: "test".to_string(),
        working_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        storage: None,
        config: None,
    }
}

fn find(tools: &[Arc<dyn Tool>], name: &str) -> Arc<dyn Tool> {
    tools
        .iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("{name} must be in the VCS registry"))
        .clone()
}

#[test]
fn test_review_follow_through_tools_are_registered_and_write_capable() {
    let tools = create_vcs_registry();

    // The pair per forge: reply on the conversation the reviewer reads, then
    // resolve it, which is what lets the wake-up name them.
    for (name, category) in [
        ("github_reply_review_thread", "github:write"),
        ("github_resolve_review_thread", "github:write"),
        ("gitlab_reply_to_discussion", "gitlab:write"),
        ("gitlab_resolve_discussion", "gitlab:write"),
    ] {
        let tool = find(&tools, name);
        assert_eq!(tool.permission_category(), category, "{name}");
        assert!(
            !tool.description().is_empty(),
            "{name} must describe itself"
        );
        assert_eq!(
            tool.parameters_schema().get("type").and_then(Value::as_str),
            Some("object"),
            "{name} must expose an object schema"
        );
    }

    // Both pairs refuse an undeclared property rather than ignoring it, so a
    // misnamed parameter fails the call instead of silently doing nothing.
    for name in [
        "github_reply_review_thread",
        "github_resolve_review_thread",
        "gitlab_reply_to_discussion",
        "gitlab_resolve_discussion",
    ] {
        assert_eq!(
            find(&tools, name)
                .parameters_schema()
                .get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{name} must reject undeclared parameters"
        );
    }
}

/// Every required parameter is named by the tool's own schema, so the refusal
/// a caller reads and the schema a model reads cannot drift apart.
#[test]
fn test_review_follow_through_tool_schemas_require_their_ids() {
    let cases: [(&str, &[&str]); 4] = [
        ("github_reply_review_thread", &["body", "thread_id"]),
        ("github_resolve_review_thread", &["thread_id"]),
        (
            "gitlab_reply_to_discussion",
            &["body", "discussion_id", "iid"],
        ),
        ("gitlab_resolve_discussion", &["discussion_id", "iid"]),
    ];
    let tools = create_vcs_registry();

    for (name, required) in cases {
        let tool = find(&tools, name);
        let schema = tool.parameters_schema();
        let mut listed: Vec<&str> = schema["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} must declare required parameters"))
            .iter()
            .filter_map(Value::as_str)
            .collect();
        listed.sort_unstable();
        let mut expected: Vec<&str> = required.to_vec();
        expected.sort_unstable();
        assert_eq!(listed, expected, "{name}: {schema}");
    }
}

#[tokio::test]
async fn test_github_reply_review_thread_names_the_missing_parameter_first() {
    let tool = GitHubReplyReviewThreadTool;

    let no_thread = tool.execute(json!({ "body": "done" }), &ctx()).await;
    let err = no_thread.expect_err("a reply with no thread id must be refused");
    assert!(
        format!("{err:#}").contains("thread_id"),
        "the refusal names the parameter that is missing: {err:#}"
    );

    let no_body = tool
        .execute(json!({ "thread_id": "PRRT_kwDOA" }), &ctx())
        .await;
    let err = no_body.expect_err("a reply with no body must be refused");
    assert!(
        format!("{err:#}").contains("body"),
        "the refusal names the parameter that is missing: {err:#}"
    );
}

#[tokio::test]
async fn test_github_resolve_review_thread_names_the_missing_parameter_first() {
    let tool = GitHubResolveReviewThreadTool;

    let err = tool
        .execute(json!({}), &ctx())
        .await
        .expect_err("a resolve with no thread id must be refused");
    assert!(
        format!("{err:#}").contains("thread_id"),
        "the refusal names the parameter that is missing: {err:#}"
    );
}

#[tokio::test]
async fn test_gitlab_reply_to_discussion_names_the_missing_parameter_first() {
    let tool = GitLabReplyToDiscussionTool;

    for (input, missing) in [
        (json!({ "discussion_id": "abc", "body": "done" }), "iid"),
        (json!({ "iid": 7, "body": "done" }), "discussion_id"),
        (json!({ "iid": 7, "discussion_id": "abc" }), "body"),
    ] {
        let err = tool
            .execute(input.clone(), &ctx())
            .await
            .expect_err("an incomplete reply must be refused");
        assert!(
            format!("{err:#}").contains(missing),
            "{input} must name '{missing}': {err:#}"
        );
    }
}

#[tokio::test]
async fn test_gitlab_resolve_discussion_names_the_missing_parameter_first() {
    let tool = GitLabResolveDiscussionTool;

    for (input, missing) in [
        (json!({ "discussion_id": "abc" }), "iid"),
        (json!({ "iid": 7 }), "discussion_id"),
    ] {
        let err = tool
            .execute(input.clone(), &ctx())
            .await
            .expect_err("an incomplete resolve must be refused");
        assert!(
            format!("{err:#}").contains(missing),
            "{input} must name '{missing}': {err:#}"
        );
    }
}
