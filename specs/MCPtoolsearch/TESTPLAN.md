---
status: draft
---
# Manual Test Plan: MCP Tool Search Mode

Manual verification for [`SPEC.md`](SPEC.md) / [`PLAN.md`](PLAN.md). Each case
names the acceptance criteria it settles. Nothing here is automated test code:
every case is performed by a person driving the GUI (or, where stated, the
headless CLI) and reading what it shows.

## Prerequisites

1. **Build.** A debug build of codemason with this feature implemented:
   `cargo build` (binary at `target/debug/cdmn`). The GUI is the default
   frontend; `cdmn run` is the headless alternative used in TC-004b.
2. **Provider.** One working provider configured, with a model whose context
   window is at least 32K. Record the model's context window from the model
   picker (**Model** dialog, or the ribbon's model chip) because TC-006 and
   TC-009 reason about percentages of it.
3. **A scratch project** so config writes are easy to inspect. Do **not** run
   these tests inside the codemason repository itself.
   ```bash
   mkdir -p ~/mcptoolsearch-test/.codemason
   cd ~/mcptoolsearch-test
   printf 'hello\n' > alpha.txt
   printf 'world\n' > beta.txt
   ```
4. **Two MCP servers**, written into that project's
   `.codemason/codemason.json`, one with few tools and one with many, so the
   deferral saving is large enough to see:
   ```json
   {
     "provider": { "ollama": { "models": { "qwen2.5:7b": {} } } },
     "defaultAgent": "coder",
     "mcp": {
       "files": {
         "type": "stdio",
         "command": "npx",
         "args": ["-y", "@modelcontextprotocol/server-filesystem", "/home/<you>/mcptoolsearch-test"]
       },
       "everything": {
         "type": "stdio",
         "command": "npx",
         "args": ["-y", "@modelcontextprotocol/server-everything"]
       }
     }
   }
   ```
   Replace `<you>` with your user name, substitute your own provider block, and
   run the two `npx` commands once from a shell first so the packages are
   cached: `npx -y @modelcontextprotocol/server-filesystem --help` and
   `npx -y @modelcontextprotocol/server-everything --help` (Ctrl+C to stop).
   The first launch of codemason will start both servers; the `everything`
   server provides twenty-odd tools, which is what makes the token saving
   visible.
5. **No `mcp_tool_search` key** anywhere in the project config, the global
   config, or the environment before TC-001. Confirm with
   `grep -n mcp_tool_search ~/mcptoolsearch-test/.codemason/codemason.json ~/.config/codemason/codemason.json`
   (both should find nothing, or one of them should not exist).
6. **A note of the baseline numbers.** Before TC-001, open the GUI once and
   write down the Context panel's `MCP tools` token figure and the used-token
   percentage from the panel's tab title (`Context (NN%)`). These are the
   "before" numbers every later comparison uses.

## Test Cases

### TC-001 — Default off: no config section means nothing is deferred (FR-001, FR-002)

**Title:** A fresh configuration advertises every MCP tool.

**Preconditions:**
- Prerequisites 1-6 done; no `mcp_tool_search` key exists.
- codemason is not running.

**Steps:**
1. Launch the GUI from the scratch project: `cd ~/mcptoolsearch-test && ~/Projects/codemason/target/debug/cdmn`.
2. Type `/mcpsearch show` into the prompt field and press `Enter`.
3. Read the transcript block the command appends.
4. Look at the status bar along the bottom of the window and click the small
   **Details** button at its right end, between the zoom control and the
   **YOLO** toggle.
5. In the popup that opens, find the **MCP** chip and hover the pointer over it.
6. Press `Esc` (or click outside the popup) to close it.
7. Open the Context panel: press `Alt+C` (or click the **Context** tab beside
   the sessions sidebar).
8. Expand the `MCP tools` partition and read its rows.
9. Inspect the config file: `grep -n mcp_tool_search ~/mcptoolsearch-test/.codemason/codemason.json`.

**Test data:** `/mcpsearch show`

**Expected results:**
- Step 3: the block reports effective mode `off`, persisted mode `off`, source
  `default (no mcp_tool_search section)`, and deferred `0` / loaded equal to the
  total number of MCP tools bridged from both servers.
- Step 5: the **MCP** chip is unselected (it reads as off, drawn with the
  off/`X` marker, same width as when on), and its hover text names the mode
  `off`, the deferred/loaded counts and the command `/mcpsearch on`.
- Step 8: every MCP tool from both servers is listed as loaded, and the
  partition's token figure matches the baseline noted in Prerequisite 6.
- Step 9: no output (the key was never written).

### TC-002 — The chip turns it on, and the choice survives a restart (FR-003, FR-012, FR-013)

**Title:** One click persists `mode: "on"`.

**Preconditions:** TC-001 finished; the GUI is still running from that session.

**Steps:**
1. Click the status bar's **Details** button again to open the popup.
2. Click the **MCP** chip once.
3. Read the status line (the very bottom-right of the window) and the newest
   transcript block.
4. With the popup still open, hover the **MCP** chip again.
5. Click outside the popup to dismiss it, then inspect the config file:
   `cat ~/mcptoolsearch-test/.codemason/codemason.json`.
6. Quit codemason: `Ctrl+C` in the terminal that launched it (or close the
   window).
7. Relaunch: `cd ~/mcptoolsearch-test && ~/Projects/codemason/target/debug/cdmn`.
8. Without changing anything, open **Details** and read the **MCP** chip.
9. Type `/mcpsearch show` and press `Enter`.

**Test data:** one click on the **MCP** chip; then `/mcpsearch show`

**Expected results:**
- Step 3: the status line reads `mcpsearch: on` and the transcript block is the
  same text `/mcpsearch on` produces - `From: /mcpsearch on` followed by a
  confirmation naming the config file it was saved to.
- Step 4: the chip is now selected (the `Check` marker, filled with the
  secondary-container colour) and the hover text names mode `on`.
- Step 5: the project config now contains
  `"mcp_tool_search": { "mode": "on" }` and no other key was changed.
- Step 8: the chip is selected immediately at startup, before any command is
  typed.
- Step 9: `show` reports effective `on`, persisted `on`, source
  `persisted config (mcp_tool_search.mode = "on")`.

### TC-003 — Deferred definitions leave the request but stay registered (FR-004, FR-007)

**Title:** The saving is real, and `tool_info` still sees every tool.

**Preconditions:** TC-002 finished; mode is `on`.

**Steps:**
1. Press `Alt+C` to open the Context panel (if it is closed).
2. Read the `MCP tools` partition summary line and its rows, and the panel
   tab's title in the left column.
3. Ask the agent, in the prompt field: `List every tool whose name starts with mcp_ from tool_info, then tell me how many there are.` Press `Enter`.
4. Wait for the turn to finish and read the `tool_info` result in the
   transcript (expand the tool-call row if the transcript is folded).
5. Ask the agent: `What can you do with MCP servers right now? Answer without calling any tool.` Press `Enter` and read the reply.

**Test data:**
- `List every tool whose name starts with mcp_ from tool_info, then tell me how many there are.`
- `What can you do with MCP servers right now? Answer without calling any tool.`

**Expected results:**
- Step 2: the panel reports the advertised token count (much smaller than the
  baseline) plus a deferred count equal to the number of MCP tools, and a line
  saying those tokens are not sent. The `Context (NN%)` tab title has fallen by
  roughly the deferred amount.
- Step 4: the count returned by `tool_info` is the full number of bridged MCP
  tools - deferral does not remove them from the registry.
- Step 5: the reply names the available MCP capabilities (the deferred servers
  and their tools) because the system-prompt manifest lists them, and it does
  not claim it has no MCP tools.
- Throughout: no error is shown in the log pane.

### TC-004 — Off is a genuine revert (FR-002, FR-017)

**Title:** Turning it off restores the full advertised surface.

**Preconditions:** TC-003 finished; mode is `on`.

**Steps:**
1. Type `/mcpsearch off` and press `Enter`.
2. Read the confirmation and the status line.
3. Open (or reload) the Context panel and read the `MCP tools` partition.
4. Type `/mcpsearch show` and press `Enter`.
5. In a terminal in the scratch project, relaunch headless for one turn:
   `CODEMASON_LOG=info ~/Projects/codemason/target/debug/cdmn run "reply with the single word ok"`.
   Press `Enter` at any prompt; wait for the run to finish.

**Test data:** `/mcpsearch off`; then `/mcpsearch show`; then the headless
prompt `reply with the single word ok`.

**Expected results:**
- Step 2: status line reads `mcpsearch: off`, transcript block matches
  `/mcpsearch off`.
- Step 3: every MCP tool is listed as loaded again, the deferred count is `0`,
  and the token figure returns to the baseline noted in Prerequisite 6.
- Step 4: `show` reports effective `off`, persisted `off`, deferred `0`.
- Step 5: the headless run starts without warnings about deferral and answers.

### TC-005 — A deferred tool is found by description and called (FR-005, FR-006, FR-008, FR-015)

**Title:** The full search-then-call round trip in one turn.

**Preconditions:** TC-002's state restored - the mode is `on` (use the chip or
`/mcpsearch on`); both servers are connected (the Sessions pane or `/mcp list`
shows them).

