# One Engine for Cron and Automations - Design

Date: 2026-12-23
Status: draft, waiting for approval. Decided on 2026-12-23: one engine, one
interface, and the name "Scheduled" for it, because "cron" is too technical a term.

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
- One interface, named **Scheduled**: `/scheduled` (today `/cron`), the Scheduled
  dialog and a new `cdmn scheduled`. They show both kinds of job and take over what
  only `/automation` and `cdmn automation` offer.
- `/cron` still works. The `cron_*` tools and HTTP routes are unchanged.

## Non-goals

- Triggers that start a workflow.
- Folding in trigger rules (`when X, do Y`), MCP notifications or `/loop`.
- Changing the schedule grammar, or how a webhook payload is put into a prompt.
- Creating or editing automations in the interface. They have no editor today and
  stay in the user config, for the security reason below.
- Renaming what people do not read: the `automation` config block, the HTTP routes,
  the `cron_*` tool names, the `cron:*` permission names, database tables and code.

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

The interface shows the timers of its own process and names their folder.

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

## One interface: Scheduled

`/automation` and `cdmn automation` go away as interfaces. There is no automation
dialog to remove. An **automation** remains only as a job defined in the config; the
interface calls it a scheduled run "from config".

### The name

People see "Scheduled", never "cron":

| Today | New |
| --- | --- |
| `/cron ...` | `/scheduled ...`, with the same subcommands and arguments |
| Ribbon: Agent tab, Schedule group, **Cron** | The same group, **Scheduled** |
| Cron dialog | **Scheduled** dialog; its entries are "scheduled jobs" |
| Status and message text such as `cron: added` | `scheduled: added` |
| Session kind and permission prompts that show "cron" | "Scheduled job" |

`/cron` keeps working in full, as an alias that the `/` menu and `/help` do not list,
because people have it in their notes and habits. There was never a `cdmn cron`, so
that needs no alias.

Agents still call `cron_add` and its siblings, and permission rules still say
`cron:write`. Renaming those would break saved permission rules and old sessions for a
name few people read. Where the app shows such a call, it uses the label above.

A webhook job is listed under Scheduled although no clock starts it. Its card says
`Runs on webhook`, so the name does not mislead.

### Where each automation feature goes

| Only in automation today | In Scheduled |
| --- | --- |
| `/automation list` | `/scheduled list` and the dialog list both kinds, with a source: `app` or `config` |
| `/automation runs <id>` | `/scheduled log <id>`, with trigger, outcome, reason, backend and start time |
| `/automation run <id>` | New `/scheduled run <id>`, for both kinds. The dialog's **Run now** covers both too |
| `cdmn automation list`, `runs`, `run` | New `cdmn scheduled list`, `log`, `run` |
| Webhook trigger | Shown in place of a schedule as `webhook /auto/<id>`, with a warning when its secret is not set |
| Execution backend | Shown in `/scheduled detail` and on the card when it is not `local` |
| Notification targets | `/scheduled detail` and the card name the kinds, such as `slack` |
| Service switched off | Config jobs show as `Off in config` |

Secrets are never shown: only the name of the environment variable and whether it is
set.

### Config jobs in the dialog and commands

- **Run now** and the run history work as for any job.
- **Pause**, **Delete** and the session option are not offered, because the config
  file owns the job. The card names the file. `/scheduled remove`, `enable` and `disable`
  refuse with the same explanation.
- **New run** still creates jobs in the app only.
- With an empty list, the dialog says that jobs with webhooks or notifications are
  set up in the config.

The dialog gets a **History** view per job, showing what `/scheduled log <id>` prints. It
has none today, and run history would otherwise be reachable only by typing.

### Names

A job made in the app and a config job may share an id. `/scheduled run nightly` then refuses and
asks for `app:nightly` or `config:nightly`. An id cannot contain a colon, so the
long form is always clear.

### Old commands

`/automation` leaves the `/` menu and `/help`, and `cdmn automation` leaves
`cdmn --help`. Typing either prints which Scheduled command replaces it; the shell
command exits with 2. This pointer can be deleted in a later release.

### Agents

The `cron_*` tools see and change cron events only, as today. `cron_list` does not
list config jobs, so an agent learns nothing new about webhooks or targets.

### Other visible changes

- **Jobs made in the app also fire under `cdmn serve`**, with no window open. Pause a job to
  stop it.
- Every list shows the job's folder, and still covers all projects.
- `/scheduled log` reads the shared history and shows how each run ended, including
  `running`. New JSONL files are no longer written; old ones stay on disk but are
  not shown.
- `GET /automation` reports the stored due time and whether a run is live in any
  process. It still lists config jobs only.
- `cdmn scheduled run <id>` runs the job in the foreground, prints the reply, and exits 0
  on success, 1 on failure and 2 on a usage error or an unknown id. `cdmn
  automation run` never did this: it only recorded a failed run.
- In the app, a change to the automation config applies at the next tick. `cdmn
  serve` keeps the config it started with, including `--config <file>`, and needs a
  restart, as today. The engine is given its config source when it is built.

`automation.enabled` still switches off config jobs only.
`automation.scheduler_tick_secs` (default 30) sets the engine's tick.

## Delivery

Three pull requests, each complete and releasable:

1. **Engine and automations.** Schema 29, `jobs/`, automations moved onto it, and the
   shared engine in the app, server and routes. Cron keeps its own loop, but every way
   to create an event already stores its folder, so none is created without one
   between releases. `/automation` stays for now.
2. **Cron on the engine.** Cron events, Run now and research updates move over, and
   cron starts under `cdmn serve`. The old loop, its completion monitor and the JSONL
   log are deleted.
3. **One interface.** The new name, config jobs in `/scheduled` and the dialog, the
   History view, `/scheduled run` and `cdmn scheduled`. The automation commands become
   pointers.

Each updates SPEC.md (16A, 19F), QUICKSTART.md, the command pages and CHANGELOG.md.
The third replaces `cron.md` and `automation.md` in `docs/howtos/slashcommands/` with
one `scheduled.md`.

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
- `cron_add` with a webhook or notification field is refused, and `cron_list` shows
  no config job.
- Every row of the feature table above, in the commands and in the dialog.
- `/cron` with every subcommand gives the same result as `/scheduled`.
- No text in the dialog, the `/` menu, `/help` or a command's output says "cron".
- Saved `cron:write` and `cron:read` permission rules still apply.
- Pause and delete of a config job are refused; a shared id needs its prefix.
- No secret value appears in any list, detail or log.
- The existing cron and automation tests keep their assertions, except those that
  read the JSONL log, expect a launch to count as success, check the old visible
  names, or cover the removed automation commands. Those are replaced and
  named in the pull request.

## My calls, not yet confirmed by you

1. A manual automation run is refused while one is live.
2. An automation missed while everything was closed runs once at the next start.
3. Automations obey the background time limit.
4. The run log reads the database and no longer shows old JSONL entries.
5. A cut-off reply counts as an error.
6. A one-shot automation without a `directory` runs once overall, not per project.
7. Old cron events without a known folder run only in the app, not in `cdmn serve`.
8. Config jobs cannot be paused or deleted from the interface, only run and inspected.
9. The old commands print a pointer instead of continuing to work.
10. The HTTP routes keep the name `automation`.
11. `/cron` stays as an unlisted alias; tool and permission names keep `cron`.

## Left to the builder

Names of types and functions, how a run waits for its agent to end (it must get the
final status and full reply even after the task list is cleaned), log wording, and
how the old modules' helpers are split between files.
