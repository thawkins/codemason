# Research System Improvement Plan

Status: done (2026-12-12), with follow-ups R-58 and R-59. Proposed 2026-12-11. Baseline: `main` at `aaecfd10` (Version 1.0.190).

This plan comes from a read-only review of the research system covering three areas:

- the engine: `crates/codemason-research`, plus `crates/codemason-agent/src/research_adapter.rs`;
- the GUI: `crates/codemason-gui` dialogs and panels;
- the other surfaces: the slash command, CLI, HTTP/SSE, config and the progress pipeline.

Nothing was built or run during the review. Every item cites the code it is based on. Two claims were spot-checked by hand and confirmed: the config merge gap (R-01) and the dead iterative follow-up loop (R-05).

Line numbers are as of the baseline commit and will drift as items land.

None of these items appear in `docs/PERFPLAN.md`, which already shipped these research-related changes:

- PERF-049: buffered gather log
- PERF-065 and PERF-066: hoisted regexes
- PERF-068: relevance precompute
- PERF-077: `Arc` hits, queries and bodies

`docs/RMPLAN.md` is a dead-code plan and still cites the removed `crates/codemason-tui`.

## How to use this plan

- Items are grouped into phases. Phase 0 fixes defects that make other measurements meaningless, so do it first.
- Each item has an ID (`R-xx`), the evidence, the change, a check, and an effort estimate in focused hours.
- Every item lands as its own commit, with a test that fails without the fix (AGENTS.md section 5).
- GUI items use `codemason_gui::material` components and `Palette::m3` roles. A missing component goes into `material` first, with a test (AGENTS.md "Material First").

### Totals

| Phase | Theme | Items | Effort |
|---|---|---|---|
| 0 | Correctness defects | 13 | ~25 h |
| 1 | Engine performance (wall clock, LLM calls) | 9 | ~30 h |
| 2 | Run control: cancel, checkpoint, resume, streaming | 4 | ~25 h |
| 3 | UI and progress-pipeline performance | 6 | ~12 h |
| 4 | Usability | 12 | ~45 h |
| 5 | Aesthetics (Material conformance) | 3 | ~10 h |
| 6 | Surface parity, config, docs | 8 | ~15 h |
| 7 | Verify the success measures | 7 | ~22 h |

Total: about 182 h. Phases 0 to 3 (about 90 h) give most of the user-visible gain: faster runs, correct reports, cancel and resume, and a UI that stays smooth.

---

## Current architecture (for reference)

### Pipeline: `ResearchSession::run` (`crates/codemason-research/src/session.rs:2210`)

1. **Setup and plan.**
   - The tiered path runs `collect_seed_inputs`, then `open_research_item`, then `init_router`.
   - Supervisor and competitive modes go to `run_supervisor` (`session.rs:1619`). It runs `SupervisorNode::plan`, then N parallel `IterativeResearcherNode::research` (`supervisor.rs:423`).
2. **Gather.**
   - `gather_sources` (`session.rs:2587`) runs either `gather_overlapped` (web and local joined, `session.rs:4115`) or `gather_iterative` (`engine.rs:307`).
   - Each web pass is `WebGatherer::gather_with_observer` (`web_gatherer.rs:1942`). It does a vault shortcut, then LLM query planning, then search fan-out (4), screening, fetch fan-out (10), and finally `capture_page`. `capture_page` covers open-access recovery, filters, and the page summary.
3. **Analyse.** This step is deterministic, with no LLM. It runs `analyze_corpus` (contradiction, loci, depth, reconcile, tensions, digest, critic), then `run_gap_fetch`, then `run_triple_draft`.
4. **Synthesise.** `run_synthesize_step` (source cap, LLM synthesis, fallback, audit) runs first. Then come `critique_and_patch` and `verify_and_polish` (cite-check gate, polish, readability).
5. **Document.** `extract_concepts_section` (LLM) and `build_document` run, then `choose_final_title` (LLM), then `ResearchManager::write_document` (`manager.rs:692`). The slide deck is a separate command; `deck_enrich.rs` does its LLM enrichment.

### User flow (GUI)

1. **Ribbon or menu, Research tab.** It offers only **Create** and **List** (`ribbon.rs:349`, `platform/menu.rs:178`).
2. **Create** opens a Material modal (`dialogs/research_create.rs`) with Name and Topic plus 5 tabs and 39 options. Start detaches a `tokio::spawn` (`app-core/src/app/research.rs:645`).
3. **Progress.** A run card in the transcript (`panels/research_widget.rs`) shows progress. The status bar shows `web:M:SS` during the web phase only.
4. **List** opens a table of finished items with two row actions: **Update** (re-run) and **View**.
5. **View** opens a read-only Markdown modal showing `RESEARCH.md`.
6. **Not available in the GUI:** cancel, delete, archive, deck, open folder, resume, export.

### Surface parity today

| Operation | Slash | GUI | CLI `cdmn research` | HTTP |
|---|---|---|---|---|
| create | yes (~41 flags) | yes | yes, 9 flags missing | `POST /research` |
| list | yes | yes, archived hidden | yes | `GET /research`, no archived |
| show / search | yes / yes | no / no | yes / yes | `GET /{name}` / no |
| delete | yes | no | yes | yes |
| archive / unarchive | yes / **no** | no / no | yes / **no** | no / no |
| continue / update | yes / yes | no / yes | yes / yes | no / `PUT` |
| deck / cluster | yes | no | yes | no |
| config | yes | no | handler not reachable | no |
| cancel | **no** | **no** | Ctrl-C | **no** |
| resume / export / import | "not yet implemented" stubs | - | stubs | - |

---

## Phase 0: Correctness defects (~25 h)

These items produce wrong output, silently ignored settings, or lost work.

### R-01 Research `models` and `supervisor` config are never merged (1.5 h)

- **Evidence:** `merge_research` (`crates/codemason-config/src/config.rs:3823-3840`) merges every research key except `models.*` and `supervisor.*`. `load_for` builds the config by overlay merges, so these keys are dropped from every file. SPEC "Research Configuration" documents both.
- **Change:**
  - Use `override_some` for the three model keys and override `supervisor.max_concurrent_research_units` when it is set.
  - Make overlay `Option` values win. Today, boolean OR semantics mean a project cannot disable a global `true`, and numeric "differs from default" checks ignore a project value that equals the default.
