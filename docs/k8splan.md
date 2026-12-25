# Hosted Sandbox Backends (Kubernetes, LXC, Proxmox) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Sessions can run their tools in their own container on a Kubernetes cluster, an Incus (LXC) server or a Proxmox system, and the app lists, stops, deletes and automatically cleans up those containers.

**Architecture:** A `KubernetesBackend` implements the existing `ExecutionBackend` trait and shares its tool scripts with `ContainerBackend`. All cluster calls go through a small `ClusterApi` trait, implemented by `kube` in production and by an in-memory fake in tests. LXC and Proxmox share one `MachineBackend` over a `MachineApi` trait, because both keep a whole container per session. All three implement `SandboxHost`, the only thing the cleanup, `/sandboxes` and the dialog know about.

**Tech Stack:** Rust 2024, tokio, kube 5.3.0, k8s-openapi 0.29.0, rusqlite, egui, reqwest, the `incus` and `ssh` programs, cargo nextest.

**Spec:** [k8sspec.md](k8sspec.md) (approved 2026-12-24). Its section 14 lists the decisions already made; no question is open.

## Global Constraints

- Four pull requests: Tasks 1-6 (Kubernetes), 7-10 (cleanup and UI), 11-12 (LXC), 13-14 (Proxmox). Do not release the first without the second: nothing would remove workspaces.
- Commit locally only. Push and open pull requests when the user asks.
- New crates, exactly: `kube = { version = "5.3.0", default-features = false, features = ["client", "rustls-tls", "aws-lc-rs", "ws", "http-proxy"] }` and `k8s-openapi = { version = "0.29.0", default-features = false, features = ["std", "earliest"] }`. Declare them in the workspace, use them in `codemason-agent` only, and commit `Cargo.lock` with the manifests. LXC and Proxmox add no crate.
- Defaults: `workspace_size` `10Gi`, `cpu` `1`, `memory` `2Gi`, `idle_timeout_minutes` 60 (minimum 10), `keep_workspace_days` 7, provisioning limit 300 s, failure replay 60 s, cleanup every 5 min. They are the same for all three backends.
- Labels: `app.kubernetes.io/managed-by=codemason`, `codemason.dev/installation=<id>`. Annotations: `codemason.dev/session-id`, `codemason.dev/backend-id`, `codemason.dev/spec-hash`, `codemason.dev/ended-at`.
- Never fall back to the host. Never put a credential value, session title, folder path or user name in an object other than the Secret's values.
- Tests live in `crates/<crate>/tests/test_*.rs`, listed in that crate's `tests/all.rs`. See each new test fail first. Never weaken an existing assertion. Tests write only under `target/temp/` and never read the real `~/.kube/config`.
- Run `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'` per task, not the workspace.
- `cargo fmt` after every `.rs` edit, and `cargo clippy -p <crate> --all-targets` without warnings before each commit.
- No new `unsafe`, no `.unwrap()`/`.expect()` in production code, exhaustive `match` on our own enums, docs on public items and modules, ASCII only.
- Async code reaches storage through `spawn_blocking` or `SessionProcessor::storage_op`.

## Review Focus

1. **The session database cannot be read during cleanup.** Nothing is deleted. Test in Task 7.
2. **Two people share a namespace.** Neither one's cleanup touches the other's objects. Test in Task 7.
3. **The connection drops while `git push` runs.** The call fails with "outcome unknown" and is not repeated. Test in Task 5.
4. **`kubectl config use-context prod` is run while codemason is open.** Sandboxes stay on the configured context. Test in Task 4.
5. **A two-hour build runs beside short `read` calls.** The idle timeout does not end the sandbox under it. Test in Task 3.
6. **Proxmox gives a deleted container's id to someone else's container.** It is neither stopped nor deleted. Test in Task 13.

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-config/src/hosted.rs` (new) | `SandboxLimits` and the config block of each backend: defaults, validation |
| `crates/codemason-agent/src/backend/sandbox.rs` (new) | Tool scripts, output formatting and dispatch shared by all sandboxes, moved from `container.rs` |
| `crates/codemason-agent/src/backend/kubernetes/mod.rs` (new) | `KubernetesBackend`: provisioning and exec |
| `crates/codemason-agent/src/backend/hosted/mod.rs` (new) | `SandboxHost`, `HostedSandbox`, `object_name` |
| `.../hosted/lease.rs` (new) | The idle-timeout scripts |
| `.../hosted/inventory.rs` (new) | Joins sandboxes with sessions; stop and delete |
| `.../hosted/janitor.rs` (new) | The cleanup pass and its loop |
| `.../hosted/machine.rs` (new) | `MachineApi`, `MachineBackend`, `FakeMachines`, command markers |
| `.../backend/incus.rs` (new) | `MachineApi` through the `incus` program |
| `.../backend/proxmox/{mod.rs, api.rs, ssh.rs}` (new) | `MachineApi` through the Proxmox API and `ssh` |
| `.../kubernetes/manifest.rs` (new) | Pure functions: labels, pod, PVC, secret |
| `.../kubernetes/api.rs` (new) | `ClusterApi`, its error type, `KubeCluster` |
| `.../kubernetes/fake.rs` (new) | `FakeCluster`, `#[doc(hidden)]` |
| `crates/codemason-app-core/src/app/sandboxes.rs` (new) | `/sandboxes`, dialog state, background jobs |
| `crates/codemason-gui/src/dialogs/sandboxes.rs` (new) | The Sandboxes dialog |

---

## Pull request 1: Kubernetes

### Task 1: The `kubernetes` kind and its configuration

**Files:**
- Create: `crates/codemason-config/src/hosted.rs`
- Modify: `crates/codemason-config/src/config.rs` (`ExecutionBackendKind`, `BackendConfig`), `lib.rs`; `crates/codemason-agent/src/backend/mod.rs`, `registry.rs`, `detection.rs`; `crates/codemason-app-core/src/app/projects.rs` (choices, error text), `app/slash.rs` (completion, help); `crates/codemason-gui/src/panels/sessions.rs` (name, icon); the message of `UnknownBackend` in `scheduled/backend.rs`
- Test: `crates/codemason-config/tests/test_kubernetes_config.rs`, `crates/codemason-gui/tests/test_sessions_sidebar_gui.rs`

**Interfaces - produces:**

```rust
// ExecutionBackendKind::Kubernetes, label "kubernetes"
// BackendConfig gains: pub kubernetes: Option<KubernetesBackendConfig>
pub struct KubernetesBackendConfig {
    pub context: String, pub namespace: String, pub kubeconfig: Option<String>,
    pub storage_class: Option<String>, pub service_account: Option<String>,
    pub image_pull_secret: Option<String>,
    #[serde(flatten)] pub limits: SandboxLimits,
}
/// The five fields every hosted backend has.
pub struct SandboxLimits {
    pub workspace_size: String, pub cpu: String, pub memory: String,
    pub idle_timeout_minutes: u32, pub keep_workspace_days: u32,
}
impl KubernetesBackendConfig {
    /// The first problem, naming the field, or `Ok`.
    pub fn validate(&self) -> Result<(), String>;
}
impl SandboxLimits {
    /// `idle_timeout_minutes`, at least 10.
    pub fn idle_timeout(&self) -> std::time::Duration;
    pub fn keep_workspace(&self) -> std::time::Duration;
}
impl BackendConfig {
    /// The limits of whichever hosted block is set.
    pub fn sandbox_limits(&self) -> Option<&SandboxLimits>;
}
```

