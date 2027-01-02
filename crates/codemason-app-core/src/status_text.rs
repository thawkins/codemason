//! The wording of status-line texts that tests compare against.
//!
//! The code that sets one of these statuses and the tests that check it both
//! take the text from here, so a change of wording is made in one place.
//! `tests/test_status_text.rs` pins the exact wording of each.
//!
//! The line of a paused `/spec impl` run, which goes to the transcript, is here too.
//!
//! Dependencies: `codemason-agent` for what cut a turn off.

use codemason_agent::event::CutOff;

/// The idle status.
pub const READY: &str = "ready";

/// A command that needs a session was used without one.
pub const NO_ACTIVE_SESSION: &str = "[warn] No active session";

/// The changes of a turn were kept when a rollback was offered.
pub const ROLLBACK_DECLINED: &str = "rollback declined - changes kept";

/// The question of `/team forcecleanup` was answered with no.
pub const FORCECLEANUP_CANCELLED: &str = "forcecleanup cancelled";

/// The question about saving the router's settings was answered with no.
pub const ROUTER_SAVE_CANCELLED: &str = "Router save cancelled";

/// The list of saved configurations was closed without a choice.
pub const CONFIG_LIST_CANCELLED: &str = "config list: cancelled";

/// `/swarm` was used with no model chosen.
pub const SWARM_NEEDS_MODEL: &str = "[warn] /swarm requires a configured model - use /model";

/// A research card holds a line that is not a `/research` command.
pub const RESEARCH_CARD_NO_COMMAND: &str = "research: the card has no /research command to run";

/// The part of [`research_elsewhere`] that does not name the item.
pub const RESEARCH_ELSEWHERE: &str = "belongs to another project";

/// Why a folder that is gone cannot be opened, as [`cannot_open_folder`] says it.
pub const FOLDER_MISSING: &str = "it does not exist";

/// How every status of `/review` begins.
pub const REVIEW_PREFIX: &str = "review: ";

/// A turn is running, before its category icon is put in front.
pub const PROCESSING: &str = "processing";

/// Autopilot is on.
pub const AUTOPILOT: &str = " autopilot";

/// Autopilot stopped because its time was up.
pub const AUTOPILOT_TIME_LIMIT: &str = "autopilot: time limit reached";

/// Autopilot stopped because the next turn would end at the full window too.
pub const AUTOPILOT_WINDOW_FULL: &str = "autopilot: context window is full";

/// `Next` finds only entries that wait for a paused `/spec impl` run.
pub const QUEUE_NEXT_WAITS_FOR_SPEC: &str =
    "queue: Auto-fix waits until the paused spec run goes on";

/// `Next` leaves a running turn of a `/spec impl` run alone.
pub const QUEUE_NEXT_KEEPS_SPEC_TURN: &str =
    "queue: only Auto-fix wake-ups are waiting - the spec run goes on";

/// How a paused `/spec impl` run goes on, for the end of its line.
pub const SPEC_RUN_GOES_ON: &str = "Send a prompt to continue the run. After the reply, a task that is still open is sent \
     again.";

/// A message was sent with no provider set up.
pub const NO_PROVIDER: &str = "[!] No provider configured - use /provider to set up";

/// The swarm was cancelled.
pub const SWARM_CANCELLED: &str = "swarm: cancelled";

/// `/swarm` was used while a swarm runs.
pub const SWARM_ALREADY_ACTIVE: &str = "[warn] A swarm is already active - use /swarm cancel first";

/// A new swarm is splitting its goal into tasks.
pub const SWARM_DECOMPOSING: &str = "[wait] swarm: decomposing goal...";

/// `/research help` ran.
pub const RESEARCH_HELP: &str = "research: help";

/// `/team help` ran.
pub const TEAM_HELP: &str = "team: help";

/// `/team status` ran.
pub const TEAM_STATUS: &str = "team: status";

/// `/team show` listed every team.
pub const TEAM_SHOW_ALL: &str = "team: show all";

/// The team was closed for this session.
pub const TEAM_CLOSED: &str = "team closed";

/// A team was deleted.
pub const TEAM_DELETED: &str = "team deleted";

/// `/team cleanup` removed the active team.
pub const TEAM_CLEANED_UP: &str = "team cleaned up";

/// `/team clear` emptied the task list.
pub const TEAM_TASKS_CLEARED: &str = "team tasks cleared";

/// No teammate has the focus any more.
pub const TEAM_FOCUS_CLEARED: &str = "team: focus cleared";

/// A `/team` command that needs a team was used without one.
pub const NO_ACTIVE_TEAM: &str = "No active team";

/// As [`NO_ACTIVE_TEAM`], for `/team tasks` and `/team clear`.
pub const NO_TEAM_FOR_TASKS: &str = "no active team";

/// `/team close` was used without a team.
pub const NO_TEAM_TO_CLOSE: &str = "No active team to close";

/// A cleanup was asked for without a team.
pub const NO_TEAM_TO_CLEAN_UP: &str = "No active team to clean up";

/// `/team create` lacks its blueprint.
pub const TEAM_CREATE_USAGE: &str = "Usage: /team create <blueprint> [name]";

/// `/team delete` lacks its name.
pub const TEAM_DELETE_USAGE: &str = "Usage: /team delete <name> [--force]";

/// `/team message` lacks its name or text.
pub const TEAM_MESSAGE_USAGE: &str = "Usage: /team message <teammate-name> <text>";

/// The part of [`team_load_failed`] that does not name the reason.
pub const TEAM_LOAD_FAILED: &str = "Failed to load team";

/// A prompt went to a teammate whose team has ended.
pub const TEAMMATE_TEAM_ENDED: &str = "[error] this teammate's team has ended";

/// The part of [`service_not_started`] that does not name the service.
pub const SERVICE_NOT_STARTED: &str = "failed to start";

/// `/spec help` ran.
pub const SPEC_HELP: &str = "spec: help";

/// No spec is active any more.
pub const SPEC_DEACTIVATED: &str = "spec: deactivated";

/// `/spec deactivate` was used with no active spec.
pub const NO_ACTIVE_SPEC: &str = "spec: no active spec";

/// `/spec reverse` got arguments it cannot use.
pub const SPEC_REVERSE_USAGE: &str = "spec: reverse usage";

/// `/spec govcreate` got arguments it cannot use.
pub const SPEC_GOVCREATE_USAGE: &str = "spec: govcreate usage";

/// `/spec govcreate` was used with no model chosen.
pub const SPEC_GOVCREATE_NO_MODEL: &str = "spec govcreate: no model";

/// `/spec validate` ran.
pub const SPEC_VALIDATION_COMPLETE: &str = "spec: validation complete";

/// `/spec search` ran.
pub const SPEC_SEARCH_COMPLETE: &str = "spec: search complete";

/// `/spec status` ran, with or without a new status.
pub const SPEC_STATUS_UPDATED: &str = "spec: status updated";

/// `/spec task` ran.
pub const SPEC_TASK_COMPLETE: &str = "spec: task complete";

/// `/spec coverage` ran.
pub const SPEC_COVERAGE_COMPLETE: &str = "spec: coverage complete";

/// No file name can be made from the focus of `/spec checklist`.
pub const SPEC_CHECKLIST_NO_NAME: &str = "spec: checklist focus has no usable name";

/// `/team forcecleanup` waits for an answer.
pub const FORCECLEANUP_CONFIRM: &str = "forcecleanup confirmation required";

/// `/team forcecleanup` removed the team.
pub const TEAM_FORCE_CLEANED_UP: &str = "team force cleaned up";

/// The part of [`team_create_failed`] that does not name the reason.
pub const TEAM_CREATE_FAILED: &str = "Failed to create team";

/// The part of [`message_send_failed`] that does not name the reason.
pub const MESSAGE_SEND_FAILED: &str = "Failed to send message";

/// `/inbox help` ran.
pub const INBOX_HELP: &str = "inbox: help";

/// `/inbox list` showed the entries.
pub const INBOX_LIST: &str = "inbox: list";

/// `/inbox clear` emptied the inbox.
pub const INBOX_CLEARED: &str = "inbox: cleared";

/// `/queue clear` emptied the input queue.
pub const QUEUE_CLEARED: &str = "queue: cleared";

/// `/queue next` found no entry.
pub const QUEUE_NEXT_EMPTY: &str = "queue: next empty";

/// `/loop help` ran.
pub const LOOP_HELP: &str = "loop: help";

/// `/loop` got an argument it cannot use.
pub const LOOP_INVALID_ARGUMENT: &str = "loop: invalid argument";

/// `/config help` ran.
pub const CONFIG_HELP: &str = "config: help";

/// `/config show` ran.
pub const CONFIG_SHOW: &str = "config: show";

/// `/config list` found no saved configuration.
pub const CONFIG_LIST_EMPTY: &str = "config: list empty";

/// `/config` got a sub-command it does not have.
pub const CONFIG_USAGE: &str = "config: usage";

/// A command that needs a model was used with none chosen.
pub const NO_MODEL_SELECTED: &str = "[warn] No model selected - use /model to choose";

/// There is no model to report on.
pub const NO_ACTIVE_MODEL: &str = "[warn] No active model selected";

/// `/model help` ran.
pub const MODEL_HELP: &str = "model: help";

/// `/model` got a sub-command it does not have.
pub const MODEL_USAGE: &str = "Usage: /model [show]";

/// `/model show` ran.
pub const ACTIVE_MODEL_METADATA: &str = "active model metadata";

/// `/provider help` ran.
pub const PROVIDER_HELP: &str = "provider: help";

/// `/provider` got a sub-command it does not have.
pub const PROVIDER_USAGE: &str = "provider: usage";

/// `/cancel help` ran.
pub const CANCEL_HELP: &str = "cancel: help";

/// `/cancel` lacks its task ID.
pub const CANCEL_NEEDS_ID: &str = "[warn] Please provide a task ID prefix: /cancel <id>";

/// `/update help` ran.
pub const UPDATE_HELP: &str = "update: help";

/// `/doctor help` ran.
pub const DOCTOR_HELP: &str = "doctor: help";

/// `/github help` ran.
pub const GITHUB_HELP: &str = "github: help";

/// `/gitlab help` ran.
pub const GITLAB_HELP: &str = "gitlab: help";

/// `/codeindex help` ran.
pub const CODEINDEX_HELP: &str = "codeindex: help";

/// The code index is on, and that is saved.
pub const CODEINDEX_ON: &str = "codeindex: on";

/// The code index is off, and that is saved.
pub const CODEINDEX_OFF: &str = "codeindex: off";

/// A `/codeindex` command that needs the index was used without one.
pub const CODEINDEX_NOT_ACTIVE: &str = "codeindex: not active";

/// `/codeindex reindex` started.
pub const CODEINDEX_REINDEXING: &str = "[wait] codeindex: reindexing...";

/// `/codeindex graph build` started.
pub const CODEINDEX_BUILDING_GRAPH: &str = "[wait] codeindex: building graph...";

/// `/codeindex graph lang` lacks its language.
pub const CODEINDEX_GRAPH_LANG_USAGE: &str = "codeindex: graph lang (usage)";

/// `/codeindex godnodes` found no graph.
pub const CODEINDEX_GODNODES_EMPTY: &str = "codeindex: godnodes (empty graph)";

