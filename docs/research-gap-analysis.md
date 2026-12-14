# Research: Gap Analysis Against Leading AI Research Tools

Status: proposal, 2026-12-13. Nothing here is implemented yet.

## 1. Tools compared

The five tools that keep showing up in 2026 "best AI research tool" rankings
(Jotform, Dupple, SaaSCRMReview, Firecrawl):

| # | Tool | Notes |
|---|------|-------|
| 1 | Perplexity (Research, Labs, Spaces/Projects, Tasks) | web plus uploaded files, scheduled tasks |
| 2 | ChatGPT Deep Research | editable plan before a run, MD/DOCX/PDF export |
| 3 | Google Gemini Deep Research + NotebookLM | "Edit plan", Q&A that answers only from a notebook's sources |
| 4 | Elicit | extraction tables backed by quotes, Alerts/Routines |
| 5 | Consensus | academic filters, quality badges, reference-manager export |

Each tool was checked against its own help or blog pages where possible. A few
claims rest only on third-party reviews: Perplexity's live progress view,
NotebookLM data tables, and Consensus chat. None of them changes a ranking
below.

## 2. Feature matrix

Only features found in at least 3 of the 5 tools are listed. In the codemason
column, "Yes" means a user can do this today, "Partial" means the building
blocks exist but the user-facing feature does not, and "No" means it is
missing.

| Feature | Tools | codemason | Evidence in codemason |
|---|---|---|---|
| Multi-step cited reports | 5/5 | Yes | `session.rs` phases, `document.rs` References Index |
| Inline citations | 5/5 | Yes | `cite_checker.rs` |
| Run history | 5/5 | Yes | `INDEX.md`, `.index.json`, Research List dialog |
| Model / depth controls | 4/5 | Yes | `run_config.rs` Depth / Tier / Mode, `research.models.*` |
| Live progress view | 3/5 | Yes | `panels/research_widget.rs`, status-bar chip |
| Slides | 3/5 | Yes | `deck.rs`, `deck_pptx.rs` |
| Charts / visuals | 4/5 | Yes (basic) | `diagram.rs` |
| **Workspaces / collections with attached sources** | 5/5 | **Partial** | flat item list; `--from-file` and `LocalGatherer` work per run only |
| **Export to files (PDF / DOCX / citations)** | 5/5 | **Partial** | Markdown and PPTX only; `pdf_write.rs` is not wired to research |
| **Follow-up Q&A grounded in the sources** | 4/5 | **No** | `continue` re-runs the whole pipeline; you cannot ask the report a question |
| **Structured extraction tables** | 4/5 | **Partial** | `--format comparison-table` and `entities.rs`, but no user-defined columns |
| **Plan review / edit before a run** | 3/5 | **Partial** | `planner.rs`, `brief.rs` and `clarify.rs` exist, but nothing pauses the run for approval |
| **Scheduled / recurring research and alerts** | 3/5 | **Partial** | the cron system schedules agent prompts only; `deck.rs` already diffs consecutive reports |
| **Source filtering (sites, domains)** | 3/5 | **Partial** | `--age` and `exclude_academic_engines`; no include/exclude domain lists |
| Sharing / collaboration | 5/5 | Out of scope | local tool; file export covers the need |