- [ ] **Step 1: Write the failing tests**

| Test | Asserts |
| --- | --- |
| `label_round_trips` | `from_label(" Kubernetes ")` is the kind; `as_str()` is `kubernetes`; `is_local()` is false |
| `omitted_fields_take_the_defaults` | Only `context` and `namespace` given: every default above |
| `missing_context_or_namespace_is_named` | Block parses; `validate()` error contains `context`, then `namespace` |
| `idle_timeout_has_a_floor` | 1 gives 10 minutes |
| `project_config_cannot_add_a_cluster` | `Config::merge_project` with a `kubernetes` entry leaves `backends` empty |
| `serialising_omits_an_absent_block` | A `podman` entry has no `kubernetes` key |

GUI: `kubernetes_backend_has_its_name` asserts `backend_name(..) == "Kubernetes cluster"`.

- [ ] **Step 2: Run them; expect compile failure** (`no variant Kubernetes`).
- [ ] **Step 3: Implement.** Fix every `match` the compiler reports; add no wildcard arm. Until Task 6 the kind resolves to `PendingBackend` and its registry entry is `Unavailable` with detail `not available yet`. The icon is a circle with seven spokes, drawn with `painter` like its neighbours.
- [ ] **Step 4: Run the tests, then `cargo check --workspace --all-targets`; expect success.**
- [ ] **Step 5: Commit** `feat(backend): add the kubernetes backend kind and its config`

### Task 2: Share the sandbox tool dispatch

Moves code without changing behaviour. `test_container_backend.rs` is the contract and is not edited.

**Files:**
- Create: `crates/codemason-agent/src/backend/sandbox.rs`
- Modify: `crates/codemason-agent/src/backend/container.rs`, `mod.rs`
- Test: `crates/codemason-agent/tests/test_sandbox_dispatch.rs`

**Interfaces - produces:**

```rust
pub struct SandboxOutput { pub exit_code: Option<i32>, pub stdout: Vec<u8>, pub stderr: Vec<u8> }
pub struct SandboxCommand<'a> { pub script: &'a str, pub stdin: Option<&'a str>, pub timeout: Duration }

#[async_trait]
pub trait Sandbox: Send + Sync {
    fn kind(&self) -> ExecutionBackendKind;
    fn workspace(&self) -> &str;
    /// Shown in results: the container's or the pod's name.
    async fn ensure_ready(&self, session_id: &str) -> Result<String, BackendError>;
    async fn exec(&self, session_id: &str, command: SandboxCommand<'_>) -> anyhow::Result<SandboxOutput>;
}
pub async fn execute_in_sandbox(sandbox: &dyn Sandbox, call: BackendToolCall<'_>) -> anyhow::Result<ToolOutput>;
```

- [ ] **Step 1: Write the failing tests** with a recording `Sandbox`:

| Test | Asserts |
| --- | --- |
| `a_rejected_command_never_reaches_the_sandbox` | A `Bash` command the validator denies: error, and neither `ensure_ready` nor `exec` was called |
| `an_unsupported_tool_is_refused` | `BackendErrorKind::Unavailable`; no `exec`; the tool's own `execute` was not called |
| `file_content_travels_on_stdin` | `Write`: `stdin` is the base64 text and the script does not contain it |
| `an_exit_code_reaches_the_metadata` | Exit 3: `metadata["exit_code"] == 3` |

- [ ] **Step 2: Run them; expect compile failure.**
- [ ] **Step 3: Move** `container_script`, `container_path`, `glob_predicate`, `sq`, `base64_std`, the timeout script and error, `bash_output`, `file_output` and the body of `execute_tool`. Implement `Sandbox` for `ContainerBackend`. Keep `container::container_script_for_test` and `container::ContainerScript` as re-exports, and keep every user-visible string.
- [ ] **Step 4: Run** `-E 'test(test_sandbox_dispatch::) + test(test_container_backend::)'`; expect all to pass.
- [ ] **Step 5: Commit** `refactor(backend): share the sandbox tool dispatch`

### Task 3: Names, manifests and the lease

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `crates/codemason-agent/Cargo.toml`
- Create: `crates/codemason-agent/src/backend/hosted/{mod.rs, lease.rs}`, `backend/kubernetes/{mod.rs, manifest.rs}`
- Test: `crates/codemason-agent/tests/test_kubernetes_manifest.rs`, `tests/test_sandbox_lease.rs`

**Interfaces - produces:**

```rust
pub struct SandboxSpec {
    pub installation: String, pub backend_id: String, pub session_id: String,
    pub image: String, pub workspace: String, pub credential_names: Vec<String>,
    pub cluster: KubernetesBackendConfig,
}
pub fn selector(installation: Option<&str>) -> String;   // None: every codemason object
pub fn spec_hash(spec: &SandboxSpec) -> String;
pub fn pod(spec: &SandboxSpec) -> Pod;
pub fn volume(spec: &SandboxSpec) -> PersistentVolumeClaim;
pub fn secret(spec: &SandboxSpec, pod_uid: &str, values: &[ResolvedSecret]) -> Secret;

// hosted/mod.rs
pub fn object_name(installation: &str, backend_id: &str, session_id: &str) -> String;

// hosted/lease.rs
pub struct Lease { pub dir: &'static str, pub on_expiry: &'static str }
pub const POD_LEASE: Lease;     // "/tmp/.codemason-lease", "exit 0"
pub const MACHINE_LEASE: Lease; // "/run/codemason/lease", "poweroff"
impl Lease {
    /// Runs until no lease is left, then runs `on_expiry`.
    pub fn watch(&self, idle: Duration) -> String;
    pub fn hold(&self, script: &str, hold: Duration) -> String;
}
```

- [ ] **Step 1: Audit the crates.** Confirm both versions on crates.io, then run `cargo deny check` and `cargo audit`. Stop and report if either fails because of them.
- [ ] **Step 2: Write the failing tests**