/// `/codeindex explain` lacks its symbol.
pub const CODEINDEX_EXPLAIN_USAGE: &str = "codeindex: explain (usage)";

/// `/codeindex explain` found no graph.
pub const CODEINDEX_EXPLAIN_EMPTY: &str = "codeindex: explain (empty graph)";

/// `/codeindex explain` described a symbol.
pub const CODEINDEX_EXPLAIN: &str = "codeindex: explain";

/// `/codeindex path` lacks a symbol.
pub const CODEINDEX_PATH_USAGE: &str = "codeindex: path (usage)";

/// `/codeindex path` found no graph.
pub const CODEINDEX_PATH_EMPTY: &str = "codeindex: path (empty graph)";

/// `/codeindex path` found a path.
pub const CODEINDEX_PATH: &str = "codeindex: path";

/// `/codeindex communities` found no graph.
pub const CODEINDEX_COMMUNITIES_EMPTY: &str = "codeindex: communities (empty graph)";

/// `/router on` ran.
pub const ROUTER_ON: &str = "router: on";

/// `/router off` ran.
pub const ROUTER_OFF: &str = "router: off";

/// `/router status` ran.
pub const ROUTER_STATUS: &str = "router: status";

/// `/router reload` found no settings of the router.
pub const ROUTER_NO_CONFIG: &str = "router: no config";

/// `/router tiers` ran.
pub const ROUTER_TIERS: &str = "router: tiers";

/// `/router weights` ran.
pub const ROUTER_WEIGHTS: &str = "router: weights";

/// `/router boundaries` ran.
pub const ROUTER_BOUNDARIES: &str = "router: boundaries";

/// `/router` got a sub-command it does not have.
pub const ROUTER_UNKNOWN: &str = "router: unknown";

/// `/mouse help` ran.
pub const MOUSE_HELP: &str = "mouse: help";

/// `/mouse off` ran.
pub const MOUSE_OFF: &str = "mouse: disabled (keyboard-only mode)";

/// `/websearch help` ran.
pub const WEBSEARCH_HELP: &str = "websearch: help";

/// `/websearch search` lacks its query.
pub const WEBSEARCH_NEEDS_QUERY: &str = "websearch: search needs a query";

/// `/websearch show` ran.
pub const WEBSEARCH_STATUS_SHOWN: &str = "websearch: status shown";

/// `/websearch` got a sub-command it does not have.
pub const WEBSEARCH_UNKNOWN: &str = "websearch: unknown";

/// `/init help` ran.
pub const INIT_HELP: &str = "init: help";

/// `/init config` wrote the configuration.
pub const INIT_CONFIG_CREATED: &str = "init config: created";

/// `/init config` was refused, because there is a configuration.
pub const INIT_CONFIG_EXISTS: &str = "init config: already exists";

/// `/editlog help` ran.
pub const EDITLOG_HELP: &str = "editlog: help";

/// `/editlog on` ran.
pub const EDITLOG_ENABLED: &str = "editlog: enabled";

/// `/editlog off` ran.
pub const EDITLOG_DISABLED: &str = "editlog: disabled";

/// `/editlog show` or `/editlog analyse` found no log.
pub const EDITLOG_NO_LOGS: &str = "editlog: no logs";

/// `/editlog clear` ran.
pub const EDITLOG_CLEARED: &str = "editlog: cleared";

/// `/editlog` got a sub-command it does not have.
pub const EDITLOG_USAGE: &str = "editlog: usage";

/// `/alog help` ran.
pub const ALOG_HELP: &str = "alog: help";

/// `/alog config` ran.
pub const ALOG_CONFIG: &str = "alog: config";

/// `/alog list` ran.
pub const ALOG_LIST: &str = "alog: list";

/// `/alog status` ran.
pub const ALOG_STATUS: &str = "alog: status";

/// An `/alog` command failed; its message says why.
pub const ALOG_ERROR: &str = "alog: error";

/// `/alog` got a sub-command it does not have.
pub const ALOG_USAGE: &str = "alog: usage";

/// `/security help` ran.
pub const SECURITY_HELP: &str = "security: help";

/// `/security status` ran.
pub const SECURITY_STATUS: &str = "security: status";

/// `/security` got a sub-command it does not have.
pub const SECURITY_USAGE: &str = "security: usage";

/// `/about` ran.
pub const ABOUT: &str = "about";

/// `/agents` ran.
pub const AGENTS: &str = "agents";

/// `/context help` ran.
pub const CONTEXT_HELP: &str = "context: help";

/// `/context refresh` ran.
pub const CONTEXT_REFRESHED: &str = "context refreshed";

/// `/mode help` ran.
pub const MODE_HELP: &str = "mode: help";

/// No role mode is active any more.
pub const MODE_NORMAL: &str = "mode: normal";

/// `/yolo help` ran.
pub const YOLO_HELP: &str = "yolo: help";

/// `/clear` ran.
pub const MESSAGES_CLEARED: &str = "messages cleared";

/// `/clip` found an empty message window.
pub const CLIP_NOTHING: &str = "clip: nothing to copy";

/// `/cost` found no request to report on.
pub const COST_UNAVAILABLE: &str = "cost unavailable";

/// `/startup` ran.
pub const STARTUP_SHOWN: &str = "startup: timings shown";

/// `/startup` found no timings.
pub const STARTUP_UNAVAILABLE: &str = "startup: unavailable";

/// `/history help` ran.
pub const HISTORY_HELP: &str = "history: help";

/// `/toolchain help` ran.
pub const TOOLCHAIN_HELP: &str = "toolchain: help";

/// `/toolchain list` ran.
pub const TOOLCHAIN_LIST: &str = "toolchain: list";

/// `/toolchain` got a sub-command it does not have.
pub const TOOLCHAIN_USAGE: &str = "toolchain: usage";

/// `/prompt help` ran.
pub const PROMPT_HELP: &str = "prompt: help";

/// `/skills help` ran.
pub const SKILLS_HELP: &str = "skills: help";

/// `/blueprints help` ran.
pub const BLUEPRINTS_HELP: &str = "blueprints: help";

/// `/blueprints list` ran.
pub const BLUEPRINTS_LIST: &str = "blueprints: list";

/// `/template help` ran.
pub const TEMPLATE_HELP: &str = "template: help";

/// `/template` listed the templates.
pub const TEMPLATE_LISTED: &str = "template: listed";

/// `/resume help` ran.
pub const RESUME_HELP: &str = "resume: help";

/// A resume was asked for, but no turn was halted.
pub const NOTHING_TO_RESUME: &str = "Nothing to resume - agent was not halted";

/// `/reload help` ran.
pub const RELOAD_HELP: &str = "reload: help";

/// `/tools help` ran.
pub const TOOLS_HELP: &str = "tools help";

/// `/tools` listed the tools.
pub const TOOLS: &str = "tools";

/// `/tools` got arguments it cannot use.
pub const TOOLS_ERROR: &str = "tools error";

/// `/tools lazy` set the loading mode.
pub const TOOLS_LAZY: &str = "tools lazy";

/// `/tools lazy help` ran.
pub const TOOLS_LAZY_HELP: &str = "tools lazy help";

/// `/tools lazy show` ran.
pub const TOOLS_LAZY_SHOW: &str = "tools lazy show";

/// `/tools lazy` got arguments it cannot use.
pub const TOOLS_LAZY_ERROR: &str = "tools lazy error";

/// `/thinking` reported the level.
pub const THINKING: &str = "thinking";

/// `/thinking` got a level it does not have.
pub const THINKING_USAGE: &str = "Usage: /thinking [auto|off|low|medium|high]";

/// `/plan help` ran.
pub const PLAN_HELP: &str = "plan: help";

/// `/plan` lacks its task.
pub const PLAN_USAGE: &str = "plan: usage";

/// `/autopilot help` ran.
pub const AUTOPILOT_HELP: &str = "autopilot: help";

/// `/autopilot on` got an argument it cannot use.
pub const AUTOPILOT_INVALID_ARGUMENT: &str = "autopilot: invalid argument";

/// `/memory clear` waits for an answer.
pub const MEMORY_CLEAR_CONFIRM: &str = "confirm clearing memory";

/// `/spawn help` ran.
pub const SPAWN_HELP: &str = "spawn: help";

/// `/spawn` lacks its agent or prompt.
pub const SPAWN_USAGE: &str = "spawn: usage";

/// `/log help` ran.
pub const LOG_HELP: &str = "log: help";

/// `/log` got a sub-command it does not have.
pub const LOG_USAGE: &str = "log: usage";

/// `/queue help` ran.
pub const QUEUE_HELP: &str = "queue: help";

/// `/queue` got a sub-command it does not have.
pub const QUEUE_UNKNOWN: &str = "queue: unknown";

/// `/bench cancel` found no run.
pub const NO_BENCH_RUN: &str = "No active benchmark run";

/// `/bench show` ran.
pub const BENCH_SHOW: &str = "bench show";

/// The benchmark run was asked to stop.
pub const BENCH_CANCELLING: &str = "[wait] bench: cancellation requested";

/// `/system` found no system prompt.
pub const NO_SYSTEM_PROMPT: &str = "No system prompt set";

/// `/system` set the system prompt.
pub const SYSTEM_PROMPT_UPDATED: &str = "system prompt updated";

/// `/system help` ran.
pub const SYSTEM_HELP: &str = "system: help";

/// `/task help` ran.
pub const TASK_HELP: &str = "task help";

/// `/task add` points at the tool that adds a task.
pub const TASK_USE_CREATE: &str = "Use agent tool: TaskCreate";

/// `/task update` points at the tool that changes a task.
pub const TASK_USE_UPDATE: &str = "Use agent tool: TaskUpdate";

/// `/task get` points at the tool that shows a task.
pub const TASK_USE_GET: &str = "Use agent tool: TaskGet";

/// `/thinking` cannot set a level for this model.
pub const THINKING_UNSUPPORTED: &str = "[warn] Active model does not support configurable thinking";

/// `/undo` found no message of the user.
pub const UNDO_NO_USER_MESSAGE: &str = "[warn] No user message found to undo";

/// `/undo` found an empty conversation.
pub const NO_MESSAGES_TO_UNDO: &str = "[warn] No messages to undo";

/// `/compact` found an empty conversation.
pub const NO_MESSAGES_TO_COMPACT: &str = "[warn] No messages to compact";

/// `/undo help` ran.
pub const UNDO_HELP: &str = "undo: help";

/// `/name help` ran.
pub const NAME_HELP: &str = "name: help";

/// `/agent help` ran.
pub const AGENT_HELP: &str = "agent: help";

/// `/alog on` ran.
pub const ALOG_ON: &str = "alog: on";

/// `/alog off` ran.
pub const ALOG_OFF: &str = "alog: off";

/// `/alog delete` ran.
pub const ALOG_DELETED: &str = "alog: deleted";

/// `/alog export` ran.
pub const ALOG_EXPORTED: &str = "alog: exported";

/// `/bug-report` wrote the report.
pub const BUG_REPORT_GENERATED: &str = "bug-report: generated";

/// `/codeindex explain` does not know the symbol.
pub const CODEINDEX_EXPLAIN_NOT_FOUND: &str = "codeindex: explain (not found)";

/// `/codeindex path` found no path between the symbols.
pub const CODEINDEX_PATH_NONE: &str = "codeindex: path (no path)";

