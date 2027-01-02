# GUI Quick Start Guide for codemason

A hands-on guide to using **codemason** through its desktop window (the egui GUI).

Keystrokes are given as Linux/Windows and macOS forms side by side, written
`Linux/Windows | macOS`. Keys with no macOS form given (and `-` in a macOS
column) have no macOS binding in the GUI keymap: the Linux/Windows chord is sent
as typed, and on macOS an Option+letter that types a character types it in the
prompt instead. Plain keys (`Enter`, `Esc`, `Tab`, arrows) are the same
everywhere.

---

## 1. Starting the GUI

Open a terminal in the project you want to work on and run:

```bash
cdmn
```

If `codemason` is not on your `PATH`, use the full path after building:

```bash
/path/to/codemason/target/release/cdmn
```

A window opens with the message pane and the prompt in the middle, the status
bar along the bottom, and the other panels (sessions, log, tasks,
memory, context, agents, teams) docked around them when shown. The window opens
maximized the first time; after that it remembers its size and position. You can
start typing in the prompt immediately.

`--gui` is accepted and does nothing: the GUI is the default.

### No display

On Linux and the BSDs the GUI needs `DISPLAY` or `WAYLAND_DISPLAY`. With
neither set (an SSH session, a container), `cdmn` exits with a message that
points at `cdmn run`:

```bash
cdmn run "Summarise the open TODOs in this repository"
```

`cdmn run <prompt>` runs a single prompt headlessly and needs no window. The
server and ACP modes are headless too and are unchanged.

### Useful startup flags

| Flag                                   | What it does                                         |
| -------------------------------------- | ---------------------------------------------------- |
| `--model ollama_cloud/kimi-k2.7-code` | Start with a specific model                          |
| `--agent rust-coder`                 | Start with the `rust-coder` agent profile          |
| `--yes`                              | Auto-approve all permission prompts (YOLO-style)     |
| `--no-tui`                           | Skip the window and run a single prompt in the terminal |
| `--log`                              | Open the GUI with the log panel already visible      |
| `--new`                              | Start a fresh session instead of reopening the last ones |

`cdmn session resume <id>` opens the GUI on a stored session. The background
services (scheduled jobs, code index, spec manager) start as before.

### Example

```bash
cdmn --model ollama_cloud/kimi-k2.7-code --agent rust-coder
```

You can also open the provider setup directly from the prompt:

```text
/provider
```

### Word-processor layout

The window has a word-processor layout on every theme (the
`document-light` and `document-dark` themes are Material colour schemes made
for it):

- A title strip shows the session's name (set it with `/name`; otherwise
  `untitled` and its id) and five quick buttons: New session, Undo, Copy
  transcript, Stop and Resume.
- A ribbon carries the commands. Its tabs are File (open a project, a new
  project folder, Quit), Home (sessions, undo and redo, copy, stop, compact),
  Insert (attach images, templates), Agent (provider, model, agent, loop, swarm,
  resume, wrap, merge, and a Maintenance group holding Cleanup), View (the Log,
  Tasks and Memory panels, theme), Review (cost, stats, doctor), Spec
  (Create, List, Implement) and Help (About). Every button runs a command
  codemason already has
  and is labelled with its name. The Log, Tasks and Memory buttons
  stay highlighted while their panel is open. The band of buttons spans the
  window, so it keeps its size when you switch tabs; in a window too narrow
  for a tab's buttons, a scroll bar appears under the band: drag it or scroll
  the mouse wheel over the band to reach the rest. Tabs that do not fit in a
  narrow window sit behind the **>** button after the last tab, which lists
  them in a menu. The window cannot be made smaller than 640 x 420 points.
- The chevron at the right of the tabs collapses the ribbon to its tabs;
  clicking any tab opens it again. codemason remembers whether the ribbon was
  collapsed (`gui-ribbon.json` in its config directory).
- The turn's progress line sits at the right end of the tab strip, just left
  of that chevron: a spinner while a turn runs, then the status text or
  `Ready`. It takes at most 40% of the strip and ends in an ellipsis past
  that, so the tabs keep the rest of their width.
- The transcript fills its pane as a page, and the prompt is an outlined
  field under it, as wide as its pane.
- A side panel fades in when you open it. The side panels use the theme's
  Material surfaces, the sessions list has
  wider rows, and the status bar ends with a zoom slider (10% to 200%;
  Ctrl+Plus and Ctrl+Minus still work). In a narrow window the rest of the
  status bar wraps beside the slider instead of running under it.
- In a confirmation dialog the filled button is the answer `Enter` picks
  (`Cancel` when it opens); `Left`/`Right` move it. The dismissing button
  reads `Cancel` in every dialog.

### Title bar

On Windows, GNOME, KDE and most other desktops codemason draws its own title
bar: the strip at the top shows the project and the minimise, maximise and
close buttons (where your desktop puts them), drag it to move the window,
double-click it to maximise, and drag a window edge to resize. On macOS the
traffic lights sit at the left of the same strip. Tiling window managers keep
their own frame.

To use the system's title bar instead, start codemason with:

```bash
CODEMASON_TITLEBAR=system cdmn
```

---

## 2. Creating an `AGENTS.md` file for your project

`AGENTS.md` is a project-level instruction file that codemason automatically
loads into its system prompt. It tells the agent how your codebase is
organised, what conventions to follow, and what tools to prefer.

Create it at the root of your project workspace:

```bash
# In the root of the project you are working on
cdmn run "Create a concise AGENTS.md for this Rust project"
```

Or create it manually:

```bash
touch AGENTS.md
```

### Typical `AGENTS.md` contents

```markdown
# Project Guidelines

## Technology Stack
- Language: Rust (edition 2024)
- Build tool: Cargo
- Minimum Rust version: 1.85

## Code Style
- 4-space indentation, 100-column line limit
- Use snake_case for functions and variables, PascalCase for types
- Prefer explicit types and `Result<T, E>` error handling
- Use `tracing` for logging; avoid `println!` in library code

## Testing
- Tests live in each crate's `tests/` directory
- Use `#[test]` for sync tests, `#[tokio::test]` for async tests
- Each crate builds one `tests/all.rs` target that `#[path]`-includes every
  `tests/test_*.rs` file; add a new test as one more `#[path] ... mod ...;` line
- Run tests with `cargo test --workspace`
- Run one file with `cargo test -p <crate> --test all test_foo::`

## Tool Preferences
- Use `codeindex_search` and `codeindex_references` for code symbol lookups
- Use `read` with `start_line` + `num_lines` for large files
- Prefer `multi_edit` when changing several files at once

