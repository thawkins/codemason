---
status: draft
---
# Manual Test Plan: Meta-Tools, Lazy Tool Loading and the Tool Table

Manual verification for [`SPEC.md`](SPEC.md) / [`PLAN.md`](PLAN.md). Each case
names the acceptance criteria or requirements it settles. Nothing here is
automated test code: every case is performed by a person driving the GUI and
reading what it shows.

## Prerequisites

1. **Build.** A debug build of codemason with this feature implemented: run
   `cargo build` so the binary is at `target/debug/cdmn`. The GUI is the default
   frontend.
2. **Provider.** One working provider and model, with the model's context window
   known. Open the **Model** picker (the model chip in the ribbon) and note the
   context window it prints; TC-008 reasons about a percentage of it.
3. **A scratch project.** Do not run these tests inside the codemason repository
   itself.
   ```bash
   mkdir -p ~/metatools-test/.codemason
   cd ~/metatools-test
   printf 'hello\n' > alpha.txt
   printf 'world\n' > beta.txt
   printf '%%PDF-1.4\n' > not-really.pdf
   git init -q && git remote add origin https://github.com/acme/scratch.git
   git add alpha.txt beta.txt && git -c user.email=t@e -c user.name=t commit -qm init
   ```
   The `origin` is deliberately a GitHub URL and the project is a real checkout,
   so the GitLab tools are the forge-withheld family (`not sent`) in every case
   below.
4. **Config A - the default registry only.** `~/metatools-test/.codemason/codemason.json`
   holds your provider block and `"defaultAgent": "coder"` and **no** `mcp`
   entry. With this file `/tools list` reports **157** built-in tools. Use
   Config A for TC-001..TC-015 and TC-018..TC-020.
5. **Config B - the stub MCP server (TC-016, TC-017).** Needed to exercise long,
   malformed and empty descriptions and an `mcp:*` section. Create
   `~/metatools-test/mcp_stub.py`:
   ```python
   #!/usr/bin/env python3
   import json, sys
   def send(obj):
       sys.stdout.write(json.dumps(obj) + "\n"); sys.stdout.flush()
   for line in sys.stdin:
       line = line.strip()
       if not line:
           continue
       msg = json.loads(line)
       method = msg.get("method")
       if method == "initialize":
           send({"jsonrpc": "2.0", "id": msg["id"], "result": {
               "protocolVersion": "2024-11-05",
               "capabilities": {"tools": {}},
               "serverInfo": {"name": "stub", "version": "1.0"}}})
       elif method == "tools/list":
           send({"jsonrpc": "2.0", "id": msg["id"], "result": {"tools": [
               {"name": "stub_long",
                "description": "First sentence about pipes.\nA second sentence mentions a|b and\ttabs. " + "Padding word " * 40,
                "inputSchema": {"type": "object", "properties": {}}},
               {"name": "stub_empty", "description": "",
                "inputSchema": {"type": "object", "properties": {}}},
               {"name": "stub_plain", "description": "A short ordinary description.",
                "inputSchema": {"type": "object", "properties": {}}}]}})
       elif "id" in msg:
           send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
   ```
   Smoke-test it before using it:
   ```bash
   printf '{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n' | python3 mcp_stub.py
   ```
   It must print one JSON line naming `stub_long`, `stub_empty` and
   `stub_plain`. Then add the server to Config B:
   ```json
   {
     "defaultAgent": "coder",
     "mcp": { "stub": { "type": "stdio", "command": "python3", "args": ["mcp_stub.py"] } }
   }
   ```
   (with your own provider block). With Config B `/tools list` reports **160**
   tools - 157 built-in plus the three `mcp_stub_*` tools - and has one
   `mcp:stub` section.
6. **Lazy mode off to start.** No `tools.lazy_load` key in
   `~/metatools-test/.codemason/codemason.json` or
   `~/.config/codemason/codemason.json`:
   `grep -n "lazy_load" ~/metatools-test/.codemason/codemason.json ~/.config/codemason/codemason.json`
   should find nothing (or the file should not exist).
7. **Baseline figures.** Launch `cdmn` in `~/metatools-test` with Config A, send
   `hello`, open the **Context** panel (`Alt+C` or the `Context` tab in the left
   column) and note (a) the tool-definitions token figure and (b) the total used
   figure. TC-002 compares against them.

## Test Cases

### TC-001 — Lazy mode `off` keeps the old behaviour, and the table shows only `sent` / `not sent`

- **Settles:** AC-1, FR-012, FR-041 (off clause).
- **Preconditions:** Prerequisites with Config A, lazy mode off.
- **Steps:**
  1. Launch `cdmn` in `~/metatools-test`.
  2. In the prompt field type `hello` and press `Enter`; wait for the reply.
  3. Open the **Context** panel (`Alt+C`) and compare the tool-definition figure
     with Prerequisite 7.
  4. In the prompt field type `/tools list` and press `Enter`.
  5. Read the transcript: the top line, the summary line, a section header, and
     the Status column of three rows - `Bash`, `git_log`, `gitlab_list_issues`.
  6. Type `/tools lazy show` and press `Enter`.
