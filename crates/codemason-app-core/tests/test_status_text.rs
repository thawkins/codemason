//! The exact wording of the texts in `codemason_app_core::status_text`. The
//! other tests compare against the module, so only this file spells them out.

use codemason_app_core::status_text::*;

#[test]
fn test_status_text_constants() {
    assert_eq!(READY, "ready");
    assert_eq!(NO_ACTIVE_SESSION, "[warn] No active session");
    assert_eq!(ROLLBACK_DECLINED, "rollback declined - changes kept");
    assert_eq!(FORCECLEANUP_CANCELLED, "forcecleanup cancelled");
    assert_eq!(ROUTER_SAVE_CANCELLED, "Router save cancelled");
    assert_eq!(CONFIG_LIST_CANCELLED, "config list: cancelled");
    assert_eq!(
        SWARM_NEEDS_MODEL,
        "[warn] /swarm requires a configured model - use /model"
    );
    assert_eq!(
        RESEARCH_CARD_NO_COMMAND,
        "research: the card has no /research command to run"
    );
    assert_eq!(RESEARCH_ELSEWHERE, "belongs to another project");
    assert_eq!(FOLDER_MISSING, "it does not exist");
    assert_eq!(REVIEW_PREFIX, "review: ");
}

#[test]
fn test_status_text_switches() {
    assert_eq!(yolo_mode(true), "YOLO mode enabled");
    assert_eq!(yolo_mode(false), "YOLO mode disabled");
    assert_eq!(edit_log(true), "Edit log enabled");
    assert_eq!(edit_log(false), "Edit log disabled");
    assert_eq!(gcf_encoding(true), "GCF encoding enabled");
    assert_eq!(gcf_encoding(false), "GCF encoding disabled");
}

#[test]
fn test_status_text_prune_and_project() {
    assert_eq!(db_pruned(3), "db: pruned 3");
    assert_eq!(compact_pruned(2), "compact: pruned 2");
    assert_eq!(
        project_saved("demo", "Global (local)", "Global"),
        "demo: backend Global (local), model Global"
    );
}

#[test]
fn test_status_text_research_and_folder() {
    assert_eq!(
        research_elsewhere("topic-a"),
        "research: 'topic-a' belongs to another project; open that project to do this"
    );
    assert_eq!(
        cannot_open_folder(std::path::Path::new("gone"), FOLDER_MISSING),
        "Could not open the folder gone: it does not exist"
    );
}

#[test]
fn test_status_text_requests_and_messages() {
    assert_eq!(review("request"), "review: request");
    assert_eq!(message_sent("writer"), "message sent to writer");
    assert_eq!(
        autofix_on("PR #7", " Note."),
        "Auto-fix on for PR #7. Note."
    );
    assert_eq!(
        automerge_on("PR #7", " Note."),
        "Auto-merge on for PR #7: it is merged once checks are green, it has no \
         conflicts and every review thread is resolved. Note."
    );
}

#[test]
fn test_status_text_run_constants() {
    assert_eq!(PROCESSING, "processing");
    assert_eq!(AUTOPILOT, " autopilot");
    assert_eq!(AUTOPILOT_TIME_LIMIT, "autopilot: time limit reached");
    assert_eq!(
        NO_PROVIDER,
        "[!] No provider configured - use /provider to set up"
    );
    assert_eq!(SWARM_CANCELLED, "swarm: cancelled");
    assert_eq!(
        SWARM_ALREADY_ACTIVE,
        "[warn] A swarm is already active - use /swarm cancel first"
    );
    assert_eq!(SWARM_DECOMPOSING, "[wait] swarm: decomposing goal...");
    assert_eq!(RESEARCH_HELP, "research: help");
    assert_eq!(SERVICE_NOT_STARTED, "failed to start");
}

#[test]
fn test_status_text_team_constants() {
    assert_eq!(TEAM_HELP, "team: help");
    assert_eq!(TEAM_STATUS, "team: status");
    assert_eq!(TEAM_SHOW_ALL, "team: show all");
    assert_eq!(TEAM_CLOSED, "team closed");
    assert_eq!(TEAM_DELETED, "team deleted");
    assert_eq!(TEAM_CLEANED_UP, "team cleaned up");
    assert_eq!(TEAM_TASKS_CLEARED, "team tasks cleared");
    assert_eq!(TEAM_FOCUS_CLEARED, "team: focus cleared");
    assert_eq!(NO_ACTIVE_TEAM, "No active team");
    assert_eq!(NO_TEAM_FOR_TASKS, "no active team");
    assert_eq!(NO_TEAM_TO_CLOSE, "No active team to close");
    assert_eq!(NO_TEAM_TO_CLEAN_UP, "No active team to clean up");
    assert_eq!(TEAM_CREATE_USAGE, "Usage: /team create <blueprint> [name]");
    assert_eq!(TEAM_DELETE_USAGE, "Usage: /team delete <name> [--force]");
    assert_eq!(
        TEAM_MESSAGE_USAGE,
        "Usage: /team message <teammate-name> <text>"
    );
    assert_eq!(TEAM_LOAD_FAILED, "Failed to load team");
    assert_eq!(
        TEAMMATE_TEAM_ENDED,
        "[error] this teammate's team has ended"
    );
}

#[test]
fn test_status_text_agents_hooks_and_services() {
    assert_eq!(
        hook_warning("Write", "short"),
        "hook warning: Write - short"
    );
    assert_eq!(tool_flagged("Bash"), "[warn] Bash flagged");
    assert_eq!(agent_prompt_failed("gone"), "[error] gone");
    assert_eq!(
        leader_still_starting("boss"),
        "[warn] boss is still starting; send again in a moment"
    );
    assert_eq!(sent_to("boss"), "sent to boss");
    assert_eq!(
        service_not_started("ollama serve"),
        "ollama serve failed to start"
    );
}

#[test]
fn test_status_text_research_commands() {
    assert_eq!(research_viewing("a"), "research: viewing a");
    assert_eq!(research_listing(false), "research: listing items...");
    assert_eq!(
        research_listing(true),
        "research: listing items (including archived)..."
    );
    assert_eq!(research_opening("a"), "research: opening 'a'...");
    assert_eq!(research_showing("a"), "research: showing 'a'...");
    assert_eq!(research_archiving("a"), "research: archiving 'a'...");
}

#[test]
fn test_status_text_spec() {
    let path = std::path::Path::new("gone");
    assert_eq!(spec_failed("why"), "spec: why");
    assert_eq!(spec_usage("jtbd"), "Usage: /spec jtbd - try /spec help");
    assert_eq!(spec_invalid_id("a!"), "spec: invalid spec ID: a!");
    assert_eq!(spec_missing("a", path), "spec `a` not found at gone");
    assert_eq!(spec_md_empty(path), "SPEC.md is empty: gone");
    assert_eq!(spec_jtbd_exists("a"), "spec jtbd: a already has JTBD.md");
    assert_eq!(spec_agent_not_found("b"), "spec: agent 'b' not found");
    assert_eq!(spec_deferred("/spec impl"), "spec: /spec impl deferred");
    assert_eq!(specs_listed(2), "spec: 2 spec(s) listed");
    assert_eq!(
        spec_implementing("a", 2, 3),
        "spec: implementing a - task 2/3"
    );
    assert_eq!(
        spec_implementing_parallel("a", 1, 2, 3),
        "spec: implementing a - tasks 1-2/3 in parallel"
    );
    assert_eq!(spec_implemented("a"), "spec: a implemented");
    assert_eq!(
        spec_status_update_failed("a"),
        "spec: a status update failed"
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_jtbd_status("a"),
        "spec jtbd: a"
    );
}