- **Verify:** a config load test with a global file and a project file asserts that each key round-trips, and that a project can turn `open_access_recovery` off.

### R-02 Run config is ignored in deep, iterative, supervisor and gap-fill passes (3 h)

- **Evidence:** every `WebGatherer` builder (fetch concurrency and timeout, `max_age`, `disable_scholarly`, `keep_low_relevance`, `allow_pdf`, open-access recovery, retries, summariser, `sufficient_sources`) is applied only in `overlapped_gather` (`session.rs:4186-4213`). The other call sites use a bare gatherer:
  - iterative (`session.rs:4310-4323`)
  - supervisor (`1729-1749`)
  - gap-fill (`2949-2957`)

  As a result, `--age`, `--use-low-relevance`, `--fetch-timeout`, `--fetch-concurrently` and the scholarly exclusion do nothing under `--depth deep`, `--iterations`, supervisor and competitive modes. `gather_iterative` also never runs the local or spec gatherer.
- **Change:**
  - Add one `fn configured_web(&self, cfg) -> Option<WebGatherer>` and use it at all four sites.
  - Join local gathering into the iterative branch.
- **Verify:** one test per flag in deep mode asserts that the gatherer carries the setting.

### R-03 One bad citation aborts the whole run after all paid work (2.5 h)

- **Evidence:** `gate_open = failed_claims.is_empty()` (`session.rs:3405-3418`, `cite_checker.rs:126-131`) returns `Err(CiteCheckFailed)` before `write_document`. All gathering and synthesis is discarded, and the item is left `InProgress`.
- **Change:**
  - Mark invalid markers (for example `[#99?]`), write the report with a CORPA warning, and keep the hard failure behind an opt-in `--strict-cite`.
  - On every error path, reset the item status to failed.
- **Verify:** a test where synthesis emits `[#99]` gets a written report containing the warning. Under `--strict-cite` the same input fails, and the status is not `InProgress`.

### R-04 Analysis source indices go stale after gap-fill and the synthesis cap (4 h)

- **Evidence:**
  - Contradiction, locus, digest and tension artefacts store 1-based indices that are computed before `run_gap_fetch` appends sources and before `select_synthesis_sources` drops them (`session.rs:2780-2785, 2969, 3085, 4694-4710`).
  - `document.rs:462/610/678/925` render those stale indices against the capped list. CORPA citations then point at the wrong sources.
- **Change:** run the gap fetch before `analyze_corpus`, then apply the cap. If the cap must stay later, remap the artefact indices through an old-to-new map and drop unmapped ones.
- **Verify:** a fixture with a gap-fill source and a cap asserts that every rendered `[#N]` resolves to the source it was computed from.

### R-05 Iterative follow-up loop never runs a second search (2.5 h)

- **Evidence:** critic gaps become `add_follow_up_query` (`engine.rs:379-390`), but `run_iteration` processes only `pending_sub_questions()` (`engine.rs:413-422`). Nothing turns follow-ups into sub-questions, so iteration 2 finds no work and breaks. `--iterations N` buys one pass plus a wasted synthesis (see R-11).
- **Change:** turn active gaps into new pending sub-questions, deduplicated and capped per iteration.
- **Verify:** an engine test with a critic that reports one gap asserts that iteration 2 searches the gap query.

### R-06 Supervisor synthesis failure discards all researcher output (1.5 h)

- **Evidence:** `self.synthesize(..).await.map_err(EngineRunFailed)?` (`session.rs:1867-1872`). The tiered path falls back to the mechanical digest (`synthesize_with_outcome`, `session.rs:3183`). Supervisor mode also skips the source cap, cite-check and the analysis artefacts.
- **Change:** reuse `synthesize_with_outcome` and `fill_fallback_analysis`, and route through the same verify and polish steps.
- **Verify:** a supervisor run with a failing provider still writes a report marked as fallback.

### R-07 Web body files collide across passes (1.5 h)

- **Evidence:** each gather pass numbers bodies from `web-01` (`web_body_path(index)`, `web_gatherer.rs:2936`). Gap, iterative and supervisor passes overwrite one another, and `build_web_index_map` (`session.rs:4603`) maps a citation to the last writer.
- **Change:** take body numbers from a counter scoped to the run (or name bodies by URL hash).
- **Verify:** a two-pass test asserts distinct files and correct citation mapping.

### R-08 Duplicate sources survive (3 h)

- **Evidence:**
  - Dedup is `hit.url.to_lowercase()` (`web_gatherer.rs:2189`), so `utm_*` parameters, fragments, trailing slashes and http/https variants survive, while case-sensitive paths wrongly merge.
  - The gap-fill merge has no dedup at all (`session.rs:2969`).
  - The vault already computes a `content_hash` that is never used for dedup.
- **Change:**
  - Add `canonical_url()`: lowercase the scheme and host only, and strip the fragment, tracking parameters and trailing slash. Use it in gather, `same_source` (`supervisor.rs:185`) and the gap merge.
  - Add body-hash dedup at capture time.
- **Verify:** unit tests for `canonical_url`, plus a gather test with a syndicated copy.

### R-09 Delete and update ignore a live run (1 h)

- **Evidence:** the slash `Delete` (`app-core/src/app/research.rs:782`) and HTTP `delete_research` (`codemason-server/src/routes/research.rs:986-999`) remove the directory while a run is writing into it.
- **Change:** check the live-run registry and refuse with "run in progress; cancel first" (HTTP 409). Once R-20 lands, offer cancel-then-delete.
- **Verify:** slash and HTTP tests against a registered live run.

### R-10 Same-named runs in two sessions share one progress tracker (1.5 h)

- **Evidence:**
  - `event_handler.rs:1787-1791` and `:3863-3864` find and retire trackers by name only.
  - `messages.rs:2255-2257` matches on name and session.