/// `/codeindex graph lang` failed.
pub const CODEINDEX_GRAPH_LANG_FAILED: &str = "codeindex: graph lang failed";

/// `/codeindex skillgen` failed.
pub const CODEINDEX_SKILLGEN_FAILED: &str = "codeindex: skillgen failed";

/// The code index is on, but that could not be saved.
pub const CODEINDEX_ON_UNSAVED: &str = "codeindex: on (unsaved)";

/// The code index is off, but that could not be saved.
pub const CODEINDEX_OFF_UNSAVED: &str = "codeindex: off (unsaved)";

/// `/config list` ran.
pub const CONFIG_LIST: &str = "config: list";

/// `/config save` ran.
pub const CONFIG_SAVED: &str = "config: saved";

/// `/config save` failed.
pub const CONFIG_SAVE_ERROR: &str = "config: save error";

/// A saved configuration was put back.
pub const CONFIG_RESTORED: &str = "config: restored";

/// `/connectors` ran.
pub const CONNECTORS: &str = "connectors";

/// `/plugins` ran.
pub const PLUGINS: &str = "plugins";

/// `/mcp` listed the servers.
pub const MCP: &str = "mcp";

/// `/mcp config` ran.
pub const MCP_CONFIG: &str = "mcp: config";

/// `/mcp help` ran.
pub const MCP_HELP: &str = "mcp: help";

/// `/reload` ran.
pub const RELOAD: &str = "reload";

/// `/help` ran.
pub const HELP: &str = "help";

/// `/cost` ran.
pub const COST_SUMMARY: &str = "cost summary";

/// `/cost` could not read what the session cost; its message says why.
pub const COST_FAILED: &str = "cost: failed";

/// `/cost refresh` showed the prices in use.
pub const COST_REFRESH: &str = "cost: price refresh";

/// `/cost refresh on` ran.
pub const COST_REFRESH_ON: &str = "cost: price refresh on";

/// `/cost refresh off` ran.
pub const COST_REFRESH_OFF: &str = "cost: price refresh off";

/// The switch of `/cost refresh` could not be saved; its message says why.
pub const COST_REFRESH_FAILED: &str = "cost: price refresh not saved";

/// `/cost` got an argument it does not have.
pub const COST_USAGE: &str = "cost: usage";

/// `/editlog show` ran.
pub const EDITLOG_SHOWN: &str = "editlog: shown";

/// `/editlog show` found an empty log.
pub const EDITLOG_EMPTY: &str = "editlog: empty";

/// `/editlog analyse` ran.
pub const EDITLOG_ANALYSED: &str = "editlog: analysed";

/// `/editlog analyse` found no failed edit.
pub const EDITLOG_NO_FAILURES: &str = "editlog: no failures";

/// `/gcf help` ran.
pub const GCF_HELP: &str = "gcf: help";

/// `/gcf show` ran.
pub const GCF_SHOW: &str = "gcf: show";

/// `/gcf` got a sub-command it does not have.
pub const GCF_USAGE: &str = "gcf: usage";

/// `/i18n help` ran.
pub const I18N_HELP: &str = "i18n: help";

/// `/i18n status` ran.
pub const I18N_STATUS: &str = "i18n: status";

/// `/inbox list` found no entry.
pub const INBOX_LIST_EMPTY: &str = "inbox: list empty";

/// `/inbox` was given an entry that does not exist.
pub const INBOX_NOT_FOUND: &str = "inbox: not found";

/// `/inbox` got a sub-command it does not have.
pub const INBOX_UNKNOWN: &str = "inbox: unknown";

/// `/init config` failed.
pub const INIT_CONFIG_ERROR: &str = "init config: error";

/// `/init` started.
pub const INIT_ANALYSING: &str = "init: analysing project...";

/// `/llmstats` ran.
pub const LLM_STATS: &str = "llm stats";

/// `/llmstats` found no figures.
pub const LLM_STATS_UNAVAILABLE: &str = "llm stats unavailable";

/// `/log clear` lacks what to clear.
pub const LOG_CLEAR_USAGE: &str = "log: clear usage";

/// `/osinfo help` ran.
pub const OSINFO_HELP: &str = "osinfo: help";

/// `/osinfo` got a sub-command it does not have.
pub const OSINFO_USAGE: &str = "osinfo: usage";

/// `/prompt` is putting the prompt together.
pub const PROMPT_RENDERING: &str = "[wait] prompt";

/// `/queue list` found an empty queue.
pub const QUEUE_LIST_EMPTY: &str = "queue: list empty";

/// `/router help` ran.
pub const ROUTER_HELP: &str = "router: help";

/// `/router reload` ran.
pub const ROUTER_RELOADED: &str = "router: reloaded";

/// `/router reload` found no configuration to read.
pub const ROUTER_RELOAD_FAILED: &str = "router: reload failed";

/// `/router reload` could not understand the configuration.
pub const ROUTER_RELOAD_PARSE_ERROR: &str = "router: reload parse error";

/// `/router reload` could not read the configuration.
pub const ROUTER_RELOAD_READ_ERROR: &str = "router: reload read error";

/// `/router weights` cannot change the weights.
pub const ROUTER_WEIGHTS_UNSUPPORTED: &str = "router: weights not supported";

/// `/router boundaries` cannot change the boundaries.
pub const ROUTER_BOUNDARIES_UNSUPPORTED: &str = "router: boundaries not supported";

/// `/scheduled help` ran.
pub const SCHEDULED_HELP: &str = "scheduled: help";

/// `/scheduled list` ran.
pub const SCHEDULED_LIST: &str = "scheduled: list";

/// `/scheduled list` found no job.
pub const SCHEDULED_LIST_EMPTY: &str = "scheduled: list empty";

/// `/scheduled log` ran.
pub const SCHEDULED_LOG: &str = "scheduled: log";

/// `/scheduled log` found no run.
pub const SCHEDULED_LOG_EMPTY: &str = "scheduled: log empty";

/// `/scheduled detail` ran.
pub const SCHEDULED_DETAIL: &str = "scheduled: detail";

/// `/scheduled` got a sub-command it does not have.
pub const SCHEDULED_UNKNOWN: &str = "scheduled: unknown";

/// `/scheduled add` made the job.
pub const SCHEDULED_ADDED: &str = "scheduled: added";

/// `/scheduled add` lacks its quoted prompt.
pub const SCHEDULED_ADD_NO_PROMPT: &str = "scheduled: add missing prompt";

/// `/scheduled add` lacks its agent.
pub const SCHEDULED_ADD_NO_AGENT: &str = "scheduled: add missing agent";

/// `/scheduled add` lacks its schedule.
pub const SCHEDULED_ADD_NO_SCHEDULE: &str = "scheduled: add missing schedule";

/// `/scheduled add` could not understand the schedule.
pub const SCHEDULED_ADD_PARSE_ERROR: &str = "scheduled: add parse error";

/// `/scheduled add` could not store the job.
pub const SCHEDULED_ADD_STORE_ERROR: &str = "scheduled: add store error";

/// `/scheduled remove` ran.
pub const SCHEDULED_REMOVED: &str = "scheduled: removed";

/// `/scheduled enable` ran.
pub const SCHEDULED_ENABLED: &str = "scheduled: enabled";

/// `/scheduled disable` ran.
pub const SCHEDULED_DISABLED: &str = "scheduled: disabled";

/// `/status` showed the earlier status lines.
pub const STATUS_HISTORY_SHOWN: &str = "status: history shown";

/// `/status clear` ran.
pub const STATUS_HISTORY_CLEARED: &str = "status: history cleared";

/// `/team blueprint` listed the blueprints.
pub const TEAM_BLUEPRINTS: &str = "team: blueprints";

/// `/triggers help` ran.
pub const TRIGGERS_HELP: &str = "triggers: help";

/// `/triggers list` ran.
pub const TRIGGERS_LIST: &str = "triggers: list";

/// `/triggers list` found no rule.
pub const TRIGGERS_LIST_EMPTY: &str = "triggers: list empty";

/// `/triggers` was given a rule that does not exist.
pub const TRIGGERS_NOT_FOUND: &str = "triggers: not found";

/// `/triggers remove` lacks its rule.
pub const TRIGGERS_REMOVE_USAGE: &str = "triggers: remove usage";

/// `/triggers remove` ran.
pub const TRIGGERS_REMOVED: &str = "triggers: removed";

/// `/triggers status` ran.
pub const TRIGGERS_STATUS: &str = "triggers: status";

/// `/triggers` got a sub-command it does not have.
pub const TRIGGERS_UNKNOWN: &str = "triggers: unknown";

/// `/websearch search` started.
pub const WEBSEARCH_SEARCHING: &str = "websearch: searching...";

/// `/websearch test` started.
pub const WEBSEARCH_TESTING: &str = "websearch: testing engines...";

/// `/yolo` got a sub-command it does not have.
pub const YOLO_USAGE: &str = "yolo: usage";

/// Ctrl+D was pressed without Ctrl+C before it.
pub const QUIT_NEEDS_CTRL_C: &str = "Press Ctrl+C first, then Ctrl+D to quit";

/// Ctrl+C was pressed, so Ctrl+D quits.
pub const QUIT_ARMED: &str = "Press Ctrl+D to quit (or use /quit or /exit)";

/// `/update` got a sub-command it does not have.
pub const UPDATE_UNKNOWN: &str = "update: unknown";

/// The GitHub sign-in finished.
pub const GITHUB_AUTHENTICATED: &str = "GitHub authenticated";

/// The GitHub sign-in failed.
pub const GITHUB_LOGIN_FAILED: &str = "GitHub login failed";

/// A command that needs a session ran without one.
pub const NO_SESSION: &str = "No active session";

/// `/mcp remove` lacks its server ID.
pub const MCP_REMOVE_USAGE: &str = "Usage: /mcp remove <id>";

/// `/mcp remove` answered.
pub const MCP_REMOVE: &str = "mcp: remove";

/// A prompt was sent before a model was chosen.
pub const NO_MODEL_FOR_PROMPT: &str = "[!] No model selected - use /model to choose";

/// `/bench run` found no model to use.
pub const BENCH_NEEDS_MODEL: &str = "[warn] /bench run requires a configured model - use /model";

/// `/bench run` ran while another run is active.
pub const BENCH_ALREADY_ACTIVE: &str = "[warn] A benchmark run is already active.";

/// `/bench help` ran.
pub const BENCH_HELP: &str = "bench help";

/// `/bench list` ran.
pub const BENCH_LIST: &str = "bench list";

/// `/bench status` ran.
pub const BENCH_STATUS: &str = "bench status";

/// A benchmark run finished.
pub const BENCH_DONE: &str = "bench: done";

/// A benchmark run took too long.
pub const BENCH_TIMED_OUT: &str = "bench: timed out";

/// `/redo` ran while the agent works.
pub const REDO_BUSY: &str = "[warn] Cannot redo while the agent is running";

/// `/undo` ran while the agent works.
pub const UNDO_BUSY: &str = "[warn] Cannot undo while the agent is running";

/// `/undo` ran while another session works in the same folder.
pub const UNDO_TREE_BUSY: &str =
    "[warn] Cannot undo while another session is running in this work tree";

/// `/redo` found no undone turn.
pub const NOTHING_TO_REDO: &str = "[warn] Nothing to redo";