| Test | Asserts |
| --- | --- |
| `names_are_stable_and_valid` | A fixed input gives a fixed literal; it matches `^cdmn-[0-9a-f]{20}$`; changing any one input changes it |
| `the_pod_meets_the_restricted_standard` | Every field of spec 7.3 |
| `the_pod_has_no_host_access` | No `hostPath` volume, `hostNetwork`, `hostPID` or host port |
| `no_secret_value_is_in_the_pod` | Serialised pod has a `secretKeyRef` per name; `secret()` has the value, the pod does not |
| `the_secret_belongs_to_the_pod` | One owner reference with the pod's UID |
| `the_volume_has_no_owner` | `ownerReferences` absent |
| `titles_and_paths_stay_home` | Annotations are exactly the ones listed in spec 7.2 |
| `the_hash_follows_the_template` | Changes with image, cpu, memory or credential names; not with `keep_workspace_days` |
| `the_lease_ends_an_idle_sandbox` | Real `sh`: idle 1 s, check interval 1 s, exits 0 within 5 s |
| `a_short_call_does_not_shorten_a_long_lease` | Real `sh`: `hold("true", 60 s)`, then `hold("true", 1 s)`; the watch script still runs after 4 s |
| `a_leased_script_keeps_its_exit_code` | `hold("exit 7", ..)` exits 7 |

For the three `sh` tests, `#[doc(hidden)]` variants take the lease directory and check interval, so tests use `target/temp/`.

- [ ] **Step 3: Run them; expect compile failure.**
- [ ] **Step 4: Implement.** The watch script, with the pod's directory, interval and expiry command:

```sh
d=/tmp/.codemason-lease; mkdir -p "$d"; : > "$d/$(( $(date +%s) + IDLE ))"
trap 'exit 0' TERM INT
while :; do
  now=$(date +%s); live=0
  for f in "$d"/*; do
    if [ "${f##*/}" -gt "$now" ] 2>/dev/null; then live=1; else rm -f "$f"; fi
  done
  [ "$live" = 1 ] || exit 0
  sleep 30 & wait $!
done
```

`hold` creates the file `now + hold` and then runs the script unchanged.

- [ ] **Step 5: Run the tests; expect success.**
- [ ] **Step 6: Commit** `feat(backend): build the kubernetes sandbox objects` (with `Cargo.lock`)

### Task 4: The cluster client

**Files:**
- Create: `crates/codemason-agent/src/backend/kubernetes/{api.rs, fake.rs}`
- Test: `crates/codemason-agent/tests/test_kubernetes_api.rs`, `tests/test_kubernetes_live.rs`

**Interfaces - produces:**

```rust
#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    Config(String), Unreachable(String), Denied(String), Rejected(String),
    NotStarted(String),      // exec never began: safe to start again
    OutcomeUnknown(String),  // exec began, then the connection was lost
    Timeout(u64),
}
#[async_trait]
pub trait ClusterApi: Send + Sync {
    async fn missing_permissions(&self) -> Result<Vec<String>, ClusterError>; // "create pods/exec"
    async fn pod(&self, name: &str) -> Result<Option<Pod>, ClusterError>;
    async fn pods(&self, selector: &str) -> Result<Vec<Pod>, ClusterError>;
    async fn create_pod(&self, pod: &Pod) -> Result<Pod, ClusterError>;
    async fn delete_pod(&self, name: &str, uid: &str) -> Result<(), ClusterError>;
    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError>;
    async fn volumes(&self, selector: &str) -> Result<Vec<PersistentVolumeClaim>, ClusterError>;
    async fn create_volume(&self, volume: &PersistentVolumeClaim) -> Result<(), ClusterError>;
    async fn set_ended_at(&self, volume: &str, at: Option<DateTime<Utc>>) -> Result<(), ClusterError>;
    async fn delete_volume(&self, name: &str, uid: &str) -> Result<(), ClusterError>;
    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError>;
    async fn create_secret(&self, secret: &Secret) -> Result<(), ClusterError>;
    async fn exec(&self, pod: &str, command: SandboxCommand<'_>) -> Result<SandboxOutput, ClusterError>;
}
/// Reads the kubeconfig only; makes no connection.
pub fn check_config(cluster: &KubernetesBackendConfig) -> Result<(), String>;
pub async fn connect(cluster: &KubernetesBackendConfig) -> Result<Arc<dyn ClusterApi>, ClusterError>;
pub fn exit_code(status: &Status) -> Option<i32>;
```

A delete succeeds when the object is already gone or has another UID. `FakeCluster` keeps objects in maps, records each call, and can fail a named call or script exec results.

- [ ] **Step 1: Write the failing tests**

| Test | Asserts |
| --- | --- |
| `the_current_context_is_ignored` | A kubeconfig in `target/temp/` whose `current-context` is `prod`, config names `dev`: the built client config has `dev`'s server URL |
| `an_unknown_context_is_named` | Error contains the context and the file |
| `a_tilde_path_is_the_home_folder` | `~/x` resolves under `HOME`, with `global_env_lock` held |
| `errors_carry_no_credentials` | A kubeconfig with token `s3cr3t-token`: no error text contains it |
| `exit_codes_are_read` | `Success` is 0; `NonZeroExitCode` with cause `ExitCode`/`3` is 3; that reason without a cause is `None` |

- [ ] **Step 2: Run them; expect compile failure.**
- [ ] **Step 3: Implement.** What the `kube` 5.3.0 documentation requires:
  - Build with `Config::from_custom_kubeconfig` and `KubeConfigOptions { context: Some(..), .. }`, then `Client::try_from`.
  - Call `shutdown()` on the stdin writer. Dropping it does not send end-of-file.
  - Read stdout and stderr together and to the end, also while writing stdin. The buffers hold 1024 bytes, and an unread one blocks `join` forever.
  - An error from `Api::exec` is `NotStarted`; any later loss without a status is `OutcomeUnknown`.
  - Set `DeleteParams::preconditions` to the UID.
- [ ] **Step 4: Run the tests; expect success.**
- [ ] **Step 5: Check the unconfirmed points on a real cluster.** `test_kubernetes_live.rs` tests are `#[ignore]` and read `CODEMASON_TEST_KUBE_CONTEXT`; they refuse a context that does not start with `kind-`. `live_exec` covers exit code 3, 1 MiB through stdin and back, and separate stdout and stderr. Also check by hand that a kubeconfig with an `exec` login program works.

The cluster is made with `kind` on `podman`. It gets a kubeconfig of its own, because `kind` otherwise edits `~/.kube/config` and switches its current context.

Run: `KIND_EXPERIMENTAL_PROVIDER=podman kind create cluster --name codemason-test --image docker.io/kindest/node:v1.31.2 --kubeconfig target/temp/kind-kubeconfig`, then `KUBECONFIG=$PWD/target/temp/kind-kubeconfig CODEMASON_TEST_KUBE_CONTEXT=kind-codemason-test cargo nextest run -p codemason-agent --run-ignored only -E 'test(test_kubernetes_live::)'`. Expected: PASS. If the exit code is not in the `ExitCode` cause, correct `exit_code` and its test to what the cluster sends.

- [ ] **Step 6: Commit** `feat(backend): add the kubernetes cluster client`

### Task 5: `KubernetesBackend`

**Files:**
- Modify: `crates/codemason-agent/src/backend/kubernetes/mod.rs`
- Test: `crates/codemason-agent/tests/test_kubernetes_backend.rs`