#[test]
fn test_status_text_team() {
    assert_eq!(team_created("a"), "team: a");
    assert_eq!(team_show("a"), "team: show a");
    assert_eq!(team_load_failed("why"), "Failed to load team: why");
    assert_eq!(team_delete_refused("a", "why"), "team delete a: why");
    assert_eq!(
        team_members_active(2),
        "2 teammate(s) still active - shut them down first"
    );
    assert_eq!(
        team_unknown_command("x"),
        "Unknown /team subcommand 'x'. Usage: /team [help|status|show|create|close|delete|message|tasks|clear|cleanup|focus|approve|reject|test]"
    );
    assert_eq!(teammate_not_found("a"), "Teammate 'a' not found");
    assert_eq!(team_focused("a"), "team: focused -> a");
    assert_eq!(team_focus_failed("why"), "team focus: why");
    assert_eq!(no_teammate_matching("a"), "No teammate matching 'a'");
    assert_eq!(ambiguous_teammate(&["a", "b"]), "Ambiguous: matches a, b");
}

#[test]
fn test_status_text_spec_constants() {
    assert_eq!(SPEC_HELP, "spec: help");
    assert_eq!(SPEC_DEACTIVATED, "spec: deactivated");
    assert_eq!(NO_ACTIVE_SPEC, "spec: no active spec");
    assert_eq!(SPEC_REVERSE_USAGE, "spec: reverse usage");
    assert_eq!(SPEC_GOVCREATE_USAGE, "spec: govcreate usage");
    assert_eq!(SPEC_GOVCREATE_NO_MODEL, "spec govcreate: no model");
    assert_eq!(SPEC_VALIDATION_COMPLETE, "spec: validation complete");
    assert_eq!(SPEC_SEARCH_COMPLETE, "spec: search complete");
    assert_eq!(SPEC_STATUS_UPDATED, "spec: status updated");
    assert_eq!(SPEC_TASK_COMPLETE, "spec: task complete");
    assert_eq!(SPEC_COVERAGE_COMPLETE, "spec: coverage complete");
    assert_eq!(
        SPEC_CHECKLIST_NO_NAME,
        "spec: checklist focus has no usable name"
    );
}

#[test]
fn test_status_text_team_and_queue_constants() {
    assert_eq!(FORCECLEANUP_CONFIRM, "forcecleanup confirmation required");
    assert_eq!(TEAM_FORCE_CLEANED_UP, "team force cleaned up");
    assert_eq!(TEAM_CREATE_FAILED, "Failed to create team");
    assert_eq!(MESSAGE_SEND_FAILED, "Failed to send message");
    assert_eq!(INBOX_HELP, "inbox: help");
    assert_eq!(INBOX_LIST, "inbox: list");
    assert_eq!(INBOX_CLEARED, "inbox: cleared");
    assert_eq!(QUEUE_CLEARED, "queue: cleared");
    assert_eq!(QUEUE_NEXT_EMPTY, "queue: next empty");
    assert_eq!(LOOP_HELP, "loop: help");
    assert_eq!(LOOP_INVALID_ARGUMENT, "loop: invalid argument");
}

#[test]
fn test_status_text_command_constants() {
    assert_eq!(CONFIG_HELP, "config: help");
    assert_eq!(CONFIG_SHOW, "config: show");
    assert_eq!(CONFIG_LIST_EMPTY, "config: list empty");
    assert_eq!(CONFIG_USAGE, "config: usage");
    assert_eq!(
        NO_MODEL_SELECTED,
        "[warn] No model selected - use /model to choose"
    );
    assert_eq!(NO_ACTIVE_MODEL, "[warn] No active model selected");
    assert_eq!(MODEL_HELP, "model: help");
    assert_eq!(MODEL_USAGE, "Usage: /model [show]");
    assert_eq!(ACTIVE_MODEL_METADATA, "active model metadata");
    assert_eq!(PROVIDER_HELP, "provider: help");
    assert_eq!(PROVIDER_USAGE, "provider: usage");
    assert_eq!(CANCEL_HELP, "cancel: help");
    assert_eq!(
        CANCEL_NEEDS_ID,
        "[warn] Please provide a task ID prefix: /cancel <id>"
    );
    assert_eq!(UPDATE_HELP, "update: help");
    assert_eq!(DOCTOR_HELP, "doctor: help");
    assert_eq!(GITHUB_HELP, "github: help");
    assert_eq!(GITLAB_HELP, "gitlab: help");
}

#[test]
fn test_status_text_spec_commands() {
    assert_eq!(
        spec_unknown_command("x"),
        "Unknown /spec subcommand: x. Try /spec help"
    );
    assert_eq!(spec_flag_needs_value("--a"), "--a needs a value");
    assert_eq!(spec_unknown_argument("x"), "unknown argument 'x'");
    assert_eq!(spec_unknown_task_status("x"), "unknown task status 'x'");
    assert_eq!(spec_task_not_found("T-1", "a"), "task T-1 not found in a");
    assert_eq!(spec_activated("a"), "spec: a activated");
    assert_eq!(spec_deleted("a"), "spec: deleted specs/a");
    assert_eq!(spec_not_found("a"), "spec: spec a not found");
    assert_eq!(spec_already("a", "verified"), "spec: a is verified");
    assert_eq!(
        spec_waits_for_checklists("a", 2),
        "spec: a waits for 2 checklist item(s)"
    );
    assert_eq!(spec_dry_run_complete("a"), "spec: a dry-run complete");
    assert_eq!(spec_plan_empty("a"), "spec: PLAN.md is empty for a");
    assert_eq!(spec_no_tasks("a"), "spec: no tasks found in PLAN.md for a");
    assert_eq!(
        spec_tasks_written("a", 2),
        "spec: wrote specs/a/TASKS.md (2 tasks)"
    );
    assert_eq!(
        spec_tasks_written_quickstart_kept("a", 2),
        "spec: wrote specs/a/TASKS.md (2 tasks); kept the plan's quickstart.md"
    );
    assert_eq!(spec_analysed("a", 2), "spec: a analysed, 2 finding(s)");
    assert_eq!(spec_converging("a"), "spec: converging a");
    assert_eq!(spec_writing_checklist("a"), "spec: writing checklist for a");
}