- **Change:** carry `session_id` in `ProgressPayload` and key every lookup on `(name, session_id)`.
- **Verify:** an event-handler test with two sessions running `notes` asserts separate trackers.

### R-10b Small fixes (1.5 h together)

- The synthesis prompt says "six sections" but lists five (`analysis/prompt.rs:413`).
- HTTP `invocation_summary` writes `--from-url`, `--from-file`, `--sources-dir` and `--template` unquoted (`server routes/research.rs:369-492`). A path with spaces breaks `PUT` replay.
- `supporting_index` is O(n^2) in `write_document` (`manager.rs:713, 1707`).
- `research.exclude_academic_engines` has no effect (`run_request.rs:462-466`), yet QUICKSTART:2130 says it persists the exclusion. Deprecate the key and fix the doc.
- Empty `create <name>` (no topic, URL or file) runs on an empty topic in the app, GUI and HTTP. Only the CLI checks (`src/cli.rs:646`). Move validation into `ResearchRunRequest`.

---

## Phase 1: Engine performance (~30 h)

Goal: cut a standard run's wall clock and LLM call count. Before starting, record a baseline: total time, the time of each phase, LLM calls and bytes fetched for a fixed topic at `--depth standard` and `--depth deep`. Re-measure after each item. Do R-12 before R-11, because R-11 changes how many sources reach synthesis.

### R-11 Remove LLM work whose output is discarded (4 h)

- **Evidence:**
  - Every `IterativeEngine` iteration runs a full `synthesize(&state)` (`engine.rs:343-374`), and only `SimpleCritic` consumes it, which ignores the result (`_analysis`, `engine.rs:95`). The adapter always installs `SimpleCritic` (`research_adapter.rs:114`).
  - Supervisor researchers run `compress_findings` (`supervisor.rs:477`), but the final synthesis re-reads the raw sources (`session.rs:1865-1870`).
- **Change:**
  - Add `Critic::needs_analysis()` and skip the per-iteration synthesis when it returns false.
  - Either feed the compressed researcher summaries into the final synthesis as a map-reduce step, or skip compression outside competitive mode.
- **Verify:** an LLM call counter in the engine test asserts N fewer calls.

### R-12 Budget the synthesis prompt and fix chunking (6 h)

- **Evidence:**
  - Each body is cut to its first 4000 chars, but the total is never capped (`analysis/prompt.rs:404`).
  - Uncapped runs fetch every retained hit (`UNCAPTED_FETCH_BUDGET = usize::MAX`, `web_gatherer.rs:154-162`). Gap-fill's `clamp(3,10)` is ignored.
  - `with_synthesis_chunk_threshold` and `with_source_summary_budget` have no callers.
  - The chunk size is `total / 2 + 1` regardless of the threshold, and chunks run serially, so one failure fails the whole synthesis (`analysis.rs:375-411`).
- **Change:**
  - Budget total characters from the model context, reusing `cluster::estimate_max_payload_bytes`.
  - Excerpt by query terms instead of taking the first 4000 chars.
  - Honour the gap-fill budget.
  - Use a chunk size equal to the threshold, `join_all` the chunks, and add a reduce step.
- **Verify:** a prompt-size test asserts that a 200-source run fits the budget, and a chunk test asserts parallel calls.

### R-13 Stop serialising an LLM call per page in the fetch drain loop (5 h)

- **Evidence:** the drain loop `while let Some(..) = stream.next().await { self.capture_page(..).await }` (`web_gatherer.rs:2314-2331, 3260-3283`) awaits a page summary (an LLM call with no timeout) and open-access recovery (up to 15 s plus the fetch timeout) for each page.
  - While it waits, in-flight fetches are not polled, but their timeouts (`:3567`) keep running, so slow pages are falsely counted as timed out.
  - The comment at `:3204` admits it.
- **Change:** move open-access recovery and summarisation into the per-candidate future under `fetch_concurrency`. Add a timeout to `summarize_page`. Keep only counters and events in the loop.
- **Expected:** the web phase drops from roughly N times the summary latency to roughly N divided by concurrency times it.
- **Verify:** a test with a mock summariser that sleeps asserts that the elapsed time is bounded by concurrency. The no-false-timeout case is also tested.

### R-14 Stop downloading every page twice (4 h)

- **Evidence:** `fetch()` calls `extract_head_metadata_for_url` unconditionally (`research_adapter.rs:827-830`).
  - Each call builds a new `reqwest::Client` and downloads the full body with `.bytes()` before slicing 64 KiB (`research_adapter.rs:1327-1360`), although the comment claims a streaming read.
  - This bypasses `mf_fetch`'s SSRF and robots handling.
  - The legacy `webfetch` path adds a third fetch (`:914`).
- **Change:**
  - Have `mf_fetch` return the head metadata in its envelope.
  - Until then, skip the second fetch when `published_at` is already known, use a shared `OnceLock` client, read with `chunk()` up to 64 KiB, and route the request through the SSRF guard.
- **Verify:** a mock HTTP server counts requests per URL (1 expected), and an SSRF test covers the head fetch.

### R-15 Run concept extraction alongside synthesis (2.5 h)

- **Evidence:** `extract_concepts_section` depends only on `state.sources` but runs after synthesis (`session.rs:291-300, 4365-4384, 4524-4545`). Each call clones the source list and rebuilds the bodies.
- **Change:**
  - Run `tokio::join!(synthesize, extract_concepts)` over one shared `Arc<[SourceBody]>`.
  - Optionally ask synthesis for a `Title:` line and drop the separate `summarize_title` call.
- **Expected:** saves one full LLM round trip (30 to 90 s).
- **Verify:** a test that times mocked LLM latency.

### R-16 Harden `complete_raw` (4 h)

- **Evidence:** each call (synthesis, summaries, concepts, title) builds a provider client and has no retry on 429 or 5xx (`analysis.rs:614-665`). As a result:
  - one transient error turns the whole report into the mechanical fallback;
  - `Finish { reason: Length }` is ignored, so findings truncate silently at 8192 tokens;
  - usage events are dropped, so research reports no token cost.
