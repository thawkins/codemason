# Research Recipes: Report, Comparison and Tracker - Design

Date: 2026-12-22
Status: proposed, waiting for approval
Plan: `docs/superpowers/plans/2026-12-22-research-recipes.md`

## 1. Intent

Research grew one option at a time. It now has 3 modes, 3 tiers, 3 depths, 6
formats and over 40 flags, and one 5,759-line file (`session.rs`) runs them all.
This design replaces that front door with three things a person asks for:

| Type | The question it answers |
|---|---|
| **Report** | What is known about this topic? |
| **Comparison** | Which of these options should I choose? |
| **Tracker** | What is new or different since last time? |

Each type runs at **shallow**, **standard** or **deep**. Results stay in
`research/<name>/`, as now.

## 2. What exists today

Read from the code on 2026-12-22, at `3550b884`.

| Use case | What is there | What is wrong |
|---|---|---|
| Report | `ResearchSession::run_pipeline`, works well | **Shallow and standard do almost the same web work.** The main sweep is uncapped at both (`web_gatherer.rs` `volume_policy`). Depth only sizes the small gap-fill pass after it (6 pages against 9) and the stored-source shortcut. The dialog's hint promises "1 pass" and "3 passes". Only deep differs. |
| Comparison | `--mode competitive` | **The alternatives come from a keyword list, not research** (`entities.rs`). "compare the top 5 small SUV vehicles on the market in the uk" yields `Option A`, `Option B`, `Option C`, with "the uk" as the only property. Confirmed by running the extractor. |
| | `comparison.rs` | Table cells are the first sentence containing the property's first word. There is no scoring and no recommendation. |
| | `collect_supervisor_research` | The number of alternatives is cut to the parallel-worker limit (default 5), silently. |
| Tracker | `/research update`, `/research schedule`, `diff_findings` | Compares the *wording* of two reports. A reworded headline reads as new. **Removed items are never reported**: `diff_reports` collects them, `diff_findings` drops them. |
| | `write_document` | A second run on the same day overwrites that day's report. Every run overwrites `sources/web-NN.md`, so an older report's `[#N]` can point at a different page. |

Worth keeping and reused here: search and fetch (`WebGatherer`), the quote check
(`extract::parse_reply`), the plan pause (`plan_review`), run claims, cancel,
cron schedules, export, the Ask tab, collections and the run card.

## 3. Goals, non-goals, anti-goals

**Goals**

- Start any of the three types from one short screen: type, topic, depth.
- Find the alternatives for a comparison from the prompt alone.
- Back every comparison cell and every tracked change with a quote and a link.
- Show what a run is doing now, how far it has got and what it is waiting for.
- Make depth mean something for all three types.
- Limit any of the three types to sources published within a time span (`--age`).
- Keep every saved item, recorded command and schedule working.

**Non-goals**

- Emailing or publishing the newsletter. It is a file you export.
- Comparing more than 12 alternatives.
- Tracking changes to private or signed-in pages.
- Converting old items to the new types.
- Removing the old modes, tiers and formats (section 12).

**Anti-goals: a failure even if it works**

- A comparison that includes an option neither you nor any source named.
- A newsletter that says something was removed only because a search missed it.
- An empty cell counted as a bad score.
- A run that looks frozen.

## 4. Approaches considered

1. **Three recipes over a shared engine - chosen.** Each type has its own small
   pipeline and calls the existing search, fetch, quote-check and storage code.
   Can land in stages. Cost: the old paths stay in the tree until they are retired.
2. **Presets over today's engine.** Fastest. Leaves the engine opaque, and
   comparison and tracking would still need new engine work.
3. **Rewrite the engine.** Cleanest end state. Re-does about 39,000 lines and
   risks fetch and citation fixes already made.

Decided by the user on 2026-12-22:

- Approach 1.
- Old options are hidden from the screen but keep working when typed.
- A comparison pauses for you to check its list, then continues by itself if
  nobody answers.
- "Removed" needs evidence.
- Depth applies to all three types.

## 5. Depth and time span

One table in code, `recipe/depth_plan.rs`, holds these numbers. The screen, the
commands and the engine all read it, so the hint cannot disagree with the run.

### Report

| | Shallow | Standard | Deep |
|---|---|---|---|
| Search queries | up to 5 | up to 20 | rounds of follow-up questions, up to 5 |
| Pages | up to 3 a query | every relevant hit | every relevant hit |
| Web time limit | 1 min | 3 min | 10 min |
| Analysis | quick (`light` tier) | full (`full` tier) | full |
| Findings | up to 8 | up to 20 | up to 20 |

**Standard is exactly today's default run.** Shallow becomes smaller than it is
today. Deep keeps today's engine and gains time.

### Comparison

