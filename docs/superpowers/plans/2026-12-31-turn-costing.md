# Costing each turn: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every turn shows what it cost, from current prices, and no price source can delay or break
codemason.

**Architecture:** A price book in `codemason-agent/src/cost/` prices one request from the user's
settings, the provider's live list, or a models.dev catalog (disk cache, else a bundled snapshot). A
wrapper around `LlmClient` meters every request of a turn, so no request can be missed and a
cancelled one is seen when its stream is dropped. A background task refreshes the catalog daily.

**Tech Stack:** Rust 2024, `reqwest`, `rusqlite`, `chrono`, `wiremock` (already a dev-dependency of
`codemason-agent`). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-31-turn-costing-design.md`

## Global Constraints

- Nothing waits for a price source: no turn, start, exit or command.
- models.dev: 5 s to connect, 60 s in total, 32 MB at most, no retry loop. Next attempt 1 hour after
  a failure, 24 hours after 3 in a row. Ollama account calls: 5 s in total.
- The last good catalog is never replaced by an empty or broken one, and never expires.
- A cost that is not known is never shown as $0.
- `price_refresh` defaults to `true`. When off, models.dev is never contacted. A project's config
  cannot change it.
- Prices are USD per 1,000,000 tokens. Input is the whole prompt; cache reads and writes are parts
  of it.
- Automated tests never contact models.dev or Ollama.
- See each new test fail before the code. Do not weaken an existing assertion; where a test only has
  to build its input differently, keep what it asserts.
- Tests go in `tests/`, are listed in `tests/all.rs`, and write only below `target/temp/`.
- `cargo fmt` after every `.rs` edit; clippy clean; no `unsafe`; no `.unwrap()` in production code;
  ASCII only; `///` on public items.
- Work on branch `claude/turn-costing`. Commit locally; do not push.

## Review Focus

- A provider sends usage after its `Finish`: a compaction stops reading there and would count as a
  request without a price. It must be priced (Task 4).
- An OpenRouter request on the user's own key: `usage.cost` is only OpenRouter's fee. It must not be
  shown as the actual charge (Task 2).
- `/cost` right after a turn ends, before its row is stored: the turn is there, once (Task 6).
- The switch is turned off while a download runs: the download ends and its result is not used
  (Task 5).
- A database last written by the previous version, with $0 rows: they read "cost unknown" (Task 3).

## Files

| File | Responsibility |
| --- | --- |
| `crates/codemason-types/src/cost.rs` (new) | Shared cost types, how states combine, how a cost is written |
| `crates/codemason-types/src/llm.rs`, `event/mod.rs` | The new stream events and bus event |
| `crates/codemason-agent/src/cost/catalog.rs` (new) | Parse models.dev, disk file, snapshot, Ollama corrections |
| `crates/codemason-agent/src/cost/price.rs` (new) | `PriceBook`: which price applies to a request |
| `crates/codemason-agent/src/cost/meter.rs` (new) | `TurnMeter`: meters requests through a wrapped client |
| `crates/codemason-agent/src/cost/refresh.rs` (new) | The daily download |
| `crates/codemason-agent/src/cost/ollama_account.rs` (new) | Balance and 24-hour total |
| `crates/codemason-agent/src/cost/mod.rs` | Re-exports; the old table and `compute_run_cost` go |
| `crates/codemason-agent/assets/price-snapshot.json`, `assets/price-corrections.json` (new) | Bundled prices |
| `scripts/update-price-snapshot.py` (new) | Regenerates the snapshot |
| `crates/codemason-llm/src/providers/usage.rs`, `live_prices.rs` (new) | Read usage details; remember live list prices |
| `crates/codemason-config/src/price_refresh.rs` (new), `config.rs` | The switch, the new price fields |
| `crates/codemason-storage/src/storage.rs` | `run_cost_parts`, new columns, version 36 |
| `crates/codemason-app-core/src/cost_report.rs` (new) | Text of `/cost` |
| `crates/codemason-gui/src/dialogs/banner.rs`, `material/feedback.rs` | The banner at the top of the window |

---

### Task 1: Prices

**Files:** create `codemason-types/src/cost.rs`, `codemason-agent/src/cost/{catalog,price}.rs`, both
assets, the script, `codemason-llm/src/providers/live_prices.rs`; modify `codemason-config/src/config.rs`,
`codemason-llm/src/providers/{openrouter,huggingface}.rs`, `THIRD-PARTY-NOTICES.txt`. Tests:
`codemason-types/tests/test_cost.rs`, `codemason-agent/tests/test_price_{catalog,book}.rs`,
`codemason-config/tests/test_price_settings.rs`.

