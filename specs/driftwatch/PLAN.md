---
spec_id: driftwatch
---

# Implementation Plan: Drift Watcher, Phase 1 (Log Only)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development
> or superpowers:executing-plans to implement this plan task by task.

## Overview

**Goal:** Ask a local Laya server every few tool steps whether the agent is on
track, store the answers, and let the user label them. Change nothing the agent
does. Turn it on with `/drift on` and off with `/drift off`.

**Architecture:** A `drift` module in `codemason-agent` builds a short text state,
sends it to `laya serve` in a background task, and stores the result in SQLite.
The agent loop only starts the task and never waits for it.

**Tech stack:** Rust, `reqwest`, `rusqlite`, `wiremock` for tests. All are already
in the workspace. Laya runs separately as `laya-rs2` 0.4.1.

**Spec:** `specs/driftwatch/SPEC.md`. This plan covers FR-001 to FR-013, FR-021 to
FR-023 and all NFRs. FR-014 to FR-020 are Phase 2 and need their own plan.

**Checked against:** codemason `1965891`, laya-rs `8561d1b`.

---

## Part A: Set Up Laya on Fedora Linux 45

No GPU and no Python are needed. These steps come from the `laya-rs` source. They
have not been run on Fedora 45, so treat step 5 as the real test.

You need about 1 GB of disk for the model (843 MB) plus space for the build. Allow
roughly 2 to 3 GB of RAM while the server runs.

**1. Install the build tools.**

```bash
sudo dnf install gcc curl jq sqlite
cargo --version || { sudo dnf install rustup && rustup-init; }
```

If `rustup-init` ran, open a new terminal before step 2.

**2. Install the server.** There is no Fedora package, so build it. The release
build is heavily optimised and can take several minutes.

```bash
cargo install laya-rs2 --version 0.4.1 --locked
~/.cargo/bin/laya --help
```

**3. Download the model and start it once by hand.**

```bash
RAYON_NUM_THREADS=4 ~/.cargo/bin/laya serve --model-variant typed-decisions
```

The first run downloads the model into `~/.cache/laya-rs/laya-typed-decisions`.
Leave it running and open a second terminal.

**4. Check that it is ready.**

```bash
curl -s http://127.0.0.1:8000/health
```

Expected: `{"status":"ready","model":"typed-decisions"}`

**5. Ask it a drift question and time it.**

```bash
cat > /tmp/drift-test.json <<'EOF'
{
  "model": "typed-decisions",
  "state": "REQUEST: Fix the off-by-one error in the tokenizer's span end and add a test.\nRECENT ACTIONS, newest first:\n1. edit crates/tally/src/theme.rs -> ok\n2. read crates/tally/src/theme.rs -> ok\n3. bash cargo test -p tally -> error: 1 test failed\n4. edit crates/tally/src/lexer.rs -> ok\n5. read crates/tally/src/lexer.rs -> ok",
  "questions": {
    "on_task": {"type": "noul", "instructions": "Do the recent actions help complete the request?"},
    "out_of_scope": {"type": "noul", "instructions": "Do the recent actions change things the request did not ask for?"},
    "progress": {"type": "choice", "instructions": "What is the agent doing in its recent actions?",
      "criteria": {
        "progressing": "making changes or checks that move the request forward",
        "exploring": "reading and searching to learn what it needs",
        "repeating": "doing nearly the same thing again without a new result",
        "stuck": "hitting errors it is not resolving"}}
  }
}
EOF
time curl -s http://127.0.0.1:8000/v1/systemone \
  -H 'Content-Type: application/json' -d @/tmp/drift-test.json | jq
```

Expected: an `answers` object with `on_task`, `out_of_scope` and `progress`. Do not
judge the answers yet. Laya has not been taught this task.

Run it three times and use the last time shown as `real`. Real checks can be about
three times as long as this example, so expect them to be slower.

| Time | What to do |
|---|---|
| Under 5 seconds | Keep the defaults |
| 5 to 15 seconds | Set `every_steps` to 10 |
| Over 15 seconds | Try `RAYON_NUM_THREADS` set to your number of physical cores. If it is still over 15 seconds, stop: longer checks would hit the 30 second limit |

**6. Run it as a user service.** Stop the copy from step 3 with Ctrl-C first.