Features in only one or two tools, and so left out: audio and video overviews,
credibility badges and agreement meters, steering a run mid-way, export to
reference managers (partly covered by G4's BibTeX/RIS export).

## 3. The seven gaps, ranked

The rank weighs how many tools have the feature, its value to the user, and
its cost given what codemason already has.

| Rank | Gap | Tools | Effort | Phase |
|---|---|---|---|---|
| G1 | Source / domain filters | 3/5 | ~1 day | 1 |
| G2 | Export (PDF, DOCX, HTML, BibTeX/RIS) | 5/5 | ~2-3 days | 1 |
| G3 | Scheduled updates with change alerts | 3/5 | ~2-3 days | 1 |
| G4 | "Ask" - Q&A grounded in the sources | 4/5 | ~4-5 days | 2 |
| G5 | Plan review before a run | 3/5 | ~3-4 days | 2 |
| G6 | Collections (research projects) | 5/5 | ~5 days | 3 |
| G7 | Extraction tables | 4/5 | ~5-7 days | 3 |

Total: about 4-5 weeks for one developer. Phase 1 alone is about one week.

## 4. Common shape for every feature

Each gap below follows the path existing research features already take, so
no new layer is introduced:

1. **Engine**: a module in `crates/codemason-research/src`, using
   `ResearchIo` for atomic writes and `ResearchManager` for item lookup.
2. **Command**: a verb in `codemason_research::cli::VERBS`, handled in
   `App::handle_research_command` (`app-core/src/app/research.rs`), plus the
   `src/cli.rs` `ResearchCommands` subcommand and command-catalog completion.
3. **HTTP**: a handler in `crates/codemason-server/src/routes/research.rs`.
   Long work streams over the existing `research` SSE event.
4. **Menu model**: state and actions in `app-core/src/app/research_menu.rs`,
   so the GUI holds no logic of its own.
5. **GUI**: built only from `codemason_gui::material` components. Any missing
   component is added to `material` with a test (AGENTS.md, Material First).
6. **Docs**: SPEC.md section 11, `docs/howtos/research.md`, QUICKSTART.md,
   CHANGELOG.md.

New files inside an item directory are added to the layout list in `io.rs`
(the module comment at lines 1-31).

---

## G1. Source and domain filters

**What the tools do:** ChatGPT can restrict a run to chosen sites or only
prefer them. Consensus and Elicit filter by study type, year and journal
quality.

**What we reuse:**
- `WebConfig` in `session.rs`.
- The relevance pass in `web_gatherer/relevance.rs`.
- The query decomposer, which can add `site:` operators.
- The masterfetch backends. Exa and Tavily accept domain lists natively.

**Status: implemented** (`domain_filter.rs`). As built, it differs from the
first draft in three ways: hits are filtered after search for every backend
(no backend-native domain lists), there are no config keys, and the dialog
first used the comma-separated text field (Phase 4 made the two site fields
chip inputs).

**Engine:**
- `DomainFilter { include, exclude, prefer }` on `WebConfig` and
  `ResearchRunRequest`; `WebGatherer::with_domain_filter`.
- Every search hit is checked before it is fetched. Excluded or off-list
  hosts are dropped as `ExclusionReason::SiteFiltered`. In prefer mode, hits
  from the listed sites skip the lexical pre-filter.
- Restrict mode adds a `site:` hint to every decomposed query.

**Commands:** `--site a.com,b.org`, `--exclude-site x.com`, `--prefer-sites`;
`sites` / `exclude_sites` / `prefer_sites` on `POST /research`. Recorded in
the invocation, so `/research update` replays them.

**GUI:** Create dialog, Advanced > **Sources** tab: "Only these sites" and
"Never these sites" (comma-separated `Kind::Lines` fields, like From URLs)
and a "Prefer instead of restrict" switch. The tab badge counts them.

**Test:** a fake `WebSearchTool` returns hosts A, B and C; with
`include_domains = [A]` only A is gathered.

---

## G2. Export: PDF, DOCX, HTML, BibTeX/RIS

**What the tools do:** all five export. ChatGPT and Perplexity export
MD/DOCX/PDF; Elicit and Consensus also export RIS/BIB.

**What we reuse:**
- The markdown report (`RESEARCH-<date>.md`).
- `PdfWriteTool` (`tools-extended/src/pdf_write.rs`), which already handles
  headings, paragraphs, tables and images.
- The `zip` and `quick-xml` workspace dependencies, which are enough to write
  DOCX: a DOCX file is a zip of XML parts, the same way the deck PPTX is
  built. So this adds no new crate.
- `Source` (title, author, URL, date) for citations.
- `document.rs` for bibliography rendering.

**Status: implemented** (`export.rs`). As built:
- BibTeX/RIS read the report's numbered source table (`References Index`,
  or the `CORPA` companion's `Sources Reference`), because the item's
  frontmatter does not hold the source list.
- The List row menu has flat **Export as ...** entries rather than a submenu.
- The GUI reports the written path in the transcript rather than in a
  snackbar.

**Engine:** `ExportFormat` (Pdf, Docx, Html, Bibtex, Ris) and
`export_item(manager, name, format)`, writing
`research/<name>/export/RESEARCH-<date>.<ext>`. PDF goes through
`pdf_write::write_pdf_file`; DOCX is written with `zip`; HTML is rendered by
`pulldown-cmark`, with raw HTML escaped.

**Commands:** `/research export <name> --format <fmt>`, `cdmn research
export`, `GET /research/{name}/export?format=`.

**GUI:** an **Export** button with a format menu in Research View, and
**Export as ...** entries in the List row menu.

**Test:** export a fixture report to each format. Assert that the DOCX unzips
to a valid `document.xml` with the right heading count, that the BibTeX entry
count equals the cited-source count, and that the HTML holds no credentials.

---

## G3. Scheduled updates and change alerts

**What the tools do:** Perplexity Tasks run daily, weekly or monthly. Elicit
Alerts and Routines re-run research and report what changed.

**Status: implemented** (`app-core/src/app/research_schedule.rs`). As built:
- No `kind` column and no migration: a research schedule is a cron event whose
  agent is the reserved name `research` and whose prompt is
  `/research update <name> [--notify-always]`. The scheduler branches on that
  name before its unknown-agent check and runs the update in its own task.
- The diff compares the report text before and after the run (with
  `parse_report` and `diff_reports`), not the two newest dated files, so a
  same-day update that rewrites the day's report is still compared.
- The alert is an `AgentNotice` with a sentinel prefix, shown whatever session
  is focused: a status line and log entry, and in the GUI a snackbar with
  **View changes**.
- GUI: the List row menu's **Schedule updates...** opens the form in the
  dialog's confirmation panel (Daily / Weekly / Monthly / Custom; Custom
  takes a schedule expression - the cron grammar has no five-field cron lines
  - with a live next-run preview, added in Phase 4). The next run is shown
  under the row's status badge rather than in a new column. Cron dialog cards
  get a **Research** badge, name the item they update and, since Phase 4,
  offer **Open report**.