| | Shallow | Standard | Deep |
|---|---|---|---|
| Alternatives, when you give no number | 3 | 5 | 8 |
| Properties | up to 5 | up to 8 | up to 12 |
| Searches to find alternatives | 2 | 3 | 5 |
| Pages per finding search | 3 | 4 | 4 |
| Searches per alternative | 2 | 3 | 4 |
| Pages per search | 2 | 2 | 3 |
| Rounds that go back for empty cells | 0 | 1 | 2 |
| Web time limit | 2 min | 5 min | 15 min |
| Most searches / pages at those sizes | 8 / 18 | 23 / 52 | 53 / 148 |

A number in the prompt always wins: "top 5" gives 5 at every depth, to a maximum
of 12. Each round for empty cells does one search and two pages per alternative.

### Tracker

| | Shallow | Standard | Deep |
|---|---|---|---|
| Search queries | 5 | 12 | 20 |
| Pages per search | 3 | 3 | 4 |
| New items added in one run | up to 15 | up to 30 | up to 60 |
| Earlier items re-checked | up to 10 | up to 20 | up to 40 |
| How an item is re-checked | its page again | plus 1 search | plus 2 searches |
| Web time limit | 1.5 min | 4 min | 12 min |

A third of the tracker's web time is reserved for re-checks. The limit is on new items
only: an earlier item is never dropped to make room. If more were found, the newsletter
says how many were left out.

**Precedence for every number:** a typed flag, then `research.limits` in
`codemason.json`, then this table. `research.max_queries` and `research.max_findings`
apply to Report only. They always have a value (20 by default), so a shallow report
takes the smaller of that and the table.

### Time span (`--age`)

`--age <span>` limits a run to pages published within the span: `7d`, `6m` (30-day
months) or `2y` (365-day years). It works for all three types at every depth. With no
`--age` there is no limit, as now. The flag, its spelling and its page filter exist
already; this section fixes what they mean for each type.

**Rules for every type**

- The span is counted back from the moment the run starts. One cut-off date is set then
  and used by every stage. A later `/research update` or scheduled run keeps the span and
  counts back from its own start, so `--age 30d` always means the last 30 days.
- Each search carries the cut-off (`after:YYYY-MM-DD`), and each page's own date is
  checked after it is read.
- A page with no date is left out, because it cannot be shown to be recent.
- The report and the newsletter state the span under the topic: "Sources published from
  2026-06-25 to 2026-12-22 (`--age 6m`)."
- The card counts what was left out: "14 outside the time span".
- It applies to web pages. A Report's project files are not filtered, as now.

**What it means for each type**

| Type | Effect |
|---|---|
| Report | As today. |
| Comparison | Limits the pages used to find options, fill cells and go back for empty cells. Options you name are kept even when no page in the span mentions them; their cells show "Not found". The span is never relaxed to fill a cell. |
| Tracker | Limits the search for new and changed items, and the extra searches in a re-check. It does not limit reading an earlier item's own page again. Otherwise every item would turn "Not confirmed" once its page grew older than the span. |

**Tracker: gaps between editions.** If the last edition is older than the span, some days
were never searched. The newsletter says so: "Nothing published from 1 to 14 December was
searched." The span is not widened.

**When nothing falls inside the span**

- Report: as today.
- Comparison: if no option is found, the run stops and says "No page published since
  2026-12-15 names an option. Try a longer time span."
- Tracker, first run: it stops with the same advice.
- Tracker, later runs: this is a quiet period, not a failure. Re-checks run, and the
  edition is written.

### Site rules (robots.txt and agents.txt)

Added on 2026-12-23 at the user's request. Until now research ignored robots.txt: the
fetch tool has a checker (`masterfetch/robots.rs`) that is off unless asked for.

Before research reads a page of a site, it reads that site's rules and keeps to them. This
holds for all three types, at every depth, and for every page request of a run: search
hits, a tracker's own pages, pages named with `--from-url`, metadata requests, open-access
copies and each redirect. There is no option to turn it off.

| File | What is honoured |
|---|---|
| `/robots.txt` (RFC 9309) | `Allow` and `Disallow` for `codemason`, or `*` when no group names it; `Crawl-delay` |
| `Content-Usage` in robots.txt (IETF AIPREF drafts) | `ai-use=n`: the page is not given to a model, so it is not read. A page the user named with `--from-url` is exempt, as the draft says. `train-ai` and `search` do not apply |
| `/.well-known/agents.txt`, else `/agents.txt` | `Disallow` and `Allow` for `codemason` or `*`, in both draft forms: `Disallow: /admin/*` and `/admin DISALLOW` |

- agents.txt is not a standard: there are competing individual drafts, one of them
  expired. It can therefore only add restrictions. It never allows what robots.txt
  disallows, and a file that was read but cannot be understood restricts nothing.
