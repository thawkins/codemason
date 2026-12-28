# codemason demo video script

- **Length:** 7:55 (14 scenes). For a version of about 3:45 keep scenes 1, 2, 5, 7, 13
  and 14.
- **Audience:** developers who already use, or have tried, an AI coding agent.
- **Message:** codemason runs many agents at once and shows you where you are needed.
- **Checked against:** the code and documents of `main` at `ee6365cb`, 2026-12-27; no scene
  was tried out in the app. Scenes 2 to 12 show features that are in `main`. Scene 13 shows
  the session map, which is not in `main` yet, and says so.

Quoted text is the voice-over, timed at about 145 words a minute; the rest of
each scene is for the action on screen. **Type** is entered
exactly as written. Shortcuts are for Linux and Windows.

## Before recording

1. **Build from `main`** (`cargo build --release`). Release 1.0.196 lacks workflows, tabs
   and sessions in their own windows, scheduled jobs and research comparisons. The first
   start deletes the scheduled jobs of older versions for good; "Scheduled jobs have new
   names" in `CHANGELOG.md` says how to keep a copy.
2. **Make the demo project:** a small Rust web service named `parcel-tracker`, in git, with
   passing tests, a `GET /parcels/{id}` route and a private GitHub repository. The name
   matches the README pictures; the project itself does not exist yet.
3. **Save the workflow** from step 1 of "Workflows" in `QUICKSTART.md` as
   `.codemason/workflows/build-and-review.json`.
4. **Set up in advance:** a model, `/github login`, a `docker` entry with an image in
   `backends`, a second machine running `cdmn serve` as a `remote` entry, a finished
   run of the scene 8 comparison, and the job of scene 12 with a few runs in its history.
5. **Set the screen:** two monitors, Linux with X11 or Windows, main window not maximized,
   YOLO off, notifications off. Use a test account and check every shot for keys, email
   addresses and private repository names.

Record every scene twice. Model answers differ between runs, so match the voice-over to
the take, not the reverse. Mark each cut in waiting time with a small `time cut` label.

---

## Scene 1 - Opening (0:00 - 0:20)

**Screen:** Four sessions in the sidebar, two of them working. Cut to the workflow graph
with a step running, then to the title card: logo, `codemason`.

> One coding agent is easy to follow. With five, you spend the day checking which one is
> stuck. This is codemason: a desktop app, written in Rust, for running many coding agents
> and seeing where they need you.

## Scene 2 - Ask for a change (0:20 - 1:05)

**Type:** `Add a rate limit to the parcel lookup: 60 requests a minute for each client.`

**Screen:**

1. Run `cdmn` in the project folder. The window opens; type the prompt.
2. The permission dialog appears with the diff. Zoom in on the diff and the countdown.
3. Press `y`. The inline diff appears in the transcript, then the test run.

> Start it in your project and say what you want. The agent reads the code and proposes
> an edit. Before it touches a file, you see the exact change. Allow it once, allow it for
> the session, or say no. Shell commands work the same way: you see the whole command
> first. Then it runs the tests, and the change stays in the conversation, next to the
> reason for it.

## Scene 3 - Take it back (1:05 - 1:30)

**Type:** `/undo`, then `/redo`

**Screen:** Split view with `git diff` in a terminal. The diff empties on `/undo` and
returns on `/redo`.

> Not what you wanted? Undo removes the last turn and puts the files back, including
> files changed by shell commands. Redo brings it all back. Your own git history is never
> touched.

## Scene 4 - Many sessions, one window (1:30 - 2:15)

**Type:** in a new session: `/swarm Add tests for every route, and document each one in docs/api.md`

**Screen:**

1. Right-click the project heading, choose `New session on branch`, press `Enter`.
2. Start the swarm. Show the teammates and their tasks.
3. Switch sessions with `Ctrl+Down`. The first one is still working.

> Every project keeps its own sessions, and they run side by side. Start one on a new
> branch and it gets its own git worktree, a separate copy of the files to work in.
> For a bigger job, start a swarm. A team leader splits the goal into subtasks, gives
> each one to a teammate, and combines the results. Meanwhile, you carry on in another
> session.

## Scene 5 - Draw the process (2:15 - 3:15)

**Type:** `/workflow edit build-and-review`

**Screen:**

1. The `Edit` side: build, test, review, accept. Point at the dashed line back to build.
2. Press `Run`. Show the list of steps and warnings, enter the goal
   `return 404 for an unknown parcel`, press `Start`.
3. Time cut. Cards change state as the steps finish.
4. The accept step waits. Select it, show the reviewer's reason, press `Approve`.

> When you repeat a process, draw it. This workflow has four steps. One agent builds the
> change. A command runs the tests. A second agent reviews the result. If the review
> fails, the work goes back to the builder with the reason, three attempts at most. Then
> it stops and waits for a person.
>
> Before it starts, codemason lists what it will run. Then you follow each step live.
> Runs are saved, so you can resume one after a crash. And no agent can give that last
> approval. Only a person can.

## Scene 6 - Use the whole desk (3:15 - 3:40)

**Screen:** Drag the `Workflow` tab out of the window. Its window opens as soon as the
pointer leaves the main one; let go on the second monitor. The tab stays behind, empty for
the next workflow: open none there, or this one cannot come back. Do the same with `Log`.
Then use `Bring All Tabs Back` from the command palette (`Ctrl+P`).