**Interfaces:**
- Consumes: Tasks 2-4; `Storage::root_session_id`; `resolve_secret_names`.
- Produces:

```rust
impl KubernetesBackend {
    pub fn new(descriptor: &BackendConfig, installation: String, storage: Option<Arc<Storage>>,
               resolver: Arc<dyn SecretResolver>) -> Self;
    #[doc(hidden)] pub fn with_cluster(self, cluster: Arc<dyn ClusterApi>) -> Self;
}
impl ExecutionBackend for KubernetesBackend {}   // execute_tool = execute_in_sandbox
```

- [ ] **Step 1: Write the failing tests** on `FakeCluster`, with paused tokio time for waits:

| Test | Asserts |
| --- | --- |
| `the_first_call_starts_one_sandbox` | Created in order: volume, pod, secret; the next call creates nothing |
| `parallel_first_calls_start_one_pod` | 8 at once: one `create_pod` |
| `sessions_have_separate_pods` | Two root sessions, one directory: two names |
| `a_sub_agent_uses_its_parents_pod` | Same pod name |
| `no_session_database_fails` | `storage: None`: `Provision` error, no cluster call |
| `a_missing_credential_creates_nothing` | Error names it; no create call |
| `a_failed_secret_removes_the_pod` | `delete_pod` was called |
| `a_changed_image_replaces_the_pod_and_keeps_the_volume` | Pod deleted, seen gone, then created; volume untouched |
| `a_changed_credential_value_replaces_the_pod` | As above |
| `an_ended_mark_is_removed_on_use` | `set_ended_at(.., None)` |
| `the_clusters_reason_is_reported` | `ImagePullBackOff` appears; fails before 300 s |
| `a_failure_is_replayed_for_60_seconds` | At 59 s no new attempt; at 61 s a new one |
| `a_vanished_pod_is_replaced_once` | `NotStarted` once: new pod, success. Twice: error, two execs |
| `a_lost_connection_is_not_repeated` | `OutcomeUnknown`: one exec; error says the command may have run |
| `nothing_runs_on_the_host` | Every `ClusterError`: the tool's own `execute` is never called |

- [ ] **Step 2: Run them; expect compile failure.**
- [ ] **Step 3: Implement** spec 7.4 and 7.5. Keep one async lock and state per root session, so that a slow start does not hold up other sessions. Wrap each script with `POD_LEASE.hold(script, call timeout + idle timeout)`. Poll the pod every second while waiting. Final reasons: `ErrImagePull` or `ImagePullBackOff` seen for 30 s, `InvalidImageName`, `CreateContainerError`. `CreateContainerConfigError` is not final: the pod waits for its secret.
- [ ] **Step 4: Run the tests; expect success. Remove the `OutcomeUnknown` guard, see its test fail, restore it.**
- [ ] **Step 5: Commit** `feat(backend): run session tools in a kubernetes pod`

### Task 6: Make it selectable

**Files:**
- Modify: `crates/codemason-agent/src/backend/mod.rs` (resolution, cache key), `registry.rs` (connection, health), `crates/codemason-storage/src/storage.rs` (installation id)
- Test: `crates/codemason-agent/tests/test_backend_registry.rs`, `test_kubernetes_backend.rs`, `crates/codemason-storage/tests/test_installation_id.rs`

**Interfaces - produces:**

```rust
impl Storage { pub fn installation_id(&self) -> Result<String>; } // 12 hex digits, setting "installation_id"
ConnectionDescriptor::Kubernetes { context: String, namespace: String, image: Option<String>,
    credential_names: Vec<String> }
```

- [ ] **Step 1: Write the failing tests**

| Test | Asserts |
| --- | --- |
| `the_installation_id_is_kept` | Same after reopening; two databases differ; two handles racing on a new file agree |
| `a_configured_cluster_is_ok` | Valid kubeconfig, namespace and image: health `ok` |
| `an_incomplete_cluster_says_what_is_missing` | Each of context, namespace, image, file: `unavailable`, naming it |
| `the_summary_has_no_secret` | Shows context, namespace and credential count, no value |
| `a_changed_cluster_block_is_not_served_from_cache` | Changing `namespace` resolves another adapter |
| `two_folders_share_one_adapter` | Working directory is not in the key |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement.** Write the id with `INSERT ... ON CONFLICT DO NOTHING`, then read it back. `refresh_health` connects and calls `missing_permissions`. Replace the placeholder of Task 1.
- [ ] **Step 4: Run** `-E 'test(test_backend_registry::) + test(test_kubernetes_) + test(test_scheduled_backend::)'`; expect success.
- [ ] **Step 5: Live check** in a namespace labelled `pod-security.kubernetes.io/enforce=restricted`: `live_session` passes acceptance points 1, 2 and 8.
- [ ] **Step 6: Commit** `feat(backend): make kubernetes selectable`

---

### Task 6b: Proxies and the cluster's reasons

Added on 2026-12-24 after the user's review of Tasks 1-6.

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `crates/codemason-agent/src/backend/kubernetes/{api.rs, errors.rs, fake.rs, mod.rs, start.rs}`
- Test: `crates/codemason-agent/tests/{test_kubernetes_api.rs, test_kubernetes_backend.rs, test_kubernetes_live.rs}`

**Interfaces - produces:** `ClusterApi::pod_events(&self, pod: &str, uid: &str) -> Result<Vec<PodEvent>, ClusterError>` with `pub struct PodEvent { pub warning: bool, pub reason: String, pub message: String, pub last_seen: Option<DateTime<Utc>> }`; `missing_permissions` also checks `list events`.

- [ ] **Step 1: Write the failing tests**

| Test | Asserts |
| --- | --- |
| `a_proxy_is_used` | A local listener as `HTTPS_PROXY` and as `proxy-url` receives the `CONNECT` for the cluster's host |
| `no_proxy_connects_directly` | With `NO_PROXY` covering the cluster, the proxy receives nothing |
| `another_kind_of_proxy_is_unsupported` | `socks5://user:s3cr3t@host`: `check_config` says that only HTTP proxies work; no part of the address is shown |
| `a_failed_start_gives_the_clusters_event` | At the limit, the error has the newest warning (`FailedAttachVolume`, `FailedScheduling`) of this pod's UID, before the pod is deleted |
| `events_that_cannot_be_read_change_nothing` | `Denied` or a timeout: same error as today, pod still deleted |
| `a_refused_look_is_not_shared` | Expired login, ended pod, five parallel calls: the pod is replaced in `prepare`, all permits free |
| `a_brief_error_does_not_end_a_start` | `Unreachable`, `Timeout`, `Unclear`, `Busy` once at each read of `start_pod` and in `wait_until_gone`: the start succeeds |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement.** Reading events takes at most 5 s, and event messages are treated as text from outside: one line, at most 300 characters, no credential value.
- [ ] **Step 4: Run them; expect success.** Live: a pod that asks for more CPU than the node has fails with `Insufficient cpu`.
- [ ] **Step 5: Commit** `feat(backend): support proxies and give the cluster's reason for a failed start`