**Interfaces, produces:**

```rust
// codemason_types::cost
#[serde(rename_all = "snake_case")]
pub enum CostState { Actual, #[default] Estimated, Partial, Unknown, Free, NotBilled }
#[serde(rename_all = "snake_case")]
pub enum CostPurpose { #[default] Chat, Compaction, GoalCheck, SecurityCheck }
pub struct ListPrice { pub input: f64, pub output: f64, pub cache_read: Option<f64>,
    pub cache_write: Option<f64>, pub tiers: Vec<PriceTier> }
pub struct PriceTier { pub above_input_tokens: u64, pub input: f64, pub output: f64,
    pub cache_read: Option<f64>, pub cache_write: Option<f64> }
pub struct RequestCost { pub provider_id: String, pub model_id: String, pub purpose: CostPurpose,
    pub input_tokens: u64, pub output_tokens: u64, pub cache_read_tokens: u64,
    pub cache_write_tokens: u64, pub cost_usd: Option<f64>, pub state: CostState }
pub fn combine_states(states: impl IntoIterator<Item = CostState>) -> CostState;
pub fn format_cost(state: CostState, usd: f64, decimals: usize) -> Option<String>;

// codemason_agent::cost
pub struct RequestUsage { pub provider_id: String, pub model_id: String, pub input_tokens: u64,
    pub output_tokens: u64, pub cache_read_tokens: u64, pub cache_write_tokens: u64,
    pub reported_usd: Option<f64>, pub reported: bool }   // reported: any usage arrived
impl Catalog {
    pub fn from_models_dev(json: &[u8], fetched_at: DateTime<Utc>, etag: Option<String>) -> Result<Self, CatalogError>;
    pub fn from_file(json: &[u8]) -> Result<Self, CatalogError>;
    pub fn to_file(&self) -> Result<Vec<u8>, CatalogError>;
    pub fn snapshot() -> Self;
    pub fn price(&self, provider_id: &str, model_id: &str, at: DateTime<Utc>) -> Option<ListPrice>;
}
pub fn current_catalog() -> Arc<Catalog>;      // process-wide: the disk file, else the snapshot
pub fn install_catalog(catalog: Catalog);
impl PriceBook {
    pub fn new(config: &Config) -> Self;       // holds current_catalog() for the turn
    pub fn price(&self, usage: &RequestUsage, at: DateTime<Utc>) -> (Option<f64>, CostState);
}

// codemason_llm::provider::live_prices
pub fn record(provider_id: &str, model_id: &str, price: ListPrice);
pub fn lookup(provider_id: &str, model_id: &str) -> Option<ListPrice>;

// codemason_config
PriceEntry { provider: Option<String>, cache_read_per_1m: Option<f64>, cache_write_per_1m: Option<f64>, .. }
Config::user_model_cost(&self, provider_id: &str, model_id: &str) -> Option<&Cost>
```

- [ ] **Step 1: Write the tests of the shared types.** Assertions:

```rust
use CostState::*;
assert_eq!(combine_states([]), Unknown);
assert_eq!(combine_states([Actual, Actual]), Actual);
assert_eq!(combine_states([Actual, Free]), Actual);
assert_eq!(combine_states([Actual, Estimated]), Estimated);
assert_eq!(combine_states([Estimated, Unknown]), Partial);
assert_eq!(combine_states([Partial, Actual]), Partial);
assert_eq!(combine_states([Unknown, Unknown]), Unknown);
assert_eq!(combine_states([NotBilled, Estimated]), Estimated);
assert_eq!(combine_states([NotBilled]), NotBilled);
assert_eq!(format_cost(Actual, 0.0123, 4).as_deref(), Some("$0.0123"));
assert_eq!(format_cost(Estimated, 0.0123, 4).as_deref(), Some("~$0.0123"));
assert_eq!(format_cost(Partial, 0.0123, 4).as_deref(), Some("at least $0.0123"));
assert_eq!(format_cost(Unknown, 0.0, 4).as_deref(), Some("cost unknown"));
assert_eq!(format_cost(Free, 0.0, 4).as_deref(), Some("free"));
assert_eq!(format_cost(NotBilled, 0.0, 4), None);
// A real cost that rounds to nothing is not shown as $0.
assert_eq!(format_cost(Estimated, 0.000_01, 4).as_deref(), Some("~<$0.0001"));
```

- [ ] **Step 2: Run them, see them fail, write `cost.rs`, see them pass.**
  `cargo nextest run -p codemason-types -E 'test(test_cost::)'`
