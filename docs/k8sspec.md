# Hosted Sandbox Backends (Kubernetes, LXC, Proxmox) - Specification

Date: 2026-12-24
Status: approved by the user on 2026-12-24. Plan: [k8splan.md](k8splan.md).
Kubernetes is built. LXC and Proxmox have been on hold since 2026-12-25, until there
is hardware to test them on.

Sections 1-13 describe what all three backends share, and Kubernetes. Sections 15
and 16 say what differs for LXC and for Proxmox.

## 1. Intent

Codemason can already run a session's tools on the host, in a Docker or Podman
container, or on a second codemason server. This adds three backends in which each session
gets its own container on a system the user names:

| Backend | Where the container runs |
| --- | --- |
| `kubernetes` | A pod on a Kubernetes cluster |
| `lxc` | An LXC container managed by Incus, on this computer or another host |
| `proxmox` | An LXC container on a Proxmox VE node or cluster |

One dialog lists the containers of all three, and codemason removes them once their
session has ended.

Assumed reason, to be corrected if wrong: move tool execution off the user's
computer, without forgotten containers using up the cluster.

## 2. Terms

| Term | Meaning |
| --- | --- |
| Sandbox host | The configured cluster, Incus server or Proxmox system. "The host" alone still means the user's computer |
| Sandbox | One session's container with its files. On Kubernetes: pod, volume and secret |
| Workspace | The files kept while a sandbox is stopped. On Kubernetes the volume (PVC) mounted at `/projects`; on LXC and Proxmox the container's whole disk |
| Root session | The top-level session. Sub-agents and teammates share its sandbox |
| Installation | One codemason database. It has a random id, so two users of one sandbox host never clean up each other's sandboxes |
| Ended | The session no longer exists in the database |

## 3. Goals

- G1. Select each of the three like any other backend: globally, per project, per
  session, or for a scheduled job.
- G2. One sandbox per root session, created on the first tool call.
- G3. See every sandbox, and stop or delete it, in the app.
- G4. Remove sandboxes of ended sessions without being asked.
- G5. Release CPU and memory even if codemason is closed or the computer is off.
- G6. Never run a tool on the user's computer when the sandbox host fails.

## 4. Non-goals

- Running the agent loop or model calls in a sandbox. Only tools run there.
- Copying the project into the workspace (decided, see 14).
- Installing an operator, CRD, Helm chart or anything cluster-wide.
- Creating clusters, namespaces, quotas, network policies, storage pools or bridges.
- Virtual machines, on Incus or Proxmox.
- Port forwarding, interactive shells, log viewing.
- Running codemason itself inside the cluster with its service account.

## 5. Anti-goals (a failure even if it works)

- Deleting a workspace whose session still exists, unless the user asked for it.
- Touching an object codemason did not create, or that belongs to another
  installation.
- Following `kubectl`'s current context, so that `kubectl config use-context`
  silently moves sandboxes to another cluster.

## 6. Approaches considered

| Approach | For | Against |
| --- | --- | --- |
| **A. One pod per session, driven through the Kubernetes API with `kube` - chosen by the user** | Fits the existing backend trait. Typed errors. No program to install. Reuses the Docker/Podman tool scripts | Adds the `kube` and `k8s-openapi` crates |
| B. The same pod, driven by running `kubectl` | No new crate; closest to the Docker/Podman code | Needs `kubectl`. Errors are text to parse. The session list would start a process per refresh |
| C. A codemason server in each pod, used through the `remote` backend | All tools work, not only the sandbox set | Model keys must live in the cluster. Needs a published server image, a tunnel per session, and two session databases kept in step |

A changes only where tools run, which is what a backend is in this project. The
choices for LXC and Proxmox are in 15.1 and 16.1.

## 7. Behaviour

### 7.1 Configuration

