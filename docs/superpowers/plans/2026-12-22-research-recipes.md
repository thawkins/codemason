# Research Recipes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give research three types (Report, Comparison, Tracker), each at shallow, standard or deep, with a short Create screen and honest live progress.

**Architecture:** A new `recipe` module in `codemason-research` holds one small pipeline per type. Rules are pure functions; model calls go through `AskModel` and web calls through `WebGatherer`. Report keeps the existing pipeline with its limits set from a depth table. The app carries structured progress and the review pause; the GUI draws them.

**Tech Stack:** Rust 2024, tokio, serde, egui, `codemason_gui::material`, cargo-nextest. No new crates.

**Spec:** `docs/superpowers/specs/2026-12-22-research-recipes-design.md`

## Stages

Each stage leaves `main` working and can be its own pull request.

| Stage | Tasks | What works after it |
|---|---|---|
| A. Base | 1-5 | Depth is real for Report; types parse and are recorded |
| B. Comparison | 6-9 | `/research create ... --type compare` end to end |
| C. Tracker | 10-12d | `--type track`, newsletters, schedules, a report turned into a tracker; source support in all three types; robots.txt and agents.txt; PDF, Word, PowerPoint and JavaScript pages |
| D. Screens | 13-18 | Create, review, card, viewer, list |
| E. Finish | 19-20 | HTTP, docs, live check |

## Global Constraints

- Run `cargo fmt` after every `.rs` edit; `cargo fmt --check` and `cargo clippy -p <crate> --all-targets` are clean before each commit.
- Tests live in `crates/<crate>/tests/test_*.rs`, registered in that crate's `tests/all.rs`. No inline test modules.
- Run tests as `timeout 1500 cargo nextest run -p <crate> -E 'test(<file>::)'`. Do not run the full suite per task.
- See each new test fail before implementing. Never weaken an existing assertion.
- No new `unsafe`. No `.unwrap()` or `.expect()` in production code. Match enums exhaustively.
- `//!` on every module, `///` on every public item. ASCII only in code and comments.
- Tests write only under `target/temp/` or `test_temp_dir()`.
- GUI is built from `codemason_gui::material` and `Palette::m3`.
- Page text goes to a model only through `document::neutralise_fenced_body`. Names and values from pages go through `io::sanitize_inline`, capped at 80 and 200 characters.
- No model reply is used as a file name, URL or command.
- Commit messages end with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Do not push.

## Review Focus

1. **The model returns prose, half a JSON object, or an empty list.** One retry, then the stage fails with a message naming the stage; no partial file is written. (Task 5)
2. **The prompt names 20 options, one option, or the same option twice.** 20 keeps the first 12 and says so; one named option is kept and others are found; duplicates merge. (Task 6)
3. **The second tracker run happens the same day, or after a failed run.** A new `-2` edition; a failed run leaves the last snapshot current. (Tasks 10, 11)
4. **Nobody answers, or the app closes, while a run waits for review.** Continues after 5 minutes unless edited; a closed app leaves an item that can be updated. (Task 13)
5. **`--age` leaves few or no pages.** Dates are often missing. The run says how many pages it left out, never widens the span, and a tracker does not lose its earlier items. (Tasks 9, 11)
6. **An item name or value holds `|`, a newline, Markdown or an instruction to the model.** It renders as plain text in one table cell and changes nothing else. (Tasks 8, 11)

## File Map

All under `crates/codemason-research/src/` unless a crate is given.

| File | Responsibility |
|---|---|
| `session/{config,events,supervisor,gather,synthesis}.rs` | Moved out of `session.rs`, unchanged |
| `recipe/mod.rs` | `RecipeContext`, `run_recipe` dispatch |
| `recipe/kind.rs`, `depth_plan.rs` | Types, options, section 5 tables |
| `recipe/events.rs`, `report.rs` | Progress events; stages for the existing pipeline |
| `recipe/model.rs`, `evidence.rs`, `setup.rs` | JSON asks, quote-checked values, `plan.json` and review |
| `recipe/compare/*` | understand, discover, cells, score, render, pipeline |
| `recipe/track/*` | items, snapshot, diff, recheck, render, pipeline |
| app-core `app/research_review.rs` | Review gate and pending review |
| gui `material/choice_card.rs` | Selectable card |
| gui `dialogs/research_review.rs`, `research_comparison_tab.rs`, `research_updates_tab.rs` | New screens |

---

## Stage A: Base

### Task 1: Split `session.rs` by moving code

**Files:**
- Create: `crates/codemason-research/src/session/{config,events,supervisor,gather,synthesis}.rs`
- Modify: `crates/codemason-research/src/session.rs`

**Interfaces:**
- Produces: the same public paths as today, through `pub use` in `session.rs`.

- [ ] **Step 1: Record the baseline**

Run: `timeout 1500 cargo nextest run -p codemason-research --no-fail-fast > target/temp/research-baseline.txt 2>&1`
Expected: PASS. Fix any failure first, in its own commit.

- [ ] **Step 2: Move, changing nothing but visibility**

  - `config.rs`: `SessionConfig` to `ModelConfig` and their impls
  - `events.rs`: `SessionPhase` to `NoopObserver`
  - `supervisor.rs`: `run_supervisor`, `collect_supervisor_research` and the two supervisor checkpoint functions
  - `gather.rs`: `gather_*`, `run_gap_fetch`, `overlapped_gather`, `run_iterative_pass`, `apply_run_web_settings`, the two seed functions
  - `synthesis.rs`: `run_analysis` to `choose_final_title`, `extract_concepts_section`

  Widen private items to `pub(super)` only.

- [ ] **Step 3: Verify nothing changed**

Run the Step 1 command to `target/temp/research-after.txt`.
Expected: the same test count, all PASS. `git diff --stat` shows no file outside `src/session*`.

- [ ] **Step 4: Commit** - `refactor(research): split session.rs into config, events, supervisor, gather and synthesis`

### Task 2: Types and the depth table

**Files:**
- Create: `recipe/mod.rs`, `recipe/kind.rs`, `recipe/depth_plan.rs`
- Modify: `lib.rs`
- Test: `tests/test_recipe_depth_plan.rs`

**Interfaces:**
- Consumes: `run_config::{Depth, Tier}`
- Produces:

```rust
pub enum ResearchKind { Report /* default */, Compare, Track }
impl ResearchKind { pub const fn as_str(self) -> &'static str; pub fn parse(s: &str) -> Option<Self>; }
pub struct RecipeOptions { pub kind: ResearchKind, pub alternatives: Vec<String>, pub properties: Vec<String>, pub no_review: bool }
pub struct ReportPlan  { pub tier: Tier, pub max_queries: usize, pub pages_per_query: Option<usize>, pub max_findings: usize, pub web_secs: u64 }
pub struct ComparePlan { pub alternatives: usize, pub properties: usize, pub discovery_queries: usize, pub discovery_pages: usize, pub queries_per_alternative: usize, pub pages_per_query: usize, pub gap_rounds: usize, pub web_secs: u64 }
pub struct TrackPlan   { pub queries: usize, pub pages_per_query: usize, pub max_items: usize, pub max_rechecks: usize, pub recheck_searches: usize, pub web_secs: u64 }
pub struct Bounds { pub searches: usize, pub pages: usize }
pub const fn report_plan(depth: Depth) -> ReportPlan;   // likewise compare_plan, track_plan
impl ComparePlan { pub const fn bounds(&self, alternatives: usize) -> Bounds; }
impl TrackPlan { pub const fn bounds(&self) -> Bounds; }  // a re-check reads its page, plus 1 page per search
pub fn cost_line(kind: ResearchKind, depth: Depth, topic: &str) -> String;
pub fn stated_count(topic: &str) -> Option<usize>;        // "top 5", "best 3", "5 best"; 1..=12
pub const MAX_ALTERNATIVES: usize = 12;
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn test_compare_bounds_match_the_spec() {
    for (depth, n, searches, pages) in
        [(Depth::Shallow, 3, 8, 18), (Depth::Standard, 5, 23, 52), (Depth::Deep, 8, 53, 148)]
    {
        let plan = compare_plan(depth);
        assert_eq!(plan.alternatives, n);
        assert_eq!(plan.bounds(n), Bounds { searches, pages });
    }
}

#[test]
fn test_standard_report_is_todays_default() {
    let plan = report_plan(Depth::Standard);
    assert_eq!((plan.tier, plan.max_queries, plan.pages_per_query), (Tier::Full, 20, None));
    assert_eq!((plan.max_findings, plan.web_secs), (20, 180));
}

#[test]
fn test_stated_count_reads_the_number_wanted() {
    assert_eq!(stated_count("compare the top 5 small SUV vehicles in the uk"), Some(5));
    assert_eq!(stated_count("compare the 3 best vector databases"), Some(3));
    assert_eq!(stated_count("compare the top 40 phones"), Some(12));
    assert_eq!(stated_count("best phones of 2026"), None);
}

#[test]
fn test_cost_line_uses_the_stated_count() {
    assert_eq!(
        cost_line(ResearchKind::Compare, Depth::Standard, "top 5 small SUVs"),
        "Up to 23 searches and 52 pages. Web search stops at 5 min."
    );
}
```

Add `test_report_shallow_and_deep_values` and `test_track_plan_values`, asserting every number in the spec's section 5 Report and Tracker tables.

- [ ] **Step 2: Run to fail** - `-E 'test(test_recipe_depth_plan::)'`. Expected: does not compile, `recipe` not found.
- [ ] **Step 3: Implement** the signatures above with the spec's numbers. Report's `cost_line` reads: Shallow `Up to 5 searches and 15 pages. Web search stops at 1 min.`; Standard `Up to 20 searches; reads every relevant page. Web search stops at 3 min.`; Deep `Rounds of follow-up searches; reads every relevant page. Web search stops at 10 min.`
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): research types and one table of depth limits`

### Task 3: Flags, refusals and the recorded type

**Files:**
- Modify: `cli.rs`, `run_request.rs`, `session/config.rs`, `item.rs`, `src/cli.rs`, and every `ResearchCliCommand::Create {` literal
- Test: `tests/test_recipe_cli.rs`, `tests/test_research_invocation_replay.rs`

**Interfaces:**
- Consumes: Task 2
- Produces:
  - `Create { .., research_type: Option<String>, alternatives: Vec<String>, properties: Vec<String>, no_review: bool }`
  - `ResearchRunRequest` and `SessionConfig` gain `recipe: RecipeOptions`
  - `ResearchItem.kind: ResearchKind`, frontmatter `type:`; `Report` writes no line
  - `pub fn recipe_options(..) -> Result<RecipeOptions, String>` in `recipe/kind.rs`: the one place the refusals live, used by slash, CLI and HTTP

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn test_compare_refuses_a_report_only_flag_by_name() {
    let cmd = ResearchCliCommand::parse("create suvs small SUVs --type compare --tier full");
    let ResearchCliCommand::Invalid(message) = cmd else { panic!("{cmd:?}") };
    assert!(message.contains("--tier") && message.contains("--type compare"), "{message}");
}

#[test]
fn test_type_is_recorded_and_absent_means_report() {
    let mut item = ResearchItem::new(ResearchName::try_new("suvs").unwrap(), "t", "t");
    assert!(!item.render_frontmatter().contains("type:"));
    item.kind = ResearchKind::Compare;
    let text = item.render_frontmatter();
    assert!(text.contains("type: compare"));
}
```

Also: `test_every_report_only_flag_is_refused` (loop over the refused list in spec section 11, for both types); `test_search_flags_are_honoured_for_every_type`; `test_collection_report_defaults_are_ignored_with_a_note`; `test_continue_is_refused_and_points_to_update`; `test_alternative_needs_compare`; `test_property_needs_compare_or_track`; `test_unknown_type_names_the_choices`; `test_repeated_alternatives_keep_order`; `test_frontmatter_type_round_trips`; and in the replay file, `test_every_recorded_invocation_still_parses` over the invocations under `research/*/RESEARCH-*.md`, read only.

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Values with spaces are quoted, using the splitter `--tags` uses. `/research help` gets a "Types" block first and moves old flags under "Expert options". `--mode competitive` help ends with `(see --type compare)`.
- [ ] **Step 4: Run to pass**, with `-E 'test(test_recipe_cli::) + test(test_research_invocation_replay::) + test(cli_tests::)'`
- [ ] **Step 5: Commit** - `feat(research): --type, --alternative, --property and --no-review`

### Task 4: Report uses the depth table, and one time window per run

**Files:**
- Modify: `source_age.rs`, `web_gatherer.rs`, `run_request.rs` (`build_session_config`), `session/config.rs` (`WebConfig.pages_per_query: Option<usize>`), `session/gather.rs` (`apply_run_web_settings`)
- Test: `tests/test_recipe_report_depth.rs` (uses `support/recording_web.rs`)

**Interfaces:**
- Consumes: `report_plan`
- Produces: `fn apply_report_plan(config: &mut SessionConfig, req: &ResearchRunRequest, limits: &ResearchLimitsConfig)`; skipped when `--mode` is supervisor or competitive
- Produces, for every later task that searches (spec section 5, Time span):

```rust
// source_age.rs
pub struct AgeWindow { pub span: AgeSpan, pub now: DateTime<Utc> }   // `now` is the run's start
impl AgeWindow { pub fn cutoff_date(&self) -> String; pub fn describe(&self) -> String; }
// describe: "Sources published from 2026-06-25 to 2026-12-22 (`--age 6m`)."
// web_gatherer.rs; replaces `with_max_age` inside a session, which reads the clock on each pass
pub fn with_age_window(self, window: Option<AgeWindow>) -> Self;
// GatherResult gains: pub outside_window: usize
```

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test]
async fn test_shallow_fetches_fewer_pages_than_standard() {
    let shallow = run_at(Depth::Shallow).await;
    let standard = run_at(Depth::Standard).await;
    assert!(shallow.searched.len() <= 5);
    assert!(shallow.searched.iter().all(|q| shallow.fetches_for(q) <= 3));
    assert!(shallow.fetched.len() < standard.fetched.len());
}
```

`run_at(depth)` builds the config through `build_session_config`, not by hand. Also: `test_no_depth_equals_standard_equals_the_old_default` (every changed field compared with literal values); `test_typed_flag_beats_config_beats_table` for `--web-time`; `test_shallow_takes_the_smaller_query_and_finding_cap`; `test_explicit_tier_survives_shallow`; `test_supervisor_mode_ignores_the_table`; `test_deep_runs_more_than_one_search_round`.

For the window: `test_window_describes_its_dates`; `test_every_pass_of_a_run_uses_one_cutoff`; `test_pages_outside_the_window_are_counted`; `test_report_states_its_time_span`; `test_no_age_writes_no_time_span_line`.

- [ ] **Step 2: Run to fail.** Expected: shallow and standard fetch the same number of pages.
- [ ] **Step 3: Implement.** `pages_per_query` feeds `with_volume_cap`.
- [ ] **Step 4: Run to pass**, then the whole crate once: `timeout 1500 cargo nextest run -p codemason-research`.
- [ ] **Step 5: Commit** - `fix(research): make shallow, standard and deep differ in web work`. The body states the cause: depth only fed the stored-source shortcut.

### Task 5: Progress events, model asks, evidence and review

**Files:**
- Create: `recipe/{events,report,model,evidence,setup}.rs`
- Modify: `session/events.rs`, `session.rs` (builders), `cli.rs` (event rendering), agent `research_adapter.rs`
- Test: `tests/test_recipe_events.rs`, `tests/test_recipe_model.rs`, `tests/test_recipe_setup.rs`

**Interfaces:**
- Consumes: `AskModel`, `extract::{ExtractColumn, quote_found}`, `cancel::RunCancel`
- Produces:

```rust
// events.rs (all Serialize + Deserialize)
pub enum StageState { Waiting, Running, Done, Skipped, Failed }
pub enum RecipeEvent {
    Stages { labels: Vec<String> },
    Stage { index: usize, state: StageState, done: usize, total: usize, note: String },
    Row { id: String, label: String, state: StageState, note: String, pages: usize, done: usize, total: usize },
    Tally { label: String, count: usize },
    Now { text: String, waiting: bool },
    Result { headline: String, open: Option<String> },   // file name inside the item folder
}
// SessionEvent gains Recipe(RecipeEvent)
// report.rs
pub const REPORT_STAGES: &[&str] = &["Plan", "Search", "Analyse", "Write", "Check"];
pub fn report_stage_events(event: &SessionEvent) -> Vec<RecipeEvent>;
// model.rs
pub struct RecipeModel { /* Arc<dyn AskModel>, observer, cancel */ }
impl RecipeModel { pub async fn ask_json<T: DeserializeOwned>(&self, waiting_for: &str, system: &str, prompt: &str) -> Result<T, RecipeError>; }
pub enum RecipeError { NoModel, BadReply { stage: String }, NoPages, NothingInWindow { since: String }, Cancelled, Snapshot { file: String }, Io(ResearchError) }
// evidence.rs
pub struct Evidence { pub value: String, pub quote: String, pub url: String, pub title: String, pub site: String, pub published: Option<String> }
pub fn site_of(url: &str) -> String;                    // host without "www."
pub fn fenced_page(source: &Source) -> Option<String>;  // SOURCE_CHARS cap
// setup.rs
pub struct Property { pub name: String, pub look_for: String, pub better: Better, pub weight: u8 }
pub enum Better { Higher, Lower, Judgement }
pub struct Alternative { pub name: String, pub sites: usize, pub yours: bool }
pub struct RecipePlan { pub kind: ResearchKind, pub ranked_by: String, pub alternatives: Vec<Alternative>, pub also_seen: Vec<Alternative>, pub item_kind: String, pub properties: Vec<Property> }
pub enum ReviewDecision { Approve(RecipePlan), Cancel }
#[async_trait] pub trait RecipeGate: Send + Sync { async fn review(&self, name: &str, topic: &str, plan: RecipePlan) -> ReviewDecision; }
pub async fn load_plan(root: &Path, name: &ResearchName) -> Result<Option<RecipePlan>, RecipeError>;
pub async fn save_plan(root: &Path, name: &ResearchName, plan: &RecipePlan) -> Result<(), RecipeError>;
// ResearchSession
pub fn with_recipe_model(self, model: Arc<dyn AskModel>) -> Self;
pub fn with_recipe_gate(self, gate: Arc<dyn RecipeGate>) -> Self;
```

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test]
async fn test_ask_json_retries_once_then_names_the_stage() {
    let model = Scripted::new(["not json", "still not json"]);
    let err = recipe_model(&model).ask_json::<Vec<String>>("finding options", "s", "p").await.unwrap_err();
    assert_eq!(model.calls(), 2);
    assert!(err.to_string().contains("finding options"), "{err}");
}
```