- [ ] **Step 3: Write the catalog tests** with a small models.dev extract as a string in the test:
  - `parses_known_providers_only`: `anthropic`, `ollama-cloud` and an unmapped provider go in; the
    unmapped one is dropped; `price("anthropic", "claude-opus-5-6", t)` is 4 / 20 / 0.2 / 5.
  - `maps_provider_names`: one lookup for each row of the spec's table; `generic_openai` is `None`.
  - `bad_entries_are_skipped`: a negative, a string and a missing `input` are dropped, the good
    neighbour stays. A model without `cost` is `None`. A 0 / 0 price is `Some` with zeros.
  - `unusable_documents_are_errors`: `{}`, `[]`, `not json`, and a document with no usable price.
  - `file_round_trip`: `from_file(to_file(c))` keeps prices, date and `ETag`; a file with another
    `format` number is an error.
  - `snapshot_has_prices_for_ollama_cloud`: `glm-5.4` is 1.4 / 4.4 / 0.26 in `Catalog::snapshot()`.
  - `deepseek_peak`: `deepseek-v4.1-flash` input is 0.15 on Thu 2026-12-31 at 11:59 UTC, 0.30 at
    12:00 and 17:59, 0.15 at 18:00, 0.30 on Fri 2027-01-01 at 12:00, 0.15 on Sat 2027-01-02 at 13:00.
  - `dated_deepseek_follows_family`: `deepseek-v4.1-flash:1214` has the same prices, also when the
    catalog lists only the family; `gpt-oss:999b` is `None`.
  - `correction_gives_way`: with the catalog's `deepseek-v4.1-flash` input changed to 0.20, the peak
    price is 0.20; with a price for `beam` in the catalog, that price is used.
- [ ] **Step 4: Write `catalog.rs`, the script and the assets.**
  - File format: `{"format":1,"fetched_at":"...","etag":"...","prices":{"<models.dev provider>":{"<model>":ListPrice}}}`,
    `prices` in sorted order so the snapshot diffs well.
  - models.dev `tiers[]` entries with `tier.type == "context"` become `PriceTier` with
    `above_input_tokens = tier.size`; `context_over_200k` is ignored because `tiers` repeats it.
  - A correction is `{model, when: "peak"|"always", replaces: ListPrice|null, price: ListPrice}`.
    It applies only if the catalog's price equals `replaces` (`null`: no price). Values: spec,
    section 4. `replaces` for the DeepSeek rows is the off-peak price.
  - The disk file is `price-catalog.json` in `Config::global_config_dir()`. An unreadable file logs
    one warning and the snapshot is used.
  - The script reads a models.dev file given as its argument, or downloads it, and writes the
    snapshot. Add the MIT notice of models.dev to `THIRD-PARTY-NOTICES.txt`.
- [ ] **Step 5: Run.** `cargo nextest run -p codemason-agent -E 'test(test_price_catalog::)'`, all pass.
- [ ] **Step 6: Write the price book tests:**
  - `cached_tokens_cost_less`: `ollama_cloud/glm-5.4`, 1,000,000 in of which 800,000 cached, 10,000
    out: 0.532 (within 1e-9), `Estimated`.
  - `cached_without_a_rate_costs_input`: `mistral-large-3:675b`, 1,000,000 in, all cached: 0.5.
  - `tier_starts_above_the_limit`: `claude-haiku-5-5` with 100,000 in is priced at 0.1, with 100,001
    at 0.5.
  - `order_of_sources`: for one model priced everywhere: reported charge, then `prices` entry, then
    `user_model_cost`, then live price, then catalog. Remove one source at a time.
  - `price_entry_with_provider`: applies to that provider only; without `provider`, to all.
  - `states`: reported charge is `Actual`; `reported: false` is (`None`, `Unknown`); unknown model is
    (`None`, `Unknown`); a 0 / 0 price is (`Some(0.0)`, `Free`); `ollama` and `openai_account` are
    (`None`, `NotBilled`), also with `reported: false`.
- [ ] **Step 7: Write the config tests:** an old `prices` entry without the new fields still loads;
  after `merge_project`, `user_model_cost` returns the user's value when the project sets
  `provider.x.models.y.cost`, and `None` when only the project sets it.
- [ ] **Step 8: Write `price.rs`, the config fields and `live_prices.rs`.** `merge_project` captures
  the user's model costs in a private `#[serde(skip)]` field before merging, as it does for
  `project_permission`. The OpenRouter parser records `prompt`, `completion`, `input_cache_read` and
  `input_cache_write` times 1,000,000, only when prompt and completion are both present and not
  negative; Hugging Face records the cheapest live backend, all rates from that same backend.
  `ModelInfo.cost` stays as it is.