```jsonc
{
  "execution_backend": "kubernetes",
  "backends": [{
    "id": "dev-cluster",
    "kind": "kubernetes",
    "image": "docker.io/library/debian:stable",
    "credentials": ["GITHUB_TOKEN"],
    "kubernetes": {
      "context": "dev",               // required
      "namespace": "codemason",       // required, must exist
      "kubeconfig": "~/.kube/config", // default: $KUBECONFIG, else ~/.kube/config
      "storage_class": "standard",    // default: the cluster's default class
      "workspace_size": "10Gi",       // default 10Gi
      "cpu": "1",                     // request and limit, default 1
      "memory": "2Gi",                // request and limit, default 2Gi
      "service_account": "sandbox",   // default: the namespace's default
      "image_pull_secret": "regcred", // optional
      "idle_timeout_minutes": 60,     // default 60, minimum 10
      "keep_workspace_days": 7        // default 7, 0 = delete with the session
    }
  }]
}
```

- `context` and `namespace` are never guessed. A missing one makes the backend
  `unavailable` and names the field.
- `image` and `credentials` keep their present meaning. `workspace` still names
  the mount point, default `/projects`.
- The image needs what the container backend needs: `sh`, `sed`, `grep`, `find`,
  `base64`, `setsid`, plus `date` and `sleep`. It must run as a non-root user.
- `backends` is already dropped from a project's own config file, and that must
  stay so: a kubeconfig can start a login program, so a cloned repository must not
  be able to name one.

### 7.2 Objects in the cluster

All three carry the name `cdmn-<hash>`, where the hash is the first 20 hex digits
of SHA-256 over installation id, backend id and root session id.

| Object | Contents |
| --- | --- |
| Pod | One container, `restartPolicy: Never`, the workspace mounted, credentials as environment variables |
| PVC | `ReadWriteOnce`, `workspace_size`. Not owned by the pod, so it survives it |
| Secret | The resolved credentials. Owned by the pod, so the cluster deletes it with the pod. Absent when no credential is named |

Labels, used for every list and delete:

- `app.kubernetes.io/managed-by: codemason`
- `codemason.dev/installation: <installation id>`

Annotations: `codemason.dev/session-id`, `codemason.dev/backend-id`,
`codemason.dev/spec-hash` on the pod, `codemason.dev/ended-at` on the PVC. Session
titles, folder paths and user names are never written to the cluster.

**The cluster is the record of what exists.** Codemason stores no list of its own,
only the installation id, so the two cannot disagree after a crash.

### 7.3 Pod security

The pod meets the "restricted" Pod Security Standard: `runAsNonRoot: true`,
`runAsUser: 1000`, `fsGroup: 1000`, `seccompProfile: RuntimeDefault`,
`allowPrivilegeEscalation: false`, all capabilities dropped. It also sets
`automountServiceAccountToken: false`, so tools cannot call the cluster's API.
There are no host mounts, host network or host ports.

### 7.4 Starting a sandbox

On a session's first tool call:

1. Find the root session. Without a session database the call fails.
2. Resolve the credentials. A missing one fails the call before anything is created.
3. Create the PVC if absent, and remove its `ended-at` mark if present.
4. Reuse the pod if it is running with the same `spec-hash` and credential
   values. Otherwise delete it, wait until it is gone, and create a new one.
5. Create the secret, owned by the new pod. If that fails, delete the pod.
6. Wait up to 300 s until the container runs. If it does not, delete the pod: its
   idle timeout only starts with its container.

A start that has begun runs to its end even if the call is cancelled, so the next
call finds the running pod. Waiting for a start does not use one of the tool slots
that all sessions share.

Before a pod is created, a read that gets no answer is repeated for 30 s, counted
from its first failure. Then the start fails and says that the cluster gave no
answer. A start that does hold a tool slot, because the pod ended after the call
was prepared, does not repeat such reads.

A failure reports the cluster's own reason, such as `ImagePullBackOff`,
`Unschedulable` or `exceeded quota`. When the pod itself did not run, the newest
warning among its events is added, such as `FailedAttachVolume`. The failure is
repeated to that session for 60 s without a new attempt, so one turn does not start
dozens. After that the next call tries again.

### 7.5 Running a tool

