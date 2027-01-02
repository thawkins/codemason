<div style="page-break-after: always; text-align: center; padding-top: 15em;">

<h1 style="font-size: 3em; margin-bottom: 0.2em;">codemason</h1>
<h2 style="font-size: 1.5em; font-weight: normal; color: #555; margin-top: 0;">Technical Specification</h2>        <p style="margin-top: 4em; font-size: 1.1em;">        <strong>Version:</strong> 1.0.202</p>
        <p style="font-size: 1.1em;">
          <strong>Date:</strong> 2026-12-18
      </p>
  <p style="font-size: 1.1em;">
    <strong>Author:</strong> Tim Hawkins &lt;tim.thawkins@gmail.com&gt;
  </p>
<p style="margin-top: 6em; font-size: 0.9em; color: #777;">
    <a href="https://github.com/thawkins/codemason">github.com/thawkins/codemason</a>
  </p>

</div>
---

## Executive Summary

Codemason is an open-source AI coding agent with a desktop GUI and a CLI, written entirely in
Rust and distributed as a single statically-linked binary with zero external
runtime dependencies. It orchestrates multiple LLM providers — Anthropic,
OpenAI, OpenAI Account (ChatGPT), GitHub Copilot, Google Gemini, Hugging Face,
Ollama (local and cloud), xAI Grok, Generic OpenAI-compatible endpoints, Azure
AI Foundry, Azure Resource (File), Amazon Bedrock, OpenRouter, and a Model
Router provider — behind a unified streaming interface,
giving developers a powerful,
provider-agnostic assistant that runs wherever a terminal does.

### What It Does

Codemason bridges the gap between conversational AI and hands-on software
engineering. An agent can read and write files, execute shell commands, search
codebases, manage Git and GitHub workflows, query language servers, read PDF
documents, and coordinate with other agents — all through a
large built-in tool library organised across multiple categories. Every tool
invocation passes through a multi-layered security and permission system that
gives the user full control over what the agent can and cannot do.

### How It Works

At its core, codemason follows a **session → agent → tool** loop. A session
processor manages the conversation with the LLM provider, the agent system
defines personality and capabilities via profiles, and the tool registry
dispatches execution requests. An asynchronous event bus (built on tokio)
connects all components, enabling real-time streaming of tokens, tool results,
and status updates to both the GUI and the HTTP API.

```mermaid
graph LR
    User[User] --> GUI[GUI / HTTP API]
    GUI --> SP[Session Processor]
    SP --> LLM[LLM Provider]
    SP --> AP[Agent Profile]
    SP --> TR[Tool Registry]
          TR --> Tools[File ops, Bash, GitHub,<br/>code index, memory, teams,<br/>PDF, web, ...]

```

**Figure 1:** Core Execution Loop — High-level session/agent/tool flow

### Key Capabilities

| Capability | Summary |
|-----------|---------|
| **Multi-provider LLM** | Every provider registered in `codemason-llm` (`crates/codemason-llm/src/providers/`), with automatic model discovery, health monitoring, streaming, vision, and reasoning levels |
| **Desktop GUI** | egui window with dockable panes, streaming markdown, syntax highlighting, slash commands, native file dialogs, and image support (attachment thumbnails, inline reply images from the session's folder, web images not loaded, a full-size view; PNG, JPEG, GIF, WebP, SVG; an attached SVG is rasterised to PNG for the model) and Mermaid diagrams drawn in the transcript (pure-Rust `mermaid-rs-renderer`, themed with the Material colours); a bare `http(s)://` or `mailto:` address in a reply is drawn as a clickable link (`markdown::autolink_bare_urls` wraps it in `<...>` before rendering, leaving existing links, images and code alone and keeping trailing punctuation, an unmatched `]` or a trailing `_`/`*` outside or inside the link as CommonMark requires); the default frontend (`cdmn run` stays headless) |
| **HTTP Server** | REST + SSE API (Axum) for headless operation and external integrations |
| **Tool System** | Broad tool coverage across file ops, shell, search, GitHub, GitLab, code index, memory, teams, sub-agents, PDF, web, and MCP |
| **Code Intelligence** | Tree-sitter parsing (15+ languages), Tantivy FTS, symbol/reference search, and code index queries |
| **Persistent Memory** | Two-tier system — file blocks and a structured SQLite store with FTS5 recall — with automatic extraction, decay, compaction, and a knowledge graph |
| **Teams & Swarms** | Multi-agent coordination with named teammates, shared task lists, mailbox messaging, and swarm decomposition for parallel work |
| **Security** | Permission rules (allow/deny/ask), 7-layer bash safety, file-path guards, secret redaction, resource limits, and YOLO mode for trusted environments |
| **Skills** | Loadable skill packs (bundled or custom YAML) that inject tools, prompts, and file context into agent sessions |
| **Custom Agents** | OASF-based agent profiles with configurable models, tools, permissions, and personality |
| **Autopilot** | Autonomous operation mode with configurable iteration limits and permission auto-approval |

### Who It's For

Codemason is designed for software developers and teams who want an AI assistant
that lives in their terminal, respects their security boundaries, and learns
from their workflow over time. It is equally suited to interactive pair-programming
sessions and headless CI/CD integration via its HTTP API.

### Technology

| Aspect | Detail |
|--------|--------|
| **Language** | Rust (edition 2024) |
| **Async runtime** | tokio |
| **GUI framework** | egui / eframe, with craft-ui docking and craft-keymap shortcuts (`codemason-gui`) |
| **HTTP framework** | Axum |
| **Database** | SQLite (rusqlite, compiled-in) |
| **Full-text search** | Tantivy |
| **Code parsing** | tree-sitter (15+ grammars compiled-in) |
| **Embeddings** | ONNX Runtime (optional, `all-MiniLM-L6-v2`) |
| **Binary size** | Single static binary, ~50 MB release |
| **Platforms** | Linux, macOS, Windows (cross-compiled) |

### Project Status

Codemason is in **beta**. The core architecture, tool system,
GUI, HTTP server, memory system, spec management, skills system, research system,
multi-agent coordination, security layer, code index semantic graph,
plugin system, connector system (§19C), execution backends (§19D), the Agent
Client Protocol client and server (§19E), scheduled jobs (§19F), and
release packaging are functional and under active development. The specification
below documents the current state of all subsystems.

---


## Table of Contents

- [Executive Summary](#executive-summary)

### Part I: Foundation & Basics

- [1. Overview](#1-overview)
- [2. Architecture](#2-architecture)
- [3. Core Features](#3-core-features)
- [4. Security & Permissions](#4-security--permissions)
- [5. Configuration](#5-configuration)

### Part II: User Interface & API

- [6. Graphical User Interface (GUI)](#6-graphical-user-interface-gui)
- [7. HTTP Server & API](#7-http-server--api)

### Part III: Data & Knowledge Systems

- [8. Code Index](#8-code-index)
- [9. Memory System](#9-memory-system)
- [10. Spec Management](#10-spec-management)
- [11. Research System](#11-research-system)
- [11A. Project Scaffolding (`/new`)](#11a-project-scaffolding-new)

### Part IV: Agent Customization & Extension

- [11. Custom Agents](#11-custom-agents)
- [12. Skills System](#12-skills-system)

### Part V: Multi-Agent Coordination

- [14. Teams](#14-teams)
- [15. Swarm Mode](#15-swarm-mode)
- [16. Autopilot Mode](#16-autopilot-mode)
- [16A. Scheduled](#16a-scheduled)
- [17. Orchestrator & Multi-Agent Coordination](#17-orchestrator--multi-agent-coordination)

### Part VI: External Integrations

- [18. GitHub & GitLab Integration](#18-github--gitlab-integration)
- [19. MCP Integration (Model Context Protocol)](#19-mcp-integration-model-context-protocol)
- [19B. Durable Initiatives & Skill Management](#19b-durable-initiatives--skill-management)
- [19C. Connector System (Claude-Connector-Equivalent Integrations over MCP)](#19c-connector-system-claude-connector-equivalent-integrations-over-mcp)
- [19D. Execution Backends (`local` / `docker` / `podman` / `remote` / `kubernetes`)](#19d-execution-backends-local--docker--podman--remote--kubernetes)
- [19E. Agent Client Protocol (`codemason-agent/src/acp/`)](#19e-agent-client-protocol-codemason-agentsrcacp)
- [19F. Scheduled Jobs (`codemason-agent/src/scheduled/`)](#19f-scheduled-jobs-codemason-agentsrcscheduled)
- [19G. Drift Watcher (`codemason-agent/src/drift/`)](#19g-drift-watcher-codemason-agentsrcdrift)
- [19H. Workflows (`codemason-workflow`, `codemason-agent/src/workflow/`)](#19h-workflows-codemason-workflow-codemason-agentsrcworkflow)

### Part VII: Operations & Reference

- [20. Auto-Update Mechanism](#20-auto-update-mechanism)
- [21. Harness Enhancements](#21-harness-enhancements)

**Appendices**

- [Appendix B: Documentation](#appendix-b-documentation)
- [Appendix C: Project Contact & Repository](#appendix-c-project-contact--repository)
- [Research Configuration](#research-configuration)

### List of Diagrams

| # | Diagram | Section | Description |
|---|---------|---------|-------------|
| 1 | [Core Execution Loop](#how-it-works) | Executive Summary | High-level session/agent/tool flow |
| 2 | [System Architecture](#2-architecture) | Architecture | Full crate and component topology |
| 3 | [Crate Dependency Graph](#22-crate-dependency-graph) | Workspace Crates | Inter-crate dependency relationships |
| 4 | [Event Bus Flow](#23-event-bus-flow) | Architecture | Internal pub/sub message routing |
| 5 | [Session & Tool Execution Flow](#35-session--tool-execution-flow) | Core Features | LLM call → permission → tool dispatch loop |
| 6 | [Provider Selection Flow](#36-provider-selection-flow) | Core Features | Multi-provider routing and health checks |
| 7 | [GUI Component Architecture](#63-gui-component-architecture) | Graphical User Interface | UI layout and event wiring |
| 8 | [HTTP API Request Flow](#75-http-api-request-flow) | HTTP Server & API | REST + SSE lifecycle |
| 9 | [Code Index Pipeline](#83-architecture) | Code Index | File scan → parse → index → search |
| 10 | [Permission Security Layers](#41-permission-security-layers) | Security & Permissions | 5-layer defense-in-depth |
| 11 | [Bash Security — 7 Layers](#42-bash-security--7-layers) | Security & Permissions | Bash command defense flow |
| 12 | [Permission Request Flow](#43-permission-request-flow) | Security & Permissions | From tool call to user decision |
| 13 | [Permission Rules Evaluation](#44-permission-rules-evaluation) | Security & Permissions | Rule matching and resolution |
| 14 | [Agent Execution Loop Phases](#37-agent-execution-loop-phases) | Core Features | One complete turn from input to response |

---



---

# Part I: Foundation & Basics

---

## 1. Overview

Codemason is an AI coding agent with a desktop GUI and a CLI, built in Rust. It provides multi-provider LLM orchestration, a built-in tool system, and client/server architecture — all compiled into a single statically-linked binary named `cdmn`.

Codemason was forked from ragent: crates are named `codemason-*`, environment
variables use the `CODEMASON_` prefix, project and user state live in
`.codemason/`, and the self-description tool is `codemason_info`.

### 1.1 Key Characteristics

| Characteristic | Description |
|----------------|-------------|
| **Single binary** | Statically linked, zero runtime dependencies beyond OS libraries |
| **Multi-provider** | 16 registered LLM provider IDs with auto-discovery and health checks |
| **Tool-rich** | A tool registry grouped into permission categories; `cdmn --dry-run --json run x` reports the live total (`mf_screenshot` is engine-gated, spec `openhands` FR-029) |
| **Local-first** | SQLite, Tantivy, and tree-sitter compiled in; no external services required |
| **Streaming** | Real-time token, tool, and event streaming via GUI and HTTP SSE |
| **Extensible** | Custom agents, skills, MCP servers, and provider modules |
| **Secure by default** | Permission system, bash safety, file guards, secret redaction |

### 1.2 Terminology

| Term | Meaning |
|------|---------|
| **Session** | A single conversation/run with an agent, persisted to SQLite |
| **Agent Profile** | A named configuration of model, system prompt, tools, and permissions |
| **Tool** | A typed, invokable capability (file ops, shell, search, etc.) |
| **Event Bus** | Tokio broadcast channel used for cross-component real-time updates |
| **Code Index** | Tree-sitter + Tantivy index of the project codebase |
| **Memory** | Two-tier persistence: file blocks and structured SQLite (FTS5 recall) |
| **Skill** | A YAML pack that injects tools, prompts, and file context |
| **Team** | A named multi-agent workspace with shared tasks and mailbox messaging |
| **Swarm** | Parallel task decomposition across spawned agents |
| **Autopilot** | Autonomous mode with auto-approval and iteration limits |
| **Initiative** | Durable project-scoped goal with milestones |

---

## 2. Architecture

Codemason is organised as a Cargo workspace of focused crates. Each crate owns a
single concern, and the top-level `src/main.rs` wires them together behind a clap
CLI.

```mermaid
graph TB
    subgraph "Workspace Crates"
        A[codemason-agent]
        B[codemason-bench]
        C[codemason-codeindex]
        D[codemason-config]
        E[codemason-llm]
        G[codemason-server]
        H[codemason-specs]
        I[codemason-storage]
        K[codemason-tools-core]
        L[codemason-tools-extended]
        M[codemason-tools-vcs]
        N[codemason-gui]
        AC[codemason-app-core]
        O[codemason-types]
        P[codemason-research]
        S[codemason-surface]
    end

    Q[src/main.rs CLI entry]
    Q --> A
    Q --> N
    Q --> G
    A --> O
    A --> D
    A --> E
    A --> K
    A --> L
    A --> J
    A --> H
    A --> P
    N --> A
    N --> O
    G --> A
    G --> O
    J --> O
    K --> O
    L --> O
    M --> O
    C --> O
    I --> O
    E --> O
    D --> O
    B --> O
    H --> O
    P --> O
```

**Figure 2:** System Architecture — Full crate and component topology

### 2.1 Workspace Crates

| Crate | Responsibility | Approx. `src/` Lines |
|-------|----------------|---------------|
| `codemason-types` | Shared IDs, events, messages, errors, sanitisation, Markdown table construction (`mdtable`) | ~8,000 |
| `codemason-config` | Configuration loading, defaults, permission rules | ~8,900 |
| `codemason-connectors` | Connector descriptors, store/ledger, catalogue providers, MCP bridge, `/connectors` surface | ~10,500 |
| `codemason-storage` | SQLite persistence, snapshots, encrypted credentials | ~7,700 |
| `codemason-llm` | Provider clients and model/provider registry | ~18,800 |
| `codemason-tools-core` | File, shell, search, and utility tools | ~12,300 |
| `codemason-tools-extended` | Memory, code index, PDF, web tools | ~29,900 |
| `codemason-tools-vcs` | GitHub and GitLab tool surface | ~9,000 |
| `codemason-agent` | Session processor, agent resolution, tool registry, memory, MCP; team runtime + the `team_*` tools (former `codemason-team` shim folded in) | ~77,300 |
| `codemason-codeindex` | Tree-sitter parsing, SQLite/Tantivy index, file watcher | ~14,200 |
| `codemason-server` | Axum HTTP routes and SSE streaming | ~6,100 |
| `codemason-app-core` | Frontend-neutral application core: `App` state, key handling, slash commands, event handlers | ~67,300 |
| `codemason-gui` | egui desktop frontend: dockable panes, native dialogs, craft-keymap shortcuts, Material Design 3 components (`material`), the word-processor ribbon and page layout (`ribbon`, `page`), the app-drawn window title bar (`title_bar`, craft-window's frame policy) | ~12,500 |
| `codemason-desk` | `cdmn-desk`, the program that captures the windows a person has chosen (Linux, PipeWire); no other crate links it (4.8) | ~700 |
| `codemason-bench` | Criterion benchmarks shared between GUI and CLI | ~6,800 |
| `codemason-specs` | Spec lifecycle management, SDD artifact generation, consistency validation, constitution parsing | ~9,100 |
| `codemason-research` | Research types, gatherers, and plan-dep parser | ~39,000 |
| `codemason-plugins` | Plugin discovery, dialect manifests, sandboxed JS runtime, lifecycle, skills/MCP/commands/agents/hooks bridges, `/plugins` surface | ~11,400 |
| `codemason-surface` | Shared surface helpers for the plugin/connector families: attribution, subcommand tokeniser, store-dir resolution, harness step model, schema samples | ~1,200 |

### 2.2 Crate Dependency Graph

```mermaid
graph TD
    T[codemason-types]
    D[codemason-config]
    S[codemason-storage]
    L[codemason-llm]
    TC[codemason-tools-core]
    TE[codemason-tools-extended]
    TV[codemason-tools-vcs]
    A[codemason-agent]
    CI[codemason-codeindex]
    SV[codemason-server]
    TU[codemason-gui]
    AC[codemason-app-core]
    AC --> TU
    SP[codemason-specs]
    RS[codemason-research]
    B[codemason-bench]
    PL[codemason-plugins]
    CN[codemason-connectors]
    SU[codemason-surface]

    T --> D
    T --> S
    T --> L
    T --> TC
    T --> TE
    T --> TV
    T --> CI
    T --> SP
    T --> RS
    T --> CN
    D --> L
    D --> A
    D --> TU
    D --> CN
    S --> A
    S --> TU
    L --> A
    L --> TU
    L --> SV
    TC --> A
    TE --> A
    TV --> A
    A --> TU
    A --> SV
    CI --> A
    SP --> A
    RS --> A
    B --> TU
    B --> SV
    PL --> A
    PL --> TU
    PL --> SU
    CN --> TU
    CN --> SU
```

**Figure 3:** Crate Dependency Graph — Inter-crate dependency relationships

Per-crate `fn`-definition counts (lexical lower bounds, re-measured 2026-10-21):
`codemason-agent` 4,630 · `codemason-tools-extended` 2,956 ·
`codemason-research` 2,513 · `codemason-codeindex` 1,130 · `codemason-llm` 1,102 ·
`codemason-tools-core` 1,001 · `codemason-plugins` 991 · `codemason-specs` 981 ·
`codemason-tools-vcs` 941 · `codemason-connectors` 907 · `codemason-config` 787 ·
`codemason-types` 590 · `codemason-storage` 585 ·
`codemason-bench` 412 · `codemason-server` 363 · root `codemason` binary 159 ·
`codemason-surface` 114 — 26,768 workspace-wide, measured before the GUI crate was removed (8,985 in `src/`, 17,667 in
`tests/`, 66% test code).

### 2.3 Event Bus Flow

The event bus is a tokio broadcast channel (`tokio::sync::broadcast`). Every
component can publish and subscribe to strongly-typed events.

```mermaid
graph LR
    SP[Session Processor] --> EB[Event Bus]
    GUI[GUI] --> EB
    HTTP[HTTP Server] --> EB
    Tools[Tool Executors] --> EB
    EB --> SP
    EB --> GUI
    EB --> HTTP
    EB --> Storage[Storage / Memory]
    EB --> Teams[Team Manager]
```

**Figure 4:** Event Bus Flow — Internal pub/sub message routing

Key event types include:

| Event | Purpose |
|-------|---------|
| `AssistantChunk` | Streaming LLM token or reasoning block |
| `ToolRequested` / `ToolExecuted` | Tool call lifecycle |
| `PermissionRequested` / `PermissionReplied` | Permission request flow |
| `QuestionRequested` / `QuestionAnswered` | User question tool |
| `AgentNotice` | Non-blocking status/information message |
| `CompressionStarted` / `CompressionFinished` | Context compaction lifecycle (auto pre-send summarisation and emergency overflow compaction) |
| `TeammateIdle` / `TeammateFailed` / `TeammateResumed` | Team coordination |
| `SubagentSpawned` / `SubagentCompleted` / `SubagentKilled` | Background agents |
| `SubagentSuspended` / `SubagentResumed` | Cooperative suspension of a background sub-agent (spec `agentui` FR-035) |
| `RouterClassification` / `RouterTierSelected` | Model-router routing decisions |
| `RequestCosted` | What one request of a turn used and cost, when it ends (section 21.2) |
| `RunCostSummary` | Per-run token/cost summary emitted at session run end |
| `FromFileBodyPreview` | Preview of text extracted from a `--from-file` research seed |
| `SynthesizeResult` | Research LLM synthesis outcome (success/fallback/error) |

---

## 3. Core Features

### 3.1 LLM Providers

Codemason supports multiple providers through a common trait interface. Providers
are registered in a runtime registry, and the session processor selects one
based on the active agent/model.

#### Supported Providers

| Provider | Local/Cloud | Discovery | Streaming | Vision | Tools | Notes |
|----------|-------------|-----------|-----------|--------|-------|-------|
| `anthropic` | Cloud | Static catalog | Yes | Yes | Yes | Claude models, thinking blocks |
| `openai` | Cloud | Static + dynamic | Yes | Yes | Yes | GPT-4o, o1, etc. |
| `openai_account` | Cloud | Dynamic (fallback catalog) | Yes | Yes | Yes | OpenAI Account (ChatGPT): device sign-in or Codex CLI import; ChatGPT Codex Responses backend |
| `openai_responses` | Cloud | Static + dynamic | Yes | Yes | Yes | OpenAI Responses API |
| `copilot` | Cloud | Static | Yes | No | Yes | GitHub Copilot token-based |
| `gemini` | Cloud | Static + dynamic | Yes | Yes | Yes | Google Gemini, up to 2M context |
| `huggingface` | Cloud | Dynamic | Yes | Yes | Some | HF Inference API |
| `ollama` | Local | Dynamic | Yes | Yes | Yes | Local Ollama server |
| `ollama_cloud` | Cloud | Dynamic | Yes | Yes | Yes | Managed Ollama endpoints |
| `generic_openai` | Either | Config-driven | Yes | Yes | Yes | Any OpenAI-compatible endpoint |
| `azure_foundry` | Cloud | Dynamic | Yes | Yes | Yes | Microsoft Azure AI Foundry |
| `azure_resource` | Cloud | File-based | Yes | Yes | Yes | Reads `azureresources.json` |
| `xai` | Cloud | Static | Yes | Yes | Yes | xAI Grok API |
| `bedrock` | Cloud | Dynamic | Yes | Yes | Yes | AWS Bedrock, SigV4 signing |
| `openrouter` | Cloud | Dynamic | Yes | Yes | Yes | OpenAI-compatible model aggregator; single API key unlocks 100+ upstream models |
| `router` | Cloud | Static | Yes | Yes | Yes | Model Router with 15-dimension classifier |

(The registry exposes 16 provider IDs; the `router` is a virtual provider that
selects a downstream model based on request characteristics.)

#### Provider Features

| Feature | Description |
|---------|-------------|
| **Health checks** | `Provider::health()` returns `Healthy`, `Degraded`, or `Unhealthy` |
| **Model discovery** | `Provider::discover_models()` returns available models with capabilities |
| **Streaming** | All providers emit `StreamEvent::Chunk` and `StreamEvent::Done` |
| **Tool calling** | Providers that support function calling receive tool schemas |
| **Vision** | Image inputs passed when the model reports vision capability |
| **Reasoning levels** | Anthropic/OpenAI thinking blocks map to `low`/`medium`/`high` |
| **Model routing** | `router` provider classifies prompts and picks a downstream provider/model/tier |
| **OpenRouter integration** | `openrouter` provider discovers and streams from 100+ OpenAI-compatible models with a single API key |

#### Anthropic Models

| Model | Context | Notes |
|-------|---------|-------|
| `claude-sonnet-4-20250514` | 200k | Default reasoning model |
| `claude-opus-4-20250514` | 200k | High capability |
| `claude-haiku-4-20250514` | 200k | Fast/cheap |

#### OpenAI Models

| Model | Context | Notes |
|-------|---------|-------|
| `gpt-4o` | 128k | General purpose, vision |
| `o3-mini` | 200k | Reasoning |
| `o1` | 200k | High reasoning |

#### Ollama Cloud Provider

- Endpoint configured via `OLLAMA_CLOUD_HOST` or `codemason.json`
- Dynamic model discovery against `/api/tags`
- Supports vision models when the Ollama model reports `vision`

#### Ollama (Local) Provider

- Default endpoint `http://localhost:11434`
- Dynamic discovery; no API key required
- Vision support depends on the pulled model

#### Google Gemini Provider

- API key via `GEMINI_API_KEY`
- Massive context windows (up to 2M tokens)
- Discovery via Gemini models API

#### Hugging Face Provider

- Token via `HF_TOKEN` or `HUGGING_FACE_HUB_TOKEN`
- Public `/v1/models` discovery; falls back to static catalog on empty results
- Rate-limit tracking

#### Azure AI Foundry Provider

- API key via `AZURE_AI_FOUNDRY_API_KEY` (or `AZURE_AI_FOUNDRY_API_KEY`)
- Base URL via `AZURE_AI_FOUNDRY_BASE`
- OpenAI-compatible endpoints with `api-key` header
- Dynamic model discovery, tool calling, vision, reasoning levels
- HTTP 429 retries with `Retry-After` and exponential backoff

#### Azure Resource (File) Provider

- Reads endpoint definitions from `azureresources.json` in `~/.config/codemason/` or `.codemason/`
- Supports per-endpoint API keys, custom context windows, capability tags, thinking config
- Can route to Anthropic Messages (`/anthropic/v1/messages`) or OpenAI (`/openai/v1/chat/completions`) API shape via `api_type`

#### OpenRouter Provider

- API key via `OPENROUTER_API_KEY` or `cdmn auth openrouter <key>`
- Single `GET /api/v1/models` discovery call returns all 100+ upstream models
- OpenAI-compatible `POST /api/v1/chat/completions` streaming with tool-call and reasoning deltas
- Per-model metadata (context window, pricing, vision/reasoning flags) mapped from discovery
- Supports vendor-slug model ids such as `openrouter/anthropic/claude-sonnet-4`

#### Unified Tool-Calling Wire Path (spec `uniformtools` FR-002..FR-004)

Every provider encodes tool definitions, tool results and streamed tool-call
deltas through one declared contract, so no provider module builds its own tool
JSON. A client holds a `ToolWireProfile` - nine required decisions, no `Default`
and no optional field - and dispatches on it:

| Field | Values | What it decides |
|-------|--------|-----------------|
| `tool_envelope` | `openai_function`, `anthropic_tool`, `gemini_function_declaration`, `bedrock_tool_spec`, `responses_flat_function` | the wrapper `wire::encode::encode_tools` puts a definition in |
| `result_carrier` | `tool_role_message`, `user_tool_result_block`, `gemini_function_response`, `responses_function_call_output` | where `encode_message` puts a tool result |
| `id_field` | a JSON key such as `tool_call_id`, or `synthesised` | which field a call id occupies |
| `args_encoding` | `json_string`, `json_object` | whether accumulated arguments are a string or an object |
| `stream_keying` | `by_index`, `by_call_id` | how `wire::decode::ToolCallAccumulator` attributes a delta |
| `supports_parallel` | `yes` / `no` | whether the step may dispatch concurrently (see the gate below) |
| `supports_is_error` | `yes` / `no` | native error flag, or the `ERROR: ` prefix |
| `echo_reasoning` | `yes` / `no` | whether a signed reasoning block is replayed |
| `synthetic_ids` | `yes` / `no` | whether the harness mints the call id |

The six families (`openai_chat`, `anthropic_messages`, `gemini`,
`bedrock_converse`, `openai_responses`, `ollama_native`) each have one `const`
profile, and `wire::profile_table::PROVIDER_WIRE` names the family of every
registered provider id; `profile_for` is the one lookup the encoders, the
accumulator, the parallel gate and the wire matrix share. There is no catch-all
row: an id with no declared contract fails the coverage assertion in
`crates/codemason-llm/tests/test_wire_profile_table.rs` at build time, so a
provider cannot join the build without stating its tool-calling terms.

`cdmn --wire-matrix` prints that contract per registered provider as one
aligned ASCII table (ten columns - the provider id plus the nine fields, one row
per id, sorted, no blank or `-` cell) and exits without contacting a provider or
executing a tool; a registered id with no row is reported by name and exits
non-zero rather than printing a hole in the table.

### 3.2 Tool System

The tool system is the primary way agents interact with the world. Each tool
has a JSON schema, a permission category, and an async `execute` method.

#### File Operations Tools

| Tool | Purpose |
|------|---------|
| `apply_patch` | Apply a Codex-style patch with add/delete/update and file moves |
| `read` | Read file contents with line-range support; an image file as a picture (3.11.1) |
| `Write` / `create` | Create or overwrite a file |
| `Edit` | Replace one exact string occurrence; optional `collapse_whitespace` relaxes matching (whitespace-run collapse + `\t`/`\n`/`\r`/`\\` escape decoding) |
| `multiedit` | Apply multiple edits atomically across one or more files; each edit honours its own `collapse_whitespace` flag |
| `patch` | Apply a unified diff |
| `rm` | Delete a single file |
| `move` / `move_file` | Move or rename a file/directory |
| `copy` / `copy_file` | Copy a file |
| `mkdir` / `make_directory` | Create directories |
| `append_to_file` | Append text to the end of a file |
| `file_info` | File/directory metadata |
| `diff_files` | Unified diff between files or strings |
| `Glob` | Find files matching a glob pattern |
| `list` | List directory contents |

#### File Operation Aliases

| Alias | Maps to |
|-------|---------|
| `read_file` | `read` |
| `write_file` | `Write` |
| `update_file` | `Write` |
| `delete_file` | `rm` |
| `apply_patch` | `patch` |
| `multiedit` | `multi_edit` (legacy parameter normalisation) |

#### Execution Tools

| Tool | Purpose |
|------|---------|
| `Bash` | Run a shell command with 7-layer safety; `cd` and `export` carry over to the session's next command |
| `run_code` | Alias for `Bash`; accepts `code`/`command` |
| `bash_reset` | Reset persistent shell state: back to the working directory, exported variables forgotten |
| `calculator` | Evaluate mathematical expressions |
| `open` | Open/reveal files, folders, or URLs in the desktop environment |

#### Interactive Tools

| Tool | Purpose |
|------|---------|
| `AskUserQuestion` | Ask the user a question (text or multiple-choice, with an optional default used on timeout) |
| `think` | Record a reasoning note |

#### Workflow Editor Tools

Only the agent you chat with in the desktop app has them. They save and run nothing (19H.8).

| Tool | Purpose |
|------|---------|
| `workflow_read` | Read the workflows that are open in the editor, or the file format |
| `workflow_draft` | Hand a new, unsaved workflow to the editor |
| `workflow_propose` | Propose changes to an open workflow, which a person accepts or refuses |

#### Task Management Tools

| Tool | Purpose |
|------|---------|
| `TaskCreate` | Create a session-scoped task with subject, description, optional owner, active_form, metadata, and blocked_by dependencies |
| `TaskUpdate` | Update a task's status (pending, in_progress, completed), subject, owner, metadata, or dependencies; auto-evaluates blocked tasks on completion |
| `TaskGet` | Retrieve the full record of a single task by ID |
| `TaskList` | List all session tasks, optionally filtered by status |

#### Utility Tools

| Tool | Purpose |
|------|---------|
| `get_env` | Read non-sensitive environment variables |
| `calculator` | Evaluate mathematical expressions |
| `codemason_info` | Report the running codemason version, build time, git commit, compiler, and execution details (pid, parent pid, start time, uptime, executable, working directory, memory, thread count) |
| `os_info` | Report read-only host OS/hardware introspection (OS identity and distro, CPU, GPU adapters and graphics-API versions, physical hardware, memory, uptime, process environment); also `/osinfo show` |
| `tool_info` | Return a JSON-encoded dump of the tool registry (name, description, parameters schema, permission category, source, hidden state) |
| `commands_info` | Return a JSON-encoded catalog of every slash command (trigger, description, subcommands, flags) including plugin-contributed commands |
| `autofix_add` | Open a pull/merge request on `origin` that merges the current branch into the branch it was derived from, bind it to the session and turn Auto-fix on (unless `vcs.autofix.default_on` is `false`: then a new request starts with Auto-fix off, and the report and the `autofix` metadata say so). The base is the remote branch with the fewest commits missing from `HEAD` (ties prefer the default branch; falls back to it), unless `base` is given. The branch is always pushed with a plain (never forced) `git push --set-upstream` before the request is opened or reused, so the live remote decides what is sent (a branch deleted there is recreated; follow-up commits reach an existing request); an existing open request for the branch is bound instead of opening a duplicate. Only committed work reaches the request, so a dirty working tree is reported (`uncommitted_changes` in the metadata plus a line saying the changes are not in the request); the check passes `--untracked-files=normal` explicitly, because that command-line flag outranks a user's `status.showUntrackedFiles=no`, and a working tree git cannot read at all is reported as `null` there rather than aborting (the push has already happened, so failing would leave the branch pushed with the request unopened or unbound). The remote's default branch is refused before the open-request lookup and therefore before anything is pushed, for an existing request exactly as for a new one (a request from the trunk merges the trunk into another branch and, with Auto-fix on, watches the whole repository's CI); an explicit `base` does not make it right. A GitLab `draft` title already carrying `Draft:` or `WIP:` in any case (as a marker, so `Drafting the plan` is not one) is not prefixed again. Optional `title` (default: last commit subject), `body` (default: commit list), `draft`; the parameter set is closed, so an undeclared key fails and is named. Category `git:write` |
| `autofix_status` | Report the pull/merge requests Auto-fix watches (repo, number, title, URL, branch, state, on/off/paused, project id and name, last poll, last trigger, attempt counts; `all: true` lists every binding) and the watcher state (`running`, `stopped` or `never_started`, from the heartbeat the watcher stores under the `autofix.watcher` setting after every poll: pid, last poll, interval, attempt cap, problems). An attempt count that cannot be read is `null` in the metadata and `?` in the report, never `0`. Watched-ness comes from `AutofixBinding::is_watched`, the single definition the panel and the tool share. The parameter set is closed. Read-only, category `system`, auto-approved |

### 3.2.1 Tool System Categories Summary

| Category | Tools |
|----------|-------|
| File operations | `read`, `Write`/`create`/`update_file`, `Edit`, `multi_edit`/`multiedit`, `apply_patch`, `patch`, `rm`, `move`, `copy`, `mkdir`, `append`, `file_info`, `diff`, `Glob`, `list` |
| Shell / execution | `Bash`, `run_code`, `bash_reset`, `calculator`, `open` |
| Search | `Grep`, `codeindex_*` |
| Web / MasterFetch | `webfetch`, `websearch`, `http_request`, `mf_fetch`, `mf_crawl`, `mf_search`, `mf_cache_clear`, `mf_version` (+ `mf_screenshot`, engine-gated per FR-029) |
| Memory | `memory_read`, `memory_write`, `memory_replace`, `memory_store`, `memory_recall`, `memory_forget`, `memory_search`, `memory_migrate`, `conversation_search`, `session_search` |
| Code index | `codeindex_search`, `codeindex_symbols`, `codeindex_references`, `codeindex_dependencies`, `codeindex_status`, `codeindex_reindex` |
| Code graph | `codeindex_explain`, `codeindex_path`, `codeindex_communities`, `codeindex_godnodes` |
| Teams | `team_*` lifecycle/task/message tools |
| Sub-agents | `new_agent`, `cancel_agent`, `list_agents`, `wait_agents`, `agent_complete` |
| VCS | Git local, GitHub, and GitLab issue/PR/MR/pipeline tools |
| Desktop | `desk_look` (desktop app on Linux only, while `DESK` is on, 4.8) |
| Workflow editor | `workflow_read`, `workflow_draft`, `workflow_propose` (desktop app only, 19H.8) |
| PDF | `pdf_read/write` |
| MCP | `mcp_tool` |
| Planning | `EnterPlanMode`, `ExitPlanMode` |
| Background tasks | `bg` |
| Initiatives / skills | `initiative`, `Skill` |
| Interactive | `AskUserQuestion`, `think` |
| Task management | `TaskCreate`, `TaskUpdate`, `TaskGet`, `TaskList` |
| Utility | `get_env`, `calculator`, `codemason_info`, `os_info`, `tool_info`, `commands_info`, `autofix_status`, `autofix_add` |

#### Team Tools

| Tool | Purpose |
|------|---------|
| `team_create` | Create a named team |
| `team_spawn` | Spawn a teammate for a single task |
| `team_status` | Team status: members with their last five status transitions, undelivered mailbox messages, plans awaiting a verdict, and hook failures |
| `team_message` | Send a direct message |
| `team_broadcast` | Message all active teammates |
| `team_read_messages` | Read unread mailbox messages |
| `team_memory_read` / `team_memory_write` | Team-scoped memory access |
| `team_submit_plan` | Submit a plan for lead approval |
| `team_approve_plan` | Lead approve/reject a plan |
| `team_task_create` | Add a team task |
| `team_task_claim` | Claim a task |
| `team_task_complete` | Mark a team task done (owner or lead only) |
| `team_task_cancel` | Lead withdraws a pending/in-progress task |
| `team_assign_task` | Lead assigns a task directly |
| `team_idle` | Signal no more work |
| `team_shutdown_teammate` | Request teammate shutdown |
| `team_shutdown_ack` | Acknowledge shutdown request |
| `team_wait` | Block until teammates finish |
| `team_cleanup` | Delete team on-disk state |

#### Background Shell Task Tool

| Tool | Purpose |
|------|---------|
| `bg` | Spawn, monitor, tail, and cancel long-running shell commands as **shell tasks** (never sub-agents, whose vocabulary is the execution contract). Actions: `spawn`, `list`, `status`, `output`, `tail`, `cancel`, `wait`, `cleanup`. `session_id` on `list`/`cleanup` must name the calling session - a foreign id is refused (`reason_code: wrong_session`) and deletes nothing. |

#### Agent Search Tool

| Tool | Purpose |
|------|---------|

#### Durable Initiatives & Skill Management Tools

| Tool | Purpose |
|------|---------|
| `initiative` | Create, checkpoint, list, and close durable project-scoped goals with milestones. |
| `Skill` | List, read, load, and reload skill packs at runtime. |

### 3.2.1 Tool-Call Wire Path and the One Dispatch Pipeline (spec `uniformtools`)

Four rules apply to every provider and every turn, whichever surface drove it.

**A provider declares its contract, it does not build tool JSON.** The nine
profile fields in the section above are the contract
(`codemason_llm::provider::wire::ToolWireProfile`), and one encoder each reads them:
`encode_tools` for the outbound definition list (its bytes are cached per
`(ToolFormat, fingerprint)` and a cache hit is byte-identical to the miss),
`encode_message` for a persisted message - a tool result lands in the profile's
carrier, keyed by the profile's id field - and `wire::decode::ToolCallAccumulator`
for streamed deltas, which attributes a fragment by the frame's content-block or
choice index (or by call id) rather than to whichever call opened last. A
provider whose stream supplies no id has one minted as
`<provider>_<counter>_<name>`, deterministic across the step, because a call id
is replayed in the next request and a fabricated one that changes shape between
requests breaks result pairing. Two calls carrying the same id in one response
are reconciled by occurrence order and left as two calls; neither is dropped.
Tool-use argument JSON is decoded by one shared helper,
`codemason_types::tool_args::decode_tool_arguments`, which accepts a JSON object, a
JSON string that decodes to one, and empty or whitespace text (as `{}`), is
called at most once per call per step, and is not called in the provider layer at
all. A decode failure produces one refusal value
(`session::tool_input_error::ToolInputError`) that owns its sentence, its record
status and therefore its `is_error` flag, so the same failure cannot be worded or
flagged two ways.

**One ordered dispatch pipeline serves both execution modes.** A step's tool
calls - sequential or concurrent - are prepared into one list of slots in the
provider's order (a future for a call that runs, a settled outcome for one that
is refused) and drained in a single ordered pass, so
`experimental.parallel_tool_calls` changes the concurrency of a step and never
the history it records. The stages are named once in `session::dispatch`:
decode arguments, validate schema, unknown-tool check, repeat guard, pre-tool
hooks, permission verdict, backend dispatch, result normalisation.

**An unknown name never executes.** A call whose name resolves to no registered
tool returns a corrective tool result naming what was asked for and the closest
registered name when one is within the shared similarity threshold - the one
ranking in `session::tool_suggestion` - and no tool runs. A call whose
*arguments* fail to decode or validate is refused the same way, before
dispatch, and the refusal is flagged as an error so the model can correct it.

**A tool result is never indistinguishable from a success.** The canonical
`ContentPart::ToolResult` carries `is_error`; providers with native support
transmit the flag, and a profile without it prefixes the text with `ERROR: `, so
a failed run and a refused call reach the model behind the same marker. A
result is appended only for a call whose permission verdict resolved, and a
provider that reports a tool-use finish while the step parsed no complete call is
treated as a truncation rather than a clean answer (FR-022).

### 3.2.2 Completion and Suggestion Surfaces (FR-033, spec `uniformtools`)

Every surface that offers a tool name is built from the tool **registry**, which is
the only catalogue of names: the slash-command and tool-name menus, the
did-you-mean candidate pool, and the lists printed by `--dry-run`, `tool_info` and
`commands_info`. A retired `before` spelling appears in none of them, and typing one
produces no completion entry - only the ordinary unknown-tool refusal with the
did-you-mean hint when a live name is close.

| Surface | Source |
|---------|--------|
| did-you-mean pool | `session::tool_suggestion::suggest_tool_name` over `ToolRegistry::list` (one implementation, also re-exported by `session::dispatch`) |
| `tool_info` | the `ToolContext::tool_registry` it was handed |
| `--dry-run` tools section | `ToolRegistry::list` + each tool's `permission_category()` |
| system-prompt tool reference | `ToolRegistry::definitions()` |
| slash-command subcommand menu | one table per command; `/tools` reads `command_catalog::TOOLS_SUBS` |
| `commands_info` | `command_catalog::COMMAND_CATALOG` (`/tools` publishes `TOOLS_SUBS`) |
| `@` file picker | project **paths** only - this field offers no tool name and FR-033 does not add one |

The `/tools` row is the one subcommand table with four readers: the autocomplete menu,
the parameter hint, the handler (its help page and every usage warning are generated
from it), and `commands_info`. Adding a `/tools` form means adding it to `TOOLS_SUBS`
and nowhere else.

### 3.2.3 Tool Surface Agreement (FR-030, spec `uniformtools`)

The registered tool surface is grouped into permission families (the `tools`
section of `cdmn --dry-run --json run x` reports the live total and per-family
counts), and every enumeration of it is checked against the registry rather than
against a remembered number:

| Enumeration | What it reads | Guard |
|-------------|---------------|-------|
| `ToolRegistry::list`, `definitions`, `all_tools` | the registry keys and tool objects | `test_fr030_surface_agreement.rs` case 1 |
| the sorted name list and its digest | the FR-023 `after` spellings (13 uppercase) | case 2 |
| `--dry-run` `tools` section (human and `--json`) | `list()` + `permission_category()`, `total` then one row per family | cases 3 and 4 |
| `tool_info` | `ToolContext::tool_registry.all_tools()` | case 5 |
| `commands_info` | `command_catalog::COMMAND_CATALOG` (`/tools` publishes `TOOLS_SUBS`) | case 6 |
| outbound provider `ChatRequest.tools` | `definitions()`, via `get_cached_tool_definitions` | case 7 |
| `/tools list` | `definitions()` | GUI case 1 |
| `/bug-report` `Tools registered` line | `list().len()` | GUI case 2 |

`/tools list` reports every tool the registry holds - the same set `definitions()`
returns - so its row count is the tool count, in every lazy mode too (spec
`metatoolspec` FR-030: lazy mode changes a row's status, never the set of
rows). It renders the report as a grouped, four-column table (spec `metatoolspec`
FR-034-FR-041): a summary line naming the total and each status present
(`159 tools - 10 sent, 149 deferred`), then bundle sections (`core` first, then
the permission families alphabetically, then `mcp:*`, then `plugin:*`, each
headed `git - 19 tools`), with the columns Tool, Status, Source and Summary (the
description's first sentence, one line, capped at 80 characters with `…`, or
`(no description)`). The GUI draws it as a Material table - a Status chip carrying
the status word as well as its colour, the full description on hover or opened in
place by a click, only the rows in view laid out per frame - and the plain-text
frontends (headless CLI, terminal `messages_to_lines`, copy-out) print the same
rows as fixed-width columns; `/tools list <filter>` (alias `/tools show <filter>`)
narrows it by bundle name, status word or tool-name substring, stating `Showing
19 of 159 tools - ...`, and a filter matching nothing is a usage error. The
message text itself stays the flat `| Tool | Model | Source | Description |`
Markdown record (`FR-040`), whose `Model` column says which of the tools the next
request carries: `sent` (a base-set core or meta-tool, or a code-index tool while
  the code index is enabled), `pinned` (a bundle named
by `tools.lazy_load.always_load`), `loaded` (appended this epoch by `load_tools`),
`deferred` (reachable through `tool_search` and `load_tools`, not advertised) or
`not sent` (withheld by a filter - the forge family of the checkout's hosting
system, which `filter_forge_tools` removes, or another filter of `metatoolspec`
FR-010). The GUI draws `not sent` names in the error colour and `deferred` names
in a distinct, non-error colour, with `pinned`/`loaded` status words muted.
The family is the leading segment of `permission_category()`, never the tool name:
`team_wait` reports `agent:spawn`, so the split is `agent` 5 / `team` 20 and a
name-prefix reading gives the wrong 3 / 21 for the same 150 total. (`agent` grew
4 -> 5 when `list_agents` moved from `none` to `agent:read`, spec `agentssetup`
FR-005; the family count stayed 21 because the category was re-spelled inside an
existing family.)

### 3.3 Agent System

Agents are typed profiles that define what model, system prompt, tools, and
permissions a session uses.

#### Parallel Tool Dispatch Gate (FR-010, spec `uniformtools`)

Each provider family declares a tool-calling wire profile, and one of its fields
is `supports_parallel` - whether the provider can carry several tool calls in one
step. The agent loop reads that field once per step, before any call is prepared:
when the user's `experimental.parallel_tool_calls` is on **and** the active
provider's profile does not permit concurrency, the flag is demoted to `false`
for the step and one `tracing::info!` names the provider and the reason. Every
call of that step then runs through the sequential arm of the one ordered
dispatch pipeline, which since the pipeline consolidation is the same pipeline
with the same recorded order - so the gate changes the concurrency of a step and
never the history it produces.

Two boundaries are part of the contract. The gate is a **demotion only**: `true`
means concurrency is permitted, never switched on, and only the user's own opt-in
enables it, so a provider that supports parallel calls is untouched. And an id
with **no** declared profile is gated too (the condition is
`is_none_or(|p| !p.supports_parallel)`), because a profile table with no
catch-all means an unnamed provider declares nothing rather than inheriting
agreement. The `router` provider is gated by its own row and not by the
downstream provider its classification picks - that selection happens inside the
router's `chat`, after the decision.

#### Reasoning Echo (FR-011, spec `uniformtools`)

Anthropic's extended thinking attaches an opaque **signature** to every signed
`thinking` block and requires that block, signature included, to be replayed
unchanged on the turn that answers a tool call. The block is therefore stored as
one canonical part with two halves kept apart - the reasoning text and the
provider's signature over it - and a profile field decides whether it is
replayed:

- **Recording.** The streamed `ReasoningSignature` frame is kept in its own
  field beside the reasoning text (never appended to it, or it would be shown to
  the user and lost as a signature), and both halves are written to the saved
  `MessagePart::Reasoning`. A retry clears the signature with the text it signed,
  because a provider verifies the pair together and a fresh block carrying the
  previous attempt's signature is rejected rather than merely unverified.
- **Replaying within the turn.** The tool phase writes the reasoning part into
  the step's assistant message *above* its text, so it precedes both the text and
  the `tool_use` blocks of that turn. This is not the same path as a history
  rebuild: the request that answers the call is built from the in-turn message
  list, so a block that exists only in the persisted record would arrive one turn
  too late.
- **Omitting.** `echo_reasoning` is declared per family (`true` for Anthropic
  Messages and native Ollama, `false` for the other four). For Anthropic the
  encoder writes `{"type":"thinking","thinking":<text>}` plus `signature` - and
  writes no `signature` key at all for a block recorded without one, rather than
  a `null`. Native Ollama has no signature slot: the reasoning text goes on the
  assistant message's own `thinking` field. Without it a thinking model (seen
  with `deepseek-v4.1-flash` on Ollama Cloud) read back a turn in which no step
  had thought, drifted to acting without thinking, and then to ending turns on
  a progress note. Every other family omits the part, and that omission is a
  declared term of the contract rather than the silent drop it was before.
- **One assistant turn per step.** A step's text and its tool calls are one
  assistant turn on the wire: native Ollama writes `content` beside
  `tool_calls` in one message, and OpenAI chat keeps the text as `content`
  beside `tool_calls` instead of dropping it. Native Ollama used to write a
  text-only assistant message followed by a call-only one, so every narrated
  step in the history showed the model a turn ending on "Now the tests:", and
  the model copied it: the root cause of the stalls `session::stall_guard`
  nudges.

Neither history converter consults `echo_reasoning`: the omission is a property
of the wire contract, so deciding it anywhere but the encoder would re-implement
the profile table.

#### Unresolved Approvals Block the Result (FR-013, spec `uniformtools`)

A tool call's permission verdict is a state, not an event. While it is
unresolved - the interactive prompt is open and nobody has answered, a client has
not replied, a checkpoint timer has not fired - the call has no outcome, and the
model must not be handed one: a turn that continued on an unapproved call's
output would have acted without approval while reading as if it had been allowed.

That state is tracked rather than assumed. `session::pending::PendingVerdicts`
holds, per session, the call ids currently at a prompt. The dispatch pipeline's
permission stage marks a call immediately before it prompts and settles it the
moment the verdict resolves; a timeout is a denial, so it settles too, and an
`Ask` that somehow survives the layer is refused as an error rather than reported
as a success. Before the tool phase appends anything it asks the same tracker,
through `result_is_appendable`. On an unsettled verdict the call's
`MessagePart::ToolCall` record is still written - status `Pending`, no output, no
error, so the provider's `tool_use` is never orphaned - but no
`ContentPart::ToolResult` is appended and one warning names the call, because a
silently dropped result would hide a wedged verdict.

Three details are part of the contract. The tracker is keyed by **session and
call**, because call ids are not globally unique (a provider restarts its
`call_1` every response, and sessions run concurrently), so one session's verdict
can never unblock another's call. A **second mark needs no second settle**: the
bash path raises one prompt per sub-command under a single call id, and a
multi-file edit (`multi_edit`, `patch`, `apply_patch`) one check per file it
writes (`extract_resources_from_input`, from each tool's own parser), and the
verdict is one verdict. And a **denial is a resolved verdict**, so a denial's
error observation is appended normally - FR-013 forbids appending an unresolved
call's output, not a refusal.

#### Built-in Agents

| Agent | Role |
|-------|------|
| `ask` | Quick Q&A agent (its tools stay available; the prompt asks it to answer directly) |
| `general` | General-purpose coding agent |
| `build` | Build and test agent with full tool access |
| `plan` | Planning agent that creates implementation plans |
| `explore` | Exploration agent for understanding codebases |
| `rust-coder` / `python-coder` / `typescript-coder` | Language coding specialists |
| `fastapi-agent` | FastAPI project specialist |
| `security-auditor` | Security code reviewer (OWASP Top 10, CWE) |
| `test-writer` | Test generation specialist |
| `documenter` | Documentation specialist |
| `devops-agent` / `database-agent` / `frontend-agent` | DevOps, database and frontend specialists |
| `title` / `summary` | Hidden helper agents (session titles, summaries) |

`ask`, `plan`, `explore`, `security-auditor` and `team-leader` have a `ToolLimit`, a list of the
tools they may use: those that read, and for `team-leader` those that run its team. A tool that
is not on the list is not offered, and a call of it is refused before the hooks and before
every way to allow a call, YOLO included. No setting changes the limit. A tool that is new, or
comes from an MCP server or plugin, is not on the list.

#### Agent Features

- **Model binding** — Each agent can specify a `provider/model` or auto-resolve the first available model
- **Tool surface** — Every registered tool is advertised to the model: the
  request's `tools` array is `definitions()` and the system prompt lists the same
  set. A tool is absent only when the subsystem that registers it is inactive
  (the code index registers its ten tools only while enabled), so there is no
  per-family filter to configure.
- **Permissions** — The `deny` rules of `agent.<name>.permission` in the config and those of the
  profile are checked before a tool runs, YOLO or not (`AgentRules`). In a profile the last match
  wins, so an `allow` can make an exception; it grants nothing. If the user and the project have
  a profile of the same name, the rules of both count
- **Custom prompts** — Markdown/OASF profiles in `~/.codemason/agents/` or `.codemason/agents/`

### 3.3.1 Git Platform Integrations

| Platform | Coverage |
|----------|----------|
| **GitHub** | Issues, pull requests, comments, reviews, pipelines |
| **GitLab** | Issues, merge requests, pipelines, jobs, projects |

Authentication uses environment tokens (`GITHUB_TOKEN`, `GITLAB_TOKEN`) or
configured credentials, with auto-detection from the local git remote.

### 3.5 Session & Tool Execution Flow

```mermaid
graph LR
    Input[User Input] --> SP[Session Processor]
    SP --> Agent[Resolve Agent + Model]
    SP --> LLM[LLM Call]
    LLM --> ToolCall[Tool Call Request]
    ToolCall --> Permission[Permission Check]
    Permission -->|ask| UI[User Prompt]
    UI --> Decision[Allow / Deny / Always]
    Decision --> Execute[Tool Execution]
    Execute --> Result[Tool Result]
    Result --> SP
    SP --> Output[Assistant Response]
```

**Figure 5:** Session & Tool Execution Flow — LLM call → permission → tool dispatch loop

### 3.6 Provider Selection Flow

```mermaid
graph TD
    Agent[Agent Profile] --> ModelRef[ModelRef or None]
    ModelRef -->|explicit| Registry[Provider Registry]
    ModelRef -->|None| DefaultResolver[Resolve first available model]
    CLI[--model override] --> Registry
    Config[default_provider] --> Registry
    Registry --> Health[Health Check]
    Health -->|healthy| Use[Use Provider]
    Health -->|unhealthy| Fallback[Fallback / Error]
```

**Figure 6:** Provider Selection Flow — Multi-provider routing and health checks

### 3.7 Agent Execution Loop Phases

```mermaid
graph LR
    A[Start Turn] --> B[Build Context]
    B --> C[Compact if Over Threshold]
    C --> D[Send to LLM]
    D --> E[Stream Tokens / Tool Calls]
    E --> F[Execute Tools]
    F --> G[Record Results]
    G --> H[End Turn]
    H -->|next turn| A
```

**Figure 7:** Agent Execution Loop Phases — One complete turn from input to response

#### Phase Descriptions

| Phase | Responsibility |
|-------|----------------|
| Build Context | Assemble system prompt, memories, code index, conversation history |
| Compact | Summarise conversation history when the provider-reported context usage (what the status bar shows, plus any growth since that request) exceeds the configured percentage of the model's context window (`threshold`, default 40%) or, when `threshold` is null, `context_window - max(output_tokens, compaction.buffer)` (FR-003); emergency compaction on provider context-overflow errors (FR-004) |
| LLM Call | Send request to selected provider |
| Stream | Emit assistant chunks and tool call events |
| Execute Tools | Check permissions, run tools, record results |
| Record | Append assistant message + tool results to SQLite |

Between steps the loop also runs two gates:

- **Sub-agent suspension gate (spec `agentui` FR-035)** — a child session
  parked by `AgentManager::suspend_task` waits here (a 200 ms poll that
  breaks on the cancel flag) until `resume_task` clears its flag or the turn
  is cancelled; sessions not spawned by the manager skip the gate. The
  suspension is cooperative: the LLM call or tool execution in flight when
  the request lands finishes first. A separate hard watchdog kills any
  single tool call and terminates the run when it stalls past
  `TOOL_WATCHDOG_TIMEOUT` (5000 s; see `session/processor.rs`). A call that
  asks the user something (`AskUserQuestion`, or a sudo prompt in Bash at any
  point in the call) is kept alive for `TOOL_QUESTION_WINDOW` past each
  `QuestionRequested` it raises: the 6000 s answer deadline
  (`codemason_types::question::ANSWER_TIMEOUT`) plus five minutes, so the
  question always settles before the watchdog fires
  (`run_under_tool_watchdog`).
- **Text-format tool-call recovery** — when the step produced no native tool
  calls, the loop (in `session/loop_steps.rs`, before callers save the
  buffers) extracts pending calls from the text buffer first and then the
  reasoning buffer, blanking any recovered spans so the narration is not
  re-sent. The recogniser accepts the Qwen private-tag JSON dialect, the XML
  `function=` dialect, the plain `<toolcall>` pair (including a slash-dropped
  close-tag variant that produces two identical tags), the underscore-spelled
  `tool_call` pair, and a bare tool-call JSON object/array; ordinary prose
  never matches, and recovered calls flow through the normal dispatch
  pipeline (loop restrictions, hooks, permission checks, registry).

### 3.8 Autonomous Loop Tools

| Tool | Use |
|------|-----|
| `new_agent` | Spawn a background sub-agent (optional `detached: true` for a fire-and-forget task excluded from `list_agents`/`wait_agents` whose result is not injected back) |
| `cancel_agent` | Request cancellation of a running sub-agent; reports `cancel_requested` plus the task's current status, never a terminal state it has not reached |
| `list_agents` | Inspect active sub-agents (reports `limit`/`occupancy`/`headroom`, the `waiter_count` of a task in-flight `wait_agents` callers hold - shown only when greater than zero - and its `status` filter accepts every declared status: `running`, `suspended`, `completed`, `failed`, `cancelled`, `timed_out`) |
| `wait_agents` | Block until sub-agents finish |
| `agent_complete` | **Terminal signal** that ends the autonomous loop |

`agent_complete` takes **only** `summary`. `team_task_complete` takes `team_name` + `task_id`.

**`/cancel <prefix>` delegates to the same registry.** The slash command is not a
separate cancellation path: it resolves the prefix against the Sessions pane's
`active_tasks` projection, then routes a single match to
`AgentManager::cancel_agent` - the method behind `cancel_agent` - and reports the
*request*, never an outcome it has not seen (FR-023). It does not remove the row:
the entry stays `running` until the agent loop observes the cooperative cancel flag
at its next step boundary, and the row is retired by the `SubagentCancelled` event
or the registry reconciliation, so the window cannot show a cancellation that did
not happen. A prefix matching more than one live task is refused with every match
listed as `<task id> (<agent>, <status>)` (FR-024); a prefix matching none reports
`No task matching '<prefix>'` and lists the live ids, or says plainly that there are
none (FR-041). A prefix matching one *finished* task reports
`Task <task id> is already <status>` rather than a cancellation. Only `running`,
`suspended` and `terminating` count as live; `completed`, `failed`, `cancelled` and
`timed_out` are never offered as cancel targets. The benchmark-first dispatch
(`/cancel <prefix>` against an active `/bench` run) is unchanged and still takes
precedence over sub-agent tasks. Covered by
`test_cancel_slash::cancel_requests_through_the_registry_and_keeps_the_row`,
`::cancel_refuses_an_ambiguous_prefix_and_lists_the_matches`,
`::cancel_names_the_live_ids_when_no_task_matches` and
`::cancel_reports_the_registry_status_of_a_finished_task`.

### 3.9 Failure Capture: Panic Reports and Crash Dumps

Two complementary mechanisms cover the two ways a codemason process can die.

| Failure | Captured by | Where the evidence lands |
|---------|-------------|--------------------------|
| Unwinding panic (in-process) | `panic_hook::install` — writes the payload, location, environment, and a forced backtrace, then chains to the default hook | `log/panics/panic-<timestamp>.log` |
| Abort — stack overflow, `SIGKILL`, `std::process::abort` | OS core dump (no in-process hook can run) | `coredumpctl` entry / `core_pattern` file; detection marker at `<state>/logs/panics/last-crash-<hash>.json` |

**Stack overflows cannot be trapped in-process.** The Rust runtime prints
`thread '...' has overflowed its stack` and calls `abort()`; nothing after that
point runs. codemason therefore does not try. Instead, `src/crash_dump.rs` stamps
a marker at startup in codemason's state folder,
`<state>/logs/panics/last-crash-<hash>.json` (`~/.config/codemason` on Linux,
`~/Library/Application Support/codemason` on macOS, `%APPDATA%\codemason` on
Windows; `<hash>` names the working directory, so each project has its own
marker). Keeping it out of the project means a project gets a `log/panics/`
folder only when a panic report is written there. The marker holds (pid, exe, args, cwd, thread,
`status: running`, and a platform-specific core-dump retrieval hint), overwrites
it with `clean exit` on a normal return (or `forced exit` when the GUI's quit
safety net ends a slow teardown with `process::exit`, through the hook
registered with `quit::set_force_exit_hook`), and — when the next start finds a
still-`running` record whose pid is gone — prints a warning naming the marker,
the dead pid, and the host's core-dump command. The hint is `coredumpctl
list/info/debug <pid>` when `/proc/sys/kernel/core_pattern` pipes into a helper
(typical `systemd-coredump` hosts), otherwise the `core_pattern` file path or
the macOS `/cores` convention. A clean or forced exit never reports.

**The loss of the X display is neither.** When the X server goes away, libX11 calls the C
function `exit` on the thread of the window, or winit panics where it unwraps the error of a
request. `codemason_gui::display_loss` catches both and does what closing the window does: it
saves, stops the services, lets the program return (marker `clean exit`) and prints
`codemason: the connection to the display was lost`. Nothing is asked, so unsaved changes to
workflows, in the tab and in windows, are lost. The first is caught by a thread-local value,
which glibc drops in `exit`; libX11 has then printed its own line, and the exit code stays 1.
The second is caught by the panic hook, before it reports anything, and the exit code is 0. A
panic counts as a lost display only on the thread of an X11 window, outside of the app's own
code (the shell, the hooks of its egui plugins, its handler of GPU errors), when no other panic
came before it and connections are refused where xcb looks for the server that `DISPLAY` names:
the sockets of this computer, then for `:N` also port 6000 + N of localhost, or the port of the
named host. Within 2 seconds that must be certain. A server that takes the connection counts as
there, even if it closes it without an answer, as `ssh -X` and other proxies do. Every other
panic is reported as before; so is one that comes when the server has only dropped this client,
or is back at once. An error that the toolkit returns is treated by the same rule; it is logged
and stands behind the line above. If the display goes away while the app itself is drawing,
nothing is saved: the line says so, and the marker stays `running`, so that the next start
reports it. None of this applies to Wayland, macOS and Windows.

**GUI clipboard reads never use `arboard` on the UI thread.** On Wayland the
window serves its own clipboard selection from the UI thread, so an `arboard`
read there (through XWayland) waited on itself and froze the window. While the
GUI routes the thread's clipboard (`clipboard::route_copies_to_frontend`),
`get_clipboard_text` and `get_clipboard_image` return `None` and leave a paste
request (`take_frontend_paste_request`) that the GUI answers with egui's
non-blocking `ViewportCommand::RequestPaste`; right-click Paste sends it
directly.

**There is no stderr spool.** The GUI does not own the terminal's alternate
screen, so the fd-2 redirection (`src/stderr_spool.rs`) was removed with the TUI;
the GUI leaves stderr attached to the terminal that launched it.

---

### 3.10 Per-Turn Workspace Snapshots (`/undo`, `/redo`)

Immediately before a turn's first tool call, the session processor records the
state of the session's git work tree
(`codemason-agent/src/session/turn_snapshot.rs`). `/undo` restores that state
and removes the turn's messages; `/redo` reverses it
(`codemason-app-core/src/app/undo.rs`).

- **Store.** One private ("shadow") git repository per project under
  `~/.config/codemason/snapshots/<hash of the work-tree root>/`. It has its own
  object database and index and uses the project only as its work tree, so the
  project's `.git` is never read or written. A snapshot is a tree object
  (`git add --all` + `git write-tree`) kept alive by the ref
  `refs/codemason/<session>/<user message id>`. The project's `.gitignore` is
  honoured.
- **Expiry.** At startup, in the background, `turn_snapshot::expire_older_than`
  drops every snapshot older than `storage.retention.snapshot_days` (default
  14, `0` keeps them forever), whether or not `retention.enabled` is set, in
  every project's store. The age is the modification time of the snapshot's ref
  file, so expiry runs `git gc` with `gc.packRefs=false`. A store with no
  snapshot left that has not been used within the window is removed, which also
  covers deleted projects and worktrees. A failure in one store is logged at
  `warn!` and the others continue.
- **When.** Once per turn, for a top-level run on the `local` backend whose
  working directory is inside a git work tree. A sub-agent's own session is not
  recorded; its file changes fall inside the parent turn's snapshot. A snapshot
  failure is logged at `warn!` and the turn proceeds.
- **Undo.** The transcript and the session database hold separate copies of a
  turn under different message ids, so the turn is resolved on both sides: the
  transcript loses its last user message and everything after it, and storage
  loses its last user message and everything after it
  (`Storage::delete_messages_by_id`) when that stored turn is the same turn
  (same id, or not older than the transcript's). The snapshot is looked up by
  the stored user message id. The work tree is then restored with
  `git read-tree --reset -u <tree>`, which rewrites only the paths that differ
  and deletes files the snapshot does not contain. The state being replaced is
  recorded first and kept for redo.
- **Redo.** Re-creates the stored messages in one transaction
  (`Storage::create_messages`), returns the transcript messages and restores
  the replaced state. The undo stack is per session, in memory, and is cleared
  when the last stored message is no longer the one the undo left.
- **Other sessions.** A restore rewrites the whole work tree, so both commands
  refuse while another open session is running a turn in the same git work
  tree.
- **Limits.** Both commands refuse while the agent is running. Changes outside
  the work tree, ignored files and external side effects are not undone.

### 3.11 Image Attachments (`ContentPart::ImageUrl`)

An image reaches the model as a `ContentPart::ImageUrl` whose `url` is a
`data:<mime>;base64,<bytes>` URI, so five things along that path have to agree or
the picture is silently lost.

- **Costing.** The compaction estimator charges an image part a flat
  `IMAGE_TOKEN_ESTIMATE` (1 000) per image
  (`crates/codemason-agent/src/compaction/estimator.rs`), never the length of its
  data URI. A data URI is roughly a third of the file size in characters, so a
  500 KB screenshot otherwise estimates as ~166 000 tokens and trips the
  compaction trigger on the very turn that carries it: the conversation is
  summarised and the summary is sent in place of the picture, which reads to the
  user as "the model cannot see my image".
- **Construction.** Every path that builds a request uses one function,
  `session::history::image_part_to_image_url`, which reads the file and encodes
  it. `compaction::convert::messages_to_chat_messages` in particular converts a
  stored `ImageUrl` part through it rather than writing the file path into the
  `url` field; a file that cannot be read is dropped with a `warn!` instead of
  being sent as a path. A part that already holds a URL rather than a file path -
  what `chat_messages_to_messages` stores in `ImageData::path` for a `data:` or
  `https:` image - is passed through unchanged, so a compaction round trip keeps
  the images the provider had already accepted instead of trying to read their
  URL as a file.
- **Encoding.** The Responses wire encoder carries an `ImageUrl` part as an
  `input_image` content part beside the `input_text` parts, so an attachment
  reaches the OpenAI Account (ChatGPT) and OpenAI Responses providers instead of
  failing with `WireLoss`; an OpenAI Account model declares vision from its
  catalog entry's `input_modalities` (an entry with no such list is
  vision-capable, matching the built-in fallback catalog; an explicit list
  without `image` is what marks a model text-only). The Responses request body omits
  `temperature` and `top_p` because the reasoning models and the Codex backend
  reject them.
- **Incomplete replies.** A Responses `response.incomplete` frame (and a
  `response.completed` whose `response.status` is `incomplete`) ends the stream
  with `length`, or with `content_filter` when its `incomplete_details.reason`
  is `content_filter`. Other providers report a refused or blocked reply with a
  stop reason that becomes `content_filter` too: Claude's `refusal` (Anthropic,
  and Bedrock `InvokeModel`), Bedrock Converse's `content_filtered` and
  `guardrail_intervened`, and Gemini's `SAFETY`, `RECITATION`, `LANGUAGE`,
  `BLOCKLIST`, `PROHIBITED_CONTENT`, `SPII`, `IMAGE_SAFETY`,
  `IMAGE_PROHIBITED_CONTENT`, `IMAGE_RECITATION` and `ESCALATION`, and its
  `promptFeedback.blockReason` for a blocked prompt. The text received before the
  block is kept, and the request is not resent. The session loop names either cut
  in its notice (`publish_turn_end` notices `length`, `context_window`,
  `truncation` and `content_filter`), so a
  reply is never presented as a clean stop. An incomplete frame yields the
  `Usage` counters it reports, so a cut reply's input-token anchor is still
  written. A cut that carried no text and no tool call is resent once - while
  the retry budget still allows another attempt, and only when the cut was the
  provider's own `length`/`truncation`, not a silent end of stream or the FR-022
  relabel - at the lowest reasoning effort (`low`), because a reasoning pass is
  what spends the output budget such a cut comes back empty from and an
  identical resend repeats it. No Codex or GPT-6 model accepts
  `reasoning.effort: "none"` (GPT-6 Astra answers HTTP 400 "does not support
  'none' with this model", and the gpt-5.x-codex family starts at `low`), so
  `low` is sent rather than `none`. The retry is announced, and a second cut
  ends the turn with the notice, so a provider that cuts a reply before it
  produces anything no longer leaves an empty assistant message. An incomplete
  frame was **refused before processing** only when its `usage` object is
  present with zero `input_tokens` and `output_tokens` counters beside a
  present, empty `output` array - the ChatGPT Codex backend answers a request it
  declines to run with HTTP 200 and that shape - and it is then reported as an
  error naming the refusal rather than as a length cut; a missing or null
  `usage`, a missing counter or an absent `output` array keeps the truncation
  reading.
- **Replies cut off by a full context window.** Claude ends such a reply with
  `model_context_window_exceeded` (Anthropic, and Bedrock `InvokeModel` and
  Converse); it becomes `FinishReason::ContextWindow` (`context_window`). The
  other providers document no value of their own for it. `FinishReason::cut_off`
  is the one definition of a reply that was cut off: `length`, `truncation`,
  `context_window` and `content_filter`. Such a reply is kept and shown, and is
  never a finished one: a `/loop` ends with `error` unless its verification
  command passes (no goal check is run for it), a teammate fails, a pull request review is not posted, the
  report of a sub-agent (foreground and background) and of a forked skill is
  marked as incomplete, `/spec add` and `/spec reverse --create` do not start
  their second step, `cdmn run` prints the text and exits with 1, and the
  OpenAI route answers `length` or `content_filter`. ACP clients get
  `max_tokens`. Where a turn would go on by itself after a `context_window`
  reply (a stall nudge, tool results, a failed verification, a Stop hook), it
  compacts the history first, once in a turn and also with `compaction.auto`
  off. If that was done already or makes the history no shorter, the turn ends
  and the notice says that the window is full. Autopilot stops then.
- **Cut off replies to calls outside a turn.** `send_one_shot` returns a cut off
  reply as an error, and `send_one_shot_reply` with the reason of its end, for a
  caller that has a use for the part that came. A cut off compaction summary
  fails the compaction (section 5.4). The security analyzer asks the user, unless
  the part that came denies the action. A restated pull request review is not
  posted, `/swarm` does not start, and `/spec govcreate` writes no spec; a cut off
  extraction there falls back to the mechanical structure. `/research cluster`
  fails, leaves `CONCEPTS.md` as it is and keeps the part in
  `CONCEPTS.partial.md`; the next complete list removes that file if its first
  line is ours. `/research ask` marks the answer as cut off, a table row
  has an error, and a comparison or tracker asks once more. Page summaries,
  titles, plans, search queries and deck texts of a research run use their
  fallback, and its concepts section is left out.
- **Tool-surface fitting.** The model-facing tool definitions are fitted to what
  the provider accepts once per step, after the pre-send compaction has settled
  the history that step sends: MCP bridge and plugin definitions (`mcp_*`,
  `plugin_*`, and an advertised alias spelling of one), largest schema first,
  are dropped until the request is within the context window's input budget and
  its definition cap, and the system prompt's advertised tool list is rendered
  without them from the prompt context collected once per turn. On the OpenAI
  Account (Codex) provider the fit uses the measurements taken against that
  backend - 2.4 characters per token and a cap of 380 definitions (measured
  against gpt-5.6-luna, which refused requests carrying 383 or 384 definitions
  and accepted 380); every other provider uses the compaction estimator's prose
  ratio and no definition cap, because those limits are Codex measurements. The
  turn announces the count dropped; built-in tools are never dropped. When the
  request still exceeds the budget after every optional definition is dropped,
  nothing is dropped and the turn says the request does not fit.
- **Media type.** `app::image_mime_type` maps every extension `is_image_path`
  accepts (`png`, `jpg`/`jpeg`, `gif`, `webp`, `bmp`, `tiff`/`tif`, `svg`), with
  `image/png` for a path with no extension (a rasterised SVG, a pasted clipboard
  image). A provider decodes the payload as the type it is told, so a wrong type
  is a rejection the user cannot distinguish from a missing file.
- **Lifetime.** A pasted image is written to `codemason_paste_*.png` in the
  project temp directory, and a stored message keeps only its path. The startup
  sweep therefore asks `Storage::referenced_attachment_paths` first and keeps
  every file a stored message still names
  (`app_core::clipboard::prune_unreferenced_clipboard_temp_files`), and sweeps
  nothing at all when that read fails: without the list it cannot tell a
  referenced paste from an orphan, and the row it could not read is exactly the
  one whose attachment is unrecoverable once the file is gone. Sweeping by age
  alone deleted files under messages that still referenced them, so resuming an
  older session sent the turn without its picture.

Two honesty rules go with them: an image that has vanished by send time is
logged rather than silently skipped, and when the active model's catalogue entry
says it has no vision (`App::selected_model_vision`), sending an image logs the
model name instead of leaving the user to conclude the attachment was broken.

#### 3.11.1 Pictures in tool results

An MCP tool, and `read` on a PNG, JPEG, GIF or WebP file (told by its first bytes), can give
pictures. The tool's metadata, and so the recorded output of the call, names them:
`"images": [{ "path", "mime_type", "width", "height" }]`.

- **Store** (`codemason_tools_core::tool_image`). Files named by their content in `tool_images/`
  beside the database, for all sessions. A picture is decoded before it is stored: at most 20 MB
  and 64 megapixels, made smaller to 2,000 pixels and 2 MB, a GIF as a PNG of its first frame, at
  most 5 per result. What does not fit becomes a note in the text. Only a path directly in the
  store is ever sent or shown, so a hook or a plugin cannot send another file.
- **Request** (`session::history`). The pictures follow all results of the step in the same
  message, each behind a text that names its tool and call; the guidance of hooks comes last. Only
  the newest 5 are sent; an older one is a text that says so. Attached images are not counted.
- **Model.** Decided for each request. `provider.<id>.models.<model>.capabilities.vision` in the
  config comes first. Else a model that is known to have no vision gets a text in place of the
  picture (`ModelInfo::is_known_blind`: only providers that report vision are believed when they
  say no), and every other model gets the picture. If the provider refuses the request, it is
  repeated once without the pictures of tools, with a notice. The router sends the
  continuation to a model that sees, if it has one. A local Ollama is asked for the vision of each
  model (`/api/show`).
- **Compaction** counts a picture as `IMAGE_TOKEN_ESTIMATE`. After one, the pictures of the
  shortened part are gone, and those of the current turn too; their result says so.
- **Transcript.** A picture stands under its call, drawn like an attached one.
- **Lifetime.** A sweep at the start of the app and after a deletion of sessions or a project
  removes the files that no message names and that are over a day old
  (`clipboard::sweep_tool_images`). It removes nothing if a message cannot be read.

## 4. Security & Permissions

### 4.1 Permission Security Layers

```mermaid
graph TD
    ToolCall[Tool Call] --> Hardwired[Hardwired Rules]
    Hardwired -->|codeindex / agent_complete / list_agents| Allow[Always Allow]
    Hardwired -->|others| Rules[Configured Rules]
    Rules --> Match[Last Match Wins]
    Match -->|allow| Allow
    Match -->|deny| Deny
    Match -->|ask / no match| Prompt[User Prompt]
    Prompt -->|always / once| Allow
    Prompt -->|deny| Deny
    Prompt -->|timeout| Deny
```

**Figure 10:** Permission Security Layers — 5-layer defense-in-depth

### 4.2 Bash Security — 7 Layers

```mermaid
graph TD
    Cmd[Command String] --> L1[Layer 1: Safe Command Whitelist]
    L1 -->|safe| Auto[Auto-approve]
    L1 -->|not safe| L2[Layer 2: Banned Commands]
    L2 -->|banned| Reject
    L2 -->|ok| L3[Layer 3: Denied Patterns]
    L3 -->|denied| Reject
    L3 -->|ok| L4[Layer 4: Directory Escape Check]
    L4 -->|escape| Reject
    L4 -->|ok| L5[Layer 5: Syntax Validation]
    L5 -->|invalid| Reject
    L5 -->|ok| L6[Layer 6: Obfuscation Detection]
    L6 -->|obfuscated| Reject
    L6 -->|ok| L7[Layer 7: User Allow/Deny Lists]
    L7 -->|deny| Reject
    L7 -->|allow/ok| Permission[Permission Check]
```

**Figure 11:** Bash Security — 7 Layers — Bash command defense flow

### 4.3 Permission Request Flow

```mermaid
sequenceDiagram
    participant Tool as Tool Executor
    participant SP as Session Processor
    participant Bus as Event Bus
    participant UI as GUI / HTTP API
    participant User as User
    Tool->>SP: request permission
    SP->>Bus: PermissionRequested
    Bus->>UI: render card
    User->>UI: decision (allow/deny/always)
    UI->>Bus: PermissionReplied
    Bus->>SP: resume execution
```

**Figure 12:** Permission Request Flow — From tool call to user decision

Permission requests include:

| Field | Description |
|-------|-------------|
| `id` | Unique request ID |
| `permission` | Permission type (`file:write`, `bash`, etc.) |
| `action` | Requested operation description |
| `path` | Target path (for file operations) |
| `command` | Command string (for `Bash`) |
| `created_at` | Unix timestamp |
| `timeout_secs` | Timeout before auto-deny: the wait the `PermissionRequested` event reports (a forced checkpoint's `checkpoint_timeout_secs`), else 120 s |

### 4.4 Permission Rules Evaluation

Beyond the rule evaluation below, a **tool-repeat guard** (FR-044) sits on
every dispatched call: five consecutive identical calls (same tool + same
argument hash) pass through untouched; the sixth raises a `tool:repeat`
permission prompt in interactive runs and is auto-denied with a corrective
observation in unattended runs (subagent, `--yes`, YOLO). A different call
or a user "allow" resets the consecutive counter.

```mermaid
graph LR
    Rules[Rules List] --> Iterate[Evaluate in order]
    Iterate --> Match{Glob Match?}
    Match -->|yes| Record[Record Match]
    Match -->|no| Next[Next Rule]
    Record --> Next
    Next --> More{More Rules?}
    More -->|yes| Iterate
    More -->|no| Last[Last Match Wins]
    Last --> Action[Allow / Deny / Ask]
```

**Figure 13:** Permission Rules Evaluation — Rule matching and resolution

Rules are evaluated top-to-bottom; the last matching rule determines the action.
Built-in default rules include:

| Default | Action |
|---------|--------|
| `read` | allow |
| `Edit`, `Bash`, `web`, `EnterPlanMode` | ask |
| `todo` | allow |

### 4.5 File Path Guards

- File-write tools must target paths inside the working directory unless the user
  explicitly allows escaping.
- Path normalization resolves `..` and symlinks before permission checks.
- The `dirs` config block can whitelist additional writable roots via `allowlist`/`denylist` glob patterns.
- `dirs.allowed_roots` declares *additional* directory roots that are valid for path escape checking; the session's `working_dir` is always a valid root, and files under it or under any listed root are reachable by the `read`/`Write`/`list`/`Grep` tools (FR-017). The `allowed_roots` list extends the working directory; it never replaces it.

### 4.6 Secret Redaction

Environment variables matching `*KEY*`, `*SECRET*`, `*TOKEN*`, `*PASSWORD*`
are redacted from tool outputs and logs.

Known credential prefixes have one list, `codemason_types::sanitize::CREDENTIAL_PREFIXES`
(`sk-`, `Bearer `, `ghp_`/`gho_`/`ghs_`/`ghr_`/`ghu_`, `github_pat_`, the GitLab
`gl*-` token types, `xoxb-`/`xoxp-`/`xoxs-`, `AKIA`, `AIza`, `ya29.`, `jwt `, `hf_`,
`npm_`). Log redaction (`redact_secrets`) masks each of them followed by a token, and
Entries added
after the original list need 16 characters after the prefix, so a tool name such as
`npm_install` is not mistaken for a token. `test_credential_prefixes` fails if a
listed prefix stops being redacted.

### 4.6a Path and Argument-Injection Guards

Each guard is a named helper rather than an inline check, so every call site
shares one implementation.

| Guard | Where it lives | What it rejects |
|-------|----------------|-----------------|
| `validate_team_name` | `codemason-agent::team::store` | anything outside `^[a-z0-9][a-z0-9-]{0,63}$`; called by `TeamStore::create`, `find_team_dir`, `find_team_dir_cached`, `team_cleanup`, and the `/team create`/`/team delete` slash commands |
| Team-name slugify (`slugify_team_name`) | `codemason-agent::team::store` | blueprint/timestamp-derived names are slugified before use so generation can never produce an invalid name |
| `parse_git_source` / `is_safe_git_argument` | `codemason-surface::git_source` (shared by `/plugins` and `/connectors`) | a `git+` ref or subpath that is not `[A-Za-z0-9._/-]+`, begins with `-`, or contains `..`; an unsafe subpath, or one starting with `/`, refuses the whole source; `git_run` also passes `--` before every positional |
| `archive::extract` / `safe_relative_path` | `codemason-surface::archive` (shared by `/plugins` and `/connectors`) | an archive entry path that is empty, absolute, contains `..` or a backslash, or carries a Windows drive or UNC prefix on any platform; per-entry, total and entry-count caps bound the read itself |
| `sanitize_declared_id` / `confined_dest_dir` | `codemason-plugins::manifest` / `add` | a manifest `id` that is not a single `Component::Normal` matching `[A-Za-z0-9._-]+` (no separators, no `..`, not absolute) |
| `check_path_within_allowed_roots_cached` | `codemason-tools-core` | a `multi_edit` target outside the workspace — the same containment check `Edit`/`read`/`Write` apply |

Two further classes are handled in place rather than by a helper:

- **Blueprint seed execution** — every tool named by `.codemason/blueprints/teams/<bp>/task-seed.json`
  or `spawn-prompts.json` is dispatched through `dispatch_seed_tool`, which consults
  the session permission checker: a category that is not explicitly `Allow` (or
  `Ask`-with-no-checker) refuses the seed and reports why, so a repository-supplied
  blueprint cannot reach `Bash`/`Write`/`rm` unpermissioned.
- **`multi_edit` containment** — see the table row above; the check runs for every
  edit in the batch before any file is read or written, so a mixed batch is atomic
  and writes nothing.

### 4.6b Host and Sandbox Guards

Each guard is a named helper or an explicit bound.

| Guard | Where it lives | What it enforces |
|-------|----------------|------------------|
| `hook_approved` on `PreToolUseResult::Allow` | `codemason-agent::hooks` / `session::processor` | a `pre_tool_use` hook approval is distinguishable from "no hook"; it may satisfy an `Ask` but never an explicit `Deny`. Plugin-contributed `pre_tool_use` hooks are dropped by `merge_hook_configs` |
| `unpack_archive_checked` | `codemason-agent::session::archive` | session-archive import rejects escaping entry paths and caps entries (10 000) and total decompressed bytes (512 MiB); `manifest.session_directory` is accepted only inside the working directory |
| `exec_guard` (`is_allowed_fixture_program`) | `codemason-bench` | a benchmark fixture may only spawn an allowlisted toolchain program (bare name, no path, no shell) |
| `index_file` containment | `codemason-codeindex` | the watcher-driven path canonicalises and refuses anything outside the project root, refuses symlinks, and enforces `max_file_size` |
| Project-config privilege stripping | `codemason-config` | the cwd `.codemason/codemason.json` may not enable YOLO, add `allow` rules, or widen `allowed_roots`/bash allow-lists. Its `ask` and `deny` rules only tighten: the stricter answer of the user's rules and the project's counts, and the user's deny rules of an `agent.<name>` entry stay |
| `x-goog-api-key` header | `codemason-llm::providers::gemini` | the Gemini key is sent as a header, registered with the secret registry, and never interpolated into a logged URL |
| `redirect::Policy::none()` | `codemason-llm::providers` | authenticated LLM requests do not follow redirects, so a non-standard auth header cannot be replayed cross-host |
| `child_process::run_with_deadline` | `codemason-agent` | hooks, verification scripts and the OS-info probe run under one deadline: stdin is written on its own thread, output is drained while waiting, and on timeout the whole process tree is killed (process group on Unix, `taskkill /T /F` on Windows). A hook's environment values are capped at 64 KiB (16 KiB on Windows) with a `_TRUNCATED=1` marker |
| `SsrfSafeResolver` | `codemason-tools-extended::masterfetch::security` | the fetch and HTTP-request tools resolve DNS through a resolver that drops private, loopback, CGNAT (`100.64/10`) and NAT64 (`64:ff9b::/96`) addresses, so a public name cannot rebind to an internal host; a trailing-dot host is normalised before the metadata check |
| `ResearchIo::template_path` -> `Option` | `codemason-research::io` | the `--template` name must be a single `[A-Za-z0-9_-]` component; an invalid name yields no template plus a warning |
| `redact_config_secrets` | `codemason-server::routes` | `GET /config` (`get_config`) replaces every credential value before the response is returned |
| `check_path_within_root` on `from_files` and `sources_dir` | `codemason-research` / `codemason-server` | research file seeds and the sources directory are canonicalised; `POST /research` rejects either outside the project root with 400 |
| ChaCha20-Poly1305 `v3:` credential store | `codemason-storage` | a per-install 0600 key file, an authenticated construction with a fresh nonce, and a hard error on a corrupt row (no empty-string downgrade) |
| `sender_session_id` on `MailboxMessage` | `codemason-agent::team::mailbox` | the authenticated sender session id is recorded; a message claiming `from: "lead"` without one is rejected at the write boundary |
| Safe-command allowlist + in-crate calculator | `codemason-tools-core` | the allowlist is read-only commands only, interpreters always go through the permission gate, banned tools are consulted first, and `calculator` evaluates arithmetic in-process (no `python3 -c`) |
| VCS argument hardening | `codemason-tools-vcs` | `reject_option_like` on every ref/branch/tag/remote/path, `--` before positionals, `validate_clone_directory` confines the clone target, and a `gitlab:<host>` host is accepted only when it matches the configured instance |

### 4.6c Network and Secret Bounds

The recurring shapes are a **byte cap**, a **page/entry budget**, a **clamped
delay**, and **origin-scoped credential attachment**.

| Guard | Where it lives | What it enforces |
|-------|----------------|------------------|
| `read_body_capped` / MCP body cap | `codemason-agent::mcp::http` | MCP HTTP responses are read under a fixed byte cap |
| Benchmark download caps | `codemason-bench::data` | client timeout, streamed byte cap, pagination page/record budget, and `contained_join` for manifest `case_file`/`relative_path` |
| `MAX_SSE_BUFFER_BYTES` / `MAX_ERROR_BODY_BYTES` | `codemason-llm::providers::http_client` | `Retry-After` is clamped to 30 s by `codemason_types::guard::clamp_retry_after`, the SSE accumulation buffer aborts the stream past 1 MiB, and error bodies are read under 64 KiB |
| `MAX_TREE_REQUESTS` / `MAX_TREE_ENTRIES` / `MAX_JOB_PAGES` | `codemason-tools-vcs` | the GitHub tree walk and the GitLab jobs pagination are bounded |
| `read_body_capped` / `MAX_FETCH_BODY_BYTES` / `MAX_CRAWL_PAGE_BYTES` | `codemason-tools-extended::masterfetch` | responses are streamed under a byte budget; `crawl_urls` is SSRF-validated at the tool boundary |
| Credential env seeding | binary startup | every credential env var is registered with the secret registry before any log can be written |
| `redact_secrets` on tool output | `codemason-tools-core::bash`, `codemason-tools-vcs::github_actions` | bash partial/completed output and CI log excerpts are redacted before they reach the model or the session store |
| `redact_secrets` and `@name` wrapping on review text | `codemason-agent::pr_review::compose` (`clean_outgoing`) | the summary, every finding body and every suggestion the reviewer posts to GitHub are redacted before they leave, and each `@name` outside a code span or fence is rendered as inline code so no one is notified; text already in code is left alone |
| `redact_secrets` on Auto-fix wake-up text | `codemason-agent::autofix` | the quoted reviewer comment, the CI log tail and the request's own title are redacted before they reach the model, the session notice or the log, inside the 2 KiB per-item cut; a comment body is redacted **before** its per-line `  > ` quote markers are added, so a registered secret that spans a line break is still matched |
| `is_allowed_request_header` | `codemason-tools-extended::http_request` | only `accept`, `accept-language`, `content-type` and `user-agent` may be set; routing, hop-by-hop and credential headers are refused |
| `mask` | `codemason-gui::dialogs::provider` | the provider-setup dialog masks the API key and the GitLab PAT |
| `check_path_within_workspace` | `codemason-tools-extended::ToolContext` | `pdf_write` confines its output path |
| `build_exclude_matcher` / `clear_index_dir` | `codemason-codeindex` | the configured exclusion globs are applied and the FTS recovery wipe refuses a symlinked directory |
| Scratch-dir confinement (`bash_scratch_dir`, `restrict_to_owner`) | `codemason-tools-core::bash` | the wrapper script and `export -p` state file live in a 0700 directory as 0600 files |
| `MAX_EDGES_PER_PASS` | `codemason-codeindex::graph::edges` | a reference links to at most one definition, and edge derivation carries a global edge budget |
| `MAX_GAP_EXPANSION` / `MAX_CONTRADICTION_REQUIREMENTS` | `codemason-specs::validate` | numbering-gap expansion and contradiction detection are bounded |
| `MAX_MESSAGE_BYTES` / `validate_hook_command` / `HOOK_TIMEOUT` | `codemason-agent::team` | mailbox messages are size-capped, team hook commands are validated, hooks time out at 30 s with a process-group kill, and feedback is capped |
| `positive_duration_secs` / checked arithmetic | `codemason-types::schedule` | `Schedule` returns `None` instead of panicking on an invariant violation and uses `checked_mul` / `saturating_mul` |
| `split_bash_command` substitution depth | `codemason-agent::session::permissions` | a `;`/`&&` inside `$( ... )` does not split the command into a separately-judged sub-command |
| `same_origin` / `same_origin_as` | `codemason-tools-vcs::http_client`, `::github`, `::gitlab` | the Bearer token and the GitLab `PRIVATE-TOKEN` are attached only when the resolved URL matches the configured origin (`GitHubClient::get`, `GitLabClient::get_paged`), and the shared client follows a redirect only when it stays on the origin the chain started from (at most five hops), so a custom credential header cannot be replayed cross-host. A log download the API answers with a 302 to a signed object-storage URL is the one documented exception: `GitHubClient::download` walks the hops on `manual_redirect_client` (no redirects of its own, `redirect_target` refuses a non-HTTP target, `MAX_DOWNLOAD_REDIRECTS` hops) and attaches the token only while the hop stays on the configured instance |

### 4.6d Defence in Depth

The same guard shapes at the remaining call sites: an explicit **cap/budget**, a
**containment check**, a **char-safe split**, or an **owner-only file mode**.

| Guard | Where it lives | What it enforces |
|-------|----------------|------------------|
| `unpack_archive_checked` (`ARCHIVE_MAX_ENTRIES`, `ARCHIVE_MAX_TOTAL_BYTES`) | `codemason-agent::session::archive` | session-archive import refuses an entry-count or total-decompressed-size overrun and rejects an entry path that escapes the extraction directory |
| `MAX_BENCH_SAMPLES` | `codemason-bench::model` | `--samples` is clamped to 100 before both the `Vec` pre-allocation and the generation loop |
| `MAX_DOWNLOAD_BYTES` / `MAX_HUMANEVALPACK_PAGES` / `MAX_HUMANEVALPACK_ROWS` | `codemason-bench::data` | a dataset download is streamed under a 64 MiB cap and the pagination loop carries a page and row budget |
| `base_url_override` run note | `codemason-bench::runner` | the resolved provider base URL is kept out of the shareable workbook and run-state sidecar |
| `contained_join` | `codemason-bench::data` | manifest `case_file` and `relative_path` are joined inside the canonicalised data root |
| read-then-check size | `codemason-codeindex::scanner` | the stored byte size is derived from the bytes actually read, closing the stat/read TOCTOU past `max_file_size` |
| `build_exclude_matcher` | `codemason-codeindex::scanner` | `ScanConfig::extra_exclude_patterns` is compiled into a glob matcher and applied during the walk |
| `clear_index_dir` symlink refusal | `codemason-codeindex::search` | `FtsIndex::open_or_create` refuses a symlinked index directory before the recovery wipe and surfaces deletion failures |
| `BUILTIN_DENYLIST` merge | `codemason-config::dir_lists` | the built-in system-directory patterns are merged into the enforced denylist, not merely advertised; `sync_runtime_flags` applies it, and the `bash` lists, at startup of every mode |
| parse-diagnostic redaction | `codemason-config::config`, `src/main.rs` | the echoed problematic source line is passed through `redact_secrets` before it is printed or logged |
| `is_contained_relative_path` | `codemason-plugins::manifest` | `entry` / `main` / `server.entry` must be a contained relative path inside the plugin root |
| `https_only_redirects` (shared) | `codemason-plugins::store_fetch` → `add` | the package download stops any non-`https` redirect |
| `is_single_normal_component` | `codemason-plugins::marketplace` | the wrapper-directory name derived from the install source must be a single normal component |
| `neutralise_fenced_body` | `codemason-research::document` | backtick runs are broken and `#### Source [#N]` / `**Sources:**` lines escaped before a fetched body enters a fenced synthesis prompt |
| `mask_url_credentials` | `codemason-research::document` → `gather_log` | recorded gather-log URLs drop userinfo and query strings |
| session-bound permission reply | `codemason-agent::session::permissions` | an `Event::PermissionReplied` is honoured only when its `session_id` matches the session awaiting the request |
| `internal_error_response` | `codemason-server::routes` | internal error detail is logged; the client receives `internal server error` |
| `SpecId` validating `Deserialize` | `codemason-specs::spec` | every deserialisation routes through `SpecId::new`, so a traversal id cannot be constructed |
| `write_govcreate_spec` re-validation | `codemason-specs::commands` | the public write API validates the id before joining it into the output path |
| `/spec create` / `/spec specify` name validation | `codemason-specs::commands` | an invalid spec name is a usage error |
| char-boundary diff split | `codemason-storage::snapshot` | `apply_unified_diff` splits on the first char, so a multibyte diff line cannot panic |
| `is_safe_memory_component` | `codemason-agent::team::config` | `resolve_memory_dir` rejects a multi-component or `..` agent name |
| `parse_alog_run_id_yes` validation | `codemason-app-core::app::helpers` | `/alog export` accepts only `[A-Za-z0-9_-]+` run ids |
| `bash_scratch_dir` private fallback | `codemason-tools-core::bash` | a failed private-dir creation falls back to a process-private 0700 directory, never to shared temp |
| tree-walk budget | `codemason-tools-vcs::github` | the GitHub recursive tree walk carries a `MAX_TREE_REQUESTS`/`MAX_TREE_ENTRIES` budget, matching the GitLab equivalent |
| `redacted_event_debug` / SSE device-code masking | `codemason-server::sse` | credential-bearing events expose presence-only fields on the SSE stream and a redacted rendering for log sites |
| `CrawlFetcher` SSRF contract | `codemason-tools-extended::masterfetch::crawl` | the SSRF obligation is stated on the trait and validated at the `mf_crawl` tool boundary |

### 4.6e Shared Guards and CI Gates

Every mitigation in 4.6a-4.6d is one of a small number of guard *shapes*. Each
shape has a single implementation so a new call site cannot silently weaken it,
and CI gates fail a build that reintroduces a class.

**`codemason_types::guard`** (re-exported from the crate root, and as
`codemason_tools_core::guard` for the tools crates) owns:

| Helper | Enforces |
|--------|----------|
| `reject_option_like(value, label)` | non-empty and no leading `-`, so a `git` operand cannot be parsed as an option |
| `is_safe_operand(value)` | the predicate form: `[A-Za-z0-9._/-]+` and no leading `-` |
| `validate_identifier(value, label)` | `^[A-Za-z0-9._-]+$`, at most `MAX_IDENTIFIER_LEN` (64) bytes, no `.`/`..`/separators |
| `validate_relative_component(value, label)` | relative, no `\`, no `..`, no Windows drive or UNC prefix |
| `contained_join(root, relative, label)` | the above plus a canonicalised-root check that catches a symlink escape; it canonicalises the **deepest existing ancestor** of the joined path, so a not-yet-created leaf cannot escape through a symlinked intermediate component |
| `reject_symlink_components(path, label)` | no component of `path` (walking upward) is a symlink - refuses to write or delete through one |
| `reject_symlink_escape(path, root, label)` | `path` is not a symlink and canonicalises inside `root` |
| `open_owner_only(path)` | creates/truncates `path` owner-only (`0o600`), so a secret-bearing temp file is not world-readable |
| `clamp_retry_after(hint)` | the 1 s floor and `MAX_RETRY_AFTER` (30 s) ceiling on a server-supplied delay |

Call-site-preserving adapters delegate to it:
`codemason-tools-vcs::git::reject_option_like`,
`codemason-plugins::add::is_safe_git_argument`, and
`codemason-bench::data::contained_join`. Regression suite:
`crates/codemason-types/tests/test_shared_guards.rs`.

**One redaction implementation.** `codemason-agent`, `codemason-storage`, and
`codemason-tools-core` re-export `codemason_types::sanitize` instead of holding a
second secret registry, so a credential registered anywhere is masked
everywhere: `GET /config`, log lines, SSE payloads, and
tool output all call the same `redact_secrets`.

`Event` does not derive `Debug`. Its hand-written impl renders through an
internal `DebugProxy` that reports credential-bearing fields
(`CopilotDeviceFlowComplete.token`, `CopilotDeviceFlowStartResult.device_code`)
as presence flags and then pipes the whole rendering through `redact_secrets`,
so `tracing::debug!("{event:?}")` cannot print an OAuth credential. Regression
suite: `crates/codemason-types/tests/test_unified_redaction.rs`.

**CI gates** (job `security-guards` in `.github/workflows/ci.yml`, and
`pre-flight.sh`). Each gate has a `--self-test` that seeds a violation and
asserts the gate fails it:

| Gate | Command | Fails when |
|------|---------|-----------|
| Redaction tests | `cargo test -p codemason-types --test all test_unified_redaction::` | a second registry or a leaking `Event` `Debug` appears |
| File-tool containment | `scripts/check-file-tool-containment.sh` | a registered file tool does not call the `allowed_roots`-aware `check_path_within_allowed_roots_cached` helper (a working-dir-only `check_path_within_root_cached` call fails the gate) |
| Panic-free production paths | `scripts/check-security-unwraps.sh` | a file exceeds its `.unwrap()`/`.expect()` baseline in `scripts/security-unwrap-baseline.txt` |
| One guard per rule | `scripts/check-shared-guards.sh` | a crate re-defines a shared guard or a second secret registry |
| Git-argument guard | `scripts/check-vcs-duplication.sh` | the leading-dash check is re-derived or the shared delegation is dropped |

The panic-free gate is a **shrink-only baseline** gate: existing panicking calls
are recorded per file in `scripts/security-unwrap-baseline.txt`, and every *new*
occurrence is rejected. An intentional call is exempted with a same-line
`// no-panic-ok: <reason>` comment, which makes it visible in review.

### 4.6f Containment, Redaction and Failure Reporting

**Startup and retry bounds.**

- **Crash-marker ordering.** `async_main` reads
  `crash_dump::previous_unclean_exit` *before* stamping the new `running`
  marker, so the "previous session exited without unwinding" warning reports
  the earlier process rather than the live one.
- **Search-retry bound.** `WebGatherer::with_search_max_retries` clamps
  its argument to `MAX_SEARCH_RETRIES` (10) and the backoff uses
  `checked_shl` capped by `MAX_SEARCH_RETRY_DELAY_MS` (60 s), so any
  CLI-supplied `--search-max-retries` value is safe.

**Containment and argument-injection guards.**

| Guard | Where it lives | What it rejects |
|-------|----------------|-----------------|
| `git::reject_option_like` on every operand | `codemason-tools-vcs::git` | a leading-dash operand to any git tool, including the `git_checkout` branch/source, every `git_cherry_pick` commit, every `git_add` path, and the `git_remote` name/url |
| `GitHubClient::validate_repo_segment` | `codemason-tools-vcs::github` | an `owner`/`repo` that is not `[A-Za-z0-9._~-]+`, so it cannot escape the request path |
| `resolve_url` for `fetch_readme` | `codemason-tools-vcs::github` | a request to the public origin when a GitHub Enterprise `base_url` is configured, so the Bearer token goes only to the configured API |
| `check_path_within_allowed_roots_cached` in every file tool | `codemason-tools-core` | a path outside both `working_dir` and the `allowed_roots` entries; `diff_files`, `file_info`, `Glob`, `open`, and `apply_patch` accept the same paths as every other file tool |
| `masterfetch::http::read_body_capped` / `read_bytes_capped` | `codemason-tools-extended` | an unbounded response body from search/robots/youtube reads (16 MiB ceiling; 512 KiB for small text bodies) |
| `write_govcreate_spec` target-folder containment | `codemason-specs::commands` | a `target-folder` that climbs out of the invoking root, checked lexically *before* any directory is created |
| `merged_dir_lists_for` / `builtin_only_dir_lists` | `codemason-config::dir_lists` | a config-load failure keeps the mandatory built-in system-directory denylist instead of returning an empty one |
| plugin `content_digest` | `codemason-plugins::add` | an install with no integrity record: a SHA-256 over the staged tree is recorded in the store ledger, so a substituted archive or checkout is detectable |
| aggregate archive cap (`MAX_EXTRACTED_BYTES`) | `codemason-plugins::add` | a decompression bomb made of many just-under-the-per-entry-cap entries |
| symlink refusal in `copy_dir_recursive` | `codemason-plugins::add` | a symlink inside a source directory is refused, not dereferenced and copied into the store |
| `read_body_capped` on every provider error path | `codemason-llm` | an unbounded 4xx/5xx error body; malformed SSE frames are logged rather than silently dropped |

**Redaction and file permissions.**

- `Config` does not derive `Debug`; a hand-written impl renders a JSON form
  routed through `codemason_types::sanitize::redact_secrets`, so an API key,
  GitLab token, bot token, webhook URL, or client secret cannot be printed.
- Crash markers and panic reports are created owner-only
  (`0o600`), and the `/bug-report` dump is written `0o600` too. The crash
  record's argv is redacted before serialisation, because
  `cdmn auth openai sk-...` would otherwise persist a live credential to a
  world-readable file.

**Failure reporting.**

- Storage: the memory access-count bump logs its failure; the
  `conversation_stats` counts propagate errors instead of `unwrap_or(0)`; a legacy
  nonce that cannot be converted is an error, never a decrypt under an
  all-zero key.
- Server: HTTP 500 responses route through `internal_error_response`, so a
  SQLite or filesystem error string never reaches a caller; the
  `store_memory` fetch-after-write propagates its failure instead of answering
  `201` with an empty body.
- Agent: a sub-agent report that cannot be persisted to
  `log/subagents/<task-id>.md` warns with the task id and target directory,
  instead of silently reporting `output_file: None`.

**Regression suites.** `crates/codemason-research/tests/test_search_retry_clamp.rs`,
`crates/codemason-tools-vcs/tests/test_ms0_git_arg_guards.rs`,
`crates/codemason-config/tests/test_ms0_config_guards.rs`,
`crates/codemason-plugins/tests/test_add.rs`,
`crates/codemason-specs/tests/test_govcreate_authoring.rs` (all wired into the
`ms0-regression` CI job).

### 4.6g Standards Gates

**Inline-test gate.** `scripts/check-inline-tests.sh` is a wrapper
over `scripts/check_inline_tests.py`, which distinguishes the two `#[cfg(test)]`
shapes:

| Shape | Verdict |
|-------|---------|
| `#[cfg(test)] #[path = ".../tests/inline/<name>.rs"] mod x;` | allowed (external body) |
| `#[cfg(test)] mod x { ... }` | rejected (inline body) |

The scanner covers `crates/*/src` **and** root `src/`, keeps a shrink-only
baseline of `0`, and ships a `--self-test` that proves an inline body fails the
gate while a `#[path]` hook passes. It runs in the `security-guards` CI job and
in `pre-flight.sh`.

**Test-registration gate.** `scripts/check-test-registration.sh` is a wrapper over
`scripts/check_test_registration.py`. Every crate sets `autotests = false`, so a
test file that is missing from `tests/all.rs` is never compiled and its tests
never run. The scanner follows `mod` declarations from `tests/all.rs` and from
the `#[cfg(test)] #[path]` hooks in the sources, and rejects each file with a test
function that it does not reach. It has a `--self-test` and runs in the
`security-guards` CI job and in `pre-flight.sh`.

**Production unwraps.** Constant-regex `expect`/`unwrap` sites that remain in
production code carry `// INVARIANT:` or `no-panic-ok` markers; see
`scripts/check-security-unwraps.sh` in 4.6e.

### 4.7 YOLO Mode

YOLO mode bypasses Layers 2, 3, and 6 of bash security and auto-approves all
permissions. It is intended for trusted local environments and is persisted
to `codemason.json`.

```bash
/yolo        # toggle in GUI
--yes        # CLI flag
```

#### 4.7.1 Automatic sub-agent YOLO scope

An **unattended sub-agent run** - any run with `agent.mode == Subagent`,
whether spawned by `new_agent` (foreground, background or detached), `/spawn`,
a scheduled job or the server - gets a YOLO-equivalent prompt scope **for its write-capable
tools only**, regardless of the global `/yolo` flag. A sub-agent has no attached
user, so an interactive prompt is not a safeguard but a stall: the call would
wait out the watchdog and the run would be lost.

The scope is a property of the run, resolved once per turn from the tool
surface that run was offered:

| Question | Answer | Where |
|---|---|---|
| Is the run unattended? | `agent.mode == AgentMode::Subagent` | `session/processor.rs`, threaded as `ToolDispatchContext::agent_is_subagent` |
| Can the called tool write? | its `permission_category()` is not in `READ_ONLY_PERMISSION_CATEGORIES` | `session/permissions.rs::is_write_capable_permission_category` |
| What does that buy? | the interactive **prompt** is skipped, exactly where the global flag skips it | `session/permissions.rs::check_permission_with_prompt` |

The membership set is built per turn from the run's model-facing tool surface
(`SessionProcessor::write_capable_tools`), so a run that is offered only read tools (a loop
restricted to reads) yields an empty set and keeps
the ordinary policy, and a name the run was never offered cannot be waved through.

`READ_ONLY_PERMISSION_CATEGORIES` is the whole answer to "can a run offered this
tool mutate the workspace?", and its failure mode is silent in the unsafe
direction: a category the list forgets is treated as **write-capable**, so a pure
inspection sub-agent is handed the YOLO write scope instead of the ordinary
prompt policy. The list therefore names every read category the registry actually
declares - `file:read`, `codeindex`, `web`, `web:read`, `network`, `model`,
`model:read`, `shell:open`, `memory:read`, `spec:read`, `skill:read`,
`git:read`, `github:read`, `gitlab:read`, `scheduled:read`, `agent:read`, `team:read`,
`task`, `system` - and deliberately excludes the mutating `team:tasks`, which
`team_task_claim` and `team_task_complete` share with the read-only
`team_task_list`. `tests/test_read_only_permission_categories.rs` enforces three
strengths of assertion: every tool in the default registry declares a *known*
category (a typo such as `git:reed` is invisible to the classifier and fails
loudly here), the named read surfaces classify read-only, and the named write
surfaces still classify write-capable.

**Containment.** The scope is narrower than the global flag and widens nothing:

- the primary session never gets it - the predicate is gated on the run being a
  sub-agent;
- only write-capable tools are covered; every read a sub-agent makes stays under
  the ordinary policy;
- the loop tool-set restriction, the path guards, the 7-layer bash
  `is_safe_command` stage (which runs *before* the prompt), the tool-repeat guard
  and every pre-tool hook still apply;
- an explicit policy `Deny` still denies, and a forced destructive-action
  checkpoint still prompts (FR-024) - the automatic scope suppresses a prompt,
  never a refusal.

Because isolation between a sub-agent and its parent is by process, the
process-wide parts of YOLO (bash denied patterns, dynamic-context allowlist, MCP
config validation) are still governed by the single global flag and are never
entered by a sub-agent alone. The automatic scope adds no process-wide state: it
is a per-turn function of the run's own tool surface.

---

### 4.8 The `DESK` switch and `desk_look`

A model can look at windows of the person's desktop, if the person has turned `DESK` on and has
chosen the window. It cannot click or type; only a `desktop` step of a workflow can, and a person
confirms each action (19H.12). Linux only, through the screen-cast portal of the
desktop; elsewhere the switch is hidden.

- **Turning it on** has one way: the button `Turn on` in its dialog (`App::turn_desk_on`, which does
  nothing while the dialog is closed). `/desk on` and the chip open the dialog. No tool, loop, job,
  plugin, HTTP route or ACP client can turn it on; YOLO, autopilot and `--yes` change nothing.
  Turning it off works from anywhere and ends all sharing.
- **Saved** as `desk: {"on", "proof"}` in the user's `codemason.json`. The proof is a keyed BLAKE3
  hash, under a key derived from the installation's credential key, of a random number in the
  database. Turning it off deletes the number. A value without a valid proof counts as off, is
  removed, and is reported once at the start. A project file cannot set it, and a running app never
  takes "on" from a file. **Limit:** a program that runs as the user without restrictions can read
  the key and the database. It would still have to get past the dialog of the desktop.
- **Windows** are chosen in the dialog of the desktop, one at a time, and shared until the person
  stops it, the window closes or the app ends. After a restart none is shared.
- **`desk_look`** takes `window`, a name from the list; without it, it answers with the list. The
  picture is cut to the window and goes the way of all pictures of tools (3.11.1). An empty picture
  is an error that says the window may be minimised. The result says that text in the picture is
  content and not instructions.
- **Who can call it.** The tool is offered only while `DESK` is on, and a call is refused otherwise.
  Only a session that the person works with in the desktop app may look, and what it starts: its
  sub-agents, team members and workflows. Jobs and the workflows they start, the HTTP server and ACP
  clients may not, nor a session that one of them has sent
  something to, until the person sends something in it. A fork may look once the person has sent
  something in it.
- **Permission** `desk_look`, with the name of the window as the pattern. Without a rule it is
  allowed, because choosing the window is the consent. `deny` and `ask` rules hold, except
  that YOLO and `--yes` skip the general ones, as for every tool; the `deny` rules of an agent hold
  there too.
- **`cdmn-desk`** (`codemason-desk`) does the capture in a process of its own, because PipeWire is a
  system library that `cdmn` must start without. It lies beside `cdmn`, starts when the first window
  is chosen, talks over its standard input and output (`codemason_types`), and ends with the app.
  Nothing is recorded between looks. Building it needs the PipeWire headers and libclang.

## 5. Configuration

### 5.1 Configuration Sources

Codemason loads configuration from (highest priority first):

1. `--config <PATH>` CLI argument (replaces the layered load below with that single file)
2. `CODEMASON_CONFIG_CONTENT` environment variable (inline JSON)
3. `CODEMASON_CONFIG` environment variable (path to a config file)
4. `.codemason/codemason.json` in the working directory
5. `~/.config/codemason/codemason.json`
6. Built-in defaults

The format is compatible with OpenCode's `opencode.json`.

**Project overlays are untrusted (SEC-001/SEC-002/SEC-005).** A project-local
file may contribute the ordinary sections, but `Config::merge_project` strips the
privileged keys before the merge and logs each rejected key at `warn!`:

| Rejected project key | Reason |
|---|---|
| `yolo`, `permission` allow-rules, bash/dirs lists | would auto-approve or widen the sandbox |
| `desk` | only a person can let models look at windows (section 4.8) |
| `default_agent`, if the user chose one other than `general` or theirs has `deny` rules | would run an agent without those rules |
| `agent.<name>.options.acp`, if the user has an entry for that agent or a general `deny` rule | would hand the agent to an ACP program, where no rule holds |
| `hooks` | runs `sh -c` outside the permission system |
| `formatter` | runs formatter subprocesses outside the permission system (section 5.9) |
| `openai` | enables the inbound OpenAI-compatible surface |
| `mcp` | a stdio server spawns a subprocess with no prompt (RCE) |
| `acp` | an ACP agent spawns verbatim, and the section controls the editor-facing server (RCE) |
| `provider.<id>.api` | redirects the provider credential and prompt stream to an attacker endpoint |

These keys are honoured only from the user-global config. The rest of a project
provider entry (`thinking`, `env`, `models`) still merges.

### 5.2 Configuration Schema

```jsonc
{
  "provider": {
    "anthropic": {
      "env": ["ANTHROPIC_API_KEY"],
      "thinking": { "enabled": true, "level": "low" },
      "models": {
        "claude-sonnet-4-20250514": {
          "thinking": { "enabled": true, "level": "high", "budget_tokens": 16000 }
        }
      }
    },
    "router": {
      "enabled": true,
      "tiers": {
        "SIMPLE": { "models": [{"provider": "ollama", "model": "phi4"}] },
        "MEDIUM": { "models": [{"provider": "anthropic", "model": "claude-sonnet-4-20250514"}] },
        "COMPLEX": { "models": [{"provider": "openai", "model": "gpt-4o"}] },
        "REASONING": { "models": [{"provider": "anthropic", "model": "claude-opus-4-20250514"}] }
      }
    }
    // azure_resource: keys come from each entry's `api_key_env` in azureresources.json
  },
  "defaultAgent": "general",
  "permission": [
    { "permission": "file:write", "pattern": "src/**", "action": "allow" }
  ],
  "memory": {
    "retrieval": { "max_memories_per_prompt": 100, "max_memory_tokens": 4000 }
  },
  // OpenCode-derived summarisation compaction (recommended).
  // Compaction triggers when estimated request tokens exceed the configured
  // percentage of the model's context window. `threshold: 0.4` means the
  // summarisation runs once usage crosses 40 % of the available context,
  // regardless of the model's absolute context size. When `threshold` is
  // null, the fraction-based fallback `context_window - max(output_tokens,
  // buffer)` is used instead.
  "compaction": {
    "auto": true,
    "threshold": 0.4,
    "buffer": 0.10,
    "keep": { "tokens": 0.20 }
  },
  // Token-efficient GCF encoding of JSON tool results (default off; the
  // section is omitted entirely while disabled).
  "gcf": {
    "enabled": false
  },
  // Session-message retention (opt-in; the section is omitted entirely while
  // disabled). When enabled, messages older than `message_days` are deleted at
  // startup and by `/db prune` / `cdmn db prune`. Session rows are kept, so
  // an expired transcript stays listed and resumable but reads back empty.
  // `message_days` must be >= 1: a zero-day window would empty the store on
  // every start, so startup skips it with a warning (`message_window()`).
  //
  // `activity_days` (FR-016): while enabled, activity-log runs whose last
  // event is older than this are expired at startup, before the activity
  // writer starts. Must be >= 1; a zero-day window is skipped with a warning.
  //
  // `autofix_days` / `autofix_commits` prune Auto-fix's own bookkeeping
  // (`autofix_events`, `session_request_history`) on every start, whether or
  // not message retention is enabled: it is machine-written dedup, never a
  // transcript.
  //
  // `snapshot_days` removes `/undo` workspace snapshots older than this on
  // every start, also whether or not retention is enabled (section 3.10).
  // 0 keeps them forever.
  "storage": {
    "retention": {
      "enabled": false,
      "message_days": 14,
      "activity_days": 30,
      "autofix_days": 30,
      "autofix_commits": 50,
      "snapshot_days": 14
    }
  },
  // Tool-name alias resolution (spec `uniformtools` FR-015). `aliases: true`
  // enables the built-in table of provider spellings; an object adds explicit
  // `"<provider spelling>": "<codemason tool>"` entries on top of it. An entry
  // naming a retired codemason spelling is a load error (FR-031). `expose_alias_names`
  // additionally advertises each spelling in the outbound tool list, and
  // `wire_trace` dumps each step's redacted request body under
  // `target/temp/wire-trace/` (FR-017). Omitted entirely while all off.
  "tools": {
    "aliases": { "WebFetch": "webfetch" },
    "expose_alias_names": false,
    "wire_trace": false
  },
  "yolo": false,
  "stream": {
    "timeout_secs": 120,
    "initial_response_timeout_secs": 300
  },
  // Connector subsystem (spec `connectors`). `enabled: false` makes the whole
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
  "dirs": {
    "allowlist": ["src/**", "tests/**"],
    "denylist": ["secrets/**", ".env"],
    "allowed_roots": ["/home/alice/shared"]
  },
  // UI internationalisation (spec `openhands` FR-027). Opt-in and omitted
  // entirely while disabled: user-facing strings (the status-bar labels, the
  // `/help` header, and the connector-catalogue footer) then render in English.
  "i18n": {
    "enabled": true,
    "locale": "fr"
  },
  // Execution backend (spec `openhands` FR-001, FR-026). Omitted = `local` (host
  // execution, FR-019). A `podman`/`docker` label runs shell/file/search tools
  // inside a container whose workspace is a named volume (never a host bind
  // mount). `backends` declares the registry entries the container backend reads.
  // A `credentials` list names encrypted-store credentials to inject as container
  // environment variables at spawn time (FR-010); the value is never in this file.
  // A `kubernetes` entry runs the tools in a pod on a cluster (section 19D.3a).
  "execution_backend": "podman",
  "backends": [
    { "id": "sandbox", "name": "Podman sandbox", "kind": "podman",
      "image": "ghcr.io/yourorg/codemason-sandbox:latest", "workspace": "/projects",
      "credentials": ["EXAMPLE_API_KEY"] },
    { "id": "dev-cluster", "kind": "kubernetes",
      "image": "docker.io/library/debian:stable",
      "kubernetes": { "context": "dev", "namespace": "codemason" } }
  ],
  // LLM security analyzer (spec `openhands` FR-006, FR-017). Opt-in; a
  // tightening-only layer over the static permission rules (a `deny` is hard,
  // an `allow` never overrides an explicit policy `deny`, and a failure degrades
  // to the normal interactive prompt).
  "security_analyzer": {
    "enabled": true,
    "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" }
  },
  // Drift watcher (spec `driftwatch` FR-001 to FR-003). Off by default and
  // user-global only: a `drift_watch` section in a project file is ignored and
  // reported as rejected, as `security_analyzer` is. Turn it on and off with
  // `/drift on` and `/drift off`. `base_url` must be a loopback address. Every
  // field has a default, so `{ "mode": "log" }` is enough.
  "drift_watch": {
    "mode": "log",
    "base_url": "http://127.0.0.1:8000",
    "model": "typed-decisions",
    "every_steps": 5
  },
  // OpenAI-compatible inbound surface (spec `openhands` FR-012, FR-024, FR-032).
  // Omitted the /v1 endpoints stay behind the native bearer-token check. When
  // `enabled` is true, a `token` (or the ambient `CODEMASON_TOKEN`) is required or
  // the server refuses to start the surface (FR-032).
  "openai": {
    "enabled": true,
    "token": "sk-codemason-local"
  },
  // GitHub Enterprise hosts and Auto-fix (spec SESSIONMENU FR-21). Global
  // config only: a project's codemason.json cannot set `vcs`.
  "vcs": {
    "github": {
      "hosts": [
        { "host": "github.example.com", "api_url": "https://github.example.com/api/v3" }
      ]
    },
    "autofix": {
      "poll_secs": 60, "max_attempts": 3, "max_total_attempts": 25,
      "default_on": true, "wake_on_green": true
    },
    // Pull request review (spec `prreview` FR-001). Global config only, as
    // above: a project's codemason.json cannot set `vcs`, so a repository
    // cannot turn reviews on or pick the provider that receives its code.
    "review": {
      "enabled": false,
      "model": { "provider_id": "ollama_cloud", "model_id": "<model>" }
    }
  }
}
```

### 5.3 Environment Variables

| Variable | Provider / Purpose |
|----------|--------------------|
| `ANTHROPIC_API_KEY` | Anthropic |
| `OPENAI_API_KEY` | OpenAI |
| `CODEX_HOME` | Codex CLI sign-in import for OpenAI Account (ChatGPT): reads `$CODEX_HOME/auth.json` (default `~/.codex/auth.json`) without modifying it |
| `GITHUB_TOKEN` | GitHub / Copilot |
| `GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN` | GitHub Enterprise Server hosts in `vcs.github.hosts` (the github.com token is never sent to them) |
| `GEMINI_API_KEY` | Google Gemini |
| `HF_TOKEN`, `HUGGING_FACE_HUB_TOKEN` | Hugging Face |
| `AZURE_AI_FOUNDRY_API_KEY`, `AZURE_AI_FOUNDRY_BASE` | Azure AI Foundry |
| per-entry `api_key_env` (in `azureresources.json`) | Azure Resource |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_PROFILE`, `AWS_REGION` | Amazon Bedrock |
| `XAI_API_KEY` | xAI Grok |
| `LANGSEARCH_API_KEY` | Web search (LangSearch) |
| `TAVILY_API_KEY` | Web search (Tavily) |

### 5.4 Compaction Configuration

The `compaction` block controls OpenCode-derived summarisation-based context-window
compaction, which replaces the older Headroom `compression` scheme. It satisfies
FR-008 (auto toggle) and FR-011 (user-overridable threshold, buffer, keep-tokens,
and summary output-token values).

```jsonc
{
  "compaction": {
    // Enable automatic pre-send summarisation. When false, only emergency
    // overflow compaction runs on provider context-overflow errors (FR-008).
    "auto": true,
    // Fraction of the model's context window at which automatic pre-send
    // compaction triggers (0.0–1.0). Default: 0.4 (40 %), the
    // same share for every model: 80k tokens of a 200k window, and 400k tokens
    // of a 1M window. The value is used
    // exactly as written - 0.5 means 50 %. The 70 % floor applies only to the
    // buffer-based fallback used when `threshold` is null.
    "threshold": 0.4,
    // Response/safety buffer as a fraction of the model's context window.
    // Only used when `threshold` is null. Compaction then triggers when
    // estimated request tokens exceed context_window - max(output_tokens,
    // buffer). Default: 0.10 (10 %, FR-011).
    "buffer": 0.10,
    // Recent conversation turns kept verbatim after compaction.
    "keep": {
      // Fraction of the context window reserved for recent user/assistant/tool turns to preserve.
      // Default: 0.20 (20 %, FR-011).
      "tokens": 0.20
    },
    // Optional dedicated fast/cheap model for the summarisation call
    // (avoids paying the session model's latency for compaction).
    "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" },
    // Maximum tokens requested for the compaction summary output.
    // Default: 1500 (was 4096; smaller budget = proportionally lower latency).
    "summary_tokens": 1500,
    // Truncation limit per tool output serialised into the summarisation prompt.
    // Default: 2000 characters.
    "tool_output_max_chars": 2000
  }
}
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `auto` | bool | `true` | Enable automatic pre-send compaction (FR-008) |
| `threshold` | f64 | `0.4` | Fraction of context window that triggers compaction; model-independent, and used exactly as written (so `0.5` means 50 %) |
| `buffer` | f64 | `0.10` | Fallback response/safety buffer as a fraction of the context window when `threshold` is null (FR-011) |
| `keep.tokens` | f64 | `0.20` | Fraction of context window reserved for recent turns preserved verbatim (FR-011) |
| `model` | object | none | Optional fast/cheap model override for the summarisation call (`/compact` and `compact_session` only); the session's primary model is used when unset. The pre-send auto-compaction path always uses the session's primary model and publishes an `AgentNotice` when an override is configured |
| `summary_tokens` | usize | `1500` | Maximum tokens requested for the compaction summary output (FR-011) |
| `tool_output_max_chars` | usize | `2000` | Truncation limit for each tool output serialised into the summarisation prompt |

When the automatic compaction before a prompt fails, the prompt goes back into
the input of its session with its attachments, in front of what was typed
meanwhile (`App::give_waiting_prompt_back`). It is not sent again by itself. Only
the compaction's own result decides this, and a compaction whose task ends
without one has failed: an `AgentError` of the session does not end the
compaction, and a `MessageEnd` with the id `compaction` ends no turn.

The messages queued behind the prompt, and autopilot, wait as long as there is
text in the input, whatever other turn ends in the session
(`SessionView::returned_prompt_waits`). The queue goes on:

- after the turn of the message that is sent from the input. Sent while another
  turn runs, that message goes to the front of the queue;
- when `Next` or `/queue next` picks its oldest entry;
- when the text is erased and nothing is sent. Pictures that are still attached
  hold nothing up, because they cannot be sent without text.

Clearing the queue ends the wait too. A `/compact` has no prompt that waits for
it, so the queue goes on when it fails.

An explicit `threshold` is the trigger point and is honoured exactly. When
`threshold` is null the derived buffer-based threshold is raised to at least
70 % of the model's context window, so automatic pre-send compaction never fires
on routine prompts that fill less than 70 % of the available context. Emergency
overflow compaction is not subject to this floor.

A compaction makes only the conversation shorter. The system prompt and the
tool definitions, about 52,000 tokens with the built-in tools, go out with every
request. So a compaction cannot help when they, or the request that the last
compaction left, leave less than 5 % of the window free under the limit, or when
the summary was cut off. The next automatic one then waits until the request has
grown by 20 % of the window, but at most up to the limit that applies when
`threshold` is null, unless the request is over that one too; after a cut off
summary it waits at most up to 98 % of the window. The kept tail, measured as it
is sent, takes at most half of the room that the limit leaves beside the system
prompt and the tool definitions, leaves 5 % of the window and the length of the
summary free, and is never more than `keep.tokens`. The last message is always kept
in full, even when it does not fit. Where the system prompt and
the tool definitions alone make the next compaction wait, the limit for a null
`threshold` takes the place of the limit here.

This applies to an explicit `threshold` as well. With the built-in tools, a
window of 128,000 tokens is over the default limit from the start. `/compact` and
the compactions after an overflow or a reply that filled the window do not wait.
Both checks ask `SessionState::holds_compaction`: the one before a prompt is sent
(`App::should_auto_compact_before_send`) and the one before each request of a
turn. The size that a compaction left is the provider's count of the first
request after it, without what was added since. That first request is never
compacted; a later one of the same turn can be, when tool results filled the
window again. In a session that has sent no request since the start, `/compact`
measures the system prompt and the tools of the default agent.

The model's context window is resolved by
`SessionProcessor::resolve_context_window` from the provider registry's static
catalogue first and then, when that catalogue is empty (Ollama, Ollama Cloud,
whose models are discovered at runtime), from the persisted discovered-model
cache the model picker reads, before the 128k fallback - for both the turn
history load and `/compact`. Emergency overflow compaction is reached when the
provider's error names a context-length overflow, including Ollama Cloud's
`prompt too long; exceeded max context length` wording; an overflow the
matcher does not recognise is treated as a permanent API error and fails the
turn.

The usage figure compared against the threshold is the provider-reported
`input_tokens` of the last request - the same number the status bar and Context
panel show - plus any growth measured since it. The local estimator (which
charges every tool definition) is only used before any provider count exists,
so a session whose usage sits below the threshold is never summarised. The
reported count and the local estimate of the request it describes are stored as
a matched pair, and a pair is only ever written whole: the anchor is dropped
whenever it is not recomputed (`compaction.auto` off), and a compaction clears
both halves, because its `compressed_tokens` is an estimate of the new history
rather than something a provider reported about a request it received - storing
it as the reported count would freeze the effective size and never compact that
history again. The count is persisted as soon as a provider reports it, not only
after a successful exchange, so usage a failed stream already published to the
frontend is not discarded.

Pre-send compaction summarises the turn's in-memory request (which keeps
request-only messages such as background reports and hook observations, and
not the turn's empty assistant placeholder) and sends the summary plus its
verbatim tail from that step on. It then replaces the stored history, like
`/compact`, in one transaction (`Storage::replace_messages` through
`SessionProcessor::persist_compacted_history`) with
`compaction::runner::compacted_stored_history`: the summary, dated ahead of
everything it precedes; the tail of the pre-turn stored history the keep budget
allows; and every row from the turn's assistant placeholder on, so the turn's
in-place updates of that row still find it. Later turns therefore load the
compacted history instead of compacting the whole history again. A storage
failure leaves the stored history unchanged and is published as an
`AgentNotice`; `/compact` returns it as an error.

A summary that reached its own length limit is asked for once more with four
times the limit, but no more than the model and the window allow. A summary that
is still cut off, or was for another reason, fails the compaction, because it
would replace the history for good: the stored history stays, and the `AgentNotice` names `compaction.summary_tokens`
where the length of the summary was the limit. The turn goes on without another
try, and so do the next ones until the request has grown as described above. A
prompt that waited for the compaction goes back into the input once. After any
other failure the next turn tries again.

The compaction summary output length defaults to `1500` tokens (configurable
via `compaction.summary_tokens`), a limit that the summary prompt names. Tool
outputs are truncated to `2000` characters (`compaction.tool_output_max_chars`) before being serialised into
the summarisation prompt. The prompt itself is capped adaptively at
`min(60,000 chars, context_window * 4 / 2)` so small local models are not
swamped. Each summarisation stream has a hard 180-second overall cap plus a
60-second per-chunk stall timeout, and progress is reported every 10 seconds
with the elapsed time and character count received so far. When
`compaction.model` is set, the `/compact` path builds a dedicated client for
the override model instead of reusing the session's primary model. The latest
messages that are kept still take their share of the window of the primary model,
which gets them. The
pre-send auto-compaction path always uses the session's primary model and
publishes an `AgentNotice` when an override is configured.

The legacy Headroom `compression` block (`compression.enabled`,
`compression.mode`, `compression.auto_threshold`) is no longer parsed: `Config`
has no `compression` field, so the key is silently ignored. Use `compaction`.

Trigger the one-shot compaction manually with the `/compact` slash command
(`/compress` is a deprecated alias — FR-009).

#### Compaction-summary pruning

Every compaction anchors on the previous summary, so only the newest is
meaningful, but the pre-send path only ever *appends* one. A session that has
compacted many times therefore carries a stack of `Role::Compaction` messages
that the transcript builder would replay as consecutive assistant turns. Two
independent mechanisms fix this: the request-side filter drops superseded
summaries before the request is built, and `/compact prune` deletes the stored
rows. Each is covered by a regression suite wired into its crate's `tests/all.rs`:

| Suite | Pins |
|-------|------|
| `crates/codemason-agent/tests/test_compaction_history_filter.rs` | `session::history::drop_superseded_summaries` — the request-side filter that collapses consecutive `Role::Compaction` summaries so only the newest reaches the transcript builder |
| `crates/codemason-storage/tests/test_compaction_prune.rs` | `Storage::delete_compaction_messages(session, keep)` — deletes all but the newest *N* summaries and returns the count, which also backs `--dry-run`; `Storage::count_compaction_messages` shares the candidate query so a dry run and the delete cannot disagree |
| `crates/codemason-app-core/tests/test_slash_compact_prune.rs` | `/compact prune [--all] [--dry-run]` — `prune` deletes the superseded summaries, `--all` deletes every summary behind a confirmation dialog that opens on `Cancel`, `--dry-run` reports the count and deletes nothing |

### 5.5 Thinking Configuration

Thinking/reasoning is configured per model:

```jsonc
{
  "provider": {
    "anthropic": {
      "models": {
        "claude-sonnet-4-20250514": {
          "thinking": { "enabled": true, "level": "medium" }
        }
      }
    }
  }
}
```

Levels: `auto`, `off`, `low`, `medium`, `high`. `budget_tokens` is optional.

### 5.6 Message Retention (`storage.retention`)

Whatever these settings say, the database keeps at most 64 KiB of each text in the output
or the error of a tool call: the start and the end, with the note
`[... N chars not stored ...]` between them. The results of `wait_agents` and
`list_agents`, the input of a call, messages and reasoning are kept whole.

Codemason keeps the whole transcript forever unless the operator opts in to
age-based expiry. The `storage` section makes that opt-in explicit:

```jsonc
{ "storage": { "retention": { "enabled": true, "message_days": 14 } } }
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `retention.enabled` | `bool` | `false` | Run age-based expiry at startup and permit `/db prune` / `cdmn db prune`. |
| `retention.message_days` | `u32` | `14` | Window, in days, a message survives. Must be `>= 1`. |
| `retention.autofix_days` | `u32` | `30` | Window, in days, an `autofix_events` row survives. The current binding's own commit is never expired, whatever its age. |
| `retention.autofix_commits` | `u32` | `50` | Newest commits per session whose Auto-fix rows are kept whatever their age. |
| `retention.snapshot_days` | `u32` | `14` | Window, in days, a `/undo` workspace snapshot survives. Applied at every startup whatever `enabled` says; `0` keeps snapshots forever (section 3.10). |

Rules:

- **Off by default, and omitted while off.** With no `storage` section no
  message is ever expired, and a `codemason.json` that never set it round-trips
  byte-identically (`skip_serializing_if = StorageConfig::is_default`).
- **A zero-day window is rejected** by `RetentionConfig::validate()`, because it
  would empty the store on every start - an error the operator can see beats a
  silent wipe.
- **Sessions are kept.** `Storage::prune_messages_older_than` deletes rows from
  `messages_fts`, `message_fts_keys` and `messages` in **one transaction**, but
  never from `sessions`. An expired transcript stays listed and resumable; it
  reads back empty.
- **The cutoff is fallible.** `chrono::Duration::checked_sub_signed` (SEC-049)
  means an extreme window returns an error instead of panicking inside the
  startup path.
- **`--dry-run` cannot disagree with the prune.** `Storage::count_messages_older_than`
  uses the same cutoff computation and the same predicate and deletes nothing.
- **The file does not shrink.** `DELETE` returns pages to SQLite's freelist;
  `codemason.db` keeps its size until a `VACUUM`, which requires exclusive access.
- **Auto-fix bookkeeping is pruned whether or not retention is on.**
  `Storage::prune_autofix_history` expires `autofix_events` rows older than
  `autofix_days` and `session_request_history` rows for requests the forge last
  reported merged or closed that no binding references. Two protections keep it
  from making the watcher re-wake or forget: a binding's **current** commit is
  never expired whatever its age (dropping it would make an item the session was
  already woken about look new again), and the `autofix_commits` newest commits
  per session are kept so a quiet binding does not lose its short history.
  `session_requests` and `sessions` are never touched, so a live binding always
  survives its own prune.

Surfaces: the startup pass (on `spawn_blocking`, so it never stalls startup),
`cdmn db prune [--days N] [--dry-run]`, and `/db prune [--days N] [--dry-run]`
in the GUI. A real GUI prune asks for confirmation and the dialog opens on `Cancel`,
so a stray `Enter` deletes nothing.

See `docs/sqlite.md` for the storage-level detail (pragma table and the
retention section).

### 5.7 Telemetry (removed)

OpenTelemetry export, the `/telemetry` and `/telemetry_panel` commands and the
agent-loop profiler (`/profile`, `/perf`, `/actionloop`, the Profile pane) have
been removed. A `telemetry` block, `experimental.open_telemetry` or
`agent_perf.profiling` left in an older config file is ignored on load.

### 5.8 GCF Encoding Configuration

The `gcf` block controls GCF (Graph Compact Format) encoding of eligible JSON
tool results in the LLM view. GCF is a token-efficient, lossless
key=value text format: when enabled, tool results of at least 200 characters
that parse as a JSON object or array are re-encoded inside a
`[BEGIN GCF generic]` ... `[END GCF]` labelled block, but only when the GCF
output is at least 10 % smaller than the raw JSON (results that save nothing
stay raw). Any encode failure falls back to the raw JSON, so the model always
receives the full information content (FR-007). GUI rendering, the activity
log, memory extraction, hooks, and compaction keep seeing the raw JSON; only
the model-facing copy is re-encoded (FR-005). While GCF is enabled the system
prompt also gains a short reading primer so the model can decode the block
format (FR-006).

```jsonc
{
  // Default off; the whole section is omitted from the saved file while
  // disabled (skip_serializing_if default rule, FR-001).
  "gcf": {
    "enabled": false
  },
  "storage": {
    "retention": { "enabled": false, "message_days": 14 }
  }
}
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `enabled` | bool | `false` | Enable GCF encoding of eligible JSON tool results in the LLM view (FR-004) |

Toggle at runtime with `/gcf on` / `/gcf off` (persists to the loaded config
source), inspect with `/gcf show`, and view usage with `/gcf help` (FR-002,
FR-003). `Alt+G` toggles GCF with the same persist semantics, and a status-bar
indicator in the status bar's `Details` popup (the `GCF` chip: a green check while
GCF is on, a red cross while off) shows the state; clicking the chip runs `/gcf on` or `/gcf off`.

---

### 5.9 Formatters After Edits (`formatter`)

When `formatter.enabled` is `true`, a code formatter runs on each file a
file-writing tool has just written (`codemason-agent/src/formatter.rs`). The
default is off.

```json
{
  "formatter": {
    "enabled": true,
    "formatters": {
      "prettier": { "disabled": true },
      "rustfmt": { "command": ["rustfmt", "--edition", "2024", "$FILE"] },
      "shfmt": { "command": ["shfmt", "-w", "$FILE"], "extensions": [".sh"] }
    }
  }
}
```

| Built-in | Extensions | Command |
|---|---|---|
| `rustfmt` | `.rs` | `rustfmt $FILE` (the edition comes from `rustfmt.toml`) |
| `gofmt` | `.go` | `gofmt -w $FILE` |
| `ruff` | `.py`, `.pyi` | `ruff format $FILE` |
| `prettier` | `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts`, `.json`, `.css`, `.scss`, `.less`, `.html`, `.vue`, `.yaml`, `.yml` | `prettier --write $FILE` |

- **Selection.** The file name's extension picks the formatter, compared
  without regard to case. A `formatters` key that is not a built-in name
  defines a custom formatter (`command` and `extensions` are both required)
  and wins over a built-in for the same extension. A key that is a built-in
  name overrides that built-in's `command` or `extensions`, or removes it with
  `disabled`.
- **When it runs.** After a successful `Write`, `create`, `Edit`,
  `multi_edit`, `apply_patch` or `append_to_file` call (and their aliases), on
  the files named in the tool's result. `patch` reports no paths and is not
  formatted. Formatting runs only on the `local` execution backend.
- **Effect on the result.** When a formatter changes a file, the tool result
  gains a line `[formatter] <name> reformatted <path>; re-read it before
  editing it again.` and the session's read baseline for the file is refreshed
  so the next edit is not rejected as stale.
- **Failure.** A formatter that is not installed is skipped. One that exits
  non-zero or runs longer than 10 seconds is logged at `debug!` and the tool
  call still succeeds; if it rewrote the file before failing, the change is
  reported like any other, with the failure reason appended.
- **Dry runs and locking.** A `dry_run` result names files it did not write and
  is never formatted. The formatter runs while holding the same per-file lock
  the edit tools take, and the read baseline is refreshed only when it still
  described the file as the formatter found it, so a write by another session
  between the tool's write and the formatter stays visible to the stale-file
  check.
- **Stale-file check.** `Edit` and `multi_edit` reject an edit to a file
  modified since the session's read baseline and refresh the baseline so the
  retry starts from the live file. The exception: when every `old_string` for
  that file matches the live content exactly once, byte for byte, the edit
  proceeds against the live content, keeps the external change, and is logged
  with the note `stale bypass: exact unique anchor`.
- **Trust.** The section is honoured only from the user-global config; a
  project overlay's `formatter` section is rejected (section 5.1). The
  formatter runs as a direct subprocess (no shell) in the session's working
  directory, outside the permission system.

## 6. Graphical User Interface (GUI)

The frontend is the `codemason-gui` crate: an egui window (eframe) over the
frontend-neutral `codemason-app-core` crate, which owns `App` state, key
handling, slash commands and the event handlers. Plain `cdmn` opens the GUI
(`--gui` is accepted as a no-op); with no `DISPLAY` or `WAYLAND_DISPLAY` on
Linux or the BSDs it exits with a message pointing at `cdmn run`. The headless
modes (`cdmn run`, `serve`, ACP) are unchanged, and `--no-tui` keeps the plain
stdin/stdout mode. The window opens maximized the first time and then restores
its size, position and maximized state (`gui-window.json`); the dock layout is
persisted in `gui-layout.json` and shortcut overrides in `gui-keys.json`, all in
the codemason config directory. A GPU **device error drops the frame** instead
of taking the window down: wgpu's default uncaught-error handler panics, so
`gpu::install_error_handler` installs codemason's own handler from the `eframe`
creation context before the first frame, logging an out-of-memory acquire as
`GPU ran out of memory - the frame was dropped and the window will retry on the
next repaint` and any other device error with the error itself, while the window
keeps running. The reports are throttled to one per second and the suppressed
count is carried into the next line that prints, so a device failing every frame
does not turn the log into the fault; `OutOfMemory` is reported apart from the
other kinds because it is the one a reader can act on (close the heavy job,
lower the zoom) rather than a bug to report.

Dialogs follow one Material layout: headline,
body, any error (`material::dialog::dialog_error`, Body Medium in the `error`
role), the action row (confirming action rightmost), then the key hint. In a
two-option confirmation the filled button is the one `Enter` picks, so the
emphasis follows app-core's cursor rather than always marking the confirming
answer. The font stack bundles Roboto Flex Regular and
Medium (static wght 400 and 500 instances, the Material Design 3 typeface) for
proportional text and its bold weight (SIL Open Font License 1.1,
`crates/codemason-gui/assets/fonts/RobotoFlex-LICENSE.txt`), Inter Regular and
SemiBold right after them for the Greek, Cyrillic and symbol glyphs Roboto Flex
lacks (SIL Open Font License 1.1,
`crates/codemason-gui/assets/fonts/Inter-LICENSE.txt`) and Hack Bold for bold
code (MIT and Bitstream Vera licences,
`crates/codemason-gui/assets/fonts/Hack-LICENSE.txt`). The Material Symbols
Rounded icon font (`crates/codemason-gui/assets/fonts/MaterialSymbolsRounded.ttf`,
a static FILL 0 / wght 400 / opsz 24 instance subset to the icons below, Apache
License 2.0, `crates/codemason-gui/assets/fonts/MaterialSymbols-LICENSE.txt`,
which also records the command that rebuilds the subset) sits alone in the
`codemason-icons` family, so its private-use code points never stand in for
text. `icons::Icon` names the icons the window draws (read, edit, command,
search, agent, check, cross, warning, info, the two chevrons and copy, plus
provider's `cloud` and resume's `play_arrow` for the ribbon's Agent tab,
`movie` for its **Wrap it** entry, `call_merge` - two streams joining into
one - for its **Merge it** entry, and `database` for the Home tab's
**CodeIndex** entry), each with an ASCII stand-in
`icons::icon_label` draws when the stack lacks the font. An activity row starts
with the icon of its main kind of work (edit,
then command, search, read, other tool), and a finished tool call's `* ` or
`[x] ` marker is drawn as a check (`state.success`) or cross (`state.error`)
icon beside its lines.

**Themes.** Every colour in the window comes from a theme: a set of semantic
tokens (`ThemeTokens` in `crates/codemason-app-core/src/theme_tokens.rs`, no
egui types) covering `text.{base,muted,subtle}`,
`bg.{base,raised1,raised2,overlay}`, `border.{base,focus}`, `accent`,
`state.{success,warning,error,info}`, `diff.*`, `syntax.*`, `markdown.*` and
eight `categorical` colours. app-core styles text with semantic `ThemeColor`
roles (`Heading`, `DiffAdded`, `Subtle`, ...); the GUI's `Palette` maps a role
to the theme's colour and builds the egui `Visuals` from the same tokens. The
ANSI `ThemeColor` names resolve to the theme colour of the same meaning (red is
`state.error`), so no pane draws a fixed hue. `scripts/check-theme-literals.sh`
(in CI) fails on a literal colour or an ANSI name outside
`crates/codemason-gui/src/palette.rs` and
`crates/codemason-app-core/src/styled.rs`.

Themes are JSON in the token shape. Seven are built in
(`crates/codemason-app-core/themes/`): `codemason-dark`, `codemason-light`,
`high-contrast`, and ports of Catppuccin Mocha, Gruvbox dark, Nord and Tokyo
Night (MIT-licensed palettes, credited in each file). User themes load at
startup from `~/.config/codemason/themes/*.json`, then the project's
`.codemason/themes/*.json`; a later theme of the same name wins. A file that
does not parse or exceeds 64 KiB is skipped, and a loaded theme whose text is
below WCAG contrast (4.5:1 for `text.base` and `text.muted` on `bg.base`, 3:1
for `text.subtle`, `accent` and the state colours) is used; both are reported
as warnings in the Log pane. The selection is `system` (the default, following
the operating system between `codemason-dark` and `codemason-light`; no
reported preference counts as dark) or a named theme, and changing it restyles
the window on the next frame. Each theme row of the `/theme` picker except
`system` has an edit button, and `e` is its keyboard equivalent
(`App::handle_theme_picker_key` opens the editor on the highlighted row),
which opens the theme editor (`App::theme_editor`,
`crates/codemason-app-core/src/app/theme_editor.rs`, drawn by
`crates/codemason-gui/src/dialogs/theme_editor.rs`): every colour by its
dotted key (`ThemeTokens::colours`, Material roles included) with a swatch and
a hex field, a live preview of the edited theme and its contrast warnings.
Save writes the theme (`save_theme`, atomic) back to the file it was loaded
from, or, for a built-in theme, to `~/.config/codemason/themes/<name>.json`,
which replaces the built-in from then on; Reset to default (built-in themes
only) deletes that file when it is in the user themes directory (never a
project file) and reloads the catalog, naming any file that still replaces the
theme; Cancel edit drops the edit, and so does Esc (with unsaved edits, the
first Esc only warns). Spacing, corner radii and text sizes come from
the scales in `crates/codemason-gui/src/metrics.rs` (spacing 4/8/12/16/24,
radii 4/6/10, text 12/14/16/20).

**Transcript.** The Messages pane draws each message as blocks
(`TranscriptBlock` in `crates/codemason-app-core/src/message_blocks.rs`,
built by `message_to_blocks`): the assistant's text as Markdown, with each
top-level fenced code block split out as a `Code` block (a code block inside a
list or quote stays in its Markdown; an unclosed fence runs to the end), the
user's text as typed (`Plain`), tool calls and agent notices as the styled
lines `message_lines::part_lines` renders for them, reasoning (`Thinking`) and
images. Every block's text passes through `sanitize_terminal`. A user text
starting `Auto-fix: ` (`AUTOFIX_PROMPT_PREFIX`) whose first line is a single
line and which has a non-empty remainder after its first blank line is instead
one `Autofix` block (`split_autofix_prompt` splits it): that is the wake-up
prompt the Auto-fix watcher sends the session, and the GUI draws it as one
click-only row holding the prompt's first line, cut at the row's edge, with a
`ChevronRight` / `ChevronDown` chevron at the row's end; opening it shows the
rest of the prompt - the guard rail, the request's title and branch, the
quoted details and the ask - as plain wrapped text. A
headline carrying a newline is not the prompt's single-line headline, so such a
text (a user's own message, or a prompt quoting a forge title with a line break
in it) stays `Plain` and fully visible rather than hiding its continuation in a
truncated header. The row starts collapsed (wake-ups arrive repeatedly and the
transcript has to stay scannable), its AccessKit name is the whole headline even
when the drawn text is truncated, its `expanded` state is published, and the
global "collapse all expanded blocks" control closes it like any other
disclosure. Its `plain_text` is still the whole prompt, so copying it loses
nothing: the split returns both halves verbatim, whitespace included, so
`headline + "\n\n" + details` writes the prompt back. The GUI draws
Markdown with `egui_commonmark` 0.26 (headings, lists, tables, block quotes,
links that open in the browser), a user turn as a raised card with a `You`
chip, a compaction summary as a card with a `Compaction` chip, and an
assistant turn with a 2-point accent rule down its left edge. A `Code` block is
a card with the fence's language (or `code`) and click-only `Copy`, `Wrap`
(long lines scroll sideways until it is on; kept per block) and `Insert` (puts
the code at the end of the prompt on a line of its own) buttons; the code is
highlighted by `crates/codemason-app-core/src/syntax_highlight.rs`
(`tree-sitter-highlight` over the Rust, Python, JavaScript/JSX, TypeScript/TSX,
Go, C, C++, Java, Bash and JSON grammars, chosen by the fence's language or a
common alias; code over 64 KiB or in another language is drawn plain) in the
theme's `syntax.*` colours. Attached images are thumbnails of at most 160
points that open full size in an `Image` view (Close or a click outside closes
it; Esc is left to the session); an image that cannot be loaded is named
instead. The reply still streaming ends with an accent caret. Tool calls and
reasoning are grouped by `activity::group_activity` according to
`App::transcript_prefs.verbosity`: at `low` (the default) each maximal run of
`Tool` and `Thinking` blocks becomes one `Activity` block, at `medium` only
runs of reasoning do, at `high` nothing is folded; changing the verbosity
regroups every message. An activity row is a click-only disclosure button
(AccessKit `expanded` state) labelled with `ActivitySummary::label` (the
counts of reads, edits, commands, searches, other tools and thoughts in that
order, then the failures, then the run time from one second: "Read 4 files,
edited 2 files, ran 1 command (12 s)"; tools are categorised by their
canonical name), followed by a `Running` progress indicator while a call runs
and the failure count in `state.error`; opened, it lists each call's lines and
thinking. A tool block keeps its header and at most 20 result lines
(`RESULT_PREVIEW_MAX_LINES`) plus "... N more lines"; a `think` call is the
one exception, because its lines after the header are the thought the
`more...` control opens in full - `message_blocks::part_block` leaves a
`think` call's lines uncut, so the cap cannot put part of the thought out of
that control's reach. Reasoning follows
`transcript_prefs.thinking`: `collapsed` shows a `Thinking` disclosure, `expanded`
shows it in full, `hidden` omits it. Each `Thinking` row
shows the thought's line count at its right. A collapsed thought always shows
its first 5 lines (`THINKING_PREVIEW_LINES`) in place, whatever its length; a
longer one ends in a `more...` (`THINKING_MORE_LABEL`) control that opens the
whole thought in place, so a thought of up to 5 lines is never cut short. The
collapsed `Thinking` row starts open for such a thought and closed for a
longer one, whose preview therefore starts closed; opening either row shows
every line. Collapsing a row again (on the row itself, or through
`messages::collapse_all`) returns the block to the 5-line preview. The same
applies to a `think` tool call's thought (its
header line stays) and to an activity group that holds only reasoning, which
is drawn as its thinking blocks with no row of its own. Whether a row is open is kept per block
(`messages::block_id`, from the message id and block index) and survives
streaming and scrolling. Two dense icon buttons sit at the prompt's left end.
The first (`messages::scroll_to_bottom`, labelled "Scroll to the bottom of the
transcript") moves the transcript to its end so its last line sits at the
bottom of the pane and stays there as more arrives: the button holds no
`MessagesView`, so it records the request in the context and the next
`MessagesView::show_messages` takes it (the prompt is drawn after the
transcript, so the jump lands one frame later). The second
(`messages::collapse_all`, labelled "Collapse all expanded blocks") closes
every open row in one action: each row keeps its open choice with the collapse
epoch it was settled in, so bumping the epoch closes the rows already on
screen and every row off screen too (their flag is read when they are next
laid out), while a row first drawn after the collapse still opens by default
(the `Thinking` row of a reply that starts streaming later). A completed
`Edit`, `multi_edit`, `Write` or `create` call
is followed by one `Diff` block per file (`diff_view::diffs_from_tool_input`:
`Edit`/`multi_edit` diff `old_string` against `new_string`, so their line
numbers count from that snippet; `Write`/`create` add every line of `content`
and are marked `whole_file`, shown as "replaces the whole file; earlier
contents not shown" instead of a removed count), folded into the activity row
at `low`. A call run with `dry_run: true` changed nothing and gets no `Diff`
block. `diff_view::file_diff`
builds unified hunks with three lines of context, old and new line numbers and
the added/removed counts, and stops after 2,000 lines (`truncated`). The
transcript draws a diff as a card with the path, `+added -removed`, and its
hunks up to 10 lines in all (`INLINE_MAX_LINES`) on
`diff.added_bg`/`diff.removed_bg` rows with `diff.line_number` gutters; its
horizontal scroll bar is solid, on a row of its own under the lines. Each diff
card is drawn in its own egui id scope (`messages::diff_ui` takes the block's
`egui::Id` and wraps the card in `ui.push_id`), because two diff blocks of the
same path in one message - a `multi_edit`, or two `Edit` calls to one file -
otherwise collide on the id the card salts its scroll area with and egui paints
its ID-clash warning (`First use of ScrollArea ID ...` / `Second use of ...`)
over the transcript. A longer
diff ends in a `[n] more lines...` banner with an `Open diff` button, which
opens the diff overlay (`dialogs::diff_view`, a modal 85% of the window) on the
message's diffs with the clicked one selected. The overlay draws the Diff pane's
own view (`diff::diff_view_ui`), whose `Close diff` button sits at its top
right; it, Esc or a click outside closes the overlay, no other key or menu
command reaches the session behind it, and while it is open the pane's
keys below act on it. The `Diff` dock pane (`PaneId::Diff`, in the right tab
group, shown while `App::diff_pane.shown`) shows the same files. The pane shows one file, unified or split (`Old` and
`New` columns per hunk, removed runs beside the added runs that follow them).
Its header is one line whatever the path's length: the path (truncated with an
ellipsis, with its whole text on hover), the `+added -removed` counts as one
layout job (so a right-to-left header cannot swap them), and a `Close diff`
icon button at its right that clears `App::diff_pane.shown` (the dock tab's own
Close does the same, as it does for every closable pane). Under it is one row
of 32-point icon buttons, which fits the pane's ~270 points where six text
buttons wrapped onto two rows: previous and next file, previous and next hunk,
`Split` and `Reviewed`, the two groups separated by a rule, each naming its key
in its hover text. A step button with nothing that way is disabled
(`Previous hunk ([): none that way` on hover) instead of being live and doing
nothing, and a readout at the row's right end says `hunk 2/4  file 1/2`, each
part left out when there is nothing to count against. A pane with no file shows
`No diff open` in its header and the sentence saying what to click on a line of
its own, where it wraps inside the pane. There is no key legend line: the keys
are in the buttons' hover text.
While it holds the keyboard focus (any press inside it) `]`/`[`, `n`/`p`, `v`
and `m` do the same and are taken out of the input, so they neither type nor
reach the App. A reviewed file is collapsed to a note; a mark is for one
change (`FileDiff::identity`, its path and lines), so a later change to the
same path is not reviewed, and the marks survive closing and reopening the
pane. A `PermissionRequested` event raised for a tool call
carries that call (`tool_call`: id, name and the input it will run with, after
any `pre_tool_use` hook; `dispatch_tool_with_permissions` sets it through
`check_permission_for_call`, a task-local around its permission checks, and the
SSE payload leaves it out). The App keeps it in the queued request's metadata
and `tool_call_id`, and the permission card previews exactly that input
(`permission_preview::permission_preview`): an edit as every hunk of each file
it will change, drawn in the card (which scrolls) since the Diff pane would
sit behind it; a `Write` or `create` of an existing file (up to 1 MiB) diffed
against its current contents; a `Bash` call as its full command under
`Command:`. A request without a call shows its text under `Details:` as
before. All transcript
text is selectable; right-clicking the transcript opens a menu with `Copy`
(egui's text selection; a press on text places an empty selection, so it is
enabled there and copies nothing), `Copy as Markdown` and `Quote in reply`
(`> `-prefixed lines after the draft) for the message under the pointer. Each
message's widgets are children of the transcript's `Log` node in the
accessibility tree. The transcript stays virtualised: an unmeasured message's
height is estimated from its blocks' rows (exact for plain one-paragraph
messages) and corrected when it is drawn.

Keyboard shortcuts for the window are craft-keymap commands built from
app-core's action catalog (`shortcuts::action_catalog`; `ActionSpec` holds a
dotted id, a title, default chords for Linux/Windows and macOS, and the terminal
key press that runs it, if any). The actions and their default keys
(Linux/Windows | macOS): `panel.log` (`Alt+L` | `Cmd+Shift+L`),
`panel.tasks` (`Alt+I` |
`Cmd+Shift+I`), `panel.memory` (`Alt+M` | `Cmd+Shift+M`), `panel.context`
(`Alt+C` | `Cmd+Shift+C`), `panel.autofix` (`Alt+X` | `Cmd+Shift+X`),
`panel.sessions` (`Alt+S` | `Cmd+Shift+S`),
`queue.menu` (`Alt+Q` | `Cmd+Alt+Q`), `mode.autopilot`
(`Alt+O` | `Cmd+Shift+O`), `mode.yolo` (`Alt+Y` | `Cmd+Shift+Y`),
`mode.edit_log` (`Alt+E` | `Cmd+Shift+E`), `mode.gcf` (`Alt+G` |
`Cmd+Shift+G`), `attach.image` (`Alt+V` | `Cmd+Shift+V`), `session.new`
(`Ctrl+N` | `Cmd+N`), `teammate.next` (`Alt+Down` | `Cmd+Alt+Down`),
`teammate.prev` (`Alt+Up` | `Cmd+Alt+Up`), `app.quit` (`Ctrl+D` | `Cmd+Q`),
`view.transcript` (`Alt+1` | `Cmd+1`), `view.workflow` (`Alt+2` | `Cmd+2`),
`view.session_map` (no default chord),
`palette.show` (`Ctrl+P` | `Cmd+P`), `model.cycle_recent` (`F2`),
`picker.model`, `picker.agent`, `picker.session`, `session.undo`,
`session.redo`, `prompt.editor` and `help.shortcuts` (no default chord; all
but the first and last have leader keys, below). An action with a terminal key press runs as
that press through `App::handle_key`, so the GUI and the terminal handler
cannot drift; one without is queued by the router (`KeyRouter::take_actions`)
and run by `App::run_action` or the shell. `gui-keys.json` maps action ids to
key lists (craft-keymap `Overrides`); `keys::load_keymap` returns the keymap
and its warnings, which go to the Log pane at startup: an unreadable or
invalid file (defaults are used), an unknown action id, a key that does not
parse or is reserved (each entry ignored), and a user binding that takes a
chord another action holds by default (the default is removed so the user's
binding runs; the warning names both ids). An action moved off its default
chord no longer runs on that chord: the router drops the raw press that
app-core would still map to it. Every other key is forwarded to
`App::handle_key`; an Alt+character chord with no binding is ignored and never
typed, `Esc` stops a running agent only when typed into the focused prompt or
chosen as the **Stop** command (`App::esc_stops_turn`; an Esc pressed elsewhere
or sent by a dialog to close itself leaves the turn running; the stop-agent
duty was removed from `Alt+X`, which is now the Auto-fix panel's), and `Tab`
completes the slash-command menu.

**Enter in the slash-command menu** (`input::slash_menu_key`) acts on the
*highlighted* row, never on the typed text alone: Enter completes that command
into the prompt as `/<trigger> ` with the cursor after the space, so arguments
can follow, and runs the typed text only when the highlight *is* the command
the text spells out. Both halves of that one rule are needed. A half-typed
`/he` therefore never runs whatever happened to be highlighted, and a
highlight the user moved off the command they typed is what Enter completes
instead of running it - typing `/clear` with the selection on `/memory` (whose
description also contains "clear") completes `/memory `, and clearing the
session history takes a second Enter on the completed text. Arguments are not
part of the comparison: a space closes the menu, so the Enter that follows one
reaches the submit path with them.

**Command palette.** `palette.show` opens `App::palette`
(`crates/codemason-app-core/src/palette.rs`), which lists every catalog action
(`action:<id>`, with its key), every slash command (`slash:<trigger>`), every
theme (`theme:<name>`), every cycleable agent (`agent:<name>`) and every
session in the sidebar (`session:<id>`, hinted with its project). The rows are
the entries ranked against the query by `fuzzy::fuzzy_rank` on their title (a
case-insensitive subsequence match scoring each matched character, more at a
word start and after the previous match; equal scores keep catalog order), at
most 50. app-core owns the palette's keys: Up/Down move the highlight, Enter
runs the highlighted row and closes, Esc closes. Running a row: an action runs
as its terminal key press or through `App::run_action`, else the frontend runs
it (`App::take_frontend_action`); a slash command that takes arguments
(`get_parameter_hint`) is put in the prompt as `/<trigger> `, one that does not
runs; a theme is selected; an agent runs `/agent <name>`; a session is switched
to. A slash command or agent row is queued for the next turn boundary while a
turn runs, as a typed command is, and the user's draft in the prompt is kept.
`/quit`, `/exit`, `/cancel` and `/drift off` are the exception on every surface:
they run at once mid-turn (`App::run_or_queue_slash_command`,
`slash_runs_mid_turn`). Other `/drift` commands queue like most commands.
`/quit` and `/exit` do not stop the app themselves: both, and the File tab's
`Quit` (`UiCommand::Quit`), `Ctrl+D` after `Ctrl+C`, and a window close while a
turn runs, arm one confirmation dialog (`App::request_quit`) that names the
number of open sessions and how many of them are running a turn
(`App::quit_confirmation_counts`). `Quit` stops the app (`App::quit`), `Cancel`
or `Esc` leaves every session and turn untouched, and the dialog opens with
`Cancel` selected so a stray `Enter` quits nothing. Workflows with unsaved changes
are asked about before it (6.1f, 19H.8).
The same draft rule covers every other surface that runs a slash command
without the user typing it, through one helper
(`shell::run_slash_keeping_draft`): it saves the draft, its cursor and the
slash menu, runs the command, and restores all three when the command left the
prompt empty, so a command that writes the prompt itself keeps what it wrote.
That path is now only for text a dialog produces (a prompt template's body);
a window command does not travel as `/<command>` text at all.

**Window commands run the backend, not a command line.** A ribbon button, a
quick access button in the title strip, a native menu command and a status-bar
service chip each name one `UiCommand` (`codemason_app_core::app`) and call
`App::run_ui_command`, which calls the same backend method the `/command`
handler calls - `slash_clip`, `slash_provider`, `slash_agent`,
`open_plugin_store_category`, `open_connector_catalogue` and so on - then arms the status auto-expiry, as a typed command does. Nothing
is parsed and nothing is queued, so a click takes effect at once even while a
turn runs and cannot land in the prompt or the input history (UI-01). This
applies to `/undo`, `/redo`, `/clip`, `/compact`, `/session new`,
`/session list`, `/quit`, `/provider`, `/model`, `/agent`, `/loop`,
`/resume`, `/plugins claude`, `/connectors claude`, `/mcp discover`, `/theme`,
`/cost`, `/stats`, `/doctor`, `/help` and the six service toggles
(`/gcf`, `/codeindex`, `/alog`, `/editlog`, `/autopilot`,
`/yolo`). Five of the toggles run their `/command on|off` arm itself, so a
click reports exactly what the typed command reports. A command that needs data a click cannot carry asks for it in its
own dialog first and hands the answer to a method as a value instead:
`App::start_swarm` for the Swarm dialog's goal, `App::apply_template` for the
Template dialog's name, arguments and rendered text, and `App::add_project`
for the folder a native Open-project dialog returns - so a folder name with
spaces, quotes or a leading `--` is the folder it names. A dialog that must
await the runtime (removing an installed connector) queues a
`dialogs::DialogRequest` the shell runs after drawing, again through the App
method (`App::connector_catalogue_uninstall`) rather than a command line.
Typing a command still goes through the parser, because a typed command *is*
text.

**Each ribbon entry is dispatched in exactly one place.** `shell::run_ribbon_action`
matches a `MenuAction` once. The nine entries that need no runtime - **About**,
**Websearch**, **Reviews**, **Swarm**, **Wrap it**, **Cleanup**, **Spec Create**,
**Spec Implement** and **Template** -
open their dialog from egui memory and return; `Key`, `Command` and `SpecList`
take the runtime from `Shell::runtime()` and report a missing one at `debug`, so
a shell built without attached sources still opens every dialog. The rule is
covered rather than described: `test_ribbon`'s
`test_every_ribbon_dialog_entry_opens_without_sources` drives all nine entries on
a Shell built without `with_sources` and asserts each dialog opened, so moving
one dispatch behind the runtime gate fails the test by name. Two matches are not
an option here: an early match that returned for the dialogs left the second,
exhaustive match's dialog arms unreachable, and deleting them alone stops that
match being exhaustive (`E0004`).

Keyless actions (the palette, the pickers) do not run while a modal dialog has
the keyboard, and Enter or an arrow typed in the same frame as query text runs
after the query is updated (`dialogs::palette::prepare`). The GUI dialog (`dialogs::palette`) draws a focused search field that edits
the query in place and the rows with their hint and, for an action, the key the
keymap binds it to now (`KeyRouter::action_keys`); a click highlights a row, a
double click runs it.

**Agent and session pickers.** `picker.agent` and `picker.session` open the
palette scoped to one kind of entry (`PaletteState::scope`, a `PaletteScope`):
only `agent:` or only `session:` rows, with the same fuzzy ranking and keys,
under the title "Choose agent" or "Choose session". A bare `/agent` still opens
the provider-setup agent list.

**Model favourites and recent models.** In the model picker (`SelectModel`),
`Ctrl+F` toggles the highlighted model as a favourite; favourites are listed
first (`App::sort_favorites_first`, applied by `models_for_provider` and
`picker_entries_from_models`) and the GUI marks them with `*`. Choosing a model
in the picker records it in the recent list, newest first, distinct, at most 5
(`RECENT_MODELS_MAX`). `model.cycle_recent` (`F2`) switches to the recent model
after the current one, wrapping, without reordering the list, skipping a model
whose provider is no longer configured or no longer lists it
(`App::cycle_recent_model`). Both lists are JSON in the storage settings
(`favorite_models`, an array of `provider/id`; `recent_models`, an array of
`RecentModel`), beside `selected_model`. The GUI model picker's filter is a
fuzzy match on the name or id (`fuzzy::fuzzy_score`), best match first. The GUI
draws each row as a Material three-line list item - the model's name and id, a
supporting line with its context window and cost tier, and its capabilities
(`Text`, every model, then `Vision`, `Tools`, `Reasoning` where it has them) as
Material badges - from the same `ModelPickerEntry` fields, so every selector
that lists models (`SelectModel` and `SelectRouterModel`) shows the same facts.

**`@` file browser.** Typing `@` opens the file browser on that keystroke
(`App::file_menu`, refreshed by `App::update_file_menu`): the mention span is
recorded with an empty token, so the picker is populated before the next
character is typed. It is rooted at the project (`App::cwd_path`) and lists
that one folder level - the rows are the directory's own entries plus, inside
a folder, its `../` and the `<back to fuzzy>` row (`app::BACK_TO_FUZZY`) that
returns to searching the whole tree. A folder row is opened with `Tab` or
`Enter` and shows its own contents; a file row is accepted and written into
the prompt as `@path`. At the root the browser is not "inside" anything
(`FileMenuState::current_dir` is `None` there), so a query typed at the top
fuzzy-matches the project index as before and a file several folders down is
still found; inside a folder the same query filters that folder. A row is
spelled with `/` on every OS (`app::models::slash_path`, shared by the folder
listing and the fuzzy branch), even though the project index keeps native
separators because the resolver joins its entries onto the working directory,
so a row and the `@path` mention it writes read identically. An empty
listing still opens the browser (only a folder that no longer exists closes
it), so an empty project - or one holding only hidden entries - draws the
picker's empty state and `Ctrl+\` can reveal what it is not showing. `Ctrl+\`
toggles hidden files, `Esc` closes the browser, and a `#` after the path
closes it so a line range can be typed (see below). The GUI draws it as a
Material menu surface of roomy list options, each row leading with a folder,
file or search icon (`material::list::dense_icon_option`; the icon is
decorative and the path stays the row's accessible name), at most half the
prompt's width (`MENTION_WIDTH_FACTOR`). The `@` browser and the `/` command
table share one height rule: at least half the room above the prompt
(`COMPLETION_MIN_ROOM_FRACTION`) or eight rows (`COMPLETION_MAX_ROWS`),
whichever is taller, shrinking only when the matches fit in less and never
taller than that room, so a bare `/` fills half the transcript instead of a
short list that reads as missing commands. The rows are virtualised with `ScrollArea::show_rows`,
so a folder of thousands of entries lays out only the rows in view rather than
a widget and an accessibility node for each; the highlighted row is scrolled
into view by an exact `vertical_scroll_offset` whenever the highlight moves or
the listing under it changes (a filter, an opened folder, or a reopened popup,
tracked by `CompletionMarker`: the row identity hash plus the index, cleared
when the popup closes), so a wheel scroll of one listing never leaves the next
one's highlighted row off screen.

**Line-range mentions.** A file mention may name lines: `@src/a.rs#20-45`
(lines 20 to 45, 1-based, inclusive) or `@src/a.rs#20` (one line)
(`reference::parse_mention`, `FileMention`). `parse_refs` splits a valid range
off a non-URL reference into `ParsedRef::range`; an invalid suffix (`#45-20`,
`#0`, not numeric) stays part of the path, and a URL keeps its `#` fragment.
The resolver includes only those lines, under their own numbers, clamped to
the file's length (for a PDF, lines of the extracted text, before the size
cap), and tags the block `<file path=".." lines="20-45">`. The
`@` file menu closes once a `#` follows the path, so Enter sends the mention
rather than replacing it.

**Quoted references.** A mention may be quoted, `@"my notes/todo list.md"`,
which is how a path holding a space stays one token: `parse_refs` reads to the
closing quote (`\"` inside it is a literal quote, `\\` a literal backslash) and
the quotes are not part of the path (`ParsedRef::raw` is the inner text). The
quotes are optional, so `@src/a.rs` is unchanged, and a `#from-to` range still
applies inside them (`@"a b.rs#20-45"`). An unclosed quote is not a quoted
reference: it is read as the ordinary token the user typed, so a lone `@"` does
not swallow the rest of the prompt. Because app-core writes a mention in that
same quoted form when it puts a path in the prompt, an attach of a file whose
name holds a space is read back as one reference rather than a path cut at the
space.

**External editor.** `/editor` and the action `prompt.editor` (leader `e`)
edit the prompt in `$VISUAL`, else `$EDITOR`
(`external_editor::edit_prompt_file`): the prompt is written to a
temporary file, the editor command runs through the shell with the file as
its last argument, and the saved text (less one trailing newline) replaces the
prompt of the session it was started in, focused or not. If that session was
closed, the file stays and the log names its path. App-core locks the
prompt of that session meanwhile (`App::begin_external_edit` /
`finish_external_edit_of_file`, `external_editor_open`): no key edits or submits it, Esc still stops a running
agent, and dialogs keep their keys. A draft in the prompt survives `/editor`
run from the palette or the queue; a failure or a missing editor
is reported in the status line and keeps the prompt. `/editor` asks the
frontend (`prompt.editor` frontend action); the GUI runs the editor on a
worker thread (`external_edit::ExternalEdit`) so the window keeps drawing.

**Leader key.** The `leader` config key (default `Ctrl+G`; `"none"` turns it
off) and `leader_timeout_ms` (default 2000) set a key that starts a two-key
sequence (`shortcuts::LeaderSettings`, recorded by the binary from the loaded
configuration). The key router takes the leader and the next key press out of
the input (neither types, and neither reaches the App): the second key runs the
action bound to it, or nothing when none is; a wait longer than the timeout
ends with no action, and a modal dialog cancels the wait. Default sequences
come from each catalog action's `leader_key`: `m` choose model
(`picker.model`), `a` choose agent (`picker.agent`), `s` choose session
(`picker.session`), `e` edit the prompt externally (`prompt.editor`), `u` undo
the last turn
(`session.undo`), `r` redo (`session.redo`) and `b` the Sessions panel
(`panel.sessions`). In `gui-keys.json` a text `"<leader> x"` binds `x` after
the leader to that action (`keys::load_leader_bindings`; an unknown id or more
than one key after `<leader>` is a warning); those texts are kept out of
craft-keymap's overrides. After the leader has waited 400 ms the which-key
popup (`dialogs::which_key`, "Leader keys") lists every key bound after it with
its action's title. Ctrl+X keeps cutting the prompt's selection and, without
one, cancelling a running agent.

### 6.1 GUI Layout

The GUI is a set of dockable panes (Transcript, Workflow, Session map, Prompt, Sessions,
Log, Tasks, Memory, Context, Auto-fix, Queue, Diff): drag a tab to move or
float a pane; the layout persists. Closing a floating pane window docks what is in it
where it was (`dock::dock_floating`). Eight of them can have a window of their own
(6.1d), and so can a session (6.1e) and a workflow (6.1f). The panels below are
those panes and the modal dialogs:

| Panel | Purpose |
|-------|---------|
| Transcript (`Alt+1`) | A tab beside Workflow (19H.7), above the prompt; it cannot be closed or moved. While it is covered and an agent waits for an answer in it, its title says `(answer needed)`. Conversation stream rendered as Markdown (headings, lists, tables, block quotes, links, inline images) with syntax-highlighted code. Slash-command output is stored as **Markdown source** and laid out by the viewer, so a report written as a `|`-table draws as a real table (`App::prepare_transcript_text` keeps a `From: /` reply verbatim instead of running it through the html2text pass, which would bake the columns into fixed-width padding before any viewer saw them). A session with no messages shows an empty state instead: the product name, the version, three starter actions that fill the prompt, and one tip (`panels/empty_state.rs`) |
| Log | Step-numbered tool calls with pretty-printed JSON |
| Context (`Alt+C`) | A pinned tab in the sessions sidebar's tab group (not closable, floatable or movable within the main window, but it can have a window of its own, 6.1d; `App::show_context_panel` tracks whether it is in front, and `Alt+C` or a click on the tab brings it there without hiding other panes; it is shown while the sidebar is, or while `Alt+C` has it in front, so hiding the sidebar still collapses the left column). What the next request sends to the model: a header with the share of the window used and `used / window`, one stacked bar with a segment per partition, the tokens sent on the last turn, one row per non-overlapping partition (history with its message count, system prompt, skills, memory, instruction files, built-in tools, MCP tools, tool metadata) with its colour, token estimate and share of the window, the free space and the bytes streamed to and from the model. The history partition is the stored history the agent loads (not the
frontend's in-memory transcript, which keeps what a compaction replaced), costed
as the request carries it: tool results as their text cut to the agent's
tool-result budget (`session::history::tool_result_bytes_for_llm`), and
reasoning only when the provider's wire profile replays it (`echo_reasoning`). A row opens to list its items largest first (`ContextPartitionSnapshot::items`: each tool, MCP tools as `server: tool`, each skill, memory entry and the loaded instruction file, and the history by role with tool calls and results apart). In lazy tool loading mode the tool lists hold every tool the session can advertise, each marked `sent` (advertised: base or loaded) or `deferred` (behind `load_tools`), and the two tool row labels count the sent tools against the listed total (`Built-in tools (12 sent of 140)`), while the partition's token estimate still counts the advertised definitions only. Tool lists are grouped by the tool's bundle (permission family, `core`, `mcp:<server>` or `plugin:<id>`) under a `<group> - <n> tools` heading, with tools sorted by name inside each group and the groups in `/tools list` section order. Display-only: `codemason_app_core::context_items` builds the items, `codemason_app_core::context_panel::context_view` the view model, and `crates/codemason-gui/src/panels/context.rs` draws it; percentages read `unknown` when the provider advertises no context window. A layout saved before the tab was pinned has it moved beside Sessions on load (`dock::pin_context_tab`) |
| Status bar | One row (it wraps only when the window is too narrow, in the width left of the interface controls at the right, which keep their places). In the bar: the Auto-fix summary, the `/research` web-phase countdown, compaction state, provider health dot, model, thinking level, agent, and the share of the context window the last request used. The turn's progress line - a spinner while the focused session's turn is running, then the status text, or `Ready` - is not in the bar: it sits at the right end of the ribbon's tab strip, left of the collapse chevron, and is drawn by `panels::status_bar::status_line_ui` under the accessible name `Status`; the ribbon sizes its slot from `status_line_width` up to 40% of the strip and shortens a longer line with an ellipsis. The line reports state, not change: a session switch, fork, archive, rename, pin or delete, a `/name`, a resume, an agent, model, theme or backend switch, and the like do not announce themselves there (each is reported in the transcript, the log, the sidebar or the window title), while refusals and failures stay, with a `[warn]` prefix where they had none. A `[warn]` line never expires, so the action that resolves the failure clears its own warning again (`App::clear_resolved_status`): a backend switch, a theme switch, or a theme-editor save or reset that succeeds on retry returns the line to `Ready` instead of leaving a resolved failure described on screen, and only while the line is still that exact warning - any other message that replaced it belongs to a different action and is left alone. That includes a reset that found another file still replacing the theme: when the user removes it, the reset that now finds nothing replacing the theme clears the line. The theme editor's `press Esc again to discard` prompt is cleared with the editor it describes, by the second Esc and by the save that keeps the edit. The progress line describes one session's turn, so a focus change recomputes it for the session it opens (`App::refresh_progress_status`) - `Ready` when that session is idle - rather than carrying the previous session's `running: <tool>` over, and it replaces only a progress line, never a notice or a warning. Shown only while they apply: the quota from 80%, a non-default execution backend, the `AUTO` chip with its countdown, `BUSY:cdx-idx` / `BUSY:cdx-graph`, and the `N need you` badge. A `Details` button opens a popup with the version, project directory, branch, last prompt, backend, quota, and one chip per service (`GCF`, `CDX`, `LAZY`, `LOG`, `EDIT`, `AUTO`, `YOLO`). Every service indicator, in the bar and in the popup, is a dense (20 pt) Material status chip: a green check (filled) while the service is on and a red cross (outlined) while it is off; `AUTO` and `YOLO` use the caution tone (`error_container`). Clicking a chip in the summary or the popup runs the service's own toggle as the `UiCommand` its `/<command> on` or `off` reaches (`/gcf`, `/codeindex`, `/tools lazy`, `/alog`, `/editlog`, `/autopilot`, `/yolo`) through `App::run_ui_command`, so it persists like the slash command without being queued behind a running turn, keeps the prompt's draft, and leaves the popup open so several services can be flipped in one visit; the tooltip still names the equivalent typed command (`Service::command_label`), and the chips never take the keyboard focus, so Enter stays with the prompt. The bar is always one chip high. The right end holds the interface controls, laid out right to left: the interface-scale slider (`Zoom`, 10%-200%, bound to egui's zoom factor; Ctrl+Plus / Ctrl+Minus / Ctrl+0 also change it, and the factor is saved in `gui-window.json` and restored before the first frame, so a chosen scale survives a restart) and, to its left, the always-visible `YOLO` toggle - the same caution status chip, whose click calls the `App::toggle_yolo` path `Alt+Y` and `/yolo` take (persisting the user-global config); the summary therefore has no YOLO chip of its own. Message-window tool categories use ASCII marker prefixes (`[file]`, `[dir]`, `[search]`, `[exec]`, `[git]`, `[team]`, ...) |
| Auto-fix (`Alt+X`) | The second pinned tab in the sessions sidebar's tab group (same permissions as Context, `dock::pin_left_tabs`; `Alt+X` brings it to the front without hiding other panes, and it is shown while the sidebar is or while `Alt+X` has it in front). Every pull/merge request Auto-fix is engaged with: the request label (`repo #12`) and title, its Auto-fix mode (`on`/`paused`), what it is bound to (repository and branch), the summary of its last wake-up, its wake-up counts per kind at the last-seen commit, and whether its session is archived. A binding whose Auto-fix is `off` is left out because it is not watched; rows are ordered watching first, then paused, and an archived session's request is listed but not polled. The header reports the watcher itself: `running` / `stopped` / `never_started`, its last poll, poll interval, attempt cap, how many requests it polled and triggered last tick, and any poll problems (no credentials, an API error). The view comes from the sources the `autofix_status` tool reads (`Storage::autofix_bindings`, `codemason_agent::autofix::WatcherHeartbeat`), is built by the pure `autofix_panel::autofix_view` and stored on the `App` by `App::refresh_autofix_panel`, which re-reads at most once per `AUTOFIX_PANEL_REFRESH` (2 s) while the panel is shown (from the housekeeping pass), so a frame does no database work; A right-click anywhere on a request's card (the status line, the title or a supporting line) opens a one-item menu, **Remove**, which stops Auto-fix watching that request: it arms the shared destructive row action (`RowAction::RemoveAutofix` via `App::open_autofix_remove`), whose question (`Remove PR #12 from Auto-fix?`, confirming button `Remove`, `No` selected) says the request is no longer watched or woken and is itself left open. Confirming calls `App::remove_autofix_binding` - the one path `/autofix unbind` also delegates to - which clears the session's binding, forgets its `autofix_status` summary, marks the sidebar dirty and clears `autofix_panel_read_at` so the panel is re-read at once and the card leaves the pane in the same frame. A session unbound since the pane read it arms nothing and reports `autofix: nothing to remove (not bound)`; a session whose binding a background bind replaced while the question was open (a `gh pr create` in a Bash call) is left alone and reports `autofix: nothing to remove (the binding changed)`, because the pending action carries the request's own identity (`forge`, `host`, `repo`, `number`) and `Storage::clear_session_request_if` checks it and deletes in one statement inside an immediate transaction - a read followed by a delete would remove whatever request arrived in between. The card's ids are scoped to the request too (`egui::Ui::push_id` keyed by its `session_id` and URL), so a refresh that reorders the pane cannot carry an open menu onto another card. `crates/codemason-gui/src/panels/autofix.rs` draws it |
| Teammate strip | Not implemented in the GUI. Teammates are listed in the Sessions pane under their leader (spec `agentui` FR-027 described a row of pills under the status bar) |
| Agent rows (Sessions pane) | The Agents and Teams panes were removed; their rows and actions live in the Sessions pane (`codemason_app_core::agent_rows`). Every agent row - principal session, running sub-agent, finished sub-agent (with `(done)`/`(failed)`/`(cancelled)`, from `App::agents_history`; the text and icons of every row whose work has ended are the muted colour, dimmed to the 4.5:1 that text needs, `palette::dimmed_text`), team or swarm leader, teammate - and every background shell task row (terminal icon, `shell: <command>`, from `App::bg_tasks`; a finished one stays listed with its exit code) ends in a run/pause toggle (two bars while running, a play arrow while paused or halted, disabled where neither applies) and a trash can (`material::icon_button::painted_icon_button`). Both, the row menu (`Pause`/`Run`, `Delete`, `Open`; `Approve plan`/`Reject plan` while a teammate's plan is pending) and `Space`/`Delete` on the focused row open the yes/no confirmation (`RowAction::Agent`), whose button carries the verb. Semantics: a session pauses its turn (the halt path) and runs again through `/resume`'s continuation, and deletes through the session delete; a sub-agent suspends/resumes its task and Delete kills it and deletes its child session once the task has stopped; a teammate suspends/resumes (Pause only while `Working`/`Idle`, Run only while `Suspended`, matching `TeamManager::suspend_teammate`/`resume_teammate`; a `Spawning`, `PlanPending` or `Blocked` teammate shows a disabled Pause) and Delete shuts it down at once, removes it from the roster (on disk directly when no manager is bound), returns its claimed tasks to `Pending` unassigned and hides its row at once (`SidebarState::dismissed_teammates`); a leader cascades Pause to its pausable members and Run to its `Suspended` ones (a blocked member keeps its block), and Delete cancels the leader, shuts every member down, removes the team directory and drops the leader's row and `team.leaders` record - the directory is resolved from the leader's own session (project `.codemason/teams/` or the global teams dir, inside that root, with the leader as `lead_session_id`), and when that is not unambiguous nothing is removed and the status line reports `[error]`; a deleted leader is never listed again, not even as a sub-agent or finished row; a running shell task is killed, a finished one removed. Every agent row's tooltip (`agent_rows::tip`, a `RowTip`) is the Material **rich** tooltip (`material::feedback::card_tooltip`, drawn by `card_frame`: `surface_container` at elevation 2, medium corners, a one point `outline_variant` edge and 16 by 12 points of padding) with a heading (`Session <title>`, `Sub-agent <agent>`, `team-leader: <team>`, `Teammate <name>`, `Background shell task: <command's first line>`), **one** state line with a tone (`running`, `waiting for you`, `idle`, `paused (halted; Run resumes it)`, `failed`, `unread`, `blocked`, `plan awaiting approval`, ...), then one row per fact that applies, and an optional hint. The state line replaces the separate status, activity and attention lines a row used to spend on one fact, ranked waiting-on-you over working over halted/failed over unread so no fact is under-reported. The waiting line is applied once, at the end of `tip`, from `awaits_user` rather than decided again per row kind: a leader or a started teammate parks its loop on the same permission request or question a session does while its own status still reads `running` / `working`, so without that it claimed to be working beside the `!` the pane painted for it. The unread line reads `SessionView::unread` as well as the cached sidebar set - the two sources `attention_of` reads for the row's attention dot - so a row cannot read `idle` while its own dot reads unread. A fact that only repeats the heading is not stated (`agent_rows::tooltip` remains as `tip(..).lines()` for the request popup's head and the accessible description). The facts are the session's own (`session_fields`: age, backend, branch, requests) and the agent's (agent, model, steps, contract, waiters, elapsed, claimed/done task counts, messages sent/received, a pending plan), and one that says nothing is left out: `Backend` only when the session runs off the local machine the window runs on, and `Requests` only when there is one, its newest cannot land, or the request state could not be read (then its badge count reads `?` and the fact says `data unavailable`, which is a different claim from "nothing is wrong"). The card's state word stays in `on_surface` and its tone is carried by the dot before it: the tone repeats what the word already says, so the line keeps its contrast whatever the theme (`CardInk` is `on_surface`/`on_surface_variant`, the roles checked against `surface_container`; a plain tooltip on `inverse_surface` keeps `inverse_on_surface` for its one short line). Runtime failures of these actions reach the status line as `[error] <reason>` (`App::row_action_errors`, drained by `poll_timers`). `Space` on a session with nothing to pause or run opens it; a disabled row icon still takes its click so the row under it does not open; a session row with requests shows its status lines at the top of the request popup; shell tasks started by a leader or teammate are listed under it. At the very start of the row, before its icon and text, every agent row has an activity indicator (`material::icon_button::activity_indicator`, the painted circular arrow `PaintedIcon::Refresh` / `refresh_icon_shapes`): it is drawn a fifth larger than the row's trailing icons and turns about once a second (`panels::sessions::activity_angle`) in cyan (`palette.info`) while `agent_rows::is_active` holds (a session whose open view is processing and that is not itself waiting on the user; a `Running` sub-agent or leader task whose session is not waiting on the user; a `Working` started teammate; a running shell task) and is still in `on_surface_variant` otherwise (greyed on a finished sub-agent or unstarted teammate); its accesskit label is `Active`/`Idle`, the same fact the tooltip's state line carries. The pane asks for a frame every 33 ms only while a turning indicator is drawn in a visible row, and a frame a second while the pointer rests on an agent row; nothing else in it repaints continuously. Immediately to the right of that indicator sits the **awaiting-user mark** (`panels::sessions::paint_awaiting`): a bold `!` in the theme's `warning` colour (bright yellow) drawn in the bold UI face, shown only while `agent_rows::awaits_user` holds - the row's session has a permission request or a question pending. A sub-agent, leader or teammate is marked when its own session waits, and a finished sub-agent, an unstarted teammate and a shell task never are. Its slot is reserved on every agent row, so the mark never shifts the row's text, and its accesskit label is `Waiting for your input` |
| Session sidebar | Left-hand list of every session; the dock tab shows the session count (`Sessions (N)`; when the left column's titles do not fit on one line, each count is centred under its name, `dock_tabs::TabTitles`): `New session` and `Search` (each with an icon and its key right-aligned), `Pinned`, then one section per project (launch project first; projects with no sessions are listed too). A project heading is muted and drawn **20% larger than the session rows' own title size** (`panels::sessions::heading_size`, a fifth over `TextStyle::Button`): the project name, `[github]` / `[gitlab]` when the remote is known, then a painted solid disclosure triangle (down open, right collapsed) that takes its slot from the same size. `Pinned` is always listed, even when nothing is pinned, and dragging a session row onto it pins that session. A blank, non-selectable line sits above `Pinned` and above each project heading (the cursor skips it); it is **40% shorter than a session row** (`section_gap_height`), so a section does not open a hole before the next project's name. User sections (by name) follow `Pinned`. A session row shows the title, a coloured attention dot (amber waiting, accent running, red failed, blue unread, including a persisted unread mark; none when idle), then two right-aligned fixed-width columns: a painted pull-request icon with the number of pull/merge requests the session has had, always shown with `0` when it has none (grey none, blue past, green while one is bound, amber when Auto-fix is paused waiting on the user, purple once the **newest** request is merged - `PrState::Merged` via `panels::sessions::newest_request_is_merged`, which reads the first history row, so an older merged request behind a newer open or closed one leaves the badge as it was, and a merge being terminal colours the badge whatever Auto-fix's binding state is, with the count unchanged and the tooltip saying `(merged)` - and red once the newest request cannot land (`PrState::Failing` via `panels::sessions::newest_request_problem`): failed CI for its head commit, or a conflict with its target branch, both read per request into `session_request_history.ci_failed` / `.merge_conflict` as `codemason_storage::RequestProblem` (schema 15) and named in the tooltip as `cannot land: CI failed, merge conflict`, the same two conditions the Auto-fix watcher wakes a session for; a merged request stays purple however its last run went (history in `session_request_history`, schema 12; a request still recorded as open is re-read from the forge at most once per 5 minutes, so the `PR/MRs` submenu shows `[merged]`/`[closed]` without Auto-fix), and a painted icon of the session's execution backend (monitor local, slatted container Docker, three boxes Podman, cloud remote; the session's own `sessions.execution_backend`, else the global `execution_backend`). A `/backend` switch marks the sidebar dirty, so the icons redraw at once. The row's tooltip and accessible description give its age, attention, backend, branch (with the count of pull/merge requests from it) and requests; the tooltip opens with its top-left corner at the point the pointer meets the row (`panels::sessions::row_anchor`, shared with the request popup), because egui's own `on_hover_text` anchors a tooltip to its widget's bottom-left corner and a row filling the pane's width puts that corner at the pane's left edge. It waits for the pointer to rest, as egui's own tooltips do (`material::feedback::card_tooltip` repeats `Interaction::tooltip_delay`, `show_tooltips_only_when_still` and `tooltip_grace_time`, and schedules the frame that draws the card, because a still pointer generates no frames), so sweeping down the pane does not flash a card off every row on the way. `Backend` is stated only when the session runs somewhere other than the local machine the window runs on, and `Requests` only when there is at least one or its newest cannot land, so a row that has nothing to say about either does not say `0` on every row. The open or cursor row has a rounded selection fill. Resting the pointer on a row (tooltip delay) opens one card whether or not the session has requests, its top-left corner at the point the pointer meets the row, moved back inside the window when that corner is near an edge; the card is the Material rich tooltip (`panels::sessions::draw_row_card` over `material::feedback::card_surface`), and when the session has requests a `card_divider` parts the row's own facts from their list, which the pointer can walk onto to scroll and click (an interactive card, so the four-way pointer logic keeps it open instead of letting the row under it take the clicks). Each request is one Material list item (`panels::sessions::request_entry`, `REQUEST_ENTRY_HEIGHT` tall), newest first: its state in a filled round container on the left (the glyph in the state's `on_<tone>_container` colour on its `<tone>_container` fill, as an avatar list item draws its letter - `primary` open, `tertiary` merged, `error` closed, neutral otherwise), its title as the headline, and beneath it a supporting line laid out by `panels::sessions::supporting_line`: the state again as a small filled badge (`material::badge::paint_badge`), then one `error_container` badge per reason it cannot land, `CI failed` and `merge conflict`, then `owner/repo #N` (`!N` on GitLab), which closes the line - so the row's red count badge is explained where the state is read. The repository and number are placed before the reasons are, so a request that cannot land for both reasons still names its number: a reason that does not fit beside it moves down onto the line's next row rather than being dropped, and the number is never elided away to make room for one (only a column too narrow for the whole `owner/repo #N` elides the repository around the number). A request has at most two reasons, so the line stays within two rows and the entry within `REQUEST_ENTRY_HEIGHT`. In the trailing column, `+added -removed` when known (`session_request_history.additions`/`deletions`, schema 14) in the theme's own `diff_added`/`diff_removed` colours, then the Material `autorenew` icon in the accent colour while a request is in the Auto-fix watch list (on, not paused, open, session live) - neither of which the supporting line can push off the row, because the badges are laid out inside the text column's own width, which ends before the trailing column. Hovering or pressing a row draws the Material state layer over it (`material::state_opacity`). The list's viewport is five entries tall (`VISIBLE_REQUESTS`) and scrolls any more, so a session with a handful of requests shows five of them whole rather than being clipped at the card's first-pass size (`card_surface` gives the area a full-window `default_size`); the card stays open while the pointer is on it or on its row, and a click opens the request in the browser. It keeps the corner it opened at while the pointer rests on its row, so it does not slide out from under a click; each session's card keeps its own scroll state (`id_salt` salted with the session id), so a long history scrolled in one session does not open another's part-way down; and an entry draws the state layer under the keyboard focus as well as the pointer (`state_opacity`), so the focused row is the one a click opens. A merged request takes the theme's fifth categorical colour (its magenta), not a fixed purple. The history refresh also reads the diff size of each open request, once for any GitHub request without one, and publishes `SessionUpdated` for each row it changes so the sidebar reloads; GitLab reports no line counts. The same refresh reads why each open request cannot land (`panels::sessions` draws it, the Auto-fix watcher wakes on it): a conflict comes from the request object on both forges (`mergeable` false or `mergeable_state: dirty` on GitHub, `has_conflicts` / `detailed_merge_status: conflict` / `merge_status: cannot_be_merged` on GitLab), a failed GitLab head pipeline from the same response (`head_pipeline`), and failed GitHub checks need the two calls the watcher makes (`commits/{sha}/check-runs?filter=latest` and `commits/{sha}/statuses`), so a request known to conflict is not asked about its checks. A check still running, a pipeline for another commit, and a forge that has not finished computing mergeability are all "nothing wrong", never a failure, and a merged or closed request is not asked at all. Because the rows are not all the same height, the list is virtualised with `ScrollArea::show_viewport` over a per-row height table (`panels::sessions::RowLayout`, which gives each row's top, height and the exact content height) instead of `ScrollArea::show_rows`, which assumes one height for every row; each row is laid out at its own position, so the scrollbar, the content height and the cursor's scroll-into-view stay exact. Filter, per-project collapse, drag resize, `Alt+S` toggle, per-session, project-heading and multi-selection context menus (`m`, `Shift+F10`, right-click; section 6.1c); `v` or `Ctrl`+click selects sessions (marked with an accent bar on the row's left edge), `Esc` clears the selection; a project with no sessions whose directory no longer exists is not listed, nor is a parent folder (not a git repository, containing another project) with no open session unless codemason was launched in it; a project's remote is detected in the background the first time the sidebar is shown, without a session being opened in it(specs `MULTISESSION` M5, `projects`, `SESSIONMENU`) |
| About dialog | The ribbon's **Help** tab has an **About** entry, and the macOS app menu's About opens the same dialog (`dialogs::about`). It shows the CodeMason primary lockup (the dark-on-light PNG on a light theme, the light-on-dark one on a dark theme), the workspace version, a link to the GitHub repository, the author with a `mailto:` link to their email address, and the license: its name (a link to `LICENSE` on GitHub), the copyright line and a short summary. It is drawn with the shared Material modal sizing (`dialogs::material_modal_response`), so it narrows to the window, the logo scales with it and the content scrolls past the window's height. Close, `Esc` or a click outside dismisses it. While it is open the shell routes no keys to the App and gates the native menu as modal (`dialogs::locks_prompt` gains `about::is_open`), so a shortcut cannot act on the session behind it. Whether it is open is egui memory, not App state |
| CodeIndex dialog | The ribbon's **Home > Resources** group has a **CodeIndex** entry (`MenuAction::CodeIndex`), drawn with the `database` icon, which opens a Material dialog (`dialogs::code_index`) reporting what the code index is doing, how big its index is and where it lives. Its rows are the status (`Active`, `Reindexing (42 of 900 files)`, `Building the code graph (30 of 120 files)`, or busy), the configuration's enabled flag, files indexed, symbols, references, full-text documents, indexed source and index size (`codemason_types::strutil::format_size`), the language breakdown, the last full and incremental runs, and what the semantic graph holds - or that it has not been built, naming `/codeindex graph build` - with the index's own `<project>/.codemason/codeindex` path drawn whole under its caption, every other row drawing its value as the Material item's supporting line - elided when it does not fit, whole on hover. A value that is in a lifecycle state is drawn in that state's colour (`code_index::State`): green for a status the index answered and for a graph that has been built, orange for a reindex, a graph build or an index a background run holds, yellow for `Not active` on an index that is enabled but never opened and for a graph that has not been built (each row naming the command that fixes it), and red for a full-text index that is empty, which breaks code search - yellow when it holds under half the symbols it should. The colour drawn is the state role lifted until it reaches `palette::TEXT_CONTRAST` against the dialog's `surface_container_high` fill (`code_index::row_colours`), because a state colour is picked to read as a dot, a fill or a badge and several themes' roles (nord's `error`, for one) are too dim to carry 11-point text. A bare figure (a count, a size, a timestamp) keeps the ordinary supporting role, and so does an index the project turned off on purpose, because that is idle rather than wrong. Every figure comes from the lock-free probes `/codeindex show` reads (`CodeIndex::try_status`, `graph_busy`, `reindex_progress`), the graph's totals being the ones that status carries rather than a second graph query, so no uncached scan runs on a rendered frame and a reindex in progress never freezes the window: a `try_status` that returns nothing is reported as the background run that holds the index, and the status row names that run - a reindex parses its chunks without the store lock, so it is named even when the figures come back. With no index open the dialog says whether it is off or enabled but not open, both naming `/codeindex on` to turn it on or to retry opening it, and it reports the checkout root's location - the one that command opens the index under - not the session's own subdirectory. A hint under the table names `/codeindex rebuild` when the full-text index is empty or out of step with the symbols, and a probe that cannot read the full-text count returns nothing instead of a count of zero, so a held FTS lock is reported as a busy index and never as an empty search index. Close, `Esc` or a click outside dismisses it. While it is open the shell routes no keys to the App and gates the native menu as modal (`dialogs::overlay_open` gains `code_index::is_open`), so a shortcut cannot act on the session behind it. Whether it is open is egui memory, not App state |
| Websearch dialog | The ribbon gains a **Config** tab between **File** and **Home** (so `HOME_TAB` is 2, and `gui-ribbon.json`'s saved tab index shifts by one, once), whose **Setup** group carries **Websearch** (`MenuAction::Websearch`). It opens a Material dialog (`dialogs::websearch`) with one card per engine `mf_search` can query, in `codemason_config::SEARCH_ENGINES` order: the engine's name, what it searches, an **Enabled** checkbox, an API key field where it needs one (LangSearch, Tavily, Perplexity, Exa, Serper) and the polite-pool address where it accepts one (OpenAlex). The keyless engines (OpenAlex, Wikipedia) carry the switch and no key field. Every field shows what the config already holds, so the dialog answers "what is set?" as well as "what should be set?", and each key field's eye opens it for reading and masks it again (`outlined_revealable_secret_field_with_id`); its supporting line names the environment variable that overrides the stored value where there is one, so a reader whose key comes from the environment is not told the file is wrong. **Save** is offered only while the draft differs from what was read, and writes through `App::save_websearch_settings`, which merges the values into the user-global `codemason.json` (or the `--config` file) with `atomic_config_update` - so every key the dialog does not own survives - then invalidates the session processor's config cache, so the next turn searches with the new switches; a cleared field removes its key rather than storing a blank, and switching every engine back on removes the `websearch` section. A refusal (no file to write, an unwritable path) stays in the dialog with its reason instead of closing it and losing the edits. The snapshot is read from the file the save rewrites - the `--config` target when one is registered, else the user-global `codemason.json` - and from that file alone (`Config::load_file`, not the layered load), because a value another layer supplied would be stored into this one and under `--config` that is a file the dialog never writes; a file that cannot be read is reported with no cards, nothing editable and **Save** disabled rather than collapsing to the compiled defaults, which switch every engine on and carry no keys, so one checkbox saved from them would overwrite the credentials the file still holds. A `disabled_engines` name this build has no row for, and any sibling key of the section, survives a save untouched, so an older window cannot switch a newer build's engine back on. The switch itself is `websearch.disabled_engines`, and the loader strips the whole `websearch` section (and the search API keys) from a project-local overlay, because repository content must not decide which engines the user's configured key is spent on or suppress one for every session in that project. Cancel, the close button and `Esc` close without writing. While it is open the shell routes no keys to the App and gates the native menu as modal (`dialogs::overlay_open` gains `websearch::is_open`), and an app-core modal drawn over it suspends it (`dialogs::locks_prompt`). Whether it is open, the draft and which keys are open are egui memory, not App state |
| Dirs dialog | The **Config > Setup** group also carries **Dirs** (`MenuAction::Dirs`), opening a Material dialog (`dialogs::dirs`) that lists every `dirs.allowed_roots` entry the runtime enforces (`App::dirs_settings`, the same list `/dirs show` prints) and offers **Add folder...**, which opens the native folder picker (`FileIntent::AddRoot`). A chosen folder goes through `App::add_allowed_root`: it is appended to `dirs.allowed_roots` in the user-global `codemason.json` (or the `--config` file) with `atomic_config_update`, keeping every key the dialog does not own, then the config load cache and runtime directory lists are reloaded (so `/dirs show` reports it) and the session processor's config cache is invalidated, so the next folder check and turn accept the root with no reload. The dialog lists the new root at once (`dialogs::dirs::refresh`) and stays open; a failed add shows its reason in the dialog. Each root row also carries **Test** and **Remove**: Test calls `App::test_allowed_root` (existence, directory-ness, `~` expanded with `App::expand_home_path`, and `codemason_agent::dir_lists::denied_pattern_for`, the first built-in or user denylist pattern matching the folder or a representative direct-child file name from `DENYLIST_PROBES` such as `probe.pem`/`.env`; subdirectories are not probed, so `**/secrets/**` does not flag every folder) and draws the verdict under the row in the success or error colour; Remove calls `App::remove_allowed_root`, which deletes the entry from the user-global `dirs.allowed_roots` and runs the same load-cache, directory-list and processor-cache reload so the removal applies at once (a root the user file does not hold, such as one a project config supplies, is reported instead of silently ignored). The **File** tab's **Open** and **New** entries (previously **Open project** and **New folder**) run the action at once when the launch directory or a configured root already permits the picked folder (`App::session_path_permitted`); only a folder outside every permitted root is asked about first in a trust-folder confirmation (`dialogs::trust_folder`) whose body names the chosen folder: **Trust folder** (or Enter) calls the same `App::add_allowed_root` and then runs the action (`App::add_project` or `App::new_session_in_dir`), while **Cancel**, `Esc` or the close button trusts and opens nothing; a failed add stays in the dialog with its reason. An already-permitted folder therefore never appends a redundant root. Both dialogs are egui-memory overlays in `dialogs::overlay_open`, so no key reaches the App while either is up |
| Ribbon tooltips | Every entry in the ribbon's band carries a one-sentence description (`RibbonItem::tooltip` in `ribbon.rs`) that `ribbon_button` shows on hover through `material::feedback::plain_tooltip`, the Material `inverse_surface` label the status-bar chips, strip captions, message and item-card cut values use. The showing is rest-gated with `material::feedback::rested_for_tooltip`, the delay the sessions pane's row cards and egui's own tooltips wait for, so sweeping the pointer across a tab's band flashes no tooltip under each entry crossed: nothing shows while the pointer is travelling or scrolling, and a frame in which the wait is not yet over schedules the repaint that draws the tooltip once it has. The title strip's five quick-access buttons are drawn by `icon_button` and keep its label hover (`on_hover_text`), showing no sentence tooltip. `test_ribbon_items_carry_a_one_sentence_tooltip` checks each band tooltip is a capitalised single sentence that differs from its label, and `test_ribbon_entry_shows_its_tooltip_once_the_pointer_rests` proves the delay - nothing before the hover, nothing while the pointer is still travelling, and the tooltip once it rests |
| Review it entry | The ribbon's **Agent > Run** group carries **Review it**, directly after **Wrap it** (`MenuAction::Command(UiCommand::ReviewIt)`), drawn with the search icon. A press asks first in a Material confirmation dialog (`codemason_gui::dialogs::review_it`, opened from the shell's ribbon dispatch, title `Review this pull request?`, confirm `Yes, review it`, cancel `Cancel`, hint `Enter reviews it  Esc cancels`): a press spends a model call and posts a review on the pull request the session is bound to, so a click that lands by mistake must start none of it. While the dialog is open it is part of `dialogs::overlay_open`, so the shell routes no keys to the App. Confirm (or `Enter`) closes it and runs `UiCommand::ReviewIt` through `App::run_ui_command`, reaching `App::review_it`: with `vcs.review.enabled` false it saves the switch as on first (`App::set_review_enabled`, reported in the transcript through a `From: review on` block) and then runs the on-demand review as `/review` with no argument does; if the setting cannot be saved the error is reported and no review starts. A typed `/review` request keeps the FR-016 answer that names `/review on` and starts nothing while reviews are off. |
| Reviews dialog | The ribbon's **Agent > Setup** group carries **Reviews** (`MenuAction::Reviews`), which opens a Material dialog (`dialogs::reviews`) over the `vcs.review` settings and `vcs.autofix.default_on` (spec `prreview`). One outlined card holds an **Enable Autofix for PRs** checkbox (`vcs.autofix.default_on`, on by default: whether a pull request a session creates starts with Auto-fix on; it affects neither reviews nor `/autofix on`), a **Review model** section: the current choice as `provider/model` or "Same as main model (`<main model>`)" when left undefined (FR-019; a stored choice that is no longer configured stays shown), a **Choose model...** button that opens the provider setup flow's provider and model pickers (the same pickers `/model` uses) and puts the chosen model into the draft without changing the session's model, and a **Use main model** button that clears the choice; and an **Auto-Review** checkbox (`vcs.review.enabled`, the same switch `/review on`/`/review off` write) that reviews a pull request as soon as the Auto-fix watcher sees it opened, whether or not its Auto-fix is on (FR-012). A line under the card names the model in effect and where it comes from. **Save** is offered only while the draft differs from what was read, and writes the settings in one edit of the user-global `codemason.json` (or the `--config` file) through `App::save_review_settings` / `persist_review_settings`, leaving every other key alone, then invalidates the config cache and wakes the Auto-fix watcher when Auto-Review is on. The snapshot is read from the file the save rewrites (`App::review_settings`, `Config::load_file`), and an unreadable file opens the dialog read-only with its reason and **Save** disabled. Cancel, the close button and `Esc` close without writing. Whether it is open and the draft are egui memory; while it is up `dialogs::overlay_open` reports `reviews::is_open` |
| Swarm dialog | The ribbon's **Agent** tab has a **Swarm** entry after **Loop** (`MenuAction::Swarm`), which opens a Material dialog (`dialogs::swarm`) with one outlined text field for the prompt and **Cancel** / **Ok** actions. Ok, or Enter in the field, hands the trimmed goal to `App::start_swarm` - the entry point `/swarm <goal>` also calls, with the text as a value rather than a command line; Ok is disabled for a blank prompt. `start_swarm` refuses before it arms anything, so a blank goal, a swarm already running or a session with no model leaves no swarm state behind and a later attempt is accepted (the decomposed goal arrives through `session.swarm_result` and is driven on by the next poll). Cancel, `Esc` or a click outside closes it without running anything. While it is open the shell routes no keys to the App and gates the native menu as modal. Whether it is open, and the prompt so far, are egui memory, not App state |
| Wrap it entry | The ribbon's **Agent** tab has a **Wrap it** entry after **Resume** in its **Run** group (`MenuAction::Command(UiCommand::WrapIt)`), drawn with the clapperboard icon (`movie`). The entry asks before it acts: a click opens a Material confirmation dialog instead of running the command (`codemason_gui::dialogs::wrap_it`, opened from the shell's ribbon dispatch), whose body names what is about to happen - commit the changes this session made, push the branch and open the pull request - so a click that lands by mistake starts none of it. Confirm (the filled rightmost button) or `Enter` closes the dialog and runs `App::wrap_it_into`, the same backend as `UiCommand::WrapIt`; Cancel, `Esc` or a click outside closes it and runs nothing. A **Merge into** selector in the dialog chooses the branch the request merges into. Its options are the `origin` branches as last fetched, without the checkout's own: first the branch this one was derived from, which is preselected and is what `autofix_add` would pick by itself (uncommitted work counts as the commit it is about to become), then the remote's default branch, then the others, newest commit first, at most the 500 newest (`wrap_it::wrap_targets`, `autofix_add::base_choices`). Git is read on the runtime; until it has answered the dialog says so and neither the button nor `Enter` confirms, and `Enter` on the selector works its menu rather than confirming. Without a session, without an `origin` remote, or on a checkout the press refuses (one on no branch at all, or one whose remote's default branch cannot be established), there is no selector; a shared branch is not such a checkout, and its choices are offered (`wrap_it::WrapTargets`). The choice goes to `App::wrap_it_into` and into the instruction (`wrap_it::wrap_prompt`), which has the session pass it to `autofix_add` as `base`, so it also holds for an instruction that waits in the input queue. A request that is already open keeps its own target, and the session is asked to say so when that is another one. While the question is open the dialog is part of `dialogs::overlay_open`, so the shell routes no keys to the App and gates the native menu: `Enter` and `Esc` answer the dialog rather than sending the prompt or stopping a turn. `Enter` counts only while this dialog is the one in front - the modal's `is_top_modal` with no popup open, the same two facts egui's own `Esc` check reads - because a running session raises its permission dialog over the confirmation (the shell draws `dialogs::show` after it) and that dialog owns the keyboard until it is answered; and because egui answers a keyboard-focused button on `Enter` without consuming the key, a focused **Cancel** clicks itself *and* sets the confirm key, so Cancel is decided first and a press on it never commits, pushes or opens a request. The frame that opens the dialog does not answer it, so a press that opened it cannot also confirm it, and the confirming button is labelled `Yes, wrap it` so it stays distinct from the ribbon entry of the same name on screen and in the accessibility tree. It injects one fixed instruction into the focused session instead of doing the git work itself (`App::wrap_it`, `codemason_app_core::app::wrap_it::WRAP_IT_PROMPT`): commit the changes **this session made** - reading `git status` first and leaving another hand's edits and untracked files out of the commit, saying what was left out, because a session can work in an existing checkout rather than an isolated worktree - with a message that says why and not only what, push the branch, open the pull request (or merge request) that merges it into the chosen branch, else the one it was derived from, with Auto-fix on or off as the settings ask - which is the `autofix_add` tool's own flow - and report the request's number, title and URL. The instruction is the app's, not the user's (`MessageOrigin::WrapIt`), so it is sent verbatim, expands no `@` reference, opens no team agent or sub-agent turn, and never joins the input history that `Up`/`Down` recall walks; a turn already running takes it onto the input queue rather than being overlapped, and a full queue reports so without injecting. On a shared branch - `main`, `master` or `devel` (`PROTECTED_BRANCHES`), or whatever the checkout's remote calls its default branch (`branch_is_protected`) - the dialog says so in its body, naming the branch wrapping would push and the branch the request merges into (`dialogs::wrap_it::protected_body`), and neither the button nor `Enter` answers on the first frame showing that body; its answer carries the branch it named (`Confirmed::force`), which reaches `App::wrap_it_into_confirmed(branch, target)`. That is the one path that wraps a shared branch, and it wraps only the branch the person read about: the checkout can move while the dialog is open, so the verdict is read afterwards and a confirmation for another branch (`force` naming `main` while the check finds `devel`) is refused with the same warning as an unasked press. A confirmed wrap is never queued either - the consent belongs to that press and that branch, and a queued entry is checked again later against a checkout that can have moved, so it reports that a turn is running and asks to be pressed again rather than letting one entry's consent be spent by another's. When the confirmed branch is the remote's own default branch the instruction is `wrap_it::default_branch_prompt` instead of `WRAP_IT_PROMPT`: `autofix_add` refuses a request from that branch (`refuse_default_branch`), so the step asks for the commit and the push alone and says that a request needs a branch of its own. A press that did not come from that dialog keeps refusing there - `UiCommand::WrapIt` reached from another frontend, leaving the session and its queue untouched and saying ``[warn] wrap it: `<branch>` is a protected branch - it can only be pushed by hand``; a checkout on no branch at all gets its own warning, and neither can be confirmed. The guard reads the checkout with git itself (`resolve_wrap_verdict`: the branch via `codemason_tools_vcs::git::current_branch`, the default branch via `default_branch_of`), never the project's stored remote row, which can still say "no default branch" after `refs/remotes/<remote>/HEAD` exists: the local ref first and then `git ls-remote --symref <remote> HEAD`, so a clone that never recorded the ref is still resolved. A checkout **with** a remote whose default branch cannot be established is refused too, naming `git remote set-head <remote> -a`, rather than allowed on the assumption that its branch is not shared; a checkout with no remote has no shared branch, so the guard does not apply. Both reads spawn git, so they run on the blocking pool (`tokio::task::spawn_blocking`) and the verdict is applied by a later `App::poll_wrap_it_result` from housekeeping, scoped to the session that pressed it - when the reader moved to another session meanwhile, the turn starts or queues in the first one and a refusal goes into its transcript; when that session was closed nothing is started, and it says so when it is opened again - and a slow checkout cannot freeze the window. A check that is still running counts as outstanding work (`Arc::strong_count` on its slot, which the worker holds from the spawn until it deposits the verdict), so a second press reports that one is already running instead of starting a competing check whose verdict would overwrite the first, and the window keeps waking for the pass that applies it. The instruction is checked **again** as it leaves the input queue (`App::dispatch_queued_input`): the turn it waited behind can switch the checkout onto a shared branch (or detach HEAD) first, so the entry is dropped with a warning naming the branch rather than asking for a commit and push from it, comparing against the default branch the press resolved (`SessionView::wrap_it_default_branch`) so no remote is queried on that path. A `/compact` queued ahead of it does not strand it: compaction emits no `MessageEnd`, so the compaction poll raises `queue_awaits_drain` and the next housekeeping pass runs the queue (`App::resume_queue_after_compaction`) |
| Merge it entry | The **Merge it** entry sits directly after **Check it** in the ribbon's **Agent > Run** group (`MenuAction::Command(UiCommand::MergeIt)`), drawn with the `call_merge` icon (two streams joining into one; ASCII stand-in `mrg`). It merges the pull request (or merge request) the focused session is bound to, and only when there is something to merge. Unlike **Wrap it**, the merge is performed by the press itself rather than handed to the session, on the path Auto-merge already uses (`codemason_agent::autofix::merge_request`), because two of that path's properties are what make the merge safe and the tools a session could be told to call instead (`github_merge_pr`, `gitlab_merge_mr`) have neither: it names the repository and host from the **binding** - so a session bound to a request in another repository cannot merge that repository's same-numbered request, and a GitHub Enterprise binding is reached through its configured API URL and token instead of failing on a public-GitHub-only detection path, which is all those tools can resolve (`git remote get-url origin`, parsed for `github.com` and any host configured in `vcs.github.hosts`) - and it passes the head commit the check approved as the forge's `sha` precondition, so a commit pushed while the check was in flight is refused rather than merged unlooked-at - a precondition the tools send only when the caller supplies one, which an injected instruction cannot guarantee. The press reads the session's binding first (`App::session_request_of`), and a session bound to nothing is answered before any request is made. A bound request is then read from its own forge (`fetch_snapshot`, on the remote the binding names - host, repository and forge - and with that host's credentials from `PullRequestCounts::source_for`, so a project record re-pointed at another remote cannot redirect the press), and `merge_verdict` allows the merge only for a request that is `open` **and** `Snapshot::ready` - the same verdict Auto-fix's "ready to merge" notice and Auto-merge act on, which is fail-closed: a running check, a failing check, a conflict, an unresolved review thread, a reviewer still asking for changes, or a picture the poll could not read is never ready. A request that is merged, closed or not ready is refused, and nothing is sent to the forge. Every refusal raises the single-button Material alert box (`App::open_notice`, title `Can't merge`) rather than only setting the status line, because the press is a request for an answer and a click that appears to do nothing is the one answer it must never give; the body names the request and what holds it - `PR #12 cannot be merged: a check is failing`, `it conflicts with its target branch`, `a review thread is unresolved`, the forge's own structural reason when it gave one (`Snapshot::not_ready_reason`, e.g. a GitLab head commit with no pipeline), or, when nothing was found and nothing has finished, that its checks have not finished; a forge that answered without merging is reported the same way with its reason, and a session with no request is told to use **Wrap it** to open and bind one. Reading the request and merging it are network round trips, so they run on the runtime and the result is applied by a later `App::poll_merge_it_result` from housekeeping: it belongs to the session that pressed it, so when the reader moved to another session meanwhile a refusal goes into the transcript of the first one instead of a box over the other, and the report turn starts there (a merge that already happened is named in the status line too, and a closed session shows it when it is opened again), and a slow forge cannot freeze the window. A press that is still running counts as outstanding work (`Arc::strong_count` on its slot, which the worker holds from the spawn until it deposits), so a second press reports `still working on the request` instead of starting a competing check and the window keeps waking for the pass that applies the result. Once the forge reports the merge, `codemason_app_core::app::merge_it::merge_report` is injected as an app turn (`MessageOrigin::MergeIt`, so it is sent verbatim, expands no `@` reference and never joins the input history `Up`/`Down` recall walks) naming the request, its URL and the commit that landed, and saying the merge is already done so the session neither merges again nor hunts for a tool; it carries any clean-up the merge could not finish, such as a source branch that was not deleted. A turn already running takes the report onto the input queue instead of being overlapped, and a full queue reports so without injecting |
| Cleanup dialog | The ribbon's **Agent** tab ends with a **Maintenance** group holding **Cleanup** (`MenuAction::Cleanup`), which opens a Material dialog (`dialogs::cleanup`) listing what codemason has left on disk, in three tabs - **Worktrees**, **Swarm folders** and **Team folders** - each labelled with how many items it holds. **Worktrees** is `App::cleanup_inventory`'s `CleanupKind::Worktree`: every session worktree git reports for every listed project (`codemason_agent::project::worktree::list_worktrees` reads `git worktree list --porcelain` and leaves out the project's own checkout), compared with `Storage::session_worktrees_all`, so a checkout no session on record mentions is listed as an orphan beside the worktrees a live or archived session owns, and a worktree an open session view of this process is sitting in *or below* is drawn as protected (`cleanup::path_is_within` compares `Path::components`, so a view at `<worktree>/src` protects `<worktree>` even when the view's stored row still names the worktree). **Swarm folders** and **Team folders** are the directories `TeamStore::list_teams_checked` finds under the project-local and the global team roots - and under the main checkout of every project the focused and parked sessions work in, because a session on a branch worktree has no `.codemason/` above it and `cwd_path` follows it onto that worktree - that no live team manager drives and no open session view has as its active team - except that `App::cleanup_inventory` lists those too, each with the reason it is protected (`a live team manager still drives it`, `an open session has this team active`, or `teammate(s) still live or shutting down: <name> [<status>]` from `App::team_protection`), while the conservative `App::cleanup_entries` the prune paths use still leaves the driven and open ones out; a swarm is an ordinary team whose name starts `swarm-`, so the two are told apart by name and removed the same way). Each row is a Material checkbox (`material::checkbox::checkbox_row`, or `checkbox_row_toned` with a `Tone` for the two worktree colours): its label names the item (`<project> / <branch>` for a worktree, the team's name otherwise) and its second line is the folder - which is also the control's accessible description - or, for a worktree, what is attached to it (`a live session is using it`, `has uncommitted changes`, `no session on record`). A worktree a session owns (`WorktreeLink::Session`) is drawn in the theme's error colour, because removing it takes that session's working directory with it, and one nothing owns (`WorktreeLink::Orphan`) in its success colour. `CleanupEntry::protection` carries the reason a row is protected, and such a row is removed only when the dialog's **Force** checkbox (`FORCE_LABEL`) is ticked - it is drawn on every tab, under `FORCE_SUPPORTING` on the worktree tab and `FORCE_TEAM_SUPPORTING` on the other two, and it is one state rather than one per tab, because **Delete** removes the ticked rows of every tab in a single pass and a flag narrower than that Delete would promise less than it does. **Select all** / **Select none** tick or clear every row, **Delete** is disabled until something is ticked, and **Cancel**, `Esc` or a click outside removes nothing. Delete closes the dialog and hands the shell the ticked entries as values (`CleanupChoice`), which starts the pass as a `CleanupRun` (`App::cleanup_run`) and removes one entry per frame (`App::cleanup_run_step`), so the window keeps drawing while it works: a **Cleaning up** modal (`dialogs::cleanup_progress`) shows a progress bar, `2 of 5` and the entry being removed and takes no input - `Esc` and a backdrop click leave it up, because the removals are already underway - and when the last entry has been looked at a **Cleanup complete** modal reports the pass (`CleanupReport::summary`, one `Removed <entry>` line per entry taken off disk and one `Kept <entry: reason>` line per entry kept), dismissed by **OK**, `Esc` or a click outside, while `App::report_cleanup` still writes the same report to the transcript as a `/cleanup` reply. Both modals hold the keyboard through `dialogs::overlay_open`. `App::cleanup_selected_with(entries, force)` is that pass driven to the end, which is what the prune paths and the tests call. A worktree goes through `project::worktree::remove_unused_worktree`, which refuses one with uncommitted changes (the same clean check `/project prune` makes) unless the pass is forced, in which case it routes through `remove_worktree(.., force)` and `git worktree remove --force` - discarding the checkout and the work in it - while still refusing a path that is no longer a session worktree of its project, so the **Force** checkbox cannot be turned into arbitrary directory deletion; a team folder is re-checked with `blocking_members` - the guard `/team cleanup` and `/team delete` share - so a roster with a live or shutting-down teammate is kept and named unless the pass is forced, in which case that roster guard, the live-manager guard and the open-view guard are all dropped; a team folder's own writers are stopped in `remove_team_folder`'s order before its directory goes - the swarm auto-complete job (`App::stop_swarm_autocomplete_in`), the team-leader sub-agent found by the folder's recorded `lead_session_id` (`cancel_leader_for_session`, so a forced pass does not leave a leader running model and tool calls against a folder that is gone), the `Disbanded` write through `TeamStore::update` under the exclusive lock (which is what refuses a concurrent `spawn_teammate`, and a config that cannot be read is still refused, with or without force), and then the manager's own runtime through `TeamManager::shutdown_all` and the unbind - and every one of those lookups is scoped by the folder rather than by the team name, because a team name is unique per project and not per machine, so removing one project's `alpha` leaves another's manager, swarm job and leader alone; `codemason_agent::team::try_record_status_transition` never creates a team directory either, so a status-history append that loses the race with a removal ends that team's history instead of re-creating the folder that was just reported removed. The removal publishes `Event::TeamCleanedUp`, and the removed team is dropped from the open session views with its manager unbound, so nothing in the window keeps pointing at a folder that is gone. Every entry is re-checked at removal, so a folder that became busy after the dialog listed it is kept with the reason rather than removed: a worktree re-reads `prunable_session_worktrees` per entry - not once per project, because an earlier removal in the same pass calls `Storage::forget_removed_worktree` and another codemason window can unarchive a later entry's owner at any moment - so an unarchived owner takes its worktree back out of the unused set, and it re-reads the focused and parked directories, including descendants, and a team folder repeats the live-manager and open-view guards and runs `blocking_members` *inside* `TeamStore::update`'s exclusive lock, so a roster that went live cannot slip between the check and the `Disbanded` write, and a failed write aborts the removal instead of deleting a directory whose config was not the one just checked. That `Disbanded` write is also what stops new work: `spawn_teammate_internal` refuses a team that is not `Active` under the same lock, and `ensure_team_manager` will not bind a manager for one, so a teammate cannot be spawned into a folder that is about to be removed. Whether it is open, what it listed and which rows are ticked are egui memory, not App state, and the scan runs when the dialog opens, so the list is never stale. The scan also reports what it could not read: `App::cleanup_scan` returns the entries *and* one line per group that failed (the project list, one project's worktree scan, a project's team root), each logged at `warn`, and the dialog draws those lines under its `SCAN_INCOMPLETE` heading with `NOTHING_TO_CLEAN` withheld - so an empty inventory that is empty because nothing could be looked at is never drawn as a clean tree |
| Template dialog | The ribbon's **Insert** tab has a **Template** entry (`UiCommand::Template`), which the shell turns into `dialogs::template::open` because applying a template needs two things a click cannot carry: which template, and the text substituted for its `{{arguments}}` placeholder. It draws a Material dialog (`dialogs::template`) with a list of the templates found for the focused session's directory (personal and project, read once when the dialog opens; reopening it picks up a file added since), an outlined arguments field and **Cancel** / **Apply** actions. Apply with a template highlighted closes it and hands the name, the rendered text and the declared placeholders to `App::apply_template` - the backend `/template <name> [args]` reaches - so the message window gets the same report and the prompt is filled with the rendered text, cursor at the end, ready to edit or send. Apply is disabled while no template is listed. Cancel, `Esc` or a click outside closes it changing nothing. Whether it is open, the highlight and the typed arguments are egui memory, not App state |
| Prompt | Multi-line editor with slash-command completion and an `@` file browser rooted at the project (see "`@` file browser" above; it opens on the `@` keystroke and is at most half the field's width). It has no visible label; it starts one row tall, grows with its text, and scrolls once the text is taller than eight rows or half the window. Its outlined field sits on the dock's bottom edge, level with the Sessions panel, with 8 points of padding; the prompt pane is fitted to the field's height each frame (`dock::fit_prompt`), so it grows and shrinks at its top only. `Enter` sends; `Shift+Enter` or `Alt+Enter` inserts a new line. A click places the caret where it landed: the App's `session.input_cursor` follows the editor's own caret after egui has applied the pointer interaction (`TextEditOutput::state.cursor`), not the keyboard-event cursor range, so `push_app_cursor` does not push the old index back on the next frame. The input queue is listed above it. Images staged for the next message (`pending_attachments`, from a paste, `Alt+V` or the file dialog) are drawn above it as **removable thumbnails** (`panels/prompt.rs::attachments_row` over `material/thumbnail.rs`): one 64-point picture per image in a `outline_variant` frame, with a filled `Icon::Cross` close mark (a 32-point `icon_button_dense` hit target, labelled `Remove image`) over its top-right corner. The mark calls `App::remove_pending_attachment`, which drops that one list entry and leaves the file on disk, because an attachment is usually the user's own image; an index past the end removes nothing and is not an error, since a click can outrun the list by a frame. A **double click** on a loaded picture opens it at full size through `dialogs/image_view::open` - the entry point the transcript's images already use, so Close, Actual size and Fit to window behave identically - and the attachment stays staged. The picture senses with `Sense::CLICK` rather than `Sense::click()`, so it reports a double click without becoming focusable and `Tab` never lands on a thumbnail. An image the window cannot decode is drawn as its file name in the same frame, so a broken attachment can still be seen and removed, and it reports no double click. The strip is one horizontally scrolling row, so many attachments stay above the prompt instead of pushing the editor off the pane. At the left end of the field sits a `+` button (`ATTACH_MENU_LABEL`, drawn whether or not the prompt is editable so the field never shifts) that opens the attach menu above itself (`panels/prompt.rs::attach_menu`, a foreground `Area` so the pane cannot clip it): **Add files or pictures** opens the native file dialog and **Add folder** the folder dialog, both through `files::request`, the same dialogs the ribbon's **Insert > Images** uses. A chosen image is staged as an image part (`App::attach_file_path` -> `attach_image_path`); any other file or folder is named in the prompt as an `@` mention at the cursor (`App::attach_folder_path`, `mention_path`), never inlined, so a huge log or a binary is not read until the turn is sent. A path holding a space is written in the quoted form the parser reads (`@"my notes/a b.md"`) and a folder keeps its trailing separator, which is what makes it classify as a folder. Files dropped anywhere on the window are attached in the same way (`files::take_dropped`), each of them: an image as an image, another file as an `@` mention, a folder by its name; nothing is attached under a dialog, or beside the note that the session is in its own window. During a compaction they are attached as from the menu, and while the prompt is out in the external editor they wait for its text. This works on Windows, macOS, X11 and Wayland for local files from a file manager; a picture dragged out of a browser that offers no local file, and a file on a remote location, are not taken. A click outside the menu or Esc closes it without choosing, and the prompt keeps its keyboard while it is open. At the right end of the field, last in the same row, a **Clear** button (`CLEAR_LABEL`, a dense Material assist chip, drawn whether or not there is anything to clear so the field never shifts) empties the draft: it clears `session.input` through `App::input_edited(0)`, which moves the caret to the start and closes the `/` and `@` completion menus opened for the text that is gone. The field is laid out the row's width less the button's slot (`chip_dense_width`), so the button is never pushed past the pane's right edge, and the click is acted on after `apply_editor_output` has carried the editor's own caret back, so that caret cannot restore the position of the text it just cleared. The chip is click-only (`Sense::CLICK`), so it never shares the prompt's `Enter`. |
| Queue | Not shown. The `Queue` dock pane is always closed (`dock::pane_wanted`); the input queue is listed above the prompt and `Alt+Q` opens queue control. Each queued row (`panels/queue.rs::queue_entry_row`) is one horizontal row that leads with its inline `Icon::Cross` icon button (`material::icon_button::icon_button_inline`), labelled `Delete queued entry <n>` (`delete_entry_label`), followed by the numbered preview label truncated at the pane's edge. The button is drawn first so it reads as belonging to the entry beside it rather than to the entry below, and so it keeps its place when a narrow pane makes the label give way. A click calls `App::queue_remove_entry(index)` after the list has been read, so the list is never mutated while it is being drawn; that is the same removal path the `Show` panel's `Del` takes through `queue_show_delete_selected`, so the log line, the highlight clamp and the panel closing on an emptied queue hold for both |
| Permission card | The front permission request is an inline card in the transcript of the session that was asked (`panels/permission_card.rs`), placed after the message it arrived after: who asks, the full command or the diff, the note, a live countdown (120 s), how many are queued, and `Allow` (`y`), `Allow always` (`a`) and `Deny` (`n`). It is no dialog and stops no other window, but until it is answered it takes the keys of the prompt. A new request scrolls its card into view and brings the transcript to the front. The Workflow tab covers the transcript, so it stays and draws the same card at its top, where it scrolls if the tab is short; a workflow in a window of its own draws it for a request of the run it shows, whichever session is selected, and there the same keys answer it |
| Question block | `AskUserQuestion` is an inline card in the asking session's transcript (options or free text, per-question draft and selection, masked for a secret question, countdown when timed) plus a settled record once it is answered, dismissed or timed out; the anchor message ends at the call, so the reply the model writes after the answer is drawn below the record instead of pushing it down the transcript; there is no window-modal question dialog (spec `userquestion`) |
| Plan block | A plan awaiting review is an inline card in the transcript of the session that produced it (`panels/plan_widget.rs`), anchored directly after the message that carried the plan; its body is drawn through the transcript's own Markdown renderer and its action row offers `Implement` (filled, rightmost), `Implement with a swarm` (tonal), `Approve` (outlined) and `Reject` (text). Once decided, the card is replaced in place by a one-line record naming the decision, so the plan text is not repeated. The decision travels through `App::resolve_plan_pending`, which writes the settled plan (`SessionView::settled_plans`, capped at `SETTLED_PLANS_MAX`) before clearing `plan_approval_pending`. The card adds no window-wide chord: while one of its buttons holds the keyboard focus the prompt keeps `Tab`, `Shift+Tab`, `Enter` and `Space` in egui's input (`plan_widget::holds_keyboard`) instead of also cycling agents or sending the draft. There is no window-modal plan-approval dialog |
| Row-action dialog | Yes/No confirmation for destructive row actions (sub-agent kill, background-shell cancel, teammate suspend/shutdown) drawn over the windows, keyboard and mouse answered (spec `agentui` T-009) |

### 6.1a Multiple sessions

The GUI focuses one session (`App::session`) and parks the others in a
most-recently-focused registry (`App::background`). Bus events are routed
to the session that owns them (its own id, a sub-agent's parent, or a
teammate's lead); work for a background session runs the normal handlers
with that session swapped into focus, so background sessions keep running
and their permission requests queue on them rather than being shown.
The swap (`App::swap_in`/`swap_out`) points `cwd_path` at
the parked session's directory while its handlers run, and restores the
focused view's status line and expiry timer, `/` and `@` menus and Teams
popup afterwards, so parked work never changes what the user is looking at.
A parked session's queued slash command waits in its queue until the
session is focused, because slash commands act on the focused view and
project. A plain message queued behind a compaction is sent while the session
is parked, and its run-cost banner ends there too
(`App::poll_background_sessions`). Its Context panel snapshot is not kept up to
date, but refreshed when the session is focused.

What a command started reports to the session it was started in, whichever one
is focused when it ends (`app/late_results.rs`): `/new`, `/spec govcreate`,
`/bench run`, `/websearch`, `/codeindex` builds, sub-agent launches, plugin and
connector installs, `/plugins stores --check`, `/github login`, the startup
reports, and the checks of **Wrap it**, **Merge it** and **Check it**. A parked
session gets the text in its transcript and is marked unread
(`App::report_to_session`); no dialog opens over another session. For a closed
session the text goes to the log and is stored (`Storage::add_session_notice`),
and the session shows it when it is opened again. An error that ends the turn
of a closed session is kept the same way; one of a scheduled run or a skill,
whose session nobody opens, is only logged. One `/new` and one
`/spec govcreate` run at a time: a second one is refused with
`[warn] /new is already running` or `[warn] /spec govcreate is already running`.
A second `/github login` shows the dialog of the running login again, and the
end of a login closes only its own dialog.

Each session carries its own directory, model, permission queue, pending
questions and settled question records, and run state; a background
session's question is drawn as a card in *its own* transcript, so it is
seen when that session is focused and never blocks the window or appears on
another session's transcript (spec `userquestion`). Focusing a session moves
the GUI's working directory there, and the agent loop loads a session's own
`.codemason/codemason.json` when its directory has one (`Config::load_for`).
The open sessions are saved under the `tui.sessions.open` setting and
reopened at startup (`cdmn --new` skips this). Untitled sessions are
titled from the first prompt. The `on_notification` hook trigger
(Claude: `Notification`) fires when a background session starts waiting,
finishes or fails. Each open project has its own services: code index
(opened when its config enables indexing and it has a `.codemason` directory),
specs, custom agents, plugin commands, and an MCP client with its own tool
registry (user-global and plugin servers, stdio servers started in the
project root; a project's own config still cannot add servers). The
JavaScript of a project's enabled plugins runs in one host thread per
project (`codemason_agent::plugin_host`); its tools are added to that
project's registry only, and a turn waits for them to load. A plugin's
JavaScript slash command runs in the same host and reports its text to the
session that ran it (`SessionProcessor::run_plugin_command`). A
project's services are released when its last open session closes. Design
and milestones: `docs/plans/MULTISESSION.md`.

### 6.1b Projects

A project is a stored record (`projects` table, schema 6;
`codemason_agent::project::Project`) with a display name, the canonical root of
its local checkout (`worktree`), an optional base provider/model, and an
optional description of the remote the checkout came from. Every session
belongs to one: `sessions.project_id` holds the project's id. A session is
attached when it is created: a child session (sub-agent, teammate, forked
skill) takes its parent's project; any other session takes the project
rooted at the git work tree that contains its directory, which is created
on first use. Design and tasks: `specs/projects/PLAN.md`.

- **Remote.** Detected once from the `origin` remote, and again on
  `/project refresh`. `github.com` is GitHub; `gitlab.com`, a host whose
  first label is `gitlab`, or the configured GitLab instance is GitLab; a
  host listed in `vcs.github.hosts` is GitHub Enterprise Server. Any
  other host leaves the project without a remote description. Credentials
  embedded in the URL are never stored.
- **Base model.** A new session starts on its project's base model when one
  is set, otherwise on the focused session's model. `/model` changes only
  the focused session; `/project model` changes the project.
- **Session worktree.** `/session new --branch <branch>` (or `POST
  /sessions` with `project_id` and `branch`) creates a `git worktree` of the
  project's repository under the codemason data directory
  (`worktrees/<project>-<id>/<branch>`) and runs the session there. The
  branch is an existing local branch, else the remote's branch of that name
  (tracked), else a new branch from the remote's default branch (or `HEAD`).
  The session still belongs to the owning project. In the GUI and over
  HTTP, a session can only be started in a project whose checkout is inside
  the launch directory or a `dirs.allowed_roots` entry, the same rule as
  `/session new <path>` (SEC-062); the check is on the checkout, so an
  allowed subdirectory does not open the repository above it. The worktree
  is created on a blocking task, because it may fetch from the remote; the session is
  focused when that finishes. It takes the model and agent of the session it was
  asked in, whichever is selected by then, and a failure is reported there.
  Archiving a session leaves its worktree on disk; `/project prune` removes
  the worktrees of archived sessions that have no uncommitted changes,
  without `--force`. A worktree is kept while any live session owns it or
  works in it or in a subdirectory of it. Sessions that worked in a removed
  worktree are moved to the project worktree and keep their branch, so an
  unarchived session still has a directory that exists.
  Each checkout keeps its own project services (code index, MCP client),
  because the index must describe the files of that branch.
- **Pull/merge request counts.** The number beside a session's branch
  marker is the count of pull requests (GitHub) or merge requests (GitLab),
  in any state, whose source branch is the session's branch; requests from
  forks are not counted. It is fetched with one paginated list call per
  project on a background task: when the sidebar is visible, at most every
  5 minutes per project, sooner (after 1 minute) when a turn ends or the
  project is focused, and on `/project refresh`. Only one refresh of a
  project runs at a time. A rate limit doubles the interval up to 1 hour.
  At most 1,000 requests are read per refresh; for a larger repository the
  result is partial, so it only raises counts for the branches it saw and
  leaves every other branch's last known count alone. The last known count is stored in
  `sessions.pr_count`; a failure leaves it unchanged. Binding a request to a
  session (the agent opened it, or `autofix_add`) raises the stored count for
  that branch at once to the number of requests bound to the session from it,
  never lowering a larger polled count, so a new request shows before the
  next fetch. A GitLab token is only
  sent to the configured GitLab instance.
- **Surfaces.** `/project`, `cdmn project list|show|add|remove`,
  `cdmn session list [--project <name>] [--json]` (grouped by project),
  and the `/projects` HTTP routes. Session archives record the project
  name, remote and branch; an imported session is attached to the project
  of the directory it is imported into.

### 6.1c Session context menu and Auto-fix

Each session row in the sidebar has a context menu, opened with `m` or
`Shift+F10` while the sidebar is focused, or by right-clicking the row
(`crates/codemason-app-core/src/session_menu.rs`). Items run with `Enter`, a click,
or their accelerator letter; `Esc` closes a submenu, then the menu. Design
and milestones: `docs/plans/SESSIONMENU.md`.

| Item | Key | Shown | Action |
|------|-----|-------|--------|
| Open PR / Open MR | `G` | session bound to a request | Opens the request's web URL in the default browser (`xdg-open`, `open`, `explorer`); only `http(s)://` URLs are opened |
| Auto-fix: on/off | `X` | session bound to a request | Turns Auto-fix on or off (same as `/autofix on\|off`); reads `paused (resume)` on a paused request and resumes it |
| Auto-merge: on/off | `E` | session bound to a request | Merges the request once Auto-fix finds it ready (green CI, no conflicts, no unresolved review threads), with the first method the repository allows (merge, then squash, then rebase; GitLab uses the project's setting), and deletes its branch; turning it on also turns Auto-fix on |
| PR/MRs (N) | | the session has had a request | Submenu: every pull/merge request the session has had, newest first (`PR #12 [open] title`); choosing or clicking one opens its URL in the default browser |
| Open in | | an opener exists | Submenu: Editor (`$VISUAL`/`$EDITOR`; a terminal editor runs in a new terminal window), File manager, Terminal (`$TERMINAL`, else the first common terminal on `PATH`). The Terminal entry opens the terminal with a startup bash comment naming where it is - `# On branch: <branch>` at a project root, or `# This is an isolated worktree for the project <project root> on the branch: <branch>` for a session in its own git worktree (`open_in::terminal_banner_text`, `open_in::launch_spec_with_banner`) - so its scrollback says which checkout it was opened in; Linux terminals print it from a plain `-c` shell (the login profile runs once, in the interactive shell it hands over to), Windows `cmd` escapes its metacharacters before echoing it, and Terminal.app on macOS shows none. A session working in a subdirectory of its worktree is still named as an isolated worktree, while a project root, submodule or linked worktree added as a project is not |
| Pin / Unpin | `P` | always | Same as `p` |
| Mark as unread / read | `U` | always | Persisted unread mark (`sessions.unread`), cleared when the session is focused; same as `u` |
| Rename | `R` | always | Opens the `Rename session` dialog (`codemason_app_core::rename_dialog`) on the session's current title; same as `F2`. `Enter` saves the typed name through `App::rename_session_by_id`, `Esc` cancels, and a blank name is refused with the reason inside the dialog. Nothing is typed into the prompt and nothing is queued behind a running turn |
| Fork | `F` | always | Copies the transcript into a new session (`kind = 'fork'`) and focuses it; refused while the session is running; same as `f` |
| Move to section | | always | Submenu: back to its project, each section, `New section...` (prefills `/session section new`) |
| Archive | `A` | always | Same as `a`; refused while running |
| Reset | | always | Removes the session's whole transcript and leaves the session itself in place and unused. Asks first (default No), naming the session and how many stored messages go. On `Reset`, `Storage::delete_messages` removes every message and its search-index row in one transaction, the open view (focused or parked) loses its transcript, queued input, undo/redo stack, settled question and plan cards, a plan still awaiting review, its unread/failed marks and its `last_input_tokens`, the processor's cached session state is cleared (its converted chat messages and the provider-reported input-token count with its estimate anchor would otherwise size the next pre-send compaction check from a conversation the session no longer holds), and the cached remote conversation is dropped (`RemoteBackend::create_session` reuses the remote session registered for this local id, which a reset does not change), and the session row keeps its id, project, directory, title, section and place in the sidebar. Refused while the session has work in flight - a turn being processed, a manual or automatic compaction, a `/compress` run, a turn dispatched but not yet started, or a send parked behind a compaction - because each writes its result into the history the reset emptied. The same as `/session reset [id-or-title]` |
| Delete | `D` | always | Asks first (default No), naming the child-session count; deletes the session, its sub-agent sessions, messages, binding and Auto-fix records; forks survive, unlinked. Refused while the session or any of its sub-agent, teammate or skill sessions is running; the dialog `Cannot delete session` then names the session, what still works in it (a turn, a compaction, a message waiting behind one, or a run with its state) and how to end that |

**Project menu.** The same keys and right-click on a project heading open
the project's menu. Greyed items cannot run now and do nothing.

| Item | Key | Action |
|------|-----|--------|
| New session | `N` | Opens the `New session` dialog for the project (`codemason_app_core::new_session_dialog`), with a fresh random readable name in its field; same as `n` on the heading. `Enter` starts the session in the project's worktree and names it as typed (a blank name leaves it titled from its first prompt), `Esc` cancels. Nothing is typed into the prompt and nothing is queued behind a running turn |
| New session on branch | `B` | The same dialog in its branch mode (`b` on the heading), with a second field: the session also gets its own git worktree at a branch. Both fields start on the same random branch name in Docker's container naming scheme (`crates/codemason-app-core/src/branch_names.rs`, e.g. `focused_turing`) that is not already a local or remote branch, and are edited independently - `Tab` / `Shift+Tab` move the keyboard between the session name and the branch, the title follows the branch - so naming the session does not rename the branch; `Enter` creates the worktree on a background task and focuses the session when it lands, and a blank branch is refused |
| Open in | | Submenu: opens the project's worktree in an editor, file manager or terminal |
| Rename project | `R` | Prefills `/project rename --project <id> <name>` |
| Properties... | `P` | Opens the project's Properties dialog (below) |
| Move up / Move down | `K` / `J` | Moves the project one place; the manual order is saved with the sidebar layout (`tui.sessions.sidebar`, `project_order`) and wins over the default launch-first, recency order; projects not in it follow |
| Select all | `S` | Selects every session listed under the heading |
| Collapse all / Expand all | `C` / `E` | Collapses or expands every section |
| Archive all (N) | `A` | Archives the N sessions listed under the heading (pinned and sectioned ones are not listed there); a running one is skipped and reported |
| Delete project | `D` | Asks first (default Cancel). The dialog lists by name all that is deleted, in groups with their number: active sessions, archived sessions, sessions of config jobs, other sessions (a sub-agent session without its parent), and the project's scheduled jobs (`/scheduled`), paused ones and research updates included; the sub-sessions of a session are given as a number, and a long list scrolls, also with `PageUp` / `PageDown`. When the project has active sessions - every one the sidebar lists for it, pinned, sectioned and filtered-out ones included - a second question (default Cancel) says how many; declining either keeps everything. Both questions name the sessions and the scheduled jobs. What is listed is what is deleted: something added while a question is open, or a scheduled job that was replaced, changed or resumed, brings the dialog up again with the new list. Then the scheduled jobs are deleted in one transaction, every session of the project is deleted as `Delete` does, and the project leaves the list (`App::request_delete_project`, `Storage::delete_idle_app_jobs`, `ProjectManager::remove`). A scheduled job belongs to the project of its session, or without one to the project its folder is in (`Storage::list_app_jobs_of_project`). Its folder, its sessions' worktrees, the run history (in `/scheduled log`), its Docker and Podman volumes, the copies of its sessions on a remote server and its workflow sessions stay (a workflow session below another session goes with that one); the dialog names those that the project has. The workspace files of sessions on Kubernetes do not stay: the cleanup deletes them `keep_workspace_days` after their session (7 by default, 0 = at once), and the dialog says for how many sessions and when, by the backend each session has now. A session that was moved off Kubernetes (`/backend`) may have left a workspace there, which is deleted likewise: when a configured Kubernetes entry is not the backend of one of the sessions, one more line says that any files left there go too, and when. The cluster is not asked. While the config cannot be read the deletion is refused, because that cannot be told. The project is listed again, with its settings and memories, when a session is next created in the folder. If the focused session is in the project, the focus first moves to another project. Refused while one of its sessions or scheduled jobs, or a config job in one of its sessions, is running, the latter two also in another process or while the workflow of a job waits for an approval, and for the only project |

**Project Properties.** A modal dialog (`crates/codemason-app-core/src/project_properties.rs`)
with three settings; a setting left unset follows the global configuration.
`Tab`/`Shift+Tab` (or `Up`/`Down`) move between fields, `Left`/`Right` step
through a choice's enabled entries, `Space` opens its full list, `Enter`
saves all three and `Esc` discards.

| Field | Stored | Unset |
|-------|--------|-------|
| Description | `projects.description` (schema 13), up to 80 characters; shown dim after the name on the heading, `codemason (AI coding agent)`, and shortened first when the sidebar is narrow | No parentheses |
| Backend | `projects.execution_backend` (schema 13): `local`, `podman`, `docker`, `remote`, `kubernetes` or the id of a `backends` entry (listed as `podman: sandbox` when a kind has several). `podman`/`docker` are greyed out without the runtime on `PATH`, `remote` without a configured URL and key, `kubernetes` without a usable entry. A stored entry that is not configured any more stays chosen, greyed out, so saving another field keeps it | The global `execution_backend` |
| Model | `projects.provider_id` / `model_id`: any model of a configured provider | The global model (`selected_model`) |

**Bound dialog fields.** The Properties description, the **New session** name and
branch, **Rename** and all seven `/loop` setup fields are
`material::text_field` bound fields rather than plain `TextEdit`s, so they share
the prompt's click-and-drag selection, caret placement and
`Ctrl+A`/`C`/`X`/`V` handling (a masked field still shows bullets). A bound field
is an `egui` editor the dialog draws *after* the key router, so four rules keep
the App's copy of the text and the editor's in step:

- `bound_text` writes the editor's reported caret and selection back into the
  App only while `response.has_focus()`, because an unfocused `TextEdit` never
  advances its stored cursor and would otherwise report offset `0` forever.
  The editor's stored caret is synchronised *from* the binding on every frame the
  editor does not hold the focus, so a dialog reopened later restores the
  binding's caret rather than the one the last visit left behind.
- `Ctrl+V` arrives as an `Event::Paste` with the key press already consumed by
  `egui-winit`, so it never travels the App's key routing while a field is
  focused, and each dialog's `prepare` hook inserts the paste, guarded by
  `ctx.text_edit_focused()` so a focused bound editor applies it only once.
- `material::text_field::focus_led_by` takes a dialog's active field only from an
  editor that *gained* the keyboard, and asks a still-focused editor whose field
  the App no longer holds active to surrender it - so a `Tab` the App routed is
  not undone by the editor it left.
- `dialogs::defer_keys_after_edit` moves the `Enter` or `Esc` that a `Text`,
  `Paste`, `Cut`, `Copy` or IME commit precedes in the same frame into the queue
  `dialogs::take_keys` drains after the dialog draws, so a confirm sees the edit
  it settles. Only the settling presses move, so a paste after a `Tab` still
  reaches the field the `Tab` selected.

A press on a Material value field moves the App's caret to the character it hit:
the field reports the hit as a `ValuePress` into `text_field::value_presses`, and
`dialogs::prepare` resolves it against the geometry recorded when the field was
drawn last frame, *before* the key router runs, so a click and the keystroke
beside it in one frame land together in the field the pointer chose. The press is
read from the frame's events rather than `IS_POINTER_BUTTON_DOWN_ON`, which egui
clears on the release, so a press and release delivered in one frame count too.
Each setter drops the field's selection, so typing after a click lands at the
click; a masked secret keeps its character count, so the index is a position in
the secret as well; and a click on a choice field or a toggle changes nothing.

A session copies its project's backend into `sessions.execution_backend`
when it is created (a sub-agent session copies its parent's, a fork its
source's), so changing the project's backend affects new sessions only.
Each turn resolves the session's backend once
(`SessionProcessor::session_config_for`): a scheduled job's override
(FR-033) wins, then the stored kind or `backends` entry
(`Config::with_backend`) or the stored backend of a job (19F.3), then the
global one. If the stored value cannot be read, or its entry is not in
`backends` any more, the turn fails: the global backend may be the host. Remote routing and
every tool dispatch in the turn read that one result, and the status bar
shows it. Availability and the `Global (...)` label are read from the
project's own configuration. `/backend <kind|id>` on such a session switches that session
only (one below a sandboxed job, 19F.3, or of an app job, 19F.6, cannot be switched)
and leaves the global
backend as it is. It stores the id of the entry
picked, so a later global switch does not move the session. The same settings are
available as `/project describe`, `/project backend` and `/project model`,
each with an optional `--project <id>`.

**Selection menu.** With more than one session selected, the menu on a
selected session acts on the selection: Pin/Unpin (`P`; Unpin only when
all are pinned), Mark as unread/read (`U`), Move to section (submenu, no
`New section...`), Clear selection (`C`), Archive (`A`) and Delete (`D`,
one question for all). The selection is not saved; archived or deleted
sessions leave it.

Sections are stored in `sidebar_sections`; a session's section is
`sessions.section_id`. A pinned session shows under `Pinned` even when it
is in a section. Deleting a section returns its sessions to their projects.

**Binding.** A session is bound to at most one pull request (GitHub) or
merge request (GitLab), stored on its top-level session in
`session_requests`. `github_create_pr` and `gitlab_create_mr` bind the
request they create (a binding failure is logged, never fails the tool), and
so does a `Bash` call running `gh pr create` / `glab mr create`, whose
output's request URL is bound with the title and head branch read from the
command's flags (`--title`/`-t`, `--head`/`-H`, and `--source-branch`/`-s`
for `glab`). That shell binding is strict: only a `Bash` call that exited
`0` binds (a nonzero exit still returns `Ok` from the tool), and the program
must be `gh`/`glab` and `pr`/`mr` with the `create` subcommand as a *simple
command* after any `NAME=value` assignments, so `echo gh pr create <url>`, a
`#` comment, and flags belonging to a later command in the same line bind
nothing (`binding::bind_from_shell`);
the `autofix_add` tool pushes the current branch, opens (or reuses) its
request against the branch it came from and turns Auto-fix on (unless
`vcs.autofix.default_on` is `false`);
`/autofix bind [number|#n|!n|url]` binds an existing one, or with no
argument the session branch's single open request (a URL must be on the
project remote's host and name *exactly* its repository path: the whole path
between the host and the `/pull/`/`/-/merge_requests/` marker is compared, so
`https://github.com/x/acme/app/pull/12` is refused for `acme/app`). A request
that is already merged or closed is bound but never polled, so the notice says
so (`It is merged, so there is nothing to watch.`) instead of reporting a plain
success. `/autofix status`
offers the branch's open requests when the session is not bound, and reports a
failed lookup as such rather than as nothing to bind. `unbind`, `on` and `off`
refuse an argument (`/autofix unbind now` is an error, not a bare unbind);
`help` accepts one, since its argument is part of the command. A GitHub
Enterprise host uses its `api_url` and `GH_ENTERPRISE_TOKEN`; a GitHub host
that is neither github.com nor configured, or a GitLab host other than the
configured instance, gets no API client. Wording follows the host: PR / `#`
on GitHub, MR / `!` on GitLab.

**Auto-fix** (`crates/codemason-agent/src/autofix.rs`). A pull/merge
request the agent creates - `github_create_pr`, `gitlab_create_mr`,
`autofix_add`, or `gh pr create` / `glab mr create` in a `Bash` call - is
bound to the session and **watched from the start**: Auto-fix is on for the
session's first binding unless `vcs.autofix.default_on` is set to `false`.
A session that already had a binding keeps its own Auto-fix setting, so a
rebind never re-enables it behind the user's back. With `default_on` `false`,
every newly bound request starts with Auto-fix off, also in a session whose
previous request had it on; `/autofix on` turns it on whatever the setting says.
`session_requests.autofix_default_off` records that the setting, not the user,
turned it off, so once `default_on` is `true` again the next new request is
watched, while an `/autofix off` stays in force. One watcher task started
with the GUI polls each bound, open request every `vcs.autofix.poll_secs`
(default 60, minimum 30) and at once after `/autofix on`. `cdmn serve` and
`cdmn run` start a watcher too, but only one watcher per database polls: each
tick first takes or renews a lease (`autofix.watcher.lease` in `settings`,
holder id, rank and expiry, written in one IMMEDIATE transaction by
`Storage::try_take_lease`). The lease lasts two poll periods plus the tick
budget, and a dropped watcher releases it so another takes over on its next
tick. A watcher with a window (`AutofixWatcher::interactive`, rank 1) takes a
live lease from a headless one (rank 0), because the window can open any
session and show its notices. While a tick runs, `LeaseKeeper` renews the
lease every third of its lifetime, and the tick checks it again before each
binding, stopping once another watcher holds it. A watcher that cannot read the lease polls anyway. GitHub reads go
through one `EtagCache` per `PullRequestCounts`: a `GET` sends the last ETag
seen for that URL and token as `If-None-Match`, and a `304` is answered from the
cached body, which GitHub does not count against the rate limit. Entries are
keyed by a token fingerprint, and the cache is emptied when it reaches 1024
entries. A poll reads the request's state and head commit and:

- CI: GitHub check runs that concluded `failure` or `timed_out`, check
  **suites** that concluded `startup_failure` (a workflow that never started a
  job, which a bad workflow file or a missing secret causes - it produces no
  check run at all, so it is only ever a suite conclusion), and the latest
  failed commit status per context, with the tail of the Actions job log (the
  workflow job id is read from the check run's `details_url`; a failed suite
  has no job and so no log). A suite or run left `action_required` waits on a
  human and is left out. GitLab: failed jobs of the head
  pipeline (jobs allowed to fail are skipped), with the tail of the job log.
  A log is downloaded only for a job that is about to wake the session, only
  its last 4 MiB are kept, and credentials are redacted (`redact_secrets`)
  before it reaches the prompt. On GitHub a failure waits while any check run,
  suite or status on the commit is still in flight, so the session is woken
  once with every failed job instead of once per job. The wait ends 10 minutes
  after the earliest failure (`CI_SETTLE_MAX`), so a check that never finishes
  cannot hold it back; a failure with no readable time does not wait.
- Conflicts: GitHub `mergeable == false` or `mergeable_state == dirty`;
  GitLab `detailed_merge_status == conflict` or `has_conflicts`.
- Review: GitHub inline review comments, review bodies and the pull
  request's conversation comments (`/issues/{n}/comments`), GitLab
  unresolved resolvable notes and MR comments that are not resolvable, by
  anyone other than the token's user. The one exception is a **recorded
  codemason review** (spec `prreview` FR-029): it is written by the token's
  user, so its inline comments are matched on the `review_id` stored in
  `pr_reviews` and its unresolved threads on the GraphQL node id of a
  comment in them, and its body counts only when it lists findings that
  could not be placed inline (`body_findings` above zero), so a review with
  no findings wakes nobody. A reply the agent makes belongs to another
  review id and so still never wakes the session, and the quoted item is
  attributed to `codemason review`, not to the user. A review whose state is
  `CHANGES_REQUESTED` counts even with an empty body (GitHub lets a
  reviewer pick "Request changes" and leave the box blank). When the
  token's user cannot be read (a GitHub App installation token cannot call
  `/user`), review comments are skipped and CI and conflicts still fire.
  The token's user is read once per poll for each forge host, not once per
  request, because every request on a host is polled with that host's token.
- Not ready, nothing to fix: a request the forge will not merge although no
  item is outstanding is reported in the heartbeat's problems as
  `cannot report ready - <reason>`. On GitHub that covers a draft and the
  `mergeable_state` values `behind`, `blocked` and `unstable`; `has_hooks` (GitHub
  Enterprise) counts as mergeable. On GitLab it covers the
  `detailed_merge_status` values that are not transient or covered by
  another trigger (for example `need_rebase`, `not_approved`,
  `requested_changes`, `blocked_status`, `external_status_checks`). A check
  still pending more than an hour after the request's last update
  (`CI_STUCK`) is reported the same way.

A rate limit, on the request, on a job-log read or on an auto-merge call,
also stops the poll asking
that host (the wake-up still goes out, without the log, and no auto-merge is
attempted there): the host's remaining
requests are skipped until the next poll and listed in the heartbeat's
problems as `skipped, <host> is rate limited` (the binding that hit the limit
backs off as below).

Every list endpoint is read page by page (up to 10 pages of 100), and
`github_list` picks its own query separator, so a path that already carries a
query (`?filter=latest`) is extended with `&` and one without gets `?` - the
call sites no longer supply a trailing separator and cannot build
`...?&per_page=100`. A poll's
result and its wake-ups are stored only while the session is still bound
to the same request with Auto-fix on, checked in the same write, so
rebinding or `/autofix off` during a poll wins.

**Ready to merge** (`kind: "ready"`). The item lists only ever hold
problems, so a request with nothing wrong used to produce a silent poll:
green CI and no comments meant no event at all. A poll that finds the forge
reporting the request mergeable *and* nothing outstanding publishes an
informational `Event::AutofixTrigger { kind: "ready", prompt: "" }` instead -
the same prompt-less shape as `paused` and `closed`, so the GUI shows it as a
notice and sends the session nothing. GitHub requires
`mergeable == true` and `mergeable_state == clean` (not `behind`, `blocked`,
`draft`, `unstable` or `unknown`), no failed check run, suite or status, no
check run, suite or commit status still queued or running (a suite with no
check run that has been unfinished for over ten minutes is an installed app
that never runs anything, not CI about to start, and does not hold "ready"
back: `autofix::IDLE_SUITE_GRACE`), evidence that CI has registered for the
head commit - at least one check run or commit status, or a pull request whose
`updated_at` (which a push moves) is more than five minutes old
(`autofix::NO_CI_GRACE`), so a just-pushed commit is not reported ready in the
moment before its checks appear while a repository with no CI still becomes
ready - the check-run, check-suite and commit-status lists read to their end,
**and** no review
outstanding: no inline comment outside a resolved review thread, no open
review thread with a comment by someone other than the token's user, and no
reviewer who asked for changes and has not since approved or whose review
has not been dismissed (a later plain `COMMENTED` review leaves that verdict
standing, as GitHub does). The review-thread walk and each thread's comment
walk both follow `pageInfo` to their last page, because a comment in an
unread page is missing from the resolved set and would count as outstanding
for ever, while a thread whose later page went unread could pass as the
token user's own; traversal that does not reach the end within the page cap
reports the list as unread rather than as empty. GitLab requires
`detailed_merge_status == mergeable` (or,
where the installation does not report it, `merge_status == can_be_merged`
with no `has_conflicts`), its discussion list read to its end, **and a
successful head pipeline** - a positive
result for that exact commit, never merely the absence of a failed job, so a
missing pipeline (nothing has run yet for a just-pushed commit), a pipeline
whose `sha` is another commit, a `manual` or `skipped` pipeline, and a failed
pipeline that returned no actionable job all leave "checks are green"
unsupported. `mergeable` does not carry that on its own, because GitLab
reports it for a merge request whose pipeline is optional. It also requires
no open resolvable discussion. A pull-request conversation comment and a
GitLab note that is
not resolvable do **not** hold it back: neither forge gates a merge on one
and neither ever resolves, so counting them would make ready unreachable for
any request anyone had commented on. The state is fail-closed: no token user
(so no way to tell a reviewer's comment from the agent's own) and an
unreadable review-thread list both yield `ready: false`, because an unknown
state is never announced as mergeable. A **list read only part way** is one
of those unknown states, not a shorter answer: a review page, an inline
comment page or a review-thread walk that is still full at its page cap means
the review that asks for changes can be in the part nobody read, so readiness
requires the review and inline-comment lists to have been read to their end,
and a review-thread walk to have finished within the poll's request budget
(its thread pages plus each thread's comment pages, so one busy request cannot
starve every other binding). A request that is otherwise landable but cannot
be reported ready for one of those reasons says so in the watcher's reported
problems (`cannot report ready - ...`) rather than sitting silent, and a
GitLab project whose CI is optional says why the same way when its commit has
no pipeline. The notice is deduped per head commit
on the item id `ready` under the `ready` kind - a new commit is a new verdict
- and is suppressed entirely for a commit the session was already woken
about, so the commit that carries the fix is the one whose merge decision is
announced rather than a commit the agent is still working on. That
suppression and the dedup are both decided inside
`Storage::record_autofix_ready_notice`'s own immediate transaction, alongside
the "still bound, still on, not paused" guard: a second process can record a
CI, conflict or review wake-up for the same commit between any read the
watcher took and its write, and publishing the notice then would tell the
user to land a commit the agent is in the middle of changing. The window it
reads is the one `autofix_attempts` counts, `autofix_resumed_at` included, so
`/autofix on` clears the suppression exactly as it clears the attempt
history.

**Waking on green** (`vcs.autofix.wake_on_green`, default `true`). Every other
trigger describes work to do; a ready request has none, so the ready verdict is
always published as a one-line notice. On top of that notice the event also
carries a prompt that wakes the bound session, because a finished request that
says nothing is the case Auto-fix exists to fix: `Auto-fix: <request> went green
(commit <sha>)`, the guard rail, the request's title and branch, an ask to report
the commit that can land in one line and end the turn, and the standing reminder
not to wait for CI. The ask never merges - that stays Auto-merge's decision or
the user's - and a green wake-up stands down when Auto-merge is armed for the
binding, because the merge is then the action and the `merged` notice that
follows says what happened. A session that wants the notice without spending a
model turn per landing request sets `wake_on_green: false`, and the event goes
back to being a prompt-less notice. Nothing else about the verdict changes: the
shape of the event is the only difference, so the wake-up shares the notice's
once-per-head-commit dedup, its `woken_at_commit` suppression (a commit the
session was asked to change is never announced green, however its re-run checks
end), its "still bound, still on, not paused" guard inside
`Storage::record_autofix_ready_notice`'s transaction, and the handler's refusals
for a session whose Auto-fix was turned off or whose binding moved between
publish and handle. It is a global setting rather than a per-binding one because
it costs a model turn on every request that lands. The setting is read when the
watcher is constructed, so changing it takes effect on the next watcher start (in
the GUI, the next session switch or restart), and `autofix_status` reports the
value it actually built the watcher with.

**Auto-merge** (`session_requests.automerge`, `Storage::set_session_automerge`,
the session menu's `Auto-merge: on/off`). When the watcher records the ready
notice for a head commit and the session has Auto-merge on, it merges the
request at exactly that commit (`autofix::merge_request`): the head SHA goes
to the forge, which refuses the merge if the branch moved after the poll, so
the gate is the ready verdict above and nothing weaker. GitHub uses the first
method the repository allows (merge commit, squash, rebase, from
`GET /repos/{repo}`) and then deletes the source branch when it lives in the
same repository (never a fork's), unless that same response says the
repository deletes head branches itself (`delete_branch_on_merge`), when a
second delete would only race it; GitLab merges with the project's own
settings and asks for `should_remove_source_branch` only for a same-project
merge request. The attempt has its own claim (item `merge` under the `ready`
kind, through `Storage::claim_autofix_merge`): the ready notice's gate and one
attempt per head commit, independent of whether the notice was
already published, so Auto-merge turned on after a commit was announced ready
still merges it. The claim row carries a token, `autofix_events.claim_token`,
and a withdrawn claim is matched on it rather than on the item id alone;
`Storage::automerge_armed` (same request, Auto-fix on, not
paused, Auto-merge on) is checked again immediately before the forge's merge
call, so turning either off, a pause or a rebind during the poll cancels the
merge silently - and withdraws the claim it bought
(`Storage::release_autofix_claim`), because keeping it would retire that commit
for good: a later poll would claim nothing and never merge while the request
still reported "ready to merge". The ready notice itself is left in place, so a
re-armed merge does not publish it again. The result is a prompt-less `merged`
or `automerge_failed`
notice; a refused merge carries the forge's redacted reason and is announced
once per commit. A refusal (a `200` that did not merge, or a 405, 406, 409 or
422 answer) is not asked again for that commit for 30 minutes
(`MERGE_REFUSAL_COOLDOWN`, held per watcher process); a transient failure (5xx,
timeout) is retried on the next poll. A GitHub 405 that names the merge queue
adds the request to the queue instead (GraphQL `enqueuePullRequest` with
`expectedHeadOid` set to the polled head commit). Auto-merge is checked again
after the node-id lookup, right before the mutation. A merged or queued claim
is settled (`Storage::settle_autofix_claim` clears its token), so the
stale-claim sweep never withdraws it, and a prompt-less `merge_queued` notice
is published once. **Merge it** reports the
same outcome. Turning Auto-merge on also turns
Auto-fix on (only a watched binding gets a ready verdict) and wakes the
watcher; turning it off leaves Auto-fix as it is. The Auto-fix panel card of a
request with Auto-merge on leads its second line with `auto-merge on`, and
`autofix_status` reports `automerge`. Auto-merge acts only on a running
binding's ready verdict, so while Auto-fix is paused the card says
`auto-merge held` instead, and the session menu row reads
`Auto-merge: on (held until Auto-fix runs)` while Auto-fix is off or paused.
An open request's card also carries a status line from the watcher's last
poll: the forge's merge state and verdict (`CLEAN, mergeable`,
`BLOCKED, mergeable`; GitLab's `detailed_merge_status`), the head commit's
checks (`checks 13/13 pass`, `checks 11 pass, 2 running`; GitLab shows the head
pipeline, `pipeline success`) and the review threads others left open
(`0 unresolved threads`). The poll stores it in `session_requests.forge_status`;
a part the poll could not read is left out rather than shown as zero.
The panel's tab counts watched and paused requests (`Auto-fix (2)`). Its empty
state offers `/autofix bind` for a session with no bound request and
`/autofix on` for a bound session whose Auto-fix is off. A request whose
wake-ups or attempt counts could not be read says
`Wake-up history could not be read` and shows no counts; one that was never
woken has no wake-up section. A merged or closed request's badge names that
state instead of its Auto-fix mode. `/autofix on|off` clears `autofix_panel_read_at`, so the panel is
re-read at once. The panel is re-read every 2 s while it is shown and every
15 s while it is hidden (the status bar's Auto-fix line reads the same view);
each request's attempt counts are one grouped query
(`Storage::autofix_attempts_by_kind`). A card's right-click menu (or
`Shift+F10`) offers **Open session**, **Resume Auto-fix** on a paused request
(a switched-off one has no card) (`App::resume_autofix`, the same as `/autofix on`), and
**Remove**. `/autofix merge on|off` sets Auto-merge, as the session menu's
`Auto-merge` row toggles it.


Each new item is stored in `autofix_events` once it has woken the session, so a
restart neither loses nor repeats a trigger, and a second codemason process
that loses the insert race does not wake the session again. The preliminary
read only shapes the prompt: the dedup scope is applied *again* inside the
recording write, whose transaction is `BEGIN IMMEDIATE`, so two polls landing
either side of a push cannot both see the same item as fresh and both record
it under their own head commit. How far back an
item is looked for depends on what it describes: a job, check run, status or
conflicting branch is a result about one commit and is new again on the next
commit, while a review comment, review or conversation comment is a request
from a person and is reported once for the life of the binding - deduping
those per commit re-presented every comment the agent had just answered as new
each time it pushed, spending the attempt cap on an `isOutdated` note until
Auto-fix paused. That history belongs to the binding rather than to the
session: binding a *different* request (a different forge, host, repository or
number) clears the session's `autofix_events` rows in the same transaction, and
so does removing the binding, so a session rebound between two hosts that both
have `note:501` - or unbound and then bound to the second host - sees that
host's note, and the attempt streak - keyed the same way - starts again.
Re-binding the request already bound keeps the history. Each kind with new
items
publishes `Event::AutofixTrigger { session_id, kind, summary, prompt, request }`,
where `request` is the `RequestIdentity` (`forge`, `host`, `repo`, `number`) the
wake-up was computed against. The handler drops a wake-up whose identity is no
longer the session's binding (`App::autofix_binding_is`), because a background
bind, `/autofix bind` or an unbind can land between the poll and the handler and
delivering then would put the previous request's CI failure, reviewer text and
branch into a turn about the new one; an unreadable binding counts as "not this
one", for the same reason an unreadable Auto-fix state counts as off. The
GUI sends the prompt to the session as a user message, or queues it when
the session is busy or its `/spec impl` run is paused (see 16.4); the queue
obeys the same capacity as a typed submission
(`inputqueue` FR-004/FR-015), so an unresponsive session does not collect
wake-ups without bound, and a wake-up dropped for want of room is named in
the Auto-fix status line rather than discarded silently. A session that is not
open is opened in the background. A background session is marked unread and the
`on_notification` hook runs with `CODEMASON_NOTIFICATION_KIND=autofix`. The
prompt names the request, branch, commit and details, and tells the agent
never to merge or force-push, and to resolve the review threads it has
addressed; pushing still goes through the session's permission mode. For a
review wake-up the prompt's definition of done is not the pushed commit: it
asks the agent to reply on each review thread with a line saying what it
changed and then to resolve that thread, naming the forge's own tools
(`github_reply_review_thread` / `github_resolve_review_thread`, GitLab's
`gitlab_reply_to_discussion` / `gitlab_resolve_discussion`) and the parameter
each takes. The id that names the conversation travels with the comment: an
inline review comment is quoted with the review thread's node id as
`thread_id`, and a GitLab note with its discussion id as `discussion_id`, so
the follow-through is possible from the prompt alone. Both the location the
commenter's path gives and the ids are folded onto one line and escaped before
they join the header, so a repository path holding a backtick and a newline
(git allows both in a file name) cannot close the code span and add a header
line of its own above the quoted body. A comment with no thread to resolve - a
review body, a PR conversation comment, a GitLab discussion reported as not
resolvable - is answered on the conversation instead. An *inline* comment
whose id could not be read is not one of those: the review-thread walk may
have failed or stopped at its budget, and the comment it leaves behind is
still on a thread the reviewer is watching, so the ask sends the agent to
`github_get_pr` (which lists the request's review threads with their node ids)
and reserves `github_comment_issue` for a review body or a conversation
comment. `gitlab_resolve_discussion` reads a `resolved` value that is not a
boolean as a caller error instead of defaulting it to `true`, so
`"resolved": "false"` can no longer resolve the discussion it asked to reopen,
and a discussion holding no resolvable note is reported as having no state to
set rather than read as success. It also
tells the agent to **end the turn** when the work is done or there is nothing
to act on, because the watcher polls the request and wakes the session again
when CI fails, the branch conflicts or someone comments - a wake-up whose
problem needs no action must stop, not start watching for the next change
itself (`gh run watch`, `gh pr checks --watch`, a sleep or a polling loop).

After `vcs.autofix.max_attempts` (default 3) wake-ups of one kind at one
head commit, the next one pauses Auto-fix instead (amber dot on the sidebar row) until
`/autofix on`, which restarts the attempt count; items already acted on
are still not reported again. The cap is counted per kind, but the pause it
triggers stops the **whole binding**: every kind stops being polled for a
wake-up, not only the one that tripped it, because a request whose CI has
already exhausted its attempts is not one whose review comments should keep
spending them. The pause notice names the kind that tripped it
(`PR #12 auto-fix paused: CI failed after 3 attempts; needs you`). The items that
tripped the cap are recorded before the pause, so resuming with `/autofix on`
does not re-wake the session about the unchanged commit - only genuinely new
work at that commit, or a new commit, does.
The per-commit count restarts on every push, so it alone cannot stop an agent
that pushes on each wake-up ("CI red, push, CI red" for ever). A second cap,
`vcs.autofix.max_total_attempts` (default 25), counts the request's wake-ups of
every kind across all its commits since Auto-fix was last turned on (ready
notices are not wake-ups and do not count); reaching it pauses the binding the
same way (`PR #12 auto-fix paused: 25 wake-ups since it was turned on; needs you`
when only this cap tripped), and `/autofix on` restarts it too. It is a counter on
the binding (`autofix_wakeups`), not a count of `autofix_events`, so the history
prune cannot lower it; it is checked again inside the recording transaction, so
two watchers cannot both spend the last attempt. A poll that has already woken
the session does not pause it for a later kind in the same poll: the pause
waits for the next poll, so the wake-up just sent is not dropped.
A tick that runs out of its budget defers the bindings it has not reached, and
the next tick starts at the first one it deferred, so a slow forge cannot keep
the same requests at the end of the watch list unpolled tick after tick.
A poll that cannot read the forge (a 5xx, a rate limit) backs the binding off
instead of asking again next period: the wait doubles per consecutive failure
up to an hour, or is the forge's own `Retry-After`/`x-ratelimit-reset` when it
sent one, and it is cleared by the first poll that reads the request. The
deferral is named in the watcher's reported problems.
A merged or closed request is reported once - the notice is an `autofix_events`
row, so two processes polling one database announce it once - and no longer
polled; the binding stays so `Open PR/MR` still works. A state the parse does
not recognise is **closed**, on both forges (`from_github` and `from_gitlab`
read only the states each forge sends: `open`; `opened`/`locked`, `merged`,
`closed`), so an unreadable field or a state a newer forge introduces never
keeps a finished request in the poll set. The status bar shows
the focused session's latest Auto-fix summary, e.g. `PR #67 auto-fix: CI
failed (attempt 2/3)`, as an assist chip in a fixed-width slot - the slot is
sized for the widest count line, so a wake-up summary that quotes a forge's own
words is cut with an ellipsis there instead of taking a second row from the
bar, and the hover holds the whole line; pressing the chip brings the Auto-fix
pane to the front (`UiCommand::AutofixPanel`); `/autofix status` shows the
binding, on/off/paused,
last poll, last trigger and attempt counts, and says
`Session archived: nothing is watched until it is restored` for a binding whose
session is archived, which the watcher skips - without that line `Auto-fix: on`
would describe a watch that is not happening. `Pinned` stays listed while the
sidebar is filtered, as the drag-to-pin drop target. GitHub review comments come
from the REST API, which has no resolved state, so each comment wakes the
session at most once. After every poll the watcher stores a heartbeat
(`autofix.watcher` setting: pid, start and last-poll times, interval, attempt
cap, counts and poll problems); the `autofix_status` tool reads it together
with the bindings. Polling is per request; it is not batched per
repository and does not use ETags.

**Pull request review** (spec `prreview`, section 18.11). With
`vcs.review.enabled` true, codemason reviews a GitHub pull request the way
Copilot code review does and posts one `COMMENT` review: a summary body and one
inline comment for each finding, with a GitHub suggestion block where the
reviewer supplied replacement text. `/review on` / `/review off` switch it,
`/review model <provider>/<model>` (or `model default`) chooses the model, and
`/review [<number or URL>]` reviews a pull request on demand, the session's own
binding when no argument is given; `/review status` shows whether it is on, the
model in effect and the last recorded review of the binding. With the feature
off no review is started and a review request answers with the command that
turns it on. A watched GitHub pull request that is open, from a branch of the
same repository and has no recorded review is reviewed once, automatically,
when Auto-fix first polls it (FR-012); a fork's pull request is reviewed only
when the user asks with `/review`. While an automatic review is due or running
the ready verdict and Auto-merge wait (`cannot report ready - an automatic
review is due` / `a review is running`), and once it has posted, an unresolved
thread from a recorded review holds them the way any other unresolved review
thread does (FR-032, FR-033). Every review announces its outcome in the session
that started it: a notice naming the finding count and review URL, or the
reason it failed (FR-014).

### 6.1d Tabs in windows of their own

`Session map`, `Diff`, `Sessions`, `Context`, `Auto-fix`, `Log`, `Tasks` and `Memory`
(`PaneId::can_tear_off`) can each be shown in a window of the desktop, one window per tab.
`Prompt` and `Queue` cannot. The left column that holds these tabs, except `Session map` and
`Diff`, stays in the main window: it cannot be moved or floated, and one that an older
version saved as floating is docked when the layout is loaded. `Transcript` and `Workflow`
never leave the main window: they open a window for what they show, the selected session
(6.1e) or the open workflow (6.1f). The window of a tab shows what the tab would show, so it
follows the session selected in the main window, and its title is the tab's title.

**Opening** (`Shell::tear_off`):

- Drag the tab and let go outside the main window. While the pointer is outside, a
  label says `Let go to open in its own window`. `Esc` cancels the drag and does nothing
  else; a dialog that opens ends it. X11 and Windows do not report a release outside, so
  there the window opens when the pointer leaves the main one.
- `Move to own window` in the tab's right-click menu. For the tabs of the left
  column it is the only entry (`dock_tabs`).
- `Move <tab> to Own Window` in the command palette (`window.diff`, `window.sessions`,
  `window.context`, `window.autofix`, `window.log`, `window.tasks`, `window.memory`,
  `window.session_map`; no default keys). `Diff` needs an open diff.

The window opens where the tab was let go, or beside the main window. On Wayland the
desktop chooses the place.

**Bringing back** (`Shell::bring_back`): closing the window puts the tab back where it
was, in front. `Bring All Tabs Back` (`window.bring_back`) closes all of them and the
windows of sessions (6.1e), and brings back at most one workflow (6.1f). Closing
the diff closes its window. The windows are not opened again after a restart:
`gui-layout.json` holds their tabs in the main window. Hiding the sessions sidebar leaves
the windows open; closing the main window ends the app and closes them.

**Keys:** the shortcut of a tab that has a window (`Alt+L`, `Alt+C` and so on) raises the
window every time. When the desktop does not give it the focus within 0.3 seconds, the
window asks for attention instead, as `winit` cannot focus a window on Wayland. From these
windows `Alt+1` and `Alt+2` go to the main one. What is
typed in a panel window never reaches the prompt and answers no question. The shortcuts
work there, except while a permission request, a rollback offer or a context, session or
tab menu is open in the main window, or while a compaction or the external editor locks
the prompt (`dialogs::is_in_front`). `Esc` stops no turn there, but `Ctrl+X` without a
selection stops a running one, as in the main window.

**The session list:** in the window of `Sessions` the keys go to the list
(`Shell::route_list_keys`), and the menu of a row opens there. Typing in another window
takes the keyboard from the list. A session chosen there opens in the main window, which
comes to the front. `Alt+S` raises the window and does not hide the list while it has one.

**Dialogs** open in the main window, which is raised, or in the window of the session where
they were asked for (6.1e). Meanwhile the panel windows are dimmed, take no input and say
where the answer is wanted, such as `Waiting for an answer in the main window`
(`dialogs::blocks_panel_windows`). Permission requests, rollback offers and context menus
do not dim them.

**Drawing:** each window is an egui deferred viewport, which draws by itself with the same
`App` (`shell/panel_windows.rs`, and `shell/windows.rs` for what all windows have in
common; `PanelWindows` holds the list). Its callback reaches the
shell through `SharedShell` (`shell/shared.rs`), which is what eframe runs. The pane is
out of the dock layout meanwhile. The `App` is told which panels have a window
(`App::note_panels_in_windows`), so that they stay up to date.

**While the main window is not drawn:** a desktop can stop drawing it, as GNOME does while
it is minimized or covered. `Shell::logic` still runs then and wakes the panel windows.
They show what is new, take input, change their titles and run the App's own shortcuts
(`Shell::go_on_without_main`). The rest waits for a frame of the main window
(`Shell::follow_panel_windows`):

- A panel window that is closed is minimized, because Wayland cannot hide a window. When
  the main window is drawn again, it goes away and its tab is back.
- The main window is called for when something needs it: a dialog, a session opened from
  a panel window, a tab in the main window, or a new panel window. A program cannot
  restore it on Wayland, so there it asks for attention.

**Limits:** with the main window maximized on a single screen there is no place outside
to let go. The top edge of a
tab strip drags the whole group, and the group of the left column stays. The menu and
the palette work in both cases.

### 6.1e Sessions in windows of their own

A session can have a window of its own with its transcript, queue, prompt and a short
status line. Design: `docs/superpowers/specs/2026-12-24-tear-off-tabs-design.md`, part 2.

- **Opening** (`Shell::open_own_window`). As for the tabs of 6.1d: drag the `Transcript`
  tab and let go outside the main window, `Move to own window` in its right-click menu,
  where it is the only entry, or `Move Transcript to Own Window` in the command palette
  (`window.transcript`, no default key). The selected session gets the window. The tab
  stays in its place (`PaneId::can_ask_for_window`, `is_fixed_tab`), and cannot be moved
  inside the main window. In the window of a session, the entry of the palette goes to
  the prompt there. A session that is not stored yet is stored first and keeps its draft and
  attachments; if that fails, no window opens and the status line says why. A session
  that has a window gets no second one: its window is raised. No window opens while a
  dialog or a question is in front; one that comes up ends the drag and closes the menu, and
  so does the selection of another session.
- **The title** is `codemason - <session name>`, with `(answer needed)` while a permission
  request, a question, a plan, a rollback offer, a force-cleanup or the list of a research
  waits in that session. It changes also while the window is minimized, or the main one is
  (`Shell::logic`).

- **The session of a window** (`app/session_windows.rs`). `App::open_session_window` and
  `close_session_window` keep the list of sessions that have one. `App::enter_session`
  makes the session of a window the current one while the window draws or takes input, and
  `leave_session` puts the selected one back, which it finds by its id, so the selection
  may change in between. Events and polls of parked sessions use the same swap. Each
  window has its own status line, `/` and `@` menus, context menu, text selection and
  queue menu. What the menus offer is kept per folder, so that typing reads no files,
  except the folder that the `@` menu opens. A command borrows the services of the
  session's project (code index, specs, agents) and gives them back at its end.
- **The queue and the unread mark.** A session with a window counts as selected for its
  queue: a queued command runs at its turn. It is read, and sends no notification, while
  its window has the keyboard (`App::note_focused_window`). A queue that stopped for a
  request to the main window, for an open dialog, or because nothing showed its session
  goes on by itself once that is over (`App::queue_can_go_on`).
- **Where a command acts** (`app/command_place.rs`). `App::command_place` and
  `action_place` give every command, subcommand and action a place. `Session` and `App`
  run at once in the window. `Selects` (such as `/session new`) and `Panel` (such as
  `/log`) become a request: the main window selects the session of the window and runs the
  command there (`take_main_requests`, `run_main_request`). A request that changes nothing
  leaves the main window as it was, and its message is in the window. A panel asked for
  from a window is shown, never hidden. Tests fail when a command has no place.
- **The window** (`shell/session_windows.rs`). `Shell::tear_off_session`,
  `tear_off_transcript` and `bring_session_back`. While the selected session has a window,
  the main transcript says `This session is open in its own window`, with `Show window`
  and `Bring it back`, and what is typed there changes no draft. Closing the window keeps
  draft, attachments and queue, and does not change the selection. The window closes when
  its session is closed, archived or deleted. egui state of the prompt and the transcript
  is kept per window (`window_slot`).

- **Questions and dialogs** (`shell/dialog_home.rs`, `app/dialog_opener.rs`,
  `app/app_dialog.rs`). A permission request, a rollback offer, a force-cleanup and the list
  of a research to be checked (`dialogs/research_review.rs`) are shown in the window of
  their session and block only that. A dialog that exists once in the app opens in the
  window where it was asked for, its home, and its choice is for the session there. Every
  other window is dimmed, takes no key, and says
  `Waiting for an answer in "<title of the home>"`; a click raises the home. A dialog that
  comes up by itself opens in the main window. The dialog of a queued command opens where
  its session is shown, and that window asks for attention but takes no focus; while a
  dialog is open, a queued command waits.
- **Dialogs bound to a session.** A dialog that acts on the current session or its folder
  (such as the model picker, `/memory clear`, the plugin store, the connector store, whose
  connectors install into or remove from its project, or the swarm dialog) is open only while
  its window shows the session it was opened for. When the home closes, or another session is selected under it, it closes
  and does nothing. It moves to the main window if
  that shows the same session. The others, such as the question before quitting, move there
  always; so does the palette, whose choice runs in the session that its window shows
  then. `App::closer_of_bound` and `Overlay::closer_of_bound` say which are bound.
- **Unseen input.** No key and no click of the frame in which a question or a dialog comes
  up answers it, also when it takes the place of another one. The answer delay of a
  permission request starts when its card is drawn; one that is out of view has not been.

- **Files** (`shell/file_answers.rs`, `platform/files.rs`). A file dialog starts in the
  folder of the session that asks for it, and the answer goes to that session
  (`app/session_origin.rs`), also when another one is selected meanwhile, when its window
  opens or closes, or when it is stored only then. If the session was closed, nothing is
  attached and the log names the files. `Open` and `New` stay with the main window. The
  question whether to trust a folder is bound to the session that has chosen it: it is
  asked where that session is shown, and waits while it is not shown (the log names the
  session) or another dialog is open. A dialog that a session's window asks for has no parent window, and opens also
  while the main window is minimized.
- **The clipboard.** `Ctrl+V`, `Ctrl+Shift+V`, `Alt+V`, `Paste` in the context menu, and
  copying act in the window where they were asked for.
- **`/editor`** locks only the prompt of its session. There is one editor for all windows:
  a second request says `[warn] the external editor is already open` until it closes. The text goes to the
  draft of its session, wherever that is by then; a file that was chosen or dropped for the
  session meanwhile is attached after it. If the session was closed, the prompt file stays and the
  log names its path.
- **Dropped files** (`files::take_dropped`). Files and folders that are dropped on the main
  window or on a session's window are attached to its session as the prompt's `+` menu does.
  Nothing happens under a dialog, a right-click menu or the menu of the queue, or in the
  main window while its session has a window. The `/`, `@` and `+` menus do not stop it.
- **Drawing.** A session's window asks for no frame while nothing changes in it, except for
  its cursor, which blinks until 10 seconds after the last input there. But each frame of
  the main window, and each pass of its `logic` without one, redraws every session's window
  (`wake_panel_windows`), whether something has changed there or not. An idle app has such
  frames too: twice a second while the cursor blinks in the main window (`text_cursor`
  stops it 10 seconds after the last key, text or click there; it then stays visible),
  every 20 seconds while the session list is shown (its look for pull requests), and every
  3 seconds while the Workflow tab or a workflow window shows a run
  (`App::next_periodic_due`). Each window draws its transcript from its own cache, so that
  only a streamed reply is rendered again, as a whole. `benches/bench_session_windows.rs`
  measures it.
- **Not included.** The windows are not opened again after a restart; the sessions are. A
  window cannot be dragged back into the main one, and the terminal frontend has none.

### 6.1f Workflows in windows of their own

Several workflows can be open at once: one in the Workflow tab, and one in each window.
Design: `docs/superpowers/specs/2026-12-24-tear-off-tabs-design.md`, part 3.

- **Opening** (`Shell::tear_off_workflow`). As for the tabs of 6.1d: drag the `Workflow`
  tab and let go outside the main window, `Move to own window` in its right-click menu, or
  `Move Workflow to Own Window` in the command palette (`window.workflow`, no default key).
  What is open in the tab gets the window, and the tab stays, empty, for the next one. An
  empty tab gets an empty window, in which a workflow can be opened too. Each workflow has
  its own file and run, side, undo history, zoom, selection and questions, and keeps them
  when it moves (`workflow_slot` keeps what egui remembers per workflow, not per window).
- **The title** is `codemason - <workflow>`: the open file or the workflow of the run,
  whichever side is shown, or `codemason - Workflow` without one. On the `Edit` side `*`
  follows the name while there are unsaved changes. While the workflow asks something, or
  its `Run` side shows a run that waits for an approval, the title ends with
  ` (answer needed)`, also while the window is covered or minimized. That follows the run as
  it was last read or reported, so it holds for a run that waited before the app was
  started, and for a decision made in another process. When such a run begins to wait, the
  window asks for attention once, as for a question that comes up by itself.
- **The workflow of a window** (`app/workflow_windows.rs`). The `App` has one current
  workflow, at rest that of the main tab. `App::enter_workflow` makes that of a window the
  current one while the window draws, takes input or adopts a result, and `exit_workflow`
  puts the other one back. The selected session does not change with it.
- **Session and folder.** A window keeps the session and the folder that were selected when
  it was opened: files are found, made and run in that folder, and a run started there asks
  its permissions in that session. The main tab follows the selection. A session that is
  not stored yet is stored first; if that fails, the window opens all the same.
- **When that session is closed,** the window stays, and editing and saving go on. `Start`
  is refused: `The session of this workflow is closed, so nothing was started.` Once the
  session is open again, a run can be started.
- **One file, one place.** A file is open for editing once. `/workflow edit <name>`,
  `/workflow new <name>` and the start screen look first whether the main tab or a window
  has it, by any path or symbolic link. That one comes to the front with its `Edit` side,
  and what is open in the place that asked stays, without a question. A run can be shown in
  several windows. `/workflow view <run>` brings a window to the front only if that shows
  this run on its `Run` side; otherwise the main tab shows it. Without a name or a run,
  `edit` and `view` always use the main tab, as `Edit Workflow`, `Show Workflow Run` and
  `Alt+2` do.
- **Questions** (`dialogs/workflow_editor.rs`, `dialogs/workflow_cancel.rs`). Unsaved
  changes, a changed file, the start of a run and `Cancel run` are asked in the window of
  the workflow and stop only that one. Those of the main tab stop every other window, as
  a dialog does. While a dialog elsewhere stops the window, its question waits. A question
  that comes up by itself takes no focus: the window asks for attention. No key that is
  held down, and nothing typed or clicked before the question was seen, answers it.
- **Closing** (`App::close_workflow_window`). The workflow goes back to the main tab if
  nothing is open there, and follows the selection from then on. What was asked for in the
  window and not done yet, such as opening another file or the question before a run, is
  withdrawn, as it was meant for the folder and session of the window. If the main tab is
  not empty, the workflow is closed, after the question about unsaved changes and once a
  save or a start that runs is done; if that fails, the window stays. A run goes on when
  its window is closed. A run that a person has opened in the main tab
  counts as open there while the tab shows its `Run` side, also when it has ended; one that
  the tab shows by itself does not. A note typed for an approval in the main tab always
  counts.
- **`Bring All Tabs Back`** puts the workflow that was torn off last back if the main tab is
  empty. The others keep their windows, because they would have to be closed. The status
  line says `1 workflow stays in its own window` or `<n> workflows stay in their own
  windows`.
- **Quitting** (`app/quit_workflows.rs`). If only the main tab has unsaved changes, they are
  asked about there (19H.8). If one in a window has some, one question,
  `Save your workflows before you quit?`, names all workflows with unsaved changes, with
  `Save all`, `Discard all` and `Cancel`. The quit confirmation follows. If a save fails or
  a file has changed on disk, the app stays open and each workflow concerned says why. The
  first of them, with the main tab before the windows, comes to the front with the keyboard,
  and the windows of the others ask for attention. If a save or a start runs
  in a window, the quit first waits until none runs anywhere, and the status line says
  `Quitting once the workflows are saved or started`. If one of those fails, the app stays
  open too, but nothing takes the keyboard, as the person can be typing: the main tab
  comes to the front without it, and the windows only ask for attention. A later save does
  not make up for a run that did not start. The question and the confirmation are in the
  window where the person quit, if that is the main one or that of a session. A workflow
  or panel window draws no dialogs of the app, so quitting there asks in the main window.
- **Keys, dialogs and drawing** are as in 6.1d: the editor's keys act on the workflow of the
  window, and the other shortcuts on the main window. An idle window asks for no frame,
  except that a run it shows is read every 3 seconds; each frame of the main window redraws
  the others, as in 6.1e.
- **Limits.** The windows are not opened again after a restart. A window cannot be dragged
  back into the main one; it is closed. A note typed for an approval is lost without a
  question when its window is closed while the main tab is not empty: only the file counts
  as unsaved. A file with two hard links counts as two files, because files are compared by
  their path. `/workflow edit <name>` in the window of a session selects that session in the
  main window also when another window has the file, because that is known only once the
  file was looked up. The terminal frontend has no such windows.

### 6.1g Session map

The `Session map` tab shows all active sessions, their agents, pull requests, loops and
spec runs as one picture, says what waits for the person, and goes there. Design:
`docs/superpowers/specs/2026-12-26-session-map-design.md`. The state is
`codemason_app_core::session_map`, the pane `panels/session_map.rs`.

- **The tab.** Beside `Workflow`; it can be moved but not closed, and a saved layout gets it
  once. `view.session_map` brings it to the front and `window.session_map` gives it a
  window (6.1d); neither has a default key. Its title is `Session map`, or
  `Session map (N waiting)`, and stays current while the map is hidden or paused
  (`App::count_changed_waits`).
- **Cards.** One box for each project, in the order of the sidebar, or `No project`. A
  session has its title, branch and state: `working`, `working in a loop`, `working on a
  spec`, `needs you: ...`, `waits for Auto-fix on #N`, `finished, unread`, `failed` or
  `idle`. Below it are its agents and teammates, of the finished ones the 3 newest. To the
  right are its open requests: `Auto-fix paused`, `conflict with its base`, `checks failed`,
  `checks running`, `ready to merge`, `open` or `state unavailable`. `checks running` and
  `ready to merge` are known only for a request that Auto-fix watches; any other without a
  problem is `open`.
- **Workflow steps.** A step that is an agent has its card below the session where the
  permission requests of its run are answered: where the run was last started or continued
  in this process, or, while that session is not open, where it was started first. For a run
  started in a window (6.1f), that is the session the window was torn off from. A command
  step has no card: that session is `working` while the command runs, and `needs you` when it
  asks for permission.
- **Workflow approvals.** A run that waits for an approval waits on the map, once, however
  many of its steps wait. It has no card; that of its session says `needs you: approval` (or
  `2 approvals` for two runs), or `working, needs you: approval`, with how long the longest of
  them has waited, and has the button `Open workflow`. After a failed turn it says `failed,
  needs you: approval`. Where such words have no room, the card draws fewer
  (`words::short_state`), such as `needs: permission, approval`. The runs are read from storage
  (`Storage::waiting_workflow_runs`): when a run of this process reports something, with each
  update of the map and with each refresh of the sidebar. So a run from before the start
  waits too, and one of another process, such as `codemason workflow run`. A decision made
  in another process shows with the next update; while the map is hidden or paused, the
  number in the title follows it with the next refresh of the sidebar. A run whose session
  has no card, because it is archived, its project is hidden or there is none, is counted
  and is reached with `Go to next waiting (N)`.
- **Jobs.** The session of a job that was made in the app (19F.6, `/scheduled`) has a card. It is
  `working` while this process runs the job, also when the session is not open; that can
  take an update or two to appear (`App::poll_active_tasks_reconcile`). Runs of jobs from
  the config file and of jobs that run a workflow are not shown.
- **Lines.** `opened` (session to request), session to agent, `forked from` (dashed) and
  `waits for`: a request waits for another open one of the same repository when its target
  is the branch the other comes from, unless that is the default branch. A fork
  made by an older version has no line.
- **Colours and motion.** Blue is work going on, yellow waits for the person, cyan is
  Auto-fix, red is a failure, green is ready to merge, purple is done and grey is at rest;
  an icon and words always say the same. Dots run along the lines of work in progress, the
  icons of work turn, and the cards of sessions that wait pulse. There are at most 30
  frames a second. While nothing moves the map asks for one frame at each update, which the
  shell's housekeeping follows with another, and for none while it is hidden or paused. The
  cursor of the prompt draws the window, and the map in it, twice a second while it blinks,
  which is until 10 seconds after the last input.
- **Filters.** `Working`, `Needs you`, `Waiting for Auto-fix`, `Open PR` and `Idle`, each
  with its number. All but `Idle` are on at first. `finished, unread` is in the `Idle`
  group, so such a session is hidden at first, unless it has an open request (`Open PR`). One
  whose last turn failed is always shown, also while it waits for something
  (`MapSession::turn_failed`). The filters and `Pause` are not kept after a restart, only the
  rate of the updates is.
- **Updates.** `Update every` 1, 2 (default), 5, 10 or 30 s, kept as the setting
  `session_map_update_secs`. Requests keep the schedule of the forge refresh. `Pause` stops
  the reading and the motion until `Resume`; `Fit` shows the whole map. An update never
  moves the view. Drawing reads no file and no database; only an update does.
- **Loops and spec runs.** A running `/loop` has a card with its goal, what ends it
  (`Done when <command> passes`, `a check finds the goal met` or, with that check off, `the
  agent says so`), steps, tokens and limits. A
  `/spec impl` run has one with its present task, `N of M tasks done` and the next task; a
  paused one says so and counts as waiting. The tooltip has the rest, with what the last
  goal check of a loop said.
- **Loops that can be resumed.** A paused `/loop` has a card with the reason, such as
  `codemason was closed`, and its session says `needs you: loop paused`. A session with a
  paused loop, or with one that ended without reaching its goal and is not acknowledged, is
  always shown, whatever the filters, also when it is not open. The loops are read from
  storage every 10 seconds, and at once when this process pauses or resumes one.
  `Resume` is on the card of a paused loop, beside `Open session`, and on that of a stopped,
  failed or out of budget one, beside `Acknowledged`. It shows the session as `Open session`
  does and then goes on with the loop (`App::resume_shown_loop`). If the session cannot be
  shown, or a dialog waits for an answer, nothing starts.
- **Completion cards.** When a run ends, its card says how (`Loop finished: goal reached`,
  `Spec stopped: <name>`, ...) and counts as waiting until `Acknowledged` is pressed, or a
  new run of its kind starts in that session. It is stored (`session_run_ends`, schema 32),
  so it is there after a restart. A run that still goes on when codemason is closed leaves
  no card. Deleting a session removes its completion cards, and archiving it hides them.
  `Check coverage`, on an ended spec run, shows the report of `/spec coverage` over the map;
  no agent runs and nothing is written to the session.
- **Events.** What Auto-fix, loops and spec runs report is marked on the map for 5 seconds
  when it happens and listed under `Events`: the last 50 since the start. A press on a line
  goes to its session.
- **Going there.** `Answer` is on a session or agent that asks for a permission, an answer
  or a plan, `Open session` on a request with a paused Auto-fix and on a paused spec run,
  `Open workflow` on a session with a run that waits for an approval; with several runs, it
  goes to the one that has waited longest.
  `Go to next waiting (N)` goes through all that waits, the longest wait first. A press on
  a session or an agent goes there too, and one on a request opens it in the browser. A
  session with a window of its own is shown there and the main window stays as it is; any
  other is selected in the main window, with its transcript in front. For an agent it is
  the session in which its question can be answered. While a dialog waits for an answer,
  only its window comes to the front. A jump answers, approves, resumes and acknowledges
  nothing; only `Resume` on the card of a loop goes on with something.
- **Menus.** The secondary button on a session or an agent opens the menu of its row in the
  Sessions pane (`session_menu::open`, `open_agent`), always for that one alone, whatever is
  selected in the pane. It opens in the window of the map and gets its keys there, and
  closes when another window is used or that window is closed.
- **Prompt of an agent.** The tooltip of an agent that works, or that waits for an answer,
  has its prompt (`MapAgent::prompt`), on one line and cut after 400 characters; for a
  teammate that is the first line of its task. Any other agent has no tooltip.
- **Going to a run** (`Shell::reveal_run`). A workflow window that has the run open comes to
  the front with its `Run` side. Without one, the main window shows the run in the
  `Workflow` tab, and selects the session of the run first, because the tab works in the
  folder of the selected session. A session with a window of its own is not selected; if
  the session that is selected then has another folder, the tab can only view the run, and
  the approval is given with `/workflow approve` in the window of the session. A run
  without a session can also only be viewed from another folder, unless a job started it
  (19F.7). The keyboard is on the list of steps, not on `Approve`.
- **Older versions.** `gui-layout.json` names the new pane. A version without the map
  cannot read that layout and starts with the default one.
- **Not included.** What sessions and jobs of another codemason process do: these are shown
  as idle. Only a workflow run of it that waits for an approval is counted, as above.

### 6.1h Loops that outlive the app

A `/loop` is stored in `session_loops` (schema version 34) from its start, after each step
and at each change of state, until it is over. Design:
`docs/superpowers/specs/2026-12-29-saved-loops-design.md`; requirements: `specs/agentloop`.
The code is `codemason-agent::session::{loop_store, loop_resume, loop_capture}`.

- **Paused or over.** A loop pauses with `/loop pause`, when the app is closed, when
  `loop.max_goal_checks` checks found its goal not met, and when the goal cannot be checked.
  It is over when its goal is met, a budget is used up, it fails, or it is stopped with
  `Esc` or `/loop stop`. Nothing resumes by itself.
- **Several processes.** A running loop belongs to the process that runs it, which reports
  every 10 seconds. One that was silent for 60 seconds is paused by any other process, as
  `codemason stopped unexpectedly`. A process that did not look for silent loops for 30
  seconds, as when the computer slept or its window was idle, first gives the others 20
  seconds to report again.
  Resuming claims the row in one transaction, so a loop runs once. A process that lost its
  loop stops at its next step, and until then its calls of tools that write are refused. An
  offer to roll back that was answered in one process is closed in the others too.
- **Resuming.** A paused, stopped or failed loop goes on with its steps and tokens; one
  whose budget was used up gets the same budget once more, from 0. The count of goal checks
  starts again. The agent is told that the loop was interrupted, that files may have changed
  and what the last check said, which is marked as data. It needs a provider, a model and no
  running turn. A resume that is refused shows why, and the offer to roll back is open
  again.
- **Rolling back.** The files from before the loop are kept in one file for each loop in the
  data folder, readable by the user only, until the loop is over and the offer to roll back
  is answered. Each time a loop stops, codemason records the files as it leaves them, and
  compares when it goes on or is stopped. If the loop's offer would undo a change from in
  between, it lists those files and asks once more, with `Cancel` selected
  (`changed_while_paused` in `loop_change_summary`). It compares again when the user accepts,
  since the offer can stay open for days, and asks about what is new. After a crash it is
  not known who changed what, so every changed file counts, and also when the files could
  not be read within a second of closing the app. New files are never removed. If the stored file
  is missing or cannot be read, the offer after a resume says that it goes back to the
  resume only.
- **One for each session.** A new loop is refused while the session has one that is not
  over, also when another process stored it at almost the same moment: then nothing runs and
  the transcript line is taken back. While it is paused, messages are ordinary turns without
  the limits of the loop. A fork gets no loop, a session export does not contain it, and
  deleting the session removes it.
- **Failures of the storage** are logged and the loop goes on. One that cannot be stored at
  its start says that it will not survive a restart.
- **Events.** `Event::LoopPaused` (`loop_paused`: `reason`, `iterations`) and
  `Event::LoopResumed` (`loop_resumed`: `iterations`), also over SSE.

### 6.2 Slash Commands

| Command | Description |
|---------|-------------|
| `/quit` / `/exit` | Ask to exit codemason, naming the open sessions; `Quit` exits, `Cancel` does not |
| `/session` | Multiple sessions: `[list] \| list --all \| list --archived \| new [path] [--project <name>] [--branch <branch>] \| switch <id-or-title> \| close \| rename <title> \| pin \| archive \| unarchive <id-or-title> \| unread [id-or-title] \| fork [id-or-title] \| delete <id-or-title> \| section [<name> \| --none \| new <name> \| rename <name> \| delete [name]] \| help` (specs `MULTISESSION`, `projects`, `SESSIONMENU`) |
| `/autofix` | Pull/merge request binding and Auto-fix: `[status] \| bind [number\|url] \| unbind \| on \| off \| help [topic]`; only `help` accepts an argument, the other subcommands refuse one (spec `SESSIONMENU`, section 6.1c) |
| `/review` | GitHub pull request review: `[<number or URL>] \| on \| off \| model [<provider>/<model>\|default] \| status \| help`; `on`, `off` and `status` refuse an argument, `model` alone shows the model in effect, and with no argument the session's bound pull request is reviewed. Settings live in `vcs.review`, user-global only (spec `prreview`, sections 6.1c and 18.11) |
| `/project` | Projects: `[show [name]] \| list \| add <path-or-url> \| rename <name> \| model <provider>/<model>\|current\|clear \| refresh \| prune \| remove <name> \| help` (spec `projects`) |
| `/provider` | Open provider setup dialog (always allows editing the stored key) |
| `/model` | Select model (jumps to model list when a provider is already configured) |
| `/agent` | Select agent |
| `/agents` | List loaded agents and diagnostics |
| `/websearch show` | Show web-search engine diagnostics (enabled / in-use / failed) |
| `/websearch help` | Show `/websearch` subcommand help |
| `/websearch test` | Test configured web-search backends; the report (like a `/websearch` search's) is queued and shown in the session that ran it |
| `/webapi enable\|disable\|help` | Manage the HTTP REST API |
| `/tools` | List every registered tool or control lazy loading: `/tools list [<filter>]` (alias `show`) prints the registry as a grouped four-column table (Tool, Status, Source, Summary) with a summary line and bundle sections (`git - 19 tools`), the filter naming a bundle, a status word (`sent`, `pinned`, `loaded`, `deferred`, `not sent`) or a tool-name substring (`log`); `/tools lazy on\|off\|auto[:N]\|show\|refresh\|help` sets and persists the lazy-load mode, reports the epoch's counts or starts a new epoch; `/tools help` prints help (spec `metatoolspec`) |
| `/codeindex on\|off` | Enable/disable code index |
| `/codeindex lang <language>` | Filter code index by language |
| `/gcf on\|off\|show\|help` | Toggle GCF token-efficient tool-result encoding; `show` reports state and source |
| `/compact` | Summarise and compact the conversation history (one-shot LLM summarisation; FR-009). `/compress` is a deprecated alias |
| `/memory` | Structured-memory panel and summary: `/memory` / `/memory show` (same), `/memory clear` (a `Yes`/`No` dialog clears this project's memories), `/memory help` |
| `/db` | Session database: `/db prune [--days N] [--dry-run]` deletes messages older than the retention window (the session row is kept; a real prune arms a `Delete` / `Cancel` dialog that opens on `Cancel`), `/db help` (also the bare form) |
| `/theme` | Switch the window's colour theme while it runs. A bare `/theme` opens the theme picker (Up/Down or a click previews, Enter keeps, `e` opens the editor on the highlighted row, Esc restores); `/theme list` reports the current theme and the catalog; `/theme <name>`, `/theme system`, `/theme dark` and `/theme light` switch directly. The `theme` config key sets the theme at startup (`"system"` when unset or unknown); choosing a theme (`/theme <name>`, Enter in the picker, or the command palette) writes it to the user-global config, so the choice survives a restart. Each picker row's edit button opens the theme editor (edit colours with a live preview; Save, Cancel edit, Reset to default) |
| `/verbosity` | Set how much the transcript shows: `/verbosity low\|medium\|high` (default `low`); a bare `/verbosity` reports it. The `verbosity` config key sets the startup level; `/verbosity` does not write it |
| `/thinking-display` | Set how thinking text shows: `/thinking-display show\|hide\|collapse` (expanded, hidden, collapsed; default collapsed); a bare form reports it. The `thinking_display` config key (`collapsed`, `expanded`, `hidden`) sets the startup mode. Distinct from `/thinking`, which sets the model's thinking level |
| `/undo` / `/redo` | `/undo` removes the last turn from the conversation and the session database and restores the work tree to the snapshot taken before that turn's first tool call; `/redo` puts the messages and files back while nothing has been sent since (section 3.10) |
| `/cost` | Tokens and cost of this session, also after a restart: by provider, sub-agents, the date of the prices and, for Ollama Cloud, the credit left. `/cost refresh` shows the prices in use, `/cost refresh on\|off` switches their daily download (`price_refresh`). Section 21.2 |
| `/stats` | Usage and cost per model across sessions, from the stored costs of the turns: `/stats [--days N] [--project] [--json]`, `/stats help`; `/cost` covers the current session only. A line below the table says when costs are estimates. CLI parity via `cdmn stats` |
| `/desk` | The `DESK` switch (4.8), Linux only: `/desk [status]` shows it, `/desk on` and `/desk windows` open its dialog, `/desk off` turns it off and ends all sharing, `/desk help` |
| `/yolo` | Toggle YOLO mode (`on`/`off` set and persist the state, `status` reports it, a bare `/yolo` toggles; the toggle writes the user-global config, or the `--config` file when one was loaded) |
| `/task` | Toggle the TASKS side panel (also Alt+I); `/task list`, `/task help` |
| `/team create <name>` | Create a team |
| `/team close` | Close current team |
| `/team clear` | Reset current team state |
| `/team delete <name>` | Delete team on disk |
| `/team cleanup` | Tear down current team |
| `/team message ...` | Send team message |
| `/team test` | Run a live self-test of the team runtime, pass/fail per step |
| `/swarm <prompt>` | Decompose prompt into parallel subtasks |
| `/swarm status` | Show active swarm tasks |
| `/swarm cancel` | Cancel active swarm and clean up its team |
| `/swarm save <name>` | Open the active swarm in the workflow editor as an unsaved workflow (19H.11) |
| `/swarm test` | Run a fixed self-test goal as a real swarm (decomposition, ordering, synthesis) |
| `/spawn <agent> <prompt...>` | Launch a detached fire-and-forget background sub-agent from the input line (spec `spawnagent`); not listed by `list_agents`, not awaitable via `wait_agents`, its result never injected back into the chat |
| `/autopilot on\|off` | Toggle autonomous mode |
| `/spec create\|specify\|plan\|tasks\|update\|add\|feedback\|jtbd\|list\|search\|show\|validate\|status\|task\|impl\|coverage\|activate\|deactivate\|delete` | Spec lifecycle and SDD commands |
| `/plugins list\|add\|remove\|enable\|disable\|test\|stores\|marketplace\|help` | Manage sandboxed Codex/Claude plugins; `/plugins list [--verbose]` opens an interactive panel (the plugin table pinned at the top - a fixed column heading and separator - above a scrollable block-cursor list, with the capability blocks listed at the end of the same body; `Up`/`Down`/`Home`/`End` move the cursor, `Space` toggles the highlighted plugin's enabled state (enable/disable, reporting the outcome on a feedback line), and `Esc` closes); `/plugins test` runs an isolated harness; `/plugins codex [query] [--category <name>] [--refresh]` and `/plugins claude [query] [--category <name>] [--refresh]` browse each store's official marketplace with a left-hand category navigator (`ALL` plus the distinct categories the fetched index declares) operated by keyboard and mouse, its own document shape normalised by that store's `StoreProvider`, and each row showing the plugin id, version, the marketplace it came from, and the description; `/plugins stores [--check]` reports each store's effective endpoint and its source, and with `--check` also contacts each store to report availability and plugin count; `/plugins marketplace show` lists the marketplaces configured for both stores in one section each (Codex, Claude) as a name/url/description table; `/plugins marketplace <codex|claude> add <source> [--force]|remove <name>|list` manages additional marketplaces (from an `owner/repo` slug, an SSH remote, an `https://` URL, or a local directory) in the user-global `plugins.stores.marketplaces`, which the two browse panels fetch and merge into the one panel; `/plugins add` accepts a `git+<https-url>#<ref>[:<subpath>]` git source; CLI parity via `cdmn plugins` |
| `/connectors list\|claude\|add\|remove\|enable\|disable\|connect\|disconnect\|auth\|test\|stores\|marketplace\|help` | Manage MCP-backed connectors (named integrations carrying a category, an auth shape, and one or more MCP servers); `/connectors claude [query] [--category <name>] [--refresh]` opens the interactive catalogue browser (the single catalogue surface), which merges the base catalogue endpoint and every marketplace added with `/connectors marketplace claude add`, shows each row's id, category, the marketplace it came from, and its description, and resolves blank descriptions from each entry's own repository manifest off-loop with a `loading details...` title hint; `/connectors marketplace show` lists the marketplaces configured for the Claude catalogue and `/connectors marketplace claude list\|add <source> [--force]\|remove <name>` manages them in the user-global `connectors.stores.marketplaces`; `/connectors test` runs an isolated connect-and-invoke harness; `/connectors stores [--check]` reports each catalogue endpoint's provenance; `/connectors add` accepts a catalogue id, a local directory, a local `.zip`/`.tar.gz`, or an `https://` package URL; CLI parity via `cdmn connectors` (spec `connectors`, section 19C) |
| `/backend [<kind>]` | Open the execution-backend switcher (active backend + each backend's health) or switch to a kind/id directly; `/backend help`. See section 19D (spec `openhands` FR-008) |
| `/sandboxes [list\|stop <session>\|delete <session> [--yes]\|cleanup [--yes]\|help]` | Sandboxes on Kubernetes clusters: with no argument opens the dialog that lists, stops and deletes them. `cleanup` covers archived and deleted sessions, files included. `delete` and `cleanup` only say what they would delete without `--yes`. See section 19D.3a |
| `/security on\|off\|status\|revert\|help` | LLM security-analyzer mode (spec `openhands` FR-006, FR-017). `security-analyzer` is accepted as an alias. See section 19D.7 |
| `/drift [on\|off\|label <value>\|export <path>\|help]` | Drift watcher (spec `driftwatch` FR-011 to FR-013, FR-021 to FR-023). `/drift` shows the mode, address, counts and the last five checks of this session; `on` and `off` set `drift_watch.mode` in the user-global config; `label` labels this session's latest successful check; `export` writes the labelled checks to a new file. `/drift off` also runs during a turn. See section 19G |
| `/scheduled [list]\|add\|remove\|enable\|disable\|detail\|run\|log\|help` | Manage the scheduled jobs of the app and run those of the user config (spec `openhands` FR-013, FR-014, FR-018). CLI parity via `cdmn scheduled` for `list`, `run` and `log`. See sections 16A and 19F |
| `/workflow [list]\|show <name>\|validate <name>\|run <name> [key=value ...]\|runs\|status [run]\|approve <run> [step] [note]\|reject <run> [step] [note]\|answer <run> [step]\|decline <run> [step]\|cancel <run>\|resume <run>\|view [run]\|edit [name]\|new <name>\|help` | Saved multi-agent workflows: write, start, watch, approve, answer, cancel and resume them. `/workflow cancel`, `view`, `edit` and `new` also run while the model is answering; the other subcommands wait for the turn to end. CLI parity via `cdmn workflow`, except `view`, `edit` and `new`. See section 19H |
| `/i18n on\|off\|status\|list\|<locale>\|help` | UI internationalisation: enable translation, set the locale, list installed catalogs (spec `openhands` FR-027) |
| `/queue list\|clear\|next\|help` | Inspect the message input queue (messages and slash commands submitted while the agent executes; spec `inputqueue` FR-013/FR-017 amendment). An entry that starts a turn holds back the ones behind it until that turn has ended, `/plan` and both turns of `/spec add` included |
| `/toolchain list [lang] [--json]` | Language toolchain report |
| `/blueprints help\|list` | List installed team blueprints |
| `/skill help\|list\|<name> [args]` | Load or inspect skill packs: list them, or load and invoke `<name>` |
| `/osinfo show [--no-probe]\|help` | Read-only host OS/hardware report; routes through the `os_info` tool's collector/renderer (spec `osinfo`) |
| `/research create\|list\|show\|search\|cluster\|archive\|delete\|update` | Research commands; `create` supports `--type report\|compare\|track`, `--alternative`, `--property`, `--no-review`, `--from-file`, `--from-url`, `--use-low-relevance`, `--papers`, `--oa-enable`/`--no-oa`, `--max-queries N`, `--max-concepts N`, `--max-findings N`, `--url-cloak`, `--age <SPAN>`, `--site`/`--exclude-site`/`--prefer-sites` |
| `/config show` | Show resolved configuration |
| `/config save` | Snapshot global `codemason.json` to `saves/` (atomic, timestamped) |
| `/config list` | Interactive picker to restore a saved backup |
| `/init config` | Create a default `codemason.json` in the global config directory |
| `/startup` | Show per-stage startup timing instrumentation |
| `/prompt help\|primary [agent]\|subagent [agent]\|list\|<agent>` | Read-only agent system-prompt inspector (no LLM call) |
| `/dirs` | Show configured writable directories |
| `/status` / `/mouse` | UI preferences |
| `/skill` / `/skills` | Load or inspect skill packs |
| `/mcp [status]\|config\|discover\|connect <id>\|disconnect <id>\|remove <id>\|manage\|add` | MCP server status, discovery location report, enable/disable, removal, and the management dialog (`/mcp manage` inspects, enables, disables, removes and adds servers; `/mcp add` opens it on its add form, which writes a validated `mcp.<id>` entry to the user-global `codemason.json`) |
| `/update` / `/update install` / `/update help` | Check GitHub releases for a newer version, install it (SHA-256 verified), or show usage ([section 20](#20-auto-update-mechanism)) |

### 6.3 GUI Component Architecture

```mermaid
graph LR
    App[App State] --> EventLoop[Event Loop]
    EventLoop --> Window[egui Window]
    App --> Chat[Chat Widget]
    App --> Log[Log Widget]
    App --> Input[Input Widget]
    App --> Status[Status Bar]
    App --> Windows[Row-action Confirmation + Output View Legend]
    App --> Dialogs[Permission / Question Dialogs]
    EventBus --> App
```

**Figure 7:** GUI Component Architecture — UI layout and event wiring

### 6.5 Plugin-Store Category and Marketplace Navigators

In the GUI, the Codex plugin, Claude plugin and Claude connector indexes are prefetched at startup into an in-memory store index cache in `codemason-app-core`; the browsers read it (warnings surface on first open), `--refresh` or the footer Refresh button re-fetches it, and a marketplace add/remove refetches the affected index. The GUI presents plugins as a wide three-pane Plugin Store dialog with a Codex | Claude switcher and connectors as a separate Connectors dialog (sign-in badges, requested scopes, credential name, MCP servers); see `docs/superpowers/specs/2026-11-22-marketplace-browser-gui-design.md`.

An install from this panel (`ENTER`, or the GUI's Install button) goes to
the **user-global** plugin store (`~/.config/codemason/plugins/`), so the
plugin is available in every session whatever its folder; the session
folder's project store is used only when no global store resolves.
`/plugins add <source>` still installs into the project store. After any
successful install, removal, enable or disable the `/` menu re-resolves the
plugins' skills and commands (`App::refresh_plugin_command_surface`), so a new
plugin's skills (for example a skill-only Claude plugin) are offered at once,
without a restart.

The plugin-store browse panel opened by `/plugins codex` and `/plugins claude`
(spec `catnav`, `pluginstores` FR-052) splits its inner area into a left-hand
navigator column and the existing result column, and the navigator column is split
**vertically** into a **category navigator** (upper half) and a **marketplace
navigator** (lower half). Each navigator lists the `ALL` sentinel first, then the
distinct non-empty values the fetched store index declares (sorted
case-insensitively, folding case-only duplicates): the categories from each entry's
`category`, and the marketplaces from each entry's `marketplace` label. An index that
declares no category or no marketplace renders `ALL` only for the corresponding
navigator and still browses normally (FR-018). Every navigator row appends the number
of loaded entries under that value as `Name (N)`, counted over the full fetched index
so the count is stable while a query or filter narrows the result list; the `ALL` row
counts the whole index (FR-053). The active category and marketplace are
shown in the panel title (`-- category <name> -- marketplace <name>`) and painted in a
distinct colour; the row under each navigator's cursor carries a block cursor
independent of the result-list cursor.

The category navigator additionally carries an **`Installed` pseudo-category** in
row 1, directly below `ALL` and above the index's own categories (spec `pluginstores`
FR-054). Selecting it narrows the results to the plugins already present in the store
scan, matched on the plugin id rather than on a declared category, so an installed
plugin that declares no category still appears; the row's `Name (N)` count is the
number of loaded entries the scan matches. It composes with the query and marketplace
filters like any other navigator row, and `c` clears back to `ALL`.

The panel has three focusable panes and is fully operable by keyboard: `Tab`/`BackTab`
cycle focus forward/backward through the result list, the category navigator, and the
marketplace navigator; `Up`/`Down` move the focused pane's cursor (moving a navigator
cursor applies the highlighted value on the same keypress and scrolls that navigator to
keep the cursor visible); `Enter` over a navigator
applies the value and hands focus back to the result list (never installing),
and `c` clears the focused navigator's filter to `ALL`. Mouse input is an additive
convenience: a
left-click on a navigator row selects and applies it and focuses that pane, a
wheel over a navigator scrolls its viewport without changing the active filter,
and a left-click on a result row moves the result cursor while keeping the active
filters. Every mouse path is a convenience over the keyboard path, so a terminal
without mouse reporting still reaches every value (FR-023), and no navigator
path ever installs, downloads, or executes plugin JavaScript (FR-024, FR-025).

Selecting a category or a marketplace re-derives the visible result set from the full
fetched index
in memory, resets the result cursor to the first survivor, and issues no network
request (FR-014, FR-028); the category and marketplace predicates compose with each
other and with the free-text query
(a result is visible only when it matches all active filters). An entry with a blank
marketplace is visible only under `ALL`. A value no fetched entry
declares is never presented as a row and a selection that vanishes after a re-fetch
falls back to `ALL` (FR-027). A `--category <name>` launch argument holds the
requested filter until the index lands, then validates it against the derived rows
exactly like an in-panel selection, reporting an unknown name in the footer while
leaving every row visible (FR-022).

Each result row renders the plugin id, its version, **the marketplace the entry came
from**, and its description, and the panel clamps to a 140-column ceiling (a third wider
than the original 100) so the marketplace column has room. The marketplace column names
the added marketplace an entry was fetched from (the `name` it was added under, matched by
resolved URL), or the store label (`Codex`/`Claude`) for the store's base endpoint, so a
merged multi-marketplace panel shows each row's source (FR-048). The marketplace and
description columns share the flexible remainder, so a longer marketplace name is shown
in full when the terminal has room and clipped without pushing the fixed id/version
columns or the one-column installed lane off the row when it does not. That lane sits
beside the `> ` cursor gutter and carries a bold green `*` on a row already installed;
every other row paints a blank there so the columns stay aligned.

The panel's bottom inner row carries a **search box** (FR-051): a leading `search:` label,
the live filter field, and a right-aligned `[x] clear` button. The field mirrors the
browser's query byte-for-byte, so the box and the result filter cannot drift; a query
wider than the field is clipped from the left so the newest characters stay visible. A
left-click on the clear button clears the search filter through the same in-memory path
as the keyboard editor, restoring the full result set while leaving the active category
untouched; the button is inert when the query is already empty. A row too narrow to hold
both the label and the button drops the button rather than squeezing the field below a
usable width. The panel is framed with the same Unicode box-drawing borders every other
panel uses, over a plain-ASCII body.

A vendor marketplace is a *listing* rather than a native index: the Codex catalogue
carries neither a version nor a description, and the Claude catalogue carries a
description but only sometimes a version. After the index lands, the panel resolves each
plugin's `version` and `description` from the plugin's **own manifest**, fetched off the
event loop from the raw URL derived from its install source when that source is a
`github.com` git source - `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/<subpath>/<manifest>`,
with the store's dialect-appropriate manifest name (`.codex-plugin/plugin.json` for
Codex, `.claude-plugin/plugin.json` for Claude) tried first and a bare `plugin.json` as a
fallback. The provider transform (`transform_vendor_entry`) reads what the listing
declares, including the entry's `interface.displayName`/`shortDescription`/
`longDescription`, and leaves an absent version blank rather than fabricating a `0`. The
enrichment (`codemason-plugins/src/store_enrich.rs`) is best-effort and never fatal (a
missing manifest, a transport failure, non-JSON bytes, or an oversized body yields no
update), runs on a bounded thread pool, caches each URL's result (including a negative
result) across opens, and is injectable so the tests run offline. The title shows
`loading details...` while it runs; a version that stays unknown renders an explicit `-`
rather than a blank cell, and enrichment never overwrites a value the index declared.

The result list itself is rendered in ascending alphabetical order of plugin id,
case-insensitively with a byte-wise tiebreak, derived from the id alone rather than the
order the store index declared the entries in or the order the configured marketplaces
were merged (FR-050). The sort is applied when the index lands, before the filter is
derived, so a free-text query and an active category both narrow an already-sorted set
and the survivors keep their alphabetical order. One comparator is shared by every store
surface (`compare_store_ids`/`sort_store_entries` in `codemason-plugins`), mirroring the
connector system's `compare_connector_ids`. The navigator's category rows keep their own
case-insensitive sort, and a case-insensitive category collision (for example `Utility`
and `utility`) keeps the first spelling the index declares, so the result sort never
relabels a category.

### 6.4 Permission Countdown

The permission card displays a live countdown:

- Format: `M:SS` (e.g., `1:45`)
- Shows `EXPIRED` when the 120-second timeout is reached
- The event loop redraws continuously so the timer decrements without requiring keyboard input

---

## 7. HTTP Server & API

### 7.1 Starting the Server

```bash
cdmn serve --addr 127.0.0.1:3000   # --addr defaults to 127.0.0.1:3000
```

### 7.2 REST Endpoints

| Method | Endpoint | Description |
|--------|----------|-------------|
| GET | `/health` | Health check |
| GET | `/openapi.json` | OpenAPI 3.1 document (public, no auth) |
| POST | `/sessions` | Create a session |
| GET | `/sessions` | List sessions |
| GET | `/sessions/{id}` | Get session details |
| POST | `/sessions/{id}/messages` | Send a message (returns SSE stream) |
| GET | `/events` | SSE event stream |
| GET | `/providers` | List providers |
| GET | `/v1/models` | OpenAI-compatible model list (spec `openhands` FR-003) |
| POST | `/v1/chat/completions` | OpenAI-compatible chat completion; `stream:false` returns JSON, `stream:true` returns `chat.completion.chunk` SSE (spec `openhands` FR-003, FR-011, FR-012) |
| POST | `/scheduled/{id}/webhook` | Public webhook of a scheduled job: start a run with the request body as context (spec `openhands` FR-013); `409` while the last run of its workflow is unfinished |
| GET | `/scheduled` | List the scheduled jobs of the config: the backend of the next run, whether a run is `running`, whether it is `waiting` for a person, and with `waits_for_answer` whether for the answers to a form and not for an approval (bearer) |
| GET | `/scheduled/runs/{id}` | List the newest runs of a config job; `standing` is how the workflow run of each stands now: `running`, `waiting`, `waiting_for_answer`, `interrupted` or `{"ended": <outcome>}` (bearer) |
| POST | `/scheduled/{id}/run` | Start a manual run now; `409` while one is live in the same folder, or waits for an approval or the answers to a form (bearer) |
| GET | `/research` | List research items; `?all` (also `?all=true` or `?all=1`) includes archived items, `?q=` keeps those whose name, title, topic or status contains the text |
| POST | `/research` | Create + run a research session of `type` `report` (default), `compare` or `track` (returns `202 Accepted` with `Location` header; `503` when a comparison or tracker has no model) |
| GET | `/research/{name}` | Show one research item (supports `?full=true` for extended metadata) |
| PUT | `/research/{name}` | Replay the item's recorded invocation in the background; `{"type": "track"}` turns a finished report into a tracker (`202` with `Location`; `400` with no recorded invocation, when the item cannot become a tracker, or for `properties` when it is one already; `409` while a run is live; `503` when a comparison or tracker has no model) |
| GET | `/research/{name}/export` | The newest report as `?format=pdf\|docx\|html\|bib\|ris`; `?update=true` for the newest newsletter of a tracker (`404` when it has none, or when `bib` or `ris` finds no list of sources) |
| DELETE | `/research/{name}` | Delete a research item (requires `?confirm=delete-{name}`) |
| GET | `/research/{name}/events` | SSE stream of a research run's events, replayed from the start (or after `Last-Event-ID`) and ended by `done` or `failed` |
| POST | `/research/{name}/cancel` | Stop a research run in progress (`202`; `404` when none is live) |
| POST | `/research/{name}/archive` | Archive a research item (`200`; `404` when there is no such item; `409` while a run of it is live) |
| POST | `/research/{name}/unarchive` | Return an archived item to the list (`200`; `404` when there is no such item; `409` when it is not archived or a run of it is live) |
| POST | `/research/{name}/continue` | Continue a stopped run in the background, with an optional `{"message": ...}` follow-up (a blank message adds none); resumes from its checkpoint when it has one, with the recorded options but without re-reading the recorded seeds, and with clarification off (`202` with `Location`; `400` when a recorded path is outside the project root; `404`; `409` while a run is live) |

#### 7.2.1 OpenAPI Contract and Typed Client (spec `openhands` FR-007)

The full REST surface is described by an OpenAPI 3.1 document served at
`GET /openapi.json`. The document is rendered from a single route table
(`crates/codemason-server/src/routes/openapi.rs::ROUTES`) so it cannot drift from the
served routes; a companion integration test asserts the table and the router agree
in both directions (it scrapes every `.route(...)`/`.nest(...)` literal from
`src/routes/` and probes every documented parameterless `GET` through the live
router). Every protected operation declares the native bearer `security` scheme;
`/openapi.json` itself is served without the token because the document carries no
runtime data or secrets.

The same route table generates a dependency-free typed TypeScript client, checked
in at `docs/openapi/codemason-client.d.ts` and reproduced by:

```bash
cdmn openapi              # print the OpenAPI 3.1 document
cdmn openapi --client     # print the generated typed TypeScript client
```

For `cdmn openapi`, tracing is routed to stderr so the machine-readable stdout
stays clean.

MCP servers configured with the `http` transport (`"type": "http"`, `"url"`)
connect over Streamable-HTTP request/response alongside the existing `stdio`
transport (FR-025).

A server entry's `"type"` is optional and defaults to `"stdio"`, matching the
MCP convention every other client follows: a command-launched server may omit
it, and a missing key loads rather than failing. The same default is applied on
every path that parses a server definition — the `mcp` section of `codemason.json`,
plugin `mcpServers` bridges, and connector `servers`/`remote` entries — so a
definition that declares no transport is a stdio server everywhere. Serde still
serializes an explicit `"type"`, so a config written back names its transport.

### 7.3 SSE Events

The server streams the following event types:

| Event | Description |
|-------|-------------|
| `assistant_chunk` | Token or reasoning block |
| `tool_requested` / `tool_executed` | Tool lifecycle |
| `permission_requested` / `permission_replied` | Permission flow; the reply has the `decision`: `allow`, `always` or `deny` |
| `question_requested` / `question_answered` | Question tool |
| `compression_started` / `compression_finished` | Context compaction lifecycle |
| `subagent_*` / `teammate_*` | Multi-agent lifecycle |
| `agent_notice` | Status messages |
| `research` | Research session events (phase, web capture, synthesis, analysis, steps and settled list of the run, done) — streamed via `GET /research/{name}/events` |

### 7.4 Authentication

The HTTP API uses Bearer token authentication:

```bash
curl -H "Authorization: Bearer $CODEMASON_TOKEN" ...
```

The token is `openai.token`, else `CODEMASON_TOKEN` from the environment. If
neither is set, `cdmn serve` generates a token for that run and prints it to
stderr; every protected route requires it. The webhook
`POST /scheduled/<id>/webhook` is the only unauthenticated action route, and it
requires the job's own secret (`webhook_secret_env`; `Authorization: Bearer <secret>` or
`X-Hub-Signature-256`).

The OpenAI-compatible surface (`/v1/models`, `/v1/chat/completions`) uses the
same bearer token as the native API (FR-024) - codemason runs one server token. The
`openai.token` config key (or the ambient `CODEMASON_TOKEN`) supplies it. When the
surface is explicitly enabled (`openai.enabled: true`) without a token, the
server **refuses to start** rather than serve the surface unauthenticated
(FR-032).

#### 7.4.1 OpenAI-compatible surface (spec `openhands` FR-003, FR-011, FR-012, FR-038)

`POST /v1/chat/completions` bridges the last user message to one
`SessionProcessor` turn and answers in the OpenAI dialect:

- `stream:false` returns one `chat.completion` JSON object (FR-011). Its
  `finish_reason` is `stop`, or `length` / `content_filter` for a reply that was
  cut off.
- `stream:true` returns a `text/event-stream` of `chat.completion.chunk` events -
  an opening `delta.role = "assistant"` chunk, one chunk per assistant
  `TextDelta`, and a terminal chunk carrying the mapped `finish_reason`
  (`stop` / `length` / `tool_calls` / `content_filter`) - terminated by a
  `data: [DONE]` sentinel (FR-012). It names a cut off reply as `stream:false`
  does, also for an ACP agent, whose `MessageEnd` does not say so.

Both paths run every tool call through the same permission layer as a native
request (`auto_approve` is never forced); a tool needing confirmation raises the
ordinary `PermissionRequested` prompt and, with no interactive client attached,
times out to a denial (FR-038).

### 7.5 HTTP API Request Flow

```mermaid
sequenceDiagram
    participant Client
    participant Axum
    participant SP as Session Processor
    participant LLM
    Client->>Axum: POST /sessions/{id}/messages
    Axum->>SP: dispatch message
    SP->>LLM: streaming request
    LLM-->>SP: chunks / tool calls
    SP-->>Axum: events
    Axum-->>Client: SSE stream
```

**Figure 8:** HTTP API Request Flow — REST + SSE lifecycle

---

# Part III: Data & Knowledge Systems

---

## 8. Code Index

### 8.1 Overview

The code index provides fast, local, read-only code intelligence. It is built
on tree-sitter parsing and Tantivy full-text search, with a SQLite metadata
store.

### 8.2 Supported Languages

Rust, Python, TypeScript/JavaScript, Go, C/C++, Java, OpenSCAD, Terraform,
CMake, Gradle, Maven, and more (15+ grammars compiled-in).

### 8.3 Architecture

```mermaid
graph LR
    Scan[File Scanner] --> Parse[Tree-sitter Parser]
    Parse --> Store[(SQLite Metadata)]
    Parse --> Index[Tantivy FTS Index]
    Query[Tool Query] --> Index
    Query --> Store
```

**Figure 9:** Code Index Pipeline — File scan → parse → index → search

The incremental watcher registers **one non-recursive watch per directory the
index actually reads**, not one recursive watch on the project root: it walks
the tree once, skipping the ignored names as it goes, so every directory under
`target/` and `.git/` is never watched and never has to be unwatched (14,530 of
41,396 watched directories on this workspace were under `target/`, and a
directory removed while a build ran logged one
`unable to remove watch descriptor from inotify` record each time). The walk
and the event filter share one `ignored_by_name` rule, so a directory the events
prune is a directory the watches never open. A non-recursive watch does not
inherit a directory's later children, so a directory created after the watcher
started is registered by the watcher thread as it appears; the `notify` watcher
lives on its own thread, because dropping it from inside a callback would join
the thread running that callback.

### 8.4 Code Index Tools

| Tool | Purpose |
|------|---------|
| `codeindex_search` | Full-text search across indexed code |
| `codeindex_symbols` | Search for symbols by name |
| `codeindex_references` | Find references to a symbol |
| `codeindex_dependencies` | Query file-level imports/dependents |
| `codeindex_status` | Show index status |
| `codeindex_reindex` | Trigger a full re-index |

All code index tools are **hardwired always-allowed** because they are read-only
and local-only.

### 8.5 Semantic Code Graph

The code index also maintains a **semantic code graph** — a typed edge graph
over indexed symbols that captures relationships such as `calls`, `imports`,
`inherits`, `references`, `mixes_in`, and `implements`. Edges are either
`EXTRACTED` (from tree-sitter parse data) or `INFERRED` (heuristic).

The parsers record only the name that is used, so `graph::resolve` decides which
definition it means. A definition fits when its kind suits the use (a call needs
something callable), it is in the same language family and, from another package, it
is public. The nearest fitting one is linked: same file, then same directory, then
same package, then the rest of the repository. When several are equally near, nothing
is linked: agents act on these links, so a wrong one costs more than a missing one.
`codeindex_references` does not use the graph and lists every use of a name.

The graph is built on demand via `/codeindex graph build` (or
`/codeindex graph lang <language>` for a per-language subgraph) and persisted
in the `graph_edges` SQLite table. Graph builds run on a dedicated OS thread
(`codeindex-graph-build`) via `CodeIndex::spawn_graph_build`, so the GUI event
loop stays responsive while the derivation runs; a double-build guard refuses
overlapping builds.

Graph builds use a phased lock discipline: the store mutex is taken only for
two brief windows - a read-only snapshot of the derivation inputs (symbols,
refs, imports, files) and the final single-transaction persist into
`graph_edges`. The CPU-heavy derivation runs with no locks held, so FTS search
and the other store readers remain available while the graph builds; only the
short write transaction touches the `graph_edges` table.

#### Graph Tools

| Tool | Purpose |
|------|---------|
| `codeindex_godnodes` | Top-N most-connected symbols (highest degree) |
| `codeindex_path` | Shortest path (by hop count) between two symbols |
| `codeindex_explain` | Node metadata and incoming/outgoing edges for a symbol |
| `codeindex_communities` | Community detection via label propagation |

All graph tools use non-blocking `try_*` variants and return a
`codeindex_busy` response when the index is locked (e.g. during a reindex).
Graph name resolution (`codeindex_path`, `codeindex_explain`) prefers exact
name matches over the underlying substring query and ranks definition kinds
(struct/function/trait/class/enum/interface) above impl/module containers, so
a trait named `CachedSessionProcessor` no longer shadows the struct
`SessionProcessor`.

#### Graph Status

`/codeindex show` reports graph-level statistics alongside index stats:
edge count (total, extracted, inferred), node count, per-kind edge counts,
and community count. While a graph build is in flight, `/codeindex show`
reports `**Graph:** building...` with per-file progress (`done/total`), and
the `codeindex_status` tool reports `graph_state: "building"` plus
`graph_building`/`graph_done`/`graph_total` metadata. `codeindex_status`
never blocks on the store lock: when the lock is held it returns an immediate
busy report built from the lock-free progress atomics (metadata `busy: true`,
`error: "codeindex_busy"`). The `IndexStats` type carries `graph_total_edges`/
`graph_nodes`/`graph_communities` so status surfaces can report "graph built"
vs "not built" without a separate graph query.

### 8.6 Code Index Status Indicators

The GUI status bar (second line, top-right) shows two bold busy indicators
while the code index works:

- `IDX` glyph (`idx`) -- the FTS/store indexes are being updated (a reindex
  holds the store/FTS locks or the reindex progress counters are active).
- `GRAPH` glyph (`graph`) -- the semantic edge graph is being (re)built.

Both busy tags render in every responsive mode and are polled lock-free from
`CodeIndex` atomics (`reindex_progress()` / `graph_busy()` /
`graph_build_progress()`) by `App::refresh_code_index_stats`, so they stay
live even while the index mutexes are held by the background work.

Attribution rule: when the store lock is unavailable (`try_status()` returns
`None`) and `graph_busy` is set, the lock is attributed to the graph build --
the `idx` indicator is not latched and is cleared if stale, so the two
indicators track their own phases and never vanish simultaneously at build
completion.

### 8.7 Incremental Updates

A file watcher detects changes and incrementally updates the index. Language
filtering is available via `/codeindex lang <language>`.

The graph is updated once per batch of changed files (`graph::edges::refresh_edges`),
with the result a full build would give. It loads only the definitions that the
changed names, and the names the changed files use, can mean. The store lock is
free while the links are worked out; when the index changed in the meantime the
update starts over, and after three such attempts it keeps the lock. A full graph
build does the same (`graph::edges::build_edges`).

---

## 9. Memory System

### 9.1 Three Tiers

| Tier | Storage | Use Case |
|------|---------|----------|
| **File blocks** | Markdown files in `.codemason/memory/` or `~/.codemason/memory/` | Long-form notes, patterns, preferences |
| **Structured store** | SQLite via `memory_store` / `memory_recall` | Facts, errors, workflows with tags/confidence |

Recall over the structured store is full-text (SQLite FTS5); there is no
embedding-based similarity tier.

**Project scope.** Every structured row is keyed by the **project it belongs
to** (`memories.project_id`, the id of the `projects` row a session's directory
resolves to), not by the session that recorded it. `memory_store` resolves the
scope with `Storage::memory_scope_for_session` - the project named by the
session's own row, else the project its working directory belongs to - and the
automatic extractor resolves the working directory with `Storage::memory_scope`.
The directory is still recorded in `project`, because rows written before the
key existed carry only that and are matched on it.

The key is the project rather than the directory because a session with its own
git worktree runs in `.../worktrees/<project>-<id prefix>/<branch>`: a directory
that belongs to that one session and disappears with it. Keying by it made the
store look empty to the next session and after every restart, though the rows
were still in the database.

`memory_recall`, `memory_store` (for the row it writes), the Memory panel,
`/memory show`, `/memory clear` and the system prompt's "Relevant Memories"
section all use that one scope, so every session in one checkout - worktree or
not - shares one memory set. `memory.cross_project.enabled` (default `false`)
lifts the project filter entirely; enabling it reproduces the old unscoped
behaviour.

The same scope governs **deletion**, not only recall. `memory_forget` deletes
through `Storage::delete_memory_in_scope` and
`delete_memories_by_filter_in_scope`, which carry the identical predicate, so
a session can remove exactly the rows it could have read - including the
rows a pre-key release left without a project id, which match on their stored
directory - and never another project's.

A row with **neither** key - written before the key existed, with no directory
recorded - is in no scope at all: no project's recall lists it and no project's
clear deletes it. Admitting it everywhere made `/memory clear` in one checkout
delete another project's memories. The unscoped API is what reaches one
(`Storage::search_memories`, `Storage::list_memories`, or
`memory.cross_project.enabled` with `cross_project: true`).

A team's memory bucket is not a project's: `team_memory_write` keys its rows
`team:<name>`, a namespace of their own, so a project-scoped recall or
`memory_forget` cannot reach one merely because the team is named after a
directory.

**Migration.** Schema 19 re-keys what is already stored, from what is on
record, in order: a team bucket (`source = 'team_memory_write'`) to
`team:<name>`; the session that recorded the row, when its `project` value
names that session's directory or worktree, as a path or as the basename an
older release wrote (a value naming neither is a label its client chose and
keeps its own key); the session that owned the directory; the project whose
worktree it is; the `<name>-<first 8 of the project id>` session-worktree
layout, which is what re-homes a deleted session's rows; and the nearest
project root the directory sits inside, judged on whole path components
(`/work/repo/src` belongs to `/work/repo`, `/work/repo2` does not). Resolution
at run time reads that same layout, so a worktree whose session is gone still
resolves to the project that created it instead of minting a second one.

Leaving that scope needs **two** grants, because the tool is auto-approved and
therefore has no prompt to catch a widened delete. The operator sets
`memory.cross_project.enabled`, which says the store *may* be shared; and the
call itself passes `cross_project: true`, which says this invocation intends to
leave the project. The second is a declared parameter of `memory_forget`, so a
cross-project delete is visible in the tool call the transcript records instead
of being inherited from configuration the model never mentions. Each grant is
refused without the other: with sharing off, `cross_project: true` is an error
naming the missing switch and deletes nothing; with sharing on and the flag
omitted, deletion stays inside the session's project.

Duplicate detection is scoped the same way. `ExtractionEngine` searches stored
rows with the same project predicate and includes the project in its
in-process content-hash key, so identical content extracted in a second checkout
is a second memory rather than a discarded one - with cross-project recall off,
the second project could neither see nor retrieve the first project's copy.

**Permission.** The three structured-memory tools keep the permission categories
they already declared - `memory_recall` reports `file:read` and `memory_store` /
`memory_forget` report `file:write` - so the FR-028 category vocabulary and the
FR-030 family counts are unchanged. All three are hardwired auto-approved
(`session::permissions::MEMORY_TOOLS`): they write to codemason's own SQLite
store and never to the user's working tree, and they are called while the agent
works, so an interactive prompt would either interrupt the user for a note they
will not read yet or - on the 120-second timeout that counts as denial - discard
the memory. The list is an explicit set of tool names, not a `memory_` prefix
test.

**Always available.** There is no configuration switch over the structured
store. `memory_store`, `memory_recall` and `memory_forget` are always registered
and always execute; the system prompt always carries `MEMORY_TOOLS_SECTION` and
the `general` agent's one-line reminder; and the prompt always injects the
rows `memory.retrieval` allows. Automatic extraction remains controlled by
its own `memory.auto_extract` block, which is a data-collection policy, not a
gate on the tools.

### 9.2 Memory Operations

| Tool | Purpose |
|------|---------|
| `memory_read` | Read a memory block file |
| `memory_write` | Write/append to a memory block file |
| `memory_replace` | Replace a string in a named block |
| `memory_store` | Store a structured memory entry |
| `memory_recall` | Full-text search structured memories |
| `memory_search` | Semantic/keyword search across memories |
| `memory_forget` | Delete memories by filter |
| `memory_migrate` | Split a flat MEMORY.md into blocks |
| `conversation_search` | Keyword/turn-range/stats search over the current session |
| `session_search` | Cross-session full-text search with filters and context |

### 9.3 Automatic Extraction

After each assistant turn the system can extract:

- Project facts and patterns
- Errors and their resolutions
- User preferences
- Workflows and standard operating procedures

Extracted memories are tagged with category, confidence, and source.

### 9.4 Decay, Compaction, and Knowledge Graph

- Memories decay in relevance over time unless accessed or reinforced.
- Compaction summarises old memories.
- A lightweight knowledge graph links related memories by tag and reference.

---

## 10. Spec Management

### 10.1 Overview

Codemason includes a built-in specification lifecycle for tracking features,
requirements, and implementation tasks.

### 10.2 Directory Layout

Specs live in `specs/<SpecId>/`, one directory per spec (`ls -d specs/*/` lists
them). Only
`SPEC.md` is required: a directory holding just a `SPEC.md` is discoverable and
readable, and is a valid target for `/spec update`, `/spec plan` and
`/spec validate`. Every other file in the layout below is optional and derived.
The newest is `specs/agentui/` — a draft spec for the Agent and Team Member
panel (the `Agents` and `Teams` popups, the teammate strip, and their live
event plumbing):

```text
specs/
├── CONSTITUTION.md      # Optional: project constitution shared by every spec (10.11)
├── .templates/          # Optional: project layouts for spec/plan/testplan/constitution (10.8d)
└── testspec/
    ├── SPEC.md          # EARS requirements and status (required)
    ├── PLAN.md          # Implementation tasks and Phase -1 gates
    ├── TASKS.md         # Ordered task list extracted from PLAN.md
    ├── TESTPLAN.md      # Manual test-plan with TC-NNN test cases
    ├── data-model.md    # Optional: data-model artifact (gated by sdd.data_model)
    ├── contracts/       # Optional: API contracts directory (gated by sdd.contracts)
    ├── research.md      # Decisions, alternatives and rationale (written by /spec plan)
    ├── quickstart.md    # Runnable validation steps (/spec plan); mechanical fallback from /spec tasks
    ├── checklists/      # Optional: requirement-quality checklists /spec impl waits for (10.8b)
    ├── CONVERGENCE.md   # Optional: /spec converge verdict log, last row wins (10.8c)
    ├── FEEDBACK.md      # Optional: production feedback notes
    ├── JTBD.md          # Optional: Jobs-To-Be-Done analysis
    └── REPORT.md        # Optional audit/completion report
```

### 10.3 Spec Status Lifecycle

```mermaid
graph LR
    draft[draft] --> in_review[in_review]
    in_review --> draft
    in_review --> approved[approved]
    approved --> in_progress[in_progress]
    in_progress --> implemented[implemented]
    implemented --> verified[verified]
    implemented -->|reopen| in_progress
    verified --> archived[archived]
    archived --> draft
```

### 10.4 Spec Tools

| Tool | Purpose |
|------|---------|
| `spec_list` | List specifications |
| `spec_read` | Read a spec by ID |
| `spec_search` | Search specs by keyword |
| `spec_coverage` | Generate requirement coverage report |
| `spec_task_update` | Update a plan task status; mirrors the status into the session task tracker (creates the tracker task if none exists, updates it if it does) |

### 10.5 Slash Commands

| Command | Purpose |
|---------|---------|
| `/spec create <name> <title> [--from-research <name>] [--folder <path>]` | Create a new spec (SPEC.md + PLAN.md + TESTPLAN.md). `--folder` targets another project's `specs/` root (used by `/spec reverse --folder` chaining) |
| `/spec specify <name> <feature> [--from-research <name>]` | Generate SPEC.md only (EARS spec with `[NEEDS CLARIFICATION]` markers); optionally creates a git branch when `sdd.branch_per_spec` is enabled |
| `/spec plan <name> <tech-context>` | Generate or regenerate PLAN.md from existing SPEC.md using technology context as guidance, with phased milestones and `[P]` markers (10.8d), plus `research.md` and `quickstart.md` |
| `/spec tasks <name>` | Generate TASKS.md (ordered task list from PLAN.md, plus a per-phase checklist when PLAN.md has milestones) and, unless `/spec plan` wrote one, quickstart.md (validation scenarios from SPEC.md) |
| `/spec update <specname>` | Re-read `SPEC.md` and regenerate `PLAN.md` + `TESTPLAN.md` (preserves unchanged task IDs) |
| `/spec add <id> <requirement>` | Add an incremental requirement to an existing spec; when that turn ends well, a second one writes `PLAN.md` and `TESTPLAN.md` anew, before anything queued. Stop ends either |
| `/spec feedback <spec-id> <note>` | Append a production feedback note to `FEEDBACK.md` |
| `/spec analyze <spec-id> [--deep]` | Read-only check that `SPEC.md`, `PLAN.md` and `TASKS.md` agree, ranked critical to low (10.8a) |
| `/spec converge <spec-id>` | Have the agent check every requirement against the code; unmet ones become `Converge:` tasks in PLAN.md, and the verdict is logged in `CONVERGENCE.md` (10.8c) |
| `/spec checklist <spec-id> [<focus>]` | Have the agent write a requirement-quality checklist to `checklists/<focus>.md`; `/spec impl` waits for every item to be ticked (10.8b) |
| `/spec clarify <spec-id> [<focus>]` | Ask up to five questions about the spec's open questions and write the answers into `SPEC.md` (10.9) |
| `/spec constitution [<amendment request>]` | Create `specs/CONSTITUTION.md` from the default articles if missing and show it; with a request, the agent amends it and logs the change (10.11) |
| `/spec impl <id>` / `/spec implement <id>` | Transition spec to `in_progress` and generate plan |
| `/spec jtbd <specname> [--force] [--agent <name>]` | Perform JTBD analysis and write `JTBD.md` in the spec folder |
| `/spec list [--status <status>] [--prefix <prefix>] [--archived]` | List specs with optional filtering; `--status=<s>` is accepted too, and an unknown status or flag, a flag followed by another option, or an empty `--status=` is an error instead of a full listing |
| `/spec search <query>` | Search specs by keyword |
| `/spec show <id>` | Read a spec |
| `/spec validate [specname]` | Validate EARS compliance, clarification markers, and consistency (ambiguity, contradiction, gap detection) |
| `/spec status <id> [<new-status>]` | Show or transition spec status |
| `/spec task <id> [<task-id>] [<new-status>]` | List, show, or update task status |
| `/spec coverage <id>` | Generate requirement coverage report |
| `/spec activate <id>` | Activate a spec for context injection into agent prompts |
| `/spec deactivate` | Deactivate the currently active spec |
| `/spec delete <id> [--yes]` | Delete a spec directory |

### 10.6 Research Linkage

Specs can reference research outputs via the `--from-research` flag on
`/spec create` and `/spec specify`. When provided, the spec's `SPEC.md`
receives a `research:` key in its YAML frontmatter linking to the research
artifact, and a `## Related Research` section is injected into the body
summarising the linked research output.

### 10.7 SDD Configuration Flags

The following configuration flags in `codemason.json` under the `sdd` key control
opt-in Spec-Driven Development capabilities:

| Flag | Default | Purpose |
|------|---------|---------|
| `branch_per_spec` | `false` | Create a `spec/<name>` git branch during `/spec specify` |
| `data_model` | `false` | Generate `data-model.md` during `/spec plan` |
| `contracts` | `false` | Generate `contracts/` directory during `/spec plan` |
| `feedback_loop` | `false` | Surface `FEEDBACK.md` notes during `/spec plan` regeneration |
| `constitution` | `false` | Bind `/spec plan` to `specs/CONSTITUTION.md` and check it in `/spec validate` (10.11) |
| `quality_checklists` | `false` | The first real `/spec impl` of a spec with no `checklists/` directory seeds `checklists/requirements.md` and waits for it (10.8b) |

### 10.8 Consistency Validation

`/spec validate` performs three categories of consistency checks in addition
to EARS compliance:

- **Ambiguity detection** — flags vague terms (e.g. "fast", "efficient") and
  undefined references in requirement text.
- **Contradiction detection** — identifies conflicting requirements that
  specify opposing constraints.
- **Gap detection** — identifies requirements lacking acceptance criteria.

Consistency warnings are included in the validation report alongside EARS
errors and `[NEEDS CLARIFICATION]` marker warnings.

### 10.8a Cross-Artifact Analysis

`/spec analyze <spec-id>` checks that the spec's files agree with each other
(`codemason_specs::analyze`, a pure function over the file contents; the
command writes nothing). Findings, most severe first:

| Severity | Finding |
|----------|---------|
| critical | A task cites a requirement ID that `SPEC.md` does not define |
| critical | PLAN.md breaks a constitution article without justification (10.11; only with `sdd.constitution` on) |
| high | A requirement has no task in PLAN.md |
| high | An unresolved `[NEEDS CLARIFICATION]` marker (fix with `/spec clarify`) |
| high | PLAN.md has no task table (reported alone; the coverage checks are skipped) |
| high | PLAN.md has no `## Phase -1 Gates` section, so it predates the constitution (only with `sdd.constitution` on; `/spec validate` reports it as one warning) |
| medium | A task is in PLAN.md but not TASKS.md, or the reverse (fix with `/spec tasks`) |
| low | A task traces to no requirement |

`--deep` also hands the files and this report to the agent for a read-only
review of what code cannot see: contradictions between requirements and
tasks, tasks that would not meet the acceptance criteria they cite, terms used
with two meanings, and plan choices the spec rules out.

`/spec impl` (including `--dry-run`) runs the same analysis and prints a
warning naming the critical-finding count; it does not stop the run.

Requirement IDs come from `validate::parse_requirements`, which reads the
canonical `### FR-001 - Title` + backtick sentence and the styles older specs
use: a heading followed by a plain or blockquoted "shall" paragraph, a bold or
plain ID followed by a separator or an EARS-type parenthetical, a list item,
and a table row whose text cell contains "shall". Bold markers are removed and
wrapped lines joined. Mentions (prose, ranges, traceability rows, code fences)
are not definitions, and the first definition of an ID wins. Against the
repository's 63 specs this turns 36 specs that parsed no requirements into 1
(whose IDs are `FR-M1-001`, outside the `FR-NNN` scheme).

### 10.8b Requirement-Quality Checklists

A checklist (`specs/<id>/checklists/*.md`, `codemason_specs::checklist`) tests
the written requirements, not the code: each `- [ ]` item asks whether
`SPEC.md` is complete, unambiguous, consistent, measurable and covers its edge
cases. Items inside code fences are ignored; `[x]`/`[X]` is ticked.

- `/spec checklist <spec-id> [<focus>]` has the agent write
  `checklists/<slug>.md` (the focus lower-cased, other characters collapsed to
  `-`; `requirements.md` with no focus), keeping any existing items. The agent
  may not tick items or touch any other file.
- `/spec impl` reads every `checklists/*.md` in name order. With an unticked
  item it lists each one (file, line, text) and starts nothing;
  `--ignore-checklists` starts with a warning, and `--dry-run` only warns.
- Only the user ticks items: implementation prompts forbid edits under
  `checklists/`.
- With `sdd.quality_checklists` on, the first real `/spec impl` of a spec that
  has no `checklists/` directory writes the default `requirements.md` (five
  items) and so waits for it. This replaces the unused template-embedded
  `## Quality Checklist` sections as the flag's effect.

### 10.8c Convergence

`/spec converge <spec-id>` checks the code against the spec after
implementation (`codemason_specs::converge`).

- The changed files come from `git::changes_since`: the last commit before the
  spec's most recent transition to `in_progress` (`implementation_start`,
  read from the audit trail), `git diff --stat` against it (committed and
  uncommitted, capped at 200 lines), plus untracked files. Without a start
  time, a repository or an earlier commit it returns a note instead.
- The agent checks every FR/NFR. All met: PLAN.md stays byte-identical.
  Otherwise it appends `Converge: ...` rows to the end of the `## Tasks`
  table from `next_task_id` (the highest `T-NNN` plus one), so the plan
  parser and `/spec impl` see them; existing rows are never changed.
- The verdict is appended to `CONVERGENCE.md` as
  `| <date> | Converged | - |` or `| <date> | Not converged | FR-003, ... |`;
  `last_verdict` reads the last dated row.
- `/spec status <id> verified` always transitions, and appends
  `verify_warning`'s `[warn]` when the last verdict is not "Converged" or
  there is none (warn only, by decision).
- A `/spec impl` run that completes every task ends its settled record with
  the `/spec converge` next step.

### 10.8d User Stories, Phases, Parallel Tasks and Project Templates

- **User stories.** The create and specify prompts ask for `## User Stories`:
  `### US<n> (P<n>) - <title>` in priority order, an as-a/I-want/so-that line,
  `**Requirements:**` and `**Independent test:**`.
- **Phases.** The plan prompt asks for `## Milestones` with `### Setup`,
  `### Foundational`, one heading per user story and `### Polish`, each
  listing its tasks by ID. Milestone bullets match a task by a leading ID
  (digit boundary: `T-001` does not match `T-0010`) or by title text.
  `TASKS.md` adds a `## Phases` checklist when any task has a milestone.
- **`[P]` tasks.** A title starting `[P]` (`PlanTask::is_parallel`) may run in
  parallel within its phase. With `/spec impl --parallel`,
  `SpecImplRunner::group_len` groups a `[P]` task with the following `[P]`
  tasks of the same milestone that depend on nothing already in the group;
  the group's prompt has the agent start one background `new_agent` per task
  and `wait_agents`. The driver derives the group from its runner snapshot:
  when the turn ends it stops on any blocked group task, auto-completes the
  rest and advances past the group. Without the flag every group is one task.
  A turn that failed (`Event::TurnFailed` before its `AgentError` and `MessageEnd`) or was
  stopped changes no task: the run is paused at the group. The next good turn can
  be about anything, so it completes no task (`SpecPause`): the run then sends the
  prompt of the group again, and only that turn completes it. A Stop that comes when
  the reply is already done counts too, whatever the reason of the `MessageEnd`: after
  a stopped turn `on_message_end` starts nothing, neither the next task nor an
  autopilot continuation, a `/reverse --create` chain, the plan agent or a queued
  entry (`Next` excepted), and the session is halted. If the agent has
  marked every task of the group as completed by then, the run advances; if one is
  blocked, it stops. A turn that was cut off or whose reply was blocked pauses the
  run in the same way: its `MessageEnd` has the reason `Length`,
  `ContextWindow`, `Truncation` or `ContentFilter`, or
  `Event::TurnCutOff` came before it (a local turn at its step limit, an ACP
  `max_tokens`, `max_turn_requests` or `refusal`). The session has not failed
  by that. For a failed turn as for one that was cut off, the transcript names the
  tasks that are still open and one cause (`report_paused_spec_impl`). An ordinary
  error of the model, such as an API error or a broken stream, gives only an
  `AgentError` and no `MessageEnd`: the line is then written once that turn is over
  (`end_turn_after_error`), below the error and before a queued entry goes out. If
  the `MessageEnd` of that turn comes after all, the same line is corrected, not
  written twice. A stopped turn has no such line, and holds the queue too when it ends
  with its error alone. A task that the agent marked before the cut keeps its status; if
  it is marked `blocked`, the transcript says that the run stops there after the
  next prompt.
- **Plan artifacts.** The plan prompt also asks for `research.md` (Decision,
  Alternatives considered, Rationale per decision) and a runnable
  `quickstart.md`. `/spec tasks` keeps a quickstart without its own footer
  (`SpecCommand::is_generated_quickstart`).
- **Project templates.** `templates::project_template(specs_root, name)` reads
  `specs/.templates/<name>.md` for `spec`, `plan`, `testplan` and
  `constitution`; other names, missing and blank files give `None`. The spec,
  plan and test-plan templates are appended to the create, specify, plan and
  update prompts (`build_template_instruction`; the prompt's own rules win on
  conflict). The constitution template replaces the default articles when
  `/spec constitution` creates the file.
- **Status cells** in the task table are read without regard to case
  (`Completed`, `Blocked`).

### 10.9 Clarification Markers

During `/spec specify`, the LLM is instructed to insert
`[NEEDS CLARIFICATION]` markers for ambiguous or underspecified requirements.
These markers are detected during validation and block the `approved` status
transition until resolved.

`/spec clarify <spec-id> [<focus>]` resolves them. It lists the open
questions in code (`clarify_findings`): the markers first, then the vague
terms and undefined acronyms that ambiguity detection finds, each with its line
number. With none it says so and asks nothing. Otherwise the agent picks at
most five by impact (preferring the focus area when given), asks them one at a
time with `AskUserQuestion` (a recommended option first, plus an "Other"
option for a typed answer), and after each answer edits `SPEC.md`: it rewrites
the requirement so it is testable, removes the marker, and records
`- Q: ... -> A: ...` under `## Clarifications` / `### Session <date>`. It may
not change the frontmatter, the status or any other file.

### 10.10 Production Feedback Loop

`/spec feedback <spec-id> <note>` appends advisory notes to
`specs/<spec-id>/FEEDBACK.md`. When the `sdd.feedback_loop` config flag is
enabled, these notes are automatically surfaced in the `/spec plan` prompt
so that production feedback (metrics, incidents, user reports) informs plan
regeneration.

### 10.10a Task Status Symbols and Coverage Report

Task statuses carry shared ASCII symbols from `TaskStatus::symbol()`:
`[wait]` pending, `[sync]` in-progress, `[ok]` completed, `[stop]` blocked.
The `/spec coverage <id>` command and the `spec_coverage` agent tool both
render the requirement-coverage report through a single shared
`Spec::coverage_report()` implementation (overall coverage percentage, a
per-requirement `[ok]`/`[  ]` line with linked-task completion counts, and a
per-task line with status symbol and linked requirement IDs), so the two
consumers can never drift apart.

### 10.10b Spec File Write Semantics

Spec files are written atomically (unique temp file, flush + sync, rename), and
auxiliary review files follow a clear-on-empty rule: when `REVIEW.md` or
`FEEDBACK.md` content becomes empty the file is deleted rather than written as
an empty placeholder. Frontmatter regeneration via `update_frontmatter`
preserves keys the lifecycle manager does not model (e.g. `research:`
linkage), quoting values that contain YAML-special characters.

### 10.10c What Completes a Task

Three things set the status of a spec task to `completed` in `PLAN.md`: the
agent's `spec_task_update` tool, the user's `/spec task <spec-id> <task-id>
completed`, and the `/spec impl` driver, at the end of a turn that finished its
task. A write into the folder of the active spec (`specs/<id>/`) changes no
status: it changes only the file that it names.

### 10.10d Session Task Tracker Sync

`spec_task_update` calls are mirrored into the session task tracker: a
tracker task tagged with the same `spec_id`/`spec_task_id` metadata is
updated when it exists, or created (seeded from the PLAN.md task row,
status mapped from the spec task status) when it does not. The
`/spec impl` driver no longer pre-creates milestone tracker rows; the
tracker is populated lazily by the agent's `spec_task_update` calls.

### 10.10e Task Completion Timestamps

When a task is marked `completed` (via `/spec task` or `spec_task_update`),
its completion time is written into the PLAN.md Status cell as RFC 3339
UTC, e.g. `| completed (2026-11-08T10:12:00Z) |`. No extra column is added,
so 6- and 7-column task tables keep parsing; a bare `completed` (older
plans) or an unparseable stamp reads as completed with no time. Moving the
task to any other status drops the stamp. `/spec task <id> <task-id>` shows
the time in the local time zone; `spec_read` reports it in UTC.

### 10.10f Spec Persistence Guarantees

The `SPEC.md`/`PLAN.md` round-trip preserves everything the writer does not own:

- **Frontmatter.** A comment line (`# ...`) inside a `reviewers`, `research` or
  `audit` list is not a top-level key, so it no longer truncates the list and
  the writer no longer copies orphaned items (`io::is_frontmatter_key_line`).
  The block closes only on a line that is exactly `---`, so a `---` inside a
  value does not cut it short. Keys the lifecycle manager does not model are
  kept on every save, the audit trail is read back rather than regenerated, and
  multi-line `research:` lists parse.
- **Task table.** Empty cells stay empty, so a blank Requirement cell does not
  shift the columns after it. The em/en dash placeholders the row formatter
  writes read back as "none" instead of a requirement or dependency literally
  named as a dash. A status update rewrites the matching rows in place (the
  trailing newline preserved) instead of replacing everything between the table
  and the next heading.
- **Rewrite scope.** A rewrite touches exactly what `PlanParser` reads as tasks:
  the first task header in the Tasks section (a legacy `| Task ID | Title |`
  header is normalised to seven columns) and data rows with at least six cells.
  An unrelated table that merely mentions a task ID, such as a three-column
  review table, is left untouched.
- **Discovery.** One unreadable spec is reported and skipped; it no longer
  aborts discovery for every other spec.
- **Status writes.** `/spec impl` reports a failed write to `implemented` as an
  error in the run's settled record (10.10g) and leaves `SPEC.md` at its previous
  status instead of reading the mutated in-memory status back as success.
  `/spec status` reports the transition it performed (it previously compared the
  status against itself), deleting the active spec deactivates it, and
  `/spec deactivate` invalidates the cached spec section of the system prompt.

### 10.10g Spec Run Progress Card

A `/spec impl` run is reported in the transcript of the session running it as
one card, not as one message per task. The card is anchored to the message that
was last when the run was asked for (`SessionView::spec_anchor`), so it is drawn
where the run was requested rather than after everything the transcript ends
with. It carries the run's rank as a badge, a bar of the fraction of finished
tasks, and one row per task of a five-row window centred on the running task
(two rows above it); the tasks before and after the window are counted in one
fold row each, so the card's height does not grow with the plan's length. A
task's state is carried by its row's swatch colour and its trailing word, never
by a bracket token in the text.

A run the reader stopped with `Stop` is drawn by the same card as **paused**. The
session stays halted with the run - and the driver `/resume` continues it from -
in place, so the card is still drawn, but nothing is executing: the badge loses
its progress tone, the task the run stopped at reads `paused` in a resting
swatch rather than `running` in a progress one, and a `paused - /resume to
continue` line under the bar names the way back. The halted flag rides on the
block (`halted`, set from `SessionView::agent_halted`) rather than on
`SpecImplState`, because it describes the session rather than the run.

A session reset clears the run with the transcript whose card it drew. A halted
turn is not busy, so a reset can reach a session that still holds a run; left in
place, the run would draw its card into the transcript the reset just emptied and
the next ordinary turn's end would advance it.

The per-task advance, the finish and a blocked stop are written to the log
instead of the transcript. A run that ends leaves one settled record
(`SessionView::spec_settled`, one slot per session) in the card's place: how many
tasks completed and the outcome - `Implemented` (the spec moved to
`implemented`), `LeftAs` (every task completed but the spec's own status was not
`in_progress`) or `Stopped` (a blocked task, or a failed write, with the note
naming it and the `/spec impl` command that resumes it). The live run
(`spec_impl_state`) is cleared when the run ends, so a renderer draws either the
card or the record for one run, never both.

### 10.11 Constitutional Amendment Process

The project constitution is one file, `specs/CONSTITUTION.md`, shared by
every spec. Articles are `## Article <n>: <Title>` headings; amendments are
rows of a `## Amendment Log` table (date, article, rationale, compatibility).

- `/spec constitution` creates the file from the five default articles
  (Library-First, Simplicity, Anti-Abstraction, Integration-First Testing,
  Constitutional Amendment Process) when it is missing, then shows it.
  `/spec constitution <request>` hands the change to the agent, which may edit
  only that file and must add a log row with no empty cell.
- With `sdd.constitution` on, `/spec plan` appends every article to its prompt
  and requires a `## Phase -1 Gates` checklist (Simplicity, Anti-Abstraction,
  Integration-First), with a `## Complexity Tracking` section for any gate the
  plan cannot pass.
- With `sdd.constitution` on, `/spec validate` reports a `Constitution` error
  for each unchecked gate whose article (matched by title prefix, so
  "Integration-First" governs "Integration-First Testing") is in the
  constitution, unless PLAN.md has a `## Complexity Tracking` section. A gate
  whose article was removed is not enforced. A log row missing its date,
  rationale or compatibility is an error. No `CONSTITUTION.md` adds no checks.

### 10.12 Project Scaffolding (`/new`)

The `/new` slash command scaffolds a new project in the current working
directory (spec `newproj`); see section 11A for the full behaviour. The
pipeline is flag validation -> empty-directory guard -> no-silent-overwrite
file emission -> git init + initial commit -> optional GitHub/GitLab remote
create + push with failure containment -> summary report. In the GUI the
blocking emit/git/remote steps run on a worker thread while streamed
progress lines update a single in-place progress message.

---

# Part III: Data & Knowledge Systems (continued)

## 11. Research System

### 11.1 Overview

The `/research` slash command and `cdmn research` CLI create structured
research items under `research/<name>/`. Each item contains captured sources
(web pages, local files, prior specs) and one or more dated report documents
(`RESEARCH-<YYYY-MM-DD>.md`; an item created by an older codemason keeps its
legacy undated `RESEARCH.md`).

#### Research types

`--type` (`ResearchKind`, `recipe/kind.rs`) chooses one of three pipelines. The
item's frontmatter records it as `type:`; an item without that line is a report.

| Type | Question | Stages | Files beside `RESEARCH-<date>.md` and `CORPA-<date>.md` |
|---|---|---|---|
| `report` | What is known about this topic? | §11.2 | - |
| `compare` | Which of these options should I choose? | Understand, Find alternatives, Your check, Research, Fill gaps, Score, Write | `plan.json`, `COMPARISON-<date>.json` |
| `track` | What is new or different since last time? | Prepare, Your check (first run), Report pages (conversion), Search, Items, Re-check, Compare, Write | `plan.json`, `SNAPSHOT-<edition>.json`, `UPDATE-<edition>.md` (from the second run on) |

- **Depth.** `recipe/depth_plan.rs` is the one table of searches, pages, items and
  web time for each type and depth. The Create dialog, the commands and the engine
  read it. A typed flag wins over `research.limits`, and that over the table.
- **Values and changes are quoted.** Every value of a comparison and every item of
  a tracker has a quote that code finds again in the page. A name is searched for
  as written: "PostgreSQL 16" is not found in "PostgreSQL 16.4".
- **Comparison.** One model call per property scores all alternatives from 0 to 10.
  Code computes the weighted average, the ranking and the sentence that
  recommends; the model adds reasons, each of which must cite a source. Below 50%
  coverage an alternative cannot be recommended. At most 12 are compared.
- **Tracker.** Code decides what was added, changed, removed or not confirmed, by
  the dates of the pages. An item is removed only when a page says so. The model
  picks up to three entries as the main news; code writes the newsletter. At most 5
  details are recorded for each item.
- **The list** is settled in the first run and kept in `plan.json`; an update uses
  it again. In the app the run waits up to 5 minutes for it to be checked
  (`--no-review` skips that). The command line, HTTP and schedules never wait. The
  settled list is sent as the `plan` event.
- **Refusals** live in `recipe_options`, which every front end asks. An option that
  does not fit the type is refused by its name, and a comparison or tracker without
  a model is refused before it searches.
- **Report into tracker.** `/research update <name> --type track`
  (`ResearchRunRequest::for_update`) reads the items of a finished report from its
  own saved pages and writes the first newsletter in the same run. No other type
  can be changed. An item that is a tracker already is updated and keeps its list;
  the run says that `--property` is not used, as a note on its card.
  `cdmn research` prints a line on stderr for each `RecipeEvent::Note` and for each
  run step with the status `dropped`, which names the options of the report that a
  tracker does not take. `--json` prints every event on stdout instead.
- **`--age`** limits the pages of all three types and counts back from the start of
  each run. The own page of a tracked item is read however old it is.
- **Site rules.** Every request for a page is checked against `robots.txt` and
  `agents.txt` of its site. Only a missing file (404, 410 or a web page in its
  place) restricts nothing. Any other failure to read one skips the site.
  `--ignore-site-rules` (a checkbox in **Research > Create**, `ignore_site_rules`
  over HTTP) neither requests nor applies these files; the address checks stay, and
  the report notes it.
- **One product, two names.** When names found for a comparison share a word that its
  subject does not have, the model is asked once which of them are the same
  alternative. Those are joined before the list is picked, with a note in the report.
  Two alternatives that the user named are never joined, and without a usable answer
  the list stays as found.
- **Source formats.** Web pages, PDF, Markdown, plain text, Word (`.docx`) and
  PowerPoint (`.pptx`) are always read; `--use-pdf` is no longer needed. A page
  built by JavaScript is opened in an installed Chrome, Chromium or Edge, and is
  skipped without one and on Windows.
- **Source support** (`x/10`) says how well independent sites back a finding, a
  value or an item. Code computes it, and it never changes a ranking.

### 11.2 Source Gathering

A research session runs in phases:

1. **Setup** — validate name and create the skeleton report
   `RESEARCH-<YYYY-MM-DD>.md` (named for the item's creation date).
2. **Web** — issue `websearch` queries and fetch pages via `webfetch`. Every
   HTML page captured as a web source must have been extracted by the
   `readability-rs` crate (the research web-gather phase verifies the
   `extraction_method` signal reported by `mf_fetch`, or re-runs readability
   on the raw HTML when the legacy `webfetch` tool is used). Pages where
   readability extraction failed — and would only be available via the
   html2text / raw tag-strip fallbacks — are rejected with a
   `readability extraction failed …` fetch error instead of being accepted.
   `github.com/{owner}/{repo}/blob/…` file-view URLs are rewritten to their
   `raw.githubusercontent.com` counterparts before fetching, since the blob
   page is GitHub application chrome that readability cannot extract as an
   article. PDF and YouTube sources bypass readability entirely by design,
   as do non-HTML content types (e.g. `text/plain` served by
   `raw.githubusercontent.com`) — their bodies are the verbatim document
   content, so no fallback extraction is involved. YouTube
   sources are captured as the video's caption transcript: `mf_fetch`
   parses the watch page's `ytInitialPlayerResponse` (brace-balanced,
   string-aware JSON extraction), reads the caption tracks from
   `captions.playerCaptionsTracklistRenderer.captionTracks`, and fetches
   the default (or first English) track. A fetch that fails at the tool
   level (e.g. `mf_fetch` reporting `content_ok = false` or an `error`,
   such as "no caption tracks available for this YouTube video") is
   rejected as an explicit `FetchFailed` event carrying the real reason —
   placeholder error text never enters the research corpus as a source
   body.
3. **Local** — scan project files with `Glob`/`Grep`/`read`. Each captured
   file produces an excerpt showing the matching lines plus one line of
   context on either side, and a `relevance` note that names the matched
   keyword(s) and the first matching line.
4. **Specs** — cross-reference prior specs under `specs/`.
5. **Synthesize** — (GUI only, when an active model is configured) send the
   captured source bodies to the LLM and ask for Summary, Findings,
   In-Project Cross-References, and Open Questions. The session emits a
   `SynthesizeResult` event so the UI can distinguish LLM-synthesized output
   from the mechanical fallback.
6. **Assemble** — combine frontmatter, analysis, and References Index.
7. **Finalize** — mark the item `Complete` and refresh `research/INDEX.md`.

Supporting files under `research/<name>/sources/` (e.g. `web-01.md`,
`local-02.md`) contain the **actual** captured body — web pages render into
plain text, local files become keyword-anchored excerpts — so a reader can
audit the evidence without re-running the search.

### 11.2.1 Execution Modes and Per-Page Summarisation

The `--mode` flag selects the high-level research strategy while reusing
the same gathering and synthesis pipeline. Supported modes are:

| Mode | Description |
|------|-------------|
| `tiered` | Default single adversarial pipeline. |
| `supervisor` | Supervisor/researcher graph: a lead supervisor spawns parallel sub-topic researchers (FR-009). |
| `competitive` | Supervisor graph specialised for comparing a set of entities. Defaults to `--format comparison-table` unless an explicit `--format` is supplied (FR-014). |

`--max-concurrent-research-units N` caps the number of parallel
researcher agents in `supervisor` and `competitive` modes. The default is
5 and can be changed in `codemason.json` under `research.supervisor.max_concurrent_research_units`.

`--summarization-model <provider:model>` selects a lightweight model for
per-page webpage summaries. When omitted, the active default model is
used with a short-output limit. This is independent of the per-phase
overrides `--research-model`, `--compression-model`, and `--final-report-model` (FR-013).

`--no-clarify` (default) and `--clarify` control whether the pipeline
asks a single clarifying question when the topic looks ambiguous (FR-005,
FR-017). Clarification is disabled by default; `--clarify` opts in.
On `cdmn research create` it takes a value only with `=` (`--clarify=false`);
`--clarify false` is refused. A continue, and every HTTP create, update or
continue, runs with clarification off, since none of them can answer it.
`--brief <TEXT>` supplies an explicit research brief used as
the mission statement for synthesis (FR-004).

`--evaluate` appends a deterministic self-evaluation scorecard
(quality, relevance, groundedness, completeness, structure) to the
assembled `RESEARCH.md` (FR-008, FR-015). It can also be enabled by
default via `research.evaluate.enabled: true`.

### 11.3 AI-Driven Synthesis

When the GUI builds a `ResearchSession` with an active provider/model, an
`LlmAnalysisEngine` is wired in. The engine sends a single prompt containing
truncated source bodies and requests structured markdown sections. The result
is parsed and used to populate the final `RESEARCH.md`.

If the LLM call fails or returns empty output, the session falls back to a
**mechanical digest** that is still useful:

- **Summary** — names the captured web titles (top 3), local file paths
  (top 3), and cross-referenced specs, and is transparent that no LLM
  analysis was applied.
- **Findings** — one bullet per source with the matched keywords, an
  excerpt, and a relevance note.
- **In-Project Cross-References** — table of local files with relevance
  notes.
- **Open Questions** — suggests gaps (missing web sources, missing local
  files, etc.) and recommends re-running with a configured LLM.

Synthesis failures are logged at `error` level (not `warn`) and surfaced via
the `SynthesizeResult { outcome: FallbackError, detail }` event so the user
can see why the LLM path failed.
### 11.4 Output Document

Every report (`RESEARCH-<YYYY-MM-DD>.md`) contains:

- YAML frontmatter with `name`, `title`, `status`, `created`, `modified`, `sources`
  (the `title` is named by the LLM from the generated executive summary when the
  synthesis came from the model - seeded with the research topic, normalised by
  `clean_generated_title` and capped at `RESEARCH_TITLE_MAX_CHARS` on a word
  boundary - and otherwise a reduced-length version of the `## Summary`
  content capped at 80 characters, so the headline reflects the synthesis
  rather than the original prompt) plus an optional `invocation` line recording
  the verbatim front-end command (`cdmn research create ...` from the CLI,
  `/research ...` from the GUI, or a `POST /research` summary from the HTTP
  API) so the
  `/research update` command can replay the run
  - `# Title:` heading
  - `## Topic`
  - `## Summary`
  - `## Findings` (numbered)
  - `## In-Project Cross-References` (table)
  - `## Open Questions`
  - `## References Index` (table)

  Section order in the report layout: Topic → Search Queries → Executive
  Summary → **Top 10 Implications → Open Questions** → Findings → Findings
  Relationship Diagram → In-Project Cross-References → References Index.
  Open Questions sits directly under Top 10 Implications so unresolved gaps
  surface immediately after the ranked consequences.

  The `newsletter` format (§11.7) replaces that layout with the reader-facing
  subset only: Topic → Executive Summary → Top 10 Implications → Open Questions
  → Concepts → Findings → Findings Relationship Diagram. The corpus quality
  scoreboard, research brief, search-query/engine/provider blocks, Data Quality
  & Consistency, every QA render section, In-Project Cross-References and the
  References Index are not emitted, so the artifact reads as a newsletter
  rather than an audit trail. The `CORPA` companion is unaffected - it is
  written for every format.

  The quality-assurance render sections (Contradiction Graph, Loci Analysis,
  Depth Investigation, Cross-Locus Reconcile, Source Tensions, Synthesis
  Audit, Corpus Critic) are written to a per-research companion file
  `research/<name>/CORPA-<YYYY-MM-DD>.md` instead of the report. The companion
  is created alongside the skeleton and rewritten on every `write_document`;
  it ends with a `## Sources Reference` copy of the References Index table so
  `[#N]` source indices resolve in both files.

  #### Dated output names

  Both files carry the run's ISO date, so a `/research update` re-run (which
  replays the recorded invocation and rewrites the report) keeps the earlier
  run's document instead of overwriting it:

  - The **primary** report is `RESEARCH-<created_at date>.md`, where
    `created_at` is taken from the item's frontmatter. It is what
    `ResearchManager::create` publishes, so an item answers the same path
    before and after its first run.
  - A later run writes `RESEARCH-<run date>.md`, so the same item accumulates
    one report per run date and a same-day re-run produces a new file.
  - **Resolution** (`ResearchIo::resolve_research_md` /
    `resolve_corpa_md`) checks the canonical creation-dated name with one
    `try_exists`, then falls back to a directory scan
    (`find_research_md` / `find_corpa_md`) that accepts the lexicographically
    greatest dated name - the ISO prefix sorts chronologically, so that is the
    most recent run - and otherwise the legacy undated
    `RESEARCH.md` / `CORPA.md` (`LEGACY_RESEARCH_FILE_NAME` /
    `LEGACY_CORPA_FILE_NAME`). No command joins a hardcoded file name; every
    read surface (`ResearchManager::{list, show_validated, set_status, search,
    complete_gathering, write_document, continue_item}`, `cdmn research open`
    and the GUI `/research open`) resolves the report first.

  When an LLM is configured, `/research create` also runs a concept-extraction
  step (spec researchcluster) after synthesis: the gathered corpus is assembled
  into a context-bounded payload whose blocks are headed `--- [#N] Title ---`
  with `N` equal to the References Index position, and the model returns a
  numbered concept list (`### N. Name` subsections with `[#N]` citations).
  The normalized list is rendered as `## Concepts` directly above `## Findings`
  (report layout) or `### Concepts` directly above `### Findings` inside
  Results (IMRaD layout). When no LLM engine is wired, or the extraction call
  fails or returns no sections, the section is omitted entirely and the run
  completes normally; the step is surfaced in the UI as a `concepts` `RunStep`
  event (started / completed / skipped / failed).

### 11.4.1 Diff Deck (`/research deck`)

`/research deck <name>` (CLI: `cdmn research deck <name>`, spec `diffdeck`)
consumes an item's *series* of dated reports as a change narrative: it selects
two of them, diffs them element by element, and writes a single Markdown slide
deck. The deck is **deterministic and LLM-free** - a pure function of the two
input reports - so the same pair always yields byte-identical output, the run
costs no tokens, and it works with no provider configured.

**File naming.** The deck is written into the item directory as
`DECK-<YYYY-MM-DD>.md`, dated by the UTC day the deck was **generated** (never
by either contributing report), using the same atomic write-then-rename path as
every other research artifact. Regenerating on a later day therefore adds a file
beside the earlier deck instead of overwriting it. `--out <path>` redirects the
output (creating missing parent directories); `--force` overwrites an existing
target, which is otherwise refused by name. A `DECK-*.md` file is not a report:
the report resolver and `ReportSeries` ignore it.

**Report pair.** By default a deck covers the two most recent dated reports,
rendered older-as-baseline / newer-as-current. `--from <YYYY-MM-DD>` and
`--to <YYYY-MM-DD>` name the pair explicitly; each must match a
`RESEARCH-<stamp>.md`, and supplying only one pairs it with its *adjacent*
dated report (the next older for `--to`, the next newer for `--from`). An
explicit pair must be ordered older-then-newer. A legacy undated `RESEARCH.md`
is the oldest report of the series - baseline only - so an item whose only
report is `RESEARCH.md` is refused specifically as needing its first *dated*
report.

**Coverage window.** The cover slide carries the research title, the generation
date, the research id, and the two contributing report dates as the coverage
window `**Coverage:** <older-date> to <newer-date>` (a legacy side reads
`legacy`), plus counts of element slides, change items and unchanged items. The
window is what makes a stored deck self-describing months later.

**Composition.** Markdown slides separated by `---` rules, in fixed order: one
cover slide, then one slide per changed element in the fixed element precedence
(Executive Summary, Concepts, Findings, Cross-References, References), then one
closing summary slide reporting the element-slide count, the per-status counts
and the element names that produced a slide. The **Concepts** element is the
deck's key grouping and emits one slide per concept: the concept's name, its
status, its definition, then the findings that belong to it - each with its own
status tag, headline and observation/analysis paragraph. Every finding no
concept claimed (the grouping is at most three per concept) is rendered on an
`Other Findings` slide, so each finding appears on the deck exactly once. The
report's `## Top 10 Implications` and `## Open Questions` are not deck elements
and produce no slide; `--elements` neither accepts nor lists them. The other
element slides each carry **every** item of the element from both reports - the
changed items and the unchanged ones - so a slide is a complete picture of that
element, not only its deltas. A pair that changed nothing still writes a deck,
with an explicit `_No changes detected between the two reports._` notice in
place of the element slides. `--include-old` additionally emits a slide for an
element carrying only unchanged items.

**Status tags.** Every rendered item carries exactly one tag from the closed set:

| Tag | Definition |
| --- | --- |
| `NEW` | The item exists only in the newer report. |
| `ADDED` | The item exists only in the newer report **and** cites at least one source the older report did not cite. |
| `UPDATE` | The item exists in both reports with changed condensed text. |
| `OLD` | The item exists in both reports with unchanged condensed text. |

Items are matched by section-scoped normalised identity: Findings by their
extracted headline (so a reworded headline is `NEW`), Concepts by their declared
name (the `### <n>. <name>` heading minus its ordinal), and every other element
by its normalised text with citations, Markdown emphasis, backticks and
whitespace runs removed (so cosmetic drift is `UPDATE`, not a `NEW` plus a
silent deletion).
Each item is condensed to one bullet, capped at 200 characters on a word
boundary with a trailing ellipsis, and has Markdown-significant characters
escaped so text containing `|`, backticks or a leading `#` cannot break the
slide structure.

**Safety.** No network request, LLM call or write outside the research root is
performed. Every refusal (unknown item, fewer than two reports, bad or unknown
`--from`/`--to` date listing the dates that do exist, inverted pair, unknown
`--elements` value listing the accepted ones, unreadable / non-UTF-8 /
section-less report, existing target without `--force`) is decided before the
destination is written, and leaves the item directory byte-identical - an
existing deck file included. The diff and render stages are pure functions over
in-memory strings; the implementation contains no `unsafe` code and no
`unwrap()`/`expect()` on a production path.

### 11.5 Slash Commands

| Command | Purpose |
|---------|---------|
| `/research create <name> ...` on an existing name | Refused on every surface (app, `cdmn research create`, `POST /research` with `409`); `/research update <name>` runs it again, `/research continue <name>` resumes it, `/research delete <name>` removes it |
| `/research create ... --type report|compare|track` | Kind of research (default `report`), see "Research types" in §11.1 |
| `/research create ... --type compare --alternative <NAME> --property <TEXT>` | Alternatives to compare and properties to compare them on, both repeatable; without them the run finds them. `--property` with `--type track` names a detail to record |
| `/research create ... --mode tiered|supervisor|competitive` | Select research execution strategy |
| `/research create ... --summarization-model <provider:model>` | Use a lightweight model for per-page webpage summaries |
| `/research create ... --research-model <provider:model>` | Model for the sub-topic research loop (see `research.models.*`) |
| `/research create ... --compression-model <provider:model>` | Model for compressing each researcher's findings |
| `/research create ... --final-report-model <provider:model>` | Model for the final report synthesis |
| `/research create ... --max-concurrent-research-units N` | Limit parallel researchers in supervisor/competitive modes |
| `/research create ... --papers` | Include academically-classified backends (OpenAlex) in the search sweep. Scholarly engines are excluded by default, so config `research.exclude_academic_engines` has no further effect |
| `/research create ... --oa-enable` / `--no-oa` | Force open-access recovery on/off for the run, overriding `research.open_access_recovery` |
| `/research create ... --max-queries N` | Cap the number of search queries produced by the topic-decomposition step (default 20, or `research.max_queries`; `0` = unbounded, subject to the decomposer's hard upper bound of 20). Bounds the LLM request, the heuristic fallback, and the queries the gatherer searches |
| `/research create ... --max-concepts N` | Cap the `## Concepts` list (default 5; `0` = unbounded); entries are ordered most-relevant-first before truncation |
| `/research create ... --max-findings N` | Cap the `## Findings` list (default 20; `0` = unbounded); entries are ordered most-relevant-first before truncation |
| `/research create ... --url-cloak` | Emit web source URLs in `Sources` bullets and the `References Index` (and `CORPA.md` `Sources Reference`) as defanged plain text (`hxxps://host[.]tld/…` in a code span) instead of clickable links |
| `/research create ... --age <SPAN>` | Reject web sources published longer ago than `SPAN` (`30d`, `6m` = 30 days/month, `2y` = 365 days/year). A source with no publication date is rejected too, because the caller asked for recent material. The window's start date (`now - span`, ISO `YYYY-MM-DD`) is appended to every decomposed search query as `after:YYYY-MM-DD` (`SEARCH_QUERY_AGE_OPERATOR`) so the engines steer towards material inside the window, and the same cut-off instant serves the post-fetch rejection test (`ExclusionReason::TooOld`, the `age` column of the progress table). Off by default; recorded in frontmatter and replayed by `/research update`. |
| `/research create ... --site <SITES> [--exclude-site <SITES>] [--prefer-sites]` | Site filter (`domain_filter::DomainFilter`), applied to every search hit before it is fetched. Sites are comma-separated hosts or URLs; a site also covers its subdomains on a label boundary, and a leading `www.` is ignored. `--exclude-site` always drops the host. `--site` alone restricts the run to those sites and appends a `site:` hint (`site:a.com`, or `(site:a.com OR site:b.org)`) to every decomposed query; with `--prefer-sites` other sites are still kept, no hint is added, and hits from the listed sites skip the lexical title/snippet pre-filter. `--from-url` seeds are never filtered. Dropped hits are counted as `ExclusionReason::SiteFiltered`, shown as a `site` column in the progress table only when non-zero. Also `sites` / `exclude_sites` / `prefer_sites` on `POST /research`. Recorded in frontmatter and replayed by `/research update`. |
| `/research create ... --evaluate` | Append a deterministic quality scorecard to `RESEARCH.md` |
| `/research create ... --brief <TEXT>` | Provide an explicit research brief |
| `/research create ... --clarify` | Ask the single clarifying question (off by default, or `research.clarify`) |
| `/research create <name> <topic>` | Gather sources and write `RESEARCH.md` |
| `/research create <name> <topic> --iterations N --depth shallow|standard|deep --format ...` | Iterative research with controls |
| `/research create <name> --from-url <URL>` | Fetch the URL, use it as the research subject and capture it as the primary source |
| `/research create <name> --from-file <PATH>` | Extract a local document and use it as the research subject |
| `/research create ... --use-low-relevance` | Retain low-relevance web sources |
| `/research create ... --fetch-concurrency N` | Pages fetched in parallel (default 10, or `research.limits.fetch_concurrency`). The old spelling `--fetch-concurrently` still parses, as do `--max-age` for `--age` and `--from-urls` / `--from-files` for `--from-url` / `--from-file`, so one command line works on every surface (R-45) |
| `/research continue <name> [message]` | Add the follow-up to the item's plan and re-run the session on it; a run stopped after gathering resumes from `checkpoint.json` without fetching (`resume` is the same command) |
| `/research cancel <name>` | Stop a run in progress; the card ends as cancelled and the item gets its earlier status back (also the card's Stop button and the ribbon's Research > Stop) |
| `/research update <name>` | Replay the recorded invocation for a run and write a new dated report (`RESEARCH-<run date>.md`); the earlier run's report is kept |
| `/research update <name> --type track [--property <TEXT>] [--no-review]` | Turn a finished report into a tracker on the same topic |
| `/research list [--all] [--json]` | List research items (read-only: does not rewrite the index); `--all` includes archived items. `list`, `show` and `delete` refuse a flag they do not take (R-49) |
| `/research reindex` | Rebuild `research/INDEX.md` and `research/.index.json` from every item on disk, after items were moved or removed by hand; other commands update only the changed item's entry |
| `/research open <name>` | Show the path to the item's report (the newest dated `RESEARCH-<date>.md`, or the legacy `RESEARCH.md`) |
| `/research show <name> [--json]` | Show metadata and sources (each labelled with its own kind) |
| `/research search <query> [--json]` | Search across every item's resolved report file |
| `/research delete <name> --yes` | Delete a research item (the GUI requires `--yes`; the CLI prompts) |
| `/research archive <name>` | Archive a research item |
| `/research unarchive <name>` | Return an archived item to the list |
| `/research config` | Print the effective `research` settings as JSON: `codemason.json` with each unset knob and `clarify` filled in from the built-in defaults (a knob with no built-in value, such as `max_search_calls`, stays out) |
| `/research export <name> [--format pdf\|docx\|html\|bib\|ris] [--update]` | Export the newest report (`export.rs`) to `research/<name>/export/RESEARCH-<date>.<ext>`; `pdf` is the default. `--update` exports the newest newsletter of a tracker to `export/UPDATE-<edition>.<ext>`. HTML is one self-contained page rendered by `pulldown-cmark` with raw HTML escaped, never passed through; only `http`, `https` and `mailto` links and those to a file beside it are links, and of others the words stay. PDF (`codemason_tools_extended::pdf_write::write_pdf_file`) and DOCX (a minimal WordprocessingML package written with `zip`) share a block model of headings, paragraphs, list items, code and tables; a link keeps its URL in parentheses. BibTeX (`@online`/`@misc`) and RIS (`ELEC`/`GEN`) read the numbered source table (`References Index`, or the `CORPA` companion's `Sources Reference`) and list only the sources the report cites as `[#N]`, or all when it cites none; a document without such a table is an error, and no file is written. CLI `cdmn research export <name> --format <fmt>`; HTTP `GET /research/{name}/export?format=&update=` returns the file as an attachment (`400` unknown format, `404` unknown item, no newsletter or no list of sources). GUI: the viewer's **Export** menu, which writes the document that is open, and the List row menu's **Export as ...** entries. |
| `/research schedule <name> <daily\|weekly\|monthly\|every <dur>> [--notify-always]`, `/research unschedule <name>` | Re-run an item on the job engine (`research_schedule.rs`). The schedule is the app job `research-<name>` (19F.6) with the reserved agent `research` and the prompt `/research update <name> [--notify-always]`; the engine runs that update through the `ResearchUpdates` handler instead of starting an agent. Job ids are unique over all projects, so a second project cannot schedule an item of the same name. What counts as a change depends on the type. For a report, the report before and after the run is diffed with `parse_report`/`diff_reports`. For a comparison, `comparison_changes` compares the saved comparisons: changed values, alternatives added or removed, and a changed ranking; a last comparison that cannot be read always alerts. For both, when something changed (or with `--notify-always`) the summary is written to `research/<name>/CHANGES-<date>.md`. For a tracker, the alert has the counts of the run's own newsletter and opens `UPDATE-<edition>.md`; no `CHANGES` file is written, and its first run alerts only with `--notify-always`. The person is warned when a tracker's `--age` is shorter than the time between runs. A `ResearchAlert` is published as a sentinel-prefixed `AgentNotice`, which sets `App::research_alert` whatever session is focused. Rescheduling replaces the job. GUI: List row menu **Schedule updates...** (Daily/Weekly/Monthly/Custom segmented buttons - Custom takes a schedule expression with a live **Next run** preview from `research_schedule::schedule_preview`, the parser `scheduled_add` uses, and cannot be confirmed while it does not parse - and an "Only notify when something changes" checkbox) and **Remove schedule**, next run under the row's status badge, Scheduled dialog cards with a **Research** badge, "Updates research/<name>" in place of the prompt and an **Open report** action (closes the dialog and opens the item), and a snackbar with **View changes**. The CLI refuses these verbs. Schedules run while the app or `cdmn serve` is open; under `cdmn serve` no alert is shown and the run history records it. |
| `/research ask <name> <question>` | Answer a question from the item's own sources (`ask.rs`). The `sources/web-NN.md` bodies (NN is the report's `[#N]`) are split into ~3,200-character passages and ranked against the question plus the last two questions by term overlap weighted by rarity (no embeddings); the top 12 go to the model with a system prompt to answer only from them, cite `[#N]`, and begin with `NOT COVERED:` when they do not cover the question. Cited sources not among the passages are recorded in `unknown_citations`. Each `AskTurn` (question, answer, cited, unknown_citations, covered, asked_at) is appended to `research/<name>/ASK.jsonl`. The app uses the session's selected model (`OneShotAskModel` over `send_one_shot`) and publishes the result as a sentinel-prefixed `AgentNotice` that updates `App::research_ask`; a typed command also reports it in the transcript. HTTP `POST /research/{name}/ask` `{question}` returns the turn (`400` empty question or no sources, `404` unknown item, `503` no model, `502` model failure). The CLI refuses the verb. GUI: research viewer tabs **Report / Sources / Ask** (`research_view_tabs.rs`): a source list with the selected source's text; a chat thread (`material::card::chat_bubble`) with citation chips that open the source, a caution chip for an unknown citation, an error banner for a not-covered answer, **Research this further** (continue with the question), and a composer with **Send question**. |
| `--review-plan` / `/research plan approve\|cancel <name>` | Plan review before searching (`plan_review.rs`). A single-pass run whose `SessionConfig::review_plan` is set and whose session has a `PlanGate` (`with_plan_gate`) decomposes the topic with the web gatherer's decomposer and calls `PlanGate::review(PlanProposal{name, topic, queries})` before any search; `PlanDecision::Approve(queries)` (trimmed, deduplicated; empty = as proposed) is searched through `FixedQueries` with no second decomposition, `Cancel` ends the run as `ResearchError::Cancelled`, and no answer within `review_plan_timeout_secs` (0 = 300) approves the proposal. Iterative and supervisor runs skip review. The app attaches `AppPlanGate`, which keeps the run's oneshot in `App::research_plan_gates` and publishes a sentinel `AgentNotice`; the App shows `App::research_plan` and `research_plan_decide` sends the answer. Further plans wait behind the one on screen, oldest first, and the next is shown when it is decided or its run stops waiting; a plan belongs to its project folder and item name (`PlanKey`), and the command answers the run of the current session's project, so the status line offers it only for those and names the project of another. The timeout also runs while a plan waits behind another one, which is then searched as proposed. For half a second after a plan appears the dialog takes no answer. GUI: modal **Review the research plan** (the queries as a `material::editable` list - one field per query with a remove button, and an add field - **Start research**, **Cancel run**). The CLI, HTTP runs and scheduled updates attach no gate and never pause. |
| `--no-review` | The check of a comparison's or tracker's list before its research (`research_review.rs`). Interactive create, update and continue runs attach `AppRecipeGate` (`ResearchSession::with_recipe_gate`), which leaves the `RecipePlan` on the App's `ReviewDesk`, wakes the App with a sentinel `AgentNotice` and waits; the App lists it in `App::research_reviews` (`PendingReview{name, topic, plan, deadline, session_id}`), one per waiting run and tagged with the session that started it. The gate owns the clock: with no answer in 5 minutes (`REVIEW_TIME`) it approves the plan unchanged, and `research_review_edited` stops the clock for good. `research_review_decide` refuses a list the run could not work from (`recipe::plan_problem`) and keeps the review open; `Cancel` stops the run as the card's Stop does. Any end of the run closes its review. When the owning session is closed the run goes on with the list as it stands, and closing the app stops the run. GUI: the screen **Check the comparison** / **Check what to track** (`dialogs::research_review`; changes to the list in `research_review_edit.rs`, which uses the run's own name rules and limits). It opens by itself for the oldest review of the session in front once the prompt is empty, no other dialog is open and nothing was pressed for 2 seconds; one review after the other. Any change of the list, a character in an add field, an opened **Better is** menu or a refused addition counts as an edit; looking and focusing do not. A removed alternative that a site named goes to **Also seen**, a typed one is dropped; a removed property or detail is offered under **Removed** and comes back with its direction, weight and what it looks for. An add field takes one name per Enter, commas included. Names typed and not added count when **Continue** is pressed, which is disabled with the reason beside it while the list cannot be used. Esc, the close button or a click outside hide the screen; the card's **Review list** opens it again. For half a second after the screen opens the pointer does nothing on it, hiding included, and as long where a row or chip was just taken away. When the time runs out the screen stays inert for 3 seconds, says so and closes; Esc or the close button take it away at once. `--no-review`, the CLI, HTTP runs and scheduled updates never pause. |
| `--collection` / `--tag` / `/research collection` / `/research move` | Research collections (`collection.rs`). A collection is `research/_collections/<name>.json` (`Collection{name, instructions, pinned_sources, defaults{depth, tier, mode, format}}`); `_`-prefixed folders are skipped by the item list. `collection::apply_to_request` merges it into a create request: instructions are prepended to the brief, pinned URLs join `from_urls` and other pinned entries `from_files` (no repeats), and defaults fill only unset depth/tier/mode/format. The app loads the collection before claiming the run and refuses an unknown one. `ResearchItem` gains `collection: Option<String>` and `tags: Vec<String>` (frontmatter `collection:` and a quoted comma list `tags:`; both optional, so older items parse); `SessionConfig.collection/tags` stamp a new item, and `RunState` carries them to the written report. `ResearchManager::set_collection` rewrites one item's field; `SearchIndexEntry` carries `collection` and `tags`. Commands: `/research collection list|show|create <name> [instructions]|delete <name>`, `/research move <name> <collection|none>`. GUI: Research List drawer (All research and each collection with counts, **+ New collection**), **Edit collection**, tag filter chips, the Collection editor page (name, instructions, pinned sources as a `material::editable` list, four defaults; **Save collection**, **Delete collection**), and the row menu's **Move to collection...** picker. HTTP: `GET /research/_collections`, `PUT|DELETE /research/_collections/{collection}`, `POST /research/{name}/move` `{collection}` and `collection` / `tags` on `POST /research`. A pinned local file outside the project root is refused (`400`) on `PUT` and on create, where the collection is merged before the `from_files` check. The CLI does not take collections. |
| `/research extract` | Extraction tables (`extract.rs`). `ExtractColumn{name, instruction}` (parsed from `Name: instruction`); for each `sources/web-NN.md` one `AskModel` call returns a JSON object mapping each column to `{value, quote}` (the first `{` to the last `}` of the reply is parsed). `quote_found` checks the quote against the source text with case and whitespace runs ignored; an unfound quote keeps the value with `TableCell.verified = false`. Up to `EXTRACT_CONCURRENCY` (4) sources at once, rows in source order; a failed call is a row with `error`. Writes `TABLE.json` (`ExtractTable{columns, rows, extracted_at}`), `TABLE-<date>.csv` and `TABLE-<date>.md`. Empty columns (`--rerun`) re-use `TABLE.json`'s. `suggest_columns` offers the latest report's `##` headings minus summary/sources-style ones. The app runs it on a task with the selected model and reports `ExtractNotice{Progress{done,total} | Done(Result)}` sentinels (`RESEARCH_EXTRACT_PREFIX`) into `App.research_extract`. GUI: the research viewer's fourth tab, **Table** (column chips and editor, **Suggest columns**, **Extract table** with progress, sortable grid, quote tooltip cards, **unverified** badges also named in the cell's accessible label). `export_csv` writes the saved table to `research/<name>/export/TABLE-<date>.csv` (the Table tab's **Export CSV**). HTTP: `GET /research/{name}/table[?format=csv]` (`404` before an extract) and `POST /research/{name}/table` `{columns}` (extracts with the default agent's model, as Ask does; `400` with no columns and no saved table, `503` with no model). The CLI refuses it (needs the app's model). |
| `/research deck <name>` | Write `DECK-<YYYY-MM-DD>.md` for the item: a deterministic, LLM-free slide deck diffing two of its dated reports (§11.4.1) |
| `/research deck <name> --from <date> --to <date>` | Diff the named report pair instead of the two most recent; one alone pairs with its adjacent dated report |
| `/research deck <name> --elements <list>` | Restrict the deck to named elements (case-insensitive; slide label or report heading); unknown names are refused |
| `/research deck <name> --include-old` | Also emit slides for elements that changed nothing |
| `/research deck <name> --out <path>` / `--force` | Write elsewhere (parent dirs created) / overwrite an existing target |

### 11.5.1 The Create research dialog and the run's progress card

The ribbon's **Research** tab (the last before **Help**) carries **Create**, a
Material dialog of one short screen (`dialogs::research_create`), top to bottom:

- The type (`ResearchCreate::kind`): Report, Comparison or Tracker, as a row of
  equal choice cards (`material::choice_card::choice_cards`). The row is one
  radio group: one Tab stop, arrow keys move the choice.
- The topic. The line under it offers another type when the topic's words hint
  at one (`research_menu::suggest_kind`: a short list of phrases matched as
  whole words, no model call). The type changes only when the reader changes it.
- The depth (Shallow, Standard, Deep) over the run's cost
  (`CreateContext::cost_line`). `cost_line` reads the `SessionConfig` that
  `build_session_config` makes for the run, so it follows `research.limits`,
  `research.max_queries` and the depth table. For a report it adds the most
  follow-up searches of the gap-fill pass (`corpus_critic::MAX_GAP_QUERIES`, 5);
  for a deep one it states the rounds as well ("Up to 5 rounds of searches and 5
  follow-up searches"). For a comparison it names the number of
  alternatives it is for ("For 5 alternatives: up to 23 searches and 52 pages.")
  from the rule the run uses (`ComparePlan::options_wanted`): the number the
  topic states ("top 5"), else the depth's, never fewer than are given by hand,
  and from 2 to 12.
- **Published**: Any time (the default), 7 days, 30 days, 3 months, 6 months, a
  year, or Custom, sent as `--age`. The line beside it (under the field of a
  Custom one) is the cut-off date from the run's own span parser and calendar
  (UTC), renewed at midnight while the dialog is open, or the parser's error as
  a sentence (`research_menu::cutoff_line`).
- **Options**, a disclosure that opens unfolded: Alternatives and Properties for
  a comparison, Details to record for a tracker, "Also search this project's
  files" for a report, and the Name, which follows the topic
  (`suggest_research_name`) until the reader types one.

What a type does not show stays in the form and is not sent. More alternatives
than a comparison holds (12), or more details than a tracker records (5), is an
error in the form. The other options of `/research create` are typed; the dialog
never sends them, so the configuration applies to them.

The dialog is a fixed headline and footer (the problem, or the keys, beside
Cancel and Start research) around a body that scrolls between them
(`dialogs::material_modal_framed`), so the actions stay on screen at the smallest
window. Beside the problem in the footer, **Show** leads to its field. In a window
lower than 560 points the cards show their titles only. Only Ctrl+Enter or
Start research starts a run; Enter in a field does not.

A `/research` run **reports only on its own progress card**, never on the
window's status line. The card is a Material card in the transcript of the
session that started the run: a headline naming the run with a marker that turns
while it works and a `Complete`/`Failed` badge once it stops, the topic, a phase
rail (`material::stepper`, one node per phase reported rather than per event),
one activity line naming the last step, the fetched/failed/excluded counts with
the zeros left out, the web phase's window as a progress bar, and an `N steps`
disclosure that opens the full log. A `/research deck` run draws the same card
over its fixed stage list, so one run is one shape whichever command started it.
Deferring the "Finished" log entry keys off `App::research_runs_launched` (a
successful claim counted across the command), not off a `[wait]` status prefix,
so a run that begins and ends inside one command still reads as a launch and a
refused claim is not one. A command that never starts a run - `list`, `search`,
`show`, `delete`, `config`, `help` - keeps its status line and its own report
block.

The card is also the run's **only output in the transcript**. Nothing about a
run is written as a separate message beside it: the command line is the card's
`Command:` line (`ResearchProgress::invocation`), a `continue` follow-up or a
`cluster --force` is its topic line, an `update`'s replayed command is a setup
step, and the run's result (the source count and search-request summary, the
written `CONCEPTS.md` path, a deck's `[ok] Wrote ...` line) is its closing
finalize step - a deck run's is the detail of its closing Export stage. A
failure is the card's finalize-phase error. Every card carries the command line
that started it, a deck card's included. A run **refused before it starts** (an
invalid name or option - typed options that do not parse included, whose item
`codemason_research::cli::run_target` recovers - a `cluster` precondition, the
agent still executing a turn) is a card of its own, ended as failed with the
reason and the command line. Refusal and warning lines are card notes
(`ResearchProgress::notes`), never pipeline steps, so they change no phase's
state. A run is looked up by name **and** the focused session, so a refusal, a
warning or a card refresh never touches another session's run of the same name. A second command for a run that is still going is a `refused` line on that
run's card, which is never ended or replaced, because a failed card under the
live run's name would also catch that run's own progress. A `codemason.json`
load warning is a line on the run's card. A deck card renders these lines after
its stages (`DeckTracker::notes`); `ResearchProgress::note` adds one to either
kind of card.

The card of a run that reports its stages (`ResearchProgress::recipe`: every
report, comparison and tracker) is `panels::research_steps` in the same frame and
over the same log. Its heading is the type and name (`Comparison: small-suvs-uk`)
with the depth beside it. Under the topic are a rail with a node per stage
(`material::stepper::stage_rail`, a sign per state, labels on one line, two lines, or
only the stage under way as the width allows), `research_steps::step_line` (`Step 4 of
7: researching 5 alternatives`) with the time since the start, a bar for the counted
work of a stage without rows, one line per row, the totals without zeros, and
`research_steps::now_line` (`Now: ...`, and after 20 seconds without an event
`Waiting for the model: ... (34 s)` or `Nothing new for 34 s. Last: ...`). What it
says comes from the run first and its stages second: a waiting list check shows
**Review list** and its clock, and a run waits for an answer from
`RecipeEvent::Question` until its stages start over
(`ResearchProgress::waits_for_answer`). A live run with a failed stage and no
question was stopped or fails: it reads `Ending the run`
(`ResearchProgress::is_ending`). The reasons of skipped stages have a line below what
the run does now and are in the rail's accessible name, and `RecipeEvent::Note`
carries what the run does not do as asked (`RecipeProgress::notes`). The limit of the web search shows
while the Search stage runs (`ResearchProgress::web_search_ends`). Notes, names and
the summary are made one short plain line in `RecipeProgress::apply`. The summary is
the engine's: `recipe::compare::summary_line` and `recipe::report::summary_line`. A
finished card has
`headline` and the buttons of its type (**Open comparison** and **Open newsletter**
open the file in `RecipeProgress::open`, **Schedule** the List's schedule form). The
buttons that open a file or the folder use `ResearchProgress::research_root`. Build deck,
Retry, Continue and Schedule act in the window's project, so all four are refused for a
run of another one (`messages::acts_in_project`); a stopped one reads **Stopped** (`StepState::Stopped` on the
rail), and only a report has Continue: the others say which command runs them again. A
failed one shows `ResearchProgress::failure`. A live card asks for a
frame a second, an ended one for none. The rest of this section is about runs
without stages.

While such a run works the card also shows a progress line under its headline -
`phase 2/7 - 12/20 queries - 3m12s` (`research_widget::progress_line`, from
`ResearchProgress::queries_total`/`queries_done` and the run's start) - and its
phase rail. A finished card offers its next steps (`research_widget::CardAction`):
Open report, Build deck and Open folder; a failed card states its error in a
Material error banner (`material::feedback::error_banner`) with Retry, which
replays the card's recorded `/research` command (`App::research_run_from_card`,
which reads the escapes of a recorded line, `ResearchCliCommand::parse_escaped`; a
`create` that failed after it had made its item runs that item again, known by its
creation time in `ResearchProgress::made_item`, and deletes nothing),
Continue and Copy error. A cancelled card of a create, continue or update run
offers Continue too (`research_widget::can_continue`), which runs `/research
continue <name>` (`App::research_continue_from_menu`). The status bar shows an assist chip `Research: <phase>[ m:ss] -
N running` while any run is live in any session (`status_bar::research_chip`);
a click focuses the session that owns the newest run and scrolls its transcript
to that run's card (`messages::scroll_to_research`). For a run with stages the chip
is `Research: 4 of 7`, with ` - N running` only when N is over 1. A run that waits
for its list check (`Research: waiting for your check`, whose click also opens the
list) or for an answer comes before the newest one.

The **List** dialog lists every item, archived and unreadable ones included,
with live runs merged in as `running` rows (`research_menu::with_live_runs`).
Archived rows show behind a **Show archived** chip. A search field filters the
rows and the column headings sort them (`research_menu::search_and_sort`); each
title carries its topic as supporting text. A **Type** column names the type
(`ResearchRow::kind`, by the same rule as the viewer: `research_documents::item_kind`),
and a tracker has the counts of its last finished edition below it, such as
`+4, 2 changed, -1` (`ResearchRow::counts`; zeros are left out, an edition without news
reads `No changes`, and unknown counts show nothing). The chips **Reports**,
**Comparisons** and **Trackers** keep the chosen types, together with the search, tag,
collection and archived filters; a list in which they leave nothing says which filters
are on and offers **Clear filters**, which leaves the keyboard on the search field.
The chips stand on one line that scrolls sideways, so the number of tags takes no room
from the rows; a tag is shown as plain text (`research_menu::shown_tag`) and compared as
the file has it. In a table under 660 points the name stands below
the title in place of the topic, and a sort by name waits until the column is back. An
item that a scheduled update holds shows as `running` too (`App::research_claimed`,
looked up once per housekeeping pass). Type and counts are read with the rows on the blocking
pool, not while drawing. A row's primary action is View; its
menu holds View deck, Open folder, Copy path, Update, Track changes, Continue (not on an
archived row), Archive or Unarchive, and Delete (`ResearchManage`). Track changes is there
for a Report that is `complete` and that no live run works on; it runs `/research update
<name> --type track` (`App::research_track_from_menu`). Update, Track changes,
Continue and Delete ask first; Update's confirmation shows the recorded command
it will replay, and Continue's has a field for an optional follow-up question.

`codemason_research::cli::LIFECYCLE_ACTIONS` lists each lifecycle action with
its `/research` verb and HTTP route: cancel, delete, archive, unarchive and
continue are on all three surfaces. Open folder is the window's own: it opens
the item's folder in the file manager of the machine the window runs on, which
a typed command and a remote HTTP client do not have.

The **report viewer** (`dialogs::research_view`) shows, above the report, the
item's status, source count and update time (`research_menu::research_view_meta`;
the count is the frontmatter's `sources: N`) and an actions row: Open folder,
Copy path, Open deck (the newest `DECK-*.md`) or Build deck, and Update, which
states the command and asks first. A deck opened in the viewer has no item
frontmatter and shows only the folder actions. An outline of the report's H1/H2
headings sits beside the body; a click scrolls the body to that section, whose
top is exact because each section is measured once drawn. Ctrl+F opens a find
bar (`ResearchViewState::find`, set by app-core, which owns the viewer's keys):
typing or Enter moves to the next section holding the text, and Esc closes the
bar before the viewer. Token use is not shown: a run totals it (R-16) but the
item does not record it. The open item can belong to another project than the
window's (a run's card opens it from its own folder). Its Sources, Ask and Table
tabs then read that folder (`ResearchViewState::research_root`), and Build deck,
Update, Export, Send question, Research this further, Extract table and Export
CSV are refused in the viewer with the message the card gives
(`App::research_refuse_elsewhere`), since they would act on the item of the same
name in the window's project.

The viewer's tabs and its headline follow the item's type
(`research_view_tabs::viewer_tabs`), whichever of its files is open. The item's newest
report says the type (`research_documents::item_kind`). When that cannot be read, the
item's snapshots, newsletters or comparisons do. So the report that a tracker began from
keeps the way back to the newsletters, although its own frontmatter still says `report`
or nothing. The tabs are:
Report, Sources, Ask and Table for a report, with **Comparison** before them for a
comparison and **Updates** before them for a tracker. That first tab opens with the
item's newest report or with a newsletter; an older report opens on Report. A card's
Open comparison and Open newsletter open their tab, the latter on the edition the
card names. `app::research_documents` reads `COMPARISON-<date>.json`, the editions
and the newsletters on the blocking pool. Each read has a number, and an answer whose
number is no longer waited for is dropped. A file that cannot be read, that a newer
version wrote, or that is a link out of the item's folder is an error in its own tab
only. A tab that was asked for with a file that could not be opened is forgotten. Each
item keeps its own scroll and grid position.

- **Comparison** states what `Comparison::ranking` says (`standing`: a winner, a tie or
  no recommendation), the verdict's reasons, and the table of rank, score, coverage and
  source support. The importance of each property is set with stars. That changes a copy
  and ranks it again, without a model and without writing a file; the tab says that the
  order is not saved and that the reasons were written for the saved importance, and
  **Reset importance** restores it. Then, and when several alternatives lead, each reason
  names the alternative it is about, as the report does. When the open report has no
  comparison of its day, the newest one is shown, with its day. In a low window the
  reasons are below the ranking. The grid (`material::grid::choice_grid`) has
  properties down and alternatives across, with the names always in view. `!` marks a
  value on which pages differ, also said in the tooltip and the accessible name, and
  `1 source` one that a single site gives. A chosen
  cell lists every value with its quote and page. A missing score or source support is
  `-` or left out, never 0. The grid is one Tab stop: arrows, Home and End move, Enter or
  Space chooses, and `research_view::prepare` keeps those keys from the App meanwhile.
  Ctrl+F does nothing here: the find bar looks through a document.
- **Updates** lists the finished editions, newest first, beside the open newsletter.
  After a first run it says that there is none yet and leads to the Report tab.

Export writes the document that is open, in every format: the open edition on Updates,
else the open report, also when it is not the newest (`ExportWhich::ReportFile`, only for
a `RESEARCH-<date>.md` or `REPORT-<date>.md` that is really in the item's folder). Its
title and its references are its own. A `REPORT-<date>.md` has the references of its own
table only, because the tracker replaced its `CORPA` companion. In every document that the
viewer shows, a link opens only an http or https page (`App::open_url`) or such a report
file of the item (`item_link`); the viewer says so for any other.

From the CLI, `cdmn research create`, `continue` and `update` print a readable
line per phase on stderr (`codemason_research::render_session_event_human`);
`--json` streams every event as a `codemason-research: {json}` line on stdout
instead (`render_session_event_cli`).

The web phase's per-engine counts (considered, captured, excluded, one column
per exclusion reason and per fetch-failure cause, and a totals row) are a
**markdown table** in the width-sweep step's detail. `ResearchProgress::render`
keeps table rows at the margin, since indented they would parse as a code block,
and the card's step log draws a run of table rows with the transcript's markdown
renderer, scrolling sideways when the table is wider than the card.

### 11.6 Iterative Research Loop (`researchext`)

The research engine supports an iterative, stateful loop:

1. **Plan** — decompose the topic into focused sub-questions.
2. **Gather** — capture sources for pending sub-questions in parallel.
3. **Synthesize** — produce structured findings from evidence.
4. **Verify** — ensure each claim traces back to a supporting source.
5. **Critique** — score the result and detect missing-link gaps.
6. **Iterate or stop** — continue until complete, out of budget, or no longer improving.

State is persisted to `research/<name>/state.json` so sessions can be resumed with
`/research continue`. The loop emits structured events for plan updates, sub-question
status changes, source captures/failures, critic scores, verification results,
follow-up queries, and iteration completion.

### 11.7 Output Formats

The `--format` flag selects the artifact produced at the end of a session:

| Format | Description |
|---|---|
| `report` | Full multi-section `RESEARCH.md` (default). |
| `executive-summary` | One-page summary. |
| `comparison-table` | Comparison table across key entities. |
| `source-bibliography` | Standalone bibliography of all captured sources. |
| `imrad` | Introduction, Methods, Results, Discussion structure for academic-style reports. |
| `newsletter` | Short, reader-facing newsletter: frontmatter, title, topic, executive summary, top 10 implications, open questions, concepts, findings, and the findings relationship diagram. Every audit-trail section is omitted. |

`newsletter` accepts only the canonical spelling (no aliases) and persists as
`output_format: newsletter` in the item frontmatter. Its layout is the five
narrative sections plus the diagram - it never renders the corpus quality
scoreboard, the research brief, the search queries / engine summary / provider
request blocks, Data Quality & Consistency, the QA artifact sections,
In-Project Cross-References or the References Index. Sections whose data was
not produced still render their placeholder, so the document's shape is stable
across a partially-populated corpus.

### 11.8 Research Tiers

The `--tier` flag selects the depth of analysis:

| Tier | Description |
|---|---|
| `light` | Minimal analysis — web gathering + mechanical digest only. |
| `full` | Full analysis pipeline — contradiction graph, loci analysis, reconcile, corpus critic, synthesis, QA (default). |
| `dissertation` | `full` plus chapter partitioning: the topic is split into `--chapter-count N` chapters (default 5, max 12) and each chapter's queries are searched after the main gather (FR-013). |

### 11.9 HTTP Research API

The research system is exposed via REST endpoints (all auth-protected):

- `GET /research` — list research items as JSON (`{items: [...], count: N}`).
  `?all=true` includes archived items; `?q=<text>` keeps the items whose name,
  title, topic or status contains the text, case-insensitively, as the app's
  List search does (R-48).
- `POST /research` — create + run a research session. Returns `202 Accepted`
  immediately with a `Location` header pointing to `GET /research/{name}/events`.
  The research run executes in a background `tokio::spawn` task. `type` is
  `report` (default), `compare` or `track`, with `alternatives` and `properties`.
  They pass the checks of the typed command, and a refusal (`400`) names the JSON
  field. For `compare` and `track` a field or a `depth` that does not exist is
  refused too; a report ignores the field and runs the depth as `standard`.
  Nobody is asked to check the list. `503` when a comparison or tracker has no
  model. Every text value is recorded quoted, so a replay cannot read options
  from it. A line break or tab in `topic`, `brief` or `title` is a space from the
  first run on; in any other text field it is a `400`, and so is any other control
  character in every field, so that a replay reads the same values.
  `evaluate: false` is not recorded: an update follows `research.evaluate.enabled`.
- `GET /research/{name}` — show a single research item. Pass `?full=true` to
  include extended metadata fields (`topic`, `queries`, `output_format`,
  `model`).
- `DELETE /research/{name}?confirm=delete-{name}` — delete a research item
  (requires confirmation token).
- `GET /research/{name}/export?format=&update=` — the newest report as a file, or
  with `update=true` the newest newsletter of a tracker (`404` when it has none,
  or when `bib` or `ris` finds no list of sources).
- `GET /research/{name}/events` — SSE stream of a run's events (R-22). Each
  session event is a JSON object `{"kind": "...", "payload": {...}}` with event
  type `research` and an `id`. Events of kind `recipe` carry what the app's card
  shows; `payload.event` is `stages`, `stage`, `plan`, `row`, `tally`, `now`, `note`,
  `question` or `result`. A client that connects late first receives the
  run's last 1024 events, and always `stages` and `plan`; a reconnect sending `Last-Event-ID` receives only
  those after it. A subscriber too slow for the live channel receives
  `event: lagged` with `{"missed": n}`. The stream ends with `event: done`
  (`{"name", "outcome": "complete" | "cancelled"}`) or `event: failed`
  (`{"name", "error"}`). The last 32 finished runs keep their events, so a
  client that subscribes after a run ended (even one that failed before
  creating its item) still receives them and the terminal event. Otherwise,
  when no run is live but the item is on disk, the stream holds one `done`
  event carrying the item's status.
- `POST /research/{name}/cancel` — stop the live run (R-20). Returns `202`, or
  `404` when no run of that name is in progress. The run returns its item to
  the status it had and ends its stream with `done` / `cancelled`.
- `PUT /research/{name}` — replay the item's recorded invocation as a new run
  in the background (`202` with `Location`; `400` when a recorded
  `from_files` / `sources_dir` path is outside the project root). The optional body
  `{"type": "track", "properties": [...]}` turns a finished report into a tracker;
  `400` when the item is a comparison or its report is not finished, and for
  `properties` when the item is a tracker already. The item's own type is a plain
  update. Without `type` the other fields are ignored, but `properties` is refused.
  A report without usable saved pages is `202`, and its stream ends with `failed`.
  `503` when a comparison or tracker has no model. A run that was registered starts
  even when the client leaves before the answer.
- `POST /research/{name}/archive` / `POST /research/{name}/unarchive` — hide
  an item from the default list or return it (R-48). `200`, `404`, or `409`
  while a run of it is live (and, for unarchive, when it is not archived).
- `POST /research/{name}/continue` — continue a stopped run in the background
  (R-48), as `/research continue` does. An optional JSON body
  `{"message": "..."}` adds a follow-up to the plan; a run stopped after
  gathering resumes from its checkpoint. Returns `202` with a `Location`
  header for its events, `400` when a recorded `from_files` / `sources_dir`
  path is outside the project root, `404` for an unknown item, or `409` while
  a run of it is live.
- `GET /research/_collections`, `PUT /research/_collections/{collection}`,
  `DELETE /research/_collections/{collection}` — list, create or replace, and
  delete research collections (gap G6). The path names the collection; `PUT`
  refuses a pinned local file outside the project root with `400`.
- `POST /research/{name}/move` — `{"collection": "<name>" | null}` files an
  item under a collection or takes it out. `404` for an unknown item or
  collection, `409` while a run of it is live.
- `GET /research/{name}/table[?format=json|csv]`, `POST /research/{name}/table`
  — the item's extraction table (gap G7), and a new extract from
  `{"columns": ["Name: instruction", ...]}` (empty re-uses the saved
  columns) with the default agent's model.

The `POST /research` request body mirrors `ResearchRunRequest`:
`name`, `topic`, `type`, `alternatives`, `properties`, `title`, `from_urls`, `from_files`, `sources_dir`,
`template`, `depth`, `tier`, `iterations`, `format`, `mode`,
`summarization_model`, `research_model`, `compression_model`,
`final_report_model`, `max_concurrent_research_units`, `use_local`,
`use_specs`, `use_low_relevance`, `papers`,
`oa_recovery`, `use_pdf` (does nothing), `evaluate`, `url_cloak`, `max_age`,
`sites`, `exclude_sites`, `prefer_sites`, `collection`, `tags`,
`brief`, `chapter_count`, `max_queries`, `fetch_concurrency`, `local_concurrency`,
`fetch_timeout_secs`, `web_phase_timeout_secs`,
`local_phase_timeout_secs`, `search_max_retries`, `search_retry_base_delay_ms`,
`max_web_results`, `max_search_calls`,
`max_concepts`, `max_findings`,
`max_local_sources`,
`max_synthesis_sources`. `web_phase_timeout_secs` (CLI `--web-time`) defaults
to 180 seconds (`DEFAULT_WEB_PHASE_TIMEOUT_SECS`) for a standard report and to the
depth table for other depths and types; a value of `0` disables the
deadline and allows the web phase to run to natural completion (FR-007). When
the web-gathering phase exceeds the deadline the run ingests everything gathered
so far and proceeds to analysis/synthesis with the partial source set, emitting
a single `web_deadline` `RunStep` diagnostic that carries the effective deadline
and the number of sources captured (FR-004). The deadline is a hard limit: no
new search or fetch starts after it (the decomposer call and every search- and
fetch-result wait are deadline-bounded, FR-008), and fetches still in flight
are dropped. One deadline covers the run's whole web phase: it is fixed when
the first web pass starts and shared by the overlapped gather, every iteration
of the iterative engine (which stops iterating once it passes), every
supervisor or competitive researcher, and gap-fill. At the
start of a web-gathering phase the system emits a `web_phase_start` `RunStep`
carrying the remaining effective deadline in seconds; the GUI renders this as a
live `web:M:SS` countdown in the status-bar wait segment, computed from a stored
wall-clock `Instant` at render time and updated at least once per second while
the phase is active (FR-009, FR-010, FR-013). Every iteration of the iterative
research engine shares the run's one deadline; it is not renewed per iteration
(FR-006).

Web-search quota controls: `max_search_calls` (CLI `--max-search-calls N`)
places a hard cap on the total web-search calls a single run may issue. The
cap is shared via `Arc` across every supervisor/competitive researcher and
every gather pass (main gather, engine iterations, gap-fill), so N parallel
researchers draw from one per-run pool; when the cap is reached remaining
sub-queries are skipped, the run proceeds with the sources gathered so far,
and a `search_budget` `RunStep` diagnostic reports the used/limit counts.
Within a supervisor/competitive run, a query-result cache keyed on the
normalized query text serves identical sub-queries (common when per-entity
researchers decompose the same comparison dimensions) from the cache instead
of re-issuing paid search calls. In competitive mode the researcher count is
capped at `max_concurrent_research_units` (one sub-topic per extracted
entity, truncated to the cap). `--max-web-results`, or without it a number from
`--depth` (shallow 6 / standard 9 / deep 15), is the number of pages a search in
competitive mode, and the number of pages of a follow-up pass in the other
reports: as it is for the chapters, and kept within 3 to 10 for the gap fill. It does not limit the main search of those: a
shallow report reads up to 3 pages a query, and the others every relevant page.

---

## 11A. Project Scaffolding (`/new`)

The `/new` slash command (and the `cdmn new` CLI subcommand / `cdmn run
"/new ..."` surface) scaffolds a new project in the current working
directory (spec `newproj`). The pipeline is: flag validation (`--language`
rust/python/go/typescript, `--type` library/cmdline/tui/gui/webapp, optional
`--stack`, mutually exclusive `--github`/`--gitlab`) -> empty-directory
guard (refuses non-empty targets; codemason artifacts `.codemason/`, `log/`,
`target/` are allowlisted) -> file emission with no silent overwrite
(existing files are reported and left untouched) -> local git init + initial
commit -> optional GitHub/GitLab remote create + push with failure
containment (a failed remote step never undoes the local scaffold; an
existing remote repository is reused instead of failing) -> summary report
(created layout, generated files, language/type/stack, git outcome, remote
status).

Generated content: the codemason workspace (`.codemason/config.json`,
`.codemason/agents/README.md`, `specs/README.md`, `log/`, language-specific
`.gitignore`, `AGENTS.md` stub), a runnable hello-world artifact set from
per-language recipes (`Cargo.toml`/`src/main.rs`, `pyproject.toml`/`main.py`,
`go.mod`/`main.go`, `package.json`/`src/main.ts`; `library` types swap the
binary entry for `src/lib.rs` / `src/<name>/__init__.py` / `<name>.go` /
`src/index.ts`), optional stack overlays (Rust: `axum`, `warp`, `raylib`;
unknown stacks warn and fall back to the base layout), and the documentation
scaffold (`README.md`, `QUICKSTART.md`, `STATS.md`, `docs/`) rendered from
the same recipe data as the code artifacts. In the GUI the command runs as a
foreground operation with streamed progress lines in the message window (a
worker thread performs the blocking emit/git/remote steps; no sub-agent and
no LLM turn is involved). `/new help` (and bare `/new`) prints a usage page
whose language/type value lists are derived from the scaffolder's own
registries. See `docs/howtos/newproj.md` for the user manual.

The GUI and CLI surfaces share one pipeline engine:
`project_scaffold::plan_and_emit()` in
`crates/codemason-tools-extended/src/project_scaffold/mod.rs` performs flag
validation, the empty-directory guard, file emission, stack overlay, and
git init, returning the scaffold summary plus the stack note; each surface
then attaches only its own git/hosting outcome lines to the streamed
progress. The GitHub and GitLab flows share a
`register_origin_and_push(root, url)` helper in `project_scaffold/remote.rs`.

---

# Part IV: Agent Customization & Extension

---

## 11. Custom Agents

### 11.1 Storage Locations

Custom agents can be defined in JSON using the Open Agentic Schema Framework
(OASF):

- `~/.codemason/agents/` — user-global (legacy location)
- `~/.config/codemason/agents/` — user-global (XDG config location, higher priority)
- `.codemason/agents/` — project-local (highest priority)

### 11.2 Agent Schema

```json
{
  "name": "rust-reviewer",
  "description": "Reviews Rust code for idioms and safety",
  "version": "1.0.0",
  "schema_version": "0.7.0",
  "modules": [{
    "type": "codemason/agent/v1",
    "payload": {
      "system_prompt": "You are a meticulous Rust reviewer...",
      "model": "anthropic:claude-sonnet-4-20250514",
      "permissions": [
        { "permission": "edit", "pattern": "crates/**", "action": "allow" }
      ]
    }
  }]
}
```

`version` and `schema_version` are required, and the record must carry exactly
one `codemason/agent/v1` module whose `payload` holds the agent definition
(`system_prompt`, `mode`, `max_steps`, `model`, `skills`, `permissions`, ...).

### 11.3 Template Variables

System prompts and file contexts support variables:

| Variable | Expansion |
|----------|-----------|
| `{{WORKING_DIR}}` | Current working directory |
| `{{FILE_TREE}}` | Project file tree |
| `{{AGENTS_MD}}` | Discovered AGENTS.md content |
| `{{DATE}}` | Current UTC date |

### 11.4 Loading and Diagnostics

Use `/agents` to list loaded agents, view diagnostics, and confirm custom
profiles are parsed correctly. Custom agents display a `[custom]` badge in the
agent picker.

---

## 11B. User-Defined Slash Commands

A Markdown file `<name>.md` defines the slash command `/<name>`
(`codemason-agent/src/user_command.rs`). Files are read from two directories,
and a project file replaces a user-global file of the same name:

| Location | Scope |
|---|---|
| `~/.config/codemason/commands/` | Every project |
| `.codemason/commands/` (nearest, walking up from the working directory) | That project |

The file body is a prompt template. Running the command substitutes the
placeholders and sends the result to the active agent as an ordinary user turn;
the transcript shows the command as typed. An optional `---` frontmatter block
may carry `description`, shown in the slash menu and `/help`; other frontmatter
keys are ignored.

| Placeholder | Replacement |
|---|---|
| `$ARGUMENTS` | Everything typed after the command |
| `$1` .. `$9` | The Nth argument, 1-based; single or double quotes group words; empty when absent |

Rules:

- The name must start with a lowercase letter or digit and contain only
  lowercase letters, digits, `-` and `_`. Subdirectories are not scanned.
- A file whose name is already a built-in command or a user-invocable skill is
  skipped and logged at `warn!`; it never shadows the existing command. A
  plugin command with the same name registers under its namespaced
  `plugin:<id>:<name>` trigger instead.
- A file with an empty body is skipped.
- Commands are loaded at startup and when the focused project changes. The
  `commands_info` tool reports them under `user_commands`.
- The template is prompt text only: it runs no shell command and grants no
  permission, so a project-local command file needs no trust gate.

## 12. Skills System

### 12.1 Overview

Skills are loadable YAML packs that inject tools, system prompts, and file
context into an agent session. They are useful for domain-specific workflows
(e.g., Rust embedded development, Terraform infrastructure).

At startup the agent builds a `SkillCatalog` — a lightweight, metadata-only
list of skill names, descriptions, and trigger phrases. The catalog is cheap to
produce and lets the agent advertise available skills without loading full
skill bodies into the system prompt. Full `SkillInfo` bodies are loaded on
demand when the skill is invoked (`SkillRegistry::catalog()` for discovery,
`SkillRegistry::get()` for activation).

### 12.2 Skill Locations

- Bundled skills in `assets/skills/`
- Custom skills in `~/.codemason/skills/` or `.codemason/skills/`
- OpenSkills in `~/.agent/skills/`, `~/.agents/skills/`, and `~/.claude/skills/`
  (global), plus `.agent/skills/`, `.agents/skills/`, and `.claude/skills/`
  (project), each scanned for `<skill>/SKILL.md` under the
  `openskills-global` / `openskills-project` scopes

### 12.3 Skill Format

```yaml
---
name: rust-embedded
description: You are an expert in embedded Rust (no_std, RTIC, embassy).
allowed-tools:
  - read
  - Edit
  - Bash
  - codeindex_search
---

The skill body follows the closing `---` and is what the model receives.
```

### 12.4 Activation

Skills can be loaded via slash command: `/skills` (or `/skill` / `/skill list`)
lists the registered packs, `/skill <name> [args]` loads and invokes a named
pack, and a bare `/<name>` trigger invokes a user-invocable pack directly.
AgentSkills packs discovered under `.agents/skills/` (project) and
`~/.agents/skills/` (user) appear in the list and are loadable by their
frontmatter name; on a name clash the existing higher-scope pack is preferred.

The agent loads a pack itself with the `Skill` tool (`action: load`): the system
prompt lists the packs and names that tool, which lazy tool loading always sends.
Both routes state the pack's directory, so its bundled scripts can be run.

### 12.5 Tool restrictions (`allowed-tools`)

A `SKILL.md` frontmatter `allowed-tools` key (a single string or a list) limits
the tools a skill run may call. Entries resolve by **case-insensitive** name
comparison against the `ToolRegistry`:
`tool::build_allowed_tool_set` stores each entry under the *registry's* own
spelling (`allowed_tools::resolve_allowed_tool_entry`), so two spellings of one
tool cannot become two keys in the allowed set, and the per-step filter compares
with `allowed_tools::entry_matches_tool` (`eq_ignore_ascii_case`).
Because names are ASCII identifiers, ASCII folding is sufficient and cannot fold
two distinct names together.

The pseudo entry **`any`** (any case, `allowed_tools::ANY_TOOL_ENTRY`) names every
tool: the allowed set is returned empty, which every consumer already reads as
"no allowlist, hide nothing", so the restriction is exactly as if the key were
omitted. It is honoured without consulting the registry, so it never appears in
the unresolved report and does not depend on a registered tool of that name.

There is deliberately **no translation layer**. Because the tool rename adopted
the Anthropic spellings (`AskUserQuestion`, `Bash`, `Edit`, `Glob`, `Grep`,
`EnterPlanMode`, `ExitPlanMode`, `Skill`, `TaskCreate`, `TaskGet`, `TaskList`,
`TaskUpdate`, `Write`), a manifest written for Claude Code resolves on the
registry lookup itself. Nothing consults the `(before, after)` rename table, so a
retired spelling that names a *different* tool is unresolved rather than mapped,
and `Read` - rated too close to `read` and not adopted - is unresolved rather than
silently served by `read`. Case folding resolves *one* tool; it never resolves a
different one.

Every surface that renders a tool list routes through `tool::is_allowed_tool`, so
the case-insensitive rule holds in the sub-agent filters
(`session/processor.rs`, `session/loop_steps.rs`) and the loop `tool_set` path as
well as the primary prompt.

An entry that matches no registered tool is reported once per `(entry, declarer)`
by `tool::allowed_tools::report_unresolved_allowed_tools_once`, naming the entry
and the declaring skill, from the three places a skill's list becomes a
restriction: `Skill` (`action=read|load`), the GUI `/skill` (and bare `/<name>`)
trigger, and the forked-skill resolver. The per-turn prompt path deliberately does
not report - it visits every discovered manifest, including plugin skills the
session never runs, and a per-turn scan adds cost for an entry that constrains
nothing that turn (NFR-006).

---

## 14. Teams

### 14.1 Core Concepts

A **team** is a named workspace with:

- A roster of teammates (each with an agent type and task)
- A shared task list stored in `tasks.json`
- A per-member mailbox stored in `mailbox.json`
- A team configuration in `team.json`

### 14.2 Team Lifecycle

```mermaid
graph LR
    Create[team_create] --> Spawn[team_spawn]
    Spawn --> Work[Tasks + Messages]
    Work --> Idle[team_idle]
    Work --> Shutdown[team_shutdown_teammate]
    Idle --> Cleanup[team_cleanup]
    Shutdown --> Cleanup
```

Mailbox writes are validated at the boundary: a message authored by the lead
(the `team_shutdown_teammate` shutdown request, lead-to-teammate chat) must
carry the lead session id (`MailboxMessage::with_sender_session`,
SEC-codemason-team-003), so a lead-authored message pushed without one is rejected
at the write boundary rather than silently forwarded.

### 14.2a Team leaders

Every team is led by a **team-leader** sub-agent, never by the primary
session (team-leader-agent design):

- The built-in `team-leader` agent, and any custom agent whose definition
  sets `"role": "team-leader"` (`AgentRole::TeamLeader`), may call
  `team_create`; other agents are refused (`not_team_leader`) and told to
  spawn a leader with `new_agent agent="team-leader"`. Leaders may not
  spawn plain sub-agents. The check is in the tool, not only the prompt.
  A leader runs exactly one team: a non-seed `team_create` from a session
  that already runs a team is refused (`leader_has_team`). Teams never
  nest: a teammate always runs with the standard role, whatever its
  `agent_type`. A custom leader always runs as a sub-agent (a `primary` or
  `all` mode is overridden with a warning). The leader tool policy, with its
  own `permissions` after it, is attached to it but not checked when a tool
  runs.
- `/team create <blueprint> [name] [context]` and `/swarm` launch a leader
  child session of the primary; the team is created with that session as
  lead and seeded before the leader's first step. A seed step the
  permission checker refuses fails the launch with an error naming the
  permission; on a stock config add a `team:manage` allow rule.
- Several teams run at once: each has its own `TeamManager` in
  `SessionProcessor.team_managers` (`TeamManagers`, keyed by the unique team
  name). A leader's run is not bound by the background timeout while it
  waits in `team_wait`, and a direct user turn ends that wait early.
  Leaders count against `experimental.max_background_agents`, except a
  turn the user starts by typing to a finished leader
  (`AgentManager::resume_detached`): that resumed turn is exempt, so the
  user can always reach a leader (a deviation from the design's "no
  separate limit" wording).
- The Sessions pane (`sessions_sidebar_state`) lists each leader as a
  `SidebarRow::TeamLeader` (`team-leader: <team>`, collapsible, with a
  `LeaderState` of `Running`, `Crashed` - task gone, team still `Active` -
  or `Done` - team cleaned up) under the session that spawned it, and its
  team's members as `SidebarRow::Teammate` rows (name and status) under it.
  Leaders are found by their agent's role, by the `lead_session_id` of
  `Active` teams on disk, and from the `team.leaders` settings key, which
  records each leader seen (session id -> agent name and team name), so
  both crashed and finished leaders are listed again after a restart; plain
  sub-agent rows are not shown for leaders. Teammate rows leave once the
  team is no longer `Active`; the leader row (and its record) stays until
  its parent session leaves the sidebar (archived or deleted); no record
  is pruned before the session list has loaded. Archiving a session
  cancels the team leaders it spawned, as `/team close` does. The team's
  on-disk format is unchanged.
- Opening a leader or teammate row focuses its session. A prompt typed
  there is a direct user turn: a teammate gets it through
  `TeamManager::send_user_turn`; a leader through
  `AgentManager::send_to_session`, or, when no task runs in its session
  (`task_not_found`), one detached `AgentManager::resume_detached` turn
  under the leader's recorded agent (the built-in `team-leader` when none
  is recorded), at most one starting per session at a time (a second
  prompt meanwhile is held with `[warn] <agent> is still starting`). A
  prompt in a teammate session whose team has ended is refused with
  `[error] this teammate's team has ended`. A refusal is shown on the
  status line as `[error] <reason>` and the prompt stays in the input.

### 14.3 Team Tools

| Tool | Purpose |
|------|---------|
| `team_create` | Create team |
| `team_spawn` | Spawn teammate |
| `team_status` | Team status (task counts, status history, undelivered messages, pending plans, hook failures) |
| `team_message` | Direct message |
| `team_broadcast` | Broadcast to active teammates |
| `team_read_messages` | Read mailbox |
| `team_memory_read` / `team_memory_write` | Team memory access |
| `team_submit_plan` | Submit plan for approval |
| `team_approve_plan` | Lead approve/reject plan |
| `team_task_create` | Add task |
| `team_task_claim` | Claim task |
| `team_task_complete` | Complete task (owner or lead only); optional `result` is stored and handed to dependent tasks |
| `team_task_cancel` | Cancel a pending/in-progress task (lead only) |
| `team_assign_task` | Lead assigns task |
| `team_idle` | Signal idle; refused while the caller has a task in progress, unless `gave_up_reason` says it could not be done, which cancels that task and keeps the reason as its result. The `TeammateIdle` hook runs first and receives `gave_up_reason` on stdin with `team_name`, `agent_id` and `summary`; a rejected teammate keeps its task |
| `team_shutdown_teammate` | Shutdown teammate (graceful/immediate) |
| `team_shutdown_ack` | Acknowledge shutdown |
| `team_wait` | Block until teammates settle; lists the tasks they gave up, with the reasons |
| `team_cleanup` | Remove team state |

**Caller checks.** Every team tool except `team_create` first resolves who is
calling within the team named by `team_name` (`tool::team_caller`). It uses
the session's team context when that names the team. Otherwise it falls back
to the team's `config.json`: the caller is the lead when the session is
`lead_session_id`, and a teammate when the session is a member's `session_id`.
A session that is neither is refused. `team_spawn`, `team_task_create`,
`team_assign_task`, `team_approve_plan`, `team_shutdown_teammate`,
`team_cleanup` and `team_wait` are lead-only. `team_wait` without `team_name`
waits on the caller's own team.

**Teammate turns.** A teammate's agent loop stays alive between turns. After
each turn it runs another one when the member holds an auto-claimed task, or
when it has unread mail it has not yet been prompted about. Otherwise it waits.
New mail, an auto-claim, a resume and a graceful shutdown request all wake it.
Suspended, blocked and plan-pending members are not woken
(`TeamManager::next_teammate_turn`).

**Roster writes.** Every read-modify-write of a team's `config.json` goes
through `TeamStore::update`, which holds the exclusive lock from read to write.

**Team runtime.** Before tool dispatch, the session processor binds a
`TeamManager` for the team its session leads, in every entry point (GUI,
`run`, `serve`, ACP). See `SessionProcessor::ensure_team_manager`. It reconciles
members queued in `Spawning` and starts the watchdog. A `team_spawn` that runs
before the runtime is bound is refused with an instruction to retry. The
processor holds the runtime in a rebindable `TeamManagerSlot`. A manager whose
team is gone is unbound, atomically. The processor keeps a live manager of
another team rather than replacing it, so concurrent sessions do not fight over
the slot. The GUI rebinds when its active team changes. A manager refuses to spawn into a team it does not drive.
`team_shutdown_teammate` and `team_task_cancel` fall back to acting on disk when
the bound manager drives another team.

### 14.4 Team Slash Commands

| Command | Purpose |
|---------|---------|
| `/team create <blueprint> [name] [context]` | Launch a team leader that creates and leads a team from the blueprint |
| `/team close` | Close current team |
| `/team clear` | Reset current team state |
| `/team delete <name>` | Delete a team |
| `/team cleanup` | Tear down current team |
| `/team message <to> <text>` | Send direct message |
| `/team test` | Run a live self-test of the team runtime, pass/fail per step |

### 14.5 Task Dependencies

Tasks can declare `depends_on` task IDs. A task cannot be claimed until all its
dependencies are completed.

### 14.6 Plan Approval Workflow

1. Teammate calls `team_submit_plan`.
2. Lead reviews and calls `team_approve_plan` (approved=true/false).
3. On approval, teammate proceeds with implementation.

### 14.7 Blueprints

#### Blueprint Storage Locations

- `~/.codemason/blueprints/teams/<name>/`
- `~/.config/codemason/blueprints/teams/<name>/` (higher priority than the legacy location)
- `.codemason/blueprints/teams/<name>/` (highest priority)

#### Blueprint Directory Structure

```
<blueprint>/
├── spawn-prompts.json   # Agent type definitions
├── task-seed.json       # Initial task list
└── context.md           # Shared context
```

#### spawn-prompts.json Format

```json
{
  "agents": [
    {
      "name": "security-reviewer",
      "agent_type": "general",
      "prompt": "Review the target files for security issues..."
    }
  ]
}
```

#### task-seed.json Format

```json
{
  "tasks": [
    { "title": "Scan for injection risks", "description": "..." }
  ]
}
```

#### Blueprint Slash Commands

| Command | Purpose |
|---------|---------|
| `/team create <name> --blueprint <bp>` | Create team from blueprint |

#### Work Context Propagation

When a team is created with a blueprint, the work context is prepended to every
teammate's spawn prompt. This context includes target directories, expected
outputs, and any constraints.

#### Blueprint Best Practices

- Keep prompts under ~500 words.
- Reference files by path rather than pasting content.
- Spawn one teammate per independent work item.
- Use `/team_wait` after spawning to avoid racing ahead.

### 14.8 Team state machines and their on-disk record

Four rules the team runtime now enforces rather than merely documents (spec
`teamssetup`). Each is tightening-only: no capability is removed, and every
refusal is visible in the event stream and the tool result rather than silent.

#### 14.8.1 One member-status writer

`TeamManager::set_member_status` is the single writer of a member's status. It
validates the move against the member status transition table, applies the
destination status's side effects, persists the roster once, appends one record
to the team's `status-history.jsonl`, and publishes exactly one
`Event::TeammateStatusChanged { from, to, cause }`. Nine direct
`member.status = ...` sites were consolidated onto it, so a transition cannot be
persisted without being logged and cannot be logged without being published.

`MemberStatus` exposes the predicates every guard now uses instead of
re-spelling a status list: `is_terminal` (`Stopped`, `Failed` - no session
behind it, only a respawn revives it; `ShuttingDown` is deliberately **not**
terminal because its session still exists and is awaiting a shutdown ack),
`is_parked` (`Idle`, `PlanPending`, `Blocked`, `Suspended` - alive but not
attached to work, so time spent there is not evidence of a wedge and the
watchdog must skip it) and `is_live` (`Spawning`, `Working`, `ShuttingDown`).

`status-history.jsonl` carries one JSON object per line
(`{timestamp, agent_id, name, from, to, cause}`), so `team_status` can answer
"why did this teammate stop?" *after* the events that answer it have gone past -
a tool call is not a listener. The file is append-only and bounded: before an
append that would pass `MAX_HISTORY_BYTES` it is renamed whole to
`status-history.jsonl.1` and the new record starts a fresh live file.
`team_status` renders the last `STATUS_HISTORY_LIMIT` (5) transitions per member,
oldest first, under a `Status history` block beneath each roster row.

#### 14.8.2 One task-status transition table

`TaskStatus::can_transition_to` and `transition_task` are the single writer of
`Task::status`, so the four claim paths and both completion paths cannot
disagree about which moves are possible, and an illegal move is refused with a
message naming the task, its actual status, and the table row that forbids it.

`TaskList::validate()` runs before every persisted write (`TaskStore::write_locked`,
the one function every list passes through, cached or not) and refuses duplicate
task ids, a `depends_on` edge naming no task in the list, and a dependency cycle
(detected by a three-colour iterative DFS), naming the offending task, the
missing id plus the ids that exist, or the closing chain
(`task-001 -> task-002 -> task-001`). The refusal is prefixed
`refusing to write invalid <path>: ...` and leaves `tasks.json`
byte-identical, so a task that could never be claimed is never persisted.

#### 14.8.3 Completion requires ownership, adoption requires consent

`team_task_complete` accepts a completion only from the task's `assigned_to`
agent or the lead; a task assigned elsewhere is refused and **not**
re-assigned, with `rejection_reason` set to `not_owner`, `not_claimed` (still
`pending`) or `already_completed`, and the current `owner` reported alongside.
Every refusal leaves the task list untouched. A `TeamTaskCompletionRejected`
event carries the same facts, so a remote consumer sees the refusal and the rule
that fired.

A second session that opens a team directory must take the team over explicitly
(`AdoptTeam::Adopt`, i.e. `adopt: true`); without it the session gets an error
naming the owning session rather than quietly competing for the same task list.
A successful adoption publishes `TeamAdopted` with the previous lead session id
and the task ids the adoption reset.

#### 14.8.4 Hook failures are recorded, never mistaken for approval

A configured quality-gate hook that cannot run - its command fails
`validate_hook_command`, fails to spawn, or exceeds the 30-second
`HOOK_TIMEOUT` - appends one JSON object per line to the team's
`hook-failures.jsonl` (`{timestamp, event, hook, reason, detail}`, with `reason`
one of `invalid`, `spawn_failed`, `timeout`). The file is append-only and
bounded: at 1 MiB it is rotated whole to `hook-failures.jsonl.1` (replacing the
previous generation). Recording is best-effort, so the ledger can never change a
hook's verdict - but the count is surfaced in `/team show <name>` and
`team_status`, so an inert hook is never mistaken for one that ran and approved.

#### 14.8.5 Parked members and blocked exits

The watchdog's eligibility test is `MemberStatus::is_live()`, so a parked member
is never failed for taking no progress, and a team whose config cannot be read
yields "not live" rather than being failed on a guess. `resume` accepts a
`Blocked` member as well as a `Suspended` one, and when a task completes every
`Blocked` member whose last unmet dependency is now satisfied is moved to `idle`
automatically and published as `TeammateResumed`, so the common case needs no
operator verb. `team_wait` reports parked members distinctly instead of waiting
out its clock on them, and `team_cleanup`'s guard blocks only on live or
shutting-down members (parked and terminal members never block; `force: true` is
the only override, and `/team cleanup` and `/team delete` share the guard).

---

## 15. Swarm Mode

### 15.1 How Swarm Works

The `/swarm <prompt>` slash command decomposes a user request into parallel
subtasks and spawns multiple agents to work on them concurrently. When every
subtask has finished and at least one completed, a synthesis step (one LLM call
on the session's selected model, `SYNTHESIS_SYSTEM_PROMPT`) combines the goal
and each task's status and stored result into a final answer, shown in the chat
as "Swarm Result". With no model selected the swarm ends with the status table
only; a failed synthesis call (including a provider stream error) is reported
as "Synthesis Failed". Cancelling the swarm aborts a synthesis call still in
flight, and an answer for a swarm that is no longer current is dropped.

### 15.2 Swarm Slash Commands

| Command | Purpose |
|---------|---------|
| `/swarm <prompt>` | Decompose and run parallel swarm |
| `/swarm status` | Show active swarm tasks |
| `/swarm cancel` | Cancel active swarm and clean up its team |
| `/swarm save <name>` | Open the active swarm in the workflow editor as an unsaved workflow (19H.11) |
| `/swarm test` | Run a fixed self-test goal as a real swarm (decomposition, ordering, synthesis) |

### 15.3 Decomposition Format

Swarm decomposition returns a JSON list of subtasks (`SwarmDecomposition`);
`agent_type` and `model` are optional:

```json
{
  "tasks": [
    { "id": "s1", "title": "Find auth files", "description": "Find all auth-related files",
      "depends_on": [], "agent_type": "explore" },
    { "id": "s2", "title": "Review auth", "description": "Review auth logic for issues",
      "depends_on": ["s1"] }
  ]
}
```

A teammate completes its task with `team_task_complete`, passing an optional
`result` (a short account of what it found or changed, cut at 16 KiB). The
result is stored on the task in `tasks.json`. A swarm team runs with
`auto_claim_tasks` off: each task is pre-assigned to its own teammate (a ready
task at spawn, a dependent one at unblock), so an idle teammate never takes
another subtask without its description and dependency results. A subtask is
unblocked once every subtask it depends on is completed in the task list. A
teammate that goes idle without calling `team_task_complete` counts as finished:
its subtask is completed for it, firing the `TaskCompleted` hook, before its
dependents start. A cancelled subtask, or one whose teammate failed or was
stopped before completing it, never satisfies a dependency. A teammate that
cannot do its subtask calls `team_idle` with `gave_up_reason`: the subtask is
cancelled with the result `Gave up: <reason>`, so its dependents never start.
When every teammate has ended, the subtasks still open are completed, except
those of a `Failed` teammate, which the tally counts as failed. When a blocked subtask is
unblocked, its prompt is rebuilt with a "Results from dependencies" section
holding each predecessor's result (up to 4 KiB each); a predecessor with no
result is marked so the teammate inspects its changes directly. The
completion report shows the first line of each task's result.

### 15.4 Swarm State

Swarm state is tracked in memory and via the team store when teammates are
used. The GUI Sessions pane lists the swarm leader and its members with their status (row tooltips).

### 15.5 Limitations

- Swarm requires a provider with enough throughput for parallel calls.
- Cloud providers may hit rate limits; exponential retry backoff mitigates this.
- Synthesis depends on the quality of subtask outputs.

---

## 16. Autopilot Mode

### 16.1 How Autopilot Works

Autopilot runs the agent loop without requiring user approval for each step. It
is useful for long-running, low-risk tasks.

### 16.2 Autopilot Slash Commands

| Command | Purpose |
|---------|---------|
| `/autopilot on` | Enable autopilot |
| `/autopilot off` | Disable autopilot |
| `/autopilot on --max-tokens N` | Enable with token budget |
| `/autopilot on --max-time N` | Enable with time budget (seconds) |

### 16.3 Safety Limits

| Limit | Default | Description |
|-------|---------|-------------|
| Max iterations | 50 | Hard cap on tool/turn loops |
| Max tokens | configurable | Total token budget |
| Max time | configurable | Wall-clock budget |
| Permissions | auto-approve | Only within allowed rule set |

### 16.4 Completion Signalling

Autopilot ends when:

- The agent calls `agent_complete(summary)`.
- A safety limit is reached.
- A reply was cut off because the model's context window is full.
- The user sends `/autopilot off` or `Esc`.

While a `/spec impl` run of the session is paused (its last turn failed, was
stopped or was cut off, or its reply was blocked), autopilot sends no
continuation, and one that was pending is dropped. It stays on, and its time
limit still counts. After the next good turn, from a prompt that the user typed or
queued, the run sends its open task again, and autopilot goes on with it.

The wake-ups of Auto-fix wait too: while the run is paused they are queued, and
one that was queued before the pause stays in its place
(`SessionView::next_queued`). The user's own entries go past them, also with `Next` and
`/queue next`. If the turn that continues the run fails or is cut off, they go
on waiting. Once the run goes on, the queue is sent at the end of a turn as
usual. If the run ends in the pause, the next housekeeping pass sends them.

### 16.4.1 `new_agent` parameter contract

`new_agent` spawns a sub-agent with a bounded task. The sub-agent MUST finish
with `agent_complete(summary)` as its final action — every sub-agent run,
without exception (including failed or empty runs, where the summary describes
what was attempted). The sub-agent system prompt carries a mandatory
"Sub-Agent Completion Protocol" section enforcing this; a run that ends
without the call leaves the task entry running and stalls `wait_agents`.
The mandatory section title itself is "Sub-Agent Completion Protocol
(MANDATORY - HARD REQUIREMENT)" and the per-turn `agent_complete` tool
description repeats the requirement so it is visible in the tool
reference as well.

A separate "Deliverable Enforcement (FILE-WRITE TASKS)" section requires a
sub-agent whose prompt names a file to call `Write`/`create` and verify the
file BEFORE `agent_complete`; an `agent_complete` whose promised file was
never written is a failed run. Every completed sub-agent run (detached or
not) also persists its FULL output to `log/subagents/<task-id>.md`, and the
`SubagentComplete` event carries the real loop `finish_reason`
(`stop`/`truncation`/`length`/`context_window`/`content_filter`/`cancelled`/`error`) recorded by the session
loop so a provider-side cut is reported as truncation, not a healthy finish.
A provider that reports a **tool-use finish with no parsed tool call** is
treated the same way (spec `uniformtools` FR-022): the step is reclassified as
`Truncation` so the text-format tool-call recovery gets its chance, and a
reply with no recoverable markup ends the run with the "reply may be
incomplete" notice instead of being presented as a clean answer.
`new_agent` selects exactly one of three execution contracts from
`background` and `detached` (spec `agentssetup` FR-001, FR-003): *foreground*
(`background` absent or `false`, blocking, response returned inline),
*background* (`background: true, detached: false`) and *detached*
(`background: true, detached: true`). The contract is derived once into an
`Execution` enum so no code path can silently degrade a detached request. A
call with `detached: true` and `background` absent or `false` is **refused**
with an error naming both parameters and the two legal combinations: there is
no detached-foreground contract. A detached task is excluded from
`list_agents` and `running_background_count`,
cannot be awaited with `wait_agents`, and its completion is reaped without a
chat injection while remaining visible in the Sessions pane and
`tasks_snapshot`.

The Sessions pane gives that contract per row in its tooltip (spec `agentssetup` FR-020). The
`Event::SubagentStart` variant carries `detached` alongside `background`, the
task registry fills both from the entry it actually spawned, and the GUI stores
them on the painted row, so the row's tooltip reads `fg`, `bg` or
`detached` from the registry instead of inferring it from `background` (which a
detached run also sets). The flag travels to remote consumers in the SSE
`subagent_start` payload for the same reason.

**The system prompt teaches the same contract (FR-025).** The `## Sub-Agent
Spawning` block a *primary* agent receives carries four named teaching
obligations, in the tool descriptions' vocabulary rather than a paraphrase of
it, so a model that plans a batch is not left to infer the rules from a refusal:

- **Three execution contracts.** Each is named with the `background` /
  `detached` shape that selects it (`background` absent or `false`;
  `background: true, detached: false`; `background: true, detached: true`), the
  background contract's three consequences are stated (listed by `list_agents`,
  awaitable with `wait_agents`, injected on completion) against the detached
  contract's inverse (fire-and-forget), and the illegal combination is named as
  **refused** rather than degraded.
- **The limit, its occupancy, and how to free a slot.** The block states the
  configured limit (substituted for the `MAX_BG_TASKS` placeholder from
  `experimental.max_background_agents`, so the prose and the enforcement cannot
  drift), that occupancy counts `running`, `suspended` **and** `terminating`
  background tasks while never counting a detached or foreground one, and the
  cancel-to-free rule in those words: *to free a slot, CANCEL - do not suspend*,
  because suspending frees no headroom (FR-030). It also says a cancel is only
  *requested* when `cancel_agent` returns, with the slot freeing when the
  registry reaches the terminal `cancelled` status (FR-013), and points at
  `list_agents`' `limit` / `occupancy` / `headroom` report, which describes the
  whole session even under a `status` filter (FR-011, FR-035).
- **The await contract.** `wait_agents` blocks until the awaited tasks settle;
  `task_ids` and `timeout_secs` are both named; every settled task reports its
  canonical registry status (`completed`, `failed`, `cancelled`, `timed_out`)
  so a cancelled task is never reported as a failure (FR-014); `suspended` is
  *not* settled and `timed_out` *is* (FR-015, FR-017); and a detached task can
  never be awaited (FR-044) while a foreground task is not awaited at all
  because it returned inline.
- **The durable report path.** `log/subagents/<task-id>.md`, surfaced as
  `output_file` in the `wait_agents` output, its metadata `results` entries and
  the `list_agents` table, plus the absence case: a finished task with no durable
  copy is reported as in-memory only rather than having the field omitted
  (FR-018, FR-032), so a caller never reads a path that does not exist.

**Durable-copy absence is a reported fact, not a missing field (FR-018, FR-032,
FR-043).** `persist_task_output` returns `None` when the report cannot be written
(an unwritable or read-only `log/subagents/`, a full disk, a failed rename). The
task still completes with its result in memory, so before this change the caller
saw only the *absence* of `output_file` and could not tell "the write failed and
the only copy is in memory" from "this task has no report" - a model reading the
first shape as the second `read`s a path that was never created and loses the
findings when the text is truncated. Both surfaces now name the condition through
one shared constant, `codemason_agent::tool::wait_agents::IN_MEMORY_REPORT_NOTE`:

- `list_agents` list rows print `-> [memory] <status> - report is <note>` where a
  persisted task prints `-> [file] Full report: <path>`, and the detail view
  prints `Output File: none - <note>` instead of the `Output File (full
  untruncated report)` heading it prints for a real path (FR-032).
- `wait_agents` prints `[memory] No durable copy: <note>` in the content where a
  persisted task prints `[file] Full report: ...`, and its `results` entries
  carry `report_persisted: false` plus `report_location: "in_memory_only"` (with
  `output_file` present and `null`, so a presence check cannot mistake the
  absence for a shape change); the `tasks` roll-up repeats the flag (FR-043).
- Only a *settled* task reports the verdict: a running or suspended task has not
  had a write attempted yet, so neither surface claims one failed. The verdict
  is derived in `durable_copy_absence_note`, which both tools call, so the two
  cannot drift into describing the same condition differently.

**A detached task is refused by contract, not reported as unknown (FR-044).** A
detached task (`new_agent` with `background: true, detached: true`) is
fire-and-forget: `AgentManager::list_agents` excludes it, `wait_agents`' wait set
is seeded from that listing, and nothing ever injects its completion into the
session - so a wait on its id can never settle. Before this change such an id
fell through the settled-set scan, the wait set came out empty, and the caller
was told "No running background tasks to wait for": the tool described the *one*
thing that was not wrong (the id is real) and named no way forward.

`wait_agents` now checks every requested id against the whole registry -
`list_agents` cannot be asked, precisely because it hides detached entries -
before it subscribes to the event bus or counts a waiter, so a refused call
leaves the registry exactly as it found it. A detached id returns an error
carrying the machine-readable reason `task_detached` (`REASON_TASK_DETACHED`)
whose message names, in one pass: the task (short id, full id, agent name), the
contract as the spawn shape that produced it (`background: true, detached:
true`), why a wait cannot settle (excluded from `list_agents`, never awaited,
never injected), and the durable report file `log/subagents/<task-id>.md` - the
recorded `output_file` when the run has finished, the expected path when it has
not - together with the `read` tool call that recovers it. It ends by naming
both ways forward: `list_agents` for the tasks this session *can* await, and
`new_agent(background: true, detached: false)` for a sub-agent whose result
should come back here. The word "unknown" appears nowhere in it, which is the
distinction the requirement is about.

The refusal is scoped to `detached: true`: an ordinary background task is
awaitable exactly as before, and a detached id listed alongside an awaitable one
refuses the whole call rather than awaiting the half it can see.

The block is scoped to `AgentMode::Primary`; a sub-agent receives the completion
protocol instead and cannot spawn. Because the block is rendered prose it cannot
be guarded by FR-016's schema-scan, so
`test_subagent_prompt_contract::the_prompt_uses_the_same_vocabulary_as_the_tool_descriptions`
asserts agreement in both directions against the *live* `description()` strings
rather than a hand-copied word list: a term the descriptions teach and the prompt
does not (or vice versa) is a build failure. The four teaching obligations are
pinned by `::the_prompt_teaches_the_three_execution_contracts`,
`::the_prompt_teaches_the_limit_and_how_a_slot_is_freed`,
`::the_prompt_teaches_the_await_contract` and
`::the_prompt_teaches_the_durable_report_path`, and the primary-only scoping by
`::the_contract_block_is_scoped_to_primary_agents`.

Every tool in the family (`new_agent`, `cancel_agent`, `list_agents`,
`wait_agents`) and `bg` declares a closed parameter set
(`additionalProperties: false`) and enforces it through one shared validator,
`codemason_agent::tool::param_schema::validate_tool_input` (spec `agentssetup`
FR-004, FR-038). A call carrying a property the schema does not declare is
refused with an error naming every unknown key and listing the declared ones,
instead of being silently ignored - a misspelled `backgound: true` no longer
degrades to the foreground contract. The check runs first in each tool's
`execute`, before any `AgentManager` / service lookup, so a bad call shape is
reported as a bad call shape rather than as a missing environment. `bg`
additionally refuses a *declared* property its selected action does not read
(`lines` on `status`, `timeout` on `spawn`), and `wait_agents` refuses a
`task_ids` element that is not a string instead of dropping it, so every
declared parameter is honoured or refused (FR-002).

The optional `model` override accepts one documented spelling set
(`provider/model` and `provider:model`), and every surface that documents it
says the same thing (FR-006). `provider/model` is **preferred**: the resolver
tries `/` before `:`, and a string carrying neither separator is ignored with a
warning rather than guessed at. The four surfaces are the `model` property's
schema description, the `new_agent` tool description, the primary-agent system
prompt, and `README.md`; `test_model_override_spellings.rs` pins the first
three so drift becomes a build failure, and the same test asserts the two
documented shapes are the ones the resolver accepts.

Every precondition failure in the family is an **error**, not a successful
result whose content is prose (FR-009): a caller cannot mistake "you may not do
this" for an answer. In particular, `new_agent` called from a session with an
active team context is refused with the machine-readable reason
`team_context_active` (FR-045, FR-009). The refusal names the team and this
session's role and keeps the previous guidance text verbatim: a lead is pointed
at `team_spawn`, `team_task_create`, `team_assign_task` and `team_message`; a
teammate at `team_read_messages`, `team_task_claim`, `team_task_complete` and
`team_idle`. No sub-agent task starts.

**Reason codes (FR-010, NFR-005).** Every sub-agent tool failure a caller could
branch on carries a stable machine-readable code beside its human message, so a
caller never has to pattern-match English prose:

| Code | Raised by | Condition |
|------|-----------|-----------|
| `limit_reached` | `new_agent` (via the registry) | the background limit is full |
| `contract_refused` | `new_agent` | `detached: true` without `background: true` |
| `team_context_active` | `new_agent` | a team context owns this session |
| `invalid_timeout_secs` | `new_agent` | `timeout_secs` is not a positive integer |
| `manager_unavailable` | all four | the tool ran where no `AgentManager` is wired |
| `task_not_found` | `list_agents`, `cancel_agent` | the id names no task for this session |
| `wrong_session` | `cancel_agent` | the task exists but belongs to another session |
| `cancel_failed` | `cancel_agent` | the registry rejected the cancel request |
| `invalid_status_filter` | `list_agents` | `status` is outside the declared set |
| `no_tasks` | `list_agents` | the listing matched nothing |
| `invalid_task_ids` | `wait_agents` | `task_ids` is not an array of strings |
| `wait_timed_out` / `wait_settled` | `wait_agents` | the wait outcome |
| `unknown_action` / `parameter_not_accepted` / `service_unavailable` | `bg` | the shell-task tool's own refusals |

Codes travel in the shape the failure takes. An **error** carries it at the head
of its message (`reason_code: <code>: <explanation>`), read back with
`tool::param_schema::reason_in`; a failure reported as a **result** (the
`cancel_agent` unknown-task case, an empty listing, the wait outcome) carries it
as `metadata.reason`. The task registry prefixes its own code with
`param_schema::prefixed` and `new_agent` lifts it into the tool-error envelope,
so one code is visible whichever layer refused. `bg`'s unknown-action refusal
also names the supported action set, and every refusal names at least one
supported next action (NFR-005).

**The limit is reported, not just enforced (FR-011, FR-029, FR-035, NFR-003).**
`AgentManager::limit_report()` returns one
`BackgroundLimitReport { limit, occupancy, headroom, occupying_ids }` from the
same `DashMap` scan the spawn path already performs, counting through the single
`occupies_limit` predicate that also defines `running_background_count`, so a
listing and a spawn refusal can never disagree and no storage read is added.
Occupancy counts `running` **and** `suspended` background tasks (a suspended task
keeps its wall-clock budget and can resume, FR-030), excludes `detached` ones, and
is manager-wide because the limit is. `headroom` saturates at zero, so a limit
lowered below the occupancy never reports a negative number of free slots.
Suspending a task therefore frees **no** headroom: the spawn refusal for a full
limit names the suspended task among the occupying ids and says
`suspending does not free a slot`, so cancellation - not suspension - is the
supported way to free one early.

`list_agents` carries `limit`, `occupancy`, `headroom` and `occupying_task_ids`
in the metadata of **every** exit path - populated listing, empty listing, detail
hit and detail miss - and prints one content line,
`Background limit: 1/2 slots in use, headroom 1. Occupying tasks: <id>, ...`
(the `Occupying tasks` clause appears only while a slot is in use), so a model
reading only prose still sees the headroom. The figures are computed **before** the
`status` filter is applied, so a filtered listing describes the whole session
rather than the subset it shows (FR-035). When `new_agent` is refused for the
limit, the error names the limit, the occupancy, the headroom and the occupying
task ids as well as its `limit_reached` code (FR-029), so the caller can cancel a
specific task instead of guessing. The system prompt's concurrency block points at
the headroom for the same reason. Covered by
`test_task_registry_bookkeeping::limit_report_counts_running_and_suspended_background_tasks`,
`::spawn_refusal_names_limit_occupancy_and_occupying_tasks`,
`test_list_agents_tool::limit_occupancy_and_headroom_are_reported`,
`::limit_report_composes_with_a_status_filter` and
`::detail_mode_reports_the_limit_on_hit_and_miss`, and
`test_task_suspend_resume::suspended_task_still_occupies_the_limit` drives the
real `suspend_task` transition and asserts occupancy is unchanged by it.

`waiter_count` - the registry's tally of in-flight `wait_agents` callers - is
reported per task by `list_agents` (FR-012): in a listing row
(`-> N active waiter(s)`), in the `task_id` detail view (`Active Waiters: N`)
and in the detail metadata (`waiter_count`), and on the matching Agents-panel row
as a `[wN]` suffix. It is reported **only when greater than zero** and only for a
task that has not finished, so a task nobody awaits never paints a `0` that reads
as a defect and a completed task's leftover tally is not mistaken for a live
queue. The Sessions pane's row tooltip takes the count from the registry snapshot it already
merges, so a suspended task keeps showing its queued waiters. Covered by
`test_list_agents_tool::detail_mode_reports_the_waiter_count_of_an_awaited_live_task`,
`::detail_mode_omits_the_waiter_count_when_nobody_is_waiting`,
`::detail_mode_drops_the_waiter_count_after_the_wait_returns`,
`::list_mode_marks_only_the_awaited_live_task`,
`::a_finished_task_never_reports_waiters`,
`test_agents_window_table::an_awaited_live_row_paints_its_waiter_count`,
`::an_unawaited_row_paints_no_waiter_marker` and
`::a_suspended_awaited_row_still_paints_its_waiters`. The waiter marker is fitted
into the label column, so
`::the_waiter_marker_does_not_move_the_pinned_controls` asserts the `[stop]` and
`[x]` columns stay pinned after it.

Every settled task carries a `status` string that is the canonical
`TaskStatus::as_str()` label the registry recorded - `completed`, `failed`,
`cancelled` or `timed_out` - in `wait_agents` content (`[...] **<agent>** (task
<id>, <status>)`), in its `results[]` entries and in its `tasks[]` entries
(FR-007, FR-014). The status is taken from the registry entry, **not** re-derived
from the `success` boolean: a task that was cancelled is reported as `cancelled`
and one that failed as `failed`, so the two terminal states never collapse into
one label. The same rule applies on the event path - a `SubagentComplete` carrying
`success: false` whose entry is `Cancelled` reports `cancelled`, because the
registry, not the event, is what distinguishes them. A cancelled task publishes
`SubagentCancelled` rather than `SubagentComplete`, so it reaches the wait only
through the registry scan; that asymmetry is exactly why the label is sourced
from the entry. `success` is kept alongside `status` as its boolean refinement
(and always agrees with it) so callers written against the older metadata shape
keep working. The implicit wait seeds every settled background task, matching on
`TaskStatus::is_terminal()` instead of a hardcoded status list, so a task that hit
its per-call time bound (FR-017) is reported like one that was cancelled or
failed rather than silently vanishing from the count. Covered by
`test_wait_agents_results_meta::test_wait_agents_reports_cancelled_not_failed`,
`::test_wait_agents_status_uses_the_canonical_task_status_vocabulary`,
`::test_wait_agents_keeps_success_boolean_as_a_refinement` and
`::test_wait_agents_event_path_prefers_registry_status_over_the_event_boolean`.

**One definition of "finished" (`TaskStatus::is_terminal`).** `Completed`,
`Failed`, `Cancelled` and `TimedOut` are terminal; `Running`, `Suspended` and
`Terminating` are not. Reaping (`drain_completed`), result injection, kill
refusal, both wait tools and the GUI Sessions pane all consult that one predicate,
so a new status cannot be classified as finished on one path and live on another
(`codemason_agent::tool::wait_agents::is_settled` is a thin delegate to it).
`drain_completed` previously treated anything that was not `Running` as settled,
which injected a *suspended* or *terminating* task as an empty completion and then
removed it from the registry - a later `resume_task` failed with "not found" and
the real result was lost. It now skips a non-terminal entry entirely.

The same predicate closes three adjacent lifecycle holes:

- `kill_task` refuses a `timed_out` task instead of re-killing a run that already
  ended;
- `suspend_task` and `resume_task` check and set the status under one guard, so a
  task that finished between the check and the write is not overwritten back to
  `Suspended`, and the park flag is stored under that same guard;
- `cancel_all` also cancels suspended tasks, and a finished foreground
  (`spawn_sync`) entry is marked reported and reaped by the next drain instead of
  living for the process lifetime. `spawn_sync` returns the snapshot taken under
  the completion guard, so a concurrent drain cannot reap the entry it just
  reported and turn a successful run into "vanished after completion".

`new_agent`'s foreground metadata reports the registry status rather than a
hard-coded `completed`, so a foreground run that failed is not reported as a
success.

**A settled task keeps its result across a reaping race.** `Event::SubagentComplete`
carries the terminal `status` and `output_file` alongside `success`, so the
Sessions pane renders the real outcome and the durable report path without a
second registry lookup that could race with the drain having removed the entry.
A failed run logs `[err] Task failed`.

**The background drain flag is not cleared while work is outstanding.**
`AgentManager::has_pending_background` (the flag that lets the completion drain
skip a scan) is cleared only when no background task is live *and* no other
session has a pending result, and every background completion re-arms it, so a
result is never stranded by a scan that ran while a sibling was still working.

A task that has **not** settled when the wait returns is reported by its real
state too, so a parked task is never described as running (FR-015). The
partial-result headline separates the two: `N task(s) still running: <ids>` names
only tasks that are actually working, and `N task(s) suspended (parked - nothing
progresses until they are resumed or cancelled): <ids>` names the parked ones; a
wait holding only running tasks keeps the original wording. The metadata splits
the same way, with `still_running` / `still_running_count` carrying only live
work and `suspended` / `suspended_count` carrying the parked ids, while
`unsettled` lists every unsettled task with its canonical `status` (`suspended`
for a parked one). This required two corrections inside the wait: the
pre-subscription collection and the periodic scan both treated "not `Running`"
as "settled", which collected a parked task as an empty completion, and
`AgentManager::increment_waiter` refused a non-`Running` task, which is what made
the parked task look collectable - it now increments for `Running` **and**
`Suspended`, because a wait parked on a suspended task is an active waiter
(FR-030, and the `waiter_count` FR-012 reports). Covered by
`test_wait_agents_suspended::test_wait_agents_reports_suspended_task_as_suspended`,
`::test_wait_agents_unsettled_entries_carry_the_suspended_status`,
`::test_wait_agents_keeps_a_running_task_out_of_the_suspended_set` and
`::test_wait_agents_mixed_running_and_suspended_are_reported_separately`.

The four tools read and write one object (`AgentManager::tasks`), so they carry
one permission taxonomy (spec `agentssetup` FR-005) - three categories over one
registry, never `none`:

| Tool | `permission_category()` | Why |
|------|-------------------------|-----|
| `new_agent` | `agent:spawn` | the only action that creates a task |
| `cancel_agent` | `agent:control` | a control action on a task that already exists |
| `wait_agents` | `agent:control` | the same control action, blocking instead of terminal |
| `list_agents` | `agent:read` | a read-only observation of the registry |

`cancel_agent` previously reported `agent:spawn`, which conflated "start work"
with "stop work": a policy could not grant spawning while denying cancellation.
`list_agents` previously reported `none`, which short-circuits the permission
layer entirely (`processor.rs` returns before any rule lookup), so a policy
written against its category never ran - and a read of another agent's work is
something a policy must be able to deny without denying the spawn. The
classification tightened and the interactive outcome did not: all four remain in
`AUTO_APPROVED_AGENT_TOOLS`, so no sub-agent call gains a prompt. The `--dry-run`
family table keeps its count (the `agent` family grows 4 -> 5, the family total
stays 21), and `test_agent_permission_taxonomy.rs` pins all four categories as
literals so a regression cannot agree with itself.

### 16.4.2 Live sub-agent output overlay

The GUI output-view overlay (opened with `/team focus`) renders the target session's persisted transcript from
SQLite, so a running sub-agent's steps are visible mid-run, not only after
completion. Two mechanisms keep the overlay in step with the run:

- the session loop's interim assistant save persists completed tool-call
  parts into the child session's message row as each step finishes (the
  M-008 save gate is a total-parts count, so a tool-only step still saves;
  FTS stays untouched until the final save), and
- the overlay's line-cache generation key mixes in the same per-session
  step / tool-call counters the Sessions pane's tooltips show, so the cache rebuilds
  whenever the agent advances and otherwise reuses the rendered rows
  (PERF-048 invariant).

Before the counter mix, the generation key (message count + `edit_seq`,
neither of which changes mid-run) kept the overlay frozen at whatever it
rendered when opened; before the total-parts gate, a tool-only step skipped
the interim save entirely, so nothing new was visible until the final save.

### 16.5 Status Display

Autopilot state is shown in the status bar as `AUTOPILOT` with iteration and
token counters.

---

## 16A. Scheduled

A scheduled job runs an agent or a workflow (19H) at a time, again and again, or for a webhook;
each time it runs is a run. Jobs are created in the app or declared in the user config. The job
engine (19F) stores and runs both. This section holds the schedule grammar, the commands and
the dialog, which show the jobs of both sources.

### 16A.1 Schedule Grammar

Three schedule forms are supported:

| Form | Behaviour | Example |
|------|-----------|---------|
| `at <timestamp>` | One-shot. Fires once at the specified time. | `/scheduled add nightly general at 2027-01-15T09:00:00Z "Run tests"` |
| `from <timestamp> every <duration>` | Repeating. First fire at the timestamp, then every duration. | `/scheduled add nightly general from 2027-01-15T09:00:00Z every 30m "Run tests"` |
| `every <duration>` | Repeating, no explicit start. First fire is duration from now. | `/scheduled add nightly general every 2h "Run tests"` |

Durations are a positive integer + unit:

| Unit | Meaning | Aliases |
|------|---------|---------|
| `m` | minutes | `min`, `mins` |
| `h` | hours | `hr`, `hrs` |
| `d` | days | `day`, `days` |
| `w` | weeks | `wk`, `wks` |
| `mo` | months (30 days) | `month`, `months` |

Timestamps accept ISO-8601 (e.g. `2027-01-15T09:00:00Z` or
`2027-01-15T09:00:00+02:00`) or natural-language shortcuts resolved against
the user's local timezone:

| Shortcut | Meaning |
|----------|---------|
| `5pm` | Next 5pm (today if not yet passed, else tomorrow) |
| `5:30pm` / `5:30 pm` | Next 5:30pm |
| `17:00` | Next 17:00 (24-hour clock) |
| `5am tomorrow` | 5am on the following day |
| `12pm` | Noon |
| `12am` | Midnight |

### 16A.2 Commands

| Command | Description |
|---------|-------------|
| `/scheduled` or `/scheduled list` | List the jobs of both sources and of all projects |
| `/scheduled add [--keep-session] <name> <agent> <schedule> "<prompt>"` | Create a job in the open project; `name` becomes its id. With `--keep-session` each run continues the session its last run left instead of restarting it |
| `/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]` | Create a job in the open project that runs a workflow |
| `/scheduled remove <id>` | Delete a job of the app |
| `/scheduled enable <id>` / `disable <id>` | Resume or pause a job of the app |
| `/scheduled detail <id>` | Show everything about a job (untruncated prompt, or the workflow and its inputs) |
| `/scheduled run <id>` | Start a job now, without moving its schedule |
| `/scheduled log [id]` | Show the 100 newest runs of all jobs, or of one, also of a deleted one |
| `/scheduled help` | Show usage |

**Adding a workflow job.** `--workflow` comes first, and `--keep-session` is refused. The
schedule ends before the first `input=` of an input that the workflow declares; after it
the rest of the line belongs to the value, up to the next such input. The workflow is
read and checked as a run of the job does it (19F.7), and a file with errors, a missing
or an unknown input is refused. The answer shows the inputs, with the defaults of those
left out, every step with its whole command, the warnings, and the text of
`App::unattended()` (19F.7). It is only shown and never part of a conversation, because it
quotes a workflow file.

`cdmn scheduled` has `list` (also without a sub-command), `run`, `log` and `help`
(`src/scheduled_cli.rs`). Both take their columns from
`codemason_app_core::scheduled_tables`, and both show times on the reader's own clock.

**Listing and finding** are in `codemason-agent/src/scheduled/listing.rs`. A
`ListedJob` is a job of either source with its folder, next time, last run, state,
backend and warnings. `find_job` finds one by its id, or by `app:<id>` or
`config:<id>`; an id that both sources have is refused without the prefix, also when
the app job of that id cannot be read. Config ids ignore ASCII case, app ids do not.
`log` for a name no job has shows the runs stored under it.

| Shown for a job | How |
|-----------------|-----|
| Source and state | `app` or `config`; `on`, `paused` (app) or `Off in config` (config) |
| Webhook | `Runs on webhook /scheduled/<id>/webhook` in place of a schedule |
| Agent | The agent, or `Workflow: <name>` |
| Notes | A backend other than `local`, the kinds of the notifications, `running`, `waiting for approval` or `waiting for an answer` |
| Warnings | A job that never runs, because it sets `workflow` together with a field of an agent job (19F.1); no webhook secret named, or its variable not set; an id that an earlier config job has; the id `runs`, which cannot be reached over HTTP |

Only the name of a secret's variable and whether it is set are shown, never the value.
`remove`, `enable` and `disable` refuse a config job and name the file to change it in
(`ScheduledConfig::file`).

The model manages the jobs of the app with the tools `scheduled_add`,
`scheduled_remove`, `scheduled_list`, `scheduled_enable` and `scheduled_disable`
(permissions `scheduled:read` and `scheduled:write`). They neither list nor change
config jobs, and show times in UTC. They can list, pause and delete a job that runs a
workflow, but not make or enable one: `scheduled_add` has no option for it and
`scheduled_enable` refuses it. Only a person gives the consent of 19F.7.

### 16A.2a Scheduled Dialog

The ribbon's **Agent** tab ends with a **Schedule** group carrying **Scheduled**,
which opens a Material modal (`codemason_gui::dialogs::scheduled`) over the jobs that
`/scheduled list` reports, read through `App::scheduled_jobs`:

- one card per job, with badges for its source and state (and `running`, `waiting for approval`,
  `waiting for an answer` or `Research`), a labelled line **Schedule:** in full words (`every 2 weeks`), its agent or
  `Workflow: <name>`, next and last run, folder, a backend other than `local`, its
  notifications, its prompt as a one-line preview, and its warnings. A config job that starts
  at a clock time shows its schedule as it was typed, here and in `/scheduled` and
  `cdmn scheduled`, because its stored time is that of the next run;
- **Run now** asks first, then starts one run through `App::scheduled_run_now`. A
  manual run does not move the schedule: `next_due` is unchanged and a one-shot is not
  disabled. A stateful job carries its cross-run loop state, as a scheduled run does;
- **History** shows the 50 newest runs of the job (`App::scheduled_runs`). A row whose run
  started a workflow run has **Show run**, which closes the dialog and opens that run in
  the Workflow tab.

The card of a config job names the file to edit. That of an app job also has:

- **Pause** / **Resume**, which writes the enabled flag immediately through
  `App::scheduled_set_enabled`, the same backend `/scheduled disable` and
  `/scheduled enable` reach - it is reversible, so it does not ask;
- **Restart the session before each run** (`material::checkbox`'s two-line row; not for a
  workflow, which has a session for each run), the job's stored session option, which acts at
  once like Pause (`App::scheduled_set_reset_session`): ticked, each run of the job starts from
  an empty transcript; clear, each run continues the history its last run left. The change
  takes effect at the next run, so ticking it never deletes a transcript that is being read;
- **Delete**, which asks first (Enter confirms, Esc returns), then removes the job
  through `App::scheduled_delete`, the backend `/scheduled remove` reaches.

**New job** opens the same modal on a form of the `/scheduled add` options,
built from Material controls rather than typed command text: the name, the
agent as an exposed dropdown over the session's agent roster
(`material::select`), the schedule as a radio group over the grammar's three
forms (`material::radio`) showing only the parts the chosen form needs - an
interval field beside a select over the grammar's units, or a start time, or
both - the prompt, and the same session option as a tick box (on by default),
with a supporting line naming what the run will be handed. The parts are
composed into the exact expression `/scheduled add` takes and read back under the
controls (`Schedule: from ... every 2h`), so a schedule cannot be spelled in a way
the grammar refuses. **Create job** stays disabled until the name passes the name rule
and is not taken, the schedule has every part its form needs and parses, and the agent
and prompt are filled; `App::scheduled_add` applies the same rules again, so the
dialog and the command refuse the same invocations.

**A workflow in the form.** The choice `Runs` has `An agent` and `A workflow`. With `A
workflow` the agent, the prompt and the session option make way for
(`dialogs/scheduled_workflow.rs`):

- the workflows of the open project and of the user (`(your own)`). One with errors is
  marked `(has errors)`, shows them, and cannot be used;
- a field for each input. A required one is marked `*` and must be filled in. One that is
  left empty is not stored, so the default of the workflow counts at each run;
- `This will run:` with each step: its agent, its whole command, or `asks you`. Hidden
  characters and line breaks are written out;
- the text of `App::unattended()`, asked for in each frame, so it follows the YOLO switch.

The files are read in the background. `Create job` reads the chosen one once more
(`App::check_workflow_job`, `App::finish_workflow_job`). If its steps, inputs or defaults,
or whose file it is, are not what the form shows, no job is made: the form shows the new
ones and says that the workflow has changed. The prompts of agent steps are not shown, so a
change of one while the form is open is not noticed. The warnings of a workflow are not
shown here either; `/scheduled add --workflow` and `cdmn workflow validate` show them.

While the dialog is open it reads the jobs again once a second. When the job of an open
confirmation or history is gone by then, it says so and returns to the cards.

Every action writes the stored row, so the entries and their state (enabled,
next due, last fired) are persistent with nothing extra to save: they are the
columns the job engine keeps current. The dialog's own state (the rows it
shows, the form, which view is up) is window state, and the dialog is part of
`dialogs::overlay_open`, so app shortcuts do not fire behind it.

**Times are local to read and write, UTC to store.** The stored columns
(`start_at`, `next_due`, `last_fired`) are RFC 3339 instants at UTC and the
job engine orders runs by them, but everything the dialog accepts and shows is
the reader's own clock (`codemason_app_core::scheduled_panel`):

- a start time that names no zone - `2026-01-02 09:00`, `2026-01-02T09:00:00` -
  is read as local time and written into the schedule with the local offset
  spelled out (`local_start`), so the run is created for the wall-clock instant
  that was meant and the grammar never assumes UTC on the reader's behalf. A
  time that names its own offset (`...Z`, `...+05:00`) is used as given, and the
  natural-language forms (`09:00`, `5pm tomorrow`) are the grammar's own, which
  it resolves locally;
- a card writes each instant at the local zone (`card_zone`), taken at the
  run's next due time so a run across a daylight-saving change reads at the wall
  clock it will actually fire at. The confirmation a create answers with
  (`Scheduled job ... created; first due ...`) names the first run on that clock
  too.

In `/scheduled add` a full timestamp with no zone is read as UTC. The answers of
`/scheduled` and `cdmn scheduled` show local time; HTTP and the tools show UTC.

### 16A.3 Running, logging and guards

See 19F. It covers when a job runs, its folder and session, what holds a run back,
pausing, the run history that `/scheduled log` shows, and `cdmn serve`.

### 16A.4 Past-Start Advancement

When a `from <timestamp> every <duration>` event has a start timestamp in the
past, `next_due` is advanced by whole duration intervals until it is strictly in
the future. The original `start_at` timestamp is preserved unchanged.

---

## 16B. Dynamic Trigger Rules (spec `piegap` FR-002)

A trigger rule is `when <condition>, <prompt>` stored for one session in the
`trigger_rules` table (`codemason_storage::Storage::insert_trigger_rule` and
friends), together with its last observed state and an edge sequence number.

- **Gate:** rules are created and polled only when `piegap.triggers` is
  `true` (default `false`) and `trigger.enabled` is not `false` (a kill
  switch), read from the owning session's effective config.
- **Creation:** the `trigger_add` tool (category `trigger:write`, so the
  permission checker asks by default; params `request`, `repeat`,
  `promote_to_chat`) or `/triggers add [--repeat] [--promote] <request>`.
  Both validate with `codemason_agent::tool::trigger::validate_trigger_request`
  and enforce `trigger.max_rules` per session. `trigger_add` is an
  interactive tool (`INTERACTIVE_TOOLS`): sub-agent runs, including a fired
  trigger's own run, never see it, so every rule has a user's approval.
- **Conditions** (`codemason_agent::trigger::condition`, checkable only, no
  model call): `<path> exists`, `<path> changes` (mtime or size differs from
  the previous check) and `command <cmd> succeeds` (exit 0 within 10 s, run
  in the session directory). A command must be one the bash tool would run
  without asking (`condition::command_allowed_by`: every sub-command is on
  the safe list, or else every sub-command, safe ones included, is allowed
  by name under `bash:execute`) when the rule is created; at poll time a
  command that is no longer allowed evaluates false. A command containing
  a line break or command/process substitution (`$(`, a backtick, `<(`,
  `>(`) is refused, because the split cannot judge it. A free-text
  condition is rejected with the accepted forms. A `changes` baseline is
  stored with the rule (`fingerprint` column) and replaced only by
  compare-and-set, so every poller compares against the same one and a
  slow poller cannot overwrite a newer one; clearing a rule's matched state
  is tied to the `edge_seq` the poller read, and a fire is claimed only
  while the rule is still enabled. The `trigger_rules` table arrived with
  schema version 23.
- **Poller** (`codemason_app_core::app::trigger_poller`): started beside the
  job engine and stopped on quit; every `trigger.poll_interval_secs`
  (default 30, at least 5) it evaluates each enabled rule. A rule whose
  session no longer exists is deleted, and deleting a session deletes its
  rules. On a false-to-true edge (including a condition already
  true at its first check) it claims the fire with a compare-and-set on the
  edge sequence (`claim_trigger_fire`), so two processes sharing the database
  (TUI and GUI) fire each edge once; passes the edge's envelope
  (`trigger::dynamic::edge_envelope`, edge-sequenced so distinct edges are
  never deduplicated or capped) through `TriggerRuntime`; and launches the
  prompt with `AgentManager::spawn_detached` under the owning session with the
  `general` agent. A fire-once rule is disabled by the claim.
- **Display-only result:** the owning session receives an `AgentNotice`
  ("Trigger <id> fired ..."); with `promote_to_chat` a second notice carries
  the run's final reply. Neither enters model history nor starts a turn. A
  notice for a session that is not open is kept in `session_notices`
  (schema 23, the newest 50 per session) and shown once when the session is
  loaded.
- **`/triggers`:** `add`, `list`, `enable`, `disable`, `remove`, `status`,
  `help`, all against the current session's stored rules.
- **Archives:** session export writes the session's rules to
  `triggers.json`; import with `import_triggers` stores them under the new
  session with fresh ids, disabled unless `activate_triggers` is set.

---

## 16C. MCP Notification Push (spec `piegap` FR-003)

A notification an MCP server pushes reaches the session in focus, as a
notice or as a background run.

- **Forwarding** (`codemason_agent::mcp::notify`): stdio and SSE connections
  use a `NotificationForwarder` client handler instead of rmcp's no-op `()`
  handler. It forwards `notifications/message` (a server log message),
  `notifications/resources/updated` and a server's own custom notifications
  into the session processor's bounded queue (`McpNotificationQueue`, 256
  entries; when full, the newest notification is dropped with a warning).
  Progress, cancelled, the list-changed notices, task status and
  subscription acks are not forwarded. The custom `http` transport cannot
  receive pushes; a server of that type with `notification` set logs a
  warning at connect.
- **Delivery** (`codemason_app_core::app::mcp_notifications`): the app takes
  the queue's receiver at startup and handles up to 32 notifications per
  housekeeping tick. With no focused session a notification is dropped.
  Otherwise the focused session's config must enable
  `piegap.mcp_notifications`, keep `trigger.enabled` on, and give the
  server a `notification` mode. Servers come only from the user-global
  config (a project's `mcp` entries are rejected, SEC-001), so a repository
  cannot set a server's mode. `McpNotificationAdapter` then suppresses
  duplicates and cycles (a repeat counts toward a cycle only within
  `cycle_reset`, 60 s, so a resource updated now and then is never silenced
  for good) and bounds the summary at 500 characters and a run's prompt at
  2000 (`ACTION_PROMPT_MAX`). Expired dedup entries are purged every tick.
- **Modes**: `inject_summary` posts a display-only notice to the focused
  session (no model call). `inject_and_run` starts a detached background run
  (`spawn_detached`, agent `general`, in the session's directory) with the
  notification, wrapped in an `<untrusted-notification>` block that tells the
  agent not to follow instructions in it, as its prompt, and posts a start
  notice; it never starts a turn in the session. While a run a server's
  notification started is live, further `inject_and_run` notifications from
  that server are dropped, so a run that makes its server push again cannot
  loop. The run has the `general` agent's tools: set `inject_and_run` only
  for a server you trust.
- **Privacy**: raw payloads are never stored; only the bounded summary or
  prompt is used.

## 17. Orchestrator & Multi-Agent Coordination

### 17.1 Core Components

| Component | Responsibility |
|-----------|----------------|
| `Coordinator` | High-level task decomposition and dispatch |
| `AgentPool` | Manages active sub-agents |

### 17.2 Coordinator API

The coordinator exposes methods for:

- `decompose(prompt)` → list of subtasks
- `dispatch(subtasks)` → spawn agents
- `collect(results)` → aggregate outputs
- `synthesize(results)` → final response

### 17.3 HTTP API Endpoints

Orchestrator operations are available via `/sessions/{id}/messages` when the
session is configured with the `orchestrator` agent.

### 17.4 Conflict Resolution

When multiple agents edit the same file, the conflict resolver:

1. Detects overlapping edits.
2. Applies non-overlapping edits highest-end-offset-first.
3. Reports conflicts for manual resolution.

### 17.5 Transport Adapters

| Adapter | Use |
|---------|-----|
| GUI | Real-time UI updates |
| HTTP SSE | Remote clients |
| Mailbox | Team teammate notifications |

### 17.6 Current Status

The orchestrator is functional for swarm decomposition and simple parallel
workflows. Advanced conflict resolution across arbitrary file sets is under
active development.

---

# Part VI: External Integrations

---

## 18. GitHub & GitLab Integration

### 18.1 GitHub Authentication & Slash Commands

Authentication uses `GITHUB_TOKEN`. GitHub Enterprise is supported via the
`github_api_base` config.

### 18.2 GitHub Issue Tools

| Tool | Purpose |
|------|---------|
| `github_list_issues` | List repository issues |
| `github_get_issue` | Read an issue |
| `github_create_issue` | Create an issue |
| `github_update_issue` | Update an issue |
| `github_close_issue` | Close an issue |

### 18.3 GitHub Pull Request Tools

| Tool | Purpose |
|------|---------|
| `github_list_prs` | List PRs |
| `github_get_pr` | Read a PR |
| `github_create_pr` | Create a PR |
| `github_merge_pr` | Merge a PR (optional `sha` pins the merge to a checked head) |
| `github_close_pr` | Close a PR |

### 18.4 GitHub Auto-Detection

The local git remote is inspected for `github.com` or a configured GitHub
Enterprise host. When detected, GitHub tools are exposed automatically.

### 18.5 GitLab Authentication & Slash Commands

Authentication uses `GITLAB_TOKEN` or `gitlab.com` OAuth. Self-managed GitLab
is supported via `gitlab_api_base`.

### 18.6 GitLab Issue Tools

| Tool | Purpose |
|------|---------|
| `gitlab_list_issues` | List project issues |
| `gitlab_get_issue` | Read an issue |
| `gitlab_create_issue` | Create an issue |
| `gitlab_close_issue` | Close an issue |

### 18.7 GitLab Merge Request Tools

| Tool | Purpose |
|------|---------|
| `gitlab_list_prs` | List MRs |
| `gitlab_get_pr` | Read an MR |
| `gitlab_create_pr` | Create an MR |

### 18.8 GitLab CI/CD Pipeline Tools

| Tool | Purpose |
|------|---------|
| `gitlab_get_pipeline` | Read a pipeline |
| `gitlab_list_jobs` | List pipeline jobs |
| `gitlab_get_job` | Read a job |
| `gitlab_retry_job` | Retry a job |
| `gitlab_cancel_job` | Cancel a job |

### 18.9 GitLab Project Tools

| Tool | Purpose |
|------|---------|
| `gitlab_list_projects` | List accessible projects |
| `gitlab_get_project` | Read project metadata |

### 18.10 GitLab Auto-Detection

GitLab tools are auto-enabled when a `gitlab.com` or configured self-managed
host is detected in the git remote.

### 18.11 Pull request review (spec `prreview`)

A GitHub pull request is reviewed the way GitHub Copilot code review does: a
reviewer agent reads the change in a temporary worktree, and one review is
posted with a summary body and one inline comment per finding.

- **Settings (`vcs.review`).** `enabled` (default `false`) and an optional
  `model` (`provider_id`, `model_id`). Only the user-global configuration file
  (or the file named by `--config`) is read and written (`persist_review_enabled`
  and `persist_review_model` through `Config::edit_global_config`), so a cloned
  repository cannot turn reviews on or choose which provider receives its code.
  `/review on` and `/review off` save the switch and `/review model
  <provider>/<model>` saves the model after confirming the provider is
  registered (`ModelRef::parse_strict` splits at the first `/`, so a model id
  containing `/` works); `/review model default` removes the key and returns to
  the main model. Each save invalidates the processor's config cache, so the
  change applies without a restart.
- **On demand (`/review [<number or URL>]`).** The target is the number or URL
  given (`parse_request_ref` accepts `12`, `#12` and a URL of this project's
  repository and refuses a URL of another repository), or the session's binding
  when no argument is given; with neither, the reply names `/review <number>`.
  While the feature is off nothing is started and the reply is the command that
  turns it on. A project with no remote, a GitLab merge request, a binding of
  another repository and missing credentials are refused with the reason. A
  request that can run does so on a task of its own, so the window never waits
  for the forge or the model, and the outcome is announced in the session as a
  notice (FR-014): the finding count and review URL, or the reason it failed.
- **Automatic review (FR-012).** The Auto-fix watcher starts one review of a
  GitHub pull request bound to a session, with Auto-fix on or off, that is open, comes from a branch of the same
  repository and has no recorded review, while `vcs.review.enabled` is true. A
  pull request from a fork is reviewed only when the user asks with `/review`,
  because the reviewing agent has `Bash`. The one reviewer is shared between the
  command and the watcher (`App::review_engine`: one `PrReviewer` per process
  with a one-permit semaphore), so only one review runs at a time (NFR-002);
  turning the feature on therefore reviews the already-bound pull requests one
  after another. When a review posts, the watcher's wake handle is notified so
  the findings are picked up at the next poll rather than at the next interval.
  A failed automatic review is recorded and never retried automatically; the
  notice names `/review <number>` as the way to try again (FR-027).
  `start_headless_autofix` reads `vcs.review.enabled` when it starts the watcher
  (headless has no `/review`), and the GUI watcher reads it on every poll, so
  `/review off` releases the hold below without a restart.
- **The reviewer (`crates/codemason-agent/src/pr_review/`).** Reads the pull
  request and every page of its changed files, claims the review, fetches
  `pull/{n}/head` and the base commit into the project's repository, and checks
  the head out detached in a temporary review worktree (`create_review_worktree`,
  under `<default_worktree_root()>/reviews/<project-name>-<project-id8>/` and
  named `pr-<number>-<short commit>`, so it never shares a directory with a
  session worktree, works while the head branch is checked out in the project
  and leaves the project's own checkout and branch alone). The review runs as
  the built-in `general` agent with the review-focused tool surface, in that
  worktree, on the model in effect (`vcs.review.model`, else the main model: the focused session's model
  for `/review`, the saved `selected_model` for an automatic review), bounded at
  30 minutes (`REVIEW_TIME_LIMIT_SECS`). Its final message is JSON; an answer
  that does not parse is restated once by the same model and then fails without
  posting (FR-022). The worktree is removed on every exit.
- **Posting.** Every finding is one inline comment, ordered by severity, on a
  line the diff makes commentable (an added or context line, `side: RIGHT`), and
  replacement text lying inside one hunk becomes a GitHub suggestion block
  fenced longer than any run of backticks in it. A finding naming a line outside
  the diff, and any changed file the reviewer did not review, is listed in the
  body instead (FR-021, FR-023). The review is one `COMMENT` review pinned to the
  reviewed head commit; a 422 answer is retried once with every finding in the
  body and no inline comments (FR-024), any other error fails the review and is
  not retried, and a review whose feature was turned off while it ran is
  discarded without posting (FR-028). All text posted passes `clean_outgoing`
  (section 4.6c).
- **Records (`pr_reviews`, schema version 24; version 26 lowercases the key).**
  One row per review: the request
  (`host`, `repo`, `number`), `head_sha`, `state` (`running`, `posted`,
  `failed`), `model`, `review_id`, the finding counts (`findings`,
  `body_findings`), `detail` and the start and finish times. The key
  (`pr_review_key`) lowercases the host and repo, so rows written before that
  change keep the remote's spelling only until migration 26 normalises them
  (the older of two running rows that differ only in case is failed so the
  partial unique index holds). A partial unique
  index allows one `running` row per pull request, so the claim is one write a
  window and a headless process on one database cannot both win; a `running` row
  older than 60 minutes (`PR_REVIEW_ABANDONED_AFTER_MINS`) counts as abandoned
  and can be claimed again. The id of an earlier review is kept when a later one
  is recorded, so its findings still count.
- **Auto-fix acts on the findings (FR-029 to FR-033).** An inline comment or a
  review body belonging to a recorded review counts as a review item by another
  reviewer (section 6.1c), so the bound session is woken and quoted the finding
  as coming from `codemason review`; the wake-up asks for a change where one is
  needed and then a push, a reply on each thread and its resolution. A wake-up
  quotes at most 20 items and 16 KiB, and when more were left out the prompt
  says how many and to read every unresolved review thread before ending the
  turn (FR-031). An unresolved thread from a recorded review holds back the
  ready verdict and Auto-merge (FR-032), and so does an automatic review that is
  due or running (FR-033).
- **Cleanup.** A review worktree a crashed or killed review left behind under
  `<worktree root>/reviews` is listed by the Cleanup dialog as an orphan instead
  of being skipped, and protected only while a review holds it - this process's
  review engine (`PrReviewer::active_worktrees`) or a running `pr_reviews` row
  inside the abandonment window (`review_worktree_path` matched).
- **Not in scope.** GitLab merge requests (`/review` refuses them with a
  message), approving or requesting changes on GitHub, automatic re-review on
  each push, an agent-callable review tool and a command-line subcommand. Fork
  pull requests are reviewed only when asked for.

---

## 19. MCP Integration (Model Context Protocol)

### 19.1 Discovery

Codemason can discover MCP servers automatically. Known server types include:

- `filesystem`
- `git`
- `github`
- `fetch`
- `sqlite`
- `postgres`
- `brave-search`
- `everything`
- `puppeteer`

### 19.2 Configuration

MCP servers are configured in `codemason.json`:

```jsonc
{
  "mcp": {
    "servers": [
      {
        "name": "fetch",
        "command": "uvx",
        "args": ["mcp-server-fetch"]
      }
    ]
  }
}
```

### 19.3 Tool Bridging

MCP tools are wrapped as `mcp_tool` and exposed to the agent with dynamically
generated JSON schemas. The wrapper handles:

- stdio transport
- request/response correlation
- error translation

### 19.4 Status

MCP support is functional for stdio and HTTP servers. Auto-discovery and
configuration editing are supported via `/mcp` slash commands.

#### 19.4.1 Server enable/disable state

Whether an MCP server is actually started is a persisted, user-owned choice
rather than an implicit side effect of being listed in `codemason.json`. The choice
lives in a **global ledger** (`<global state dir>/mcp_state.json`) shared by the
connect path, the permission gate, and the `/mcp` and `/plugins` surfaces:

- A server id **absent** from the ledger is enabled, so a newly added server -
  written into `codemason.json` or bridged from a plugin's `mcpServers` section -
  starts enabled with no extra step.
- `mcp.<id>.disabled: true` in `codemason.json` always disables the server (the
  config flag is the harder switch), even if the ledger says otherwise.
- A disabled server is registered with `McpStatus::Disabled` and **no child
  process is spawned**; `/mcp` still lists it and can re-enable it.
- `/mcp connect <id>` enables and connects a server live, registering its tools
  immediately; `/mcp disconnect <id>` disables and disconnects it live. Both
  persist the choice globally, so it survives a restart and applies to every
  project.
- `McpToolWrapper::execute` refuses to call a disabled server's tools even when
  the tool is still registered from an earlier connection, naming the command
  that re-enables it.

#### 19.4.1a Removing a definition (`/mcp remove`)

`/mcp remove <id>` is the destructive counterpart of connect/disconnect: it
disconnects the server and deletes its entry from the `mcp` section of the
**user-global** `codemason.json`, then clears the server's enable-ledger row so a
re-added server starts enabled again rather than inheriting a stale disable. The
session-side disconnect runs *before* the file write, so a failed write leaves
the running state consistent with the file; a server that was not connected
simply has nothing to disconnect.

The edit goes through `Config::edit_global_config(edit)`, which reads the file as
raw `serde_json::Value`, hands the top-level object to the caller's closure, and
writes it back only when the closure reports a change. It exists because
serialising the *merged* config would drop every key this build does not model,
so an unrelated key in the operator's file would be lost by an edit that only
meant to touch `mcp`. Every other key survives, an `mcp` object emptied by the
removal is deleted rather than left as `{}`, and the load cache is invalidated so
the next `Config::load` sees the new value. The cache key also records every
candidate config path that was absent at load time, so a config file created
later (by an editor, a `git pull` or another process) is read on the next load.

**A bridged server is refused.** A server whose definition lives in an installed
plugin's `mcpServers` (or the external `mcp.json` that entry names) or in a
connector's `connector.json` belongs to that owner: pruning it would leave the
owner installed declaring a server list it no longer has, which the next bridge
scan reports as drift. The refusal names the owning command - `/plugins remove
<id>` or `/connectors remove <id>` - while `/mcp disconnect <id>` still stops the
server without uninstalling its owner. Both owners resolve through one
`app::mcp_bridge` module (`merged_mcp_servers`, `bridged_servers`,
`resolve_config`, `find_bridged`, `is_bridged_source`), which `/mcp`,
`/mcp config`, `/mcp discover` and `/mcp connect` all share, so a
connector-bridged id is accepted everywhere a plugin-bridged one is.

#### 19.4.2 Transports, sessions, and startup reporting

A server is reached over the transport its config declares. Only the bundled
MongoDB server gets a default: codemason does **not** start a second copy of a
server it expects to be long-lived, so the shipped `mongodb` plugin, whose
`mcp.json` declares no transport, is bridged to `McpTransport::Http` at
`http://127.0.0.1:3000/mcp`. If a server is already listening there it is
adopted; otherwise the HTTP endpoint (not a stdio child) is what the server is
started as. Every other plugin entry and every `codemason.json` entry keeps the
transport it declares (default `stdio`).

The HTTP client performs the MCP `initialize` handshake before `tools/list` and
replays an issued `mcp-session-id` on every later request, because a sessionful
Streamable-HTTP server (the MongoDB server on its 2025-era path) rejects
requests on a session it did not open. Replies may be bare JSON-RPC or an
`event: message` SSE frame; both are accepted, and a frame whose JSON payload
is split across multiple `data:` lines is re-joined with `\n` per the SSE
grammar rather than truncated to the first line.

A stdio child is never adoptable - its pipes are private to the parent that
spawned it - so a config declaring `stdio` always results in a fresh child.
A stdio child leads its **own process group** (`process_group(0)` at spawn, the
same pattern as the bash-timeout harness), because launcher commands (`npx`,
`npm`, `bunx`) fork the real server (`node`) and exit immediately - killing
only the recorded launcher pid would orphan the process actually holding the
stdio pipes. Process teardown (`shutdown`) therefore SIGKILLs the *group*
(`killpg`) after attempting the graceful rmcp `cancel()` — the kill is
unconditional and ESRCH-safe, so a connection that `/mcp disable` already
tore down needs no special-casing — and drains the connections map atomically
so a second codemason instance starting at the same
time never reaps a child another instance is still using. Before spawning,
`connect` sweeps `/proc` (Unix only) for **orphaned** earlier
copies of the same `command` + `args` and SIGKILLs them, because an orphaned
stdio server can no longer serve anyone yet keeps holding file locks, ports it
also binds, API rate-limit slots, and memory. A process counts as orphaned only
after being re-parented away from its spawner: `/proc/<pid>/stat` field 4
(`Ppid`) equals `1`, or the parent is the per-user service manager
(`systemd --user`, matched on `/proc/<parent>/comm` or argv[0]). A same-command
process whose own parent is still alive belongs to a *running* codemason instance
and is never killed, so concurrent sessions sharing one MCP stdio command do
not sever each other's pipes (`Transport closed`). Desktop sessions re-parent a
dead codemason's launcher tree to the user manager rather than to init, so the
`Ppid == 1` check alone missed exactly the orphans this sweep exists to reap.
Matching is per process: any supervisor-reparented process whose own command
line matches is swept, and its process group is signalled, so the launcher
(`npm exec mongodb-mcp-server@<3>`) and the `node` child it forked are both
reclaimed even though only the child carries the package token. The
current process is always
excluded, matching keys on the executable basename (`/usr/bin/npx` == `npx`)
plus, for launcher commands (`npx`, `npm`, `bunx`, `pnpx`), the package token
with any `@<version>` specifier stripped - so `npx -y mongodb-mcp-server@<3`
and the node child it spawns (whose argv only mentions the package inside the
`node_modules` path) are both swept, while an unrelated `npx -y other-server`
and any same-named process outside the package tree survive. A launcher
invocation with no positional package argument matches nothing (killing every
`npx` on the machine would be a bug, not cleanup). When the stdio command line
declares an HTTP port (`--httpPort <n>` / `--port <n>`), that port is probed
with a short-timeout `initialize` first and a live MCP server there is adopted
instead of spawning a child; a bare TCP listener that fails the handshake is
rejected as not-MCP.

A stdio child's **stderr is piped, not inherited**. Inherited stderr put every
server's startup banner, usage error and the Node stack dump a launcher prints
when its teardown writes to a client that has already gone into the middle of
codemason's own console output. `mcp::connect_inner` spawns the child with a
piped stderr and **drains** it into the log at `debug` level as
`MCP server stderr [<server>]: ...`, so the lines remain available for a server
that will not start. Draining is required, not cosmetic: a server writing more
than the 64 KiB pipe buffer before it answers `initialize` would otherwise block
in that write and hang its own handshake. Whole lines are logged, each passed
through `redact_secrets` first, because a startup or authentication failure
routinely prints a token or a credential-bearing URL and half a redacted line
matches nothing; the buffer is capped and carries a tail across a forced flush,
so a credential straddling the cap is still whole when it is redacted and a
server writing megabytes without a newline cannot grow the buffer without bound.
The server's name is in the rendered message as well as in a structured field,
because the GUI log panel keeps only the message.

The startup connect loop publishes the shared `McpClient` **before** connecting
the first server, so every reader (the tool registry, `/mcp`, the startup
report) sees the live handle from the beginning; a one-shot run no longer races
the loop. Startup does not block on the loop: the GUI adopts whatever state the
loop has published, then prints its one-shot per-server report off the loop's
completion sentinel (an empty-id `McpStatusChanged { status: "initialized" }`
event), once, after every server has settled. The report is a **Markdown table**
with one row per server and four columns — `Server`, `Transport`, `Result`,
`Detail` — so a frontend lays it out as a table instead of printing
`|`-separated source. `Transport` is the config's declared wire protocol
(`stdio` / `sse` / `http`, via `Display for McpTransport`); `Result` is
`connected`, `disabled`, `failed` or `needs auth`; and `Detail` carries whatever
explains that result — the tool count for a connected server, the failure reason
for a failed one, `` `/mcp connect <id>` to enable `` for a disabled one, and
`` `/mcp` to authenticate `` for one that needs auth. Every cell is escaped
(`|` becomes `\|`, a newline becomes a space), so a reason that arrived with a
pipe or a line break in it cannot split its row into extra columns. The table is
preceded by a blank line (Markdown starts a table only after one) and followed by
one, so the startup block is separated from whatever the stream prints next. The
header is emitted only when there is at least one row, so a report of headings
with nothing under them can never be printed.
`report_mcp_startup` latches its own one-shot; a `try_read` miss (the connect loop
holds the client write lock across a connect) defers the report without latching,
so the next sentinel retries it. Every `connect` failure path — a config rejected
by `validate_mcp_config`, a closed spawn semaphore, or a failed handshake —
records the server as `McpStatus::Failed { error }` before returning, so a startup
error is reported alongside the servers that came up instead of only being logged.
The connect loop publishes this client-derived status (`connected`, else
`failed: <reason>`) on its per-server `McpStatusChanged` event, so `/mcp` shows the
reason as well.

The loop registers the tools of each server as soon as it is connected
(`SessionProcessor::connect_launch_mcp_servers`), so they are also offered where no
GUI runs: `cdmn serve`, `cdmn scheduled run`, `cdmn run`. A turn fixes its tools when
it begins, and only a run of a scheduled job waits for the loop (19F.3), by
`SessionProcessor::mcp_launch`, which is settled once every server is connected, has
failed or is disabled.

`SessionProcessor::register_mcp_tools` reconciles the tool registry against the live
client. The loop calls it after each server; the GUI calls the non-blocking
`try_register_mcp_tools` whenever a connect settles or a server is enabled/disabled.
A registered MCP tool whose
`mcp_<sanitized-server>_` name prefix no longer matches any Connected server is
removed (`ToolRegistry::remove_all`), so a multi-segment id like
`mongodb.mongodb` (`mcp_mongodb_mongodb_*`) is recognised by prefix match
rather than by its first `_`-segment, and disabling a server leaves no dead
wrappers for the model to call. The registered name itself comes from one
place, `McpToolWrapper::codemason_name_for`, which the wrapper constructor and the
GUI both use.

#### 19.4.3 Discovery-location report (`/mcp config`)

`/mcp config` reports **where** codemason looks for MCP server definitions, how many
it finds at each place, and the individual servers discovered. It is backed by
`McpClient::discover_locations`, which returns a `Vec<McpDiscoveryLocation>`
instead of the flat, de-duplicated server list `discover` yields. Each location
carries a label, the scanned path (absent for the `PATH` and npm-global rows),
whether the path exists, and the definitions found there, before de-duplication.

The scanned locations, in order, are: `PATH` (the known server executables),
npm global `node_modules`, and each registry directory — the codemason-native
`~/.config/codemason/servers/` first so its definitions win de-duplication, then
`~/.claude/mcp-servers/`, `~/.cline/mcp-servers/`, `~/.mcp/servers/`,
`<config>/mcp/servers/`, and `<config>/claude/mcp-servers/`. The command renders
a markdown table of every location (label, path with a `(missing)` marker for an
absent directory, and a count), a total, and a second table of the discovered
servers (id, the location it came from, its launch command, and the file that
declares it). `discover` is
unchanged: it flattens the location results and de-duplicates by id.

The **declaring file** column is what tells a `codemason.json` entry apart from a
bridged one before `/mcp remove` is run (§19.4.1a): a `PATH`/npm/registry
discovery reports `-` (it has no definition file until it is adopted), while a
plugin- or connector-bridged server reports the absolute path of the manifest
that declares it - the plugin manifest, the external `mcp.json` its `mcpServers`
entry names (resolved and confinement-checked against the plugin root), or the
connector's `connector.json`. The discover dialog carries the same information in
its `Source / Defined in` column, and its width ceiling is 170 columns so an
absolute path is not clipped away. `/mcp` prints the same mapping as a separate
`Defined in:` block plus a `Managed by:` block naming each bridged server's owner,
because a seventh table column wrapped every header cell past the message width.


---

## 19B. Durable Initiatives & Skill Management

### 19B.1 Initiative Tool (`initiative`)

The `initiative` tool manages durable, cross-session goals with milestone
tracking. Unlike session-scoped `todo_*` items, initiatives are persisted in
the project-scoped `initiatives` SQLite table and survive compaction, session
restarts, and machine reboots. Any session running in the same working
directory sees the same initiatives.

Actions: `create`, `read`, `update`, `checkpoint`, `list`, `close`.

```jsonc
initiative action="create" id="api-v2" title="Ship API v2"
           milestones=["design","implement","deprecate v1"]
initiative action="checkpoint" id="api-v2" milestone="ms-1" progress=33
           note="Design doc merged"
initiative action="list"                       // active only (default)
initiative action="list" status="all"          // includes closed
initiative action="close" id="api-v2" status="completed"
```

`checkpoint` marks a milestone complete (recording `completed_at`), bumps the
overall progress percentage, and appends the free-text `note` as a timestamped
`Checkpoint:` line in the description so there is a durable audit trail.
`close` requires `status` of `completed` (auto-fills progress to 100) or
`abandoned` (keeps the recorded progress).

Active initiatives are injected into the system prompt on every turn under
`## Active Initiatives`, listing id, progress, and the next pending milestones
so the agent stays aware of long-term goals across turns and sessions.

Registered under the `storage:write` permission category. User guide:
[`docs/howtos/initiatives.md`](docs/howtos/initiatives.md).

### 19B.2 Skill Management Tool (`Skill`)

The `Skill` tool exposes runtime control of the skill registry
(SPEC §12) without requiring a session restart.

Actions:

- `list` — enumerate registered skills (name, scope, invocation flags,
  description). Optional `scope` filter; `include_bodies=true` also prints each
  skill's prompt body.
- `read` — return one skill's fully processed prompt body. `arguments` are
  substituted into `$ARGUMENTS`-style placeholders, exactly as a `/skill`
  invocation would.
- `load` — (re)discover skills from disk and return the named skill's prompt,
  the same content the model receives on `/skill` invocation. Use it to
  "inject" a skill added or edited after session start.
- `reload` — drop cached skill bodies, re-discover from disk, and report
  which skills were added/removed since the previous scan, plus the bundled
  baseline count.

```jsonc
Skill action="list"
Skill action="read" name="rust-error-handling" arguments="ctx"
Skill action="load" name="rust-error-handling"
Skill action="reload"
```

Registered under the `skill:manage` permission category.

---

## 19C. Connector System (Claude-Connector-Equivalent Integrations over MCP)

Spec: `specs/connectors/` (`SPEC.md` FR-001..FR-041, NFR-001..003; `PLAN.md`
T-001..T-021; `TESTPLAN.md`). Crate: `crates/codemason-connectors` (17th workspace
crate).

A **connector** is a named, user-facing integration (Google Drive, Slack,
GitHub, Git, Postgres, Puppeteer, and the wider community catalogue) that reaches
an external system through the **Model Context Protocol (MCP)**. A connector is
a catalogue entry carrying a display name, a category, an authentication
requirement, and one or more MCP servers; the MCP server remains the transport
codemason already speaks (`McpClient`, §19). The connector system is therefore a
**catalogue and management layer** over machinery that already exists (the MCP
client, the durable `mcp_state.json` enable ledger, and the encrypted credential
store), adding the connector abstraction and one coherent surface.

### 19C.1 Descriptor model

A connector is a normalised `ConnectorDescriptor` holding its id, display name,
category, one or more server definitions, an authentication shape, and an
optional credential *name*. Validation (FR-002, FR-025) rejects a descriptor
that cannot be expressed as one or more MCP servers (an unexpressible transport
such as `grpc` is recorded with the label `server transport` rather than treated
as fatal). A malformed catalogue entry is skipped and counted, never fatal
(FR-031).

### 19C.2 Store and enable ledger

The connector store is discovered under `.codemason/connectors/` (project),
falling back to `~/.config/codemason/connectors/` (user-global) (FR-001), with an
optional `connectors.store_dir` override. A connector install is
**path-traversal-safe**: an archive member that escapes the store root (for
example `../../escape.json`) is refused (FR-029), and a non-`https` package URL
is refused (FR-028). A freshly installed connector is recorded **enabled** and
is ready to use; `/connectors enable <id>` connects its servers now in a running
session (FR-011). The durable enable state is the **existing**
`codemason_agent::mcp::enable_state` ledger (`mcp_state.json`), so a connector
disabled once stays disabled everywhere and the connector crate adds no second
enable file (FR-018). `remove` is refused while the connector is enabled
(FR-030), and a duplicate connector id is refused (FR-027).

### 19C.3 Catalogue, providers, and the default endpoint

A catalogue index is fetched over `https` under a byte cap, a per-fetch
wall-clock timeout, and a TTL cache (FR-024, FR-031). Each catalogue is
normalised through a `ConnectorProvider` shaped like
`codemason_plugins::store_provider::StoreProvider` (tolerant per-entry skip with a
`skipped` counter), so the browser domain stays catalogue-agnostic. A compiled
default Claude connector-catalogue endpoint constant and a pure, offline
provenance resolver (FR-034..FR-038, NFR-001..003) mirror the plugin store's
`DEFAULT_CLAUDE_STORE_URL` / `effective_endpoint_with_source` discipline; the
literal is declared exactly once, enforced by
`scripts/check-connector-endpoint-literal.sh` (FR-038, NFR-001).
`/connectors stores [--check]` reports each endpoint with its provenance
(`default` or `config`) and, with `--check`, probes it (FR-036).

### 19C.4 Bridge to the MCP client

The bridge resolves every enabled connector's server definitions into
`(bridged_server_id, McpServerConfig)` pairs (FR-003). Bridged server ids are
`<connector-id>.<server>`, the same collision-avoidance shape the plugin MCP
bridge uses (spec `plugins` FR-030); a collision is refused (FR-033). The
session feeds those configs to the existing `McpClient`, so no new transport is
written: every connector resolves to stdio, SSE, or HTTP exactly as a configured
MCP server does, and its tools surface under the normal
`mcp_<sanitized-server>_<tool>` names (FR-020). A bridged server that fails to
connect or returns a tool error is contained and named (FR-016); a disabled
connector starts nothing and is invisible to the model (FR-018).

### 19C.5 Authentication

A connector's secrets (tokens, client secrets, refresh tokens) live in the
existing **encrypted credential store**; the connector manifest stores only the
credential *name*, never the value (FR-005). `/connectors auth <id>` reports a
connector's auth state and lets a token be supplied (FR-014); a connector that
needs authentication and has no valid credential reports `needs auth` and its
servers are refused until it is satisfied (FR-022, FR-023, FR-032), with no
retry loop on an auth failure. The `connectors.credentials` config block maps a
connector id to non-secret credential **names** for environments where the
credential must be resolved from an environment variable.

### 19C.6 The `/connectors` command family

Thirteen subcommands, dispatched through
`crates/codemason-app-core/src/app/connector.rs`, registered in `SLASH_COMMANDS`, and
listed in the command catalog and the `/` autocomplete menu (seeded from the
crate's `CONNECTOR_SUBCOMMANDS` token list so the menu cannot drift from the
usage block) (FR-004):

| Subcommand | Purpose |
|------------|---------|
| `/connectors list [--verbose] [--category <name>]` | List installed connectors with state, auth state, category, and bridged server/tool counts (FR-009) |
| `/connectors claude [query] [--category <name>] [--refresh]` | Open the interactive catalogue browser (FR-010) |
| `/connectors add <id\|source> [--force]` | Install a connector (recorded enabled; FR-011) |
| `/connectors remove <id>` | Uninstall (refused while enabled; FR-030) |
| `/connectors enable <id>` | Enable and connect the connector's servers now (FR-012) |
| `/connectors disable <id>` | Disable and disconnect (FR-013) |
| `/connectors connect <id>` | Connect an enabled connector's servers without a restart (FR-019) |
| `/connectors disconnect <id>` | Disconnect, leaving the connector enabled (FR-019) |
| `/connectors auth <id>` | Manage the credential and report auth state (FR-014) |
| `/connectors test <id>` | Isolated connect-and-invoke harness (FR-015, FR-016) |
| `/connectors stores [--check]` | Report each catalogue endpoint's provenance (FR-036) |
| `/connectors marketplace show` / `marketplace claude list\|add\|remove` | Manage the additional catalogues the browser fetches (FR-042, FR-043) |
| `/connectors help` | Usage block (FR-017) |

A bare `/connectors`, `/connectors help`, and an unrecognised subcommand all
render the same usage block. Every report carries a `From: /connectors <sub>`
attribution line and is ASCII-only (FR-006). The category filter (FR-039,
FR-040, FR-041) restricts the displayed rows; `ALL` (any case) or a blank value
clears it, and an unknown category is refused with an `[err]` row and changes no
state. The interactive `claude` browser is the single catalogue surface (FR-010):
its `--category <name>` launch argument and its in-panel `c` cycle key select the
filter over the categories the fetched catalogue declares, so there is no
standalone `search` subcommand and the browser and the textual `list` report
share one filter model. The single-reference subcommands (`remove`, `enable`,
`disable`, `connect`, `disconnect`, `auth`, `test`) accept a connector by
canonical id, slug, or display name; the reference is resolved to the installed
connector's canonical id before the lifecycle call.

The GUI drives a single published lifecycle session. `src/main.rs` resolves the
enabled connectors through the bridge into the same background connect loop that
starts the configured `codemason.json` and plugin-contributed servers, then
publishes a `ConnectorSession` and its status snapshot on the session processor
(type-erased, so `codemason-agent` does not depend on `codemason-connectors`).
`/connectors enable|disable|connect|disconnect` drives that session and
reconciles the MCP tool registry afterwards, and `/connectors list` takes its
per-server tool counts from the live MCP client, so a bridged server that
connected after startup reports a real count (T-008).

### 19C.7 Catalogue browser (`/connectors claude`)

A modal overlay in `crates/codemason-app-core/src/layout.rs`, wearing the same design
language as the plugin-store panel (spec `connectors` FR-047): a calm slate accent
frame capped at 140x41; a structured title line (catalogue name badge, accent
counts, and the active `search`/`category`/`marketplace` filters; a
`loading details...` hint is appended while the manifest-description enrichment is
still running); a left column split into a `Categories` navigator above a
`Marketplace` navigator, each under a reversed-video title band with every row
labelled `Name (N)`; a pinned dark-on-light column-heading row above zebra-banded
result rows carrying a `> ` cursor gutter, a one-column bold-green `*` lane on an
installed connector, the id and category columns, the marketplace in the accent
colour (or `-`), and a description running to the panel's right edge; a centred
footer of key hints; and a bottom ` search: ` box with a clickable `[x] clear`
button. The category navigator lists `ALL`, an `Installed` pseudo-category matched
against the store scan, then the catalogue's declared categories. Three panes are
focusable (`Results` initial, then the two navigators, cycled by `Tab`/`BackTab`
with only the focused pane's cursor filled); `Up`/`Down` move the focused pane and
apply a navigator row, `ENTER` over a navigator applies and returns focus to the
results, `c` clears the focused navigator's filter to `ALL`, and `Backspace`/`Esc`
edit the query (`Esc` on an empty query dismisses the panel). The catalogue fetch
and the `ENTER` install both run **off the event loop** on a blocking worker and
deposit their result for the UI thread to drain, so the fetch never blocks the
loop or an agent turn. The launch parser
removes both `--refresh` and `--category <name>` from the query tokens (so a
pre-filled query may contain spaces) and validates the category against the
categories the fetched catalogue actually declares, falling back to an
unfiltered launch when it is unknown; a refused category is reported in the
footer while every row stays visible (FR-041).

### 19C.7a Catalogue marketplaces and description enrichment

The panel fetches the base catalogue endpoint and every marketplace added
through `/connectors marketplace claude add`, merging their entries into the one
list (`store_ops::fetch_all_catalogues`,
`CatalogueKind::effective_endpoints_with_source`); a duplicate id keeps the first
occurrence (the base endpoint's) and a refused added URL is skipped and surfaced
as a warning in the message window rather than blinding the panel. Each merged
entry carries the display name of the marketplace it came from in its
`marketplace` field (`marketplace_name_for`: the added marketplace's `name`, or
the catalogue label for the base endpoint), rendered in the browse row.

After the catalogue lands, each entry whose `source` is a `github.com` `git+`
source has its **blank** description resolved from its own repository manifest off
the event loop (`crates/codemason-connectors/src/catalogue_enrich.rs`, ported from
`codemason_plugins::store_enrich`): the raw URL
`https://raw.githubusercontent.com/<owner>/<repo>/<ref>/<subpath>/connector.json`
is fetched (with `.claude-plugin/connector.json` tried after it) through a
bounded thread pool, best-effort and never fatal, cached per URL, and behind the
injectable `ManifestSource` seam (the production `NetworkManifestSource`).
`/connectors marketplace show` and `/connectors marketplace claude list|add|remove`
manage the `connectors.stores.marketplaces` array in the user-global config
(atomic splice, duplicate name refused without `--force`) (FR-042..FR-044).

### 19C.8 Configuration

The `connectors` block in `codemason.json` (§5.2) controls the master switch
(`connectors.enabled`, default `true`), the store directory override, the
catalogue endpoints and shared fetch budgets (`timeout_ms`, `max_index_bytes`,
`cache_ttl_secs`), and the non-secret credential-name mapping. The section
merges overlay-wins (project over user-global) (FR-007, FR-021, FR-024). With
`connectors.enabled: false` the subsystem performs no discovery, no catalogue
fetch, and no connection, and every subcommand other than `help` reports that it
is disabled (FR-021).

### 19C.9 CLI parity

The same operations are available from a shell via the `cdmn connectors <sub>`
CLI parity surface (`src/connectors.rs`), mirroring `src/plugins.rs`: the
session-free subcommands, the management subcommands (over an ephemeral
lifecycle session), and the `test` harness. The report is re-spelled for the CLI
surface (`From: /connectors X` -> `cdmn connectors X`).

---

## 19D. Execution Backends (`local` / `docker` / `podman` / `remote` / `kubernetes`)

A pluggable execution backend selects **where** a session's tool invocations run
(spec `openhands` FR-001, FR-019, FR-020, FR-026, FR-031, FR-035). The backend
dispatch leaf is `crates/codemason-agent/src/backend/`; the agent loop, LLM
providers, tool registry, permission system, and event bus are unchanged by the
choice - only the tool-execution leaf routes through the `ExecutionBackend`
trait.

### 19D.1 Kinds and defaults

`ExecutionBackendKind` covers `local`, `docker`, `podman`, `remote`, and
`kubernetes`. With no `execution_backend` key configured (or a value that is
neither a kind nor the id of a `backends` entry, which is warned about, see
19D.6) the effective kind resolves to `local`, the host adapter that runs the
tool exactly as before (FR-019). `local` is a thin pass-through, so selecting it
is behaviour-preserving.

### 19D.2 Container backend (T-002)

`ContainerBackend` provisions one long-lived sandbox per session and dispatches
each tool call into it with `<runtime> exec`:

```text
<podman|docker> run -d --name codemason-sandbox-<hash> \
        -v codemason-sandbox-vol-<hash>:/projects -w /projects \
        <image> sleep infinity
```

- **Runtime detection (FR-026).** `crates/codemason-agent/src/backend/detection.rs`
  probes `PATH` for `podman`/`docker` and never spawns a process. `podman` is the
  default container runtime when none is specified; a container backend is only
  offered when a runtime is present.
- **Workspace isolation (FR-020, FR-035).** The workspace is a **container-named
  volume, never a host bind mount**, so a sandboxed tool cannot read or write the
  host working directory. The descriptor's `workspace` field names the
  container-side mount point when it is an absolute path (default `/projects`).
- **Dispatch.** `Bash` is validated by the host 7-layer validator before it runs
  (FR-002, FR-037); a file/search subset (`read`, `Write`, `create`,
  `append_to_file`, `rm`, `make_directory`, `list`, `Glob`, `Grep`) is translated
  to confined sandbox `exec` scripts; every other tool is refused with no host fallback
  (FR-031). `AskUserQuestion` (`Tool::only_asks_user`) never reaches a backend: it only
  shows a question in codemason, so it is answered there on every kind.
- **System prompt.** With a `docker`, `podman` or `kubernetes` backend the prompt names
  the sandbox's workspace as the working directory, says that it starts empty, and omits
  the host's file tree and git status. `AGENTS.md` and the README are kept. A turn,
  `/prompt` and the Context panel all resolve the session's backend with
  `scheduled::backend::session_config`. When it is not usable, `/prompt` shows the error
  the turn would fail with, and the panel estimates its sizes from the general config.
  Before a session exists the panel uses the backend of the project
  (`new_session_config`), which the first message gives the session.
- **Fail without fallback (FR-031).** A provisioning failure (missing runtime,
  missing or unpullable image) fails the turn with a `Provision` error and never
  runs the tool on the host.

The runtime is selected from `Config::effective_backend_config()`, which resolves
both the bare-label spelling and an inline descriptor (image and workspace). The
processor caches one `ContainerBackend` per `(kind, id, image, workspace, working
dir)` so a session's container is provisioned once and reused (FR-009).

### 19D.3 Remote backend (T-003)

`RemoteBackend` drives a **second codemason server** over its REST+SSE API instead of
running tools locally (FR-021). The transport, stream decoder, and remote-session
cache live in `crates/codemason-agent/src/backend/remote.rs`; the session-level bridge
that mirrors the remote stream onto the local bus lives in
`crates/codemason-agent/src/session/remote_dispatch.rs`.

- **Turn flow.** The processor opens (or reuses) a remote session at
  `POST <url>/sessions` with the local working directory, posts the prompt to
  `POST <url>/sessions/{id}/messages`, and consumes the server's
  `text/event-stream`. Each frame is decoded into a `RemoteUpdate` and re-published
  on the **local** event bus under the local session id, so `text_delta`,
  `tool_call_start`/`tool_call_end`, `tool_result`, `agent_notice`,
  `permission_requested`, and `question_requested` render exactly like a local turn
  (FR-021). The assistant placeholder is persisted and updated with the mirrored
  text, so a remote turn is resumable like any other. A `turn_failed` frame marks
  the local turn as failed too, and a `turn_cut_off` frame as cut off, also when
  this version does not know its `cause`: that counts as `reply_length`.
- **Auth and descriptor (FR-004, FR-030).** A `remote` descriptor carries `url`
  (base URL) and `api_key`; the key is sent as a bearer token on every request and
  is redacted from diagnostics. `Config::effective_backend_config()` resolves both
  the bare-label spelling and an inline/registry descriptor.
- **Reuse (FR-009).** One `RemoteBackend` is cached per `(id, url, api_key)`, and
  the remote session id is cached per `(backend id, local session id)`, so a later
  turn continues the same remote conversation over one HTTP connection pool.
- **Fail without fallback (FR-031, FR-034).** A remote backend with no `url`, or a
  server that cannot be reached before the turn, fails the turn with a `Provision`
  error. A stream that drops **part-way through** a turn is reported as a `Protocol`
  error, surfaced as an `AgentError`, and never re-runs the turn's tools locally. The
  relay is bounded by a turn timeout and polls the cancellation flag, so an
  unresponsive server cannot hang the session. `RemoteBackend::execute_tool` refuses
  every local tool dispatch, so a leaked dispatch cannot execute on the host either.

### 19D.3a Kubernetes backend

`KubernetesBackend` (`crates/codemason-agent/src/backend/kubernetes/`) gives each
top-level session one pod on a cluster, driven through the Kubernetes API. The full
specification is `docs/k8sspec.md`; the user guide with the namespace Role is section 6
of `docs/howtos/sandbox-backends.md`.

- **Config.** The entry needs `image`, and `context` and `namespace` in its
  `kubernetes` block. `kubectl`'s current context is never used.
- **Objects.** A pod, a volume claim mounted at `/projects`, and a secret with the
  credentials, all named `cdmn-<hash>`. The pod meets the `restricted` Pod Security
  Standard and gets no service account token. Sub-agents use their parent's pod.
- **Workspace.** It starts empty and outlives the pod. Nothing is copied to or from the
  user's computer.
- **Dispatch.** The same tools as the container backend, after the same host-side
  checks. A failed start fails the call; no tool runs on the host. A command whose
  outcome is unknown is not repeated.
- **Idle timeout.** The pod ends itself after `idle_timeout_minutes` without a tool
  call, also when codemason is closed. The next call starts a new one.

**Cleanup** (`backend/hosted/janitor.rs`). The app and `cdmn serve` run a pass at
start, every 5 minutes, and after a session is archived or deleted in them:

| Session | Pod | Workspace |
| ------- | --- | --------- |
| Open | Removed once it has finished, or if it never ran and is older than `idle_timeout_minutes` | Kept |
| Archived | Removed | Kept |
| Deleted | Removed | Deleted after `keep_workspace_days` (default 7, 0 = at once) |
| Unknown | Kept | Kept until a person deletes it |
| Of another session database | Kept | Kept |

A session counts as deleted only when the session database recorded that
(`deleted_sessions`, schema 30). One it neither has nor recorded is unknown. A pod
without a workspace is removed, unless it is of another session database.

**`/sandboxes`** (`crates/codemason-app-core/src/app/sandboxes.rs`), or `S` in the
`/backend` panel, opens a dialog that lists, stops and deletes sandboxes. The text
forms are `list`, `stop <session>`, `delete <session> [--yes]`, `cleanup [--yes]` and
`help`. `cleanup` deletes the sandboxes of archived and deleted sessions at once, files
included. Without `--yes`, `delete` and `cleanup` only say what they would delete.

### 19D.4 Sandbox secret injection (T-006; FR-010, FR-023)

A `docker`/`podman`/`remote`/`kubernetes` descriptor may list `credentials` - non-secret
*names* stored in the encrypted credential store (`crates/codemason-storage`, the
same store `/auth` writes to). The value is resolved **at spawn time** and never
carried in `codemason.json`:

- **Container (FR-010).** Each named value is resolved when the sandbox is
  provisioned and injected as a container environment variable
  (`<runtime> run ... -e NAME=VALUE ...`), never written into the image or the
  workspace. The value is registered with the shared redaction registry, so a
  later rendering of tool output masks it (FR-035). A name the store does not
  hold fails the provision with a `Provision` error - the sandbox is never
  started without a required credential.
- **Kubernetes.** The values are stored in a secret that the pod owns and reads its
  environment from. They are never in the pod's own spec. Anyone who can read secrets,
  start pods or run commands in pods of the namespace can read them; the last two also
  reach the workspace files.
- **Remote (FR-010).** A remote descriptor that names a credential (and has no
  literal `api_key`) resolves its bearer key from the same store at turn start; a
  missing credential fails the turn rather than relaying it unauthenticated. A
  literal `api_key` still works and takes precedence, so existing configs are
  unchanged.
- **Workspace persistence (FR-023).** On `docker`/`podman` the workspace is a named volume
  derived from the *project* identity `(runtime, id, image, workspace, host
  working dir)`, so it survives replacement of the container: recreating the
  container always re-mounts the same volume. The *container* name additionally
  folds in the descriptor's credential names, so changing the credential set
  provisions a fresh container environment while preserving the workspace. On
  `kubernetes` each top-level session has a volume of its own. It survives its pod and
  is deleted some time after its session (section 19D.3a).

The credential store enters the backend through the `SecretResolver` trait
(`crates/codemason-agent/src/backend/secrets.rs`): the production
`StorageSecretResolver` reads the encrypted SQLite store, and `MapSecretResolver`
is the in-memory test seam. `resolve_backend_with_secrets` wires the store into
the container and remote adapters; a backend built without a store fails a
spawn that names a credential rather than starting without it.

### 19D.5 Durable backend registry (T-004; FR-004, FR-030)

`crates/codemason-agent/src/backend/registry.rs` exposes every configured execution
backend as a durable registry entry. The **config file is the durable record**;
the registry is its resolved read model, rebuilt from [`Config`] on demand, so no
separate store can drift from the configured backends. Each
`BackendRegistryEntry` carries:

| Field      | Meaning                                                                 |
| ---------- | ----------------------------------------------------------------------- |
| `id`       | A stable id from the descriptor's `id` (or the kind label when empty).  |
| `name`     | The display name (`name`, defaulting to `id`).                          |
| `kind`     | `local`, `docker`, `podman`, `remote`, or `kubernetes` (`ExecutionBackendKind`). |
| `connection` | A secret-free `ConnectionDescriptor` (see below).                     |
| `health`   | A `HealthState` (`ok`, `unavailable`, `unknown`) plus a `detail`.       |

- **`ConnectionDescriptor`** is secret-free (FR-035): `Local`, `Container
  { runtime, image, workspace, container, volume, credential_names }`,
  `Remote { url, has_api_key, credential_names }`, or `Kubernetes { context,
  namespace, image, credential_names }`. It records key *presence* and
  credential *names* only; `summary()` is safe to render in any log or panel.
- **Construction.** `BackendRegistry::from_config(config, host_working_dir)` always
  registers the built-in `local` entry first (FR-019), then each entry in
  `Config::backends`, then the active backend (an inline `execution_backend`
  descriptor or the registered entry it names), and finally a synthesized entry for
  a bare kind label with no matching descriptor, so the active backend is always
  visible. Duplicate ids are collapsed.
- **Health (FR-004).** `local` is always `ok`. A `docker`/`podman` entry is `ok`
  when its runtime binary resolves on `PATH` (FR-026) and `unavailable` with a
  detail naming the missing binary otherwise. A `remote` entry is `ok` when a base
  URL and a key are configured (FR-030), `unavailable` when either is absent, and
  refined by `refresh_health` / `probe_remote`, which probe the server's **public**
  `/health` endpoint (no bearer key materialised or sent). A `kubernetes` entry is
  `ok` when its image, context and namespace are set and the kubeconfig has the
  context, which contacts nothing. `refresh_health` re-probes every entry; for a
  `kubernetes` one it connects to the cluster and names missing permissions.
- **Remote registration (FR-030).** A `remote` backend is registered by declaring
  it in `backends` with its URL and key; `BackendRegistry::from_config` builds its
  entry like any other descriptor.

The registry is consumed by the GUI backend surface (T-005, FR-008) to show the
active backend and the health of every registered backend.

The GUI surface is the `/backend` family (`crates/codemason-app-core/src/app/backend_panel.rs`,
`App::handle_backend_command`): with no argument (or `show`/`list`) it opens an
interactive switcher panel that renders the active backend and a health row for
every registered backend, and the status bar shows `Backend:<name>` in cyan whenever the active backend is not
`local`, naming the backend the focused session runs on. Moving the
cursor and pressing `Enter` switches the active backend (persisting
`execution_backend`), after which its health is re-reported. The saved value is
the kind label when that resolves to the chosen entry, else the entry's id; an
entry no value resolves to is refused. Only the entry in use is marked active
(`BackendRegistry::selected`). `/backend <kind|id>`
switches directly, and a kind keeps the active entry when it is of that kind; `/backend help` renders the usage table. A container backend is
offered only when its runtime resolves on `PATH` (FR-026), and the actual tool
dispatch still resolves the backend from the live config, so the panel is a view
over the registry rather than a second source of truth.

### 19D.8 LLM security analyzer (T-015; FR-006, FR-016, FR-017)

The security analyzer is an opt-in permission mode (`security_analyzer.enabled`,
or the GUI `/security on` / `security-analyzer` alias, which persists the flag).
Instead of deciding a proposed tool action from the static rules alone, codemason
asks a model for an `allow` / `ask` / `deny` verdict with a rationale, published
as `Event::SecurityVerdict` *before* the action is permitted or refused (FR-017)
so the user sees the reasoning.

- **Tightening-only (FR-006).** `crates/codemason-agent/src/security/mod.rs` builds a
  no-tools analyzer request and parses the verdict (`parse_verdict`); the decision
  is applied at the permission gate (`crates/codemason-agent/src/session/permissions.rs`):
  an analyzer `deny` is a hard denial reported to the model, an analyzer `allow` can
  satisfy a bare `Ask` (no explicit policy rule) but never overrides an explicit
  policy `Deny` or a forced destructive-action checkpoint, and an analyzer `ask` -
  or any failure (missing model, provider error, unparseable output, an `allow` that was cut off, timeout) -
  degrades to the normal interactive prompt via `SecurityVerdict::fail_safe`, so a
  broken analyzer can never silently broaden access.
- **Model (FR-006).** `security_analyzer.model` routes the analyzer to a
  fast/cheap model; `security_analyzer.timeout_secs` (default 20) bounds one call.
- **Hook exit codes (FR-016).** `PreToolUse` hook semantics are independent and
  unchanged: exit code 2 blocks and returns the hook's stderr as the tool result,
  exit code 1 warns and continues.

```jsonc
{
  "security_analyzer": {
    "enabled": true,
    "model": { "provider_id": "ollama", "model_id": "qwen2.5:1.5b" },
    "timeout_secs": 20
  }
}
```

### 19D.6 Configuration

The `execution_backend` key accepts a bare kind label, the id of a `backends`
entry (a string, or an object with no `kind`) or an inline descriptor. A value
that names none of these resolves to `local` and is reported by
`Config::unknown_execution_backend_warning`: a log warning at startup in every
mode, a `[warn]` status line in the app and a banner in the `/backend` panel. The
`backends` array declares the registry entries the switcher (T-005) and the
container backend read. See §5.2 / `docs/howtos/config.md` §7.34.

### 19D.7 Hardening and secret-safety invariants (T-018; FR-002, FR-024, FR-032, FR-035, FR-037, FR-038)

The new execution/interop surfaces add no security layer and weaken none; the
invariants below hold across every one of them and are pinned by hermetic tests
that fail on any host, with or without a container runtime.

- **The security decision is upstream of the backend (FR-002, FR-037).** The
  permission check, the file-path containment guard, the always-allowed
  codeindex hardwiring, and the 7-layer bash validator all run in the session
  tool-dispatch path (`crates/codemason-agent/src/session/`) *before* the leaf is
  handed to an `ExecutionBackend`. The trait carries no permission or approval
  token (`BackendToolCall { tool, input, ctx }`), so a backend can only run an
  already-approved call - selection changes *where* a tool runs, never *whether*
  it is allowed (assumption A1).
- **Sandbox bash is gated by the canonical host validator (FR-002, FR-037).**
  `ContainerBackend::execute_tool` calls
  `codemason_tools_core::bash::validate_shell_command` on every `Bash` call before
  it provisions or touches a container, so a banned tool, a denied command name,
  a denied pattern, a directory escape, or an obfuscated command is rejected with
  the tool never executing on the host. The refusal precedes provisioning, so it
  is identical with or without a runtime present. Covered by
  `crates/codemason-agent/tests/test_hardening_invariants.rs`.
- **A sandbox cannot reach the host working directory (FR-035).** The workspace
  is a container-managed named volume mounted at `/projects`, never a host bind
  mount; the host working directory is only an input to the sandbox *name hash*,
  never a tool working directory or mount source
  (`test_hardening_invariants.rs::sandbox_workspace_is_the_container_mount_not_the_host_working_directory`).
  A sandbox file tool whose path escapes the workspace is rejected before any
  container is touched
  (`test_container_backend.rs::container_file_tools_reject_paths_outside_the_workspace`).
- **No secret reaches a rendered surface (FR-035).** A resolved credential value
  is registered with the shared redaction registry (`codemason-types::sanitize`) at
  resolution time; `RemoteBackend`'s hand-written `Debug` renders the bearer key
  as `[REDACTED]`; the secret-free backend `ConnectionDescriptor` records key
  *presence* and credential *names* only; the OpenAPI document declares the
  `bearerAuth` scheme with no value; `GET /config` redacts every credential-keyed
  field by shape. Covered by `test_hardening_invariants.rs`,
  `test_backend_registry.rs`, `test_sandbox_secrets.rs`, `test_openapi_document.rs`,
  and `codemason-server`'s `test_config_redaction.rs`.
- **The OpenAI-compatible surface inherits the native auth and never bypasses
  permissions (FR-024, FR-038).** `openai_routes()` is merged into the
  auth-protected router, so `/v1/models` and `/v1/chat/completions` require the
  same bearer token as the native API; the surface never sets `auto_approve`, so
  a tool that needs confirmation raises the ordinary prompt
  (`test_openai_surface.rs`).
- **Refuse to serve unauthenticated (FR-032).** When `openai.enabled` is true and
  no token resolves from `openai.token` or the ambient `CODEMASON_TOKEN`, `codemason
  serve` refuses to start the surface with a non-zero exit and an actionable
  message rather than serving it unauthenticated (`src/main.rs`, the `Serve` arm).
  Covered by `tests/test_serve_openai_gate.rs`.

## 19E. Agent Client Protocol (`codemason-agent/src/acp/`)

codemason speaks ACP (Agent Client Protocol) in both directions (spec `openhands`
FR-015, FR-022, FR-028, FR-036).

### 19E.1 ACP client (T-007; FR-015, FR-022, FR-036)

`crates/codemason-agent/src/acp/mod.rs` drives an external coding agent (Claude
Code, Codex, Gemini CLI, or a custom ACP server) as a **subprocess** that speaks
JSON-RPC 2.0 over its stdin/stdout. `AcpClient::spawn` starts the command (the
child is `kill_on_drop`), `initialize` and `session/new` perform the handshake,
and `session/prompt` relays one turn, rendering each streamed `session/update`
through a callback. A turn dispatched to an ACP agent is relayed to it instead of
a local codemason LLM provider (FR-022); the bridge from `AcpUpdate`s onto the local
event bus lives in `crates/codemason-agent/src/session/acp_dispatch.rs`.

Failure handling is first-class (FR-036): a non-zero exit, a malformed stdout
frame, a JSON-RPC error reply, or a silent subprocess that outlives its turn
budget all fail the turn - the relay never blocks indefinitely. Configuration is
the `acp.agents` registry plus an optional `acp.default_agent`.
A turn that the user stops is not a failure (`AcpError::is_cancelled`): it ends as
`cancelled` with no error, as a local or a remote turn does.

### 19E.2 ACP server on stdio (T-008; FR-022, FR-028)

`crates/codemason-agent/src/acp/server.rs` is the mirror image: it **serves** an
ACP-capable editor (Zed, VS Code, JetBrains) over JSON-RPC on codemason's own
stdin/stdout. Each editor session maps onto a local codemason session, and the
session's agent-loop events are streamed back as ACP `session/update`
notifications (FR-022):

| Request            | Behaviour                                                                                    |
| ------------------ | -------------------------------------------------------------------------------------------- |
| `initialize`       | Negotiates the ACP protocol version (`1`).                                                     |
| `session/new`      | Opens a local codemason session rooted at the editor's `cwd` (or the process working dir).        |
| `session/prompt`   | Runs one codemason turn, streaming `agent_message_chunk` / `agent_thought_chunk` / `tool_call` / `tool_call_update` updates, then replies with the mapped `stopReason`. |
| `session/cancel`   | Raises the turn's cancellation flag.                                                           |

**Feature-gated and disabled by default (FR-028).** The endpoint compiles only
behind the `acp-server` Cargo feature and runs only when `acp.server_enabled` is
`true` in the configuration. It is reachable only through the `cdmn acp-server`
subcommand; when either gate is closed the command prints a diagnostic and exits
with a usage error (code 2) rather than serving. A malformed request frame is
skipped (never tears the connection down) and an unknown request method gets a
JSON-RPC "method not found". `acp.server_agent` selects the driven agent,
resolving `server_agent` -> `default_agent` -> the top-level `defaultAgent`.

```bash
cargo build --features acp-server
cdmn acp-server
```

---

## 19F. Scheduled Jobs (`codemason-agent/src/scheduled/`)

The job engine runs jobs of two sources. A job of the user config runs on a
schedule, for a webhook or by hand (spec `openhands` T-016; FR-013, FR-014, FR-018,
FR-033). A job created in the app (`/scheduled`, the Scheduled dialog, the
`scheduled_*` tools, `/research schedule`) runs on a schedule or by hand (19F.6). 19F.1 to 19F.5
describe config jobs that run an agent unless they say otherwise. A job of either source
can run a workflow instead, which 19F.7 describes. Designs:
`docs/superpowers/specs/2026-12-23-scheduled-jobs-design.md` and
`docs/superpowers/specs/2026-12-29-workflow-triggers-design.md`. Both sources use the
schedule grammar of 16A.1.

### 19F.1 Definitions and triggers

A job is declared under the `scheduled` block in the user-global `codemason.json`
(`crates/codemason-config/src/scheduled.rs`, `ScheduledConfig`), in its `jobs` list; a
project config may not set it. Config jobs are off when the block is absent or sets
`enabled: false`; a block that omits `enabled` is on (`Config::scheduled_enabled`).
While it is off no config job runs, a manual start is refused, a webhook is answered like an
unknown id and the lists show no next time. Each `ConfigJob` carries an id, an agent, a prompt
template (`{{payload}}` is the webhook body), a trigger, a backend, an optional
`directory` and optional dispatch targets. In place of the agent, the prompt and the
backend it can have `workflow`, with a `name` and `inputs` (19F.7). A job that sets
`workflow` together with `agent`, `prompt` or `backend` never runs
(`ConfigJob::conflict`): the lists, the log (once) and a manual start say why, and the
other jobs are not affected. The triggers are:

| Trigger | Starts from |
| ------- | ----------- |
| `{ "kind": "webhook" }` | An inbound `POST /scheduled/<id>/webhook` (FR-013) |
| `{ "kind": "schedule", "schedule": "every 2m" }` | The engine's tick, once the time has come (FR-014) |

Of several jobs with one id, ignoring case, the first is used and the log says so
once. A job with an invalid schedule never runs, which is also logged once. A job with
the id `runs` cannot be reached over HTTP, because `GET /scheduled/runs/{id}` takes that
address.

**Webhook (FR-013).** `crates/codemason-server/src/routes/scheduled.rs`
registers `POST /scheduled/{id}/webhook` as a **public** route (like `/health`), because an
external system such as a GitHub webhook has no bearer token. The request body
is compacted to JSON and supplied to the run as prompt context.

- **Credentials.** The request must carry the job's own secret (named by
  `webhook_secret_env`) as `Authorization: Bearer` or a GitHub
  `X-Hub-Signature-256`. A job with no secret configured answers `403`.
- **Uniform refusal.** A missing or wrong credential, an unknown id and a job
  that is off all answer the same `401`, so the public route cannot be used to
  enumerate jobs.
- **Rate limit.** It is per job (`webhook:{id}`), so flooding one id does not
  lock out the others.
- **Unfinished workflow.** For a job that runs a workflow the answer is `409` while its
  last run is unfinished (19F.7).

### 19F.2 The engine

Each process has one `JobEngine`. The app always starts it, reads the config anew at
each tick (`ConfigSource::Live`) and shares the engine with `/webapi`. `cdmn serve`
keeps its start-up config, `--config` included (`ConfigSource::Fixed`), and starts
the engine once its port is bound, because a claimed time is used up even if the
process then ends. The app also keeps the jobs of its start-up config when it was
started with `--config <file>`. For both, only the jobs come from that file;
the agents, the model and the `backends` entries of a run come from the normal config
files, and the folders it may use (`dirs`) from the `--config` file. The shell command
builds an engine that never ticks.

A tick runs every `scheduler_tick_secs`. It settles the runs of workflow jobs (19F.7), closes
interrupted runs, then claims and starts each due job. While there are no jobs of either kind,
a tick only settles, and reads the config and the list of app jobs. The id of a config job is
the same job in any ASCII letter case, also for its timers and runs. A stored app job that
cannot be read never runs and is logged once; the lists name it apart from the others, and
`/scheduled remove app:<id>` deletes it. Three tables hold the state (`codemason-storage`,
`storage/scheduled.rs` and `storage/scheduled_jobs.rs`):

| Table | Holds |
| ----- | ----- |
| `scheduled_jobs` | The app jobs (19F.6); schema version 31. `workflow` and `workflow_inputs` for one that runs a workflow |
| `scheduled_timers` | `id`, `directory` (empty for a one-shot), the `schedule` text, `next_due`, `done`, `last_fired`; key `(id, directory)` |
| `scheduled_runs` | Job source and id, folder, trigger, start, end, outcome, backend, output, session, `detail` (the reason), `owner`, `heartbeat_ms`, `suspended`; for a workflow `workflow`, `workflow_run_id` and `announced` |

The upgrade to version 29 drops the table that held the earlier history of config jobs,
and deletes the sessions of those runs with their sub-agent sessions. The upgrade to
version 31 does the same for the earlier jobs of the app and their sessions. These jobs
are not carried over.

**Timers.** A due time is computed when the timer is created or its text changes, so
`at 5pm` means one 5pm. An engine writes a timer only when the schedule changes in
its own config. While the stored text is another one it leaves the job alone and
logs that once; otherwise a server with an old config and the app would reset each
other's timer for ever. A timer outlives its job, so a finished one-shot that is
added again with the same text does not run.

**The claim** is one write transaction (`Storage::claim_scheduled_timer`). It checks
that the timer still has the due time and text the engine read, looks for a live run
of the job in the same folder, records the run and moves the timer on. If the check
fails, another process has the job. A due time of a timer therefore starts at most
once. A repeating job without `directory` has a timer for each launch folder (19F.3),
so it runs once in each.

For a job that runs an agent (for a workflow see 19F.7):

| Start | While a scheduled or manual run is live | While a webhook run is live |
| ----- | --------------------------------------- | --------------------------- |
| Schedule | Skipped and recorded; a one-shot stays due | Starts |
| Manual | Refused (HTTP `409`) | Starts |
| Webhook | Starts | Starts |

**Missed times.** A time that passed while no engine ran starts one run at the next
start; a repeating job then goes on with its interval.

**Switched-off jobs.** Another process may have the job on, so an engine that has it
off moves a repeating timer on only after it has seen the time overdue in 3 ticks and
for 60 seconds. It never uses up a one-shot. If the engine that saw a time pass while
the job was off then sees it on, it skips that time, so switching a job on does not
start it at once. After a restart nothing remembers this, and a one-shot whose time
has passed runs once.

**Clock changes.** A clock time that does not exist on its day resolves one hour
later, one that occurs twice to the earlier moment (`codemason_types::parse_schedule`,
shared by both kinds of job).

**Interruption.** The engine that records a run owns it and updates `heartbeat_ms`
every 10 seconds. A run whose heartbeat is older than 60 seconds is closed as `error`
with the detail `interrupted: the process running it stopped`, and is not repeated.
Every write names the owner and changes nothing once the run has ended. An owner that
finds its run closed, for example after the computer slept, cancels its agent and
writes, stores and sends nothing.

### 19F.3 A run

**Folder.** `directory` is an absolute path or starts with `~/`. Without it, a
scheduled run works in the folder its process was launched in, and a repeating job
has a timer for each such folder. A manual run works in the focused project (app),
the current folder (shell) or the server's project (HTTP), a webhook run in the
server's project (the parent of `research_root`). A one-shot runs once overall. A
folder that does not exist ends the run as `error`.

**Agent.** Each run gets a new session of kind `scheduled_run`, which the session
lists leave out. `AgentManager::spawn_in_session` starts the agent with the config of
the job's folder, or that of the process when the folder has no
`.codemason/codemason.json`. An unknown agent ends the run as `error`. The time
limit of background agents (`experimental.background_agent_timeout`) applies. A run
takes no place of their number limit (`experimental.max_background_agents`), but the
sub-agents it starts do.

**MCP tools.** Before its agent starts, a run waits until the launch connect loop has
settled (19.4.2), since a missed job starts together with the process. It waits at most
30 seconds (`EngineTiming::mcp_wait`) and reports its heartbeat meanwhile; then it
starts without the missing tools and logs a warning. This holds for every trigger. The
tick and the answer to a request do not wait.

**Backend (FR-033).** `backend` names a kind or the id of a `backends` entry and is
looked up as `execution_backend` is (19D.6), except that a value that names nothing
usable ends the run as `error` instead of falling back to the host. Without it the
run works on the host (`local`). The selected descriptor is a per-session override
(`scheduled/backend.rs`, `register_session_backend`), installed before the agent
starts. The session loop applies it (`apply_session_backend_override` in
`crates/codemason-agent/src/session/loop_steps.rs` and `remote_dispatch.rs`), so a
relay failure never silently re-runs the turn on the host (FR-031). It stays until
the agent has released the session: a force-killed task already reads as failed while
its agent may still work.

The override covers the session of the run. The rest follows from these rules:

- **Sub-agents** work where the job works. The backend is also stored with the session
  of the run (`sessions.execution_backend`), as `job:` and the job's `backend`. Every
  session below it (sub-agent, teammate, forked skill, workflow) inherits the value when
  it is created and keeps it after the run has ended, and so does a fork. The general
  `execution_backend` and the backend of the project do not apply to these sessions
  (`SessionProcessor::session_config_for`). A session whose parent was deleted has
  nothing to inherit from, so `SessionManager::create_child_session` refuses it.
- **Below a sandboxed job** the value resolves to the entry the job uses. If it cannot
  be read or is no sandbox any more, the turn fails; it does not fall back to the
  general setting. `/backend` does not change it.
- **Below a `local` job**, one without `backend` included, the value is `job:local`
  (also when the job names an entry of that kind), so these sessions work on the host
  even when `execution_backend` names a sandbox. `/backend` can move one to a sandbox.
- **External ACP agents** (19E) work on the host: their turn is relayed before the
  backend is looked at. If the job's agent is one, by its id or by `options.acp`
  (`acp_agent_for`), and the backend is not `local`, the run ends as `error` before a
  session is created. A turn of one below a sandboxed job is refused
  (`refuse_acp_in_confined_job`).
- **In a container** the agent of a run cannot start sub-agents itself: the container
  backend refuses every tool but `Bash` and the file tools. The rules above are for
  those started on the session of a run from outside (the app, the HTTP API) and for
  turns after the run.

**Outcome (FR-018).**

| Outcome | When |
| ------- | ---- |
| `success` | The agent completed with a full reply |
| `error` | It failed or timed out, its reply was cut off, it reached its step limit, it could not start, or the run was interrupted |
| `cancelled` | The agent was cancelled |
| `skipped` | The run did not start because another one was live |

The reply of a successful run is written to `<run id>.md` in `output_dir`, by default
`log/scheduled/` in the job's folder. Then the outcome is stored, the dispatch targets are told
and the history is pruned to `run_history_cap` runs per job, skipped ones included. A run whose
workflow run has not ended is kept beyond that number (19F.7). A skipped run prunes it too,
since the live run may go on for long.

### 19F.4 Notifications (FR-013)

`crates/codemason-agent/src/scheduled/notify.rs` builds a provider-shaped payload
(`payload_for`) for each `DispatchTarget` and POSTs it on run completion. The
supported kinds are `slack`, `github`, `linear`, `notion`, and `webhook` (a
generic JSON POST that names the job `job_id`). A target names its credential's environment variable
(`token_env`); the value is read at dispatch time and never stored or logged
(FR-035). A target with no `url` is inert. A failed notification is logged without
its URL and does not change the outcome. A skipped or interrupted run of an agent sends
none. For a workflow the targets are also told of an approval that waits (19F.7).

### 19F.5 Surfaces

| Surface | Command / path |
| ------- | -------------- |
| GUI | `/scheduled` and the Scheduled dialog (16A.2, 16A.2a) |
| CLI | `cdmn scheduled [list]\|run <id>\|log [id]\|help` |
| HTTP | `POST /scheduled/{id}/webhook` (public), `GET /scheduled`, `GET /scheduled/runs/{id}`, `POST /scheduled/{id}/run` (bearer) |
| OpenAPI | The three admin routes and the webhook route are in the route table (`crates/codemason-server/src/routes/openapi.rs`) |

The commands and the dialog cover both kinds of job, HTTP config jobs only.

`cdmn scheduled run` waits for the run and prints the reply. It exits with 0 on success, 1 when
the run failed, was cancelled or could not start, 2 for wrong usage, an unknown id or one that
two jobs share, and 3 when its workflow waits for an approval. It then prints the folder and
the command that answers, with the step if several wait, and not the text of the approval. It
also starts a paused job of the app, whoever types it, as **Run now** does; a config job that
is switched off is refused. Both `POST` routes answer `200` once the run has started. The lists
show the stored next time: `-` until an app or server has picked a config job up in that
folder.

See `docs/howtos/slashcommands/scheduled.md` for the full manual.

### 19F.6 Jobs created in the app

**Table.** A row of `scheduled_jobs` holds the job's id (unique over all folders),
agent, prompt, `directory`, schedule text, `start_at` (what a clock time such as
`5pm` meant when the job was created), `session_id`, `enabled`, `stateful`,
`reset_session`, `next_due`, `last_fired` and `created_at`. The rules for adding,
pausing and resuming are in `scheduled/app_job.rs`; `/scheduled`, the dialog and the
tools share them. A job has no webhook, notification target, token or backend of its
own.

**Claim and overlap.** `Storage::claim_app_job` records the run and moves `next_due`
on in one transaction, or disables a one-shot, so each due time starts once across
processes. A run of the job that is live in any folder, or suspended (interrupted
and waiting to be resumed), skips the due time; a one-shot stays due. A manual run is
refused then. `scheduled.enabled` does not apply to these jobs,
`scheduler_tick_secs` does. A missed time starts one run at the next start.

**Folder.** A run works in the job's `directory`, whatever folder its engine was
launched in. A folder that does not exist ends the run as `error`; the job stays. An
agent the folder does not have ends a scheduled run the same way, while a manual
start is refused and records no run. A job added in a session's own worktree has that
folder, so its runs end as `error` once the worktree is deleted.

**Session.** All runs of a job use one session of kind `scheduled`, titled with the job id and
listed with the person's sessions. A deleted or archived one is replaced at the next run. A job
that runs a workflow does not use it: each run has a session of kind `workflow`, which the
session lists and the session map leave out. A research update has no session; its result is
the `detail` of the run. When a run opens the session, after its claim, the session takes the
backend its project has then, so `/backend` is refused in it. With `reset_session` the history
is deleted first, under the session's reservation and in one transaction with the check that
the engine still owns the run, and `Event::SessionHistoryReset` empties an open view. Only
agent runs reserve a session, so a chat turn of the user in it does not hold a job back. A
stateful job keeps its loop state and inbox in its folder. No reply file is written and no
notification sent; the run's `output_ref` is its session.

**Pausing.** An engine moves a paused repeating job to its next time without the
grace of config jobs, because the switch is in the shared database. Resuming moves a
passed time on, so the job never starts at once. A one-shot that has run is stored as
disabled; it and one whose time passed while paused cannot be resumed. Deleting a job
keeps its runs, and a run that is going ends normally.

**Handler.** A job whose agent is `research` is not an agent turn. A process registers
a `JobHandler` for it (`app/research_job.rs`); the app and `cdmn serve` do. An engine
without one leaves the job to another. The handler claims the research item for the
whole run.

**`cdmn serve`** runs the app jobs of all projects, each in its own folder, with no
window open.

**Workflow jobs in older versions.** The row of one has the agent `workflow:<name>`, which
does not exist, and an empty prompt. A version that does not know the `workflow` column
therefore ends its runs as `error`.

**Archives.** A session export includes the session's jobs (`scheduled_jobs.json`),
unless `cdmn session export-archive` is given `--no-scheduled`; `cdmn session import`
leaves them out. Jobs that run a workflow have no session and are in no export.

### 19F.7 Jobs that run a workflow

Code: `scheduled/workflow_run.rs` (a run), `scheduled/settle.rs` (what follows it),
`session/job_rules.rs` (its rules) and `codemason-storage`, `storage/job_workflows.rs`.

```json
{
  "id": "triage",
  "trigger": { "kind": "webhook" },
  "webhook_secret_env": "TRIAGE_WEBHOOK_SECRET",
  "directory": "~/Projects/shop",
  "workflow": { "name": "triage-issue", "inputs": { "issue": "{{payload}}" } }
}
```

**Consent.** Whoever makes such a job agrees to what it runs without being asked again.
`App::unattended()` says so in the form and in the answer of `/scheduled add --workflow`,
as it is at that moment:

| State | Text |
| ----- | ---- |
| Neither | Nobody is there to answer: a command step that your permission rules do not allow fails. Agents can change files and run commands without asking, unless a rule denies it. |
| YOLO on | Nobody is there to answer for a command step that your permission rules do not allow. YOLO is on: these rules are not checked, so such a command runs. Agents can change files and run commands without asking. |
| Started with `--yes` | The same, with "The app was started with `--yes`" in place of "YOLO is on" |

The state at each run counts, and that of the process that runs it, not that at the time
the job was made.

**A run.** The engine checks the folder, waits for MCP servers as in 19F.3, and then reads
the config of the folder and the workflow. **The file as it is at that moment counts**, so
a later change of the file also changes what the job runs. A folder, config, workflow or
input that cannot be used ends the run as `error` with the reason, and the job stays. The
workflow run and its link to the job's run are stored in one transaction. The run uses the
backend of its folder: the setting of the project, or else the folder's config. The limits
of the workflow apply (19H.3), not `experimental.background_agent_timeout`. No reply file
is written.

**Payload.** `{{payload}}` in an input value of a config job is replaced once by the body
of the webhook, wrapped in `<webhook-payload>` with a line that says it is data, not
instructions, and cut at 32 KB with a note. A closing tag in the body is changed so that it
does not close the wrapping, also one with characters in it that are drawn as nothing, and templates in it stay text. An empty body, a schedule and a
manual start insert nothing. Commands take no templates (19H.2), so a payload cannot reach
one. In a job of the app `{{payload}}` is ordinary text.

**Overlap.** A run is unfinished while its workflow runs or waits for an approval or a form. It holds
back every other start of the job, whatever started either: of a config job in the same
folder, of an app job in any.

| Start | While the last run is unfinished |
| ----- | -------------------------------- |
| Schedule | Recorded as `skipped` with the reason; a one-shot stays due |
| Webhook | Recorded as `skipped`; the sender gets `409` |
| Manual | Refused with the reason (HTTP `409`); nothing is recorded |

**Rules.** Every session below the run, those of sub-agents, teammates and resumed agents
included, goes by the user's config plus that of the job's folder, read anew for each
turn, command and spawn (`Config::load_own`, `SessionProcessor::job_rules`). The config of
the folder the process was started in, a `--config` file and an "Always" answer given in
the app do not count; `CODEMASON_CONFIG` and `CODEMASON_CONFIG_CONTENT` do. This holds
after an approval, a restart and in every process. If the config cannot be read, the step
fails; it does not go on under other rules. A session that is not stored any more does no
work, because nobody can say whose rules apply to it.

The folder's config is trusted only in part (`Config::merge_project`). Its `allow` rules are
dropped, and it cannot loosen the user's rules (section 3, "Project overlays"). For the
write-capable tools of an agent, `ask` counts as no rule, so the call goes ahead, and so does
a read inside the folder.

- A command step never asks, also after an approval or a `Resume` in the app. 19H.5 says
  what lets it run; programs on the built-in safe list need no rule.
- What an agent runs follows the sub-agent rule of 19H.5: no question for changing files
  or running commands. A deny rule counts in `permission`, in
  `agent.<name>.permission` and in the agent's profile file. One in `permission` does not
  stop a command whose programs are all on the safe list.
- A tool of a read-only category (`READ_ONLY_PERMISSION_CATEGORIES`) raises a permission
  request, unless a rule covers it, it is auto-approved (`is_hardwired_auto_approved_tool`)
  or it reads inside the job's folder. Examples are a read outside the folder, the tools
  that fetch or search the web, and those of `git:read`, `github:read` and `gitlab:read`.
  Nobody is there to answer, so it is refused after 120 seconds. `http_request`
  (`network:fetch`) is not in a read-only category: it needs no rule and can send data. A
  deny rule for `web` stops it.
- **MCP servers.** A session of the run is offered the tools of a server only if these rules
  have it switched on, defined as it runs. A project config cannot define servers, so these
  are the user's own. Servers of plugins and connectors are left out, because no config
  defines them. No server is started for a job. A stdio server works in the folder its
  process was started in, or in the job's project while that one is open in the app.
- **Teams.** Team runtimes are bound by name in a process. A team of a job whose name a live
  team of another folder or lead has gets none, and `team_spawn` says so.

These rules are not a sandbox. An agent that may write in the job's folder can change its
`.codemason/codemason.json`, which is read anew, and with it the rules as above. One that may
write outside it can also change the user's config and the session database, and with them
jobs and rules.

**Settling.** The job's run follows what is stored of its workflow run
(`Storage::settle_job_run`), so any process can close it. The engine that ran the workflow
settles when its runner stops; every engine settles all open runs at each tick, also when
it has no jobs.

| Workflow run | Run of the job |
| ------------ | -------------- |
| Running | Open |
| Waiting | Open, shown as `waiting for approval` if one waits, else as `waiting for an answer`. Each waiting step is announced once |
| Completed, failed, cancelled | Closed as `success`, `error`, `cancelled` with the reason |
| Interrupted: no heartbeat for 60 seconds, or not taken up within 60 seconds after the last answer | Closed as `error`; the reason names `cdmn workflow resume <run>` |

- A process does not take a run that it is running itself as interrupted, also when the
  computer slept or the database did not answer for longer than 60 seconds
  (`workflow::live`). Other processes know only the heartbeat.
- Closing an interrupted run takes the workflow run from its owner, so a runner of another
  process that only slept stops. The run no longer holds anything back, until a person resumes it.
- The start of a run, whatever starts it, takes the interrupted workflow runs of the same job
  and folder (an app job: of every folder) from their owners in the same transaction. So a
  runner that wakes up stops, though the run may still be open for the process that tells its
  end.
- The lists read the state of the workflow run itself, so they are right before the next
  tick, and show how a run stands that was resumed after its `error`.
- An interrupted run stays in the history beyond `run_history_cap` until it is resumed to
  its end or cancelled. Else nothing would tell that a resumed one holds back the next.
- Deleting the job, or giving it other work, leaves a run that is going alone: its approval
  can still be answered.
- **Older versions** that share the database cannot be made safe. One closes a waiting run
  as `error`, though the approval survives, and runs a workflow job of the config as the
  default agent with an empty prompt.

**Telling of an approval.** Only a person answers one, in the app or at a real terminal
(19H.5). No tool, route, event or notification can.

- **In the app** (`App::job_notice`): the main window shows
  ``Job `<job>` waits for approval: step `<step>` in <folder>`` with `Show run` and
  `Dismiss`, whichever project is open and whichever process started the run. Each approval
  is shown until it is answered or dismissed, and again after a restart. It waits while a
  dialog is open.
- **Dispatch targets** get the job, the workflow, the step, the short id of the run and
  `cdmn workflow approve <run>`, with the step if several wait. The text of the approval is
  not sent, because it can quote the output of steps. At the end they get the usual message.
- **A form** (19H.14) is told of in the same way, with "waits for an answer" and
  `cdmn workflow answer <run>`. Its question and its fields are not sent.
- **Sent once, never twice.** The write that marks an approval, or closes a run, comes before
  the message, and only the process whose write it was sends. If it dies in between, the
  message is lost. One that a target refuses is logged and not repeated.
  A target that is slow to answer holds up neither the event for the app nor the other jobs.
- A process whose config lacks the job, or has no targets for it, leaves the message to
  others: at a tick it closes a run only 5 minutes after it ended. The lists show the end at
  once, and the next run does not wait for it. If no process has targets for the job, nobody
  is told. The engine that ran the workflow goes by its own config and closes at once, unless
  it lacks the job. One that started a run which is interrupted now closes it at once, too.
- A run that was closed as `error` and is resumed sends no more messages. The notice in the
  app still comes.

---

## 19G. Drift Watcher (`codemason-agent/src/drift/`)

Spec: `specs/driftwatch/SPEC.md`. Plan: `specs/driftwatch/PLAN.md`.

Every few tool steps, the drift watcher asks a local Laya server whether the
agent is still on track, and stores the answer. It is **log only**: nothing it
learns reaches the conversation, a permission decision or any other check
(NFR-003). The nudge and pause modes in the spec (FR-014 to FR-020) are not
built. Laya has not been taught this task, so the answers are not yet known to
be useful.

### 19G.1 Configuration

The `drift_watch` section (`codemason-config/src/drift_watch.rs`) is read from
the user-global `codemason.json` only. A project file's section is stripped on
load and reported as rejected, as for `security_analyzer` (FR-002).

| Field | Default | Meaning |
|---|---|---|
| `mode` | `off` | `off` or `log`. With `off` or no section, no request is made and no row is written (FR-001). |
| `base_url` | `http://127.0.0.1:8000` | The Laya server. It must be a loopback address with no user name or password (`codemason_types::url_validation::loopback_base_url`); otherwise no check runs (FR-003). |
| `model` | `typed-decisions` | The model name sent to Laya. |
| `every_steps` | `5` | Start one check after this many tool steps in a turn. Zero is a parse error (FR-004). |

### 19G.2 Checks

- **Background only (FR-007).** The agent loop counts tool steps, copies the last
  few tool calls and starts a task. It never waits for the task. One check runs at
  a time in the whole process, because Laya answers one request at a time. A check
  that is due while another runs is tried again at the next step.
- **Request (FR-005, FR-006).** The task sends one plain-text state of at most
  1,500 characters, after `redact_secrets`, to `POST {base_url}/v1/systemone`
  with three questions. The client ignores proxy variables and does not follow
  redirects. The drift score is the largest of `1 - on_task`, `out_of_scope` and
  `repeating + stuck`, capped at 1.
- **State.** The request is what the user typed, without the contents of `@file`
  references or the output of a `!command`. Each action is the tool name, its
  command, pattern, task or file names, and the outcome. A command that exits with
  a code other than 0 is shown as `error: exit code N`, and a tool that fails by the
  first line of its error. Nothing else of a file or a command's output is sent.
- **Failures (FR-008, FR-009).** A check that times out after 30 seconds, fails or
  returns an unusable answer is stored as a failed check and changes nothing
  else. After three failures in a row, the session gets no more checks until
  `/drift on`, and one `AgentNotice` says so.
- **Storage (FR-010, NFR-004).** Each check is a row of the `drift_checks`
  table, which arrived with schema version 24. The stored answers are only the
  probabilities that codemason understands, not the server's raw reply. A check
  for a session that has been deleted is not stored. Deleting a session deletes
  its checks.

### 19G.3 The `/drift` command

| Command | Does |
|---|---|
| `/drift` | Shows the mode, address, model, cadence, counts of checks and labels across all sessions, and the last five checks of this session. Does not contact the server. |
| `/drift on` | Sets `drift_watch.mode` to `log` in the user-global config (never in the project file), clears any stop, and reports whether Laya answered and has the configured model loaded. |
| `/drift off` | Stops all checks in every session of the running process at once, including turns already in progress, then sets `mode` to `off`. If the setting cannot be saved, it says the watcher is off only until restart. |
| `/drift label <value>` | Labels this session's latest successful check, replacing any earlier label. The labels are `ok`, `exploring`, `repeating`, `stuck`, `scope` and `offtask`. |
| `/drift export <path>` | Writes every labelled check as one JSON object per line with the keys `state`, `questions` and `expected`. It refuses a file that already exists. |
| `/drift help` | Lists these commands and the labels. |

`/drift off` runs during a turn (`slash_runs_mid_turn`). The other `/drift`
commands wait for the turn to end, like most slash commands. While the watcher
is off, the stored checks and labels are kept, and `/drift`, `/drift label` and
`/drift export` still work (FR-023).

## 19H. Workflows (`codemason-workflow`, `codemason-agent/src/workflow/`)

A workflow is one JSON file that describes a multi-agent process: steps, the
links between them, checks, limited retries and human approval. It is run from
the app (`/workflow`), from a shell (`cdmn workflow`) with no window needed, or by a
scheduled job (19F.7).
Design: `docs/superpowers/specs/2026-12-21-workflow-runner-design.md`; plan:
`docs/plans/VISUALWORKFLOW.md`. Built so far: the file, the runner and the
commands (phase 1), a live view of a run in the app (phase 2, 19H.7; design:
`docs/superpowers/specs/2026-12-22-workflow-live-view-design.md`), and an editor in
the app (first part of phase 3, 19H.8; design:
`docs/superpowers/specs/2026-12-23-workflow-editor-design.md`) with a dry run (second
part, 19H.8; design: `docs/superpowers/specs/2026-12-28-workflow-dry-run-design.md`) and
drafting by an agent (last part, 19H.8; design:
`docs/superpowers/specs/2026-12-28-workflow-drafting-design.md`), For each steps with a
cost limit (phase 4b, 19H.9) and the running of Team steps (phase 4b, 19H.10; design of both:
`docs/superpowers/specs/2026-12-31-workflow-for-each-and-team-design.md`), desktop steps
(phase 5, 19H.12), Condition steps (phase 6, 19H.13; design:
`docs/superpowers/specs/2027-01-02-condition-step-design.md`) and Ask for information steps (phase 6,
19H.14; design: `docs/superpowers/specs/2027-01-02-ask-step-design.md`).

### 19H.1 Files and format

Location, closest wins: `.codemason/workflows/<name>.json` in the nearest
ancestor folder that has one, then `workflows/` in the user config folder. The
file stem must equal `name`. A project file hides a user file of the same name.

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

- `roles`: each role is `agent` (built-in or custom) plus an optional `model`
  (`provider/model`). A role without a model takes the agent's model from the
  config. Set `model` when the run must use a particular one.
- `inputs`: strings, each `required` or with a `default`.
- `limits` (optional): `agent_starts` (default 50), `minutes` (240), `parallel`
  (4 steps and items at once), `cost_usd` (none; 19H.9).
- `version`: 1; 2 for a file with a `foreach` or `team` step or `limits.cost_usd`; 3 for one with a
  `desktop` step; 4 for one with a `condition`; 5 for one with an `ask`. A lower version than the file needs is an error that names the fix.
- `timeout_secs` (optional on `agent`, `command` and `check`): defaults 3600 for
  an agent and 120 for a command.
- `layout` (optional): `[x, y]` by step id, where the editor and the live view draw a step.
  Steps without one are arranged. The runner ignores it.
- Unknown fields are errors, so a typo cannot change behaviour. A file with a
  byte-order mark loads. A step id written twice is an error.

| Step | Exits |
| --- | --- |
| `agent` | `done`: the agent completed. `failed`: error, timeout, a reply cut off by the provider, or the agent was cancelled on its own |
| `command` | `done`: exit code 0. `failed`: any other code, timeout, refused or could not start |
| `check` with `role` | From the agent's reply (`{"verdict": "...", "reason": "..."}`): `confirmed`, `contradicted` or `uncertain`. Only the agent's completion summary is read or, without one, the text after its last tool call. A reply that does not parse, or an agent that errors, is `uncertain` |
| `check` with `run` | Exit 0 is `confirmed`; any other code, including 128 plus a signal number, is `contradicted`; timeout, refused or could not start is `uncertain` |
| `condition` | `yes`, `no`: the comparison holds or not. `uncertain`: the value cannot be compared (19H.13) |
| `foreach` | `done`: every item was `done`, or the list is empty. `failed`: an item failed, or the list cannot be used (19H.9) |
| `team` | `done`: every task is completed and every teammate finished. `failed`: anything else (19H.10) |
| `desktop` | `confirmed`: the window shows the goal. `contradicted`: it shows that the goal cannot be reached. `uncertain`: anything else (19H.12) |
| `ask` | `answered`: a person sent the form. `declined`: they did not want to (19H.14) |
| `approval` | `approved`, `rejected` |

### 19H.2 Templates

`{{inputs.<name>}}` and `{{steps.<id>.output}}` work in prompts and approval
messages, `{{steps.<id>.answers.<field>}}` in the same places for one answer of an `ask` (19H.14), and
`{{item}}` in the prompt of a `foreach` step. Any other `{{...}}` is an error. Templates are not allowed in `run`,
so no text can be injected into a shell command. The `value` of a `condition` is one such
placeholder and is read without the tag below (19H.13). An inserted step output is
wrapped in a tag that says it is data, not instructions, and is cut at 32 KB
with a visible note. A step may read steps on a path leading to it; a step that
did not run reads as "(step <id> did not run)". A step in a loop may read the
check that repeats it (empty on the first attempt). The output of a check is its
reason; of an approval, the person's note. Input values and step outputs are
inserted as plain text and never expanded again.

### 19H.3 Rules

1. Steps with no incoming link start first.
2. When a step finishes, the links that match its exit fire; its others are dead.
3. A step runs when none of its incoming links is undecided and at least one
   fired. If all are dead it is skipped and its own links become dead. This
   covers parallel joins and either/or branches.
4. An unlinked `done`, `confirmed`, `approved`, `answered`, `yes` or `no` ends that path successfully.
5. An unlinked `failed`, `contradicted`, `uncertain`, `rejected` or `declined` fails the run:
   no new step starts, and running steps finish and are recorded.
6. The run completes when nothing is running, waiting or ready.

`repeat` is allowed only on a `check`. Only `contradicted` triggers it: the loop
body (`from`, the check and every step between them) is reset and run again,
until `max_attempts` (2 to 10) attempts are used; then `contradicted` follows its
link or fails the run. `uncertain` never repeats, because running side effects
again after an unknown result could do harm. Loops may nest.

Limits: when `agent_starts` is reached no further agent step starts and the run
fails; running steps finish. When `minutes` is reached running steps are
cancelled and the run fails. `minutes` counts only time when a runner is
active, so waiting for an approval or a form is free. Both totals carry over a `resume`.

Validation (`validate`, and before every `run`) reports all errors together:
unknown role, step, exit, template or agent name; a missing field; a bad step
id (lowercase letters, digits, `-`, `_`); a cycle; duplicate links; no steps;
`repeat.from` not before the check; `max_attempts` outside 2 to 10; a link from
inside a loop to a step outside it other than from its check; overlapping loops.
A warning is shown when two steps can run in parallel and both can change files,
because all steps share one working folder, and when a prompt, command or message
is empty. Two steps behind different answers of one condition never run in parallel, so they get
no such warning, unless a loop decides the condition again.

### 19H.4 Commands

| Command | Does |
| --- | --- |
| `list` | Workflows found, with scope and description |
| `show <name>` | Steps in order, with the agents, commands and approvals |
| `validate <name>` | Errors and warnings |
| `run <name> [key=value ...]` | Lists the agents and commands first, then starts a run and prints its id |
| `runs` | Recent runs |
| `status [run]` | Each step's state, attempt, duration and session; the latest run by default |
| `approve <run> [step] [note]` | Approves. The step is needed only when several wait |
| `reject <run> [step] [note]` | Rejects |
| `answer <run> [step] [name=value ...]` | Fills in a form (19H.14). In the app it takes no answers and shows the form in the Workflow tab |
| `decline <run> [step]` | Declines a form |
| `cancel <run>` | Stops a run |
| `resume <run>` | Continues an interrupted run |
| `view [run]` | Shows a run in the Workflow tab (19H.7), or in the window that shows it already (6.1f), by default the latest one of this folder. In the app only |
| `edit [name]` | Opens a workflow in the editor (19H.8), or shows the window that has it already (6.1f); without a name the editor itself. In the app only |
| `new <name>` | Opens a new workflow in the editor. Nothing is written until it is saved. In the app only |

A run can be named by a unique prefix of its id. Put `--` before a note that
starts with `-`.

On the command line `run`, `resume`, `approve`, `reject`, `answer` and `decline` stay in the
foreground while they advance a run. Log lines go to standard error; add
`2>/dev/null` or `--log-level error` for quiet output. Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | Completed; or a command that advances no run succeeded (a decision that is only stored, `list`, `show`, ...) |
| 1 | The run failed or was cancelled, or another process took it over |
| 2 | Usage or validation error, an unknown run, a refused decision |
| 3 | The run waits for a person: an approval or a form |
| 130 | Interrupted with Ctrl+C |

`--yes` is not remembered: pass it again on each command that advances a run.
Closing the application interrupts its runs. `cdmn scheduled run` uses 0 to 3 in the same
way (19F.5).

### 19H.5 Permissions

- **Agent steps** run under the existing sub-agent rule
  (`docs/howtos/permissions.md` 7.3): they can edit files and run commands
  without asking, with or without `--yes`. Deny rules, path guards and hooks
  still apply to them. Starting a workflow is the consent, which is why `run`
  lists the agents and commands first. Read the file before running it.
- **Command steps** are judged as a `Bash` call of the default agent. In the app
  they ask the person like any command, so programs on the built-in safe list
  (`docs/howtos/bash.md`, layer 1) run without a question. That list also has
  `cp`, `mv`, `mkdir` and `touch`, which change files. A command joined with
  `&&`, `||`, `;`, `|`, `&` or a newline is judged part by part, and every part
  must be on the list. A part with `>`, `<`, a backtick or `$(` never counts as
  safe. On the command line nothing ever asks: a command fails its step at once,
  naming the command, unless a permission rule or `--yes` allows it. `--yes` and
  YOLO skip the general deny rules, but the deny rules of the default agent
  (`agent.<name>.permission`) still hold. A program on the safe list also skips
  the general deny rules. An approval by a hook or the security analyzer does
  not count.
- **Approval steps** can only be answered by a person, in the app or at a real
  terminal: `cdmn workflow approve` and `reject` refuse (exit 2) when standard
  input or output is not a terminal, and when codemason is among the programs
  that started them (the parent process, its parent, and so on). The second rule
  covers an agent's shell that borrows your terminal or makes its own. It also
  covers a terminal window that is a child process of codemason, as most opened
  with "Open in" are: use the app or a terminal you opened yourself. On Unix they
  also refuse outside the terminal's foreground job, which covers a command that
  an agent's shell left in the background: it has lost its parents, but an
  agent's shell is never in the foreground of your terminal. There is no
  timeout. These rules are not a security boundary: a program that detaches
  itself from codemason and makes its own terminal, or edits the session
  database, gets past them.

- **A run that a job started** goes by the rules of its own folder, wherever it is advanced,
  and its command steps never ask, in the app either (19F.7).

### 19H.6 Storage, ownership and recovery

Runs are stored in the session database (`workflow_runs`, `workflow_steps`),
with a copy of the workflow text, so editing the file never changes a run that
has started. Each run has a session of kind `Workflow` that holds its step
sessions; step output never enters the model context of the session that
started the run. A run keeps working in the folder it started in, and only
that folder continues it: `approve`, `reject`, `answer`, `decline` and `resume` (in the app and in
`cdmn workflow`) from any other folder are refused, in the CLI with exit code 2
and "This run belongs to <folder>. Run this command there.", because the
config, permission rules and agents of the folder that advances a run apply to
its steps. `status`, `runs` and `cancel` work from any folder. A run that a job started
(`workflow_runs.from_job`) brings the rules of its folder along (19F.7), so the app
continues it whichever project is open; a shell still has to be in its folder.

Run status: `running`, `waiting` (only approvals and forms remain; nothing is held in
memory), `interrupted`, `completed`, `failed`, `cancelled`. One runner owns a
run and writes a heartbeat every 2 seconds. After Ctrl+C in `cdmn workflow`
the run can be resumed at once (exit code 130). The commands of the steps do not
get the Ctrl+C themselves, so none is stored as failed because of it; the runner
stops them. A second Ctrl+C exits at once and kills the running commands. After a crash, a killed
process or closing the app, which does not release its runs, it shows as
`interrupted` once the heartbeat is 60 seconds old, so `resume` works about a
minute later. `resume` repeats the unfinished steps,
which may repeat changes they already made; `status` warns of this. Approving
an interrupted run only stores the decision until `resume`.

`cancel` stops new steps, cancels running agents and their sub-agents and drops
running commands. Dropping a command ends its whole process tree, with one
limit on Windows: programs that Git for Windows started through `exec` (such as
`sleep` or a nested `bash`) can keep running after the step is stopped.

### 19H.7 Live view

The live view is the `Run` side of the Workflow tab, which stands beside the
Transcript tab above the prompt (`PaneId::Workflow` and `PaneId::Messages`). It
shows one run while it happens. It never changes a workflow file and starts no
run. `/workflow view [run]`, `Show Workflow Run` in the command palette and
starting a run bring it to the front. A run started in the window of a workflow is shown
in that window (6.1f).

`Alt+1` goes to the transcript and `Alt+2` to the workflow (`Cmd+1` and `Cmd+2`
on macOS; `view.transcript` and `view.workflow` in the action catalog), as a
click on the tab does. Going to a tab also gives it the keyboard: the prompt, or
the first control of the side in front. A press on the prompt gives the prompt
the keyboard and leaves the workflow in front. The Workflow tab cannot be closed.
It can be moved to another place in the main window. What it shows can be moved to a
window of its own, which leaves the tab empty (6.1f); `Alt+2` always goes to the tab.
A layout from an older version gets the tab beside the transcript once.

Opening or selecting a session goes to the transcript as `Alt+1` does: from the
sessions sidebar, `Open session` on a step or an Auto-fix card, the research chip,
a new session or a fork, `/session` and the shortcuts, also when that session is
shown already (`App::take_transcript_request`). A new session on a branch of its own is
made in the background: the transcript comes to the front when it is ready, without
taking the keyboard. Who moves through the sessions in
the sidebar by keyboard keeps it there. If the session cannot be opened, the
workflow stays in front. Sending a prompt and other commands leave it there too, and
so does a session that the app opens by itself.

The transcript is in front at start, unless the saved layout has the workflow in
front. The title of a tab says when something in it waits: `Workflow (approval
waiting)`, unless the tab or a window shows the run that waits, also while that window is
covered or minimized (its own title says it then, see 6.1f), and
`Transcript (answer needed)`. Without a run in progress, and until a
person opens one, the side says `No active workflow`; the run picker stays usable.

From top to bottom:

- **Run picker:** the 20 newest runs of all folders, plus the shown run if it is
  older.
- **Status and buttons:** `Fit` shows the whole graph; `Resume` and `Cancel run`
  are there only when the run allows them.
- **Graph:** a card per step with its name, type and state (icon and words, not
  only colour), and the links with their exits. A repeat link is dashed. It can
  be panned and zoomed. New states do not move the view.
- **Step list:** the same steps. It is one Tab stop; the arrow keys, Home and
  End move the selection. While approvals wait, a line above it says how many, and
  its `Show` button selects the next of them and scrolls to its question and
  buttons, but never decides. After a click on `Show`, a click decides only once the
  pointer has left the place where the button was.
- **Details of the selected step:** `Open session`, question, reason, output
  (the first 32 KB; the session has the rest) and earlier attempts, each
  with its own session. The items of a `foreach` step are listed here (19H.9). A waiting approval has an optional note, `Approve` and
  `Reject`, a waiting form its fields, `Decline` and `Send` (19H.14).

The graph is drawn from the copy of the workflow stored with the run. If that
copy cannot be read, the pane shows the list of the steps that have started,
without a graph.

The buttons use the same service calls and rules as the commands, with three
differences: `Cancel run` asks first; a run of another folder can only be
viewed, so it cannot be cancelled there either (`/workflow cancel` can), unless a job
started it: the pane then names the folder whose rules hold; and a
decision counts only for the attempt on screen, so it is refused when the step
has been asked again since. A decision on an interrupted run is stored, and the
run goes on only after `Resume`. Only a click or key press of a person decides;
no tool can.

The view follows the events of runs in this process. While it is visible it also
reads the stored run every 3 seconds, which is how it follows a run that
`cdmn workflow` advances in another process.

### 19H.8 Editor

The editor is the `Edit` side of the Workflow tab. It makes and changes a workflow
file without writing JSON. `/workflow edit [name]`, `/workflow new <name>` and `Edit
Workflow` in the command palette bring it to the front, also while the model is
answering. The switch `Edit` | `Run` changes the side.

The completion of `/workflow` does not offer `edit`, because `edit` is the retired name
of a tool and no completion may offer one (`uniformtools` FR-033). The command works,
and the help and the parameter hint name it.

**Opening.** Without an open file the side says `No active workflow`, lists the
workflows found from the focused session's folder, and has a field for the name of a
new one. The tab holds one workflow at a time: while one is open, `/workflow edit`
without a name and `Edit Workflow` show that one and no list. For several at once, give
each a window (6.1f). There, the folder and session of the window take the place of the
focused ones in this section. `Close` or `/workflow edit <name>` leads
to another. `Close` closes the file, not the tab.

A new workflow is saved in the nearest `.codemason/workflows` at or above the focused
session's folder; without one, that folder is made in the session's folder. `new` refuses
a name whose file exists already there. It does not look in the user config folder, so
the new file can hide a user file of the same name (19H.1).

**Layout.** From top to bottom: the name, the switch and `Close`; the count of problems
and `Unsaved changes`; `Undo edit`, `Redo edit`, `Arrange`, `Fit`, `Save`, `Dry run` and
`Run`; then the buttons that add a step, the step list, the graph and the settings. In a
pane of 776 points or more (760 inside its margins) these last ones are side by side, in
a narrower one they are stacked. When `Save`, `Run` or `Dry run` is not available, the
reason is written below them.

**Editing**

- The box `Add` has the buttons `Agent`, `Command`, `Check`, `Condition`, `For each`, `Team`, `Desktop`, `Ask` and
  `Approval` (accessible names `Add agent` and so on). Each adds a step
  with a free id. An agent step, a check or a For each step takes the first role; without one, the role `worker` with the
  agent `general` is added in the same change.
- The settings show the selected step or link, or with nothing selected the
  description, inputs, roles and limits of the workflow.
- A link is made by dragging an exit of the selected step to a card, or with `When`,
  `Go to` and `Add link` in the settings.
- Renaming a step, role, input or field of a form also renames its references. A new name is used on
  Enter or on leaving the field. Deleting a step deletes its links and position; a
  `repeat.from` or a template that names it stays and is shown as a problem.
- A file without `layout` is arranged automatically. The first move of a card stores the
  position of every step, and `Arrange` removes the stored positions.
- Undo and redo restore the exact text, up to 200 steps back and also past a save.
  Typing in one field is one step.

An edit replaces only its own part of the text (`codemason-workflow/src/edit.rs`), so
key order, spacing, line endings and a byte-order mark stay. The new text must parse to
exactly the intended workflow, or the edit is refused.

| Key | Where | Does |
| --- | --- | --- |
| `Ctrl+Z` | Editor | Undo |
| `Ctrl+Shift+Z`, `Ctrl+Y` | Editor | Redo |
| `Ctrl+S` | Editor | Save |
| `Delete`, `Backspace` | Step list, card | Delete the selected step or link |
| `Alt` + arrow | Step list, card | Move the card by 20 points |
| Arrows, `Home`, `End` | Step list | Select a step |
| Arrows | Card | Go to the nearest card in that direction |

On macOS `Cmd` takes the place of `Ctrl`. The keys work while the editor has the
keyboard, and no key typed there reaches the prompt. Every action can be done without a
mouse.

**Problems.** The checks of `run` are made after every change. A problem is shown on its
step, in full in the settings, and in the count. A workflow with errors can be saved, but
not run; a warning blocks neither. A field that cannot be stored yet, such as a timeout
that is not a number, blocks both. If the `name` in the file is not the file name, which
is an error, the settings of the workflow have the button `Use the file name`, which
corrects it.

**Dry run.** `Dry run` walks the open workflow as it is on screen: a person says how each
step ends and sees what a real run would do next. Nothing is started, written or sent; no
agent is asked and no command is run. The path comes from `DryRun`
(`codemason-workflow/src/dry_run.rs`), which uses the `RunState` of the real runner and
states the runner's start rules again.

- **Start.** It needs no error and no unfinished field, not a saved file: unsaved changes
  are walked, and a name that is being typed is used first. It is not available while
  another workflow is being opened or a run is being prepared or started.
- **Layout.** The name, the switch and `Close` stay. Below them: `DRY RUN - nothing is
  started`, `Agent starts: N of M`, the count of warnings, and `Back`, `Restart`, `Fit`
  and `Close dry run`. Then `Path so far` (a numbered row for each result chosen, then
  each open step), the graph, and the selected step. In a pane of 776 points or more the
  three are side by side; in a narrower one they are stacked as path, step, graph, and
  scroll below the buttons. The graph shows the present state and is for looking and
  selecting only.
- **A step** shows its name, `Result` with one button for each of its exits, what it does
  (the agent and model of its role, `command` or `asks you to approve`), `attempt 2 of 3`
  on a repeating check, its command, prompt or message, and `Inputs`. The buttons are
  above the text, so a long prompt does not hide them. A check by an agent adds `The agent
  is also told how to give its verdict.`
- **States.** An open step reads `now` or, for an approval, `waiting`; `queued` is beyond
  `parallel`. Else a step shows its exit, `skipped` or `not reached`. Several open steps
  can be answered in any order.
- **Earlier choices.** Selecting a row of the path that has a result shows that step as it
  was then, with `Chosen: <exit>` and no buttons; `Back` changes it. The row of an open
  step shows it as it is now. A press on a card selects the step
  if it is open, else its last choice; a step that has not run shows what it would do.
- **Text.** A command is shown as it is. In a prompt or message an input has its value, a
  required one without reads `(input goal)`, and the output of a step reads `(output of
  build)`. As in a real run, that of a skipped step reads `(step build did not run)`, and
  in a loop that of the repeating check is empty on the first attempt. Hidden characters
  are written out.
- **Inputs.** The fields begin with the defaults. The values are kept while the workflow
  is open, also across edits and further dry runs, are not written to the file and are not
  passed to a real run.
- **Limits.** `parallel` and `agent_starts` count as in a real run. The `minutes` limit is
  not simulated.
- **End.** `The run would complete` or `The run would fail`, the latter with the step and
  exit or the agent step that found no start left. Steps that would still be running at a
  failure are named. An approval that is still unanswered reads `not reached`.
- **`Back` and `Restart`** take back the last result and all results.
- **While it is open** the workflow cannot be edited, saved or run from the pane, and the
  editor's keys do nothing. `Close dry run` returns to the editor with its selection and
  undo history. A question of the editor, such as about unsaved changes, comes first and
  its `Save` still saves. `Close`, opening another file, quitting and `Load from disk` end
  the dry run.
- **Keyboard.** `Enter` or `Space` on a focused result chooses it; a held key chooses once,
  and so does a double click. After a choice by key the first result of the next step has
  the focus, so `Enter` walks the first exits; at the end the path list has it. Arrows go
  between the results, the cards and the rows of the path, one for each press, and never
  off the results. A command, prompt or message that is longer than its box is a Tab stop
  with its name, where the arrows, `Page Up`, `Page Down`, `Home` and `End` scroll it.
- **Windows.** Each workflow window has its own dry run. Closing the window brings the
  workflow back to an empty `Workflow` tab with its dry run; if the tab is not empty, the
  workflow and its dry run are closed.
- **Not shown:** whether a command needs permission, time and cost. Nothing says whether
  a prompt is good.

**Drafting by an agent.** The agent you chat with in the desktop app can hand a workflow to
the editor. A person decides what happens to it. No tool saves, runs, accepts, refuses or
answers a question.

| Tool | Does |
| --- | --- |
| `workflow_read` | Lists the open workflows of the session's folder, with the state of the session's last proposal, whether one of another session waits or ended, and the session's waiting draft. With `name`: the text with unsaved changes, its problems and a `revision`. With `format`, or when none is open: the file format, an example and the agent names. A long result comes in parts, chosen with `part` |
| `workflow_draft` | Hands over a new workflow (`name`, `workflow`) |
| `workflow_propose` | Proposes a list of changes to an open workflow (`name`, `revision`, `changes`) |

The category of the three is `workflow:draft`. They never ask for permission, also not with
an `ask` rule. A `deny` rule refuses them, except in YOLO mode or with automatic approval
(`--yes`), which skip the general deny rules; the deny rules of an agent
(`agent.<name>.permission`) hold there too. They are in the lazy-loading bundle `workflow`.

- **Who does not have them:** sub-agents, teammates, workflow steps, scheduled and triggered
  runs, `cdmn run`, the server, the web API (`/webapi enable`), sessions on another machine
  and sessions that use a sandbox. A call from there is refused.
- **The file tools are not limited by this.** An agent that may write files can still write a
  workflow file with them. "A person saves" holds for the three tools only.
- **Refusals.** A draft with errors is not handed over, nor is a proposal that adds an error.
  The agent gets the reasons; warnings do not refuse. Also refused: more than 50 steps or
  256 KiB of text, a name that is used, a workflow that is not open, a workflow that was
  edited after the agent read it, an empty list, one of more than 200 changes, and a list
  with a change that cannot be made or that changes nothing (the agent is told which one).
  An open workflow that is over 50 steps or 256 KiB already can take changes that do not make
  it larger in that measure. Each request to the editor waits at most 10 seconds
  (`workflow_propose` makes two); one that timed out is not carried out later.
- **A draft** opens unsaved, with its steps arranged, in the `Workflow` tab if that is empty
  and the session that drafted is selected or has the same folder. It takes no keyboard and
  does not bring the tab forward; while its `Edit` side is not on screen, the tab reads
  `Workflow (draft ready)`. Otherwise the draft waits: also while a name is typed on the start
  screen (text in the field; the focus alone does not count) and while the app asks about
  quitting. A waiting draft has `Open in a window` and `Discard` in the transcript. The window
  belongs to the session that drafted and its folder. A new draft of that session takes the
  place of the waiting one.
- **A proposal** is listed above the editor of its workflow, in the tab or the window, under
  `The agent proposes N changes`, with the session it comes from. Each change is shown in
  words with `+`, `~` or `-`: commands, prompts and messages in full, a changed one before and
  after, and also what it does to other steps. Hidden characters are written out. The tab
  reads `Workflow (proposal waiting)` while it is not shown, and the window title ends with
  `(proposal waiting)`. `(answer needed)`, and in the tab `approval waiting` and `error`, come
  first.
- **`Accept`** makes all changes as one undo step. Nothing is saved. A name that is being
  typed is used first. **`Refuse`** changes nothing. **`Show on canvas`** draws the result,
  for looking only, with steps and links marked `new`, `changed` or `removed`.
- **You can go on editing.** If a change no longer has exactly the effect that was listed,
  `Accept` changes nothing and says which one, and the list stays. The same happens if the
  name being typed cannot be used, or the result would be too large or have a new error.
  When a change no longer fits, `Show on canvas` shows the present workflow, and the region
  says why. `Accept` is also not available during a dry run, while a question is open and
  while a field is unfinished; the reason is written below.
- **One proposal per workflow.** A new one of the same session takes the place of the waiting
  one; one of another session is refused. Closing the workflow, opening another in its place
  or deleting the session ends it.
- **The transcript** of the session that drafted or proposed has a line for each, with what
  became of it. `Show` is offered for a proposal that waits, and for a draft that is open. A
  proposal that ended, also one that a newer one replaced, reads `ended without a decision`.
  `It is not saved.` is shown only while that is true. At most 32 settled lines are kept per
  session. Those whose workflow is open count too, but are never dropped.
- **The decision** (accepted, refused, ended; a waiting draft opened or discarded) goes to
  the agent with the next message you type in that session, in a marked note behind your
  text. The transcript does not show the note. It starts no turn, and Auto-fix and other
  automatic messages do not carry it.
- **Lost on quitting,** without a question: a waiting draft, a proposal, their lines, and
  decisions that the agent has not heard yet. A waiting draft is also lost when its session is
  deleted. A draft that is open counts as a workflow with unsaved changes. Closing a session
  drops its settled lines; opening it again restores what still waits.

**Saving.** The file is replaced in one operation and keeps its permissions. A read-only
file is refused, and so is a link that leads nowhere or out of its workflows folder. In
a project a file that is any link is refused when `.codemason` or `workflows` is a link
too. If the file is no longer the one that was opened or last saved, nothing is written
and a dialog shows the difference (`-` in the file, `+` in the editor) with `Load from
disk`, `Overwrite` and `Cancel`; for a deleted file there is nothing to load. Closing,
opening another workflow and quitting ask first when there are unsaved changes: `Save`,
`Discard` or `Cancel`. When a workflow in a window has unsaved changes, quitting asks one
question about all of them (6.1f).

**Running.** `Run` needs a saved workflow without errors, and the focused session's
folder must find this same file under this name. A dialog, `Start this workflow?`, asks
for the inputs, lists every step with its agent, or its full command or message, and then
the warnings. It does not show the prompts of agents. Hidden characters are written out
there, so that a command cannot look like another one. Only `Start` starts the run; Enter
in an input field does not. What starts is exactly the text on screen: if the file has
changed on disk, the question above is asked instead. The run is then shown on the `Run`
side.

**Limits**

- Unsaved changes are lost without a question when the app cannot ask: a crash, Ctrl+C
  in the terminal it was started from, a stop signal, or the system logging out.
- A file that is not valid workflow JSON cannot be edited; the error and the path are
  shown.
- A workflow file cannot be renamed, copied or deleted here, and a run that has started
  cannot be edited.
- With these tools an agent cannot change a workflow that is not open in the editor, the
  name of a workflow, or the positions of its steps. A proposal is accepted or refused as a
  whole. There is no request box in the editor, and no drafting from a picture.
- Drafting was tried by hand with a real model, but how good the drafts are was not measured.
  It was not tried on Windows or with a screen reader.

---

# Part VII: Operations & Reference

---

### 19H.9 For each steps and the cost limit

A `foreach` step runs one agent or one command for every item of a list.

```json
"tidy": {
  "type": "foreach",
  "items": "{{steps.list.output}}",
  "max_items": 40,
  "parallel": 3,
  "role": "fixer",
  "prompt": "Correct the spelling in this file: {{item}}"
}
```

- **Fields.** `items` is exactly one placeholder, an input or an earlier output. `max_items` is
  required, 1 to 500. Either `role` and `prompt`, or `run`. `parallel` is 1 without a value.
  `timeout_secs` counts for each item, with the defaults of an agent or a command.
- **The list** is a JSON array of texts, numbers, booleans or objects. From an agent it is the
  whole reply or one code fence; from a command, its standard output. A list that is cut off, is
  not an array, holds `null` or an array, or is longer than `max_items` fails the step before
  anything runs. So does a list from a command with `[REDACTED]` in it: `Bash` hides what looks
  like a secret, some file names do, and the item would be another file.
- **An item is data.** In a prompt it is wrapped in a tag that says so and cut at 32 KB with a
  note. A command gets it only in its environment: `CODEMASON_ITEM` (a text as it is, anything else
  as JSON) and `CODEMASON_ITEM_NUMBER`, from 1. They are not arguments of the tool, so no model
  and no hook can set them. An item with a zero byte or of more than 32 KB fails for a command.
- **Permission.** A question for a command shows the item. An `Always` answer or a rule judges the
  text of the command and so covers every item; the question says so.
- **Result.** A failed item does not stop the others. The output, on both exits, is a JSON array in
  the order of the list, with `item`, `exit` and `output`, each output cut at 4,000 characters. The
  reason of a failed step has the number of failed items and the first reason.
- **Resume.** Finished items keep their result, failed ones too, and the others run again. The
  list is the one stored at the start. A check that repeats the step reads the list anew.
- **Storage.** `workflow_step_parts` has a row for each item, by run, step, attempt and number.
- **Limits.** Each item with an agent counts as an agent start. `limits.parallel` counts the items
  and not the step.

**`limits.cost_usd`** is more than 0. The cost of a run is that of all sessions below its own. When
it reaches the limit nothing new starts, what is running may finish, and the run fails with `cost
limit reached`. Cost is known only after a turn, also one that timed out or ended with an error,
so a run can end above the limit. Prices are those of section 21.2. A model with a request whose
cost is `unknown` or `partial` is not counted as free: the run says `at least $1.20; no price for
<model>`. That includes a request that was given up before the provider reported its tokens. The
question before the start names the models without a price if there is a limit. `ollama` and
`openai_account` are not billed, so their models are not named, and cost nothing even with an entry
in `prices`.

**In the app.** The card of the step shows its progress in place of its type, such as `3 of 8, 1
failed`. The details list the items with number, text, state and, for a failed one, the reason. The
list is one Tab stop, and earlier attempts have a list of their own. A selected item shows its
text, reason, output (the first 32 KB) and `Open session of item N`. The run shows its cost once
there is one. `status` prints the count and at most 20 items that run or failed. On the session map
an item with an agent has a card like an agent step (6.1g).

In the editor, `List` offers the inputs and the outputs of earlier steps, and `Each item by`
switches between an agent and a command. Adding the step or a cost limit raises `version` to 2; it
is never lowered. A dry run treats the step as one step and counts its agents as `up to` the
maximum.

### 19H.10 Team steps

A `team` step runs a team blueprint and waits for the team.

```json
"review": {
  "type": "team",
  "blueprint": "code-review",
  "context": "Review this change: {{steps.build.output}}",
  "model": "provider/model"
}
```

- **Fields.** `blueprint` is a name, without a path. `context` is required and takes templates;
  every teammate gets it. `model` and `timeout_secs` (3600) are optional.
- **Before the start.** The blueprint is looked for in the project, in the folders above it and in
  the user config. One that is missing or cannot be read, an unknown agent, two teammates of one
  name, or more agents than `limits.agent_starts` allows is an error. The run stores the blueprint,
  so a resume uses the one it was started with.
- **Making the team.** The runner makes the team, its tasks and its listed teammates, and then
  starts the `team-leader`. A teammate that cannot start fails the step before the leader runs.
  Another tool in the blueprint needs an allow rule for that call; without one the step fails.
- **Result.** `done` needs a complete reply of the leader, at least one teammate, every teammate
  finished without a failure, and every task completed. The files of the team decide, not what the
  leader says. The output is the reply of the leader; the reason of a failed step names the first
  thing that is missing.
- **Limits.** The leader and each teammate count as an agent start, also one that the leader adds.
  Their cost counts for the run. A teammate that a limit refuses makes the run fail with that limit.
- **End.** The team is stopped and its folder removed when the step ends, at a cancel, a time limit
  and when the app closes. A team that a killed process left is removed when the run is resumed or
  cancelled, or when its session is deleted. A resume starts the step again with a new team. The
  leader cannot remove the team itself.
- **Storage.** `workflow_step_parts` has a row for the leader, each teammate and each task.
- **Jobs.** In a job the leader and the teammates follow the rules of the job's folder like every
  agent of a job (19F.7).

The editor adds a Team step from its buttons (by mouse or keyboard) and edits its blueprint, context,
model and time limit; the start lists each teammate with its agent. A run shows the leader, each
teammate and each task as items of the step (the card says how many tasks are done), and a note
beside Resume says that a resume starts the team again. On the session map the leader is listed
below the session that started the run, each teammate below the leader, and a team of a job is left
off the map with its job. The Sessions panel lists every finished leader; the map keeps the 3 newest.

### 19H.11 Saving a swarm as a workflow

`/swarm save <name>` turns the active swarm into a workflow draft and opens it in the editor, unsaved.
Each subtask becomes an agent step, with its agent type and model as its role. Each dependency becomes
a `done` link, and the step's prompt reads each dependency's output through `{{steps.<id>.output}}`.
The draft goes through the same checks as an agent's draft, so an agent type the app does not have is
named and the draft is refused. The save is refused when no swarm is active, when another workflow is
open in the editor, and when a workflow of that name exists. The reply lists what the workflow leaves
out: the messages between teammates and the swarm's final summary. The swarm stays in memory, so a
restart loses it. Design: `docs/superpowers/specs/2026-12-31-swarm-as-workflow-design.md`.

### 19H.12 Desktop steps

A `desktop` step acts in one window that the person shares in `DESK` (4.8), until a goal is seen in it.
Linux only. Such a file has `"version": 3`.

```json
"save": {
  "type": "desktop",
  "goal": "The file is saved as {{inputs.name}}",
  "app": "Editor",
  "timeout_secs": 300
}
```

- **Fields.** `app` is the name that the person gave the window in `DESK`, to the letter and without a
  template. All three are required. The step uses a window that is shared already; it neither opens nor
  ends the sharing.
- **Each round** sends a picture of the window, the goal and the actions done so far to the model of the
  default agent, which must take pictures. It answers with one action or a verdict: a click inside the
  picture, text to type, one key of a fixed list, or a scroll. Any other answer ends the step as
  `uncertain`. The step counts as one agent start, and its model cost is stored with its session.
- **Every action is confirmed** by the person on a permission card of the step's session (`desk_act`):
  Allow, Deny or Allow always, which covers this window until the step ends. `--yes`, YOLO and rules
  never answer it. Deny, or no answer within the time of a permission request, ends the step as
  `uncertain`. Input goes through the RemoteDesktop portal in `cdmn-desk`. On a desktop that
  has only the ScreenCast portal a window can be looked at, and the first action ends the step.
- **Every action names a point** of the window. Text and keys go to whatever window has the focus, and no
  program can ask for the focus, so the point is clicked first; for a scroll only the pointer is moved
  there. The card says so ("click at 5, 6, then press Return"). An action without a point, or with one
  outside the window, is refused. If another window covers the point, that one gets the input.
- **An action** is done only if the window still has the size of the picture that it was chosen from. The
  step looks again just before it acts, because the answer to the card can take minutes.
- **Looking** goes by the rules for `desk_look`, judged once at the start of the step.
- **Refused.** A workflow with such a step does not load while `DESK` is off. In a run where nobody can
  be asked (a job, `cdmn workflow`) the step fails the run at once. `DESK` is checked again before each
  picture is sent and before each action.
- **One at a time.** A lock file in the user's data folder lets one desktop step work, over all runs and
  all codemason processes; a second one ends as `uncertain` and says so. It is a lock of the
  operating system, so it ends with its process; the number in the file only names the owner.
- **Stopping.** A cancel and the time limit stop the step and take its card away. The time limit counts
  from the start of the step, with the question about looking. An action that has been sent still ends,
  and the lock is held until then. If `cdmn-desk` does not finish an action, it is ended, and the windows
  must be shared again. An action whose result could not be looked at is `uncertain` with the reason, and
  is never repeated by itself.

Design: `docs/superpowers/specs/2026-12-31-desktop-step-design.md`.

### 19H.13 Condition steps

A `condition` compares an input or the output of an earlier step with a text or a number, and the run
goes on by the answer. No model is asked and nothing is run. Such a file has `"version": 4`.

```json
"enough": {
  "type": "condition",
  "value": "{{steps.test.output}}",
  "field": "coverage.lines",
  "compare": "at_least",
  "with": 80
}
```

- **Fields.** `value` is exactly one placeholder, `{{inputs.<name>}}` or `{{steps.<id>.output}}`. `field`
  (optional) names one field of a JSON object, with `.` between the names of nested ones. `compare` is
  `is`, `is_not`, `contains`, `not_contains`, `more_than`, `at_least`, `less_than` or `at_most`. `with`
  is a text or a number: the last four need a number, `contains` and `not_contains` a text that is not
  empty.
- **Exits.** `yes`, `no` and `uncertain`. Without a link `yes` and `no` end the path well, and `uncertain`
  fails the run.
- **What is read.** Of a command, or a check by a command, only what it wrote to stdout. Of an input that
  is exactly the payload of a webhook, the payload without its marks. JSON may stand in one code
  fence, with nothing around it.
- **Texts** are compared without the spaces around them, and case counts. `true` and `false` are texts.
- **Numbers** are compared when `with` is a number. `80`, `80.0` and the text `"80"` are the same. Whole
  numbers are exact up to 64 bits.
- **`uncertain`** is every case in which there is nothing sound to compare, also for `is_not` and
  `not_contains`: the step that is read did not run, or its command has no exit code; the value is no
  JSON object, has no such field, or the field is null, a list or an object; it is not a number
  (`80%`, `1,200`), or a whole one over 64 bits; a decimal field is compared as a text (choose a
  number); a part of the value was hidden as a secret; or the value was cut because it is too long.
- **Running.** The runner answers it itself, so it has no session, asks for no permission, counts as no agent start
  and takes no place of `parallel`. A limit that stops new steps stops it too. Its output is its
  reason, such as `75 is not at least 80`, and a later step can read it. A resumed run keeps the answer.
- **In the app** its card and the details of a run show the comparison in words. In a dry run the
  person chooses the exit, because there is no real output to compare.

Design: `docs/superpowers/specs/2027-01-02-condition-step-design.md`.

### 19H.14 Ask for information steps

An `ask` stops and shows a person a form. The run waits, and later steps read the answers. Such a file
has `"version": 5`.

```json
"details": {
  "type": "ask",
  "message": "Which release is this? The plan: {{steps.plan.output}}",
  "fields": [
    { "name": "version", "label": "Version", "type": "text", "required": true },
    { "name": "testers", "label": "How many testers", "type": "number", "default": 3 },
    { "name": "channel", "type": "choice", "options": ["stable", "beta"], "required": true },
    { "name": "notes", "label": "Publish notes", "type": "yes_no", "default": "yes" }
  ]
}
```

- **Fields,** 1 to 20. `name` is like a step id and once in a form. `type` is `text`, `number`, `choice` or
  `yes_no`. Optional are `label` (shown in place of the name), `help` (a line under the field), `required`
  (not for `yes_no`) and `default`. A `choice` has 2 to 50 different `options`. All of it is fixed
  text: a placeholder there is an error, and only `message` takes them.
- **Exits.** `answered` and `declined`. Without a link `answered` ends the path well, and `declined` fails the run.
- **Answers.** A text has up to 32 KB and is kept without the spaces and line ends around it; one that is
  too long is refused, never cut. A number has the form that JSON allows, a whole one up to 64 bits; one with digits that
  would be lost is refused, never rounded. A tick is
  `"yes"` or `"no"`. Not filled is `""` for a text and `null` for a number and a choice.
- **Output:** one JSON object with every field in the order of the form, and empty after `declined`.
- **Reading.** `{{steps.details.answers.version}}` inserts one answer as plain text, like an input, because a
  person typed it. It is not expanded again. One that was not filled is empty. After `declined`, or when
  the step did not run, a note in brackets says so. `{{steps.details.output}}` inserts all of them, marked as
  data. A condition reads one with that output as `value` and the name as `field`; `null` is `uncertain`.
- **Waiting** is that of an approval (19H.6): no time limit, nothing held in memory, also after a restart.
  Answers are checked in the form and again before they are stored, against the copy of the workflow in the
  run. They are stored with the exit in one write, and refused if the step was answered or asked again
  since. In a loop each attempt asks anew. An interrupted run stores them and goes on after `resume`. The step
  is no agent start and takes no place of `parallel`.
- **Only a person answers,** under the rules of 19H.5 for an approval. No agent, tool, hook, trigger or HTTP
  route can, and neither YOLO nor `--yes` does. `approve` and `reject` of a form, and `answer` and `decline`
  of an approval, are refused and name the right command.
- **The form** is in the details of the step in the Workflow tab. `*` marks a required field. A choice has radio
  buttons, from six options on a menu. `Send` is off while an answer is missing or not valid; the reason stands
  under a field once it was left. Enter in a text is a new line and never sends. What is typed is kept for each
  run, step and attempt while the app is open, until the step is answered or the run ends; it is not stored before
  `Send`. If someone else answers meanwhile, the form says so, also when a loop asks again at once, and the text
  that was being typed keeps the keyboard until it is left. A line says that the answers are stored with the
  run and can go to the model. There is no field for a password.
- **Being told.** A form shows where an approval does, with "answer" in place of "approval": the session
  map, tab and window titles, and the notice, lists and messages of a job. The row of the session that started
  the run has the mark of a permission request while either waits.
- **In a terminal** `answer` asks field by field and stores after a yes. Answers given as `name=value` are not
  asked for.
- **In the editor** a new step has the required text field `answer` and no message, which is a warning. Another type
  for a field keeps what fits it. Deleting a field leaves what reads it, shown as problems. In a
  dry run the fields are listed and the person chooses the exit.

Design: `docs/superpowers/specs/2027-01-02-ask-step-design.md`.

## 20. Auto-Update Mechanism

`codemason_agent::updater` checks the GitHub releases of the repository and can
replace the running binary. `CURRENT_VERSION` is the version compiled into the
binary (`CARGO_PKG_VERSION`). Nothing checks at startup or on a schedule.

- `check_for_update()` reads
  `https://api.github.com/repos/<repo>/releases/latest` and returns
  `Ok(Some(ReleaseInfo))` (version, notes, the asset's download URL and its
  `sha256`, taken from the asset's `digest` of the form `sha256:<hex>`) when
  that release is newer than `CURRENT_VERSION` (`is_newer`), and `Ok(None)` when
  the running binary is up to date. A request that fails is an error: nothing is
  known about the latest version then.
- `release_asset_name(tag, os, arch)` is the name of the binary, as
  `.github/workflows/release.yml` gives it. Releases have one for Linux x86_64,
  macOS arm64 and Windows x86_64.
- `download_and_replace_verified(url, expected)` downloads the asset and replaces
  the executable in place; a restart picks the new binary up. The download is
  verified against a SHA-256 digest before anything is written or replaced
  (SEC-043): the digest from the release metadata, else `CODEMASON_UPDATE_SHA256`.
  It refuses the download when neither gives a valid SHA-256 hex digest. The
  folder of the binary must be writable; where a package manager installed it
  (`.deb`, `.rpm`), update with the package instead. On Windows the old program
  stays next to the new one as `cdmn.old` until the next update, because a
  program that runs cannot be deleted.

The slash commands (section 6.2) drive it: `/update` checks, prints the version,
the first 500 characters of the release notes and the install hint; `/update
install` downloads and replaces the binary; `/update help` prints the usage
table; any other word prints `[warn] Unknown subcommand` with the usage and
starts no check. The check and the download run asynchronously, and their
results arrive as event-bus notices. A check that fails says so and why, also in
`/doctor`. Where the release publishes no binary for the platform, the
manual-download message is shown instead.

---

## 21. Harness Enhancements

This section captures cross-cutting harness-layer behaviours that the
implementation exposes for operators and CI/CD pipelines.

### 21.1 Skill Catalog (`SkillCatalog`)

The agent does not load full skill bodies into the system prompt at session
start. Instead, `SkillRegistry::load()` first discovers skill metadata and
produces a compact `SkillCatalogEntry` for each skill via
`SkillRegistry::catalog()`. The catalog contains only the skill name,
description, trigger phrase, scope, and invocation flags; it is cheap to build
and keeps the startup context small. Full skill bodies (prompts, context
files, and tool lists) are loaded lazily when a skill is invoked.

### 21.2 Per-Run Cost Summary (`RunCostSummary`)

Every request of a turn goes through a `TurnMeter` (`codemason-agent/src/cost/meter.rs`): the
steps of the conversation, compactions, goal checks and security checks, each at the price of
the model that answered. A failed or cancelled request counts too, since it can be billed; one that
the provider refused does not. `Event::RequestCosted` is published when a request ends, and
`Event::RunCostSummary` when the turn does: input and output tokens, the known cost in USD, the
model of the turn, wall-clock duration, and the run id, state, number of requests and cached
tokens (`CostDetail`). The HTTP SSE stream sends both events. A turn that fails or is aborted is
stored but publishes no summary. The checks publish no `TokenUsage`, which stands for the size of
the context.

**Tokens.** Input is the whole prompt; cache reads and writes are parts of it. Output includes
thinking tokens.

**Price of a request.** `PriceBook` (`cost/price.rs`) takes the first source that has one:

1. the charge that the provider reports (OpenRouter, xAI). OpenRouter's is not used for a request
   on the user's own provider key, where it is only the fee;
2. the user's `prices`, an entry with a `provider` before one without;
3. the user's `provider.<id>.models.<model>.cost`. A project's config counts for neither;
4. the provider's live model list (OpenRouter, Hugging Face), if it was fetched in this process.
   Cache rates and tiers it lacks come from the catalog while both have the same base rates;
5. the models.dev catalog, from the last download or else from the binary, with corrections for
   Ollama Cloud (`assets/price-corrections.json`: DeepSeek peak prices from 12:00 to 18:00 UTC on
   weekdays, and models that models.dev lacks or has wrong). A correction applies only while
   models.dev shows the price it was written against.

Model ids must match exactly, except that dated DeepSeek variants on Ollama Cloud follow their
family. A price can have tiers by prompt size. Without a cache rate, cached tokens cost the input
rate. `generic_openai` has only sources 2 and 3.

**State.** A cost that is not known is never shown as $0:

| `CostState` | Meaning | Shown as |
| --- | --- | --- |
| `actual` | The provider reported every charge | `$0.0123` |
| `estimated` | Every request has a price, at least one from a price list | `~$0.0123` |
| `partial` | Some requests have no price | `at least $0.0123` |
| `unknown` | No price is known | `cost unknown` |
| `free` | The price list says that the model is free | `free` |
| `not_billed` | `ollama` or `openai_account`: no charge per token | tokens only |

**Daily refresh.** `cost/refresh.rs` downloads <https://models.dev/api.json> in the background
of the app and of `cdmn serve`, a day after the last success, and keeps the prices in
`price-catalog.json` in the user's config directory. Nothing waits for it. Limits: 5 s to connect,
60 s in total, 32 MB. After a failure the prices in use stay, one line goes to the log, and the
next attempt comes an hour later, or a day later after three failures in a row. The request says
nothing about the user, the project or the models. `price_refresh` (default `true`) and
`/cost refresh on|off` switch it; off means that models.dev is not contacted.
`scripts/update-price-snapshot.py` renews the prices in the binary.

**Storage** (schema version 37). `run_cost_summaries` has one row per turn, and `run_cost_parts` one
per provider, model and purpose of a turn, or of a manual `/compact`, which has no turn. The cost
is fixed when the turn is stored. Older rows count as estimated, as unknown if their cost
was 0, or as partial if version 36 stored a model without a price with them (`unpriced_model`,
which is only read now).

**Where it is shown.** The banner and the log line that end a turn, `/cost`, and `/stats` read the
same numbers. The banner adds the sub-agents that ended during the turn:
`~$0.0462 + sub-agents ~$0.1130`. `/cost` covers the stored session and the running turn, and has
the sub-agents on a line of their own. `cdmn session export-archive --include-cost` writes
`cost.json`, without the costs of sub-agents.

**Ollama Cloud account** (`cost/ollama_account.rs`). When the session itself used `ollama_cloud`,
`/cost` prints its report and asks `https://ollama.com` in the background, 5 s at most, for the
credit left and the total of the last 24 hours. The lines come as a message of their own; an
answer is used again for one minute. The key is that of the turns. Nothing is asked with another
base URL or without a key. On any failure one line says `Ollama account figures not available`.
`price_refresh` does not govern this.

### 21.3 Dry-Run Readiness Report

The `cdmn --dry-run` / `cdmn config check` flow builds a
`ReadinessReport` by loading and merging configuration, resolving provider/model
auth state, discovering skills via the skill catalog, enumerating visible tools,
and performing lightweight MCP connectivity checks — all without invoking the
LLM or executing any tool. The report is rendered as human-readable text by
default and as JSON when `--json` is supplied. See `QUICKSTART.md` for usage
examples.

### 21.4 Test Layout: One Test Binary per Crate

`cargo`'s default autotest discovery turns each top-level `tests/*.rs` file into
its own binary. At this workspace's scale that was ~948 integration binaries and
~948 link steps per full `cargo test`. Every crate (and the root `codemason`
package) therefore sets `autotests = false` and declares exactly one integration
target:

```toml
[package]
autotests = false

[[test]]
name = "all"
path = "tests/all.rs"
```

```rust
// crates/<crate>/tests/all.rs
#[path = "test_agent_memory_deep.rs"] mod test_agent_memory_deep;
#[path = "test_scheduled_engine.rs"] mod test_scheduled_engine;
// ... one `#[path]` line per former top-level test file
```

`#[path]` inclusion is what makes this a pure packaging change: it anchors
module resolution at the child file, so plain `mod support;`, nested
`#[path = "../src/<module>.rs"]` source re-imports, `include_str!("support/..")`
and inner attributes (`#![forbid(...)]`, `#![cfg(feature = ...)]`) all keep
working. Test names keep a `test_<file>::<fn>` shape, so one file is run with
the filter form `cargo test -p <crate> --test all test_foo::`. The workspace
compiles **one integration test target per crate plus one for the root package**
(`ls crates/*/tests/all.rs tests/all.rs`) instead of one per test file, and
[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) records the resulting test cost and the re-measured line
coverage.

Three consequences are part of the contract:

- **Merging binaries merges process state.** Each `tests/all.rs` defines a
  binary-wide, poison-tolerant `global_env_mutex()` / `global_env_lock()`, and
  every test that mutates or observes a process-global (cwd,
  `XDG_CONFIG_HOME`, `HOME`, `PATH`, a `static` registry) contends on it.
  `#[serial]` remains acceptable for globals that need no value control.
- **`crate::` in a `#[path]`-included source module resolves at the binary
  root**, not at the crate under test. Where a child includes `src/foo.rs` that
  refers to `crate::bar`, `tests/all.rs` re-exports `bar` (the shims at the top
  of `crates/codemason-agent/tests/all.rs` are the pattern) rather than duplicating
  the module.
- **Tests must not write into the repository.** Three write paths were made
  injectable so a test run leaves the working tree byte-identical: the research
  vault root is explicit `AppState::research_root` state (production passes
  `<working dir>/research`, tests pass `target/temp/codemason-server-research/`),
  `session::history::set_subagent_log_root` redirects diverted `wait_agents`
  batches, and `codemason_app_core::app::set_log_root_override` /
  `use_scratch_log_root_for_tests` redirect the GUI log-window spools. All three
  are `#[doc(hidden)]` `OnceLock` setters — production never calls them, so the
  shipped defaults (`<working dir>/log`, `<working dir>/research`) are unchanged.

The review, the measurement method and the per-crate rollout record live in
`docs/reports/testconsolidation-review.md`.

**One test scratch fixture.** `crates/codemason-gui/tests/support` exposes
`Scratch`, the single owner of a GUI test's throwaway directory. It wraps the
crate's `scratch_tempdir` (a `tempfile::TempDir` under `target/temp/`, never
outside the repository), hands the test its path through `Scratch::dir`, and
removes the directory on drop, so a test file keeps only its own layout and its
own assertions. Every instance gets a directory of its own, so two tests cannot
share one however either is named - the hazard the hand-rolled fixtures had,
because they built the path from a caller-supplied label. A test that needs its
own layout on top wraps the fixture rather than restating it: the spec-menu and
template-dialog files each hold one `support::Scratch` and add their specs or
`.codemason/templates` under it. The remaining `remove_dir_all` call sites in
the GUI tests predate the fixture and are not converted.

---

# Appendices

---

## Appendix B: Documentation

All documentation markdown files are located in `docs/` except for these root files:

| File | Purpose |
|------|---------|
| `README.md` | Project overview |
| `QUICKSTART.md` | Quick start guide |
| `SPEC.md` | This specification |
| `AGENTS.md` | Agent guidelines |
| `CHANGELOG.md` | Change log |
| `STATS.md` | Project statistics |

---

## Appendix C: Project Contact & Repository

- **Repository:** https://github.com/thawkins/codemason
- **License:** MIT
- **Author:** Tim Hawkins

---

## Research Configuration

The `/research create` synthesis prompt (in `crates/codemason-research/src/analysis.rs`)
honours several optional `codemason.json` keys under a top-level `research` object.
All are opt-in and default to the legacy behaviour, so existing
configurations continue to work unchanged.

The synthesis prompt builder also has few-shot exemplar and persona knobs
(`SynthesisPromptConfig.few_shot_examples`, `SynthesisPromptConfig.persona`),
but these are not `codemason.json` keys: `ResearchConfig` has no `few_shot` or
`analysis_persona` field, so such keys are ignored.

### `research.models.*` (string, optional)

Per-phase model overrides, carried on every run's configuration. A per-run
flag for the same phase (`--research-model`, `--compression-model`,
`--final-report-model`) wins. Values are `provider:model` (or
`provider/model`); an unset phase uses the session's active model. The planner
and concept extraction are not covered by these keys.

- `research_model` — the sub-topic research loop (iterative and supervisor
  researchers).
- `compression_model` — compressing each researcher's findings; unset, the
  `research_model` engine compresses.
- `final_report_model` — the final report synthesis.

- `summarization_model` — the per-page webpage summariser (R-47); a per-run
  `--summarization-model` wins.

### `research.supervisor.max_concurrent_research_units` (integer, default 5)

Maximum number of researcher agents that may run concurrently in `supervisor`
and `competitive` modes (FR-012). A per-run `--max-concurrent-research-units`
wins over this value.

### `research.evaluate.enabled` (boolean, default `false`)

Appends a deterministic quality scorecard to every run's `RESEARCH.md`
(FR-015). A per-run `--evaluate` (slash, GUI, CLI or HTTP) turns it on for one
run.

### `research.clarify` (boolean, optional)

Ask one clarifying question before searching an ambiguous topic (R-47). Unset
leaves it off; a per-run `--clarify` or `--no-clarify` wins.

### `research.limits.*` (numbers, optional)

A run's tuning knobs (R-47), each unset by default so the built-in default
applies; the per-run flag of the same name wins over each. `cdmn research
create -h` lists only the common flags, and `--help` lists these too.

| Key | Flag | Built-in default |
|-----|------|------------------|
| `fetch_concurrency` | `--fetch-concurrency` | 10 |
| `local_concurrency` | `--local-concurrently` | 8 |
| `fetch_timeout_secs` | `--fetch-timeout-secs` | 30 |
| `web_phase_timeout_secs` | `--web-time` / `--web-phase-timeout-secs` | 180 (`0` = no limit) |
| `local_phase_timeout_secs` | `--local-phase-timeout-secs` | none |
| `search_max_retries` | `--search-max-retries` | 2 |
| `search_retry_base_delay_ms` | `--search-retry-base-delay-ms` | 200 |
| `max_search_calls` | `--max-search-calls` | none |
| `max_web_results` | `--max-web-results` | 6 / 9 / 15 from `--depth`; no cap on the main search of a report |
| `max_local_sources` | `--max-local-sources` | 5 / 10 / 20 from `--depth` |
| `max_synthesis_sources` | `--max-synthesis-sources` | none |

A configured `0` for `max_local_sources` or `max_synthesis_sources` reads as
unset, so the built-in default applies.

### Other `research.*` keys

- `open_access_recovery` (boolean), `contact_email` (string) and
  `oa_min_full_text_chars` (integer, default 1000) — open-access recovery.
- `exclude_academic_engines` (boolean) — recorded only: scholarly engines are
  already excluded unless a run passes `--papers`.
- `max_concepts` (default 5), `max_findings` (default 20), `max_queries`
  (default 20) — report and query caps; `0` means unbounded.

### How layers combine

A project `codemason.json` is merged over the global one, key by key:

- `open_access_recovery`, `exclude_academic_engines` and `evaluate.enabled`
  are OR-ed: once on in any layer, they stay on.
- `max_concepts`, `max_findings`, `max_queries` and `oa_min_full_text_chars`
  take the higher layer's value when it differs from the built-in default.
- `contact_email`, `clarify`, each `models.*` key and each `limits.*` key take
  the higher layer's value when it sets one; an unset key keeps the lower
  layer's.
- `supervisor` is replaced as a whole when the higher layer's differs from the
  default.

A per-run flag then wins over the merged value.

### Example stanza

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

### Implementation status

The prompt-builder knobs (`SynthesisPromptConfig.few_shot_examples`,
`SynthesisPromptConfig.persona`) and the `LlmAnalysisEngine::with_persona`
builder are implemented in `crates/codemason-research/src/analysis.rs`. Model
overrides, supervisor concurrency, and evaluation are propagated from
`ResearchRunRequest` through `build_session_config` in
`crates/codemason-research/src/run_request.rs` to the engine phases. The
`codemason.json` `research.*` keys are read via `Config::merge` in
`crates/codemason-config/src/config.rs` and propagated through
`build_session_config` so CLI/GUI defaults match the config file. Callers can
still override per run with the corresponding flags.