- [ ] **Step 9: Run** the tests of the four crates, then commit:
  `feat(cost): price book with models.dev catalog and Ollama corrections`.

### Task 2: What each provider reports

**Files:** modify `codemason-types/src/llm.rs`, `codemason-llm/src/providers/{anthropic,bedrock,copilot,gemini,huggingface,ollama_cloud,openai_responses,openrouter,xai,sse,router_client}.rs`,
and the exhaustive matches in `one_shot.rs`, `research_adapter.rs`, `codemason-bench/src/model.rs`;
create `codemason-llm/src/providers/usage.rs`. Tests: `codemason-llm/tests/test_usage_details.rs`,
`test_router_client.rs`.

**Interfaces, produces:** two new variants of `StreamEvent`:

```rust
/// Follows the `Usage` it belongs to. Zero and `None` mean not reported.
UsageDetails { cache_read_tokens: u64, cache_write_tokens: u64, cost_usd: Option<f64> },
/// The model that answers, when it is not the one that was asked (Model Router). Comes first.
ServedBy { provider_id: String, model_id: String },
```

- [ ] **Step 1: One live check, only after the owner says yes in chat.** Send one short request twice
  to an Ollama Cloud model with a long identical prefix and look at the final message: is
  `prompt_eval_cached_count` there, and is `prompt_eval_count` the whole prompt? Never print the key.
  Write the answer into the spec, "Checks before building on them". If the count leaves the cached
  part out, add it in the decoder. Do the same for Gemini's `thoughtsTokenCount` if the owner has a
  key. Without a yes, go on with what the documentation says and list this as open.
- [ ] **Step 2: Write the decoder tests**, one recorded reply per row, each also without the new
  fields (then no `UsageDetails` is sent and nothing fails):

| Provider | Reply contains | Expect |
| --- | --- | --- |
| Ollama Cloud | `prompt_eval_count: 1000, prompt_eval_cached_count: 800, eval_count: 5` | input 1000, read 800 |
| Anthropic | `input_tokens: 100, cache_read_input_tokens: 800, cache_creation_input_tokens: 50` | input 950, read 800, write 50 |
| Bedrock Converse | `inputTokens: 100, cacheReadInputTokens: 800, cacheWriteInputTokens: 50` | input 950, read 800, write 50 |
| OpenAI Responses | `input_tokens: 1000, input_tokens_details: {cached_tokens: 800, cache_write_tokens: 50}` | input 1000, read 800, write 50 |
| OpenAI-compatible chat | `prompt_tokens: 1000, prompt_tokens_details: {cached_tokens: 800}` | input 1000, read 800 |
| Gemini | `promptTokenCount: 1000, cachedContentTokenCount: 800, candidatesTokenCount: 5, thoughtsTokenCount: 20` | input 1000, read 800, output 25 |
| OpenRouter | `cost: 0.0123, is_byok: false` | cost 0.0123 |
| OpenRouter, own key | `cost: 0.0006, is_byok: true` | cost `None` |
| xAI | `cost_in_usd_ticks: 158500` | cost 0.00001585 |
| Generic OpenAI | `cost: 9.99` | cost `None`: the unit is not known |

- [ ] **Step 3: See them fail, then write `usage.rs` and use it in the decoders.** The shared SSE
  parser learns from its spec whether a reported charge is OpenRouter's, xAI's or to be ignored.
- [ ] **Step 4: Router test and code:** the first event of a routed stream is
  `ServedBy { "<provider>", "<model>" }`.
- [ ] **Step 5: Run** `cargo nextest run -p codemason-llm -p codemason-types`. All pass, the existing
  usage tests unchanged. Commit: `feat(llm): report cached tokens and the provider's own charge`.

### Task 3: Storing the parts of a turn

**Files:** modify `codemason-storage/src/storage.rs`, `codemason-types/src/cost.rs`,
`codemason-agent/src/session/archive.rs`, `docs/sqlite.md`. Tests:
`codemason-storage/tests/test_run_cost_parts.rs`; existing `test_run_cost_summaries.rs`,
`test_usage_stats.rs`.

**Interfaces, produces:**