**Steps:**
1. Type `/mcpsearch on` and press `Enter`.
2. In the prompt field type: `Use the MCP filesystem server to list the files in this project. Do not use any non-MCP tool.` Press `Enter`.
3. Watch the transcript while the turn runs. Locate the `tool_search` call row
   and expand it.
4. Read the `tool_search` result: it should name the matching filesystem tool.
5. Read the following tool-call row: it should be the `mcp_files_list_directory`
   (or similarly named) call, and it should succeed.
6. Reopen the Context panel and read the `MCP tools` partition.
7. Hover the **MCP** chip in **Details** and read the tooltip.

**Test data:** `/mcpsearch on`; then
`Use the MCP filesystem server to list the files in this project. Do not use any non-MCP tool.`

**Expected results:**
- Step 3: exactly one `tool_search` call is made, its argument `query` is a
  natural-language phrase (not a tool name), and it carries no permission
  prompt.
- Step 4: the result lists at most five matches, each with its
  `mcp_<server>_<tool>` name, its server, its one-line description and its full
  parameter schema in the result text.
- Step 5: the follow-up MCP call succeeds in the same turn and the reply names
  `alpha.txt` and `beta.txt`.
- Step 6: the loaded set has grown by the revealed tools and the deferred count
  has fallen by the same number, with no restart.