- No site has to have either file. A missing one (404 or 410) restricts nothing. Any other
  failure to read either file (another 4xx, 5xx, timeout, failed connection, a redirect that
  cannot be followed) is an error, and the site is skipped in this run. This is the user's
  decision of 2026-12-23. It is stricter than RFC 9309, which lets every 4xx count as no
  file. The card and CORPA show such a site apart from pages a rule does not allow.
- A web page sent in place of either file (`text/html`) counts as no file.
- Rules are read once for each site and run, count as part of the web time, and go through
  the same address checks as pages.
- `Crawl-delay` of up to 10 seconds is kept between two pages of a site. With a longer one,
  one page of that site is read in a run.
- The card counts "not allowed by the site", and CORPA lists each such page with the file
  that said no. A page named with `--from-url` is reported by name in the run's notes.
- Requests to search engines and to the open-access lookup service are not page reads and
  are not covered.

### Source formats

Added on 2026-12-23 at the user's request. All three types read these from the web, with no
option to set:

| Format | Today | After |
|---|---|---|
| PDF | Only with `--use-pdf` | Always. `--use-pdf` is still accepted, does nothing more and leaves the help and the Create screen |
| Markdown, plain text | Read, but with no title | Read as text, never as HTML; the title is the first heading, else the file name |
| Word (`.docx`) | No | Headings, paragraphs, lists and tables, as Markdown |
| PowerPoint (`.pptx`) | No | Each slide under `## Slide N`, with its tables and speaker notes |
| Pages built by JavaScript | Skipped as "js_shell" | Opened in an installed browser, then read as any page |

The type comes from `Content-Type`; from the first bytes and the address when a server
sends a general type such as `application/octet-stream`. Old `.doc` and `.ppt` files, and
files with a password, are skipped with that reason. A scanned PDF with no text is skipped,
as now. Sources list their format.

**Office files are untrusted.** The download limit for pages applies. Limits also apply to
the number of parts and to their unpacked size, counted while unpacking, not read from the
file. Only named parts are read, in memory. Links to outside files are not followed, macros
and embedded files are not opened, and XML entities are not expanded.

**JavaScript pages**

- Only a page whose plain fetch came back as an empty JavaScript shell is opened this way.
  A login wall or a paywall is not, and nothing is done to get past a bot check.
- It uses Chrome, Chromium or Edge if one is installed. CodeMason does not download one.
  Without one the page is skipped, and the run's notes say once that a browser is needed.
- Each run has its own empty profile, deleted afterwards. The user's profile, cookies and
  sign-ins are never used. The browser's own sandbox stays on, and if it cannot start with
  it, the page is skipped. Downloads and permission requests are refused.
- Every request the browser makes, redirects included, passes the address checks of the
  fetch tool and the site rules above before it is sent. A request that cannot be checked
  is not sent. Name lookup is part of the check, so that a name cannot change its address
  between the check and the request. Images, media and fonts are not loaded.
- It says it is `codemason`, as the fetch tool does.
- One page at a time, 20 seconds each, at most 10 pages a run, inside the run's web time.
  Cancelling a run, a time limit or closing the app ends the browser and its child
  processes.

## 6. Report

The pipeline does not change. A report run is today's tiered run with its tier,
query cap, page cap, web time and finding cap set from section 5. It also emits
the new progress stages (section 9) by translating the events it already sends.

`--type` left out means Report. With `--mode supervisor` or `--mode competitive`
it means the old path, unchanged.

### 6.1 Source support, for all three types

Added on 2026-12-23 at the user's request. A score from 0 to 10 says how well the pages
behind a statement back it. It does not say that the statement is true, so the name is
"Source support", never "authenticity" or "accuracy". Code computes it: the same pages
and site types always give the same score.

`**Source support: 8/10.** 4 independent sites: 1 government, 2 news, 1 company. No conflicting source found.`

**What counts**

- Independent sites, not pages. Pages of one site count once. Pages with nearly the same
  text (a press release that several sites carry) count once, as the best of their types.
- Only a page that covers the statement. For a Report that is the existing overlap check
  between a finding and the pages it cites. In the other two types every value has a quote.
- Web pages only. A finding backed by project files alone has the line "Project files only"
  and no score.

**Site types and weights**

| Type | Weight |
|---|---|
| Government, academic, standards body, peer-reviewed | 3 |
| News, specialist publication | 2 |
| Company or product maker | 1 |
| Blog, forum, social, unknown | 0.5 |

Rules in code settle the clear cases (`.gov`, `.edu`, DOI hosts, known standards bodies
and forums). One model ask per run sorts the remaining sites into these types, from the
site and page titles only. A site it does not answer for is unknown, and so are all of
them when the ask fails or there is no model. The type is listed beside each source, so a
wrong one can be seen.