```rust
// codemason_types::cost
pub struct CostDetail { pub run_id: String, pub state: CostState, pub requests: u64,
    pub cache_read_tokens: u64, pub cache_write_tokens: u64 }          // Default
pub struct CostPart { pub provider_id: String, pub model_id: String, pub purpose: CostPurpose,
    pub requests: u64, pub input_tokens: u64, pub output_tokens: u64, pub cache_read_tokens: u64,
    pub cache_write_tokens: u64, pub cost_usd: f64, pub state: CostState }
pub fn group_parts(requests: &[RequestCost]) -> Vec<CostPart>;  // by provider, model, purpose

// codemason_storage::storage
RunCostSummaryRow { .., #[serde(default)] pub detail: CostDetail }
UsageStatsRow { .., pub cache_read_tokens: u64, pub state: CostState }
pub struct StoredCostPart { pub run_id: Option<String>, pub part: CostPart }
Storage::create_run_cost(&self, row: &RunCostSummaryRow, parts: &[CostPart]) -> Result<()>;
Storage::create_cost_parts(&self, session_id: &str, parts: &[CostPart]) -> Result<()>;  // no turn
Storage::session_cost_parts(&self, session_id: &str) -> Result<Vec<StoredCostPart>>;
Storage::subagent_cost_parts(&self, session_id: &str, since: Option<&str>) -> Result<Vec<StoredCostPart>>;
```

- [ ] **Step 1: Write the tests:**
  - `migration_keeps_old_rows`: a version 35 database with one row at $0.5 and one at $0 opens; they
    read `Estimated` and `Unknown`; opening it again changes nothing.
  - `turn_and_parts_are_one_write`: `create_run_cost` for a session that does not exist fails and
    leaves no part.
  - `old_rows_count_as_a_part`: `session_cost_parts` returns a turn without parts as one `Chat` part
    with an empty provider.
  - `stats_split_a_turn_by_model`: a turn on `m1` with a compaction on `m2` gives two rows; runs are
    1 and 1; the tokens and cost of each are its own; the turn's time counts for `m1` only.
  - `manual_compaction_is_not_a_run`: parts without a turn add cost but no run.
  - `subagents_are_found_at_any_depth`: child and grandchild sessions are included, the session itself
    and a sibling are not; `since` leaves out older parts.
  - `deleting_a_session_deletes_its_parts`.
- [ ] **Step 2: See them fail, then write it.** `SCHEMA_VERSION` 36. Table `run_cost_parts`: `id`,
  `run_id` (NULL for no turn), `session_id`, `created_at` and the fields of `CostPart`, with an index
  on (`session_id`, `created_at`). `run_cost_summaries` gets `state`, `requests`,
  `cache_read_tokens`, `cache_write_tokens` through the `pragma_table_info` pattern of
  `add_workflow_job_columns`; set the state of old rows only when the column is added. Add the table
  to the list used when sessions are deleted. The row's `id` is the `run_id`.
- [ ] **Step 3: Existing constructors** of `RunCostSummaryRow` get `detail: CostDetail::default()`.
  No assertion changes.
- [ ] **Step 4: Run** `cargo nextest run -p codemason-storage` and
  `cargo test --doc -p codemason-storage`. Commit: `feat(storage): keep the parts of a turn's cost`.

### Task 4: Metering every request of a turn

**Files:** create `codemason-agent/src/cost/meter.rs`; modify `cost/mod.rs`,
`session/{processor,loop_steps,compaction_ops,dispatch}.rs`, `codemason-types/src/event/mod.rs`,
`codemason-server/src/{sse.rs,routes/openai.rs}`. Tests: `codemason-agent/tests/test_turn_meter.rs`,
`test_run_cost.rs`, `test_run_cost_summary.rs`, `test_loop_goal_check.rs`,
`codemason-server/tests/test_event_to_sse.rs`.

**Interfaces, consumes:** `PriceBook`, `RequestCost`, `group_parts`, `create_run_cost`.
**Produces:**

```rust
impl TurnMeter {   // Clone: a shared handle
    pub fn new(book: PriceBook, on_request: impl Fn(&RequestCost) + Send + Sync + 'static) -> Self;
    pub fn wrap(&self, client: Arc<dyn LlmClient>, provider_id: &str, purpose: CostPurpose) -> Arc<dyn LlmClient>;
    pub fn requests(&self) -> Vec<RequestCost>;
}
Event::RequestCosted { session_id: String, run_id: String, cost: RequestCost }
Event::RunCostSummary { .., detail: CostDetail }
```