#[test]
fn test_status_text_team_inbox_and_queue() {
    assert_eq!(team_create_failed("why"), "Failed to create team: why");
    assert_eq!(
        blueprint_not_installed("b"),
        "blueprint 'b' is not installed"
    );
    assert_eq!(message_send_failed("why"), "Failed to send message: why");
    assert_eq!(inbox_marked("claimed"), "inbox: claimed");
    assert_eq!(inbox_usage("claimed"), "inbox: claimed usage");
    assert_eq!(queue_listed("2 entries"), "queue: 2 entries");
    assert_eq!(no_task_matching("a"), "No task matching 'a'");
    assert_eq!(
        codemason_agent::tool::team_create::NO_TEAMMATE_SPAWNED,
        "spawn-prompts.json lists teammates but none was spawned"
    );
}

#[test]
fn test_status_text_codeindex_and_router() {
    assert_eq!(CODEINDEX_HELP, "codeindex: help");
    assert_eq!(CODEINDEX_ON, "codeindex: on");
    assert_eq!(CODEINDEX_OFF, "codeindex: off");
    assert_eq!(CODEINDEX_NOT_ACTIVE, "codeindex: not active");
    assert_eq!(CODEINDEX_REINDEXING, "[wait] codeindex: reindexing...");
    assert_eq!(
        CODEINDEX_BUILDING_GRAPH,
        "[wait] codeindex: building graph..."
    );
    assert_eq!(CODEINDEX_GRAPH_LANG_USAGE, "codeindex: graph lang (usage)");
    assert_eq!(
        CODEINDEX_GODNODES_EMPTY,
        "codeindex: godnodes (empty graph)"
    );
    assert_eq!(CODEINDEX_EXPLAIN_USAGE, "codeindex: explain (usage)");
    assert_eq!(CODEINDEX_EXPLAIN_EMPTY, "codeindex: explain (empty graph)");
    assert_eq!(CODEINDEX_PATH_USAGE, "codeindex: path (usage)");
    assert_eq!(CODEINDEX_EXPLAIN, "codeindex: explain");
    assert_eq!(CODEINDEX_PATH, "codeindex: path");
    assert_eq!(CODEINDEX_PATH_EMPTY, "codeindex: path (empty graph)");
    assert_eq!(
        CODEINDEX_COMMUNITIES_EMPTY,
        "codeindex: communities (empty graph)"
    );
    assert_eq!(ROUTER_ON, "router: on");
    assert_eq!(ROUTER_OFF, "router: off");
    assert_eq!(ROUTER_STATUS, "router: status");
    assert_eq!(ROUTER_NO_CONFIG, "router: no config");
    assert_eq!(ROUTER_TIERS, "router: tiers");
    assert_eq!(ROUTER_WEIGHTS, "router: weights");
    assert_eq!(ROUTER_BOUNDARIES, "router: boundaries");
    assert_eq!(ROUTER_UNKNOWN, "router: unknown");
}

#[test]
fn test_status_text_logs_and_settings() {
    assert_eq!(MOUSE_HELP, "mouse: help");
    assert_eq!(MOUSE_OFF, "mouse: disabled (keyboard-only mode)");
    assert_eq!(WEBSEARCH_HELP, "websearch: help");
    assert_eq!(WEBSEARCH_NEEDS_QUERY, "websearch: search needs a query");
    assert_eq!(WEBSEARCH_STATUS_SHOWN, "websearch: status shown");
    assert_eq!(WEBSEARCH_UNKNOWN, "websearch: unknown");
    assert_eq!(INIT_HELP, "init: help");
    assert_eq!(INIT_CONFIG_CREATED, "init config: created");
    assert_eq!(INIT_CONFIG_EXISTS, "init config: already exists");
    assert_eq!(EDITLOG_HELP, "editlog: help");
    assert_eq!(EDITLOG_ENABLED, "editlog: enabled");
    assert_eq!(EDITLOG_DISABLED, "editlog: disabled");
    assert_eq!(EDITLOG_NO_LOGS, "editlog: no logs");
    assert_eq!(EDITLOG_CLEARED, "editlog: cleared");
    assert_eq!(EDITLOG_USAGE, "editlog: usage");
    assert_eq!(ALOG_HELP, "alog: help");
    assert_eq!(ALOG_CONFIG, "alog: config");
    assert_eq!(ALOG_LIST, "alog: list");
    assert_eq!(ALOG_STATUS, "alog: status");
    assert_eq!(ALOG_ERROR, "alog: error");
    assert_eq!(ALOG_USAGE, "alog: usage");
    assert_eq!(SECURITY_HELP, "security: help");
    assert_eq!(SECURITY_STATUS, "security: status");
    assert_eq!(SECURITY_USAGE, "security: usage");
    assert_eq!(TOOLCHAIN_HELP, "toolchain: help");
    assert_eq!(TOOLCHAIN_LIST, "toolchain: list");
    assert_eq!(TOOLCHAIN_USAGE, "toolchain: usage");
    assert_eq!(TOOLS_HELP, "tools help");
    assert_eq!(TOOLS, "tools");
    assert_eq!(TOOLS_ERROR, "tools error");
    assert_eq!(TOOLS_LAZY, "tools lazy");
    assert_eq!(TOOLS_LAZY_HELP, "tools lazy help");
    assert_eq!(TOOLS_LAZY_SHOW, "tools lazy show");
    assert_eq!(TOOLS_LAZY_ERROR, "tools lazy error");
    assert_eq!(THINKING, "thinking");
    assert_eq!(
        THINKING_USAGE,
        "Usage: /thinking [auto|off|low|medium|high]"
    );
    assert_eq!(LOG_HELP, "log: help");
    assert_eq!(LOG_USAGE, "log: usage");
}

#[test]
fn test_status_text_sessions_and_help() {
    assert_eq!(ABOUT, "about");
    assert_eq!(AGENTS, "agents");
    assert_eq!(CONTEXT_HELP, "context: help");
    assert_eq!(CONTEXT_REFRESHED, "context refreshed");
    assert_eq!(MODE_HELP, "mode: help");
    assert_eq!(MODE_NORMAL, "mode: normal");
    assert_eq!(YOLO_HELP, "yolo: help");
    assert_eq!(MESSAGES_CLEARED, "messages cleared");
    assert_eq!(CLIP_NOTHING, "clip: nothing to copy");
    assert_eq!(COST_UNAVAILABLE, "cost unavailable");
    assert_eq!(STARTUP_SHOWN, "startup: timings shown");
    assert_eq!(STARTUP_UNAVAILABLE, "startup: unavailable");
    assert_eq!(HISTORY_HELP, "history: help");
    assert_eq!(PROMPT_HELP, "prompt: help");
    assert_eq!(SKILLS_HELP, "skills: help");
    assert_eq!(BLUEPRINTS_HELP, "blueprints: help");
    assert_eq!(BLUEPRINTS_LIST, "blueprints: list");
    assert_eq!(TEMPLATE_HELP, "template: help");
    assert_eq!(TEMPLATE_LISTED, "template: listed");
    assert_eq!(GOAL_CLEARED, "goal: cleared");
    assert_eq!(GOAL_NONE, "goal: none");
    assert_eq!(GOAL_TEST_NONE, "goal: test (none)");
    assert_eq!(RESUME_HELP, "resume: help");
    assert_eq!(
        NOTHING_TO_RESUME,
        "Nothing to resume - agent was not halted"
    );
    assert_eq!(RELOAD_HELP, "reload: help");
    assert_eq!(PLAN_HELP, "plan: help");
    assert_eq!(PLAN_USAGE, "plan: usage");
    assert_eq!(AUTOPILOT_HELP, "autopilot: help");
    assert_eq!(AUTOPILOT_INVALID_ARGUMENT, "autopilot: invalid argument");
    assert_eq!(MEMORY_CLEAR_CONFIRM, "confirm clearing memory");
    assert_eq!(SPAWN_HELP, "spawn: help");
    assert_eq!(SPAWN_USAGE, "spawn: usage");
    assert_eq!(QUEUE_HELP, "queue: help");
    assert_eq!(QUEUE_UNKNOWN, "queue: unknown");
}