A maker's own page is the first source for its plain facts. It therefore has weight 2 for a
comparison property that is a number (higher or lower is better) and for tracked details
and endings. For report findings and properties that are judged it stays at 1.

**The score** is `round(10 * (1 - exp(-sum / 5)))`, where `sum` adds the weights. One blog
gives 1, one government site 5, three news sites 7. A conflict takes off 2, but not below 1.
In a Report a conflict counts only when it is about something the finding itself says. In a
comparison it is the cell's conflict mark. "No conflicting source found" is written only
where conflicts were looked for.

**Where it shows**

| Type | Place |
|---|---|
| Report | A line under each finding's heading |
| Comparison | Beside each value in the evidence section, and for each option the mean over its filled cells, in the ranking table |
| Tracker | A line for each item in the current view, and for each added, changed and removed item in the newsletter |

It never changes a comparison's ranking, and a new score alone is not a change in a
tracker or an alert. A tracker keeps its site types in the snapshot, so that a site does not
change type between editions.

## 7. Comparison

### 7.1 Stages

1. **Understand.** One model call turns the prompt into: the subject, the number
   wanted, limits such as "in the UK", options already named, properties asked
   for, and what "top" means here (best-selling, best-reviewed, cheapest). If the
   prompt does not say, "top" means *most often recommended*. The report states it.
2. **Find options.** Skipped when the prompt names at least two and asks for no
   more. Otherwise:
   - Search for rankings and round-ups within the stated limits.
   - From each page, extract the options it recommends, each with a quote.
   - Code counts how many separate sites back each option. Pages from one site
     count once.
   - One model call merges spellings of the same option and picks the list. It can
     only pick from the extracted options. Code rejects any other name.
   - Options you named are always kept, up to 12. If you name more, the first 12 are used
     and the report says so.
3. **Choose properties.** Yours first, then the model's suggestions up to the
   depth's limit. Each has a name, what to look for, which way is better (higher,
   lower, or a judgement) and a weight from 1 to 5.
4. **Your check.** The run pauses (section 8.2).
5. **Research.** Each alternative is searched and read, four at a time. One model
   call per page extracts all properties as `{value, quote}`. A quote that is not
   in the page is discarded.
6. **Fill gaps.** Alternatives with empty cells get another search aimed at those
   properties, for the depth's number of rounds.
7. **Score.** Section 7.3.
8. **Write.** Section 7.4.

### 7.2 Cells

| State | Meaning | Shown as |
|---|---|---|
| Agreed | two or more sites give the same value, or values that fit each other | value |
| Single | one site gives it | value, "1 source" |
| Conflict | pages give values that do not fit each other | chosen value and the others |
| Missing | no checked quote was found | "Not found" |

Values that differ in more than case, spacing or the grouping of digits go to one model
call per alternative. It chooses among the extracted values, by index, so it cannot write
a new value. In the same answer it says which others mean the same as the chosen one or
fit with it: "4-star" and "4/5", or "456 litres" and "up to 456 litres". Values that a
reader could not both believe differ, and so does a value in doubt. Code never puts two
values together that each hold numbers and have none in common.

When all values fit, the cell is Agreed or Single, by the number of sites. Otherwise it is
a Conflict: the pages of the values that fit back the chosen one, and the rest stay
visible. The stored cell keeps which values belong together, so that everything that reads
the file shows the same.

A name is searched for as it is written: "PostgreSQL 16" is not found in "PostgreSQL
16.4". An option named by its major version gets fewer cells, because a missing value is
better than one of another version.

### 7.3 Scoring

- One model call per property sees every alternative's value side by side and
  scores each from 0 to 10.
- Code computes the total: the weighted average over the cells that have a score.
- A missing cell has no score and is left out of the average. The alternative
  shows its **coverage**: the weight of its filled cells over the total weight.
- An alternative under 50% coverage is listed but cannot be the recommendation.
- Equal totals to one decimal place are reported as a tie.
- Code writes the sentence that recommends, from the ranking. A final model call gives
  reasons for it, each for one alternative and with a source, up to three "best if you
  care most about ..." picks, and pros and cons. It cannot change the ranking. The
  report lists the reasons. One that speaks for an alternative that is not at the top,
  or cites a source that does not exist, is left out.

Changing a weight in the viewer re-ranks at once, with no model call, because the
per-property scores are stored. It does not rewrite the report.

### 7.4 Report layout

1. `## Topic`
2. `## Executive Summary` - the recommendation, and who should pick something else
3. `## Ranking` - rank, alternative, score, coverage
4. `## Comparison Table` - properties down, alternatives across
5. `## Alternatives` - for each: pros, cons, notable gaps
6. `## How the list was chosen` - what "top" meant, sites behind each option,
   options considered and left out