- **Test data:** `hello`, `/tools list`, `/tools lazy show`.
- **Expected results:**
  - Step 3: the tool-definition figure equals the baseline exactly (nothing
    added or removed for the `off` mode).
  - Step 5: the reply opens with `Tools (157 total):`, then a summary line
    reading `157 tools - 149 sent, 8 not sent` (the two numbers may differ by
    your agent's allowlist; there is no `pinned`, `loaded` or `deferred` word in
    it).
  - `Bash` reads `sent` in the ordinary text colour, `git_log` reads `sent`,
    `gitlab_list_issues` reads `not sent` in the error (red) colour.
  - Step 6: `Mode: off`, and no deferred/loaded counts.

### TC-002 — `/tools lazy on` persists, survives a restart, and shrinks the standing request

- **Settles:** AC-2, AC-8, FR-002, FR-003, FR-012, FR-017, NFR-001.
- **Preconditions:** TC-001 done; note the Prerequisite 7 baseline figure.
- **Steps:**
  1. In the prompt field type `/tools lazy on` and press `Enter`.
  2. Read the status line and the reply.
  3. Inspect the config file the GUI loaded (project
     `~/metatools-test/.codemason/codemason.json` when it carries a `tools`
     section, otherwise `~/.config/codemason/codemason.json`):
     `grep -n -A4 lazy_load <that file>`.
  4. Quit the GUI (ribbon **File > Quit** or `Ctrl+Q`) and relaunch `cdmn` in
     `~/metatools-test`.
  5. Type `/tools lazy show` and press `Enter`.
  6. Send `hello`, open the **Context** panel and read the tool-definition
     figure.
  7. Type `/tools list` and scroll to the `pdf_read` and `gitlab_list_issues`
     rows.
- **Test data:** `/tools lazy on`, `hello`, `/tools lazy show`, `/tools list`.
- **Expected results:**
  - Step 1 appends one status line naming mode `on`; the status bar shows
    `tools lazy`.
  - Step 3 shows `"lazy_load": { "mode": "on" }`, no other key rewritten.
  - Step 5 reports `Mode: on` after the restart.
  - Step 6's tool-definition figure is **at most 25%** of the Prerequisite 7
    baseline.
  - Step 7: the header still reads `Tools (157 total):`; the `pdf_read` row reads
    `deferred` in the warning (amber/yellow) colour; `gitlab_list_issues` still
    reads `not sent` in red.

### TC-003 — Search, load and call a tool in one turn

- **Settles:** AC-3, FR-005, FR-006, FR-007.
- **Preconditions:** TC-002 done (mode `on`), a new session in
  `~/metatools-test`.
- **Steps:**
  1. In the prompt field type
     `Find out what tools can read a PDF and then read not-really.pdf` and press
     `Enter`.
  2. Watch the transcript as the turn runs; expand each tool call row.
  3. After the turn ends, run `/tools list` and scroll to the `pdf_read` and
     `pdf_write` rows.
- **Test data:** the prompt above; the file `not-really.pdf` in the project root.
- **Expected results:**
  - A `tool_search` call whose result lists candidates with names, bundle names
    and one-line descriptions, and **no parameter schema**.
  - Exactly **one** `load_tools` call naming the bundle `pdf` (or the two
    tools), its result naming `pdf_read`/`pdf_write` as loaded.
  - `pdf_read` is called in the same turn (it may fail because the file is not a
    real PDF; the point is that it is *called*, not refused as unknown).
  - `/tools list` shows `pdf_read` and `pdf_write` as `loaded`.

### TC-004 — Re-loading a loaded tool is a no-op

- **Settles:** AC-5, FR-019.
- **Preconditions:** TC-003 done in the same session (`pdf_read` is loaded).
- **Steps:**
  1. Type `Call the load_tools tool with bundles ["pdf"] again, then say what it reported.`
     and press `Enter`.
  2. Expand the `load_tools` call's result.
  3. Run `/tools list` and compare the `pdf_read` row with TC-003.
- **Test data:** the prompt above.
- **Expected results:**
  - The result reports the PDF tools as `already loaded` and `appended: 0`.
  - No duplicate row appears; `pdf_read` still reads `loaded` and sits in the
    same section.

### TC-005 — A load preserves the tool-array prefix and does not touch the system prompt

- **Settles:** AC-4, FR-008, FR-009, NFR-002.
- **Preconditions:** lazy mode `on`; a fresh session.
- **Steps:**
  1. Add `"tools": { "wire_trace": true }` to
     `~/metatools-test/.codemason/codemason.json` (keep the existing
     `lazy_load` entry) and restart `cdmn`.
  2. In a new session send `Load the git bundle, then run git_status.`
  3. Open `~/metatools-test/target/temp/wire-trace/` (or
     `target/temp/wire-trace/` under the directory `cdmn` was started in) and
     identify the session's `<session>-<step>.json` files: the step carrying the
     `load_tools` call and the step after it.
  4. Compare the two files' `tools` arrays and their `system` field (a JSON diff
     tool, or `python3 -c` over the two files).