- No HTTP route and no `cdmn research schedule`: schedules fire only while the
  app's scheduler runs, so they are managed from the app.

**What we reuse:**
- The cron system: the `cron_events` store, the scheduler loop in
  `app-core/src/app/cron.rs`, and the GUI Cron dialog (`dialogs/cron.rs`).
- `/research update` (`ResearchManager` update path).
- `deck.rs` `ReportSeries` / `ReportPair`, which already diff consecutive
  dated reports.

**Engine:**
- Add a `kind` column to `cron_events`:
  - `agent` (default): today's behaviour;
  - `research`: carries the item name plus `notify_on_change_only`.
- When a `research` event is due, the scheduler runs the same update path as
  `/research update <name>` instead of spawning an agent. The no-double-fire
  guard and the logging stay as they are.
- After the run, build a `ReportPair` from the newest two reports and count
  the new or changed findings.
  - Write a `CHANGES-<date>.md` summary.
  - Raise an alert (status-bar and snackbar notification) when the count is
    above zero or notify-always is set.

**Commands:** `/research schedule <name> <cron|daily|weekly|monthly>
[--notify-always]`, `/research unschedule <name>`, and the matching HTTP
routes. `/cron list` shows research events with a `research` tag.

**GUI:**
- Research View and the List row menu get **Schedule...**, which opens a small
  dialog:
  - a `segmented_buttons` row: Daily / Weekly / Monthly / Custom (Custom shows
    a cron text field with a live "next run" preview from `compute_next_due`);
  - a "Only notify when findings change" `checkbox_row`.
- Research List gets a **Next update** column; scheduled rows show a clock
  `badge`.
- Cron dialog cards for research events show a "Research" badge and an
  "Open report" action in place of the prompt preview.
- The alert snackbar says "N findings changed in <name>" with a **View
  changes** action that opens `CHANGES-<date>.md` in Research View.

**Test:**
- A research cron event that is due calls the update path and never the agent
  spawner.
- Two fixture reports that differ by one finding produce an alert; identical
  reports produce none.

---

## G4. "Ask": Q&A grounded in an item's sources

**What the tools do:** NotebookLM answers only from the notebook's sources;
ChatGPT, Perplexity and Elicit have follow-up chat over results. This is
codemason's biggest functional gap: `continue` re-runs the whole pipeline,
which is slow and costly for a simple question.

