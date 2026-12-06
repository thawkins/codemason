# Code Audit Report

**Project**: Rust 2024 Cargo workspace - `codemason` AI coding agent (root `codemason`/`cdmn` binary plus 19 library crates under `crates/`), `tracing` logging, `cargo nextest` with one consolidated `tests/all.rs` binary per crate
**Scope**: Auto-fix feature first (`crates/codemason-agent/src/autofix.rs`, `src/tool/autofix_add.rs`, `src/tool/autofix_status.rs`, `src/project/requests.rs`, `crates/codemason-app-core/src/app/autofix.rs`, `src/autofix_panel.rs`, `crates/codemason-gui/src/panels/autofix.rs`), then project-wide items
**Findings**: 59 total (2 high, 22 medium, 35 low)

**Implementation status (this pass).** Done and verified: both High items, all
three security Mediums (comment/title redaction, same-origin redirect policy,
origin guards on `GitHubClient::get` and `GitLabClient::get_paged`), every
logging Medium/Low on the poll and merge paths, and these duplication and
standards items:

- the shared trigger-kind wording table (`codemason_types::autofix_text`, now
  also holding `WAITING_FACT`, `AUTOMERGE_FACT` and `ARCHIVED_FACT`), read by the
  enum, the stored problem labels, the panel, the session row, the status line
  and the prompt
- `request_label` reuse, `WatcherHeartbeat::state_word`, `strutil::short_prefix`
  (3 sites), `strutil::floor_char_boundary`, `NOT_BOUND`, `closed_note`,
  `attempt_count`/`attempt_counts` (the attempt-count read+log loop, 3 copies),
  `write_bound_setting` + `wake_autofix` (the bind/toggle preamble),
  `AutofixRow::location`/`lead_facts`/`trail_facts` (the request-card facts, one
  source for the app-core text line and the GUI card), `count_rows` +
  `count_phrase` (the two count lines), `RequestNoun::url_marker` (the forge URL
  suffix table), one `AutofixMode` import path, `_source_path`, the leftover
  debugging comment, a masked `LaunchEnv` `Debug`, and the `.gitignore` key-file
  patterns
- naming: `sidebar.bound` -> `bound_paused` with `is_bound`/`is_autofix_paused`
  accessors, `PrState`/`PrBadge`/`pr_badge`/`pr_colour` ->
  `RequestState`/`RequestBadge`/`request_badge`/`request_colour`, `report` ->
  `render` (text) in both Auto-fix tools with `json_report` for the JSON
- `merge_request` returns `Result<MergeOutcome, FetchError>` like every sibling
  forge call, so a rate-limited merge feeds the per-binding `PollBackoff`; any
  other refusal leaves the poll period alone
- non-ASCII punctuation removed from production comments (em dashes, ellipses,
  a literal `café`/`İ` replaced with the code point it illustrates), 14 files
- `anyhow` 1.0.104 -> 1.0.105 and `uuid` 1.29.1 -> 1.29.3 (patch drift)

New tests: `codemason-types/tests/test_autofix_text.rs`,
`codemason-tools-vcs/tests/test_http_client_origin.rs`, a redaction case in
`codemason-agent/tests/test_autofix_watcher.rs` (shown failing with the fix
reverted), the 2 KiB per-item cut, `delay_until_due` (including the overrun ->
zero edge case), the `MAX_PROBLEMS` cap, the row/binding `is_paused` parity, the
exact `AutofixMode::rank` numbers, and a shared `ToolContext`
(`tests/support/tool_context.rs`) plus a shared `scratch_checkout` fixture
(`codemason-app-core/tests/support/mod.rs`). The misnamed
`test_autofix_watcher_rebind_...` is renamed, and the re-export-only panel test
is folded into the watcher-default test it duplicated.

Verified: `cargo fmt --check`; clippy on the six touched crates (zero warnings);
`cargo nextest run -p codemason-agent -p codemason-app-core` (6854/6854, 1
skipped), `-p codemason-gui` (1025/1025), `-p codemason-types -p
codemason-storage -p codemason-tools-vcs` (1480/1480), and the guards
`check-security-unwraps`, `check-silent-errors`, `check-dead-code-reasons`,
`check-test-env-isolation`, `check-file-tool-containment` all pass.

