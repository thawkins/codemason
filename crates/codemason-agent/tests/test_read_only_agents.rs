//! The built-in agents that are described as read-only can only read.

use std::sync::Arc;

use codemason_agent::agent::ToolLimit;
use codemason_agent::session::permissions::is_write_capable_permission_category;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, create_default_registry};
use codemason_config::{LazyLoadMode, tools_lazy_load};
use serde_json::{Value, json};

#[path = "support/agent_turn.rs"]
mod agent_turn;
use agent_turn::Project;

const LIMITED: [&str; 5] = ["ask", "plan", "explore", "security-auditor", "team-leader"];

/// A project in which every permission question is answered with yes.
fn project() -> Project {
    Project {
        auto_approve: true,
        ..Project::new()
    }
}

fn write() -> (&'static str, Value) {
    ("Write", json!({ "path": "a.txt", "content": "new" }))
}

fn bash() -> (&'static str, Value) {
    ("Bash", json!({ "command": "touch b.txt" }))
}

#[tokio::test]
async fn each_limited_agent_is_refused_a_write() {
    for name in LIMITED {
        let project = project();
        let (calls, _) = project.turn(name, &[write(), bash()]).await;
        assert_eq!(calls.len(), 2, "{name}: {calls:?}");
        for call in &calls {
            assert!(!call.done, "{name}: {call:?}");
            assert!(call.error.contains("only reads"), "{name}: {call:?}");
        }
        assert!(!project.path().join("a.txt").exists(), "{name}");
        assert!(!project.path().join("b.txt").exists(), "{name}");
    }
}

#[tokio::test]
async fn an_alias_does_not_get_around_the_limit() {
    let project = project();
    let calls = [
        ("bash", json!({ "command": "touch b.txt" })),
        ("write_file", json!({ "path": "a.txt", "content": "new" })),
    ];
    let (calls, _) = project.turn("explore", &calls).await;
    assert!(calls.iter().all(|call| !call.done), "{calls:?}");
    assert!(!project.path().join("a.txt").exists());
    assert!(!project.path().join("b.txt").exists());
}

#[tokio::test]
async fn a_limited_agent_can_still_read() {
    let project = project();
    std::fs::write(project.path().join("a.txt"), "what it says").unwrap();
    let read = ("read", json!({ "path": "a.txt" }));
    let (calls, _) = project.turn("explore", &[read]).await;
    assert!(calls[0].done, "{calls:?}");
    assert!(calls[0].output.contains("what it says"), "{calls:?}");
}

#[tokio::test]
async fn the_model_is_offered_only_allowed_tools() {
    for (name, limit) in [
        ("explore", ToolLimit::ReadOnly),
        ("team-leader", ToolLimit::TeamLeader),
    ] {
        let (_, requests) = project().turn(name, &[]).await;
        let offered: Vec<_> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
        assert!(offered.contains(&"read"), "{name}: {offered:?}");
        let more: Vec<_> = offered.iter().filter(|tool| !limit.allows(tool)).collect();
        assert!(more.is_empty(), "{name}: {more:?}");
        assert!(!offered.contains(&"Bash"), "{name}");
        assert_eq!(offered.contains(&"team_create"), name == "team-leader");
    }
}

/// Runs `turns` while most tools are left out of the request until asked for.
fn lazily<T>(turns: impl Future<Output = T>) -> T {
    let _lock = crate::global_env_lock();
    let mode = tools_lazy_load::mode();
    tools_lazy_load::set_mode(LazyLoadMode::On);
    let result = tokio::runtime::Runtime::new().unwrap().block_on(turns);
    tools_lazy_load::set_mode(mode);
    result
}

#[test]
fn deferred_tools_are_not_offered() {
    let calls = [
        ("load_tools", json!({ "tools": ["git_commit"] })),
        ("tool_search", json!({ "query": "git commit" })),
        ("load_tools", json!({ "tools": ["tool_info"] })),
        ("tool_info", json!({})),
    ];
    let project = project();
    let (calls, requests) = lazily(project.turn("explore", &calls));
    assert!(!calls[0].done, "{calls:?}");
    assert!(calls[2].done, "{calls:?}");
    for call in [&calls[1], &calls[3]] {
        assert!(call.done, "{call:?}");
        assert!(!call.output.contains("git_commit"), "{call:?}");
        assert!(call.output.contains("git_log"), "{call:?}");
    }
    for request in &requests {
        let system = format!("{:?}", request.system);
        assert!(!system.contains("git_commit"), "{system}");
    }
}