**Status: implemented** (`research/src/ask.rs`, `app-core/src/app/research_ask.rs`,
`gui/src/dialogs/research_view_tabs.rs`). As built:
- The corpus is the item's `sources/web-NN.md` bodies only (NN is the `[#N]`
  the report cites); local sources, `CORPA` and `CONCEPTS.md` are not read.
- Passages are chunked on every question; there is no `ask_index.json` cache,
  because chunking the captured sources is fast. Ranking is a self-contained
  term-overlap score weighted by rarity, not `relevance.rs`.
- There is no `research.ask.max_passages` config key; the limit is the
  constant `DEFAULT_MAX_PASSAGES` (12).
- The model is the session's selected model (the app) or the default agent's
  model (HTTP), not `research.models.research`.
- No streaming: `POST /research/{name}/ask` returns the recorded turn as
  JSON, and the app shows a progress bar until the whole answer arrives.
- `cdmn research ask` is refused: the CLI has no selected model.
- GUI as designed (Report | Sources | Ask tabs, chat bubbles via the new
  `material::card::chat_bubble`, citation chips, Research this further). The
  Sources tab is a list with the selected source's text under it rather than a
  sortable table, and "not covered" uses the error banner (there is no warning
  tone).

**What we reuse:**
- The item's own corpus: the report, `sources/*.md` bodies
  (`Source::body_path`), `CORPA-<date>.md`, and `CONCEPTS.md`.
- Relevance scoring from `web_gatherer/relevance.rs` and source ranking from
  `limits.rs`, which handle passage ranking with no vector store.
  This matches the project's no-embeddings stance (`codeindex/types.rs:536`).
- The `research.models.research` model.
- `cite_checker::check_citations` to validate every `[n]` in an answer.
- `ResearchManager::continue_item` for promoting a question into a full
  research run.

**Engine:** a new `ask.rs`.
1. Chunk the source bodies into passages of about 800 tokens and keep their
   source index. The chunks are cached in `research/<name>/ask_index.json`,
   rebuilt when a source's modification time changes.
2. Score passages against the question plus the last two turns; take the top
   K, with K set by a new config key `research.ask.max_passages`, default 12.
3. Prompt: answer only from the passages and cite `[n]` with the
   References-Index numbers. If the passages do not cover the question, say
   so.
4. Check the answer's citations. An answer that cites a source not in the
   passages is flagged in the UI, not hidden.
5. Append the turn to `research/<name>/ASK.jsonl` (question, answer, cited
   indices, timestamp) using `ResearchIo` atomic writes.

**Commands:**
- `/research ask <name> <question>`.
- CLI `research ask`.
- HTTP `POST /research/:name/ask`, with the answer streamed as `research` SSE
  events of kind `ask_delta`.

**GUI:** Research View becomes tabbed with `primary_tabs`:
**Report | Sources | Ask**.
- **Sources** tab: a `table` of the item's sources (title, host, engine, date,
  cited yes/no), sortable. A row opens the source body in the same markdown
  viewer.
- **Ask** tab:
  - the thread as `card_frame` bubbles;
  - each `[n]` in an answer is a clickable `chip_dense`, which switches to the
    Sources tab and selects source n;
  - the composer is an outlined text area with an **Ask** `button`;
  - a `linear_progress` bar shows while the answer streams.
- Each answer has a **Research this further** action, which runs
  `continue_item(name, question)` and opens the run card in the transcript.
  This links cheap Ask to a full research run.
- An "Answer not covered by sources" state shows an `error_banner` in the
  warning tone with the same "Research this further" action.

**Test:**
- Fixture sources and a question whose answer is in source 2: the passages
  ranked first come from source 2.
- With a stub LLM: the turn is persisted to `ASK.jsonl`, and a citation to a
  source that does not exist is flagged.

---

## G5. Plan review before a run

**What the tools do:** ChatGPT and Gemini show a research plan and let you
edit it before the run starts; Elicit approves criteria stage by stage.

**What we reuse:**
- `generate_research_brief` (`brief.rs`).
- `LlmQueryDecomposer`.
- `ResearchPlan` / `SubQuestion` (`state.rs`).
- `clarify.rs` for the clarifying question.
- `SessionEvent` and the run card.
- `RunCancel` for the cancel path.