/// `/redo help` ran.
pub const REDO_HELP: &str = "redo: help";

/// A `!` prompt has no command.
pub const EMPTY_SHELL_COMMAND: &str = "[warn] Empty shell command";

/// The router setup found no provider to route to.
pub const NO_CONCRETE_PROVIDERS: &str = "[warn] No concrete providers - configure one first";

/// The status line after a backend switch could not be persisted.
///
/// A `[warn]` line never expires, so the retry that saves clears this exact
/// message again (`App::clear_resolved_status`).
pub const BACKEND_NOT_SAVED: &str = "[warn] backend: switch not saved";

/// `/backend help` ran.
pub const BACKEND_HELP: &str = "backend: help";

/// The project fixes the backend.
pub const BACKEND_SET_BY_PROJECT: &str = "backend: set by the project";

/// The chosen backend cannot run.
pub const BACKEND_UNAVAILABLE: &str = "backend: unavailable";

/// There is no such backend.
pub const BACKEND_UNKNOWN: &str = "backend: unknown";

/// The agent works, so the input was refused.
pub const BUSY: &str = "busy - wait for the current turn to finish";

/// The graph build did not start.
pub const CODEINDEX_GRAPH_FAILED: &str = "codeindex: graph build failed";

/// The rebuild of the index did not start.
pub const CODEINDEX_REINDEX_FAILED: &str = "codeindex: reindex failed";

/// The session is compacted, then the prompt is sent.
pub const COMPACTING_BEFORE_SEND: &str = "compacting before send...";

/// The session is being compacted.
pub const COMPACTING: &str = "compacting...";

/// The context is being compressed.
pub const COMPRESSING_CONTEXT: &str = "compressing context...";

/// `/db help` ran.
pub const DB_HELP: &str = "db: help";

/// `/db` got arguments it cannot use.
pub const DB_USAGE: &str = "db: usage";

/// The agent was stopped.
pub const HALTED: &str = "halted - /resume to continue";

/// The agent is asked to stop.
pub const HALTING: &str = "halting agent...";

/// An entry of the prompt history was copied.
pub const HISTORY_COPIED: &str = "history: copied to clipboard";

/// No loop runs that could be paused or stopped.
pub const LOOP_NONE_RUNS: &str = "loop: none runs in this session";

/// The loop of the session is paused.
pub const LOOP_IS_PAUSED: &str = "loop: paused - /loop resume goes on with it";

/// The loop pauses after its step.
pub const LOOP_PAUSING: &str = "loop: pausing after the current step...";

/// The loop stops after its stage.
pub const LOOP_STOPPING: &str = "loop: stopping after the current stage...";

/// The paused loop was ended.
pub const LOOP_STOPPED: &str = "loop: stopped";

/// `/loop status` ran.
pub const LOOP_STATUS: &str = "loop: status";

/// The loop of the session belongs to another process.
pub const LOOP_RUNS_ELSEWHERE: &str = "loop: it runs in another codemason";

/// `/loop resume` found neither a paused loop nor one that ended without its goal.
pub const LOOP_NOTHING_TO_RESUME: &str = "loop: nothing to resume in this session";

/// `/loop resume` has to wait for the turn.
pub const LOOP_NEEDS_END_OF_TURN: &str = "loop: a turn runs - resume it afterwards";

/// `/loop stop` of a paused loop has to wait for the turn.
pub const LOOP_STOP_NEEDS_END_OF_TURN: &str = "loop: a turn runs - stop it afterwards";

/// The session has a loop already.
pub const LOOP_NOT_STARTED: &str = "loop: not started - this session has one already";

/// `/loop` found no model.
pub const LOOP_NEEDS_MODEL: &str = "loop: no model selected - use /model first";

/// `/loop` found no provider.
pub const LOOP_NEEDS_PROVIDER: &str = "loop: no provider configured - use /provider first";

/// The loop setup has no goal.
pub const LOOP_NEEDS_GOAL: &str = "loop: set a goal to start";

/// The loop setup shows the kept values.
pub const LOOP_SETUP_RESTORED: &str = "loop: setup restored";

/// The user kept the memory.
pub const MEMORY_DELETE_CANCELLED: &str = "memory delete cancelled";

/// `/new` will not write into a folder with files.
pub const NEW_FOLDER_NOT_EMPTY: &str = "new: directory not empty";

/// `/new` could not write the project.
pub const NEW_FAILED: &str = "new: emission failed";

/// `/new help` ran.
pub const NEW_HELP: &str = "new: help";

/// `/new` wrote the project.
pub const NEW_SCAFFOLDED: &str = "new: scaffolded";

/// `/new` got arguments it cannot use.
pub const NEW_USAGE: &str = "new: usage";

/// `/osinfo` ran.
pub const OSINFO_SHOWN: &str = "osinfo: show";

/// `/queue next` waits for the running turn.
pub const QUEUE_NEXT_DEFERRED: &str = "queue: next deferred";

/// The next queued entry waits for the compaction.
pub const QUEUE_NEXT_COMPACTING: &str = "queue: next deferred - compaction in progress";

/// `/queue next` sent the next entry.
pub const QUEUE_NEXT_DISPATCHED: &str = "queue: next dispatched";

/// The queue has no entry to run.
pub const QUEUE_NOTHING_TO_RUN: &str = "queue: nothing to run - the queue is empty";

/// `/research cluster` got a name it cannot use.
pub const RESEARCH_CLUSTER_INVALID_NAME: &str = "research: cluster invalid name";

/// `/research create` got a name that is taken.
pub const RESEARCH_NAME_EXISTS: &str = "research: create name exists";

/// `/research create` got a collection that does not exist.
pub const RESEARCH_UNKNOWN_COLLECTION: &str = "research: create unknown collection";

/// `/reverse` got a depth it does not have.
pub const REVERSE_INVALID_DEPTH: &str = "reverse: invalid depth";

/// `/reverse` got a repository it cannot read.
pub const REVERSE_INVALID_REPO: &str = "reverse: invalid repo";

/// `/reverse` found no GitLab token.
pub const REVERSE_NO_GITLAB_TOKEN: &str = "reverse: no gitlab token";

/// `/reverse` found no GitHub token.
pub const REVERSE_NO_TOKEN: &str = "reverse: no token";

/// `/reverse` got arguments it cannot use.
pub const REVERSE_USAGE: &str = "reverse: usage";

/// `/skill help` ran.
pub const SKILL_HELP: &str = "skill: help";

/// `/stats` ran.
pub const STATS: &str = "stats";

/// `/stats help` ran.
pub const STATS_HELP: &str = "stats: help";

/// `/stats` got arguments it cannot use.
pub const STATS_USAGE: &str = "stats: usage";

/// `/theme help` ran.
pub const THEME_HELP: &str = "theme: help";

/// `/theme` got a theme that does not exist.
pub const THEME_USAGE: &str = "theme: usage";

/// `/triggers add` got a rule it cannot use.
pub const TRIGGERS_ADD_REFUSED: &str = "triggers: add refused";

/// `/triggers add` stored the rule.
pub const TRIGGERS_ADDED: &str = "triggers: added";

/// `/websearch test` finished.
pub const WEBSEARCH_TESTED: &str = "websearch: engine test complete";

/// `/websearch search` finished.
pub const WEBSEARCH_SEARCHED: &str = "websearch: search complete";

/// Part of each refusal to push a protected branch.
pub const PROTECTED_BRANCH: &str = "is a protected branch";

/// Part of each refusal of a folder that no session may use.
pub const OUTSIDE_FOLDERS: &str =
    "is outside the launch directory and every `dirs.allowed_roots` entry";

/// `/project add` lacks its folder or URL.
pub const PROJECT_ADD_USAGE: &str = "usage: /project add <path-or-url>";

/// `/project rename` lacks its name.
pub const PROJECT_RENAME_USAGE: &str = "usage: /project rename <name>";

/// `/session new` got an argument too many.
pub const SESSION_NEW_USAGE: &str = "usage: /session new [path] [--project <name>] [--branch <branch>] (quote a value that contains spaces)";

/// `/session new` got two places to work in.
pub const SESSION_NEW_PATH_AND_PROJECT: &str =
    "give a path or --project, not both (quote a value that contains spaces)";

/// A quoted value has no closing quote.
pub const UNCLOSED_QUOTE: &str = "unclosed quote";

/// The session in use works, so it stays as it is.
pub const SESSION_BUSY: &str = "this session is running; press Esc to stop it first";

/// The named session works, so it stays as it is.
pub const OTHER_SESSION_BUSY: &str = "that session is running; stop it first";

/// An agent of the named session works, so it stays as it is.
pub const SESSION_AGENT_BUSY: &str =
    "a sub-agent or teammate of that session is still running; stop it first";

/// The title of the notice a refused delete raises.
///
/// A refused delete leaves the session exactly as it was, so the reason is put
/// where the answer was given: a status line alone is easy to miss when the
/// confirmation closes and nothing else on the screen changes.
pub const DELETE_REFUSED_TITLE: &str = " Cannot delete session ";

/// A turn of the session is still running, so the delete is refused.
pub const DELETE_TURN_BUSY: &str =
    "this session is still answering a turn; press Esc to stop it, then delete it";

/// A turn of the session was just sent and has not started yet, so the delete
/// is refused.
///
/// `cancel_flag` is set the moment a turn is dispatched, and `is_processing`
/// only moves when `MessageStart` arrives. A session in that window is working
/// even though nothing looks like it is, and the turn will write to the
/// transcript the delete would remove.
pub const DELETE_DISPATCHING: &str = "this session has a turn that was just sent and has not \
                                     started yet; press Esc to stop it, then delete it";

/// The session is compacting its history, so the delete is refused.
pub const DELETE_COMPACTING: &str =
    "this session is still compacting its history; wait for it to finish, then delete it";

/// A message the session has queued is parked behind its compaction.
pub const DELETE_SEND_QUEUED: &str = "this session has a message waiting behind its \
                                      compaction; wait for it to finish, then delete it";

/// The run `task` of the session is still `status`, so the delete is refused.
///
/// A `suspended` run counts: it is paused, not finished, and it can be resumed
/// into the session that the delete would remove. The reason names the run and
/// the state it is in, because "that session is running" is simply not true of
/// a session whose only work is a run that was parked long ago - and a refusal
/// nobody can act on is a refusal that reads as nothing having happened.
#[must_use]
pub fn delete_run_busy(task: &str, status: &str) -> String {
    format!("the run {task} of this session is still {status}; stop it, then delete it")
}

/// How to get past [`DELETE_TURN_BUSY`].
pub const DELETE_TURN_BUSY_HELP: &str = "Stop the turn first: open the session, or bring its \
     window forward, and press Esc - the stop control beside the prompt does the same. The \
     session stops counting as working when the turn ends; delete it then.";

/// How to get past [`DELETE_COMPACTING`].
pub const DELETE_COMPACTING_HELP: &str = "A compaction writes the session's own history back \
     when it finishes, so deleting now would leave that history behind. Leave the session open \
     and wait until it says the compaction is done, then delete it again.";

/// How to get past [`DELETE_SEND_QUEUED`].
pub const DELETE_SEND_QUEUED_HELP: &str = "The message queued behind the compaction is sent when \
     the compaction ends, and it starts a turn. Wait for the compaction to finish, stop that turn \
     if it starts, then delete the session.";