Also: `test_ask_json_reads_json_inside_a_code_fence`; `test_ask_json_reports_what_it_waits_for` (`Now { waiting: true }` before the call, cleared after); `test_cancel_ends_a_waiting_ask`; `test_plan_round_trips`; `test_unreadable_plan_is_an_error_not_none`; `test_weights_clamp_to_1_to_5`; `test_report_run_visits_every_stage_in_order` (a recorded run, stages never go backwards); `test_recipe_event_json_line`.

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Add the `Recipe` arm to every exhaustive `SessionEvent` match. In `research_adapter.rs` add `max_tokens: u32` to `OneShotAskModel`: `/research ask` keeps 2,048 and recipes use 8,192, because a page of tracker items does not fit in 2,048. The session emits `report_stage_events` beside the existing events for Report runs only.
- [ ] **Step 4: Run to pass**, plus `-p codemason-agent -E 'test(research)'`
- [ ] **Step 5: Commit** - `feat(research): recipe progress events, model asks and review plan`

---

## Stage B: Comparison

### Task 6: Understand the prompt and find the options

**Files:**
- Create: `recipe/compare/{mod,understand,discover}.rs`
- Test: `tests/test_recipe_discover.rs`

**Interfaces:**
- Consumes: Tasks 2 and 5, `WebGatherer`
- Produces:

```rust
pub struct Brief { pub subject: String, pub count: Option<usize>, pub limits: Vec<String>, pub named: Vec<String>, pub properties: Vec<String>, pub ranked_by: String, pub open_ended: bool }
pub async fn understand(model: &RecipeModel, topic: &str, options: &RecipeOptions) -> Result<Brief, RecipeError>;
pub struct Candidate { pub name: String, pub evidence: Vec<Evidence> }
pub fn tally(found: Vec<(String, Evidence)>) -> Vec<Candidate>;      // most separate sites first, then name
pub struct Pick { pub name: String, pub merged: Vec<usize> }         // indices into the tally
pub fn apply_picks(tally: &[Candidate], picks: &[Pick], brief: &Brief, wanted: usize) -> (Vec<Alternative>, Vec<Alternative>);
pub async fn propose_properties(model: &RecipeModel, brief: &Brief, limit: usize) -> Result<Vec<Property>, RecipeError>;
```

`apply_picks` returns the chosen list and the "also seen" list.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn test_a_name_no_page_mentioned_is_never_an_option() {
    let tally = tally(vec![found("Ford Puma", "https://a.com/1"), found("Nissan Juke", "https://b.com/1")]);
    let picks = vec![pick("Ford Puma", &[0]), pick("Tesla Model Q", &[]), pick("Ghost", &[99])];
    let (chosen, _) = apply_picks(&tally, &picks, &brief(), 5);
    assert_eq!(names(&chosen), ["Ford Puma", "Nissan Juke"]);
}

#[test]
fn test_one_site_counts_once() {
    let tally = tally(vec![found("Ford Puma", "https://www.a.com/1"), found("Ford Puma", "https://a.com/2")]);
    assert_eq!(tally[0].evidence.iter().map(|e| &e.site).collect::<BTreeSet<_>>().len(), 1);
}
```

The first test also fixes the rule for a short list: free places are filled from the tally. Also: `test_named_options_are_always_kept`; `test_twenty_named_options_keep_twelve_and_say_so`; `test_duplicate_names_merge_ignoring_case`; `test_two_named_options_skip_the_search`; `test_one_named_option_still_searches`; `test_fewer_found_than_asked_is_reported`; `test_candidate_without_a_real_quote_is_dropped`; `test_typed_properties_come_first`.

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Discovery uses `with_decomposer(FixedQueries)` and `with_volume_cap(Some(discovery_pages))`, and does not attach the vault.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): find comparison options from the prompt`

### Task 7: Fill the cells

**Files:**
- Create: `recipe/compare/cells.rs`
- Test: `tests/test_recipe_cells.rs`

**Interfaces:**
- Produces:

```rust
pub enum CellState { Agreed, Single, Conflict, Missing }
pub struct Cell { pub state: CellState, pub chosen: Option<usize>, pub values: Vec<Evidence> }
pub fn settle(values: Vec<Evidence>) -> Cell;
pub fn choose(cell: &mut Cell, index: usize) -> bool;     // false when the index is out of range
pub fn empty_properties<'a>(cells: &[Cell], properties: &'a [Property]) -> Vec<&'a Property>;
pub async fn extract_page(model: &RecipeModel, alternative: &str, properties: &[Property], page: &Source) -> Result<Vec<Option<Evidence>>, RecipeError>;
```

- [ ] **Step 1: Write the failing tests**: `test_two_sites_same_value_agree`; `test_two_pages_one_site_is_single`; `test_different_values_conflict_and_all_stay`; `test_no_values_is_missing`; `test_quote_not_in_page_is_dropped`; `test_choose_rejects_an_index_out_of_range`; and

```rust
#[test]
fn test_values_differing_only_in_spacing_and_case_agree() {
    let cell = settle(vec![ev("456 L", "https://a.com"), ev("456 l.", "https://b.com")]);
    assert_eq!(cell.state, CellState::Agreed);
}
```

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Value comparison is `pub(crate) fn same_value(a: &str, b: &str) -> bool` in `evidence.rs`: ignores case, spacing and end punctuation. The tracker reuses it.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): quote-checked comparison cells`

### Task 8: Score and write

**Files:**
- Create: `recipe/compare/{score,render}.rs`
- Test: `tests/test_recipe_score.rs`, `tests/test_recipe_compare_render.rs`

**Interfaces:**
- Produces:

```rust
pub struct Ranked { pub alternative: usize, pub score: Option<f64>, pub coverage: f64, pub eligible: bool }
pub fn rank(scores: &[Vec<Option<u8>>], weights: &[u8]) -> Vec<Ranked>;   // scores[alternative][property]
pub fn is_tie(a: &Ranked, b: &Ranked) -> bool;
pub struct Comparison { pub version: u32, pub topic: String, pub plan: RecipePlan, pub cells: Vec<Vec<Cell>>, pub scores: Vec<Vec<Option<u8>>>, pub verdict: Verdict, pub excluded: Vec<Alternative> }
pub struct Verdict { pub recommendation: String, pub best_for: Vec<BestFor>, pub pros_cons: Vec<ProsCons> }
pub struct BestFor { pub need: String, pub alternative: usize }
pub struct ProsCons { pub pros: Vec<String>, pub cons: Vec<String> }
pub fn render_report(comparison: &Comparison) -> String;
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn test_a_missing_cell_is_left_out_not_scored_zero() {
    let ranked = rank(&[vec![Some(8), None], vec![Some(6), Some(6)]], &[3, 1]);
    assert_eq!((ranked[0].alternative, ranked[0].score, ranked[0].coverage), (0, Some(8.0), 0.75));
}

#[test]
fn test_under_half_covered_cannot_win() {
    let ranked = rank(&[vec![Some(10), None], vec![Some(5), Some(5)]], &[1, 3]);
    assert_eq!(ranked[0].alternative, 1);
    assert!(!ranked[1].eligible);
}
```

Also: `test_no_scores_gives_no_rank_and_no_panic`; `test_equal_to_one_decimal_is_a_tie`; `test_sections_are_in_spec_order` (the eight headings of 7.4); `test_six_alternatives_split_into_two_tables`; `test_pipe_newline_and_markup_stay_in_one_cell`; `test_sentence_citing_an_unknown_source_is_dropped`; `test_no_eligible_option_says_there_is_no_recommendation`.

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Ineligible alternatives sort after eligible ones, then by score, then by plan order.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): score and write comparisons`

### Task 9: Run a comparison end to end

**Files:**
- Modify: `recipe/mod.rs`, `recipe/compare/mod.rs`, `session.rs` (`run_pipeline` branches on `config.recipe.kind`), `manager.rs`, app-core `app/research.rs`, `src/cli.rs`
- Test: `tests/test_recipe_compare_run.rs`

**Interfaces:**
- Consumes: Tasks 5 to 8
- Produces:
  - `pub const COMPARE_STAGES: &[&str] = &["Understand", "Find options", "Your check", "Research", "Fill gaps", "Score", "Write"]`
  - `pub(crate) async fn run_recipe(ctx: &RecipeContext<'_>) -> Result<RunOutcome, ResearchError>`
  - `ResearchManager::write_recipe_document(&self, item: &ResearchItem, body: &str, corpa: &str) -> Result<AssembledDocument>`
  - `pub fn comparison_path(root: &Path, name: &ResearchName, stamp: &str) -> PathBuf`; `pub fn load_comparison(path: &Path) -> Result<Comparison, RecipeError>`
  - `RunOutcome.headline: Option<String>`

- [ ] **Step 1: Write the failing tests** against a stub web and scripted model:

  - `test_top_five_prompt_yields_five_named_options` - the UK SUV prompt; five columns, none containing "Option"
  - `test_every_filled_cell_has_a_quote_in_a_captured_page`
  - `test_review_edits_are_what_is_researched` - the gate removes one option and adds "MG ZS"; searches name MG ZS and never the removed one
  - `test_no_gate_does_not_pause`
  - `test_age_limits_discovery_cells_and_gap_searches` - an old and an undated page back no option and no cell, and every search carries the same `after:` date
  - `test_named_option_outside_the_window_is_kept_with_empty_cells`
  - `test_no_option_in_the_window_stops_and_names_the_date`
  - `test_plan_json_is_written_without_a_review`
  - `test_update_reuses_plan_json_and_skips_discovery`
  - `test_one_alternative_failing_does_not_stop_the_run`
  - `test_pages_grow_with_depth`
  - `test_stop_leaves_no_comparison_file`
  - `test_no_model_is_refused_before_any_search`
  - `test_stages_and_rows_are_reported` - seven labels, one row per alternative, cells filled never falls

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Research runs at most four alternatives at once (`EXTRACT_CONCURRENCY`) and shares one search budget and query cache. Write `COMPARISON-<date>.json` after the report, so a listed comparison always has its report.
- [ ] **Step 4: Run to pass**, then the whole research crate once.
- [ ] **Step 5: Commit** - `feat(research): run comparisons with --type compare`

---

## Stage C: Tracker

### Task 10: Items, snapshots and differences

**Files:**
- Create: `recipe/track/{mod,items,snapshot,diff}.rs`
- Test: `tests/test_recipe_track_diff.rs`, `tests/test_recipe_snapshot.rs`

**Interfaces:**
- Produces:

```rust
pub struct TrackItem { pub id: String, pub title: String, pub details: BTreeMap<String, String>, pub ended: bool, pub evidence: Vec<Evidence>, pub first_seen: String, pub last_confirmed: String, pub misses: u32 }
pub struct Edition { pub date: String, pub run: u32 }       // "2026-12-22", "2026-12-22-2"; Ord by date, run
pub struct Snapshot { pub version: u32, pub edition: Edition, pub topic: String, pub items: Vec<TrackItem> }
pub struct Found { pub title: String, pub matches: Option<String>, pub details: BTreeMap<String, String>, pub ended: bool, pub evidence: Evidence }
pub fn match_items(earlier: &[TrackItem], found: Vec<Found>) -> Matched;
pub struct Matched { pub known: Vec<(String, Vec<Found>)>, pub new: Vec<Found> }
pub enum Recheck { Confirmed(Found), Ended(Evidence), NotConfirmed }
pub struct Changes { pub added: Vec<TrackItem>, pub changed: Vec<Change>, pub removed: Vec<(TrackItem, Evidence)>, pub unconfirmed: Vec<TrackItem>, pub unchanged: usize, pub left_out: usize }
pub struct Change { pub item: TrackItem, pub details: Vec<DetailChange>, pub back: bool }
pub struct DetailChange { pub name: String, pub before: String, pub after: Evidence }
pub fn compare(previous: &Snapshot, matched: Matched, rechecks: BTreeMap<String, Recheck>, max_new: usize, edition: Edition) -> (Snapshot, Changes);
pub async fn newest_snapshot(root: &Path, name: &ResearchName) -> Result<Option<Snapshot>, RecipeError>;
pub async fn next_edition(root: &Path, name: &ResearchName, date: &str) -> Result<Edition, RecipeError>;
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn test_not_found_is_never_removed() {
    let (next, changes) = compare(&snapshot(&["GPT-X"]), Matched::default(),
        BTreeMap::from([("gpt-x".into(), Recheck::NotConfirmed)]), 30, edition(2));
    assert!(changes.removed.is_empty());
    assert_eq!(changes.unconfirmed.len(), 1);
    assert_eq!(next.items[0].misses, 1);
}

#[test]
fn test_reworded_title_with_same_details_is_unchanged() {
    let (_, changes) = compare(&snapshot_with("gpt-x", "GPT-X", "price", "$20"),
        matched("gpt-x", "OpenAI's GPT-X model", "price", "$20."), BTreeMap::new(), 30, edition(2));
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
}
```

