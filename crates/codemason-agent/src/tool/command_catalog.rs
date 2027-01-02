//! Static catalog of the built-in TUI slash commands.
//!
//! The authoritative slash-command registry is the `SLASH_COMMANDS` table in
//! `crates/codemason-app-core/src/app/state.rs`; the subcommand/flag suggestions come
//! from `get_command_suggestions` in `crates/codemason-app-core/src/app/slash.rs`.
//! `codemason-agent` cannot depend on `codemason-tui` (the TUI depends on the agent
//! crate, not the other way around), so this catalog is a hand-maintained
//! mirror consumed by the `commands_info` tool. A drift-check test lives in
//! `crates/codemason-app-core/tests/test_command_catalog.rs` and fails when the two
//! tables diverge.

/// One entry in the static slash-command catalog.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CommandCatalogEntry {
    /// The trigger word (without the leading `/`).
    pub trigger: &'static str,
    /// Short description, mirroring the TUI autocomplete menu entry.
    pub description: &'static str,
    /// Subcommands suggested by the autocomplete layer (may be empty).
    pub subcommands: &'static [&'static str],
    /// Flags suggested by the autocomplete layer (may be empty).
    pub flags: &'static [&'static str],
}

/// The one `/tools` subcommand table (spec `uniformtools` FR-033).
///
/// This is the single source every surface that offers a `/tools` form reads:
/// `commands_info` publishes it, the TUI autocomplete menu
/// (`get_command_suggestions`, `crates/codemason-app-core/src/app/slash.rs`) offers it,
/// the menu's parameter hint (`get_parameter_hint`,
/// `crates/codemason-app-core/src/app/session_ops.rs`) is rendered from it, and the
/// `/tools` handler derives both its accepted set and the forms its
/// help page and usage warning print from it.
///
/// Before FR-033 each of those four places carried its own hand-written copy and
/// they disagreed - the menu omitted `show`, the hint omitted `show` and
/// `masterfetch` and advertised a bare `[on|off]` that is not a subcommand.
/// `get_command_suggestions`, once the origin of these values, now reads this
/// table instead.
///
/// The seven family switches (`github`, `gitlab`, `teams`, `agents`, `plan`,
/// `codeindex`, `masterfetch`) are gone: tool-family visibility was removed and
/// every registered tool is advertised, so there is nothing left for a switch to
/// turn off.
///
/// The split from `--flags` is purely lexical (a leading `--` or `-h` marks a
/// flag), so the accepted aliases `--help`, `-h` and `usage` stay out of the
/// suggestion list.
pub const TOOLS_SUBS: &[&str] = &["list", "show", "lazy", "help"];

/// Subcommand suggestions mirrored from `get_command_suggestions`
/// (`crates/codemason-app-core/src/app/slash.rs`), which does not split plain
/// subcommands from `--flags`; the split here is purely lexical (a leading
/// `--` or `-h` marks a flag).
const TEAM_SUBS: &[&str] = &[
    "status",
    "show",
    "create",
    "close",
    "delete",
    "blueprint",
    "message",
    "tasks",
    "clear",
    "cleanup",
    "forcecleanup",
    "approve",
    "reject",
    "focus",
    "test",
    "help",
];
const DESK_SUBS: &[&str] = &["on", "off", "windows", "status", "help"];
const SWARM_SUBS: &[&str] = &["status", "cancel", "test", "help"];
const MEMORY_SUBS: &[&str] = &["show", "clear", "help"];
const AGENT_SUBS: &[&str] = &["list", "switch", "help"];
const THINKING_LEVELS: &[&str] = &["auto", "off", "low", "medium", "high"];
const CODEINDEX_SUBS: &[&str] = &["on", "off", "sync", "help"];
const GCF_SUBS: &[&str] = &["on", "off", "show", "help"];
const ON_OFF_HELP: &[&str] = &["on", "off", "help"];
const WEBSEARCH_SUBS: &[&str] = &["show", "test", "search", "help"];
const SESSION_SUBS: &[&str] = &[
    "list",
    "new",
    "switch",
    "close",
    "rename",
    "pin",
    "archive",
    "unarchive",
    "help",
];
/// `/autofix` subcommands (SESSIONMENU M4).
const AUTOFIX_SUBS: &[&str] = &["status", "bind", "unbind", "on", "off", "merge", "help"];
/// `/review` subcommands (spec `prreview` FR-007, FR-008, FR-009, FR-011, FR-016).
const REVIEW_SUBS: &[&str] = &["on", "off", "model", "status", "help"];

