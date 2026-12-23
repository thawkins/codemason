# Scheduled Jobs - Design

Date: 2026-12-23
Status: approved by the user on 2026-12-23.

Decided by the user on 2026-12-23:

- One engine and one interface for every job that runs an agent on a schedule.
- The name is "Scheduled" everywhere.
- No backward compatibility, and no old names kept.
- Existing jobs are dropped, and their sessions are deleted. One user has one job.

## Intent

Codemason has two separate features that run an agent on a schedule. They share a
schedule grammar, but have two schedulers, two stores, two histories, two ways of
starting an agent and two interfaces. Fixes made in one are missing in the other.
**Scheduled jobs** replace both, so that a job runs once, on time, in the right
project, whichever window or server is open. They are also the base that lets a
trigger start a workflow later (`docs/plans/VISUALWORKFLOW.md` 6.4, 4a).

The old features are named only in "What is removed", at the end.

## Problems it removes

| Today | Cause |
| --- | --- |
| Two windows, or a window and a server, can both start one job | Reading a due job and advancing it are separate steps, or its timer is private to each process |
| `every 24h` may never fire if the app restarts daily | Some due times are kept in memory only |
| A job can run in whichever project is open | Its folder is not stored |
| A webhook, manual or HTTP run is invisible to the scheduler | Each call builds its own service with its own "running" map |
| Running a job from the shell records a failure and starts nothing | That command has no session processor |
| The log says `success` when a run merely started | The log line is written at launch |

## Goals

- One scheduler loop, one way to start a job, one run history, one claim rule.
- A due time is claimed by exactly one process and survives a restart.
- A job runs in its own project folder.
- One interface, one name, in the app, the shell, the config and the agent's tools.

## Non-goals

- Triggers that start a workflow.
- Folding in trigger rules (`when X, do Y`), MCP notifications or `/loop`.
- Changing the schedule grammar, or how a webhook payload is put into a prompt.
- Creating or editing jobs with webhooks or notifications in the interface.
- Aliases, pointers from old commands, or reading old jobs, config, archives or
  history.

## Anti-goals (a failure even if it works)

- An agent, or a project's config, gaining the power to add a webhook, a
  notification target or a token name.
- A job running twice because two processes were open.
- The upgrade deleting any session other than those of old scheduled runs.

## Approaches considered

1. **One engine, two places to define jobs - chosen.** Jobs made in the app live in
   the database; jobs with webhooks or notifications live in the user config. Both
   become the same job in memory.
2. **One database for definitions.** One list, but the config file is no longer
   editable by hand, and the agent's tool would write to the table that holds webhooks
   and token names, so new protection would be needed.
3. **Shared helpers only.** The smallest change, but both loops remain and each fix
   must still be wired in twice.

Two places stay on purpose. Config jobs can post tokens to outside services, so they
are read from the user-global config only. Agents can create app jobs.

## Names

| Where | Name |
| --- | --- |
| App command | `/scheduled` |
| Shell command | `cdmn scheduled` |
| Ribbon button and dialog | **Scheduled** |
| Agent tools | `scheduled_add`, `scheduled_remove`, `scheduled_list`, `scheduled_enable`, `scheduled_disable` |
| Permissions | `scheduled:read`, `scheduled:write` |
| Config block | `scheduled`, with a `jobs` list; refused in a project config |
| HTTP routes | `GET /scheduled`, `GET /scheduled/runs/{id}`, `POST /scheduled/{id}/run` |
| Webhook | `POST /scheduled/{id}/webhook`, signed as webhooks are today |
| Session kinds | `scheduled` for an app job, `scheduled_run` for a run of a config job |
| Archive file | `scheduled_jobs.json` |
| Tables | `scheduled_jobs`, `scheduled_timers`, `scheduled_runs` |

## The parts

All in a new module `crates/codemason-agent/src/scheduled/`.