- Step 7: the tooltip's deferred/loaded numbers agree with Step 6.

### TC-006 — `auto` defers only what exceeds the budget (FR-011, FR-010)

**Title:** The threshold decides, and it decides the same way twice.

**Preconditions:** Mode is `on` from TC-005.

**Steps:**
1. Type `/mcpsearch auto` and press `Enter`; read the confirmation.
2. Type `/mcpsearch show` and press `Enter`; note the effective mode
   (`auto:10` unless the config overrides the default).
3. Open the Context panel and read the `MCP tools` partition: record whether
   anything is deferred.
4. Type `/mcpsearch auto:0` and press `Enter`, then reopen the Context panel and
   read the partition again.
5. Type `/mcpsearch auto:100` and press `Enter`, then reopen the Context panel
   and read the partition again.
6. Repeat step 4 twice more, recording the deferred count each time.

**Test data:** `/mcpsearch auto`, `/mcpsearch show`, `/mcpsearch auto:0`,
`/mcpsearch auto:100`

**Expected results:**
- Step 1: confirmation says the mode is `auto:10` and that the budget is 10% of
  the model's context window.
- Step 3: with this two-server catalogue on a large window the tools very likely
  fit, so nothing is deferred and the partition reads `0 deferred, fits in
  budget`; if the catalogue does not fit, the deferred count is non-zero and the
  panel says which servers were deferred. Either way the chip's tooltip names
  the mode `auto:10`.
- Step 4: with `auto:0`, every MCP tool is deferred (the budget is zero) and the
  partition reports the full set as deferred.
- Step 5: with `auto:100`, everything fits and nothing is deferred.
- Step 6: the deferred count is identical on all three runs - the decision is
  deterministic.

### TC-007 — `always_load` exempts a server (FR-010, FR-011)

**Title:** A pinned server never pays a search round trip.

**Preconditions:** Mode is `on` (from TC-006's final state, set with
`/mcpsearch on`).

**Steps:**
1. With codemason not running, edit `~/mcptoolsearch-test/.codemason/codemason.json`
   and add `"always_load": true` inside the `files` server object, so it reads:
   ```json
   "files": {
     "type": "stdio",
     "command": "npx",
     "args": ["-y", "@modelcontextprotocol/server-filesystem", "/home/<you>/mcptoolsearch-test"],
     "always_load": true
   }
   ```
