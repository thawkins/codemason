//! The tools that the read-only built-in agents may use.
//!
//! These are lists of what is allowed, not of what is forbidden: a new tool stays
//! out until someone adds it here. The tools of MCP servers and plugins stay out,
//! because nothing says for certain whether they only read, and so do `Skill` and
//! `new_agent`, because the agent they start could write.

use serde::{Deserialize, Serialize};

/// What every read-only agent may use.
const READ_ONLY_TOOLS: &[&str] = &[
    // Files.
    "read",
    "list",
    "Glob",
    "Grep",
    "file_info",
    "diff_files",
    "pdf_read",
    "get_env",
    // The code index; a new index is codemason's own data.
    "codeindex_communities",
    "codeindex_dependencies",
    "codeindex_explain",
    "codeindex_godnodes",
    "codeindex_path",
    "codeindex_references",
    "codeindex_search",
    "codeindex_status",
    "codeindex_symbols",
    "codeindex_reindex",
    // Git: what reads.
    "git_branch",
    "git_diff",
    "git_log",
    "git_show",
    "git_status",
    // GitHub: what reads.
    "github_get_actions",
    "github_get_issue",
    "github_get_pr",
    "github_list_issues",
    "github_list_prs",
    // GitLab: what reads.
    "gitlab_get_issue",
    "gitlab_get_job",
    "gitlab_get_job_log",
    "gitlab_get_mr",
    "gitlab_get_pipeline",
    "gitlab_list_issues",
    "gitlab_list_jobs",
    "gitlab_list_mrs",
    "gitlab_list_pipelines",
    // The web, without `http_request`, which can send data.
    "webfetch",
    "websearch",
    "mf_crawl",
    "mf_fetch",
    "mf_search",
    // codemason's own data: what reads.
    "memory_recall",
    "conversation_search",
    "session_search",
    "spec_coverage",
    "spec_list",
    "spec_read",
    "spec_search",
    "scheduled_list",
    "autofix_status",
    // Working as an agent.
    "think",
    "agent_complete",
    "load_tools",
    "tool_search",
    "tool_info",
    "commands_info",
    "codemason_info",
    "model_info",
    "os_info",
    "mf_version",
    "calculator",
    "DateTime",
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
    // Working as a member of a team.
    "team_status",
    "team_task_list",
    "team_task_claim",
    "team_task_complete",
    "team_message",
    "team_broadcast",
    "team_read_messages",
    "team_memory_read",
    "team_idle",
    "team_submit_plan",
    "team_shutdown_ack",
];

/// Tools that only read but that only the desktop app has, so that they are in no
/// list of [`ToolLimit::tools`], whose names every registry has.
pub(super) const APP_TOOLS: &[&str] = &[crate::desk::TOOL];

/// What a team leader may use besides: the tools that run its team.
const TEAM_LEADER_TOOLS: &[&str] = &[
    "team_create",
    "team_spawn",
    "team_assign_task",
    "team_task_create",
    "team_task_cancel",
    "team_approve_plan",
    "team_shutdown_teammate",
    "team_cleanup",
    "team_wait",
    "list_agents",
    "wait_agents",
    "cancel_agent",
];

/// Which tools an agent may use at all, whatever the rules and settings say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolLimit {
    /// Every tool.
    #[default]
    None,
    /// The tools that only read.
    ReadOnly,
    /// The tools that only read, and those that run a team.
    TeamLeader,
}

impl ToolLimit {
    /// The names of the tools that the limit leaves; `None` if it leaves all.
    #[must_use]
    pub fn tools(self) -> Option<Vec<&'static str>> {
        match self {
            Self::None => None,
            Self::ReadOnly => Some(READ_ONLY_TOOLS.to_vec()),
            Self::TeamLeader => Some([READ_ONLY_TOOLS, TEAM_LEADER_TOOLS].concat()),
        }
    }

    /// What the refusal of `tool_name` says; `who` is the agent, as in `the agent 'plan'`.
    #[must_use]
    pub fn refusal(self, tool_name: &str, who: &str) -> String {
        let (does, instead) = match self {
            Self::None | Self::ReadOnly => (
                "only reads",
                "Report what you found, or say what should be changed",
            ),
            Self::TeamLeader => (
                "only reads and runs its team",
                "Give the work to a teammate",
            ),
        };
        format!("'{tool_name}' is not available to {who}, which {does}. {instead}")
    }

    /// Whether an agent with this limit may use the tool registered as
    /// `tool_name`, in any case.
    #[must_use]
    pub fn allows(self, tool_name: &str) -> bool {
        let named = |tools: &[&str]| {
            tools
                .iter()
                .any(|name| name.eq_ignore_ascii_case(tool_name))
        };
        match self {
            Self::None => true,
            Self::ReadOnly => named(READ_ONLY_TOOLS) || named(APP_TOOLS),
            Self::TeamLeader => {
                named(READ_ONLY_TOOLS) || named(APP_TOOLS) || named(TEAM_LEADER_TOOLS)
            }
        }
    }
}