Also: `test_new_value_is_changed_with_before_and_after`; `test_ended_stays_in_the_snapshot`; `test_a_new_page_saying_it_ended_removes_it`; `test_ended_item_that_returns_is_back_not_added`; `test_unknown_id_becomes_new`; `test_one_earlier_item_takes_one_match`; `test_same_title_matches_without_the_model`; `test_item_never_rechecked_is_not_confirmed_without_a_miss`; `test_the_limit_drops_new_items_never_earlier_ones`; `test_detail_absent_this_time_is_not_a_change`; `test_edition_10_follows_9`; `test_second_run_same_day_is_2`; `test_unreadable_newest_snapshot_names_the_file`.

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Ids are a slug of the first title, `-2` on a clash, made by code.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): tracker snapshots and differences`

### Task 11: Re-check, newsletter and the tracker run

**Files:**
- Create: `recipe/track/{recheck,render}.rs`
- Modify: `recipe/track/mod.rs`, `recipe/mod.rs`
- Test: `tests/test_recipe_track_run.rs`, `tests/test_recipe_newsletter.rs`

**Interfaces:**
- Consumes: Tasks 5, 9 (`write_recipe_document`) and 10
- Produces:
  - `pub const TRACK_STAGES: &[&str] = &["Prepare", "Search", "Items", "Re-check", "Compare", "Write"]`; a first run inserts "Your check" after "Prepare" and shows Re-check and Compare as `Skipped`
  - `pub async fn recheck(ctx: &RecipeContext<'_>, item: &TrackItem, plan: &TrackPlan) -> Result<Recheck, RecipeError>`
  - `pub struct Newsletter { pub title: String, pub opening: String, pub highlights: Vec<String> }`
  - `pub fn render_update(topic: &str, from: &Edition, to: &Edition, words: &Newsletter, changes: &Changes, window: Option<&AgeWindow>) -> String`
  - `pub fn render_current(snapshot: &Snapshot) -> String`
  - `pub fn counts_line(changes: &Changes) -> String` -> `"4 added, 2 changed, 1 removed, 3 not confirmed"`, also written to the newsletter's frontmatter as `counts:`

- [ ] **Step 1: Write the failing tests** (stub web, scripted model):

  - `test_first_run_writes_report_and_snapshot_but_no_update`
  - `test_same_pages_twice_reports_no_changes` - and `UPDATE-*.md` still exists and says so
  - `test_page_gone_is_not_confirmed`; `test_withdrawn_with_a_quote_is_removed`
  - `test_ended_without_a_quote_in_the_page_is_not_confirmed`
  - `test_deadline_during_rechecks_leaves_the_rest_not_confirmed`
  - `test_recheck_reads_an_items_own_page_even_when_it_is_older_than_the_span`; `test_recheck_searches_keep_to_the_span`
  - `test_nothing_in_the_span_is_a_quiet_edition`; `test_first_run_with_nothing_in_the_span_stops`
  - `test_update_counts_the_span_from_its_own_start`; `test_unsearched_days_between_editions_are_stated`
  - `test_no_pages_fails_and_keeps_the_last_snapshot`; `test_stop_writes_nothing`
  - `test_second_run_the_same_day_keeps_both_editions`
  - `test_meaning_check_can_only_remove_changes`
  - `test_old_story_says_first_reported`
  - `test_update_sections_are_in_spec_order` (8.4); `test_item_text_with_markup_stays_plain`
  - `test_watched_details_are_reused_on_the_next_run`; `test_pages_grow_with_depth`

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** A third of `web_secs` is held back for re-checks. An item's own page is read with `fetch_url_as_source`, which applies no age filter; re-check searches use the run's gatherer, which does. Items longest without confirmation are re-checked first. Write the newsletter, then the report, then the snapshot last: a crash before the snapshot means the next run compares with the older edition and nothing is lost.
- [ ] **Step 4: Run to pass**, then the whole research crate once.
- [ ] **Step 5: Commit** - `feat(research): run trackers with --type track`

### Task 12: Schedules, export and the list's counts

**Files:**
- Modify: app-core `app/research_schedule.rs`; research `export.rs`, `cli.rs`; `src/cli.rs`; gui `src/dialogs/research_list.rs` (Schedule form warning)
- Test: app-core `tests/test_research_schedule.rs`; research `tests/test_recipe_export.rs`

**Interfaces:**
- Produces: `export_item(manager, name, format, which: ExportWhich)`, `enum ExportWhich { Report, Update }`; `Export { .., update: bool }`; `ResearchAlert.summary: Option<String>` with `#[serde(default)]`; `pub fn newest_update(root: &Path, name: &ResearchName) -> Option<PathBuf>`

- [ ] **Step 1: Write the failing tests**: `test_tracker_schedule_alerts_with_newsletter_counts` (path ends `UPDATE-<edition>.md`, no `CHANGES-*` written); `test_quiet_tracker_run_alerts_only_with_notify_always`; `test_schedule_longer_than_the_span_warns` (app-core returns the text; the gui form shows it); `test_report_schedule_still_writes_changes`; `test_export_update_uses_the_newest_edition` (`-10` over `-9`); `test_export_update_on_a_report_says_it_has_no_newsletter`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): newsletters in schedules and export`

### Task 12b: Turn a report into a tracker

Added on 2026-12-23 at the user's request. Spec section 8.6.

**Files:**
- Create: research `recipe/track/baseline.rs`
- Modify: research `cli.rs` (`Update`), `run_request.rs`, `recipe/track/run.rs`, `manager.rs`, `io.rs`; app-core `app/research.rs`; `src/cli.rs`
- Test: research `tests/test_recipe_track_from_report.rs`; app-core `tests/test_research_run_lifecycle.rs`

**Interfaces:**
- Consumes: Tasks 9 to 12
- Produces: `Update { name, track: Option<TrackFrom> }` with `struct TrackFrom { properties: Vec<String>, no_review: bool }`; `ResearchRunRequest::into_tracker(self, from: &TrackFrom) -> (Self, Vec<String>)`, the second value naming the dropped options; `Snapshot.started_from: Option<StartedFrom>` with `struct StartedFrom { date: String, file: String }`, `#[serde(default)]`, copied into each later snapshot