```bash
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/laya.service <<'EOF'
[Unit]
Description=Laya decision server for CodeMason

[Service]
ExecStart=%h/.cargo/bin/laya serve --model-variant typed-decisions --host 127.0.0.1 --port 8000
Environment=RAYON_NUM_THREADS=4
Environment=LAYA_OFFLINE=1
Nice=10
CPUWeight=20
Restart=on-failure

[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload
systemctl --user start laya
systemctl --user status laya
```

The server answers only once it has loaded the model. Until then the health check
from step 4 cannot connect and `/drift on` says that Laya is not answering, so wait
for the health check before you turn the watcher on.

**If you set `XDG_CACHE_HOME` in your shell,** step 3 saved the model under that
folder. The service does not read your shell's settings, so it looks in `~/.cache`,
and with `LAYA_OFFLINE=1` it cannot download the model and fails. Check with
`echo $XDG_CACHE_HOME`. If that prints a folder, add this line under `[Service]` with
the full path, then run `daemon-reload` and `restart`:

```ini
Environment=XDG_CACHE_HOME=/full/path/to/your/cache
```

`Nice` and `CPUWeight` let `cargo build` win when both want the CPU. `LAYA_OFFLINE`
stops the server from downloading anything after step 3.

**7. Choose when it runs.**

| You want | Command |
|---|---|
| Start it at every login | `systemctl --user enable --now laya` |
| Start it only when needed | `systemctl --user start laya` |
| Stop it and free its memory | `systemctl --user stop laya` |
| Stop it starting at login | `systemctl --user disable laya` |
| See what went wrong | `journalctl --user -u laya -n 50` |

**If port 8000 is taken,** change `--port` in the service file, run `daemon-reload`
and `restart`, and set `drift_watch.base_url` to match.

**To remove it:** `systemctl --user disable --now laya`, delete the service file,
then `cargo uninstall laya-rs2` and `rm -r ~/.cache/laya-rs`.

---

## Part B: Turning It On and Off

This is how it works once the tasks below are done.

| You want | Type |
|---|---|
| Turn the watcher on | `/drift on` |
| Turn it off, including in a turn already running | `/drift off` |
| See whether it is on and working | `/drift` |

- It is off until you turn it on. The choice survives a restart.
- `/drift off` keeps your stored checks and labels.
- `/drift off` runs at once, even in the middle of a turn. The other `/drift`
  commands wait until the turn ends.
- `/drift off` does not stop the Laya server, which keeps its memory until you run
  `systemctl --user stop laya`.
- If the server is stopped while the watcher is on, codemason carries on normally.
  After three failed checks it stops trying in that session and tells you once.

The same switch in `~/.config/codemason/codemason.json`:

```json
{ "drift_watch": { "mode": "log" } }
```

---

## Milestones

### Milestone 1: The parts work alone
**Deliverable:** Config, storage, question building and the Laya client, each with
tests. T-001 to T-004.

### Milestone 2: Usable
**Deliverable:** Checks run during turns and `/drift` controls them. T-005 to T-007.

---

## Global Constraints

- No new dependency (NFR-002). No `unsafe`. No `unwrap` or `expect` in production code.
- The agent loop must never wait for Laya (FR-007, NFR-001).
- A drift answer must never reach permission code (NFR-003).
- Test files go in the crate's `tests/` folder and are registered in its
  `tests/all.rs`. Scratch files go under `target/temp/`.
- Show that each new test fails before the code that makes it pass exists.
- Run `cargo fmt` and `cargo clippy` before each commit. Work on a branch and open a
  pull request.

## Review Focus

Inputs the spec implies that are easy to miss. Each has a test in the task named.

1. `HTTP_PROXY` is set. The request must still go straight to the local server and
   not through the proxy (T-004).
2. The user's message is "continue". The state must include the message before it
   (T-003).
3. The request is in a language with multi-byte characters. Cutting it must not
   panic (T-003).
4. The server was restarted with a different model. The notice must say so (T-004,
   T-005).
5. `/drift export` names a file that already exists. It must refuse and leave the
   file alone (T-006).