- [ ] **Step 1: Write the meter tests** with a scripted `LlmClient`:
  - `two_usage_events_are_one_request`: input 950 then output 7: one record, 950 / 7.
  - `details_and_served_by`: tokens and provider come from `UsageDetails` and `ServedBy`.
  - `dropped_stream_counts_as_unknown`: `chat` returned a stream, it is dropped after one text delta:
    one record, `Unknown`, `cost_usd: None`.
  - `refused_request_does_not_count`: `chat` returns an error: no record.
  - `usage_after_finish_is_seen`: for `Compaction`, `Finish` then `Usage`; the consumer stops at
    `Finish`: the record has the usage.
  - `silence_after_finish_does_not_hang`: for `Compaction`, a stream that sends `Finish` without usage
    and never ends: with paused tokio time, the consumer gets `Finish` after 2 s.
  - `chat_events_pass_unchanged`: for `Chat`, the same events in the same order, none held back.
- [ ] **Step 2: Write `meter.rs`.** The wrapped stream records once: at its end or when it is dropped.
  Only for purposes other than `Chat`, a `Finish` that comes before any usage is held back until usage
  arrives, the stream ends, or 2 s pass. The price is taken at the time `chat` was called.
- [ ] **Step 3: Write the turn tests:** a turn with a tool call and a text reply has 2 requests; a goal
  check on another model gives a second part at that model's price; an in-turn compaction gives a
  `Compaction` part; a cancelled turn publishes a `Partial` or `Unknown` summary; a manual
  `compact_session` stores parts and publishes no `RunCostSummary`.
- [ ] **Step 4: Use the meter in a turn.** Create it next to `usage_accum` in `process_user_message`.
  `TurnClient.client` becomes the client wrapped as `Chat`; add `TurnClient.unmetered` for the raw one,
  so a check that uses the turn's model wraps the raw client and is not counted twice. Wrap for:
  - the goal check (`check_goal_once`), the security check (where `security_analyzer_client` is
    called in `processor.rs`), and every caller of `compaction::compact` and `emergency_compact`.
  - `compact_session` makes its own meter and stores with `create_cost_parts`.

  `run_cost_summary_publisher` reads the meter, stores with `create_run_cost` in `spawn_blocking` as
  today, and publishes. `on_request` publishes `RequestCosted`. The security check of a workflow's own
  step (`workflow/steps.rs`) is not part of a chat turn and stays as it is.
- [ ] **Step 5: Remove** `spawn_usage_listener`, `record_check_usage`, `check_usage`, `builtin_prices`,
  `merged_prices` and `compute_run_cost`. The token budget of a loop keeps working: its tests pass
  unchanged. `test_run_cost.rs` and `test_run_cost_summary.rs` price through `PriceBook` with a
  `prices` table of their own; the numbers they expect stay.
- [ ] **Step 6: Server.** `run_cost_summary` gets `run_id`, `state`, `requests`, `cache_read_tokens`
  and `cache_write_tokens`; a new SSE event `request_costed` carries `RequestCosted`. The fields that
  exist keep their names. Other matches on these events take the new field with `..`.
- [ ] **Step 7: Run** `cargo nextest run -p codemason-agent -p codemason-server -p codemason-types`.
  Commit: `feat(cost): meter every request of a turn`.

### Task 5: The daily refresh

**Files:** create `codemason-agent/src/cost/refresh.rs`, `codemason-config/src/price_refresh.rs`; modify
`codemason-config/src/{config,lib}.rs`, `codemason-app-core/src/app/startup.rs`, `src/main.rs`
(`serve`). Tests: `codemason-agent/tests/test_price_refresh.rs`,
`codemason-config/tests/test_price_settings.rs`.

**Interfaces, produces:**

```rust
// codemason_config::price_refresh: same functions as activity_log, over RuntimeFlag("price_refresh", true)
pub fn is_enabled() -> bool;  pub fn persist_price_refresh(enabled: bool) -> anyhow::Result<()>;

pub struct RefreshSource { pub url: String, pub connect: Duration, pub total: Duration, pub max_bytes: usize }
impl Default for RefreshSource { /* https://models.dev/api.json, 5 s, 60 s, 32 MiB */ }
pub enum RefreshOutcome { Updated, Unchanged }
pub async fn refresh_once(source: &RefreshSource, file: &Path) -> Result<RefreshOutcome, RefreshError>;
pub fn next_delay(since_success: Option<Duration>, failures: u32) -> Duration;
pub fn start(source: RefreshSource, file: PathBuf) -> tokio::task::JoinHandle<()>;
pub fn last_refresh_failed() -> bool;
```

