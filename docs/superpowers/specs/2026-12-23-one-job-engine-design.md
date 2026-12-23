# One Engine for Cron and Automations - Design

Date: 2026-12-23
Status: draft, waiting for approval. The approach (one engine) was chosen on 2026-12-23.

## Intent

Cron events and automations both run an agent on a schedule, with the same
schedule grammar, but through two schedulers, two stores, two histories and two
ways of starting an agent. Fixes made in one are missing in the other. This design
gives both one engine, so that a scheduled job runs once, on time, in the right
project, whichever window or server is open. It is also the base that lets a
trigger start a workflow later (`docs/plans/VISUALWORKFLOW.md` 6.4, 4a).

## Problems it removes

| Today | Cause |
| --- | --- |
| Two windows, or a window and a server, can both start one job | Cron reads due events and advances them in separate steps; automation timers are private to each process |
| `every 24h` never fires if the app restarts daily | Automation due times are kept in memory only |
| A cron event runs in whichever project is open | `cron_events` has no folder |
| A webhook, `/automation run` or HTTP run is invisible to the scheduler | Each call builds its own service with its own "running" map |
| `cdmn automation run` records a failed run and starts nothing | That command has no session processor |
| `/cron log` says `success` when a run merely started | The log line is written at launch |

## Goals

- One scheduler loop, one way to start a job, one run history, one claim rule.
- A due time is claimed by exactly one process.
- Due times survive a restart.
- A job runs in its own project folder.
- `/cron`, `/automation`, the Cron dialog, the `cron_*` tools, `cdmn automation`
  and the HTTP routes keep their commands and arguments.

## Non-goals

- Triggers that start a workflow.
- Folding in trigger rules (`when X, do Y`), MCP notifications or `/loop`.
- Changing the schedule grammar, or how a webhook payload is put into a prompt.
- A new editor for automations, or a `cdmn cron` command.
- Renaming `/cron` or `/automation`.

## Anti-goals (a failure even if it works)

- An agent, or a project's config, gaining the power to add a webhook, a
  notification target or a token name.
- A job running twice because two processes were open.
- An upgrade that fires old one-shot jobs again, or deletes a job, its session or
  its loop state.

## Approaches considered

1. **One engine, two places to define jobs - chosen.** Cron events stay in the
   database and automations in the user config. Both become the same job in memory.
   Cost: two places remain.
2. **One database for definitions.** One list, but automations stop being an
   editable file, and `cron_add` would write to the table that holds webhooks and
   token names, so new protection would be needed.
3. **Shared helpers only.** The smallest change, but both loops remain and each fix
   must still be wired in twice.

Two places stay on purpose. Automations can post tokens to outside services, so
they are read from the user-global config only. Agents can create cron events.

## The parts

All in a new module `crates/codemason-agent/src/jobs/`. It replaces
`app-core/src/app/cron.rs`'s scheduler and `automation/mod.rs`'s service.

| Part | Does |
| --- | --- |
| `Job` | What to run: key, agent, prompt, folder, session rule, backend, notifications |
| Sources | Turn a cron row or an automation definition into a `Job` |
| `JobEngine` | Ticks, claims, starts, watches and finishes runs |
| `JobHandler` | Runs a job that is not an agent turn (research updates) |

One `JobEngine` exists per process, on the shared `SessionProcessor`, for the app
and for `cdmn serve`. Slash commands, the dialog and the HTTP routes call that
engine instead of building a service each.

**Notification targets and webhook secrets exist only on jobs built from the user
config.** The cron source has no field to carry them, so the type prevents it, not a
check.

### Job identity

A job is its source (`cron` or `automation`) plus its id. A repeating automation
without a `directory` also has its folder in the key. A cron id stays unique across
all projects, as today. The source is part of the key, so a cron event and an
automation may share a name.

### Folder

**Cron.** A new `directory` column is set when the event is created: the session's
project folder for `cron_add`, the current project for `/cron add` and the dialog,
the new session's folder for an archive import. Existing events take the folder of
their recorded session. The rest keep `NULL`, shown as "any project":

- An agent event that never ran runs in the launch folder of the app that claims
  it, as today. It is never bound to that folder, because the guess could be wrong.
- A research update never had a session, so every existing one starts as `NULL`. It
  is claimed only by a process whose launch folder holds that research item, and is
  then bound to it.
- `cdmn serve` does not claim events without a folder.

**Automation.** A new optional `directory` in the definition. Without it:

- A repeating automation has a timer per folder, so two servers for two projects
  each run it, as today. A scheduled run uses the launch folder of its process.
- A one-shot runs once overall, in the launch folder of the process that claims it.
- A manual run in the app uses the focused project, as today. It counts as an
  overlap only with runs in the same folder.
- A webhook or HTTP run uses the server's project, as today.

`/automation` shows the timers of its own process and names their folder.

A folder that no longer exists makes the run an error. The job is kept. Loop state
is stored inside the folder, so an event uses the state file in its own folder.

## Storage (schema 29)

- `cron_events` gains `directory`. It keeps its schedule, `next_due`, `enabled`
  and session columns, which are already the durable timer.
- New table `automation_timers`: `id`, `directory`, `schedule` (the text it was
  parsed from), `next_due`, `done`, `last_fired`; primary key `(id, directory)`,
  where `directory` is empty for a one-shot.
- `automation_runs` becomes the history of both. The table keeps its name, so an
  older build can still open the database. It gains `source` (default
  `automation`), `directory`, `session_id`, `detail` (why it failed or was skipped),
  `owner`, `heartbeat_ms` and `suspended`.

Rows from before the upgrade that never ended are closed as errors with the detail
`interrupted`. They have no owner that could finish them.

An automation's schedule is parsed once: when its timer row is first created, or
when its text changes. `at 5pm` therefore means one 5pm, not a new one at each
start.

The upgrade must not repeat a finished one-shot. When the timer row of a one-shot
is first created, the history of that id, in any folder, decides:

- With a full date: a scheduled run at or after the due time marks it `done`.
- With a time only (`at 5pm`): any earlier scheduled run marks it `done`, because the
  text now resolves to a later 5pm than the one that ran.

Later changes to the text start a new timer without this check.

## Rules

### Claiming a due job

One storage call, in one write transaction:

1. Check that `next_due` still has the value the engine read, and that the job is
   enabled and not done.
2. Look for a live run of this job. If there is one, record a `skipped` run.
3. Otherwise insert a run in state running, with this process's owner token.
4. In both cases advance `next_due` to the next future time. A one-shot becomes
   disabled (cron) or `done` (automation), except when it was skipped: then it stays
   due and is tried at the next tick, with only the first skip recorded.

If step 1 fails, another process has the job and nothing changes. If the
transaction fails, nothing changes and the next tick tries again.

The claim comes before the start, so a due time starts **at most once**. A process
that dies in between leaves an interrupted run and does not repeat it, because
running side effects twice is worse than missing a run.

### Live and interrupted runs

The owner updates `heartbeat_ms` every 10 seconds while a run lasts. A running row
whose heartbeat is older than 60 seconds is interrupted: another engine closes it as
an error with that detail. These are the values the workflow runner uses.

An owner can be alive and still lose a run, for example after the computer slept.
Every write to a run therefore names its owner token and changes nothing if the run
has another state. An owner that finds its run closed cancels its agent and does not
save loop state, write output or send notifications. Two runs can overlap for the
seconds until it notices. An engine never closes its own process's runs this way.

A suspended run is not live: it does not hold the schedule, as
`still_executing` and its test say today. The heartbeat records the suspension. A
cron job's session is still reserved, though, so the next run cannot start in it: the
due time is recorded as skipped, with the detail that the earlier run is suspended.

### Overlap

| Start | While a scheduled or manual run is live | While a webhook run is live |
| --- | --- | --- |
| Schedule | Skipped and recorded | Starts |
| Manual | Refused with a message (HTTP `409`) | Starts |
| Webhook | Starts | Starts |

Webhook runs overlap because each carries its own payload, which must not be lost.
Refusing a manual run is new for automations; cron does it already.

### Missed times

A repeating job whose time passed while nothing was open runs once at the next
start, then continues on its interval. Cron does this today; it is new for
automations. A paused job's time moves on without a run, so resuming it does not
fire at once.

### Starting an agent job

1. Load the config and agents of the job's folder (`load_config_for`). An unknown
   agent ends the run as an error.
2. Take the session: a cron job reserves its own session and resets it when
   `reset_session` is on; an automation gets a new session per run.
3. Automations only: apply the execution backend to that session until the run
   ends, on every way out. A cron job uses its project's backend.
4. Build the prompt: loop state for a stateful cron job, `{{payload}}` for an
   automation.
5. Start it with `AgentManager::spawn_in_session` in the job's folder.