7. `## Conflicts and gaps`
8. `## References Index`

Above five alternatives the table splits into blocks of five, properties repeated,
so it fits a page when exported.

### 7.5 Running it again

`/research update <name>` keeps the approved alternatives and properties and
refreshes the values. To compare a different set, create a new item.

## 8. Tracker

### 8.1 Stages

1. **Prepare.** Load the newest snapshot. If there is none, this is the first
   edition.
2. **Agree what to watch** (first run only). The model proposes what counts as an
   item ("model release", "price change") and up to five details to record for each
   ("version", "price", "status"). The run pauses for your check. The answer is
   kept for every later run, so editions stay comparable.
3. **Search.** Runs fresh every time. The stored-source shortcut is off here.
4. **Extract items.** From each page: title, details, date and a quote. The model
   sees the earlier items' ids and titles and says which one each item matches.
   Code first matches identical titles, rejects unknown ids, and allows each
   earlier item one match. It refuses a match when each title has a number that the
   other lacks. One more model call may then say that a new title is another wording
   of an earlier item or of another new one, but never for two titles of one page.
   CORPA lists these merges.
5. **Re-check.** Each earlier item with no match is looked up again (section 5): the
   least recently checked first, then the longest unconfirmed.
6. **Compare and write.**

### 8.2 The check, for comparisons and first-time trackers

- The run waits 5 minutes, then continues with its own list.
- The first edit stops that clock. Your changes are never cut off.
- Runs with nobody watching do not pause: the CLI, HTTP and schedules.
- `--no-review` turns the pause off.

### 8.3 What each heading means

| Heading | Rule |
|---|---|
| **Added** | Matches no earlier item. If its date is before the last edition, it says "first reported on (date)". |
| **Changed** | At least one recorded detail has a different value, with a quote for the new one, and the two cannot both be true. Different wording, or more or less detail, is not a change. |
| **Removed** | A page read in this run, in the search or a re-check, says it ended, was withdrawn or was replaced, with a quote. A dead page is not evidence. An end whose own day is after the day of the edition is not one yet: the page confirms the item until that day, unless another page says it ended or it had ended before, and the end is listed in the CORPA companion. Other days in the quote, such as the last day of support, do not matter. When the reply gives no readable day, or one that the quote does not name, the end counts unless the quote gives only later dates. |
| **Not confirmed this time** | Not found and no evidence either way. Carried forward, with the number of editions it has been unconfirmed. |
| **Unchanged** | Counted, not listed. |

Details are compared after ignoring case, spacing and end punctuation. For what
still differs, one model call may rule that the earlier and the new value can both be true:
the same in other words ("$20" and "from 20 USD"), or with more, less or another part of
the detail ("March 2027" and "31 March 2027"). A change is one where the earlier value is
wrong now ("7,500" to "9,000" for the same thing, "open" to "closed"). The model can only
turn a change into no change, and the recorded value stays. Two values that each hold
numbers and have none in common are always a change. "7.5k" and "7,500" are the same number.

A removed item stays in the snapshot as ended, so it cannot come back as Added. If
it does return, it is Changed, with "is back".

The dates of the pages decide which one to believe. A value from a page without a date
counts as old as the day of its edition. A page without a date that said an item ended,
and was overruled, does not count again. An end that a page announced for a later day counts
from that day, so a page from before it that reports the item as live does not hold it back.

### 8.4 Newsletter layout

`UPDATE-<edition>.md`:

1. Title and period: "What's new in AI models: 14 to 22 December 2026"
2. One opening paragraph, then up to three highlights
3. `## Added`
4. `## Changed` - each with before and after
5. `## Removed` - each with the reason
6. `## Not confirmed this time`
7. One line: "24 other items are unchanged."
8. `## References`

Code writes all of it from the finished lists, the title, opening and highlights too.
The model only picks up to three entries that matter most, by number.
An edition with no changes says so and is still written.

The first run writes the current view and a snapshot. It writes no newsletter,
because there is nothing to compare with.

Every run also writes `RESEARCH-<date>.md`, the current view: each live item with its
details, dates and links, then ended items. Code renders it from the snapshot, with no
extra model call. The Report tab, Ask and export work on it.

### 8.5 When a run goes wrong

| Case | Result |
|---|---|
| No page could be read, because searches or pages failed | The run fails. No snapshot, and the last edition stays current. |
| Pages were found, but none inside the `--age` span | A quiet edition (section 5, Time span). |
| Time or the re-check limit runs out | The remaining items are "Not confirmed", never "Removed". They do not count as a miss, and are first in line next time. |
| Stopped by you | Nothing is written. |
| The newest snapshot cannot be read | The run stops and names the file. It does not start over as a first edition. |

### 8.6 Turning a report into a tracker