#[test]
fn test_status_text_builders_of_the_info_commands() {
    assert_eq!(codeindex_state(true), "codeindex: enabled");
    assert_eq!(codeindex_state(false), "codeindex: disabled");
    assert_eq!(
        codeindex_shown(1, 2, 3),
        "codeindex: 1 files, 2 symbols, 3 FTS docs"
    );
    assert_eq!(codeindex_languages(4), "codeindex: 4 languages supported");
    assert_eq!(
        codeindex_building_graph_for("rust"),
        "[wait] codeindex: building graph (rust)..."
    );
    assert_eq!(codeindex_fts_rebuilt(5), "codeindex: FTS rebuilt (5 docs)");
    assert_eq!(codeindex_skillgen(6), "codeindex: skillgen (6 files)");
    assert_eq!(codeindex_godnodes(2), "codeindex: godnodes (2 symbols)");
    assert_eq!(codeindex_communities(3), "codeindex: communities (3 found)");
    assert_eq!(router_tested("simple"), "router: test -> simple");
    assert_eq!(mouse_state(true), "mouse: enabled");
    assert_eq!(mouse_state(false), "mouse: disabled");
    assert_eq!(editlog_state(true), "editlog: on");
    assert_eq!(editlog_state(false), "editlog: off");
    assert_eq!(security_state(true), "security: on");
    assert_eq!(security_state(false), "security: off");
    assert_eq!(mode_set("[x]", "coder"), "[x] mode: coder");
    assert_eq!(prompt_listed(7), "prompt: list (7 agents)");
    assert_eq!(
        prompt_unknown_subcommand("a"),
        "prompt: unknown subcommand `a`"
    );
    assert_eq!(blueprint_not_found("a"), "Blueprint 'a' not found");
    assert_eq!(template_not_found("a"), "template: 'a' not found");
    assert_eq!(goal_set("a b"), "goal: set 'a b'");
    assert_eq!(goal_unknown("a"), "goal: unknown 'a'");
    assert_eq!(spawn_unknown_agent("a"), "spawn: unknown agent 'a'");
}

/// The texts the last slash command tests compare against.
#[test]
fn test_status_text_last_slash_constants() {
    assert_eq!(UPDATE_UNKNOWN, "update: unknown");
    assert_eq!(NO_BENCH_RUN, "No active benchmark run");
    assert_eq!(BENCH_SHOW, "bench show");
    assert_eq!(BENCH_CANCELLING, "[wait] bench: cancellation requested");
    assert_eq!(NO_SYSTEM_PROMPT, "No system prompt set");
    assert_eq!(SYSTEM_PROMPT_UPDATED, "system prompt updated");
    assert_eq!(SYSTEM_HELP, "system: help");
    assert_eq!(TASK_HELP, "task help");
    assert_eq!(TASK_USE_CREATE, "Use agent tool: TaskCreate");
    assert_eq!(TASK_USE_UPDATE, "Use agent tool: TaskUpdate");
    assert_eq!(TASK_USE_GET, "Use agent tool: TaskGet");
    assert_eq!(
        THINKING_UNSUPPORTED,
        "[warn] Active model does not support configurable thinking"
    );
    assert_eq!(UNDO_NO_USER_MESSAGE, "[warn] No user message found to undo");
    assert_eq!(NO_MESSAGES_TO_UNDO, "[warn] No messages to undo");
    assert_eq!(NO_MESSAGES_TO_COMPACT, "[warn] No messages to compact");
    assert_eq!(UNDO_HELP, "undo: help");
    assert_eq!(NAME_HELP, "name: help");
    assert_eq!(AGENT_HELP, "agent: help");
    assert_eq!(ALOG_ON, "alog: on");
    assert_eq!(ALOG_OFF, "alog: off");
    assert_eq!(ALOG_DELETED, "alog: deleted");
    assert_eq!(ALOG_EXPORTED, "alog: exported");
    assert_eq!(BUG_REPORT_GENERATED, "bug-report: generated");
    assert_eq!(
        CODEINDEX_EXPLAIN_NOT_FOUND,
        "codeindex: explain (not found)"
    );
    assert_eq!(CODEINDEX_PATH_NONE, "codeindex: path (no path)");
    assert_eq!(CODEINDEX_GRAPH_LANG_FAILED, "codeindex: graph lang failed");
    assert_eq!(CODEINDEX_SKILLGEN_FAILED, "codeindex: skillgen failed");
    assert_eq!(CODEINDEX_ON_UNSAVED, "codeindex: on (unsaved)");
    assert_eq!(CODEINDEX_OFF_UNSAVED, "codeindex: off (unsaved)");
    assert_eq!(CONFIG_LIST, "config: list");
    assert_eq!(CONFIG_SAVED, "config: saved");
    assert_eq!(CONFIG_SAVE_ERROR, "config: save error");
    assert_eq!(CONFIG_RESTORED, "config: restored");
    assert_eq!(CONNECTORS, "connectors");
    assert_eq!(PLUGINS, "plugins");
    assert_eq!(MCP, "mcp");
    assert_eq!(MCP_CONFIG, "mcp: config");
    assert_eq!(MCP_HELP, "mcp: help");
    assert_eq!(RELOAD, "reload");
    assert_eq!(HELP, "help");
    assert_eq!(COST_SUMMARY, "cost summary");
    assert_eq!(EDITLOG_SHOWN, "editlog: shown");
    assert_eq!(EDITLOG_EMPTY, "editlog: empty");
    assert_eq!(EDITLOG_ANALYSED, "editlog: analysed");
    assert_eq!(EDITLOG_NO_FAILURES, "editlog: no failures");
    assert_eq!(GCF_HELP, "gcf: help");
    assert_eq!(GCF_SHOW, "gcf: show");
    assert_eq!(GCF_USAGE, "gcf: usage");
    assert_eq!(I18N_HELP, "i18n: help");
    assert_eq!(I18N_STATUS, "i18n: status");
    assert_eq!(INBOX_LIST_EMPTY, "inbox: list empty");
    assert_eq!(INBOX_NOT_FOUND, "inbox: not found");
    assert_eq!(INBOX_UNKNOWN, "inbox: unknown");
    assert_eq!(INIT_CONFIG_ERROR, "init config: error");
    assert_eq!(INIT_ANALYSING, "init: analysing project...");
    assert_eq!(LLM_STATS, "llm stats");
    assert_eq!(LLM_STATS_UNAVAILABLE, "llm stats unavailable");
    assert_eq!(LOG_CLEAR_USAGE, "log: clear usage");
    assert_eq!(OSINFO_HELP, "osinfo: help");
    assert_eq!(OSINFO_USAGE, "osinfo: usage");
    assert_eq!(PROMPT_RENDERING, "[wait] prompt");
    assert_eq!(QUEUE_LIST_EMPTY, "queue: list empty");
    assert_eq!(ROUTER_HELP, "router: help");
    assert_eq!(ROUTER_RELOADED, "router: reloaded");
    assert_eq!(ROUTER_RELOAD_FAILED, "router: reload failed");
    assert_eq!(ROUTER_RELOAD_PARSE_ERROR, "router: reload parse error");
    assert_eq!(ROUTER_RELOAD_READ_ERROR, "router: reload read error");
    assert_eq!(ROUTER_WEIGHTS_UNSUPPORTED, "router: weights not supported");
    assert_eq!(
        ROUTER_BOUNDARIES_UNSUPPORTED,
        "router: boundaries not supported"
    );
    assert_eq!(SCHEDULED_HELP, "scheduled: help");
    assert_eq!(SCHEDULED_LIST, "scheduled: list");
    assert_eq!(SCHEDULED_LIST_EMPTY, "scheduled: list empty");
    assert_eq!(SCHEDULED_LOG, "scheduled: log");
    assert_eq!(SCHEDULED_LOG_EMPTY, "scheduled: log empty");
    assert_eq!(SCHEDULED_DETAIL, "scheduled: detail");
    assert_eq!(SCHEDULED_UNKNOWN, "scheduled: unknown");
    assert_eq!(SCHEDULED_ADDED, "scheduled: added");
    assert_eq!(SCHEDULED_ADD_NO_PROMPT, "scheduled: add missing prompt");
    assert_eq!(SCHEDULED_ADD_NO_AGENT, "scheduled: add missing agent");
    assert_eq!(SCHEDULED_ADD_NO_SCHEDULE, "scheduled: add missing schedule");
    assert_eq!(SCHEDULED_ADD_PARSE_ERROR, "scheduled: add parse error");
    assert_eq!(SCHEDULED_ADD_STORE_ERROR, "scheduled: add store error");
    assert_eq!(SCHEDULED_REMOVED, "scheduled: removed");
    assert_eq!(SCHEDULED_ENABLED, "scheduled: enabled");
    assert_eq!(SCHEDULED_DISABLED, "scheduled: disabled");
    assert_eq!(STATUS_HISTORY_SHOWN, "status: history shown");
    assert_eq!(STATUS_HISTORY_CLEARED, "status: history cleared");
    assert_eq!(TEAM_BLUEPRINTS, "team: blueprints");
    assert_eq!(TRIGGERS_HELP, "triggers: help");
    assert_eq!(TRIGGERS_LIST, "triggers: list");
    assert_eq!(TRIGGERS_LIST_EMPTY, "triggers: list empty");
    assert_eq!(TRIGGERS_NOT_FOUND, "triggers: not found");
    assert_eq!(TRIGGERS_REMOVE_USAGE, "triggers: remove usage");
    assert_eq!(TRIGGERS_REMOVED, "triggers: removed");
    assert_eq!(TRIGGERS_STATUS, "triggers: status");
    assert_eq!(TRIGGERS_UNKNOWN, "triggers: unknown");
    assert_eq!(WEBSEARCH_SEARCHING, "websearch: searching...");
    assert_eq!(WEBSEARCH_TESTING, "websearch: testing engines...");
    assert_eq!(YOLO_USAGE, "yolo: usage");
    assert_eq!(QUIT_NEEDS_CTRL_C, "Press Ctrl+C first, then Ctrl+D to quit");
    assert_eq!(QUIT_ARMED, "Press Ctrl+D to quit (or use /quit or /exit)");
}