- **Test data:** the prompt above; the step JSON files.
- **Expected results:**
  - The later step's `tools` array **begins with** the earlier step's array
    byte-for-byte (same order, same content).
  - The only difference is appended entries at the **end**: the git bundle's
    tools in alphabetical order.
  - The `system` field of both steps is byte-identical.
  - Remove `"wire_trace": true` afterwards.

### TC-006 — A deferred tool that was never loaded is refused

- **Settles:** AC-7, FR-020.
- **Preconditions:** lazy mode `on`; a fresh session with no `git` bundle loaded.
- **Steps:**
  1. Type `Call git_status right now without loading anything.` and press
     `Enter`.
  2. Expand the tool call row.
- **Test data:** the prompt above.
- **Expected results:**
  - `git_status` is refused, not executed: the result names the bundle `git` and
    the `load_tools` call that would make it callable (e.g.
    `load_tools {"bundles": ["git"]}`).
  - `/tools list` still shows `git_status` as `deferred`.

### TC-007 — `load_tools` refuses what the session cannot call

- **Settles:** AC-6, FR-010.
- **Preconditions:** lazy mode `on`; the GitHub `origin` from Prerequisite 3.
- **Steps:**
  1. Type `Call the load_tools tool with tools ["github_list_issues", "gitlab_list_issues", "no_such_tool"] and report each result.`
     and press `Enter`.
  2. Expand the `load_tools` result.
  3. Run `/tools list` and inspect the `github_list_issues`, `gitlab_list_issues`
     and `git_status` rows.
- **Test data:** the prompt above.
- **Expected results:**
  - The call fails and names the offending entries: `gitlab_list_issues`
    because the checkout is on GitHub, `no_such_tool` because it is not
    registered.
  - Nothing at all is appended: `/tools list` shows `git_status` and
    `github_list_issues` still as `deferred` (or as they were before) and no row
    has become `loaded`.
  - The GitLab rows still read `not sent` in red.

### TC-008 — `auto` chooses once and stays chosen

- **Settles:** AC-9, FR-013.
- **Preconditions:** lazy mode `off`; the model's context window from
  Prerequisite 2 (call it W tokens).
- **Steps:**
  1. Type `/tools lazy auto:1` and press `Enter`; confirm `/tools lazy show`
     reports `Mode: auto` with threshold `1`.
  2. Send `hello` in a fresh session; open the **Context** panel and record the
     tool-definition figure; run `/tools lazy show`.
  3. Type `/tools lazy auto:100`, start a **new** session, send `hello`, record
     the tool-definition figure and run `/tools lazy show`.
  4. In that same session send `hello` twice more, running `/tools lazy show`
     after each.
- **Test data:** `/tools lazy auto:1`, `/tools lazy auto:100`, `hello`.
- **Expected results:**
  - Threshold 1%: the session defers - the tool-definition figure matches
    TC-002's lazy figure and `/tools lazy show` reports deferred counts.
  - Threshold 100%: nothing exceeds the whole window, so the session stays eager
    - the figure matches Prerequisite 7 and no `tool_search`/`load_tools` is
    advertised.
  - Step 4: the counts do **not** change between turns 1, 2 and 3 of the same
    session - the choice is taken at the first request and never flips.

### TC-009 — `always_load` pins a bundle, and the table says `pinned`

- **Settles:** AC-11, FR-011, FR-017, FR-041.
- **Preconditions:** lazy mode `on`; no session running.
- **Steps:**
  1. Edit `~/metatools-test/.codemason/codemason.json` so the tools block reads
     `"tools": { "lazy_load": { "mode": "on", "always_load": ["git"] } }` (keep
     any other keys).
  2. Launch `cdmn` in `~/metatools-test` and start a new session.
  3. Type `Run git_status.` and press `Enter`.
  4. Run `/tools list`; find the `git` section and read its header and the
     `git_status` row's Status cell.
  5. Run `/tools lazy show`.