Added on 2026-12-23 at the user's request.

`/research update <name> --type track` makes a finished Report the starting edition of
a tracker, in the same item.

1. **Agree what to watch**, as on any first run, with the pause for your check.
2. **Read the report's own pages.** Items are extracted from the page texts kept in the
   project's source vault, with the usual quotes. The vault keeps a page for 30 days. A
   vault copy counts only if it is the one the report was made from: a copy captured
   again later would hold later news. For any other page the text saved in `sources/` is
   used. That text can be a model's summary, so the first newsletter then says that some
   quotes may be a summary's words. Nothing is searched or fetched for this step. The
   result is a snapshot dated the day of the report.
3. **Run as a second edition.** Search, re-check, compare and write as usual, so this run
   already writes a newsletter. It says "Compared with the report of 1 December 2026."

Rules:

- No limit on items applies to step 2: an item left out there would be Added later,
  falsely. `--age` does not apply to it either.
- Topic, depth, `--age`, site filters, models and tags carry over from the report. Options
  only a report has are dropped, and the run's log names them. `--property` and
  `--no-review` can be given with `--type track`.
- The report is kept. A run on a later day writes a new `RESEARCH-<date>.md` beside it. A
  run on the same day first copies the report to `REPORT-<date>.md`, which is never
  overwritten and never taken for the item's current report.
- Every newsletter and every current view of such a tracker refers to the original report,
  under the topic: "Started from the standard report of 1 December 2026", linked to its
  file (`RESEARCH-<date>.md`, or `REPORT-<date>.md` after a same-day run). Each snapshot
  carries the report's date and file name, so later editions keep the reference. If the
  file is gone the line stays, without a link. An exported document has the line without a
  link, because the file is not beside it.
- Until the first newsletter is written the item stays a Report. A stopped or failed run
  leaves its type, its report and its recorded command as they were.
- After it, `/research update <name>` and schedules run the tracker.
- A report with no saved web page text, or from which no item can be read, is refused with
  the advice to start a tracker under a new name.
- Only Report to Tracker is possible. Any other change of type is refused. `--type track`
  on a tracker is an ordinary update.
- The first newsletter can list as Added something the report's pages did not state
  plainly. It says so in one line.

## 9. Screens

All built from `codemason_gui::material`. The new parts are a choice card
(`material::choice_card`) and a comparison grid.

### 9.1 Create

```
+--------------------------------------------------------------+
| Create research                                              |
|                                                              |
| +------------------+ +------------------+ +----------------+ |
| | (o) Report       | | ( ) Comparison   | | ( ) Tracker    | |
| | What is known    | | Which option     | | What changed   | |
| | about a topic    | | should I choose  | | since last run | |
| +------------------+ +------------------+ +----------------+ |
|                                                              |
| Topic                                                        |
| [ compare the top 5 small SUVs on the market in the UK     ] |
| Looks like a comparison.  [Switch to Comparison]             |
|                                                              |
| Depth    [ Shallow |  Standard  | Deep ]                     |
| For 5 alternatives: up to 23 searches and 52 pages.          |
| Web search stops at 5 min.                                   |
|                                                              |
| Published [ Last 6 months         v ]                        |
| Since 25 June 2026. Pages without a date are left out.       |
|                                                              |
| v Options                                                    |
|   Alternatives   [Ford Puma x] [add...]                      |
|   Properties     [boot size x] [add...]                      |
|   [ ] Also search this project's files      (Report only)    |
|   Name           [ small-suvs-uk ]                           |
|                                                              |
|                                  [Cancel]  [Start research]  |
+--------------------------------------------------------------+
```

- The type hint is a suggestion from words in the topic ("compare", " vs ",
  "top 5", "best"; "what's new", "track", "changes"). It never switches by itself.
- For a tracker, Alternatives is hidden and Properties reads "Details to record".
- The line under Depth comes from the depth table, plus any number in the topic.
- Published shows for every type and starts at "Any time". The choices are the last 7 days,
  30 days, 3 months, 6 months, 1 year, and Custom, which takes a span such as `45d`. The
  line under it shows the cut-off date, and is hidden for "Any time".
- For a tracker with a schedule longer than the span, the Schedule form warns: "This runs
  monthly but reads only the last 7 days."
- The Advanced tabs go. Section 12 covers the typed options.

### 9.2 Check the list

```
+--------------------------------------------------------------+
| Check the comparison                                         |
| "Top" here means: best-selling in the UK, 2026               |
|                                                              |
| Alternatives                                                 |
|   Ford Puma        named by 6 sites                      [x] |
|   Nissan Juke      named by 5 sites                      [x] |
|   [+ Add alternative]                                        |
|   Also seen: [Seat Arona +] [Skoda Kamiq +]                  |
|                                                              |
| Properties                      Better       Importance      |
|   Price from                    [Lower  v]   [* * * * *] [x] |
|   Boot space                    [Higher v]   [* * * - -] [x] |
|   [+ Add property]                                           |
|                                                              |
| Continues with this list in 4:12   [Stop run]  [Continue]    |
+--------------------------------------------------------------+
```