> Have a second monitor? Drag the workflow out and watch it there. The log, the diff, the
> tasks and other panels move the same way. One command brings them all back.

## Scene 7 - Follow the pull request (3:40 - 4:25)

**Preparation:** make one CI check fail in a way the local tests do not catch, such as a
formatting check.

**Type:** `Commit this on a new branch and open a pull request.`

**Screen:**

1. The pull request opens. Show `Auto-fix: on` in the session menu.
2. GitHub: the check turns red. Time cut.
3. The session wakes by itself, with the end of the failing log in the message.
4. The fix is pushed; allow the push. The check turns green.

> Most agents stop at the pull request. With Auto-fix, codemason keeps watching it. Here,
> a check fails. The session wakes up, reads the end of the log, and fixes the problem.
> It does the same for merge conflicts and review comments. After three attempts on the
> same commit it pauses and leaves it to you. Auto-fix never merges, and never force
> pushes.

## Scene 8 - Research with sources (4:25 - 5:05)

**Type:** `/research create queues "Compare NATS, RabbitMQ and Kafka for a parcel tracker" --type compare`

**Screen:**

1. The list of alternatives opens for checking. Remove one property, raise another.
2. Time cut to the finished run: ranking, grid of values.
3. Click a value. Its quotes and web pages open.

> Some questions come before the code. Which message queue should we use? codemason
> suggests what to compare, and you correct the list before it searches. You get a
> ranking based on what matters to you. Click any value to see the quotes and pages
> behind it. A tracker follows a topic over time and writes a newsletter about what
> changed.

## Scene 9 - Choose where it runs (5:05 - 5:45)

**Type:** `/backend`

**Screen:**

1. The switcher lists local, Docker and remote with their health. Select Docker.
2. Ask the agent to run `cat /etc/os-release`. The answer names the container's system.
3. Select the remote server and send a prompt. A permission request from it appears in
   the local window; press `y`.

**Afterwards:** `/backend local`. The choice is saved for all projects.

> You also decide where the work happens. Run a session's tools on your machine, or in
> Docker, Podman or Kubernetes. Or point the session at a codemason server on another
> computer. The work runs there, and you follow it here. Its permission requests come to
> your window, and your answers go back.

## Scene 10 - Your model, your tokens (5:45 - 6:15)

**Type:** `/tools lazy on`

**Screen:**

1. Open the model picker. Scroll past cloud and local models.
2. Press `Alt+C`. Open the `Built-in tools` row before and after the command.

> Use the model you like: sixteen provider integrations, including local models with
> Ollama. The Context panel shows what fills the next request. If tools take too much
> room, turn on lazy loading. The agent then starts with a small set and loads the rest
> when it needs them.

## Scene 11 - A window for each session (6:15 - 6:40)

**Preparation:** two sessions of the project. The first has a prompt ready that needs a
permission.

**Screen:**

1. Select the first session and drag its `Transcript` tab to the second monitor. Send its
   prompt.
2. Select the other session in the main window and type there.
3. The permission request appears in the first session's window, whose title now ends with
   `(answer needed)`. Typing in the main window goes on. Then press `y` in the first one.

> A session can have its own window too. Drag the transcript out, and its prompt, its queue
> and its questions go along. When it needs a permission, it asks in its own window, and
> only that window waits. The title tells you, even when it is minimized.

## Scene 12 - Work on a schedule (6:40 - 7:00)

**Type:** `/scheduled add morning-check explore from 8am every 1d "Find outdated docs and open TODOs, and report them."`

**Screen:** Ribbon, `Agent` tab, `Scheduled`. Show the card of the job, press `Run now`, then
open `History`.

> Some work should start without you. Give an agent a schedule, and it runs in its own
> project while codemason is open. Every run is kept in one history. Even with several
> windows open, a due job starts only once.

## Scene 13 - In development (7:00 - 7:35)

**Label on screen for the whole scene:** `In development - preview, may change`

**Screen:** The session map: projects as boxes, sessions, agents and pull requests as cards.
One card says `needs you: permission`. Dots move along the line from a working session to its
pull request. Press `Answer`: the session that waits comes to the front.

> Everything so far works today. This part is still being built: the session map. One view
> with your active sessions, their agents, and their pull requests. You see what is
> working, which request waits for another, and what is waiting for you. One press takes
> you there. Loops and spec runs show their progress, and when one ends, its card stays
> until you acknowledge it.

## Scene 14 - Close (7:35 - 7:55)

**Screen:** Back to the opening shot. All four sessions are finished. End card:
`github.com/thawkins/codemason`, `Linux - Windows - macOS`, `MIT licence`.

> codemason is open source, under the MIT licence, for Linux, Windows and macOS. Download
> it from GitHub, open a project, and give your agents something to do.

---

## Features still in development

Check this table on the day of recording. When the feature is in `main`, remove the label
and the sentence "This part is still being built" from scene 13.

| Feature | State on 2026-12-27 | Can be filmed when |
| --- | --- | --- |
| Session map | Built and documented on branch `worktree-session-work`, with the jump to a waiting session. No pull request yet | It is in `main`. Until then, film a build of that branch, or the mockup |

- **Left out for length:** `/loop`, `/spec`, plugins, MCP servers, connectors, custom
  agents, memory, the HTTP server and editor support over ACP.