**Corrected findings.** The "`std::result::Result` vs `Result`" Medium is *not* a
defect: `crates/codemason-agent/src/project/requests.rs` imports `anyhow::Result`,
so the fully-qualified spelling is required there to name `std`'s `Result` with an
error parameter. Removed from the action list rather than "fixed" into a
`anyhow::Result<T, FetchError>` that would not compile. Likewise the
"`map_or(true, ..)` -> `is_none_or`" Low: all five remaining sites are
`Result::map_or` on a lock, where `is_none_or` does not exist. The "DB read off
the draw thread done three ways" Low is a documented divergence at
`App::refresh_autofix_panel` (a plain thread so a headless `App` with no runtime
still fills its pane), not an oversight.

**Still open**: emoji/non-ASCII glyphs in user-facing strings (a product call),
tests that commit realistically shaped fake tokens (they exercise the redactor,
so changing them would weaken those tests), and the dependency Lows: the
`parking_lot` 0.13 major, `windows-sys` (Windows CI needed), and the transitive
`base64`/`rand`/`getrandom` duplicates. Every Complex item stays open
deliberately: each is a multi-crate migration that needs its own PR.

---

## High Priority

### Duplication

- Trigger-kind wording is duplicated on four surfaces and has already drifted (`TriggerKind::label` says "new review comments or discussion notes", `kind_reason` says "new review comments"; `RequestProblem::labels` and the prompt's `what` are further copies) — `crates/codemason-agent/src/autofix.rs:276` (also `crates/codemason-app-core/src/autofix_panel.rs:376`, `crates/codemason-storage/src/storage.rs:8463`, `crates/codemason-agent/src/autofix.rs:2733`)
- `autofix_add` hand-rolls `format!("{} {}{}", noun.short, noun.sigil, info.number)` instead of calling `autofix::request_label`, the helper documented as "the one label every surface prints", so the tool's label can drift from the panel's and the wake-up prompt's — `crates/codemason-agent/src/tool/autofix_add.rs:594` (and `crates/codemason-agent/src/autofix.rs:526`)

## Medium Priority

### Standards

- `merge_request` returns `Result<MergeOutcome, String>` while every sibling forge call in the same module returns `Result<_, FetchError>`, so a rate-limited or transport-failed merge never becomes `FetchError::RateLimited` and the per-binding `PollBackoff` that `check` drives is bypassed; the failure surfaces only as a once-per-commit "auto-merge failed" notice — `crates/codemason-agent/src/autofix.rs:1500` (and `:2368`, `:2140`)
- The same signature is spelled two ways in one crate: `requests.rs` writes `std::result::Result<T, FetchError>` at 9 sites, `autofix.rs` writes bare `Result<T, FetchError>` at 11 — `crates/codemason-agent/src/project/requests.rs:148` (and `crates/codemason-agent/src/autofix.rs:389`)
- `sidebar.bound: HashMap<String, bool>` stores "bound session -> Auto-fix paused", so every call site reads `bound.get(id) == Some(&true)` to mean *paused*: the field name says the opposite of what the value means — `crates/codemason-app-core/src/sessions_sidebar_state.rs:101` (and `crates/codemason-gui/src/panels/sessions.rs:296`)
- Two names for one concept in one module: `PrState`/`PrBadge`/`PrState::None` against `RequestLanding`, `REQUESTS_LABEL`, `REQUESTS_UNAVAILABLE_TEXT`, `RowRequest` — `crates/codemason-gui/src/panels/sessions.rs:196` (and `:238`, `:224`, `:140`)
- `AutofixMode` is imported from two paths in one crate: the app-core re-export added "so the pane and the rest of the app print the same word" is bypassed by modules importing `codemason_agent::autofix::AutofixMode` directly — `crates/codemason-app-core/src/autofix_panel.rs:32` (and `crates/codemason-app-core/src/app/autofix.rs:21`, `crates/codemason-app-core/src/session_menu.rs:29`)
- The word `report` names opposite things in the two sibling Auto-fix tools: `autofix_add::report` builds user-facing text, while `autofix_status::report` builds JSON and `autofix_status::render` builds the text (the only `render` in `tool/`) — `crates/codemason-agent/src/tool/autofix_add.rs:579` (and `crates/codemason-agent/src/tool/autofix_status.rs:277`, `:102`)
- Non-ASCII characters (em dash, ellipsis) in source comments against the "exclude non-ASCII from comments" rule; 14 files affected — `crates/codemason-config/src/config.rs:1161` (also `crates/codemason-gui/src/shell.rs:730`, `crates/codemason-llm/src/providers/router_client.rs:489`, `crates/codemason-types/src/event/mod.rs:873`, `crates/codemason-connectors/src/descriptor.rs:284`, `crates/codemason-agent/src/session/history.rs:1004`)

### Duplication

- The same attempt-count read loop (`TriggerKind::all` + `autofix_attempts` + warn-on-error) is copied three times — `crates/codemason-agent/src/tool/autofix_status.rs:29`, `crates/codemason-app-core/src/app/autofix.rs:1447`, `crates/codemason-app-core/src/autofix_panel.rs:767`
- The watcher state word (`running`/`stopped`/`never_started`) is derived twice from the same heartbeat; the predicate belongs beside `WatcherHeartbeat::is_live` — `crates/codemason-agent/src/tool/autofix_status.rs:72` (and `crates/codemason-app-core/src/autofix_panel.rs:118`, `crates/codemason-agent/src/autofix.rs:1775`)
- The "not bound to a pull or merge request" error literal is duplicated with drift (one copy drops the `/autofix bind` hint) — `crates/codemason-app-core/src/app/autofix.rs:1159` (also `:1217`, `crates/codemason-app-core/src/app/sessions.rs:1707`)
- The "It is {state}, so there is nothing to watch/merge." note block is copy-pasted three times — `crates/codemason-app-core/src/app/autofix.rs:167` (also `:1178`, `:1239`)
- Short-SHA truncation `chars().take(10)` is hand-rolled in three spots although the workspace already has `codemason_types::strutil::short_prefix` — `crates/codemason-agent/src/autofix.rs:2731` (also `crates/codemason-agent/src/tool/autofix_status.rs:172`, `crates/codemason-app-core/src/app/autofix.rs:1445`)
- `set_session_autofix` and `toggle_session_automerge` share a copy-pasted preamble (bind lookup, write, `sidebar.dirty`, `autofix_wake.notify_one`, "nothing to merge" note) — `crates/codemason-app-core/src/app/autofix.rs:1156` (and `:1217`)
- Request-card fact composition is implemented twice - app-core's `details()` string vs the GUI's `facts()`/`trail_facts()` list - with the same flags and the same literals `"auto-merge on"` / `"session archived"` — `crates/codemason-app-core/src/autofix_panel.rs:271` (and `crates/codemason-gui/src/panels/autofix.rs:404`, `:455`, `:461`)
- A private `floor_char_boundary` in `autofix.rs` re-implements the shared `codemason_types::strutil::floor_char_boundary`, documented as the single shared form — `crates/codemason-agent/src/autofix.rs:2788` (and `crates/codemason-types/src/strutil.rs:198`)

### Logging

- The poll-failure path logs the raw `FetchError` at `warn` and only two lines later passes the same error through `redact_secrets` for the heartbeat; `FetchError::Other`/`RateLimited` embed the forge's response body, so the log leaks exactly what the code has decided must be redacted — `crates/codemason-agent/src/autofix.rs:2143` (and `:2152`)

### Security

- Reviewer comment bodies and the PR/MR title reach the wake-up prompt and the stored user message with no credential redaction, while CI job logs on the same code path *are* redacted; a credential pasted into a comment is therefore injected into the model prompt, persisted in the session store and re-sent on every later turn — `crates/codemason-agent/src/autofix.rs:552` (used at `:2730`, `:2756`; redaction at `:498`)
- The shared VCS HTTP client sets no redirect policy, so reqwest's default follows up to 10 redirects; `PRIVATE-TOKEN` is a custom header reqwest does not strip on a cross-origin redirect, so a 302 from the GitLab instance carries the PAT to the redirect target - the code checks the *initial* URL's origin but never the redirect chain — `crates/codemason-tools-vcs/src/http_client.rs:31` (and `crates/codemason-tools-vcs/src/gitlab/client.rs:84`)

### Testing

- The ~28-field `ToolContext` literal is rebuilt near-identically per test file with no shared helper — `crates/codemason-agent/tests/test_autofix_status_tool.rs:18` (and `crates/codemason-agent/tests/test_autofix_add_tool.rs:109`)
- The "scratch checkout under `target/temp/<name>` with a `.git` dir" fixture is re-written in three files although `crates/codemason-app-core/tests/support/mod.rs` already hosts shared fixtures — `crates/codemason-app-core/tests/test_autofix.rs:70` (also `tests/test_autofix_panel.rs:1000`, `crates/codemason-gui/tests/test_autofix_panel_gui.rs:75`)
- Coverage gap: no test asserts the per-item 2 KiB cut (`MAX_ITEM_BYTES`); the prompt test checks only the 16 KiB total, the `... (cut)` marker and the 20-item count — `crates/codemason-agent/tests/test_autofix_watcher.rs:2222` (and `crates/codemason-agent/src/autofix.rs:123`)
- Coverage gap: `delay_until_due` is public with a documented overrun-yields-zero edge case and has zero test references — `crates/codemason-agent/src/autofix.rs:1705`

## Low Priority

### Standards

- Emoji and non-ASCII symbol glyphs in string literals rather than the ASCII tree-drawing allowance — `crates/codemason-app-core/src/message_text.rs:2115` (also `crates/codemason-app-core/src/status.rs:11`, `:39`)
- `map_or(true, ..)` at 13 sites for the same purpose `is_none_or` serves at 52 sites elsewhere, so two idioms coexist (clippy's `unnecessary_map_or` targets the former) — `crates/codemason-app-core/src/app/autofix.rs:1553` (also `src/app/pending.rs:37`, `src/input_field.rs:294`)
- `let _ = source_path;` silences an unused parameter instead of the project's `_source_path` convention — `crates/codemason-agent/src/agent/custom.rs:619`
- The same "DB read off the draw thread" is done three ways across sibling subsystems: plain `std::thread::spawn` for the Auto-fix panel read, `runtime.spawn_blocking` for the request-count refresh, `tokio::task::spawn_blocking` for the Auto-fix status tool — `crates/codemason-app-core/src/app/autofix.rs:1534` (also `src/app/projects.rs:324`, `crates/codemason-agent/src/tool/autofix_status.rs:252`)

### Duplication

- Auto-merge/wake literals are not sourced from one const across crates: `"auto-merge on"` is written literally in app-core and again as `AUTOMERGE_FACT` in the GUI — `crates/codemason-app-core/src/autofix_panel.rs:274` (and `crates/codemason-gui/src/panels/autofix.rs:461`)
- `"waiting on you"` is repeated as a bare literal on four surfaces — `crates/codemason-app-core/src/app/autofix.rs:1428` (also `crates/codemason-gui/src/panels/autofix.rs:420`, `crates/codemason-gui/src/panels/sessions.rs:506`, `:1956`)
- The watched/paused count line is built by two near-identical formatters, `counts()` and `session_summary()` — `crates/codemason-app-core/src/autofix_panel.rs:438` (and `:494`)
- The `watched`/`is_paused` counting predicate is re-typed instead of sharing one counter — `crates/codemason-app-core/src/autofix_panel.rs:702` (and `:463`)
- Row-level `is_paused` duplicates the storage predicate (documented divergence, but the two field sets can drift) — `crates/codemason-app-core/src/autofix_panel.rs:212` (and `crates/codemason-storage/src/storage.rs:8551`)
- The forge URL-suffix table in app-core repeats knowledge that already lives in `RemoteKind::noun()` — `crates/codemason-app-core/src/app/autofix.rs:88` (and `crates/codemason-agent/src/project/remote.rs:52`)

### Logging

- `identity()` logs the raw forge error body (unredacted response text) at debug — `crates/codemason-agent/src/autofix.rs:877`
- GitHub review-thread GraphQL degradation logs the raw `%e` (response body) unredacted — `crates/codemason-agent/src/autofix.rs:772` (and `:678`)
- Job-log fetch failure logs the raw forge error unredacted at debug, though the fetched text itself is redacted — `crates/codemason-agent/src/autofix.rs:501`
- The "no credentials" poll problem is logged at `debug` while its sibling "poll failed" problem is logged at `warn`, yet both push a user-visible problem entry, so a reader filtering at `warn` sees one class of skipped binding and not the other — `crates/codemason-agent/src/autofix.rs:2128` (and `:2143`)
- Leftover debugging comment on an ordinary info log: `// Log with actual deps for debugging` — `crates/codemason-app-core/src/app/swarm.rs:464`

### Security

- `GitHubClient::get` resolves an absolute URL verbatim and attaches the Bearer token with no `same_origin_as` guard, unlike `get_bytes`/`get_bytes_limited`/`get_bytes_tail` — `crates/codemason-tools-vcs/src/github/client.rs:170`
- `GitLabClient::get_paged` accepts an absolute `http(s)` path and attaches `PRIVATE-TOKEN` without the `url_targets_instance` check the raw-read path uses — `crates/codemason-tools-vcs/src/gitlab/client.rs:72`
- `LaunchEnv` derives `Debug` over the entire process environment (including `GITHUB_TOKEN`, `AWS_SECRET_ACCESS_KEY` and provider keys), so any `{:?}` dumps every credential in the process — `crates/codemason-app-core/src/open_in.rs:55`
- `.gitignore` matches only the literal file name `service-account.json`; variants (`service-account-prod.json`, `gcloud-*.json`) and `.direnv/` are not ignored, so a downloaded cloud key file could be committed — `.gitignore:82`
- Tests commit realistically shaped credentials (`ghp_armsdeeptoken`, `gho_secret`, `glpat-test`): clearly fake but matching the real token shapes the redactor targets — `crates/codemason-app-core/tests/test_slash_arms_deep.rs:1482` (also `tests/test_session_events_deep.rs:768`, `crates/codemason-agent/tests/test_pull_request_counts.rs:200`)

### Testing

- Coverage gap: heartbeat problems are truncated to `MAX_PROBLEMS` (10) but the cap is never asserted; the problems test checks one entry only — `crates/codemason-agent/src/autofix.rs:2016` (and `crates/codemason-agent/tests/test_autofix_status_tool.rs:189`)
- Coverage gap: `kind_reason`'s unknown-kind fallback ("the kind itself when it is one this build does not know") is never exercised — `crates/codemason-app-core/src/autofix_panel.rs:381`
- Misnamed/off-target test: `test_autofix_watcher_rebind_keeps_setting_and_default_on` asserts only storage-layer `set_session_request`/`bind_session_request` behaviour; no watcher is constructed — `crates/codemason-agent/tests/test_autofix_watcher.rs:751`
- Superfluous test: `test_autofix_panel_helpers_are_reachable_from_the_app_module` is a re-export/compile check whose single assertion duplicates the preceding `test_autofix_watcher_view_defaults_to_never_started` — `crates/codemason-app-core/tests/test_autofix_panel.rs:965`
- Weak assertion: `test_autofix_mode_rank_puts_watching_first` only checks a relative `<` on `rank()`, which passes under any monotonic numbering and pins no ordering contract — `crates/codemason-agent/tests/test_autofix_shared.rs:48`

### Dependencies

- 6 unmaintained advisories globally suppressed in both gates (all `informational = "unmaintained"`, none are vulnerabilities, no patched release exists) — RUSTSEC-2026-0192 (ttf-parser), RUSTSEC-2026-0206 (rustybuzz), RUSTSEC-2026-0370/-0371/-0372 (zvariant, zbus_names, zvariant_derive)
- Unmaintained and a direct dependency of 14 crates; the replacement (`jiff`) is a separate migration — `chrono@0.4.45` (no fixed release)
- 1 major version behind — `parking_lot@0.12.5 (0.12.5 -> 0.13.0)`
- Many majors behind, `cfg(windows)` only so not built on Linux — `windows-sys@0.61.2 (0.61.2 -> 0.101.0)`
- Patch-level drift only — `anyhow@1.0.104 (-> 1.0.105)`, `clap@4.6.7 (-> 4.6.10)`, `uuid@1.29.1 (-> 1.29.3)`
- Duplicate lightweight crate, two majors in the tree via printpdf/tonic/usvg — `base64@0.22.1` and `base64@0.23.1`
- Three majors in the tree (getrandom 0.2/0.3/0.4 transitively) — `rand@0.8.8` and `rand@0.9.5` and `rand@0.10.3`
- Three majors in the tree, one per rand line — `getrandom@0.2.17` and `getrandom@0.3.4` and `getrandom@0.4.3`
- 49 crate names duplicated across majors (phf_shared x7, hashbrown x5, phf x4, syn x3, rustix x2): build-time and binary-size cost only; no heavyweight duplicate (tokio 1.54.1, rustls 0.23.46, reqwest 0.13.5, http, hyper all single-version)
- Notices file documents embedded font software only, not the crate dependency set; crate licences are enforced by `deny.toml` `[licenses]` (currently `licenses ok`) — `THIRD-PARTY-NOTICES.txt` (scope, not staleness)

---

# Implementation Plan

## Quick Wins (< 30 min each)

| # | Finding | File(s) | Fix |
|---|---------|---------|-----|
| 1 | `request_label` hand-rolled in `autofix_add` | `crates/codemason-agent/src/tool/autofix_add.rs:594` | Replace the `format!` with `crate::autofix::request_label(Some(remote.kind), info.number)` |
| 2 | `kind_reason` duplicates and has drifted from `TriggerKind::label` | `crates/codemason-app-core/src/autofix_panel.rs:376` | Make `TriggerKind::label` public and match on the parsed kind, falling back to the stored string |
| 3 | Short-SHA truncation hand-rolled 3x | `crates/codemason-agent/src/autofix.rs:2731`, `tool/autofix_status.rs:172`, `app-core/src/app/autofix.rs:1445` | Use `codemason_types::strutil::short_prefix` |
| 4 | Private `floor_char_boundary` duplicates `strutil` | `crates/codemason-agent/src/autofix.rs:2788` | Delete it, import `codemason_types::strutil::floor_char_boundary` |
| 5 | Poll failure logs unredacted `FetchError` | `crates/codemason-agent/src/autofix.rs:2143` | Compute `redact_secrets(&e.to_string())` first, log that |
| 6 | `identity()`/GraphQL/job-log debug logs unredacted forge bodies | `autofix.rs:877`, `:772`, `:678`, `:501` | Wrap each logged text in `redact_secrets` |
| 7 | "no credentials" at `debug` while sibling problem is `warn` | `crates/codemason-agent/src/autofix.rs:2128` | Promote to `warn` (it silently stops watching) |
| 8 | Leftover "for debugging" comment | `crates/codemason-app-core/src/app/swarm.rs:464` | Reword to describe the event |
| 9 | "not bound" literal drift (missing bind hint) | `app/autofix.rs:1159`, `:1217`, `app/sessions.rs:1707` | One `const`/helper used by all three |
| 10 | "It is {state}" note copy-pasted 3x | `app/autofix.rs:167`, `:1178`, `:1239` | Extract one `nothing_to_do_note(state)` helper |
| 11 | `"auto-merge on"` / `"waiting on you"` bare literals | `autofix_panel.rs:274`, gui `panels/autofix.rs:461`, `app/autofix.rs:1428` | Single `pub const` per phrase |
| 12 | `map_or(true, ..)` vs `is_none_or` | `app/autofix.rs:1553`, `app/pending.rs:37`, `input_field.rs:294` | `cargo clippy --fix -- -A clippy::all -W clippy::unnecessary_map_or` then review |
| 13 | `let _ = source_path;` | `crates/codemason-agent/src/agent/custom.rs:619` | Rename the parameter to `_source_path` |
| 14 | Emoji glyphs in user-facing literals | `message_text.rs:2115`, `status.rs:11`, `:39` | Replace with ASCII (`*`, `[net]`) per the ASCII rule |
| 15 | `LaunchEnv` derives `Debug` over the whole env | `crates/codemason-app-core/src/open_in.rs:55` | Hand-write `Debug` listing keys only |
| 16 | `.gitignore` misses key-file variants and `.direnv/` | `.gitignore:82` | Add `service-account*.json`, `gcloud-*.json`, `.direnv/` |
| 17 | Test fixtures shaped like real tokens | `test_slash_arms_deep.rs:1482`, `test_session_events_deep.rs:768`, `test_pull_request_counts.rs:200` | Use shapes the redactor does not target (`FAKE-TOKEN-A`) |
| 18 | `MAX_PROBLEMS` cap unasserted | `autofix.rs:2016`, `test_autofix_status_tool.rs:189` | Push 12 problems, assert 10 kept |
| 19 | `MAX_ITEM_BYTES` per-item cut unasserted | `test_autofix_watcher.rs:2222` | One 3 KiB item, assert `... (cut)` and len bound |
| 20 | `delay_until_due` has no test | `crates/codemason-agent/src/autofix.rs:1705` | Test overdue -> zero and future -> delta |
| 21 | `kind_reason` unknown-kind fallback unexercised | `test_autofix_panel.rs` | Add `kind_reason("brand-new") == "brand-new"` |
| 22 | Superfluous re-export test | `test_autofix_panel.rs:965` | Delete it |
| 23 | Weak `rank()` assertion | `test_autofix_shared.rs:48` | Assert the full ordered list via `TriggerKind::all()` |
| 24 | Misnamed rebind test | `test_autofix_watcher.rs:751` | Rename to `..._binding_storage_...` or construct a watcher |
| 25 | Patch-level dependency drift | `Cargo.toml` | `cargo update -p anyhow -p clap -p uuid` |
| 26 | `parking_lot` 1 major behind | `Cargo.toml` | Bump to `0.13`, build |

## Medium Effort (30 min - 2 hours each)

| # | Finding | File(s) | Fix |
|---|---------|---------|-----|
| 1 | Trigger-kind wording duplicated on four surfaces, already drifted | `autofix.rs:276`, `autofix_panel.rs:376`, `storage.rs:8463`, `autofix.rs:2733` | One text table (fn on `TriggerKind`, re-used by storage labels and the prompt) with a drift test |
| 2 | Reviewer text reaches prompt/store unredacted while CI logs are redacted | `crates/codemason-agent/src/autofix.rs:552`, `:498` | Run `comment_text` output (and the title) through `redact_secrets` at the same point as the log tail |
| 3 | VCS client follows cross-origin redirects with auth header | `crates/codemason-tools-vcs/src/http_client.rs:31`, `gitlab/client.rs:84` | `.redirect(Policy::custom(...))` allowing same-origin only (or none) |
| 4 | `merge_request` error type bypasses `PollBackoff` | `crates/codemason-agent/src/autofix.rs:1500` | Return `Result<MergeOutcome, FetchError>`; map `from_api` like `job_log` |
| 5 | `std::result::Result` vs `Result` in one crate | `requests.rs:148`, `autofix.rs:389` | Pick bare `Result`, apply once |
| 6 | `sidebar.bound` means "paused" | `sessions_sidebar_state.rs:101`, gui `panels/sessions.rs:296` | Rename to `paused` (or `autofix_paused`) across app-core + gui + tests |
| 7 | `PrState`/`PrBadge` vs `RequestLanding` for one concept | `crates/codemason-gui/src/panels/sessions.rs:196`, `:238`, `:224`, `:140` | Rename to the `Request*` vocabulary |
| 8 | `AutofixMode` imported from two paths | `autofix_panel.rs:32`, `app/autofix.rs:21`, `session_menu.rs:29` | Import the app-core re-export everywhere |
| 9 | `report` names opposite things in sibling tools | `autofix_add.rs:579`, `autofix_status.rs:277`, `:102` | Rename `autofix_status::report` -> `to_json`, `render` -> `report` |
| 10 | Non-ASCII in comments, 14 files | `config.rs:1161` (+13) | `grep -P '[^\x00-\x7F]'` then replace em dash/ellipsis with `-`/`...` |
| 11 | Attempt-count loop copied 3x | `autofix_status.rs:29`, `app/autofix.rs:1447`, `autofix_panel.rs:767` | One `attempt_counts(&session_id) -> [u32; N]` on the storage layer |
| 12 | Watcher state word derived twice | `autofix_status.rs:72`, `autofix_panel.rs:118` | Add `WatcherHeartbeat::state_word()` beside `is_live` |
| 13 | `set_session_autofix`/`toggle_session_automerge` preamble | `app/autofix.rs:1156`, `:1217` | Extract `with_bound_session(session_id, f)` |
| 14 | Request-card facts built twice (string vs list) | `autofix_panel.rs:271`, gui `panels/autofix.rs:404`, `:455`, `:461` | Have the GUI render the app-core `Vec<Fact>`; delete `AUTOMERGE_FACT` |
| 15 | `ToolContext` fixture rebuilt per test file | `test_autofix_status_tool.rs:18`, `test_autofix_add_tool.rs:109` | One `support::tool_context()` in `crates/codemason-agent/tests/support/` |
| 16 | Scratch-checkout fixture written 3x | `test_autofix.rs:70`, `test_autofix_panel.rs:1000`, `test_autofix_panel_gui.rs:75` | Promote to `tests/support/mod.rs` |
| 17 | `GitHubClient::get` / `GitLabClient::get_paged` no origin guard | `github/client.rs:170`, `gitlab/client.rs:72` | Route through the `same_origin_as`/`url_targets_instance` check the raw paths use |
| 18 | `counts()`/`session_summary()` near-duplicate formatters | `autofix_panel.rs:438`, `:494` | One formatter taking the counts struct |
| 19 | `watched`/`is_paused` predicate re-typed; row `is_paused` duplicates storage | `autofix_panel.rs:702`, `:463`, `:212` | One `count_watched()`; have the row carry the storage verdict |
| 20 | Forge URL-suffix table repeats `RemoteKind::noun()` knowledge | `app/autofix.rs:88`, `project/remote.rs:52` | Move the suffix table to `RemoteKind` |
| 21 | DB read off the draw thread done 3 ways | `app/autofix.rs:1534`, `app/projects.rs:324`, `tool/autofix_status.rs:252` | One spawn helper for "run a blocking read and deliver on the UI channel" |

## Complex (> 2 hours)

| # | Finding | File(s) | Fix |
|---|---------|---------|-----|
| 1 | `chrono` is unmaintained and a direct dependency of 14 crates | workspace `Cargo.toml` | Migrate to `jiff` (or `time`) crate by crate, keeping serialized formats byte-identical |
| 2 | `rand`/`getrandom` at three majors, `base64` at two | workspace `Cargo.toml` | Converge on one major by upgrading the crates that pull the old lines (printpdf/tonic/usvg for base64) |
| 3 | 49 crate names duplicated across majors; 6 unmaintained advisories | `Cargo.lock`, `deny.toml` | Track upstream replacements for ttf-parser/rustybuzz/zvariant; reduce duplicates only where an upstream bump exists |
| 4 | `windows-sys` 40 majors behind | workspace `Cargo.toml` | Bump to 0.101 and fix the Windows-only call sites; needs a Windows CI run to verify |

## Suggested Fix Order

1. **Security and redaction first**: items 2, 5, 6, 15, 16, 17 (medium 2/3/17, quick 5/6/15/16) - they either leak credentials or widen the blast radius, and the fixes are local.
2. **Single-source text**: High 1-2 and the Medium 9/11/12/13/14 duplication items - collapsing these removes the drift class rather than one instance of it.
3. **Error-type and naming consistency**: Medium 4/5/6/7/8 - mechanical, but they touch public-ish surfaces and tests, so do them together.
4. **Test fixtures and coverage**: Medium 15/16 and all Testing quick wins - shared fixtures first, then fill the four coverage gaps.
5. **Dependencies**: patch bumps last-but-one (cheap, low risk), then the Complex migrations as separate PRs.
6. **Cosmetic**: non-ASCII comments, emoji glyphs, `map_or` cleanup, debug comment - one sweep at the end.

## Verification

- [ ] `cargo fmt --check` passes
- [ ] `cargo clippy --workspace --all-targets` reports zero warnings
- [ ] `cargo nextest run --workspace` passes (16k+ tests); capture output to `target/temp/` once and re-read it rather than re-running
- [ ] The twelve `scripts/check-*` guards pass (`check-security-unwraps`, `check-silent-errors`, `check-test-env-isolation`, ...)
- [ ] Each new test fails with its fix reverted, then passes with it restored
- [ ] A redacted comment body test asserts the token never reaches the prompt or the stored message
- [ ] A redirect test asserts the `PRIVATE-TOKEN` header is not sent to a cross-origin target
- [ ] Every trigger-kind label test compares all surfaces against one table