- The same tools as the container backend: `Bash`, `read`, `Write`, `create`,
  `append_to_file`, `rm`, `make_directory`, `list`, `Glob`, `Grep`. Every other
  tool is refused, never run on the host.
- Permission checks and the 7-layer `Bash` validator run first, unchanged.
- Results look the same as the container backend's, naming `kubernetes` and the
  pod.
- If the pod is gone **before** a command starts, codemason starts a new one, once,
  and runs the command there.
- If the connection drops **after** a command started, the call fails and says that
  the outcome is unknown. It is not repeated, because the command may have run.

### 7.6 Idle timeout inside the pod

The pod ends itself, so this needs no running codemason (G5). Each tool call leaves
an empty file in `/tmp/.codemason-lease/`, named with the time until which the pod
must live: now + the call's own timeout + `idle_timeout_minutes`. The container's
main process checks every 30 s and exits once the latest such time has passed.

Separate files mean that a short call can never shorten the lease of a long one
running beside it. The workspace remains, and the next tool call starts a new pod
on it. Files outside the workspace, such as installed packages, are lost.

### 7.7 Automatic cleanup (all three backends)

A pass runs at start, every 5 minutes, and right after a session is archived or
deleted. The app and `cdmn serve` both run it. It covers each configured
hosted backend, and only sandboxes of this installation. "Container removed" means
the pod is deleted on Kubernetes, and the container is shut down on LXC and Proxmox:

| Session | Container | Workspace |
| --- | --- | --- |
| Open | Removed once it has finished by itself, or if it never ran and is older than `idle_timeout_minutes` | Kept |
| Archived | Removed | Kept, because an archived session can be restored |
| Ended | Removed | Marked `ended-at`, then deleted after `keep_workspace_days` |
| Unknown | Not touched, unless it has no workspace | Kept |
| Another installation's | Never touched | Never touched |

A container without a workspace is what an incomplete delete leaves, and it holds no
files that last. A pass removes it whatever its session is, open and unknown ones
included, and also when its entry is not configured, but never one of another
installation. Right before that, and before a person deletes such a container, the
workspace is looked up by its name. If one is there that is not being deleted, for
example one restored by hand without its labels, or if the lookup fails, nothing is
removed and the reason is logged or shown. Until then the tool calls of an open
session can still run in it, and the files they write are lost with it. The next tool
call after that starts a new container with a new, empty workspace.

A session counts as ended only when the session database says that it was deleted: a
delete records the session's id in the same transaction. An id with neither a session
nor such a record is **unknown**, for example after a backup was restored, or on a
second computer with a copy of the database. Its sandbox is shown, and only a person
can delete it.

Each sandbox names the backend entry that made it, and that entry's
`keep_workspace_days` and `idle_timeout_minutes` apply, also when several entries use
one cluster and namespace. A sandbox whose entry is not configured is left alone,
unless it is a container without a workspace.

A host that refuses the login is not asked again for 6 hours, until its entry changes
or codemason restarts, so that a login program does not open a window every 5 minutes.
A login that gives no answer in time may only be slow, so just the second one in a row
pauses the host in the same way.

Safety rules:

- An error reading the session database stops the pass. "Could not read" is never
  treated as "ended".
- The session is looked up again right before its workspace is deleted.
- Deletes name the object's UID, so a new object of the same name survives. 15 and
  16 give the equivalent check.
- Two processes running the pass together is harmless.
- A list that is not complete is an error. An object that cannot be read takes its
  whole sandbox out of the list. The list names it, so that nobody takes it for gone;
  the log says so once.
- If a sandbox host cannot be reached, nothing is lost: the next pass finds the same
  objects. One unreachable sandbox host does not hold up the others.

### 7.8 The Sandboxes dialog (all three backends)

`/sandboxes`, or the **Sandboxes** button or `S` in the `/backend` dialog, opens it.