- **Change:**
  - Cache the client per engine.
  - Retry transient errors a bounded number of times with backoff.
  - Surface truncation as an `AnalysisOutcome`.
  - Accumulate usage into `provider_stats` and show it in the run summary.
- **Verify:** mock provider tests for the retry, truncation and usage cases.

### R-17 Make the source vault useful or remove it (3.5 h)

- **Evidence:**
  - The tiered path opens a vault named with a timestamped run tag (`session.rs:4142`, `tier_router.rs:358`). The result is a new empty SQLite database per run, so the shortcut never hits.
  - Each body is written twice (`source_vault.rs:269-279`).
  - `.codemason/research_vault/` grows by one directory per run and is never pruned.
  - In supervisor mode `sufficient_sources` defaults to 1, so one `LIKE` match skips web search for a sub-question (`web_gatherer.rs:2563`, `source_vault.rs:347`).
- **Change:**
  - Use a stable vault per project with a freshness window and a real sufficiency threshold, set on every path.
  - Store each body once.
  - Prune run directories.
  - If reuse is not wanted, remove the vault shortcut entirely.
- **Verify:** a second run on the same topic hits the vault, and the supervisor path does not skip search on one weak match.

### R-18 Incremental index updates (3.5 h)

- **Evidence:**
  - `refresh_index` runs `list(true)` and then re-reads every item's full report (`manager.rs:1278-1356`).
  - It is called from create, `start_gathering`, `write_document`, `complete_gathering` and `save_state` (`manager.rs:340, 745, 736, 765, 770-774`), so a run triggers about 4 full rescans.
  - Slash and CLI `list` also refresh, which writes `INDEX.md` and `.index.json`, so a read operation writes to the repository (`research.rs:674`, `src/cli.rs:745`).
  - The app builds a fresh `ResearchManager` per command (`research.rs:477`), so the item cache never warms.
- **Change:**
  - Update only the changed entry.
  - Make `list` read-only.
  - Keep one manager on `App`.
  - Keep the full rebuild behind `/research reindex`.
- **Verify:** a test asserts that `list` leaves the files unchanged, and that a run with 50 existing items does at most one directory scan.

### R-19 Remove synchronous and clone-heavy work from async workers (5 h)

- **Evidence:**
  - Bodies are `String`s of up to 256 KiB, cloned in `select_top_relevance_sources` (`session.rs:4706`), `build_document` (`:3525`), synthesis and concepts `to_vec()`, and `build_source_bodies` (`analysis.rs:811`).
  - `analyze_corpus` and the audit run on the tokio worker.
  - `contradiction.rs:311-315` lowercases every body on each step.
  - `SourceVault::open` (SQLite open plus migration) is synchronous on async paths.
- **Change:** use `Arc<str>` bodies, run analysis and the audit in one `spawn_blocking` with lowercase text cached once, and open the vault in `spawn_blocking`.
- **Verify:** the existing analysis tests stay green, and an allocation benchmark is added in `codemason-bench`.

### R-20b Parallelise deck enrichment (1.5 h)

- **Evidence:** enrichment makes one serial LLM call per finding (`deck_enrich.rs:600-631`). Stage 2 does not depend on stage 1 but waits for it (`:649-664`).
- **Change:** run stage 1 with `buffer_unordered(4)` and keep the per-finding progress events. `join!` stage 2 with it.
- **Verify:** a timed mock test.

### R-12b Search gap queries directly (part of R-12)

Structured gap queries are joined with `" | "` and sent back through the LLM decomposer (`session.rs:2959`). Search them directly instead. This saves one LLM call and keeps the queries sharp.

---

## Phase 2: Run control (~25 h)

### R-20 Cancel a run on every surface (8 h)

- **Evidence:**
  - Every run is a detached `tokio::spawn` whose handle is dropped: app `research.rs:645, 826, 890, 1040, 1566` and server `routes/research.rs:673, 869`.
  - `research_live_runs` is a `HashSet<String>`.
- **Change:**
  - Store a `CancellationToken` per run, keyed on `(name, session)`, and check it between phases and inside the fetch loop.
  - On cancel, the run is marked as cancelled (not failed), the item status is reset, and partial sources are kept (R-21).
- **Surfaces:**
  - `/research cancel <name>`;
  - a Stop icon button in the card header and a Cancel item in the ribbon;
  - `POST /research/{name}/cancel`;
  - the CLI's Ctrl-C uses the same token, so the item is left clean.
- **Verify:** a test cancels mid-gather and asserts that the task ends within 2 s, the status is `Cancelled`, and no lock or `InProgress` is left.

### R-21 Checkpoint and real resume (10 h)

- **Evidence:**
  - No run writes `state.json`. Only `continue_item` calls `save_state` (`manager.rs:770-812`), so `/research continue` fails `read_state` with NotFound on every run-created item (`app-core/src/app/research.rs:829-850`).
  - When it does work, it starts over from the topic.
  - `resume`, `export` and `import` are "not yet implemented" stubs (`research.rs:1089-1130`, `cli.rs:1043-1045`).
- **Change:**
  - Write a checkpoint after gather and after synthesis (source metadata plus `sources/` bodies, which are already on disk).
  - `continue` skips the completed phases when a fresh checkpoint exists.
  - Alias `resume` to `continue`.
  - Remove the `export` and `import` stubs until they are implemented.
- **Verify:** a test kills a run after gather, then continues it and asserts that no new fetches happen and a report is written.

### R-22 A reliable SSE stream (4 h)

- **Evidence:**
  - The broadcast channel (capacity 256, `routes/research.rs:41, 753`) has no replay, so late subscribers miss the early phases.
  - Lag emits non-JSON `data: [LAGGED]` (`:1106`).
  - There are no `id:` fields.
  - A finished run returns JSON rather than a stream.
- **Change:**
  - Keep a ring buffer per run and replay it on subscribe.
  - Emit event ids and honour `Last-Event-ID`.
  - Send `event: lagged` with a JSON count.
  - Always end with a `done` or `failed` event, including for runs that have already finished.
