# Codemason Quick Start Guide

Get up and running with codemason in minutes. This guide covers installation,
configuration, and common workflows.

---



## Prerequisites

- **Rust 1.95+** (edition 2024) — install via [rustup](https://rustup.rs)
- **cargo-nextest** to run the tests — `cargo install cargo-nextest --locked`
- An LLM provider: **Anthropic**, **OpenAI** (API key or **OpenAI Account (ChatGPT)**), **Hugging Face**, **Amazon Bedrock**, or a local **Ollama** server

## Installation

```bash
# Clone and build
git clone https://github.com/thawkins/codemason.git
cd codemason
cargo build --release

# The binary is at target/release/cdmn
# Optionally copy it to your PATH:
cp target/release/cdmn ~/.local/bin/

# Check the installed version:
cdmn --version    # or: cdmn -V
```

On Linux, `cargo build --release -p codemason-desk` builds `cdmn-desk`, which `DESK` needs (see
[Let a model look at a window](GUI-QUICKSTART.md#let-a-model-look-at-a-window)). It needs the packages
`libpipewire-0.3-dev` and `libclang-dev` (Fedora: `pipewire-devel` and `clang-devel`). Copy it to
the folder of `cdmn`.

Incremental compilation is off for the whole workspace (`.cargo/config.toml`), because
the `sccache` wrapper cannot cache its output, so expect full rebuilds;
[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) records what they cost in time and disk space.

---

## 1. Configure a Provider

Codemason needs at least one LLM provider. The easiest way is via the **desktop GUI**:

```bash
cdmn        # launch codemason (opens the GUI window)
# type /provider in the prompt to open the provider setup dialog
```

The dialog walks you through:
1. **Selecting a provider** (Anthropic, OpenAI, OpenAI Account (ChatGPT), Google Gemini, Hugging Face, GitHub Copilot, Amazon Bedrock, OpenRouter, or Ollama)
2. **Entering your API key** (if required — Copilot auto-discovers, Ollama needs none, OpenRouter needs `OPENROUTER_API_KEY`; OpenAI Account (ChatGPT) signs in with a browser code or imports an existing Codex CLI sign-in)
3. **Choosing a model** from the provider's available models

Every step is a list wearing the same calm-slate chrome the `/plugins` and
`/connectors` catalogues use: an accent frame naming the step and its subject, a
heading strip with a live count, a pinned column band, a cursor-filled zebra row
list, and a muted key-hint footer. Each list windows around its cursor, so a list
longer than the dialog keeps the highlighted row painted and the legend reads
`Showing a-b of N`; a mouse wheel notch over the dialog steps the cursor exactly
like `Up`/`Down`.

The key is stored persistently in `~/.config/codemason/codemason.db` so you only need to
configure once.

A **health indicator** appears next to the provider on both the home and chat screens:
- **●** (green) — provider is reachable
- **✗** (red) — provider is unreachable (e.g. Ollama server not running)
- **●** (yellow) — health check in progress

You can also configure providers via **environment variables** or the **CLI**:

### Option A: Anthropic (Claude)

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
# or store persistently:
cdmn auth anthropic sk-ant-your-key-here
```

### Option B: OpenAI (GPT-4o)

```bash
export OPENAI_API_KEY="sk-..."
# or store persistently:
cdmn auth openai sk-your-key-here
```

### Option B2: OpenAI Account (ChatGPT — Browser Sign-in, No API Key)

If you have a ChatGPT subscription instead of an OpenAI platform API key, you
can sign in with your OpenAI account using the same device-authorization flow
as GitHub Copilot:

1. Run `/provider` in the GUI or TUI (or open the provider setup dialog).
2. Choose **OpenAI Account (ChatGPT)** — it is listed immediately below
   **OpenAI (GPT)** in the provider picker.
3. If codemason finds an existing Codex CLI sign-in at `$CODEX_HOME/auth.json`
   (default `~/.codex/auth.json`) whose `auth_mode` is `"chatgpt"`, accept the
   import offer to copy its tokens. Otherwise open the approval page
   `https://auth.openai.com/codex/device`, enter the short code shown in the
   dialog, and wait for model discovery to finish.
4. Pick a model from the model picker and start using the session.

The credential is stored in the encrypted `provider_auth` store and refreshed
automatically (including a single retry after an HTTP 401). The Codex CLI
`auth.json` file is only read during import and is never modified. There is no
environment variable for this provider; use `/provider` to sign in and
`/provider_reset` to remove the stored credential. Once signed in, you can also
select it with `cdmn run --model openai_account/<model>`.

### Option C: Google Gemini

```bash
export GEMINI_API_KEY="AIza..."
# or store persistently:
cdmn auth gemini AIza-your-key-here
```

### Option D: OpenRouter (200+ models with one key)

```bash
export OPENROUTER_API_KEY="sk-or-..."
# or store persistently:
cdmn auth openrouter sk-or-your-key-here
```

OpenRouter exposes vendor models behind an OpenAI-compatible endpoint, so
model ids keep their vendor slug:

```bash
cdmn run --model openrouter/anthropic/claude-sonnet-4 "Explain this code"
cdmn run --model openrouter/openai/gpt-4o "Write a Rust test"
cdmn run --model openrouter/deepseek/deepseek-chat "Summarise this file"
```

### Option E: GitHub Copilot (No Extra API Key)

If you have an active [GitHub Copilot](https://github.com/features/copilot)
subscription and the extension installed in VS Code or JetBrains, codemason will
auto-discover your Copilot token. No configuration needed.

```bash
# Just works if Copilot is configured in your IDE
cdmn run --model copilot/gpt-4o "Explain this code"

# Or set the token explicitly
export GITHUB_COPILOT_TOKEN="ghu_your_token_here"
```

### Option F: Hugging Face

```bash
export HF_TOKEN="hf_..."
# or store persistently:
cdmn auth huggingface hf_your-token-here
```

HuggingFace provides free access to many open-source models via the Inference API.
Get your token at https://huggingface.co/settings/tokens.

```bash
# Use a specific HF model
cdmn run --model huggingface/meta-llama/Llama-3.1-70B-Instruct "Hello world"

# For dedicated Inference Endpoints, set base_url in codemason.json
```

### Option G: Ollama (Local — No API Key Required)

```bash
# Install Ollama: https://ollama.com/download
ollama serve          # Start the server
ollama pull llama3.2  # Pull a model

# Codemason auto-detects Ollama at localhost:11434.
# For a remote server, set:
export OLLAMA_HOST="http://your-server:11434"
```

### Option H: Amazon Bedrock (AWS Credentials)

```bash
# Set AWS credentials (or use an AWS profile: the `profile` option, then
# AWS_PROFILE, then the `default` profile; AWS_BEDROCK_REGION / AWS_REGION
# override a profile's region)
export AWS_ACCESS_KEY_ID="AKIAIOSFODNN7EXAMPLE"
export AWS_SECRET_ACCESS_KEY="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
export AWS_REGION="us-east-1"

# Use a Bedrock model
cdmn run --model bedrock/anthropic.claude-sonnet-4-20250514-v1:0 "Hello world"

# Or use a short alias
cdmn run --model bedrock/claude-sonnet-4-20250514 "Explain this code"

# Or configure in codemason.json
# {
#   "provider": {
#     "bedrock": {
#       "options": { "region": "us-east-1", "profile": "my-dev-profile" }
#     }
#   }
# }
```

Bedrock supports both Anthropic Claude models (via Messages API) and
non-Anthropic models like Amazon Nova and Meta Llama (via Converse API).
No API key is needed — authentication uses your AWS credentials.

**API key resolution order:** environment variable → provider auto-discovery (Copilot, OpenRouter discovery without chat) → database. **OpenAI Account (ChatGPT)** has no environment variable: it signs in through `/provider` and stores/refreshes its credential in the encrypted database.

---

## 1b. Validate Before You Run (Dry Run)

Before invoking the model or executing any tool, run a readiness check to catch
missing credentials, misconfigured MCP servers, or broken skill paths:

```bash
# Human-readable report
cdmn --dry-run

# Same check, machine-readable JSON for CI/CD
cdmn --dry-run --json

# Equivalent subcommand
cdmn config check --json
```

Example human output:

```text
config    ready   codemason.json parsed
provider  ready   anthropic/claude-sonnet-4-20250514 (ANTHROPIC_API_KEY set)
skills    ready   7 skills loaded (4 bundled + 3 discovered)
tools     ready   156 tools visible across 21 families
mcp       ready   1 server reachable
Verdict: READY
```

Example CI script consuming the JSON report:

```bash
#!/usr/bin/env bash
set -euo pipefail

report=$(codemason --dry-run --json)
verdict=$(echo "$report" | jq -r '.verdict')

if [[ "$verdict" == "BLOCKED" ]]; then
  echo "Deployment check failed:" >&2
  echo "$report" | jq '.sections[] | select(.status == "blocked")' >&2
  exit 1
fi

if [[ "$verdict" == "WARNING" ]]; then
  echo "Deployment usable but has warnings:" >&2
  echo "$report" | jq '.sections[] | select(.status == "warning")' >&2
fi

echo "Deployment readiness: $verdict"
```

Exit codes follow the verdict:

| Verdict  | Exit code | Meaning |
|----------|-----------|---------|
| `READY`  | `0`       | Ready to run |
| `WARNING`| `0`       | Usable, but with non-fatal issues |
| `BLOCKED`| `1`       | Fatal problem; do not deploy |

---

## 2. First Run

```bash
# Start an interactive session with the default agent ("general")
cdmn run "Explain the structure of this project"

# Use a specific model
cdmn run --model anthropic/claude-sonnet-4-20250514 "Refactor this function"

# Use a specific agent
cdmn run --agent explore "How does the config system work?"

# Use Ollama
cdmn run --model ollama/llama3.2 "Write a hello world in Rust"

# Skip the GUI and stream to stdout. The exit code is 1 when the turn failed, the
# reply was cut off or the run reached its step limit. In the last two cases
# the text received until then is still printed.
cdmn run --no-tui "List all tasks"

# Auto-approve all tool calls (no permission prompts)
cdmn run --yes "Fix the failing test in src/lib.rs"
```

---

## 3. List Available Models

```bash
# Show all registered models
cdmn models

# Show only OpenRouter models
cdmn models --provider openrouter

# Show only Ollama models (queries the running server)
cdmn models --provider ollama

# Discover models on a remote Ollama server
cdmn models --ollama-url http://remote-server:11434

# Filter by provider
cdmn models --provider anthropic
cdmn models --provider openai
cdmn models --provider gemini
```

**Default models:**

| Provider   | Model ID                        | Context  | Cost (per 1M tokens)     |
|------------|---------------------------------|----------|--------------------------|
| Anthropic  | `claude-sonnet-4-20250514`      | 200K     | $3 / $15                 |
| Anthropic  | `claude-3-5-haiku-latest`       | 200K     | $0.80 / $4               |
| Copilot    | `gpt-4o`                        | 128K     | Included with subscription |
| Copilot    | `claude-sonnet-4`               | 200K     | Included with subscription |
| Copilot    | `o3-mini`                       | 200K     | Included with subscription |
| Gemini     | `gemini-2.5-pro-preview-05-06`  | 1,048K   | $1.25 / $10              |
| Gemini     | `gemini-2.5-flash-preview-05-20`| 1,048K   | $0.15 / $0.60            |
| Gemini     | `gemini-1.5-pro`                | 2,097K   | $1.25 / $5               |
| OpenAI     | `gpt-4o`                        | 128K     | $2.50 / $10              |
| OpenAI     | `gpt-4o-mini`                   | 128K     | $0.15 / $0.60            |
| Ollama     | *(discovered from server)*      | varies   | Free (local)             |
| OpenRouter | *(discovered from API)*         | varies   | Per-model from catalog   |

---

## 4. Configuration File

Codemason loads configuration from multiple sources (last wins):

1. Built-in defaults
2. `~/.config/codemason/codemason.json` (global; `$XDG_CONFIG_HOME/codemason/codemason.json`
   when `XDG_CONFIG_HOME` is set, on Windows too)
3. `./codemason.json` (project-local)
4. `$CODEMASON_CONFIG` (path to a config file)
5. `$CODEMASON_CONFIG_CONTENT` (inline JSON)

A project-local file is untrusted, so the privileged keys it may not set are
stripped before the merge: `yolo`, allow-rules, bash/dirs lists,
`hooks`, `openai`, `mcp`, `acp`, and every provider's `api` block. Put those in
the user-global `~/.config/codemason/codemason.json`. Rejected keys are logged at
`warn!`.

### Example `codemason.json`

```jsonc
{
  // Default agent to use when --agent is not specified
  "default_agent": "general",

  // Provider configuration
  "provider": {      "anthropic": {
        "env": ["ANTHROPIC_API_KEY"],
        "thinking": {
          "enabled": true,
          "level": "low"
        }
      },
      "generic_openai": {
        "env": ["GENERIC_OPENAI_API_KEY"],
        "api": {
          "base_url": "http://127.0.0.1:8080"
        }
      },
      "ollama": {
        "api": {
          "base_url": "http://localhost:11434"
        },
        "models": {
          "llama3.2": {
            "name": "Llama 3.2"
          },
          "qwen2.5-coder:32b": {
            "name": "Qwen 2.5 Coder 32B",
            "thinking": {
              "enabled": true,
              "level": "high"
            }
          }
        }
      },
      "openrouter": {
        "api": {
          "base_url": "https://openrouter.ai"
        },
        "models": {
          "anthropic/claude-sonnet-4": {
            "name": "Claude Sonnet 4 (via OpenRouter)",
            "thinking": {
              "enabled": true,
              "level": "medium"
            }
          }
        }
      }
    },

    // Custom agent definitions
    "agent": {
    "build": {
      "model": "anthropic/claude-sonnet-4-20250514",
      "prompt": "You are a senior software engineer.",
      "temperature": 0.7
    },
    "local": {
      "model": "ollama/llama3.2",
      "prompt": "You are a helpful coding assistant.",
      "temperature": 0.8
    }
  },

  // Permission rules (last match wins)
  "permission": [
    { "permission": "file:read", "action": "allow" },
    { "permission": "file:write", "action": "ask" },
    { "permission": "bash:execute", "action": "ask" }
  ],

  // Extra system instructions appended to the agent prompt
  "instructions": [
    "Always write tests for new code",
    "Use descriptive variable names"
  ],

  // Context-window compaction (OpenCode-derived summarisation)
  "compaction": {
    "auto": true,          // auto-summarise before send (FR-008)
    "threshold": 0.4,    // trigger above 40% of the model's context window, 400k of 1M (used exactly as written; where a compaction cannot get 5% of the window below it, the next one waits for 20% growth)
    "buffer": 0.10,       // fallback response/safety buffer as a fraction of the window when threshold is null (FR-011)
    "keep": { "tokens": 0.20 },  // fraction of the window kept as recent turns verbatim (FR-011)
    // Optional fast/cheap model for the summarisation call (/compact only):
    // "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" },
    // Optional summary budget (default 1500; asked for once more with four times as many if a summary is cut off; raise it if that is not enough) and tool-output truncation (default 2000):
    // "summary_tokens": 1500,
    // "tool_output_max_chars": 2000
  },

  // Token-efficient GCF encoding of JSON tool results (default off;
  // omitted from the file while disabled). Toggle with /gcf on|off.
  "gcf": {
    "enabled": false
  },

  // Plugin subsystem (optional; defaults shown). Loads Codex- and
  // Claude Code/Desktop-dialect plugins on a sandboxed JS engine.
  // `enabled: false` makes the whole subsystem inert (no discovery/loading).
  "plugins": {
    "enabled": true,
    "max_execution_ms": 5000,   // per-tool wall-clock budget
    "max_entry_ms": 10000,      // entry-point wall-clock budget
    "max_memory_mb": 64         // per-JS-context memory ceiling
    // "store_dir": "/path/to/plugins"          // override the plugin store path
    // "permissions": { "my-plugin": ["network.outbound"] }
    // "config": { "my-plugin": { "key": "value" } }  // read by codemason.config.get
  },

  // Connector subsystem (optional; defaults shown). A connector is a named
  // integration (Google Drive, Slack, GitHub, ...) reached through one or more
  // MCP servers. `enabled: false` makes the whole subsystem inert (no
  // discovery, catalogue fetch, or connection).
  "connectors": {
    "enabled": true,
    "store_dir": null,          // override the connector store path
    "stores": {                 // catalogue endpoints + shared fetch budgets
      "timeout_ms": 10000,
      "max_index_bytes": 2097152,
      "cache_ttl_secs": 3600
    },
    "credentials": {}           // non-secret credential-name mapping by connector id
  },

  // Execution backend (optional). Omitted = `local` (host execution). A
  // `docker`/`podman` label runs shell/file/search tools inside a container whose
  // workspace is a named volume, never a host bind mount; `remote` drives a
  // second codemason server. `credentials` names encrypted-store secrets injected as
  // container env vars at spawn time (the value is never in this file).
  // `kubernetes` runs the tools in a pod on a cluster; see "Execution backends".
  "execution_backend": "podman",
  "backends": [
    { "id": "sandbox", "name": "Podman sandbox", "kind": "podman",
      "image": "ghcr.io/yourorg/codemason-sandbox:latest", "workspace": "/projects",
      "credentials": ["EXAMPLE_API_KEY"] }
  ],

  // LLM security analyzer (optional; off by default). A tightening-only layer
  // over the static permission rules: each proposed tool action gets an
  // allow/ask/deny verdict with a rationale, published before it runs.
  "security_analyzer": {
    "enabled": true,
    "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" }
  },

  // OpenAI-compatible inbound surface (optional). When `enabled` is true a
  // `token` (or the ambient `CODEMASON_TOKEN`) is required or `cdmn serve`
  // refuses to start the surface.
  "openai": {
    "enabled": true,
    "token": "[REDACTED]"
  },

  // UI internationalisation (optional). A non-English ambient `LANG` with an
  // installed catalog enables it automatically.
  "i18n": {
    "enabled": true,
    "locale": "fr"
  }
}
```

See SPEC.md §19D (execution backends), §19E (ACP), and §19F (scheduled jobs) for
the full schemas, plus the manuals in `docs/howtos/slashcommands/`.

View the resolved config at any time:

```bash
cdmn config
```

### Backing Up and Restoring Configuration

Before making risky edits, snapshot the current global config:

```bash
# Inside the GUI
/config save
```

This writes a timestamped copy to `~/.config/codemason/saves/codemason.json.YYYY-MM-DD.HH-MM-SS`.

To view or restore a previous snapshot:

```bash
# Inside the GUI
/config list
```

Use ↑/↓ (or `k`/`j`) to choose a backup, **Enter** to restore it over the active
`codemason.json`, or **Esc**/**q** to cancel. Restore is atomic and the running
session's cached configuration is invalidated so the next agent turn picks up
the restored values.

---

## 5. Built-in Agents

| Agent        | Purpose                                    | Mode      |
|--------------|--------------------------------------------|-----------|
| `ask`        | Quick Q&A — told to answer without tools (*) | primary   |
| `general`    | General-purpose coding assistant (default) | primary   |
| `build`      | Build, test, and debug                     | subagent  |
| `plan`       | Planning and architecture (*)              | subagent  |
| `explore`    | Fast codebase exploration and search (*)   | subagent  |
| `title`      | Auto-generate session titles               | internal  |
| `summary`    | Summarize conversations                    | internal  |

(*) Can only read, also with YOLO or `--yes`. So can `security-auditor` and `team-leader`.

Switch agents interactively with the `/agent` slash command (opens a picker dialog),
use `/agent <name>` for direct switching, or cycle with `Tab`/`Shift+Tab`.

```bash
# Use a specific agent from the CLI
cdmn run --agent ask "What is the capital of France?"
cdmn run --agent plan "Design a REST API for user management"
cdmn run --agent explore "How does authentication work in this codebase?"
```

### Project Guidelines (AGENTS.md)

Place an `AGENTS.md` file in your project root to define project-specific guidelines.
On session start, codemason automatically loads this file into the system prompt for all
multi-step agents (general, build, plan, explore). The `ask` agent and internal utility
agents skip it.

At session start the message window lists the instruction files that were found.
Example `AGENTS.md` content:

```markdown
# Agent Guidelines
- Language: Rust edition 2021
- Use `cargo build` for builds (timeout 600s)
- Tests go in `tests/` directories, not inline
- Use `tracing` for logging, never `println!`
```

#### Modular instruction files with `@<path>`

To keep large `AGENTS.md` files manageable, split them into smaller files and
pull them in with an `@<path>` directive on its own line. The `@` must appear
in the **first column** (no leading whitespace):

```markdown
# Agent Guidelines

@docs/coding-style.md
@docs/testing.md
@"docs/commit conventions.md"
```

The directive is replaced in-place by the contents of the referenced file
before the guidelines are loaded into the system prompt. Paths resolve
relative to the directory of the file containing the directive, includes are
transitive (included files can themselves include other files), and cycles are
detected and skipped; nesting is capped at 16 levels. Paths must stay under the project root or the global
codemason data dir — `../` escapes and absolute paths are rejected.

A leading `@@` is an escape sequence: the line is emitted verbatim with the
`@@` collapsed to a single literal `@` character (use this to write a line
that starts with `@` without triggering an include).

---

## 5b. Custom Agents

You can define your own agents as `.json` files without writing any Rust code.
They are loaded automatically at startup.

### Where to put them

| Directory | Scope |
|-----------|-------|
| `.codemason/agents/` | Project-local — this project only (takes priority) |
| `~/.config/codemason/agents/` | User-global — every project (XDG config; takes priority over `~/.codemason/agents/`) |
| `~/.codemason/agents/` | User-global — every project (legacy location) |

### Create a minimal custom agent

```bash
mkdir -p ~/.codemason/agents
cat > ~/.codemason/agents/my-agent.json << 'EOF'
{
  "name": "my-agent",
  "description": "My custom agent",
  "version": "1.0.0",
  "schema_version": "0.7.0",
  "modules": [{
    "type": "codemason/agent/v1",
    "payload": {
      "system_prompt": "You are a helpful AI agent.\nProject: {{WORKING_DIR}}\n\n{{AGENTS_MD}}",
      "mode": "primary",
              "max_steps": 1024    }
  }]
}
EOF
```

Start codemason and run `/agents` to confirm it loaded. Use `/agent` to switch
to it — it will appear with a yellow `[custom]` badge in the picker.

### Template variables

Inside `system_prompt` you can use:

| Variable | Value |
|----------|-------|
| `{{WORKING_DIR}}` | Absolute path of the working directory |
| `{{FILE_TREE}}` | Two-level directory listing |
| `{{AGENTS_MD}}` | Contents of `AGENTS.md` (if present) |
| `{{DATE}}` | Current date (`YYYY-MM-DD`) |

### Read-only reviewer example

Write this profile to `~/.codemason/agents/security-reviewer.json` (or to
`.codemason/agents/` for one project only):

```json
{
  "name": "security-reviewer",
  "description": "OWASP-focused security code reviewer",
  "version": "1.0.0",
  "schema_version": "0.7.0",
  "modules": [{
    "type": "codemason/agent/v1",
    "payload": {
      "system_prompt": "You are a security-focused code reviewer.\nWorking directory: {{WORKING_DIR}}\n\n{{AGENTS_MD}}",
      "mode": "primary",
      "max_steps": 30,
      "temperature": 0.2,
      "permissions": [
        { "permission": "read", "pattern": "**", "action": "allow" },
        { "permission": "edit", "pattern": "**", "action": "deny"  },
        { "permission": "bash", "pattern": "**", "action": "deny"  }
      ]
    }
  }]
}
```

This gives you a security reviewer that cannot edit files or run shell commands: `deny`
rules in an agent file refuse the call, also with YOLO. `allow` and `ask` rules there have no
effect. Other tools, such as those of MCP servers, need a `deny` rule of their own.

For the full schema reference and more examples see
[docs/howtos/custom-agents.md](docs/howtos/custom-agents.md).

---

## 5c. Teams

Use Teams when you want one lead session to orchestrate multiple teammate agents in parallel.

### Start a team in the GUI

```text
/team create code-review
/team create code-review my-review Focus on src/auth
```

`/team create <blueprint> [name] [context]` launches a `team-leader`
sub-agent in the background; the leader leads the team, waits for its
teammates, follows up and summarises. Your session never leads a team, and
only a team-leader agent may call `team_create` (others are told to spawn
one with `new_agent agent="team-leader"`). Several teams can run at once,
one per leader, each under its own unique name.

On a stock config, `/team create` fails with a message naming the
permission when a blueprint's seed steps are refused. Add a `team:manage`
allow rule to let blueprints seed teammates.

A custom agent becomes a leader with `"role": "team-leader"` in its
definition (for example the front matter of `.codemason/agents/<name>.md`).

In the Sessions pane each leader is listed as `team-leader: <team>` under
the session that started it, with its teammates under it. Open a leader or
teammate row and type to send that agent a direct message; a finished
leader still answers, in its own session.

Check status any time:

```text
/team
/team status
/team tasks
```

### Spawn teammates (tool-driven)

Use `team_spawn` with a role-specific prompt:

```json
{
  "team_name": "feature-squad",
  "teammate_name": "api-builder",
  "agent_type": "general",
  "prompt": "Implement backend/API changes for the feature."
}
```

### Manage shared tasks

- Lead adds tasks: `team_task_create`
- Teammates claim tasks: `team_task_claim`
- Teammates finish tasks: `team_task_complete` — accepted only from the task's
  assigned agent or the lead. A refusal does **not** hand the task over; it
  reports `rejection_reason` (`not_owner`, `not_claimed`, `already_completed`)
  plus the current owner, and suggests either `team_task_claim` or
  `team_assign_task` from the lead.
- Lead withdraws work: `team_task_cancel` (lead-only; only `pending` and
  `in_progress` are cancellable, and the owner is notified through its mailbox).
  The task stays in the list with status `cancelled` — it is not deleted.
- Lead monitors: `team_task_list`, or `team_status` for the roster. `team_status`
  reports each member's last five status transitions (from the team's
  `status-history.jsonl`), any message stranded in a terminated member's mailbox
  under `Undelivered messages`, any plan parked in `plan_pending` under
  `Plans awaiting a verdict`, and any quality-gate hook that could not run under
  `Hook failures`.
- Dependency hygiene: a `tasks.json` write validates the whole list first, so a
  `depends_on` id naming no task, or an edge that would close a cycle, is refused
  (`refusing to write invalid <path>: ...`) and the file is left byte-identical.

### Swarms

`/swarm <goal>` splits a goal into subtasks and runs one teammate per subtask
(`/swarm status`, `/swarm cancel`, `/swarm save <name>`, `/swarm help`; `/swarm test` and
`/team test` run a live self-test of the swarm and team runtimes). Like `/team create`, it
runs through a team leader, which supervises the subtasks and combines
their results. In the GUI, **Agent > Swarm**
asks for the goal in a dialog and starts the same run on **Ok** by calling
`App::start_swarm` directly - the goal is a value, not a `/swarm` command
line, so it takes effect at once even while a turn is running.

- A teammate finishes with `team_task_complete` and an optional `result`; a
  subtask that depends on it starts with that result in its prompt.
- When every subtask is done, the swarm's leader combines the results into one
  answer, shown as "Swarm Result".

### Communicate and close out

- Lead message teammate: `/team message <name> <text>` or `team_message`
- Teammate inbox: `team_read_messages`
- Reset task list: `/team clear`
- Close current session context: `/team close`
- Delete persisted team: `/team delete <name>`
- Cleanup: `/team cleanup` or `team_cleanup`

In the GUI, **Agent > Cleanup** (the **Maintenance** group at the end of the
**Agent** tab) opens one dialog with a tab per kind - **Worktrees**, **Swarm
folders**, **Team folders**, each labelled with how many items it holds - where
every entry is a tickable row. The worktree list comes from git's own `worktree
list` for every listed project, so a checkout no session on record mentions is
listed too, and a row says why it is protected: `a live session is using it`,
`has uncommitted changes`, `no session on record`. A protected row is kept and
reported unless the tab's **Force** checkbox is ticked; Force removes it anyway
(`git worktree remove --force`, discarding the work in it), but it still refuses
a path that is no longer a session worktree of its project, and it never reaches
a team folder whose roster still has a live teammate.

Delete removes one entry per frame rather than freezing the window, under a
**Cleaning up** modal that shows a progress bar, `2 of 5` and the entry being
removed, and that cannot be dismissed meanwhile. When it finishes, a **Cleanup
complete** modal says what the pass did - `Removed 3 of 5 item(s).`, one
`Removed <entry>` line per entry taken off disk and one `Kept <entry: reason>`
line per entry it refused - and OK, `Esc` or a click outside dismisses it. An
entry that became busy after the list was drawn is re-checked and kept with its
reason, and anything the scan could not read is drawn under a
`SCAN_INCOMPLETE` heading, so an empty list is never mistaken for a clean tree.

For full details and advanced workflows (plan approval, hooks, graceful shutdown), see:

- [`docs/howtos/teams.md`](docs/howtos/teams.md)
- [`docs/howtos/slashcommands/blueprints.md`](docs/howtos/slashcommands/blueprints.md)
  (`/blueprints list` shows the team blueprints installed locally)

---

## 6. Available Tools

The AI agent can use these tools during a session:

| Tool       | Description                                    | Permission      |
|------------|------------------------------------------------|-----------------|
| `read`     | Read file contents                             | `file:read`     |
| `Write`    | Create or overwrite files                      | `file:write`    |
| `Edit`     | Apply surgical text replacements               | `file:write`    |
| `Bash`     | Execute shell commands (120s timeout)           | `bash:execute`  |
| `Grep`     | Search file contents with regex                | `file:read`     |
| `Glob`     | Find files by name pattern                     | `file:read`     |
| `list`     | List directory contents (2 levels deep)         | `file:read`     |
| `AskUserQuestion` | Ask the user a clarifying question, answered in an inline card in the asking session's transcript; accepts an optional `default` option used if the question times out (6000 s) | `AskUserQuestion`      |
| `codemason_info`| Report codemason version, build time, and execution details | `none`          |
| `os_info`  | Report host OS/hardware (also `/osinfo show`)   | `none`          |
| `tool_info`| JSON dump of the tool registry                | `none`          |
| `commands_info`| JSON dump of the slash-command catalog      | `none`          |
| `autofix_status`| Watched Auto-fix PRs/MRs and the watcher's state (`all: true` lists every binding) | `system` |
| `autofix_add`| Push the current branch, open (or reuse) its PR/MR against the branch it came from, bind it and turn Auto-fix on; reports uncommitted work, refuses the remote's default branch | `git:write` |
| `workflow_read`, `workflow_draft`, `workflow_propose` | Read what is open in the workflow editor, hand it a new workflow, or propose changes to an open one; desktop app only, a person decides (see "Workflows") | `workflow:draft` |
| `DateTime` | Current date/time: RFC 3339 UTC instant, an optional fixed UTC-offset rendering, date/time fields, Unix timestamp | `none`          |

Run `/tools` in the GUI to list every registered tool, or `cdmn --dry-run --json
run x` for the total and per-category counts (see
[docs/howtos/tools/INDEX.md](docs/howtos/tools/INDEX.md)). `mf_screenshot` is
registered only when a drivable headless browser engine is present — spec
`openhands` FR-029.

**Provider spellings (optional).** A model, an ACP client or an MCP server may
name a tool with a spelling codemason does not register — Anthropic's `WebFetch`,
OpenAI's `web_search`/`file_search`. Enable `tools.aliases` in `codemason.json` to
resolve such a spelling onto the codemason tool **before** the unknown-tool check:

```json
{ "tools": { "aliases": true } }
```

`true` enables the built-in table (`WebFetch` → `webfetch`, `WebSearch` →
`websearch`, `file_search` → `codeindex_search`, `web_search` → `websearch`);
an object adds your own entries on top. Resolution is exact and case-sensitive
and a registered name always wins, so an alias can never shadow or re-point a
real tool, and an unmapped name still reaches the unknown-tool error with its
did-you-mean hint. The thirteen renamed tools (`Bash`, `Edit`, `Write`, ...) are
registry names themselves and need no alias. `tools.expose_alias_names: true`
additionally advertises the remaining spellings in the outbound tool list. With
`tools` absent, behaviour is unchanged.

The **PDF family** (`pdf_read`, `pdf_write`) reads and writes PDF files
entirely in-process (see [`docs/howtos/office.md`](docs/howtos/office.md)).

Goal-driven loop programming is available via the **`/loop` slash command**:
it runs a `LoopSpec` (agent, goal, verify command, scope, tool set, budget) to
a stop condition, with checkpoint capture and an optional post-loop rollback.
The one-shot form `/loop <agent> [flags] <goal>` accepts `--max-steps N`,
`--cost_limit N`, and `--timeout N` overrides in any position; the default
step budget is 512 (`loop.max_steps` in `codemason.json`). Without a verify
command, one more model call checks the goal each time the agent says that it is
done; if it is not met, the loop goes on with what is missing. `loop.judge: false`
turns the check off, and `loop.judge_model` gives it another model. A loop with no
scope works inside its working directory only: its file tools cannot reach
outside it and bash cannot write outside it. The `Session map` tab shows the
progress of a loop, and keeps a card when it ends until you press `Acknowledged`.
A loop outlives the app: close codemason, and the loop is paused and still there when you
start it again. `/loop resume`, or `Resume` on the map, goes on with it, also with one that
was stopped, failed or used up its budget. `/loop pause`, `/loop stop` and `/loop status`
do what they say, also while the agent works.
For three examples to run, step by step with pictures, see
[`docs/howtos/loops.md`](docs/howtos/loops.md); the reference is
[`docs/howtos/loopprogramming.md`](docs/howtos/loopprogramming.md).

For a goal that takes days or weeks, ask the agent to create an **initiative**:
a goal with milestones and a progress figure that every later session in the
same folder is reminded of, until you close it. See
[`docs/howtos/initiatives.md`](docs/howtos/initiatives.md).

GCF (Graph Compact Format) token-efficient tool-result encoding is off by
default. Toggle it with the `/gcf on|off` slash command (persists
`gcf.enabled` to your config file), inspect the effective state and source
with `/gcf show`, and read usage with `/gcf help`. While on, eligible JSON
tool results (>= 200 chars) are re-encoded losslessly inside a
`[BEGIN GCF generic]` ... `[END GCF]` block in the model-facing copy only,
and the system prompt gains a short reading primer. GUI rendering, the
activity log, memory extraction, hooks, and compaction always keep seeing the
raw JSON. See SPEC.md section 5.6 for details.

MCP servers can provide additional tools that are automatically discovered and
made available to the agent (see [SPEC.md §19](SPEC.md#19-mcp-integration-model-context-protocol)). MCP
tools use the official `rmcp` SDK and support both stdio and HTTP transports.

Use **`/mcp config`** to see where codemason looks for MCP server definitions — the
codemason-native `~/.config/codemason/servers/` directory, npm global `node_modules`,
`PATH`, and the Claude/Cline/legacy/XDG registry directories — with the number of
definitions found at each location (and a `(missing)` marker for an absent
directory) followed by the individual servers discovered. Use `/mcp discover` to
scan and install interactively, and `/mcp connect <id>` / `/mcp disconnect <id>`
to toggle a server live. `/mcp remove <id>` deletes a configured server's
`codemason.json` entry (preserving every other key) and clears its enable-ledger
row, so a re-added server starts enabled; a server bridged from a plugin or a
connector is refused by name and is removed with `/plugins remove <id>` or
`/connectors remove <id>` instead. `/mcp config` and the discover dialog both
name the manifest that declares each server, so a bridged row is
distinguishable from your own `codemason.json` entry before any removal.

A stdio server's own stderr no longer lands in codemason's console. The child is
spawned with a **piped** stderr that codemason drains into the log at `debug`
level as `MCP server stderr [<server>]: ...`, so a server's startup banner, a
usage error, or the Node stack dump a launcher prints when its teardown writes to
a client that has already gone stays out of the way but remains readable with
`--log-level debug` when a server will not start. Each line is passed through
the secret redactor before it is logged, because a failed authentication
routinely prints a token or a credential-bearing URL, and the buffer is capped so
a server that writes megabytes without a newline cannot grow it without bound.

UI internationalisation is opt-in and English by default. Install a locale
message catalog at `<project>/.codemason/locales/<locale>.json` (or
`~/.config/codemason/locales/<locale>.json`), then enable it with the **`/i18n`**
slash command: `/i18n on`, `/i18n fr` (or any locale tag such as
`/i18n de_DE.UTF-8`), `/i18n off`, `/i18n status`, `/i18n list`, and
`/i18n help`. Translated keys render from the catalog; any key the catalog does
not translate falls back to the compiled English text (never a raw key or a
blank). With no `i18n` config section, a non-English `LANG`/`LC_ALL` with an
installed catalog enables translation automatically. A catalog is JSON:
`{"locale":"fr","messages":{"status.project":"Projet : "}}`.

### Lazy tool loading

With a large catalogue (built-in tools plus MCP servers), `/tools lazy on`
advertises only the core base set, the code-index tools while the code index is
enabled, plus two meta-tools - `tool_search` (find a
deferred tool and its bundle without sending schemas) and `load_tools` (append a
tool or a whole bundle, e.g. `{"bundles": ["git"]}`) - and appends what the model
loads, in load order, so the prompt prefix stays byte-identical within a session
epoch. `/tools lazy off` returns to the full registry (the default); `/tools lazy
auto[:N]` defers only when the deferred definitions exceed `N`% of the model's
context window, decided once per session; `/tools lazy show` reports the mode,
the threshold, the pinned bundles and the epoch's counts; `/tools lazy refresh`
starts a new epoch. `tools.lazy_load.always_load` pins bundles into the base set
from the first request, and `/tools list` prints the registry as a grouped,
four-column table (Tool, Status, Source, Summary) with a summary line and bundle
sections (`git - 19 tools`), the Status column naming each tool's status
(`sent`, `pinned`, `loaded`, `deferred`, `not sent`); `/tools list <filter>`
narrows it by bundle name, status word or tool-name substring. Calling a
deferred tool that was not loaded is refused with the bundle and the
`load_tools` call that would make it callable, and the Context panel lists every
advertisable tool marked `sent` or `deferred`, grouped by its permission family
(or `core`/`mcp:<server>`/`plugin:<id>`) and sorted by name inside each group,
with sent-of-total counts beside `tool_info`'s advertised and deferred counts. See
`docs/howtos/lazytools.md` and `docs/howtos/slashcommands/tools.md`.

---

## 6b-2. Format Files After Edits

Add this to `~/.config/codemason/codemason.json` to run a formatter on every
file the agent writes:

```json
{ "formatter": { "enabled": true } }
```

Built in: `rustfmt` (`.rs`), `gofmt` (`.go`), `ruff` (`.py`) and `prettier`
(JS/TS/JSON/CSS/HTML/YAML). Each runs only if its program is installed. Turn one
off with `"formatters": { "prettier": { "disabled": true } }`, or add your own
with a `command` (use `$FILE` for the path) and `extensions`. The setting is
read from the user-global config only; a project `codemason.json` cannot set it.

## 6c. Your Own Slash Commands

Put a Markdown file in `.codemason/commands/` (this project) or
`~/.config/codemason/commands/` (every project). The file name is the command.

```markdown
---
description: Review one file for bugs
---
Review $1 for correctness bugs. Extra instructions: $ARGUMENTS
```

Saved as `.codemason/commands/review.md`, this adds `/review`:

```
/review src/main.rs "focus on error handling"
```

`$ARGUMENTS` is everything after the command; `$1`..`$9` are the individual
arguments (quotes group words). A file cannot replace a built-in command or a
skill. Restart codemason, or switch project, to pick up a new file.

## 7. Skills

Skills are reusable task packages that enhance the agent's capabilities. They support both user-initiated invocation (slash commands) and agent auto-invocation (via LLM reasoning).

### Bundled Skills

Codemason bundles these skills:

| Skill | Description | Usage |
|-------|-------------|-------|
| `/simplify` | Reviews recently changed files for code quality and efficiency | Both user & agent |
| `/batch <instruction>` | Orchestrates large-scale parallel changes across a codebase | Both user & agent |
| `/debug [description]` | Troubleshoots by reading debug logs and error messages | Both user & agent |
| `/loop [interval] <prompt>` | Runs a prompt repeatedly on an interval | User only |

### Creating Custom Skills

Create a skill in your project:

```bash
mkdir -p .codemason/skills/deploy
cat > .codemason/skills/deploy/SKILL.md << 'EOF'
---
name: deploy
description: Deploy the application to production
argument-hint: "[environment]"
agent: build
context: fork
---

Deploy to $0:

1. Run tests: cargo nextest run --release
2. Build: cargo build --release
3. Deploy to $ARGUMENTS
4. Verify the deployment succeeded

Deployment endpoint: !`aws ssm get-parameter --name /deploy/$ARGUMENTS`
EOF
```

### Using Skills

**User invocation:**
```bash
# In GUI, type:
/deploy production

# Or via CLI:
cdmn run --agent general "/deploy staging"
```

**Agent auto-invocation:**

The agent automatically sees available skills in its system prompt and can invoke them:

```
User: "Deploy to production"
  ↓
Agent: "I'll use the /deploy skill for this."
  ↓
Agent calls the Skill tool: action=load, name=deploy, arguments=production
  ↓
Agent follows the skill's instructions
  ↓
Result returned to agent
```

### Skill Features

- **Arguments**: Use `$0`, `$ARGUMENTS[1]`, `${CODEMASON_SESSION_ID}` for dynamic substitution
- **Dynamic context**: Use `` !`command` `` to execute shell commands and inject output
- **Forked execution**: Set `context: fork` to run in an isolated subagent (separate conversation history)
- **Model override**: Use `model: "provider/model"` to use a different model for this skill
- **Tool restrictions**: Use `allowed-tools: [Bash, read]` (or the YAML block form) to limit tools available when running the skill. Entries resolve by name, **ignoring case**: the adopted Claude spellings (`Bash`, `Edit`, `Grep`, ...) and the tools that kept their codemason names (`read`, `list`, ...) work as written, and `bash`/`grep` resolve to the same tools. `any` (any case) lifts the restriction entirely. A retired spelling that names a *different* tool, or a typo, matches nothing and is reported, naming the entry and the skill

### Personal Skills

Create skills in `~/.codemason/skills/` to make them available across all projects:

```bash
mkdir -p ~/.codemason/skills/code-review
cat > ~/.codemason/skills/code-review/SKILL.md << 'EOF'
---
name: code-review
description: My code review checklist
---

Review this code:
- Variable naming clarity
- Error handling
- Test coverage
- Performance concerns
EOF
```

Then use `/code-review` in any project.

### AgentSkills Packs

codemason also loads the AgentSkills convention: a directory of packs under
`.agents/skills/` (project) or `~/.agents/skills/` (user), each pack a directory
holding a `SKILL.md` whose YAML frontmatter declares at least `name` and
`description`:

```bash
mkdir -p .agents/skills/tiny
cat > .agents/skills/tiny/SKILL.md << 'EOF'
---
name: tiny
description: A trivial pack used by the manual test plan.
---

# Tiny skill

When asked, reply with exactly: TINY-OK
EOF
```

List the registered packs with `/skills` (or `/skill`), and load one explicitly
with `/skill <name> [args]` (or the bare `/<name>` trigger):

```
/skill
/skill tiny
```

On a name clash the existing higher-scope pack wins, so an AgentSkills pack never
shadows a same-named `.codemason/skills/` pack. Reload after edits with
`/reload skills`.

A skill's `allowed-tools` frontmatter narrows the run's tool surface: entries
resolve against the registry ignoring case (`bash` names `Bash`), a single `any`
entry lifts the restriction entirely, and a retired or misspelt name is reported
by name and skill rather than silently removing the capability. See
[`docs/howtos/skills.md`](docs/howtos/skills.md) for the full authoring guide.

---

## 7b. Plugins

codemason can load third-party plugins written for OpenAI Codex and Claude
Code/Desktop, running their JavaScript on an embedded, budget-sandboxed engine
(no Node.js, Deno, or Bun required). Plugins contribute tools (registered as
`plugin_<id>_<tool>`) and slash commands through a versioned `codemason` host API.
The `plugin_<id>_` namespace keeps a plugin's own tool - even one it calls
`Bash` or `Edit` - from occupying a name codemason owns or a spelling the tool
rename retired; the bridge reports such a contribution once, names the
replacement, and keeps the plugin's other tools working.

Manage plugins from the GUI or the CLI:

| Command | Description |
|---|---|
| `/plugins list [--verbose]` | Open the interactive plugin panel: the table is pinned at the top (a fixed column heading and separator) above a scrollable list, and the capability blocks (contributions, unsupported capabilities, errors, summary) are listed at the end of the same body. `Up`/`Down`/`Home`/`End` navigate, `Space` toggles the highlighted plugin's enabled state (enable/disable), `Esc` closes; `--verbose` appends per-plugin usage counters |
| `/plugins add <source> [--force]` | Install from a local directory, `.zip`/`.tar.gz`, an `https://` archive URL, or a `git+<https-url>#<ref>[:<subpath>]` git source (enabled; its tools are available from the next message) |
| `/plugins remove <pluginid>` | Uninstall a plugin (refused while enabled) |
| `/plugins enable <pluginid>` | Enable, load, and register its tools/commands |
| `/plugins disable <pluginid>` | Unload and deregister without deleting files |
| `/plugins test <pluginid>` | Load in an isolated harness and invoke each tool once |
| `/plugins stores [--check]` | Report each store's effective endpoint and its source; `--check` also contacts each store and reports availability and plugin count |
| `/plugins marketplace show` | List the marketplaces configured for both stores, one section per store (Codex, Claude) with a table of each marketplace's name, url, and description |
| `/plugins marketplace <store> list` | List one store's configured marketplaces (`<store>` is `codex` or `claude`) |
| `/plugins marketplace <store> add <source> [--force]` | Add a marketplace to a store from an `owner/repo` slug, an SSH remote, an `https://` URL, or a local directory; written to the user-global `plugins.stores.marketplaces` and used by the next `/plugins <store>` browse (`--force` replaces an existing marketplace of the same name) |
| `/plugins marketplace <store> remove <name>` | Remove an added marketplace from a store |
| `/plugins codex [query] [--category <name>] [--refresh]` | Open the Plugin Store dialog on the Codex store: a wide three-pane dialog with a filter rail (categories and marketplaces, each row with its entry count), the result list (one row per plugin with its name, version, the marketplace it came from, description, tags and an Install button, or Uninstall when installed, which runs `disable` then `remove`; sorted alphabetically by plugin id) and a details pane for the highlighted plugin. A Codex / Claude switcher in the header changes store. `query` pre-fills the search field, `--category` pre-selects a category, and `--refresh` re-fetches the index. The indexes are prefetched into a cache at startup, so the dialog opens populated; the footer shows `N of M` and a Refresh button (with a `Refreshing...` note while it runs). Hints are tooltips. Keys: `Tab` changes pane, `Up`/`Down` move, `Enter` installs, typing searches, `Esc` clears the search, then closes |
| `/plugins claude [query] [--category <name>] [--refresh]` | Open the same Plugin Store dialog on the Claude store, with the same `query`, `--category`, and `--refresh` arguments |
| `/plugins help` | Show the usage block |

The same operations are available from a shell as `cdmn plugins <sub> …`.
Plugins are discovered under `.codemason/plugins/` (project) or
`~/.config/codemason/plugins/` (user-global). Set `plugins.enabled: false` to make
the whole subsystem inert.

An enabled plugin's slash commands appear in the `/` menu and in `/help`. An
inline command, which a plugin registers through the host API, runs the plugin's
JavaScript and prints the result in the session without starting an agent turn.
Besides those, codemason reads the
Claude-dialect `commands/*.md` prompt files (for example the official
`commit-commands` plugin's `/commit`, `/clean_gone`, and `/commit-push-pr`): each
command's markdown body is injected into the session as a user turn, with its
arguments substituted for `$ARGUMENTS`/`$N`. A command whose name collides with a
built-in, a skill, or another plugin registers under the namespaced
`plugin:<plugin-id>:<name>` trigger instead of shadowing it.

Besides tools and commands, an enabled plugin's other contribution surfaces are
bridged into the session:

- **skills** (FR-029) - a declared `skills` directory joins skill discovery;
- **MCP servers** (FR-030) - a declared `mcpServers` entry connects as
  `<plugin-id>.<server>`;
- **agents** (FR-032) - a plugin's `agents/*.md` profiles join agent discovery, so
  they appear in the agent picker and are spawnable via `new_agent`. Both codemason's
  JSON frontmatter and the Claude-dialect YAML frontmatter are accepted, and a
  project agent of the same name wins a clash;
- **hooks** (FR-033) - a plugin's declared `hooks` fire on the matching session
  lifecycle events (session start/end, turn start/end, compaction, pre/post tool
  use). The declaration is read both inline and from a `hooks.json` file (the
  plugin root or `hooks/`), including the Claude group shape
  `{matcher, hooks: [...]}`: a `matcher` selects the tools a hook applies to
  (`Edit|Write`, or a `Bash(git commit:*)` prefix guard). A plugin hook receives
  `CLAUDE_PLUGIN_ROOT` and the Claude event JSON on stdin, a `PostToolUse`
  `additionalContext` is folded into the tool result, and a blocking Stop hook
  can feed findings back to the model before the turn ends. The trigger name
  accepts both codemason's `pre_tool_use` and the Claude `PreToolUse` spellings, and
  configured `codemason.json` hooks run first at a shared trigger.

---

## 7c. Connectors

Connectors are named integrations (Google Drive, Slack, GitHub, Git, Postgres,
Puppeteer, and the wider community catalogue) that reach an external system
through one or more **MCP servers** — the transport codemason already speaks. A
connector is a catalogue entry carrying a display name, a category, an auth
shape, and one or more servers; adding one installs the entry, and enabling it
connects its servers and exposes their tools to the model. The system is
specified in [`specs/connectors/SPEC.md`](specs/connectors/SPEC.md) (FR-001..FR-041).

Manage connectors from the GUI or the CLI:

| Command | Description |
|---|---|
| `/connectors list [--verbose] [--category <name>]` | List installed connectors with state, auth state, category, and bridged server/tool counts; `--category` filters the rows (`ALL` clears the filter) |
| `/connectors claude [query] [--category <name>] [--refresh]` | Open the Connectors dialog, the same three-pane layout as the Plugin Store (filter rail with category and marketplace counts, result rows with an Install button, details pane, footer `N of M` and Refresh) without the store switcher. An installed connector shows Uninstall instead of Install. A connector tagged **Needs server URL** runs on your organisation's own server: Install asks for its `https` address, which must match the pattern shown in the details pane. The details pane shows the connector's sign-in badge, the scopes it requests, its credential name (never the value) and its MCP servers. `query` pre-fills the search field, `--category` pre-selects a category (`Installed` lists installed connectors), and `--refresh` re-fetches the catalogue (it is prefetched at startup). Blank descriptions are filled from each entry's manifest in the background, and the base catalogue and every added marketplace are merged. Keys as in `/plugins codex` |
| `/connectors add <id\|source> [--force] [--url <address>]` | Install a catalogue id, a local directory, a local `.zip`/`.tar.gz`, or an `https://` package URL (recorded **enabled**). `--url` gives your own server address for a catalogue connector tagged Needs server URL |
| `/connectors remove <id>` | Uninstall a connector (refused while enabled) |
| `/connectors enable <id>` | Enable a connector and connect its servers now |
| `/connectors disable <id>` | Disable a connector and disconnect its servers |
| `/connectors connect <id>` | Connect an enabled connector's servers without a restart |
| `/connectors disconnect <id>` | Disconnect a connector's servers, leaving it enabled |
| `/connectors auth <id>` | Manage a connector's credential and report its auth state |
| `/connectors test <id>` | Connect in isolation, invoke one tool, and report per-step results |
| `/connectors stores [--check]` | Report each catalogue endpoint and its source; `--check` probes it |
| `/connectors marketplace show` | List the marketplaces configured for the Claude catalogue (base endpoint plus each added marketplace, tagged `default`/`config`/`added`) |
| `/connectors marketplace claude list\|add <source> [--force]\|remove <name>` | List, add, or remove an additional catalogue marketplace (an `owner/repo` slug, a GitHub SSH remote, an `https://` URL, or a local directory), written to the user-global `connectors.stores.marketplaces` |
| `/connectors help` | Show the usage block |

The same operations are available from a shell as `cdmn connectors <sub> …`.
Connectors are discovered under `.codemason/connectors/` (project) or
`~/.config/codemason/connectors/` (user-global). Their secrets live in the encrypted
credential store — the manifest stores only the credential *name*. Set
`connectors.enabled: false` to make the whole subsystem inert. See
[`docs/howtos/slashcommands/connectors.md`](docs/howtos/slashcommands/connectors.md)
and [`docs/howtos/config.md`](docs/howtos/config.md) §7.39.

---

## 8. Subagents & Agent Switching

Subagents are specialized agents that handle specific tasks. You can invoke them inline or switch to them interactively.

### Built-in Subagents

| Agent | Purpose | Use Case |
|-------|---------|----------|
| `general` | General-purpose coding (default) | Most tasks |
| `build` | Build, test, and fix compilation errors | Running tests, debugging failures |
| `plan` | Analysis and architecture | Code review, design discussion |
| `explore` | Fast codebase search and analysis | Finding code, understanding patterns |
| `ask` | Quick Q&A, told to answer without tools | Simple questions |

### Switching Agents

**Interactive switch (GUI):**
```
Tab / Shift+Tab         # Cycle through agents
/agent                  # Open agent picker dialog
/agent <name>           # Switch directly to an agent
```

**CLI invocation:**
```bash
cdmn run --agent plan "Design a REST API"
cdmn run --agent explore "How does the auth system work?"
cdmn run --agent build "Fix the failing tests"
```

---

## 8b. Background Agents (F13 & F14)

Codemason supports spawning multiple sub-agents concurrently for parallel task execution.
Use the `new_agent` tool to spawn a background agent while the parent continues processing.

### Spawning Background Tasks

**Via Agent Tool (in chat):**

The agent can spawn background tasks automatically:
```
User: Analyze the codebase in parallel — run explore to find patterns,
      and build to check for compilation errors.

Agent uses:
  /new_agent agent="explore" task="Find common patterns in src/ and list them"
  /new_agent agent="build" task="Run cargo check and list any errors" background=true
```

**Via GUI Commands:**

```
/agents     # List the built-in and custom agents (running ones are rows in the Sessions pane)
/cancel abc # Request cancellation of a sub-agent by task-id prefix
/task list  # List session tasks (the task-service equivalent of old todos)
/spawn explore "Find every call site of resolve_agent"   # detached, fire-and-forget
```

`/cancel <prefix>` asks the task registry to cancel the matching task; it does not
just hide the row. The task keeps running until its agent loop reaches the next step
boundary, and its row in the Sessions pane updates when it settles. A prefix that matches more
than one live task is refused and every match is listed, so re-run it with a longer
prefix; a prefix that matches nothing lists the live task ids.

`/spawn <agent> <prompt...>` launches a **detached** sub-agent straight from the
input line. It runs concurrently and appears in the Sessions pane, but nothing ever
waits on it: it is absent from `list_agents`, cannot be awaited with `wait_agents`,
and its result is never injected back into the chat. Use it for side-effect-only
work (writing a file, refreshing the index). Because nothing reads the reply body,
give the prompt a file to write; every completed sub-agent (detached or not) also
persists its full output to `log/subagents/<task-id>.md`. `/spawn` shares one
bounded launch set with every other GUI launch path (`agents.max_launching`,
default 4), so a second launch queues behind the busy ones and names them rather
than being refused outright.

**Via REST API:**

```bash
# Spawn a background task
curl -X POST http://localhost:9100/sessions/{sid}/tasks \
  -H "Authorization: Bearer token" \
  -H "Content-Type: application/json" \
  -d '{
    "agent": "explore",
    "task": "Analyze the authentication module",
    "background": true
  }'

# List tasks for a session
curl http://localhost:9100/sessions/{sid}/tasks \
  -H "Authorization: Bearer token"

# Get task details
curl http://localhost:9100/sessions/{sid}/tasks/{task_id} \
  -H "Authorization: Bearer token"
# Once "status" is "completed", "report_status": "truncated" means that "result" is only
# a part of the report. Before that it says nothing.

# Cancel a task
curl -X DELETE http://localhost:9100/sessions/{sid}/tasks/{task_id} \
  -H "Authorization: Bearer token"
```

### Configuration

Control background agent limits in `codemason.json`:

```jsonc
{
  "experimental": {
    "max_background_agents": 8,       // Max concurrent background tasks (default: 8)
    "background_agent_timeout": 3600  // Timeout in seconds (default: 1 hour)
  }
}
```

### Result Injection

When a background task completes, the result is automatically injected into the parent
session as a system message, allowing the agent to act on it in the next iteration.

A **detached** task (`/spawn`, or `new_agent` with `detached: true`) is the exception:
its completion is reaped but nothing is injected into the chat, and the full output is
written to `log/subagents/<task-id>.md` for retrieval with the `read` tool.

---

## 9. Sessions

Codemason persists conversations in sessions stored in SQLite.

```bash
# List sessions, grouped by project
cdmn session list
cdmn session list --project my-app   # one project only
cdmn session list --json             # machine-readable

# Resume a previous session (loads message history into the GUI)
cdmn session resume <session-id>

# Export a session to a portable archive (default: session_archive.tar.gz)
cdmn session export-archive <session-id> -o session_archive.tar.gz
cdmn session export-archive <session-id> --include-cost   # with what its turns cost (cost.json)

# Import a session from an archive written by export-archive
cdmn session import session_archive.tar.gz
```

### Multiple sessions in the GUI

The GUI keeps several sessions open at once. A session keeps working while
you look at another one; when it needs you (a permission prompt or a
question) its sidebar row shows an amber dot and the status bar shows `N need you`.

```text
/session new                 # start another session in this project
/session new ../other-repo   # ...or in a directory under the launch directory
                             #    or a `dirs.allowed_roots` entry
/session switch fix-parser   # focus by id, id prefix/suffix, or title prefix
/session list                # open sessions and their state
/session list --all          # every stored session, grouped by project
/session rename Fix the parser
/session pin                 # pin/unpin the focused session
/session archive             # archive and close it (/session unarchive <id>)
/session close               # close it; it stays in storage
/session unread              # mark unread (shows `o` until you open it)
/session fork                # copy this conversation into a new session
/session delete fix-parser   # delete for good (asks first)
/session section Reviews     # move this session to a sidebar section
/session section new Ideas   # ...or create one and move it there
/session section --none      # back under its project
```

You can select another session while a command such as `/websearch` or
`/bench run` still works: its report goes to the session you started it in. A
session you closed meanwhile shows it when you open it again.

`codemason` reopens the sessions that were open when it last exited;
`cdmn --new` starts a fresh one. Untitled sessions take their title from
the first prompt.

The left-hand sidebar lists sessions by project. `Alt+S` shows, focuses or
hides it; `Ctrl+N` opens a session; `Ctrl+Up`/`Ctrl+Down` move to the
previous/next one; `Alt+R` returns to the last one. Each row shows the
session's title, a coloured attention dot, its pull/merge request count and
an icon for the execution backend it runs on; a project heading is drawn a
fifth larger than the session titles under it with a tighter gap above it.
Right-click a session
row (or press `m` on it with the sidebar focused) for its menu: Open PR/MR,
Auto-fix on/off, Auto-merge on/off, Open in (editor, file manager, terminal), Pin, Mark as
unread, Rename, Fork, Move to section, Archive and Delete. A session with a
worktree also gets a `Terminal` entry that opens a terminal there, with a
startup bash comment naming the branch (or the project root and branch for an
isolated worktree). Right-click a
project heading for the project menu (New session, Open in, Rename project,
Properties, Move up/down, Select all, Collapse/Expand all, Archive all, Delete
project, which keeps the project's folder); with several sessions selected (`v` or `Ctrl`+click), the menu
on one of them acts on all of them.

### Auto-fix for pull and merge requests

A session can be bound to one pull request (GitHub) or merge request
(GitLab). With Auto-fix on, codemason checks it every minute and sends the
session a message when CI fails (with the end of the failing job's log;
a workflow that fails to start counts too), the branch has merge conflicts,
or someone else comments - a review comment, a
`CHANGES_REQUESTED` review, or a comment in the PR/MR conversation.

```text
/autofix bind            # bind the open PR/MR of this session's branch
/autofix bind 67         # ...or a number (#67, !12) or the PR/MR URL
/autofix on              # turn Auto-fix on for an existing binding
/autofix status          # binding, last poll, last trigger, attempts
/autofix off             # stop
/autofix merge on        # merge it once it is ready (also turns Auto-fix on)
/autofix unbind          # forget the PR/MR
```

A URL must name this project's repository exactly, so a link into a fork is
refused rather than bound by name. Binding a request that is already merged or
closed is allowed but says so - the watcher only polls an open one - and
`/autofix status` adds `Session archived: nothing is watched until it is
restored` for a binding whose session is archived. Only `help` takes an
argument: `/autofix unbind now` is an error, not a bare unbind.

In the GUI, the Auto-fix panel (`Alt+X`) lists every request Auto-fix watches,
each card followed by that request's wake-ups with the reason each one fired
(`5m - auto-fix: CI failed (attempt 1/3)`, newest first; a request that was never
woken lists none, and a merged or closed one is badged `Merged` or `Closed`),
and a right-click on a request's card offers **Remove**, which does the same as
`/autofix unbind` for that request after asking first. The request itself is
left open: nothing is merged, closed or pushed. The pane works without a
pointer: `Tab` reaches each card and the **Check now** button, `Enter` or
`Space` opens the request (or runs the scan), and `Shift+F10` on a focused card
opens **Remove** with its item focused, so `Enter` asks and `Esc` cancels.
Text the pane has to cut - a long request title, a header value - gives its
whole self back when the pointer rests on it.

A PR or MR the agent opens with `github_create_pr` or `gitlab_create_mr`, or
with `gh pr create` / `glab mr create` in a shell command, is bound
automatically **and watched from the start**: Auto-fix is on for the
session's first binding, so CI failures and review comments come back to
it without your asking. `/autofix off` turns it off and a later bind keeps
it off. To have new requests start with Auto-fix off, clear **Enable Autofix
for PRs** in the **Agent > Setup > Reviews** dialog (it is saved as
`vcs.autofix.default_on: false`); `/autofix on` still turns it on for a session. To do it all in one step, ask the agent to use
`autofix_add`: it pushes the current branch, opens a PR/MR into the branch it
was created from (or reuses the branch's open one), binds it and turns
Auto-fix on (unless you cleared that checkbox). Only committed work reaches the request, so it says so when your
working tree has uncommitted changes, and it refuses to run on the remote's
default branch - create a branch for the change first. The sidebar row's
pull-request count turns green when bound (its
request list marks the watched request with the `autorenew` icon) and amber
when Auto-fix has paused after 3 tries on one commit (`/autofix on` resumes). It
stops when the request is merged or closed, never force-pushes, and merges only
when Auto-merge is on;
its wake-up asks the agent to resolve the review threads it has addressed, and
to end the turn when the work is done or there was nothing to act on - it does
not wait for CI itself, because Auto-fix wakes the session again on its next
poll. Its prompt opens with Auto-fix's own instruction, above the request's
title and branch, because whoever can open a pull request chooses that title;
and a long or hostile review is cut at 2 KiB an item, 20 items and 16 KiB in
all, with what was left out counted, so a comment cannot crowd the instruction
out. A wake-up belongs to the request it was computed for: if the session is
rebound to a different PR/MR before it arrives, it is dropped, so a CI failure
about the old request never lands in a turn about the new one.
To have codemason merge it for you, pick **Auto-merge: on** in the session
row's menu: once the request is ready (checks green on the latest commit, no
conflicts, every review thread resolved, and the forge says it can merge) it
is merged with the repository's default method and its branch is deleted.
The request's card in the Auto-fix panel then starts with `auto-merge on`
(`auto-merge held` while Auto-fix is paused: it merges only while Auto-fix
runs, and the menu row says `Auto-merge: on (held until Auto-fix runs)`).
The ribbon's **Agent > Run** group carries both ends of that cycle without a
typed prompt. **Wrap it**, after **Resume**, asks first - a confirmation dialog
names what it is about to do, and the command runs only when you confirm it with
the filled button or `Enter` (`Esc` or Cancel closes the dialog and runs
nothing) - then asks the focused session to commit
the changes *it* made (reading `git status` first and leaving another hand's
edits and untracked files out of the commit), push the branch, open the pull
request and turn Auto-fix on. **Merge into** in the dialog chooses the branch the
request merges into: the branch yours was derived from is preselected, then come
the remote's default branch and the others, as last fetched. A request that is
already open keeps its target. **Wrap it** refuses
on a protected branch - `main`, `master`, `devel`, or whatever the checkout's
remote calls its default branch, read from git itself rather than from a cached
project row - and it re-checks the branch when the instruction leaves the input
queue, in case the turn it waited behind switched the checkout. **Merge it**,
after **Check it**, merges the request the session is bound to, but only when the
same fail-closed ready verdict Auto-merge acts on allows it, and it merges at
the commit that check approved: the merge is done on the binding's own
repository and host, so a session bound to a request elsewhere cannot merge that
repository's same-numbered request and a GitHub Enterprise binding is reached
through its configured API URL. When it cannot merge it raises a `Can't merge`
box naming the request and what holds it (a failing or unfinished check, a
conflict, an unresolved review thread, a reviewer still asking for changes)
rather than a click that appears to do nothing.
Every ribbon entry describes what it does in a one-sentence tooltip that
appears once the pointer rests on it, and the Agent > Run group's entries read
in the order the work happens: **Wrap it**, **Review it**, **Check it**,
**Merge it**. The title strip's quick-access buttons keep their short label
hover instead.
Auto-merge belongs to that one request: when the session is bound to a
different request (a new pull request the agent opens, say), it is off again
until you turn it on for the new one. A GitHub App that is installed on the
repository but never runs a check does not hold the request back: a check
suite with no runs that has waited over ten minutes is not counted as CI.
GitHub Enterprise Server hosts and the Auto-fix
settings go under `vcs` in your global `codemason.json` (a project's config
cannot set them); the enterprise token comes from `GH_ENTERPRISE_TOKEN`:

```json
{
  "vcs": {
    "github": {
      "hosts": [{ "host": "github.example.com", "api_url": "https://github.example.com/api/v3" }]
    },
    "autofix": {
      "poll_secs": 60, "max_attempts": 3, "max_total_attempts": 25,
      "default_on": true, "wake_on_green": true
    }
  }
}
```

### Pull request review

Codemason can review a GitHub pull request the way GitHub Copilot code review
does: a reviewing agent reads the change in a temporary worktree and one review
is posted, with a summary and one inline comment for each problem it finds
(with a suggested change where it has replacement text). Reviews are off until
you turn them on. The settings live in your global `codemason.json` under
`vcs.review` - a project's config cannot set them, so a cloned repository
cannot turn reviews on or choose the model that reads its code.

```text
/review on                  # turn reviews on
/review off                 # turn them off again
/review 12                  # review PR #12 of this project's repository
/review https://github.com/me/app/pull/12   # ...or by its URL
/review                     # review the PR this session is bound to
/review model anthropic/claude-sonnet-4-5   # review on a model of your own
/review model default       # ...back to the main model
/review model               # show the model reviews run on
/review status              # on/off, the model in effect and the last review
```

In the GUI, the Agent tab's **Setup** group carries **Reviews**: its dialog
holds **Enable Autofix for PRs** (whether new pull requests start with Auto-fix
on; it does not affect reviews), and sets the provider/model reviews run on - **Choose model...** opens the
provider and model pickers, and **Use main model** (or leaving it undefined)
makes reviews use the main agent's model - and the **Auto-Review** switch, the
same `vcs.review.enabled` setting `/review on` and `/review off` write.
The **Agent > Run** group's **Review it**, directly after **Wrap it**, asks for
confirmation and then runs the review on the pull request the session is bound
to, turning reviews on first when they are off (a typed `/review` request while
reviews are off still just answers with the `/review on` hint).

The review runs in a worktree of its own under the worktree root's `reviews/`
directory (`reviews/<project>-<id>/pr-<n>-<commit>`), so it never sits in a
session's worktree; a leftover one is listed by the Cleanup dialog as an orphan,
and the one a live review still holds is left alone.

With reviews on, a pull request bound to a session is reviewed once, by itself,
whether its Auto-fix is on or off,
the first time the watcher sees it - open, from a branch of the same repository
and with no review recorded yet. A pull request from a fork is reviewed only
when you ask with `/review`, because the reviewing agent can run commands. A
review that fails is recorded and not tried again on its own: the notice in the
session says why and names `/review <number>` to run it again. `/review` is also
how a pull request is reviewed again after new commits.

```json
{
  "vcs": {
    "review": {
      "enabled": true,
      "model": { "provider_id": "ollama_cloud", "model_id": "<model>" }
    }
  }
}
```

The review runs as the `general` agent with every tool, on the model in
`vcs.review.model` or, when that key is absent, the main model: the focused
session's model for `/review`, the model saved as `selected_model` for an
automatic review. The findings come back to the bound session as a review
wake-up: the agent fixes what is wrong, pushes, replies on each thread and
resolves it, and may answer that a finding is wrong instead. Until every
finding's thread is resolved the pull request is not reported ready and
Auto-merge does not merge it; an automatic review that is due or still running
holds that verdict the same way. `/review off` releases the hold at once, and a
review that has not been posted yet is discarded rather than posted. Reviews
are GitHub pull requests only: `/review` refuses a GitLab merge request.

### Projects

Every session belongs to a project: a local checkout with a name, an
optional base model and, when it was cloned from GitHub or GitLab, its
remote. A project is created the first time a session starts in its
checkout.

```text
/project                              # show the focused session's project
/project list
/project add ../other-repo            # register a directory
/project add git@github.com:me/x.git  # clone into this directory and register
/project rename Storefront
/project model anthropic/claude-sonnet-4-5   # model new sessions start on
/project model current                # ...or use this session's model
/project describe Online store         # shown after the name in the sidebar
/project backend podman               # new sessions here run tools in podman
/project backend sandbox              # ...or in one `backends` entry, by its id
/project backend global               # ...back to the global backend
/project refresh                      # re-read the remote, refresh request counts
/project prune                        # remove clean worktrees of archived sessions
/project remove Storefront            # drop it from the list (files are kept)

/session new --project Storefront                 # new session in that project
/session new --project Storefront --branch fix/x  # ...in its own git worktree
/session new --branch fix/x                       # same, in this project
```

With `--branch` the session gets its own `git worktree` at that branch, so
it does not disturb the project's main checkout. Quote a project name that
contains spaces: `/session new --project "My App"`. A session can only be
started in a project whose checkout is under the launch directory or a
`dirs.allowed_roots` entry. In the GUI, **File > Open** and **File > New** ask
first whether to trust a chosen folder outside the launch directory and every
`dirs.allowed_roots` entry: **Trust folder** appends it to your user-global
`dirs.allowed_roots` (the same effect as `/dirs add roots <path> --global`) and
opens it at once, while **Cancel** opens nothing. **Config > Setup > Dirs** lists
the roots the runtime enforces with **Add folder...**, **Test** (does it exist,
is it a directory, and which denylist pattern would refuse its files) and
**Remove** on each row, and every change applies at once with no reload.
Each sidebar row shows a pull-request icon with the
session's request count (`0` when it has none), drawn purple once its newest
request is merged and red while that request cannot land (its CI failed, or it
conflicts with its target branch), and an icon for the backend it runs on
(local computer, Docker, Podman, Kubernetes or remote); hover the row for its age, branch
and the pull/merge requests from that branch, which the card lists as Material
list items - the state in a round container and again as a small badge beside
the repository and number, an error badge naming why a request cannot land,
`+added -removed` in the diff colours and the `autorenew` icon on the request
Auto-fix watches. A click on one opens it in the browser.

The same data is available outside the GUI:

```bash
cdmn project list
cdmn project show Storefront
cdmn project add ../other-repo
cdmn project remove Storefront
```

To get a desktop notification when a background session needs you, add an
`on_notification` hook to `codemason.json`:

```json
{
  "hooks": [
    {
      "trigger": "on_notification",
      "command": "notify-send codemason \"$CODEMASON_NOTIFICATION_MESSAGE\""
    }
  ]
}
```

`CODEMASON_NOTIFICATION_KIND` is `waiting`, `finished` or `failed`.

### Pruning an old transcript

A session's messages can be aged out without deleting the session. The
operation is the same in the GUI and on the CLI; the session row survives, so an
expired conversation stays listed and resumable with an empty transcript.

```bash
# Report how many messages are older than 30 days - deletes nothing
cdmn db prune --days 30 --dry-run

# Delete messages older than the configured window
# (storage.retention.message_days, default 14)
cdmn db prune

# Delete messages older than 30 days
cdmn db prune --days 30
```

```
/db prune --dry-run --days 30     # GUI: report the count, delete nothing
/db prune --days 30               # GUI: asks "Delete messages older than 30 days?" first
/db help                          # GUI: subcommands, defaults, and caveats
```

`--days` accepts both `--days N` and `--days=N`; the value must be a positive day
count (a zero-day window would empty the store, so it is refused). The
confirmation dialog opens on `Cancel`, so a stray `Enter` deletes nothing.

To run the same prune automatically at every start, enable retention in
`codemason.json`:

```json
{ "storage": { "retention": { "enabled": true, "message_days": 14 } } }
```

Retention is **off by default**; with no `storage` section no message is ever
expired. While it is on, startup also expires activity-log runs (`/alog list`)
with no events in `activity_days` days (default 30). Deleting rows returns their pages to SQLite's freelist, so `codemason.db`
keeps its size until a `VACUUM` - which needs exclusive access, so stop every
other codemason process first.

The workspace snapshots behind `/undo` expire on their own: startup removes the
ones older than 14 days, whether or not retention is on. Change the limit with
`storage.retention.snapshot_days` (`0` keeps them forever).

---

## 10. HTTP Server Mode

Run codemason as a headless API server for IDE integrations or remote use:

```bash
# Start the server. Without openai.token / CODEMASON_TOKEN it prints a
# bearer token generated for this run to stderr.
cdmn serve

# With a custom bind address (default 127.0.0.1:3000)
cdmn serve --addr 127.0.0.1:8080
```

### API Endpoints

| Method | Path                                     | Description                    |
|--------|------------------------------------------|--------------------------------|
| GET    | `/health`                                | Health check (no auth)         |
| GET    | `/openapi.json`                          | OpenAPI 3.1 document (no auth) |
| GET    | `/config`                                | Get resolved configuration     |
| GET    | `/providers`                             | List providers and models      |
| POST   | `/sessions`                              | Create a new session           |
| GET    | `/sessions`                              | List all sessions              |
| GET    | `/sessions/{id}`                         | Get session details            |
| POST   | `/sessions/{id}/messages`                | Send a message                 |
| GET    | `/sessions/{id}/messages`                | Get session messages           |
| POST   | `/sessions/{id}/abort`                   | Abort session (archives and publishes `SessionAborted` event) |
| POST   | `/sessions/{id}/permission/{req_id}`     | Reply to a permission request: `allow`, `always` or `deny` |
| GET    | `/events`                                | SSE event stream (at most 64 concurrent connections; further connects get `503`) |
| GET    | `/v1/models`                             | OpenAI-compatible model list   |
| POST   | `/v1/chat/completions`                   | OpenAI-compatible chat completion (stream:false JSON; stream:true SSE) |

The full REST surface is described by an OpenAPI 3.1 document served at
`/openapi.json` (public — it carries no runtime data or secrets). It is rendered
from a single route table so it cannot drift from the served routes, and the same
table generates a dependency-free typed TypeScript client checked in at
[`docs/openapi/codemason-client.d.ts`](docs/openapi/codemason-client.d.ts):

```bash
cdmn openapi              # print the OpenAPI 3.1 document
cdmn openapi --client     # print the generated typed TypeScript client
```

All endpoints except `/health` and `/openapi.json` require the bearer token:

```bash
curl -H "Authorization: Bearer <token>" http://localhost:3000/providers
```

Rate limit: 60 requests per minute per session on the messages endpoint.

MCP servers come in three transports — `stdio` (a child process), `sse`, and
`http` (Streamable-HTTP request/response). An `http` server connects over plain
HTTP alongside stdio:

```json
{
  "mcp": {
    "my-http-server": { "type": "http", "url": "http://127.0.0.1:3000/mcp" }
  }
}
```

`type` is optional and defaults to `stdio`, matching every other MCP client, so
a command-launched server needs no transport key:

```json
{
  "mcp": {
    "my-stdio-server": { "command": "npx", "args": ["-y", "some-mcp-server"] }
  }
}
```

A config that is written back still carries an explicit `"type": "stdio"`.

### ACP server for IDE clients (`cdmn acp-server`)

codemason can serve the Agent Client Protocol (ACP) over stdio so an ACP-capable
editor (Zed, VS Code, JetBrains) can attach to it. This is **feature-gated and
disabled by default** — build with `--features acp-server` and set
`acp.server_enabled: true`:

```json
{
  "acp": {
    "server_enabled": true,
    "server_agent": "general",
    "agents": { "claude": { "id": "claude", "command": "claude-code-acp" } }
  }
}
```

```bash
cargo build --features acp-server
cdmn acp-server            # editor attaches over stdin/stdout
```

When either gate is closed the command exits with a usage error (code 2) rather
than serving. The endpoint handles `initialize`, `session/new`, `session/prompt`,
and `session/cancel`, streaming the driven session's text, reasoning, and tool
calls back as ACP `session/update` notifications.

### Execution backends (`/backend`)

A pluggable execution backend selects **where** a session's tools run. The
default is `local` (the host, exactly as before); `docker`/`podman` run them
inside a per-session container, `kubernetes` runs them in a pod on a cluster, and
`remote` drives a second codemason server over REST+SSE and mirrors its events locally.

```
/backend            # open the switcher: active backend + each backend's health
/backend podman     # switch directly to a backend by kind or id
/backend help
```

The container workspace is a **named volume, never a host bind mount**, so a
sandboxed tool cannot read or write the host working directory; `Bash` is still
gated by the full 7-layer host validator, and a provisioning failure fails the
turn instead of falling back to the host. Configure backends under the
`execution_backend` / `backends` keys (see the example `codemason.json` above).
`cdmn config` prints the resolved registry.

#### Kubernetes

Each session gets its own pod and volume in a namespace you name. Only the tools run
there; the agent and your model keys stay on your computer.

```jsonc
"backends": [
  { "id": "dev-cluster", "kind": "kubernetes",
    "image": "docker.io/library/debian:stable",
    "kubernetes": { "context": "dev", "namespace": "codemason" } }
]
```

```
/backend dev-cluster          # run the tools on the cluster
/sandboxes                    # list, stop and delete the sandboxes
/sandboxes cleanup            # preview: delete those of archived and deleted sessions, with files
```

- The workspace starts **empty**. Clone your project in the session, and push or copy
  out what you want to keep.
- An idle container ends after 60 minutes and its workspace is kept. Archiving a
  session removes the container only. **Deleting a session also deletes its files,
  7 days later** (`keep_workspace_days`).
- Anyone who can read secrets, start pods or run commands in pods of the namespace can
  read the credentials you put there. The last two also reach the workspace files.

The permissions your account needs, every setting and the known limits are in section 6
of [`docs/howtos/sandbox-backends.md`](docs/howtos/sandbox-backends.md).

### LLM security analyzer (`/security`)

An opt-in mode that asks an LLM to judge each proposed tool action and returns an
`allow` / `ask` / `deny` verdict with a rationale, published *before* the action
runs. It only ever **tightens** the static rules: a `deny` is hard, an `allow`
never overrides an explicit policy `deny`, and any analyzer failure (missing
model, provider error, timeout) degrades to the normal interactive prompt.

```
/security on        # enable and persist security_analyzer.enabled: true
/security off       # disable
/security status    # current state and the model used
/security revert    # clear the setting
/security help
```

### Drift watcher (`/drift`)

The drift watcher asks a small local model, Laya, every few tool steps whether
the agent is still working on your request. It runs in the background and stores
each answer so that you can label it.

**For now it is log only.** It changes nothing the agent does: it adds no
message to the conversation, pauses nothing, and has no say in permissions.
Laya has not been taught this task, so the answers are not yet known to be
useful. The point of this phase is to collect labelled examples and find out
whether the idea works.

```
/drift on                  # turn it on (saved; it stays on after a restart)
/drift off                 # turn it off; works at once, even in the middle of a turn
/drift                     # mode, address, counts, and the last five checks of this session
/drift label <value>       # label this session's latest successful check
/drift export <path>       # write all labelled checks to a new file
/drift help
```

The labels are `ok`, `exploring`, `repeating`, `stuck`, `scope` and `offtask`.

- It is off until you turn it on. `/drift off` keeps the stored checks and
  labels, and `/drift`, `/drift label` and `/drift export` still work.
- Only `/drift off` runs during a turn. The other `/drift` commands wait for the
  turn to end.
- It needs a Laya server that you run yourself. codemason does not start or
  install it. If the server is not running, turns carry on as normal. After three
  failed checks in a row, codemason stops checking in that session and tells you
  once. `/drift on` starts it again.
- The address must be on your own machine. Settings in a project's
  `codemason.json` are ignored: put them in `~/.config/codemason/codemason.json`.
  Every field has a default, so this is all it needs:

```json
{ "drift_watch": { "mode": "log" } }
```

`base_url` (default `http://127.0.0.1:8000`), `model` (default `typed-decisions`)
and `every_steps` (default 5) can also be set.

#### Laya on Fedora, in brief

These steps have not been run on Fedora 45. Allow about 1 GB of disk for the
model and 2 to 3 GB of RAM while the server runs. No GPU or Python is needed.

```bash
# Install the build tools and the server
sudo dnf install gcc curl jq sqlite
cargo install laya-rs2 --version 0.4.1 --locked

# First run: downloads the model, then leave it running
RAYON_NUM_THREADS=4 ~/.cargo/bin/laya serve --model-variant typed-decisions

# Health check, from a second terminal
curl -s http://127.0.0.1:8000/health
# expect: {"status":"ready","model":"typed-decisions"}
```

Then stop the server with Ctrl-C and run it as a user service: write
`~/.config/systemd/user/laya.service` as in the plan, then run
`systemctl --user daemon-reload` and `systemctl --user start laya`. Use
`systemctl --user stop laya` to free its memory. `/drift off` does not stop the
server.

The server answers only once it has loaded the model, so wait for the health
check before `/drift on`. If `XDG_CACHE_HOME` is set in your shell, the service
also needs it: see step 6 of Part A in the plan.

The full steps are in `specs/driftwatch/PLAN.md` (Parts A and B). They include
the service file, a timing check and how to remove it all. The design is in
`specs/driftwatch/SPEC.md`.

### OpenAI-compatible surface

When enabled, `cdmn serve` exposes `POST /v1/chat/completions` and
`GET /v1/models` behind the native bearer token, bridging to the same agent loop
(permission checks preserved):

```bash
curl -s http://127.0.0.1:3000/v1/chat/completions \
  -H "Authorization: Bearer <TOKEN>" -H "Content-Type: application/json" \
  -d '{"model":"<MODEL>","stream":false,"messages":[{"role":"user","content":"say hello"}]}'
```

`stream:false` returns an OpenAI `chat.completion` object; `stream:true` returns a
`chat.completion.chunk` `text/event-stream` ending in `data: [DONE]`. Enabling the
surface without a token makes `cdmn serve` refuse to start it rather than serve
it unauthenticated.

---

## 11. Environment Variables

| Variable               | Purpose                                        | Default                    |
|------------------------|------------------------------------------------|----------------------------|
| `ANTHROPIC_API_KEY`    | Anthropic API key                              | —                          |
| `OPENAI_API_KEY`       | OpenAI API key                                 | —                          |
| `GEMINI_API_KEY`       | Google Gemini API key                          | —                          |
| `GENERIC_OPENAI_API_KEY` | Generic OpenAI API key                       | —                          |
| `GENERIC_OPENAI_API_BASE` | Generic OpenAI endpoint URL (host + port)   | `https://api.openai.com`   |
| `GITHUB_COPILOT_TOKEN` | Copilot OAuth token (auto-discovered from IDE) | —                          |
| `OLLAMA_HOST`          | Ollama server URL                              | `http://localhost:11434`   |
| `OLLAMA_API_KEY`       | Optional auth for remote Ollama                | —                          |
| `HF_TOKEN`             | HuggingFace API token                          | —                          |
| `HUGGING_FACE_HUB_TOKEN` | HuggingFace API token (legacy name)          | —                          |
| `CODEMASON_CONFIG`        | Path to a config file                          | —                          |
| `CODEMASON_CONFIG_CONTENT`| Inline JSON config                             | —                          |

---

## 12. Permissions

Codemason asks for approval before performing potentially dangerous actions.
Control this behavior with permission rules in your config or with `--yes`:

```bash
# Auto-approve everything (use with caution)
cdmn run --yes "Delete all .tmp files"
```

**Permission types:** `file:read`, `file:write`, `bash:execute`, `web`,
`question`, `external_directory`

**Actions:** `allow` (always permit), `deny` (always block), `ask` (prompt the user)

Rules are evaluated last-match-wins. Example config:

```json
{
  "permission": [
    { "permission": "file:read", "action": "allow" },
    { "permission": "file:write", "action": "ask" },
    { "permission": "bash:execute", "action": "ask" }
  ]
}
```

---

## 13. Common Workflows

### Code Review

```bash
cdmn run --agent explore "Review the changes in the last 3 commits"
```

### Refactoring

```bash
cdmn run --agent build "Refactor the user module to use the repository pattern"
```

### Local Ollama for Privacy

```bash
ollama pull qwen2.5-coder:32b
cdmn run --model ollama/qwen2.5-coder:32b "Implement a binary search function"
```

### Project Setup

```bash
# Create a project-specific config
cat > codemason.json << 'EOF'
{
  "default_agent": "general",
  "agent": {
    "build": {
      "model": "anthropic/claude-sonnet-4-20250514",
      "prompt": "You are an expert in this project. Follow the conventions in CONTRIBUTING.md."
    }
  },
  "instructions": [
    "Use the existing test patterns in tests/",
    "Follow the error handling conventions in src/error.rs"
  ]
}
EOF

cdmn run "Add input validation to the create_user endpoint"
```

### Scaffold a New Project

The `/new` command (GUI) and `cdmn new` (CLI) scaffold a brand-new,
agent-friendly project in an **empty** directory:

```bash
mkdir my-project && cd my-project

# In the GUI
/new --language rust --type cmdline

# or CLI
cdmn new --language rust --type cmdline
```

The scaffold generates the codemason workspace (`.codemason/`, `specs/`, `log/`,
`.gitignore`, `AGENTS.md`), a runnable hello-world artifact set for 26
application languages (`rust`, `python`, `go`, `typescript`, `shell`, ...) in
`library`/`cmdline`/`tui`/`gui`/`webapp` layouts plus sample-document stubs for data,
markup, and build formats (`json`, `yaml`, `sql`, `cmake`, `maven`, ...) —
run `/new help` for the full list —
starter documentation (`README.md`, `QUICKSTART.md`, `STATS.md`, `docs/`),
and a git repository with an initial commit. Add `--github` or `--gitlab`
(mutually exclusive) to also create a private hosting repository and push;
add `--stack axum`/`--stack gtk4`/`--stack ratatui` (Rust; `/new help` lists the rest) to layer a framework starter on top. In the GUI the
scaffold steps stream into the message window as they complete.

```bash
# Rust web service starter, pushed to GitHub
cdmn new --language rust --type cmdline --stack axum --github
```

See [`docs/howtos/newproj.md`](docs/howtos/newproj.md) for the full manual.

### Research → Spec → Implement

The `cdmn research` workflow lets you gather information on a topic
before turning it into a spec. The new iterative engine decomposes the topic
into sub-questions, gathers sources for each one in parallel, verifies claims,
detects missing links, and stops adaptively.

Run any of these from the GUI prompt. Each run reports in one progress card in
the transcript: the command line, the phases, the per-engine counts table, the
result or the reason it failed (or was refused) are all inside the card.
A stopped or failed card offers **Continue**, as does each item's row menu in
**Research > List**, which also takes an optional follow-up question. From a
shell, `cdmn research create` ends with one line on stderr: the run's total
and per-stage time, LLM calls and tokens, and data fetched. The web and local
gather run in parallel, so they and the corpus analysis after them are timed
as one `gather+analysis` stage.

```text
/research create rust-async async/await idioms in stable Rust
/research create rust-async async/await idioms --depth deep --iterations 5
/research create rust-async --from-url https://example.com/article
/research continue rust-async focus on io_uring integration
/research cancel rust-async          # stop a run; Stop on its card does the same
/research create fireworks "Compare Fireworks AI, Together.ai and Groq" --mode competitive   # --format comparison-table is implied
/research create rust-async "async/await idioms" --mode supervisor --summarization-model ollama:phi4 --max-concurrent-research-units 3
/research create rust-async "async/await idioms" --evaluate
/research create brief "Vector databases" --max-concepts 3 --max-findings 10
/research create local-only "Project error handling" --use-local --papers
/research create vendors "Managed vector db vendors" --url-cloak
/research create llm-pricing "Current frontier model pricing" --age 30d
/research create small-suvs "compare the top 5 small SUVs in the UK" --type compare
/research create ai-models "AI model releases" --type track --property "price"
/research update rust-async --type track   # turn a finished report into a tracker
/spec create async-await Add async/await ergonomics --from-research rust-async
/spec specify async-await Add async/await ergonomics --from-research rust-async
/spec clarify async-await
/spec plan async-await "Rust 2024 edition, tokio runtime"
/spec tasks async-await
/spec analyze async-await
/spec checklist async-await security
/spec converge async-await
/spec feedback async-await "Users report panics on drop"
/spec constitution
/spec constitution "Allow up to four projects for plugin hosts"
/spec jtbd async-await
/spec update async-await
```

`/spec specify <specname> <feature> [--from-research <name>]` generates
`SPEC.md` only — an EARS spec with requirements and `[NEEDS CLARIFICATION]`
markers. It does NOT generate `PLAN.md`; use `/spec plan` after clarification.
When `sdd.branch_per_spec` is enabled, it also creates a `spec/<specname>` git
branch. `--from-research` links the spec to a research artifact via YAML
frontmatter and adds a `## Related Research` section to the SPEC.md body.

`/spec clarify <spec-id> [<focus>]` resolves the spec's
`[NEEDS CLARIFICATION]` markers, vague terms and undefined acronyms: the agent
asks up to five questions one at a time and writes each answer into
`SPEC.md`, under a dated `## Clarifications` section. Run it between
`/spec specify` and `/spec plan`.

`/spec plan <spec-id> <tech-context>` generates (or regenerates)
`specs/<spec-id>/PLAN.md` from the existing `SPEC.md` using the provided
technology context as guidance. Production feedback notes from `FEEDBACK.md`
are automatically surfaced in the plan prompt when the `sdd.feedback_loop`
config flag is enabled.

The plan groups tasks into phases (Setup, Foundational, one per user story in
`SPEC.md`, Polish), marks tasks that can run side by side with `[P]`, and
comes with `research.md` (decisions and the alternatives rejected) and a
runnable `quickstart.md`. `/spec impl <spec-id> --parallel` hands each group
of `[P]` tasks to sub-agents. To impose your own section layout, put
`spec.md`, `plan.md`, `testplan.md` or `constitution.md` in `specs/.templates/`.

`/spec tasks <spec-id>` generates `specs/<spec-id>/TASKS.md` (an ordered task
list derived from `PLAN.md`, with a per-phase checklist) and, unless
`/spec plan` already wrote one, `specs/<spec-id>/quickstart.md` (key
validation scenarios derived from `SPEC.md` acceptance criteria). Both are
deterministic extractions — no LLM call required.

`/spec analyze <spec-id> [--deep]` checks that `SPEC.md`, `PLAN.md` and
`TASKS.md` agree: requirements without tasks, tasks citing unknown
requirements, `TASKS.md` drift, open clarifications and constitution
violations, ranked critical to low. It never changes a file. Run it before
`/spec impl`, which warns when critical findings remain. `--deep` adds an
agent review for contradictions and inconsistent terms.

`/spec checklist <spec-id> [<focus>]` has the agent write a
requirement-quality checklist to `specs/<spec-id>/checklists/<focus>.md`
(default `requirements.md`). You tick its items once `SPEC.md` satisfies
them; `/spec impl` refuses to start while any item is unticked unless given
`--ignore-checklists`. With `sdd.quality_checklists` on, the first
`/spec impl` seeds `checklists/requirements.md`.

The `Session map` tab shows how far `/spec impl` has come. A task counts as done
only when its turn ended well: if the turn failed, was stopped or cut off, or its reply was
blocked or refused, the run pauses at that task until your next prompt. That prompt can
be about anything: once it is answered, the run sends the open task again. Autopilot
leaves a paused run alone, and Auto-fix messages wait in the queue. When the run
has ended, `Check coverage` on its card shows the report of `/spec coverage`.

`/spec converge <spec-id>` checks the code against every requirement after
`/spec impl`. When everything is met it logs `Converged` in
`specs/<spec-id>/CONVERGENCE.md` and leaves `PLAN.md` unchanged; otherwise it
appends `Converge:` tasks to `PLAN.md` for the next `/spec impl`.
`/spec status <spec-id> verified` warns unless the last check converged.

`/spec feedback <spec-id> <note>` appends a production feedback note to
`specs/<spec-id>/FEEDBACK.md`. Notes are advisory and surfaced during
`/spec plan` regeneration so real-world issues inform plan updates.

`/spec constitution [<request>]` creates `specs/CONSTITUTION.md` from the
default articles if it is missing and shows it; with a request, the agent
amends it and records a dated `## Amendment Log` row. Turn on
`sdd.constitution` in `codemason.json` to make `/spec plan` answer to the
articles through its `## Phase -1 Gates` checklist and `/spec validate` report
unjustified gate failures as errors.

`/spec update <specname>` re-reads the existing `specs/<specname>/SPEC.md`
and regenerates `PLAN.md` and `TESTPLAN.md` to match the current requirements.
The `SPEC.md` file is not modified; existing task IDs in `PLAN.md` are preserved
where unchanged. Archived specs cannot be updated.

`/spec create <name> <title>` also generates a `TESTPLAN.md` manual test
plan (with `TC-NNN` test cases) alongside `SPEC.md` and `PLAN.md`.

`/spec jtbd <specname>` performs a Jobs-To-Be-Done analysis of an existing
spec's `SPEC.md` and writes `JTBD.md` in the same spec folder. Use `--force`
to overwrite an existing `JTBD.md`, and `--agent <name>` to dispatch to a
specific agent instead of the default explore agent.

Or from the CLI:

```bash
# Flags may come before the name or after the topic; an unknown flag is an error.
# `cdmn research create -h` lists the common flags, `--help` every flag.
cdmn research create rust-async "async/await idioms in stable Rust"
cdmn research create --depth deep --format executive-summary rust-async "async/await idioms"
cdmn research create --from-url https://example.com/article rust-async
cdmn research continue rust-async "focus on io_uring integration"
cdmn research create --mode competitive fireworks "Compare Fireworks AI, Together.ai and Groq"   # --format comparison-table is implied
cdmn research create --mode supervisor --max-concurrent-research-units 3 rust-async "async/await idioms"
cdmn research create --max-concepts 3 --max-findings 10 brief "Vector databases"
cdmn research create --use-local --papers local-only "Project error handling"
cdmn research create --url-cloak vendors "Managed vector db vendors"
cdmn research create --age 30d llm-pricing "Current frontier model pricing"
cdmn research create --type compare --alternative PostgreSQL --alternative SQLite databases "databases for a small web shop"
cdmn research create --type track --property "price" ai-models "AI model releases"
cdmn research update rust-async --type track
cdmn research export ai-models --update   # the newest newsletter
cdmn research list          # aligned table; add --json for machine-readable output
# create, continue and update print a line per phase on stderr; add --json to
# stream every event as a `codemason-research: {json}` line on stdout
cdmn research reindex       # rebuild research/INDEX.md after moving items by hand
cdmn research open rust-async
cdmn research search "async"
cdmn research show rust-async
cdmn research archive rust-async
cdmn research unarchive rust-async
cdmn research delete rust-async --yes
cdmn research config        # the effective `research` settings as JSON
```

The CLI takes every option the slash command and the Create dialog take,
under the same names (`--from-url`, `--age`, `--fetch-concurrency`; the old
`--from-urls`, `--max-age` and `--fetch-concurrently` spellings still work).
Tuning knobs you set every time can live in `codemason.json` instead, and a
flag still overrides them for one run:

```jsonc
{
  "research": {
    "clarify": true,
    "models": { "summarization_model": "ollama:phi4" },
    "limits": { "fetch_concurrency": 4, "web_phase_timeout_secs": 300 }
  }
}
```

The HTTP API exposes the same surface at `GET /research`, `POST /research`,
`GET /research/<name>`, and `DELETE /research/<name>` (auth-protected).
`POST /research` returns `202 Accepted` with a `Location` header pointing to
`GET /research/<name>/events` (SSE stream of the run's events: a late client
gets the earlier ones replayed, and the stream ends with `done` or `failed`).
`POST /research/<name>/cancel` stops a run; `POST /research/<name>/archive`,
`/unarchive` and `/continue` (with an optional `{"message": ...}` body) and
`GET /research?all=true&q=<text>` match the slash command's lifecycle verbs. A run stopped after gathering
continues from its checkpoint with `research continue <name>`, without fetching
again; Ctrl-C stops a CLI run the same way.
`GET /research/<name>` supports `?full=true` to include `topic`, `queries`,
`output_format` and `model`.

Over HTTP, `type`, `alternatives` and `properties` choose and steer the type, and
`max_age` is `--age`:

```bash
curl -s -X POST http://localhost:3000/research \
  -H "Authorization: Bearer $CODEMASON_TOKEN" -H "Content-Type: application/json" \
  -d '{"name":"databases","topic":"databases for a small web shop","type":"compare","alternatives":["PostgreSQL","SQLite"]}'
```

`PUT /research/<name>` runs an item again, and with `{"type":"track"}` it turns a
finished report into a tracker. `GET /research/<name>/export?update=true` returns the
newest newsletter.

**Three types.** `--type report` (default) answers what is known about a topic.
`--type compare` finds alternatives, or takes yours (`--alternative`, up to 12),
fills a table with quoted values and ranks them. `--type track` follows the items of
a topic: the first run writes the current list, and every `/research update` after
it writes a newsletter with what was added, changed, removed or not confirmed.
`--property` names what to compare or record. The last two need a selected model.

- `--depth shallow|standard|deep` sets the searches, pages and time of all three.
- In the app, a comparison and a new tracker wait up to 5 minutes for you to check
  their list. `--no-review` skips that; the command line, HTTP and schedules never wait.
- "Source support: 8/10" says how well independent sites back a finding, value or item.
- A run keeps to `robots.txt` and `agents.txt`. A missing file restricts nothing; any
  other failure to read one skips the site. `--ignore-site-rules`, or the checkbox in
  **Research > Create**, turns this off for an item.
- PDF, Markdown, Word (`.docx`) and PowerPoint (`.pptx`) files are read without an
  option (`--use-pdf` is no longer needed). Pages built by JavaScript need an installed
  Chrome, Chromium or Edge, and are skipped on Windows.

A run caps its `## Concepts` and `## Findings` sections at 5 and 20 entries by
default, ordering each most-relevant-first (highest cited source rank, then
cited count) before truncation. Override per run with `--max-concepts N` /
`--max-findings N` (also accepted as `max_concepts` / `max_findings` on
`POST /research`) or persistently via the `research.max_concepts` /
`research.max_findings` config keys; `0` means unbounded. Scholarly engines are
excluded from research runs by default; pass `--papers` to include
academically-classified engines (OpenAlex) in the search sweep (the
`research.exclude_academic_engines` config key has no further effect, since
the exclusion is already the default), and
`--oa-enable` / `--no-oa` toggle open-access recovery for the run.

Select the artifact with `--format report|executive-summary|comparison-table|
source-bibliography|imrad|newsletter`. `newsletter` is the reader-facing
layout: it carries only the topic, executive summary, top 10 implications, open
questions, concepts, findings and the findings relationship diagram, and omits
the corpus quality scoreboard, research brief, search-query/engine/provider
blocks, data-quality sections, cross-references and references index. A report
whose synthesis came from the model is named by the LLM from its executive
summary (seeded with the topic, capped at 80 characters) rather than from the
first 80 characters of that summary.

Pass `--url-cloak` to write web source URLs as defanged plain text
(`hxxps://host[.]tld/…` in a code span) in the `Sources` bullets and the
`References Index` table instead of clickable links, so automated URL scanners
do not flag or reject the document. Non-URL rows are unchanged.

Pass `--age <SPAN>` to reject web sources published longer ago than the span,
where `SPAN` is `[n]d` days, `[n]m` months (30 days each) or `[n]y` years (365
days each) — `--age 45d` for the last six weeks, `--age 6m` for the last half
year. A source that carries no publication date is rejected as well, because
you asked for recent material and an undated page cannot be shown to satisfy
that. The window's start date (`today - span`, as ISO `YYYY-MM-DD`) is appended
to every decomposed search query as `after:YYYY-MM-DD`, so the engines steer
towards material inside the window rather than the run discarding an all-old
result set only after fetching it; the progress table shows what it dropped in
its own `age` column. A malformed span is a usage error (exit 2), and
`POST /research` rejects one with 422 rather than silently running unfiltered.
The flag is recorded in frontmatter, so `/research update` replays it.

Pass `--site <SITES>` to keep web sources from those sites only (comma-separated;
a site covers its subdomains), `--exclude-site <SITES>` to drop sites, and
`--prefer-sites` to favour the `--site` list instead of restricting to it:

```text
/research create tokio-io "Tokio async I/O design" --site tokio.rs,docs.rs
/research create llm-evals "LLM evaluation methods" --exclude-site medium.com
```

The Create dialog does not show these options; type them in the prompt.

Export a report as PDF, Word, HTML or citations (written to
`research/<name>/export/`):

```text
/research export tokio-io --format docx
/research export tokio-io --format bib
/research export ai-models --format docx --update
```

`--update` exports the newest newsletter of a tracker.

In the GUI, use the viewer's **Export** button or the List row menu's
**Export as ...** entries.

Re-run a research item on a schedule and get an alert when something changed:
the findings of a report, the values, alternatives or ranking of a comparison, or
the items of a tracker, with its new newsletter (runs while the app or `cdmn serve` is open):

```text
/research schedule tokio-io weekly
/research schedule tokio-io every 2d --notify-always
/research unschedule tokio-io
```

In the GUI, use the List row menu's **Schedule updates...** entry.

Ask a question answered only from an item's captured sources (no new
searching):

```text
/research ask tokio-io which runtime had the highest throughput?
```

In the GUI, open the report and use its **Ask** tab.

Check and edit the search queries before a run searches:

```text
/research create tokio-io "tokio io performance" --review-plan
/research plan approve tokio-io
```

In the GUI, turn on **Review the plan before searching** in the Create
dialog; the queries open in a dialog for editing before the search starts.
`/research plan` answers a run of the current project only; answer a plan of
another project in the dialog.

Group runs in a collection with shared instructions:

```text
/research collection create rust-io Prefer benchmarks from 2024 onwards
/research create tokio-io "tokio io performance" --collection rust-io --tag tokio
```

In the GUI, use **+ New collection** in the Research List's drawer.

Turn a run's sources into a table, one row per source:

```text
/research extract tokio-io --column "Throughput: requests per second reported" --column "Runtime: which runtime"
```

In the GUI, open the report and use the **Table** tab; **Export CSV** saves
it under the item's `export/` folder.

The `--tier` flag selects the analysis depth: `light` (minimal), `full`
(default), or `dissertation` (`full` plus a search pass for each of
`--chapter-count N` chapters, default 5, max 12). The `--mode` flag selects the execution strategy:
`tiered` (default single pipeline), `supervisor` (parallel sub-topic
researchers coordinated by a lead supervisor), or `competitive`
(supervisor graph specialised for comparing entities named in the topic; to have
alternatives found and scored, use `--type compare`). In `supervisor`
and `competitive` modes, `--max-concurrent-research-units N` caps the
number of parallel researchers (default 5). `--summarization-model`
selects a lightweight model for per-page webpage summaries, and
`--evaluate` appends a deterministic quality scorecard to the final report.

The report is written to a **dated** file, `research/<name>/RESEARCH-<YYYY-MM-DD>.md`,
alongside the QA companion `CORPA-<YYYY-MM-DD>.md`. The primary report is named
for the item's creation date (so an item answers the same path before and after
its first run); a later run writes its own dated file. That is what makes a
re-run non-destructive: an item accumulates one report per run date instead of
overwriting the last one. An item created by an older codemason keeps its legacy
undated `RESEARCH.md` / `CORPA.md`, and every read surface resolves whichever
file exists (newest dated first, legacy last).

Every report frontmatter also records an `invocation` line — the
verbatim `cdmn research create ...` command, `/research ...` GUI slash
command, or `POST /research` request summary that started the run. The
`/research update <name>` command (or `cdmn research update <name>` /
`PUT /research/<name>`) reads that line and replays the exact run,
writing a fresh dated report and companion while the earlier run's report
stays on disk. The original invocation is preserved on
`research continue` re-runs.

See [`docs/howtos/research.md`](docs/howtos/research.md) for the full workflow guide.

### Spec from an Architecture Document (govcreate)

Author a draft spec (plus `PLAN.md`/`TESTPLAN.md`) directly from an
architecture document — a local folder/file or a public URL:

```bash
cdmn spec govcreate payments-arch https://example.com/arch.html ./payments-svc
cdmn spec govcreate records-arch ./docs/sad.md ./records --language python --type library
```

The run acquires the document, extracts its structure, and authors the spec
via the configured model (`--model provider/model`, else the stored
`selected_model`). A non-empty target folder is refused unless `--force` is
passed. In the GUI use `/spec govcreate ...` with live staged progress and
Escape to cancel. See `docs/howtos/spec.md` §5.19.

### Spec status from the shell

```bash
cdmn spec status 001-auth              # current status and allowed transitions
cdmn spec status 001-auth in_review    # move it on (recorded in the audit trail)
```

The same transition rules and SDD gates as `/spec status` apply; a refused
transition exits 1. See `docs/howtos/spec.md` §5.10.

---

## 14. GUI Interaction

### Mouse Support

The GUI supports mouse interaction:

- **Scroll wheel** — scrolls the message pane or log pane.
- **Scrollbar drag** — click-and-drag the scrollbar track on any pane.
- **Drag a pane tab** — move, split or float a dockable pane; the layout is
  saved and restored on the next start (see `GUI-QUICKSTART.md`, "Panes and
  layout").
- **Drag a tab out of the window** — `Session map`, `Diff`, `Sessions`, `Context`,
  `Auto-fix`, `Log`, `Tasks` and `Memory` open in a window of their own. `Move to own window` in
  the tab's right-click menu does the same. Close the window to put the tab back (see
  `GUI-QUICKSTART.md`, "Tabs in windows of their own").
- **Drag the `Transcript` tab out of the window** — the selected session opens in a
  window of its own, with a full prompt. `Move to own window` in the tab's right-click
  menu and `Move Transcript to Own Window` in the command palette do the same. Close
  the window to have the session in the main window again; draft, attachments and queue
  are kept (see `GUI-QUICKSTART.md`, "Sessions in windows of their own").
- **Look at the `Session map` tab** — all active sessions with their agents, pull
  requests, loops and spec runs. `Go to next waiting` takes you to what needs you (see
  `GUI-QUICKSTART.md`, "Session map").
- **Drag the `Workflow` tab out of the window** - the open workflow gets a window of its
  own, and the tab is empty for the next one. `Move to own window` in the tab's
  right-click menu and `Move Workflow to Own Window` in the command palette do the same.
  Close the window to have the workflow in the tab again, if nothing is open there (see
  `GUI-QUICKSTART.md`, "Workflows in windows of their own").
- **Drop files on a window** — an image is attached to the next message of the session
  shown there, and any other file or folder is mentioned with `@` (see
  `GUI-QUICKSTART.md`, "Attaching files").
- **Right-click** — opens a context menu: **Copy**, **Cut** or **Paste** on the
  prompt, and **Cut**, **Copy**, **Paste** or **Select all** on any dialog text
  field (the field it is opened on takes the keyboard and keeps the selection
  the click landed on; Cut and Copy are disabled in a masked field and without
  a selection).

Pasting via right-click or **`Ctrl+V` | `Cmd+V`** behaves the same way: any
active selection is replaced by the pasted text. Press **`Alt+V`** (Linux/Windows)
or paste an image to attach it from the clipboard, or use **File > Attach
Images...** for the native file dialog. Transcript text is not selectable; `/clip`
copies the whole transcript.

The dialog text fields behave the same way. In the project **Properties**
dialog's description, the **New session** dialog's name and branch, **Rename**
and all seven `/loop` setup fields:

- A click places the caret on the character it landed on, and dragging selects;
  a right-click opens the Cut / Copy / Paste / Select all menu on every dialog
  text field.
- **`Ctrl+A` | `Cmd+A`**, **`Ctrl+C` | `Cmd+C`**, **`Ctrl+X` | `Cmd+X`**,
  **`Ctrl+V` | `Cmd+V`** (and **`Ctrl+Shift+V`** | **`Cmd+Shift+V`**) select
  all, copy, cut and paste, replacing any active selection.
- **`Tab`** and **`Shift+Tab`** move between the fields, and typing goes to the
  field the Tab selected.
- **`Enter`** or **`Esc`** sees what you just typed or pasted, even when the
  keystroke arrives in the same frame.
- A masked field (the provider dialog's API key and GitLab token) still shows
  bullets, and a click inside it reports a position in the secret.

The **`+`** button at the left end of the prompt is the other way in. It opens a
menu with two entries: **Add files or pictures** (the native file dialog) and
**Add folder** (the folder dialog). A picture you choose is staged as an image,
exactly as `Alt+V` stages one; any other file or a folder is written into the
prompt as an `@` reference instead, so it is read when you send the turn rather
than pasted into the prompt now:

```
Summarise @notes/2024-quarterly.txt and list @my notes/plan.md
```

An `@` reference may be quoted to hold a space, `@"my notes/plan.md"` (the quotes
are not part of the path), and may name a line range: `@src/a.rs#20-45` sends only
those lines. Inside the quotes only `\"` and `\\` are escapes, so a path written
with its own backslashes (`@"C:\my notes\file.txt"`) keeps them. **Add folder**
writes the folder with a trailing `/` on every platform, because that is what
makes the reference a folder, and a mention added after a word is separated from
it by a space so it is not read as an email address. Typing `@` in the prompt
opens a completion menu over the session's folder.

Staged images sit above the prompt as **removable thumbnails**, one per image:

- **Double-click** a thumbnail to open that image at full size (**Actual size** /
  **Fit to window**, **Close**). It stays staged, so the dialog is only a look.
- Click the **X** in its top-right corner to unstage it. Only that image leaves
  the list; the file on disk is never deleted, so you can attach it again.
- A thumbnail the window cannot decode still shows its file name, so you can see
  which one it is and remove it. Double-clicking a name does nothing.
- Staged images scroll sideways once they fill the row rather than squeezing the
  editor.

A staged image is sent to the model as image data, not as a file name, and it is
costed at a flat 1 000 tokens rather than by its size on disk. The model has to
be able to see it: if the model you are on has no vision, the log names it when
the image is sent, so pick a vision model with `/model` rather than assuming the
attachment is broken. PNG, JPEG, GIF, WebP, BMP, TIFF and SVG are all accepted;
each is labelled with its own media type when it is sent.

Images and diagrams in the transcript:

- An attached image shows as a thumbnail; click it to open the full-size view
  (**Actual size** / **Fit to window**, **Close**).
- A picture that a tool gave (an MCP tool, or `read` on an image file) shows the
  same way, under the call. The model sees it too, if it has vision; one without
  is told that there was a picture. Only the newest five pictures of tools are
  sent with a request; for an older one the model can call the tool again.
- On Linux a model can look at windows that you choose, with the tool `desk_look`. Turn `DESK`
  on with `/desk on`; see
  [Let a model look at a window](GUI-QUICKSTART.md#let-a-model-look-at-a-window).
- An image a reply writes on its own line, `![alt](path)`, shows inline at
  reading width; a relative path is read from the session's folder. Web images
  (`https://...`) are not loaded and are named instead.
- A ```` ```mermaid ```` block in a reply is drawn as the diagram (once the reply
  has finished); **Show source** swaps it for the code, and a click opens it at
  full size. A diagram that does not parse shows its source and the error.
- PNG, JPEG, GIF, WebP and SVG images are shown.
- An SVG can be attached like any image (**File > Attach Images...** or a
  pasted path): it is converted to a PNG (twice its size, at most 2048 pixels
  on its longest side) and the PNG is sent, since models take raster images
  only.

### Bang Commands

Prefix a prompt with `!` to run a shell command directly. The command output
is sent to the model for review and error resolution.

```
! ls -la
! cargo nextest run --lib
! git status
```

`cd` and `export` carry over to the next command in the session, whether you or
the model runs it. `cd ..` is refused; the `bash_reset` tool returns to the
working directory.

The command always runs on your own computer, even when the session uses a sandbox.

This also works in headless `cdmn run` mode:

```bash
cdmn run "! cargo check"
```

### Slash Commands

Type `/` in the input to open an autocomplete menu:

| Command | Description |
|---------|-------------|
| `/agent [name]` | Switch agent (dialog or direct) |
| `/clear` | Clear message history |
| `/compact [help]` | Summarise and compact history. Each compaction anchors on the previous summary, so only the newest is meaningful; `/compact prune [--all] [--dry-run]` deletes the superseded copies (`--all` deletes every summary behind a confirmation, `--dry-run` only counts) |
| `/help` | Show available commands |
| `/log` | Toggle log panel |
| `/theme [<name>\|system\|dark\|light\|list]` | Open the theme picker, or switch the colour theme (the choice is saved to `codemason.json` and kept on restart). In the picker, the edit button on a theme opens the theme editor: change its colours with a live preview, then Save (kept on restart) or Reset to default |
| `/verbosity low\|medium\|high` | Set how much the transcript shows (config key `verbosity`) |
| `/thinking-display show\|hide\|collapse` | Set how thinking text shows (config key `thinking_display`) |
| `/undo` | Remove the last turn and restore the files it changed |
| `/redo` | Put back the turn the last `/undo` removed |
| `/editor` | Edit the prompt of this session in `$VISUAL` or `$EDITOR` (GUI; leader `e`) |
| `/cost` | Tokens and cost of this session: `~` marks an estimate from list prices, `at least` a cost of which a part is not known. With Ollama Cloud also the credit left |
| `/cost refresh [on\|off]` | Show which prices are in use, or switch their daily download from models.dev (config key `price_refresh`, on by default) |
| `/stats [--days N] [--project] [--json]` | Usage and cost per model across sessions (CLI: `cdmn stats`) |
| `/model` | Switch model |
| `/thinking auto|off|low|medium|high` | Switch reasoning level for the active model |
| `/provider` | Change provider |
| `/provider_reset` | Reset provider credentials |
| `/queue [list\|clear\|next\|help]` | Inspect and control the message input queue |
| `/drift [on\|off\|label <value>\|export <path>\|help]` | Drift watcher, log only: ask a local Laya server whether the agent is on track and store the answers. `/drift off` also runs during a turn. See "Drift watcher" above |
| `/quit` | Ask to exit codemason, naming the open sessions; `Quit` exits, `Cancel` keeps them |
| `/system <prompt>` | Override system prompt |
| `/prompt help\|primary [agent]\|subagent [agent]\|list\|<agent>` | Inspect the assembled agent system prompt (read-only, no LLM call) |
| `/bench list` | List available benchmark suites and profiles |
| `/bench init <suite-or-all-or-full>` | Create benchmark data roots in sample mode or full-download mode |
| `/bench run <suite-or-profile-or-all>` | Start a background benchmark run and write workbook output |
| `/bench status` | Show active or last benchmark run status |
| `/bench open last` | Show the latest benchmark workbook path(s) and summary |
| `/bench cancel` | Cancel the active benchmark run |
| `/codeindex on` | Enable codebase indexing |
| `/codeindex off` | Disable codebase indexing |
| `/codeindex show` | Show index status and statistics (incl. graph; non-blocking, reports busy immediately) |
| `/codeindex reindex` | Trigger a full re-index (runs in the background; status bar animates `idx`) |
| `/codeindex lang <language>` | Filter code index by language |
| `/codeindex graph build` | Build the semantic edge graph (background thread; status bar animates `graph`) |
| `/codeindex graph lang <language>` | Build graph for a single language |
| `/codeindex graph export` | Export the graph in DOT/JSON format |
| `/codeindex explain <symbol>` | Show symbol node metadata and connections |
| `/codeindex path <A> <B>` | Find shortest path between two symbols |
| `/codeindex communities` | Run community detection and list communities |
| `/codeindex godnodes [n]` | Show top-N most-connected symbols |
| `/codeindex help` | Show code index help |
| `/context refresh` \| `/context help` | Manage the prompt context cache (`refresh` recomputes file tree, git status and README); `Alt+C` brings the pinned context-window tab to the front |
| `/scheduled [list]\|add\|remove\|enable\|disable\|detail\|run\|log\|help` | Manage the jobs that run an agent or a workflow on a schedule |
| `/spec create <name> <title> [--from-research <name>]` | Create a new spec (SPEC.md + PLAN.md + TESTPLAN.md) |
| `/spec specify <name> <feature> [--from-research <name>]` | Generate SPEC.md only (EARS spec with clarification markers) |
| `/spec plan <name> <tech-context>` | Generate PLAN.md from existing SPEC.md with tech context |
| `/spec tasks <name>` | Generate TASKS.md + quickstart.md from PLAN.md and SPEC.md |
| `/spec update <name>` | Regenerate PLAN.md and TESTPLAN.md from an edited SPEC.md |
| `/spec add <name> <requirement>` | Add an incremental requirement to an existing spec |
| `/spec feedback <name> <note>` | Append a production feedback note to FEEDBACK.md |
| `/spec analyze <name> [--deep]` | Check SPEC.md, PLAN.md and TASKS.md agree (read-only) |
| `/spec clarify <name> [<focus>]` | Ask up to five questions and write the answers into SPEC.md |
| `/spec checklist <name> [<focus>]` | Write a requirement-quality checklist; `/spec impl` waits until you tick it |
| `/spec converge <name>` | Check the code meets every requirement; add tasks for the unmet ones |
| `/spec constitution [<request>]` | Create, show or amend specs/CONSTITUTION.md |
| `/spec jtbd <name> [--force] [--agent <name>]` | Perform JTBD analysis on an existing spec |
| `/spec list \|search \|show \|validate \|status \|task` | Spec lifecycle commands |
| `/new --language <lang> --type <type> [--stack <name>] [--github\|--gitlab]` | Scaffold a new project in the current directory (46 canonical languages spanning the codeindex scanner set, from rust/python to json/sql/cmake; library/cmdline/tui/gui/webapp; optional GitHub/GitLab hosting + push) |
| `/new help` | Show `/new` usage, flag table, and supported values |
| `/spawn <agent> <prompt...>` | Launch a **detached** fire-and-forget background sub-agent from the chat input (not listed by `list_agents`, not awaitable, result never injected back); `/spawn help` for usage |

### Web Search Settings

The ribbon's **Config** tab sits directly after **File**, and its **Setup**
group carries **Websearch**. The dialog lists every engine `mf_search` searches
with, one card each, in the order the tool reports them: **OpenAlex** and
**Wikipedia** (both keyless), then **LangSearch**, **Tavily**, **Perplexity**,
**Exa** and **Serper**, each of which becomes a backend only when it has an API
key.

Each card carries:

- an **Enabled** box. Clearing it stops that engine being searched at all,
  while its key stays stored, so an engine you want to keep for later can rest
  instead of being deleted. Neither a search nor the tool's `engine` /
  `exclude_engines` parameters can bring a switched-off engine back, and
  `/websearch show` lists it as off rather than failed;
- an **API key** field where the engine needs one, showing the key already
  stored in `codemason.json`. The eye at the field's right opens it for reading
  and masks it again on the next press - useful for checking a key pasted from
  a password manager. The line under the field names the environment variable
  (`TAVILY_API_KEY`, `EXA_API_KEY`, ...) that overrides the stored value when it
  is set;
- the **polite-pool email** on OpenAlex's card. It is optional; giving one
  joins OpenAlex's polite pool and raises the daily request limit.

**Save** is only offered while something has changed. It writes to your
user-global `codemason.json`, or to the `--config` file when you started
codemason with one, and leaves every other key in the file alone; clearing a
field removes that key, and switching every engine back on removes the
`websearch` section entirely. The next turn searches with the new settings -
there is no restart. **Cancel**, the **X** at the right of the headline and
`Esc` close without writing.

Search API keys and the engine switches are user-global on purpose: a
project-local `.codemason/codemason.json` cannot set them, because repository
content must not spend your key on an engine of its choosing or silence one for
every session in that project. A key another tool put in the environment still
wins over the one stored here.

### Benchmark Workflow

## Scheduled Jobs

A scheduled job runs an agent or a [workflow](#workflows) at a time, again and again, or
for a webhook. Each time it runs is a run, and every run is kept in a history. Jobs run while the app or `cdmn serve`
is open. There are two places to define one:

- **In the app**, with `/scheduled add` or the **Scheduled** dialog. The job belongs to
  the project you add it in, and **Delete project** in the project menu deletes it with
  the project.
- **In your user config**, for a job with a webhook or notifications: see
  [Jobs in the config](#jobs-in-the-config).

`/scheduled`, the dialog and `cdmn scheduled` show both kinds, of all projects.

### Schedule Forms

| Form | Behaviour | Example |
|------|-----------|--------|
| `at <timestamp>` | One-shot — runs once at the specified time | `/scheduled add nightly general at 2027-01-15T09:00:00Z "Run tests"` |
| `from <timestamp> every <duration>` | Repeating — first run at the timestamp, then every duration | `/scheduled add nightly general from 2027-01-15T09:00:00Z every 30m "Run tests"` |
| `every <duration>` | Repeating — first run is duration from now | `/scheduled add nightly general every 2h "Run tests"` |

Durations use a positive integer + unit: `m` (minutes), `h` (hours),
`d` (days), `w` (weeks), `mo` (months = 30 days). Plural aliases
(`mins`, `hrs`, `days`, `wks`, `months`) are also accepted.

Timestamps are ISO-8601 (e.g. `2027-01-15T09:00:00Z` or
`2027-01-15T09:00:00+02:00`) or a clock time of your own (`5pm`, `17:00`,
`5am tomorrow`).

### Commands

| Command | Description |
|---------|--------------|
| `/scheduled` or `/scheduled list` | List all jobs, of the app and of the config |
| `/scheduled add <name> <agent> <schedule> "<prompt>"` | Create a job in the open project (`name` becomes its id) |
| `/scheduled add --keep-session <name> <agent> <schedule> "<prompt>"` | The same, but each run continues the session its last run left instead of restarting it |
| `/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]` | Create a job that runs a workflow: see [Jobs that run a workflow](#jobs-that-run-a-workflow) |
| `/scheduled remove <id>` | Delete a job of the app |
| `/scheduled enable <id>` | Resume a paused job of the app |
| `/scheduled disable <id>` | Pause a job of the app |
| `/scheduled detail <id>` | Show everything about a job |
| `/scheduled run <id>` | Start a job now; its schedule stays as it is |
| `/scheduled log [id]` | Show the 100 newest runs, of all jobs or of one |
| `/scheduled help` | Show usage |

If a job of the app and one of the config have the same id, name them `app:<id>` and
`config:<id>`. In a shell:

```
cdmn scheduled               # list the jobs and when they run next
cdmn scheduled log on-issue  # its runs, with the reason of a failure
cdmn scheduled run nightly   # run it to its end and print the reply
```

`cdmn scheduled run` exits with 0 on success, 1 when the run failed or could not
start, 2 for an unknown id or one that two jobs share, and 3 when its workflow waits for
your approval. It starts a paused job of the app too. Started with
`--config <file>`, the app and `cdmn scheduled` use the config jobs of that file. See
[the `/scheduled` page](docs/howtos/slashcommands/scheduled.md) for all the rules.

### The Scheduled Dialog

The ribbon's Agent tab ends with a **Schedule** group carrying **Scheduled**, which
opens a dialog over the same jobs. Each job is a card with its source (`app` or
`config`), its state, a **Schedule:** line in full words, its agent, next and last run,
its folder and a preview of its prompt. Every card has:

- **Run now**, which asks first, then starts the job once without moving its
  schedule;
- **History**, the newest runs of the job.

A job of the config is changed in its file, which the card names. A job of the app
also has:

- **Pause** / **Resume**, which turns the job off or on immediately, as
  `/scheduled disable` and `/scheduled enable` do;
- **Restart the session before each run**, which says what each run starts from - an
  empty transcript (ticked, the default) or the history its last run left
  (clear). It is the same option `/scheduled add --keep-session` sets, and it can be
  changed on a stored job without deleting and recreating it; it takes effect
  at the next run, so ticking it never deletes a transcript you are reading;
- **Delete**, which asks first, then removes the job.

**New job** asks for a name, agent, schedule, prompt and the same session
option - the `/scheduled add` arguments - and **Create job** stays disabled until they
are usable. Choose **A workflow** at **Runs** for a job that runs a workflow.

The dialog closes from the **X** at the right of its headline, or with `Esc`, or
with a click outside it - all three are the same action, so `Esc` from a
confirmation or from the form goes back to the cards and leaves what you typed
alone; only the cards themselves close the dialog.

Times in the dialog are your own clock: a start time typed with no zone
(`2026-01-02 09:00`, `09:00`, `5pm tomorrow`) means your local time and the job
runs then, while a time that names its offset (`2026-01-02T09:00:00Z`) is used
as given. A wall clock your zone skips - `2027-03-14 02:30` where the clocks go
forward over that hour - is refused instead of moved to a neighbouring instant,
so the field is marked and the dialog says the time does not exist; give another
time, or one with an explicit offset such as `2027-03-14T02:30:00+01:00`. The
cards write their schedule and their next and last run in local time too.
Everything is stored as UTC, so the schedule is the same instant wherever
codemason is restarted.

While the dialog is open it wakes once a second and re-reads the jobs,
so the wait under each card counts down on its own (`in 5m30s`, then `overdue
12s`) and a run that starts behind the dialog is on the card - a new
`Last run` line, and the run's own session in the Sessions pane - without the
pointer being moved to force a redraw.

Everything the dialog changes is stored in the database, so jobs and their
state survive a restart.

### How Jobs of the App Run

- A job runs in the project it was added in, whatever project is open. A job added
  in a session with a worktree of its own is tied to that folder: once the worktree
  is deleted, its runs end as `error`.
- Jobs run while the app or `cdmn serve` is open, also with no window. Due jobs
  are looked for every `scheduled.scheduler_tick_secs` (default 30). With several
  processes open, each due time starts one run.
- A time that passed while nothing was open is made up for by one run at the next
  start.
- A job that runs an agent keeps **one** session, listed in the Sessions pane with a clock. By
  default each run starts it empty. With `--keep-session`, or with the dialog's
  **Restart the session before each run** box unticked, each run continues it, and
  it grows. If you delete or archive the session, the next run opens a new one.
  Renaming it is safe. Deleting it while a run is going stops a run of this app, but
  not one of `cdmn serve`.
- A research update (`/research schedule`) has no session. Its result is in
  `/scheduled log`.
- The run uses the agents, the model and the backend of the job's project. To change
  the backend, use `/project backend`: `/backend` is refused in a job's session. A
  missing folder ends the run as `error`, and so does an unknown agent in a scheduled
  run; **Run now** is refused for an unknown agent. The job stays.
- A scheduled run is skipped while the previous one is still going, also when that
  run was interrupted and waits to be resumed. A one-shot then stays due and
  starts after it. **Run now** is refused meanwhile.
- To stop a job, pause or delete it. A paused repeating job skips the times that
  pass, and resuming does not start it at once. A one-shot that has run, or whose
  time passed while it was paused, cannot be resumed: add it again with a new time.
- `/scheduled log [id]` shows the 100 newest runs: start, job, what started it,
  outcome, backend and the reason of a failed or skipped one, or the result of a research
  update. The reply of an agent is in the job's session. A job that runs a workflow has no
  reply: open its run with **Show run** in the dialog's **History**.
- `cdmn session export-archive` includes a session's jobs unless you give
  `--no-scheduled`; `cdmn session import` leaves them out.

### Jobs That Run a Workflow

In the dialog, choose **New job** and then **A workflow** at **Runs**. Or type:

```
/scheduled add --workflow project-audit weekly-audit every 1w focus=the server
```

**Read what it will run before you create it.** Nobody is there to answer when it runs:

- Agents change files and run commands without asking, unless a rule denies it. The files in
  the job's folder can mislead them, so make jobs only in folders that you trust.
- A command step that your rules do not allow fails. With YOLO or `--yes` it runs, unless a
  deny rule under `agent.<name>.permission` of your default agent refuses it.
- The form shows the steps and commands but not the prompts of the agents. Read those in
  the workflow editor.
- The workflow file counts as it is when a run starts, so a later change changes the job.

**When an approval waits**, every open app says so in its main window. Press **Show
run** and answer in the Workflow tab, whichever project is open. In a shell, go to the
folder of the job and use `cdmn workflow approve <run>`. Until you answer, the job does
not start again.

[Jobs that run a workflow](docs/howtos/WORKFLOWS.md#run-a-workflow-on-a-schedule-or-for-a-webhook)
has an example for a schedule and one for a webhook.

### Jobs in the Config

A job in the config can also start for a **webhook**, notify other services and name its
folder and backend (spec `openhands` FR-013, FR-014, FR-018, FR-033).

Declare these jobs under the `scheduled` block in the user-global
`~/.config/codemason/codemason.json` (a project-local `.codemason/codemason.json` may not
set `scheduled`):

```jsonc
{
  "scheduled": {
    "enabled": true,
    "jobs": [
      {
        "id": "on-issue",
        "agent": "general",
        "prompt": "Triage issue {{payload}}",
        "trigger": { "kind": "webhook" },
        "webhook_secret_env": "ON_ISSUE_WEBHOOK_SECRET",
        "backend": "local"
      },
      {
        "id": "nightly",
        "prompt": "Run the tests and report failures.",
        "trigger": { "kind": "schedule", "schedule": "every 24h" },
        "directory": "~/Projects/site"
      }
    ]
  }
}
```

These jobs are on when the block is present, unless it sets `enabled: false`. Without
the block none of them runs. Set `"enabled": false` on a job to switch off just that one.
Jobs of the app are not affected by either.

Good to know:

- `directory` is the folder the job works in. Without it, that is the folder the app
  or server was started in.
- Do not use the id `runs`. The address `/scheduled/runs/<id>` belongs to the histories,
  so such a job cannot be reached over HTTP.
- Each due time starts one run, even with several windows and servers open. The
  exception is a repeating job without `directory`: it runs once in each folder an
  app or server was started in. Set `directory` to have it run once.
- A time you missed because nothing was open is made up for by one run at the next
  start.
- A scheduled run is skipped while the previous one is still going.
- The app applies a config change by itself. Restart `cdmn serve` after changing a
  job, or it may keep running the old version.
- A one-time job (`at ...`) runs once. To run it again, change its schedule text.
- `backend` is a kind (`local`, `docker`, `podman`, `remote`, `kubernetes`) or the `id` of an entry
  in `backends`. Any other value fails the run before a tool runs; it never moves to
  the host. The run history gives the reason.
- `workflow` in place of `agent`, `prompt` and `backend` makes the job run a workflow. A job
  that sets it together with one of them never runs, and the list says so.
- A next time of `-` means that no app or server has picked the job up in this folder yet.

The routes of `cdmn serve` know the jobs of the config only:

```sh
# Webhook: no server token, but the job's own secret (the value
# of the env var named by webhook_secret_env). A GitHub webhook can instead
# sign the body: X-Hub-Signature-256: sha256=<HMAC-SHA256>.
curl -s -X POST http://127.0.0.1:3000/scheduled/on-issue/webhook \
  -H "Authorization: Bearer $ON_ISSUE_WEBHOOK_SECRET" \
  -H "Content-Type: application/json" \
  -d '{"issue":"42","title":"fix login"}'
# → 200 {"run_id":"...","job_id":"on-issue","trigger":"webhook","backend":"local"}

# Inspect run history (bearer-authenticated)
curl -s http://127.0.0.1:3000/scheduled/runs/on-issue \
  -H "Authorization: Bearer <token>"
```

A completed run can notify Slack, GitHub, Linear, Notion, or a generic webhook;
each dispatch target names the environment variable holding its credential
(`token_env`), so no secret is stored in `codemason.json`.

## Trigger Rules

A trigger rule runs a prompt as a background agent when a checkable
condition becomes true. Rules are off until you opt in, in `codemason.json`:

```jsonc
{
  "piegap": { "triggers": true },
  "trigger": { "poll_interval_secs": 30, "max_rules": 32 } // optional; 5 s minimum
}
```

Then add a rule (or ask the agent, which uses the `trigger_add` tool and
asks your permission first):

```
/triggers add when target/build.done exists, run the tests and summarise failures
/triggers add --repeat --promote when CHANGELOG.md changes, review the new entry
```

Conditions, checked every poll interval with no model call:

| Condition | True when |
|---|---|
| `<path> exists` | the file or directory exists (`~` and `$HOME` expand; relative paths start at the session's directory) |
| `<path> changes` | its modification time or size differs from the last check |
| `command <cmd> succeeds` | the command exits 0 within 10 s; the bash tool must already run it without asking (each part of `a && b` is checked); line breaks, `$(...)`, backticks and `<(...)` are refused |

A rule fires once and is then disabled, unless added with `--repeat`, which
fires again on every false-to-true change. The session that owns the rule
gets a notice when it fires; `--promote` also shows the run's final reply.
If the session isn't open, the notice waits and shows when you open it.
Notices never start a turn. Manage rules with `/triggers list`, `enable`,
`disable`, `remove` and `status`.

### MCP notifications

An MCP server can push messages into the session you are looking at. Set the
server's `notification` mode in your user config
(`~/.config/codemason/codemason.json`; a project config cannot declare MCP
servers) and opt in:

```json
{ "piegap": { "mcp_notifications": true },
  "mcp": { "builds": { "type": "stdio", "command": "build-watch-mcp",
                       "notification": "inject_summary" } } }
```

- `inject_summary` shows the server's message as a notice in the focused
  session. No model call is made.
- `inject_and_run` starts a background run with the message as its prompt,
  and tells you it started. It never runs in your conversation, and only one
  run per server is live at a time. The run can use tools, so set this only
  for a server you trust.

Works for `stdio` and `sse` servers, not the `http` type. Log messages,
resource updates and a server's own custom notifications are delivered;
progress and other protocol traffic is not. Repeats are suppressed, at most
32 are handled per update, and raw payloads are never stored. With no
session open, notifications are dropped.

### Benchmark Workflow

The benchmark runner uses the **currently selected model/provider** in the GUI and writes one
normalized workbook per benchmark under:

```text
benches/<suite>/<language>/<YYYY-MM-DD UTC>/<provider>/<model>.xlsx
```

Typical workflow:

```text
/bench list
/bench init humaneval
/bench init humaneval --full
/bench init humaneval --full --language rust
/bench init mbpp --full
/bench init mbpp --full --language rust
/bench init multipl-e --language rust
/bench init all
/bench init all --full
/bench init full
/bench init humaneval --verify-only
/bench run quick
/bench run multipl-e --language rust --yes
/bench run all --yes
/bench status
/bench open last
/bench cancel
```

Notes:

- `/bench init <suite-or-all-or-full>` creates or refreshes `benches/data/<suite>/<language>/`.
- `/bench init all` initializes sample fixtures for every registered suite.
- `/bench init all --full` uses full upstream ingestion where available and falls back to sample fixtures for suites that do not yet support full-data initialization.
- `/bench init <suite> --full` pulls full upstream benchmark data for suites that support it.
- `/bench init humaneval --full` now pulls every HumanEvalPack language partition by default; use `--language <lang>` to target just one partition such as `rust`.
- `/bench init mbpp --full` now pulls every BC-MBPP language partition by default; use `--language <lang>` to target just one partition such as `rust`.
- `/bench init full` is a gated virtual target that is reserved for complete full-data ingestion across every suite.
- `/bench run <suite-or-profile-or-all>` runs in the background and records a workbook plus resume/debug sidecars.
- Use `--limit N` or `--cap N` to cap a run to the first `N` cases.
- `/bench status` shows active-run context while running and the last completion summary afterward.
- `/bench open last` prints the latest workbook path(s) so you can open or inspect results directly.
- `/bench cancel` requests shutdown of the active benchmark task.
- Use `--resume` to reuse a same-day workbook only when the benchmark/model/config hash matches.

### Key Bindings

| Key | Action |
|-----|--------|
| `Enter` | Send message |
| `Shift+Enter` | Newline in input |
| `Tab` | Complete the highlighted slash command (cycles agents when no `/` menu is open) |
| `Shift+Tab` | Cycle agents |
| `PageUp/PageDown` | Scroll messages |
| `Ctrl+PageUp/Down` | Scroll log panel |
| `Alt+1` / `Alt+2` (macOS `Cmd+1` / `Cmd+2`) | Go to the Transcript / Workflow tab |
| `Alt+L` (macOS `Cmd+Shift+L`) | Toggle the Log pane |
| `Alt+I` (macOS `Cmd+Shift+I`) | Toggle the TASKS pane |
| `Alt+M` (macOS `Cmd+Shift+M`) | Toggle the Memory pane |
| `Alt+C` | Bring the pinned Context tab (what the next request sends to the model) to the front, or give the front back to Sessions |
| `Alt+X` | Bring the pinned Auto-fix tab (the PR/MRs Auto-fix watches, with the watcher's own state) to the front, or give the front back to Sessions |
| `Alt+Q` (macOS `Cmd+Alt+Q`) | Open the queue-control menu (`Next` / `Stop`/`Resume` / `Clear` / `Show`) |
| `Alt+S` | Show/focus/hide the session sidebar |
| `Ctrl+N` | New session |
| `Ctrl+Up` / `Ctrl+Down` | Previous / next session |
| `Alt+R` | Most recently focused session |
| `Ctrl+C` | Copy selection / arm quit |
| `Ctrl+D` (macOS `Cmd+Q`) | Ask to quit (confirms the open sessions first) |
| `Esc` | Stop the running agent |

---

## 15. Data Storage

| Item                | Location                                |
|---------------------|-----------------------------------------|
| Config (global)     | `~/.config/codemason/codemason.json`          |
| Config (project)    | `./codemason.json`                         |
| Database            | `~/.config/codemason/codemason.db`            |
| Sessions & messages | Stored in the SQLite database           |
| API keys            | Stored obfuscated in the database       |

---

## Multi-Agent Orchestration (F6)

`codemason-core` includes a built-in orchestration layer that lets multiple agents collaborate on a single job.

### Register agents and start a job (Rust)

```rust
use codemason_core::orchestrator::{AgentRegistry, Coordinator, JobDescriptor, Responder};
use futures::future::FutureExt;
use std::sync::Arc;

let registry = AgentRegistry::new();

// Register two agents with overlapping capabilities.
let r_a: Responder = Arc::new(|p| async move { format!("A: {}", p) }.boxed());
let r_b: Responder = Arc::new(|p| async move { format!("B: {}", p) }.boxed());
registry.register("agent-a", vec!["search".to_string()], Some(r_a)).await;
registry.register("agent-b", vec!["search".to_string()], Some(r_b)).await;

let coord = Coordinator::new(registry);

// Sync: fan out to all matching agents and concatenate their responses
// (`start_job_first_success` returns the first non-error one instead).
let result = coord.start_job_sync(JobDescriptor {
    id: "job-1".to_string(),
    required_capabilities: vec!["search".to_string()],
    payload: "find TODOs".to_string(),
}).await?;

// Async: returns immediately; poll for status.
let job_id = coord.start_job_async(JobDescriptor { ... }).await?;
let (status, result) = coord.get_job_result(&job_id).await.unwrap();
```

Run the complete example with:
```sh
cargo run -p codemason-core --example orchestration
```

### HTTP API

When running `cdmn serve`, the orchestration endpoints are available under `/orchestrator`:

```sh
# Start a job (async)
curl -X POST http://localhost:3000/orchestrator/start \
  -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"required_capabilities":["search"],"payload":"find TODOs","mode":"async"}'
# → {"job_id":"<uuid>"}

# Poll for result
curl http://localhost:3000/orchestrator/jobs/<uuid> \
  -H 'Authorization: Bearer <token>'
# → {"id":"...","status":"completed","result":"..."}

# Live metrics
curl http://localhost:3000/orchestrator/metrics \
  -H 'Authorization: Bearer <token>'
# → {"active_jobs":0,"completed_jobs":3,"timeouts":0,"errors":0}
```

---

## Workflows

A workflow is a saved multi-agent process: a JSON file with agent steps,
commands, checks, lists of work and approvals. You run it from the app or from a shell. You can write
the file by hand, as here, or make it in the app (step 7). For six worked examples with
pictures, see [`docs/howtos/WORKFLOWS.md`](docs/howtos/WORKFLOWS.md).

**1. Save the file** as `.codemason/workflows/build-and-review.json` in your
project (the file name must match `name`). A copy in the user config folder's
`workflows/` also works; a project file wins.

```json
{
  "version": 1,
  "name": "build-and-review",
  "description": "Build a change, run the tests, have it reviewed, then ask me.",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" },
    "reviewer": { "agent": "general" }
  },
  "limits": { "agent_starts": 20, "minutes": 120 },
  "steps": {
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Implement: {{inputs.goal}}\nEarlier review, if any: {{steps.review.output}}"
    },
    "test": { "type": "command", "run": "cargo nextest run", "timeout_secs": 1500 },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Does the change meet this goal? {{inputs.goal}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": { "type": "approval", "message": "Accept this change?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ]
}
```

It builds the goal, runs the tests, has a second agent judge the result and, if
the judge says it fails (`contradicted`), builds again with the judge's reason,
up to 3 times. Then it asks you. Change `cargo nextest run` to your own test
command. Set a `model` on a role (`"model": "provider/model"`) to choose it.

**The same work for every item of a list** is a For each step, in a file with `"version": 2`:

```json
"tidy": {
  "type": "foreach",
  "items": "{{steps.list.output}}",
  "max_items": 40,
  "role": "builder",
  "prompt": "Correct the spelling in this file: {{item}}"
}
```

The list is a JSON array from an input or an earlier step. With `run` in place of `role` and
`prompt`, a command gets the item as `"$CODEMASON_ITEM"`. `"cost_usd": 5` in `limits` stops a run
that gets too expensive. See
[Lists](docs/howtos/WORKFLOWS.md#lists) in the how-to.

**A whole team as one step** is a Team step, also with `"version": 2`:

```json
"review": { "type": "team", "blueprint": "code-review", "context": "Review the last commit." }
```

It succeeds only if every task of the team is completed and no teammate failed. Add it with
**Team** in the editor's **Add** box, then set its blueprint, context, model and time limit. See SPEC.md section
19H.10.

**A step that works in a window** (Linux) is a desktop step, with `"version": 3`:

```json
"save": { "type": "desktop", "goal": "The file is saved.", "app": "Editor", "timeout_secs": 300 }
```

Turn `DESK` on, add the window and name it `Editor` first. Before each click or key press a card asks
you: Allow, Deny, or Allow always for the rest of the step. It works only in the app, not in a shell or
a scheduled job, and only one such step works at a time. Before it types or presses a key it clicks the
place in the window that is to get it, and the card names that place, because no program can ask the
desktop for the focus. Keep the window uncovered: a window on top of that place would get the click and
the text. See SPEC.md section 19H.12.

**A path that depends on a value** is a Condition step, with `"version": 4`:

```json
"enough": { "type": "condition", "value": "{{steps.test.output}}", "field": "coverage.lines", "compare": "at_least", "with": 80 }
```

Link its exits `yes`, `no` and `uncertain` to what comes next. `uncertain` means that the value could not
be compared, and fails the run unless it has a link. Add it with **Condition** in the editor's **Add**
box. See [example 7](docs/howtos/WORKFLOWS.md#example-7-go-on-only-from-80-per-cent) in the how-to.

**A step that asks you for facts** is an Ask step, with `"version": 5`:

```json
"details": {
  "type": "ask",
  "message": "What do we release?",
  "fields": [
    { "name": "version", "label": "Version", "type": "text", "required": true },
    { "name": "channel", "type": "choice", "options": ["stable", "beta"], "default": "beta" }
  ]
}
```

The run waits until you send the form in the Workflow tab, or press `Decline`. A later prompt reads an
answer with `{{steps.details.answers.version}}`. Link its exits `answered` and `declined`; without a link
`declined` fails the run. Add it with **Ask** in the editor's **Add** box. In a terminal that you opened,
`cdmn workflow answer <run>` asks field by field. See
[example 8](docs/howtos/WORKFLOWS.md#example-8-ask-for-the-release-details).

**2. Check it:**

```sh
cdmn workflow validate build-and-review
cdmn workflow show build-and-review
```

**3. Run it:**

```
/workflow run build-and-review goal=add a --version flag      # in the app

cdmn workflow run build-and-review goal="add a --version flag"   # in a shell
```

`run` first lists the agents and commands it will use. The run continues until
it ends or waits for you, at an approval or a form. In a shell it then exits with code 3.

**4. Approve or reject** (only you can; there is no timeout). In a shell this
needs a terminal that you opened yourself: `approve` and `reject` refuse in
scripts, in an agent's shell, and usually in a terminal opened from codemason.
On Linux and macOS they must also run in the foreground of that terminal.
This is not a security boundary against a program that detaches itself from
codemason on purpose.

```
/workflow approve <run>           # in the app
cdmn workflow approve <run>       # in a terminal you opened
cdmn workflow reject <run> "needs tests"
```

`<run>` is the id from `run`, or its first few characters. If several approvals
wait, add the step name: `approve <run> accept`. Use `--` before a note that
starts with `-`. See where a run stands with `/workflow status [run]`,
`cdmn workflow status [run]` and `cdmn workflow runs`.

**5. Cancel or resume:**

```
/workflow cancel <run>            # also works while the model is answering
cdmn workflow cancel <run>
cdmn workflow resume <run>        # after a crash or Ctrl+C
```

**6. Watch a run in the app:**

```
/workflow view                    # the latest run of this folder
/workflow view <run>              # one run; both work while the model is answering
```

`Show Workflow Run` in the command palette does the same as the first one.
Both show the `Run` side of the Workflow tab, beside the Transcript tab. Starting a
run does so too. `Alt+1` goes back to the transcript and `Alt+2` to the workflow
(`Cmd+1` and `Cmd+2` on macOS). Opening a session goes back to the transcript too.
What the tab shows can have a window of its own: drag the tab out. The tab stays in the
main window, empty for the next workflow, and `Alt+2` always goes there. If a window shows
the run already, `/workflow view <run>` brings that window to the front.
When an approval waits that you do not see, the tab says so. From top to bottom it
has:

- **Workflow run:** choose one of the 20 newest runs, of any folder.
- **Status and buttons:** `Fit` shows the whole graph, `Resume` continues an
  interrupted run, and `Cancel run` stops the run. It asks first, because a
  cancelled run cannot be resumed.
- **Graph:** one card per step with its state, and the links between them. Pan and
  zoom it; click a card to select the step.
- **Step list:** the same steps. Press Tab to reach it and use the arrow keys.
  When an approval waits, `Show` above the list takes you to it. After a
  click on `Show`, move the pointer away before you click `Approve` or `Reject`: a
  click in the place where `Show` was does not count.
- **Details of the selected step:** its question, reason, output and earlier
  attempts. A For each step lists its items here; select one for its output and session. `Open session` shows what the step did, in the transcript. When an approval waits,
  type a note if you want one and choose `Approve` or `Reject`.

The view also follows a run started with `cdmn workflow` in a shell; it reads it
again every 3 seconds. Two limits:

- If the run is interrupted, your decision is kept, but the run goes on only after
  `Resume`.
- A run of another folder can only be viewed. The tab names the folder; open a
  session there to approve, resume or cancel it in the tab. A run that a
  [scheduled job](#jobs-that-run-a-workflow) started is the exception: you can answer it
  from any project.

**7. Make or change a workflow in the app:**

```
/workflow new release-check       # a new one; nothing is written until you save
/workflow edit build-and-review   # one that exists
/workflow edit                    # the open one, or a list to choose from
```

These work while the model is answering. `Edit Workflow` in the command palette does the
same as the last one. While a workflow is open, both show that one; press `Close` or type
`/workflow edit <name>` for another. The completion of `/workflow` does not offer `edit`;
type it in full. All of them open the `Edit` side of the Workflow tab, except for a
workflow that is open in a window of its own: that window comes to the front. To work on
several workflows at once, give each a window.

A new workflow is saved in the project's `.codemason/workflows`, which is made in the
session's folder if there is none. It hides a workflow of the same name in the user
config folder.

1. Add steps with `Add agent`, `Add command`, `Add check`, `Add for each` and `Add approval`.
2. Select a step and fill in its settings. With nothing selected you see the
   description, inputs, roles and limits of the workflow.
3. Link steps: drag an exit of the selected step to another card, or choose `When` and
   `Go to` in the settings and press `Add link`.
4. Press `Dry run` to try the workflow first (see 8 below). Nothing is started.
5. Press `Save`. Only what you changed is changed in the file.
6. Press `Run`. A question shows the inputs, every step with its agent or its full
   command, and the warnings. It leaves out the prompts of the agents; read those in the
   settings. Nothing starts until you press `Start`.

If `Save`, `Run` or `Dry run` is not available, the reason is written below the buttons. A
workflow with errors can be saved, but not run. If you copied a file by hand and its `name` is
wrong, press `Use the file name` in the settings of the workflow.

| Key in the editor (macOS: `Cmd` for `Ctrl`) | Does |
| --- | --- |
| `Ctrl+S` | Save |
| `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |
| Arrows, `Home`, `End` in the step list | Select a step |
| Arrows on a card | Go to the nearest card in that direction |
| `Alt` + arrow, on the step list or a card | Move the card |
| `Delete` or `Backspace`, on the step list or a card | Delete the selected step or link |

- **Someone else changed the file?** Nothing is written. You see the difference and
  choose `Load from disk`, `Overwrite` or `Cancel`.
- **Unsaved changes?** Closing the workflow, opening another one and quitting ask first.
  If one in a window of its own has some, quitting asks once and names all of them.
  Ctrl+C in the terminal that started the app, a stop signal, logging out of the system
  and a crash cannot ask, so the changes are lost.
- **Not in the editor:** renaming, copying or deleting a workflow file, changing a run that
  has started, and opening a file that is not valid workflow JSON.

**8. Try a workflow before you run it:**

Press `Dry run` in the editor. You say how each step ends, and see where a real run would
go. Nothing is started: no agent is asked, no command is run and no file is written. It
works with unsaved changes, but not with errors.

1. Read the selected step: its command, prompt or message.
2. Press one of its results, such as `done` or `failed`. The first step that is open then
   is selected.
3. Go on until you see `The run would complete` or `The run would fail`.
4. Press `Back` to try another result, or `Restart` to begin again.
5. Press `Close dry run` to go on editing.

- **The path** is listed under `Path so far`. Select a row with a result to see that step
  as it was then. A row without one is an open step, as it is now. The graph shows how
  things stand now.
- **Inputs** are fields below the step. An empty required one does not stop you: the
  prompt reads `(input goal)` there. The values are kept while the workflow is open. A
  real run does not get them.
- **Output of a step** reads `(output of build)`, because nothing has run. As in a real
  run, that of a skipped step reads `(step build did not run)`, and in a loop that of the
  repeating check is empty on the first attempt.
- **Limits** count as in a real run: `queued` means that `parallel` is reached, and
  `Agent starts` counts towards `agent_starts`. A check that repeats shows `attempt 2 of 3`.
- **By keyboard:** `Tab` to a result and press `Enter` or `Space`. The first result of the
  next step then has the focus, so `Enter` walks the first results to the end. The arrow
  keys go to the other results. A long command, prompt or message is a stop for `Tab` too:
  scroll it with `Up`, `Down`, `Page Up`, `Page Down`, `Home` and `End`.
- **Not shown:** whether a command needs your permission, how long a run takes and what it
  costs. A dry run cannot tell you whether a prompt is good.

**9. Ask the agent for a workflow:**

In the desktop app, describe the job in the chat: "Draft a workflow that builds a change,
runs the tests and has it reviewed." The agent draws it. You decide.

1. The draft opens in an empty `Workflow` tab, unsaved. The chat stays in front: press
   `Show` in the chat, or `Alt+2` (`Cmd+2` on macOS). Check it, try it with `Dry run`, then
   press `Save`.
2. If it cannot open there, the chat says that a draft is ready. Press `Open in a window`
   or `Discard`.
3. To change an open workflow, ask in the chat, then press `Show` there. The changes are
   listed above the editor: `The agent proposes 3 changes`.
4. Read them. `Show on canvas` shows the result, with `new`, `changed` and `removed`.
5. Press `Accept` or `Refuse`. `Accept` makes all of them as one step that `Ctrl+Z` undoes.
   Nothing is saved until you press `Save`.

- **You can go on editing** while the list waits. If your edit no longer fits it, `Accept`
  changes nothing and says why. Undo your edit, or press `Refuse`.
- **The agent cannot** save, run or accept anything with its workflow tools. An agent that
  may write files can still write a workflow file with the file tools.
- **The agent hears your decision** with the next message you type.
- **Quitting loses** a draft that waits and a list that waits, without a question.
- **Without these tools:** sub-agents, teammates, workflow steps, scheduled and triggered
  runs, `cdmn run`, the server, the web API, and sessions on another machine or in a sandbox.
- How good a draft is depends on your model, so check it before you save it.

**Read this before you start a real run:**

- **Agent steps can edit files and run commands without asking.** They follow
  the rule for sub-agents (`docs/howtos/permissions.md`, 7.3); deny rules still
  apply. Starting a workflow is your consent, so read the file first.
- **Command steps ask you in the app**, except for programs on the built-in safe list
  (`docs/howtos/bash.md`). Besides `echo` and `ls` it has `cp`, `mv`, `mkdir` and
  `touch`, so **these change files without a question**. In a command joined with `&&`,
  `;` or `|`, every part must be on the list. A part with `>`, `<`, a backtick or `$(`
  never counts as safe. In a shell command steps cannot ask: the step
  fails at once unless a permission rule allows the command or you pass
  `--yes`. `--yes` is not remembered; pass it on each `run`, `resume`,
  `approve` and `reject`.
- After Ctrl+C (exit code 130) and once `cdmn` has exited, you can `resume`
  the run at once. After a crash, a killed process or closing the app, wait
  about a minute. `resume` runs the unfinished steps again, so they may repeat
  changes they already made.
- A run belongs to the folder it started in. `approve`, `reject` and `resume`
  from another folder are refused (exit code 2) with the folder to use; run them
  there. `status`, `runs` and `cancel` work from anywhere.
- On Windows, when a command step is stopped (cancel, Ctrl+C or timeout),
  programs that Git for Windows started through `exec` (such as `sleep` or a
  nested `bash`) can keep running.
- In a shell, log lines go to standard error. Add `2>/dev/null` or
  `--log-level error` for quiet output.

Exit codes of `cdmn workflow`: 0 completed, 1 failed or cancelled, 2 usage or
validation error, 3 waiting for approval, 130 Ctrl+C. Full reference: SPEC.md
section 19H.

---

## Troubleshooting

**"No Copilot token found"**
→ Ensure GitHub Copilot is active in VS Code or JetBrains, or set `GITHUB_COPILOT_TOKEN`. The token is read from `~/.config/github-copilot/apps.json`.

**"No API key found for provider"**
→ Set the environment variable (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`) or run `cdmn auth <provider> <key>`.

**"Failed to connect to Ollama server"**
→ Ensure Ollama is running (`ollama serve`) and accessible at the configured host.

**"No models found on Ollama server"**
→ Pull a model first: `ollama pull llama3.2`

**Permission prompts are annoying**
→ Add `"permission": [{"permission": "file:read", "action": "allow"}]` to your config, or use `--yes`.

**See debug output**
→ Run with `cdmn --log-level debug run "..."` for verbose logging.

---

For full details, see [README.md](README.md) and [SPEC.md](SPEC.md).

## Research prompt configuration

The `/research create` synthesis prompt accepts optional `codemason.json`
keys under a top-level `research` object (see SPEC.md → "Research
Configuration" for the full schema):

- `research.models.research_model` / `compression_model` /
  `final_report_model`, `research.supervisor.max_concurrent_research_units`
  and `research.evaluate.enabled` set the default for every run. A per-run
  flag wins (`--research-model`, `--compression-model`,
  `--final-report-model`, `--max-concurrent-research-units`, and
  `--evaluate`). Each model override (`provider:model`)
  selects the model for its phase; an unset phase uses the active model
  (compression falls back to the research model).
  The per-page summarization model has no config key; pass
  `--summarization-model` to `research create`.

```jsonc
{
  "research": {
    "models": {
      "compression_model": "ollama:phi4",
      "research_model": "openrouter/anthropic/claude-sonnet-4-20250514",
      "final_report_model": "openrouter/anthropic/claude-sonnet-4-20250514"
    },
    "supervisor": {
      "max_concurrent_research_units": 3
    },
    "evaluate": {
      "enabled": true
    }
  }
}
```

All keys are opt-in. The prompt builder also
enforces a fifth **Sources Cited / Date Spread** paragraph and a
recency-weighting rule when the corresponding knobs are enabled, and falls
back to a deterministic mechanical extraction when the LLM response cannot be
parsed into the required structure (FR-005/FR-006).