- [ ] **Step 1: Write the failing tests** (stub web, scripted model):

  - `test_a_report_becomes_the_first_edition` - the snapshot has the report's date, and the same run writes a newsletter
  - `test_the_baseline_searches_and_fetches_nothing`
  - `test_the_baseline_has_no_item_limit`; `test_the_baseline_ignores_the_span`
  - `test_a_later_day_keeps_the_report_file`; `test_the_same_day_copies_the_report_first`
  - `test_the_copy_is_never_the_current_report` - open, search, list and export
  - `test_a_stopped_or_failed_conversion_leaves_a_report` - type, command and bytes; the next plain update still runs a report, and a second conversion works
  - `test_later_updates_and_schedules_run_the_tracker`
  - `test_report_only_options_are_dropped_and_named`
  - `test_a_report_without_page_text_is_refused_before_any_ask`
  - `test_other_type_changes_are_refused`; `test_type_track_on_a_tracker_is_an_update`
  - `test_the_first_newsletter_names_the_report`
  - `test_every_edition_links_the_original_report` - three runs; newsletter and current view; also after a same-day run, where the link is the `REPORT-` copy
  - `test_a_missing_original_is_named_without_a_link`; `test_an_export_names_the_original_without_a_link`
  - `test_a_tracker_started_as_one_has_no_such_line`

- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Write the baseline snapshot in the write stage, before the newsletter, so that a stop writes nothing. After a crash between the two, the next conversion finds the snapshot and goes on from it.
- [ ] **Step 4: Run to pass**, then the whole research crate once.
- [ ] **Step 5: Commit** - `feat(research): turn a report into a tracker`

### Task 12c: Source support for report findings

Added on 2026-12-23 at the user's request. Spec section 6.1.

**Files:**
- Create: research `support.rs`
- Modify: research `session/synthesis.rs`, `document.rs`, `lib.rs`
- Test: research `tests/test_source_support.rs`

**Interfaces:**
- Produces:
  - `pub enum SiteType { Official, Academic, Standards, News, Specialist, Company, Blog, Forum, Unknown }` (serde snake_case, unknown words read as `Unknown`)
  - `pub fn site_type_by_rule(site: &str) -> Option<SiteType>`
  - `pub async fn site_types(model: Option<&RecipeModel>, pages: &[SitePage]) -> (BTreeMap<String, SiteType>, Option<String>)`; the second value is a note when the ask failed
  - `pub struct Support { pub score: u8, pub sites: BTreeMap<SiteType, usize>, pub conflict: Option<bool> }`; `None` in `conflict` means not looked for
  - `pub fn support(pages: &[SupportPage], makers_facts: bool, conflict: Option<bool>) -> Option<Support>`; `pub fn support_line(&Support) -> String`

- [ ] **Step 1: Write the failing tests**: `test_scores_from_the_spec` (one blog 1, one government site 5, three news sites 7, the example 8); `test_pages_of_one_site_count_once`; `test_copies_of_one_text_count_once`; `test_a_page_that_does_not_cover_the_finding_is_not_counted`; `test_a_conflict_takes_off_two_and_never_below_one`; `test_a_conflict_about_something_else_does_not_count`; `test_look_alike_hosts_are_not_official` (`gov.example.com`, `example-gov.com`); `test_unanswered_sites_are_unknown`; `test_a_failed_ask_leaves_the_rules_and_a_note`; `test_project_files_only_has_no_score`; `test_every_finding_has_a_line_at_every_depth`; `test_references_list_the_site_type`; `test_a_finding_that_writes_its_own_score_does_not_replace_it`; `test_deck_ask_and_export_still_read_the_report`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run to pass**, then the whole research crate once
- [ ] **Step 5: Commit** - `feat(research): score how well sources support each finding`

### Task 12d: Source support in comparisons and trackers

**Files:**
- Modify: research `recipe/compare/{score,render,run}.rs`, `recipe/track/{snapshot,render,run}.rs`
- Test: research `tests/test_recipe_support.rs`

**Interfaces:**
- Consumes: Task 12c
- Produces: `Comparison.site_types` and `Snapshot.site_types: BTreeMap<String, SiteType>`, both `#[serde(default)]`; `pub fn cell_support(..)`, `option_support(..)` and `item_support(..)`, each returning `Option<Support>` or a mean