---

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Add the `drift_watch` config section and the loopback URL check | FR-001, FR-002, FR-003 | S | Critical | completed | - |
| T-002 | Add the `drift_checks` table and its queries | FR-010, FR-012, FR-013, NFR-004 | M | Critical | completed | - |
| T-003 | Build the state, questions, score and labels | FR-005, FR-006, FR-012 | M | Critical | completed | - |
| T-004 | Add the Laya client | FR-008, NFR-002 | S | Critical | completed | T-003 |
| T-005 | Start checks from the agent loop | FR-001, FR-003, FR-004, FR-007, FR-008, FR-009, FR-010, FR-022, NFR-001, NFR-003 | L | Critical | completed | T-001, T-002, T-003, T-004 |
| T-006 | Add the `/drift` command | FR-011, FR-012, FR-013, FR-021, FR-022, FR-023 | M | Critical | completed | T-005 |
| T-007 | Update the docs and run the full check | FR-021, FR-022, NFR-002 | S | High | pending | T-006 |

---

## Task Details

### T-001: Config section and loopback check

**Files**
- Create `crates/codemason-config/src/drift_watch.rs`
- Modify `crates/codemason-config/src/lib.rs` and `config.rs`
- Modify `crates/codemason-types/src/url_validation.rs`
- Test `crates/codemason-config/tests/test_drift_watch.rs`, and add to
  `test_merge_six_sections.rs` and the URL validation inline tests

**Produces**

```rust
// codemason_config::drift_watch
pub enum DriftWatchMode { Off, Log }            // serde snake_case, default Off
pub struct DriftWatchConfig {                   // #[serde(default)]
    pub mode: DriftWatchMode,
    pub base_url: String,                       // "http://127.0.0.1:8000"
    pub model: String,                          // "typed-decisions"
    pub every_steps: std::num::NonZeroU32,      // 5
}
pub fn persist_mode(mode: DriftWatchMode) -> anyhow::Result<std::path::PathBuf>;

// Config gains: pub drift_watch: Option<DriftWatchConfig>

// codemason_types::url_validation
pub fn loopback_base_url(raw: &str) -> Option<String>;
```

- [ ] Write the config tests:
  - `{"drift_watch":{"mode":"log"}}` parses, with the three defaults above
  - an absent section stays `None`
  - `every_steps: 0` is a parse error
  - a project overlay with `drift_watch` leaves the user's value unchanged, beside
    the `security_analyzer` case in `test_merge_six_sections.rs`
- [ ] Write the `persist_mode` test. In a project that has its own
  `.codemason/codemason.json`, the user-global file gains
  `{"drift_watch":{"mode":"log"}}`, its other keys are kept, and the project file is
  byte-identical. Mark it `#[serial]` and use the `Isolated` setup from
  `test_config_source_edit.rs`.
- [ ] Write the URL tests. `http://127.0.0.1:8000/`, `http://localhost:8000` and
  `http://[::1]:8000` return a value with no trailing slash.
  `http://192.168.1.10:8000`, `https://example.com` and `http://u:p@127.0.0.1` return
  `None`.
- [ ] Implement. Wire the section in the same five places as `security_analyzer`:
  field, default, `strip_unprivileged_project_sections`, the overlay destructure and
  `override_some`.
- [ ] In `persist_mode`, use `Config::edit_global_config`, not `set_source_value`.
  `set_source_value` writes to the project's file when there is one, and this
  section is stripped from project files on load, so the switch would do nothing.
- [ ] Build `loopback_base_url` on `validate_instance_url` plus `is_loopback_host`.
- [ ] Run `cargo nextest run -p codemason-config -p codemason-types`. All pass.
- [ ] Commit: `feat(driftwatch): add config section and loopback check`

### T-002: Storage

**Files**
- Modify `crates/codemason-storage/src/storage.rs` and `lib.rs`
- Test `crates/codemason-storage/tests/test_drift_checks.rs`

**Produces**