/// How to get past the refusal [`delete_run_busy`] words.
pub const DELETE_RUN_BUSY_HELP: &str = "End the run first: run `/cancel <task>` with the id named \
     above, or use the trash control on that run's row in the Sessions list. A paused run is \
     suspended, not finished, so it keeps the session until it is ended; the run's row leaves \
     the list once it has stopped, and the delete then goes through.";

/// How to get past a refused delete when a sub-session's own turn blocks it and
/// no run of the tree is known.
///
/// A turn belongs to that sub-session's view, so it is stopped where the
/// sub-session is: `/cancel` ends a task and the run's row ends a run, and
/// neither is what is holding this delete.
pub const DELETE_CHILD_TURN_HELP: &str = "Open that sub-session from its row in the Sessions \
     list and press Esc to stop its turn, then delete this session. `/cancel` ends a task, not a \
     turn, so it does not stop this one.";

/// How to get past [`SESSION_AGENT_BUSY`] when a delete is refused and the run
/// behind it cannot be named.
pub const DELETE_CHILD_BUSY_HELP: &str = "End the sub-agent or teammate first: run `/cancel \
     <task>` with its id, or use the trash control on its row in the Sessions list. Then delete \
     the session.";

/// The sub-session `session` of the session being deleted still works.
///
/// Named rather than called "a sub-agent": a tree can hold several, and the
/// one that has to be stopped is the one this names.
#[must_use]
pub fn delete_child_busy(session: &str) -> String {
    format!("the sub-session {session} of this session is still running; stop it, then delete it")
}

/// The named session works, so it is not reset.
pub const SESSION_RESET_BUSY: &str =
    "that session is still working; wait for it to finish, or stop it, before resetting";

/// The session watches no request.
pub const AUTOFIX_NOT_BOUND: &str = "autofix: nothing to remove (not bound)";

/// The session watches another request by now.
pub const AUTOFIX_BINDING_CHANGED: &str = "autofix: nothing to remove (the binding changed)";

/// A loop ended, and its changes can be undone.
pub const LOOP_ROLLBACK_OFFER: &str =
    "loop ended - Enter: roll back to pre-loop snapshot, Esc: keep changes";

/// The rebuild of the index or graph failed.
pub const CODEINDEX_TASK_FAILED: &str = "[warn] codeindex: background task failed";

/// The changes of the loop were undone.
pub const ROLLBACK_COMPLETE: &str = "rollback complete";

/// No snapshot of the time before the loop was found.
pub const ROLLBACK_NOTHING: &str = "rollback: nothing to restore";

/// The `/spec govcreate` run is asked to stop.
pub const SPEC_GOVCREATE_CANCELLING: &str = "spec govcreate: cancelling...";

/// The code for the sign-in was copied.
pub const DEVICE_CODE_COPIED: &str = "[ok] Device code copied to clipboard";

/// Where the prompt of a failed compaction is.
pub const PROMPT_RETURNED: &str = "your prompt is back in the input";

/// The session has nothing that can start an agent.
pub const AGENTS_UNAVAILABLE: &str = "sub-agent manager unavailable in this session";

/// The chosen model cannot chat.
pub const CHAT_MODEL_NEEDED: &str = "Selected model is not available for chat/completions; use /model and pick a non-Codex chat model";

/// The status line when the chosen theme could not be saved as the startup
/// theme.
///
/// A `[warn]` line never expires, so the switch that saves clears this exact
/// message again (`App::clear_resolved_status`).
pub const THEME_NOT_SAVED: &str = "[warn] theme: ";

/// The status line when the edited theme could not be written.
///
/// A `[warn]` line never expires, so the save that finally succeeds clears
/// this exact message again (`App::clear_resolved_status`).
pub const THEME_EDIT_NOT_SAVED: &str = "[warn] theme not saved: ";

/// The status line when a built-in theme could not be reset.
///
/// Cleared by the reset that finally succeeds, like [`THEME_EDIT_NOT_SAVED`].
pub const THEME_EDIT_NOT_RESET: &str = "[warn] theme not reset: ";

/// The status line when the reset deleted the file but another one still
/// replaces the theme.
///
/// Cleared by the reset that finally leaves nothing replacing it - the user
/// removes the second file and presses reset again - like
/// [`THEME_EDIT_NOT_RESET`].
pub const THEME_EDIT_STILL_REPLACED: &str = "[warn] theme reset: ";

/// The status line asking for a second Esc to discard unsaved edits.
///
/// Not a warning, but it describes an editor that is now open with edits, so
/// the save that closes the editor clears it as well.
pub const THEME_EDIT_UNSAVED: &str = "unsaved theme edits: press Esc again to discard them";

/// "enabled" or "disabled".
const fn on_off(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

/// How `/yolo` names the setting.
const fn yolo_label(enabled: bool) -> &'static str {
    if enabled {
        "ENABLED [warn]"
    } else {
        "disabled"
    }
}

/// YOLO mode was switched with its key.
#[must_use]
pub fn yolo_mode(enabled: bool) -> String {
    format!("YOLO mode {}", on_off(enabled))
}

/// The edit log was switched with its key.
#[must_use]
pub fn edit_log(enabled: bool) -> String {
    format!("Edit log {}", on_off(enabled))
}

/// GCF encoding was switched with its key.
#[must_use]
pub fn gcf_encoding(enabled: bool) -> String {
    format!("GCF encoding {}", on_off(enabled))
}

/// `/db prune` deleted `deleted` messages.
#[must_use]
pub fn db_pruned(deleted: impl std::fmt::Display) -> String {
    format!("db: pruned {deleted}")
}

/// `/compact prune` deleted `deleted` summaries.
#[must_use]
pub fn compact_pruned(deleted: impl std::fmt::Display) -> String {
    format!("compact: pruned {deleted}")
}

/// The properties of a project were saved; `backend` and `model` are the labels
/// of the saved choices.
#[must_use]
pub fn project_saved(project: &str, backend: &str, model: &str) -> String {
    format!("{project}: backend {backend}, model {model}")
}

/// An action on the research item `name` was refused, because the item is in
/// another project than the window's.
#[must_use]
pub fn research_elsewhere(name: &str) -> String {
    format!("research: '{name}' {RESEARCH_ELSEWHERE}; open that project to do this")
}

/// The folder `dir` could not be opened for `reason`.
#[must_use]
pub fn cannot_open_folder(dir: &std::path::Path, reason: &str) -> String {
    format!("Could not open the folder {}: {reason}", dir.display())
}

/// `/review` ran; `shown` is its sub-command, or "request" without one.
#[must_use]
pub fn review(shown: &str) -> String {
    format!("{REVIEW_PREFIX}{shown}")
}

/// A message went to the teammate `name`.
#[must_use]
pub fn message_sent(name: &str) -> String {
    format!("message sent to {name}")
}

/// Auto-fix was switched on for the request `label`. `note` is empty, or a
/// sentence that begins with a space.
#[must_use]
pub fn autofix_on(label: &str, note: &str) -> String {
    format!("Auto-fix on for {label}.{note}")
}

/// Auto-merge was switched on for the request `label`. `note` is as for
/// [`autofix_on`].
#[must_use]
pub fn automerge_on(label: &str, note: &str) -> String {
    format!(
        "Auto-merge on for {label}: it is merged once checks are green, it has no \
         conflicts and every review thread is resolved.{note}"
    )
}

/// A hook of `tool` warned with `reason`.
#[must_use]
pub fn hook_warning(tool: &str, reason: &str) -> String {
    format!("hook warning: {tool} - {reason}")
}

/// A hook flagged the result of `tool`.
#[must_use]
pub fn tool_flagged(tool: &str) -> String {
    format!("[warn] {tool} flagged")
}

/// A prompt could not be sent to an agent for `reason`.
#[must_use]
pub fn agent_prompt_failed(reason: impl std::fmt::Display) -> String {
    format!("[error] {reason}")
}

/// The team leader `name` is starting and takes no prompt yet.
#[must_use]
pub fn leader_still_starting(name: &str) -> String {
    format!("[warn] {name} is still starting; send again in a moment")
}

/// A prompt went to the agent `name`.
#[must_use]
pub fn sent_to(name: &str) -> String {
    format!("sent to {name}")
}

/// The report of the research item `name` is open.
#[must_use]
pub fn research_viewing(name: &str) -> String {
    format!("research: viewing {name}")
}

/// `/research list` runs; `all` includes the archived items.
#[must_use]
pub fn research_listing(all: bool) -> String {
    let archived = if all { " (including archived)" } else { "" };
    format!("research: listing items{archived}...")
}

/// The research item `name` is being opened.
#[must_use]
pub fn research_opening(name: &str) -> String {
    format!("research: opening '{name}'...")
}

/// `/research show` runs for the item `name`.
#[must_use]
pub fn research_showing(name: &str) -> String {
    format!("research: showing '{name}'...")
}

/// The research item `name` is being archived.
#[must_use]
pub fn research_archiving(name: &str) -> String {
    format!("research: archiving '{name}'...")
}

/// A `/spec` command failed for `reason`.
#[must_use]
pub fn spec_failed(reason: impl std::fmt::Display) -> String {
    format!("spec: {reason}")
}

/// `/spec` `command` was used with missing arguments.
#[must_use]
pub fn spec_usage(command: &str) -> String {
    format!("Usage: /spec {command} - try /spec help")
}

/// `id` cannot be the ID of a spec.
#[must_use]
pub fn spec_invalid_id(id: &str) -> String {
    format!("spec: invalid spec ID: {id}")
}

/// Why the spec `id` cannot be used, for [`spec_failed`]: `dir` does not exist.
#[must_use]
pub fn spec_missing(id: &str, dir: &std::path::Path) -> String {
    format!("spec `{id}` not found at {}", dir.display())
}

/// Why a spec cannot be used, for [`spec_failed`]: its file `path` is empty.
#[must_use]
pub fn spec_md_empty(path: &std::path::Path) -> String {
    format!("SPEC.md is empty: {}", path.display())
}

/// `/spec jtbd` was refused, because the spec `id` has the file already.
#[must_use]
pub fn spec_jtbd_exists(id: &str) -> String {
    format!("spec jtbd: {id} already has JTBD.md")
}

/// `/spec` was given an `agent` that does not exist.
#[must_use]
pub fn spec_agent_not_found(agent: &str) -> String {
    format!("spec: agent '{agent}' not found")
}

/// `action` was refused, because a turn is running.
#[must_use]
pub fn spec_deferred(action: &str) -> String {
    format!("spec: {action} deferred")
}

/// `/spec list` found `count` specs.
#[must_use]
pub fn specs_listed(count: impl std::fmt::Display) -> String {
    format!("spec: {count} spec(s) listed")
}

/// Task number `task` of `total` of the spec `id` runs.
#[must_use]
pub fn spec_implementing(
    id: &str,
    task: impl std::fmt::Display,
    total: impl std::fmt::Display,
) -> String {
    format!("spec: implementing {id} - task {task}/{total}")
}

/// The tasks `first` to `last` of `total` of the spec `id` run together.
#[must_use]
pub fn spec_implementing_parallel(
    id: &str,
    first: impl std::fmt::Display,
    last: impl std::fmt::Display,
    total: impl std::fmt::Display,
) -> String {
    format!("spec: implementing {id} - tasks {first}-{last}/{total} in parallel")
}