```text
+- Sandboxes ------------------------------------------------- x -+
| Backend [ dev-cluster v ]   Kubernetes: dev        [Refresh]    |
|                                                                 |
| [ ] Session              State      Use        Age   Workspace  |
| [ ] Fix login redirect   Running    Open       2 h   10Gi       |
| [ ] Refactor storage     Stopped    Open       1 d   10Gi       |
| [x] Old experiment       Stopped    Archived   9 d   10Gi       |
| [x] (deleted) 4f2c91     Stopped    Ended      3 d   10Gi       |
|     Workspace is deleted in 4 days                              |
|                                                                 |
| [ ] Show other installations (3)                                |
|                                                                 |
| 2 selected      [Select unused]   [Stop]   [Delete...]          |
+-----------------------------------------------------------------+
```

- **State:** Starting, Running, Stopped, Failed (with the reason). Stopped means that
  only the workspace is left.
- **Use:** Open, Archived, Ended, Unknown, or Other installation.
- **Select unused** ticks the Archived and Ended rows. Unknown rows can be ticked by hand.
- **Stop** ends the containers and keeps the workspaces. It needs no confirmation.
- **Delete...** removes containers and workspaces. It first names the sessions and says:
  "Files in these workspaces that were not pushed or copied elsewhere are lost.
  This cannot be undone."
- The question comes up where the pointer has just clicked. A click on it, or on the
  buttons of the list after it, counts only after half a second (or egui's double-click
  time, if longer) without another click; until then the buttons are dimmed. The
  keyboard starts on Cancel, and a held key presses once.
- A row in use by a running turn cannot be stopped or deleted. It says why.
- Rows of other installations can be seen but not selected.
- Listing and deleting never block the window. The dialog has loading, empty and
  error states.
- A failure says for each session why, and which of these holds:
  - **Not deleted:** nothing was changed.
  - **Deleted in part:** the workspace is deleted and its files are lost, but the
    container may still be there. The next cleanup or another delete removes it.
  - **Possibly deleted:** the sandbox host gave no clear answer.
- Messages that would leave no room for a row are folded into one line. **Show all**
  shows them in place of the table, where they scroll by pointer and by keyboard.
- A sandbox that could not be read has no row. The dialog and the text forms name it
  instead, and it is never called deleted or gone.
- After a failed login, no connection, no answer in time, or an internal error, the
  rest is not tried.
- An action is done only at the place whose list was shown, also when the entry leads
  elsewhere by then.
- Clicking an Open row's title opens that session.
- It is built from `codemason_gui::material` components.

Text forms: `/sandboxes list`, `/sandboxes stop <session>`, `/sandboxes delete <session>
--yes`, `/sandboxes cleanup --yes` (all unused), `/sandboxes help`. Without `--yes` the
last two only say what they would delete.

After such a preview, `--yes` of the same form deletes at most what the preview
offered: the same sandboxes, unchanged and with the same use. It names what it left
alone because the preview did not offer it, for example because the session was
archived since or its backend could not be listed then. What it did not delete stays
offered as it was shown, so a repeated `--yes` deletes no more either. The preview is
used up once a `--yes` finds everything that it offered deleted or gone. A preview that
could not read the config, or named nothing, offers nothing to the next `--yes`.
Without a preview, `--yes` takes everything that the form covers at that moment. The
preview and the answer to a stop say that turns in another running codemason are not
seen.

### 7.9 Elsewhere in the app

Each kind is added to `/backend`, project properties, `/project backend`,
scheduled jobs and the status bar. The session sidebar gets a seven-spoke wheel
icon with the tooltip "Kubernetes cluster" for `kubernetes`, a box inside a box
("LXC container") for `lxc`, and a server rack ("Proxmox container") for `proxmox`.
For Kubernetes, `/backend` shows `ok` when the
kubeconfig can be read, contains the context, and a namespace and image are set.
Opening the Sandboxes dialog tests the live connection.

## 8. Permissions the user needs in the Kubernetes namespace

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

`pods/exec` needs `create` from Kubernetes 1.35 on, where that check is on by
default; `get` is for older clusters. When the dialog opens, codemason asks the
cluster which of these it lacks and names each one. `events` is only read to explain
a start that fails. Without it everything works, with a less exact reason.