- **Test data:** `"always_load": ["git"]`; `Run git_status.`.
- **Expected results:**
  - `git_status` is dispatched immediately with **no** `load_tools` call.
  - Step 4: the section header reads `git - 19 tools` (the git family's count),
    `git_status` sits inside it, and its Status cell reads `pinned` in the muted
    colour; the summary line counts the git tools under `pinned`.
  - Step 5 lists `git` among the pinned bundles and includes them in the
    advertised count.
  - Editing the key to `"always_load": ["no_such_bundle"]` and restarting does
    **not** fail the session: one warning is logged and the session starts
    normally.

### TC-010 — A resolution failure fails open with one warning

- **Settles:** AC-10, FR-014.
- **Preconditions:** lazy mode `on`; a config that is valid JSON with an invalid
  mode value.
- **Steps:**
  1. Put `"tools": { "lazy_load": { "mode": "sometimes" } }` in
     `~/metatools-test/.codemason/codemason.json` and launch `cdmn` there.
  2. Note any load error or warning at startup or on the first request.
  3. Send `hello`, open the **Context** panel.
  4. Restore `"mode": "on"`.
- **Test data:** the invalid mode `"sometimes"`.
- **Expected results:**
  - The session still starts and answers `hello` - the turn is not aborted.
  - Exactly **one** warning line names the failure and states the session fell
    back to the eager (full) tool set.
  - The tool-definition figure equals the Prerequisite 7 baseline.
  - After restoring the valid value and restarting, lazy mode works again with
    no warning.

### TC-011 — Counts agree between the Context panel, `/tools lazy show`, `tool_info` and the table

- **Settles:** AC-12, FR-018, FR-035, FR-041.
- **Preconditions:** lazy mode `on`; a fresh session; one bundle loaded (run the
  TC-005 prompt `Load the git bundle, then run git_status.`).
- **Steps:**
  1. Open the **Context** panel (`Alt+C`) and read the tool partition's
     advertised count, deferred count and tool token figure.
  2. Run `/tools lazy show` and read its counts.
  3. Type `Call tool_info and report the advertised and deferred tool counts.`
     and press `Enter`; expand the result.
  4. Run `/tools list` and read its summary line; add up the section headers'
     row counts; count the rows whose Status cell reads `deferred`.
- **Test data:** the prompt above, `/tools list`, `/tools lazy show`.
- **Expected results:**
  - The advertised count is the same number in the Context panel,
    `/tools lazy show`, `tool_info`, and the `/tools list` summary line (the
    `sent` + `pinned` + `loaded` figures).
  - The deferred count is the same in the Context panel, `/tools lazy show` and
    `tool_info`, and equals the number of `deferred` rows in the table (the
    `not sent` rows may be reported separately; if they are, the number is the
    `deferred` rows only and says so).
  - The section headers' row counts sum to the summary line's total (157).
  - The Context panel's tool token figure counts only the advertised
    definitions: it grew by roughly the git bundle's size when the bundle was
    loaded and is far below the Prerequisite 7 baseline.

### TC-012 — `deferred` and `not sent` are visibly distinct in the GUI

- **Settles:** FR-017, FR-037.
- **Preconditions:** lazy mode `on`; Config A; a fresh session.
- **Steps:**
  1. Run `/tools list`.
  2. Scroll to the `pdf` section and to the `gitlab` section.
  3. Note the colour of the Status chip and of the tool name on three rows:
     `Bash`, `pdf_read`, `gitlab_list_issues`.
- **Test data:** `/tools list`.
- **Expected results:**
  - `Bash` (`sent`) is in ordinary text colour with a plain status word.
  - `pdf_read` (`deferred`) is shown in the warning (amber/yellow) colour and
    its chip says `deferred`.
  - `gitlab_list_issues` (`not sent`) is still red and its chip says
    `not sent`.
  - Loading a bundle changes only its rows' status to `loaded` (muted), with no
    other row's colour changing.

### TC-013 — `/tools list` reads as a grouped, four-column table

- **Settles:** FR-034, FR-035, FR-037.
- **Preconditions:** Prerequisites with Config A; lazy mode either way (this case
  checks layout, not statuses).
- **Steps:**
  1. In a fresh session type `/tools list` and press `Enter`.
  2. Read the top of the reply: the header line and the line under it.
  3. Read the first column headings of the table.
  4. Read the first four section headers and the order of the sections down the
     table.
  5. Pick two sections (for example `file` and `git`) and check their rows are in
     alphabetical order.
  6. Check the row height of ten rows anywhere in the table.
- **Test data:** `/tools list` with no argument.
- **Expected results:**
  - The reply opens with `Tools (157 total):`, then one summary line that does
    **not** start with `Tools (` and reads like
    `157 tools - 12 sent, 3 pinned, ...` (only the statuses with a non-zero
    count appear).
  - The table has exactly four columns in this order: **Tool**, **Status**,
    **Source**, **Summary**.
  - Sections run `core` first, then the permission families in alphabetical
    order (`agent`, `bash`, `codeindex`, `cron`, `file`, `git`, `github`,
    `gitlab`, ...), then `mcp:*`, then `plugin:*`.
  - Each section header reads `<bundle> - <n> tools` (for example
    `git - 19 tools`) and the counts sum to 157.
  - Rows inside a section are alphabetical by Tool; every row is one line tall.

### TC-014 — Every Status cell carries its word as well as its colour

- **Settles:** FR-037, FR-041, NFR-006.
- **Preconditions:** lazy mode `on`, Config A, `"always_load": ["git"]` (from
  TC-009), and one bundle loaded (run the TC-005 prompt
  `Load the git bundle, then run git_status.`).
- **Steps:**
  1. Run `/tools list`.
  2. Find one row of each status and read its Status cell text and colour:
     - `sent`: `Bash` (or `tool_search`)
     - `pinned`: `git_status` (the pinned git bundle; if you also loaded it, use
       another pinned git row)
     - `loaded`: `git_log` after loading the `git` bundle in this session, or the
       `pdf_read` row after the TC-003 prompt
     - `deferred`: `pdf_write` (not loaded)
     - `not sent`: `gitlab_list_issues`
  3. If a screen reader is available, read the row labels and note the announced
     name for two of the rows.
- **Test data:** `/tools list`.
- **Expected results:**
  - Each cell shows the **word** (`sent`, `pinned`, `loaded`, `deferred`,
    `not sent`) inside a chip, not a colour alone.
  - Colours: `sent` ordinary text, `pinned` and `loaded` muted, `deferred`
    warning (amber/yellow), `not sent` error (red).
  - The announced name of a row reads `<tool>: <status>`, for example
    `pdf_write: deferred`.
  - The summary line's counts equal the number of rows with each status.

### TC-015 — `/tools list <filter>` narrows the table and rejects nonsense

- **Settles:** FR-036.
- **Preconditions:** lazy mode `on`, Config A (or Config B if you want to filter
  on `mcp:stub`).
- **Steps:**
  1. Type `/tools list git` and press `Enter`.
  2. Type `/tools list deferred` and press `Enter`.
  3. Type `/tools list log` and press `Enter`.
  4. With Config B, type `/tools list mcp:stub` and press `Enter`.
  5. Type `/tools list extra` and press `Enter`.
  6. Type `/tools help` and press `Enter`.
- **Test data:** the six commands above.
- **Expected results:**
  - Step 1: only the `git` section is shown (header `git - 19 tools`), with the
    summary line starting `Showing 19 of 157 tools - ...`.
  - Step 2: only rows whose Status is `deferred` are shown, in their original
    sections (sections with nothing matching are omitted), and the line reads
    `Showing <n> of 157 tools - ...`.
  - Step 3: only rows whose Tool name contains `log` (for example `git_log`,
    `codeindex_*log*` if any, `tool_info` no, `mcp_notifications` no) appear,
    still grouped by section.
  - Step 4: only the `mcp:stub` section with its three rows.
  - Step 5: the reply is the usage warning naming the accepted forms; the status
    bar shows `tools error`; no table is appended and no earlier message is
    changed.
  - Step 6: the help page names the filter form (`/tools list <filter>`) along
    with the other `/tools` forms.

### TC-016 — Long, malformed and empty descriptions never break a row

- **Settles:** FR-038.
- **Preconditions:** Prerequisites with Config B (the stub MCP server), lazy mode
  either way; a fresh session.
- **Steps:**
  1. Run `/tools list` and scroll to the `mcp:stub` section.
  2. Read the three rows: the `mcp_stub_stub_long` row (the registered name of
     `stub_long`), the `mcp_stub_stub_empty` row and the `mcp_stub_stub_plain`
     row.
  3. Read the Summary cell of each and compare with the row height of the rows
     above and below.
  4. Note the Source column for all three rows.
- **Test data:** `/tools list` with Config B (160 tools).
- **Expected results:**
  - `stub_long`'s Summary reads exactly the **first sentence**
    (`First sentence about pipes.`), the embedded newline, tab and `|` of the
    rest are not visible, and the cell is one line.
  - Any summary longer than 80 characters ends in `…` and the row is still one
    line tall.
  - `stub_empty`'s Summary reads `(no description)`.
  - `stub_plain`'s Summary reads `A short ordinary description.`
  - Every `mcp:stub` row has Source `mcp:stub`; no cell spills into a neighbouring
    column, the table stays inside the transcript pane, and the section header
    reads `mcp:stub - 3 tools`.
  - The total line reads `160 tools - ...` and the section counts sum to 160.

### TC-017 — The full description is reachable from the row

- **Settles:** FR-037.
- **Preconditions:** TC-016's session (Config B), the `mcp:stub` section in view.
- **Steps:**
  1. Move the pointer over the `mcp_stub_stub_long` row and hold it there for a
     second.
  2. If a hover tooltip does not appear, click the row once to expand it.
  3. Compare what is shown with the `description` string in `mcp_stub.py`.
  4. Click the row again (or move the pointer away) to collapse it.
- **Test data:** pointer hover and a left click on the row; `mcp_stub.py`.
- **Expected results:**
  - The full description is shown (hover text or an expanded line under the row),
    including the second sentence with `a|b`, the tab and the padding words.
  - Expanding does not reorder the rows or move the table's columns.
  - Collapsing returns the row to its one-line height.

### TC-018 — Plain-text and copy-out rendering uses fixed-width columns

- **Settles:** FR-039.
- **Preconditions:** Config A, lazy mode either way, a fresh session.
- **Steps:**
  1. Run `/tools list`.
  2. Right-click the `/tools list` message in the transcript and choose
     **Quote in reply** so the reply's text appears in the prompt field.
  3. Read the quoted text in the prompt field (or copy it out with
     `Ctrl+A`, `Ctrl+C` into a text editor for a wider view).
  4. Press `Esc` and clear the draft (the prompt's **Clear** button) so nothing
     is sent.
- **Test data:** `/tools list`.
- **Expected results:**
  - The plain text shows the summary line, then one header line per section
    (`git - 19 tools`), then one line per tool whose Tool / Status / Source /
    Summary columns line up under their headings.
  - No row wraps onto a second line, and no line is wider than the column caps
    (Tool and Status capped, Summary at 80 characters).
  - The text is the reply's record for the filtered or unfiltered table you ran
    (with 157 rows for Config A).

### TC-019 — The Markdown record stays a flat one-row-per-tool table

- **Settles:** FR-040, FR-030.
- **Preconditions:** Config A, lazy mode either way, a fresh session.
- **Steps:**
  1. Run `/tools list`.
  2. Right-click the message and choose **Quote in reply**; read the record's
     text in the prompt field (or paste it into an editor).
  3. Look for: the `From: /tools` line, the `Tools (157 total):` line, the
     summary line, then the first table line and the delimiter line.
  4. Count the table body lines that begin with `|`.
  5. Press `Esc` and clear the draft without sending.
- **Test data:** `/tools list` with Config A.
- **Expected results:**
  - The record reads `From: /tools`, then `Tools (157 total):`, then the
    one-line summary, then `| Tool | Model | Source | Description |` and its
    `| --- | --- | --- | --- |` delimiter.
  - The table body has exactly **157** lines, each starting with `|`, one per
    registered tool, with no section-heading lines inside the table and no
    summary line starting with `Tools (`.
  - The `Model` column carries the same status word the GUI shows for that row
    (`sent`, `pinned`, `loaded`, `deferred` or `not sent`).
  - With Config B the count is 160 and the shape is unchanged.

### TC-020 — Resizing and scrolling a 157-row table

- **Settles:** FR-038 (no overflow), NFR-005 (visible rows only).
- **Preconditions:** Config A, lazy mode either way, `/tools list` run with no
  filter so all 157 rows are present.
- **Steps:**
  1. With the window at its normal size, scroll the transcript down through the
     whole table from the `core` section to the last section at the bottom.
  2. At the bottom, read the last five rows and check they line up under the
     same four columns.
  3. Drag the window's right edge inward until the transcript pane is about half
     its width.
  4. Read three rows of a section near the bottom; check whether the Summary
     cells still show a single truncated line and whether the table extends past
     the pane.
  5. Drag the window edge back out.
- **Test data:** `/tools list` (unfiltered), a window drag.
- **Expected results:**
  - Step 1-2: scrolling stays smooth (no second-long stalls), the rows keep
    their order and column alignment all the way to the bottom, and the total
    number of rows matches the summary line's count.
  - Step 3-4: as the pane narrows, Summary cells re-truncate (with `…` and the
    `(no description)` placeholder for `stub_empty` under Config B); the table
    stays inside the pane, no column overlaps another, and no row becomes taller
    than one line. Only the rows in view are redrawn, so scrolling remains
    smooth at the narrow width too.
  - Step 5: widening restores the longer summaries; no row's Status cell or
    section header changes.

## Cleanup

1. Remove the lazy-mode keys and the stub server from the project config. Edit
   `~/metatools-test/.codemason/codemason.json` by hand (or delete the file) so
   no `tools.lazy_load` block remains, and remove any `tools.lazy_load` block
   from `~/.config/codemason/codemason.json`.
2. Delete the wire traces: `rm -rf target/temp/wire-trace` under the directory
   `cdmn` was started in during TC-005.
3. Remove the scratch project (including `mcp_stub.py`):
   `rm -rf ~/metatools-test`.
4. Quit the GUI and confirm `/tools lazy show` reports `Mode: off` in a fresh
   session.

---

## Manual Pass Record (T-021)

Host: Linux, x86_64. Debug build `target/debug/cdmn` (version 1.0.193, built
from the working tree at the time of the pass, after T-020/T-022).

No GUI session and no LLM provider were available on this host, so the pass was
driven two ways:

- the **debug binary** (`cdmn --dry-run` / `--dry-run --json`) in a scratch
  project under `target/temp/metatools-test` (the project config had a GitHub
  `origin`, matching Prerequisite 3);
- a **throwaway integration harness** (created, run, deleted) that called
  `App::execute_slash_command("/tools ...")` in an isolated project, printing
  `app.status`, the reply message, the written config and the Context-panel
  snapshot - the same handler the GUI and TUI call.

Cases that need a live model (TC-003..TC-008), an interactive GUI (TC-012,
TC-014, TC-017, TC-020) or the stub MCP server (TC-016) are marked *deferred*:
their behaviour is pinned by the automated suites named below, but the manual
steps were not walked. Cases whose feature tasks are still pending (T-023..T-029)
are recorded as **defects** against the matching FR.

| Case | Result | Evidence |
| ---- | ------ | -------- |
| TC-001 | partial (defects D1, D3) | Mode `off`: `/tools list` opens `Tools (159 total):` (D1: 159, not the plan's 157); rows `| Bash | sent | internal | ... |`, `git_log` = `sent`, `gitlab_list_issues` = `not sent`, `pdf_read` = `sent`; `/tools lazy show` reports `Mode: off` with `Pinned bundles (none)` and no counts. No summary line and no bundle sections yet (D3). GUI colours pinned by `test_tool_list::the_tool_list_block_colours_statuses_by_fr017`. |
| TC-002 | partial (G1; D1, D3) | `/tools lazy on` → `app.status == "tools lazy"`; project `.codemason/codemason.json` then holds `"tools": { "lazy_load": { "mode": "on" } }` and no other key rewritten; no `~/.config/codemason/codemason.json` created. `/tools lazy show` → `Mode: on`, `Epoch 1 (mode changed)`, `Counts \| 10 advertised (10 sent, 0 pinned, 0 loaded), 149 deferred`. `/tools list` still `Tools (159 total):`; `pdf_read` and `git_log` `deferred`, `tool_search` `sent`, `gitlab_list_issues` `not sent`. Restart persistence pinned by `test_slash_tools::tools_lazy_mode_survives_a_restart`; the ≤25% figure by `test_lazy_load_byte_prefix::test_the_on_mode_array_is_at_most_a_quarter_of_the_eager_definition_bytes`. |
| TC-003 | deferred (no provider) | Behaviour pinned by `test_load_tools::*`, `test_tool_search::*`, `test_lazy_load_dispatch::*`. |
| TC-004 | deferred (no provider) | `already loaded` / `appended: 0` pinned by `test_load_tools::test_load_tools_reloading_a_bundle_is_a_no_op` and `test_load_tools_reports_a_base_set_tool_as_already_loaded`. |
| TC-005 | deferred (no provider, no wire trace) | Prefix/system-prompt invariants pinned by `test_lazy_load_byte_prefix::*` and `test_lazy_load_outbound::test_on_mode_system_prompt_is_identical_across_a_load`. |
| TC-006 | deferred (no provider) | Refusal pinned by `test_lazy_load_dispatch::test_a_deferred_tool_that_was_never_loaded_is_refused_naming_its_bundle`. |
| TC-007 | deferred (no provider) | `load_tools` refusals pinned by `test_load_tools::test_load_tools_refuses_a_github_tool_on_a_gitlab_checkout` and `*_unknown_tool_*`. |
| TC-008 | partial (D1) | `/tools lazy auto:1` and `/tools lazy auto:100` persist and `/tools lazy show` reports `Mode: auto`, `Auto threshold 1%` / `100%`, `Auto decision \| not yet decided (taken at the session's first request)`. The one-shot decision is pinned by `test_lazy_load_auto::*` (32K window defers, 100 % threshold stays eager, stable across turns). Not walked with a live model. |
| TC-009 | pass (D1, D3) | Config `"lazy_load": { "mode": "on", "always_load": ["git"] }` → on sync `mode == On`; `/tools lazy refresh` then `/tools lazy show`: `Pinned bundles \| git`, `Counts \| 29 advertised (10 sent, 19 pinned, 0 loaded), 130 deferred`; `/tools list`: `git_status` = `pinned`, `read` = `sent`, `gitlab_list_issues` = `not sent`. Unknown pin name warning pinned by `test_lazy_load_epoch::test_reset_epoch_ignores_an_unknown_always_load_bundle`. Section header / muted colour (FR-034/FR-037) pending T-026 (D3). |
| TC-010 | **defect D2** | `"mode": "sometimes"` is rejected at config load: `cdmn --dry-run` exits 1 with `Error: Failed to parse config file '.codemason/codemason.json': ... Parse error: tools.lazy_load.mode must be "off", "on" or "auto" (got "sometimes")`. The session never starts, so the case's expected "still starts and answers `hello` with one warning and the eager array" is not met. The runtime fail-open path itself is pinned by `test_lazy_load_failopen::test_lazy_failure_falls_back_to_the_eager_array_with_one_warning`. |
| TC-011 | partial (D1, D3) | Context-panel snapshot in mode `on`: `advertised=10`, `deferred=149`, `loaded=0`, `catalog_tokens=3613`, `deferred_tokens=38019` - equal to `/tools lazy show` (10 advertised, 149 deferred) and to the 159 rows of `/tools list` (10 + 149). `tool_info` agreement pinned by `test_lazy_surfaces::test_show_context_panel_and_tool_info_report_the_same_counts`. The `/tools list` summary line does not exist yet (D3). |
| TC-012 | deferred (no GUI) | Colour mapping (`deferred` → warning, `not sent` → error, `pinned`/`loaded` → muted, `sent` → default) pinned by `test_tool_list::the_tool_list_block_colours_statuses_by_fr017` and `codemason-gui/tests/test_tool_list_gui.rs`. Status chips (FR-037) pending T-026 (D3). |
| TC-013 | **defect D3** | `/tools list` renders the flat Markdown record (`\| Tool \| Model \| Source \| Description \|`) as monospace lines; no summary line, no `<bundle> - <n> tools` sections, no four-column Tool/Status/Source/Summary table yet. `ToolTableView` exists (T-022) but is not wired into the reply or the GUI (T-025/T-026/T-027/T-028 pending). |
| TC-014 | **defect D3 / deferred (no GUI)** | No Material table, no Status chip and no accesskit row name yet (T-026 pending). Status words and colours are pinned by `ToolStatus::label`/`theme_color` tests (T-022). |
| TC-015 | **defect D4** | `/tools list git`, `/tools list deferred` and `/tools list log` all answer `From: /tools` + `[warn] Usage: \`/tools list\`, \`/tools show\`, \`/tools lazy\`, \`/tools help\`.` with `app.status == "tools error"`; the filter form (FR-036) is not implemented yet (T-023 pending). `/tools list extra` correctly errors. `/tools help` does not yet name `/tools list <filter>`. |
| TC-016 | deferred (Config B not run; T-024 pending) | Summary-cell rules (first sentence, 80-char `…`, `(no description)`) are T-024; not implemented. |
| TC-017 | deferred (no GUI; T-026 pending) | Hover/expand of the full description is T-026. |
| TC-018 | **defect D5** | The fixed-width plain-text rendering (`to_text`) is T-027; the reply is still the Markdown record shown as monospace lines. |
| TC-019 | partial (D1, D3) | Record shape holds: `From: /tools`, `Tools (159 total):`, `\| Tool \| Model \| Source \| Description \|`, delimiter, 159 body lines each starting with `\|`; `Model` carries `sent`/`not sent` in mode `off` and `sent`/`deferred`/`pinned`/`loaded`/`not sent` in mode `on`. The FR-035 summary line between the header and the table is missing (T-028/T-025 pending). Count is 159, not the plan's 157 - with the 3 stub tools Config B would be 162. |
| TC-020 | deferred (no GUI; T-026/T-029 pending) | Table drawing, resize re-truncation and row virtualisation are T-026/T-029. |

### Defects recorded against the matching FR

- **D1 (FR-030 / NFR-004, TESTPLAN numbers).** The plan's counts are stale: the
  default registry holds **159** built-in tools, not 157 (`cdmn --dry-run`:
  `total: 159 registered tools`; `FR030_TOTAL = 159` in
  `codemason-agent/tests/test_fr030_surface_agreement.rs`). Config B with the
  three stub tools would report 162, not 160. Update the Prerequisites and
  TC-001/TC-011/TC-013/TC-016/TC-018/TC-019/TC-020 expected results when the
  table tasks land (T-031 updates the docs).
- **D2 (FR-014, TC-010).** An invalid `tools.lazy_load.mode` aborts config load
  at startup (`Error: Failed to parse config file ... tools.lazy_load.mode must
  be "off", "on" or "auto"`) instead of the session starting and failing open
  with one warning and the eager array as TC-010 expects. Either the case must
  exercise a runtime resolution failure (the path pinned by
  `test_lazy_load_failopen`) or a malformed mode must fall back to `off` with one
  warning - decision for the spec author.
- **D3 (FR-034, FR-035, FR-037, FR-040).** `/tools list` is not yet the grouped,
  four-column table with a summary line and bundle sections: T-025
  (`TranscriptBlock::ToolList`), T-026 (GUI table renderer/chips/accesskit),
  T-027 (fixed-width text) and T-028 (summary line in the record, one build per
  command) are pending. Observed behaviour: flat Markdown record rendered as
  monospace lines, header `Tools (N total):` with no summary line.
- **D4 (FR-036).** `/tools list <filter>` is not implemented: `git`, `deferred`
  and `log` all return the usage warning with `app.status == "tools error"`
  (T-023 pending, including the `<filter>` wording in `/tools help`).
- **D5 (FR-039).** No fixed-width plain-text rendering (`ToolTableView::to_text`)
  yet; T-027 pending.

Cleanup: the throwaway harness files and `target/temp/metatools-test` were
deleted; no `tools.lazy_load` key remains in any config under the repository.
The deferred cases (TC-003..TC-008, TC-012, TC-014, TC-016, TC-017, TC-020) and
the defects D2..D5 must be re-run in the T-030/T-031 pass once T-023..T-029
land, with a provider and a GUI session.