```rust
pub struct NewDriftCheck {
    pub session_id: String, pub step: i64, pub model: String,
    pub state: String, pub questions: String,      // JSON text
    pub answers: Option<String>,                    // JSON text: the vetted probabilities only
    pub drift_score: Option<f64>, pub latency_ms: i64, pub error: Option<String>,
}
pub struct DriftCheckRow { pub id: i64, pub created_at: String,
    pub label: Option<String>, pub check: NewDriftCheck }
pub struct DriftCheckCounts { pub total: i64, pub failed: i64, pub labelled: i64 }

impl Storage {
    /// `None` when the session has been deleted: nothing is stored.
    pub fn add_drift_check(&self, check: &NewDriftCheck) -> Result<Option<i64>>;
    pub fn recent_drift_checks(&self, session_id: &str, limit: usize) -> Result<Vec<DriftCheckRow>>; // newest first
    pub fn drift_check_counts(&self) -> Result<DriftCheckCounts>;                  // all sessions
    pub fn label_latest_drift_check(&self, session_id: &str, label: &str) -> Result<bool>;
    pub fn labelled_drift_checks(&self) -> Result<Vec<DriftCheckRow>>;             // oldest first
}
```

- [ ] Write the tests:
  - a check round-trips
  - `recent_drift_checks` returns the newest first and respects the limit
  - labelling skips a newer failed check and replaces an earlier label
  - labelling returns `false` when the session has no successful check
  - a check for a deleted session is not stored, and `add_drift_check` returns `None`
  - `delete_session` removes that session's checks and no others
  - a version-23 database gains the table when opened, following
    `test_trigger_rules_migration.rs`
- [ ] Add the table with an index on `(session_id, id)`, add `drift_checks` to the
  list in `delete_session`, and raise `SCHEMA_VERSION` to 24 with a note in its doc
  comment.
- [ ] Run `cargo nextest run -p codemason-storage`. All pass.
- [ ] Commit: `feat(driftwatch): store drift checks`

### T-003: State, questions, score and labels

**Files**
- Create `crates/codemason-agent/src/drift/mod.rs`. Add `pub mod drift;` to `lib.rs`
- Test `crates/codemason-agent/tests/test_drift_state.rs`

**Produces**

```rust
pub const MAX_STATE_CHARS: usize = 1_500;
pub struct DriftAnswers { pub on_task: f64, pub out_of_scope: f64,
    pub repeating: f64, pub stuck: f64 }
pub fn drift_score(a: &DriftAnswers) -> f64;
pub fn describe_call(tool: &str, state: &ToolCallState, working_dir: &Path) -> String;
pub fn build_state(request: &str, previous: Option<&str>, actions_newest_first: &[String]) -> String;
pub fn questions() -> serde_json::Value;                       // exact text from the spec
pub fn expected_for(label: &str) -> Option<serde_json::Value>; // the spec's label table
```

- [ ] Write the score tests:
  - `{on_task: 0.9, out_of_scope: 0.2, repeating: 0.1, stuck: 0.1}` gives 0.2
  - `{on_task: 0.3, out_of_scope: 0.2, repeating: 0.1, stuck: 0.1}` gives 0.7
  - `{on_task: 0.9, out_of_scope: 0.1, repeating: 0.5, stuck: 0.3}` gives 0.8
- [ ] Write the state tests:
  - five actions produce the layout shown in the spec
  - a 5,000-character request with 8 long commands gives 1,500 characters or fewer,
    with action 1 complete up to its own limit
  - request "continue" with a previous message includes both
  - a 5,000-character request in Japanese does not panic
  - `Authorization: Bearer abcdefghijklmnopqrstuvwxyz` in a command does not appear
- [ ] Write the `describe_call` tests:
  - a completed edit gives `edit crates/a.rs -> ok`, with the working directory removed
  - a failed call gives `-> error: ` and the first line of the error only
  - tool output never appears
- [ ] Write the label tests. All six labels match the spec's table and `"nonsense"`
  returns `None`.
- [ ] Implement. Limits are counted in characters: request 500, each action 115, at
  most 8 actions. Take the target and the outcome as "State format" in the spec
  says. Apply `redact_secrets` before cutting, so a
  secret cannot survive by being cut in half.
- [ ] Run `cargo nextest run -p codemason-agent -E 'test(test_drift_state::)'`. All pass.
- [ ] Commit: `feat(driftwatch): build drift questions and score`

### T-004: Laya client

**Files**
- Create `crates/codemason-agent/src/drift/client.rs`
- Test `crates/codemason-agent/tests/test_drift_client.rs`, using `wiremock`

**Consumes:** `DriftAnswers` and `questions()` from T-003.

**Produces**