/// The start of the line of a paused `/spec impl` run, before the cause. `open` are the
/// tasks it waits at, if any.
#[must_use]
pub fn spec_run_paused(open: &[&str]) -> String {
    if open.is_empty() {
        "[warn] Paused: ".to_string()
    } else {
        format!("[warn] Paused at **{}**: ", open.join(", "))
    }
}

/// Why a `/spec impl` run is paused: its turn failed. The error is above the line.
pub const SPEC_RUN_TURN_FAILED: &str = "the turn failed";

/// In place of the line of a paused `/spec impl` run, when the turn has ended well
/// after the error that is above the line.
pub const SPEC_RUN_SURVIVED: &str = "The turn went on after the error, and so does the run.";

/// Why a `/spec impl` run is paused: `cause` cut its turn off.
#[must_use]
pub const fn spec_run_cut_off(cause: CutOff) -> &'static str {
    match cause {
        CutOff::StepLimit => "the turn reached its limit of steps",
        CutOff::ReplyLength => "the reply was cut off",
        CutOff::ContextWindow => "the model's context window is full",
        CutOff::Blocked => "the reply was blocked or refused",
    }
}

/// A paused `/spec impl` run ends at its blocked `task`, in place of
/// [`SPEC_RUN_GOES_ON`].
#[must_use]
pub fn spec_run_stops_at(task: &str) -> String {
    format!("**{task}** is marked as blocked, so the run stops after your next prompt.")
}

/// Every task of the spec `id` is done.
#[must_use]
pub fn spec_implemented(id: &str) -> String {
    format!("spec: {id} implemented")
}

/// The tasks of the spec `id` are done, but its status could not be set.
#[must_use]
pub fn spec_status_update_failed(id: &str) -> String {
    format!("spec: {id} status update failed")
}

/// `/spec` has no sub-command `command`.
#[must_use]
pub fn spec_unknown_command(command: &str) -> String {
    format!("Unknown /spec subcommand: {command}. Try /spec help")
}

/// Why `/spec list` failed: `flag` came without its value.
#[must_use]
pub fn spec_flag_needs_value(flag: &str) -> String {
    format!("{flag} needs a value")
}

/// Why `/spec list` failed: it has no option `argument`.
#[must_use]
pub fn spec_unknown_argument(argument: &str) -> String {
    format!("unknown argument '{argument}'")
}

/// Why `/spec task` failed: a task cannot have this `status`.
#[must_use]
pub fn spec_unknown_task_status(status: &str) -> String {
    format!("unknown task status '{status}'")
}

/// Why `/spec task` failed: the spec `id` has no `task`.
#[must_use]
pub fn spec_task_not_found(task: &str, id: &str) -> String {
    format!("task {task} not found in {id}")
}

/// The spec `id` is the active one.
#[must_use]
pub fn spec_activated(id: &str) -> String {
    format!("spec: {id} activated")
}

/// The folder of the spec `id` was deleted.
#[must_use]
pub fn spec_deleted(id: &str) -> String {
    format!("spec: deleted specs/{id}")
}

/// `/spec impl` found no spec `id`.
#[must_use]
pub fn spec_not_found(id: &str) -> String {
    format!("spec: spec {id} not found")
}

/// `/spec impl` was refused, because the spec `id` has this `status` already.
#[must_use]
pub fn spec_already(id: &str, status: &str) -> String {
    format!("spec: {id} is {status}")
}

/// `/spec impl` was refused, because `count` checklist items of `id` are open.
#[must_use]
pub fn spec_waits_for_checklists(id: &str, count: usize) -> String {
    format!("spec: {id} waits for {count} checklist item(s)")
}

/// `/spec impl --dry-run` ran for the spec `id`.
#[must_use]
pub fn spec_dry_run_complete(id: &str) -> String {
    format!("spec: {id} dry-run complete")
}

/// The plan of the spec `id` has no text.
#[must_use]
pub fn spec_plan_empty(id: &str) -> String {
    format!("spec: PLAN.md is empty for {id}")
}

/// The plan of the spec `id` has no task table.
#[must_use]
pub fn spec_no_tasks(id: &str) -> String {
    format!("spec: no tasks found in PLAN.md for {id}")
}

/// `/spec tasks` wrote `count` tasks of the spec `id`.
#[must_use]
pub fn spec_tasks_written(id: &str, count: impl std::fmt::Display) -> String {
    format!("spec: wrote specs/{id}/TASKS.md ({count} tasks)")
}

/// As [`spec_tasks_written`], when the plan had its own quickstart.
#[must_use]
pub fn spec_tasks_written_quickstart_kept(id: &str, count: impl std::fmt::Display) -> String {
    format!(
        "{}; kept the plan's quickstart.md",
        spec_tasks_written(id, count)
    )
}

/// `/spec analyze` found `findings` problems in the spec `id`.
#[must_use]
pub fn spec_analysed(id: &str, findings: usize) -> String {
    format!("spec: {id} analysed, {findings} finding(s)")
}

/// The agent compares the spec `id` with the code.
#[must_use]
pub fn spec_converging(id: &str) -> String {
    format!("spec: converging {id}")
}

/// The agent writes a checklist for the spec `id`.
#[must_use]
pub fn spec_writing_checklist(id: &str) -> String {
    format!("spec: writing checklist for {id}")
}

/// The team `name` was created.
#[must_use]
pub fn team_created(name: &str) -> String {
    format!("team: {name}")
}

/// `/team show` ran for the team `name`.
#[must_use]
pub fn team_show(name: &str) -> String {
    format!("team: show {name}")
}

/// A team could not be read for `reason`.
#[must_use]
pub fn team_load_failed(reason: impl std::fmt::Display) -> String {
    format!("{TEAM_LOAD_FAILED}: {reason}")
}

/// The team `name` was not deleted; `refusal` says why.
#[must_use]
pub fn team_delete_refused(name: &str, refusal: &str) -> String {
    format!("team delete {name}: {refusal}")
}

/// `/team cleanup` was refused, because `count` teammates are active.
#[must_use]
pub fn team_members_active(count: usize) -> String {
    format!("{count} teammate(s) still active - shut them down first")
}

/// `/team` has no sub-command `command`.
#[must_use]
pub fn team_unknown_command(command: &str) -> String {
    format!(
        "Unknown /team subcommand '{command}'. Usage: /team [help|status|show|create|close|delete|\
         message|tasks|clear|cleanup|focus|approve|reject|test]"
    )
}

/// The team has no teammate `name`.
#[must_use]
pub fn teammate_not_found(name: &str) -> String {
    format!("Teammate '{name}' not found")
}

/// The teammate `name` has the focus.
#[must_use]
pub fn team_focused(name: &str) -> String {
    format!("team: focused -> {name}")
}

/// `/team focus` failed for `reason`.
#[must_use]
pub fn team_focus_failed(reason: &str) -> String {
    format!("team focus: {reason}")
}

/// Why the focus did not move, for [`team_focus_failed`]: no name holds `name`.
#[must_use]
pub fn no_teammate_matching(name: &str) -> String {
    format!("No teammate matching '{name}'")
}

/// Why the focus did not move, for [`team_focus_failed`]: all of `names` match.
#[must_use]
pub fn ambiguous_teammate(names: &[&str]) -> String {
    format!("Ambiguous: matches {}", names.join(", "))
}

/// A team could not be created for `reason`.
#[must_use]
pub fn team_create_failed(reason: impl std::fmt::Display) -> String {
    format!("{TEAM_CREATE_FAILED}: {reason}")
}

/// Why a team could not be created, for [`team_create_failed`].
#[must_use]
pub fn blueprint_not_installed(blueprint: &str) -> String {
    format!("blueprint '{blueprint}' is not installed")
}

/// A message to a teammate could not be sent for `reason`.
#[must_use]
pub fn message_send_failed(reason: impl std::fmt::Display) -> String {
    format!("{MESSAGE_SEND_FAILED}: {reason}")
}

/// An inbox entry was marked with `status`.
#[must_use]
pub fn inbox_marked(status: &str) -> String {
    format!("inbox: {status}")
}

/// The command that marks an inbox entry with `status` lacks the entry.
#[must_use]
pub fn inbox_usage(status: &str) -> String {
    format!("inbox: {status} usage")
}

/// `/queue list` ran; `entries` is the count with its noun.
#[must_use]
pub fn queue_listed(entries: &str) -> String {
    format!("queue: {entries}")
}

/// No task has an ID that begins with `prefix`.
#[must_use]
pub fn no_task_matching(prefix: &str) -> String {
    format!("No task matching '{prefix}'")
}

/// The local service `service` did not start.
#[must_use]
pub fn service_not_started(service: &str) -> String {
    format!("{service} {SERVICE_NOT_STARTED}")
}

/// `/codeindex show` ran without an index; `enabled` is the setting.
#[must_use]
pub fn codeindex_state(enabled: bool) -> String {
    format!("codeindex: {}", on_off(enabled))
}

/// `/codeindex show` ran for an index of `files`, `symbols` and search `docs`.
#[must_use]
pub fn codeindex_shown(
    files: impl std::fmt::Display,
    symbols: impl std::fmt::Display,
    docs: impl std::fmt::Display,
) -> String {
    format!("codeindex: {files} files, {symbols} symbols, {docs} FTS docs")
}

/// `/codeindex lang` listed `count` languages.
#[must_use]
pub fn codeindex_languages(count: usize) -> String {
    format!("codeindex: {count} languages supported")
}

/// `/codeindex graph lang` started for the language `lang`.
#[must_use]
pub fn codeindex_building_graph_for(lang: &str) -> String {
    format!("[wait] codeindex: building graph ({lang})...")
}

/// `/codeindex rebuild` put `docs` documents into the search index.
#[must_use]
pub fn codeindex_fts_rebuilt(docs: impl std::fmt::Display) -> String {
    format!("codeindex: FTS rebuilt ({docs} docs)")
}

/// `/codeindex skillgen` wrote `files` files.
#[must_use]
pub fn codeindex_skillgen(files: impl std::fmt::Display) -> String {
    format!("codeindex: skillgen ({files} files)")
}

/// `/router test` put the prompt into `tier`.
#[must_use]
pub fn router_tested(tier: impl std::fmt::Display) -> String {
    format!("router: test -> {tier}")
}

/// `/mouse` or `/mouse on` ran; `enabled` is the setting.
#[must_use]
pub fn mouse_state(enabled: bool) -> String {
    format!("mouse: {}", on_off(enabled))
}

/// `/editlog status` ran; `on` is the setting.
#[must_use]
pub fn editlog_state(on: bool) -> String {
    format!("editlog: {}", if on { "on" } else { "off" })
}

/// The security analyser was switched `on` or off.
#[must_use]
pub fn security_state(on: bool) -> String {
    format!("security: {}", if on { "on" } else { "off" })
}

/// The role mode `label` is active.
#[must_use]
pub fn mode_set(icon: &str, label: &str) -> String {
    format!("{icon} mode: {label}")
}

/// `/prompt list` listed `count` agents.
#[must_use]
pub fn prompt_listed(count: usize) -> String {
    format!("prompt: list ({count} agents)")
}

/// `/prompt` has no sub-command `command`.
#[must_use]
pub fn prompt_unknown_subcommand(command: &str) -> String {
    format!("prompt: unknown subcommand `{command}`")
}

