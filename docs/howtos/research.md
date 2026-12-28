# codemason Research Manual

This guide explains how to use codemason's built-in research system to perform
extensive, structured information gathering and report synthesis. The research
system decomposes a topic into sub-queries, searches the web and your local
project in parallel, gathers and vaults sources, then runs an adversarial
quality pipeline before writing a structured dated report
(`RESEARCH-<YYYY-MM-DD>.md`).

The same commands are available in three surfaces:

- **GUI** — `/research` slash commands in the desktop GUI
- **CLI** — `cdmn research <subcommand>` from the shell
- **HTTP API** — `GET/POST/PUT/DELETE /research` endpoints on the codemason server

This document is written for the GUI but covers all three.

> **Scope:** `/research` slash commands, the Hyperresearch adversarial pipeline,
> source vaulting, local/spec cross-referencing, open-access recovery,
> templates, and the built-in markdown viewer. For web-search engine
> configuration and diagnostics, see `/websearch` in the GUI
> (`/websearch help`).

---

## 1. Purpose and capabilities

The research system is designed for situations where you need more than a
single web search — when you need a **structured, cited, traceable report**
that synthesises multiple sources, flags contradictions, and stands up to
adversarial quality review.

### What it does

- **Topic decomposition** — breaks a research topic into focused sub-queries
  using either a deterministic heuristic planner or an LLM-backed planner.
- **Multi-engine web search** — queries OpenAlex (scholarly
  works) and Wikipedia in parallel, plus optional API-backed engines
  (LangSearch, Tavily, Perplexity, Exa) when configured.
- **Local project cross-referencing** — scans your codebase and project files
  for relevant content, scoring matches by keyword overlap with the topic.
- **Prior-spec cross-referencing** — reads existing specifications under
  `specs/<id>/` and weaves them into the research corpus.
- **Source vaulting** — persists every captured source (body text + metadata)
  to a SQLite-indexed vault so future runs can reuse sources without
  re-fetching.
- **Adversarial quality pipeline** — the `full` and `dissertation` tiers run a
  16-step deterministic pipeline including contradiction detection, loci
  analysis, corpus critique, gap-fill fetching, triple-draft synthesis, and
  citation verification.
- **Multiple output formats** — report (default), executive summary,
  comparison table, source bibliography, and IMRaD scientific format.
- **Diff decks** — `/research deck <name>` turns two of an item's dated reports
  into a Markdown slide deck showing what changed between them - one slide per
  concept, each carrying the concept's definition with the findings that belong
  to it grouped beneath it, and each finding carrying a one-paragraph summary of
  its observation and analysis (the grouping and the paragraphs written by the
  selected model when one is wired in, and computed deterministically when not)
  - with every item tagged `NEW`, `ADDED`, `UPDATE` or `OLD`. The deck's
  structure, counts and tags are deterministic and model-free; only the finding
  paragraphs and the concept grouping consult the model, and both fall back to a
  deterministic equivalent, so a run with no provider produces byte-identical
  output for the same pair.
- **Open-access recovery** — for short scholarly sources, queries Unpaywall
  and Europe PMC for legal full-text copies.
- **Seed sources** — start research from a URL, a local file (PDF, plain
  text or markdown), or an explicit topic string.
- **Resumability** — the source vault and run manifest allow subsequent runs
  with the same name to skip already-completed gathering.

### What it does not do

- It does not replace interactive coding tasks — it produces research
  documents, not code changes.
- It does not crawl an entire website (use `mf_crawl` for that); it fetches
  individual pages returned by search engines.