## Documentation
- Use `///` doc comments for public functions
- Update `CHANGELOG.md` and `SPEC.md` when adding features
```

Keep it factual and concise. codemason reads it on every launch, so overly long
files can consume context window.

---

## 3. Selecting a provider and model

### Provider setup dialog

1. Start codemason.
2. Type `/provider` in the prompt.
3. Select a provider from the list.
4. The API-key field is pre-filled with any existing stored key, shown unmasked
   in a wide dialog so you can edit or replace it. Press `Enter` to keep the
   current key, or type a new one. (Skip this step for providers that do not
   require a key, such as local Ollama.)
5. Choose a model from the provider's discovered model list.
6. Press `Enter` to confirm.
7. Any key closes the last dialog, `Provider configured`. You can start to type your
   prompt at once: text goes to the prompt as well.

Every list in these dialogs (provider, model, router tier, thinking level, Azure
resource, router provider/bucket) is a modal over the window: move with
`Up`/`Down` or click a row, confirm with `Enter`, close with `Esc`.

If a provider is already configured, `/model` jumps straight to that provider's
model list instead of asking you to pick a provider again. Use `/model show` to
print metadata for the active model.

The status bar along the bottom is one row. It shows the selected provider and
model with a health indicator for the provider (reachable, health check in
progress, or unreachable / key missing), the thinking level, the agent, and how
much of the model's context window the last request used. The turn's progress
line is not here - it sits at the right end of the ribbon's tab strip (see
[Starting the GUI](#1-starting-the-gui)). Warnings appear in the bar only while
they apply (quota from 80%, a non-default backend, `AUTO`, code-index
activity). The `Details` button at its end opens a popup with the version,
project, branch, backend, and a chip for every service (GCF, CDX, LAZY, LOG,
EDIT, TELE, AUTO, YOLO). A chip shows a green check while its service is on and a red cross while it is off;
click it to turn the service on or off (it runs the same `/<command> on|off`
the slash command does and persists the choice, so the last selected value comes
back on the next run; for `LAZY` it runs `/tools lazy on|off`). The `AUTO` chip in the bar itself turns autopilot
off with one click, and the `YOLO` chip left of the zoom slider is always
there, so YOLO mode can be turned on or off from the bar (as `Alt+Y` does).
On Linux, `Details` also has a `DESK` chip. It opens a dialog instead of switching at once, and
stands in the bar itself while `DESK` is on.

### Let a model look at a window

On Linux, a model in a chat can look at windows that you choose, for example at the program it is
changing. In a chat it can only look. A desktop step of a workflow can also click and type, and asks
you before each action; see [QUICKSTART.md](QUICKSTART.md). It clicks the place in the window that is
to get the text or the key first, because no program can ask the desktop for the focus, so keep the
window uncovered. Only one desktop step works at a time.

1. Type `/desk on`, or click `DESK` in `Details`, and press **Turn on**.
2. Press **Add window** and choose a window in the dialog of your desktop. Add more the same way.
3. Give each window a name that the model will understand, such as "Calculator".
4. Ask the model to look at it. Each look is in the transcript, with the picture.

The chip shows how many windows are shared (`DESK 2`). **Stop sharing** ends one, **Turn off** or
`/desk off` ends all.

- **The pictures go to the provider of your model.** The model needs vision.
- Only you can turn `DESK` on, with the button. No model, command of a model, job or project file
  can, and YOLO does not either.
- `DESK` stays on after a restart, but no window is shared until you choose one again.
- A minimised window shows nothing. A covered one works.
- Some desktops let programs look at a window but not act in it. Looking works there; a desktop step
  ends at its first action and says so.
- A sub-agent of the chat can look too, and so can a workflow that you start from the chat.
  Scheduled jobs and the workflows they start, the HTTP server and editors that connect over ACP
  cannot. Nor can a chat while something other than the app sends to it.
- To be asked before each look, or to forbid it, write a permission rule for `desk_look`. YOLO and
  `--yes` skip such rules; see
  [the permissions how-to](docs/howtos/permissions.md#desk_look-looking-at-windows).
- If the dialog says that `cdmn-desk` is missing, build it with
  `cargo build -p codemason-desk`, or install a package.

A new session starts with an empty Transcript tab that shows three starter
actions; clicking one fills the prompt.

Replies render as Markdown: headings, lists, tables, links (open in your
browser) and highlighted code blocks. Your own turns appear in a card marked
`You`. Attached images show as thumbnails; click one to see it full size.

Tool calls fold into one row per run, such as "Read 4 files, edited 2 files,
ran 1 command (12 s)"; click it to see each call. `/verbosity medium` folds
only the model's reasoning and `/verbosity high` shows every call. Reasoning
appears under a "Thinking" row with its line count at the right; a thought
shows its first 5 lines, and a longer one ends in a `more...` link that opens
the whole thought in place. Clicking the row (or "Collapse all") closes it back
to that 5-line preview.
`/thinking-display show` shows every thought in full without a row and
`/thinking-display hide` removes them.

Edits show their diff under the call, up to 10 lines; a longer diff ends in a
"n more lines..." banner whose **Open diff** button shows the message's changed
files in an overlay (its close button is at the top right; Esc or a click
outside it closes it too). The overlay and the Diff pane share one view. Its row of buttons steps through the
files and the hunks and switches the layout and the reviewed mark; a button
with nothing that way (the first hunk, the last file) is greyed out, and a
readout at the right of the row says which hunk and which file you are on.
In the overlay, or after a click in the pane, the same moves have keys: `]` and `[` for the next and
previous hunk, `n` and `p` for the next and previous file, `v` to switch
between unified and split, and `m` to mark a file reviewed. Every button names
its key when you hover it. The pane's **Close diff** button, at the right of
its header, closes it; the dock tab's own Close does too.

The window follows the operating system's dark or light setting. `/theme`
opens a picker that previews each theme as you move through the list: Enter
keeps it, Esc goes back. `/theme <name>` switches directly, for example
`/theme light`, `/theme high-contrast` or `/theme nord`. The theme you choose
is saved as `"theme"` in `~/.config/codemason/codemason.json`, so the next
start opens in it. Your own themes are JSON files in
`~/.config/codemason/themes/` or the project's `.codemason/themes/`; see
[`docs/howtos/slashcommands/theme.md`](docs/howtos/slashcommands/theme.md).

When the Model Router is active the status bar shows the actual downstream
model and tier, e.g. `Model Router (claude-sonnet-4-20250514) / complex`.

### Example: Ollama Cloud with `kimi-k2.7-code`

1. Type `/provider`.
2. Choose **Ollama Cloud**.
3. Enter your Ollama Cloud API key if prompted.
4. Select **`kimi-k2.7-code`** from the model list.
5. Confirm.

The status bar will update to something like:

```text
ollama_cloud/kimi-k2.7-code
```

Other providers work the same way; only the available model list and the
required credentials differ.

### Available providers

codemason supports these providers out of the box:

| Provider                | Typical credential           | Notes                                |
| ----------------------- | ---------------------------- | ------------------------------------ |
| Anthropic               | `ANTHROPIC_API_KEY`        | Claude family                        |
| OpenAI                  | `OPENAI_API_KEY`           | GPT family                           |
| Google Gemini           | `GEMINI_API_KEY`           | Gemini models                        |
| Hugging Face            | `HF_TOKEN`                 | Open-source models via Inference API |
| GitHub Copilot          | IDE token (auto-discovered)  | No separate API key                  |
| Ollama                  | none (local)                 | Local or remote Ollama server        |
| Ollama Cloud            | `OLLAMA_API_KEY`           | Managed Ollama endpoints             |
| Azure AI Foundry        | `AZURE_AI_FOUNDRY_API_KEY` | Microsoft Azure-hosted models        |
| Azure Resource          | per-entry `api_key_env`    | File-based Azure deployment config   |
| Amazon Bedrock          | AWS credentials              | AWS SigV4 signing                    |
| Generic OpenAI          | `GENERIC_OPENAI_API_KEY`   | Any OpenAI-compatible endpoint       |
| XAI                     | `XAI_API_KEY`              | xAI / Grok models                    |
| Model Router            | cluster of providers         | Virtual provider that routes prompts |

Use `/provider show` to inspect currently configured providers and their
settings, and `/provider router` (or `/router help`) to set up the Model Router.

---

## 3.1 Configuration snapshots

The `/config` slash command family lets you inspect and back up your global
`codemason.json` without leaving the window.

```text
/config show          # show working dir, data/config dirs, storage, code index, memory, agents
/config save          # snapshot the current global codemason.json under ~/.config/codemason/saves/
/config list          # browse saved snapshots and restore one with Enter
```

`/config show` is useful when checking which config file is active or whether
the code index and memory directories exist.

---

## 3.2 Tool listing

Every tool the registry holds is advertised to the model. `/tools` shows the
help block and `/tools list` (alias `/tools show`) prints one row per registered
tool with its source and description.

```text
/tools
/tools list
```

A tool you expect but do not see is not registered: the subsystem that owns it is
inactive. The ten codeindex tools, for example, appear only while the code index
is on (`/codeindex on`).

---

## 3.3 Autopilot

Autopilot lets the agent continue iterating autonomously after each turn until
it calls `task_complete`, hits a user-defined limit, or you run `/autopilot off`.

```text
/autopilot on
/autopilot on --max-tokens 16000 --max-time 300
/autopilot status
/autopilot off
```

`Alt+O` (Linux/Windows) toggles autopilot without leaving the keyboard: it drives the same
state machine as `/autopilot on|off`, but because a key chord cannot carry flags
it applies a default 5000-second (`--max-time`) limit — a stray keystroke cannot
start an unbounded run. Use `/autopilot on` with no flags when you want a run
with no time limit. Pressing `Alt+O` again stops the run.

While a `/spec impl` run is paused, autopilot stays on but sends nothing: your next
prompt continues the run, and autopilot with it. The run then sends the task that is
still open again. Auto-fix messages wait in the queue
meanwhile, and a prompt of yours goes past them.

The status bar shows an `AUTO` chip while autopilot runs; clicking it runs
`/autopilot off`.

---

## 3.4 Startup timings and run-cost banner

After launch, codemason records how long each startup stage took. Run `/startup`
at any time to see a breakdown such as config load, provider health check,
code-index startup, and session creation.

When an agent run completes, a transient banner appears at the top centre of the
window, below the pane tabs:

```text
* run complete * 84210+2104 tokens * ~$0.0462 * 38.2s
```

It shows input+output tokens, the cost and the duration. The cost reads:

| Text | Meaning |
| --- | --- |
| `$0.0462` | The provider reported the charge |
| `~$0.0462` | Estimated from list prices |
| `at least $0.0462` | A part of the run has no known price |
| `cost unknown` | No price is known |
| `free` | The price list says that the model is free |
| nothing | Not billed per token: a local model or a ChatGPT login |

`+ sub-agents ~$0.1130` after it is what the sub-agents cost that ended during the
run. The log panel gets the same with the model and the cached tokens; `/cost` shows
the whole session.

The banner goes after 15 seconds, by any keypress or by its Dismiss button; if you
start typing the next prompt, the first character is preserved rather than being
swallowed. Until then it can cover some of the pane tabs.

---

## 4. Issuing prompts to codemason

Click in the **Prompt** pane at the bottom and type your prompt. A click puts the
caret where you clicked, so you can fix a word in the middle of a long prompt.

Press **`Enter`** to send.

The **minus** button at the left end of the prompt row closes every expanded
block in the transcript at once: the folded tool-call rows and the `Thinking`
rows. Blocks you open afterwards stay open.

### Multi-line prompts

- Press **`Shift+Enter`** or **`Alt+Enter`** to insert a newline without sending.
- Press **`Enter`** to submit.

### Example prompts

```text
Explain the purpose of the codemason-types crate
```

```text
Refactor src/main.rs to split the CLI argument parsing into a separate module
```

```text
Add unit tests for the bash permission command-name extraction logic
```

### Mentions and attachments

- Type **`@`** to open the file picker and mention a file in your prompt.
  Add `#20-45` (or `#20`) after the path to send only those lines:
  `@src/main.rs#20-45`.
- Type **`/editor`** (or press `Ctrl+G` then `e`) to write the prompt in
  `$VISUAL` or `$EDITOR`; save and quit the editor to put the text back. Only the
  prompt of that session is locked meanwhile, and one editor can be open at a time.
  If you close the session before the editor, the text is not lost: the log names the
  file that has it.
- Type **`/`** to open the slash-command menu. **`Tab`** completes the highlighted
  command; `Up`/`Down` move the highlight and `Esc` closes the menu.
- Attach images: see "Attaching files" below.
- Pending attachments appear above the prompt before you send.

### Attaching files

- **Ribbon** — choose **Insert > Images** to open the native file dialog and
  pick one or more images (png, jpg, jpeg, gif, webp, bmp, tiff). Cancelling
  the dialog changes nothing.
- **Clipboard** — paste an image from the clipboard into the prompt, or press
  **`Alt+V`** (Linux/Windows), to stage it as an attachment.
- **Drop files** from your file manager anywhere on the main window or on the window
  of a session. An image is attached, and any other file or folder is mentioned with
  `@`. It goes to the session which that window shows. Nothing happens while a dialog
  or a right-click menu is open there, in a window that shows only a
  workflow or a tab such as `Log`, or in the main window while its session is in a
  window of its own. Only files and
  folders can be dropped, not text or a picture from a web page.

The ribbon's **File** tab has **Open** (register a project folder, as
`/project add <path>`) and **New** (start a session in a new folder, as
`/session new <path>`). A folder you pick is handed to codemason as a path,
never as command text, so a name with spaces, quotes or a leading `--` works,
and a folder outside the launch directory and every configured root is asked
about first: **Trust folder** adds it to your user
`dirs.allowed_roots` (in `~/.config/codemason/codemason.json`) and opens it at
once, while **Cancel** opens nothing. **Config > Setup > Dirs** lists those
roots and adds another folder the same way, as `/dirs add roots <path> --global`
does, with no reload needed.
The **Help** tab's **About** opens a dialog with the
CodeMason logo, the version, a link to the repository, the author with their
email address, and the license with a link to its text; the `X` in its headline,
`Esc` or a click outside dismisses it, it fits the smallest window, and the
app's shortcuts do not act behind it. On macOS the menu bar also carries About
and Quit (`Cmd+Q`).

The ribbon's **View** tab holds **Theme**. The side panels are their own tabs in
the left column (Sessions, Context, Auto-fix, Log, Tasks, Memory), each with its
count in parentheses, beside the name or under it when the column is narrow, so
the ribbon and the macOS menu bar carry no panel toggles: a panel is opened by
clicking its tab or by its shortcut.

Ribbon, quick access, menu and status-bar buttons run the command's backend
directly instead of typing a `/<command>` line, so a click takes effect at once
even mid-turn. A button that needs more than a click asks for it: **Insert >
Template** opens a picker over your templates with an arguments field,
**Agent > Swarm** asks for the goal, and **Agent > Cleanup** opens the cleanup
dialog described below.

### Cleaning up unused folders

**Agent > Cleanup** (at the end of the **Agent** tab, in its own **Maintenance**
group) opens a dialog listing what codemason has left on disk that no live work
is using, under three headings:

| Heading | What it lists |
| --- | --- |
| **Worktrees** | The unused session worktrees of every listed project - the ones only archived sessions use - less any directory an open session view is sitting in. |
| **Swarm folders** | Team folders whose name starts `swarm-` that no live team manager drives and no open session is using. |
| **Team folders** | The other team folders in the same state. |

