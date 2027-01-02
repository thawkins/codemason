# Slash Command Howtos

Per-command reference documents for the codemason GUI slash commands. Each document describes the command, every subcommand and option the dispatcher implements, and worked examples. Typing `/` in the GUI opens the autocomplete menu, and `/<command> help` prints per-command help where the handler supports it.

## Commands

| Command | Document | Summary |
|---|---|---|
| `/about` | [about](about.md) | Show application info, version, and authors |
| `/agent` | [agent](agent.md) | Switch the active agent: /agent [<name>] \| /agent help |
| `/agents` | [agents](agents.md) | List all agents  -  built-in and custom |
| `/browse_refresh` | [browse_refresh](browse_refresh.md) | Refresh the @ file-picker project index |
| `/bench` | [bench](bench.md) | Benchmark runner: /bench list\|init <suite-or-all-or-full>\|show\|run <target>\|status\|open last\|cancel |
| `/backend` | [backend](backend.md) | Execution backend: /backend [<kind>] - open the switcher, or switch to a kind |
| `/sandboxes` | [sandbox-backends, 6.6](../sandbox-backends.md#66-the-sandboxes-command) | Sandboxes on Kubernetes clusters: /sandboxes \| list \| stop <session> \| delete <session> [--yes] \| cleanup [--yes] \| help |
| `/desk` | [GUI-QUICKSTART](../../../GUI-QUICKSTART.md#let-a-model-look-at-a-window) | Let models look at windows that you choose: /desk [status] \| on \| off \| windows \| help |
| `/scheduled` | [scheduled](scheduled.md) | Jobs that run an agent or a workflow on a schedule: /scheduled [list] \| add <name> <agent> <schedule> "<prompt>" \| add --workflow <workflow> <name> <schedule> [input=value ...] \| remove\|enable\|disable\|detail\|run <id> \| log [id] \| help |
| `/workflow` | [SPEC 19H](../../../SPEC.md#19h-workflows-codemason-workflow-codemason-agentsrcworkflow) | Saved workflows: /workflow [list] \| show\|validate\|run <name> \| runs \| status\|approve\|reject\|answer\|decline\|cancel\|resume <run> \| help |
| `/clear` | [clear](clear.md) | Clear message history for the current session |
| `/clip` | [clip](clip.md) | Copy the rendered message-window contents to the system clipboard |
| `/cancel` | [cancel](cancel.md) | Cancel a background task (/cancel <task_id_prefix> \| /cancel help) |
| `/config` | [config](config.md) | Configuration: /config show\|save\|list\|help |
| `/context` | [context](context.md) | Manage context cache: /context refresh \| /context help |
| `/compact` | [compact](compact.md) | Summarise and compact the conversation history; `prune [--all] [--dry-run]` deletes superseded summaries |
| `/inbox` | [inbox](inbox.md) | Triage inbox: /inbox list\|claim <id>\|dismiss <id>\|clear\|help |
| `/cost` | [cost](cost.md) | Show session token usage and cost: /cost [refresh [on\|off]] |
| `/help` | [help](help.md) | Show available slash commands |
| `/history` | [history](history.md) | Browse and re-use previous inputs; /history [filter] restricts to matching entries (arrow keys to select, Enter to insert, c to copy to clipboard); /history help |
| `/log` | [log](log.md) | Log panel: /log [clear subagents\|panics\|research\|editlog\|help] |
| `/loop` | [loop](loop.md) | Goal-driven agent loop: /loop opens setup, /loop <agent> <goal> starts, /loop pause\|resume\|stop\|status act on it, /loop help shows usage |
| `/stats` | [stats](stats.md) | Usage and cost across sessions: /stats [--days N] [--project] [--json] \| /stats help |
| `/llmstats` | [llmstats](llmstats.md) | Show average LLM response time and token throughput |
| `/model` | [model](model.md) | Switch the active model, or show metadata with /model show (/model help for usage) |
| `/thinking` | [thinking](thinking.md) | Switch the current thinking level: /thinking auto\|off\|low\|medium\|high |
| `/provider` | [provider](provider.md) | Change provider, show config, or configure model router: /provider [show\|router\|help] |
| `/provider_reset` | [provider_reset](provider_reset.md) | Reset the current provider and remove stored credentials |
| `/queue` | [queue](queue.md) | Inspect the message input queue: /queue [list\|clear\|next\|help] |
| `/quit` | [quit](quit.md) | Ask to exit codemason (confirms first) |
| `/reload` | [reload](reload.md) | Reload customizations (/reload [all\|config\|mcp\|skills\|agents]) |
| `/resume` | [resume](resume.md) | Resume the agent from where it was halted (/resume help) |
| `/system` | [system](system.md) | Override the agent system prompt (/system <prompt> \| /system help) |
| `/template` | [template](template.md) | List and apply reusable prompt templates: /template [name] [args] |
| `/gcf` | [gcf](gcf.md) | Toggle GCF encoding of tool results: /gcf on\|off\|show\|help |
| `/tools` | [tools](tools.md) | List every registered tool or control lazy loading: /tools (help) \| /tools list [<filter>]\|show [<filter>] \| /tools lazy on\|off\|auto[:N]\|show\|refresh\|help \| /tools help |
| `/skills` | [skills](skills.md) | List all registered skills and their descriptions (/skills help) |
| `/skill` | [skill](skill.md) | Load or inspect skill packs: /skill \| /skill list \| /skill <name> [args] \| /skill help |
| `/mcp` | [mcp](mcp.md) | MCP servers: /mcp [status] \| /mcp discover \| /mcp connect <id> \| /mcp disconnect <id> \| /mcp remove <id> \| /mcp manage \| /mcp add \| /mcp help |
| `/task` | [task](task.md) | Toggle the TASKS side panel, or list/help tasks: /task [list\|help] |
| `/team` | [team](team.md) | Team management (/team help\|status\|show [name]\|create/delete <name>\|close\|message <id> <text>\|tasks\|clear\|cleanup) |
| `/swarm` | [swarm](swarm.md) | Auto-decompose a goal into parallel subtasks (/swarm <prompt> \| /swarm status \| /swarm help) |
| `/spawn` | [spawn](spawn.md) | Launch a detached fire-and-forget background sub-agent: /spawn <agent> <prompt...> \| /spawn help |
| `/bash` | [bash](bash.md) | Manage bash command lists: /bash add\|remove allow\|deny <entry> [--global] \| show \| help |
| `/dirs` | [dirs](dirs.md) | Manage directory/file permission lists: /dirs add\|remove allow\|deny <pattern> [--global] \| show \| help |
| `/yolo` | [yolo](yolo.md) | Toggle YOLO mode  -  bypass all command validation and tool restrictions (/yolo help) |
| `/security` | [../llmsecurity](../llmsecurity.md) | LLM security analyzer: /security on\|off\|status\|revert\|help (tightening-only permission layer) |
| `/spec` | [spec](spec.md) | Specification management: /spec create\|add\|delete\|list\|search\|validate\|status\|task\|govcreate\|help |
| `/plugins` | [plugins](plugins.md) | Plugin management: /plugins list [--verbose] \| add <source> [--force] \| remove <pluginid> \| enable <pluginid> \| disable <pluginid> \| test <pluginid> \| codex [query] [--category <name>] [--refresh] \| claude [query] [--category <name>] [--refresh] \| stores [--check] \| help |
| `/connectors` | [connectors](connectors.md) | Connector management: /connectors list [--verbose] [--category <name>] \| claude [query] [--category <name>] [--refresh] \| add <id\|source> [--force] \| remove <id> \| enable <id> \| disable <id> \| connect <id> \| disconnect <id> \| auth <id> \| test <id> \| stores [--check] \| help |
| `/research` | [research](research.md) | Research system: /research create [--mode tiered\|supervisor\|competitive] [--summarization-model <model>] [--evaluate] [other flags] <name> <topic...> \| list \| open \| search \| show \| delete \| archive \| cluster |
| `/spec reverse` | [reverse](specreverse.md) | Reverse-engineer a GitHub repo: /spec reverse <owner/repo \| URL> [--language <lang> --type <type> [--stack <name>]] [--create <name>] [--depth <N>] [--folder <path>] [--github \| --gitlab] |
| `/new` | [new](new.md) | Scaffold a new project: /new --language <lang> --type <type> [--stack <name>] [--github \| --gitlab] \| /new help |
| `/autopilot` | [autopilot](autopilot.md) | Autonomous operation: /autopilot on [--max-tokens N] [--max-time N] \| off \| status \| help |
| `/plan` | [plan](plan.md) | Delegate planning to the plan agent: /plan <task description> \| /plan help |
| `/mode` | [mode](mode.md) | Set agent role mode: /mode architect\|coder\|reviewer\|debugger\|tester\|off\|help |
| `/memory` | [memory](memory.md) | Memory panel (Alt+M): /memory \| /memory show \| /memory clear \| /memory help |
| `/db` | [db](db.md) | Session database: /db prune [--days N] [--dry-run] deletes old messages (sessions are kept) \| /db help |
| `/github` | [github](github.md) | GitHub integration: /github login \| logout \| status \| help |
| `/gitlab` | [gitlab](gitlab.md) | GitLab integration: /gitlab setup \| logout \| status \| help |
| `/update` | [update](update.md) | Check for or install updates: /update \| /update install \| /update help |
| `/doctor` | [doctor](doctor.md) | Run system diagnostics (providers, git, ripgrep, MCP, memory); /doctor help for details |
| `/webapi` | [webapi](webapi.md) | Manage the HTTP REST API: /webapi enable \| disable \| help |
| `/websearch` | [websearch](websearch.md) | Web search engine diagnostics: /websearch show \| test \| help |
| `/i18n` | [i18n](i18n.md) | UI language: /i18n on\|off\|status\|list\|<locale>\|help |
| `/init` | [init](init.md) | Analyse the project and write a summary, or create a default config: /init [config\|help] |
| `/codeindex` | [codeindex](codeindex.md) | Manage codebase index: /codeindex on\|off\|show\|lang\|reindex\|rebuild\|graph <build\|export\|lang>\|explain <symbol>\|path <A> <B>\|communities\|godnodes\|help |
| `/status` | [status](status.md) | Show status message history: /status [clear] |
| `/mouse` | [mouse](mouse.md) | Toggle mouse support: /mouse on \| off \| help |
| `/router` | [router](router.md) | Model router management: /router on\|off\|status\|tiers\|weights\|boundaries\|test\|stats\|reload\|help |
| `/startup` | [startup](startup.md) | Show startup timing breakdown for the current session |
| `/editlog` | [editlog](editlog.md) | Edit-operation logging: /editlog on\|off\|status\|show\|analyse\|clear |
| `/bug-report` | [bug-report](bug-report.md) | Generate diagnostic bug report with redacted session data (output to log/) |
| `/triggers` | [triggers](triggers.md) | Manage trigger rules: /triggers [list\|enable\|disable\|remove\|status\|help] |
| `/review` | [review](review.md) | Pull request review: /review [<number or URL>] \| on \| off \| model [<provider>/<model>\|default] \| status \| help |
| `/theme` | [theme](theme.md) | Switch the colour theme: /theme opens the picker, /theme <name>\|system\|dark\|light switches (/theme help) |
| `/verbosity` | [verbosity](verbosity.md) | Set how much the transcript shows: /verbosity low\|medium\|high |
| `/thinking-display` | [thinking-display](thinking-display.md) | Set how thinking text shows: /thinking-display show\|hide\|collapse |
| `/undo` | [undo](undo.md) | Remove the last turn and restore the files it changed; /redo puts it back (/undo help) |
| `/redo` | [redo](redo.md) | Restore the turn the last /undo removed (/redo help) |
| `/name` | [name](name.md) | Set a human-readable display name for the session: /name <display-name> \| /name help |
| `/alog` | [alog](alog.md) | Activity log: /alog help\|on\|off\|config\|list\|status\|delete <run-id> --yes\|export <run-id> --yes |
| `/toolchain` | [toolchain](toolchain.md) | Language toolchain report: /toolchain list [lang] [--json] \| /toolchain help |
| `/prompt` | [prompt](prompt.md) | Agent system-prompt inspector: /prompt help\|primary [agent]\|subagent [agent]\|list\|<agent> |
| `/blueprints` | [blueprints](blueprints.md) | List installed team blueprints: /blueprints help\|list |
| `/osinfo` | [osinfo](osinfo.md) | Host OS and hardware report: /osinfo show [--no-probe]\|help |

## Aliases

| Alias | Canonical |
|---|---|
| `/exit` | `/quit` (single dispatch arm `"quit" | "exit"`) |
| `/teams` | `/team` (single dispatch arm `"team" | "teams"`) |
| `/compress` | `/compact` (deprecated alias; logs a deprecation notice) |