2. Relaunch codemason and open the Context panel.
3. Expand the `MCP tools` partition and read which tools are listed as loaded.
4. Type `/mcpsearch auto:0` and press `Enter`; reopen the Context panel.
5. Hover the **MCP** chip and read the tooltip.

**Test data:** `"always_load": true` on the `files` server;
`/mcpsearch auto:0`

**Expected results:**
- Step 3: the `files` server's tools are loaded and advertised; the
  `everything` server's tools are deferred.
- Step 4: even at a zero budget the `files` tools are still advertised, and only
  the `everything` tools are deferred - `always_load` wins over the budget.
- Step 5: the tooltip says one server is pinned (or words to that effect) and
  still reports the deferred/loaded counts.

### TC-008 — A disabled server's tools are never revealed (FR-015)

**Title:** The ledger still gates discovery.

**Preconditions:** Mode is `on`; `always_load` removed from the `files` server
(revert step 1 of TC-007) and codemason restarted.

**Steps:**
1. Type `/mcp disable everything` and press `Enter` (if your build spells it
   `/mcp everything disable`, use that spelling; confirm with `/mcp list`).
2. Type `/mcp list` and press `Enter` to confirm the server is disabled.
3. Type `/mcpsearch show` and press `Enter`; read the deferred count.
4. Ask the agent: `Search the MCP tools for a browser or calculator capability and tell me what you find.` Press `Enter`.
5. Expand the `tool_search` result and read it.
6. Re-enable the server: `/mcp enable everything`, then repeat step 4 and read
   the result again.

**Test data:** `/mcp disable everything`, `/mcp list`,
`Search the MCP tools for a browser or calculator capability and tell me what you find.`

**Expected results:**
- Step 3: the disabled server's tools are not counted as deferred (they are not
  candidates at all) - the deferred count covers only connected servers.
- Step 5: the result contains no tool from the `everything` server, and it does
  not offer a browser or calculator tool; a no-match result is a correct answer
  here and must read as "no tool matched", never as an error.
- Step 6: after re-enabling, the same prompt now returns `everything` tools, and
  the MCP call that follows works.

### TC-009 — Invalid input changes nothing (FR-014)

**Title:** Bad subcommands and bad config are refused.

**Preconditions:** Mode is `on`; note the config file's `mcp_tool_search` block
exactly as it is now.

**Steps:**
1. Type `/mcpsearch sideways` and press `Enter`; read the notice.
2. Type `/mcpsearch auto:150` and press `Enter`; read the notice.
3. Type `/mcpsearch on please` and press `Enter`; read the notice.
4. Type `/mcpsearch` and press `Enter`; read the help block.
5. Type `/mcpsearch --help` and press `Enter`.
6. Inspect the config file: `grep -A2 mcp_tool_search ~/mcptoolsearch-test/.codemason/codemason.json`.
7. With codemason not running, edit the project config so the section reads
   `"mcp_tool_search": { "mode": "sometimes" }`, then relaunch.
8. Read the error shown at startup and quit.

**Test data:** `/mcpsearch sideways`, `/mcpsearch auto:150`,
`/mcpsearch on please`, `/mcpsearch`, `/mcpsearch --help`,
`"mode": "sometimes"`

**Expected results:**
- Steps 1-3: each is refused with a usage notice listing `on`, `off`, `auto`,
  `auto:N`, `show`, `help`; the status line does not change to a new mode and no
  transcript block claims success.
- Steps 4-5: the help block describes the purpose of the mode, the subcommands
  and the `always_load` option, and changes no state.
- Step 6: the config block is byte-identical to the preconditions.
- Step 8: startup fails with an actionable parse error naming the file, line and
  column and the offending value, not a silent fallback to `off`. Restore the
  file to `"mode": "on"` afterwards.

### TC-010 — Autocomplete, catalog and parity (FR-013, FR-012)

**Title:** Every surface reports the same thing as the typed command.

**Preconditions:** Mode is `off` (set with `/mcpsearch off`).

**Steps:**
1. In the prompt field type `/mcps` and read the completion list.
2. Press `Tab` to complete, then read the subcommand list that appears.
3. Select `on` from the list with the arrow keys and press `Enter`.
4. Copy the status line and the newest transcript block text into a scratch note.
5. Turn the mode off with `/mcpsearch off`, then click the **MCP** chip in
   **Details** to turn it back on.