/// There is no blueprint `name`.
#[must_use]
pub fn blueprint_not_found(name: &str) -> String {
    format!("Blueprint '{name}' not found")
}

/// There is no template `name`.
#[must_use]
pub fn template_not_found(name: &str) -> String {
    format!("template: '{name}' not found")
}

/// `/spawn` was given an `agent` that does not exist.
#[must_use]
pub fn spawn_unknown_agent(agent: &str) -> String {
    format!("spawn: unknown agent '{agent}'")
}

/// `/codeindex godnodes` listed `count` symbols.
#[must_use]
pub fn codeindex_godnodes(count: usize) -> String {
    format!("codeindex: godnodes ({count} symbols)")
}

/// `/codeindex communities` found `count` communities.
#[must_use]
pub fn codeindex_communities(count: usize) -> String {
    format!("codeindex: communities ({count} found)")
}

/// A task list with `count` tasks is shown.
#[must_use]
pub fn tasks_listed(count: usize) -> String {
    format!("{count} task(s)")
}

/// `/mcp` `command` lacks its server.
#[must_use]
pub fn mcp_server_usage(command: &str) -> String {
    format!("Usage: /mcp {command} <id>")
}

/// `/yolo` ran; `enabled` is the setting.
#[must_use]
pub fn yolo_state(enabled: bool) -> String {
    format!("YOLO mode {}", yolo_label(enabled))
}

/// `/yolo` could not save its setting, for `reason`.
#[must_use]
pub fn yolo_persist_failed(reason: impl std::fmt::Display) -> String {
    format!("[warn] failed to persist YOLO mode: {reason}")
}

/// `/blueprints` showed the blueprint `name`.
#[must_use]
pub fn blueprint_shown(name: &str) -> String {
    format!("blueprints: {name}")
}

/// `/team blueprint` showed the blueprint `name`.
#[must_use]
pub fn team_blueprint_shown(name: &str) -> String {
    format!("team: blueprint {name}")
}

/// `/team delete` failed for `reason`.
#[must_use]
pub fn team_delete_failed(reason: impl std::fmt::Display) -> String {
    format!("Failed to delete team: {reason}")
}

/// `/team cleanup` failed for `reason`.
#[must_use]
pub fn team_cleanup_failed(reason: impl std::fmt::Display) -> String {
    format!("team cleanup failed: {reason}")
}

/// `/team forcecleanup` failed for `reason`.
#[must_use]
pub fn team_force_cleanup_failed(reason: impl std::fmt::Display) -> String {
    format!("Failed to force cleanup team: {reason}")
}

/// `/thinking` set `level`.
#[must_use]
pub fn thinking_set(level: &str) -> String {
    format!("thinking: {level}")
}

/// `/gcf on` or `/gcf off`, the `command`, ran and was saved.
#[must_use]
pub fn gcf_switched(command: &str) -> String {
    format!("gcf: {command}")
}

/// Translation was switched `on` or off.
#[must_use]
pub fn i18n_state(on: bool) -> String {
    format!("i18n: {}", if on { "on" } else { "off" })
}

/// `/i18n list` found `count` catalogs.
#[must_use]
pub fn i18n_catalogs(count: usize) -> String {
    format!("i18n: {count} catalog(s)")
}

/// `/log clear` emptied the `log`.
#[must_use]
pub fn log_cleared(log: &str) -> String {
    format!("log: {log} cleared")
}

/// `/scheduled` `command` was used with missing arguments.
#[must_use]
pub fn scheduled_usage(command: &str) -> String {
    format!("scheduled: {command} usage")
}

/// `/scheduled` `command` was not carried out.
#[must_use]
pub fn scheduled_refused(command: &str) -> String {
    format!("scheduled: {command} refused")
}

/// `/scheduled run` started the job `id`.
#[must_use]
pub fn scheduled_run(id: &str) -> String {
    format!("scheduled: run {id}")
}

/// `/triggers` `command` lacks its rule.
#[must_use]
pub fn triggers_usage(command: &str) -> String {
    format!("triggers: {command} usage")
}

/// `/triggers enable` or `/triggers disable` ran.
#[must_use]
pub fn triggers_switched(enabled: bool) -> String {
    format!("triggers: {}", on_off(enabled))
}

/// The `task` of `agent` was asked to stop.
#[must_use]
pub fn cancel_requested(task: &str, agent: &str) -> String {
    format!("Cancellation requested for {task} ({agent})")
}

/// There is no slash command `command`.
#[must_use]
pub fn unknown_command(command: &str) -> String {
    format!("Unknown command: /{command}")
}

/// There is no `agent`; `available` names the ones there are.
#[must_use]
pub fn unknown_agent(agent: &str, available: &str) -> String {
    format!("Unknown agent '{agent}'. Available: {available}")
}

/// `/browse_refresh` found `files` files.
#[must_use]
pub fn browse_refreshed(files: usize) -> String {
    format!("browse index refreshed ({files})")
}

/// `/undo` `removed` messages; `files` tells what became of the files.
#[must_use]
pub fn undone(removed: usize, files: &str) -> String {
    format!("Undid last turn (removed {removed} message(s){files}); /redo restores it")
}

/// There is no skill `name`.
#[must_use]
pub fn skill_not_found(name: &str) -> String {
    format!("skill: '{name}' not found")
}

/// `/spawn` is starting `agent`.
#[must_use]
pub fn spawn_launching(agent: impl std::fmt::Display) -> String {
    format!("[wait] spawn: launching {agent} ...")
}

/// The `task` that `/spawn` started runs.
#[must_use]
pub fn spawn_running(task: &str) -> String {
    format!("spawn: detached task {task} running")
}

/// `/reverse` is reading `repo` from `provider`.
#[must_use]
pub fn reverse_fetching(provider: &str, repo: &str) -> String {
    format!("[wait] reverse: {provider}: {repo}...")
}

/// `/skill` or `/skills`, the `command`, listed the skills.
#[must_use]
pub fn skills_listed(command: &str) -> String {
    command.to_string()
}

/// `/prompt` showed the prompt of `agent` in `mode`, with its `tools`.
#[must_use]
pub fn prompt_shown(agent: &str, mode: &str, tools: Option<usize>) -> String {
    let tools = tools.map_or_else(|| "no".to_string(), |count| count.to_string());
    format!("prompt: {agent} ({mode}, {tools} tools)")
}

/// More than one task has an ID that begins with `prefix`.
#[must_use]
pub fn ambiguous_task(prefix: &str) -> String {
    format!("Ambiguous task prefix '{prefix}'")
}

/// `task` cannot be cancelled: it ended with `status`.
#[must_use]
pub fn task_already(task: &str, status: impl std::fmt::Display) -> String {
    format!("Task {task} is already {status}")
}

/// A message came too late for `agent`.
#[must_use]
pub fn agent_finished(agent: &str) -> String {
    format!("[warn] {agent} has finished; the message was not sent")
}

/// `/bench` could not run, for `reason`.
#[must_use]
pub fn bench_refused(reason: impl std::fmt::Display) -> String {
    format!("[warn] {reason}")
}

/// `/autofix` answered with `shown`: the sub-command, or the reason it failed.
#[must_use]
pub fn autofix(shown: impl std::fmt::Display) -> String {
    format!("autofix: {shown}")
}

/// The graph has `edges` edges.
#[must_use]
pub fn codeindex_graph_built(edges: impl std::fmt::Display) -> String {
    format!("codeindex: graph built ({edges} edges)")
}

/// The agent failed with `summary`.
#[must_use]
pub fn agent_error(summary: impl std::fmt::Display) -> String {
    format!("error: {summary}")
}

/// The skill `name` is starting.
#[must_use]
pub fn skill_invoking(name: &str) -> String {
    format!("invoking skill /{name}...")
}

/// The memory `id` was deleted.
#[must_use]
pub fn memory_deleted(id: i64) -> String {
    format!("memory #{id} deleted")
}

/// The memory `id` is gone.
#[must_use]
pub fn memory_not_found(id: i64) -> String {
    format!("memory #{id} not found")
}

/// The plugin command `command` runs.
#[must_use]
pub fn plugin_command(command: &str) -> String {
    format!("plugin command /{command}")
}

/// The plugin command `command` needs a plugin host.
#[must_use]
pub fn plugin_command_needs_host(command: &str) -> String {
    format!("{} requires the plugin host", plugin_command(command))
}

/// The user command `command` runs.
#[must_use]
pub fn user_command(command: &str) -> String {
    format!("user command /{command}")
}

/// The research `name` runs already.
#[must_use]
pub fn research_already_running(name: &str) -> String {
    format!("research: '{name}' is already running")
}

/// The research `name` runs, so it stays where it is.
#[must_use]
pub fn research_not_moved(name: &str) -> String {
    format!("research: '{name}' is running; not moved")
}

/// `/research cluster` left `name` alone, for `reason`.
#[must_use]
pub fn research_cluster_refused(name: &str, reason: &str) -> String {
    format!("research: cluster '{name}' {reason}")
}

/// The security check gave `verdict` for a call of `tool`.
#[must_use]
pub fn security_verdict(verdict: &str, tool: &str) -> String {
    format!("security: {verdict} {tool}")
}

/// `/verbosity` answered with `shown`: the level, or the reason it was refused.
#[must_use]
pub fn verbosity(shown: impl std::fmt::Display) -> String {
    format!("verbosity: {shown}")
}

/// The compaction failed for `reason`.
#[must_use]
pub fn compact_failed(reason: impl std::fmt::Display) -> String {
    format!("[warn] compact failed: {reason}")
}

/// An action on a row of the agent list failed for `reason`.
#[must_use]
pub fn agent_action_failed(reason: impl std::fmt::Display) -> String {
    format!("[error] {reason}")
}

/// The request `label` is no longer watched.
#[must_use]
pub fn autofix_removed(label: &str) -> String {
    autofix(format!("removed {label}"))
}

/// The queued check was not started, for `reason`.
#[must_use]
pub fn check_it_dropped(reason: &str) -> String {
    format!("[warn] check it: the queued instruction was dropped - {reason}")
}

/// The session is gone, but not its worktree at `path`, for `reason`.
#[must_use]
pub fn session_worktree_kept(path: &std::path::Path, reason: &str) -> String {
    format!(
        "session deleted; its worktree `{}` was kept: {reason}",
        path.display()
    )
}

/// `/session` could not do what it was asked, for `reason`.
#[must_use]
pub fn session_refused(reason: impl std::fmt::Display) -> String {
    format!("[warn] session: {reason}")
}

/// `/project` answered with `shown`: the sub-command, or the reason it failed.
#[must_use]
pub fn project(shown: impl std::fmt::Display) -> String {
    format!("project: {shown}")
}

/// There is no project `name`.
#[must_use]
pub fn project_unknown(name: &str) -> String {
    format!("no project named `{name}` (/project list shows them)")
}

/// The slash command `command` has no sub-command `sub`.
#[must_use]
pub fn subcommand_unknown(command: &str, sub: &str) -> String {
    format!("unknown subcommand `{sub}` (/{command} help lists them)")
}

/// `target` cannot be cloned.
#[must_use]
pub fn not_a_repository_url(target: &str) -> String {
    format!("`{target}` is not a GitHub or GitLab repository URL")
}