| Part | Does |
| --- | --- |
| `Job` | What to run: key, agent, prompt, folder, session rule, backend, notifications |
| Sources | Turn a database row (`app`) or a config entry (`config`) into a `Job` |
| `JobEngine` | Ticks, claims, starts, watches and finishes runs |
| `JobHandler` | Runs a job that is not an agent turn (research updates) |

One `JobEngine` exists per process, on the shared `SessionProcessor`, for the app and
for `cdmn serve`. Commands, the dialog and the HTTP routes call that engine.

**Notification targets and webhook secrets exist only on jobs built from the user
config.** The `app` source has no field to carry them, so the type prevents it, not a
check.

### Job identity

A job is its source (`app` or `config`) plus its id. An app job's id is unique across
all projects. A repeating config job without a `directory` also has its folder in the
key.

### Folder

- **App job:** set when it is created: the session's project folder for
  `scheduled_add`, the current project for `/scheduled add` and the dialog, the new
  session's folder for an archive import.
- **Config job:** an optional `directory`. Without it, a repeating job has a timer
  per folder and a scheduled run uses the launch folder of its process, so two servers
  for two projects each run it. A one-shot runs once overall. A manual run in the app
  uses the focused project, and overlaps only with runs in the same folder. A webhook
  or HTTP run uses the server's project.
- The interface shows the timers of its own process and names their folder.
- A folder that no longer exists makes the run an error. The job is kept.

Loop state is stored inside the job's folder.

## Storage

| Table | Holds |
| --- | --- |
| `scheduled_jobs` | App jobs: `id`, `agent`, `schedule`, `prompt`, `directory`, session, enabled, stateful and reset options, `next_due`, last run and creation time |
| `scheduled_timers` | Config jobs: `id`, `directory` (empty for a one-shot), `schedule` text, `next_due`, `done`, `last_fired`; key `(id, directory)` |
| `scheduled_runs` | Runs of both: job source and id, folder, trigger, start, end, outcome, backend, output, session, `detail` (why it failed or was skipped), `owner`, `heartbeat_ms`, `suspended` |

The two session kinds stay separate on purpose. An app job has one session, which belongs
in the Sessions pane. A config job gets a new one per run, which would flood it.

A config job's schedule is parsed when its timer row is created or its text changes,
not at each start. `at 5pm` therefore means one 5pm.

## Rules

### Claiming a due job

One storage call, in one write transaction:

1. Check that `next_due` still has the value the engine read, and that the job is
   enabled and not done.
2. Look for a live run of this job. If there is one, record a `skipped` run.
3. Otherwise insert a run in state running, with this process's owner token.
4. In both cases advance `next_due` to the next future time. A one-shot becomes
   disabled (`app`) or `done` (`config`), except when it was skipped: then it stays due
   and is tried at the next tick, with only the first skip recorded.

If step 1 fails, another process has the job and nothing changes. If the transaction
fails, nothing changes and the next tick tries again.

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

A suspended run is not live, so it does not hold the schedule. The heartbeat records
the suspension. An app job's session is still reserved, though, so the next run cannot
start in it: the due time is recorded as skipped, because the earlier run is
suspended.

### Overlap

| Start | While a scheduled or manual run is live | While a webhook run is live |
| --- | --- | --- |
| Schedule | Skipped and recorded | Starts |
| Manual | Refused with a message (HTTP `409`) | Starts |
| Webhook | Starts | Starts |

Webhook runs overlap because each carries its own payload, which must not be lost.

### Missed times

A repeating job whose time passed while nothing was open runs once at the next start,
then continues on its interval. A clock time that the clocks skip runs one hour later;
one that occurs twice, at the earlier.

A paused repeating job's time moves on without a run, after a short grace (3 ticks and
60 seconds), so that another process that has the job on goes first. A paused one-shot
is not marked done. If the process that saw its time pass while it was off sees it
switched on, that time is skipped, so resuming does not fire at once. If it is
switched on after a restart, it runs once as a missed time.

