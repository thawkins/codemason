<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/CodeMason%20Logo-png/Primary%20lockup%20%E2%80%94%20dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/branding/CodeMason%20Logo-png/Primary%20lockup%20%E2%80%94%20light.png">
    <img alt="CodeMason - Rust-native AI coding agent" src="assets/branding/CodeMason%20Logo-png/Primary%20lockup%20%E2%80%94%20dark.png" width="720">
  </picture>
</p>

<p align="center">
  <b>A desktop AI coding agent, written in Rust, shipped as one binary.</b><br>
  <a href="GUI-QUICKSTART.md">GUI quick start</a> ·
  <a href="QUICKSTART.md">Guided tour</a> ·
  <a href="docs/howtos/">How-tos</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

![codemason desktop GUI](assets/screens/codemason-gui-main.png)

codemason is an AI coding agent with a native desktop GUI (egui, Material
Design 3), a headless CLI, an HTTP/SSE server and an ACP endpoint. It drives
any of 16 LLM provider integrations — cloud or local — through one agent loop
with a large, permission-gated tool set, and compiles to a single binary
(`cdmn`) that links only against the system C runtime (libc, libm, libgcc_s).

What you get out of the box:

- **A desktop workspace** — a word-processor style window with a ribbon,
  a transcript page, dockable side panels (sessions, log, tasks,
  memory, context, agents, teams) and Material light/dark themes
- **Any model** — Anthropic, OpenAI, OpenAI Account (ChatGPT), Gemini, Copilot,
  Bedrock, Azure, OpenRouter, Ollama and more; local providers are preferred
  when nothing is configured
- **Real tools, with guard rails** — file, shell, git, GitHub/GitLab, web,
  code-index, PDF and memory tools behind a per-category permission system and a
  7-layer bash validator
- **Extensible** — MCP servers, Claude- and Codex-dialect plugins, connector
  and plugin marketplaces, skills, custom agents and team blueprints
- **Multi-agent work** — teams with shared task lists and mailboxes, each run
  by its own `team-leader` agent so several teams can work at once, swarms,
  `/loop` goal-driven runs, autopilot and a research pipeline

The binary is `cdmn`; environment variables use the `CODEMASON_` prefix and
per-project state lives in `.codemason/`. Start with
[GUI-QUICKSTART.md](GUI-QUICKSTART.md) to run it, or
[QUICKSTART.md](QUICKSTART.md) for the guided tour.

## Screenshots

| | |
| --- | --- |
| ![Tool calls](assets/screens/codemason-gui-session.png) | ![Context panel](assets/screens/codemason-gui-context.png) |
| **Tool calls** - edits shown as inline diffs in the transcript | **Context panel** - what the next request will send, by category |
| ![Provider setup](assets/screens/codemason-gui-provider.png) | ![Model picker](assets/screens/codemason-gui-model.png) |
| **Provider setup** - cloud and local providers | **Model picker** - filterable, with capabilities, context size and favourites |
| ![Agent picker](assets/screens/codemason-gui-agent.png) | ![Theme picker](assets/screens/codemason-gui-theme.png) |
| **Agent picker** - built-in and custom agent profiles | **Themes** - Material light/dark plus community palettes, previewed live |

## Features

- **Multi-provider LLM support** — Anthropic, OpenAI (Chat Completions and the
  Responses API), OpenAI Account (ChatGPT), Google Gemini, Hugging Face, GitHub
  Copilot, xAI, Ollama (local and cloud), Generic OpenAI-compatible endpoints,
  Azure AI Foundry, Azure Resource (File), Amazon Bedrock, OpenRouter, and a
  Model Router cluster — 16 registry entries behind an extensible provider trait

- **Local-first defaults** — when no model is explicitly configured, codemason resolves
  to the first available local/self-hosted provider (e.g. Ollama) rather than
  hard-wiring a cloud provider
- **Pluggable execution backends** — select *where* a session's tools run without
  changing the agent loop: `local` (host, the default), `docker`/`podman` (a
  per-session container whose workspace is a named volume, never a host bind mount),
  `kubernetes` (a pod per session on your cluster, listed and removed with
  `/sandboxes`), and `remote` (drive a second codemason server over REST+SSE and
  mirror its events locally). A durable backend registry reports each backend's health, the GUI
  `/backend` switcher shows and changes the active backend, sandbox credentials are
  resolved from the encrypted store at spawn time and injected as container
  environment variables, and a provisioning failure fails the turn rather than
  falling back to the host. The 7-layer bash validation, path containment, and
  permission system are unchanged and apply before any backend dispatch
- **LLM security analyzer** — an opt-in permission mode (`/security on`, or the
  `security_analyzer` config block) where each proposed tool action is judged by an
  LLM that returns an `allow`/`ask`/`deny` verdict with a rationale, published before
  the action is permitted or refused; it is a tightening-only layer over the static
  rules (a `deny` is hard, an `allow` never overrides an explicit policy `deny`, and
  any analyzer failure degrades to the normal interactive prompt)
- **Drift watcher (log only)** — an opt-in check (`/drift on` and `/drift off`, or the
  `drift_watch` config block) that asks a local Laya server in the background, every few
  tool steps, whether the agent is still on track, and stores the answers for you to
  label. It changes nothing the agent does. You run the Laya server yourself; see
  "Drift watcher" in [QUICKSTART.md](QUICKSTART.md)
- **Comprehensive tool system** — a registry of tools grouped into permission
  categories in the default build (the engine-gated `mf_screenshot` tool registers
  only when a drivable headless browser is present — spec `openhands` FR-029).
  `cdmn run --dry-run` prints the live total and per-category counts (see
  [docs/howtos/tools/INDEX.md](docs/howtos/tools/INDEX.md)); the groups are:
  - **Lazy tool loading** (spec `metatoolspec`, off by default) — `/tools lazy
    on` advertises only the core base set, the code-index tools while the code
    index is enabled, and two meta-tools, `tool_search`
    (find a deferred tool with its bundle and a one-line summary, without sending
    schemas) and `load_tools` (append a tool or a whole bundle to the session's
    adopted set), and every other tool is loaded on demand. `/tools lazy off`
    returns to the full registry, `/tools lazy auto[:N]` defers only when the
    deferred definitions exceed `N`% of the model's context window (decided once
    per session), `/tools lazy show` reports the mode and the epoch's counts and
    `/tools lazy refresh` starts a new epoch. `tools.lazy_load.always_load` pins
    bundles into the base set from the first request; the array is append-only
    within a session epoch so the prompt cache prefix stays valid. `/tools list`
    prints the registry as a grouped, four-column table (Tool, Status, Source,
    Summary) with a summary line and bundle sections (`git - 19 tools`), the
    Status column naming each tool's status (`sent`, `pinned`, `loaded`,
    `deferred`, `not sent`), and `/tools list <filter>` narrows it by bundle
    name, status word or tool-name substring; the Context panel lists every
    advertisable tool marked `sent` or `deferred`, grouped by its permission
    family (or `core`/`mcp:<server>`/`plugin:<id>`) under a `<group> - <n> tools`
    heading and sorted by name within the group, with sent-of-total counts, and
    it and `tool_info` report the advertised and deferred counts separately.
    See
    [docs/howtos/lazytools.md](docs/howtos/lazytools.md) and
    [docs/howtos/slashcommands/tools.md](docs/howtos/slashcommands/tools.md)

- **File** (27) — read, Write, create, Edit, multiedit, apply_patch, patch, rm,
  move_file, copy_file, make_directory, append_to_file, file_info, diff_files,
  Glob, list, Grep, the `update_file` alias, get_env, the PDF pair (`pdf_read`,
  `pdf_write`), the structured-memory trio (`memory_store`, `memory_recall`,
  `memory_forget`), plus `conversation_search` and `session_search`.
  Read-only tools require `file:read`; mutating tools require `file:write`
- **Bash** (3) — Bash, bash_reset and the `run_code` alias. Bash carries 7-layer
  security: safe-command whitelist, banned commands, denied patterns,
  directory-escape prevention, syntax validation, obfuscation detection, and user
  allowlist/denylist
  - **Bang commands** — prefix any prompt with `!` (e.g. `! ls -la`) to run a
    shell command directly; the output is sent to the model for review and
    error resolution
- **Shell** (1) — open (cross-platform file/URL reveal)
- **Web** (5) — webfetch, websearch, mf_fetch, mf_search, mf_crawl
  (`mf_search` runs the keyless OpenAlex and Wikipedia backends in parallel, plus
  LangSearch / Tavily / Perplexity / Exa / Serper when configured; a
  `published_after` `YYYY-MM-DD` bound is passed to the engines that accept an
  absolute date window, and `mf_fetch` recovers a page's publication date from
  its envelope as well as its `<head>` so the research `--age` filter can see it)
- **Code intelligence** (10) — codeindex_search, codeindex_symbols,
  codeindex_references, codeindex_dependencies, codeindex_status, codeindex_reindex,
  codeindex_explain, codeindex_path, codeindex_communities, codeindex_godnodes
  (read-only, hardwired always-allowed)