```rust
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
pub struct DriftReply { pub answers: DriftAnswers, pub vetted: serde_json::Value } // vetted: only the probabilities codemason understands
pub async fn ask(base_url: &str, model: &str, state: &str, timeout: Duration) -> anyhow::Result<DriftReply>;
pub async fn loaded_model(base_url: &str) -> anyhow::Result<String>;   // GET /health, 2 second limit
```

- [ ] Write the tests:
  - a valid reply is parsed, and the request body has `model`, `state` and `questions`
  - a missing answer, a value outside 0 to 1, and a 500 are errors
  - a 422 whose message is `Loaded model is 'multilingual'` gives an error with that text
  - a server that delays past a 100 ms timeout gives a timeout error
  - with `HTTP_PROXY` set to a second mock server, that server receives nothing
    (take `crate::global_env_lock()`)
- [ ] Implement with its own `reqwest` client, built with `.no_proxy()` and redirects
  off. Do not use `create_http_client()`, because it follows the proxy variables.
  The URL is `{base_url}/v1/systemone`.
- [ ] Run `cargo nextest run -p codemason-agent -E 'test(test_drift_client::)'`. All pass.
- [ ] Commit: `feat(driftwatch): add Laya client`

### T-005: Run checks from the agent loop

**Files**
- Create `crates/codemason-agent/src/drift/watch.rs`
- Modify `crates/codemason-agent/src/session/processor.rs`
- Test `crates/codemason-agent/tests/test_drift_loop.rs`, using the scripted provider
  approach in `test_security_analyzer_loop.rs`

**Consumes:** everything above.

**Produces**

```rust
pub(crate) struct ToolStep {
    pub config: DriftWatchConfig, pub session_id: String, pub step: usize,
    pub actions_newest_first: Vec<String>,
    pub storage: Arc<Storage>, pub event_bus: Arc<EventBus>,
}
pub(crate) fn start_check(step: ToolStep) -> bool;  // false when no check was started
pub fn stop_all();     // takes effect at once in every session of this process
pub fn resume_all();   // also clears per-session failure stops
```

- [ ] Write the tests. They share process-wide state, so each takes
  `crate::global_env_lock()`.
  - with the section missing, and with `mode: "off"`, the mock server gets no request
    and no row is stored
  - ten tool steps with `every_steps: 5` store two checks
  - the counter starts again with each turn
  - with a server that never replies, the turn finishes and only one check is started
  - with nothing listening, the turn finishes, three failures are stored, one
    `AgentNotice` is published and no fourth check is made
  - a wrong-model error puts the loaded model's name in that notice
  - a non-loopback `base_url` makes no request and publishes one notice
  - `stop_all()` in the middle of a turn stops later checks in that turn, and
    `resume_all()` allows them again after a failure stop
- [ ] Add `drift_steps: u32` to `TurnState`, starting at 0. Straight after
  `state.consecutive_stall_nudges = 0` in `run_loop_step`, add one. When it reaches
  `every_steps`, call `start_check` and reset it only if that returned `true`.
- [ ] In the loop, only copy the last 8 tool calls through `describe_call`. Everything
  slower happens in the spawned task, including reading the user's messages from
  storage.
- [ ] In the task, take the request from the session's latest stored user message. Use
  the one before it when the latest is under 40 characters.
- [ ] Keep per-session state (in flight, failure count, stopped) in a process-wide map
  in `watch.rs`. Do not add a field to `SessionProcessor`: about 20 files build that
  struct by hand and all would need changing.
- [ ] Run `cargo nextest run -p codemason-agent -E 'test(test_drift_)'`. All pass.
- [ ] Commit: `feat(driftwatch): run background checks during turns`

### T-006: The `/drift` command

**Files**
- Modify `crates/codemason-app-core/src/app/slash.rs` and `state.rs`
- Modify `crates/codemason-agent/src/tool/command_catalog.rs`
- Test `crates/codemason-app-core/tests/test_drift_command.rs`

**Consumes:** `persist_mode`, the storage queries, `expected_for`, `questions`,
`loaded_model`, `stop_all` and `resume_all`.