A timer outlives its job: a finished one-shot added again with exactly the same text
does not run again.

### Starting an agent job

1. Load the config and agents of the job's folder (`load_config_for`). An unknown
   agent ends the run as an error.
2. Take the session: an app job reserves its own session and resets it when
   `reset_session` is on; a config job gets a new session per run.
3. Config jobs only: apply the execution backend to that session until the run ends,
   on every way out. An app job uses its project's backend.
4. Build the prompt: loop state for a stateful app job, `{{payload}}` for a config job.
5. Start it with `AgentManager::spawn_in_session` in the job's folder.

`spawn_in_session` resolves the agent and model from the process's own config today,
so a job of project A started in B could get B's model. It must use the job folder's
config instead. Only jobs call it, so other sub-agents do not change.

All jobs run through `AgentManager`, so they can be listed and cancelled, and they
obey the configured background time limit. The cap on background agents does not apply
to them.

### Finishing

| How the agent ended | Outcome |
| --- | --- |
| Completed with a full reply | `success` |
| Reply cut off, or step limit reached | `error` |
| Failed or timed out | `error` |
| Cancelled | `cancelled` |

The cut-off test is the one workflow steps use, moved to where both can call it.
Then, in this order: save loop state and inbox entries (stateful app jobs), write the
output file (config jobs), store the outcome, send notifications (config jobs), and
prune the history to `run_history_cap` per job. Skipped rows count towards the cap. A
failed notification is logged and does not change the outcome.

### Research updates

A research update is an app job that is not an agent turn. Its code lives in
`codemason-app-core`, which `codemason-agent` cannot depend on, so the app and `cdmn
serve` register a `JobHandler` for it at start. An engine without that handler does
not claim it. It keeps its per-item claim and its alert, and its runs are recorded like
any other. `/research schedule` refuses an item whose name is already scheduled by
another project, instead of replacing that schedule.

## The interface

### Commands

`/scheduled` has `add`, `remove`, `enable`, `disable`, `list`, `detail`, `run`, `log`
and `help`. `cdmn scheduled` has `list`, `run`, `log` and `help`. Both, and the
dialog, cover jobs from either source.

| Shown for a job | How |
| --- | --- |
| Source | `app` or `config` |
| Folder | In every list; lists cover all projects |
| Webhook trigger | `Runs on webhook /scheduled/<id>/webhook` in place of a schedule, with a warning when its secret is not set |
| Execution backend | When it is not `local` |
| Notifications | The kinds, such as `slack` |
| Config jobs switched off | `Off in config` |
| Run history | `log <id>`: trigger, outcome, reason, backend and start time, including runs still going |

Secrets are never shown: only the name of the environment variable and whether it is
set.

`cdmn scheduled run <id>` runs the job in the foreground, prints the reply, and exits 0
on success, 1 on failure and 2 on a usage error or an unknown id.

If an app job and a config job share an id, a command that names it asks for
`app:nightly` or `config:nightly`. An app job's id cannot contain a colon.

### Dialog

- **Run now** and a new **History** view work for every job.
- **Pause**, **Delete**, the session option and **New run** are for app jobs. A config
  job's card names the file to edit instead, and the commands refuse with the same
  explanation.
- An empty list says that jobs with webhooks or notifications are set up in the config.

### Agents

The `scheduled_*` tools see and change app jobs only. `scheduled_list` does not list
config jobs, so an agent learns nothing about webhooks or targets.

### Where jobs run

App jobs also fire under `cdmn serve`, with no window open. Pause a job to stop it. In
the app, a change to the config applies at the next tick. `cdmn serve` keeps the
config it started with, including `--config <file>`, and needs a restart. The engine is
given its config source when it is built. `scheduled.enabled` switches off config jobs
only. `scheduled.scheduler_tick_secs` (default 30) sets the engine's tick.