- [ ] **Step 1: Write the tests** (`wiremock`, or a plain `TcpListener` where the server misbehaves;
  limits of 200 ms):
  - each of these returns an error in under 2 s and leaves the file and `current_catalog()` as they
    were: 404, 500, a redirect loop, a server that accepts and never answers, a body that stalls half
    way, a body over `max_bytes` with and without a `Content-Length`, broken JSON, `{}`;
  - 200 installs the new catalog and writes the file; the next call sends its `ETag`; 304 keeps the
    prices and moves the date;
  - `next_delay`: never succeeded, no failure: 0; success 1 h ago: 23 h; 1 or 2 failures: 1 h; 3: 24 h;
  - switch off: `start` makes no request; switched off during a slow download: the result is not
    installed;
  - a turn against a scripted model finishes in under 2 s while the price server hangs;
  - config: the default is `true`; a project with `price_refresh` `true` or `false` does not change
    the user's value.
- [ ] **Step 2: Write it.** Own `reqwest` client, at most 5 redirects, `https` only when the source
  is `https`. Count bytes while reading. Parse and write in `spawn_blocking`, with
  `codemason_types::guard::write_atomic`. Check the switch before the request and before installing.
  One `tracing::warn!` per failure, without the body. The loop sleeps for `next_delay`, at most 1 hour
  at a time, so the switch and a sleeping laptop are noticed.
- [ ] **Step 3: Start it** in `App::start_background_services` and in `serve`; abort it when the app or
  the server ends. `merge_project` restores the user's value.
- [ ] **Step 4: Run** both test files. Commit: `feat(cost): refresh prices daily in the background`.

### Task 6: What the user sees

**Files:** create `codemason-app-core/src/cost_report.rs`; modify `app/{event_handler,models,slash,state,session_view}.rs`,
`usage_stats.rs`, `src/main.rs` (export). Tests: `codemason-app-core/tests/test_cost_report.rs`,
`test_run_cost_banner.rs`, `test_stats_command.rs`, `test_slash_commands.rs`,
`test_session_models_state_deep.rs`.

**Interfaces, produces:**

```rust
pub struct CostReport { pub parts: Vec<CostPart>, pub subagents: Vec<CostPart>, pub duration: Option<String>,
    pub prices_from: DateTime<Utc>, pub refresh_on: bool, pub refresh_failed: bool }
impl CostReport { pub fn render(&self) -> String }
```

- [ ] **Step 1: Write the tests:**
  - banner: `1234+567 tokens * ~$0.0123` for `Estimated`; `$0.0123` without `~` for `Actual`;
    `cost unknown`; `free`; for `NotBilled` the cost field is left out. With a sub-agent that stored
    $0.113 during the turn: `~$0.0462 + sub-agents ~$0.1130`; one that ended before the turn began is
    not there. The log line has `(71040 cached)` after the tokens when there are any.
  - `/cost`: the labels of the spec's example; a sub-agents line and `Total with sub-agents:` only when
    there are any; a tool-only step counts; the same total after the app is built again on the same
    database; a running turn is included; a turn that has ended and is not stored yet is included once.
  - `/cost` last line: `Prices: models.dev, 2026-12-31. Daily refresh: on`, with
    `, last refresh failed` when so; `Prices: built in, <date>` for the snapshot.
  - `/cost refresh on`, `off`: saved, confirmed, and used at once. `/cost refresh` shows the state;
    anything else shows the usage line.
  - `/stats`: a total that contains unknown turns reads `at least $...`; `--json` gets `state` and
    `cache_read_tokens` per model and in the total.
- [ ] **Step 2: Write it.** `on_run_cost_summary` keeps its two existing texts and changes only the cost
  field. The session keeps the `RequestCost`s of the running and the last ended turn with their
  `run_id`; `/cost` adds those whose `run_id` is not stored. `/cost` no longer reads
  `llm_request_stats`; other readers keep it. The two tests that fill that list to test `/cost` store
  parts instead and keep every assertion.
- [ ] **Step 3: Export:** `--include-cost` includes the new fields and the parts.
- [ ] **Step 4: Run** `cargo nextest run -p codemason-app-core -p codemason-gui`. Commit:
  `feat(cost): show actual, estimated and unknown costs`.

### Task 7: The turn banner at the top of the window

**Files:** modify `codemason-gui/src/material/feedback.rs`, `codemason-gui/src/dialogs/{banner,progress}.rs`,
`codemason-gui/src/shell.rs`, `codemason-gui/src/shell/session_windows.rs`. Tests:
`codemason-gui/tests/test_dialogs_more.rs`, `test_material_feedback.rs`.

**Interfaces, produces:**