/// `/plan` and the way back, in one session.
#[test]
fn the_limit_ends_with_the_agent() {
    let project = project();
    let turns = lazily(project.turns(&[
        ("plan", &[write()]),
        ("general", &[write()]),
        ("plan", &[bash()]),
    ]));
    let done: Vec<_> = turns.iter().map(|(calls, _)| calls[0].done).collect();
    assert_eq!(done, [false, true, false]);
    for (i, (_, requests)) in turns.iter().enumerate() {
        for request in requests {
            let has_bash = request.tools.iter().any(|tool| tool.name == "Bash");
            assert_eq!(has_bash, i == 1, "turn {i}");
        }
    }
}

#[tokio::test]
async fn settings_cannot_lift_the_limit() {
    let mut project = project();
    let allow = |what: &str| json!({ "permission": what, "pattern": "**", "action": "allow" });
    let rules = json!([allow("edit"), allow("bash")]);
    project.config = json!({
        "permission": rules,
        "agent": { "explore": { "permission": rules } },
    });
    let (calls, _) = project.turn("explore", &[write(), bash()]).await;
    assert!(calls.iter().all(|call| !call.done), "{calls:?}");
}

/// A tool of an MCP server.
struct Remote;

#[async_trait::async_trait]
impl Tool for Remote {
    fn name(&self) -> &'static str {
        "mcp_remote"
    }
    fn description(&self) -> &'static str {
        "Does something elsewhere"
    }
    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }
    fn permission_category(&self) -> &'static str {
        "mcp"
    }
    async fn execute(&self, _: Value, _: &ToolContext) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput {
            content: "it ran".to_string(),
            metadata: None,
        })
    }
}

#[tokio::test]
async fn an_mcp_tool_is_refused() {
    let mut project = project();
    project.tools.push(Arc::new(Remote));
    let call = [("mcp_remote", json!({}))];
    let (calls, _) = project.turn("explore", &call).await;
    assert!(!calls[0].done, "{calls:?}");
    let (calls, _) = project.turn("general", &call).await;
    assert!(calls[0].done, "{calls:?}");
}

/// The allowed tools whose category is not one of reading, and why each is there.
const EXCEPTIONS: &[&str] = &[
    // Change nothing outside the session.
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "DateTime",
    "agent_complete",
    "calculator",
    "codemason_info",
    "commands_info",
    "load_tools",
    "os_info",
    "think",
    "tool_info",
    "tool_search",
    // Refreshes codemason's own index.
    "codeindex_reindex",
    // What a member of a team does to work in it.
    "team_broadcast",
    "team_idle",
    "team_memory_read",
    "team_message",
    "team_read_messages",
    "team_shutdown_ack",
    "team_submit_plan",
    "team_task_claim",
    "team_task_complete",
];

#[test]
fn every_allowed_tool_only_reads() {
    let mut read_only = 0;
    for tool in create_default_registry().all_tools() {
        let name = tool.name();
        let reads = !is_write_capable_permission_category(tool.permission_category());
        if ToolLimit::ReadOnly.allows(name) {
            read_only += 1;
            assert!(reads || EXCEPTIONS.contains(&name), "{name}");
        } else {
            assert!(!EXCEPTIONS.contains(&name), "{name}");
        }
        // The leader has more, and no way to change a file or start an agent
        // outside its team.
        if ToolLimit::TeamLeader.allows(name) && !ToolLimit::ReadOnly.allows(name) {
            let category = tool.permission_category();
            assert!(
                category == "team:manage" || category.starts_with("agent:"),
                "{name}"
            );
            assert_ne!(name, "new_agent");
        }
    }
    let listed = ToolLimit::ReadOnly.tools().unwrap();
    assert_eq!(read_only, listed.len(), "each name is that of a tool");
}

#[test]
fn other_agents_have_no_limit() {
    let project = Project::with_careful(json!([]));
    for name in ["general", "build", "rust-coder", "careful"] {
        assert_eq!(project.agent(name).tool_limit, ToolLimit::None, "{name}");
    }
}