---

## Pull request 2: cleanup and the dialog

Nothing in this pull request may name Kubernetes outside `backend/kubernetes/`, except the list of hosts.

### Task 7: Inventory and automatic cleanup

**Files:**
- Create: `crates/codemason-agent/src/backend/hosted/{inventory.rs, janitor.rs}`
- Modify: `backend/hosted/mod.rs`, `backend/kubernetes/mod.rs` (implements `SandboxHost`), `crates/codemason-agent/src/session/mod.rs` (`delete_session`, `archive_session`), `crates/codemason-server/src/routes/mod.rs` (its two direct `archive_session` calls), `crates/codemason-app-core/src/app/init.rs` and `src/main.rs` (start it beside `JobEngine`), `crates/codemason-storage/src/storage.rs`
- Test: `crates/codemason-agent/tests/test_sandbox_cleanup.rs`, `tests/test_kubernetes_backend.rs`

**Interfaces - produces:**

```rust
pub enum SandboxState { Starting, Running, Stopped, Failed(String) }
pub struct HostedSandbox {
    pub name: String, pub installation: String, pub session_id: String,
    pub backend_id: Option<String>,   // the entry that made it; its limits apply
    pub state: SandboxState,
    pub has_container: bool,          // false once only a Kubernetes volume is left
    pub created: Option<DateTime<Utc>>, pub ended_at: Option<DateTime<Utc>>,
    pub workspace_size: Option<String>,
    pub guard: String,                // what the host re-checks before a change, opaque here
}
#[async_trait]
pub trait SandboxHost: Send + Sync {
    /// e.g. "Kubernetes: dev / codemason"
    fn target(&self) -> String;
    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>>;
    /// Every codemason sandbox, of every installation.
    async fn list(&self) -> anyhow::Result<Vec<HostedSandbox>>;
    /// Ends the container and keeps the workspace.
    async fn stop(&self, sandbox: &HostedSandbox) -> anyhow::Result<()>;
    async fn delete(&self, sandbox: &HostedSandbox) -> anyhow::Result<()>;
    async fn set_ended_at(&self, sandbox: &HostedSandbox, at: DateTime<Utc>) -> anyhow::Result<()>;
}
pub async fn connect_host(descriptor: &BackendConfig, resolver: &dyn SecretResolver) -> anyhow::Result<Arc<dyn SandboxHost>>;

pub enum SessionPresence { Open, Archived, Deleted, Unknown }  // Deleted: recorded by the delete itself
impl Storage { pub fn session_presence(&self, ids: &[String]) -> Result<HashMap<String, SessionPresence>>; }

pub enum SandboxUse { Open, Archived, Ended { delete_after: Option<DateTime<Utc>> }, Unknown, OtherInstallation }
pub struct SandboxRow { pub sandbox: HostedSandbox, pub usage: SandboxUse }
pub struct Owner<'a> { pub storage: &'a Arc<Storage>, pub installation: &'a str, pub limits: &'a HashMap<String, CleanupLimits> }  // keep and idle, by backend id
pub async fn list_sandboxes(host: &dyn SandboxHost, owner: &Owner<'_>, now: DateTime<Utc>) -> anyhow::Result<Vec<SandboxRow>>;
pub async fn stop_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> anyhow::Result<()>;
pub async fn delete_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> anyhow::Result<()>;

pub struct CleanupReport { pub stopped: usize, pub deleted: usize, pub errors: Vec<String> }
pub async fn cleanup_pass(host: &dyn SandboxHost, owner: &Owner<'_>, now: DateTime<Utc>) -> anyhow::Result<CleanupReport>;
pub struct SandboxJanitor; // start(ConfigSource, Arc<Storage>) -> Self; loop ends on drop
pub fn wake_janitor();
```

`stop_sandbox` and `delete_sandbox` refuse an `OtherInstallation` row. A row that is `Ended` but not yet marked shows `now + keep`; one whose entry is not configured has no `delete_after`. Such sandboxes and those of `Unknown` sessions are never changed by a pass.

- [ ] **Step 1: Write the failing tests** on a recording `SandboxHost`:

| Test | Asserts |
| --- | --- |
| `an_unreadable_database_deletes_nothing` | `cleanup_pass` is `Err`; no stop or delete call |
| `another_installation_is_never_touched` | Running, stopped and old sandboxes of another id: no call names them; stop and delete refuse them |
| `an_open_session_keeps_a_running_sandbox` | No change |
| `a_sandbox_that_never_ran_is_stopped` | Open session, `Starting` or `Failed`, container older than `idle_timeout_minutes`: stopped, workspace kept. Younger: no change |
| `an_archived_session_keeps_its_workspace` | Stopped; not deleted 400 days on |
| `an_ended_session_is_marked_then_deleted` | First pass: stopped and marked. 6 days: kept. 7 days: deleted |
| `keep_zero_deletes_at_once` | One pass |
| `a_session_that_returns_keeps_its_workspace` | Session present at the re-check: not deleted |
| `one_failure_does_not_stop_the_rest` | First delete fails: the second happens; one error reported |
| `an_unreachable_host_does_not_hold_up_another` | Two hosts, the first never answers: the second is cleaned |
| `archiving_and_deleting_wake_the_janitor` | Both manager calls and both server routes |

On `FakeCluster`, in `test_kubernetes_backend.rs`:

| Test | Asserts |
| --- | --- |
| `pods_and_volumes_are_joined` | Pod with volume, volume alone (`Stopped`, `has_container: false`), pod alone: three rows |
| `an_object_without_a_session_annotation_is_left_out` | Not listed |
| `a_finished_pod_of_an_open_session_is_removed` | `cleanup_pass`: pod deleted, volume kept |

- [ ] **Step 2: Run them; expect compile failure.**
- [ ] **Step 3: Implement** spec 7.7. A Kubernetes pass uses one `list` for pods and one for volumes. For an open session, `cleanup_pass` calls `stop` only when `has_container` is true and `state` is `Stopped`, or the container never ran and is older than `idle_timeout_minutes`; a machine host reports `has_container: false` when stopped, so nothing is sent to it. Limit each host to 60 s per pass. Log each deletion at `info` with name and session id. A host that cannot be reached is logged once until it returns. With no hosted entry the loop makes no connection.
- [ ] **Step 4: Run the tests; expect success. Make a storage error read as `Deleted`, see the first test fail, restore.**
- [ ] **Step 5: Commit** `feat(backend): clean up the sandboxes of ended sessions`

### Task 8: `/sandboxes` and the dialog's state

**Files:**
- Create: `crates/codemason-app-core/src/app/sandboxes.rs`
- Modify: `app.rs`, `app/state.rs` (field, slash definition), `app/slash.rs`, `app/housekeeping.rs`
- Test: `crates/codemason-app-core/tests/test_sandboxes_command.rs`