After the first edit the last line reads "Waiting for you."

### 9.3 Progress

One card in the transcript, as now, with one row per piece of work.

Comparison:

```
 (o) Comparison: small-suvs-uk              Standard   [Stop]
 [v Understand]-[v Find options]-[v Your check]-[o Research]-
 [ Fill gaps]-[ Score]-[ Write]

 Step 4 of 7: researching 5 alternatives               3m 12s
   Ford Puma      done       6 pages   [########] 8 of 8
   Nissan Juke    reading    4 pages   [#####   ] 5 of 8
   Kia Niro       searching  1 page    [        ] 0 of 8
   MG ZS          waiting
 38 pages read - 2 failed - 1 conflict

 Now: reading autocar.co.uk
 > 41 steps
```

Tracker:

```
 (o) Tracker: ai-models                     Standard   [Stop]
 [v Prepare]-[v Search]-[v Items]-[o Re-check]-[ Compare]-[ Write]

 Step 4 of 6: re-checking items not seen this time     2m 05s
 [############        ] 7 of 11
 31 pages read - 26 matched - 4 new - 7 re-checked
```

Rules that keep the feedback honest:

- Bars show counted work (pages, cells, items). There is no invented percentage and
  no guessed finish time.
- After 20 seconds with no event, the "Now" line says what the run is waiting for:
  "Waiting for the model: scoring Boot space (34 s)".
- A failed page or alternative shows on its row. The run carries on.
- The status-bar chip shows the same step: "Research: 4 of 7".

When it finishes:

| Type | Summary line | Buttons |
|---|---|---|
| Report | "20 findings from 145 sources" | Open report, Build deck, Open folder |
| Comparison | "Best: Ford Puma, 8.1 of 10. Next: Kia Niro, 7.8" | Open comparison, Open folder |
| Tracker | "4 added, 2 changed, 1 removed, 3 not confirmed" | Open newsletter, Schedule, Open folder |

### 9.4 Viewer

A **Comparison** tab opens first for a comparison:

```
 Rank  Alternative   Score  Coverage |  Importance
  1    Ford Puma      8.1     100%   |  Price       [* * * * *]
  2    Kia Niro       7.8      88%   |  Boot space  [* * * - -]

               Ford Puma       Kia Niro         Nissan Juke
 Price from    26,000 GBP      29,000 GBP !     Not found
 Boot space    456 l           451 l            422 l
```

- `!` marks a conflict. Choosing a cell shows each value, its quote and its link.
- Changing importance re-ranks at once. A "Reset" button returns the saved weights.

An **Updates** tab opens first for a tracker: editions on the left, newest first,
and the chosen newsletter on the right. Export writes the document that is open.

The Report, Sources, Ask and Table tabs stay.

### 9.5 List

The table gains a **Type** column and a filter chip for each type. A tracker row
shows its last edition's counts ("+4, 2 changed, -1"). Items from before this
change are Reports, including those made with `--mode competitive`.

## 10. Files

Everything stays in `research/<name>/`.

| File | Report | Comparison | Tracker | Rewritten? |
|---|---|---|---|---|
| `RESEARCH-<date>.md` | yes | yes | full current view | same day only, as now |
| `CORPA-<date>.md` | yes | search log, dropped quotes | same | same day only, as now |
| `sources/web-NN.md` | yes | yes | yes | every run, as now |
| `plan.json` | - | approved list and properties | what to watch | no: written once, when the list is settled, with or without a review |
| `COMPARISON-<date>.json` | - | cells, quotes, scores | - | same day only |
| `SNAPSHOT-<edition>.json` | - | - | every item | never |
| `REPORT-<date>.md` | - | - | the report it began as, when turned into a tracker the same day | never |
| `UPDATE-<edition>.md` | - | - | newsletter | never |

- An edition is the date, then `-2`, `-3` for more runs that day. Order is by date
  and then number, so `-10` follows `-9`.
- Comparison cells, snapshots and newsletters hold their own quotes and links.
  Overwriting `sources/` cannot change what an older edition says.
- A newsletter's frontmatter holds its counts, so the list can show them without
  reading the whole file.
- The report's frontmatter gains `type: report|compare|track`. A missing line
  reads as report.

## 11. Commands and API

```
/research create <name> <topic> [--type report|compare|track]
                 [--depth shallow|standard|deep] [--age <span>]
                 [--alternative <name>]... [--property <text>]... [--no-review]
/research update <name> [--type track [--property <text>]... [--no-review]]
/research export <name> [--format pdf|docx|html] [--update]
```