- **Verify:** a server test where a client subscribes after 10 events receives all 10 and the terminal event.

### R-23 Prune finished trackers (1 h)

- **Evidence:** `App::research_progress` grows for the whole session. It is only replaced by name (`event_handler.rs:3864`).
- **Change:** drop trackers whose card has been retired, and cap the number kept.
- **Verify:** a unit test.

---

## Phase 3: UI and progress-pipeline performance (~12 h)

### R-24 Throttle progress-message refresh (3.5 h)

- **Evidence:** every decoded event, including each per-URL `captured`, `failed` or `excluded` event, calls `refresh_research_progress_message` (`event_handler.rs:1833, 3900-3940`). That call:
  - clones the whole tracker;
  - re-renders the text;
  - scans every session message linearly;
  - calls `touch()`.

  `LocalCaptured` and `SpecCaptured` are not aggregated (`research_progress.rs:555-572`), so `--use-local` on a large repository floods both the steps and the log.
- **Change:**
  - Per-URL and per-file events update counters only.
  - Refresh text on phase change, or at most every 250 ms.
  - Cache the message index per run, and borrow the tracker instead of cloning it.
- **Verify:** a test with 500 capture events asserts at most N refreshes.

### R-25 Cache the parsed report in the viewer (4 h)

- **Evidence:** `research_view.rs:171-185` calls `markdown_document` inside `ScrollArea::show`. That reaches `messages.rs:2383-2393`, which calls `has_table` and `autolink_bare_urls` (an allocating copy) and parses and lays out the whole document on every frame. A visible run-card spinner repaints every 60 ms (`research_widget.rs:506`), so a long report is re-parsed about 16 times a second.
- **Change:**
  - Precompute the autolinked text and the table flag once per `view.path`.
  - Split the report by top-level section and lay out only visible sections (`show_viewport`).
- **Verify:** a GUI test counts preparation calls across frames (1 expected).

### R-26 Build the card log lazily (1 h)

- **Evidence:** `research_widget.rs:558, 617` call `record(progress)` (a full `render()` plus `to_string`) every frame, even when the disclosure is collapsed (`:722`).
- **Change:** pass a closure, or cache the text keyed on the step count and counters.
- **Verify:** a unit test.

### R-27 Virtualise the List table (1 h)

- **Evidence:** `research_list.rs:282-294` draws every row every frame, including two `format!` accesskit labels each (`:452-457`), although rows have a fixed height.
- **Change:** use `ScrollArea::show_rows(ROW_HEIGHT, len)`.

### R-28 Stop cloning the Create dialog state every frame (1 h)

- **Evidence:** the whole `ResearchCreate` (up to 39 `String`s) round-trips through egui temp memory each frame (`research_create.rs:278, 373-376`), and `problem()` runs twice (`:347-348`).
- **Change:** store the state in `Arc<Mutex<_>>`, as `research_view` already does, and compute `problem()` once.

### R-29 Read only the frontmatter for the GUI list (1 h)

- **Evidence:** `research_menu.rs:1018-1048` re-implements `list()` and runs `read_to_string` on every report just to parse its frontmatter.
- **Change:** call `ResearchManager::list` (R-18), or do a bounded read up to the closing `---`.

---

## Phase 4: Usability (~45 h)

Items are ordered by user impact.

### R-30 Live progress on the running card (4 h)

- **Evidence:** the rail, activity line and counters are drawn only after the run stops (`research_widget.rs:540-556, 582-606`). During a run of many minutes the card shows a headline, a spinner and a log toggle. There is no ETA or overall progress, although `QueriesDecomposed` already gives the total (`research_progress.rs:72-131`).
- **Change:**
  - While running, show the rail with the current node, a one-line activity, and live fetched, failed and excluded counters.
  - Add `queries_total` and `queries_done` and phase start times to the header, rendered as `phase 3/7 - 12/20 queries - 3m12s`.
  - Update the height estimate in `messages.rs:661-692`.

### R-31 Next steps on completed and failed cards (5 h)

- **Evidence:**
  - Complete cards have no actions (`research_widget.rs:439-466`).
  - Failed cards show the reason as one truncated line with no tooltip (`strip.rs:132`).
  - Deck failures use `palette.error` text, which contradicts the module's own rule (`research_widget.rs:607-616` against `:37-41`).
- **Change:**
  - Complete cards get **Open report**, **Build deck** and **Open folder** buttons.
  - Failed cards get an error section on `m3.error_container` with the reason wrapped in full, plus **Retry** (re-dispatch the recorded invocation) and **Copy error**.

### R-32 Run management in the List dialog (7 h)

- **Evidence:**
  - Rows offer only Update and View (`research_list.rs:415-433`).
  - Archived items are always hidden, with no way back (`research_menu.rs:1052`).
  - No surface can unarchive.
- **Change:**
  - Add a row overflow `material::menu` with View deck, Open folder, Copy path, Archive or Unarchive, and Delete. Delete goes through a Material confirm dialog, then `Delete { yes: true }`.
  - Add a **Show archived** chip.
  - Add `/research unarchive` (`transition_status` already exists).

### R-33 Make Update safe (2 h)

- **Evidence:** Update is the first row action and has the same weight as View. One click re-runs the whole pipeline and overwrites `RESEARCH.md`, with no confirmation (`research_list.rs:418-426`).
- **Change:** make View the primary action. Move Update into the overflow menu behind a confirm dialog that shows the recorded invocation.

### R-34 Show running and unreadable items in the List (3.5 h)

- **Evidence:** directories with no report, or a report that does not parse, are skipped (`research_menu.rs:1040-1049`). A running or early-failed run is therefore invisible, and the list contradicts the card.
- **Change:** merge live runs in as "Running" rows. Show unreadable directories with an "Unreadable" status.

### R-35 Search, sort and topic in the List (5 h)

- **Evidence:** the order is fixed to newest first, with no search, no sortable columns, and no topic or created date (`research_list.rs:260-298`), although `ResearchRow` carries both (`research_menu.rs:972-989`).
- **Change:** add a search field and sortable headings, and show the topic as supporting text. This uses the R-41 `material::table`.

