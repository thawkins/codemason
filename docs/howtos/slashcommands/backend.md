# /backend

> Execution backend surface: /backend [<kind>] | /backend show | /backend help

## Overview

`/backend` is the GUI surface for the execution backend (spec `openhands`
FR-008). An execution backend selects **where** a session's tool invocations
actually run: `local` runs tools on the host exactly as before (the default),
`docker`/`podman` run them inside a sandbox container, `kubernetes` runs them in a pod
on a cluster, and `remote` drives a second codemason server over its REST+SSE API.

With no argument the command opens an interactive **switcher panel** that shows
the active backend and the health of *every* registered backend. Each row carries
the backend's id, kind, health (`ok` / `unavailable` / `unknown`), and a
secret-free connection summary. The panel is keyboard-driven: `Up`/`Down` move
the block cursor, `Enter` switches the active backend to the highlighted row, and
`Esc` closes the panel.

The panel is a modal overlay: while it is open it swallows every keystroke and
the message input field stays locked.

## Syntax

```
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

## Options / Subcommands

| Form | Description |
| --- | --- |
| `/backend` | Open the switcher panel listing the active backend and every registered backend's health |
| `/backend show` / `/backend list` | Alias of `/backend` |
| `/backend <kind>` | Switch directly to a backend kind (`local`, `docker`, `podman`, `remote`, `kubernetes`). Keeps the active entry when it is of that kind, else takes the first `backends` entry of the kind |
| `/backend <id>` | Switch directly to a backend by its registered id (from `backends` in `codemason.json`) |
| `/backend help` | Print the usage table (no state change) |

## Panel keys

| Key | Action |
| --- | --- |
| `Up` / `Down` | Move the block cursor between rows |
| `Enter` | Switch the active backend to the highlighted row |
| `S` | Open the Sandboxes dialog |
| `Esc` | Close the panel |

A row whose health is not `ok` is dimmed and **cannot** be selected: the switch
is refused and the active backend is left unchanged, so the switcher can never
leave the session on a backend that cannot run a tool.

## Health

| Kind | `ok` when | `unavailable` when |
| --- | --- | --- |
| `local` | always (the host is always available) | never |
| `docker` / `podman` | the runtime binary resolves on `PATH` (FR-026) | the binary is missing (the detail names it) |
| `remote` | a base URL and a key are configured (FR-030) | either is absent |
| `kubernetes` | an image, a context and a namespace are set, and the kubeconfig can be read and has the context | one of these is missing (the detail names it) |

Health is a snapshot taken when the panel opens; the panel does not re-probe on
each frame.

## Persistence

A successful switch writes `execution_backend` into the user-global
config (or the explicit `--config <file>`), never into a project-local
`.codemason/codemason.json`, which may not set `execution_backend` or `backends`. The per-turn config cache is invalidated so the next turn
resolves and dispatches through the new backend.

The value is the kind label when that alone selects the chosen entry, which is
the first `backends` entry of its kind. For any other entry it is the entry's id
(`"sandbox"`, or `{"id": "docker"}` when the id is itself a kind label). An entry
that no value can select, because it has no `id` of its own, is refused.

A session of a project with its own backend stores the backend itself, by the
entry's id, so it can use any entry whatever the global one is. If that entry is
later removed from `backends`, the session's turns fail with a message naming it:
they do not move to the global backend, which may be the host. Restore the entry
or choose another with `/backend`.

In the session of a scheduled job `/backend` changes nothing: each run sets the
session to the backend of its project. Use `/project backend` instead.

If `execution_backend` holds a value that is neither a kind nor the id of a
`backends` entry, tools run on the host and the panel shows a warning above the
rows. Any successful switch, `/backend local` included, replaces the value.

A descriptor-free kind switch (`/backend docker`) writes the bare label. To carry
an image, workspace, URL, or key, declare a full descriptor in the `backends`
array (or as an inline `execution_backend` object) and select it with
`/backend <id>`.

## Examples

Open the switcher:

```
/backend
```

Switch to a declared Docker sandbox by id:

```
/backend docker-box
```

Return to the host:

```
/backend local
```

## Output

- The panel renders a bordered modal titled `Backend - active: <kind>`;
  the active row carries an `[active]` marker.
- A switch appends an `From: /backend` message bubble and sets the status to
  `backend: <kind>`.
- A successful switch also marks the sessions sidebar dirty, so each row
  redraws at once with the icon of the backend it now runs on (monitor for the
  local computer, slatted container for Docker, three boxes for Podman, a
  seven-spoke wheel for Kubernetes, cloud for a remote system), instead of
  waiting for the next unrelated reload.
- A refusal appends a `[warn]` message explaining why and sets the status to
  `backend: unavailable` / `backend: unknown`.
- No permission prompt is raised and no LLM call is made.

## Related

- `/backend help` - usage table
- [`docs/howtos/sandbox-backends.md`](../sandbox-backends.md) - full guide to the switchable backends, the sandbox mechanism, and a worked Docker/Podman example
- `specs/openhands/SPEC.md` - the execution backend design (`local`/`docker`/`podman`/`remote`)
- [`/sandboxes`](../sandbox-backends.md#66-the-sandboxes-command) - list, stop and delete the sandboxes on Kubernetes clusters
- `docs/howtos/config.md` §7.34 - the `execution_backend` and `backends` config keys