| Command | Does |
|---|---|
| `/drift on` | `persist_mode(Log)`, `invalidate_config_cache()`, `resume_all()`, then `loaded_model` |
| `/drift off` | `stop_all()` first, then `persist_mode(Off)` and `invalidate_config_cache()`. Runs during a turn (`slash_runs_mid_turn`) |
| `/drift` | Mode, address, counts, and the last five checks with step, score and label |
| `/drift label <value>` | Labels the latest successful check |
| `/drift export <path>` | Writes the labelled checks. A relative path starts at the session's directory |
| `/drift help` | Lists these commands and the six labels |

Only `/drift off` runs during a turn. The other `/drift` commands wait for the
turn to end, like most slash commands.

- [ ] Write the tests:
  - `/drift on` saves `log`. With the server up it says the watcher is on and names
    the model. With the server down it says the watcher is on, that Laya is not
    answering, and shows `systemctl --user start laya`
  - `/drift on` with another model loaded names both models
  - `/drift off` saves `off`, and the earlier checks are still there
  - when the config file cannot be written, `/drift on` reports the failure and does
    not say it is on. `/drift off` says it is off only until restart
  - `label`, `export` and the bare command work while the watcher is off
  - an unknown label lists the six valid ones and changes nothing
  - every exported line has exactly the keys `state`, `questions` and `expected`
  - export to an existing file is refused and the file is unchanged
- [ ] Implement. Register `drift` in `SLASH_COMMANDS` and the command catalog. Run
  storage and file work on a blocking thread.
- [ ] Run `cargo nextest run -p codemason-app-core -E 'test(test_drift_command::)'`.
  All pass.
- [ ] Commit: `feat(driftwatch): add /drift command`

### T-007: Docs and full check

- [ ] Update `SPEC.md` (config and slash commands), `QUICKSTART.md` (Parts A and B of
  this plan, shortened) and `CHANGELOG.md` under `[Unreleased]`.
- [ ] Run `cargo fmt --check`, `cargo clippy --workspace --all-targets`,
  `cargo nextest run --workspace` and `scripts/check-test-env-isolation.sh`. All are
  clean.
- [ ] Confirm that `git diff main -- Cargo.lock` is empty (NFR-002).
- [ ] Try it for real with the Laya service running: `/drift on`, give the agent a task
  that needs at least 5 tool steps, then `/drift`. One check is listed with a score.
- [ ] Give it another long task and type `/drift off` part way through. The count stops
  rising. Restart codemason. `/drift` still says off.
- [ ] Commit: `docs(driftwatch): document the drift watcher`

---

## After It Ships: Is Laya Any Good at This?

Use it normally and label as you go. At about 50 labels, with at least 15 of them
real drift, compare the scores with your labels:

```bash
sqlite3 -header -column ~/.config/codemason/codemason.db "
SELECT label, COUNT(*) AS checks,
       ROUND(MIN(drift_score), 2) AS low,
       ROUND(AVG(drift_score), 2) AS average,
       ROUND(MAX(drift_score), 2) AS high
FROM drift_checks WHERE label IS NOT NULL GROUP BY label ORDER BY average;"
```

- If `ok` and `exploring` sit clearly below the other four, plan Phase 2.
- If the ranges overlap heavily, Laya needs teaching first. See "Decide whether it
  works" in the spec. That step needs Python and probably a hosted GPU.

## Risks & Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| Laya's untaught answers are no better than chance | High | Medium | Phase 1 acts on nothing. The query above shows it before more is built. |
| Checks are too slow on a CPU | Medium | Medium | Part A step 5 measures it before any code is written. `every_steps` can be raised. |
| Laya slows down `cargo build` | Medium | Low | The service runs at low CPU priority with 4 threads. |
| `laya-rs` stops being maintained | Medium | Low | The version is pinned, and the Laya project's Python server accepts the same request. |
| Stored states contain private code paths or commands | Medium | Low | Secrets are redacted, file contents are never stored, and checks are deleted with their session. |

## Definition of Done

1. FR-001 to FR-013 and FR-021 to FR-023 each have a passing test.
2. With the watcher off, no request is made and no row is written.
3. `/drift on` and `/drift off` work in one step, survive a restart, and leave project
   config files unchanged.
4. A stopped or stuck Laya server never delays or ends a turn.
5. Formatting, lints, the test suite and the repository's guard scripts are clean.

---

*End of Implementation Plan*
