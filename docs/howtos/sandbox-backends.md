# How-To: Switchable Execution Backends and Sandboxing

codemason can run a session's tool invocations in one of five **execution
backends**: on the host (`local`, the default), inside a container sandbox
(`docker` or `podman`), in a pod on a Kubernetes cluster (`kubernetes`), or against
a second codemason server reached over its REST+SSE API (`remote`). Selecting a backend changes *where* a tool runs - it
never changes the agent loop, the LLM providers, the tool registry, the
permission system, or the event bus (spec `openhands` FR-001, assumption A1).

This guide covers five things:

- The `/backend` GUI command that lists, inspects, and switches the active backend.
- How the switchable backend subsystem works end to end - the trait, resolution,
  the registry, the per-session override, and the "never fall back to host" rule.
- The configuration that declares backends.
- A complete worked example: building an image, storing a credential, and running
  a session inside a Podman (or Docker) sandbox.
- The Kubernetes backend: setup, permissions, cleanup, `/sandboxes` and limits
  ([section 6](#6-the-kubernetes-backend)).

> **Scope.** This guide covers backend selection and sandboxing. For the static
> permission pipeline and the 7-layer bash model see
> [`permissions.md`](permissions.md). For the config key reference see
> [`config.md`](config.md) section 7.34. For the `/backend` command quick
> reference see [`slashcommands/backend.md`](slashcommands/backend.md). For the
> requirements see `specs/openhands/SPEC.md` FR-001 through FR-037.

---

## Table of Contents

- [1. Concepts](#1-concepts)
- [2. The `/backend` Command](#2-the-backend-command)
  - [2.1 Syntax](#21-syntax)
  - [2.2 The switcher panel](#22-the-switcher-panel)
  - [2.3 Health states](#23-health-states)
  - [2.4 Persistence](#24-persistence)
  - [2.5 Output](#25-output)
- [3. How the Switchable Backend Works](#3-how-the-switchable-backend-works)
  - [3.1 The `ExecutionBackend` trait](#31-the-executionbackend-trait)
  - [3.2 Resolution on every dispatch](#32-resolution-on-every-dispatch)
  - [3.3 The backend registry](#33-the-backend-registry)
  - [3.4 The per-session override](#34-the-per-session-override)
  - [3.5 The container backend](#35-the-container-backend)
  - [3.6 The remote backend](#36-the-remote-backend)
  - [3.7 Credential injection](#37-credential-injection)
  - [3.8 No fallback to host](#38-no-fallback-to-host)
- [4. Configuration Reference](#4-configuration-reference)
- [5. Worked Example: a Docker/Podman Sandbox](#5-worked-example-a-dockerpodman-sandbox)
- [6. The Kubernetes Backend](#6-the-kubernetes-backend)
  - [6.1 What to know first](#61-what-to-know-first)
  - [6.2 Configuration](#62-configuration)
  - [6.3 Permissions in the namespace](#63-permissions-in-the-namespace)
  - [6.4 Running tools](#64-running-tools)
  - [6.5 Cleanup](#65-cleanup)
  - [6.6 The `/sandboxes` command](#66-the-sandboxes-command)
  - [6.7 Proxies](#67-proxies)
  - [6.8 Known limits](#68-known-limits)
- [7. Troubleshooting](#7-troubleshooting)
- [8. See Also](#8-see-also)

---

## 1. Concepts

| Term | Meaning |
| ---- | ------- |
| **Execution backend** | The layer that decides where one tool call executes. Selected by the `execution_backend` config key plus optional `backends` entries. |
| **Kind** | One of `local`, `docker`, `podman`, `remote`, `kubernetes` (`ExecutionBackendKind`, `crates/codemason-config/src/config.rs`). |
| **Descriptor** | A `BackendConfig` entry: a stable `id`, a display `name`, a `kind`, kind-specific connection fields (`image`, `workspace`, `url`, `api_key`, `kubernetes`), and a list of credential *names*. |
| **Registry entry** | The read model over a descriptor: id, name, kind, a secret-free `ConnectionDescriptor`, and a health state (FR-004). |
| **Sandbox** | The long-lived container a `docker`/`podman` backend provisions for a session and dispatches every tool call into. |

The important invariants (FR-001, FR-002, FR-037): backend selection is confined to
the *tool-execution leaf*. The 7-layer bash validator, the file-path containment
guard, the permission system, and the always-allowed codeindex hardwiring all run
**before** any backend dispatch and are unchanged by the choice.

---

## 2. The `/backend` Command

`/backend` is the GUI surface for the execution backend (FR-008). It is
implemented in `crates/codemason-app-core/src/app/slash.rs`
(`handle_backend_command`, dispatch arm `"backend"`) and
`crates/codemason-app-core/src/app/backend_panel.rs`. It is GUI-only - there is no
`codemason backend` CLI subcommand.

### 2.1 Syntax

```text
/backend                 # open the switcher panel
/backend show            # alias of /backend
/backend list            # alias of /backend
/backend local           # switch to the local host backend
/backend docker          # switch to a Docker sandbox backend
/backend podman          # switch to a Podman sandbox backend
/backend kubernetes      # switch to a Kubernetes backend
/backend remote          # switch to a remote backend
/backend <id>            # switch to a backend by its registered id
/backend help            # usage help
```

| Form | Description |
| ---- | ----------- |
| `/backend` | Open the switcher panel: the active backend and every registered backend's health. |
| `/backend show` / `/backend list` | Alias of `/backend`. |
| `/backend <kind>` | Switch directly to a backend *kind* (`local`, `docker`, `podman`, `remote`, `kubernetes`). Keeps the active entry when it is of that kind, else takes the first `backends` entry of the kind. |
| `/backend <id>` | Switch directly to a backend by its registered *id* (a `backends` entry, or an inline `execution_backend` descriptor). |
| `/backend help` | Print the usage table. Read-only; changes no state. |

The selector is matched case-insensitively against a row's `id` **or** its
`kind` (`switch_backend_by_selector`, `backend_panel.rs`).

### 2.2 The switcher panel

With no argument the command opens a **modal switcher panel** titled
`Backend - active: <kind>`. Each row carries the backend's `id`, kind,
health, and a secret-free connection summary; the active row carries an
`[active]` marker.

| Key | Action |
| --- | ------ |
| `Up` / `Down` | Move the block cursor between rows. |
| `Enter` | Switch the active backend to the highlighted row. |
| `S` | Open the Sandboxes dialog. |
| `Esc` | Close the panel. |

While the panel is open it owns the keyboard and the message input field stays
locked. A row whose health is not `ok` is dimmed and **cannot** be selected: the
switch is refused and the active backend is left unchanged, so the switcher can
never leave the session on a backend that cannot run a tool. The rows are a
snapshot taken when the panel opens (`BackendPanelState::build`); the panel does
not re-probe health on each frame.

### 2.3 Health states

Health is computed from the config and the host, with a live probe only for
`remote` entries (`initial_health` / `refresh_health` in
`crates/codemason-agent/src/backend/registry.rs`).

| Kind | `ok` when | `unavailable` when |
| ---- | --------- | ------------------ |
| `local` | always - the host is always available (FR-019) | never |
| `docker` / `podman` | the runtime binary resolves on `PATH` (FR-026) | the binary is missing (the detail names it) |
| `remote` | a base URL and a bearer key are configured (FR-030) | either is absent; a live `GET /health` probe refines the state (no key is sent) |
| `kubernetes` | an image, a context and a namespace are set, and the kubeconfig can be read and has the context | one of these is missing (the detail names it). The cluster is not asked: the Sandboxes dialog tests the connection |

### 2.4 Persistence

A successful switch writes `execution_backend` into the user-global
config (or the explicit `--config <file>` in that mode; `persist_active_backend`
/ `backend_config_path`) using an atomic temp-file-then-rename update. It is
never written to a project-local `.codemason/codemason.json`: a project file may
not set `execution_backend` or `backends`, since repository content could
otherwise point a stored credential at its own server or downgrade the sandbox.
To give one project its own backend, set it in that project's properties in the
sessions sidebar or with `/project backend <kind|id>`, which are stored in your own database. The per-turn config cache is then invalidated, so
the change takes effect on the **next** turn. After a switch the status bar shows
`Backend:<kind>` in cyan, or the entry's id for a session with its own backend.

The value written is the **kind label** when that alone selects the chosen entry:
it resolves to the first `backends` entry of the kind. For any other entry it is
the entry's **id** (`"sandbox"`, or `{"id": "docker"}` when the id is itself a
kind label). An entry that no value can select, because it has no `id` of its
own, is refused.

A session of a project with its own backend stores the backend itself
(`sessions.execution_backend`), by the entry's id, so it can use any entry whatever the global one is. If that entry is
later removed from `backends`, the session's turns fail with a message naming it:
they do not move to the global backend, which may be the host. Restore the entry
or choose another with `/backend`.

A descriptor-free switch such as `/backend docker` writes the bare label. To carry an image, workspace, URL, or
key, declare a full descriptor in the `backends` array (or as an inline
`execution_backend` object) and select it with `/backend <id>`.

### 2.5 Output

- A switch appends a `From: /backend` message bubble and sets the status to
  `backend: <kind>`.
- A refusal appends a `[warn]` message explaining why and sets the status to
  `backend: unavailable` / `backend: unknown`.
- An unregistered id is refused with a pointer to `/backend`.
- No permission prompt is raised and no LLM call is made.

---

## 3. How the Switchable Backend Works

All of the machinery lives in `crates/codemason-agent/src/backend/`.

| File | Responsibility |
| ---- | -------------- |
| `mod.rs` | The `ExecutionBackend` trait, `BackendError`, the adapters, and resolution/caching helpers. |
| `registry.rs` | The durable backend registry (FR-004) and remote registration (FR-030). |
| `detection.rs` | Container-runtime detection on `PATH`, with `podman` as the default (FR-026). |
| `container.rs` | The `docker`/`podman` sandbox backend (FR-020, FR-031, FR-035). |
| `remote.rs` | The remote REST+SSE backend (FR-021, FR-034). |
| `sandbox.rs` | The tool scripts that the container and Kubernetes backends share. |
| `kubernetes/` | The Kubernetes backend. |
| `hosted/` | Listing and cleanup of sandboxes on other systems. |
| `secrets.rs` | Spawn-time credential resolution and injection (FR-010). |

### 3.1 The `ExecutionBackend` trait

```rust
pub trait ExecutionBackend: Send + Sync {
    fn kind(&self) -> ExecutionBackendKind;
    async fn execute_tool(&self, call: BackendToolCall<'_>) -> anyhow::Result<ToolOutput>;
}
```

`BackendToolCall` carries the `Tool` handle, its JSON input, and the
`ToolContext` (working directory, config, storage). Five implementations ship:

- `LocalBackend` - runs the tool on the host, exactly as before.
- `ContainerBackend` - provisions a container and dispatches into it.
- `RemoteBackend` - relays the turn to a second server.
- `KubernetesBackend` - starts a pod and dispatches into it.
- `PendingBackend` - a placeholder that fails every call, so a non-local kind
  with no adapter fails rather than silently running on the host (FR-031).

### 3.2 Resolution on every dispatch

Each tool dispatch resolves the backend from the session's live config
(`dispatch_tool_leaf` in `crates/codemason-agent/src/session/processor.rs` calls
`resolve_backend_with_secrets`):

```rust
pub fn resolve_backend_with_secrets(
    config: &Config,
    working_dir: &std::path::Path,
    storage: Option<Arc<crate::storage::Storage>>,
) -> Arc<dyn ExecutionBackend>
```

- `local` -> `local_backend()`.
- `docker` / `podman` -> a `ContainerBackend` built from the effective descriptor,
  wired to the encrypted credential store.
- `remote` -> a `RemoteBackend`.
- `kubernetes` -> a `KubernetesBackend`, wired to the credential store and the session
  database.
- An absent or unknown `execution_backend` key resolves to **`local`**
  (`Config::effective_execution_backend`, FR-019). A value that is neither a kind
  nor the id of a `backends` entry is reported at startup and in the `/backend`
  panel (`Config::unknown_execution_backend_warning`).

Resolved backends are cached per `(kind, descriptor, working dir, credential set)`
so a session reuses one instance.

### 3.3 The backend registry

`BackendRegistry::from_config` builds the read model from the config
(FR-004):

1. The built-in `local` entry, id `local`, display name `Local (host)`, always
   present and healthy (FR-019).
2. One entry per `backends` descriptor, deduplicated by id.
3. The entry the `execution_backend` key resolves to (so an inline descriptor is
   visible).
4. A synthesised entry for a bare kind label with no matching descriptor (for
   example `execution_backend: "podman"`), so the active backend is always visible.

Each entry exposes a `ConnectionDescriptor` that carries credential **names** and
presence flags only - never a value (FR-010, FR-035). For a container the summary
is of the form
`podman container=<name> image=<img> workspace=/projects volume=<vol>`.

### 3.4 The per-session override

A scheduled job of the config (spec `openhands` T-016, FR-033) can name the backend its agent works
in, regardless of the ambient config. This is done with a
process-global map in `crates/codemason-agent/src/scheduled/backend.rs`:

```rust
pub fn register_session_backend(session_id: &str, descriptor: BackendConfig);
pub fn clear_session_backend(session_id: &str);
pub fn session_backend_override(session_id: &str) -> Option<BackendConfig>;
pub fn apply_session_backend_override(config: &Arc<Config>, session_id: &str) -> Arc<Config>;
```

`apply_session_backend_override` is applied once per turn in
`crates/codemason-agent/src/session/loop_steps.rs` (before hooks are parsed), so the
whole turn - and every tool dispatch of the run's agent in it - uses the job's
backend. A run with no override returns the shared `Arc` unchanged, so the common
path stays allocation-free; a run with an override gets a modified clone whose
`execution_backend` names the selected descriptor. A relay failure therefore never
silently re-runs the turn on the host (FR-031). A job's `backend` is a kind or the
id of a `backends` entry, as for `execution_backend`; a value that names nothing
usable ends the run as an error instead of running it on the host.

The override covers the session of the run. For everything below it:

- In a container the agent of the run cannot start sub-agents itself, since the backend
  refuses that tool (3.5). They can be started on its session from outside, by the app
  or the HTTP API.
- The backend is stored with that session, and every sub-agent, teammate, forked skill
  or workflow below it inherits it, also one that outlives the run. If a stored sandbox
  is no sandbox any more, their turns fail instead of running on the host. Below a
  `local` job they run on the host, whatever `execution_backend` or the project names.
  Once that session is deleted, nothing can be started below it.
- A turn of an external ACP agent is relayed to a program on the host before any
  backend is looked at. A run with such an agent and a backend other than `local`
  therefore ends as an error before it starts, and such a sub-agent is refused.

### 3.5 The container backend

`ContainerBackend` (`container.rs`) answers the "where" half of a tool
invocation:

- **Provisioning (FR-009, FR-020).** On the first dispatch it starts **one
  long-lived container** for the session:

  ```text
  <runtime> run -d --name codemason-sandbox-<hash> \
             -v codemason-sandbox-vol-<hash>:/projects -w /projects \
             -e NAME=VALUE ... \
             <image> sleep infinity
  ```

  The image must provide a minimal POSIX shell userland (`sh`, `sed`, `Grep`,
  `find`, `base64`, and `setsid`, which runs a `Bash` command in its own
  process group so its timeout kills the whole command inside the sandbox -
  killing the host-side `exec` client alone would leave it running); the
  container command is `sleep infinity`, so the sandbox
  stays up for the whole session and each tool call is one cheap `exec`. The
  container is created before the first tool call, so the project is made
  available to it before any dispatch (FR-009). A default image is required - if
  the descriptor names none, provisioning fails.

- **Workspace isolation (FR-020, FR-035).** The workspace is a
  **container-named volume** (`codemason-sandbox-vol-<hash>`), never a host bind
  mount. A tool inside the container cannot read or write a host path - it is the
  strongest form of "shall not expose the host working directory". The container
  and volume names are derived deterministically from `(runtime, id, image,
  workspace, credential names, host working dir)`, so a restarted process reuses
  the same sandbox instead of leaking a new one, while a changed credential set
  gets a freshly-provisioned container (FR-010, FR-023).

- **Dispatch.** Only the shell and file/search tools are served:
  - `Bash` - validated by the **7-layer host validator**
    (`codemason_tools_core::bash::validate_shell_command`) before it is executed, so
    the sandbox can never be used to bypass the security model (FR-002, FR-037);
    it then runs as `exec <name> sh -lc '<command>'` with the workspace as the
    working directory.
  - `read`, `Write`, `create`, `append_file`, `rm`, `mkdir`, `list`, `Glob`,
    `Grep` - translated to a sandbox `exec` script (content is transported
    base64-encoded so it cannot be mangled by quoting) and confined to the
    workspace mount point.
  - **Every other tool is refused** - the container backend has no adapter for it
    and never falls back to host execution (FR-031). This means that while a
    container backend is active, tools outside that subset (for example
    `webfetch`, `codeindex_*`, `mf_*`) are refused for the turn rather than routed.
    The one exception is `AskUserQuestion`: it only shows you a question, so
    codemason handles it itself on every backend.

- **What the model is told.** The system prompt names the sandbox's folder instead of
  your project folder, says that it starts empty, and leaves out the list of project
  files and the git status. The rules in `AGENTS.md` and the README stay in. `/prompt`
  and the Context panel describe the prompt of the current session, so they follow the
  session's own backend. If that backend is no longer usable, `/prompt` says so. While
  no session is open, such as after one could not be created or loaded, the panel uses
  the backend of the project.

- **The `workspace` field.** A `BackendConfig.workspace` that is an **absolute
  path** overrides the container-side mount point; a relative value such as `"."`
  keeps the default `/projects`.

### 3.6 The remote backend

`RemoteBackend` (`remote.rs`) points at a second codemason server (usually on
another host) and runs the session **against that server**. It does not execute
tools locally; it relays the whole turn over REST+SSE and mirrors that server's
event stream into the local event bus (FR-021):

```text
POST <url>/sessions                          { "directory": "<dir>" }  -> { "id": ... }
POST <url>/sessions/<id>/messages           { "content": "<prompt>" } -> text/event-stream
POST <url>/sessions/<id>/permission/<req_id> { "decision": "allow" | "always" | "deny" }
```

The `send_message` route both starts the turn and streams its events, so one
request drives the whole turn (`relay_turn`). Frames are decoded into
`RemoteUpdate`s and re-published onto the **local** bus under the local session id
(`crates/codemason-agent/src/session/remote_dispatch.rs`), so the GUI renders a
remote turn exactly like a local one. The remote session is cached per local
session id, so a follow-up message reuses the same remote session.

Unreachability (FR-034):

- A server that cannot be reached before the turn starts is a provisioning
  failure (`RemoteErrorKind::Unreachable`) and fails the turn with no local
  execution (FR-031).
- A stream that drops **part-way through** a turn is `RemoteErrorKind::Protocol`
  and likewise never re-runs the turn's tools locally (FR-034).
- The relay is bounded by `TURN_TIMEOUT` (15 minutes) and polls a cancellation
  flag, so an unresponsive server cannot hang the session.

A `remote` descriptor with no `url` fails at provisioning rather than falling back
to host execution (`validate_remote_backend`).

### 3.7 Credential injection

A `docker`/`podman`/`remote`/`kubernetes` descriptor may list `credentials` - **names**,
never values. At spawn time the backend resolves each name from the encrypted
credential store (the same `provider_auth` table the `codemason auth` command writes
to) and injects it (FR-010):

```rust
pub fn resolve_descriptor_secrets(
    descriptor: &BackendConfig,
    resolver: &dyn SecretResolver,
) -> anyhow::Result<Vec<ResolvedSecret>>;

pub fn container_env_args(secrets: &[ResolvedSecret]) -> Vec<String>; // ["-e", "NAME=VALUE", ...]
```

- Values are injected as container environment variables (`-e NAME=VALUE`, on
  Kubernetes from a secret that belongs to the pod), never
  written into the image, the workspace, or `codemason.json` (FR-035).
- A name the store does not hold is a **hard provisioning failure** - the sandbox
  is never started with a required credential silently missing.
- Every resolved value is registered with the shared redaction registry, so any
  later rendering (a log line, a `/config` dump, an error echoed back by the
  runtime) masks it.
- A running container is reused only if it already carries every credential the
  descriptor names; a changed credential set re-provisions the container with a
  fresh environment while re-mounting the same named volume, so the
  conversation's files survive (FR-023) and secret rotation takes effect at the
  next spawn.

### 3.8 No fallback to host

The single rule that ties the subsystem together (FR-031): if a non-local backend
fails to provision, the turn fails with a `BackendError` whose
`BackendErrorKind` is `Provision` (or `Protocol` for a mid-turn remote drop). The
provisioning error is **sticky** - it is replayed on every subsequent dispatch in
that session, on Kubernetes for 60 seconds - and the tool is **never** run on the host
instead. The error text always names the backend and states plainly "the tool was not
executed on the host".

This rule is about the tools the agent calls. A command that **you** type with a leading
`!`, such as `! git status`, always runs on your own computer, whatever backend the
session uses. It does not see the files in the sandbox. To run a command in the sandbox,
ask the agent to run it.

---

## 4. Configuration Reference

Two keys drive backend selection (see `config.md` section 7.34 for the full field
table).

```jsonc
{
  // Terse form: select a kind by label.
  "execution_backend": "podman",

  // Registry form: declare backends and select one by id (or by kind label).
  "backends": [
    { "id": "sandbox", "name": "Podman sandbox", "kind": "podman",
      "image": "ghcr.io/yourorg/codemason-sandbox:latest", "workspace": "/projects",
      "credentials": ["EXAMPLE_API_KEY"] },
    { "id": "build-farm", "name": "Remote build host", "kind": "remote",
      "url": "http://10.0.0.5:9100", "api_key": "sk-codemason-remote" }
  ]
}
```

`execution_backend` accepts either a bare label (`local`, `docker`, `podman`,
`remote`, `kubernetes`) or an inline descriptor object (`{ "id", "kind", "image", "workspace" }`).
An object that names a registered `id` (with no `kind`) resolves its kind from the
matching `backends` entry. An absent or unknown value resolves safely to `local`
(FR-019).

`BackendConfig` fields:

| Field | Type | Default | Description |
| ----- | ---- | ------- | ----------- |
| `id` | `String` | `""` | Stable identifier used to select this backend. |
| `name` | `Option<String>` | `None` | Human-readable display name; defaults to `id`. |
| `kind` | `String` | `""` | Backend kind: `local`, `docker`, `podman`, `remote`, or `kubernetes`. |
| `image` | `Option<String>` | `None` | Container image reference (required for `docker`/`podman`/`kubernetes`). |
| `workspace` | `Option<String>` | `None` | Container-side workspace mount point. An absolute path overrides the default `/projects`; a relative value such as `"."` keeps the default. |
| `url` | `Option<String>` | `None` | Base URL of a remote server (`remote` kind). |
| `api_key` | `Option<String>` | `None` | Bearer key for a remote server (`remote` kind). Redacted in diagnostics. A literal `api_key` takes precedence over a named credential. |
| `credentials` | `Vec<String>` | `[]` | Names of encrypted-store credentials resolved at spawn time and injected as container environment variables (FR-010). |
| `kubernetes` | `Option<object>` | `None` | Where and how a `kubernetes` backend runs (see [6.2](#62-configuration)). |

`podman` is the default container runtime when none is specified (FR-026).

---

## 5. Worked Example: a Docker/Podman Sandbox

This walks through running a session inside a Podman sandbox, end to end. Docker
works identically - substitute `docker` for `podman` and `"kind": "docker"`.

### Step 1 - Confirm a runtime is present (FR-026)

```bash
podman --version          # or: docker --version
```

codemason probes `PATH` for the runtime binary (it never spawns the runtime just to
check). If `podman` is missing, the `/backend` row for a Podman backend reads
`unavailable` and cannot be selected. Install `podman` (or `docker`) or stay on
`local`.

> Estimated time: 2 minutes if Podman is already installed, 5-10 minutes to
> install it fresh.

### Step 2 - Build a sandbox image

The image must provide a minimal POSIX shell userland. A small Debian-slim base
is enough (`coreutils` supplies `base64`, `findutils` supplies `find`,
`util-linux` supplies `setsid`):

`Dockerfile`:

```dockerfile
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      coreutils findutils grep sed ca-certificates \
 && rm -rf /var/lib/apt/lists/*
# The backend starts the container as `sleep infinity`, so no ENTRYPOINT/CMD
# is required; anything that keeps PID 1 alive works.
```

Build it with the runtime that will back the sandbox:

```bash
podman build -t codemason-sandbox:latest -f Dockerfile .
```

(The backend starts the container with `sleep infinity`, so the image does not
need a long-running entrypoint.)

### Step 3 - Store the credential the sandbox needs

A descriptor's `credentials` list names entries in the encrypted credential store
- the same `provider_auth` table the `codemason auth` command writes to. Store the
value under the name the descriptor will list (never put the value in
`codemason.json`):

```bash
codemason auth EXAMPLE_API_KEY sk-example-0123456789
```

The value is stored encrypted and resolved by name **at spawn time**, then
injected as the container environment variable `EXAMPLE_API_KEY`.

### Step 4 - Declare the backend

Add the descriptor and select it. In the user-global
`~/.config/codemason/codemason.json` (a project-local `.codemason/codemason.json`
may not set `execution_backend` or `backends`):

```jsonc
{
  "execution_backend": "sandbox",
  "backends": [
    {
      "id": "sandbox",
      "name": "Podman sandbox",
      "kind": "podman",
      "image": "codemason-sandbox:latest",
      "workspace": "/projects",
      "credentials": ["EXAMPLE_API_KEY"]
    }
  ]
}
```

Notes:

- `workspace` is the **container-side** mount point. `"/projects"` is the default;
  a relative value such as `"."` also keeps the default.
- `credentials` carries **names only** - `EXAMPLE_API_KEY` here, matching the
  `codemason auth EXAMPLE_API_KEY ...` above.
- Omit `execution_backend` (or set it to `"local"`) to keep host execution.

### Step 5 - Activate the backend

Start the GUI and check the switcher:

```text
/backend
```

The panel lists `local` (active) and `sandbox` (kind `podman`, health `ok`). Move
with `Up`/`Down` and press `Enter` on `sandbox` - or select it in one step:

```text
/backend sandbox
```

Either way, codemason persists `execution_backend: "podman"` to the config file (the
kind is enough while `sandbox` is the first Podman entry; otherwise it saves the id)
and the status bar now shows `Backend:podman`. The change applies to the **next** turn.

### Step 6 - Run a turn and observe the sandbox

Ask the agent to inspect the workspace:

```text
List the files in the workspace with `Bash: ls -la`.
```

What happens on the first tool call:

1. codemason provisions the sandbox container:
   `<runtime> run -d --name codemason-sandbox-<hash> -v codemason-sandbox-vol-<hash>:/projects -w /projects -e EXAMPLE_API_KEY=<value> codemason-sandbox:latest sleep infinity`.
2. The `ls -la` command is validated by the **7-layer bash validator** on the host
   as usual, then executed inside the container as `exec <name> sh -lc 'ls -la'`.

You will see that `/projects` starts **empty** - the host working directory is not
mounted. A `read` or `ls` of a host path inside the sandbox finds nothing, and a
file you create inside the sandbox does **not** appear on the host. That is
FR-020/FR-035 working as designed.

> If the model tries a tool outside the sandbox subset (for example `webfetch` or
> `codeindex_search`), it is refused for that turn - the container backend has no
> adapter for it and will not run it on the host (FR-031).

### Step 7 - Fail-without-fallback (prove FR-031)

Point the descriptor at an image that does not exist:

```jsonc
"image": "codemason-sandbox:nonexistent"
```

The next tool call fails with a `Provision` error naming the image and stating the
tool was not executed on the host. Fixing the image and re-running the turn
provisions cleanly; the same named volume is re-mounted, so any files the
conversation created earlier are still there.

### Step 8 - Rotate a credential

Change the stored value:

```bash
codemason auth EXAMPLE_API_KEY sk-example-rotated
```

Because the credential set is part of the sandbox's deterministic identity, the
next spawn **replaces** the container with a fresh environment carrying the new
value while re-mounting the same volume (FR-010, FR-023).

### Step 9 - Return to the host and clean up

```text
/backend local
```

The status bar returns to `Backend:local`. To reclaim disk used by the sandbox:

```bash
podman rm -f $(podman ps -a --filter name=codemason-sandbox --format '{{.Names}}')
podman volume rm $(podman volume ls --filter name=codemason-sandbox --format '{{.Name}}')
```

---

## 6. The Kubernetes Backend

The `kubernetes` kind gives each session its own container on a cluster you name: a
pod, a volume for the files, and a secret for the credentials. The design is in
[`k8sspec.md`](../k8sspec.md).

### 6.1 What to know first

- **Only the tools run in the container.** The agent, the model calls and your model
  keys stay on your computer.
- **The workspace starts empty.** Your project is not copied into it. Clone what you
  need in the session, and push or copy out what you want to keep.
- **A deleted session's files are deleted too**, 7 days later unless you set another
  time (see [6.5](#65-cleanup)).
- **Anyone who can read secrets, start pods or run commands in pods of the namespace can
  read the credentials you put there.** The last two also reach the workspace files. Use
  a namespace per user or team.
- **Put secrets in the entry's `credentials`, not in commands.** A command is part of the
  address of its request, so an audit log of the cluster or the access log of a gateway
  can hold it.
- Sub-agents and teammates share the container of their top-level session. Two
  sessions never share one.
- Network access from the container is whatever the namespace allows.

### 6.2 Configuration

In the user-global `~/.config/codemason/codemason.json`:

```jsonc
{
  "execution_backend": "dev-cluster",
  "backends": [
    {
      "id": "dev-cluster",
      "name": "Dev cluster",
      "kind": "kubernetes",
      "image": "docker.io/library/debian:stable",
      "credentials": ["GITHUB_TOKEN"],
      "kubernetes": {
        "context": "dev",
        "namespace": "codemason",
        "idle_timeout_minutes": 60,
        "keep_workspace_days": 7
      }
    }
  ]
}
```

`image`, `context` and `namespace` are required, and the namespace must exist.
codemason never uses `kubectl`'s current context, so `kubectl config use-context` does
not move your sandboxes. [`config.md`](config.md) section 7.34 lists every key of the
`kubernetes` block.

The image needs `sh`, `sed`, `grep`, `find`, `base64`, `setsid`, `date` and `sleep`,
and must work as user 1000: the pod meets the `restricted` Pod Security Standard.
`debian:stable` has all of them. Store each credential first, for example with
`cdmn auth GITHUB_TOKEN <value>`; it becomes an environment variable in the
container. A changed value reaches the sandbox when its container next starts, and the
files are kept.

### 6.3 Permissions in the namespace

Your account needs this Role, bound in the namespace:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: { name: codemason, namespace: codemason }
rules:
  - { apiGroups: [""], resources: [pods], verbs: [get, list, create, delete] }
  - { apiGroups: [""], resources: [pods/exec], verbs: [get, create] }
  - { apiGroups: [""], resources: [persistentvolumeclaims], verbs: [get, list, create, patch, delete] }
  - { apiGroups: [""], resources: [secrets], verbs: [get, create] }
  - { apiGroups: [""], resources: [events], verbs: [list] }
```

`events` is only read to explain a start that failed; the rest is required. The
Sandboxes dialog names each permission that is missing.

### 6.4 Running tools

- The same tools as in a Docker or Podman container run here (see 3.5). Every other
  tool is refused, never run on your computer.
- A command that you type with `!` always runs on your own computer (see 3.8).
- The first tool call creates the sandbox and waits up to 300 seconds for it. If it
  does not start, the call fails with the cluster's reason. The same failure is
  repeated to that session for 60 seconds, then the next call tries again.
- The container ends by itself once no tool has used it for `idle_timeout_minutes` plus
  the last call's own time limit, also when codemason is closed. The next call starts a
  new one on the same workspace. Files outside the workspace, such as installed
  packages, are lost.
- If the connection drops while a command runs, the call fails and says that the
  command may have run. It is not repeated.
- A `Bash` script that is too long is refused. The limit is about 64 KiB as encoded for the
  request, which is often 45 to 50 KiB of script, and less with non-ASCII text. Put a
  longer one in a file with `Write` and run that.

### 6.5 Cleanup

The app and `cdmn serve` clean up at start, every 5 minutes, and right after a session
is archived or deleted in them. Nothing is deleted while neither runs.

| Session | Container | Files in the workspace |
| ------- | --------- | ---------------------- |
| Open | Removed once it has ended by itself, or if it never ran and is older than `idle_timeout_minutes` | Kept |
| Archived | Removed | Kept, so that a restored session finds them |
| Deleted | Removed | Deleted after `keep_workspace_days`: 7 by default, 0 = at once |
| Unknown | Not touched | Kept until a person deletes them |
| Of another codemason database | Never touched | Never touched |

A session is **unknown** when your session database neither has it nor recorded its
deletion: it was deleted by an older codemason, or it belongs to another computer's
copy of the database. A container that has lost its workspace holds no lasting files
and is removed whatever its session is, except one of another database.

The sandboxes of a backend entry that you remove from the config are no longer cleaned
up. Changing the `id` of an entry has the same effect. Delete its sandboxes first, after
copying out the files you want to keep.

### 6.6 The `/sandboxes` command

`/sandboxes`, or `S` in the `/backend` panel, opens a dialog that lists the sandboxes
of a backend. It shows their state and which session each belongs to, and can stop or
delete them. The list stays empty until the agent of a session first runs a tool on that
backend. The text forms cover every configured cluster:

| Form | Description |
| ---- | ----------- |
| `/sandboxes` | Open the Sandboxes dialog. |
| `/sandboxes list` | List the sandboxes. |
| `/sandboxes stop <session>` | End the container and keep the files. |
| `/sandboxes delete <session> [--yes]` | Delete the container and its files. |
| `/sandboxes cleanup [--yes]` | Delete the sandboxes of all archived and deleted sessions, files included, without waiting for the days to pass. |
| `/sandboxes help` | Print the usage. |

`<session>` is a session id or at least its first 6 characters. Without `--yes`,
`delete` and `cleanup` only say what they would delete. A `--yes` after such a preview
deletes at most what the preview named. **Without a preview, or once everything in it
is gone, `cleanup --yes` takes the sandboxes of all sessions that are archived or deleted
at that moment.** codemason forgets a preview when it closes, so after a restart
`cleanup --yes` counts as without one.

In the dialog, **Select unused** ticks the same ones: the sandboxes of archived and
deleted sessions. **Delete...** then deletes the ticked ones with their files.

Deleted files cannot be brought back. An archived session whose sandbox was deleted can
still be restored, but it then starts with an empty workspace.

### 6.7 Proxies

`proxy-url` in the kubeconfig is used, or else `HTTPS_PROXY`, except for the hosts in
`NO_PROXY`.

- Only proxies with an `http://` address work.
- For a cluster on this computer, such as `kind`, set
  `NO_PROXY=127.0.0.1,localhost` when a proxy is set.
- `NO_PROXY` must be hosts and IP addresses separated by single commas. A trailing
  comma makes the backend unavailable.

codemason's log leaves out the address of a proxy, and the commands that run in a sandbox
with their input and output, at every log level. At `debug` it does contain the cluster's
address.

### 6.8 Known limits

- **Clock:** the days are counted with your computer's clock. One that is days ahead
  deletes files early.
- **Copied session database:** if two computers use copies of one database, a session
  deleted on one loses its files after the set days, even if the other still has it.
- **A second codemason:** Stop and Delete refuse a sandbox that a running turn uses,
  but do not see turns in another running codemason.
- **Failed login or missing permission:** when the cluster refuses the login or the list
  of sandboxes, its cleanup pauses for 6 hours, or until its entry changes or codemason restarts. Restart
  codemason after you have corrected the Role. A login without an answer pauses it
  only from the second time in a row.
- **Several entries for one cluster and namespace** are cleaned up with the login of
  the first one. Each entry's own times still apply.
- **Unreadable sandbox:** one that codemason cannot read is named, not listed, and not
  cleaned up. Repair or delete it with `kubectl`.

---

## 7. Troubleshooting

| Symptom | Cause | Fix |
| ------- | ----- | --- |
| `/backend` row for the sandbox is `unavailable` and cannot be selected | the runtime binary is not on `PATH` (FR-026) | install `podman`/`docker`, or select `local`. |
| Turn fails with "container runtime ... was not found on PATH" | the descriptor names a runtime that is absent | install it, or drop `image`/switch the descriptor's `kind`. |
| Turn fails with "has no container image configured" | `image` is missing on the descriptor | set `image`. |
| Turn fails with "failed to start the ... sandbox container from image ..." | the image cannot be pulled/started | build or pull the image; the runtime's own error is echoed (with secrets redacted). |
| Turn fails with "requires the credential ... which is not present" | the `credentials` name is not in the store | store it with `codemason auth <NAME> <VALUE>` (FR-010). |
| Kubernetes: "the sandbox did not start: ..." | the reason follows, such as `ImagePullBackOff`, `Unschedulable`, a quota or a refused login | fix it on the cluster or in the entry; the next call after 60 seconds tries again. |
| A tool is refused with "cannot dispatch the ... tool inside a sandbox" | the tool is outside the sandbox's shell/file/search subset | use a tool in the subset, or switch to `local` (FR-031). |
| `/backend <id>` reports "No registered backend matches" | the id is not declared in `backends` | add a descriptor, or use a kind label. |

---

## 8. See Also

- [`slashcommands/backend.md`](slashcommands/backend.md) - the `/backend` command quick reference.
- [`config.md`](config.md) section 7.34 - the `execution_backend` and `backends` config keys.
- [`permissions.md`](permissions.md) - the static permission pipeline and the 7-layer bash model that run before any backend dispatch.
- [`llmsecurity.md`](llmsecurity.md) - the optional LLM security analyzer, a tightening-only layer over the same permission system.
- `specs/openhands/SPEC.md` - FR-001, FR-004, FR-008, FR-009, FR-010, FR-019, FR-020, FR-021, FR-023, FR-026, FR-030, FR-031, FR-033, FR-034, FR-035.