### R-36 Reorganise the Create dialog (7 h)

- **Evidence:**
  - All 39 options have equal weight; Limits alone has 14.
  - Choice hints only repeat the values ("shallow | standard | deep", `research_menu.rs:313-337`).
  - Model fields are free text (`:434-437`).
  - Blank numeric fields hide their effective default.
- **Change:**
  - Put Topic first and suggest a Name from it.
  - The first screen shows Topic, Depth, Tier, Mode and Format. Everything else moves under **Advanced**.
  - Hints state the effect, for example "deep: ~3x sources, ~10 min".
  - Model fields become `select` lists over the configured models.
  - Blank fields show the effective default (from `load_research_config`) as placeholder text.

### R-37 Show where Create's errors are (3 h)

- **Evidence:** only the first `problem()` appears, under the tabs (`research_create.rs:347-350`), with no sign of which tab it is on.
- **Change:**
  - Add a `material::badge` per tab: error tone for an invalid field, otherwise a count of fields that differ from the default.
  - Clicking the error message opens its tab and focuses the field.

### R-38 Stop Enter from starting a costly run (2 h)

- **Evidence:** Enter in any of about 30 fields submits (`research_create.rs:310, 321, 336, 344, 358`). Topic and Brief are single-line fields.
- **Change:** submit only with Ctrl+Enter or the button. Make Topic and Brief multi-line.

### R-39 Cross-session research indicator in the status bar (3.5 h)

- **Evidence:**
  - The status bar shows the cryptic `web:1:23` only during the web phase, for the first run (`status_bar.rs:416-430`).
  - After the web phase nothing shows (`event_handler.rs:1785-1787`).
  - It is not clickable.
- **Change:** add an assist chip, for example "Research: synthesis - 2 running", for any live run. A click focuses the owning session and scrolls to the card.

### R-40 Report viewer tools (8 h)

- **Evidence:** `research_view.rs:150-190` shows a headline, the body and a key hint, nothing else.
- **Change:**
  - Add a metadata row: status, sources, updated time, and tokens (from R-16).
  - Add an actions row: Open folder, Copy path, Build or Open deck, Update.
  - Add a heading outline side panel and Ctrl+F find.

### R-40b Readable CLI progress (2 h)

- **Evidence:** `CliObserver` prints every event to stdout as `codemason-research: {json}`, mixed with the human summary (`src/cli.rs:567-571, 982`).
- **Change:** human-readable phase lines on stderr by default, and `--json` for the event stream on stdout.

---

## Phase 5: Aesthetics and Material conformance (~10 h)

### R-41 Add `material::table` and use it in the List (4 h)

- **Evidence:** headings are hand-made `egui::Label`s and rows are divided by `ui.separator()` (`research_list.rs:288, 356-364`). `material` has no table component, which is a gap per AGENTS.md "Material First".
- **Change:** add `material::table` (header row, sortable heading affordance, row height, hover and selection state from `m3` roles), with a test. Then migrate the List to it.

### R-42 Palette roles only (2 h)

- **Evidence:**
  - Marker icons use the legacy `palette.success` and `palette.error` (`research_widget.rs:509-512`).
  - The status bar uses `ThemeColor::Info` (`status_bar.rs:416-430`).
  - Deck failure text is drawn in an error colour.
- **Change:** move to `m3` roles (`primary`, `error`, `tertiary` and their `on_*` pairs). Colour carries state through badges and containers, never through body text.
- **Verify:** check the light and dark themes side by side.

### R-43 Measured layout instead of magic chrome heights (3 h)

- **Evidence:**
  - `CHROME_HEIGHT` is 470 (`research_create.rs:108`) and 250 (`research_list.rs:88`). Column widths are fixed (`research_list.rs:96-99`), so the action buttons scroll away when the estimate drifts.
  - The tri-switch label uses hint style (`research_create.rs:409`), unlike the other field labels.
- **Change:**
  - Lay the dialogs out as a fixed header and footer with a body that fills the remaining space, and give the columns proportional widths.
  - Draw the tri-switch as a labelled segmented button, like the other fields.
- **Verify:** take screenshots at the smallest supported window size, in both themes.

---

## Phase 6: Surface parity, config and docs (~15 h)

### R-44 CLI flag parity (1.5 h)

`src/cli.rs:661-695` hard-codes `None` or `false` for 9 options:

- `summarization_model`
- the three `*_model` options
- `max_web_results`
- `max_local_sources`
- `max_synthesis_sources`
- `brief`
- `evaluate`

Add the clap arguments, which map one-to-one. Also make `--clarify` a plain switch: today it takes an optional bool, so `--clarify rust` fails (`src/cli.rs:265`).

### R-45 One spelling per flag (1 h)

| Option | Slash | CLI | HTTP |
|---|---|---|---|
| age window | `--age` | `--max-age` | `max_age` |
| URL seeds | `--from-url` | `--from-urls` | - |
| fetch concurrency | `--fetch-concurrently` | `--fetch-concurrently` | `fetch_concurrency` |

- Add visible aliases and pick one primary spelling, `--age` and `--from-url`.
- Rename `--fetch-concurrently` to `--fetch-concurrency` and keep the old name as a hidden alias.
- Help and error text say `codemason research`, but the binary is `cdmn` (`cli.rs:1020`, `src/cli.rs:1478`).

### R-46 Generate slash completion from one table (1.5 h)

- **Evidence:** completion (`slash.rs:1208-1242`) lacks the `continue`, `deck` and `config` verbs, about 20 create flags, and `--all`, `--json`, `--yes` and `--force`.
- **Change:** generate it from `research_menu::CREATE_OPTIONS` plus a verb table, so it cannot drift again.

### R-47 Move tuning knobs into config and shorten help (4 h)

- **Evidence:** create takes about 41 flags, while config has 11 keys. Retry delays, timeouts, concurrency and source caps can only be set per run, and they fill the help screen (`cli.rs:1048-1090`).
- **Change:** add `research.limits.*` keys plus `clarify` and `summarization_model`. Keep the tuning flags as hidden overrides, and show the roughly 12 flags users need.

