//! External tests for `tests` from `crates/codemason-agent/src/agent/mod.rs`
//!
//! Relocated from the inline `#[cfg(test)]` module.

use codemason_agent::agent::{
    AgentInfo, AgentMode, build_system_prompt_with_storage, create_builtin_agents,
};
use codemason_config::permission::{Permission, PermissionAction};
use codemason_types::ThinkingConfig;
use std::path::Path;
use std::sync::Arc;

#[test]
fn test_ask_agent_defaults_thinking_off() {
    let ask = create_builtin_agents()
        .into_iter()
        .find(|agent| agent.name == "ask")
        .expect("ask agent");

    assert_eq!(ask.thinking, Some(ThinkingConfig::off()));
    assert!(ask.options.is_empty());
}

#[test]
fn test_task_tool_family_guidance_is_injected_into_system_prompt() {
    // The system prompt must always end with the task tool family
    // guidance so the model understands the difference between
    // `agent_complete` (autonomous loop signal) and
    // `team_task_complete` (team workflow).  This guards against
    // regressions where someone removes the append at the end of
    // `build_system_prompt_with_storage`.
    let mut agent = AgentInfo::new("general", "general agent");
    agent.prompt = Some(Arc::from("You are a helpful assistant."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        prompt.contains("## Task Tool Family"),
        "system prompt must include the '## Task Tool Family' section, got tail: {}",
        &prompt[prompt.len().saturating_sub(2000)..]
    );
    assert!(
        prompt.contains("agent_complete") && prompt.contains("team_task_complete"),
        "system prompt must reference both agent_complete and team_task_complete"
    );
    // The guidance must call out that `agent_complete` only takes
    // `summary` and `team_task_complete` takes `team_name` + `task_id`.
    assert!(
        prompt.contains("summary") && prompt.contains("team_name") && prompt.contains("task_id"),
        "system prompt guidance must list the required parameters of each tool"
    );
}

#[test]
fn test_subagent_completion_protocol_is_mandatory_in_system_prompt() {
    // Sub-agent-mode prompts must carry the strengthened, mandatory
    // "Sub-Agent Completion Protocol" section so spawned runs always end
    // with `agent_complete`.
    let mut agent = AgentInfo::new("explore", "explore agent");
    agent.mode = AgentMode::Subagent;
    agent.prompt = Some(Arc::from("You are an exploration agent."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        prompt.contains("## Sub-Agent Completion Protocol (MANDATORY"),
        "subagent prompt must include the mandatory completion protocol section"
    );
    assert!(
        prompt.contains("MUST call `agent_complete"),
        "subagent prompt must state that agent_complete is a MUST, got tail: {}",
        &prompt[prompt.len().saturating_sub(3000)..]
    );
    assert!(
        prompt.contains("WITHOUT exception"),
        "subagent prompt must demand agent_complete without exceptions"
    );
    assert!(
        prompt.contains("HARD REQUIREMENT"),
        "subagent prompt must label the requirement as a hard requirement"
    );
}

#[test]
fn test_primary_agent_prompt_has_no_subagent_completion_protocol() {
    // The mandatory completion-protocol section is subagent-only; primary
    // agents keep their normal text-final-answer loop behaviour.
    let mut agent = AgentInfo::new("general", "general agent");
    agent.prompt = Some(Arc::from("You are a helpful assistant."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        !prompt.contains("## Sub-Agent Completion Protocol"),
        "primary prompt must not include the subagent completion protocol"
    );
}

#[test]
fn test_edit_guidance_section_is_injected_into_system_prompt() {
    // The "## Editing Files" section must cover the full edit workflow:
    // tool choice, read-first workflow, failure recovery driven by the
    // error hints (near-miss snippet, multi-match candidates, retry cap),
    // and the multi_edit atomicity/overlap semantics.
    let mut agent = AgentInfo::new("general", "general agent");
    agent.prompt = Some(Arc::from("You are a helpful assistant."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        prompt.contains("## Editing Files"),
        "system prompt must include the '## Editing Files' section"
    );
    assert!(
        prompt.contains("copy `old_string` verbatim from what you just read"),
        "edit guidance must demand verbatim needles from a fresh read"
    );
    assert!(
        prompt.contains("Failure recovery"),
        "edit guidance must include a failure-recovery subsection"
    );
    assert!(
        prompt.contains("almost matches a block starting at line"),
        "edit guidance must reference the near-miss hint the error actually emits"
    );
    assert!(
        prompt.contains("numbered candidate blocks"),
        "edit guidance must reference the multi-match candidate hint"
    );
    assert!(
        prompt.contains("Retry cap"),
        "edit guidance must cap retries on a failing needle"
    );
    assert!(
        prompt.contains("line-structure"),
        "edit guidance must explain the line-structure rejection rule"
    );
    assert!(
        prompt.contains("highest-offset-first"),
        "multi_edit guidance must state the order-independent apply rule"
    );
    assert!(
        prompt.contains("atomic rollback"),
        "multi_edit guidance must state the atomic-rollback guarantee"
    );
}

#[test]
fn test_file_reading_section_demands_path_and_forbids_shell_reads() {
    // Models regularly emit `read` with only line-range arguments (no `path`),
    // and reach for `cat`/`sed -n` in Bash when a range read is awkward. The
    // section must state the mandatory argument and name the shell tools that
    // are not substitutes.
    let mut agent = AgentInfo::new("general", "general agent");
    agent.prompt = Some(Arc::from("You are a helpful assistant."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        prompt.contains("## File Reading Best Practices"),
        "system prompt must include the '## File Reading Best Practices' section"
    );
    assert!(
        prompt.contains("**The `read` tool ONLY works with a `path`.**"),
        "file reading guidance must state that `path` is mandatory"
    );
    assert!(
        prompt.contains("read(start_line=201, num_lines=100)"),
        "file reading guidance must show the no-path call as WRONG"
    );
    for shell_reader in ["`cat`", "`head`", "`tail`", "`sed -n`", "`awk`"] {
        assert!(
            prompt.contains(shell_reader),
            "file reading guidance must name {shell_reader} as not a substitute for `read`"
        );
    }
    // The quick-reference table must not advertise `read` as taking no required
    // argument - that is the exact claim that produced pathless calls.
    assert!(
        prompt.contains("| `read` | `path` |"),
        "the file tool quick reference must list `path` as required for `read`"
    );
    assert!(
        !prompt.contains("| `read` | none |"),
        "the file tool quick reference must not say `read` requires no arguments"
    );
}

#[test]
fn test_editing_section_forbids_shell_edits() {
    // `sed -i` / `awk` / `perl -pi` / shell redirection on a tracked file
    // skips the read-before-write check, the stale-file guard, the snapshot
    // and the transcript diff, so the editing guidance must forbid them.
    let mut agent = AgentInfo::new("general", "general agent");
    agent.prompt = Some(Arc::from("You are a helpful assistant."));
    agent.max_steps = Some(10);

    let prompt = build_system_prompt_with_storage(
        &agent,
        Path::new("/tmp"),
        "",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(
        prompt.contains("**NEVER edit a file with `Bash`.**"),
        "editing guidance must forbid shell edits outright"
    );
    for shell_editor in [
        "`sed -i`",
        "`sed -n`",
        "`awk`",
        "`perl -pi`",
        "`tee`",
        "`cat >`",
    ] {
        assert!(
            prompt.contains(shell_editor),
            "editing guidance must name {shell_editor} as forbidden"
        );
    }
    assert!(
        prompt.contains("stale-file detection"),
        "editing guidance must say which guarantee a shell edit bypasses"
    );
}

#[test]
fn test_general_and_explore_prompts_forbid_shell_search_and_shell_edits() {
    // The two prompts a model reads first in the common cases (`general` is the
    // default primary, `explore` is the agent most often used just to find
    // things) must steer away from `grep -r`/`rg`/`find` in `Bash` and from
    // `sed`/`awk`/redirection edits, and must state that `read` takes a `path`.
    let agents = create_builtin_agents();
    for name in ["general", "explore"] {
        let agent = agents
            .iter()
            .find(|a| a.name == name)
            .unwrap_or_else(|| panic!("built-in agent '{name}' should exist"));
        let prompt = agent.prompt.as_deref().unwrap_or("");
        assert!(
            prompt.contains("`grep -r`"),
            "{name} prompt must forbid shell search, got: {prompt}"
        );
        assert!(
            prompt.contains("`path`"),
            "{name} prompt must say `read` takes a `path`, got: {prompt}"
        );
    }

    let general = agents
        .iter()
        .find(|a| a.name == "general")
        .expect("general");
    let general_prompt = general.prompt.as_deref().unwrap_or("");
    assert!(
        general_prompt.contains("`codeindex_*`"),
        "the general prompt must point at codeindex before Grep"
    );
    assert!(
        general_prompt.contains("`sed`"),
        "the general prompt must forbid shell edits"
    );
}

#[test]
fn test_domain_agents_exist() {
    let agents = create_builtin_agents();
    let names: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();

    let expected = [
        "ask",
        "general",
        "build",
        "plan",
        "explore",
        "team-leader",
        "title",
        "summary",
        "rust-coder",
        "python-coder",
        "typescript-coder",
        "fastapi-agent",
        "security-auditor",
        "test-writer",
        "documenter",
        "devops-agent",
        "database-agent",
        "frontend-agent",
    ];

    for name in &expected {
        assert!(
            names.contains(name),
            "built-in agent '{}' should exist",
            name
        );
    }

    assert_eq!(
        agents.len(),
        expected.len(),
        "built-in agent count mismatch"
    );
}

#[test]
fn test_domain_agents_are_primary() {
    let agents = create_builtin_agents();
    let primary_names = [
        "ask",
        "general",
        "rust-coder",
        "python-coder",
        "typescript-coder",
        "fastapi-agent",
        "security-auditor",
        "test-writer",
        "documenter",
        "devops-agent",
        "database-agent",
        "frontend-agent",
    ];

    for name in &primary_names {
        let agent = agents.iter().find(|a| a.name == *name).expect(name);
        assert_eq!(
            agent.mode,
            AgentMode::Primary,
            "agent '{}' should be Primary",
            name
        );
    }
}

#[test]
fn test_security_auditor_is_read_only() {
    let agents = create_builtin_agents();
    let auditor = agents
        .iter()
        .find(|a| a.name == "security-auditor")
        .expect("security-auditor agent");

    // Should have read-only permissions (no edit, no bash)
    assert!(
        auditor.permission.iter().any(|r| {
            matches!(r.action, PermissionAction::Deny)
                && matches!(r.permission, Permission::Edit | Permission::Bash)
        }),
        "security-auditor should deny edit and bash permissions"
    );
}