- [ ] **Step 1: Write the failing tests**: `test_values_and_options_show_support`; `test_support_never_changes_the_ranking`; `test_a_makers_page_counts_more_for_a_number_than_for_a_judgement`; `test_a_conflicted_cell_scores_lower`; `test_newsletter_and_current_view_show_support`; `test_new_support_alone_is_no_change_and_no_alert`; `test_a_site_keeps_its_type_between_editions`; `test_files_without_site_types_still_load`; `test_one_extra_ask_a_run`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(research): source support in comparisons and trackers`

### Task 12e: Keep to each site's rules

Added on 2026-12-23 at the user's request. Spec section 5, "Site rules".

**Files:**
- Create: tools-extended `src/masterfetch/site_rules.rs`
- Modify: tools-extended `src/masterfetch/robots.rs`, `src/masterfetch/tools/fetch.rs`; agent `src/research_adapter.rs`; research `web_gatherer.rs`, `open_access.rs`, `recipe/web.rs`
- Test: tools-extended `tests/test_mf_robots.rs`, `tests/test_mf_site_rules.rs`; agent `tests/` file of the research adapter; research `tests/test_site_rules.rs`

**Interfaces:**
- Produces:
  - `pub enum RuleFile { Robots, ContentUsage, Agents }`; `pub enum Verdict { Allowed, Refused(RuleFile), Unavailable }`
  - `SiteRules::check(&self, url: &str, user_named: bool) -> Verdict`; `SiteRules::delay(&self, url: &str) -> Option<Duration>`; one `SiteRules` for each run
  - `FetchFailureKind::SiteRules`, with its own skip reason and tally

- [ ] **Step 1: Write the failing tests** (local stub server, no real web): `test_a_disallowed_page_is_never_requested` (the server log has no such request); `test_a_codemason_group_wins_over_the_star_group`; `test_a_redirect_to_a_disallowed_page_is_not_followed`; `test_metadata_and_open_access_requests_are_checked_too`; `test_a_missing_rule_file_restricts_nothing` (404, 410; both files); `test_a_rule_file_error_skips_the_site` (403, 429, 503, timeout, failed connection; both files); `test_ai_use_n_refuses_and_train_ai_n_does_not`; `test_ai_use_n_does_not_apply_to_a_named_page`; `test_agents_txt_in_both_forms`; `test_well_known_wins_over_the_root_file`; `test_agents_txt_never_lifts_a_robots_rule`; `test_an_agents_txt_that_makes_no_sense_restricts_nothing`; `test_an_html_page_is_not_a_rule_file`; `test_rules_are_read_once_a_site`; `test_ports_and_schemes_have_their_own_rules`; `test_crawl_delay_is_kept_and_a_long_one_limits_the_site_to_one_page`; `test_refused_pages_are_counted_and_listed`; `test_a_refused_tracker_page_is_not_confirmed_never_removed`; `test_mf_fetch_keeps_its_default`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Reuse the parser and cache in `robots.rs`. The `mf_fetch` tool's own default for the agent stays as it is.
- [ ] **Step 4: Run to pass**, then the whole research crate once
- [ ] **Step 5: Commit** - `feat(research): keep to robots.txt and agents.txt`

### Task 12f: PDF, Markdown, Word and PowerPoint sources

Added on 2026-12-23 at the user's request. Spec section 5, "Source formats".

**Files:**
- Create: tools-extended `src/office_text.rs`
- Modify: tools-extended `src/masterfetch/tools/fetch.rs`, `src/masterfetch/mod.rs`, `Cargo.toml` (`zip`, from the workspace); agent `src/research_adapter.rs`; research `web_gatherer.rs`, `web_gatherer/classify.rs`, `cli.rs`; app-core `app/research_menu.rs`
- Test: tools-extended `tests/test_office_text.rs`, `tests/test_mf_fetch.rs`; research `tests/test_source_formats.rs`

**Interfaces:**
- Produces:
  - `pub struct OfficeText { pub title: Option<String>, pub markdown: String }`; `pub fn docx_text(bytes: &[u8]) -> Result<OfficeText, OfficeError>`; `pub fn pptx_text(bytes: &[u8]) -> Result<OfficeText, OfficeError>`
  - `WebSourceKind::{Text, Word, Slides}`

- [ ] **Step 1: Write the failing tests** (files are built in the test): `test_docx_headings_lists_and_tables`; `test_docx_split_runs_join_into_words`; `test_deleted_tracked_text_is_left_out`; `test_pptx_slides_are_in_show_order_with_notes`; `test_unpacked_size_is_counted_not_trusted`; `test_too_many_parts_are_refused`; `test_entities_and_outside_links_are_not_followed`; `test_broken_password_and_old_files_are_skipped_with_a_reason`; `test_octet_stream_is_recognised_by_content`; `test_a_zip_that_is_no_document_is_not_one`; `test_markdown_is_not_read_as_html_and_has_a_title`; `test_pdf_is_read_without_the_flag_in_all_three_types`; `test_use_pdf_is_accepted_and_not_in_help`; `test_document_text_cannot_add_live_markdown_to_a_report`; `test_a_quote_from_a_slide_is_found_in_its_source`; `test_cached_document_keeps_its_kind`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** Parse off the async threads, as the PDF path does. `document_extract` and `--from-file` stay as they are.
- [ ] **Step 4: Run to pass**, then the whole research crate once
- [ ] **Step 5: Commit** - `feat(research): read PDF, Word, PowerPoint and Markdown sources`

### Task 12g: Pages built by JavaScript

Added on 2026-12-23 at the user's request. Spec section 5, "Source formats". Needs Task 12e.

**Files:**
- Create: tools-extended `src/masterfetch/browser.rs`
- Modify: agent `src/research_adapter.rs`; research `web_gatherer.rs`
- Test: tools-extended `tests/test_mf_browser.rs`; research `tests/test_source_formats.rs`

**Interfaces:**
- Consumes: `SiteRules` (Task 12e), `masterfetch::security`, `detect_headless_engine`
- Produces: `pub struct PageBrowser` for one run; `PageBrowser::find() -> Option<Self>`; `pub async fn read(&self, url: &str, rules: &SiteRules, cancel: &CancellationToken) -> Result<RenderedPage, BrowserError>`; a trait in front of it, so that research tests need no browser

- [ ] **Step 1: Write the failing tests.** Against a fake browser: `test_only_an_empty_shell_is_opened`; `test_login_and_paywall_pages_are_not_opened`; `test_without_a_browser_one_note_is_given`; `test_page_and_time_limits`; `test_cancel_ends_the_browser_and_its_children`; `test_profile_is_new_and_deleted`; `test_sandbox_is_never_turned_off`. Against an installed browser and a local server, reported as skipped when there is none: `test_text_written_by_a_script_is_read`; `test_a_private_address_is_never_requested_from_a_script`; `test_a_redirect_and_a_websocket_are_checked`; `test_a_request_against_the_site_rules_is_not_sent`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** over the browser's debugging protocol, with each request held until it is checked, and all traffic through a local proxy that connects only to the checked address. A new crate needs the audit of AGENTS-LANGUAGE.md. No new `unsafe`. If a kind of request cannot be held and checked, block that kind; if that is not possible, stop and report.
- [ ] **Step 4: Run to pass**, with the installed browser too
- [ ] **Step 5: Commit** - `feat(research): read pages built by JavaScript`

---

## Stage D: Screens

**Screenshots for review** (added on 2026-12-24 at the user's request). Tasks 14 to 18 each
end with PNG pictures of their screens, drawn from the real widgets with made-up research
data, never the user's own:

- Every state the task's tests name: empty, filled in, error, running, waiting, finished.
- Dark and light theme at the normal window size, and the smallest window in one theme.
- They go to `target/temp/screenshots/task-NN/` (not committed), named `<screen>-<state>-<theme>.png`,
  and are made again after each fix round. The reviewer of the task looks at them too.
- The user gets them once the task has passed its review. Work goes on meanwhile, and the
  user's remarks become fixes.

### Task 13: App: progress and review

**Files:**
- Create: app-core `src/app/research_review.rs`
- Modify: app-core `src/research_progress.rs`, `src/app/research.rs`, `src/app/event_handler.rs`, `src/app.rs`
- Test: app-core `tests/test_research_recipe_progress.rs`, `tests/test_research_review_app.rs`

**Interfaces:**
- Consumes: Task 5
- Produces:

```rust
pub struct RecipeProgress { pub stages: Vec<StageView>, pub rows: Vec<RowView>, pub tallies: Vec<(String, usize)>, pub now: String, pub waiting: bool, pub last_event: Instant, pub headline: Option<String>, pub open: Option<String> }
impl RecipeProgress { pub fn step(&self) -> Option<(usize, usize, &str)>; pub fn quiet_for(&self, now: Instant) -> Option<Duration>; } // Some after 20 s
// ResearchProgress gains: pub recipe: Option<RecipeProgress>, pub kind: ResearchKind
pub struct PendingReview { pub name: String, pub topic: String, pub plan: RecipePlan, pub deadline: Option<Instant> }  // None once edited
// App: pub research_reviews: Vec<PendingReview>
pub fn research_review_edited(&mut self, name: &str);                       // stops the clock
pub fn research_review_decide(&mut self, name: &str, decision: ReviewDecision);
```

- [ ] **Step 1: Write the failing tests**: `test_recipe_event_survives_the_notice_round_trip`; `test_a_notice_without_recipe_still_decodes`; `test_rows_update_in_place`; `test_quiet_for_starts_at_20_seconds`; `test_unanswered_review_approves_after_the_timeout` (tokio paused time); `test_an_edit_stops_the_clock`; `test_two_runs_waiting_keep_their_own_plans`; `test_stopping_the_run_closes_its_review`; `test_a_plan_with_no_alternatives_cannot_be_approved`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement.** The payload gains `#[serde(default)] recipe: Option<RecipeEvent>`. The gate owns the clock; an edit reaches it through its channel.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(app): structured research progress and review`

### Task 14: Create screen

**Files:**
- Create: gui `src/material/choice_card.rs`
- Modify: gui `src/dialogs/research_create.rs`; app-core `src/app/research_menu.rs`
- Test: gui `tests/test_material_choice_card.rs`, `tests/test_research_create_dialog.rs`, `tests/test_research_menu_gui.rs`; app-core `tests/test_research_menu.rs`

**Interfaces:**
- Consumes: `cost_line`, `RecipeOptions`
- Produces: `pub fn choice_card(ui, palette, selected: bool, title: &str, body: &str) -> Response` (radio role for screen readers); `ResearchCreate.kind: ResearchKind`; `pub fn suggest_kind(topic: &str) -> Option<ResearchKind>`

**Tests that retire.** They assert the Advanced tabs, which the user chose to remove. No other test may be deleted or weakened.

  - `test_research_create_dialog.rs`: `..._offers_configured_models`, `..._badges_tabs_and_leads_to_the_error`, `..._tri_switch_names_its_default`
  - `test_research_menu_gui.rs`: `test_research_create_offers_every_create_option_on_its_group_tab`, `..._enumerated_options_open_on_the_value_the_run_uses`, `..._competitive_mode_shows_the_format_the_run_will_produce`, `..._competitive_mode_keeps_an_explicit_report`
  - `..._opens_with_topic_then_name_and_advanced`, `..._marks_an_option_the_command_would_refuse`, `..._long_option_error_keeps_the_actions_in_view` and `..._tags_and_sites_are_chips` are rewritten for the new fields, keeping what they check: field order, the refused value, buttons in view, chips