#[test]
fn test_status_text_last_slash_builders() {
    assert_eq!(tasks_listed(2), "2 task(s)");
    assert_eq!(mcp_server_usage("connect"), "Usage: /mcp connect <id>");
    assert_eq!(yolo_state(true), "YOLO mode ENABLED [warn]");
    assert_eq!(yolo_state(false), "YOLO mode disabled");
    assert_eq!(
        yolo_persist_failed("why"),
        "[warn] failed to persist YOLO mode: why"
    );
    assert_eq!(blueprint_shown("a"), "blueprints: a");
    assert_eq!(team_blueprint_shown("a"), "team: blueprint a");
    assert_eq!(team_delete_failed("why"), "Failed to delete team: why");
    assert_eq!(team_cleanup_failed("why"), "team cleanup failed: why");
    assert_eq!(
        team_force_cleanup_failed("why"),
        "Failed to force cleanup team: why"
    );
    assert_eq!(thinking_set("low"), "thinking: low");
    assert_eq!(gcf_switched("on"), "gcf: on");
    assert_eq!(i18n_state(true), "i18n: on");
    assert_eq!(i18n_state(false), "i18n: off");
    assert_eq!(i18n_catalogs(2), "i18n: 2 catalog(s)");
    assert_eq!(log_cleared("panics"), "log: panics cleared");
    assert_eq!(scheduled_usage("run"), "scheduled: run usage");
    assert_eq!(scheduled_refused("run"), "scheduled: run refused");
    assert_eq!(scheduled_run("a"), "scheduled: run a");
    assert_eq!(triggers_usage("enable"), "triggers: enable usage");
    assert_eq!(triggers_switched(true), "triggers: enabled");
    assert_eq!(triggers_switched(false), "triggers: disabled");
    assert_eq!(
        cancel_requested("t1", "explore"),
        "Cancellation requested for t1 (explore)"
    );
    assert_eq!(unknown_command("a"), "Unknown command: /a");
    assert_eq!(
        unknown_agent("a", "b, c"),
        "Unknown agent 'a'. Available: b, c"
    );
    assert_eq!(browse_refreshed(4), "browse index refreshed (4)");
    assert_eq!(
        undone(2, ", 1 file(s) changed"),
        "Undid last turn (removed 2 message(s), 1 file(s) changed); /redo restores it"
    );
    assert_eq!(skill_not_found("a"), "skill: 'a' not found");
    assert_eq!(spawn_launching("a"), "[wait] spawn: launching a ...");
    assert_eq!(spawn_running("t1"), "spawn: detached task t1 running");
    assert_eq!(
        reverse_fetching("GitHub", "o/r"),
        "[wait] reverse: GitHub: o/r..."
    );
    assert_eq!(skills_listed("skill"), "skill");
    assert_eq!(
        prompt_shown("a", "primary", Some(3)),
        "prompt: a (primary, 3 tools)"
    );
    assert_eq!(
        prompt_shown("a", "subagent", None),
        "prompt: a (subagent, no tools)"
    );
}