**Interfaces - produces:**

```rust
pub enum SandboxLoad { Loading, Ready, Failed(String) }
pub enum SandboxAction { Stop, Delete }
pub struct SandboxPanelRow { pub row: SandboxRow, pub title: String, pub busy: bool }
pub struct SandboxPanel { pub backends: Vec<String>, pub backend: usize, pub target: String,
    pub rows: Vec<SandboxPanelRow>, pub selected: BTreeSet<String>, pub show_others: bool,
    pub load: SandboxLoad, pub confirm_delete: bool, pub working: Option<SandboxAction>,
    pub missing_permissions: Vec<String>, pub notice: Option<String> }
impl App {
    pub fn open_sandbox_panel(&mut self);
    pub fn close_sandbox_panel(&mut self);
    pub fn sandbox_refresh(&mut self);
    pub fn sandbox_select_unused(&mut self);
    pub fn sandbox_run(&mut self, action: SandboxAction);
    pub fn poll_sandbox_result(&mut self);
}
```

- [ ] **Step 1: Write the failing tests** on a recording `SandboxHost`:

| Test | Asserts |
| --- | --- |
| `opening_does_not_wait_for_the_host` | A host that never answers: returns at once, `Loading` |
| `rows_show_local_titles` | Open row has its title; a deleted one is `(deleted) 4f2c91`, an unknown one `(unknown) 4f2c91` |
| `select_unused_takes_archived_and_ended` | Never Open, Unknown or other installations; `/sandboxes cleanup` the same |
| `a_busy_session_cannot_be_selected` | Running turn, also in a sub-agent: `busy`, and `sandbox_run` skips it even if it became busy after selection |
| `delete_without_yes_only_reports` | `/sandboxes delete <id>` and `/sandboxes cleanup`: no delete call; names given |
| `a_partial_failure_lists_what_remains` | `notice` names the failed row and reason; the others are gone |
| `no_hosted_backend_is_explained` | Message names `backends` and the available kinds |
| `a_late_answer_for_another_backend_is_dropped` | Switch backend while loading: the old rows never appear |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement** with the spawned job and result slot pattern the other `poll_*` functions use. `<session>` accepts a session id or a unique prefix of at least 6 characters.
- [ ] **Step 4: Run the tests; expect success.**
- [ ] **Step 5: Commit** `feat(app): add the /sandboxes command`

### Task 9: The Sandboxes dialog

**Files:**
- Create: `crates/codemason-gui/src/dialogs/sandboxes.rs`
- Modify: `dialogs/mod.rs` (`ActiveDialog::Sandboxes`), `dialogs/lists.rs` (button in `/backend`)
- Test: `crates/codemason-gui/tests/test_sandboxes_dialog.rs`

**Interfaces - produces:** `pub fn show(ctx: &egui::Context, app: &mut App) -> bool`

- [ ] **Step 1: Write the failing tests**, in the style of `test_material_dialogs.rs`:

| Test | Asserts |
| --- | --- |
| `each_state_is_drawn` | Loading, error with Refresh, empty (`No sandboxes here`), and filled |
| `buttons_follow_the_selection` | Stop and Delete are disabled at 0 selected; the count is shown |
| `delete_asks_first` | Delete... shows the sessions and the exact warning of spec 7.8; Cancel deletes nothing |
| `other_installations_have_no_checkbox` | Drawn only with the box ticked, and not selectable |
| `missing_permissions_are_listed` | Banner contains `create pods/exec` |
| `the_dialog_works_by_keyboard` | Tab reaches every control; Esc closes the confirmation first, then the dialog |
| `every_control_has_a_name` | Accessible names for checkboxes and icon buttons |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement** with `material::{table, checkbox, select, dialog, button, badge, feedback}`. If one lacks something, extend it there with its own test. State is shown as text, never by colour alone.
- [ ] **Step 4: Run the tests; expect success. Open it in the real app against the `kind` cluster, and check it at the minimum window width and in light and dark.**
- [ ] **Step 5: Commit** `feat(gui): add the Sandboxes dialog`

### Task 10: Documentation and the full check

This task is repeated at the end of pull requests 3 and 4, for what each one adds.

**Files:**
- Modify: `SPEC.md` (section 19D, the command table, the config example), `QUICKSTART.md`, `README.md`, `docs/howtos/config.md`, `CHANGELOG.md`, `THIRD-PARTY-NOTICES.txt` if its generator lists the new crates

- [ ] **Step 1: Document** the config block, the Role of spec 8, `/sandboxes`, the cleanup table, the empty workspace, and that anyone who can read secrets in the namespace can read the credentials.
- [ ] **Step 2: Run every acceptance point of spec 13** on the `kind` cluster and note each result in the pull request text. Points 3 and 5 use `idle_timeout_minutes: 10` and `keep_workspace_days: 0`.
- [ ] **Step 3: Run the guards:** `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo deny check`, `cargo audit`, and every `scripts/check-*.sh`. Expected: all pass.
- [ ] **Step 4: Run the workspace tests once:** `timeout 1500 cargo nextest run --workspace --no-fail-fast > target/temp/sandbox-tests.log 2>&1`, then `cargo test --doc`. Read the log rather than running again. Expected: no failure.
- [ ] **Step 5: Delete the test cluster:** `KIND_EXPERIMENTAL_PROVIDER=podman kind delete cluster --name codemason-test --kubeconfig target/temp/kind-kubeconfig`.
- [ ] **Step 6: Commit** `docs: describe the kubernetes backend`

---

> **On hold since 2026-12-25:** pull requests 3 and 4 (Tasks 11 to 14) wait for hardware to
> test on. Tasks 1 to 10 are done.

## Pull request 3: LXC

### Task 11: The shared machine backend

**Files:**
- Create: `crates/codemason-agent/src/backend/hosted/machine.rs`
- Test: `crates/codemason-agent/tests/test_machine_backend.rs`

**Interfaces:**
- Consumes: `Sandbox`, `execute_in_sandbox` (Task 2); `object_name`, `MACHINE_LEASE` (Task 3); `SandboxHost` (Task 7).
- Produces:

```rust
pub struct MachineSpec { pub name: String, pub installation: String, pub backend_id: String,
    pub session_id: String, pub image: String, pub limits: SandboxLimits }
pub enum ExecError { NotStarted(String), OutcomeUnknown(String), Timeout(u64) }

#[async_trait]
pub trait MachineApi: Send + Sync {
    fn kind(&self) -> ExecutionBackendKind;
    fn target(&self) -> String;
    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>>;
    async fn list(&self) -> anyhow::Result<Vec<HostedSandbox>>;
    async fn create(&self, spec: &MachineSpec) -> anyhow::Result<()>;      // leaves it stopped
    async fn start(&self, sandbox: &HostedSandbox) -> anyhow::Result<()>;  // returns once commands work
    async fn stop(&self, sandbox: &HostedSandbox) -> anyhow::Result<()>;
    async fn delete(&self, sandbox: &HostedSandbox) -> anyhow::Result<()>;
    async fn set_ended_at(&self, sandbox: &HostedSandbox, at: Option<DateTime<Utc>>) -> anyhow::Result<()>;
    /// The script is one argument; `stdin` is the payload.
    async fn run(&self, sandbox: &HostedSandbox, command: SandboxCommand<'_>) -> anyhow::Result<SandboxOutput>;
}
pub struct MachineBackend; // new(api, descriptor, installation, storage, resolver); ExecutionBackend + SandboxHost

pub fn marked(script: &str, code: &str) -> String;
pub fn read_marks(output: SandboxOutput, code: &str) -> Result<SandboxOutput, ExecError>;
pub fn env_file(secrets: &[ResolvedSecret]) -> anyhow::Result<String>;
```