## 9. Security

- Credential values reach the cluster only in the Secret. They are never in the pod
  spec, an annotation, a log or an error.
- Anyone who may read secrets, start pods or run commands in pods of the namespace can
  read them. The last two also reach the files in the workspaces. The documentation says
  so and recommends a namespace per user or team.
- A command is part of its request's address, so an audit log of the cluster or the
  access log of a gateway can hold it. Codemason's own log does not, at any level.
- Installation labels prevent accidents. They do not protect against another person
  with rights in the namespace.
- Outgoing network access is whatever the namespace allows.

## 10. Failures

| Condition | Result |
| --- | --- |
| Login expired, or refused by the proxy | The call fails at once with the reason and does not send the login again; nothing runs on the host |
| Cluster unreachable | A start gives up after 30 s without an answer, or at once when it holds a tool slot, and says so. Once a pod was created, it is waited for until the 300 s are over. Nothing runs on the host |
| A proxy is set (`proxy-url`, `HTTPS_PROXY`) | It is used, except for the hosts in `NO_PROXY`. HTTP proxies only; another kind is reported as unsupported |
| Kubeconfig or context missing | Backend is `unavailable`; the message names the file and context |
| Image cannot be pulled, no room, quota reached | Fails with the cluster's reason: at once where the cluster refuses the pod, after 30 s where the image cannot be pulled, else after 300 s |
| Image name not valid, container cannot be created, the new pod ends or is deleted, the old workspace is still being deleted | The start fails at once with the reason |
| Pod evicted or node lost | The next call starts a new pod on the same workspace |
| Workspace stuck on a lost node | Fails with the cluster's attach error; the workspace is not deleted |
| Backend entry removed from the config | Its sandboxes are no longer checked. Idle pods still end by themselves. Workspaces stay until the entry returns or they are deleted by hand |
| Codemason database lost | Old sandboxes show as another installation's and are not deleted automatically |
| Codemason database restored from a backup, or copied to a second computer | Sandboxes of sessions it does not know show as unknown and are not deleted automatically |

## 11. Limits accepted for this version

- A session stores only the backend *kind*. With two `kubernetes` entries, a session
  whose project sets its backend uses the first, as with Docker today.
- Cancelling a turn closes the connection. The command itself runs on until its own
  timeout, as with Docker today.
- A workspace is `ReadWriteOnce`: one pod at a time uses it.

## 12. Dependencies

- `kube` 5.3.0, without default features, with `client`, `rustls-tls`, `aws-lc-rs`,
  `ws` and `http-proxy`. Apache-2.0, released 2026-12-05, minimum Rust 1.95, which is this
  workspace's version. `aws-lc-rs` is the TLS provider the project already uses.
- `k8s-openapi` 0.29.0 with `earliest` (the Kubernetes 1.33 API). Apache-2.0.
- LXC and Proxmox add no crate. LXC needs the `incus` program, Proxmox the `ssh` and
  `ssh-keygen` programs. The Proxmox API is called with the existing `reqwest`.

## 13. Acceptance

1. With the example config, `Bash` with `hostname` prints the pod's name, and no
   file changes in the host project.
2. Two sessions in one project get two pods. A sub-agent uses its parent's.
3. After the idle timeout with codemason closed, the pod has finished. The next tool
   call finds the workspace's files.
4. Archiving a session removes its pod and keeps its workspace. Restoring it finds
   the files.
5. Deleting a session removes its pod, and its workspace after the set days.
6. A second installation's sandboxes survive every cleanup and cannot be selected.
7. With the cluster unreachable, no tool runs on the host.
8. The pod is accepted in a namespace that enforces the `restricted` standard.
9. No credential value appears in the pod spec, logs or tool output.

## 14. Decisions

Made by the user on 2026-12-24:

- The workspace starts empty and the agent clones the repository with `Bash`, as with
  Docker and Podman. This holds for all three backends.