### R-48 HTTP lifecycle parity (4 h)

Add:

- `GET /research?all=true&q=`
- `POST /research/{name}/archive` and `/unarchive`
- `POST /research/{name}/continue`
- `POST /research/{name}/cancel` (from R-20)

Wire the CLI `config` subcommand: its handler at `src/cli.rs:1331` cannot be reached. Remove the other unreachable CLI arms (`:738`, `:1478`).

### R-49 Better validation messages (1 h)

- **Evidence:**
  - `show`, `open` and `delete` with no name pass `""` and report a generic invalid-name error.
  - Unknown switches on `list`, `show` and `delete` are ignored silently.
  - App `create` on an existing name echoes the command and seeds a card, then fails inside the spawn.
- **Change:** print usage for a missing name, reject unknown switches, and check for an existing name before spawning.

### R-50 Bring the docs in line (1.5 h)

- **SPEC slash table** (`SPEC.md:3401`): add `open`, `continue`, `deck`, `config` and `cancel`.
- **SPEC HTTP table** (`:3578-3582`): add `PUT` and the new routes.
- **SPEC "Research Configuration":** list all keys, correct the merge semantics, and remove "GUI only" caveats once R-44 lands.
- **QUICKSTART:** fix `exclude_academic_engines`.
- **CHANGELOG:** update for each phase.

---

## Phase 7: Verify the success measures (~22 h)

Goal: prove each item under "Success measures" below, and close the gaps that proving them turns up. Phases 0 to 6 are merged (`main` at `f4c825fa`). Each measure gets either a check that runs in CI or a recorded measurement, and the result is written into this plan.

Two facts shape this phase:

- **No baseline was recorded.** Phase 1 asked for one, but none is in the repository, and the engine has no counters for it: `codemason-research/src` has no LLM-call or bytes-fetched count. The "before" side has to be measured now, from `ad59e125`, the `main` commit just before the Phase 1 merge (`60297bb1`).
- **The GUI has no Continue.** Cancel, delete, archive, unarchive and open folder are in the GUI; continue is reachable only from slash, CLI and HTTP.

### R-51 Run counters (4 h)

- **Evidence:** a run reports no total time, per-phase time, LLM call count or bytes fetched, so the Phase 1 target cannot be checked.
- **Change:**
  - Count LLM requests and their reported tokens at every `client.chat` call (completions, subject summaries, the planner, the query decomposer), and page body bytes at the web gatherer's fetches. The counts are process-wide (`run_counters`): a run builds its engines in many places, and a counter at the request site cannot miss one.
  - Time each stage from the `SessionEvent::Phase` events the CLI observer already receives. A run announces `web` and `local` together and runs both gatherers at once, so `web`, `local` and `specs` are timed as one `gather+analysis` stage (review of PR 245).
  - Print one summary line at the end of a CLI run, on stderr. The CLI runs one session per process, so the counts are exactly that run's. They go on no outcome and into no report.
- **Verify:** a session test with a fake LLM and fake fetcher asserts the counted requests, tokens and bytes equal what the fakes served.

### R-52 Measure before and after Phase 1 (3 h, plus run time)

- **Change:**
  - Cut a throwaway branch at `ad59e125`, cherry-pick the R-51 commit onto it (resolving by hand), and never merge it.
  - Pick one fixed topic. Run `cdmn research create` at `--depth standard` and `--depth deep` on both builds, three times each, same model and config, same day. Record the median of each count.
  - These are live runs: they spend search and LLM credit. Get the user's go-ahead before starting them, with the expected number of runs (12).
- **Verify:** a results table in this section: build, depth, total time, per-phase time, LLM calls, bytes fetched. The measure passes at 40% less time and 30% fewer LLM calls at `--depth standard`.
- **If it fails:** record which phase misses, and add follow-up items to this plan. Do not tune the engine inside this phase.
- **Result (2026-12-12):** 12 runs, interleaved. Topic: "How do Rust async runtimes (tokio, async-std, smol) differ in scheduling and IO?". Model: `router/router` (the default). Before: `ad59e125` + R-51. After: the R-51 commit (`654927ff`), so before the tier fix (`a69b27d8`). Each cell is the median of three runs. Gather is `local` at standard depth and `web` at deep depth; the two gatherers run at the same time, so their times overlap and are not added. The counted LLM calls equal the provider's own `done frame` lines in each run's log.

  | Build | Depth | Total | Gather | Synthesize | Assemble | LLM calls | Tokens in / out | Fetched |
  | --- | --- | --- | --- | --- | --- | --- | --- | --- |
  | before | standard | 638.9 s | 565.5 s | 68.8 s | 8.4 s | 183 | 561 k / 123 k | 1.9 MB |
  | after | standard | 238.6 s | 158.4 s | 49.9 s | 7.6 s | 201 | 628 k / 142 k | 2.2 MB |
  | before | deep | 718.4 s | 241.4 s | 66.5 s | 426.8 s | 10 | 1114 k / 41 k | 7.0 MB |
  | after | deep | 1029.1 s | 186.3 s | 178.7 s | 644.2 s | 15 | 740 k / 135 k | 8.6 MB |

  - **Time: met.** Standard depth is 63% faster (638.9 s to 238.6 s); every "after" standard run (175 to 241 s) beat every "before" one (611 to 709 s). Almost all of it is the gather phase (565 s to 158 s).
  - **LLM calls: missed.** Standard depth makes 10% *more* calls (183 to 201), not 30% fewer. The after build's phase lines put 180 to 240 calls of each run in the gather phase and 3 after it, so Phase 1 made the gather concurrent without making it ask less.
  - **Deep depth is slower and noisier**, and not part of the measure. Assemble runs 117 to 1154 s after the last LLM call in both builds (one run wrote 722 sources), so it is CPU work, not LLM work.
  - Follow-ups: R-58 and R-59 below.

### R-53 A late failure keeps the gathered sources (3 h)