6. Compare the status line and transcript block from step 5 with the note from
   step 4.
7. Ask the agent: `Run commands_info and tell me whether mcpsearch is listed.` Press `Enter`.

**Test data:** `/mcps`, then `on`; then the chip click; then
`Run commands_info and tell me whether mcpsearch is listed.`

**Expected results:**
- Step 1: the completion list offers `mcpsearch`.
- Step 2: the subcommand list offers exactly `on`, `off`, `auto`, `show`,
  `help`.
- Steps 3-4: the mode turns on and the transcript block begins
  `From: /mcpsearch on`.
- Step 6: the two reports are identical apart from the leading
  `From: /mcpsearch on` line, and both status lines read `mcpsearch: on` -
  the chip never reports something the command would not.
- Step 7: `commands_info` lists an `mcpsearch` entry with its subcommands.

### TC-011 — Servers change mid-session (FR-018)

**Title:** The deferred set follows connects and disconnects.

**Preconditions:** Mode is `on`; both servers connected.

**Steps:**
1. Open the Context panel and note the deferred count.
2. Type `/mcp disable everything` and press `Enter`; reopen the Context panel
   and note the deferred count.
3. Type `/mcp enable everything` and press `Enter`; note the deferred count.
4. Without restarting, ask the agent:
   `Use the MCP everything server to echo the word pineapple.` Press `Enter`.
5. Read whether a `tool_search` call was needed.

**Test data:** `/mcp disable everything`, `/mcp enable everything`,
`Use the MCP everything server to echo the word pineapple.`

**Expected results:**
- Step 2: the deferred count drops by that server's tool count.
- Step 3: the deferred count returns to the Step 1 figure, with no restart and
  no "restart required" notice.
- Step 4-5: the echo call succeeds; a `tool_search` call happening first is
  expected and acceptable, and the turn must not fail because the server was
  reconnected mid-session.

### TC-012 — Measured saving on a large catalogue (NFR-001, AC-12)

**Title:** The 90% claim, measured in the product's own numbers.

**Preconditions:** Prerequisites 4 done with both servers connected; mode
initially `off`.

**Steps:**
1. With the mode `off`, open the Context panel and record the `MCP tools` token
   row and the `Context (NN%)` tab title.
2. Type `/mcpsearch on` and press `Enter`; reopen the Context panel and record
   the same two numbers plus the deferred count.
3. Compute the reduction: `(off - on_advertised) / off * 100`.
4. Hover the **MCP** chip and read the token figure it quotes.
5. Restart codemason and confirm the quoted figures reproduce within rounding.

**Test data:** `/mcpsearch on`

**Expected results:**
- Step 3: the reduction is at least 90% for a catalogue of 8,000 tokens or more
  (the `everything` server alone provides enough tools that the two-server total
  qualifies; if your catalogue is smaller, the reduction is measured and
  recorded rather than asserted, and the figure is noted with the test result).
- Step 4: the tooltip's token figure matches the measured deferred sum within
  rounding.
- Step 5: the figures reproduce; nothing drifts between runs.

## Cleanup

1. Turn the mode off and restore the config, so the scratch project is left in a
   known state: `/mcpsearch off`, then remove the whole
   `mcp_tool_search` block and the `always_load` key from
   `~/mcptoolsearch-test/.codemason/codemason.json`.
2. Stop any MCP server the runs left behind:
   `pgrep -af 'server-filesystem|server-everything'`, then end each pid listed
   with `kill <pid>` (codemason tears its own children down on exit; this is the
   safety net for a killed window).
3. Quit codemason, then delete the scratch project:
   `rm -rf ~/mcptoolsearch-test`.
4. Confirm the working tree is unchanged by the test run:
   `cd ~/Projects/codemason && git status --short` shows only files you intended
   to change (no generated config, no logs, no research index churn).
5. Restore any global config value the tests touched:
   `grep -n mcp_tool_search ~/.config/codemason/codemason.json` - if a case wrote
   the global file instead of the project file (which happens when the project
   has no `.codemason/codemason.json`), remove that block.

## Result Recording

For each case record: the case ID, pass or fail, the exact token figures and
deferred counts observed, the mode reported by `/mcpsearch show`, and - for any
failure - the transcript block or log line that shows it. A case that cannot run
because a provider or an MCP server is unavailable is recorded as **blocked**
with the missing prerequisite named, never as passed.