/// The texts that tests outside the slash command files compare.
#[test]
fn test_status_text_shared_constants() {
    assert_eq!(GITHUB_AUTHENTICATED, "GitHub authenticated");
    assert_eq!(GITHUB_LOGIN_FAILED, "GitHub login failed");
    assert_eq!(NO_SESSION, "No active session");
    assert_eq!(MCP_REMOVE_USAGE, "Usage: /mcp remove <id>");
    assert_eq!(MCP_REMOVE, "mcp: remove");
    assert_eq!(
        NO_MODEL_FOR_PROMPT,
        "[!] No model selected - use /model to choose"
    );
    assert_eq!(
        BENCH_NEEDS_MODEL,
        "[warn] /bench run requires a configured model - use /model"
    );
    assert_eq!(
        BENCH_ALREADY_ACTIVE,
        "[warn] A benchmark run is already active."
    );
    assert_eq!(BENCH_HELP, "bench help");
    assert_eq!(BENCH_LIST, "bench list");
    assert_eq!(BENCH_STATUS, "bench status");
    assert_eq!(BENCH_DONE, "bench: done");
    assert_eq!(BENCH_TIMED_OUT, "bench: timed out");
    assert_eq!(REDO_BUSY, "[warn] Cannot redo while the agent is running");
    assert_eq!(UNDO_BUSY, "[warn] Cannot undo while the agent is running");
    assert_eq!(
        UNDO_TREE_BUSY,
        "[warn] Cannot undo while another session is running in this work tree"
    );
    assert_eq!(NOTHING_TO_REDO, "[warn] Nothing to redo");
    assert_eq!(REDO_HELP, "redo: help");
    assert_eq!(EMPTY_SHELL_COMMAND, "[warn] Empty shell command");
    assert_eq!(
        NO_CONCRETE_PROVIDERS,
        "[warn] No concrete providers - configure one first"
    );
    assert_eq!(BACKEND_NOT_SAVED, "[warn] backend: switch not saved");
    assert_eq!(BACKEND_HELP, "backend: help");
    assert_eq!(BACKEND_SET_BY_PROJECT, "backend: set by the project");
    assert_eq!(BACKEND_UNAVAILABLE, "backend: unavailable");
    assert_eq!(BACKEND_UNKNOWN, "backend: unknown");
    assert_eq!(BUSY, "busy - wait for the current turn to finish");
    assert_eq!(CODEINDEX_GRAPH_FAILED, "codeindex: graph build failed");
    assert_eq!(CODEINDEX_REINDEX_FAILED, "codeindex: reindex failed");
    assert_eq!(COMPACTING_BEFORE_SEND, "compacting before send...");
    assert_eq!(COMPACTING, "compacting...");
    assert_eq!(COMPRESSING_CONTEXT, "compressing context...");
    assert_eq!(DB_HELP, "db: help");
    assert_eq!(DB_USAGE, "db: usage");
    assert_eq!(HALTED, "halted - /resume to continue");
    assert_eq!(HALTING, "halting agent...");
    assert_eq!(HISTORY_COPIED, "history: copied to clipboard");
    assert_eq!(
        LOOP_NEEDS_MODEL,
        "loop: no model selected - use /model first"
    );
    assert_eq!(
        LOOP_NEEDS_PROVIDER,
        "loop: no provider configured - use /provider first"
    );
    assert_eq!(LOOP_NEEDS_GOAL, "loop: set a goal to start");
    assert_eq!(LOOP_SETUP_RESTORED, "loop: setup restored");
    assert_eq!(MEMORY_DELETE_CANCELLED, "memory delete cancelled");
    assert_eq!(NEW_FOLDER_NOT_EMPTY, "new: directory not empty");
    assert_eq!(NEW_FAILED, "new: emission failed");
    assert_eq!(NEW_HELP, "new: help");
    assert_eq!(NEW_SCAFFOLDED, "new: scaffolded");
    assert_eq!(NEW_USAGE, "new: usage");
    assert_eq!(OSINFO_SHOWN, "osinfo: show");
    assert_eq!(QUEUE_NEXT_DEFERRED, "queue: next deferred");
    assert_eq!(
        QUEUE_NEXT_COMPACTING,
        "queue: next deferred - compaction in progress"
    );
    assert_eq!(QUEUE_NEXT_DISPATCHED, "queue: next dispatched");
    assert_eq!(
        QUEUE_NOTHING_TO_RUN,
        "queue: nothing to run - the queue is empty"
    );
    assert_eq!(
        RESEARCH_CLUSTER_INVALID_NAME,
        "research: cluster invalid name"
    );
    assert_eq!(RESEARCH_NAME_EXISTS, "research: create name exists");
    assert_eq!(
        RESEARCH_UNKNOWN_COLLECTION,
        "research: create unknown collection"
    );
    assert_eq!(REVERSE_INVALID_DEPTH, "reverse: invalid depth");
    assert_eq!(REVERSE_INVALID_REPO, "reverse: invalid repo");
    assert_eq!(REVERSE_NO_GITLAB_TOKEN, "reverse: no gitlab token");
    assert_eq!(REVERSE_NO_TOKEN, "reverse: no token");
    assert_eq!(REVERSE_USAGE, "reverse: usage");
    assert_eq!(SKILL_HELP, "skill: help");
    assert_eq!(STATS, "stats");
    assert_eq!(STATS_HELP, "stats: help");
    assert_eq!(STATS_USAGE, "stats: usage");
    assert_eq!(THEME_HELP, "theme: help");
    assert_eq!(THEME_USAGE, "theme: usage");
    assert_eq!(TRIGGERS_ADD_REFUSED, "triggers: add refused");
    assert_eq!(TRIGGERS_ADDED, "triggers: added");
    assert_eq!(WEBSEARCH_TESTED, "websearch: engine test complete");
    assert_eq!(WEBSEARCH_SEARCHED, "websearch: search complete");
}

#[test]
fn test_status_text_shared_builders() {
    assert_eq!(compact_failed("no"), "[warn] compact failed: no");
    assert_eq!(ambiguous_task("a"), "Ambiguous task prefix 'a'");
    assert_eq!(
        task_already("a", "completed"),
        "Task a is already completed"
    );
    assert_eq!(
        agent_finished("a"),
        "[warn] a has finished; the message was not sent"
    );
    assert_eq!(bench_refused("no"), "[warn] no");
    assert_eq!(autofix("bind"), "autofix: bind");
    assert_eq!(codeindex_graph_built(4), "codeindex: graph built (4 edges)");
    assert_eq!(agent_error("no"), "error: no");
    assert_eq!(skill_invoking("a"), "invoking skill /a...");
    assert_eq!(memory_deleted(3), "memory #3 deleted");
    assert_eq!(memory_not_found(3), "memory #3 not found");
    assert_eq!(plugin_command("a"), "plugin command /a");
    assert_eq!(
        plugin_command_needs_host("a"),
        "plugin command /a requires the plugin host"
    );
    assert_eq!(user_command("a"), "user command /a");
    assert_eq!(
        research_already_running("a"),
        "research: 'a' is already running"
    );
    assert_eq!(
        research_not_moved("a"),
        "research: 'a' is running; not moved"
    );
    assert_eq!(
        research_cluster_refused("a", "no sources"),
        "research: cluster 'a' no sources"
    );
    assert_eq!(security_verdict("allow", "Bash"), "security: allow Bash");
    assert_eq!(verbosity("high"), "verbosity: high");
}