`marked` writes `<code> start` and `<code> exit <n>` as separate lines on standard error. `code` is 32 random hex digits per call.

- [ ] **Step 1: Write the failing tests** on `FakeMachines`:

| Test | Asserts |
| --- | --- |
| `the_first_call_creates_and_starts_one_machine` | Order: create, start, environment, watchdog, command. The next call sends only its command |
| `parallel_first_calls_create_one_machine` | 8 at once: one `create` |
| `a_stopped_machine_is_started_not_created` | `start`, no `create`; environment and watchdog are set up again |
| `a_changed_image_keeps_the_machine` | No delete, no create |
| `a_failed_start_after_create_deletes_the_machine` | Deleted, because it is new and empty; an existing one is never deleted |
| `a_missing_credential_creates_nothing` | Error names it; no call |
| `credentials_travel_on_stdin` | The value is in a `stdin`, and in no script or create call |
| `the_env_file_survives_any_value` | Real `sh`: values with quotes, newline, `$` and backtick read back unchanged; a name that is no shell variable name is an error naming it |
| `marks_give_the_exit_code` | Real `sh`: exit 0, 3 and 255; user output on both streams unchanged, also without a final newline |
| `no_start_mark_means_not_started` | `NotStarted`; the call is tried once more |
| `a_start_mark_alone_means_unknown` | `OutcomeUnknown`; one run only |
| `a_forged_mark_is_ignored` | Output with another code stays in the output |
| `cleanup_stops_then_deletes` | The `cleanup_pass` cases of Task 7 for archived and ended, through `MachineBackend` |
| `nothing_runs_on_the_host` | Every failure: the tool's own `execute` is never called |

- [ ] **Step 2: Run them; expect compile failure.**
- [ ] **Step 3: Implement** spec 15.3 and 15.4. Write the environment to `/run/codemason/env` with `umask 077`, and have each command read it before it runs. Start the watchdog detached with `setsid`, holding its process id in `/run/codemason/watchdog.pid`, so a second start does nothing. Reuse the per-session lock, 60 s failure replay and lease rule of Task 5: move them to `hosted/mod.rs` instead of copying them.
- [ ] **Step 4: Run** `-E 'test(test_machine_backend::) + test(test_kubernetes_backend::)'`; expect success.
- [ ] **Step 5: Commit** `feat(backend): add the shared machine backend`

### Task 12: The `lxc` backend

**Files:**
- Create: `crates/codemason-agent/src/backend/incus.rs`
- Modify: the files Task 1 lists (new kind), `crates/codemason-config/src/hosted.rs`, `backend/mod.rs`, `registry.rs`, `hosted/mod.rs` (`connect_host`)
- Test: `crates/codemason-config/tests/test_hosted_config.rs`, `crates/codemason-agent/tests/test_incus.rs`, `tests/test_incus_live.rs`

**Interfaces - produces:**

```rust
// ExecutionBackendKind::Lxc, label "lxc"; BackendConfig gains: pub lxc: Option<LxcBackendConfig>
pub struct LxcBackendConfig { pub remote: String /* "local" */, pub project: Option<String>,
    pub storage_pool: Option<String>, #[serde(flatten)] pub limits: SandboxLimits }
pub struct Incus; // new(&LxcBackendConfig); implements MachineApi
```

Commands, always with an argument list and never through a shell:

| Call | Command |
| --- | --- |
| `list` | `incus list <remote>: --format json` with `--project` when set; keep entries with `user.codemason.session` |
| `create` | `incus init <image> <remote>:<name> -c security.privileged=false -c limits.cpu=.. -c limits.memory=.. -c user.codemason.*=.. -d root,size=..`, with `-s` when set |
| `run` | `incus exec -T <remote>:<name> -- sh -c <script>` |
| others | `incus start`, `incus stop`, `incus delete`, `incus config set` |

- [ ] **Step 1: Write the failing tests** with a scripted `incus` program, as `test_container_backend.rs` does for `podman`:

| Test | Asserts |
| --- | --- |
| `lxc_config_defaults` | `remote` is `local`; `cpu: "500m"` fails `validate()`, naming `cpu` |
| `a_machine_is_always_unprivileged` | Create has `security.privileged=false` |
| `no_host_folder_is_attached` | The only device argument is `root,size=..` |
| `sizes_are_converted` | `10Gi` becomes `10GiB`, `512Mi` becomes `512MiB` |
| `the_list_is_read` | A saved JSON answer: running, stopped, foreign and unlabelled entries |
| `delete_checks_the_owner_first` | Changed installation or session key: error, and no `delete` command |
| `a_value_is_never_an_argument` | No recorded argument contains the credential value |
| `a_missing_program_is_unavailable` | Registry detail names `incus` |
| `the_icon_and_name_exist` | `backend_name` is `LXC container` |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests; expect success.**
- [ ] **Step 5: Live check.** Incus is not installed on this computer: ask the user for a host, do not install it unasked. `test_incus_live.rs` is `#[ignore]`, reads `CODEMASON_TEST_INCUS_REMOTE`, and deletes only what it created. Confirm what the documentation left open: `incus exec -T` passes standard input, keeps the two output streams apart, and leaves a detached watchdog running; the JSON field names; `poweroff` gives state `Stopped`. Save the real JSON answer as the fixture of `the_list_is_read`. Then run the acceptance points of spec 17 for LXC.
- [ ] **Step 6: Repeat Task 10**, documenting that `incus-admin` membership amounts to root.
- [ ] **Step 7: Commit** `feat(backend): add the lxc backend`

---

## Pull request 4: Proxmox

### Task 13: The Proxmox API client

**Files:**
- Create: `crates/codemason-agent/src/backend/proxmox/{mod.rs, api.rs}`
- Modify: `crates/codemason-config/src/hosted.rs`
- Test: `crates/codemason-config/tests/test_hosted_config.rs`, `crates/codemason-agent/tests/test_proxmox_api.rs`, `tests/test_proxmox_live.rs`

**Interfaces - produces:**