- It does not watch the web all the time. A [tracker](#research-types) looks when
  you update it, or on a [schedule](#46b-research-schedule-name-when---notify-always).

---

## 2. Quick start

Open codemason and run:

```text
/research create rust-async "Rust async/await patterns"
```

The GUI will:

1. Create a new research item under `research/rust-async/`.
2. Decompose the topic into sub-queries, search the web (OpenAlex, Wikipedia,
   plus any configured API engines), optionally scan
   local project files and specs, and synthesize a structured report.
3. Stream progress into the message window and status bar.
4. Write the final document to `research/rust-async/RESEARCH-<YYYY-MM-DD>.md`.

When it finishes, open the result with:

```text
/research open rust-async
```

A typical report (`RESEARCH-<YYYY-MM-DD>.md`) contains:

- YAML frontmatter (title, topic, status, timestamps, source counts, tier,
  format, open-access disclosure)
- Executive summary
- Top implications
- Open questions
- Findings (with inline `[#N]` citations and a [source support](#source-support)
  line each)
- Findings relationship diagram
- Cross-references to local files and specs
- Contradiction graph (full/dissertation tier)
- Source tensions (full/dissertation tier)
- Numbered references index

---

## 3. What research items are

A research item is a self-contained folder under `research/<name>/`:

```text
research/
├── INDEX.md
└── rust-async/
    ├── RESEARCH-2026-02-14.md   # report of the run dated 2026-02-14
    ├── RESEARCH-2026-03-02.md   # report of a later `/research update` run
    ├── CORPA-2026-02-14.md      # QA companion for the first run
    ├── CORPA-2026-03-02.md      # QA companion for the later run
    ├── DECK-2026-03-05.md       # `/research deck` output, generated 2026-03-05
    └── sources/
        ├── web-01.md
        ├── web-02.md
        ├── web-03.md
        ├── local-01.md
        └── spec-01.md
```

- `RESEARCH-<YYYY-MM-DD>.md` is the deliverable. It contains an executive
  summary, findings, implications, diagrams, cross-references, open questions,
  and a numbered references index.
- The report name carries the run's ISO date, so a re-run **adds** a file
  instead of replacing one: `/research update rust-async` on 2026-03-02 writes
  `RESEARCH-2026-03-02.md` and leaves `RESEARCH-2026-02-14.md` on disk. The
  **primary** report is the one named for the item's creation date, which is
  the file every read surface resolves by default; the newest dated file wins
  when the primary is absent. An item created by an older codemason keeps its
  undated `RESEARCH.md` / `CORPA.md`, which resolves by the same rule.
- `sources/` holds the captured body text of every web, local, and spec
  source so each citation can be traced back to the original text.
- `research/INDEX.md` is a derived table of all items, regenerated
  automatically on every create/delete/archive.
- `.codemason/research_vault/<run_tag>/` holds the SQLite-indexed source vault
  with raw content files for resumability.

### Naming rules

Research names must be 3–64 characters, start with a lowercase ASCII letter,
and contain only lowercase letters, digits, and hyphens. This rule prevents
path traversal and keeps directory names URL-safe.

Valid names: `rust-async`, `openai-reasoning`, `q3-review`, `vector-db-2024`

Invalid names: `Rust-Async` (uppercase), `rust_async` (underscore), `1topic`
(starts with digit), `a` (too short), `a..b` (dots not allowed)

---

## 4. The `/research` slash command family

All commands are entered in the GUI input box. The CLI equivalents use
`cdmn research <subcommand>`.

### 4.1 `/research help`

Show the command syntax, flags, and formats. Use this whenever you forget a
flag.

```text
/research help
```

### 4.2 `/research create`

Run a research session and write a dated report (`RESEARCH-<YYYY-MM-DD>.md`).
This is the primary command.

```text
/research create <name> [topic]
  [--type report|compare|track] [--depth shallow|standard|deep] [--age <SPAN>]
  [--alternative <NAME>] [--property <TEXT>] [--no-review]
  [--site <SITES>] [--exclude-site <SITES>] [--prefer-sites]
  [--collection <NAME>] [--tag <TAG>] [--evaluate]
```

These are for experts, and most are for reports only (see
[Research types](#research-types)):

```text
  [--from-url <URL>] [--from-file <PATH>]
  [--iterations N] [--tier light|full|dissertation]
  [--mode tiered|supervisor|competitive]
  [--format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter]
  [--sources-dir <path>] [--template <name>]
  [--fetch-concurrently N] [--local-concurrently N]
  [--fetch-timeout-secs N]
  [--web-time N] [--web-phase-timeout-secs N] [--local-phase-timeout-secs N]
  [--search-max-retries N] [--search-retry-base-delay-ms N]
  [--max-web-results N] [--max-search-calls N]
  [--max-queries N] [--chapter-count N]
  [--max-concepts N] [--max-findings N]
  [--use-local] [--use-specs] [--use-low-relevance] [--papers]
  [--oa-enable] [--no-oa] [--url-cloak] [--ignore-site-rules]
```

`--mode competitive` runs the multi-researcher competitive pipeline and
implicitly defaults `--format` to `comparison-table`, so it need not be
passed explicitly. It takes the names to compare from the words of the topic. To
have the alternatives found and scored, use `--type compare`.

If the first argument after `/research create` is not a recognised
subcommand, the parser treats the whole line as `<name> <topic>`; this lets
you type quickly when the name is valid.

<a id="research-types"></a>
**Research types.** `--type` says what the run is for:

| Type | Question | What you get |
|---|---|---|
| `report` (default) | What is known about this topic? | A report with findings and sources |
| `compare` | Which of these options should I choose? | A table of properties with a quote for each value, a score for each alternative, and a ranking |
| `track` | What is new or different since last time? | The current list of items and, from the second run on, a newsletter with what changed |

```text
/research create small-suvs "compare the top 5 small SUVs in the UK" --type compare
/research create databases "databases for a small web shop" --type compare --alternative PostgreSQL --alternative SQLite --property "licence"
/research create ai-models "AI model releases" --type track --property "price" --age 30d
/research update ai-models
/research export ai-models --update
```

- **Comparison.** Without `--alternative` the run finds the alternatives. When pages
  write one product under two names ("Framework Desktop" and "Framework's AMD Ryzen AI
  MAX+ 495 Desktop"), it is listed once and the report says which names were joined.
  Two alternatives that you name yourself are never joined. A number
  in the topic ("top 5") says how many, up to 12; else the depth does. A value
  that no page states is shown as `Not found` and gets no score. An alternative
  with scores for less than half of what counts cannot be the recommendation.
- **Names with versions.** A name is searched for as it is written: "PostgreSQL
  16" is not found in "PostgreSQL 16.4", because that can be another version. If
  many cells stay empty, name the version that the pages use.
- **Tracker.** The first run agrees what one item is and up to 5 details to
  record, and writes the current list. Each later run searches again, looks up
  the items it did not find, and writes `UPDATE-<edition>.md` with what was added,
  changed, removed or not confirmed. An item is only called removed when a page
  says so. An end announced for a later day does not count until that day; the CORPA
  file lists it under "Dropped Values". A detail
  is only called changed when the earlier value is wrong now: more or less detail,
  or other words, is no change. A newsletter is written by code from the checked
  lists: the model only picks up to three entries as the main news.
- The settled list is kept in `plan.json`. `/research update <name>` uses it
  again, so the runs can be compared. To compare other alternatives, create a new
  item. `/research continue` is for reports only.
- Both types need a selected model. Without one the run is refused before it
  searches. A report can do without.
- `--alternative` needs `--type compare`; `--property` and `--no-review` need
  `compare` or `track`. These options are for reports only, and the other types
  refuse them by name: `--mode`, `--tier`, `--format`, `--iterations`,
  `--chapter-count`, `--template`, `--brief`, `--review-plan`, `--clarify`,
  `--max-queries`, `--max-findings`, `--from-url`, `--from-file`, `--use-local`,
  `--use-specs`, `--sources-dir`, `--max-local-sources`, `--local-concurrently`
  and `--local-phase-timeout-secs`.

**How old pages may be.** `--age <SPAN>` works for all three types: `7d`, `6m`
(months of 30 days) or `2y` (years of 365 days). It counts back from the start of
each run, so an update with `--age 30d` reads the last 30 days again. A page
without a date is left out. In a comparison, an alternative you named stays in the
table with `Not found` when no page in the span is about it. In a tracker, the own
page of an earlier item is read however old it is.

**The GUI dialog.** The ribbon's **Research > Create** dialog starts a run
without a typed line:

1. Choose the type: **Report** (what is known about a topic), **Comparison**
   (which alternative to choose) or **Tracker** (what changed since the last run).
2. Type the topic. When its words look like another type, a line under it offers
   to switch; nothing switches by itself.
3. Pick the depth. The line under it says how many searches and pages the run
   can use and when its web search stops, with your configured limits. For a
   comparison it says how many alternatives it counts: the number in the topic
   ("top 5"), or the depth's own, or as many as you name.
4. Under **Published**, limit how old pages may be if you want to (`--age`). The
   line beside it shows the date that gives.
5. Under **Options**, name the alternatives and properties of a comparison (up
   to 12 alternatives), or the details a tracker records (up to 5), or let a
   report search this project's files too. The name follows the topic until you
   type your own.

**Start research** or Ctrl+Enter starts the run. The other flags above are not in
the dialog: type them, or set them in `codemason.json`, which also applies to runs
started here.

**Checking the list:** a comparison, or a tracker on its first run, finds out what
to work on and then waits up to 5 minutes for you to check it. The window shows the
list on one screen.

1. Remove what does not belong. An alternative that a site named moves to **Also
   seen**, where a press takes it back; a removed property or detail moves to
   **Removed**.
2. Add what is missing, one name per Enter: up to 12 alternatives, any number of properties, or up to 5
   details of a tracker.
3. For a comparison, set per property what is better (higher, lower or the run's
   judgement) and its importance from 1 to 5. For a tracker, say what one entry is.
4. Press **Continue**, or **Stop run**.

The first change stops the clock; without one the run goes on by itself. Esc, the
**x** at the top or a click outside hides the screen and the run keeps waiting: **Review list** on its card opens it again.
`--no-review` skips the check, and schedules and the command line never wait.

**Re-running a research item:** `/research update <name>` replays the item's
recorded invocation line and re-runs the full pipeline, writing a **new dated
report** (`RESEARCH-<run date>.md` plus its `CORPA-<run date>.md` companion) and
refreshing `sources/` and the index with freshly gathered results. Because the
report name carries the run date, the previous run's report is left in place -
a same-day re-run still produces its own file. The original invocation is
preserved on the replayed run. The same replay is available from the CLI
(`cdmn research update <name>`) and over HTTP (`PUT /research/{name}`).

**Turning a report into a tracker:** `/research update <name> --type track`
makes a finished report the first edition of a tracker on the same topic. Add
`--property <text>` (repeatable) to say what to watch, and `--no-review` to
skip the pause that reviews it. An item that is a tracker already keeps its
list: the command updates it and says that `--property` is not used, on the run's
card in the app and as a line of `cdmn research update`.

```text
/research update rust-async --type track --property "stable release"
```

In the GUI, choose **Track changes** in the menu of a finished report in
**Research > List**.

1. You agree what to watch, as on a tracker's first run.
2. The items are read from the report's own pages. Nothing is searched or
   fetched, and neither the depth's item limit nor `--age` applies.
   `SNAPSHOT-<report date>.json` keeps them.
3. The run searches as usual and writes a newsletter with what is different
   from the report. It can list an item as Added because the report's pages did
   not state it plainly, and says so.

The full page texts come from the project's source vault, which keeps a page
for 30 days. When the vault no longer has a page, or has only another capture
of it, the text in `sources/` is read. For a report made with a model that text
is a summary, so the first newsletter then says that some quotes can be a
summary's words. Convert a report soon to have its pages read in full.

- The report stays beside the tracker's files, and every edition links to it.
  When the report is of the same day, it is first copied to
  `REPORT-<date>.md`, which is never taken as the current report. Its `CORPA`
  companion and `sources/` are then replaced, as by any re-run.
- The recorded command becomes a tracker's, so later updates and schedules run
  the tracker. Options only a report takes, such as `--tier`, are dropped. The
  log on the run's card names them, and `cdmn research update` prints them.
- Until the newsletter is written the item stays a report. A run that is
  stopped or fails leaves the report and its command as they were.
  Files that something else changed or added meanwhile are left alone.
- A conversion that was killed is continued from its `SNAPSHOT-<report
  date>.json`, and `--property` is then not used, which the card and the command line say. If
  the report was run again since, the newer report is converted and the old
  snapshot stays unused. Where the two have the same date the run stops at once
  and names the file to move away.
- A `REPORT-<date>.md` that holds another text is never overwritten: the run
  stops before it asks or searches anything.
- A report without any web page text, or whose pages name nothing to track, is
  refused: start a tracker under a new name. No other type can be changed.

**Which file does a read command open?** Every read surface resolves the report
rather than assuming a name. `ResearchIo::resolve_research_md` checks the
canonical creation-dated file first (one `stat`), then scans the item directory
preferring the lexicographically greatest dated name - the ISO prefix sorts
chronologically, so that is the most recent run - and finally accepts the legacy
undated `RESEARCH.md`. `/research open`, `/research search`, `/research show`,
the index refresh and the CLI all go through that resolver, so an item still
opens correctly whether it predates the dated scheme or is several runs old.

**Quick syntax note:** The `--from-url` flag can be repeated to seed multiple
pages. The `--from-file` flag accepts PDF, TXT, and MD files. When neither a topic nor a seed source is supplied, the
command errors.

#### Examples

Basic research with default settings (full tier, standard depth, report
format):

```text
/research create rust-async "Rust async/await patterns"
```

Deep research with full adversarial pipeline:

```text
/research create openai-reasoning "OpenAI o1-style reasoning" --tier full --depth deep
```

Quick light-tier lookup for a fast answer:

```text
/research create quick-check "Is Rust 1.85 stable" --tier light
```

Local-only research (no web search, scan project files only):

```text
/research create local-only "Project error handling" --use-local --papers
```

Seed from a web page (topic derived from page content):

```text
/research create from-page --from-url https://example.com/article
```

Seed from multiple web pages:

```text
/research create multi-source --from-url https://example.com/a --from-url https://example.com/b
```

Seed from a local document:

```text
/research create from-doc --from-file docs/design.md --use-local
```

Comparison table format for evaluating options:

```text
/research create benchmark "Comparison of vector databases" --format comparison-table
```

IMRaD scientific report format:

```text
/research create paper-review "Attention Is All You Need" --format imrad --tier full
```

Dissertation tier, with a search pass for each of six chapters:

```text
/research create thesis "Survey of multi-agent orchestration frameworks" --tier dissertation --chapter-count 6 --depth deep
```

Include project files and specs in the research:

```text
/research create rust-async "Rust async patterns" --use-local --use-specs
```

Keep low-relevance sources that would normally be filtered:

```text
/research create broad-scan "Emerging programming languages 2024" --use-low-relevance
```

Restrict web sources to chosen sites (a site covers its subdomains), drop
others, or only favour the listed sites with `--prefer-sites`:

```text
/research create tokio-io "Tokio async I/O design" --site tokio.rs,docs.rs
/research create llm-evals "LLM evaluation methods" --exclude-site medium.com,quora.com
/research create rust-gui "Rust GUI toolkits" --site github.com --prefer-sites
```

In restrict mode every search query is sent with a `site:` hint so the engines
return material from those sites; with `--prefer-sites` nothing is narrowed,
but hits from the listed sites skip the title/snippet relevance pre-filter.

Customise fetch concurrency and timeouts for slow networks:

```text
/research create slow-net "Distributed consensus algorithms" --fetch-concurrently 4 --fetch-timeout-secs 60 --web-time 300
```

Use a custom template:

```text
/research create quarterly "Q3 performance review" --template quarterly
```

Override iterations explicitly (activates iterative planner/critic loop):

```text
/research create deep-iter "Rust memory safety" --iterations 7 --depth deep
```

### 4.3 `/research list`

List research items, newest first.

```text
/research list
/research list --all   # include archived items
```

The default output is a fixed-width `NAME/TITLE/STATUS/CREATED/MODIFIED`
table; JSON is available behind a `--json` flag (CLI and HTTP).

In the GUI, **Research > List** also names the type of each item and, for a
tracker, what its last edition found: `+4, 2 changed, -1` is four items added, two
changed and one removed. The chips **Reports**, **Comparisons** and **Trackers** show
only the types you choose. When nothing is left, **Clear filters** clears the
filters. Tags stand on the same line, which scrolls sideways when they do not fit.

### 4.4 `/research show <name>`

Print metadata for one item: title, status, timestamps, topic, and all
captured sources with their provenance (type, URL/path, title, capture time,
and open-access recovery note if applicable).

```text
/research show rust-async
```

### 4.5 `/research open <name>`

Open the item's resolved report in the GUI's markdown overlay. See
section 11 for viewer controls.

```text
/research open rust-async
```

### 4.6 Concepts section in `/research create`

When `/research create` runs with an LLM configured, a concept-extraction step
runs automatically after synthesis. The gathered corpus is sent to the model
as a context-bounded payload (each source block headed `--- [#N] Title ---`,
where `N` is the source's position in the References Index), and the numbered
concept list it returns is embedded in the report as a `## Concepts`
section directly above `## Findings`:

```markdown
## Concepts

### 1. Semantic Scholarly Search

**Definition:** Retrieval that understands research questions rather than
exact keywords.

Semantic search ranks by meaning, so a query phrased as a question still
reaches the passages that answer it. The index itself is unchanged - only
the scoring function differs.

It depends on a dense embedding model and is bounded by whatever that model
was trained on, which is why hybrid retrieval layers a keyword pass on top.

**Key Evidence:**
- hybrid retrieval across 200M+ papers ([#6])
```

A `**Definition:**` is three separate paragraphs (roughly 120-200 words in
total), not one: the concept and why it matters, then how it works and the
distinctions it carries, then where it sits in the wider context. The prompt
asks for the shape twice - inline on the field description and again as a
writing rule - because a single mention was routinely collapsed into one
paragraph.

`[#N]` citations resolve against the References Index at the bottom of
the report, exactly like the Findings citations. The section is omitted
when no LLM is configured, the extraction fails, or the model returns no
concept sections; the step is visible in the progress output as a `concepts`
step (started / completed / skipped / failed).

**Concept and finding limits.** Both the `## Concepts` list and the
`## Findings` list are capped by run-level limits: the concept limit defaults
to **5** and the finding limit to **20**. Before the cap is applied, each list
is reordered most-relevant-first (a finding's relevance is the highest
`[#N]` source rank it cites; ties break by cited count, then by original model
order) so truncation always discards the least-relevant entries. Override the
limits per run with `--max-concepts N` and `--max-findings N`, or persistently
with the `research.max_concepts` / `research.max_findings` keys in
`codemason.json` (the per-run flags take precedence). A value of `0` means
unbounded, matching the `0 disables the cap` convention used elsewhere.

```text
/research create brief "Vector databases" --max-concepts 3 --max-findings 10
/research create exhaustive "Multi-agent orchestration" --max-concepts 0 --max-findings 0
```

<a id="source-support"></a>
**Source support.** Under its heading, every finding has a line that says how
well the web pages it cites back it:

```text
**Source support: 8/10.** 4 independent sites: 1 government, 2 news, 1 company. No conflicting source found.
```

The score measures the backing, not whether the finding is true. Code computes
it, so the same pages and site types always give the same score:

- Only pages that cover the finding count. Pages of one site count once, and so
  do pages with nearly the same text, such as a press release that several
  sites carry.
- Government, academic and standards sites weigh the most, then news and
  specialist sites, then companies. Blogs, forums and unknown sites weigh the
  least. One blog gives 1, one government site 5, three news sites 7.
- A source about the same subject that says the opposite takes off 2, but never
  below 1. The line mentions conflicts only when the run looked for
  contradictions.
- A finding without such a page has no score. The line then says
  `Project files only.` or `No cited web page covers this finding.`

Rules settle the type of clear sites, such as `.gov`, `.gov.uk` and `.edu`. The
model sorts the rest in one request per run, from the site names and page titles
only, and for the 60 most cited of them at most. The `Site type` column of the
References Index shows every site's type, so you can check them. If that request
fails or leaves sites out, those sites count as unknown and the report says so,
under Data Quality & Consistency or, in formats without that section, above the
findings.

Comparisons and trackers (`--type compare` and `--type track`) score the same
way, with these differences:

- **Comparison.** Under Alternatives, every value has a score for the pages that
  give it, also in other words ("4-star" and "4/5"), and a value on which sources
  disagree loses 2. The Ranking table
  shows each alternative's average over the values found, rounded to the nearest
  tenth. A missing value is left out of it. The score never changes the ranking.
- **Tracker.** Every item in the newsletter and in the current list has a line.
  It counts the pages that report the item or one of its details or, for an
  ended item, the page that says it ended. It says nothing about conflicts,
  because a tracker goes by the date of a page instead. A site keeps its type
  from edition to edition. To change one, edit `site_types` in the newest
  `SNAPSHOT-<edition>.json`. Sites that were left without a type are sorted in
  the next run.
  Pages found to carry the same text stay known too, so the score does not rise
  in an edition that does not read them again.
- A company's own page counts more for a number, such as a price, and for what a
  tracker follows than for a value that is judged.
- When sites could not be sorted, a comparison says so under How the list was
  chosen, and a tracker under Notes and at the end of the newsletter.

**Cloaking source URLs.** Pass `--url-cloak` to write the report's source
URLs as defanged plain text instead of clickable links. The transformation
rewrites the scheme (`https://` -> `hxxps://`, `http://` -> `hxxp://`),
brackets every dot (`example.com` -> `example[.]com`), and wraps the result in
a Markdown code span. It applies to the `**Sources:**` bullets under each
finding and to the `References Index` table in the report (plus the
`Sources Reference` table in the `CORPA` companion); non-URL rows (local paths, spec ids)
are untouched, and every other section is unchanged. Use it when the document
is ingested by tooling that rejects or flags live URLs. The flag is off by
default and is recorded in frontmatter so `/research update` replays it.

```text
/research create vendors "Managed vector database vendors" --url-cloak
```

### 4.6A `/research export <name> [--format <fmt>] [--update]`

Writes the newest report to `research/<name>/export/RESEARCH-<date>.<ext>`:

| Format | Output |
|--------|--------|
| `pdf` (default) | The report as a PDF: headings, paragraphs, lists and tables |
| `docx` | A Word document with the same structure |
| `html` | One self-contained web page with inline styles. Links go to web pages, mail addresses and files beside it only |
| `bib` | BibTeX entries for the sources the report cites |
| `ris` | RIS records for the sources the report cites, for Zotero, EndNote or Mendeley |

A document without a list of sources has nothing for `bib` and `ris`: the export says
so and writes no file.

```text
/research export rust-async --format html
```

A new report gets its own dated export, so an earlier export is never
overwritten. In the GUI, the List row menu's **Export as ...** entries do the
same. The viewer's **Export** button writes the document that is open: an older
report when you opened one, and the open newsletter on the **Updates** tab.

With `--update` it exports the newest newsletter of a tracker (`--type track`)
to `export/UPDATE-<edition>.<ext>` instead.

### 4.6B `/research schedule <name> <when> [--notify-always]`

Re-runs the item's recorded command on a schedule, as `/research update`
does. `<when>` is `daily`, `weekly`, `monthly` or any schedule such as
`every 2d`. The schedule is a scheduled job named `research-<name>`, so the Scheduled
dialog and `/scheduled` list, pause and run it like any other. It belongs to the open
project. When two projects have an item of the same name, only one of them can
schedule it; the other is told which folder has it. **Delete project** in the
project menu deletes the schedule with the project; the reports stay.

After each run the new report is compared with the previous one. When
findings changed, the summary is written to
`research/<name>/CHANGES-<date>.md` and an alert is shown: a status line, and
in the GUI a snackbar with **View changes**. With `--notify-always` the
summary and alert come after every run.

For a comparison (`--type compare`), changed values, alternatives added or removed
and a changed ranking order count as changes; a changed score or source support
alone does not.
For a tracker (`--type track`), the alert shows the counts of the new
newsletter and opens `UPDATE-<edition>.md`, and no `CHANGES-<date>.md` is
written. You are warned when a tracker's `--age` is shorter than the time
between runs, because the days in between are then not searched.

```text
/research schedule rust-async weekly
/research unschedule rust-async
```

Scheduling an item again replaces its schedule. Runs happen while the app or
`cdmn serve` is open, in the project that made the schedule. `cdmn serve` shows
no alert: `/scheduled log research-<name>` tells what the run found, and the
`CHANGES` file or newsletter is written as usual. In the GUI, the List row menu's **Schedule updates...** opens a form
with Daily / Weekly / Monthly and an "Only notify when something changes"
box; a scheduled row shows its next run under its status and offers
**Remove schedule**.

### 4.6C `/research ask <name> <question>`

Answers a question from the item's own captured web sources, without
searching again. The sources are split into passages, the passages that best
match the question (and the last two questions) are sent to the selected
model, and the model is told to answer only from them and cite them as `[#N]`,
the numbers the report uses. When the passages do not cover the question the
answer says so.

```text
/research ask rust-async which runtime had the highest throughput?
```

Every question and answer is appended to `research/<name>/ASK.jsonl`. A
citation to a source the answer was not given is flagged with a warning rather
than hidden. `POST /research/{name}/ask` with `{"question": "..."}` does the
same and returns the turn as JSON.

In the GUI, the research viewer has these tabs:

- **Comparison**, for a comparison only, and **Updates**, for a tracker only: see
  [Reading results in the GUI](#11-reading-results-in-the-gui).
- **Report**: the report.
- **Sources**: each captured source by number, title and host, and whether the
  report cites it; select one to read its captured text.
- **Ask**: the question thread. Citations are chips that open the source in the
  Sources tab, and **Research this further** continues the item with the
  question as its follow-up.
- **Table**: a table of what each source says about the columns you name.

### 4.6D Reviewing the plan (`--review-plan`)

With `--review-plan`, a run builds its search queries and stops before searching. The
**Review the research plan** dialog shows them one per line: edit, add or
remove lines, then press **Start research** to search exactly those queries,
or **Cancel run** to stop the run. From the prompt:

```text
/research plan approve rust-async
/research plan cancel rust-async
```

The command answers a run of the current project. Answer the plan of another
project in the dialog, or select a session of that project first. Plans are
shown one at a time, and a plan that has just appeared takes no click or key for
half a second.

A plan nobody answers within 5 minutes is searched as proposed. The 5 minutes
also run while a plan waits behind another one, so it can be searched before it
was shown. Only
single-pass runs are reviewed; `--depth deep`, `--iterations` and
supervisor runs plan each round themselves and do not pause. CLI, HTTP and
scheduled runs never pause.

### 4.6E Collections (`/research collection`, `--collection`, `--tag`)

A collection groups research items and gives every run created in it the
same starting point. It is stored as `research/_collections/<name>.json`:

- **Instructions** go in front of the brief of every run in the collection.
- **Pinned sources**: each URL is fetched as a seed source and each file path
  is read as a local source at the start of every run.
- **Defaults**: depth, tier, mode and format for runs that set none.

```text
/research collection create science Prefer peer-reviewed sources
/research collection show science
/research create crispr-2025 "crispr off-target effects" --collection science --tag biology
/research move older-item science
/research move older-item none
/research collection delete science
```

Deleting a collection leaves its items' `collection:` field in place, so
recreating it gathers them again. `--tag` takes one tag or several separated
by commas, and can be repeated.

In the GUI, the Research List has a drawer on the left: **All research** and
each collection with its item count. Choosing a collection filters the table
and shows **Edit collection**; **+ New collection** opens the same editor
(name, instructions, pinned sources as a list - each row has a remove
button and the last field pins another - and the four defaults). Tags show as
filter chips after **Show archived**, and the row menu has **Move to
collection...**. In a narrow window the collections are one line of chips above the
table, which scrolls sideways, with **Edit collection** beside the chosen one. A new run
takes `--collection` and `--tag`.

Over HTTP, `GET /research/_collections` lists collections,
`PUT /research/_collections/<name>` saves one (pinned files must be inside
the project), `POST /research/<item>/move` with `{"collection": "science"}`
(or `null`) moves an item, and `POST /research` takes `collection` and
`tags`.

### 4.6F Extraction tables (`/research extract`)

An extraction table has one row per captured web source and one column per
question. For each source the selected model gives each column a short value
and a quote copied from the source; the quote is looked for in the source
(case and spacing ignored), and a value whose quote is not found is kept but
marked unverified.

```text
/research extract trial-review --column "Sample size: How many people were studied?" --column "Dose"
/research extract trial-review --rerun
```

A column is `Name: instruction`; with no colon the name is the instruction.
`--rerun` extracts again with the saved columns, for example after
`/research update` captured new sources. Each extract writes:

- `TABLE.json` - the columns and the table, read by the GUI and `--rerun`;
- `TABLE-<date>.csv` - the values, one line per source;
- `TABLE-<date>.md` - a markdown table whose rows link `[#N]` to their
  sources, with `(unverified)` after an unverified value.

In the GUI, open the report and choose the **Table** tab. Each column is a
chip: click it to edit its name and instruction, **+ Column** adds one, and
**Suggest columns** offers the report's own section headings. **Extract
table** shows a progress bar while it runs. In the grid, a click on a heading
sorts by that column, a click on a source opens it in the Sources tab,
hovering a cell shows its quote, and an **unverified** badge marks a quote
not found in its source. **Export CSV** writes the table to
`research/<name>/export/TABLE-<date>.csv`, which helps when the table was
loaded from an earlier extract.

Over HTTP, `GET /research/<name>/table` returns `TABLE.json` (`?format=csv`
for the CSV) and `POST /research/<name>/table` with `{"columns": [...]}`
extracts with the default agent's model.

### 4.7 `/research cluster <name>`

Extract up to 20 core concepts from the captured sources of an existing
research item and write them to `research/<name>/CONCEPTS.md`. The command reads
every `web-*.md` and `local-*.md` source in the item's `sources/` directory,
builds a context-window-aware payload, and asks the active model for a structured
concept list. Sources are truncated individually if the combined payload exceeds
the model's context budget.

```text
/research cluster rust-async
```

The output is a markdown file with a `# Concepts` heading, followed by one
numbered section per concept (`## 1. Concept Name`, `## 2. Next Concept`, ...)
containing a short definition and key evidence bullets. Inline citations use
the same `[#N]` style as the report; each concept that cites captured
sources gains a `**WebSources:**` block listing those sources in the same
format as the `**Sources:**` lists under `## Findings` in the report:

```markdown
## 3. Semantic Scholarly Search

**Definition:** Retrieval that understands research questions rather than
exact keywords.

**Key Evidence:**
- hybrid retrieval across 200M+ papers ([#6])

**WebSources:**
- [6] Paperguide: AI Search — [https://example.com/...](https://example.com/...) (published 2025-05-26)
```

The companion is rewritten on every run and uses the same source indices as
the report. Concept headings are renumbered sequentially on write, even if
the model emits them out of order or unnumbered.

If the reply of the model is cut off, the command fails and does not write
`CONCEPTS.md`; one that exists stays. The part that came is kept in
`research/<name>/CONCEPTS.partial.md`, until a later run writes a complete list.

### 4.8 `/research search <query>`

Full-text search across every item's resolved report. Returns matching item names,
titles, and snippets. The search returns up to 25 results.

```text
/research search "vector database"
/research search async runtime tokio
```

### 4.9 `/research delete <name> --yes`

Permanently delete a research item and its `sources/` directory. The `--yes`
flag is required; without it the command prompts and refuses.

```text
/research delete rust-async --yes
```

### 4.10 `/research archive <name>`

Mark an item as `archived`. Archived items are hidden from default `list`
output but kept on disk. Use `/research list --all` to see archived items.

```text
/research archive rust-async
```

### 4.11 `/research continue <name> [message]`

Resume an in-progress item. Loads state and appends a follow-up sub-question
to the plan. The optional message is added to the plan as a new sub-question.
The saved state file is written back unchanged when there is no follow-up —
an item's `InProgress`/`Complete` status lives in the report's
frontmatter, not the state file.

```text
/research continue rust-async "Also cover tokio vs async-std comparison"
```

### 4.12 `/research deck <name>` - the diff deck

Turn two of an item's reports into a single slide deck that tells the *change
narrative*: what appeared, what was re-sourced, what changed, and what stayed
put between two runs. This is the answer to "I re-ran this research two months
later - what actually moved?"

```text
/research deck rust-async
cdmn research deck rust-async
```

The deck's structure - the cover, the element slides, the status tags, the
counts and the summary - is **deterministic and model-free**: it is a pure
function of the two input reports, so the same pair always yields byte-identical
output and the run works with no provider configured.

Two things on a slide are supplied by the LLM enrichment stage when a provider
and model are selected (they are the only part of a deck a model can influence,
and the run degrades to a deterministic equivalent without one):

1. **A paragraph under each finding.** The report writes every finding as a
   headline followed by `**Observation:**` and `**Analysis:**`; the deck
   condenses both into one paragraph and renders it under the headline. With no
   model wired in, the paragraph is the first sentence of the observation
   followed by the first sentence of the analysis, so a model-free deck still
   explains every finding. The `**Sources:**` list and the source-date note are
   never turned into prose.
2. **Which findings belong to each concept.** The report's `## Concepts` are
   written before its findings and do not name them, so the deck groups each
   finding under the concept it belongs to, at most three per concept. With no
   model, the grouping is a term-overlap score (a headline match counts double,
   and a finding must share at least two content terms with a concept to be
   grouped), so an unrelated finding is never filed under a concept.

#### Watching a deck run

A deck run narrates its stages, so a slow run is visible while it works rather
than only when it finishes. The GUI folds the reports into one in-place
`Research Progress` message for the run, and the status bar names the stage in
flight with its unit count:

```text
[research] Research Progress - `rust-async`
Command: /research deck

  [ok] select           - comparing 2026-02-14 to 2026-03-02
  [ok] read             - read 32 item(s) from the older and 35 from the newer report
  [ok] diff             - 3 element(s) in the diff
  [ok] destination      - writing to research/rust-async/DECK-2026-03-05.md
  >    enrich findings  - [7/22] Runtime enforcement beats paper approvals...
  o    group concepts    - no model selected; concept grouping uses the term-overlap ranking
```

- `>` is a stage in flight, `[ok]` a stage that finished, and `o` a stage that
  did not apply to this run (`no model selected`, `no presentation capability
  connected`) - so "not applicable" never looks like "still running".
- `enrich findings` reports one line per finding paragraph and `export` reports
  one line per presentation slide, each carrying `[completed/total]`; a run with
  no provider skips both enrichment stages and writes the deterministic deck.
- A refusal stops at the stage it failed in and reports no later stage, so you
  can see where a run gave up.
- The CLI prints the same stages on **stderr**, so the machine-readable JSON line
  on stdout stays a single parseable record for a piped consumer.

#### Which two reports

By default the deck covers the **two most recent dated reports** of the item:
`/research deck rust-async` compares the newest `RESEARCH-<date>.md` against the
one before it, rendering the older as the baseline and the newer as current.

To pick the pair yourself, name the date stamps:

```text
/research deck rust-async --from 2026-02-14 --to 2026-03-02
```

Each value is a `YYYY-MM-DD` stamp that must match a `RESEARCH-<stamp>.md` in
the item directory. Supplying only one pairs it with its **adjacent** dated
report - the next older for `--to`, the next newer for `--from`:

```text
/research deck rust-async --to 2026-03-02      # 2026-03-02 vs the report before it
/research deck rust-async --from 2026-02-14    # 2026-02-14 vs the report after it
```

An explicit pair must be ordered older-then-newer; `--from 2026-03-02 --to
2026-02-14` is refused rather than silently swapped, because a deck always
compares a baseline against a later report.

#### What a deck covers: the coverage window

The **coverage window** is the pair of report dates the deck was built from,
shown on the cover slide as `**Coverage:** <older-date> to <newer-date>`. It is
the one line that says which two runs you are looking at, so a deck found on
disk months later is self-describing.

An item created by an older codemason may still hold an undated `RESEARCH.md`. That
legacy file is treated as the **oldest report of the series** - usable as a
baseline, never as the current side - and its side of the cover window reads
`legacy`. An item whose *only* report is `RESEARCH.md` cannot produce a deck at
all, and the refusal says so specifically: it needs its first *dated* report,
not a second one.

#### Status tags

Every item on every slide carries exactly one tag from a closed set of four:

| Tag | Meaning |
| --- | --- |
| `NEW` | The item exists only in the newer report. A reworded finding headline counts as `NEW`, because a finding is identified by its headline (FR-009). |
| `ADDED` | The item exists only in the newer report **and** cites at least one source the older report did not cite. This is what distinguishes genuinely new *evidence* for a known point from a merely new *point*. |
| `UPDATE` | The item exists in both reports with changed condensed text - the same identity, drifted wording. |
| `OLD` | The item exists in both reports with unchanged condensed text. |

"Same item" is decided by section-scoped normalised identity: findings are
matched by their extracted headline, concepts by their declared name, and every
other element by its normalised text with citations, Markdown emphasis,
backticks and whitespace runs removed - so a cosmetically drifted item still
matches itself and reports `UPDATE` rather than `NEW` + a silent deletion.

#### Slides

The document is Markdown, separated into slides by `---` rules, in a fixed
order:

1. **Cover** - the title, the generation date, the coverage window, the research
   id, and a table counting element slides, change items, and unchanged `OLD`
   items.
2. **One slide per concept**, then **one slide per other changed element** in a
   fixed element precedence: Executive Summary, Concepts, Findings,
   Cross-References, References.

   A **concept** is the deck's key category: the report's `## Concepts` section
   names the corpus's themes, and the deck renders each concept as its own slide
   carrying the concept's definition with the findings that belong to it
   grouped beneath it. Each concept slide is its name, its status, its
   definition, then one entry per finding:

   ```markdown
   ## Human Oversight

   _`UPDATE`_

   Human oversight is the deliberate calibration of agent autonomy, with human
   approval reserved for high-impact actions.

   ### `ADDED` Runtime enforcement beats paper approvals in agent governance

   Paper approvals leave the gateway without context, so a policy document can
   approve an agent the audit trail cannot reconstruct. Enforcement in the
   request path generates audit evidence automatically at the moment of action.
   ```

   A concept that claimed no finding still gets its slide and says so with
   `_No finding maps to this concept._`. Every finding no concept claimed is
   rendered on the **Other Findings** slide, so each finding appears on the deck
   exactly once and none is lost to the grouping.

   The **other elements** (Executive Summary, Cross-References, References) each
   render every item of the element from both reports - the changed items *and*
   the unchanged `OLD` ones - as one condensed bullet labelled with its tag, so
   a slide is the complete picture of that element, not just its deltas:

   ```text
   ## Cross-References

   _NEW 1 - ADDED 0 - UPDATE 0 - OLD 1 - 2 item(s)_

   - `OLD` `crates/codemason-llm/src/retry.rs` - backoff policy
   - `NEW` `crates/codemason-agent/src/loop.rs` - turn driver
   ```

   Item order within a slide follows the newer report, with the unchanged items
   kept in place; the count line is `NEW n - ADDED n - UPDATE n - OLD n - n
   item(s)`.

   The report's `## Top 10 Implications` and `## Open Questions` are not deck
   elements: they are reader-facing narrative, and neither the slides nor the
   `--elements` filter names them.

3. **A `No changes` slide** instead of step 2, when the pair changed nothing at
   all. The deck is still written - an unchanged pair is a result, not an error.
4. **Summary** - the element-slide count, the per-status counts of every emitted
   item, and the names of the elements that produced a slide.

`--include-old` additionally emits a slide for an element that carries *only*
`OLD` items, which is otherwise omitted.

#### Output file naming

The deck is written to the item directory as **`DECK-<YYYY-MM-DD>.md`**, where
the date is the UTC day the deck was *generated* - not a date from either
contributing report. That is deliberate: regenerating a deck on a later day
writes a new file beside the earlier one instead of overwriting it, so a series
of decks can be kept just like a series of reports.

```text
research/
└── rust-async/
    ├── RESEARCH-2026-02-14.md
    ├── RESEARCH-2026-03-02.md
    ├── DECK-2026-03-05.md       # generated 2026-03-05
    └── sources/
```

Write somewhere else with `--out <path>`; missing parent directories are
created for you:

```text
/research deck rust-async --out docs/decks/rust-async-diff.md
```

Re-running on the same day targets the same `DECK-<today>.md`. Without
`--force` that is refused rather than overwritten, naming the existing path;
`--force` overwrites it. A same-day rerun under `--force` is byte-identical.

When a connected MCP server can create presentation files (for example
DeckCraft), the `export` stage also writes a `.pptx` copy of the deck beside the
markdown file, one slide per planned slide. The export is best-effort: the
markdown deck is already on disk, and an absent or failing server is reported
(`no presentation capability connected`) rather than failing the run.

#### Narrowing and flags

Restrict the deck to specific elements with `--elements`, a comma-separated list
of element names:

```text
/research deck rust-async --elements findings,references
```

Names are matched case-insensitively and accept either the slide label or the
report heading, so `"cross references"`, `"Cross-References"` and
`"In-Project Cross-References"` all name the same element. An unknown name is
refused with the offending value and the accepted list. The filter runs *before*
rendering, so a narrowed deck's cover and summary counts describe only what it
actually wrote.

| Flag | Effect |
| --- | --- |
| `--from <YYYY-MM-DD>` | Older (baseline) report. Alone, pairs with the next newer report. |
| `--to <YYYY-MM-DD>` | Newer (current) report. Alone, pairs with the next older report. |
| `--elements <list>` | Comma-separated element names to include. |
| `--include-old` | Also emit slides for elements that changed nothing. |
| `--out <path>` | Write here instead of `DECK-<YYYY-MM-DD>.md`. Parent dirs created. |
| `--force` | Overwrite an existing deck file. |

#### Refusals are non-destructive

Every refusal exits before writing: two reports are read and parsed, the deck
is rendered, *then* the destination is resolved. So a run that fails at any
point leaves the item directory byte-identical - including any deck file already
there. The refusals are:

- the item does not exist (no directory or file is created);
- the item holds fewer than two reports;
- the item holds only the legacy `RESEARCH.md`;
- a `--from` / `--to` value is not a real `YYYY-MM-DD` date, or names no
  existing report - the message lists the report dates that do exist;
- the pair is inverted (`--from` newer than `--to`);
- `--elements` names an unknown element;
- a selected report cannot be read, is not valid UTF-8, or contains no
  recognised top-level section - the message names the path and the reason,
  and `--force` does not bypass it;
- the target deck file exists and `--force` was not supplied.

#### CLI and event output

The CLI prints one machine-readable event line and one human summary:

```text
$ cdmn research deck rust-async
codemason-research: {"kind":"deck","payload":{...}}
wrote `research/rust-async/DECK-2026-03-05.md` for `rust-async` (2026-02-14 to 2026-03-02): NEW 2, ADDED 0, UPDATE 0, OLD 3 - 2 change(s) across 1 element slide(s)
```

The payload's counts are the written deck's own, so the line can never disagree
with the file on disk. A run that found no changes says `no changes detected
between the two reports` rather than reporting a row of zeroes.

---

## 4A. Web-phase deadline

`/research create` caps the web-gathering phase: at 180 seconds for a standard
report, and at the time in the tables of [section 6](#6-depth-and-iterations) for
the other depths and types. Use `--web-time N` (or `--web-phase-timeout-secs N`) to change the
deadline; set `--web-time 0` to disable it.

The deadline is a hard limit on the run's whole web phase. It starts when the
run's first web pass starts and is shared by every web pass of the run: the
main gather, every `--iterations`/`--depth deep` round, every supervisor or
competitive researcher, and gap-fill. When it elapses, no new search or fetch
starts, fetches still in flight are dropped, and the run continues to
analysis/synthesis with the sources captured so far. Each fetch is also
capped on its own by `--fetch-timeout-secs` (default 30 s).

The run's card shows a live countdown while the web phase is active, and a single quantified notice is added to the research progress message
when the deadline is reached, for example:

```text
**Web phase deadline reached** — 7 source(s) captured before timeout; proceeding to synthesis
```

---

## 5. Tiers: light, full, dissertation

The `--tier` flag selects how much adversarial quality assurance runs after
gathering. The default is `full`.

| Tier | Pipeline steps | Best for | Min sources (vault skip) |
|------|------------------|----------|------------------------:|
| `light` | decompose, width sweep, evidence digest, triple draft, synthesize, cite check, polish | Quick orientation, fast answers | 3 |
| `full` | All 16 Hyperresearch steps (see section 12) | Thorough reports, decision documents | 8 |
| `dissertation` | `full` plus chapter partitioning (`--chapter-count`, default 5, max 12) and a search pass per chapter | Long-form deliverables | 15 |

### When to use each tier

- **`light`** — when you need a quick answer and do not need contradiction
  analysis or deep evidence auditing. Runs in seconds to a minute.
- **`full`** (default) — when you need a thorough, decision-quality report
  with contradiction detection, evidence ranking, and citation verification.
  Runs in minutes.
- **`dissertation`** — when you need broad coverage for a long-form
  deliverable. The run partitions the topic into `--chapter-count N`
  chapters (default 5, max 12), searches each chapter's queries after the
  main gather, and then runs the full pipeline once over the combined corpus.
  The report is one document; it is not split into chapters.

```text
/research create quick "What is WebAssembly" --tier light
/research create decision "Rust vs Go for microservices" --tier full
/research create survey "History of functional programming" --tier dissertation
```

---

## 6. Depth and iterations

`--depth` says how much a run searches and reads. It works for all three types.
The default is `standard`. The Create dialog shows what a run can use.

**Report**

| | `shallow` | `standard` | `deep` |
|---|---|---|---|
| Search queries | up to 5 | up to 20 | up to 5 rounds of follow-up questions |
| Pages | up to 3 a query | every relevant one | every relevant one |
| Web time | 1 min | 3 min | 10 min |
| Tier | `light` | `full` | `full` |
| Findings | up to 8 | up to 20 | up to 20 |

**Comparison**

| | `shallow` | `standard` | `deep` |
|---|---|---|---|
| Alternatives, when you give no number | 3 | 5 | 8 |
| Properties | up to 5 | up to 8 | up to 12 |
| Searches to find alternatives | 2 | 3 | 5 |
| Searches per alternative | 2 | 3 | 4 |
| Pages per search | 2 | 2 | 3 |
| Extra rounds for empty cells | 0 | 1 | 2 |
| Web time | 2 min | 5 min | 15 min |

**Tracker**

| | `shallow` | `standard` | `deep` |
|---|---|---|---|
| Search queries | 5 | 12 | 20 |
| Pages per search | 3 | 3 | 4 |
| New items in one run | up to 15 | up to 30 | up to 60 |
| Earlier items looked up again | up to 10 | up to 20 | up to 40 |
| How one is looked up | its page | and 1 search | and 2 searches |
| Web time | 1.5 min | 4 min | 12 min |

A typed option such as `--web-time` comes before `research.limits` in
`codemason.json`, and that comes before these tables. `research.max_queries` and
`research.max_findings` are for reports only; a shallow report takes the smaller of
the setting and the table. The report table is for the default `--mode tiered`.

Reports made before these tables existed keep their recorded command, with two
differences when you update them: a recorded `--depth shallow` does a smaller run,
and a recorded `--depth deep` without a time limit of its own may search for 10
minutes, not 3.

`--max-search-calls N` puts a hard cap on all web searches of a run. When it is
reached, the run goes on with the pages it has.

### Iteration override

`--iterations N` overrides the default iteration count. When set (or when
`--depth deep` is used), the iterative research engine activates and runs a
planner/critic loop:

1. The **planner** decomposes the topic into sub-questions (using the
   heuristic planner by default, or the LLM planner when available).
2. Each iteration gathers sources for pending sub-questions concurrently
   (up to `max_concurrency`).
3. The **critic** evaluates the gathered evidence, scores quality, and
   identifies evidence gaps.
4. Gaps generate follow-up queries for the next iteration.
5. An **adaptive stopper** decides whether to continue: it stops when the
   critic score is high enough, all sub-questions are answered, or the
   maximum iteration count is reached.
6. If no progress is made (no new sources, no answered questions) and
   `force_deeper` is not set, the loop stops early.

### Local source budgets

The depth also controls how many local files are captured:

| Depth | Max local sources |
|-------|------------------:|
| `shallow` | 5 |
| `standard` | 10 |
| `deep` | 20 |

```text
/research create fast "Quick overview of REST APIs" --depth shallow
/research create balanced "REST vs GraphQL vs gRPC" --depth standard
/research create thorough "Comprehensive guide to API design" --depth deep --iterations 8
```

---

## 7. Output formats

`--format` changes the skeleton and final layout of the report.

| Format | Layout |
|--------|--------|
| `report` (default) | Topic, Search Queries, Executive Summary, Top 10 Implications, Open Questions, Findings, Findings Relationship Diagram, Cross-References, References Index |
| `executive-summary` | One-page summary of the same content |
| `comparison-table` | Topic, Research Brief, Executive Summary, Comparison Criteria, Comparison Table, Entity Profiles, Findings, References Index |
| `source-bibliography` | Bibliography of all captured sources |
| `imrad` | Scientific/technical report: Abstract, Introduction, Methods, Results, Discussion, References Index |
| `newsletter` | Reader-facing subset only: Topic, Executive Summary, Top 10 Implications, Open Questions, Concepts, Findings, Findings Relationship Diagram |

The format is recorded in the item frontmatter and can be reopened later
with `/research open`.

### CORPA companion

Quality-assurance renders (Contradiction Graph, Loci Analysis, Depth
Investigation, Cross-Locus Reconcile, Source Tensions, Synthesis Audit,
Corpus Critic) are written to `research/<name>/CORPA-<YYYY-MM-DD>.md` rather
than inline in the report. The companion file is created with the skeleton and
rewritten on every full write; its `## Sources Reference` section repeats the
References Index table so `[#N]` indices resolve in either document. Pages that
their sites do not allow are listed there too, see
[Site rules](#13a-site-rules-robotstxt-and-agentstxt).

### Format aliases

The parser accepts several aliases for each format:

| Format | Accepted values |
|--------|-----------------|
| `report` | `report`, `default` |
| `executive-summary` | `executive-summary`, `executive_summary`, `summary` |
| `comparison-table` | `comparison-table`, `comparison_table`, `comparison` |
| `source-bibliography` | `source-bibliography`, `source_bibliography`, `bibliography` |
| `imrad` | `imrad`, `im-rad`, `scientific` |
| `newsletter` | `newsletter` (no aliases) |

### When to use each format

- **`report`** — general-purpose research report with findings and
  implications. The default for most use cases.
- **`executive-summary`** — when you need a one-page brief for
  decision-makers.
- **`comparison-table`** — when evaluating options (tools, frameworks,
  approaches) side by side.
- **`source-bibliography`** — when you need a clean bibliography of all
  sources without narrative findings.
- **`imrad`** — for scientific or technical reports following the
  Introduction/Methods/Results/Discussion structure.
- **`newsletter`** — when the artifact is meant to be read rather than
  audited: a lead paragraph, the ten ranked implications, the open questions,
  the concepts and the findings, with the corpus scoreboard, research brief,
  search-query/engine blocks, data-quality sections, cross-references and
  references index all omitted.

```text
/research create exec-brief "Q4 security posture" --format executive-summary --tier light
/research create tool-comparison "PostgreSQL vs MySQL vs SQLite" --format comparison-table
/research create bib "Sources on transformer architectures" --format source-bibliography
/research create sci-report "Reproducing GPT-3 results" --format imrad --tier full
/research create briefing "AI economics in late 2026" --format newsletter --tier light
```

---

## 8. Seed sources and local context

### 8.1 Seed a research from a URL

```text
/research create from-url --from-url https://example.com/article
```

The page is fetched first; its extracted body is used to derive the topic,
then normal web search runs on that topic. The fetched page is also captured
as the first primary web source. `--from-url` can be repeated for multiple
seed pages:

```text
/research create multi-seed --from-url https://blog.example.com/post1 --from-url https://blog.example.com/post2
```

When a topic is also supplied, both the topic and the fetched page content
are used. When no topic is supplied, the topic is derived from the cleaned
page body (via readability extraction), falling back to the page title, then
the URL.

A seed page that its site's `robots.txt` or `agents.txt` does not allow is left
out, as is one of a site where such a file could not be read, and the report
says so. The run ends only when nothing else gives it a topic.

### 8.2 Seed from a local file

```text
/research create from-doc --from-file docs/design.md --use-local
```

The file body is extracted as the primary `Other` source and used to derive
the topic. Supported file formats:

- PDF (`.pdf`)
- Plain text (`.txt`)
- Markdown (`.md`)

When no topic is supplied, a concise topic is derived from the extracted
text. The normal web-search phase still runs using the derived topic.

```text
/research create from-pdf --from-file papers/attention-is-all-you-need.pdf --format imrad --tier full
/research create from-doc --from-file docs/design.md --use-specs
```

### 8.3 Include project files and specs

```text
/research create rust-async "Rust async patterns" --use-local --use-specs
```

- `--use-local` enables scanning the project root and any `--sources-dir`
  for files matching the topic keywords. Files are scored by keyword
  overlap and the top results are captured with excerpts.
- `--use-specs` cross-references prior specifications under `specs/<id>/`.
  Each spec's SPEC.md is scanned for relevance and captured as a spec
  source.

### 8.4 Extra sources directory

```text
/research create with-extras "Project architecture" --use-local --sources-dir docs/architecture
```

`--sources-dir <path>` adds an additional directory to the local scan. Files
in this directory are scored alongside project-root files.

---

## 9. Tuning gathering behavior

These flags control the performance and resilience of the gathering phases.

| Flag | Default | What it does |
|------|---------|--------------|
| `--fetch-concurrently N` | 10 | Number of candidate pages fetched in parallel during web gathering. `0` is clamped to `1`. |
| `--local-concurrently N` | 8 | Parallel local-file scoring tasks. `0` is clamped to `1`. |
| `--fetch-timeout-secs N` | 30 | Per-page fetch timeout. Pages exceeding this are treated as fetch failures. |
| `--web-time N` | 180; other depths and types see [section 6](#6-depth-and-iterations) | Hard wall-clock limit on the run's whole web phase (alias of `--web-phase-timeout-secs`), shared by every web pass, iteration and researcher. When it passes, no new search or fetch starts, fetches in flight are dropped, and the run continues to analysis/synthesis with the sources captured so far. `0` disables the deadline. |
| `--local-phase-timeout-secs N` | none | Wall-clock timeout for the entire local phase. Aborts if exceeded. |
| `--search-max-retries N` | 2 | Retries per failed sub-query. `0` disables retries. |
| `--search-retry-base-delay-ms N` | 200 | First retry delay in ms, doubled each retry (200, 400, 800...). |
| `--max-search-calls N` | none | Hard, run-scoped cap on total web-search calls, shared via `Arc` across every supervisor/competitive researcher and gather pass. A run-scoped query cache memoises identical sub-queries so parallel researchers reuse cached hits instead of re-issuing paid calls. |
| `--max-web-results N` | shallow 6 / standard 9 / deep 15 | Pages a search with `--mode competitive`, and pages for a follow-up pass of the other reports: as given for a chapter, and at least 3 and at most 10 to fill gaps. It does not limit the main search of those reports; see [section 6](#6-depth-and-iterations). A comparison or tracker does not use it. |
| `--max-queries N` | `research.max_queries` (20) | Cap on the number of search queries the topic-decomposition step may produce. The cap bounds the model request, the heuristic fallback, and the queries the gatherer actually searches. `0` means unbounded (still subject to the decomposer's hard upper bound of 20). |
| `--max-concepts N` | `research.max_concepts` (5) | Output cap on the `## Concepts` list. Entries are ordered most-relevant-first before truncation. `0` means unbounded. |
| `--max-findings N` | `research.max_findings` (20) | Output cap on the `## Findings` list. Entries are ordered most-relevant-first before truncation. `0` means unbounded. |
| `--use-low-relevance` | off | Keep sources that would normally be filtered out as low-relevance. The pre-fetch filter matches query terms morphologically (plurals, gerunds, and derived forms such as "agentic" matching "agent" or "loops" matching "loop") and retains hits scoring Medium (35%+ term overlap) or better. |
| `--papers` | off | Include academically-classified backends (OpenAlex) in the search sweep. Scholarly engines are excluded by default, so this flag opts them back in for academic topics. |
| `--oa-enable` | `research.open_access_recovery` (off) | Force open-access recovery on for this run, overriding `codemason.json`. |
| `--no-oa` | `research.open_access_recovery` (off) | Force open-access recovery off for this run, overriding `codemason.json`. |
| `--url-cloak` | off | Emit web source URLs as defanged plain text (`hxxps://host[.]tld/...` in a code span) in the `Sources` bullets and the `References Index` table, so automated URL scanners do not flag the document. Non-URL rows are unchanged. |
| `--ignore-site-rules` | off | Do not read or apply the `robots.txt` and `agents.txt` of sites. See [Site rules](#13a-site-rules-robotstxt-and-agentstxt) |
| `--age <span>` | off | Reject web sources published longer ago than the span (`30d`, `6m`, `2y`); a source with no publication date is rejected too. The window's start date (`today - span`, rendered as an ISO `YYYY-MM-DD`) is appended to every decomposed search query, so the engines steer towards material inside the window rather than the run discarding an all-old result set after fetching it. |

GitHub `blob/` file-view URLs (`github.com/owner/repo/blob/...`) are
rewritten to `raw.githubusercontent.com` before fetching and non-HTML
content bypasses the readability gate, so GitHub file URLs no longer fail
gathering with a readability error.

### Performance tuning examples

For a slow network, reduce concurrency and increase timeouts (including the
180-second web phase deadline):

```text
/research create slow-net "Distributed systems" --fetch-concurrently 4 --fetch-timeout-secs 60 --web-time 600
```

For a fast network with many expected results, increase concurrency:

```text
/research create fast-net "Rust ecosystem 2024" --fetch-concurrently 20
```

To prevent a slow local filesystem scan from blocking, set a local phase
timeout:

```text
/research create big-project "Codebase architecture" --use-local --local-phase-timeout-secs 120 --local-concurrently 4
```

To make search more resilient against transient failures:

```text
/research create resilient "Edge computing platforms" --search-max-retries 5 --search-retry-base-delay-ms 500
```

---

## 10. The Hyperresearch pipeline in `full` tier

The `full` (and `dissertation`) tiers run an adversarial, deterministic
quality pipeline after gathering. The pipeline has 16 steps, each of which
produces observable progress events:

1. **Decompose** — break the topic into sub-queries using the planner.
2. **Width sweep** — parallel web search across all sub-queries.
3. **Contradiction graph** — detect opposing source claims on the same
   dimension and rank them by strength. The graph uses polarity dimensions
   (e.g. positive vs negative sentiment) to identify pairs of sources that
   make contradictory claims. Each contradiction is scored: base 30 + 20
   per overlapping dimension, capped at 100.
4. **Loci analysis** — find recurring research dimensions (loci) across the
   corpus. Each locus represents a key claim or dimension that multiple
   sources address.
5. **Depth investigation** — classify each locus as `surface`, `moderate`,
   or `deep` based on how many sources address it.
6. **Cross-locus reconcile** — surface dimensions that share common sources,
   identifying where evidence overlaps and where it diverges.
7. **Source tensions** — list contradictions, shallow evidence, and isolated
   sources that lack corroboration.
8. **Corpus critic** — audit evidence quality and coverage. Identifies
   sub-questions with no sources, weak evidence, and coverage gaps.
9. **Evidence digest** — rank claims from strongest to weakest support,
   marking contested ones. Strong claims have multiple independent sources;
   weak claims rely on a single source or face contradictions.
10. **Triple draft** — produce three deterministic candidate summaries:
    - **Consensus** — the majority view across sources.
    - **Skeptical** — a cautious view that flags contested claims.
    - **Gap-aware** — highlights what the evidence does not cover.
11. **Synthesize** — combine the triple drafts into a final narrative draft,
    weighted by evidence strength and critic scores.
12. **Critics** — four internal critic subagents score the draft on:
    - **Coverage** — are all sub-questions addressed?
    - **Logic** — do findings follow from evidence?
    - **Evidence** — are claims properly supported?
    - **Readability** — is the draft clear and well-structured?
13. **Gap-fill fetch** — issue targeted follow-up queries for evidence gaps
    identified by the corpus critic. New sources are fetched and added to
    the corpus.
14. **Patcher** — apply deterministic surgical revisions to the draft based
    on audit and critic output. Fixes citation mismatches, clarifies
    contested claims, and strengthens weak evidence.
15. **Cite check** — verify that every `[#N]` citation marker in the draft
    points to a gathered source. A failure blocks report shipment and
    emits a `CITATION_VERIFICATION_FAILED` diagnostic.
16. **Polish** — clean whitespace and control characters, finalise
    formatting, and score the final draft.

The `dissertation` tier adds a **ChapterPartition** step before all others.
It splits the topic into `--chapter-count N` chapters (default 5, max 12):
on its clauses (`;`, `,`, ` and `, ...) when the topic has enough of them,
otherwise into standard dimensions (overview, methods, findings, ...). Each
chapter's queries are searched after the main gather, inside the run's web
deadline, and the new pages join the corpus the remaining steps analyse.

Each step appears in the report when it produced results. Steps that
produce no output (e.g. no contradictions found) are omitted from the final
report. The run manifest tracks every step's lifecycle (pending, in-progress,
completed, skipped, failed) and is persisted for resumability.

---

## 11. Reading results in the GUI

`/research open <name>` opens the markdown viewer overlay.

| Key / mouse | Action |
|-------------|--------|
| `Up` / `Down` | Scroll one line |
| `PageUp` / `PageDown` | Scroll one page |
| `Ctrl+PageUp` / `Ctrl+PageDown` | Jump to start / end |
| `Mouse wheel` | Scroll inside the overlay when the cursor is over it |
| `Click outside` or `Esc` | Close the overlay |

The viewer renders headings, lists, code blocks, tables, and inline
formatting. Tables (including the references index) are preserved as rows.

### A comparison

A comparison opens on its **Comparison** tab. It says which alternative scores highest,
or that some are tied, or that there is no recommendation, and why. Below that:

- The ranking, with the score, the coverage (how much of what counts has a score) and the
  source support of each alternative.
- **Importance**: stars for each property. Change them to see another order. Nothing is
  saved and no model is asked; **Reset importance** goes back to the saved ones. The
  reasons were written for the saved importance, and the tab says so.
- The grid: properties down, alternatives across. Choose a value to see each page it is
  from, with the quote. `!` means that pages give values that do not fit each other, and
  all of them are shown. The same value in other words is no conflict. An empty cell says `Not found`.

With the keyboard, `Tab` goes to the stars and to the grid. In the grid the arrows, `Home`
and `End` move, and `Enter` or `Space` chooses.

### A tracker

A tracker opens on its **Updates** tab: the newsletters on the left, newest first, and the
chosen one beside them. The first run writes the current list and no newsletter, so the
tab leads to the **Report** tab, which always has the current list.

A link in these documents opens a web page in your browser, or an earlier report of the
same item in the viewer. Any other link is not opened, and the viewer says so.

---

## 12. Following live progress

When a research session runs, the GUI shows progress in two places:

1. **The run's own card**, in the transcript of the session that started it.
   Reports, comparisons and trackers have the card described under
   "The card of a report, comparison or tracker" below. A `cluster` or `deck`
   run, and a run that was refused before it started, has this older one: a
   `/research create`, `update`, `continue`, `cluster` or `deck` run draws a
   Material card where it was asked for: a headline naming the run with a marker
   that turns while it works and a `Complete` / `Failed` badge once it stops, the
   topic, a rail of the phases it has reported (one node per phase, so ten
   synthesis steps are one node), one line saying what it last did, the
   fetched / failed / excluded counts with the zeros left out, the web phase's
   window as a progress bar, and a `28 steps` row that opens the full log. That
   log is the per-phase record (setup, web, local, specs, synthesize, assemble,
   finalize) and audit results, and it is where the web phase's per-engine
   width-sweep table lands (separated from the surrounding lines by a blank
   line), showing for each backend search engine how many candidates were
   `considered`, `captured`, and `excluded`, plus a breakdown of the
   exclusion reasons: `papers` (scholarly-engine blocks - clear with `--papers`),
   `relev` (low title/snippet or post-fetch
   relevance), `short` (content below the minimum extractable length), and
   `fetch` (page fetch failures/timeouts). The `fetch` column is broken down
   further into the cause of each failed fetch: `t/o` (per-fetch timeout),
   `net` (transport/network error), `blk` (blocked before the request by the
   SSRF guard), `http` (server error status), `wall`
   (paywall/auth wall), `js` (JavaScript-rendered shell), `extr` (content
   retrieved but extraction failed), `rule` (not requested, because the
   site's `robots.txt` or `agents.txt` does not allow it), and `norule` (not requested,
   because one of these files could not be read). The last two columns are there
   only when a page was left out for that reason. Every per-engine row and the
   `totals` row carry the reason columns and the fetch-failure columns; the
   totals reasons sum back to the reported `excluded` count, and the totals
   fetch-failure counts sum back to the totals `fetch` count.
2. **Log panel** — every progress event is logged at `Info` level.

The window's status line (the ribbon's top right, beside the tabs) is **not** a
progress surface for a run: the card is where a run reports, so a run taking
minutes no longer owns the line everything else shares. Only a command that
never started a run - `/research list`, `/research help`, or a refusal for an
invalid or already-running name - leaves a line there, because a refusal has no
card to land on. The one status-bar element a run still owns is its
`Research: ...` chip, which exists for a reader who has scrolled away from the
card; a click on it goes there.

Research runs in the background; you can continue typing or start other
work while it gathers.

### The card of a report, comparison or tracker

```text
(o) Comparison: small-suvs-uk                          Standard  [Stop]
compare the top 5 small SUVs on the market in the UK
(v) Understand - (v) Find alternatives - (v) Your check - (o) Research - ...
Step 4 of 7: researching 5 alternatives                          3m 12s
  Ford Puma      done        6 pages   [########] 8 of 8
  Nissan Juke    reading     4 pages   [#####   ] 5 of 8
  Seat Arona     failed, the web could not be searched
  MG ZS          waiting
38 pages read - 2 pages failed - 3 not allowed by the site - 1 conflict
Now: reading cars.example
> 41 log lines
```

- The bars and counts show finished work: values found, items checked. The card
  gives no percentage and does not guess when the run ends.
- A row that fails says why, and the rest of the run goes on.
- Under these lines the card says why some were skipped (`Skipped Your check: the saved
  list is used`), and what the run does not do as asked, such as the alternatives that
  a list was too long for.
- When nothing was reported for 20 seconds, the last line says what the run
  waits for: `Waiting for the model: scoring Boot space (34 s)`. When it does
  not wait for the model it says for how long there was nothing new.
- While the list of a comparison or tracker waits to be checked, the card has
  **Review list** and the time that is left. When the run has a question, the
  card says that it waits for your answer.
- In a narrow window the step names take two lines; with even less room only the
  name of the step under way is shown.

| When it has finished | Summary | Buttons |
|---|---|---|
| Report | 20 findings from 145 sources | Open report, Build deck, Open folder |
| Comparison | Best: Ford Puma, 8.1 of 10. Next: Kia Niro, 7.8 | Open comparison, Open folder |
| Tracker | 4 added, 2 changed, 1 removed, 3 not confirmed | Open newsletter, Schedule, Open folder |

A report without findings to count says `Report from 145 sources`. A comparison
whose best alternatives have the same score names them all, and one that found too
little says that it has no recommendation.

The first run of a tracker writes no newsletter, so its card has **Open report**.
A stopped card reads **Stopped** and names the step it stopped at. For a comparison
or tracker it also gives the command that runs it again. A failed card
gives the reason, with **Retry**, which runs the same command again, and **Copy
error**. When the failed run had made its item, Retry runs that item again and
deletes nothing; a comparison starts from the list that was agreed. If the run was
refused because the name was taken, Retry is refused too. Only a report has
**Continue**.

The buttons that open something use the folder that the run wrote to, also when the
window has moved to another project. **Build deck**, **Retry**, **Continue** and
**Schedule** start work in the window's project, so they are refused there: open the
project of the run first. The viewer works the same way: it shows the item's own report,
sources, questions and table, and refuses **Build deck**, **Update**, **Export**, a new
question and a new table for an item of another project.

The status bar shows the same step, `Research: 4 of 7`, with the number of runs
when there are several. A run that waits for you comes first, `Research: waiting
for your check`, and a click opens the list.

### Web-phase deadline countdown and timeout notice

When a report enters its web-gathering phase, its card shows a live countdown,
for example `Web search stops in 45 s at the latest`. The countdown is computed from a stored wall-clock deadline at
render time, so it stays accurate even if the event loop skips redraws or
receives a burst of events (FR-010, FR-013). It updates at least once per second
while the Search step runs and is removed as soon as that step ends (FR-011).

When the configured `--web-time` deadline elapses, the run continues with the
sources already captured. A single, quantified notice is added to the research
progress message, for example:

```text
**Web phase deadline reached** — 7 source(s) captured before timeout; proceeding to synthesis
```

This notice is rendered at most once per run (FR-012). The underlying
`PhaseTimedOut` diagnostic is also emitted exactly once per gather phase,
carrying the effective deadline and the final captured count (FR-004).

Set `--web-time 0` to disable the deadline and allow the web phase to run to
natural completion (FR-007).

### Progress events

The session emits structured events that the GUI renders:

- **Phase** — phase transitions (setup, web, local, specs, synthesize,
  assemble, finalize).
- **QueriesDecomposed** — the sub-queries generated by the planner.
- **WebCaptured** — each web source captured (URL, title, search engine,
  body preview, language, media type, OA recovery info). The GUI folds
  these into the per-engine capture summary table; the log panel keeps a
  one-line-per-URL record.
- **WebPageRefused** — a page that was not requested because its site does not
  allow it or the site's rules could not be read, with the file.
- **Recipe** — the steps, rows, totals and settled list of the run, which the card
  shows.
- **FromUrlBodyPreview** — preview of a `--from-url` seed page body.
- **FromFileBodyPreview** — preview of a `--from-file` seed document body.
- **LocalCaptured** — each local file captured (path, relevance score).
- **SpecCaptured** — each spec captured (spec ID).
- **IterationCompleted** — iteration number and critic score.
- **CriticResult** — critic quality score and identified evidence gaps.
- **VerificationResult** — citation verification pass/fail and issues.
- **FollowUpQueries** — gap-driven follow-up queries for the next
  iteration.

---

## 13. Web search engines

By default, research uses `mf_search`, which queries OpenAlex and
Wikipedia in parallel. Optional API-backed engines can be
added in `codemason.json`:

```json
{
    "langsearch_api_key": "...",
    "tavily_api_key": "...",
    "perplexity_api_key": "...",
    "exa_api_key": "...",
    "serper_api_key": "...",
    "openalex_email": "you@example.com"
}
```

Use the GUI diagnostics to check availability:

```text
/websearch show   # enabled / in-use / failed per engine
/websearch test   # live probe each configured engine
```

The `--papers` flag includes academically-classified backends (OpenAlex) in the
search sweep. Because scholarly engines are excluded by default, this flag opts
them back in for academic topics where scholarly results help. Non-academic
engines (Wikipedia and any configured web engines) always run. Set
`research.exclude_academic_engines: true` in `codemason.json` to make the
exclusion explicit; a per-run `--papers` overrides it, and the flag wins when
both are present.

### Engine exclusion

Under the hood the scholarly-engine default and
`research.exclude_academic_engines` map onto the
`mf_search` `exclude_engines` parameter (an array of engine names) and the
research `WebSearchTool` exclusion argument. Exclusions are applied to the
orchestrator *before* any request is dispatched, so excluded engines are never
queried. Names that do not match a registered engine are ignored. When the
exclusion list names every configured engine, `mf_search` returns an explicit
"all engines excluded" result (with `excluded_engines` in the metadata) rather
than a silent zero-result success.

### Merge diversity

When two or more engines return results, the consensus merge caps any
single engine at half of the merged slots per sub-query. An engine that
returns a large scored block (e.g. OpenAlex) cannot crowd the other
engines out of the gathered source list; slots the other engines cannot
fill are handed back to the dominant engine's next-best results. With only
one contributing engine the merge keeps its full budget.

### Fetch budget

A report of the depths `standard` and `deep` runs its width sweep **uncapped**: every unique candidate URL
that passes the relevance pre-filter is fetched, and every sub-query
search asks the engines for their maximum result page (e.g. OpenAlex
returns up to 75 results per query). Volume is bounded by the per-fetch
timeout (`--fetch-timeout-secs`) and the fetch concurrency
(`--fetch-concurrently`), not by a hard cap — a separate cap would only
discard candidates the search already paid for. `capped` in the
width-sweep summary is therefore 0 on these runs.

A `shallow` report asks each sub-query search for at most 3 pages.

Competitive (comparison) runs (`--mode competitive`) cap the volume:
each sub-query search asks for at most the web budget
(`--max-web-results`, or the depth-derived budget when unset) hits, and
the fetch budget is that cap multiplied by the number of sub-queries;
anything beyond it is reported as `capped` in the width-sweep summary.
This keeps one comparison from issuing engine-max searches per entity.

The relevance pre-filter also rescues on-topic results whose titles match
two or more query terms even when the overall term ratio falls below the
Medium floor — verbose decomposed sub-queries ("how to write goals and
configure AI agent loops") otherwise reject good hits like "Designing
agentic loops" purely because the query has many terms.

### Keyless backends

These backends require no API keys and run by default:

- **OpenAlex** — scholarly works catalog (set `openalex_email` for the
  polite pool)
- **Wikipedia** — English Wikipedia encyclopedia summaries

### API-backed backends

These require API keys configured in `codemason.json`:

- **LangSearch** — `langsearch_api_key`
- **Tavily** — `tavily_api_key`
- **Perplexity** — `perplexity_api_key`
- **Exa** — `exa_api_key`
- **Serper** — `serper_api_key` (or the `SERPER_API_KEY` environment
  variable)

---

## 13A. Site rules (robots.txt and agents.txt)

Before a run reads a page of a site, it reads the site's rules and keeps to them.
This holds for reports, comparisons and trackers, at every depth. It covers every request for a page: search results,
`--from-url` pages, a tracker's own pages, the request for a page's date,
open-access copies, and each address that a redirect leads to.

| File | What is read from it |
|------|----------------------|
| `/robots.txt` | `Allow` and `Disallow` for `codemason`, or for `*` when no group names it, and `Crawl-delay` |
| `Content-Usage` lines in `robots.txt` | `ai-use=n`: the page is not read. A page you name with `--from-url` is exempt from this one rule. `train-ai` and `search` do not apply |
| `/.well-known/agents.txt`, else `/agents.txt` | `Allow` and `Disallow`. It can only close more pages, never open one that `robots.txt` closes |

- No site has to have these files. A missing file (404, 410, or a web page in its
  place) restricts nothing, and neither does one that holds no rule codemason
  understands.
- Any other failure to read one of them (such as 401, 403, 429, a server error, no
  answer or too many redirects) skips the site: none of its pages is read in that
  run, and the file is not asked for again.
- A `Crawl-delay` of up to 10 seconds is kept between two pages of the site. With
  a longer one, the run reads one page of the site.
- The files are read once a site and run. The time counts as web time.
- Search engines and the open-access lookup services are not pages of a site, so
  these rules do not cover them.

The card counts the pages "not allowed by the site" and, apart from them, those
"not read, their sites' rules could not be checked". `CORPA-<date>.md` lists each with the file. A
page you named with `--from-url` is named in the report as well. In a tracker,
an item whose page was not read for either reason is "not confirmed", never
"removed".

**Turning the rules off.** Tick **Ignore sites' robots.txt and agents.txt** under
**Options** in **Research > Create**, or pass `--ignore-site-rules`. The run then
neither asks for these files nor applies them, a `Crawl-delay` included, and its
report says so. It is off unless you choose it, and an update or a schedule of the
item runs with the same choice. Sites publish these files to say what automated
readers may read, so some may block a run that ignores them. Private and local
addresses are never read, with or without this option.

---

## 13B. Source formats

Every type of research reads these files from the web, whether a search finds them
or `--from-url` names them. The `Media` column of the References Index shows the
format.

| Format | `Media` | What is read |
|--------|---------|--------------|
| Web page | `page` | The main text |
| PDF | `pdf` | The text. A scan without text is skipped |
| Markdown, plain text | `text` | The text as it is. The title is the one in its front matter, else the first heading, else the file name |
| Word (`.docx`) | `word` | Headings, paragraphs, lists and tables. Hidden text, and text deleted with tracked changes, is left out |
| PowerPoint (`.pptx`) | `slides` | Each slide in the order of the show, with its tables and speaker notes. Hidden slides are left out, and the others keep their numbers |

The type comes from what the server says. When it says nothing useful, the start of
the file decides, then the address. A PDF, Word or PowerPoint file that is served as
text is still read as the file it is, and any other file that is no text is skipped. Files are read in memory: macros and embedded
files are not opened, and links in a file are not followed. A file is skipped, with
the reason in the progress log, when it is in the old `.doc` or `.ppt` format, has a
password, is damaged, has no text, or is too large (16 MiB, or 64 MiB unpacked).

`--from-file` reads PDF and text files, but no Word or PowerPoint files. Dates in the
properties of a file are not used, so `--age` leaves files out, as pages without a
date. `--use-pdf` is still accepted and does nothing: PDFs are always read.

### Pages built by JavaScript

Some pages have no text until their scripts have run. When a page comes back as such
an empty shell, the run opens it in Google Chrome, Chromium or Microsoft Edge, if one
is installed, and then reads it as any other page. There is nothing to set.

- Only an empty shell is opened. A page with a login, a paywall, a check for robots
  or an error is not, and nothing is clicked, scrolled or filled in.
- The browser has a new, empty profile that is deleted after the run. Your own
  profile, cookies and sign-ins are not used, and the browser's sandbox stays on. If
  it cannot start with its sandbox, these pages are skipped.
- The browser has no access to the network. codemason makes each request of the page
  in its place, after the same checks as for other pages: the address, and the site's
  `robots.txt` and `agents.txt`. A request that a site closes is left out, and the
  page is read without it. Images, media, fonts, WebSockets, downloads and new
  windows are blocked.
- It says that it is codemason, as for other pages.
- One page is opened at a time, for up to 20 seconds, and up to 10 pages in a run. A
  page can ask up to 20 sites for its parts; requests to further ones are blocked. A
  page is read once it has loaded and has asked for nothing for half a second, or as
  it is after 15 seconds. The time counts as web time.
- A site with a `Crawl-delay` of more than 10 seconds has had its one page with the
  first request, so its pages are not opened.
- Stopping the run or closing codemason ends the browser.

Without a browser, with one that does not start, and on Windows, these pages are
skipped, and the notes of the report say so once, with the reason.

This was tried with Google Chrome 159 and Microsoft Edge 148 on Linux. Chromium and
macOS were not tried. A Chromium that is installed as a snap may not work, because a
snap may not see the profile directory that codemason makes for it.

---

## 14. Open-access recovery

For scholarly sources, codemason can attempt to recover a legal full-text copy
via Unpaywall and Europe PMC when the fetched body is shorter than the
configured minimum (default: 1000 characters).

Enable it in `codemason.json`:

```json
{
    "research": {
        "open_access_recovery": true,
        "contact_email": "you@example.com",
        "oa_min_full_text_chars": 1000
    }
}
```

Or turn it on for a single run with `--oa-enable` (and off with `--no-oa`)
without editing the config. Precedence: an explicit `--oa-enable`/`--no-oa`
wins, otherwise `research.open_access_recovery` decides, and when neither is
set recovery is off.

`contact_email` is required by Unpaywall's terms of service. When a source
is recovered from an OA copy, the references index notes the source URL,
OA source (Unpaywall or Europe PMC), version, and license.

The recovery process:

1. The web gatherer fetches a scholarly source page.
2. If the body is shorter than `oa_min_full_text_chars`, the gatherer
   queries Unpaywall for an OA copy using the source URL.
3. If Unpaywall returns a result, the OA copy is fetched, if the rules of its
   site allow it.
4. If Unpaywall does not have a copy, Europe PMC is queried as a fallback.
5. The recovered full text replaces the short body, and the source's
   metadata records the OA recovery provenance.

---

## 15. Source vault and resumability

The source vault (`.codemason/research_vault/<run_tag>/`) persists raw captured
source text and metadata in a SQLite index. Each vault entry records:

- Source URL, title, and fetch timestamp
- Search tool and engine that discovered the source
- Media type classifier (`page`, `pdf`, `youtube`, `text`, `word`, `slides`)
- On-disk path to the raw content file
- Blake3 hash of the body text
- Full body text for full-text search

On a subsequent run with the same research name, the gatherer checks the
vault before issuing new web searches. If the vault already contains enough
sources to satisfy the requested tier's minimum, web search is skipped
entirely. This avoids re-fetching already-captured sources and makes
re-runs nearly instant.

### Vault skip thresholds

| Tier | Minimum sources to skip web search |
|------|-----------------------------------:|
| `light` | 3 |
| `full` | 8 |
| `dissertation` | 15 |

### Run manifest

Each run also persists a **run manifest** (JSON) that tracks every pipeline
step's lifecycle. On resume, the tier router reads the manifest and skips
already-completed steps, restarting from the first pending or in-progress
step. This means a interrupted `full`-tier run can be resumed without
re-running earlier pipeline phases.

---

## 16. Templates

Place Markdown templates under `research/_templates/<name>.md`. They can use
the placeholders `{{title}}`, `{{topic}}`, and `{{date}}`.

```text
/research create quarterly "Q3 performance review" --template quarterly
```

The template becomes the skeleton and the standard sections are appended
below it. Template placeholders are substituted:

- `{{title}}` — the research title (derived from the topic or seed source)
- `{{topic}}` — the research topic string
- `{{date}}` — the current date in ISO format

### Example template

`research/_templates/quarterly.md`:

```markdown
# {{title}}

**Period:** {{date}}

## Executive Overview

## Key Metrics

## Goals for Next Quarter
```

When used with `/research create quarterly "Q3 performance review"
--template quarterly`, the template provides the skeleton and the standard
research sections (findings, implications, references, etc.) are appended
below the template content.

---

## 17. HTTP API

The research system is also accessible via HTTP endpoints. All endpoints
are mounted under the auth-protected router. `GET /openapi.json` lists them all.

### GET /research

List every research item (excludes archived by default; `?all=true` includes them,
`?q=<text>` filters). `type` is `report`, `compare` or `track`.

**Response:**

```json
{
    "items": [
        {
            "name": "rust-async",
            "title": "Rust async/await patterns",
            "type": "report",
            "status": "complete",
            "created_at": "2026-12-15T10:00:00Z",
            "modified_at": "2026-12-15T10:05:00Z",
            "sources": 12
        }
    ],
    "count": 1
}
```

### POST /research

Start a research run in the background. The fields have the names of the options,
with underscores. `type` chooses the [type](#research-types).

**Request body for a report:**

```json
{
    "name": "rust-async",
    "topic": "Rust async/await patterns",
    "depth": "standard",
    "max_age": "2y",
    "from_urls": ["https://example.com/article"],
    "use_local": true,
    "sites": ["example.com"],
    "prefer_sites": true,
    "tags": ["rust"]
}
```

**For a comparison:**

```json
{
    "name": "databases",
    "topic": "databases for a small web shop",
    "type": "compare",
    "alternatives": ["PostgreSQL", "SQLite"],
    "properties": ["licence", "largest database"]
}
```

**For a tracker:**

```json
{
    "name": "ai-models",
    "topic": "AI model releases",
    "type": "track",
    "properties": ["price"],
    "max_age": "30d"
}
```

- `alternatives` and `properties` may be left out: the run then finds them.
- There is nobody to ask over HTTP, so the run does not wait for the list to be
  checked. The list it works from is in the `plan` event and in the item's
  `plan.json`.
- A field that only a report takes is refused for the other types, and so is a
  field that does not exist, or a `depth` that does not exist. A report ignores a
  field that does not exist, and runs an unknown `depth` as `standard`.
- A line break or tab in `topic`, `brief` or `title` becomes a space before the run
  starts. In every other text field it is refused. Other control characters are
  refused in every field.
- `"evaluate": false` counts for this run only. It is not recorded, so a later update
  follows `research.evaluate.enabled` in `codemason.json`.

**Response (202 Accepted)**, with a `Location` header for the events:

```json
{
    "name": "databases",
    "title": "databases for a small web shop",
    "status": "accepted",
    "message": "Research run started. Connect to the location header for live events."
}
```

**Error codes:**

- `400 Bad Request` — an invalid name, no topic, an unknown type, a field that does
  not fit the type or has a control character (named in the answer), or a path
  outside the project
- `404 Not Found` — an unknown collection
- `409 Conflict` — the item already exists, or a run of it is in progress
- `422 Unprocessable Entity` — a field of the wrong kind, such as a `max_age` that
  is no time span
- `503 Service Unavailable` — a comparison or tracker, and the server has no model

### GET /research/{name}/events

A stream (SSE) of the run's events. Each is `event: research` with
`{"kind": "...", "payload": {...}}`. The stream ends with `event: done` or
`event: failed`. A client that connects late first gets the last 1024 events, and
always the `stages` and `plan` events. The events of `kind` `recipe` are what the app draws its card
from. `payload.event` says which one it is:

| `event` | Fields |
|---|---|
| `stages` | `labels`: the steps of the run |
| `stage` | `index`, `state` (`waiting`, `running`, `done`, `skipped`, `failed`), `done`, `total`, `note` |
| `plan` | `item_kind`, `alternatives`, `properties`: the list the run works from |
| `row` | `id`, `label`, `state`, `note`, `pages`, `done`, `total`: one alternative |
| `tally` | `label`, `count`: a total, such as pages read |
| `now` | `text`, `waiting`: what the run does or waits for |
| `note` | `text`: something the run does not do as asked |
| `result` | `headline`, `open`: what was found, and the file to read |

### GET /research/{name}

Show metadata for a single item, including related research items (top 5
by title similarity). `?full=true` adds the topic, queries, format and model.

**Response:**

```json
{
    "item": {
        "name": "rust-async",
        "title": "Rust async/await patterns",
        "type": "report",
        "status": "complete",
        "created_at": "2026-12-15T10:00:00Z",
        "modified_at": "2026-12-15T10:05:00Z",
        "sources": 12
    },
    "related": [
        {
            "name": "tokio-runtime",
            "title": "Tokio runtime internals",
            "snippet": "..."
        }
    ]
}
```

**Error codes:**

- `404 Not Found` — item not found (includes closest matches)
- `400 Bad Request` — invalid name

### PUT /research/{name}

Run the item again from its recorded command, as `/research update <name>` does.
A report is written again, a comparison is updated for its saved list, and a
tracker writes its next newsletter. No body is needed.

```bash
curl -s -X PUT http://localhost:9100/research/rust-async \
  -H "Authorization: Bearer $CODEMASON_TOKEN"
```

With `"type": "track"` a finished report becomes a tracker, as with `/research
update <name> --type track`. `properties` says what to record and may be left out:

```bash
curl -s -X PUT http://localhost:9100/research/rust-async \
  -H "Authorization: Bearer $CODEMASON_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"type":"track","properties":["stable release"]}'
```

- An item that is a tracker already keeps its list, so `properties` for it is
  refused.
- `type` may also be the type the item has. That is a plain update.
- Without a `type` the other fields of the body are ignored, except `properties`,
  which is refused. So `{"depth": "deep"}` runs the recorded command as it is.
- The update starts even when the client disconnects before the answer.

The answer is that of `POST /research`, with the command that runs in
`replayed_invocation`.

**Error codes:**

- `404 Not Found` — item not found
- `400 Bad Request` — no recorded command, a body that cannot be read, or an item
  that cannot become a tracker: it is a comparison, or its report is not finished.
  Also `properties` for an item that is a tracker already, or with a control character
- `409 Conflict` — a run for this item is already in flight
- `503 Service Unavailable` — a comparison or tracker, and the server has no model

A report without saved web pages, or whose pages name nothing to track, is found
out during the run. The answer is still `202`; the stream then ends with `failed` and the reason, and the
report stays as it was.

### GET /research/{name}/export

Returns the newest report as a file. `?format=` is `pdf` (default), `docx`, `html`,
`bib` or `ris`. `?update=true` returns the newest newsletter of a tracker instead,
as `--update` does.

```bash
curl -s "http://localhost:9100/research/ai-models/export?format=html&update=true" \
  -H "Authorization: Bearer $CODEMASON_TOKEN" -o newsletter.html
```

- `400 Bad Request` — an unknown format
- `404 Not Found` — no such item, it has no newsletter, or it has no list of sources for
  `bib` or `ris`

### DELETE /research/{name}

Delete a research item. Requires a confirmation token.

**Query parameter:** `?confirm=delete-{name}`

The examples below assume a server started with
`cdmn serve --addr 127.0.0.1:9100` (the default bind address is
`127.0.0.1:3000`).

```bash
curl -X DELETE http://localhost:9100/research/rust-async?confirm=delete-rust-async \
  -H "Authorization: Bearer $CODEMASON_TOKEN"
```

**Error codes:**

- `412 Precondition Failed` — missing or incorrect confirm token
- `404 Not Found` — item not found

### Example: full HTTP workflow

```bash
# Create a research item
curl -s -X POST http://localhost:9100/research \
  -H "Authorization: Bearer $CODEMASON_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"rust-async","topic":"Rust async/await patterns","use_local":true}' \
  | jq '.name, .status'

# Follow the run until it ends
curl -s -N http://localhost:9100/research/rust-async/events \
  -H "Authorization: Bearer $CODEMASON_TOKEN"

# List all items
curl -s http://localhost:9100/research \
  -H "Authorization: Bearer $CODEMASON_TOKEN" | jq '.items[] | .name'

# Show one item
curl -s http://localhost:9100/research/rust-async \
  -H "Authorization: Bearer $CODEMASON_TOKEN" | jq '.item.title'

# Delete an item
curl -s -X DELETE "http://localhost:9100/research/rust-async?confirm=delete-rust-async" \
  -H "Authorization: Bearer $CODEMASON_TOKEN"
```

---

## 18. CLI equivalents

The same commands work outside the GUI:

```bash
cdmn research help
cdmn research create rust-async "Rust async patterns" --tier full --use-local
cdmn research create brief "Vector databases" --max-concepts 3 --max-findings 10
cdmn research create vendors "Managed vector db vendors" --url-cloak
cdmn research create from-page --from-url https://example.com/article
cdmn research create from-doc --from-file docs/design.md --use-local
cdmn research create small-suvs "compare the top 5 small SUVs in the UK" --type compare
cdmn research create ai-models "AI model releases" --type track --property "price" --age 30d
cdmn research export ai-models --format docx --update
cdmn research create comp "vector db landscape" --mode competitive
cdmn research open rust-async
cdmn research list
cdmn research list --all
cdmn research search "vector database"
cdmn research show rust-async
cdmn research update rust-async
cdmn research update rust-async --type track --property "stable release"
cdmn research delete rust-async --yes
cdmn research archive rust-async
cdmn research continue rust-async "Also cover tokio vs async-std"
cdmn research deck rust-async
cdmn research deck rust-async --from 2026-02-14 --to 2026-03-02
cdmn research deck rust-async --elements findings,concepts --include-old
cdmn research deck rust-async --out docs/decks/rust-async-diff.md --force
```

CLI `create` emits machine-readable JSON lines prefixed with
`codemason-research:` so you can pipe them through `jq`:

```bash
cdmn research create rust-async "Rust async patterns" 2>&1 | grep '^codemason-research:' | jq '.'
```

Each JSON line is a session event (phase, queries, web source captured,
local source captured, iteration completed, critic result, etc.).

CLI `deck` emits exactly one `codemason-research: {"kind":"deck","payload":{...}}`
line per successful run, followed by a human summary:

```bash
cdmn research deck rust-async | grep '^codemason-research:' | jq '.payload'
```

The payload carries `name`, `path`, `from`, `to`, `no_changes`, the per-status
counts (`new`, `added`, `update`, `old`, `changes`), and `element_slides` - the
element labels that produced a slide. See
[§ 4.12](#412-research-deck-name---the-diff-deck) for the full deck contract.

---

## 19. Configuration

Research-specific configuration lives under the `research` key in
`codemason.json`:

```json
{
    "research": {
        "open_access_recovery": true,
        "exclude_academic_engines": false,
        "contact_email": "you@example.com",
        "oa_min_full_text_chars": 1000,
        "max_concepts": 5,
        "max_findings": 20,
        "max_queries": 20,
        "evaluate": {
            "enabled": true
        }
    }
}
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `open_access_recovery` | bool | `false` | Enable OA recovery via Unpaywall and Europe PMC |
| `exclude_academic_engines` | bool | `false` | Keep academically-classified engines (OpenAlex) excluded from research runs. Scholarly engines are already excluded by default; a per-run `--papers` opts them back in and takes precedence. |
| `contact_email` | string? | `null` | Email required by Unpaywall's ToS |
| `oa_min_full_text_chars` | usize | `1000` | Minimum body length that triggers OA recovery |
| `max_concepts` | usize | `5` | Output cap on the `## Concepts` list. A per-run `--max-concepts` takes precedence; `0` means unbounded. |
| `max_findings` | usize | `20` | Output cap on the `## Findings` list. A per-run `--max-findings` takes precedence; `0` means unbounded. |
| `max_queries` | usize | `20` | Cap on the number of search queries produced by topic decomposition. A per-run `--max-queries` takes precedence; `0` means unbounded. |
| `evaluate` | `ResearchEvaluateConfig` | `{"enabled": false}` | Self-evaluation scorecard settings (FR-015 of specs/opendeepresearch). When enabled, the pipeline appends a deterministic quality scorecard (quality, relevance, groundedness, completeness, structure) to the report. |

Web search engine keys are top-level in `codemason.json`:

```json
{
    "langsearch_api_key": "...",
    "tavily_api_key": "...",
    "perplexity_api_key": "...",
    "exa_api_key": "...",
    "serper_api_key": "...",
    "openalex_email": "you@example.com"
}
```

---

## 20. Tips for good results

- **Use specific topics.** Broad topics produce broad findings. Narrow
  questions yield more actionable reports. "Rust async cancellation
  semantics" is better than "Rust async".
- **Pick the right tier.** `light` for quick lookups, `full` for decision
  documents, `dissertation` for long-form writing.
- **Pick the right depth.** `shallow` for fast orientation, `standard` for
  balanced research, `deep` for thorough investigation with more sources.
- **Enable `--use-local` and `--use-specs`** when the research should tie
  back to your own codebase or specifications.
- **Seed with `--from-url` or `--from-file`** when you want the report to
  start from a particular document.
- **Review the contradiction graph and source tensions** in `full` tier
  reports to spot conflicting evidence before acting on the findings.
- **Check `/websearch test`** if a run returns unexpectedly few web
  sources — a backend may be rate-limited or blocked.
- **Read the progress log** to see which sources were captured, which
  failed, and whether the synthesis used the LLM or the mechanical fallback.
- **Use `--papers`** for academic topics where scholarly results are wanted;
  they are excluded by default.
- **Use `--use-low-relevance`** when researching niche topics where even
  low-relevance sources may contain useful information.
- **Use `--web-time`** to raise (or lower) the web phase deadline — by
  default the web phase of a standard report is capped at 180 seconds, after which everything
  gathered so far is ingested and the run continues to analysis/synthesis.
  Set `--web-time 0` to remove the cap on slow networks. Once the deadline
  elapses, no new search or fetch starts and fetches in flight are dropped,
  so the web phase ends on time.
- **Re-run with the same name** to leverage the source vault — if enough
  sources are already cached, web search is skipped and the run is nearly
  instant.
- **Use templates** for recurring report formats (quarterly reviews,
  security assessments, etc.) to ensure consistent structure.
- **Use `--type compare`** to choose between options, and `--type track` to
  follow a topic over time.
- **Use `--format imrad`** for scientific or technical reports that need
  the Introduction/Methods/Results/Discussion structure.

---

## 21. Troubleshooting

| Symptom | Likely cause | What to do |
|---------|--------------|------------|
| `0 sources` or very few | Search backends blocked / rate-limited | Run `/websearch test`; wait or add an API-backed engine |
| `LLM synthesis failed — using mechanical fallback` | No API key, model down, or output malformed | Check provider setup; the report still contains deterministic summaries |
| `CITATION_VERIFICATION_FAILED` | A citation marker `[#N]` points to a missing source | Run again with `--tier full`; the gate blocks shipment |
| `web phase deadline reached` | The web phase deadline (180 seconds for a standard report) passed (slow network or many candidate pages) | The run continues with the sources gathered so far; raise `--web-time N` for fuller coverage. The deadline is a hard limit: no search or fetch starts after it, and fetches in flight are dropped. |
| `local phase timed out` | Large project with many files | Raise `--local-phase-timeout-secs` or lower `--local-concurrently` |
| Name rejected | Invalid research name | Use 3–64 lowercase ASCII letters/digits/hyphens starting with a letter |
| `research/<name>` already exists | Duplicate create | Use `/research open <name>` or pick a new name |
| Very slow run | Deep depth + full tier + many sources | Use `--depth standard` or `--tier light`; reduce `--fetch-concurrently` |
| No scholarly sources | Scholarly engines are excluded by default | Pass `--papers` to include them; check `/websearch test` for OpenAlex status |
| OA recovery not working | Not enabled or `contact_email` missing | Pass `--oa-enable`, or set `research.open_access_recovery: true` (plus `contact_email`) in `codemason.json` |
| A PDF, Word or PowerPoint file was skipped | It is in the old `.doc` or `.ppt` format, has a password, is damaged or too large, or has no text (a scan) | The progress log gives the reason. Save a copy as `.pdf`, `.docx` or text, and pass a PDF or text file with `--from-file` |
| "Pages built by JavaScript were not read" | No Google Chrome, Chromium or Microsoft Edge was found on `PATH` (or in `/Applications` on macOS), or the one that was found does not start. The note gives the reason | Install Google Chrome or Microsoft Edge and run the research again. A Chromium snap may not work. See section 13B |
| Pages "not allowed by the site", or "not read, their sites' rules could not be checked" | `robots.txt` or `agents.txt` closes them, or one of the two could not be read | See `CORPA-<date>.md` for the file. Save the page yourself and pass it with `--from-file` if you may use it |
| Sources not reused on re-run | Vault threshold not met | The vault needs 3/8/15 sources (light/full/dissertation) before skipping web search |

---

## 22. End-to-end examples

### Example 1: Technology evaluation

Research and compare three vector databases for a RAG system:

```text
/research create vector-db-eval "vector databases for RAG applications" --type compare --depth deep --alternative pgvector --alternative Qdrant --alternative Weaviate
```

This compares the three on up to 12 properties. Every value in the table has a
quote and a link, and the report ranks the databases and says why.

### Example 2: Academic paper review

Research a specific paper using the IMRaD format:

```text
/research create attention-paper "Attention Is All You Need - Transformer architecture analysis" --from-url https://arxiv.org/abs/1706.03762 --format imrad --tier full --depth deep
```

This seeds the research from the arxiv page, derives the topic from the
abstract, gathers related sources, and produces an IMRaD-structured report.

### Example 3: Project architecture audit

Audit your own codebase architecture with web context:

```text
/research create arch-audit "Analysis of current project architecture patterns and improvement opportunities" --use-local --use-specs --tier full --depth deep --sources-dir src
```

This scans project files under `src/`, cross-references existing specs, and
supplements with web research on architecture best practices.

### Example 4: Quick competitive intelligence

Fast check on a competitor's latest release:

```text
/research create competitor-check "Latest features in Kubernetes 1.30" --tier light --depth shallow
```

This produces a quick summary without the full adversarial pipeline.

### Example 5: Long-form survey

Comprehensive survey for a thesis or white paper:

```text
/research create multi-agent-survey "Survey of multi-agent orchestration frameworks and patterns" --tier dissertation --depth deep --iterations 10 --format report
```

This partitions the topic into chapters, searches each chapter's queries,
and runs the full pipeline over the combined corpus.

### Example 6: Seeded from a local design document

Research starting from a local design doc, augmented with web sources:

```text
/research create design-review --from-file docs/architecture/design.md --use-local --use-specs --tier full --format report
```

The design document is extracted as the primary source, the topic is
derived from its content, and web search supplements with external
context.

---

*End of manual.*