/// The texts that tests check only in part, or build from parts.
#[test]
fn test_status_text_fragments_constants() {
    assert_eq!(PROTECTED_BRANCH, "is a protected branch");
    assert_eq!(
        OUTSIDE_FOLDERS,
        "is outside the launch directory and every `dirs.allowed_roots` entry"
    );
    assert_eq!(PROJECT_ADD_USAGE, "usage: /project add <path-or-url>");
    assert_eq!(PROJECT_RENAME_USAGE, "usage: /project rename <name>");
    assert_eq!(
        SESSION_NEW_USAGE,
        "usage: /session new [path] [--project <name>] [--branch <branch>] (quote a value that contains spaces)"
    );
    assert_eq!(
        SESSION_NEW_PATH_AND_PROJECT,
        "give a path or --project, not both (quote a value that contains spaces)"
    );
    assert_eq!(UNCLOSED_QUOTE, "unclosed quote");
    assert_eq!(
        SESSION_BUSY,
        "this session is running; press Esc to stop it first"
    );
    assert_eq!(OTHER_SESSION_BUSY, "that session is running; stop it first");
    assert_eq!(
        SESSION_AGENT_BUSY,
        "a sub-agent or teammate of that session is still running; stop it first"
    );
    assert_eq!(
        SESSION_RESET_BUSY,
        "that session is still working; wait for it to finish, or stop it, before resetting"
    );
    assert_eq!(AUTOFIX_NOT_BOUND, "autofix: nothing to remove (not bound)");
    assert_eq!(
        AUTOFIX_BINDING_CHANGED,
        "autofix: nothing to remove (the binding changed)"
    );
    assert_eq!(
        LOOP_ROLLBACK_OFFER,
        "loop ended - Enter: roll back to pre-loop snapshot, Esc: keep changes"
    );
    assert_eq!(
        CODEINDEX_TASK_FAILED,
        "[warn] codeindex: background task failed"
    );
    assert_eq!(ROLLBACK_COMPLETE, "rollback complete");
    assert_eq!(ROLLBACK_NOTHING, "rollback: nothing to restore");
    assert_eq!(SPEC_GOVCREATE_CANCELLING, "spec govcreate: cancelling...");
    assert_eq!(DEVICE_CODE_COPIED, "[ok] Device code copied to clipboard");
    assert_eq!(PROMPT_RETURNED, "your prompt is back in the input");
    assert_eq!(
        AGENTS_UNAVAILABLE,
        "sub-agent manager unavailable in this session"
    );
    assert_eq!(
        CHAT_MODEL_NEEDED,
        "Selected model is not available for chat/completions; use /model and pick a non-Codex chat model"
    );
    assert_eq!(THEME_NOT_SAVED, "[warn] theme: ");
    assert_eq!(THEME_EDIT_NOT_SAVED, "[warn] theme not saved: ");
    assert_eq!(THEME_EDIT_NOT_RESET, "[warn] theme not reset: ");
    assert_eq!(THEME_EDIT_STILL_REPLACED, "[warn] theme reset: ");
    assert_eq!(
        THEME_EDIT_UNSAVED,
        "unsaved theme edits: press Esc again to discard them"
    );
}

#[test]
fn test_status_text_fragments_builders() {
    assert_eq!(
        compact_failed_prompt_returned(PROMPT_RETURNED, "no"),
        "[warn] compact failed, your prompt is back in the input: no"
    );
    assert_eq!(
        turn_queue_full("a"),
        "[warn] a: the queue is full - wait for the current turn to finish"
    );
    assert_eq!(agent_action_failed("no"), "[error] no");
    assert_eq!(autofix_removed("PR #1"), "autofix: removed PR #1");
    assert_eq!(
        check_it_dropped("no"),
        "[warn] check it: the queued instruction was dropped - no"
    );
    assert_eq!(
        session_worktree_kept(std::path::Path::new("/a"), "no"),
        "session deleted; its worktree `/a` was kept: no"
    );
    assert_eq!(session_refused("no"), "[warn] session: no");
    assert_eq!(project("show"), "project: show");
    assert_eq!(
        project_unknown("a"),
        "no project named `a` (/project list shows them)"
    );
    assert_eq!(
        subcommand_unknown("project", "a"),
        "unknown subcommand `a` (/project help lists them)"
    );
    assert_eq!(
        not_a_repository_url("a"),
        "`a` is not a GitHub or GitLab repository URL"
    );
    assert_eq!(option_needs_value("--a"), "--a needs a value");
    assert_eq!(
        session_new_unknown_option("--a"),
        "unknown option `--a`; use --project <name> or --branch <branch>"
    );
    assert_eq!(section_unknown("a"), "no section named `a`");
    assert_eq!(session_reset(2), "session reset: 2 message(s) removed");
    assert_eq!(download_failed("a"), "download failed: a");
    assert_eq!(discovery_failed("a"), "a: discovery failed");
    assert_eq!(editor_failed("no"), "editor: no");
    assert_eq!(spec_govcreate("complete"), "spec govcreate: complete");
    assert_eq!(provider_shown("a"), "provider show: a");
    assert_eq!(
        provider_reset("a"),
        "[ok] Provider a reset - credentials removed"
    );
    assert_eq!(
        credential_cleared("a"),
        "[ok] Cleared the stored credential for a"
    );
    assert_eq!(
        credential_not_cleared("a"),
        "[err] Could not clear the stored credential for a"
    );
    assert_eq!(
        queue_full(5),
        "queue full (max 5) - wait for the current turn to finish"
    );
    assert_eq!(memory_updated(3), "memory #3 updated");
    assert_eq!(spawn_failed("no"), "[warn] spawn failed: no");
    assert_eq!(spawn_refused("no"), "[warn] spawn: no");
    assert_eq!(
        launches_full(3, 4, "a, b"),
        "already launching 3/4 sub-agent(s) - a, b - try again when one lands"
    );
    assert_eq!(bench_failed("no"), "[warn] bench failed: no");
    assert_eq!(
        bench_invalid_model("no"),
        "[warn] Invalid model selection: no"
    );
    assert_eq!(research_deleting("a"), "research: deleting 'a'...");
    assert_eq!(
        research_not_deleted("a"),
        "research: 'a' is running; not deleted"
    );
    assert_eq!(research_searching("a"), "research: searching for 'a'...");
    assert_eq!(
        research_plan_closed("a"),
        "research: 'a' no longer waits for plan approval"
    );
    assert_eq!(rollback_failed("no"), "[err] rollback failed: no");
    assert_eq!(
        model_unavailable("a"),
        "Previous model `a` is no longer available - please choose a new one"
    );
    assert_eq!(startup_warning("no"), "[warn] no");
    assert_eq!(compress_saved(10, 49.6), "compress: saved 10 tokens (50%)");
    assert_eq!(
        compress_unchanged(10),
        "compress: no change (10 tokens, 80% threshold)"
    );
    assert_eq!(
        theme_not_saved("a", "no"),
        "[warn] theme: a (not saved: no)"
    );
    assert_eq!(
        theme_still_replaced("a", std::path::Path::new("/a")),
        "[warn] theme reset: a, but it is still replaced by /a"
    );
    assert_eq!(
        thinking_display_unknown("a"),
        "thinking-display: unknown `a`, use show, hide or collapse"
    );
    assert_eq!(files_changed(2), ", 2 file(s) changed");
    assert_eq!(
        redone(2, ", 1 file(s) changed"),
        "Redid last turn (restored 2 message(s), 1 file(s) changed)"
    );
    assert_eq!(
        wrap_it_protected("main"),
        "[warn] wrap it: `main` is a protected branch - it can only be pushed by hand"
    );
    assert_eq!(
        wrap_it_dropped("main"),
        "[warn] wrap it: `main` is a protected branch - the queued instruction was dropped, it can only be pushed by hand"
    );
    assert_eq!(
        record_default_branch("origin"),
        "record it with `git remote set-head origin -a` in the checkout and try again"
    );
}