Each row is a checkbox: the label names the item (`project / branch` for a
worktree, the team's name otherwise) and the second line is the folder.
**Select all** / **Select none** tick or clear every row, and **Delete** stays
disabled until something is ticked. **Delete** removes the ticked entries and
reports the pass in the transcript as a `/cleanup` reply, naming every removed
item and every item kept with the reason. **Cancel**, `Esc` or a click outside
removes nothing.

The rules are conservative because the action is destructive. A worktree with
uncommitted changes is never removed (and never with `--force`). A team folder
whose roster still has a live or shutting-down teammate is kept and named, by
the same guard `/team cleanup` and `/team delete` use. Every entry is re-checked
at the moment of removal, so a folder that became busy after the list was drawn
is kept rather than deleted. If the scan itself could not read something - the
project list, one project's worktrees, a project's team root - the dialog draws
those reasons under a `SCAN_INCOMPLETE` heading instead of saying
`Nothing unused`, so an empty list is never mistaken for a clean tree.

### Clipboard

- **`Ctrl+C` | `Cmd+C`** — copy the keyboard selection to the clipboard when one is active; otherwise it arms quit (confirm with `Ctrl+D`).
- **`Ctrl+X` | `Cmd+X`** — cut the selection from the prompt.
- **`Ctrl+V` | `Cmd+V`** — paste at the cursor, replacing any active selection.
- **Right-click** in the prompt — opens a context menu with **Copy**, **Cut**
  and **Paste**.
- **Drag over transcript text** to select it, then `Ctrl+C` | `Cmd+C`.
- **Right-click** a message — **Copy** (the text you selected before the
  right-click; disabled when nothing is selected), **Copy as
  Markdown** (the whole message's source) or **Quote in reply** (puts the
  message in the prompt as a `>` quote).
- **Code blocks** have **Copy**, **Wrap** and **Insert** buttons; Insert puts
  the code at the end of the prompt.
- **`/clip`** — copies the entire rendered contents of the message window (the
  plain-text transcript) to the system clipboard in one step. The ribbon's
  **Copy transcript** runs it.

### Permission prompts

When the agent asks to edit a file or run a command, the card shows the
diff it will make or the full command, so you can check it before allowing it.

When codemason wants to run a shell command, write a file, or perform another
protected action, a card with `Permission required` appears in the transcript of the
session that asks. The Workflow tab shows it as well, above the workflow. You have
120 seconds to:

- **`y`** — allow once
- **`a`** — allow always for this session
- **`n`** — deny

The buttons `Allow`, `Allow always` and `Deny` do the same. Until you have answered,
what you type does not go into the prompt.

The card shows a live countdown (e.g. `(1:45 remaining)`) and how many requests are
queued. Each session has its own requests: one never stops another session.

### The input queue and the queue-control menu

The input field stays live while the agent is executing. Instead of rejecting
your message with `busy - wait for the current turn to finish`, pressing
**`Enter`** appends it to a bounded FIFO **input queue** (maximum 32 entries).
The queued entries are listed above the prompt with a count, for example `03`
for three queued entries. The oldest queued entry runs automatically when the
running turn ends, and the count decrements each time. Nothing is shown when the
queue is empty.

Each listed entry starts with a **delete button** (a cross) just before its
text, labelled `Delete queued entry 1`, `Delete queued entry 2` and so on, so a
single queued prompt can be dropped without opening the queue-control menu, and
the cross is read as belonging to the entry beside it rather than the one below.
The button removes only its own entry; the count decrements and the list closes
when the last entry goes. A long entry's text truncates at the pane's edge
rather than pushing the button out of reach.

A queued entry is added to the **input history** the moment you press `Enter`
(so `Up` recalls it immediately), not when it runs, and it is not echoed into
the message window until it is actually dispatched.

A **slash command** (`/…`) is queued exactly like a plain message while a turn
is running (FR-017 amendment): pressing `Enter` on `/status`, `/agent`, or a
`queue`-style command appends it to the queue and it runs at the next turn
boundary (or immediately via the queue menu's `Next` / `/queue next`). A synchronous
command leaves the boundary free, so a run of consecutive queued commands
executes back-to-back rather than stalling behind the first. At queue capacity
the command is rejected and restored to the input field, so nothing is lost.
Only **bang commands** (`!…`) keep the `busy - wait for the current turn to
finish` refusal.

Press **`Alt+Q` | `Cmd+Alt+Q`** during a run to open the **queue-control menu** — a centred
overlay with exactly four options. Use **`Up`**/**`Down`** to move the highlight
and **`Enter`** to activate the highlighted row:

| Option        | Behaviour |
| ------------- | --------- |
| `Next`        | Stops the running turn and immediately dispatches the **oldest** queued entry, then closes the menu. FIFO order is preserved. `Next` is shown as non-selectable when the queue is empty (the highlight skips it). |
| `Stop` / `Resume` | While a turn is executing the row reads **`Stop`**: it halts the agent exactly as pressing `Escape` would and does **not** advance the queue. When the agent is already stopped the same row reads **`Resume`**: it restarts the interrupted work. |
| `Clear`       | Opens a `Clear the input queue?` confirmation dialog with `Clear queue` / `Cancel`. **`Cancel` is the default**, so pressing `Enter` without changing the selection changes nothing; only `Clear queue` empties the queue. Selecting `Cancel` or pressing `Esc` closes the dialog and leaves the queue, the input buffer, and the staged attachments untouched. |
| `Show`        | Opens a scrollable **queue panel** listing every queued entry oldest-first with a block cursor (see below). |

`Esc` dismisses the menu taking no action — the input buffer, staged
attachments, the queue, and the running turn are all left untouched. Queued
entries survive a cancelled turn, an agent error, or a compaction; they are
only removed when they are dispatched or explicitly cleared.

The queue belongs to its session and goes on when you select another one. If the
automatic compaction before a prompt fails, that prompt goes back into the input
with its attachments, and the queue and autopilot wait until you send it or erase
its text. `Next` runs the oldest queued entry before it.

#### The `Show` queue panel

The `Show` row opens a panel that lists every queued entry, oldest first, with a
block cursor marking the highlighted entry. Use it to inspect, reorder, or prune
the queue without leaving the window:

| Key      | Behaviour |
| -------- | --------- |
| `Up` / `Down` | Move the block cursor up and down the list; the panel scrolls to keep the highlighted entry visible. |
| `Enter`  | Moves the highlighted entry **one step toward the front** of the queue, so it runs sooner, and keeps the cursor on it. Press `Enter` again to walk it further forward; at the front it is a no-op. The order of every other entry is preserved. |
| `Del`    | Removes the highlighted entry from the queue (the counter decrements). |
| `Esc`    | Dismisses the panel. |

Only `Esc` closes the panel; `Enter`, `Del`, and the navigation keys keep it
open and repaint it immediately. The panel never touches your in-progress draft
or staged attachments.

There is also a `/queue` slash command that inspects the same queue from the
prompt:

| Sub-command  | Behaviour |
| ------------ | --------- |
| `/queue list` or `/queue` | Lists the queued entries in submission order (oldest first) with the queue depth. |
| `/queue clear` | Empties the queue immediately; the counter disappears. |
| `/queue next`  | Dispatching the oldest entry immediately. While a turn is still executing the action is deferred to the turn boundary (it never overlaps a running turn or a compaction); use the queue menu's `Next` to stop the current turn and run it now. |
| `/queue help`  | Shows the sub-command usage. |

---

## 5. Goal-driven loops with `/loop`

The **`/loop`** slash command runs a goal-driven agentic loop: codemason picks
the agent you name, then iterates **plan → act → observe** — planning the
next action, executing tool calls, feeding each observation back into the
model's context — until a stop condition fires. Four stop conditions end the
loop, each rendered as a status-aware end banner with the iteration count:

| Termination status | Stop condition |
| ------------------ | -------------- |
| `completed` | Goal achieved: the model responded without tool calls, and the verification command exits successfully or, without one, the goal check finds the goal met |
| `error` | An unrecoverable stage failure (provider transport, tool panic, context overflow, permission hard-deny); the failed stage is **not** retried |
| `budget_exhausted` | The step limit or token-cost budget was consumed **before** the next LLM request |
| `interrupted` | You pressed `Esc` mid-loop, or stopped it with `/loop stop`; you can go on with it later, and a rollback offer may follow |

### Usage

```text
/loop                              # open the interactive setup dialog
/loop <agent> <goal text...>       # start immediately with documented defaults
/loop pause                        # pause it after the current step
/loop resume                       # go on with a paused loop, or one that missed its goal
/loop stop                         # end it, running or paused
/loop status                       # goal, state, steps, tokens and the last check
```

The one-shot form activates the documented defaults: step limit **512**
(or `loop.max_steps` from `codemason.json`), config cost limit, checkpoints
**on**, no verification command, and no restrictions. Three flags override
the run's budgets: `--max-steps N`, `--cost_limit N` (or `--cost-limit N`),
and `--timeout N` (checkpoint-prompt seconds). An empty or
whitespace-only goal never starts a loop — the dialog shows an error naming
the missing field (`goal`) and re-opens for correction; the one-shot form
prints usage help instead.

### Goal format

A goal is the structured contract the loop iterates against. All fields
except the success state are optional:

| Field | Meaning |
| ----- | ------- |
| **Success state** | What must be true for the loop to complete (plain text) |
| **Verification command** | Runs automatically when the model responds without tool calls; success completes the loop, failure appends its output as the next observation (steps remaining) or ends `budget_exhausted` (no steps left) |
| **Scope boundaries** | Path globs the loop's file operations must stay inside |
| **Constraints** | Read-only path globs — writes are denied and returned as observations (anti-cheat: never satisfy the goal by modifying them) |
| **Tool set** | Restricted tool surface; calls outside the set are denied with a scope observation |
| **Budget** | Maximum iterations and maximum accumulated tokens before `budget_exhausted` |

### Setup dialog

With no arguments, `/loop` opens a setup dialog with an agent selector
(arrow keys), goal field, verification-command field, scope field
(comma-separated globs), constraints field, tool-set field, step-limit field (default 512), cost-limit field (from
config), and a checkpoints toggle
(default on). `Esc` cancels without starting anything and preserves all
entered values for the next `/loop` in the same session.

### Budget + checkpoint tunables

```json
{
  "loop": {
    "max_steps": 512,
    "cost_limit": 200000,
    "error_retry_allowance": 3,
    "checkpoints": true,
    "checkpoint_timeout_secs": 120,
    "judge": true,
    "judge_model": null,
    "max_goal_checks": 10
  }
}
```

- `max_steps` — iterations before `budget_exhausted` (FR-013); a per-agent
  `agent.<name>.max_steps` wins over the loop-level budget.
- `cost_limit` — accumulated input + output tokens before
  `budget_exhausted` (FR-014); `null` disables the gate.
- `error_retry_allowance` — consecutive recoverable tool failures before the
  loop stops with `error` (FR-012).
- `checkpoints` — force a human-approval prompt before destructive actions
  (file deletion, config writes, dependency installation, destructive git
  operations) even when an allow rule would auto-approve them (FR-015); a
  prompt timeout is treated as denial.
- `checkpoint_timeout_secs` — seconds a checkpoint prompt waits before the
  safe-choice denial applies.
- `judge` — without a verification command, let a separate model call decide
  whether the goal is met. It costs one call each time the agent says it is done.
- `judge_model` — the model of that call, such as
  `{"provider_id": "ollama", "model_id": "qwen3:latest"}`; `null` is the model of
  the session.
- `max_goal_checks` — how many checks may find the goal not met before the loop
  pauses; at least 1.

### Pause and resume

A loop is stored while it runs, so it outlives the app. It is **paused**

- when you type `/loop pause`,
- when you close codemason, or it crashed (then it can take a minute to show),
- when `max_goal_checks` checks found the goal not met, or it could not be checked.

Nothing goes on by itself. Press `Resume` on the loop's card in the `Session map` tab, or
type `/loop resume` in its session. The loop goes on with the steps and tokens it had. You
can resume a loop that was stopped, failed or used up its budget in the same way, until you
press `Acknowledged` on its card; one that used up its budget gets the same budget again.

While a loop is paused, its session is a normal one, and what you write there is an ordinary
message. To start another loop there, first resume or stop the paused one.

### Rollback flow

When a loop terminates, codemason shows the change summary as a diffstat line
and offers a **one-key rollback**: `Enter` accepts and restores the pre-loop
workspace snapshot; `Esc` (or any other key) declines and keeps the changes.
Rollback is snapshot-only when the workspace is not inside a git repository —
the loop warns you before writing anything in that case.

---

## 6. Research with `/research`

Use the **`/research`** slash command to gather information from the web and
cross-reference it with local files.

```text
/research create async-patterns "Rust async runtime design patterns"
```

codemason will:

1. Search the web for relevant pages.
2. Fetch key pages.
3. Cross-reference findings against your local codebase and project memory.
4. Write a self-contained dated `RESEARCH-<YYYY-MM-DD>.md` report.

### Common forms

```text
/research create headless-testing "best practices for headless browser testing"
/research create rust-patterns "Rust design patterns" --use-local
/research create rust-patterns --from-url https://example.com/article
/research create rust-patterns --from-file ./path/to/document.pdf
/research create small-suvs "compare the top 5 small SUVs in the UK" --type compare
/research create ai-models "AI model releases" --type track --age 30d
/research update rust-patterns --type track
/research export ai-models --update
/research list
/research open rust-patterns
/research search "async runtime"
```

`/research list` prints an aligned table (NAME, TITLE, STATUS, CREATED,
MODIFIED) in a preformatted block so the columns are not distorted by
markdown rendering; `/research search` prints a bullet list of matches.

There are three types. A **report** says what is known about a topic. A
**comparison** (`--type compare`) finds alternatives, compares them on quoted values
and ranks them. A **tracker** (`--type track`) follows a topic: each update writes a
newsletter with what is new, changed, removed or not confirmed. The last two need a
selected model.

**Research > Create** is one short screen: choose Report, Comparison or
Tracker, type the topic, and pick the depth. The line under the depth says what
the run can cost. **Published** limits how old pages may be. **Ctrl+Enter** or
**Start research** starts the run.

While a run works, its card shows the step it is in ("Step 4 of 7: researching 5
alternatives"), a row per alternative, what was read so far and what it does now
or waits for. The status bar shows `Research: 4 of 7`, or `Research: waiting for
your check` (click it to go to the card or the list). A finished card says what
was found and offers what fits its type: **Open report**, **Open comparison** or
**Open newsletter**, **Build deck** for a report, **Schedule** for a tracker, and
**Open folder**. A failed card states the error with **Retry** and **Copy
error**. **Research > List** searches and
sorts items, names the type of each, keeps the types you choose with **Reports**,
**Comparisons** and **Trackers**, shows archived ones behind **Show archived**, and has a
menu per row (View deck, Open folder, Copy path, Update, Track changes, Archive/Unarchive,
Delete). A tracker shows what its last edition found, such as `+4, 2 changed, -1`.
When nothing is left, **Clear filters** gives the items back.
**Track changes** turns a finished report into a tracker, after telling you what that
means. The
report viewer shows the item's status and sources, the same actions, an
outline of headings, and **Ctrl+F** to find text. For a comparison it opens on
**Comparison**: the ranking, stars to try another importance (never saved), and a
grid in which you choose a value to see its quotes and pages. For a tracker it opens
on **Updates**: every newsletter, newest first. **Export** writes the document that is
open.

A running research card has a **Stop** button in its header; the ribbon's
Research tab has **Stop** too, for the newest run. `/research cancel <name>`
does the same. A stopped run's card reads **Stopped**. If a report had finished
gathering, `/research continue <name>` picks it up without fetching again.

The `create` form supports a number of optional flags:

- `--from-url <URL>` — fetch the URL and use its content as the research subject.
- `--from-file <PATH>` — extract text from a local document (PDF, TXT or MD) and
  use it as the subject.
- `--use-local` — include local files and prior specs in the analysis.
- `--use-specs` — cross-reference existing `specs/`.
- `--use-low-relevance` — keep low-relevance web sources instead of filtering
  them out.
- `--depth shallow|standard|deep` — how much to search and read, for all three types.
- `--age <SPAN>` — read only pages published in the last `30d`, `6m` or `2y`. Pages
  without a date are left out.
- `--alternative <NAME>` and `--property <TEXT>` (repeatable) — what a comparison
  compares, and on what. For a tracker `--property` names a detail to record.
- `--format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter`
  — choose the output artifact. `newsletter` emits only the reader-facing
  sections (topic, executive summary, top 10 implications, open questions,
  concepts, findings, findings relationship diagram) and drops the audit-trail
  blocks, so the document reads as a newsletter rather than a report.

`--from-url`, `--from-file`, `--use-local`, `--use-specs` and `--format` are for
reports only.

PDF, Markdown, Word (`.docx`) and PowerPoint (`.pptx`) files on the web are read
without an option. A page built by JavaScript is read in an installed Chrome, Chromium
or Edge; without one, and on Windows, it is skipped. A run keeps to the `robots.txt`
and `agents.txt` of a site, and skips a site when one of them exists but cannot be
read. **Source support** in a document says how well independent sites back a finding,
value or item.

Reports are saved under `research/<name>/RESEARCH-<YYYY-MM-DD>.md`. The primary
report uses the item's creation date, so it is stable from creation onwards;
each later run (including a same-day `/research update`) writes its own dated
file and leaves the earlier one in place. Open the report with
`/research open <name>` - it resolves whichever report exists rather than
assuming a file name. Quality-assurance detail (contradiction graph, loci
analysis, depth investigation, reconcile, tensions, audits) is kept in the
companion `CORPA-<YYYY-MM-DD>.md`; it includes a `Sources Reference` copy of the
References Index so `[#N]` citations resolve in both documents. An item created
by an older codemason keeps its undated `RESEARCH.md` / `CORPA.md`, which resolves
the same way.

While the run is gathering, it reports on one **progress card** in the
transcript of the session that started it - not on the status line, and not in
a separate view above the message pane (that panel is gone). The card's headline
names the run and carries a marker that turns while it works, then a `Complete`
or `Failed` badge; under it are the topic, a rail of the phases the run has
reported (one node per phase, so ten synthesis steps are one node), one line
saying what it last did, the fetched / failed / excluded counts with the zeros
left out, and the web phase's window as a progress bar. A `28 steps` row opens
the full log, which is where the per-engine sweep, each captured URL and each
fetch failure are still listed - the card is the summary, the log is the
detail. `/research deck` draws the same card over its fixed stage list, so one
run is one shape whichever command started it.

The **Create research** dialog (ribbon **Research > Create**) sends the same
command you could type. Its **Options** depend on the type: the alternatives and
properties of a comparison, the details a tracker records, or this project's
files for a report, and always the item's name, which follows the topic until
you type your own. When the words of the topic look like another type, a line
under it offers to switch; nothing switches by itself. Every other option of
`/research create`, such as `--site`, `--tag` or `--review-plan`, is typed in
the prompt, and what `codemason.json` sets applies either way.

Before a comparison or a new tracker reads its pages, the window shows the list it
will work from, **Check the comparison** or **Check what to track**:

- Remove an alternative with its **x**; one that a site named moves to **Also
  seen**, where a press takes it back. **Add alternative** adds your own, one name
  per Enter, up to 12; a comma is part of the name.
- For each property, say whether higher or lower is better or the run should judge,
  and set its importance with the stars (click, or the arrow keys or 1 to 5). One
  you removed is offered under **Removed** and comes back as it was.
- For a tracker, change what one entry is and which details to record, up to 5.

The run goes on by itself after 5 minutes. The first change, also a letter typed in
an add field, stops that clock, and the run then waits for **Continue** or **Stop
run**. Esc, the **x** at the top or a click outside only hides the screen: the run's
card says **Waiting for your check**, and its **Review list** button opens the list again. The
screen does not come up while you are writing a message; the card offers it
meanwhile. `--no-review` skips the check.

> Note: web research uses keyless search by default; a `TAVILY_API_KEY` or
> `LANGSEARCH_API_KEY` can be configured in `codemason.json` for higher-quality
> results.

---

## 7. Creating a specification and plan with `/spec`

The **`/spec`** slash command creates a tracked specification (`SPEC.md`) and
an implementation plan (`PLAN.md`) for a feature.

### Create a new spec

```text
/spec create add-user-authentication
```

codemason asks a few clarifying questions if needed, then generates:

- `specs/add-user-authentication/SPEC.md` — requirements, scope, acceptance criteria
- `specs/add-user-authentication/PLAN.md` — tasks, dependencies, effort estimates
- `specs/add-user-authentication/TESTPLAN.md` — manual test plan with `TC-NNN` test cases

### Regenerate plans after editing a spec

```text
/spec update add-user-authentication
```

`/spec update` re-reads the existing `SPEC.md` and regenerates `PLAN.md` and
`TESTPLAN.md` to match the current requirements. The `SPEC.md` file is not
modified; existing task IDs are preserved where unchanged. Archived specs
cannot be updated.

### List and validate specs

```text
/spec list
/spec validate add-user-authentication
/spec status add-user-authentication
```

### Track progress

As you implement tasks, codemason can update the spec status automatically:

```text
/spec task add-user-authentication T-001 completed
```

Specs are stored in the `specs/` directory by default. They are intended to be
user-managed working documents, not part of the main git tree unless you choose
to commit them.

### The Spec menu

The ribbon's **Spec** tab (just before **Help**, and the **Spec** menu in the
macOS menu bar) carries the three spec actions you would otherwise type, each
running the same backend `/spec` runs with no command line involved:

| Entry | What it does |
| --- | --- |
| **Create** | Opens a dialog with the `/spec create` options: **Name** and **Requirement** (both required), then the optional **From research** and **Target folder**. Create stays disabled until the name is a valid spec ID (letters, digits, `-`, `_`) and the requirement is filled in. `Enter` in any field creates the spec, under the same rule. |
| **List** | Lists every spec under this project's `specs/` in the message window, exactly as `/spec list` does. Each activation opens its own report, so a second **List** never continues the first one's table. |
| **Implement** | Opens a picker of this project's specs, each with its status and title, and starts the chosen one's implementation the way `/spec impl <spec-id>` does. A spec already `implemented` or `verified` is listed but cannot be chosen, because `/spec impl` refuses it. |

`Esc`, **Cancel** or a click outside a dialog closes it without running
anything. None of the three types a `/command` into the prompt, so a click
takes effect at once and a requirement containing quotes or a leading `--` is
the requirement it names.

**Create** and **Implement** start work on the session, so while a turn is
executing they refuse rather than run: the report says the agent is still
executing and nothing was started, and names the typed `/spec ...` command,
which queues for the next turn boundary like any other command. **List** only
reads what is on disk, so it reports at once even mid-turn.

---

## 7a. Scaffolding a new project with `/new`

The **`/new`** slash command scaffolds a brand-new project in the current
directory (it must be empty apart from codemason artifacts). The same surface is
available as the `cdmn new` CLI subcommand.

### Scaffold a minimal project

```text
/new --language rust --type cmdline
```

The command streams each step into the message window as it completes
(guard, file emission, git init, remote status), then prints a summary with
the created files. Generated content:

- the codemason workspace: `.codemason/`, `specs/`, `log/`, `.gitignore`, `AGENTS.md`
- a runnable hello-world artifact set for any of the 26 supported application
  languages (`rust`, `python`, `go`, `typescript`, `shell`, ...) in a
  `library`, `cmdline`, `tui`, or `gui` layout, or sample-document stubs for
  data and build formats (`json`, `yaml`, `sql`, `cmake`, `maven`, ...);
  `/new help` lists every accepted value
- starter docs: `README.md`, `QUICKSTART.md`, `STATS.md`, `docs/`
- a git repository with an initial commit

### Add hosting and stacks

```text
/new --language rust --type cmdline --stack axum --github
```

`--stack axum` layers an axum server starter over the base Rust layout
(`warp`, `raylib`, `gtk4` and `ratatui` are also known stacks; `/new help` lists them all); `--github` creates a private
GitHub repository, sets it as `origin`, and pushes. Use `--gitlab` instead
for GitLab. The two hosting flags are mutually exclusive, and a failed
remote step never undoes the local scaffold.

### Help

```text
/new help
```

Prints the usage page with the flag table and the supported language/type
values (derived from the scaffolder's registries, so they cannot drift).

---

## 7b. Managing plugins with `/plugins`

The **`/plugins`** slash command manages sandboxed Codex- and Claude
Code/Desktop-dialect plugins from the window. Enabled plugins contribute tools
(registered as `plugin_<id>_<tool>`) and slash commands. The same operations
are available from a shell as `cdmn plugins <sub>`.

```text
/plugins list --verbose          # list plugins, state, contributions, telemetry
/plugins add ./my-plugin         # install (enabled; loads next session)
/plugins enable my-plugin        # load and register its tools/commands
/plugins test my-plugin          # isolated harness: load + invoke each tool once
/plugins disable my-plugin       # unload and deregister (files kept)
/plugins remove my-plugin        # uninstall (refused while enabled)
/plugins help                    # usage block
```

Reports render in the message window with a `From: /plugins <sub>` header.
`/plugins test` prints one `[ ok ]`/`[fail]` line per harness step and confirms
the harness was unloaded with the live session untouched. Any of `/plugins`
with no arguments, `/plugins help`, or an unrecognised subcommand prints the
usage block. Plugins are discovered under `.codemason/plugins/` (project) or
`~/.config/codemason/plugins/` (user-global); set `plugins.enabled: false` to make
the subsystem inert.

An enabled plugin's non-tool contributions are bridged too: `commands/*.md`
prompt commands appear in the `/` menu, `skills/` directories join skill
discovery, `mcpServers` connect as `<plugin-id>.<server>`, `agents/*.md`
profiles join agent discovery, and `hooks` (declared inline or in a `hooks.json`
file) fire on the matching session lifecycle events. `list` shows a count column
for each kind; `add` records the plugin enabled.

See [`docs/howtos/slashcommands/plugins.md`](docs/howtos/slashcommands/plugins.md).

---

## 8. Stopping the agent with the Escape key

While codemason is actively streaming a response or running tools, press
**`Escape`** in the focused prompt, or click **Stop** in the ribbon, to cancel
the current operation. `Escape` pressed anywhere else (or used to close a menu
or dialog) leaves the turn running.

- The LLM stream stops immediately.
- In-progress tool calls are abandoned.
- You can type a new prompt right away.

`Escape` does **not** quit the application; it only interrupts the current
agent step. `Ctrl+X` also stops a running agent. (The old `Alt+X` binding was
removed; an Alt+letter chord with no binding is ignored and is not typed.)

---

## 9. Quitting codemason

To exit safely, do one of:

1. Press **`Ctrl+D` | `Cmd+Q`**.
2. Type `/quit` in the prompt.
3. Close the window.

Every one of them asks `Quit codemason?` with **Quit** and **Cancel** buttons
(`Esc` cancels), and says how many sessions are open and how many of them are
running an agent turn right now. **Quit** closes the app and cancels those
turns; **Cancel** leaves every session and turn exactly as it was. **Cancel** is
selected when the dialog opens, so a stray `Enter` quits nothing.
If a workflow has unsaved changes, you are asked about those first.
You can also press **`Ctrl+C`** to arm quit mode, then **`Ctrl+D`** to ask.

On X11, codemason also ends when the display goes away, for example when the X server is
stopped or an `ssh -X` connection breaks. It then saves and stops the same things, without
a question, and says in the terminal that the connection to the display was lost. Unsaved
changes to workflows, in the tab and in windows, are lost then. If the display goes away
while the window is being drawn, codemason cannot save, and says so. As long as something
still accepts connections for the display, a failure of the window is reported as a crash. On
Wayland this does not apply: codemason ends with an error when the compositor goes away.

---

## 10. Log panel — `Alt+L` | `Cmd+Shift+L`

Press **`Alt+L` | `Cmd+Shift+L`** to toggle the **Log pane**, a tab beside **Sessions** in the left column.

The Log panel shows a time-stamped (local time), color-coded stream of runtime
events:

| Level     | Meaning                  |
| --------- | ------------------------ |
| `info`    | General information      |
| `tool`    | Tool call / tool result  |
| `warn`    | Warning                  |
| `error`   | Error                    |
| `compact` | Context-compaction event |

The level is a fixed-width column, so every message starts in the same column.

Log entries include the short session ID and step number when available, e.g.
`[a3f7:12]`. This makes it easy to correlate log lines with message bubbles in
the main chat pane.

### Interacting with the Log panel

- Rest the pointer on a line that runs past the pane's edge to read all of it.
- **`Scroll`** with the mouse wheel or drag the scrollbar.
- Press **`Alt+L` | `Cmd+Shift+L`** again to give the front back to **Sessions**.
  When the tab has a window of its own, the shortcut brings that window to the front
  each time.
- `Ctrl+PageUp` / `Ctrl+PageDown` scroll the log.

---

## 11. TASKS panel — `Alt+I` | `Cmd+Shift+I`

Press **`Alt+I` | `Cmd+Shift+I`** to toggle the **TASKS pane**.

The TASKS panel lists tasks for the current session, fetched from the
SQLite-backed storage on every render. A `2 of 5 done` line sits above the
cards, which are ordered active, blocked, to do, done. Each card shows:

```text
[status]                 #<number> - owner
<subject>
-> <active form>
Blocked by #<number> <subject>, ...
```

The number is the task's place in the order the tasks were created. Completed
subjects are dimmed.

| Stored status     | Shown as  | Color  |
| ----------------- | --------- | ------ |
| `pending`         | `To do`   | Yellow |
| `in_progress`     | `Active`  | Cyan   |
| `completed`       | `Done`    | Green  |
| blocked (derived) | `Blocked` | Red    |

A task is **blocked** when its `blocked_by` list is non-empty and at least one
blocker is not yet `completed`. Blocked-ness is derived at read time — there is
no `blocked` status value (FR-005). When a task is `in_progress` and has an
`active_form`, it is shown as a `->` sub-line aligned under the subject.

### Managing Tasks

Create, update, or list tasks with the `TaskCreate` / `TaskUpdate` /
`TaskList` tools or the `/task` slash command:

```text
/task add Implement token bucket rate limiter
/task update task-abc123 --status completed
/task list
```

You can also use the tool directly in a prompt:

```text
Create a task list for adding OAuth2 login support
```

codemason will call `TaskCreate` to add the items, and the TASKS panel updates
immediately.

### Interacting with the TASKS panel

- **`Scroll`** with the mouse wheel or drag the scrollbar.
- Press **`Alt+I` | `Cmd+Shift+I`** again to give the front back to **Sessions**.
  When the tab has a window of its own, the shortcut brings that window to the front
  each time.

---

## 12. Memory panel — `Alt+M` | `Cmd+Shift+M`

Press **`Alt+M` | `Cmd+Shift+M`** to toggle the **Memory pane**.

The Memory panel surfaces three sources of project and user memory:

1. **Project Memory** — `.codemason/memory/MEMORY.md`
2. **Project Analysis** — `.codemason/memory/PROJECT_ANALYSIS.md` (if it exists)
3. **User Memory** — `~/.codemason/memory/MEMORY.md`

It also shows a summary line when the structured-memory SQLite store contains
entries:

```text
42 memories, 5120 bytes
```

Memories are grouped under capitalised category headings (`Fact (12)`). With
no memories the pane says so and explains what will fill it.

Memory files are plain Markdown. codemason reads them automatically on startup
and can update them with `memory_write` / `memory_replace` during a session.

In addition, the `memory_store` tool writes **structured memories** to the
SQLite store with a category, tags, and confidence score. Successful writes now
report `stored: true`, and the Memory pane reflects the update. Rows are keyed
to the project they belong to, so every session in the same checkout - in its
own worktree or not, and after a restart - reads the same memories.

### Typical uses

- Store project conventions that should persist across sessions.
- Keep a running analysis of the architecture.
- Remember user preferences (e.g. "always use `anyhow::Result`").

### Clearing this project's memories

`/memory clear` opens a `Clear this project's memory?` dialog with
`Clear memory` / `Cancel` (`Cancel` is selected by default, so a stray `Enter`
cannot clear memory). Only
memories scoped to the current project directory are deleted; other projects'
entries are never touched.

```text
/memory clear
```

### Updating memory

```text
/memory write project "Use tokio::sync::RwLock for shared state in this codebase"
```

Or simply ask codemason:

```text
Remember that we prefer tracing over println in this project
```

### Interacting with the Memory panel

- **`Scroll`** with the mouse wheel or drag the scrollbar.
- **Right-click a memory's card** for its menu: **Edit** opens that memory in
  the editor, and **Delete** asks before it deletes it.
- The editor shows the memory's own content in a text area that wraps and
  scrolls (so a long memory stays in one dialog). `Ctrl+X` / `Ctrl+C` /
  `Ctrl+V` cut, copy and paste as in any other field; **Save** is available
  once the text differs from the stored memory, and stores what the area
  shows; **Cancel** leaves it alone.
- A blank memory is refused, and so is one that was forgotten while the
  dialog was open: the reason is shown in the dialog and nothing is stored.
- An edit at risk is never lost by a stray click: if you close the dialog
  (the **X**, `Esc` or a click outside) with unsaved changes it asks first -
  **Discard changes** closes and loses the edit, **Keep editing** (or `Esc`
  again) goes back to it with the text intact.
- Press **`Alt+M` | `Cmd+Shift+M`** again to give the front back to **Sessions**.
  When the tab has a window of its own, the shortcut brings that window to the front
  each time.

## 13a. Context panel — `Alt+C`

The **Context** pane is a pinned tab beside the **Sessions** tab in the left
column. Click its tab, or press **`Alt+C`**, to bring it to the front; press
**`Alt+C`** again to give the front back to Sessions. The tab cannot be
closed, and it keeps its place in the main window, but it can have a window of
its own, which `Alt+C` then brings to the front each time (see "Tabs in windows
of their own" below). Showing the tab leaves the other panes alone. Hiding the
sessions sidebar (`Alt+S`) takes the tab with it, so the left column still
collapses; `Alt+C` then shows the Context pane on its own.

The Context pane shows what the next request sends to the model:

- a header with the share of the **context window** used and
  `used / window` (e.g. `31% used  311.5k / 1.0M`);
- one **stacked bar** with a coloured segment per partition;
- the tokens **sent to the model** on the last turn;
- one row per partition, each with its colour swatch, token estimate and
  share of the window: **History** (with its message count), the
  **system prompt**, **Skills**, **Memory**, **Instruction files**,
  **Built-in tools**, **MCP tools** and **Tool metadata**. The rows do not
  overlap: together they make up the bar;
- the **free space**, and the bytes streamed to and from the model
  (`Streamed  1.2 KB up  3.4 KB down`).

A row with a triangle opens on a click to list what is inside it, largest
first: each tool (MCP tools as `server: tool`), each skill, each memory entry,
the instruction file, and the history by role (user, assistant, tool calls and
results). Which rows are open is remembered. In lazy tool loading mode the
**Built-in tools** and **MCP tools** rows list every tool the session can
advertise, each marked `sent` (the next request sends it) or `deferred` (behind
`load_tools`), and the two rows' labels count the sent tools against the listed
total, e.g. `Built-in tools (12 sent of 140)`. Tool lists are grouped by the
tool's bundle (its permission family, `core`, `mcp:<server>` or `plugin:<id>`)
under a `<group> - <n> tools` heading, with tools sorted by name inside each
group and the groups in `/tools list` section order.

Percentages read `unknown` when the provider advertises no context window. The
panel is display-only: nothing in it is sent to the model.

## Multiple sessions and the session sidebar

codemason can hold several sessions at once, each in its own project
directory. A session keeps running while you work in another one.

The Sessions pane (docked on the left by default; its tab shows the session
count, e.g. `Sessions (12)`) lists:

- `New session`, with its icon and `Ctrl+N` on the right
- `Search`, with its icon and `/` on the right, which filters the list
- a `Pinned` section, always shown; drag a session row onto it to pin it
- your own sections (see "Session menu" below), by name
- one section per project, the current project first. A blank line sits
  above `Pinned` and above each project heading. The heading shows
  a solid triangle (pointing down when open, right when collapsed), the
  project's name, and `[github]` or
  `[gitlab]` when the project has a known remote. A project with no
  sessions is listed too, so you can start one in it.

Each session row shows its title, a coloured dot while it needs a look, and
two columns at the right edge:

- a pull-request icon with the number of pull requests (GitHub) or merge
  requests (GitLab) the session has had, `0` when none: grey with none,
  blue for past ones, green while one is bound, amber when Auto-fix has
  paused and is waiting on you.
- the icon of the backend the session runs on: a monitor for this computer,
  a container for Docker, three boxes for Podman, a seven-spoke wheel for
  Kubernetes, a cloud for a remote system.

| Dot | Meaning |
| --- | ------- |
| amber | Waiting on you (permission or question) |
| accent | Running |
| red | Its run failed while you were elsewhere |
| blue | Its run finished while you were elsewhere, or you marked it unread |

Hover a row to see how long ago it was active, its backend and its branch.

Team leaders and their teammates are listed under the session that started
them (by `/team create`, `/swarm`, or the agent spawning a `team-leader`):

```text
v codemason
    Fix auth flow                                       [||] [trash]
      v team-leader: code-review  review the PR         [||] [trash]
          reviewer-security  check the auth code        [||] [trash]
          reviewer-perf (paused)  profile the parser    [>]  [trash]
      > team-leader: docs-sweep (done)                  [>]  [trash]
      explore  map the crate                            [||] [trash]
      explore (done)  scan the docs                     [>]  [trash]
      shell: cargo build --release                      [>]  [trash]
```

- A leader row reads `team-leader: <team>`. Click its triangle (or press
  `Left`/`Right` on it) to hide or show its teammates. A leader whose run
  has stopped while its team is still active is drawn muted with
  `(stopped)`; once its team is cleaned up its teammates go and the leader
  stays, muted with `(done)`, until its parent session is archived or
  deleted, also after codemason restarts.
- A teammate row is drawn like a sub-agent row: the agent icon, the
  teammate's name (with `(plan)`, `(paused)` or `(blocked)` when that
  applies) and the first line of its work, dimmed. A teammate that has not
  started yet (a swarm subtask waiting on its dependencies) is a dimmed
  placeholder that cannot be opened.
- A finished sub-agent stays listed under its session, muted with
  `(done)`, `(failed)` or `(cancelled)`; click it to read its output.
- A background shell task is listed under the session that started it with
  a terminal icon and `shell: <command>`, muted once it has finished.
- Click a leader or teammate row (or press `Enter` on it) to open that
  agent's session and watch its output live. A prompt typed there goes to
  that agent as a direct user turn, not to your primary session: a busy
  agent reads it at its next step, a finished leader runs one more turn in
  its own session (its reply stays there). If the agent cannot take it
  (for example the teammate has exited, or its team has ended), the status
  line shows the error and your text stays in the input.

### Row controls: run/pause and delete

Every agent row (a session, a sub-agent, a team or swarm leader, a teammate)
and every shell task row starts with an activity indicator and ends in two
icons.

The **activity indicator** is a circular arrow at the very start of the row,
before its name, drawn a fifth larger than the row's own icons and turning in
cyan. It turns (about once a second) while the agent is actually working - a
turn in flight, the model streaming or tools running, or a shell command
still running - and stands still while it waits for you (a permission prompt
or question), waits for plan approval, is blocked, paused, idle, finished or
crashed. It is greyed on a finished sub-agent and on a teammate that has not
started. Screen readers hear `Active` or `Idle`, and the row's tooltip has the
same word on its `Activity:` line.

The two icons:

- **Run/pause**: two bars while the agent is running (click to pause it), a
  play arrow while it is paused or halted (click to run it again). It is
  greyed out where neither applies: a finished agent, a shell task, a
  teammate that has not started, a session with nothing running or to
  resume. A teammate that is starting, waiting for plan approval or blocked
  on the tasks it depends on shows a greyed pause: it cannot be paused, and
  a blocked teammate stays blocked until its dependencies finish. Pausing a
  session stops its running turn; running it resumes the halted turn.
  Clicking a greyed icon does nothing (it does not open the row).
- **Trash can**: delete. A session is deleted with its sub-agent sessions. If
  something in it still works, a dialog says what, and how to end it first. A
  sub-agent is cancelled and its session deleted; a teammate is shut down
  and removed from its team, and the tasks it had claimed go back to the
  team as unassigned; a running shell task is killed (`Kill`) and a
  finished one removed from the list (`Remove`).

Both ask first, in a dialog whose buttons name the action (`Pause` /
`Cancel`, `Delete` / `Cancel`). On a team or swarm leader the action
cascades: Pause reaches every teammate that can be paused and Run every paused one
(starting, plan-waiting and blocked teammates are left as they are), and
Delete cancels the leader, shuts down its teammates and deletes the team,
after asking `Delete team-leader: alpha and its 3 teammates?`. The team's
folder is found next to the leader's own session, whichever session you
have open; if it cannot be found for certain, nothing is deleted on disk
and the status line says `[error] ...`. A failed action is always reported
there as `[error] <reason>`.

The same actions are in the row's right-click menu (`Pause` / `Run`,
`Delete`, plus `Open`), and while a teammate's plan waits for approval its
menu offers `Approve plan` and `Reject plan`. With the sidebar focused,
`Space` pauses or runs the cursor row (on a session with nothing to pause
or run it opens the session) and `Delete` deletes it. Shell tasks started
by a team leader or a teammate are listed under that leader or teammate.

Hover any agent row for its status: name, agent type, status (a blocked
teammate says what it is waiting for), model, elapsed time, steps, task
counts and messages where they apply, and `Plan awaiting approval`.

Rest the pointer on a row with requests to open its request list beside
it, newest first, under the row's status lines. Each entry shows the title, then the state, repository
and number (`thawkins/codemason #58`) and, for GitHub, the lines added and
removed (`+1797 -1579`). An eye marks the request Auto-fix is watching.
Move onto the list to scroll it; click an entry to open it in your browser.
The list follows its row when you scroll or resize the sidebar, each
session keeps its own scroll position, its entries highlight under the
keyboard focus as well as the pointer, and a merged request takes the
theme's magenta rather than a fixed purple.

A bare `https://` address in a reply (a pull-request link, say) is drawn as
a link you can click: CommonMark only links `<url>` and `[text](url)`, so
codemason wraps bare addresses before rendering, leaving existing links,
images and code alone and keeping trailing punctuation outside the link.

Keys:

| Key | Action |
| --- | ------ |
| `Alt+S` | Show and focus, focus, or hide the Sessions pane (Linux/Windows chord) |
| `Ctrl+N` | New session in this project (asks for its name first) |
| `Ctrl+Up` / `Ctrl+Down` | Previous / next session |
| `Alt+R` | The session you were in last (Linux/Windows chord) |
| `Up`/`Down`, `Enter` | (sidebar focused) move, open the row |
| `Space` / `Delete` | (sidebar focused, on an agent row) pause or run it / delete it (asks first) |
| `Left`/`Right` | (sidebar focused) collapse / expand a project, or a team leader's teammates |
| `p` / `a` / `F2` | (sidebar focused) pin, archive, rename |
| `u` / `f` / `D` | (sidebar focused) mark unread/read, fork, delete (asks first) |
| `m` / `Shift+F10` | (sidebar focused) open the menu of the session or project heading; right-click also opens it |
| `v` / `Ctrl`+click | (sidebar focused) add a session to the selection, or take it out |
| `/` | (sidebar focused) filter by title or project |
| `n` | (on a project heading) new session in that project: opens the `New session` dialog (its checkout must be under the launch directory or in `dirs.allowed_roots`) |
| `b` | (on a project heading) new session on its own branch: opens the same dialog with a random branch name such as `focused_turing` |
| `Esc` | (sidebar focused) clear the selection, then the filter, then return to the input |

With the mouse, click a row to open it and drag the pane's border to resize it. The same actions are available as `/session` commands
(`/session help`); projects are managed with `/project` (`/project help`). codemason reopens your open sessions on the next start;
use `cdmn --new` to start fresh.

### Session menu

Right-click a session row, or focus the sidebar and press `m` (or
`Shift+F10`) on it. Press an item's letter, or move with `Up`/`Down` and
press `Enter`. `Esc` closes it.

| Item | Key | What it does |
| ---- | --- | ------------ |
| Open PR / Open MR | `G` | Open the bound pull/merge request in your browser (only when bound) |
| Auto-fix: on/off | `X` | Turn Auto-fix on or off (only when bound) |
| PR/MRs (N) | | List every pull/merge request the session has had; click one to open it in your browser |
| Open in | | Open the session's folder in your editor, file manager or a terminal; the terminal opens with a bash comment naming the branch, or the project root and branch for an isolated worktree |
| Pin / Unpin | `P` | Keep the session at the top |
| Mark as unread / read | `U` | Show `o` until you open the session |
| Rename | `R` | Opens the `Rename session` dialog on the current title; `Enter` saves, `Esc` cancels, a blank name is refused |
| Fork | `F` | Copy the conversation into a new session and switch to it |
| Move to section | | Put the session in one of your sections, a new one, or back under its project |
| Archive | `A` | Hide it from the list (`/session unarchive` brings it back) |
| Reset | | Empty the session's whole conversation, after a Yes/No question (default No). The session itself stays where it is, unused, ready for a fresh start |
| Delete | `D` | Delete it for good, after a Yes/No question (default No) |

Right-click a project heading (or press `m` on it) for the project menu:
New session (`N`), New session on branch (`B`), Open in, Rename project
(`R`), Properties (`P`: description, backend and model for the project;
an unset one follows the global setting), Move up/down (`K`/`J`, the order is remembered), Select all (`S`),
Collapse all/Expand all (`C`/`E`), Archive all (`A`) and Delete
project (`D`). Greyed items cannot run right now.

Delete project asks first, and asks a second time when the project has active
sessions, because they are deleted with it. The dialog lists by name everything
that is deleted: the sessions, archived ones too, and the project's scheduled
jobs, paused ones too. `PageUp` and `PageDown` scroll a long list. If something is
added or changed while it is open, it shows the new list and asks again. Cancel at
either question keeps everything. The last lines say what stays, such as the
project's folder, the worktrees of its sessions, its workflow sessions and the run
history (in `/scheduled log`).

**Files of sessions on Kubernetes are deleted too**, 7 days later unless you set
another time. The dialog says for how many sessions. That includes files a session
left there before you moved it to another backend: the dialog has a line about them
when a Kubernetes backend is configured and a session is not on it now. Push or copy
out what you want to keep first ([sandbox-backends.md](docs/howtos/sandbox-backends.md), section 6.5).

Stop running sessions and scheduled runs first, and wait until a running config job
ends; the only project in the list cannot be deleted. A job whose workflow waits for an
approval counts as running: answer it or cancel its run.

New session (`N`) and New session on branch (`B`) open the **New session**
dialog: one field, already holding a fresh random name such as
`peaceful_bohr`. `B` adds a second field for the branch, and both start on
the same fresh random branch name (also shown in the title); `Tab` /
`Shift+Tab` move between the two, so the session's name and the branch are
edited independently. `Enter` starts the session in the project, named as
typed - a blank name leaves it titled from its first prompt - and on `B` it
gets its own git worktree at the branch in the branch field (a blank branch
is refused); `Esc` cancels and keeps your draft prompt. The
dialog runs the same backend as `/session new --project <name> [--branch
<branch>]` without typing a command, so it takes effect at once instead of
waiting behind a running turn. The ribbon's `New session` does the same, and
outside any project it starts a session in the current directory directly.

With several sessions selected (`v`, `Ctrl`+click or Select all; selected
rows show `*`), the menu on a selected session acts on all of them: Pin,
Mark as unread, Move to section, Clear selection, Archive and Delete.

The same actions as commands: `/session unread`, `/session fork`,
`/session reset`, `/session delete <id-or-title>`,
`/session section <name>`, `/session section new <name>`,
`/session section rename <name>`, `/session section delete [name]`.

### Auto-fix for a pull or merge request

Auto-fix wakes a session when its pull request (GitHub) or merge request
(GitLab) needs work: CI failed, the branch has merge conflicts, or someone
commented - a review comment, a `CHANGES_REQUESTED` review, or a note in
the PR/MR conversation. The session gets a message describing the problem
(with the end of the failing job's log) and fixes it like any other prompt.

GitHub (github.com):

1. Make sure `GITHUB_TOKEN` is set, or log in with `/github login`.
2. Ask the agent to open a pull request; `github_create_pr` (or
   `gh pr create` in a shell command) binds it to the session **and turns
   Auto-fix on**. For an existing one, run `/autofix bind 67` (or `/autofix bind`
   for the open PR of the session's branch, or paste its URL) and then
   `/autofix on`, or press `X` in the session menu.

GitLab (gitlab.com or your own instance):

1. Set up GitLab with `/gitlab setup` (or `GITLAB_URL` and `GITLAB_TOKEN`).
2. Let the agent open a merge request with `gitlab_create_mr`; it is
   watched from the start. For an existing one, run
   `/autofix bind !12` and then `/autofix on`.

The row shows `#`, and the progress line at the right end of the ribbon's tab
strip reads like `PR #67 auto-fix: CI failed (attempt 1/3)`. If the session is
busy, or its `/spec impl` run is paused, the message is queued; if you are in
another session, its row turns `o`.
After 3 tries on the same commit Auto-fix pauses (the row's pull-request icon
turns amber) until you run `/autofix on` again. It stops when the request is
merged or closed. It never merges or force-pushes, and its wake-up asks the
agent to resolve the review threads it has addressed and to stop when there is
nothing left to do - it does not sit watching CI, because Auto-fix wakes the
session again on its next poll. A `git push` still asks
for permission unless your permission mode allows it. `/autofix status`
shows what it last did; `/autofix off` turns it off; `/autofix unbind`
removes the binding. The Auto-fix panel (`Alt+X`) lists every request Auto-fix
watches. A right-click on a request's card (or `Shift+F10`) offers **Open
session**, **Resume Auto-fix** when the request is paused, and
**Remove**, which does the same as `/autofix unbind` for that request after
asking first. `/autofix merge on` turns Auto-merge on.

GitHub Enterprise and settings go in your global `codemason.json` (not a
project's), with the token in `GH_ENTERPRISE_TOKEN`:

```json
{
  "vcs": {
    "github": {
      "hosts": [{ "host": "github.example.com", "api_url": "https://github.example.com/api/v3" }]
    },
    "autofix": {
      "poll_secs": 60, "max_attempts": 3, "max_total_attempts": 25,
      "default_on": true, "wake_on_green": true
    }
  }
}
```

---

## Panes and layout

Every panel is a dockable pane: Transcript, Workflow, Session map, Prompt, Sessions, Log,
Tasks, Memory, Context, Queue and Diff. The Transcript and Prompt panes are
the window's canvas: they cannot be closed or moved, but other panes can be
split beside them, and a session can have a window of its own. Workflow is a tab
beside the transcript; it can be moved, but not closed. Its `Edit` side makes and
changes workflows, its `Run` side shows a run; see "Workflows" in [QUICKSTART.md](QUICKSTART.md).
A workflow can have a window of its own too. The Session map is a tab beside it,
which can be moved but not closed either; see "Session map" below.

- **Drag a tab** to move a pane: next to another pane or into another pane's tab
  group. Hold `Ctrl` | `Cmd` while you let go to float it over the other panes.
  **Sessions** and the tabs beside it in the left column keep their place.
- **Close a floating pane** with the cross in its title bar to dock it where it was.
- **Drag a tab out of the window** to give it a window of its own (see "Tabs in
  windows of their own", "Sessions in windows of their own" and "Workflows in windows of
  their own" below).
- Close **Diff** from its tab or with its `Close diff` button. The tabs beside
  **Sessions** cannot be closed: their shortcuts (`Alt+L` | `Cmd+Shift+L` for Log, and
  so on) bring them to the front, and give the front back to **Sessions** when
  pressed again. A hidden pane comes back where it was.
- The layout is saved when a drag or resize ends and again when the window
  closes, and is restored on the next start.

The panes and their shortcuts:

| Linux/Windows | macOS         | Pane      | Purpose                                           |
| ------------- | ------------- | --------- | ------------------------------------------------- |
| `Alt+1`       | `Cmd+1`       | Transcript | The conversation; typing goes to the prompt      |
| `Alt+2`       | `Cmd+2`       | Workflow  | Workflow editor and live view of runs             |
| -             | -             | Session map | All active sessions and what waits for you      |
| `Alt+L`       | `Cmd+Shift+L` | Log       | Runtime events, tool calls, warnings, errors      |
| `Alt+I`       | `Cmd+Shift+I` | TASKS     | Session tasks and status                          |
| `Alt+M`       | `Cmd+Shift+M` | Memory    | Project/user memory and structured-memory summary |
| `Alt+C`       | -             | Context   | What fills the model's context window             |
| `Alt+S`       | -             | Sessions  | Session sidebar                                   |

`Alt+O` toggles autopilot.

### Tabs in windows of their own

`Session map`, `Diff`, `Sessions`, `Context`, `Auto-fix`, `Log`, `Tasks` and `Memory` can
each have a window of their own, for example on a second monitor. (`Transcript` and
`Workflow` stay in the main window and open windows for sessions and workflows; see the
next two sections.) There are three ways to open one:

- **Drag the tab** out of the codemason window. When
  `Let go to open in its own window` appears, let go. On Windows and on Linux with X11
  the window opens as soon as the pointer leaves the main one. `Esc` cancels the drag.
- **Right-click the tab** and choose `Move to own window`.
- **Command palette** (`Ctrl+P` | `Cmd+P`): `Move Log to Own Window`, and the same for
  the other tabs. `Diff` needs an open diff.

**Close the window** to put the tab back where it was. `Bring All Tabs Back` in the
command palette does that for all of them, except that only one workflow can come back.
The windows are not opened again after a restart: the tabs are then back in the main window.

What is different in such a window:

- The tab's shortcut (`Alt+L`, `Alt+C` and so on) brings the window to the front. On
  Wayland the desktop may only mark the window as wanting attention.
- What you type there never goes into the prompt. Shortcuts such as `Ctrl+P` still
  work, except while a question (such as a permission request) or a right-click menu is
  open in the main window, while the conversation is being compacted, or while your prompt
  is open in an external editor.
- Dialogs open in the main window, which comes to the front, or in the window of the
  session where you asked for them. Until you have answered, the other windows are
  dimmed and say where the answer is wanted, such as
  `Waiting for an answer in the main window`. A permission request does not dim them,
  and no key you press there answers it.
- In the window of `Sessions` the keys work as in the sidebar. A session that you open
  there comes up in the main window. `Alt+S` brings the window to the front and does not
  hide the list.
- Hiding the sessions sidebar does not close the windows. Closing the main window
  closes them all.
- You can minimize the main window and go on working in the others. A window that you
  close meanwhile is only minimized, and goes away when you open the main window again.
  If something needs the main window, such as a dialog, it asks for attention.

If a tab cannot be dragged out, use its menu or the command palette:

- A maximized window on a single screen leaves no place to let go.
- The top edge of the left column's tabs belongs to the whole group, which stays where
  it is. Drag a tab by its name.

### Sessions in windows of their own

A session can have a window of its own, with its transcript, its queue, a full prompt
and a short status line. You can open one for each of several sessions, put them on
other monitors, and work in each as in the main window. Select the session first. Then
there are three ways. None of them opens a window while a dialog or a question is in
front:

- **Drag the `Transcript` tab** out of the codemason window and let go when
  `Let go to open in its own window` appears. On Windows and on Linux with X11 the
  window opens as soon as the pointer leaves the main one. `Esc` cancels the drag.
- **Right-click the `Transcript` tab** and choose `Move to own window`.
- **Command palette** (`Ctrl+P` | `Cmd+P`): `Move Transcript to Own Window`.

A session has one window at most. Asking again brings that window to the front; on
Wayland the desktop may only mark it as wanting attention.

**The main window** keeps its `Transcript` tab. Select another session to work on that
one there. For a session that has a window it says
`This session is open in its own window`, with two buttons: `Show window` and
`Bring it back`. It has no prompt for that session, and what you type goes nowhere.

**Close the window**, or press `Bring it back`, to have the session in the main window
again. It stays open, a running turn goes on, and your draft, attachments and queued
prompts are kept. If another session is selected, choose this one in the list.
`Bring All Tabs Back` in the palette closes these windows too. If you close, archive or
delete the session, its window closes.

**The title** is `codemason - <session name>`. When the session waits for you, such as
for a permission or an answer, it is `codemason - <session name> (answer needed)`. The
title changes also while the window is minimized.

What to expect in such a window:

- **Prompt:** attachments, `@` files, `/` and `!` commands, the queue, the history,
  `/editor` and `Esc` work for the session of that window. A queued command runs at its
  turn, also when another session is selected.
- **Questions** of a session, such as permission requests and plans, appear in its
  window and stop only that window.
- **Dialogs**, such as the model picker, open in the window where you asked for them and
  are for its session. One can be open at a time. Until you close it, the other windows
  are dimmed and say `Waiting for an answer in "<title of that window>"`; click there to
  go to it.
- **Some commands go to the main window**, because only that one has the session list and
  the panels. `/session new`, `switch` and `fork` show the other session there, and
  `/session delete` asks there first. `/log`, `/memory`, `/task`, `/workflow run`,
  `new`, `edit` and `view`, and the shortcuts of the panels, select your session there
  and show the panel or the workflow. A workflow that has a window already comes up there.
  Your window keeps its session.
- **Settings of the whole app**, such as `/theme` or `/yolo`, apply to all windows.
- You can minimize the main window and go on. When a command needs it, it comes to the
  front or asks for attention. A window that you close meanwhile is only minimized, and
  goes away when you open the main window again. Closing the main window closes all
  windows.

Not included: the windows are not opened again after a restart, although the sessions
are. A window cannot be dragged back into the main one. `Sessions`, `Prompt` and `Queue`
have no window of their own.

### Workflows in windows of their own

You can have several workflows open at once, and edit, run and watch each in a window of
its own. Open a workflow in the `Workflow` tab first. Then there are three ways:

- **Drag the `Workflow` tab** out of the codemason window and let go when
  `Let go to open in its own window` appears. On Windows and on Linux with X11 the
  window opens as soon as the pointer leaves the main one. `Esc` cancels the drag.
- **Right-click the `Workflow` tab** and choose `Move to own window`.
- **Command palette** (`Ctrl+P` | `Cmd+P`): `Move Workflow to Own Window`.

The tab stays in the main window and is empty now, so you can open the next workflow there
and move that one out too. Each keeps its own undo history, zoom and selection. Each also
has its own `Dry run` (see "Workflows" in [QUICKSTART.md](QUICKSTART.md)), which ends if
closing the window closes the workflow.

**The title** is `codemason - <workflow>`, with `*` after the name for unsaved changes. When
the workflow asks you something, or the window shows a run that waits for your approval or answers,
`(answer needed)` follows. You see that in the task bar too, when the window is minimized.
Otherwise, while changes that an agent proposed wait for you, `(proposal waiting)` follows.

**Drafts by the agent:** ask for a workflow in the chat. The chat gets a line with `Show`,
or with `Open in a window` and `Discard`. Proposed changes are listed above the editor,
with `Accept` and `Refuse` (see "Workflows" in [QUICKSTART.md](QUICKSTART.md)).

**Close the window** to have the workflow in the `Workflow` tab again, if nothing is open
there. If something is, the workflow is closed; with unsaved changes you are asked first. A
run goes on. A run that you opened in the tab counts as open there while you look at its
`Run` side, also when it has ended. A note you are typing for an approval always counts.

What to expect:

- **Session and folder:** the window keeps the session and folder that were selected when
  you moved the workflow out. A run you start there asks for permissions in that session,
  also when you have selected another one since. If you close that session, you can still
  edit and save, but not start a run. `Start` then says
  `The session of this workflow is closed, so nothing was started.` Open the session again
  to run the workflow.
- **Questions** of a workflow, such as `Start this workflow?`, unsaved changes or
  `Cancel run`, appear in its window and stop only that window.
- **A file is open once.** If you open one that has a window already, that window comes to
  the front; on Wayland the desktop may only mark it as wanting attention. A run can be
  shown in several windows. `/workflow view <run>` goes to a window only if that shows the
  run at the moment, and else to the tab.
- **`Alt+2` | `Cmd+2`** always goes to the `Workflow` tab in the main window.
- **From the window of a session,** `/workflow edit <name>` selects that session in the main
  window, also when the workflow has a window of its own.
- **`Bring All Tabs Back`** brings back only the workflow that you moved out last, and only
  if the tab is empty. The others stay in their windows, and the status line says how many.
- **Quitting:** if a workflow in a window has unsaved changes, one question,
  `Save your workflows before you quit?`, names every workflow that has some.
  Choose `Save all`, `Discard all` or `Cancel`. If a workflow cannot be saved, codemason
  stays open and that workflow comes to the front and says why. If you quit from the window of a workflow or
  of a tab such as `Log`, the main window asks.

Good to know:

- The windows are not opened again after a restart, and a window cannot be dragged back
  into the main one. Close it instead.
- **A note you typed for an approval is lost without a question** when you close its window
  while something is open in the `Workflow` tab. Choose `Approve` or `Reject` first.
- If the same file has two names on the disk (a hard link), codemason takes it for two
  files. Do not edit both.

### When a scheduled job waits for you

A [scheduled job can run a workflow](QUICKSTART.md#jobs-that-run-a-workflow). When it reaches
an approval, the main window says ``Job `<name>` waits for approval``, with the step and the
folder. This also comes for a job of another project, or one that `cdmn serve` started.

- `Show run` opens the run in the `Workflow` tab. Choose `Approve` or `Reject` there; you do
  not have to open the project of the job.
- `Dismiss` hides the notice until the app starts again. The approval still waits: the card of
  the job in the **Scheduled** dialog says `waiting for approval`, and its **History** has
  `Show run`.

When the workflow waits at a form, the words are `waits for an answer`. Fill it in there and press
`Send`, or `Decline`.

The job does not start again until you have answered.

### Session map

The `Session map` tab, beside `Workflow`, shows what all your active sessions do, and which
of them need you. The tab says how many wait, such as `Session map (3 waiting)`, also while
you look at something else.

- **What you see.** Each project is a box. In it are its sessions with their agents, the
  pull requests they opened, and the `/loop` or `/spec impl` they run, with its progress.
  Lines show which session opened a request, which one was `forked from` another, and which
  request `waits for` another one to be merged.
- **Colours.** Blue works, yellow needs you, cyan waits for Auto-fix, red has failed, green
  is ready to merge, purple is done, grey rests. These are the colours of the default
  theme; another theme can have others. Moving dots mean that work is going on.
- **Choose what is shown** with `Working`, `Needs you`, `Waiting for Auto-fix`, `Open PR`
  and `Idle`. Idle sessions are hidden at first, also one that has finished and that you
  have not read yet, unless it has an open pull request (`Open PR`). The choice is not kept
  after a restart.
- **Workflow steps** that are agents, and items of a For each step that run one, are below
  the session in which their workflow runs. The 3 newest that are done stay there. If
  a command of a workflow asks for permission, that session needs you; while the command
  runs, the session is working.
- **Workflow approvals.** When a workflow run waits for your approval, the card of its
  session says `needs you: approval`, also after a restart. If its last turn failed, it says
  `failed` too. A card without room for all of it uses fewer words, such as
  `needs: permission, approval`. For a form it says `answer` in place of `approval`. The row of the session in
  the Sessions panel has the mark of a permission request meanwhile.
- **Jobs** made with `/scheduled` have a card for their session. It works while the job runs,
  also when you have not opened the session. A job that runs a workflow has no card.
- **Look around:** drag to move the map, zoom with `Ctrl` | `Cmd` and the wheel, and press `Fit` to
  see all of it. Rest the pointer on a loop or a spec run for its details, and on an agent
  that is active for the prompt it works on.
- **Right-click** a session or an agent for the same menu as on its row in the Sessions
  panel.
- **`Update every`** sets how often the map looks at the sessions, from 1 to 30 seconds.
  `Pause` stops it until you press `Resume`; the number in the tab goes on.
- **`Events`** lists what Auto-fix, loops and spec runs have reported since the start, such
  as failed checks or a finished task. Press a line to go to its session.

To go where you are needed:

- `Answer` goes to the session with the permission request, the question or the plan.
- `Open session` goes to a session whose Auto-fix or spec run is paused.
- `Open workflow` goes to the workflow run that waits for your approval: to its window, or
  to the `Workflow` tab of the main window. You approve it there.
- `Go to next waiting (N)` goes to the one that waits longest, and then to the next.
- A press on a session or an agent goes there, and one on a pull request opens it in the
  browser.

A session with a window of its own comes to the front there; any other is selected in the
main window. The map only goes there and answers and approves nothing. The one exception is
`Resume` on the card of a loop: it opens the session and goes on with the loop.

A session with a paused loop is always on the map, whatever you choose to show, also when
the session is idle or closed. The same goes for a loop that stopped, failed or used up its
budget, until you press `Acknowledged`. All of these cards have `Resume`.

When a loop or a spec run ends, its card stays and counts as waiting until you press
`Acknowledged` or start another one in that session. It is still there after a restart.
Deleting the session removes the card, and archiving hides it.
`Check coverage`, on an ended spec run, shows which requirement is covered by which finished
task.

The sessions of scheduled jobs that you made in the app are on the map. Runs of jobs from
the config file are not, and neither are runs of jobs that run a workflow.

For a key of its own, or one that opens it in a window, add this to `gui-keys.json`:

```json
{ "view.session_map": "Alt+3", "window.session_map": "Alt+4" }
```

If you go back to a version without the map, the panel layout is reset once, because that
version cannot read the saved one.

## Window and layout reset

The window geometry and the dock layout are plain JSON files in the codemason
config directory (`~/.config/codemason/` on Linux; the platform config
directory elsewhere):

| File                | Holds                                              |
| ------------------- | -------------------------------------------------- |
| `gui-window.json`   | Window size, position and maximized state          |
| `gui-layout.json`   | Dock layout and where each hidden pane was         |
| `gui-keys.json`     | Your overrides of the keymap commands (optional)   |

To reset the window, quit codemason and delete `gui-window.json`: the next start
opens maximized again. To reset the layout, delete `gui-layout.json`: the next
start uses the default arrangement. A file that cannot be read is replaced by the
defaults, and a window saved off screen (for example a disconnected monitor)
reopens maximized.

---

## Common keybindings

| Linux/Windows                   | macOS                 | Action                                      |
| ------------------------------- | --------------------- | ------------------------------------------- |
| `Enter`                         | `Enter`               | Send prompt                                 |
| `Shift+Enter` / `Alt+Enter`     | `Shift+Enter`         | New line in prompt                          |
| `Esc`                           | `Esc`                 | Cancel current agent operation              |
| `Ctrl+D`                        | `Cmd+Q`               | Ask to quit codemason (confirms first)      |
| `Ctrl+C`                        | `Cmd+C`               | Copy kb selection / arm quit                 |
| `Alt+1` / `Alt+2`               | `Cmd+1` / `Cmd+2`     | Go to the Transcript / Workflow tab         |
| `Alt+L`                         | `Cmd+Shift+L`         | Toggle Log pane                             |
| `Alt+I`                         | `Cmd+Shift+I`         | Toggle TASKS pane                           |
| `Alt+M`                         | `Cmd+Shift+M`         | Toggle Memory pane                          |
| `Alt+C`                         | `Cmd+Shift+C`         | Toggle Context pane                         |
| `Alt+Q`                         | `Cmd+Alt+Q`           | Open the queue-control menu (Next/Stop/Clear/Show) |
| `Alt+O`                         | `Cmd+Shift+O`         | Toggle autopilot mode                       |
| `Alt+S`                         | `Cmd+Shift+S`         | Show/focus/hide the Sessions pane           |
| `Ctrl+N`                        | `Cmd+N`               | New session                                 |
| `Ctrl+Up` / `Ctrl+Down`         | -                     | Previous / next session                     |
| `Alt+R`                         | -                     | Most recently focused session               |
| `Alt+V`                         | `Cmd+Shift+V`         | Paste image from clipboard                  |
| `Alt+Y`                         | `Cmd+Shift+Y`         | Toggle YOLO mode on/off                     |
| `Tab`                           | `Tab`                 | Complete the highlighted slash command      |
| `@`                             | `@`                   | Open file mention picker                    |
| `/`                             | `/`                   | Open slash-command menu                     |
| `?`                             | `?`                   | Show keybindings help (when prompt is empty)|
| `Ctrl+P`                        | `Cmd+P`               | Command palette: search actions, commands, themes, agents and sessions |
| `Ctrl+G`, then a key            | `Ctrl+G`, then a key  | Leader: `m` model, `a` agent, `s` session, `e` external editor, `u` undo, `r` redo, `b` Sessions pane |
| `F2`                            | `F2`                  | Switch to the next of the 5 most recent models |
| `Ctrl+F` (model picker)         | `Ctrl+F` (model picker) | Mark or unmark the highlighted model as a favourite (listed first, marked `*`) |

The `-` rows are not in the GUI keymap: they are the app-core chords sent as
typed. Every other row is an action you can rebind in `gui-keys.json` in the
codemason config directory, by its id, for example:

```json
{ "session.new": "Ctrl+Shift+N", "panel.context": "Alt+K", "help.shortcuts": "F1" }
```

The ids are `panel.log`, `panel.tasks`, `panel.memory`,
`panel.context`, `panel.sessions`, `queue.menu`,
`mode.autopilot`, `mode.yolo`, `mode.edit_log`, `mode.gcf`, `attach.image`,
`session.new`, `teammate.next`, `teammate.prev`, `app.quit`, `palette.show`,
`model.cycle_recent`, `picker.model`, `picker.agent`, `picker.session`,
`session.undo`, `session.redo`, `prompt.editor`, `workflow.edit`, `workflow.view`,
`view.transcript`, `view.workflow`, `view.session_map` and `help.shortcuts`. `view.session_map` has no
key until you give it one, and so have the `window.` ids, such as `window.session_map`, which
move a tab to a window of its own. Write `"<leader> x"` to bind a key after the leader, e.g.
`{ "panel.log": "<leader> l" }`; `leader` in `codemason.json` changes the
leader itself (`"none"` turns it off). A key another action uses by default moves to yours; the Log
pane says so at startup, and lists any id or key it could not use. The `?`
panel lists every chord the window understands.

---

## Next steps

- Read the full `QUICKSTART.md` for CLI, server, and configuration options.
- Browse the per-command howtos in `docs/howtos/slashcommands/` (INDEX.md lists every command).
- See `docs/custom-agents.md` to create your own agent profiles.
- See `docs/howtos/teams.md` to coordinate multi-agent teams.
- Run `cdmn --help` for a complete list of command-line options.