**Engine:**
- New config key `research.review_plan`, default `false`; when it is off,
  behaviour is unchanged.
- When it is on, after Setup the session builds the brief and the
  sub-questions or queries, then sends
  `SessionEvent::PlanReady { brief, sub_questions, queries, clarify }`.
  The session then waits on a `oneshot` for one of:
  - `PlanDecision::Approve(edited_plan)`;
  - `PlanDecision::Cancel`.
- The approved plan replaces the decomposer output: queries are taken as
  given, with no second decomposition. It is saved in `manifest.json`.
- Non-interactive callers (CLI `--json`, cron, HTTP without a client) approve
  automatically after `research.review_plan_timeout_secs` (default 300), so a
  scheduled run never hangs.

**Commands:**
- `--review-plan` flag on create, update and continue.
- In the TUI, the plan is shown and approved with
  `/research plan approve|cancel <name>`.
- HTTP `POST /research/:name/plan` takes the decision.

**GUI:**
- The run card gets a new **Plan** state, drawn in place of the phase rows:
  - the brief in an editable text area;
  - if `clarify` fired, its question above the brief with an answer field;
  - sub-questions as an editable list (`list_item` + `icon_button` remove,
    a "+ Add question" row);
  - queries in a `Disclosure` (collapsed by default) as an editable list;
  - **Start research** (filled button) and **Cancel** (text button).
- The status-bar chip shows "Research: waiting for plan approval".
- The Create dialog gets a "Review the plan before searching" `checkbox_row`
  under the four primary options.

**Test:**
- With `review_plan` on, no web search runs until `Approve` arrives.
- An edited query list is the one searched.
- The timeout approves automatically.