## Delivery

Three pull requests, each complete and releasable:

1. **Engine and config jobs.** `scheduled/`, `scheduled_timers` and `scheduled_runs`.
   Config jobs run on the engine in the app, the server and the routes.
2. **App jobs.** `scheduled_jobs`, with creating, Run now and research updates on the
   engine, and app jobs under `cdmn serve`.
3. **Names and interface.** Everything in "Names" and "The interface".

Each deletes the old code and data it replaces. Pull requests 1 and 2 each raise the
schema version. The third should follow in the same release, so that users meet the
new names once.

Each updates SPEC.md (16A, 19F), QUICKSTART.md, the command pages and CHANGELOG.md.
The third adds one command page, `docs/howtos/slashcommands/scheduled.md`.

## Tests that must exist

- Two engines on one database and one due job: exactly one run.
- A repeating config job keeps its due time across a restart; a one-shot runs once.
- A database with the old tables opens, has no old jobs and no session of an old run,
  and still has every other session with its messages.
- Runs of a config job do not appear in the Sessions pane; an app job appears once.
- A job of project A runs in A, with A's agent and model, while the app is open in B.
- Each cell of the overlap table.
- A run whose heartbeat stopped is closed as interrupted and not repeated.
- An owner that lost its run cancels its agent and changes nothing.
- The backend override is removed after success, failure, cancel and panic.
- A job with `reset_session` off keeps its history; with it on, starts empty.
- `cdmn serve --config` runs the jobs of that file.
- A project config with a `scheduled` block is refused.
- `scheduled_add` with a webhook or notification field is refused, and
  `scheduled_list` shows no config job.
- Every row of the "Shown for a job" table, in the commands and in the dialog.
- Pause and delete of a config job are refused; a shared id needs its prefix.
- No secret value appears in any list, detail or log.
- A guard finds none of the names in "What is removed" in the code or the interface,
  except in the database upgrade steps, which must name what they delete.
- Existing tests of behaviour this design keeps are ported with their assertions. The
  ones dropped are named in the pull request.

## My calls, approved with the design

1. A manual run is refused while a scheduled or manual run of that job is live.
2. A config job missed while everything was closed runs once at the next start.
3. Config jobs obey the background time limit.
4. A cut-off reply counts as an error.
5. A one-shot config job without a `directory` runs once overall, not per project.
6. Config jobs can be run and inspected in the interface, but not paused or deleted.
7. The webhook path changes too, so any webhook set up outside must be given the new one.

## Left to the builder

Names of types and functions, how a run waits for its agent to end (it must get the
final status and full reply even after the task list is cleaned), log wording, and how
the old modules' helpers are split between files.

## What is removed

The only place the old names appear. No alias, redirect or message replaces them.

| Kind | Removed |
| --- | --- |
| Commands | `/cron`, `/automation`, `cdmn automation` |
| Interface | The Cron button and dialog |
| Agent tools and permissions | `cron_*`, `cron:read`, `cron:write` |
| Config | The `automation` block |
| HTTP | `/automation...`, `/auto/{id}` |
| Tables, with their contents | `cron_events`, `automation_runs` |
| Session kinds, with their sessions | `cron`, `automation` |
| Archive and logs | `cron_jobs.json` is no longer read, JSONL run logs no longer written |
| Code | `app-core/src/app/cron.rs`, `agent/src/automation/`, `agent/src/tool/cron.rs` and their helpers |
| Command pages | `cron.md`, `automation.md` |

The sessions are deleted with their messages and the sub-agent sessions under them,
archived ones included, by the same rules as deleting a session by hand. No other
session is touched. Log and loop-state files already on disk are left alone.

The changelog must say that:

- Old jobs, their history and their sessions are deleted. Jobs must be created again,
  including scheduled research updates.
- Permission rules, the config block and webhook addresses must be entered again under
  the new names. A **deny** rule under an old name no longer protects anything.