- **Evidence:** R-03 (bad citation), R-06 (supervisor synthesis), R-16 (`complete_raw`) and R-21 (checkpoint and resume) each have their own tests, but nothing runs the whole path: gather, fail late, continue.
- **Change:** an end-to-end session test with a fake LLM that fails at final synthesis after gathering, for tiered and supervisor mode. Add only what the existing tests (`test_research_resume.rs`, `test_research_integration.rs`, `test_llm_completion.rs`) do not already cover: they cover a *cancelled* run resuming from its checkpoint, but not an LLM *failure*.
- **Verify:** the run does not fail. It writes a report whose summary says the synthesis failed, followed by the mechanical digest, and keeps every gathered source in the outcome, the report and `sources/`. (In both modes the final synthesis is the only LLM call after the gather, so it is the late failure that matters.)

### R-54 Every citation resolves to the right source (3 h)

- **Evidence:** R-04 (stale indices after gap-fill and the synthesis cap) and R-07 (body files colliding across passes) are tested one at a time.
- **Change:** one session test with gap-fill, the synthesis cap and two web passes all active. The fake LLM cites sources by their content, so a wrong index is visible.
- **Verify:** every `[#N]` in the written report names the source whose content was cited, and no `[#N]` is left dangling.

### R-55 Lifecycle actions on every surface (5 h)

- **Change:**
  - Add Continue to the GUI: the List dialog's "More actions" menu, whose confirmation takes an optional follow-up question, and the next steps on a cancelled or failed card (R-31) of a create, continue or update run, using `codemason_gui::material` components.
  - One table of action x surface, `codemason_research::cli::LIFECYCLE_ACTIONS` (cancel, delete, archive, unarchive, continue, open folder; slash verb and HTTP route). The GUI does not depend on the server, so each surface's tests check their own column against it: the List offers every action (Cancel is the running card's Stop), every verb parses, every route is in `openapi::ROUTES`.
  - Open folder is exempt on slash and HTTP: it opens the folder in the file manager of the machine the window runs on, which a typed command and a remote client do not have. SPEC.md says so rather than adding a command or route.
- **Verify:** each column's test fails when a non-exempt cell is removed.

### R-56 Repaint cost stays flat (3 h)

- **Evidence:** R-24 to R-27 throttle refresh, cache the parsed report, build the card log lazily and virtualise the List. A wall-clock check is unreliable here: PERF-078 measured a 94% median swing between two back-to-back runs of the same bench.
- **Change:** count work instead of time. With a running card and a 200 KB report open, render 100 frames in a kittest harness and count report parses, log line builds and List rows laid out.
- **Verify:** the report is parsed once, card log and List work stay bounded by what is on screen, and none of the counts grows with the frame count.
- **Result:** `test_research_repaint_work_stays_flat_over_100_frames` (a 200 KB report is parsed once in 100 frames; a 120-item List lays out the same rows, fewer than 40, every frame) and `test_research_widget_log_work_stays_flat_over_100_frames` (a collapsed log is never built). An open log is rebuilt once per frame, from the whole run record rather than the lines in view; that is flat over frames but grows with the run's length. Follow-up if long runs show it: cache the record by step count.

### R-58 Fewer LLM calls in the standard gather (follow-up, not estimated)

- **Evidence:** R-52: a standard run makes 180 to 240 LLM calls in its gather phase, about one per subject summarized, before and after Phase 1.
- **Change:** to be designed: batch subject summaries, or skip those relevance already rejects. Re-run R-52's standard rows to check.

### R-59 Deep assemble time (follow-up, not estimated)

- **Evidence:** R-52: a deep run's assemble takes 2 to 19 minutes with no LLM calls, in both builds, and grows with the source count.
- **Change:** profile assemble on a saved deep corpus and fix what dominates.

### R-57 Close out (1 h)

- **Change:** mark each success measure with its result and the test or table that proves it; set this plan's status to done; CHANGELOG entry.
- **Verify:** every measure below links to its proof.

---

## Suggested sequencing

1. **Week 1:** Phase 0 (R-01 to R-10 and the small fixes). Record the performance baseline.
2. **Week 2:** R-12, R-13, R-14, R-15, R-11, R-16 (the biggest wall-clock and robustness gains), then R-24 and R-25.
3. **Week 3:** R-20 (cancel), R-21 (checkpoint and resume), R-30, R-31, R-33.
4. **Week 4:** R-32, R-34, R-35, R-36 to R-39, R-41 to R-43.
5. **Week 5:** R-17 to R-19, R-22, Phase 6, R-40.
6. **Week 6:** Phase 7. R-51 first, because R-52 and R-53 use its counters; R-52's live runs wait for the user's go-ahead.

### Success measures

- A `--depth standard` run on the baseline topic is at least 40% faster, with at least 30% fewer LLM calls (measured before and after Phase 1).
  - **Half met (R-52).** 63% faster; 10% more LLM calls, not 30% fewer. See R-52's table; R-58 follows up.
- No run loses its gathered sources to a single late failure (R-03, R-06, R-16, R-21).
  - **Met (R-53).** `tests/test_research_late_failure.rs`: a tiered and a supervisor run whose every LLM call fails still finish, say the synthesis failed, and keep every source.
- Every `[#N]` in a report resolves to the right source (R-04, R-07).
  - **Met (R-54).** `tests/test_research_citations_resolve.rs`: a full-tier run with gap-fill and a source cap cites each source by a marker only its page holds, and every `[#N]` lands on that page's References row. Proving it found that the full and dissertation tiers skipped most of their pipeline (fixed in `a69b27d8`).
- Cancel, delete, archive and unarchive, continue, and open folder are reachable from the GUI, slash and HTTP.
  - **Met (R-55),** with open folder GUI-only by design. `codemason_research::cli::LIFECYCLE_ACTIONS` is the table; `test_research_list_offers_every_lifecycle_action`, `lifecycle_actions_parse_as_slash_commands` and `test_every_research_lifecycle_action_has_its_route` check each column.
- With a run card visible and a 200 KB report open, the GUI repaint cost stays flat (R-24 to R-27).
  - **Met (R-56),** counted rather than timed: see R-56's result. An open card log is rebuilt each frame from the whole record (follow-up noted there).