- `cdmn research create` takes the same flags. `POST /research` takes `type`,
  `alternatives` and `properties`, next to the `max_age` it already has.
- `--alternative` needs `--type compare`. `--property` needs compare or track.
- Comparison and Tracker honour the flags that steer searching and reading: `--age`, the
  site filters, `--papers`, `--use-pdf` (no longer needed, section 5), `--web-time`, `--max-search-calls`, the fetch and
  retry settings, models, tags and collection.
- They refuse, by name, the flags that steer only the report pipeline: `--mode`, `--tier`,
  `--format`, `--iterations`, `--chapter-count`, `--template`, `--brief`, `--review-plan`,
  `--clarify`, `--max-queries`, `--max-findings`, `--from-url`, `--from-file` and local
  sources. If one of these comes from a collection's defaults instead, it is ignored and
  the run's log says so.
- `/research continue` is refused for these two types and points to `/research update`,
  which reuses the settled list.
- `--update` exports a tracker's newest newsletter.
- `/research schedule` works as now. For a tracker the alert uses the newsletter's
  counts and opens `UPDATE-<edition>.md`, and no `CHANGES-<date>.md` is written.
- Comparison and Tracker need a model. With none selected the run is refused before
  it searches. A Report keeps its no-model fallback.

## 12. What happens to the old options

- They are off the Create screen and still work when typed. `/research help` lists
  them under "Expert options".
- Recorded commands replay as before, with two intended differences: a recorded
  `--depth shallow` runs the smaller shallow run, and a recorded `--depth deep` with no
  time limit of its own may search for 10 minutes, not 3.
- `--mode competitive` keeps its old behaviour, including the placeholder names. Its
  help text points to `--type compare`.
- Removing the old paths is a later decision, once saved items no longer use them.

## 13. Code structure

```
crates/codemason-research/src/recipe/
  mod.rs         Recipe dispatch and the context a recipe is given
  kind.rs        ResearchKind, RecipeOptions
  depth_plan.rs  the section 5 tables
  events.rs      stages, rows and counts for the card
  setup.rs       plan.json and the review gate
  model.rs       ask for JSON, retry once, report what was waited for
  evidence.rs    quote-checked values with their page
  report.rs      progress stages for the existing pipeline
  compare/       understand, discover, cells, score, render, mod
  track/         items, snapshot, recheck, diff, render, mod
```

- Rules (counting, matching, scoring, diffing, rendering) are pure functions. Model
  and web calls stay in the stage that needs them, behind `AskModel` and
  `WebGatherer`, so tests use stubs.
- `session.rs` is split by moving code, with no behaviour change: configuration,
  events, the supervisor path, gathering and synthesis each get a file in
  `session/`.

**Untrusted text.** Pages can contain instructions aimed at the model. Page text is
fenced with `neutralise_fenced_body`. Names and values taken from pages are cleaned
with `sanitize_inline` and capped: 80 characters for a name, 200 for a value. No
model reply is used as a file name, URL or command.

## 14. Success checks

1. "compare the top 5 small SUV vehicles on the market in the uk" produces five
   named cars, each backed by at least one site, with no typing beyond the topic.
2. Every filled cell opens a quote that is in the captured page.
3. A tracker run twice on the same stub pages reports no changes.
4. A tracker whose second run loses a page reports "Not confirmed", not "Removed".
5. On the same stub web, pages read grow from shallow to standard to deep for Comparison
   and Tracker. For Report, shallow reads fewer than standard, and deep runs more than one
   round of searches.
6. Every invocation recorded under `research/` still parses.
7. During a run the card is never silent for more than 20 seconds without saying
   what it is waiting for.

8. With `--age`, no page outside the span backs a finding, cell or new item, for all three
   types. The one exception is an earlier tracker item's own page.

Checks 2 to 8 are automated tests. Check 1 also needs one live run with a real model
and search key, because a stub cannot show that real pages give good options.

## 15. Calls made in this design

These were not discussed. Change any of them at approval.

- "Top" means *most often recommended* when the prompt does not say.
- At most 12 alternatives, and 50% coverage to be recommended.
- `/research update` keeps a comparison's approved list.
- The first tracker run produces no newsletter, unless it starts from a report (8.6).
- A tracker watches at most five details per item, and never drops an earlier item.
- `--age` is a span counted back from each run, not a pair of fixed dates. A tracker still
  re-reads its earlier items' own pages when they are older than the span.
- `/research continue` does not apply to Comparison or Tracker.
- Report-only flags are refused when typed, and ignored when a collection supplies them.
- Expert options leave the dialog completely. There is no Advanced section.
- All the numbers in section 5 beyond today's defaults.