#[test]
fn test_status_text_from_the_specs_crate() {
    assert_eq!(
        codemason_specs::manager::read_failed("a", &"why"),
        "failed to read a: why"
    );
    assert_eq!(
        codemason_specs::manager::unknown_status("x"),
        "unknown status 'x'"
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_create_status("a"),
        "spec: writing specs/a/SPEC.md + specs/a/PLAN.md + specs/a/TESTPLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_specify_status("a"),
        "spec: writing specs/a/SPEC.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_plan_status("a"),
        "spec: writing specs/a/PLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_add_status("a"),
        "spec: updating specs/a/SPEC.md + specs/a/PLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_update_status("a"),
        "spec: updating specs/a/PLAN.md + specs/a/TESTPLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_feedback_status("a"),
        "spec: appending feedback to specs/a/FEEDBACK.md..."
    );
}

/// The texts of `codemason_agent::team` that a status of the app shows.
#[test]
fn test_status_text_from_the_team_module() {
    use codemason_agent::team::{
        MemberStatus, cleanup_refusal, teammate_exited, validate_team_name,
    };
    assert_eq!(teammate_exited("a"), "teammate a has exited");
    assert_eq!(
        cleanup_refusal("t", [("worker", MemberStatus::Working)]).as_deref(),
        Some(
            "Cannot clean up team 't': 1 teammate(s) are still live or shutting down: \
             worker [working].\nShut them down with team_shutdown_teammate on each, then \
             retry; `/team forcecleanup` deactivates and removes them regardless."
        )
    );
    assert_eq!(
        validate_team_name("..")
            .expect_err("an invalid name")
            .to_string(),
        "invalid team name \"..\": a team name must match ^[a-z0-9][a-z0-9-]{0,63}$ \
         (lowercase alphanumerics and hyphens only, starting with an alphanumeric, \
         at most 64 characters)"
    );
}

/// The texts for a spec run that waits, and for autopilot at a full window.
#[test]
fn test_status_text_paused_and_cut_off_runs() {
    use codemason_agent::event::CutOff;
    assert_eq!(AUTOPILOT_WINDOW_FULL, "autopilot: context window is full");
    assert_eq!(
        QUEUE_NEXT_WAITS_FOR_SPEC,
        "queue: Auto-fix waits until the paused spec run goes on"
    );
    assert_eq!(
        QUEUE_NEXT_KEEPS_SPEC_TURN,
        "queue: only Auto-fix wake-ups are waiting - the spec run goes on"
    );
    assert_eq!(
        SPEC_RUN_GOES_ON,
        "Send a prompt to continue the run. After the reply, a task that is still open is sent \
         again."
    );
    assert_eq!(spec_run_paused(&[]), "[warn] Paused: ");
    assert_eq!(SPEC_RUN_TURN_FAILED, "the turn failed");
    assert_eq!(
        spec_run_paused(&["T-001", "T-002"]),
        "[warn] Paused at **T-001, T-002**: "
    );
    assert_eq!(
        spec_run_stops_at("T-002"),
        "**T-002** is marked as blocked, so the run stops after your next prompt."
    );
    for (cause, text) in [
        (CutOff::StepLimit, "the turn reached its limit of steps"),
        (CutOff::ReplyLength, "the reply was cut off"),
        (CutOff::ContextWindow, "the model's context window is full"),
        (CutOff::Blocked, "the reply was blocked or refused"),
    ] {
        assert_eq!(spec_run_cut_off(cause), text);
    }
}

#[test]
fn test_status_text_late_results_and_windows() {
    assert_eq!(WORKFLOW_ERROR, "workflow: error");
    assert_eq!(AWAITING_PERMISSION, "awaiting permission");
    assert_eq!(PLUGINS_CHECKED, "plugins: store check complete");
    assert_eq!(NEW_RUNNING, "[warn] /new is already running");
    assert_eq!(
        SPEC_GOVCREATE_RUNNING,
        "[warn] /spec govcreate is already running"
    );
    assert_eq!(TEAM_SHOW_NONE, "team: show all (0)");
    assert_eq!(COMPACTION_NO_RESULT, "it ended without a result");
    assert_eq!(NO_DIFF_OPEN, "No diff is open");
    assert_eq!(
        merge_it_done("PR #12", "abcdef0"),
        "merge it: PR #12 merged at abcdef0"
    );
    assert_eq!(
        editor_session_closed(true),
        "[warn] editor: the session was closed; the text is shown when it is opened again"
    );
    assert_eq!(
        editor_session_closed(false),
        "[warn] editor: the session was closed; the text is in the log"
    );
    assert_eq!(
        research_plan_waits("runtimes"),
        "research: 'runtimes' is waiting for plan approval (/research plan approve runtimes)"
    );
    assert_eq!(
        research_plan_waits_elsewhere("runtimes", "/work/p1"),
        "research: 'runtimes' of project '/work/p1' is waiting for plan approval"
    );
    assert_eq!(
        research_not_extracted("trial"),
        "research: could not extract a table from 'trial'"
    );
    assert_eq!(
        autofix_not_delivered("second"),
        "second (not delivered: the input queue is full)"
    );
    assert_eq!(sandboxes("help"), "sandboxes: help");
    assert_eq!(workflows_stay(1), "1 workflow stays in its own window");
    assert_eq!(workflows_stay(2), "2 workflows stay in their own windows");
}

#[test]
fn test_status_text_missing_sessions_and_project_deletion() {
    assert_eq!(session_not_found("s"), "session not found: s");
    assert_eq!(session_unmatched("no-such"), "no session matches `no-such`");
    assert_eq!(
        project_is_the_only_one("demo"),
        "`demo` is the only project; open another one before deleting it"
    );
    assert_eq!(
        project_files_unknown("expected a comma"),
        "cannot tell which files would be deleted: expected a comma"
    );
    assert_eq!(
        project_partly_deleted("gone", "disk full"),
        "project `gone` could not be deleted completely: disk full"
    );
    assert_eq!(project_jobs_deleted(0), "");
    assert_eq!(project_jobs_deleted(1), "; its 1 scheduled job is deleted");
    assert_eq!(
        project_jobs_deleted(2),
        "; its 2 scheduled jobs are deleted"
    );
}