**Status: implemented** (`research/src/plan_review.rs`,
`app-core/src/app/research_plan.rs`, `gui/src/dialogs/research_plan.rs`). As
built:
- The plan is the search queries only (the query decomposer's output); the
  brief, sub-questions and clarifying question are not shown or edited.
- The gate is a `PlanGate` trait on the session (`with_plan_gate`) rather than
  a `PlanReady` event plus a oneshot in the event stream; the app's gate keeps
  the oneshot in a registry by item name. Nothing is saved in `manifest.json`.
- Only single-pass runs are reviewed: iterative (`--depth deep`,
  `--iterations`) and supervisor/competitive runs plan per round and skip the
  review. The later gap-fill pass searches the corpus critic's queries as
  before.
- There is no `research.review_plan` config key and no
  `research.review_plan_timeout_secs`; the flag is per run (`--review-plan`)
  and the timeout is 5 minutes (`SessionConfig::review_plan_timeout_secs`, 0 =
  default).
- A session with no gate never pauses: the CLI (no flag), HTTP runs and
  scheduled updates. There is no `POST /research/:name/plan`.
- GUI: a modal **Review the research plan** dialog (editable queries - a
  text area at first, an `editable_list` since Phase 4; **Start research**,
  **Cancel run**) instead of a Plan state inside the
  run card, and the status line instead of a status-bar chip. The Create
  dialog's **Review the plan before searching** switch is in Options.

---

## G6. Collections (research projects)

**What the tools do:** all five have workspaces: Perplexity Spaces, ChatGPT
Projects, NotebookLM notebooks, and Elicit and Consensus libraries. Each
groups runs and carries shared instructions and sources.

**What we reuse:**
- `ResearchItem` YAML frontmatter.
- `INDEX.md` and `.index.json` (`SearchIndex`).
- `_templates/<name>.md` for default settings.
- `LocalGatherer` and `--from-file` for attached files.
- `SourceVault` for sources reused across runs.
- `manager.rs` search.

**Engine:**
- Add `collection: Option<String>` and `tags: Vec<String>` to `ResearchItem`.
  Both are optional, so existing items stay valid.
- A collection is `research/_collections/<name>.toml` holding:
  - `instructions`: prepended to the brief of every run in the collection;
  - `pinned_sources`: local paths go to `LocalGatherer`, URLs are fetched as
    seed sources before searching;
  - `defaults`: depth, tier, mode and format, merged into
    `effective_research_settings` below explicit flags;
  - `vault = true`: the collection's runs share one `SourceVault` tag, so a
    source fetched once is reused.
- `SearchIndexEntry` gains collection and tags, and `refresh_index` writes
  them to `INDEX.md` grouped by collection.

**Commands:** `/research collection create|list|show|edit|delete`,
`--collection <name>` and `--tag` on create, and HTTP `/research/collections`
CRUD.

**GUI:**
- Research List gets a left `sheet_frame` with `drawer_item`s:
  - "All research" and each collection, with item counts;
  - a "+ New collection" entry at the bottom.
- Selecting a collection filters the table. Tags appear as `chip_dense`
  filters above the table, next to the existing Show archived chip.
- A **Collection editor** dialog:
  - name;
  - instructions (text area);
  - pinned sources (a list with **Add file...**, which uses the existing file
    picker, and **Add URL**);
  - defaults (the same four selects as the Create dialog);
  - a "Share sources between runs" checkbox.
- Create dialog: a "Collection" `select` at the top. Choosing a collection
  fills the four primary options from its defaults.
- The row menu gets **Move to collection...**.

**Test:**
- An item created in a collection carries the collection's instructions in
  its brief.
- Pinned local files appear as `local-NN` sources.
- An item without a collection still parses.

**Status: implemented** (`research/src/collection.rs`,
`app-core/src/app/research_collection.rs`,
`gui/src/dialogs/research_collections.rs`). As built:
- A collection is `research/_collections/<name>.json` (JSON, not TOML: the
  research crate already depends on `serde_json` and no TOML crate).
- No shared `SourceVault` tag ("Share sources between runs" is not built).
- Instructions, pinned sources and defaults are merged when the run starts
  (`collection::apply_to_request`), not by the Create dialog: choosing a
  collection does not fill the dialog's options, but explicit options still
  win.
- `.index.json` entries carry `collection` and `tags`; `INDEX.md` is not
  grouped by collection.
- Commands: `/research collection list|show|create|delete` (create takes
  instructions only; pinned sources and defaults are edited in the GUI) and
  `/research move <name> <collection|none>`. The CLI (`cdmn research`) has
  no `--collection`/`--tag`. HTTP routes were added in Phase 4.
- GUI as designed, except: the Collection editor is a page inside the List
  dialog rather than its own dialog; pinned sources are an `editable_list`
  (since Phase 4) with one add field for URLs and paths rather than Add
  file.../Add URL; the four defaults are text fields; the Create dialog's
  Collection is a text field in the Run group rather than a select at the
  top, and Tags is a chip input (since Phase 4).

---

## G7. Extraction tables

**What the tools do:** Elicit extraction tables with custom columns, each
cell backed by a quote; also Perplexity Labs, ChatGPT spreadsheets and
NotebookLM data tables.

**What we reuse:**
- The item's `sources/*.md` bodies.
- The LLM call and parsing pattern in `page_summarizer.rs` and
  `analysis/parser.rs`.
- `KeywordVerifier` (`verify.rs`) to check that a cell's quote really appears
  in the source.
- `research.limits.fetch_concurrency` for parallel extraction.
- `--format comparison-table` and `entities.rs` for suggesting columns.
- The `material::table` component set.

**Engine:** a new `extract.rs`.
- A table spec is a list of `{ column, instruction }` pairs, saved as
  `research/<name>/TABLE.toml` so it can be re-run when sources change.
- For each source, one LLM call extracts every column as JSON
  `{ value, quote }`.
- Each quote is checked against the source body. If it is not found, the cell
  is marked unverified (not dropped).
- Output:
  - `TABLE-<date>.csv` (value columns);
  - `TABLE-<date>.md`, a markdown table with `[n]` links so it renders in the
    existing viewer and can be exported by G2.
- Suggested columns come from `entities.rs` (for a comparison topic) or from
  the report's section headings.

**Commands:** `/research extract <name> --column "Sample size: ..."
[--column ...]`, `/research extract <name> --rerun`, and HTTP
`POST /research/:name/extract`, with progress over SSE.

**GUI:** a fourth Research View tab, **Table**:
- A column bar of `chip`s, one per column; clicking a chip edits its
  instruction in a small dialog. A "+ Column" chip adds one, and "Suggest
  columns" offers the derived set as selectable chips.
- **Extract** shows a `linear_progress` bar while it runs ("12/30 sources").
- The grid uses `table_header`, `table_rows` and `TableSort`; the first
  column is the source title, linked to the Sources tab.
- Hovering a cell shows a `card_tooltip` with the supporting quote.
  Unverified cells carry a warning `badge`.
- Header actions: Export CSV, and Export via G2.

**Test:**
- With a stub LLM: a quote that is present gives a verified cell; an invented
  quote gives an unverified cell.
- CSV row count equals the source count.

**Status: implemented** (`research/src/extract.rs`,
`app-core/src/app/research_extract.rs`,
`gui/src/dialogs/research_table_tab.rs`). As built:
- The spec and the latest result are one file, `TABLE.json` (JSON, not
  TOML), beside `TABLE-<date>.csv` and `TABLE-<date>.md`.
- Quotes are checked by a case- and whitespace-insensitive substring match,
  not `KeywordVerifier`: a quote is meant to be copied verbatim, and keyword
  overlap would pass a paraphrase.
- Up to 4 sources are extracted at once (a fixed `EXTRACT_CONCURRENCY`, not
  `research.limits.fetch_concurrency`). A source whose call fails is a row
  with an error, not a failed table.
- Suggested columns come from the latest report's `##` headings only;
  `entities.rs` is not used.
- No SSE; the CLI (`cdmn research`) refuses `extract` because it needs the
  app's selected model. The GUI's progress comes from app events. HTTP
  (`GET|POST /research/{name}/table`) was added in Phase 4.
- GUI as designed, except: a column is edited in fields under the chip bar
  rather than a small dialog. **Export CSV** (Phase 4) writes the table to
  the item's `export/` folder; a CSV is also written on every extract.

---

## 5. New material components

These are needed by the features above and are added to `codemason_gui::material`
with tests before the screens that use them:

| Component | Used by |
|---|---|
| `chip_input` (text field that turns entries into removable chips) | G6 tags |
| `chat_bubble` (`card_frame` variant with role styling and inline chips) | G4 |
| `editable_list` (list items with inline edit, remove, add row) | G5, G6 pinned sources |

Everything else uses components that already exist.

## 6. Order of work

**Phase 1** (about 1 week): G1 filters, G2 export, G3 schedules. These are
small engine changes on existing paths and are useful on their own.

**Phase 2** (about 1.5 weeks): G4 Ask, then G5 plan review. G4 brings in the
Research View tabs (Report / Sources / Ask) that G7 extends later.

**Phase 3** (about 2 weeks): G6 collections, then G7 extraction tables.

**Phase 4** (about 1 week): close what Phases 1 to 3 deferred.

- **Status: implemented.** HTTP routes for collections
  (`GET /research/_collections`, `PUT|DELETE /research/_collections/{c}`,
  `POST /research/{name}/move`, `collection`/`tags` on `POST /research`) and
  tables (`GET|POST /research/{name}/table`); the Table tab's **Export CSV**;
  the schedule form's **Custom** cadence with a next-run preview and the Cron
  card's **Open report**; and the section 5 components `chip_input` and
  `editable_list` (`material/editable.rs`), used for the Create dialog's Tags
  and site lists, the plan review queries and a collection's pinned sources.
- Deviations: the collection routes live under `/research/_collections`
  (research names start with a letter, so the path cannot shadow an item);
  a pinned local file outside the project root is refused, as `from_files`
  is; the table routes use the default agent's model, as Ask's route does;
  From URLs/From files stay text fields because their values are too long
  for chips; there is still no `cdmn research` support for collections,
  tables or schedules.

Each gap ships as its own PR with SPEC.md section 11, `docs/howtos/research.md`,
QUICKSTART.md and CHANGELOG.md updated, and with a test shown to fail
without the change.

## 7. Deliberately not proposed

- **Vector embeddings for Ask**: lexical passage ranking over an item's own
  sources (tens of documents) is enough, and keeps the no-embeddings stance.
  Revisit only if Ask's answers measurably miss relevant passages.
- **Audio / video overviews, credibility meters**: found in fewer than three
  tools.
- **Share links and multi-user collaboration**: codemason is local-first.
  G2 export covers handing results to others.