const PROJECT_SUBS: &[&str] = &[
    "show", "list", "add", "rename", "model", "refresh", "prune", "remove", "help",
];
const HELP_ONLY: &[&str] = &["help"];
const BACKEND_SUBS: &[&str] = &[
    "show",
    "local",
    "docker",
    "podman",
    "remote",
    "kubernetes",
    "help",
];
const SANDBOXES_SUBS: &[&str] = &["list", "stop", "delete", "cleanup", "help"];
/// `--yes` does what `delete` and `cleanup` only describe without it.
const SANDBOXES_FLAGS: &[&str] = &["--yes"];
const SCHEDULED_SUBS: &[&str] = &[
    "list", "add", "remove", "enable", "disable", "detail", "run", "log", "help",
];
const SCHEDULED_FLAGS: &[&str] = &["--keep-session", "--workflow"];
const I18N_SUBS: &[&str] = &["on", "off", "status", "list", "help"];
const SECURITY_SUBS: &[&str] = &["on", "off", "status", "revert", "help"];
const DRIFT_SUBS: &[&str] = &["on", "off", "label", "export", "help"];
// Without `edit`: no completion list may offer the old name of a tool
// (`uniformtools` FR-033). The help and the parameter hint name it.
const WORKFLOW_SUBS: &[&str] = &[
    "list", "show", "validate", "run", "new", "runs", "status", "view", "approve", "reject",
    "answer", "decline", "cancel", "resume", "help",
];
const TOOLCHAIN_SUBS: &[&str] = &["list", "help"];
const PROMPT_SUBS: &[&str] = &["help", "primary", "subagent", "list"];
const STATUS_SUBS: &[&str] = &["clear"];
const QUEUE_SUBS: &[&str] = &["list", "clear", "next", "help"];
const HELP_TOPICS: &[&str] = &["team", "memory", "agent", "ui", "accessibility"];
const SPEC_SUBS: &[&str] = &[
    "help",
    "create",
    "govcreate",
    "list",
    "search",
    "validate",
    "status",
    "task",
];
const BLUEPRINTS_SUBS: &[&str] = &["help", "list"];
const OSINFO_SUBS: &[&str] = &["show", "help"];
const DB_SUBS: &[&str] = &["prune", "help"];
const DB_FLAGS: &[&str] = &["--days", "--dry-run"];
const VERBOSITY_SUBS: &[&str] = &["low", "medium", "high"];
const THINKING_DISPLAY_SUBS: &[&str] = &["show", "hide", "collapse"];
const THEME_SUBS: &[&str] = &["list", "system", "dark", "light", "high-contrast", "help"];
const STATS_FLAGS: &[&str] = &["--days", "--project", "--json"];
const ROUTER_SUBS: &[&str] = &[
    "help",
    "on",
    "off",
    "status",
    "tiers",
    "weights",
    "boundaries",
    "test",
    "reload",
];
const CONFIG_SUBS: &[&str] = &["show", "save", "list", "help"];
const COMPACT_SUBS: &[&str] = &["prune", "help"];
const COMPACT_FLAGS: &[&str] = &["--all", "--dry-run"];
const TRIGGERS_SUBS: &[&str] = &["list", "enable", "disable", "remove", "status", "help"];
// The research crate's one table (R-46): the parser's tests check it.
const RESEARCH_SUBS: &[&str] = codemason_research::cli::VERBS;
const RESEARCH_FLAGS: &[&str] = codemason_research::cli::COMPLETION_FLAGS;
const INIT_SUBS: &[&str] = &["config", "help"];
const PLUGINS_SUBS: &[&str] = &[
    "list", "add", "remove", "enable", "disable", "test", "stores", "help",
];
const PLUGINS_FLAGS: &[&str] = &["--verbose", "--force"];
const CONNECTORS_SUBS: &[&str] = &[
    "list",
    "claude",
    "add",
    "remove",
    "enable",
    "disable",
    "connect",
    "disconnect",
    "auth",
    "test",
    "stores",
    "marketplace",
    "help",
];
const CONNECTORS_FLAGS: &[&str] = &["--verbose", "--category", "--force", "--check", "--refresh"];
const ALOG_SUBS: &[&str] = &[
    "help", "on", "off", "config", "list", "status", "delete", "export",
];
const NEW_FLAGS: &[&str] = &["--language", "--type", "--stack", "--github", "--gitlab"];
// The historical `/spec reverse` flag surface is intentionally absent from the
// catalog: `/reverse` is no longer a top-level command, and a dead constant
// would silently drift from the real flag parsing with nothing failing.
const LOOP_FLAGS: &[&str] = &["--help", "-h"];
const EMPTY: &[&str] = &[];