`spawn_in_session` resolves the agent and model from the process's own config today,
so a job of project A started in B could get B's model. It must use the job folder's
config instead. Only jobs call it, so other sub-agents do not change.

Automations now also run through `AgentManager`, so they can be listed and
cancelled, and they obey the configured background time limit. The cap on
background agents does not apply to jobs, as for cron today.

### Finishing

| How the agent ended | Outcome |
| --- | --- |
| Completed with a full reply | `success` |
| Reply cut off, or step limit reached | `error` |
| Failed or timed out | `error` |
| Cancelled | `cancelled` |

The cut-off test is the one workflow steps use, moved to where both can call it.
Then, in this order: save loop state and inbox entries (stateful cron), write the
output file (automations), store the outcome, send notifications (automations), and
prune the history to `run_history_cap` per job. Skipped rows count towards the cap.
A failed notification is logged and does not change the outcome.

### Research updates

`research_schedule` events are not agent turns and their code lives in
`codemason-app-core`, which `codemason-agent` cannot depend on. The app and `cdmn
serve` register a `JobHandler` for them at start. An engine without that handler
does not claim them. They keep their per-item claim, their alert and their history,
and run in the event's folder. `/research schedule` refuses an item whose name is
already scheduled by another project, instead of replacing that schedule.

## What the user sees

- **Cron jobs also fire under `cdmn serve`**, with no window open. Pause a job to
  stop it.
- `/cron list`, `/cron detail` and the dialog show the job's folder. They still
  list the jobs of every project.
- `/cron log` reads the shared history and shows how each run ended, including
  `running`. New JSONL files are no longer written; old ones stay on disk but are
  not shown.
- `/automation` and `GET /automation` show the stored due time and whether a run is
  live in any process.
- `cdmn automation run <id>` runs the job in the foreground, prints the reply, and
  exits 0 on success, 1 on failure and 2 on a usage error or an unknown id.
- In the app, a change to the automation config applies at the next tick. `cdmn
  serve` keeps the config it started with, including `--config <file>`, and needs a
  restart, as today. The engine is given its config source when it is built.

`automation.enabled` still switches off automations only, not cron.
`automation.scheduler_tick_secs` (default 30) sets the engine's tick.

## Delivery

Two pull requests, each complete and releasable:

1. **Engine and automations.** Schema 29, `jobs/`, automations moved onto it, the
   shared engine in the app, server and routes, and a working `cdmn automation run`.
   Cron keeps its own loop, but every way to create an event already stores its
   folder, so none is created without one between the two releases.
2. **Cron.** Cron events, Run now and research updates move onto the engine, and
   cron starts under `cdmn serve`. The old loop, its completion monitor and the
   JSONL log are deleted.

Each updates SPEC.md (16A, 19F), QUICKSTART.md, the two command pages and
CHANGELOG.md.

## Tests that must exist

- Two engines on one database and one due job: exactly one run.
- A repeating automation keeps its due time across a restart.
- A one-shot fired before the upgrade does not fire after it, for a full date and
  for `at 5pm`.
- An existing research update runs only where its item exists.
- An owner that lost its run cancels its agent and changes nothing.
- A job of project A claimed in B uses A's agent and model.
- `cdmn serve --config` runs the automations of that file.
- A version-28 database: folders filled from sessions, unfinished runs closed.
- A job created in project A runs in A while the app is open in B.
- Each cell of the overlap table.
- A run whose heartbeat stopped is closed as interrupted and not repeated.
- The backend override is removed after success, failure, cancel and panic.
- An event with `reset_session` off keeps its history; with it on, starts empty.
- `cron_add` with a webhook or notification field is refused.
- The existing cron and automation tests keep their assertions, except those that
  read the JSONL log or expect a launch to count as success. Those are replaced and
  named in the pull request.

## My calls, not yet confirmed by you

1. A manual automation run is refused while one is live.
2. An automation missed while everything was closed runs once at the next start.
3. Automations obey the background time limit.
4. `/cron log` moves to the database and no longer shows old JSONL entries.
5. A cut-off reply counts as an error.
6. A one-shot automation without a `directory` runs once overall, not per project.
7. Old cron events without a known folder run only in the app, not in `cdmn serve`.

## Left to the builder

Names of types and functions, how a run waits for its agent to end (it must get the
final status and full reply even after the task list is cleaned), log wording, and
how the old modules' helpers are split between files.
