<p align="center">
  <img alt="The codemason window with its About dialog: the CodeMason logo and the version" src="assets/screens/codemason-gui-about.png">
</p>

<p align="center">
  <b>A desktop AI coding agent, written in Rust, shipped as one binary.</b><br>
  <a href="GUI-QUICKSTART.md">GUI quick start</a> ·
  <a href="QUICKSTART.md">Guided tour</a> ·
  <a href="docs/howtos/">How-tos</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

codemason reads, writes and tests code with the model you choose, cloud or
local. You work in a native desktop window; the same agent also runs from the
command line, as an HTTP server and inside your editor.

## Highlights

- **Any model** - 16 provider integrations, including Anthropic, OpenAI, Gemini,
  Copilot, Bedrock, Azure, OpenRouter and Ollama. With nothing configured, a
  local model is preferred.
- **Real tools, with guard rails** - files, shell, git, GitHub, GitLab, web and a
  code index, behind per-category permissions and checked shell commands.
- **Many agents at once** - parallel sessions, background agents, teams that share
  a task list, and workflows you draw on a canvas.
- **One map of it all** - the session map shows every active session with its agents, pull
  requests, loops and spec runs, and takes you to what waits for you.
- **Room for big screens** - drag sessions, workflows, diff, context, log, task and
  other panels out into windows of their own, across a large monitor or several.
- **Less context spent on tools** - lazy tool loading sends a small core set and lets
  the model load the rest when it needs them; GCF encoding shrinks JSON tool results
  without losing data. Both are opt-in: `/tools lazy on`, `/gcf on`.
- **Safe to try** - undo the last turn with its file changes, and run a session's tools in Docker, Podman or
  Kubernetes instead of on your machine.
- **Local window, remote work** - point a session at a codemason server on another
  machine. The turn runs there; its text, tool calls and permission requests show up
  live in your window, and your approvals go back
  ([how-to](docs/howtos/sandbox-backends.md#36-the-remote-backend)).
- **Works with other agents** - over the Agent Client Protocol (ACP), hand turns to
  Claude Code, Codex or Gemini CLI and follow them in the same window, or serve
  editors such as Zed (an optional build feature; [how-to](docs/howtos/acp.md)).
- **Follow-through** - reviews pull requests, and Auto-fix wakes a session when CI
  fails or a reviewer comments.
- **Research** - compares products, tracks topics and writes sourced reports.
- **Extensible** - MCP servers, Claude and Codex plugins, connectors, skills,
  custom agents and scheduled jobs.

## Screenshots

![The codemason window: sessions on the left, a conversation with an inline diff on the right](assets/screens/codemason-gui-main.png)

**The main window** - sessions by project, and a conversation with its changes inline

| | |
| --- | --- |
| ![Workflow editor](assets/screens/codemason-gui-workflow.png) | ![Research comparison](assets/screens/codemason-gui-research.png) |
| **Workflows** - agents, commands, checks, lists of work and approvals as steps | **Research** - alternatives scored by what matters to you |
| ![Context panel](assets/screens/codemason-gui-context.png) | ![Provider setup](assets/screens/codemason-gui-provider.png) |
| **Context** - what the next request sends, by category | **Providers** - cloud and local, set up in the window |

## Installation

Ready-made packages for Linux (`.deb`, `.rpm`), Windows (`.msi`) and macOS (`.pkg`)
are on the [releases page](https://github.com/thawkins/codemason/releases).

### From source

Requires Rust 1.95 or newer.

```bash
git clone https://github.com/thawkins/codemason.git
cd codemason
cargo build --release   # the binary is target/release/cdmn
```

On Linux a second program, `cdmn-desk`, lets a model look at windows that you choose. The app
runs without it. To build it, install the PipeWire headers and clang
(`libpipewire-0.3-dev libclang-dev` on Debian and Ubuntu, `pipewire-devel clang-devel` on
Fedora), run `cargo build --release -p codemason-desk`, and keep it in the same folder as `cdmn`.
The packages contain it. On the releases page it is also a file of its own,
`cdmn-desk-<version>-linux-x86_64`; rename that to `cdmn-desk`.

## Quick start

```bash
export ANTHROPIC_API_KEY="sk-..."     # or set up any provider in the window

cdmn                                  # open the desktop window
cdmn run "Explain this codebase"      # run one prompt
cdmn run --dry-run "hello"            # check the setup, without calling a model
cdmn serve --addr 127.0.0.1:9100      # start only the HTTP server
```

`cdmn --help` lists every command. Settings live in `codemason.json`, in
`~/.config/codemason/` for you and in `.codemason/` for a project; see the
[configuration guide](docs/howtos/config.md).

## Learn more

| Document | What it covers |
| --- | --- |
| [GUI-QUICKSTART.md](GUI-QUICKSTART.md) | Running and driving the desktop window |
| [QUICKSTART.md](QUICKSTART.md) | A guided tour of every feature |
| [docs/howtos/](docs/howtos/) | One manual per subsystem, such as [permissions](docs/howtos/permissions.md), [teams](docs/howtos/teams.md) and [custom agents](docs/howtos/custom-agents.md) |
| [docs/howtos/slashcommands/](docs/howtos/slashcommands/INDEX.md) and [docs/howtos/tools/](docs/howtos/tools/INDEX.md) | Every slash command and every tool |
| [SPEC.md](SPEC.md) | The full specification and architecture |

## Project

codemason is under active development; [CHANGELOG.md](CHANGELOG.md) lists what
changed in each release. It began as a fork of
[ragent](https://github.com/thawkins/ragent), a terminal coding agent by the same
author, and has since been rebuilt around the desktop window.

It is a Cargo workspace of 20 crates. [AGENTS.md](AGENTS.md) and
[AGENTS-LANGUAGE.md](AGENTS-LANGUAGE.md) hold the rules for contributing, and
[STATS.md](STATS.md) the size of the code.

## License

[MIT](LICENSE). The embedded fonts have their own licences, listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