/// Static catalog of every built-in slash command, descriptions mirrored from
/// `SLASH_COMMANDS` in `crates/codemason-app-core/src/app/state.rs`.
pub const COMMAND_CATALOG: &[CommandCatalogEntry] = &[
    CommandCatalogEntry {
        trigger: "about",
        description: "Show application info, version, and authors",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "agent",
        description: "Switch the active agent: /agent [<name>] | /agent help",
        subcommands: AGENT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "agents",
        description: "List all agents - built-in and custom",
        subcommands: AGENT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "alog",
        description: "Activity log: /alog help|on|off|config|list|status|delete <run-id> --yes|export <run-id> --yes",
        subcommands: ALOG_SUBS,
        flags: HELP_ONLY,
    },
    CommandCatalogEntry {
        trigger: "autopilot",
        description: "Autonomous operation: /autopilot on [--max-tokens N] [--max-time N] | off | status | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "bash",
        description: "Manage bash command lists: /bash add|remove allow|deny <entry> [--global] | show | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "bench",
        description: "Benchmark runner: /bench list|init <suite-or-all-or-full>|show|run <target>|status|open last|cancel",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "backend",
        description: "Execution backend: /backend [<kind>] | open the switcher, or switch to a kind",
        subcommands: BACKEND_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "desk",
        description: "Let models look at windows you share: /desk | on | off | windows | help",
        subcommands: DESK_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "sandboxes",
        description: "Sandboxes on other systems: /sandboxes | list | stop <session> | delete <session> [--yes] | cleanup [--yes] | help",
        subcommands: SANDBOXES_SUBS,
        flags: SANDBOXES_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "blueprints",
        description: "List installed team blueprints: /blueprints help|list",
        subcommands: BLUEPRINTS_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "browse_refresh",
        description: "Refresh the @ file-picker project index",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "bug-report",
        description: "Generate diagnostic bug report with redacted session data (output to log/)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "cancel",
        description: "Cancel a background task (/cancel <task_id_prefix> | /cancel help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "clear",
        description: "Clear message history for the current session",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "clip",
        description: "Copy the rendered message-window contents to the system clipboard",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "codeindex",
        description: "Manage codebase index: /codeindex on|off|show|lang|reindex|rebuild|graph <build|export|lang>|explain <symbol>|path <A> <B>|communities|godnodes|help",
        subcommands: CODEINDEX_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "compact",
        description: "Summarise and compact the conversation history; `prune [--all] [--dry-run]` deletes superseded summaries",
        subcommands: COMPACT_SUBS,
        flags: COMPACT_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "config",
        description: "Configuration: /config show|save|list|help",
        subcommands: CONFIG_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "context",
        description: "Manage context cache: /context refresh | /context help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "cost",
        description: "Show session token usage and cost: /cost [refresh [on|off]]",
        subcommands: &["refresh"],
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "scheduled",
        description: "Scheduled jobs: /scheduled [list] | add <name> <agent> <schedule> \"<prompt>\" | add --workflow <workflow> <name> <schedule> [input=value ...] | remove|enable|disable|detail|run <id> | log [id] | help",
        subcommands: SCHEDULED_SUBS,
        flags: SCHEDULED_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "dirs",
        description: "Manage directory/file permission lists: /dirs add|remove allow|deny <pattern> [--global] | show | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "doctor",
        description: "Run system diagnostics (providers, git, ripgrep, MCP, memory); /doctor help for details",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "editlog",
        description: "Edit-operation logging: /editlog on|off|status|show|analyse|clear",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "exit",
        description: "Exit codemason (alias of /quit)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "gcf",
        description: "Toggle GCF encoding of tool results: /gcf on|off|show|help",
        subcommands: GCF_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "github",
        description: "GitHub integration: /github login | logout | status | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "gitlab",
        description: "GitLab integration: /gitlab setup | logout | status | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "help",
        description: "Show available slash commands",
        subcommands: HELP_TOPICS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "history",
        description: "Browse and re-use previous inputs; /history [filter] restricts to matching entries (^/v to select, Enter to insert, c to copy to clipboard); /history help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "inbox",
        description: "Triage inbox: /inbox list|claim <id>|dismiss <id>|clear|help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "init",
        description: "Analyse the project and write a summary, or create a default config: /init [config|help]",
        subcommands: INIT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "stats",
        description: "Usage and cost across sessions: /stats [--days N] [--project] [--json] | /stats help",
        subcommands: HELP_ONLY,
        flags: STATS_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "llmstats",
        description: "Show average LLM response time and token throughput",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "log",
        description: "Log panel: /log [clear subagents|panics|research|editlog|help]",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "loop",
        description: "Goal-driven agent loop: /loop opens setup, /loop <agent> <goal> starts, /loop pause|resume|stop|status act on it, /loop help shows usage",
        subcommands: HELP_ONLY,
        flags: LOOP_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "mcp",
        description: "MCP servers: /mcp [status] | /mcp config | /mcp discover | /mcp connect <id> | /mcp disconnect <id> | /mcp help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "memory",
        description: "Memory panel (Alt+M): /memory | /memory show | /memory clear | /memory help",
        subcommands: MEMORY_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "mode",
        description: "Set agent role mode: /mode architect|coder|reviewer|debugger|tester|off|help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "model",
        description: "Switch the active model, or show metadata with /model show (/model help for usage)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "mouse",
        description: "Toggle mouse support: /mouse on | off | help",
        subcommands: ON_OFF_HELP,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "name",
        description: "Set a human-readable display name for the session: /name <display-name> | /name help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "new",
        description: "Scaffold a new project: /new --language <lang> --type <type> [--stack <name>] [--github | --gitlab] | /new help",
        subcommands: HELP_ONLY,
        flags: NEW_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "osinfo",
        description: "Report host OS and hardware info: /osinfo show [--no-probe]|help",
        subcommands: OSINFO_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "db",
        description: "Session database: /db prune [--days N] [--dry-run] deletes old messages (sessions are kept) | /db help",
        subcommands: DB_SUBS,
        flags: DB_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "plan",
        description: "Delegate planning to the plan agent: /plan <task description> | /plan help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "plugins",
        description: "Plugin management: /plugins list [--verbose] | add <source> [--force] | remove <pluginid> | enable <pluginid> | disable <pluginid> | test <pluginid> | stores | marketplace show | help",
        subcommands: PLUGINS_SUBS,
        flags: PLUGINS_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "connectors",
        description: "Connector management: /connectors list [--verbose] [--category <name>] | claude [query] [--category <name>] [--refresh] | add <id|source> [--force] [--url <address>] | remove <id> | enable <id> | disable <id> | connect <id> | disconnect <id> | auth <id> | test <id> | stores [--check] | marketplace show | help",
        subcommands: CONNECTORS_SUBS,
        flags: CONNECTORS_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "prompt",
        description: "Agent system-prompt inspector: /prompt help|primary [agent]|subagent [agent]|list|<agent>",
        subcommands: PROMPT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "provider",
        description: "Change provider, show config, or configure model router: /provider [show|router|help]",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "provider_reset",
        description: "Reset the current provider and remove stored credentials",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "queue",
        description: "Inspect the message input queue: /queue [list|clear|next|help]",
        subcommands: QUEUE_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "quit",
        description: "Exit codemason",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "reload",
        description: "Reload customizations (/reload [all|config|mcp|skills|agents])",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "research",
        description: "Research system: /research create [--mode tiered|supervisor|competitive] [--summarization-model <model>] [--evaluate] [other flags] <name> <topic...> | list | open | search | show | delete | archive | cluster | deck <name> [--from DATE] [--to DATE] [--elements LIST] [--include-old] [--out PATH] [--force]",
        subcommands: RESEARCH_SUBS,
        flags: RESEARCH_FLAGS,
    },
    CommandCatalogEntry {
        trigger: "resume",
        description: "Resume the agent from where it was halted (/resume help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "router",
        description: "Model router management: /router on|off|status|tiers|weights|boundaries|test|reload|help",
        subcommands: ROUTER_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "session",
        description: "Sessions: /session [list] | new | switch | close | rename | pin | archive",
        subcommands: SESSION_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "autofix",
        description: "PR/MR Auto-fix: /autofix [status] | bind [number|url] | unbind | on | off",
        subcommands: AUTOFIX_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "review",
        description: "PR review: /review [<number or URL>] | on | off | model [<provider>/<model>|default] | status | help",
        subcommands: REVIEW_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "project",
        description: "Projects: /project [show] | list | add | rename | model | refresh | prune | remove",
        subcommands: PROJECT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "skills",
        description: "List all registered skills and their descriptions (/skills help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "skill",
        description: "Load or inspect skill packs (/skill [name] | /skill list | /skill help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "spawn",
        description: "Spawn a detached background sub-agent that nothing waits on: /spawn <agent> <prompt...> | /spawn help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "spec",
        description: "Specification management: /spec create|add|delete|list|search|validate|status|task|govcreate <specid> <content-ref> <target-folder> [flags]|help",
        subcommands: SPEC_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "startup",
        description: "Show startup timing breakdown for the current session",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "status",
        description: "Show status message history: /status [clear]",
        subcommands: STATUS_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "swarm",
        description: "Auto-decompose a goal into parallel subtasks (/swarm <prompt> | /swarm status | /swarm help)",
        subcommands: SWARM_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "system",
        description: "Override the agent system prompt (/system <prompt> | /system help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "task",
        description: "Toggle the TASKS side panel, or list/help tasks: /task [list|help]",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "team",
        description: "Team management (/team help|status|show [name]|create/delete <name>|close|message <id> <text>|tasks|clear|cleanup|test)",
        subcommands: TEAM_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "teams",
        description: "Alias of /team (supports /teams show <name>)",
        subcommands: TEAM_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "template",
        description: "List and apply reusable prompt templates: /template [name] [args]",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "thinking",
        description: "Switch the current thinking level: /thinking auto|off|low|medium|high",
        subcommands: THINKING_LEVELS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "toolchain",
        description: "Language toolchain report: /toolchain list [lang] [--json] | /toolchain help",
        subcommands: TOOLCHAIN_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "tools",
        description: "List every registered tool or control lazy loading: /tools (help) | /tools list [<filter>]|show [<filter>] | /tools lazy on|off|auto[:N]|show|refresh|help | /tools help",
        subcommands: TOOLS_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "triggers",
        description: "Manage trigger rules: /triggers [list|enable|disable|remove|status|help]",
        subcommands: TRIGGERS_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "undo",
        description: "Remove the last turn and restore the files it changed; /redo puts it back (/undo help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "redo",
        description: "Restore the turn the last /undo removed (/redo help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "editor",
        description: "Edit the prompt in $VISUAL or $EDITOR (GUI)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "update",
        description: "Check for or install updates: /update | /update install | /update help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "webapi",
        description: "Manage the HTTP REST API: /webapi enable | disable | help",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "websearch",
        description: "Web search engine diagnostics: /websearch show | test | help",
        subcommands: WEBSEARCH_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "theme",
        description: "Switch the colour theme: /theme opens the picker, /theme <name>|system|dark|light switches (/theme help)",
        subcommands: THEME_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "verbosity",
        description: "Set how much the transcript shows: /verbosity low|medium|high",
        subcommands: VERBOSITY_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "thinking-display",
        description: "Set how thinking text shows: /thinking-display show|hide|collapse",
        subcommands: THINKING_DISPLAY_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "yolo",
        description: "Toggle YOLO mode - bypass all command validation and tool restrictions (/yolo help)",
        subcommands: EMPTY,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "security",
        description: "LLM security analyzer: /security on|off|status|revert | /security help",
        subcommands: SECURITY_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "drift",
        description: "Drift watcher: /drift | on | off | label <value> | export <path> | help",
        subcommands: DRIFT_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "workflow",
        description: "Multi-agent workflows: /workflow [list] | show|validate|run|edit|new <name> | runs | status|view|approve|reject|answer|decline|cancel|resume <run> | help",
        subcommands: WORKFLOW_SUBS,
        flags: EMPTY,
    },
    CommandCatalogEntry {
        trigger: "i18n",
        description: "UI language: /i18n on|off|status|list|<locale> | /i18n help",
        subcommands: I18N_SUBS,
        flags: EMPTY,
    },
];