- Sandboxes run a session's tools only. The agent and the model keys stay on the
  user's computer.
- The workspace of a deleted session is kept for 7 days by default.
- LXC containers are supported, and then LXC on Proxmox as its own backend.
- LXC containers are managed by Incus.
- The user's computer can reach containers on the Proxmox network by SSH, so commands
  go over SSH into the container and codemason needs no login on the node.
- HTTP proxies are supported.
- codemason may read the namespace's events, to say why a sandbox does not start.

## 15. The `lxc` backend

### 15.1 Approaches

| Approach | For | Against |
| --- | --- | --- |
| **Incus, through the `incus` program - chosen by the user** | Unprivileged containers unless told otherwise. JSON lists. Stores our labels on the container. The same program can drive another host | Incus must be installed |
| Classic LXC (`lxc-create`, `lxc-attach`) | No service to run | Its guide says it creates privileged containers by default. Use without root needs id ranges, a network quota and a cgroup set up for each user. I found no JSON output and no place for labels |
| LXD, through its `lxc` program | Common on Ubuntu | A separate product. Whether its commands match those of Incus is not confirmed, so it is not promised |

### 15.2 Configuration

```jsonc
{
  "id": "box", "kind": "lxc",
  "image": "images:debian/12",
  "credentials": ["GITHUB_TOKEN"],
  "lxc": {
    "remote": "local",           // an Incus remote; default "local"
    "project": "codemason",      // optional Incus project
    "storage_pool": "default",   // optional
    "workspace_size": "10Gi",    // size of the container's disk
    "cpu": "1", "memory": "2Gi",
    "idle_timeout_minutes": 60, "keep_workspace_days": 7
  }
}
```

The last five fields and their defaults are the same in all three backends. For LXC
and Proxmox `cpu` must be a whole number.

### 15.3 What differs from Kubernetes

- **The container is the workspace.** It is stopped and started again, not replaced.
  Installed packages therefore survive a stop, which they do not on Kubernetes.
- **A changed image, size, cpu or memory applies to new sandboxes only.** Replacing a
  container would delete the session's files.
- **Name and labels.** The name is the `cdmn-<hash>` of 7.2. The keys
  `user.codemason.installation`, `.session`, `.backend` and `.ended-at` replace labels
  and annotations. Before a delete, codemason reads them again and stops if the
  installation or session differs.
- **Isolation.** The container is created with `security.privileged=false`, stated
  explicitly. Codemason adds no host folder or device. Commands run as root *inside*
  the container, which is an ordinary user outside it.
- **Credentials** are written through standard input to
  `/run/codemason/env`, readable by the container's root only, each time the container
  starts and on a session's first call after codemason starts. They never appear in
  the Incus configuration or in a process list. `/run` is in memory, so a stop erases
  them.
- **Idle timeout.** A small watchdog started inside the container checks the leases of
  7.6, kept in `/run/codemason/lease/`, and powers the container off.
- **Image needs.** Those of 7.1 plus an init system and `poweroff`. The image need not
  have a non-root user.

### 15.4 Knowing whether a command ran

Each command is wrapped so that it prints a line with a random code when it starts,
and another with its exit code when it ends. Codemason removes both lines. From them
it can tell "never started" (try again once) from "outcome unknown" (never repeat, see
7.5), without relying on the exit code of the `incus` or `ssh` program.

### 15.5 Access

Being a member of the `incus-admin` group amounts to root on that host, and the
documentation will say so. Members of the plain `incus` group are limited to one
project of their own, which is enough for this backend. Tools in a sandbox get no
access to Incus.

If the Incus server hides `user.*` keys from the user, codemason sees no sandboxes and
says so, rather than deleting anything.

## 16. The `proxmox` backend

### 16.1 Approaches

The Proxmox API creates, starts, stops and deletes containers, but its documentation
shows no call that runs a command inside one. Consoles cannot be opened with an API token either. So
commands need a second path:

| Approach | For | Against |
| --- | --- | --- |
| **API token, plus SSH into the container - chosen by the user** | The token can be limited to one pool. No access to the Proxmox node itself | The computer must reach the container's network address. The template must run an SSH server |
| API token, plus SSH to the node and `pct exec` | Works on isolated container networks and with any template | Codemason would hold a root login on the Proxmox node |

### 16.2 Configuration

```jsonc
{
  "id": "pve", "kind": "proxmox",
  "image": "local:vztmpl/<template file>",  // a template already on the storage
  "credentials": ["GITHUB_TOKEN"],
  "proxmox": {
    "api_url": "https://pve.example.lan:8006",
    "token_credential": "PROXMOX_TOKEN",    // name in the encrypted store
    "ca_certificate": "~/pve-root-ca.pem",  // for Proxmox's own certificate
    "node": "pve1",                         // where new containers are created
    "pool": "codemason",                    // required, must exist
    "storage": "local-lvm",                 // for container disks
    "bridge": "vmbr0",                      // DHCP
    "workspace_size": "10Gi", "cpu": "1", "memory": "2Gi",
    "idle_timeout_minutes": 60, "keep_workspace_days": 7
  }
}
```

`api_url` must be `https`. There is no setting that turns certificate checks off. The
token has the form `USER@REALM!TOKENID=UUID`. It is never written to the config, a log
or a sandbox.

### 16.3 What differs from `lxc`

Everything in 15.3 and 15.4 applies, except:

- **Creation.** Unprivileged, start-on-boot off, in the configured pool. Container ids
  are taken from Proxmox's next free id. If another client took it first, codemason
  asks again, up to 5 times.
- **Record.** The container's description holds one line of JSON with installation,
  session, backend and `ended-at`. The host name is `cdmn-<hash>`. Codemason looks only
  at containers in the pool whose host name starts with `cdmn-` and whose description
  holds this line.
- **Reused ids.** Proxmox can give the id of a deleted container to a new one. Right
  before each stop or delete, codemason therefore reads the description again and
  requires the same installation and session.
- **Moved containers.** The node is looked up through the pool on every use, so a
  container that was migrated is still found.
- **Commands.** `ssh` as root into the container, at the address the API reports. Each
  installation has its own key, made with `ssh-keygen` and readable by the user only.
  The user's own SSH configuration, keys and agent are not used.
- **Host key.** The container's SSH key is accepted on the first connection and must
  stay the same afterwards. Someone controlling the network during that first
  connection could pose as the container.

### 16.4 Permissions for the token

| Path | Privileges |
| --- | --- |
| `/pool/<pool>` | `VM.Allocate`, `VM.Audit`, `VM.PowerMgmt`, `VM.Config.Options`, `Pool.Audit` |
| `/storage/<storage>` | `Datastore.AllocateSpace`, `Datastore.Audit` |
| The template's storage | `Datastore.Audit` |

Use a separate Proxmox user and a token with privilege separation. This list comes from
the documentation. The plan checks on a real node whether creation needs more, such as
`SDN.Use` or other `VM.Config.*` privileges, before the list is published.

### 16.5 Failures

| Condition | Result |
| --- | --- |
| Certificate not trusted | `unavailable`; the message names `ca_certificate` |
| Token lacks a privilege | Fails and names the privilege and path Proxmox reports |
| Pool, storage, bridge or template missing | Fails with Proxmox's reason; no container is left behind |
| No address within 120 s | Fails: "the container got no address from DHCP on `vmbr0`" |
| Address found, but SSH does not answer | Fails and names the address, and says that this computer must reach it and that the template must run an SSH server |

## 17. Acceptance for LXC and Proxmox

Points 1, 2, 5, 6, 7 and 9 of section 13 hold for both, and also:

10. A package installed in a sandbox is still there after the idle timeout and the next
    tool call.
11. Archiving stops the container; restoring the session finds its files.
12. A container that someone else made under a reused Proxmox id is neither stopped nor
    deleted.
13. After migration to another Proxmox node, the next tool call finds the container.
14. Neither the token nor a credential value shows in a process list while a command
    runs.