- [ ] **Step 1: Write the failing tests**: `test_choice_card_is_one_radio_group_by_keyboard`; `test_depth_shows_for_every_type`; `test_cost_line_follows_type_depth_and_topic`; `test_published_shows_for_every_type_and_starts_at_any_time`; `test_published_choice_sends_age` (Last 6 months sends `--age 6m`); `test_custom_span_shows_its_cutoff_or_the_parsers_error`; `test_suggestion_never_switches_the_type`; `test_tracker_hides_alternatives_and_renames_properties`; `test_switching_type_keeps_topic_name_and_depth`; `test_start_sends_the_typed_command` (invocation is `/research create small-suvs-uk "..." --type compare --depth deep --alternative "Ford Puma"`); `test_everything_fits_the_smallest_window`; `test_suggest_kind_words`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** the layout of spec 9.1. `CREATE_OPTIONS` stays: typed commands, replay and help use it.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(gui): choose a research type and depth on one short screen`

### Task 15: Review screen

**Files:**
- Create: gui `src/dialogs/research_review.rs`
- Modify: gui `src/dialogs/mod.rs` and the caller of `research_plan::show`
- Test: gui `tests/test_research_review_dialog.rs`

**Interfaces:**
- Consumes: Task 13. Produces: `pub fn show(ctx: &egui::Context, app: &mut App) -> bool`

- [ ] **Step 1: Write the failing tests**: `test_review_lists_options_with_their_site_counts`; `test_countdown_becomes_waiting_for_you_after_an_edit`; `test_also_seen_chip_adds_the_option`; `test_continue_sends_the_edited_plan`; `test_continue_is_disabled_with_no_options`; `test_thirteenth_option_is_refused_with_the_limit`; `test_tracker_review_shows_item_kind_and_details_without_weights`; `test_esc_does_not_stop_the_run` (the screen hides and the card offers "Review list")
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** the layout of spec 9.2
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(gui): check a comparison before it runs`

### Task 16: Progress card

**Files:**
- Modify: gui `src/panels/research_widget.rs`, `src/panels/status_bar.rs`
- Test: gui `tests/test_research_widget.rs`

**Interfaces:**
- Consumes: Task 13. Produces: `pub fn step_line(progress: &ResearchProgress, now: Instant) -> Option<String>` -> `"Step 4 of 7: researching 5 alternatives"`; new `CardAction::{OpenComparison, OpenNewsletter, Schedule, ReviewList}`; `can_continue` is false for Comparison and Tracker

- [ ] **Step 1: Write the failing tests**: `test_card_shows_step_rows_and_tallies`; `test_quiet_run_says_what_it_waits_for` (at 34 s, "Waiting for the model: scoring Boot space (34 s)"); `test_card_shows_no_percentage`; `test_failed_row_shows_its_reason_and_the_run_goes_on`; `test_finished_card_buttons_per_type`; `test_status_chip_shows_the_step`; `test_twelve_rows_fit_the_smallest_window`. The existing 28 tests pass unchanged: a run with no `recipe` data draws as today.
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** the layout of spec 9.3. While a run is live, repaint once a second and no more.
- [ ] **Step 4: Run to pass**, with `test_research_repaint_work_stays_flat_over_100_frames`
- [ ] **Step 5: Commit** - `feat(gui): show research steps, rows and what a run waits for`

### Task 17: Comparison and Updates tabs

**Files:**
- Create: gui `src/dialogs/research_comparison_tab.rs`, `src/dialogs/research_updates_tab.rs`
- Modify: gui `src/dialogs/research_view.rs`, `research_view_tabs.rs`
- Test: gui `tests/test_research_view_recipes.rs`

**Interfaces:**
- Consumes: `load_comparison`, `rank`, `newest_update`, `Edition`
- Produces: `TAB_LABELS` becomes `fn tab_labels(kind: ResearchKind) -> Vec<&'static str>`; Report returns today's four in today's order

- [ ] **Step 1: Write the failing tests**: `test_comparison_opens_on_its_tab`; `test_cell_shows_quote_and_link`; `test_cell_and_option_show_source_support` (Task 12d); `test_conflict_cell_shows_every_value`; `test_changing_importance_reranks_without_a_model`; `test_reset_restores_saved_weights`; `test_editions_are_newest_first`; `test_export_writes_the_open_document`; `test_report_tabs_are_unchanged`; `test_unreadable_comparison_shows_an_error_and_the_report_tab_works`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** the layout of spec 9.4. Read files off the UI thread, as the Table tab does. Links open through the existing safe opener, http and https only.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(gui): comparison grid and newsletter editions`

### Task 18: List

**Files:**
- Modify: app-core `src/app/research_menu.rs` (`ResearchRow.kind`, `ResearchRow.counts: Option<String>`); gui `src/dialogs/research_list.rs`
- Test: app-core `tests/test_research_index.rs`; gui `tests/test_research_menu_gui.rs`

- [ ] **Step 1: Write the failing tests**: `test_row_type_from_frontmatter`; `test_old_items_are_reports_even_competitive_ones`; `test_tracker_row_shows_last_counts`; `test_type_chips_filter_the_list`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** spec 9.5, and a "Track changes" action on a finished Report's row that runs spec 8.6 (`test_track_changes_is_offered_on_reports_only`). Counts come from `counts:` in the newest `UPDATE` file's frontmatter, which Task 11's `render_update` writes.
- [ ] **Step 4: Run to pass**
- [ ] **Step 5: Commit** - `feat(gui): research types in the list`

---

## Stage E: Finish

### Task 19: HTTP and documents

**Files:**
- Modify: server `src/routes/research.rs`; `SPEC.md` section 11, `QUICKSTART.md`, `GUI-QUICKSTART.md`, `CHANGELOG.md`, `docs/howtos/research.md`
- Test: server `tests/test_research_routes.rs`

- [ ] **Step 1: Write the failing tests**: `test_create_accepts_type_alternatives_and_properties`; `test_max_age_applies_to_every_type`; `test_create_refuses_a_report_only_field_with_400`; `test_recipe_events_reach_the_stream`; `test_put_with_type_track_converts_a_report`
- [ ] **Step 2: Run to fail**
- [ ] **Step 3: Implement** through `recipe_options` (Task 3), then update the documents. The changelog states the two changes to old items: a recorded `--depth shallow` does a smaller run, and a recorded `--depth deep` may search for 10 minutes.
- [ ] **Step 4: Run to pass**, and `python3 scripts/check-doc-links.py`
- [ ] **Step 5: Commit** - `feat(server): research types over HTTP; docs for the three types`

### Task 20: Whole check

- [ ] **Step 1:** `cargo fmt --check` and `cargo clippy --workspace --all-targets`. Expected: clean.
- [ ] **Step 2:** `for s in security-unwraps silent-errors inline-tests test-env-isolation poison-locks file-tool-containment theme-literals; do scripts/check-$s.sh || echo "FAILED $s"; done`. Expected: no `FAILED` line.
- [ ] **Step 3:** `timeout 1500 cargo nextest run --workspace --no-fail-fast > target/temp/full.txt 2>&1`, in the background. Expected: PASS. Then `cargo test --doc -p codemason-research`.
- [ ] **Step 4: Live check, with the user's go-ahead** because it uses their model and search quota. In the GUI, run the UK SUV prompt at standard. Expected: five named cars, each with at least one site; a quote opens from a filled cell. Run one tracker twice. Record what happened, including anything that did not match.
- [ ] **Step 5:** Run the screens at the smallest window size, light and dark, and look at them.
- [ ] **Step 6: Commit** any fix with the test that shows it.