/// `option` of `/session new` came without its value.
#[must_use]
pub fn option_needs_value(option: &str) -> String {
    format!("{option} needs a value")
}

/// `/session new` has no `option`.
#[must_use]
pub fn session_new_unknown_option(option: &str) -> String {
    format!("unknown option `{option}`; use --project <name> or --branch <branch>")
}

/// The sidebar has no section `name`.
#[must_use]
pub fn section_unknown(name: &str) -> String {
    format!("no section named `{name}`")
}

/// The session lost its `removed` messages.
#[must_use]
pub fn session_reset(removed: impl std::fmt::Display) -> String {
    format!("session reset: {removed} message(s) removed")
}

/// The download of `model` failed.
#[must_use]
pub fn download_failed(model: &str) -> String {
    format!("download failed: {model}")
}

/// The models of `provider` could not be read.
#[must_use]
pub fn discovery_failed(provider: &str) -> String {
    format!("{provider}: discovery failed")
}

/// The external editor failed for `reason`.
#[must_use]
pub fn editor_failed(reason: impl std::fmt::Display) -> String {
    format!("editor: {reason}")
}

/// The `/spec govcreate` run ended in `state`.
#[must_use]
pub fn spec_govcreate(state: &str) -> String {
    format!("spec govcreate: {state}")
}

/// The settings of the provider `name` are shown.
#[must_use]
pub fn provider_shown(name: &str) -> String {
    format!("provider show: {name}")
}

/// The provider `name` was reset.
#[must_use]
pub fn provider_reset(name: &str) -> String {
    format!("[ok] Provider {name} reset - credentials removed")
}

/// The stored credential of the provider `name` is gone.
#[must_use]
pub fn credential_cleared(name: &str) -> String {
    format!("[ok] Cleared the stored credential for {name}")
}

/// The stored credential of the provider `name` is still there.
#[must_use]
pub fn credential_not_cleared(name: &str) -> String {
    format!("[err] Could not clear the stored credential for {name}")
}

/// The input queue holds its `capacity` of entries.
#[must_use]
pub fn queue_full(capacity: usize) -> String {
    format!("queue full (max {capacity}) - wait for the current turn to finish")
}

/// The memory `id` was changed.
#[must_use]
pub fn memory_updated(id: i64) -> String {
    format!("memory #{id} updated")
}

/// An agent did not start, for `reason`.
#[must_use]
pub fn spawn_failed(reason: impl std::fmt::Display) -> String {
    format!("[warn] spawn failed: {reason}")
}

/// `/spawn` was refused for `reason`.
#[must_use]
pub fn spawn_refused(reason: impl std::fmt::Display) -> String {
    format!("[warn] spawn: {reason}")
}

/// No more than `cap` agents may start at once; `busy` names those that do.
#[must_use]
pub fn launches_full(count: usize, cap: usize, busy: &str) -> String {
    format!("already launching {count}/{cap} sub-agent(s) - {busy} - try again when one lands")
}

/// A benchmark run failed for `reason`.
#[must_use]
pub fn bench_failed(reason: impl std::fmt::Display) -> String {
    format!("[warn] bench failed: {reason}")
}

/// `/bench run` cannot use the chosen model, for `reason`.
#[must_use]
pub fn bench_invalid_model(reason: impl std::fmt::Display) -> String {
    format!("[warn] Invalid model selection: {reason}")
}

/// The research `name` is being deleted.
#[must_use]
pub fn research_deleting(name: &str) -> String {
    format!("research: deleting '{name}'...")
}

/// The research `name` runs, so it is not deleted.
#[must_use]
pub fn research_not_deleted(name: &str) -> String {
    format!("research: '{name}' is running; not deleted")
}

/// The research items are searched for `query`.
#[must_use]
pub fn research_searching(query: &str) -> String {
    format!("research: searching for '{query}'...")
}

/// The plan of the research `name` needs no answer any more.
#[must_use]
pub fn research_plan_closed(name: &str) -> String {
    format!("research: '{name}' no longer waits for plan approval")
}

/// The changes of the loop could not be undone, for `reason`.
#[must_use]
pub fn rollback_failed(reason: impl std::fmt::Display) -> String {
    format!("[err] rollback failed: {reason}")
}

/// The model of the last run, `model`, is gone.
#[must_use]
pub fn model_unavailable(model: &str) -> String {
    format!("Previous model `{model}` is no longer available - please choose a new one")
}

/// The start of the app found a problem in the settings.
#[must_use]
pub fn startup_warning(warning: &str) -> String {
    format!("[warn] {warning}")
}

/// The context lost `tokens` tokens, `percent` of its size.
#[must_use]
pub fn compress_saved(tokens: usize, percent: f64) -> String {
    format!("compress: saved {tokens} tokens ({percent:.0}%)")
}

/// The context of `tokens` tokens was not compressed.
#[must_use]
pub fn compress_unchanged(tokens: usize) -> String {
    format!("compress: no change ({tokens} tokens, 80% threshold)")
}

/// The theme `name` is in use, but not stored, for `reason`.
#[must_use]
pub fn theme_not_saved(name: &str, reason: impl std::fmt::Display) -> String {
    format!("{THEME_NOT_SAVED}{name} (not saved: {reason})")
}

/// The theme `name` was reset, but the file `other` replaces it.
#[must_use]
pub fn theme_still_replaced(name: &str, other: &std::path::Path) -> String {
    format!(
        "{THEME_EDIT_STILL_REPLACED}{name}, but it is still replaced by {}",
        other.display()
    )
}

/// `/thinking-display` has no `mode`.
#[must_use]
pub fn thinking_display_unknown(mode: &str) -> String {
    format!("thinking-display: unknown `{mode}`, use show, hide or collapse")
}

/// What `/undo` and `/redo` add when they changed `count` files.
#[must_use]
pub fn files_changed(count: usize) -> String {
    format!(", {count} file(s) changed")
}

/// `/redo` brought back `restored` messages; `files` says what happened to the files.
#[must_use]
pub fn redone(restored: usize, files: &str) -> String {
    format!("Redid last turn (restored {restored} message(s){files})")
}

/// **Wrap it** does not push `branch`.
#[must_use]
pub fn wrap_it_protected(branch: &str) -> String {
    format!("[warn] wrap it: `{branch}` {PROTECTED_BRANCH} - it can only be pushed by hand")
}

/// The queued **Wrap it** was not started: the checkout is on `branch` now.
#[must_use]
pub fn wrap_it_dropped(branch: &str) -> String {
    format!(
        "[warn] wrap it: `{branch}` {PROTECTED_BRANCH} - the queued instruction was dropped, it can only be pushed by hand"
    )
}

/// How to tell git which branch is the default one of `remote`.
#[must_use]
pub fn record_default_branch(remote: &str) -> String {
    format!("record it with `git remote set-head {remote} -a` in the checkout and try again")
}

/// The compaction failed for `reason`; `note` says where the prompt that waited for it is.
#[must_use]
pub fn compact_failed_prompt_returned(note: &str, reason: impl std::fmt::Display) -> String {
    format!("[warn] compact failed, {note}: {reason}")
}

/// The turn of the ribbon entry `label` was not queued: the queue is full.
#[must_use]
pub fn turn_queue_full(label: &str) -> String {
    format!("[warn] {label}: the queue is full - wait for the current turn to finish")
}

/// A `/workflow` command failed.
pub const WORKFLOW_ERROR: &str = "workflow: error";

/// A permission request waits for an answer.
pub const AWAITING_PERMISSION: &str = "awaiting permission";

/// The plugin stores were checked.
pub const PLUGINS_CHECKED: &str = "plugins: store check complete";

/// `/new` was used while another one runs.
pub const NEW_RUNNING: &str = "[warn] /new is already running";

/// `/spec govcreate` was used while another one runs.
pub const SPEC_GOVCREATE_RUNNING: &str = "[warn] /spec govcreate is already running";

/// `/team show` found no team.
pub const TEAM_SHOW_NONE: &str = "team: show all (0)";

/// Why a compaction failed that stopped without an answer.
pub const COMPACTION_NO_RESULT: &str = "it ended without a result";

/// The diff pane has nothing to show in a window.
pub const NO_DIFF_OPEN: &str = "No diff is open";

/// The request `label` was merged at the short commit id `sha`.
#[must_use]
pub fn merge_it_done(label: &str, sha: &str) -> String {
    format!("merge it: {label} merged at {sha}")
}

/// The session was closed while its prompt was in the external editor; `kept`
/// tells whether the text is stored with it.
#[must_use]
pub fn editor_session_closed(kept: bool) -> String {
    let place = if kept {
        "shown when it is opened again"
    } else {
        "in the log"
    };
    format!("[warn] editor: the session was closed; the text is {place}")
}

/// The research `name` of the open project waits for an answer to its plan.
#[must_use]
pub fn research_plan_waits(name: &str) -> String {
    format!("research: '{name}' is waiting for plan approval (/research plan approve {name})")
}

/// The same for a research of another `project`, which no command here answers.
#[must_use]
pub fn research_plan_waits_elsewhere(name: &str, project: &str) -> String {
    format!("research: '{name}' of project '{project}' is waiting for plan approval")
}

/// No table could be extracted from the research `name`.
#[must_use]
pub fn research_not_extracted(name: &str) -> String {
    format!("research: could not extract a table from '{name}'")
}

/// The Auto-fix wake-up `summary` did not fit in the input queue.
#[must_use]
pub fn autofix_not_delivered(summary: &str) -> String {
    format!("{summary} (not delivered: the input queue is full)")
}

/// `/desk` answered with `shown`, or the switch was changed.
#[must_use]
pub fn desk(shown: &str) -> String {
    format!("desk: {shown}")
}

/// `/sandboxes` answered with `shown`.
#[must_use]
pub fn sandboxes(shown: impl std::fmt::Display) -> String {
    format!("sandboxes: {shown}")
}

/// There is no session `id`.
#[must_use]
pub fn session_not_found(id: &str) -> String {
    format!("session not found: {id}")
}

/// No session has an id or a title like `query`.
#[must_use]
pub fn session_unmatched(query: &str) -> String {
    format!("no session matches `{query}`")
}

/// The project `name` cannot be deleted: there is no other one.
#[must_use]
pub fn project_is_the_only_one(name: &str) -> String {
    format!("`{name}` is the only project; open another one before deleting it")
}

/// The files of a project cannot be listed, for `reason`, so it is not deleted.
#[must_use]
pub fn project_files_unknown(reason: &str) -> String {
    format!("cannot tell which files would be deleted: {reason}")
}

/// The deletion of the project `name` stopped part way, for `reason`.
#[must_use]
pub fn project_partly_deleted(name: &str, reason: &str) -> String {
    format!("project `{name}` could not be deleted completely: {reason}")
}

/// What [`project_partly_deleted`] is followed by when `count` jobs are gone.
#[must_use]
pub fn project_jobs_deleted(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "; its 1 scheduled job is deleted".to_string(),
        n => format!("; its {n} scheduled jobs are deleted"),
    }
}

/// `count` workflows, at least one, did not fit in the main window.
#[must_use]
pub fn workflows_stay(count: usize) -> String {
    match count {
        1 => "1 workflow stays in its own window".to_string(),
        left => format!("{left} workflows stay in their own windows"),
    }
}