```rust
// material::feedback: like `snackbar`, with its upper edge at `top` instead of at the bottom
pub fn snackbar_at_top(ctx: &egui::Context, palette: &Palette, id: Id, label: &str, text: &str,
    action: Option<&str>, top: f32) -> bool;
// dialogs::banner: each window's shell calls it every frame, after its title strip and ribbon
pub fn set_content_top(ctx: &egui::Context, top: f32);   // kept per viewport
```

- [ ] **Step 1: Write the tests:**
  - `banner_is_below_the_ribbon`: its top is at or below the ribbon's lower edge and its bottom is in
    the upper half of the window; the same with the ribbon collapsed; it does not touch the prompt.
  - `banner_is_below_the_title_strip_of_a_session_window`.
  - `banner_and_progress_card_do_not_overlap`: with a model download shown, their rectangles do not
    intersect.
  - `snackbar_stays_at_the_bottom`: the research alert is still in the lower half.
- [ ] **Step 2: See them fail, then write it.** `snackbar_surface` takes the edge and the pivot
  (`CENTER_TOP` or `CENTER_BOTTOM`), so both snackbars share one look. The banner's top is the lower of
  the content top and the bottom of the progress card if that is shown, plus `SNACKBAR_MARGIN`. Dismiss,
  the key rule, the expiry, and "one notice at a time" stay as they are. Correct the two comments in
  `banner.rs` that say bottom.
- [ ] **Step 3: Run** `cargo nextest run -p codemason-gui`; the existing banner tests pass unchanged.
  Look at a screenshot in the light and the dark theme. Commit:
  `feat(gui): show the turn banner at the top of the window`.

### Task 8: Ollama account lines in `/cost`

**Files:** create `codemason-agent/src/cost/ollama_account.rs`; modify `app/slash.rs`, `app/housekeeping.rs`.
Tests: `codemason-agent/tests/test_ollama_account.rs`, `codemason-app-core/tests/test_cost_report.rs`.

**Interfaces, produces:**

```rust
pub enum IncludedCredit { Usd { left: f64, allowance: f64 }, Percent { session: f64, weekly: f64 } }
pub struct OllamaAccount { pub included: IncludedCredit, pub purchased_usd: f64, pub last_24h_usd: Option<f64> }
pub async fn fetch(api_key: &str, base: &str, total: Duration) -> Result<OllamaAccount, AccountError>;
pub fn render(result: &Result<OllamaAccount, AccountError>) -> String;
```

- [ ] **Step 1: Write the tests** with the two example replies from Ollama's documentation:
  - credits: `Ollama account: $72.50 of $100.00 included credit left, $25.00 purchased`;
  - older plan: `Ollama account: 75% of the session and 40% of the week left, $25.00 purchased`;
  - usage: `Ollama total, last 24 hours, all programs: $0.02`; left out when only that call fails;
  - 401, 404, 429, broken JSON and a server that never answers: `Ollama account figures not available`
    within the time limit; the key is in no message or log;
  - `/cost` returns at once while the server hangs, and the line comes later, in the session that asked;
  - no call when the session has no `ollama_cloud` request, or the base URL is not
    `https://ollama.com`; a second `/cost` within a minute makes no new call.
- [ ] **Step 2: Write it.** Both calls run together under one 5 s limit, without redirects, so the key
  cannot go to another host. The result reaches the app through a channel drained in housekeeping,
  like `code_index_startup_rx`.
- [ ] **Step 3: Run** both test files. Commit: `feat(cost): show Ollama Cloud credit in /cost`.

### Task 9: Documents and the full check

- [ ] **Step 1: Update** `SPEC.md` 21.2 and the `/cost` row, `QUICKSTART.md` (the `/cost` row and
  `/cost refresh on|off`), `GUI-QUICKSTART.md` 3.4 (what the banner says), `docs/howtos/config.md` (`prices`, `price_refresh`, and what is not
  included: discounts, OpenRouter's purchase fee, Copilot's old annual plans), `CHANGELOG.md`.
- [ ] **Step 2: Run the guards** (project skill `guards`): `cargo fmt --check`, clippy, the dead-code
  lint, `cargo doc` with `-D warnings`, and the `scripts/check-*` scripts.
- [ ] **Step 3: Run the whole suite once**, with the output in a file:
  `timeout 1500 cargo nextest run --workspace --no-fail-fast > target/temp/turn-costing-tests.log 2>&1`.
  If it does not finish in that time, run it crate by crate. Fix every failure.
- [ ] **Step 4: Look at the real app:** one Ollama Cloud turn, `/cost`, `/cost refresh off`, a restart,
  `/cost` again. Ask the owner first: this uses their credit.
- [ ] **Step 5: Commit** `docs: turn costing`. Do not push.