- **Git** (19) — git_status, git_log, git_diff, git_branch, git_show, git_remote,
  git_tag, git_add, git_reset, git_checkout, git_commit, git_stash, git_cherry_pick,
  git_push, git_pull, git_fetch, git_clone, git_merge, plus `autofix_add` (push the
  current branch, open or reuse its PR/MR against the branch it came from, bind it
  and turn Auto-fix on; it reports uncommitted work that cannot be in the request
  and refuses to run on the remote's default branch)
- **GitHub** (13) and **GitLab** (21) — issues, PRs/MRs, pipelines, jobs, and
  CI/CD, plus the review follow-through: `github_reply_review_thread` and
  `github_resolve_review_thread` (GitLab: `gitlab_reply_to_discussion` and
  `gitlab_resolve_discussion`) answer a review comment on its own thread and
  close it, which is what an Auto-fix review wake-up treats as done
- **Teams** (20) — the full team lifecycle, shared tasks (create, list, claim,
  complete with an optional `result` handed to dependent tasks, assign and
  lead-only `team_task_cancel`), mailbox messaging, and
  coordination surface. Team quality-gate hooks fire from the runtime, so a
  `TaskCompleted` hook's veto reaches the completing agent as a tool result
  (`hook_rejected` plus the hook's `feedback`) whichever path completed the
  task, and the completed task keeps its terminal status. A hook that cannot run
  at all — its command fails validation, fails to spawn, or exceeds the
  30-second timeout — is recorded in the team's append-only
  `hook-failures.jsonl` (hook name, event, reason, timestamp; rotating to
  `hook-failures.jsonl.1` at 1 MiB) and its count is surfaced in `/team show`
  and `team_status`, so an inert hook is never mistaken for a passing one.
  Every write to `tasks.json` validates the whole list first: a `depends_on` id
  that names no task in the list, or an edge that would close a dependency
  cycle, is refused at write time with the offending task and chain named
  (`refusing to write invalid <path>: ...`) and the file left byte-identical,
  instead of persisting a task that could never be claimed. Completion requires
  ownership (the task's assignee or the lead), and `team_status` reports each
  member's last five status transitions from the append-only
  `status-history.jsonl`, messages stranded in a terminated teammate's mailbox,
  plans awaiting a verdict, and the hook-failure count.
  Every team tool except `team_create` resolves who is calling
  (`tool::team_caller`), so a teammate cannot run a lead-only action
  (`team_spawn`, `team_task_create`, `team_assign_task`, `team_approve_plan`,
  `team_shutdown_teammate`, `team_cleanup`, `team_wait`) and a session outside
  the team cannot act on its mailbox or task list at all. Every read-modify-write
  of a team's `config.json` goes through `TeamStore::update`, which holds the
  exclusive lock from read to write, so two teammates changing status at once no
  longer lose one change. The team runtime is bound before tool dispatch in every
  entry point - GUI, `cdmn run`, `cdmn serve` and ACP - so `team_spawn` works
  outside the GUI. Each team has its own manager in a per-team registry
  (`TeamManagers`), so several teams run at once without touching each other: a
  manager whose team is gone is unbound atomically, a manager refuses to spawn
  into a team it does not drive, and a teammate's loop keeps running turns while
  it holds an auto-claimed task or has unread mail. Teams are created and run by
  a `team-leader` agent (built in, or any custom agent with
  `role: "team-leader"`): the primary starts one per team with
  `new_agent agent="team-leader" background=true` and gets back one summary.
  `team_create` is leader-only and a leader runs exactly one team; `/team create`
  and `/swarm` start a leader too. Leaders and teammates appear under their
  primary in the Sessions pane, where typing to one sends it a direct turn
- **Agent** (5) — new_agent, cancel_agent, list_agents, wait_agents and
  `team_wait` (a team's wait belongs to the agent family, because `team_wait`
  and `wait_agents` are the same await surface for two different task
  populations). Every tool in the family declares a closed parameter set and
  actually enforces it: a call carrying an undeclared property fails and names
  the offending key (`Unknown parameter(s): \`backgound\``) instead of silently
  running with the default. One `TaskStatus::is_terminal()` predicate decides
  "finished" for the completion drain, result injection, kill refusal, both wait
  tools and the Sessions pane's agent rows, so a suspended or terminating task is never reaped
  as an empty completion and `wait_agents` with `task_ids` omitted waits on
  running background tasks again
- **Spec** (5) — spec_list, spec_read, spec_search, spec_task_update, spec_coverage
- **Task** (4) — TaskCreate, TaskUpdate, TaskGet, TaskList
- **Cron** (5) — cron_add, cron_remove, cron_list, cron_enable, cron_disable
- **Plan** (2) — EnterPlanMode, ExitPlanMode
- **None** (10) — calculator, DateTime (current date/time from the system clock:
  RFC 3339 UTC instant, the same instant rendered at an optional fixed UTC
  offset, individual date/time fields, and the Unix timestamp; it reads no `TZ`
  or host timezone database), think, agent_complete, codemason_info (running version,
  build time, git commit, compiler, plus this instance's pid, uptime, memory and
  thread count), os_info (read-only host report: OS identity and Linux
  distribution, CPU, graphics adapters and graphics-API versions, physical
  hardware, memory, uptime, and process environment; also `/osinfo show`),
  tool_info and commands_info (registry and slash-command dumps), plus the two
  lazy-loading meta-tools `tool_search` and `load_tools`
- **System** (3) — mf_version, mf_cache_clear and autofix_status (watched
  PR/MR Auto-fix requests and watcher state)
- One each: **model** (model_info), **network** (http_request), **skill**
  (Skill), **storage** (initiative),
  **ask_user** (AskUserQuestion - the group name is the permission family, which
  the rename left unchanged)
- **MCP** — mcp_tool (McpToolWrapper) for external Model Context Protocol servers,
  plus the dynamically registered per-server bridge tools
- **Desktop GUI** — an egui window (the default frontend; `cdmn` opens it, and
  `cdmn run` stays headless) with dockable panes you can drag, split and float,
  a provider setup dialog, slash-command autocomplete (`Tab` completes), agent
  cycling, streaming chat with markdown and syntax highlighting, step-numbered
  tool calls with pretty-printed JSON in the log pane, a live permission
  countdown timer (120-second timeout with EXPIRED state), and dialog text
  fields (project **Properties**, **New session** name and branch, **Rename**,
  all seven `/loop` setup fields) that behave like the prompt's own editor —
  click-and-drag selection, a click placing the caret on the character it
  landed on, `Ctrl+A`/`C`/`X`/`V`, `Tab` moving between fields, and an `Enter`
  or `Esc` seeing the edit it settles rather than the text the field held
  before it - with a masked field still showing bullets - an
  `AskUserQuestion` drawn as an inline card **in the transcript of the session
  that asked it** rather than as a window modal - anchored directly after the
  message that carried the call, and that message ends at the call, so the
  reply that follows the answer is drawn below the card instead of above it
  (a question asked before its anchor message is evicted is drawn at the top,
  never after messages that followed it) - options or a free-text field,
  its own draft and selection per question, a masked field for a secret
  (askpass) question, a countdown naming the default a timed question will
  answer with, and a settled card recording the answer once it is no longer
  pending - so a background session's question never blocks the window and
  never appears on another session's transcript (spec `userquestion`), a plan
  awaiting review drawn as an inline card in the transcript of the session that
  produced it - anchored directly after the message that carried the plan, its
  body drawn through the transcript's own Markdown renderer, with one Material
  button per decision (`Implement` filled and rightmost, `Implement with a
  swarm` tonal, `Approve` outlined, `Reject` text) and a one-line record naming
  the decision once it is taken, so the plan is read where it was written
  without a modal covering the transcript, a background session's plan never
  blocks the window, and `Tab`/`Enter` reach the card's own buttons without
  also cycling agents or sending the prompt's draft, a `/spec impl` run drawn as
  one progress card where the run was asked for - its kicker with a `3 of 5`
  badge, the spec's id, a bar of the share of finished tasks, and at most five
  task rows (the running task two rows from the top, the tasks either side of
  the  window counted in a `+ 2 more tasks` fold row) whose swatch carries each
  task's state - green finished, orange running, muted not yet reached, and a
  resting mark for the task a stopped run left paused - a run the reader stopped
  being drawn as that same card with its badge out of the progress tone, the
  task it stopped at reading `paused` rather than `running`, and a
  `paused - /resume to continue` line under the bar, because the run keeps the
  driver `/resume` continues it from while nothing is executing - and,
  once the run ends, one filled record in the card's place naming the outcome
  (`implemented`, `completed` or `stopped`) and how to resume a stopped run, so a
  nine-task run no longer leaves nine messages restating its progress, a running
  `/research` run drawn as a Material card in the transcript of the session that
  started it - a headline naming the run (`Codemason Research Tool: rust-async`)
  with a marker that turns while it works, its topic, the web phase's window as a
  bar, and a `28 steps` row that opens the full log - and, once it stops, a rail
  of the phases it reported with the one it stopped in, one line saying what it
  last did, and its fetched/failed/excluded counts with the zeros left out, so
  the progress reads as one picture instead of a list of a line per event (a
  running card adds a `phase 2/7 - 12/20 queries - 3m12s` line and its rail; a
  finished card offers Open report, Build deck and Open folder, and a failed
  one Retry and Copy error), and
  no research run writes the window's status line (the ribbon's top right,
  beside the tabs) - the card is where a run reports, so `/research create`,
  `update`, `continue`, `cluster` and `deck` leave `Ready` there while they run,
  and only a command that refuses leaves a line there; the status bar instead
  shows a `Research: <phase> - N running` chip while any run is live in any
  session, which opens that run's session at its card - and a `/research deck`
  run draws the same card over its stage list, native
  file dialogs for attaching images and opening projects (an image staged for
  the next message shows as a removable thumbnail above the editor, its close
  mark drops just that image and leaves the file on disk, and double-clicking
  the thumbnail, or pressing `Enter` on it once `Tab` has focused it, opens it
  at full size in the same viewer the transcript uses), and a
  message input queue (`Alt+Q`
  menu / `/queue`) that keeps the prompt editable while the agent executes; side
  panes for memory (`Alt+M` | `Cmd+Shift+M`), the log, tasks
  (`Alt+I` | `Cmd+Shift+I`), the context panel (a pinned tab beside the
  sessions sidebar, `Alt+C`: what the next request sends to the model, as a
  stacked usage bar and one row per partition that opens to list its tools,
  skills, memories and messages), the Auto-fix panel (a pinned tab beside the
  sessions sidebar, `Alt+X`: every PR/MR Auto-fix watches, sectioned by the
  project its session belongs to and headed by that project's name and count,
   each request drawn as a Material card - a status line of a state dot, the
   request's label and its Auto-fix mode as a badge at the card's right edge, then
   the title, the repository and branch, and last wake-up and attempt counts on
   their own lines, so a long title is cut at the card's edge instead of at a mode
   column, and under the card the request's wake-ups with the reason each one
   fired (`5m - auto-fix: CI failed (attempt 1/3)`, newest first, the five most
   recent and a line saying earlier ones are not listed; a request that was never
   woken lists none, and a merged or closed one is badged with that state); a click opens the request in the browser, and
   a right-click anywhere on the card offers **Remove**, which stops Auto-fix
   watching it behind a confirmation (the same unbinding `/autofix unbind` does;
   the request itself is left open), and the pane answers the keyboard the same
   way - `Tab` reaches the card, `Enter` or `Space` opens the request,
   `Shift+F10` opens **Remove** with its item focused, and a headline or header
   value the pane had to cut gives its whole text back on hover - plus the
   watcher's own
  state, any poll problems, and under the last-poll strip a **Check now**
  button that takes focus and runs on `Enter` or `Space`, scanning every
  request the watcher would poll at once instead of
  waiting for its next scheduled poll), agents and teams. Each left-column tab
  title carries what its pane holds, in parentheses: `Context (42%)` (the share
  of the context window the last request used), `Auto-fix (2)` (the requests
  Auto-fix watches), `Tasks (4)` and `Memory (12)` (the items in each pane),
  and `Sessions (7)` as before; the Log tab is named only. When the titles do not
  fit on one line, each count is centred under its name. The Tasks pane lists the
  active task first, then blocked, to do and done. The
  window opens maximized the first time, then remembers its size, position
  and layout. It follows the system's dark or light setting; `/theme` opens a
  picker over seven built-in themes (dark, light, high contrast, Catppuccin
  Mocha, Gruvbox, Nord, Tokyo Night), Up/Down previews a highlighted theme,
  Enter applies it and `e` opens the editor on it, and your own themes are
  JSON files in `~/.config/codemason/themes/` or `.codemason/themes/`.
  Tool calls fold into one activity row per run
  (`/verbosity low|medium|high`), reasoning sits under a collapsible Thinking
  row (`/thinking-display`) whose line count shows at its right (a thought shows
  its first 5 lines, and a longer one ends in a `more...` control that opens the
  rest in place; collapsing it again returns it to the preview), and
  edits show their diff, capped at 10 lines, with a Diff pane for reviewing
  changed files and diff or command previews in the permission dialog; a longer
  diff's **Open diff** button shows the message's diffs in a modal overlay with
  the pane's own view. The prompt field sits on the dock's bottom edge and grows
  upwards only, so a long prompt or a row of attachment thumbnails moves its top
  rather than pushing the transcript down, and a click places the caret where it
  landed instead of at the end it started from; at its left end, beside the button
  that collapses every expanded block, a down-arrow **Scroll to the bottom of
  the transcript** button brings the transcript back to its newest line, and
  at its right end a **Clear** button empties the draft (closing any `/` or `@`
  completion opened for it) and puts the caret back at its start. The ribbon's
  **Agent > Run** group carries both ends of the pull-request cycle without a
  typed prompt: **Wrap it**, after **Resume**, asks in a confirmation dialog
  first (confirm with the filled button or `Enter`, cancel with `Esc`, and
  nothing runs until you answer), then asks the focused session to commit
  what *it* changed, push the branch, open the request and turn Auto-fix on
  (refusing on a protected branch, and reading the remote's default branch with
  git rather than from a cached project row), and **Merge it**, after **Check
  it**, merges the request the session is bound to - only when the same
  fail-closed ready verdict Auto-merge acts on allows it, pinned to the commit
  that was checked, and performed on the binding's own repository and host so a
  checkout in another repository cannot redirect it - raising a `Can't merge`
  box that names what holds the request instead of appearing to do nothing when
  it cannot, and **Check it**, after **Review it**, asks the session to check
  that request and say what it finds - refused with a `Can't check` box when
  the session is bound to nothing, when its forge no longer reports the request
  open (the press reads the request itself rather than trusting the binding),
  or when the input queue is too full to start the check, and answered with a
  `Checking the PR` box naming the request only once the check is actually on its
  way - a queued check whose request closes while it waits is dropped rather
  than run, and **Review it**, directly after **Wrap it**, asks first in a
  confirmation dialog (confirm with **Yes, review it** or `Enter`, cancel with
  `Cancel` or `Esc`, and nothing runs until you answer) and then runs `/review`
  on the pull request the session is bound to, turning reviews on first when they
  are off (a typed `/review` request still answers with the `/review on` hint and
  starts nothing while reviews are off). The
  ribbon's **Home > Resources** group carries **CodeIndex**, a
  dialog reporting what the code index is doing (active, reindexing a file
  count, building the code graph, or held by a background run), how big its
  index is - indexed files, symbols, references, full-text documents, the
  source it read and its size on disk, the language breakdown and the last
  full and incremental runs - what the semantic graph holds, and the
  `<project>/.codemason/codeindex` path it all lives at, with a hint naming
  `/codeindex on` or `/codeindex rebuild` when there is something to fix. Each
  value that is in a state is drawn in that state's colour - green for an index
  that is answering and a graph that has been built, orange for a reindex, a
  graph build or an index held by a background run, yellow for an enabled index
  that never opened and a graph never built, and red for an empty full-text
  index, which breaks code search - so the dialog answers "is the index all
  right?" before a figure is read, each state colour lifted to a readable
  contrast on the dialog's own surface, and a bare count, size or timestamp
  keeps the ordinary supporting role.
  The ribbon's **Config** tab, directly after **File**, carries **Setup >
  Websearch**: one card per search engine `mf_search` can query, with an
  **Enabled** box that stops an engine being searched without deleting the key
  kept for it, the stored API key (its eye opens the key for reading and masks
  it again) and OpenAlex's polite-pool address, all saved to the user-global
  `codemason.json` so nothing else in the file is disturbed - read from that same
  file rather than the merged config, so what the dialog shows is what a save
  replaces, and refused (rather than defaulted) when the file cannot be read,
  because the defaults would switch every engine on and overwrite the keys the
  file still holds. The same tab's **Setup** group also carries **Dirs**, a
  dialog listing every permitted root directory with **Add folder...** to pick
  another, and **Test** / **Remove** on each row: Test reports whether the
  folder exists, is a directory and is not blocked by a denylist pattern
  (naming the pattern), and Remove takes it out of the user roots at once. A
  chosen folder is saved into the user-global `dirs.allowed_roots`
  and applies at once, with no reload. **Open** and **New** (previously **Open project** and **New folder**) on
  the **File** tab ask first whether to trust a chosen folder that lies
  outside the launch directory and every configured root (one already covered
  opens at once), and trusting it adds the folder to those roots at once
  before the project or session opens. The same tab's **Test** group carries **Websearch test**, a
  read-only dialog reporting what `/websearch test` reports: one card per engine
  with its `Enabled`/`Off` badge, whether it was probed and how many results its
  probe returned, and the error it answered with where there is one - an engine
  that never ran says whether that is because it is switched off or because it has
  no key - so the reader can see which engines answer without editing anything.
  The same eye sits
  on the API key field of the provider setup dialog, where the form's own keys
  own Tab, Enter and Space, so `Ctrl+R` opens or masks the active secret.
  `Ctrl+P` opens a command palette over
  actions, slash commands, themes, agents and sessions; every shortcut can be
  rebound in
  `gui-keys.json`; a leader key (`Ctrl+G`) starts two-key sequences with a
  which-key popup; model favourites (`Ctrl+F` in the picker) and `F2` for
  recent models; `@file#20-45` mentions send only those lines; and `/editor`
  writes the prompt in your own editor. A ribbon, quick access, menu or
  status-bar command runs its backend through `App::run_ui_command` rather
  than typing a `/command` line, so it acts at once even mid-turn; the
  commands that need more than a click ask for it - **Insert > Template**
  picks one of your prompt templates and its arguments, **Agent > Swarm**
  asks for the goal, **Agent > Cleanup** (the **Maintenance** group at the end
  of that tab) opens a dialog with one tab per kind - **Worktrees**, **Swarm
  folders**, **Team folders**, each tab labelled with how many items it holds -
  where every entry is a tickable row and Delete removes only what you tick.
  The **Worktrees** tab is built from git's own `worktree list` for every listed
  project, not from the session table, so a checkout whatever session owned it
  has left behind - a worktree on disk that no session on record mentions - is
  listed too: a worktree a session owns is drawn in the theme's error colour
  (removing it takes that session's directory with it) and one nothing owns in
  its success colour (nothing but the files is attached to it). A row says in
  its second line when a live session is using it, when it has uncommitted
  changes, or that no session is on record, and a protected row is kept and
  reported unless the dialog's **Force** checkbox is ticked, which removes it
  anyway (`git worktree remove --force`, discarding the work in it; Force still
  refuses a path that is no longer a session worktree of its project, and an
  orphan that a session has taken back). Every tab carries that **Force**
  checkbox, and each draws the sentence that applies to its own rows: a swarm
  or team folder says in its second line when a live manager drives it, when an
  open session holds it, or which teammates are still live, and Force removes
  it anyway - disbanded, its swarm job and team leader stopped, its manager's
  teammates stopped and awaited, and forgotten by the window so no view keeps
  pointing at a folder that is gone. A team name is unique per project, so all
  of that is scoped to the folder being removed: another project's team with
  the same name keeps its manager, its job and its leader. An entry that
  became busy after the list was drawn is re-checked and kept with its reason,
  so an unreadable scan is drawn under a `SCAN_INCOMPLETE` heading rather than
  as a clean tree. Choosing Delete removes the ticked entries one per frame, so
  the window keeps drawing while it works: a **Cleaning up** modal shows a
  progress bar, `2 of 5` and the entry being removed, and it cannot be dismissed
  meanwhile (Esc and a click on the backdrop leave it up, because the removals
  are already underway). When the last entry has been looked at, a **Cleanup
  complete** modal says what the pass did - `Removed 3 of 5 item(s).`, one
  `Removed <entry>` line per entry taken off disk and one
  `Kept <entry: reason>` line per entry it refused - and OK (or Esc,
  or a click outside) dismisses it; the same report is written to the
  transcript. A kept entry is never dropped from that count, so a cleanup never
  reads as complete when the guards refused something - and the **Spec** tab
  carries **Create**
  (a dialog of the `/spec create` options: Name and Requirement, then the
  optional From research and Target folder, whose Create spec button waits for
  a valid spec ID and a filled requirement), **List** (this project's specs in
  the message window, as `/spec list`) and **Implement** (a picker of them with
  status and title that starts the chosen one as `/spec impl <spec-id>` does; a
  spec already implemented or verified is listed but cannot be chosen, because
  `/spec impl` refuses it). The **Research** tab after it, the last one before
  **Help**, carries **Create** (a dialog of the `/research create` options:
  Topic first, with the Name suggested from it, then Depth, Tier, Mode and
  Format with a hint per value, and under Advanced one Material tab per option
  group - Run, Sources, Models, Limits, Options - each saying when it has an
  error or how many fields it changes, holding a field for every flag the
  command takes (model options are dropdowns over the configured models, and
  only Ctrl+Enter or Start begins a run),
  over the option list itself rather than a copy of it, so a value the command
  would refuse is marked where it was typed and Start research waits for a
  valid research name and every field on every tab to be usable; the four
  options with a closed set of values (Depth, Tier, Mode, Format) are dropdowns
  over exactly those values, opened on the value the run uses when the flag is
  not given - `standard`, `full`, `tiered`, `report`, except that a competitive
  mode produces a `comparison-table` unless a format is named, so the Format
  dropdown follows the Mode it is under - so the field says what will happen
  rather than naming nothing, and a field left on it writes nothing, leaving the
  option out exactly as a typed command does, while picking another value writes
  it and picking the run's own value again takes the pick back (a format the
  mode's default makes a real choice, `report` under a competitive mode, is
  written rather than left out, because omitting it there produces the
  comparison table); any other blank field is the option left out too, so the
  run's configured default applies exactly as it does to a typed command) and
  **List** (this project's
  research items as a large Material dialog: a searchable, sortable table of
  every item's name, title with its topic, status and the day it was last
  written, including running runs, unreadable items and - behind a Show
  archived chip - archived ones, with a **View** button and a row menu (View
  deck, Open folder, Copy path, Update, Archive or Unarchive, Delete; Update
  and Delete ask first) against each row - Update runs `/research update <name>`,
  replaying the invocation the item recorded and rewriting its report, and View
  runs `/research open <name>`, showing that item's `RESEARCH.md` in a markdown
  viewer with the transcript's own renderer, headed by the item's status,
  source count and update time and its actions, with an outline of the
  report's headings and Ctrl+F find, which pages with
  PageUp/PageDown, moves a line at a time with the arrows and jumps to either
  end with Ctrl+PageUp/PageDown, its position shared with the wheel and the
  scroll bar; each button is named for the item it acts on, the `X` in the
  dialog's headline or `Esc` leaves both alone, and the table is re-read
  whenever the dialog opens - off
  the UI thread, so the dialog opens at once in a reading state and fills when
  the scan lands rather than freezing the window on a large collection, and
  its columns scroll sideways so the two buttons stay reachable in a window
  too narrow to hold them). A **Help** tab's **About** opens a
  Material dialog with the CodeMason lockup (dark or light to match the theme),
  the version and the repository link; the `X` in its headline, `Esc` or a click
  outside dismisses it, it fits the smallest window, and app shortcuts do not
  act behind it. A device error drops the frame instead of taking the window
  down: wgpu's default uncaught-error handler panics, so codemason installs its
  own before the first frame, and an out-of-memory acquire (`wgpu error: Out of
  Memory` on an integrated GPU) logs one throttled line and lets the next
  repaint retry, with the suppressed count carried into the next line that
  prints.
  Without a display
  (an SSH session) `cdmn` exits with a pointer to `cdmn run`
- **HTTP server** — axum-based REST + SSE API so any frontend can drive the agent
- **Projects** — every session belongs to a project: a local checkout with a
  name, an optional base model and, when it came from GitHub or GitLab, its
  remote. A session can run in its own `git worktree` at a branch
  (`/session new --branch`), and the session sidebar groups sessions by
  project and shows each session's pull/merge request count (`0` when it has
  none) and an icon for the execution backend it runs on (local, Docker,
  Podman, Kubernetes or remote) (`/project`, `cdmn project`). Rows carry a coloured
  attention dot (amber waiting, accent running, red failed, blue unread), and
  a project heading is drawn a fifth larger than the session titles under it
  with a tighter gap above it. Every agent row also starts with an activity
  spinner, and a session waiting on you (a permission prompt or a question)
  shows a bright yellow `!` just to the right of it
- **Session menu and Auto-fix** — right-click (or `m` on) a sidebar session
  for Open PR/MR, Auto-fix on/off, Auto-merge on/off, Open in (editor, file
  manager, terminal), Pin, Mark as
  unread, Rename, Fork, Move to section, Archive, Delete and, on a machine that
  can start one, a `Terminal` entry that opens a terminal at the session's
  worktree (a deleted worktree is reported in a dialog naming the path, not
  silently ignored). **Delete** asks about the session's own checkout: a session
  that works in its own worktree gets a `Delete its worktree and branch too`
  checkbox (`W` also flips it) beside the confirmation, unticked so the answer
  the dialog already asked keeps the default; ticking it removes the session,
  the checkout and the branch it had checked out, in that order. A checkout with
  uncommitted changes is kept and the status line says so, so the delete still
  happens and the work in it is not silently discarded - the checkout is then
  listed again in the Cleanup dialog, with its reason and its Force box. The
  terminal is the one your desktop actually runs, not a
  fixed guess: `$TERMINAL` / `$TERMCMD` win, then `xdg-terminal-exec` (which
  reads your XDG configuration), then the emulator named by
  `$XDG_CURRENT_DESKTOP` (`ptyxis` on GNOME 45+, `konsole` on KDE,
  `xfce4-terminal` on XFCE, ...), then `$TERM_PROGRAM`, then a fallback list.
  The terminal opens with a startup bash comment naming where it is -
  `# On branch: <branch>` at a project root, or `# This is an isolated worktree
  for the project <project root> on the branch: <branch>` for a session in its
  own git worktree - so its scrollback says which checkout it was opened in.
  Linux terminals print it from a plain `-c` shell, Windows `cmd` escapes its
  metacharacters, and macOS Terminal.app shows none.
  A session bound
  to a GitHub pull request or GitLab merge request (including GitHub
  Enterprise and self-managed GitLab) can run Auto-fix: it is woken when CI
  fails (a GitHub workflow that never started a job counts, read from the
  check suite), the branch
  conflicts, or a reviewer comments - an inline review comment, a review
  body, an empty `Changes requested` review, a pull request conversation
  comment, or a GitLab merge request note - and pauses after a set number
  of tries (`/autofix`). It also says the opposite case: once the forge
  reports the request mergeable and the poll finds nothing outstanding
  (checks green, no conflict, no unresolved review thread, no reviewer still
  asking for changes) it posts a one-line `PR #67 ready to merge` notice,
  once per commit, so a finished request is never silent. That same verdict
  also wakes the session, so the agent confirms and reports the commit that
  can land (it never merges - that is Auto-merge's or your call, and the wake
  stands down when Auto-merge is on); set
  `vcs.autofix.wake_on_green: false` to keep the notice and skip the turn.
  "Checks green" is
  evidence, not the absence of a failure: on GitLab the head commit needs a
  successful pipeline - a missing one, one for another commit, or a
  `manual`/`skipped` one is not a green verdict - because `mergeable` alone is
  also reported for a merge request whose pipeline is optional; on GitHub a
  just-pushed commit with no check run or status yet waits up to five minutes
  before it can be reported ready. That verdict
  is fail-closed - an unknown reviewer identity or an unreadable review-thread
  list is never reported as ready - and a plain conversation comment does not
  hold it back. A wake-up belongs to the request it was computed for: if the
  session is rebound (a background bind, `/autofix bind`, an unbind) before it
  is handled, it is dropped rather than delivered, so a CI failure or a comment
  about `#12` never lands in a session that now watches `#14`. `/autofix
  status` also says when a binding belongs to an archived session (`Session
  archived: nothing is watched...`), which the watcher skips, and binding a
  request that is already merged or closed says so instead of claiming a watch.
  A request the agent creates is watched from the
  start (`vcs.autofix.default_on: false` binds it unwatched). With
  **Auto-merge** on (session menu, `e`), that same ready verdict merges the
  request at the checked commit with the repository's default method and
  deletes its branch (never a fork's); the Auto-fix panel card shows
  `auto-merge on`. A wake-up prompt opens with Auto-fix's own instruction:
  anyone who can open a pull request chooses its title, so the title and the
  branch are quoted below the guard rail and never above it, and the headline
  carries only the trigger and the request number. Wake-up prompts quote
  reviewer and CI text verbatim, so an `@path` or `@url` in a comment is never
  expanded into the prompt, and they are bounded - each item cut at 2 KiB with
  a `... (cut)` marker, at most 20 items quoted, 16 KiB in all - with the
  items that did not fit counted in one `- N more not quoted` line, so a
  truncated quote cannot read as the whole story. A wake-up arrives in the
  transcript as one collapsed row - the prompt's first line with a chevron at
  its end - that opens to the rest of the prompt. Project

  headings and multi-selections
  (`v` or `Ctrl`+click) have their own menus; a project's `Properties` sets
  its description, the execution backend its new sessions use and their
  model, each falling back to the global setting. Each session row shows
  a pull-request icon with how many requests it has had, drawn purple once
  its newest request is merged (the same purple the request list gives a
  merged request; a merge is terminal, so it colours the icon whatever
  Auto-fix is doing with it) and red while that request cannot land - its CI
  failed or it conflicts with its target branch - with the row's card naming
  which. One card describes every session row: resting the pointer on a row
  opens it at the pointer, saying what the row is doing and, when the session
  has requests, listing them under a divider at its foot as Material list
  items - the state in a filled round container and again as a small badge
  beside the repository and number, with an error badge per reason a request
  cannot land (a second reason moves down a row rather than being dropped, and
  the number is never elided to make room for one), `+added -removed` in the
  theme's diff colours, and the
  `autorenew` icon on the one Auto-fix watches - five whole and any more
  scrolling, and a click, or the `PR/MRs` submenu, opens one in the browser.
  A request opened by `gh pr create` / `glab mr create` in a Bash call is bound
  to the session too, and a bare URL in a reply is drawn as a link
- **Pull request review** — `/review` reviews a GitHub pull request the way
  GitHub Copilot code review does: the built-in `general` agent, with every
  tool, reads the change in a temporary worktree checked out at the head commit
  and one `COMMENT` review is posted, a summary plus one inline comment per
  finding with a suggested change where it supplied replacement text. Reviews
  are off until `/review on`; `/review model <provider>/<model>` (or `model
  default`) picks the reviewing model, `/review model` and `/review status`
  show the model in effect and the last recorded review of the session's
  binding, and `/review [<number or URL>]` reviews a pull request on demand -
  with no argument, the one the session is bound to. The settings are
  `vcs.review` in the global config only, so a repository cannot turn reviews on
  or choose the model that reads its code. The review worktree lives under the
  worktree root's own `reviews/<project>-<id>/pr-<n>-<commit>` directory, so it
  never collides with a session worktree; Cleanup lists a leftover one as an
  orphan and leaves alone the one a live review holds. The GUI's
  **Agent > Setup > Reviews**
  dialog sets the reviewing provider/model (**Choose model...** opens the
  provider and model pickers; undefined uses the main model) and the
  **Auto-Review** switch. With the feature on, the Auto-fix
  watcher reviews each watched GitHub pull request once, by itself, the first
  time it sees it (a fork's only when asked); a review that fails is recorded
  and not retried on its own. A posted review's findings wake the bound session
  as review comments to fix, reply to and resolve, and an unresolved one holds
  back the ready verdict and Auto-merge until it is answered - as does a review
  that is due or still running. Every outcome is announced in the session that
  started the review, with the finding count and URL or the reason it failed.
- **Session management** — persistent conversation history stored in SQLite;
  list, resume, export-archive, and import sessions. A session's transcript can be
  aged out with `/db prune [--days N] [--dry-run]` (GUI) or `cdmn db prune`
  (CLI): messages older than the window are deleted and **the session itself is
  kept**, so an expired conversation stays listed and resumable with an empty
  transcript. A real prune asks for confirmation first and the dialog opens on
  `No`, so a stray `Enter` deletes nothing; `--dry-run` reports the count and
  deletes nothing at all. The default window comes from
  `storage.retention.message_days` (14 days), and setting
  `storage.retention.enabled: true` runs the same prune automatically at
  startup. Deleting rows returns their pages to SQLite's freelist, so the file
  does not shrink until a `VACUUM`, which needs exclusive access.
  Conversation *summaries* have their own clean-up: `/compact` replaces the
  history with a summary plus the retained tail, and each later compaction
  anchors on the previous summary, so only the newest one is meaningful.
  `/compact prune` deletes the superseded copies (`--all` for every
  summary behind a confirmation, `--dry-run` to only count) — see
  `docs/howtos/slashcommands/compact.md`
- **Permission system** — multi-layered defense-in-depth with hardwired rules
  (codeindex tools always allowed), configurable allow/deny/ask rules, 7-layer bash
  security, file-path guards, and YOLO mode for trusted environments. An
  unattended sub-agent gets a YOLO-equivalent scope **for its write-capable tools
  only**, and that set is derived per turn from the run's own offered tool
  surface against `READ_ONLY_PERMISSION_CATEGORIES`, which names every read
  category the registry declares (`file:read`, `codeindex`, `web`, `web:read`,
  `network`, `model`, `model:read`, `git:read`, `github:read`, `gitlab:read`,
  `cron:read`, `agent:read`, `team:read`, `task`, `system`, …). A pure
  inspection run (`explore`, a plan reviewer, a loop restricted to reads)
  therefore resolves an empty set and keeps the ordinary interactive prompt
  policy; an uncategorised `none` tool stays write-capable because it bypasses
  the permission layer entirely
- **Agent presets** — `general`, `build`, `plan`, `explore`, `ask` and the internal
  `title`/`summary` helpers, plus language and domain specialists (`rust-coder`,
  `python-coder`, `typescript-coder`, `fastapi-agent`, `security-auditor`,
  `test-writer`, `documenter`, `devops-agent`, `database-agent`, `frontend-agent`)
  with tailored system prompts
- **Custom agents** — user-defined agents via JSON (OASF format) or Markdown profiles
- **Project guidelines** — auto-loads `AGENTS.md` from the project root (and
  `~/.local/share/codemason/`) into the system prompt so agents follow project-specific
  conventions
- **MCP client** — Model Context Protocol support with auto-discovery of 18 known
  server types, stdio and Streamable-HTTP clients, and tool bridging; a server
  entry's `"type"` is optional and defaults to `stdio`, so a command-launched
  server needs no transport key (a config written back still carries an explicit
  `"type"`); a stdio server's stderr is piped and drained to the log at `debug`
  level instead of being inherited, so a server's startup banner, usage error or
  Node stack dump no longer lands in the middle of codemason's own console
  output - the lines stay available as
  `MCP server stderr [<server>]: ...` under `--log-level debug`, with credentials
  redacted line by line and the buffer capped so a chatty server cannot block its
  own handshake or grow it without bound; GUI commands
  (`/mcp` / `/mcp status`, `/mcp config`, `/mcp discover`, `/mcp connect <id>`,
  `/mcp disconnect <id>`, `/mcp remove <id>`) with durable global enable/disable state
  (`mcp_state.json`) and live connect/disconnect. `/mcp config` reports where
  codemason looks for MCP definitions (codemason-native, npm global, `PATH`, and the
  Claude/Cline/XDG registry directories), the count found at each location, and
  the servers discovered, naming the manifest that declares each one so a
  plugin- or connector-bridged server is distinguishable from a `codemason.json`
  entry. `/mcp remove <id>` deletes a configured server's `codemason.json` entry
  (every other key preserved) and clears its enable-ledger row; a bridged server
  is refused by name, because its definition belongs to its plugin or connector
  and is removed with `/plugins remove <id>` or `/connectors remove <id>`

- **ACP integration** — Agent Client Protocol support in both directions: an ACP
  **client** that drives Claude Code, Codex, or Gemini CLI as an external
  subprocess over JSON-RPC on stdio, and a **feature-gated, off-by-default ACP
  server** (`cargo build --features acp-server`; `cdmn acp-server`) that an
  ACP-capable editor (Zed, VS Code, JetBrains) attaches to, streaming the driven
  session's updates back as `session/update` notifications
- **Snapshot & undo** — file snapshots before edits so changes can be rolled back
- **Event bus** — internal tokio pub/sub for real-time UI updates across all components
- **Background agents** — spawn and run multiple sub-agents concurrently for parallel
  task execution, with REST API and GUI monitoring; `/spawn <agent> <prompt>`
  launches a **detached** fire-and-forget sub-agent that nothing ever waits on
  (no `list_agents` entry, not awaitable via `wait_agents`, result never
  injected into the chat); every completed sub-agent run (detached or not)
  also writes its FULL output to `log/subagents/<task-id>.md`, and the
  completion event carries the real loop `finish_reason` (`stop` /
  `truncation` / `length` / `cancelled` / `error`) so a provider-side cut is
  flagged in the Sessions pane instead of looking like a healthy finish.
  `new_agent` takes an optional `model` override in `provider/model`
  (preferred) or `provider:model` form, e.g.
  `anthropic/claude-sonnet-4-20250514` or `openai:gpt-4o`; omit it and the
  sub-agent inherits the session's model
- **Agent rows in the Sessions pane** — every agent (session, sub-agent,
  team or swarm leader, teammate), finished sub-agent and background shell
  task is a row under its session, each with a run/pause toggle and a trash
  can that ask before acting; a leader's Pause, Run and Delete cascade to its
  team, a teammate's menu approves or rejects a pending plan, and hovering a
  row shows its status, model, elapsed time, steps, task counts and messages;
  suspension is cooperative - the parked sub-agent finishes its in-flight
  LLM call or tool before idling (spec `agentui`)
- **Prompt inspector** — `/prompt` renders the assembled system prompt an agent
  would receive (primary or subagent mode, per-agent override, roster) with the
  effective tool surface — read-only, no LLM call
- **Tool-repeat guard** — after five consecutive identical tool calls the sixth is
  held for confirmation in interactive runs and auto-denied in unattended runs, so
  agent loops cannot hang replaying the same call (FR-044)
- **Code index** — automatic codebase indexing with tree-sitter parsing (14 grammars
  covering 50 language ids), full-text search via Tantivy, incremental updates via
  file watcher, and LLM-accessible tools; supports Rust, Python,
  TypeScript/JavaScript, Go, C/C++, Java, Kotlin, OpenSCAD, Terraform, HCL, CMake,
  Gradle (Groovy and KTS), Maven, and XML; enable/disable via `/codeindex on|off`,
  language filtering via `/codeindex lang <language>`; **semantic code graph** with
  `codeindex_godnodes` (top-N most-connected symbols), `codeindex_path` (shortest
  path between symbols), `codeindex_explain` (node metadata and edges), and
  `codeindex_communities` (community detection); graph built in the background
  via `/codeindex graph build` (phased lock discipline keeps search available
  during derivation; status-bar `idx`/`graph` busy indicators show progress)
- **Memory system** — structured SQLite store with full-text (FTS5) recall,
  automatic extraction, decay, compression, and knowledge graph support
- **Undo and redo** — `/undo` removes the last turn and restores the files it
  changed from a per-turn workspace snapshot; `/redo` puts both back
- **Usage statistics** — `/stats` and `cdmn stats` report tokens, cost and run
  time per model across sessions (`--days N`, `--project`, `--json`)
- **Your own slash commands** — a Markdown prompt template in
  `.codemason/commands/` or `~/.config/codemason/commands/` becomes `/<name>`
- **Formatters after edits** — opt-in `formatter` config section runs `rustfmt`,
  `gofmt`, `ruff`, `prettier` or a custom command on files the agent writes
- **Spec management** — `/spec` slash commands for creating, listing, searching,
  validating, and tracking specification lifecycles. The `SPEC.md`/`PLAN.md`
  round-trip is lossless for everything the lifecycle writer does not own: blank
  Requirement cells keep their column position, the writer's own dash
  placeholders read back as "none" instead of a requirement or dependency named
  `-`, a task-status update rewrites its rows in place instead of deleting the
  section after the task table, the frontmatter audit trail is read back rather
  than regenerated, keys the manager does not model (`research:`, custom keys)
  survive a save, a `#` comment inside a `reviewers`/`research`/`audit` list no
  longer truncates it, the block closes only on a line that is exactly `---`,
  multi-line `research:` lists parse, one unreadable spec no longer hides every
  other spec from discovery, and a rewrite is scoped to what the plan parser
  reads as tasks (the first task header in the Tasks section and rows with six
  or more cells), so an unrelated review table that merely mentions a task ID is
  left alone. Task completion times persist in the PLAN.md Status cell as RFC
  3339 UTC (`completed (2026-11-08T10:12:00Z)`) without adding a column, and
  `implemented -> in_progress` reopens a finished spec. `/spec list` accepts
  `--status <s>` and `--status=<s>` and rejects an unknown status or flag, a
  flag followed by another option, and an empty `--status=` rather than
  silently listing everything; `/spec status` reports the transition it
  performed; deleting the active spec deactivates it and `/spec deactivate`
  invalidates the cached prompt section. `/spec constitution` creates, shows
  or amends the project constitution (`specs/CONSTITUTION.md`), which
  `/spec plan` and `/spec validate` enforce through the Phase -1 gates when
  `sdd.constitution` is on; `/spec clarify` asks up to five questions about a
  spec's open questions and writes the answers into `SPEC.md`; `/spec analyze`
  checks, without writing anything, that `SPEC.md`, `PLAN.md` and `TASKS.md`
  agree, and `/spec impl` warns when it finds critical problems. `/spec jtbd` performs
  Jobs-To-Be-Done analysis on existing specs; `/spec update` regenerates
  `PLAN.md` and `TESTPLAN.md` from an edited `SPEC.md`; `/spec create` also emits a
  manual `TESTPLAN.md` test-plan artifact; `/spec govcreate` turns a system
  architecture document (URL or local file/folder) into a project, and
  `/spec reverse <owner/repo | URL>` fetches a public repo's metadata, root file
  tree, and README via the GitHub API, then asks the currently selected LLM model to
  generate a synthetic creation prompt. With the `/new` scaffold flags
  (`--language <lang> --type <type> [--stack <name>]`) the reverse prompt is steered
  towards a target language, app type, and framework stack, and `--folder <path>`
  scaffolds a real project (default: the current directory) while `--github` /
  `--gitlab` create a private remote and push it; `--create <name>` chains into
  `/spec create` to auto-generate a spec from the reverse-engineered prompt,
  written under the scaffolded project (`<folder>/specs/<name>/`) when
  `--folder` was used
- **Project scaffolding** — `/new --language <lang> --type <type>` scaffolds a
  new project in an empty directory: the codemason workspace (`.codemason/`, `specs/`,
  `log/`, `.gitignore`, `AGENTS.md`), a runnable hello-world artifact set for
  26 application languages (rust, python, go, typescript, ...) with
  library/cmdline/tui/gui layouts (plus a webapp HTTP server for the five web
  languages) plus sample-document stubs for 20 data,
  markup, and build formats (json, yaml, sql, cmake, maven, ...) covering every
  codeindex scanner language, optional
  stack layers (`--stack axum`), starter docs (`README.md`, `QUICKSTART.md`,
  `STATS.md`, `docs/`), git init + initial commit, and optional GitHub/GitLab
  remote creation + push (`--github`/`--gitlab`); progress streams live in the
  message window; also available as the `cdmn new` CLI subcommand
- **Research system** — `/research` slash command family and `cdmn research` CLI for
  structured information gathering (web search + local file cross-referencing) with
  self-contained dated report outputs (`research/<name>/RESEARCH-<YYYY-MM-DD>.md`
  plus the `CORPA-<YYYY-MM-DD>.md` QA companion, so a `/research update` re-run
  keeps the earlier run's report; an item created by an older codemason keeps its
  legacy undated `RESEARCH.md` / `CORPA.md`, and every read surface resolves
  whichever exists) and `GET/POST/DELETE /research` HTTP endpoints;
  concept/finding output limits (`--max-concepts`/`--max-findings`, `research.max_concepts`/
  `research.max_findings`), a topic-decomposition query limit (`--max-queries`,
  `research.max_queries`, default 20; `0` = unbounded), scholarly-engine control (scholarly backends are
  excluded by default; `--papers` includes them, `research.exclude_academic_engines`
  persists the exclusion), open-access toggles
  (`--oa-enable`/`--no-oa`), URL cloaking (`--url-cloak`) that defangs web
  source URLs in the `Sources` bullets and `References Index` so scanners do
  not flag them, a publication-age cut-off (`--age 30d|6m|2y`) that rejects
  sources older than the span - and undated sources with it - while appending
  the window's start date to every decomposed search query so the engines steer
  towards material inside the window, `mf_search` `exclude_engines` /
  `published_after` (an exact `YYYY-MM-DD` bound that Exa, Tavily and Serper
  honour server-side and the coarse `freshness` enum cannot express), and a
  per-engine progress table, drawn as a markdown table in the run's card, that
  breaks exclusions and fetch failures out by reason/cause (including its own
  `age` column). A run writes only to its progress card: the command line, the
  result, a failure and a refusal before it starts are all shown there.
  The report `title` is named by the LLM from the generated executive summary
  when the synthesis came from the model (seeded with the topic, normalised and
  capped at 80 characters), falling back to the truncated summary; `--format`
  selects the artifact - `report`, `executive-summary`, `comparison-table`,
  `source-bibliography`, `imrad` or `newsletter`, where `newsletter` emits only
  the reader-facing sections (topic, executive summary, top 10 implications,
  open questions, concepts, findings, findings relationship diagram) and drops
  the corpus scoreboard, research brief, search-query/engine blocks, data-quality
  sections, cross-references and references index. Beyond a run: site filters
  (`--site`, `--exclude-site`, `--prefer-sites`), export to PDF, DOCX, HTML,
  BibTeX and RIS (`/research export`), scheduled updates with change alerts
  (`/research schedule`), questions answered from an item's own sources
  (`/research ask`), plan review before searching (`--review-plan`),
  collections with shared instructions, pinned sources and tags
  (`/research collection`, `--collection`, `--tag`) and extraction tables with
  quote-checked cells (`/research extract`), each with its GUI in the Research
  List and viewer
- **Skills system** — loadable skill packs (bundled or custom YAML) that inject tools,
  prompts, and file context into agent sessions; also discovers the AgentSkills
  convention (`.agents/skills/` project and `~/.agents/skills/` user, a directory per
  pack with a `SKILL.md` declaring `name` and `description`), listable via `/skills`
  (or `/skill`) and loadable via `/skill <name> [args]` or the bare `/<name>` trigger,
  with an existing higher-scope pack winning a name clash. A skill's
  `allowed-tools` frontmatter restricts the run's tool surface; entries resolve
  against the registry **ignoring case** (`bash` names `Bash`), an `any` entry
  lifts the restriction entirely, and a retired or misspelt name is reported by
  name and skill rather than silently removing the capability
- **Plugin system** — load Codex-dialect (`codex-plugin.json` or the nested
  `.codex-plugin/plugin.json` the `openai/plugins` store ships) and Claude
  Code/Desktop-dialect (`.claude-plugin/plugin.json`) plugins — including
  multi-target trees that ship both nested manifests side by side (e.g.
  `mongodb/agent-skills`), which resolve to the Claude dialect — run their
  JavaScript entries on an embedded, budget-sandboxed engine (`rquickjs`, no
  Node/Deno required) behind a versioned `codemason` host API, and register their
  tools (`plugin_<id>_<tool>`) and slash commands; skill-only/MCP-only plugins
  (no JavaScript entry) install and load inertly, and their `skills` directories
  and `mcpServers` entries are bridged into the session (plugin skills join the
  skill-discovery roots — a plugin with no `skills` section but a conventional
  `skills/` directory, the Claude marketplace's default layout, contributes it
  too; plugin MCP servers connect as `<plugin-id>.<server>`);
  a plugin's slash commands are bridged too, including the Claude `commands/*.md`
  prompt commands (each injected as a user turn with `$ARGUMENTS` substituted),
  registered under their bare name or the namespaced `plugin:<id>:<name>` trigger
  and listed in the `/` menu and `/help`; plugin `agents/*.md` profiles join
  agent discovery (YAML frontmatter accepted, project agents win name clashes),
  and plugin-declared `hooks` fire on the matching session lifecycle events
  (both `pre_tool_use` and Claude's `PreToolUse` spellings accepted; the
  `hooks.json` file and the group `{matcher, hooks: [...]}` shape are read, a
  plugin hook gets `CLAUDE_PLUGIN_ROOT` and the Claude event JSON on stdin, and
  a blocking Stop hook can feed findings back before the turn ends).
  `/plugins codex` and `/plugins claude` open the Plugin Store dialog on each
  store's marketplaces (`StoreProvider` normalises the Codex and Claude document
  shapes), with a Codex / Claude switcher in its header. It is a wide three-pane
  dialog: a filter rail with a category list and a marketplace list, each row
  showing its entry count (the category list carries `ALL`, an `Installed`
  pseudo-category that lists the plugins already installed, then the index's
  categories); rich result rows showing each plugin's name, version, the
  **marketplace it came from** (the added marketplace's name, or the store label
  for the base endpoint), description and tags, with an Install button; and a
  details pane for the highlighted plugin (version, marketplace, source and
  homepage). The search query, category and marketplace filters compose, and the
  results are sorted alphabetically by plugin id (case-insensitive); a launch may
  pre-select a category with `--category <name>`. The footer shows `N of M` and a
  Refresh button (`--refresh` does the same at launch); the plugin and connector
  indexes are prefetched into an in-memory cache at startup, so the dialogs open
  populated. Hints are tooltips. Keys: `Tab` changes pane, `Up`/`Down` move,
  `Enter` installs, typing searches, `Esc` clears the search, then closes;
  `/plugins add` also accepts a
  `git+<https-url>#<ref>[:<subpath>]` git source; a freshly installed plugin is
  recorded enabled and loads in every open project (no JavaScript runs during
  the install); managed through
  `/plugins list|add|remove|enable|disable|test|stores|marketplace|help` in the GUI
  (`/plugins list [--verbose]` opens an interactive table panel with the capability
  blocks listed at the end; `Space` toggles the highlighted plugin's enabled state) and
  the `cdmn plugins <sub>` CLI (`/plugins marketplace show` and `/plugins marketplace <codex|claude> list` list the marketplaces configured for each store,
  one section per store with a name/url/description table; `/plugins marketplace <codex|claude> add <source>` registers an additional marketplace from an
  `owner/repo` slug, an SSH remote, an `https://` URL, or a local directory, in the
  user-global `plugins.stores.marketplaces`, and the Plugin Store fetches and
  merges every configured marketplace into the one dialog); a loaded index also has
  each plugin's own version and description resolved from its manifest in the
  background (the vendor listings omit them, Codex especially); `plugins.enabled:
  false` makes the subsystem inert

- **Connector system** — a Claude-connector-equivalent catalogue of named
  integrations (Google Drive, Slack, GitHub, Git, Postgres, Puppeteer, and the
  wider community catalogue) that reach an external system through one or more
  MCP servers; a connector is a catalogue entry (display name, category, auth
  shape, and one or more servers) on top of the MCP transport codemason already
  speaks. Managed through the thirteen-subcommand `/connectors` family
  (`list [--verbose] [--category <name>]`,
  `claude [query] [--category <name>] [--refresh]`, `add <id|source> [--force]`,
  `remove <id>`, `enable <id>`, `disable <id>`, `connect <id>`,
  `disconnect <id>`, `auth <id>`, `test <id>`, `stores [--check]`,
  `marketplace show|claude list|add|remove`, `help`) in the GUI and the
  `cdmn connectors <sub>` CLI. `/connectors claude` opens the Connectors
  dialog, the same wide three-pane layout as the Plugin Store without the store
  switcher: a filter rail with a category list (`ALL`, an `Installed`
  pseudo-category, then the catalogue's categories) and a marketplace list, each
  row with its entry count; result rows showing the connector's name, category,
  description and tags with an Install button; and a details pane showing the
  connector's sign-in badge, the scopes it requests, its credential name (never
  the value), its MCP servers and its source. The footer shows `N of M` and a
  Refresh button; the catalogue is prefetched at startup, so the dialog opens
  populated. Every connector list (`list`, `claude`, `search`) is sorted
  alphabetically by connector id (case-insensitive) and the filters narrow the
  already-sorted rows. The keyboard works as in the Plugin Store (`Tab` changes
  pane, `Up`/`Down` move, `Enter` installs, typing searches, `Esc` clears, then
  closes) and hints are tooltips. The dialog merges the base catalogue endpoint
  and every marketplace added with `/connectors marketplace claude add`, and fills
  each entry's blank description from its own repository manifest in the
  background),
  `/connectors test <id>` runs an isolated connect-and-invoke harness
  that never touches the live session, and `/connectors stores [--check]`
  reports each catalogue endpoint and its provenance. Connectors install
  enabled; `enable` connects their servers now in a running session.
  `connectors.enabled: false` makes the subsystem inert

- **Automations** — jobs that run an agent on a schedule, for a webhook or by
  hand (spec `openhands` FR-013, FR-014, FR-018, FR-033). Each due time starts
  one run, however many windows and servers are open, and survives a restart. A
  repeating job without `directory` runs once in each folder an app or server was
  started in; set `directory` to have it run once, in that folder and with its
  config. The job's agent runs its commands in the job's execution backend, and an
  unknown backend fails the run instead of using the host. Sub-agents of a sandboxed
  job work in the same backend. A public webhook ingress
  (`POST /auto/<id>`) starts a run with the request body as context. Every run is
  kept with its trigger, times, outcome, reason, backend and output, and can
  notify Slack/GitHub/Linear/Notion/a generic webhook. Managed through
  `/automation [list]`, `/automation runs <id>`, `/automation run <id>`,
  `/automation help` in the GUI, `cdmn automation list|runs <id>|run <id>` on
  the CLI, and `GET /automation`, `GET /automation/runs/{id}`,
  `POST /automation/{id}/run` over HTTP. `automation.enabled: false` (or an
  absent block) switches them all off
- **Workflows** - a saved multi-agent process in one JSON file
  (`.codemason/workflows/<name>.json`): agent, command, check and approval
  steps, links between them, limited retries and human approval, with runs that
  survive a restart. The app has an editor (`/workflow edit`, `/workflow new`)
  and a live view of a run (`/workflow view`). Managed through `/workflow` in the GUI and
  `cdmn workflow list|show|validate|run|runs|status|approve|reject|cancel|resume`
  on the CLI (exit codes 0, 1, 2, 3 and 130). See SPEC.md section 19H
- **OpenAPI 3.1 contract and typed client** — the REST API is described by an
  OpenAPI 3.1 document served at `GET /openapi.json`, rendered from a single
  route table in the server crate so it cannot drift from the served routes; a
  companion test asserts the table and the router agree in both directions. The
  same table generates a dependency-free typed TypeScript client
  (`docs/openapi/codemason-client.d.ts`), emitted from the CLI with
  `cdmn openapi --client`. The document carries no runtime data or secrets,
  so `/openapi.json` is public while every described operation declares the
  native bearer security scheme
- **OpenAI-compatible surface** — an inbound `POST /v1/chat/completions` and
  `GET /v1/models` adapter over the same `SessionProcessor` agent loop, behind
  the native bearer token (FR-003, FR-024). `stream:false` returns an OpenAI
  `chat.completion` JSON object; `stream:true` streams `chat.completion.chunk`
  `text/event-stream` events terminated by `data: [DONE]` (FR-011, FR-012).
  Enable it with `openai.enabled` plus an `openai.token`; enabling it without a
  token makes `cdmn serve` refuse to start the surface rather than serve it
  unauthenticated (FR-032). Permission checks are preserved on both paths
  (FR-038).
- **Input queue** — the GUI input field stays editable while the primary agent
  executes: each `Enter` appends the message to a bounded FIFO queue (default 32
  entries, configurable via `input_queue_capacity`), a two-digit counter appears
  before the prompt, and the oldest entry runs at each turn boundary; control it
  with the `Alt+Q` menu (`Next` / `Stop` / `Clear` / `Show`, navigated with
  `Up`/`Down`/`Enter`) or `/queue [list|clear|next|help]`; every entry listed
  above the prompt opens with its own delete cross, just before its text, so one
  queued prompt can be dropped without opening the menu, and the `Show` row opens
  a scrollable panel of the queued entries where `Enter` moves the highlighted
  entry one step toward the front and `Del` removes it
- **Teams & Swarms** — multi-agent coordination with named teammates, shared task lists,
  mailbox messaging, and swarm decomposition for parallel work (`/swarm <prompt>`);
  dependent subtasks receive their predecessors' results, and a finished swarm's
  results are combined into one answer

- **Autopilot mode** — autonomous operation with configurable iteration limits and
  permission auto-approval (`/autopilot on [--max-tokens N] [--max-time N]`), or a
  one-keystroke `Alt+O` toggle that drives the same state machine with a default
  1800-second limit so a stray chord cannot start an unbounded run; the status bar
  shows an `AUTO` chip while it runs, and clicking the chip turns autopilot off
- **Config error reporting** — actionable JSON parse diagnostics showing file path,
  line, column, problematic source line, and caret marker
- **UI internationalisation** — opt-in locale message catalog (English fallback
  for any missing key) for the status-bar labels, the `/help` header, and panel
  footers, configured via the `i18n` config section or the `/i18n on|off|status|list|<locale>` command; a non-English ambient `LANG` with an
  installed catalog enables it automatically

## Installation

### From source

```bash
git clone https://github.com/thawkins/codemason.git
cd codemason
cargo build --release
# Binary is at target/release/cdmn
```

Requires Rust 1.95+ (edition 2024; the pinned toolchain is `stable`). The
floor is declared once as `rust-version` in the workspace manifest and
inherited by every crate.

Incremental compilation is disabled workspace-wide (`.cargo/config.toml` sets
`[build] incremental = false`, and `[profile.dev]` / `[profile.test]` repeat it)
because the configured `sccache` wrapper cannot cache incremental artifacts, so
the cache only consumed disk. Expect full rebuilds; [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) records the
measured cost of each step on the reference machine - clean 5 s, release build
11 m 22 s / 2.26 GiB, debug build 2 m 26 s / 2.86 GiB, the full test suite
8 m 30 s / 15.54 GiB (that run compiles every test binary from scratch; the
re-run that reused them took 6 m 55 s and 0.02 GiB), and a coverage run
14 m 56 s / 17.16 GiB. The same report carries the line-coverage figures:
**87.32% of 207,677 instrumented lines**, with 16 of the 18 crates above 85%
(the two below are `codemason-connectors` at 84.53% and the CLI presentation
binary; per-crate table in [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md)).
`df` understates the artifacts on btrfs - `du` put the target tree at 52 GiB
against the 38.6 GiB the `df` deltas account for - so treat the per-step
deltas as trend and `du` as size.

Every crate builds **one** integration-test binary from its `tests/` tree
(`autotests = false` plus a single `[[test]] name = "all"` that `#[path]`-includes
each `tests/test_*.rs` file), so a full run links one target per crate plus one for
the root package (`ls crates/*/tests/all.rs tests/all.rs` lists them) instead of one
per test file.
Tests run under [cargo-nextest](https://nexte.st) (`.config/nextest.toml`): every
test gets its own process, so a wedged test cannot block its neighbours. Run one
file by filter:

```bash
cargo nextest run -p codemason-app-core -E 'test(test_slash_commands::)'
cargo test --workspace --doc   # doc tests: nextest does not run them
```

## Quick Start

```bash
# Configure an API key
export ANTHROPIC_API_KEY="sk-..."
# or
export OPENAI_API_KEY="sk-..."
# or (for Azure AI Foundry)
export AZURE_AI_FOUNDRY_API_KEY="sk-..."
# or (for Generic OpenAI API provider)
export GENERIC_OPENAI_API_KEY="sk-..."
# or (for OpenRouter)
export OPENROUTER_API_KEY="sk-or-..."

# Launch the desktop GUI
cdmn

# Run a one-shot prompt
cdmn run "Explain this codebase"

# Check that the install is ready (no model or tool is invoked)
cdmn run --dry-run "hello"

# Start the HTTP server only
cdmn serve --addr 127.0.0.1:9100
```

Use OpenRouter models directly from the CLI:

```bash
cdmn run --model openrouter/anthropic/claude-sonnet-4 "Refactor this function"
```

Generic OpenAI-compatible endpoint (including custom port) can be configured in
`codemason.json`:

```json
{
  "provider": {
    "generic_openai": {
      "env": ["GENERIC_OPENAI_API_KEY"],
      "api": { "base_url": "http://127.0.0.1:8080" }
    }
  }
}
```

## Usage

```
cdmn [OPTIONS] [COMMAND]

  run          Execute agent with prompt
  serve        Start HTTP server only
  session      Manage sessions
  models       List available models
  config       Show resolved configuration
  research     Manage research items under `research/`
  stats        Show usage and cost per model across sessions (the `/stats` command)
  spec         Run spec commands from the CLI (the `/spec` slash-command parity surface)
  new          Scaffold a new project in the current directory (the `/new` command)
```

With no command, `cdmn` opens the desktop GUI. Run `cdmn --help` for
the full list of commands and options, and `codemason <command> --help` for one
command.

`cdmn run --dry-run` is the fastest way to confirm a machine is set up: it loads
config, resolves the provider, lists the registered skills and tools by category, and
connects MCP servers, then prints a `READY` / `WARNING` / `BLOCKED` verdict.

## Configuration

codemason reads configuration from `codemason.json` in the `.codemason/` directory, layered
over `~/.config/codemason/codemason.json`. When `XDG_CONFIG_HOME` is set, the global file is
`$XDG_CONFIG_HOME/codemason/codemason.json` on every platform, Windows included; `HOME` and
`XDG_DATA_HOME` likewise move codemason's home-directory and data folders.

A repository's `.codemason/codemason.json` is untrusted input, so `Config::merge_project`
strips the privileged keys a project may not set: `yolo`, permission allow-rules,
`bash` allow/deny lists, `dirs` allow/deny lists and allowed roots,
`hooks`, `openai`, `mcp` (stdio servers spawn subprocesses with no prompt), `acp`
(agents spawn verbatim and it controls the editor-facing server), and every
provider's `api` block (which redirects the credential and prompt stream). These must
live in the user-global config. Rejected keys are logged at `warn!`.

```jsonc
{
  "provider": {
    "anthropic": {
      "thinking": { "enabled": true, "level": "low" },
      "models": {
        "claude-sonnet-4-20250514": {
          "thinking": { "enabled": true, "level": "high", "budget_tokens": 16000 }
        }
      }
    }
  },
  "defaultAgent": "general",
  "permission": [
    { "permission": "file:write", "pattern": "src/**", "action": "allow" }
  ],
  "memory": {
    "retrieval": { "max_memories_per_prompt": 100, "max_memory_tokens": 4000 }
  },
  "compaction": {
    "auto": true,
    // Trigger above this fraction of the model's context window. Used exactly
    // as written, so 0.5 means 50%; the 70% floor applies only to the
    // buffer fallback (when threshold is null).
    "threshold": 0.7,
    "buffer": 0.10,
    "keep": { "tokens": 0.20 },
    // Optional: route compaction to a fast/cheap model instead of the
    // session's primary model. Default: session model.
    // "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" },
    // Optional: cap summary output tokens (default 1500) and per-tool-output
    // truncation in the compaction prompt (default 2000).
    // "summary_tokens": 1500,
    // "tool_output_max_chars": 2000
  },
  // Execution backend (spec `openhands` FR-001, FR-026). Omitted = `local`
  // (host execution, FR-019). `backends` declares the registry entries the
  // `/backend` switcher and the container backend read; `credentials` names
  // encrypted-store credentials injected as container env vars at spawn time
  // (the value is never in this file; FR-010).
  "execution_backend": "podman",
  "backends": [
    { "id": "sandbox", "name": "Podman sandbox", "kind": "podman",
      "image": "ghcr.io/yourorg/codemason-sandbox:latest", "workspace": "/projects",
      "credentials": ["EXAMPLE_API_KEY"] }
  ],
  // LLM security analyzer (spec `openhands` FR-006, FR-017). Opt-in; a
  // tightening-only layer over the static permission rules.
  "security_analyzer": {
    "enabled": true,
    "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" }
  },
  // Drift watcher (spec `driftwatch`). Off by default, read from the user-global
  // config only, and `base_url` must be a loopback address.
  "drift_watch": {
    "mode": "log",
    "base_url": "http://127.0.0.1:8000",
    "model": "typed-decisions",
    "every_steps": 5
  },
  // OpenAI-compatible inbound surface (spec `openhands` FR-012, FR-024,
  // FR-032). When `enabled` is true a `token` (or the ambient `CODEMASON_TOKEN`)
  // is required or `cdmn serve` refuses to start the surface.
  "openai": {
    "enabled": true,
    "token": "sk-codemason-local"
  },
  // UI internationalisation (spec `openhands` FR-027). Opt-in; a non-English
  // ambient `LANG` with an installed catalog enables it automatically.
  "i18n": {
    "enabled": true,
    "locale": "fr"
  },
  // Plugin subsystem (defaults shown). `enabled: false` makes the whole
  // subsystem inert (no discovery or loading).
  "plugins": {
    "enabled": true,
    "max_execution_ms": 5000,
    "max_entry_ms": 10000,
    "max_memory_mb": 64
  },
  // Connector subsystem (defaults shown). `enabled: false` makes the whole
  // subsystem inert (no discovery, catalogue fetch, or connection).
  "connectors": {
    "enabled": true,
    "store_dir": null,
    "stores": {
      "timeout_ms": 10000,
      "max_index_bytes": 2097152,
      "cache_ttl_secs": 3600
    },
    "credentials": {}
  },
  // Automations: jobs that run an agent on a schedule or for a webhook (spec
  // `openhands` FR-013, FR-014, FR-018, FR-033). User-global config only.
  "automation": {
    "enabled": true,
    "run_history_cap": 500,
    "scheduler_tick_secs": 30,
    "automations": [
      {
        "id": "on-issue",
        "agent": "general",
        "prompt": "Triage issue {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "local",
        "dispatch": [
          { "kind": "slack", "url": "https://hooks.slack.com/...", "token_env": "SLACK_BOT_TOKEN" }
        ]
      },
      {
        "id": "nightly",
        "trigger": { "kind": "schedule", "schedule": "every 24h" },
        "directory": "~/Projects/site"
      }
    ]
  }
}
```

See the full configuration schema in [SPEC.md](SPEC.md) and the automation
manual in [docs/howtos/slashcommands/automation.md](docs/howtos/slashcommands/automation.md).

## Custom Agents

You can define your own agents as JSON files using the
[Open Agentic Schema Framework (OASF)](https://oasf.agntcy.org/) standard.
Place them in:

- `~/.codemason/agents/` — user-global (all projects)
- `~/.config/codemason/agents/` — user-global (all projects; XDG config location,
  takes priority over `~/.codemason/agents/`)
- `.codemason/agents/` — project-local (this project, highest priority)

codemason loads them automatically at startup. Use `/agents` to list loaded agents
and view diagnostics, or `/agent` to open the interactive picker (custom agents
are marked with a yellow `[custom]` badge).

See [docs/howtos/custom-agents.md](docs/howtos/custom-agents.md) for the full schema
reference, template variables (`{{WORKING_DIR}}`, `{{FILE_TREE}}`, `{{AGENTS_MD}}`,
`{{DATE}}`), permission rules, and worked examples — the manual carries a
complete minimal OASF document and a security-reviewer profile you can copy
straight into `.codemason/agents/`.

## Project Scaffolding

Scaffold a brand-new, agent-friendly project in an empty directory with one
command:

```bash
# In the GUI
/new --language rust --type cmdline

# CLI
cdmn new --language rust --type cmdline
```

The command validates the directory is empty, generates the codemason workspace
(`.codemason/`, `specs/`, `log/`, `.gitignore`, `AGENTS.md`), a runnable
hello-world artifact set for `rust`/`python`/`go`/`typescript` in
`library`/`cmdline`/`tui`/`gui`/`webapp` layouts, starter documentation (`README.md`,
`QUICKSTART.md`, `STATS.md`, `docs/`), initialises git with an initial
commit, and — with `--github` or `--gitlab` — creates a private hosting
repository, sets it as `origin`, and pushes.

```bash
# Add a framework stack (Rust: axum, warp, raylib, gtk4, ratatui; `/new help` lists them all)
cdmn new --language rust --type cmdline --stack axum

# Create the project on GitHub or GitLab (mutually exclusive)
cdmn new --language python --type library --gitlab
```

See [`docs/howtos/newproj.md`](docs/howtos/newproj.md) for the full manual; `/new help`
prints the registry-derived accepted-value lists.

## Teams

Teams let one lead session coordinate multiple teammates with shared tasks and
mailbox messaging.

Quick flow:

- Create a team: `/team create <name>` (or `team_create`)
- Spawn teammates: `team_spawn`
- Add/list/claim/complete tasks: `team_task_create`, `team_task_list`,
  `team_task_claim`, `team_task_complete`
- Communicate: `/team message ...` or `team_message`, plus `team_read_messages`
- Reset/close/delete team state: `/team clear`, `/team close`, `/team delete <name>`
- Cleanup when finished: `/team cleanup` or `team_cleanup`

Docs and examples:

- How-to manual: [`docs/howtos/teams.md`](docs/howtos/teams.md)
- Blueprints: [`docs/howtos/slashcommands/blueprints.md`](docs/howtos/slashcommands/blueprints.md)
  (`/blueprints list` shows the team blueprints installed locally)

## Architecture

The project is a Cargo workspace built from 19 crates plus the root `codemason`
binary package:

| Crate                     | Purpose                                                                  |
| ------------------------- | ------------------------------------------------------------------------ |
| `codemason-agent`          | Agent/runtime layer: sessions, orchestration, MCP, memory, tool registry |
| `codemason-app-core`       | Frontend-neutral application core: `App` state, key handling, slash commands |
| `codemason-bench`          | Benchmark runner shared between the GUI and the CLI                      |
| `codemason-codeindex`      | Indexing: tree-sitter parsing, SQLite store, Tantivy FTS, file watcher   |
| `codemason-config`         | Configuration types, defaults, and parsing                               |
| `codemason-connectors`     | Connector catalogue, store, providers, MCP bridge, `/connectors`       |
| `codemason-gui`            | egui desktop frontend: dockable panes, native dialogs, craft-keymap shortcuts |
| `codemason-llm`            | Provider clients and model registry (every built-in provider + Model Router) |
| `codemason-plugins`        | Codex/Claude dialect plugins, sandboxed JS runtime, `/plugins`         |
| `codemason-research`       | Web/local research gathering, synthesis, dated report output             |
| `codemason-server`         | Axum HTTP routes and SSE streaming                                       |
| `codemason-specs`          | Spec lifecycle: discovery, validation, review, archival, JTBD            |
| `codemason-storage`        | SQLite storage, snapshots, encrypted credentials                         |
| `codemason-surface`        | Shared helpers for the plugin/connector command surfaces                 |
| `codemason-tools-core`     | Core shell, file and search tools                                        |
| `codemason-tools-extended` | Extended document, web, memory and codeindex tools                       |
| `codemason-tools-vcs`      | Git, GitHub and GitLab tool surface                                      |
| `codemason-types`          | Shared IDs, events, messages and sanitization primitives                 |

The binary entry point (`src/main.rs`) wires these crates together behind a clap CLI.

```
User Input
    │
    ▼
┌──────────┐    ┌──────────────┐    ┌──────────────┐
│   GUI    │◄──►│  Event Bus   │◄──►│ HTTP Server  │
└────┬─────┘    └──────┬───────┘    └──────┬───────┘
     │                 │                   │
     ▼                 ▼                   ▼
┌─────────────────────────────────────────────┐
│              Session Processor              │
│  (agent loop → LLM call → tool execution)  │
└──────────────────┬──────────────────────────┘
                   │
         ┌─────────┼─────────┐
         ▼         ▼         ▼
    ┌─────────┐ ┌──────┐ ┌────────┐
    │Provider │ │Tools │ │Storage │
    │(LLM API)│ │      │ │(SQLite)│
    └─────────┘ └──────┘ └────────┘
```

## Performance

Criterion benchmarks ship with `codemason-agent`, `codemason-bench`, `codemason-codeindex`,
`codemason-research`, `codemason-server`, `codemason-storage`, and `codemason-app-core`. They
run in CI only, in the `CI Benchmarks` workflow
([`.github/workflows/ci_benchmarks.yml`](.github/workflows/ci_benchmarks.yml), started by hand
from the Actions tab); no local step runs them. See
[`docs/userdocs/bench.md`](docs/userdocs/bench.md) for the benchmark runner and
[`docs/howtos/slashcommands/bench.md`](docs/howtos/slashcommands/bench.md) for the
`/bench` command family.

Key optimisations include:

- **DashMap** replaces `RwLock<HashMap>` in the orchestrator, reducing lock contention
- **LRU file-read cache** (256-entry, mtime-keyed) avoids redundant disk I/O
- **Rayon parallel glob** walk for large directory trees
- **Incremental snapshots** store only changed files (via `similar` diffs)
- **Async storage writes** via `tokio::task::spawn_blocking` keep the executor free
- **Phased-lock code-index graph build** on a dedicated OS thread keeps FTS search
  available while the semantic graph is derived

## Project Status

**v1.0.191** — The core architecture, tool system, GUI, HTTP server, memory system,
teams/swarm coordination, spec
management, skills system, research system, plugin and connector systems, pluggable
execution backends, ACP integration, automations, and multi-layered
security are functional and under active development. Telemetry export and the
agent-loop profiler were removed in this cycle, with the crates only they used;
plugin and connector usage counters stay, because they drive the auto-unload
circuit breaker.

**See [CHANGELOG.md](CHANGELOG.md) for the release-by-release history of every
feature, fix, and change.**

Related documents:

- [SPEC.md](SPEC.md) — the full specification and requirement history (incl. §21.4
  on the one-test-binary-per-crate layout)
- [STATS.md](STATS.md) — line, file, test and per-crate composition statistics
- [docs/BUILDSTATS.md](docs/BUILDSTATS.md) — measured build, test and coverage time/disk cost
- [QUICKSTART.md](QUICKSTART.md) — the guided feature tour
- [GUI-QUICKSTART.md](GUI-QUICKSTART.md) — running and driving the desktop GUI
- [docs/howtos/](docs/howtos/) — one how-to manual per subsystem
- [docs/howtos/tools/INDEX.md](docs/howtos/tools/INDEX.md) — the full tool catalog
- [docs/reports/testconsolidation-review.md](docs/reports/testconsolidation-review.md)
  — the test-binary consolidation review and rollout record

## Origins

codemason began as a fork of [ragent](https://github.com/thawkins/ragent), a
terminal (TUI) coding agent by the same author, and has since been rebuilt
around a desktop GUI, a frontend-neutral application core and its own plugin,
connector and execution-backend systems. It is also an ongoing exercise in
writing a large Rust application.

## License

MIT

The GUI embeds font software: the Hack Bold font
(`crates/codemason-gui/assets/fonts/Hack-Bold.ttf`, Hack v3.003, Source Foundry;
MIT and Bitstream Vera licences), the Roboto Flex Regular and Medium fonts
(`crates/codemason-gui/assets/fonts/RobotoFlex-Regular.ttf`,
`RobotoFlex-Medium.ttf`, static instances of Roboto Flex, The Roboto Flex
Project Authors; SIL Open Font License 1.1), the Inter Regular and Inter
SemiBold fonts (`crates/codemason-gui/assets/fonts/Inter-Regular.ttf`,
`Inter-SemiBold.ttf`, Inter 4.1, The Inter Project Authors; SIL Open Font
License 1.1), the Material Symbols Rounded icon font
(`crates/codemason-gui/assets/fonts/MaterialSymbolsRounded.ttf`, a static
subset, Google; Apache License 2.0) and egui's
default fonts (Hack Regular, Noto
Emoji under the SIL Open Font License 1.1, Ubuntu Light under the Ubuntu Font
Licence 1.0, and the MIT-licensed emoji-icon-font). The full notices are in
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt), which every package ships:
`/usr/share/doc/codemason/THIRD-PARTY-NOTICES.txt` in the `.deb` and `.rpm`, the
install folder for the Windows `.msi`, and `/usr/local/lib/codemason/` for the
macOS `.pkg`.