```rust
pub struct ProxmoxBackendConfig { pub api_url: String, pub token_credential: String,
    pub ca_certificate: Option<String>, pub node: String, pub pool: String, pub storage: String,
    pub bridge: String, #[serde(flatten)] pub limits: SandboxLimits }

pub struct ProxmoxApi; // new(&ProxmoxBackendConfig, token: String)
pub struct Container { pub vmid: u32, pub node: String, pub hostname: String, pub running: bool,
    pub record: Record }
pub struct Record { pub installation: String, pub session: String, pub backend: String,
    pub ended_at: Option<DateTime<Utc>> }   // one JSON line in the description
impl ProxmoxApi {
    pub async fn containers(&self) -> anyhow::Result<Vec<Container>>;
    pub async fn create(&self, spec: &MachineSpec, public_key: &str) -> anyhow::Result<Container>;
    /// Re-reads the record of `vmid` and fails unless it equals `expected`.
    pub async fn confirm(&self, vmid: u32, expected: &Record) -> anyhow::Result<Container>;
    pub async fn start(&self, c: &Container) -> anyhow::Result<()>;
    pub async fn stop(&self, c: &Container) -> anyhow::Result<()>;
    pub async fn delete(&self, c: &Container) -> anyhow::Result<()>;
    pub async fn set_record(&self, c: &Container, record: &Record) -> anyhow::Result<()>;
    pub async fn address(&self, c: &Container) -> anyhow::Result<Option<IpAddr>>;
}
```

- [ ] **Step 1: Confirm the open points on a real node, first.** Ask the user for a test pool and token. Read-only calls come before any create. Settle: the paths and answers for the next free id, pool members and task status; the form of `ssh-public-keys`; what a used id returns; whether deleting a container deletes its disk; the exact privileges for spec 16.4; whether the standard Debian template starts an SSH server that accepts a root key. Correct the spec where the answer differs. Save the answers, without names, addresses or tokens, as test fixtures.
- [ ] **Step 2: Write the failing tests** against a local `axum` server on `127.0.0.1` that serves the fixtures. A `#[doc(hidden)]` constructor allows `http` for it:

| Test | Asserts |
| --- | --- |
| `http_is_refused` | `validate()` names `api_url` |
| `the_token_is_only_in_the_header` | `Authorization: PVEAPIToken=..`; not in a URL, an error or `Debug` text |
| `only_our_containers_are_listed` | Pool with ours, a `cdmn-` one without a record, and others: one entry |
| `create_is_unprivileged_and_in_the_pool` | `unprivileged=1`, `onboot=0`, `pool`, `rootfs`, `net0` with bridge and DHCP |
| `a_taken_id_is_tried_again` | Twice taken, then free: success. Five times: error |
| `a_failed_task_reports_its_reason` | The task's exit text is in the error |
| `a_failed_create_leaves_nothing` | Delete is sent for the new id, only after `confirm` |
| `a_reused_id_is_left_alone` | The record changed between list and call: `stop` and `delete` fail and send no change |
| `a_moved_container_is_found` | Pool now names another node: the next call goes there |
| `our_line_leaves_other_text_alone` | `set_record` keeps other text in the description |

- [ ] **Step 3: Run them; expect compile failure.**
- [ ] **Step 4: Implement** with `reqwest`, adding `ca_certificate` as a root certificate. `stop` and `delete` call `confirm` themselves, so no caller can skip it. Poll tasks every second, up to 300 s.
- [ ] **Step 5: Run the tests; expect success. Remove `confirm` from `delete`, see `a_reused_id_is_left_alone` fail, restore.**
- [ ] **Step 6: Commit** `feat(backend): add the proxmox api client`

### Task 14: The `proxmox` backend

**Files:**
- Create: `crates/codemason-agent/src/backend/proxmox/ssh.rs`
- Modify: `backend/proxmox/mod.rs` (implements `MachineApi`), the files Task 1 lists (new kind), `backend/mod.rs`, `registry.rs`, `hosted/mod.rs` (`connect_host`)
- Test: `crates/codemason-agent/tests/test_proxmox_backend.rs`, `tests/test_proxmox_live.rs`

**Interfaces - produces:**

```rust
// ExecutionBackendKind::Proxmox, label "proxmox"
pub struct SshKeys; // ensure(dir: &Path) -> anyhow::Result<Self>; public_key(&self) -> &str
pub fn ssh_arguments(keys: &SshKeys, name: &str, address: IpAddr, script: &str) -> Vec<OsString>;
```

- [ ] **Step 1: Write the failing tests** with a scripted `ssh` program and the server of Task 13:

| Test | Asserts |
| --- | --- |
| `the_key_is_private` | Mode 0600 in a 0700 folder; a second `ensure` keeps the key |
| `the_users_ssh_setup_is_not_used` | Arguments contain `-F` with an empty configuration, `IdentitiesOnly=yes`, `IdentityAgent=none`, `ForwardAgent=no`, `BatchMode=yes` |
| `the_host_key_is_pinned_by_name` | Own `UserKnownHostsFile`, `HostKeyAlias=<name>`, `StrictHostKeyChecking=accept-new` |
| `a_changed_host_key_fails` | The error says so; no command is repeated |
| `no_address_names_the_bridge` | After 120 s, the text of spec 16.5 |
| `no_ssh_answer_names_the_address` | The text of spec 16.5 |
| `the_token_never_reaches_a_sandbox` | Not in the environment file, even if `credentials` names it: that is a config error |
| `a_value_is_never_an_argument` | As in Task 12 |
| `a_missing_ssh_program_is_unavailable` | Registry detail names `ssh` or `ssh-keygen` |

- [ ] **Step 2: Run them; expect failure.**
- [ ] **Step 3: Implement.** Keys and known hosts live in codemason's data folder, under `ssh/<installation id>/`. Deleting a sandbox removes its known-hosts line. `ssh` joins its command arguments with spaces for the remote shell, so send `sh -c` with the script quoted by `sq` from Task 2.
- [ ] **Step 4: Run the tests; expect success.**
- [ ] **Step 5: Run the acceptance points of spec 17** on the user's test pool, and note each result. Point 13 needs two nodes; say so if there is only one.
- [ ] **Step 6: Repeat Task 10**, documenting the token setup of spec 16.4, the template's needs and the first-connection limit of 16.3.
- [ ] **Step 7: Commit** `feat(backend): add the proxmox backend`

## Spec coverage

| Spec | Task |
| --- | --- |
| 7.1 configuration | 1, 6 |
| 7.2 objects, 7.3 security | 3 |
| 7.4 start, 7.5 tools | 2, 4, 5 |
| 7.6 idle timeout | 3, 5, 11 |
| 7.7 cleanup | 7, 11 |
| 7.8 dialog and `/sandboxes` | 8, 9 |
| 7.9 elsewhere, 8 permissions | 1, 4, 6, 9, 12, 14 |
| 9 security, 10 failures | 3, 4, 5, 7 |
| 13 acceptance | 10 |
| 15 LXC | 11, 12 |
| 16 Proxmox | 13, 14 |
| 17 acceptance | 12, 14 |
