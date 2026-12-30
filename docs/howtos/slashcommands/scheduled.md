# /scheduled

> Jobs that run an agent or a workflow on a schedule: list, add, pause, run and look back at them

## Overview

A **scheduled job** runs an agent or a [workflow](../WORKFLOWS.md) on its own: at a time,
again and again, or when another program sends a webhook. Each time it runs is a **run**,
and every run is kept in a history. Jobs run while the app or `cdmn serve` is open.
`cdmn serve` needs no window.

There are two places to define a job. `/scheduled`, the **Scheduled** dialog and
`cdmn scheduled` show the jobs of both.

| | Job of the app (`app`) | Job of the config (`config`) |
|---|---|---|
| Made with | `/scheduled add`, the dialog, the `scheduled_add` tool, `/research schedule` | The `scheduled` block of your user config |
| Starts | On a schedule, or by hand | On a schedule, for a webhook, or by hand |
| Works in | The project it was added in | Its `directory`, or see [Folder](#folder) |
| Session | One, kept for all its runs; for a workflow a new one for each run | A new one for each run |
| Can notify Slack, GitHub and others | No | Yes |
| Changed with | `/scheduled`, the dialog, the `scheduled_*` tools | The config file only |

## Syntax

```
/scheduled [list]
/scheduled add [--keep-session] <name> <agent> <schedule> "<prompt>"
/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]
/scheduled remove <id>
/scheduled enable <id>
/scheduled disable <id>
/scheduled detail <id>
/scheduled run <id>
/scheduled log [id]
/scheduled help
```

## Options / Subcommands

| Form | Description |
|------|-------------|
| `list` | Show all jobs, of all projects. `/scheduled` alone does the same |
| `add [--keep-session] <name> <agent> <schedule> "<prompt>"` | Create a job in the open project. The prompt must be in double quotes |
| `add --workflow <workflow> <name> <schedule> [input=value ...]` | Create a job that runs a workflow. See [Jobs that run a workflow](#jobs-that-run-a-workflow) |
| `remove <id>` | Delete a job of the app. Its runs stay in the history, and a run that is going ends normally |
| `enable <id>` | Resume a paused job of the app at its next time |
| `disable <id>` | Pause a job of the app |
| `detail <id>` | Show everything about a job, with the whole prompt, or the workflow and its inputs |
| `run <id>` | Start a job now. Its schedule stays as it is |
| `log [id]` | Show the 100 newest runs, of all jobs or of one, also of a deleted one |
| `help` | Show the commands and the schedule forms |

`remove`, `enable` and `disable` refuse a job of the config and name the file to change
it in.

**Names.** The name of an app job is its id. It has letters, digits, `-`, `_` and `.`,
at most 64 of them, and can be used once across all projects. If a job of the app and
one of the config have the same id, a command asks for `app:<id>` or `config:<id>`. The
ids of config jobs ignore upper and lower case.

### Schedule grammar

| Form | Example | Description |
|------|---------|-------------|
| `at <time>` | `at 5pm tomorrow` | Runs once |
| `from <time> every <duration>` | `from 9am every 1d` | Repeats, starting at the given time |
| `every <duration>` | `every 6h` | Repeats, the first time one duration from now |

A time is ISO-8601 (`2027-01-15T09:00:00Z`) or a clock time (`5pm`, `5:30pm`, `17:00`,
`5am tomorrow`). A clock time is on your own clock and means the next one. A full date
without a zone is read as UTC here, but as your own time in the dialog.

A duration is `<int><unit>`, with the unit `m` (minutes), `h` (hours), `d` (days), `w`
(weeks) or `mo` (months of 30 days).

## Jobs of the app

- A job runs in the project it was added in, whatever project is open. `cdmn serve`
  runs the jobs of every project too, not only of the folder it was started in, and
  each job still works in its own folder.
- A job added in a session with a worktree of its own is tied to that folder: once
  the worktree is deleted, its runs end as `error`.
- The runs of a job that runs an agent share one session, listed in the Sessions pane with a clock. The session
  restarts empty before each run, unless you add the job with `--keep-session`.
- A run uses the backend of the project. `/backend` is refused in the job's session;
  change the backend with `/project backend`.
- A research update (`/research schedule`) is a job of the app too, named
  `research-<name>`. It has no session. Its result is in `/scheduled log`.
- **Delete project** in the project menu of the sidebar deletes the jobs of the
  project too, paused ones included, and lists them before it does. It is refused
  while one of them, or a config job in a session of the project, is running. Their
  runs stay in `/scheduled log`.
- `cdmn session export-archive` includes the jobs of a session, unless you give
  `--no-scheduled`. `cdmn session import` leaves them out.

## Jobs that run a workflow

[WORKFLOWS.md](../WORKFLOWS.md#run-a-workflow-on-a-schedule-or-for-a-webhook) has an example
for a schedule and one for a webhook, and says what you agree to when you make such a job.

- **With the command:** `--workflow` comes first. Everything after `input=` belongs to that
  input, up to the next one, so a value needs no quotes. `--keep-session` is refused.
- **In the config:** `workflow` with a `name` and `inputs`, in place of `agent`, `prompt` and
  `backend`. A job that sets it together with one of them never runs, and the list says so.
- **The workflow** is looked up in the job's folder, then in your own, at the start of each
  run. If it is missing or has errors, the run ends as `error` and the job stays.
- **A run is unfinished while an approval waits.** Until it ends, the job does not start again:
  a scheduled run is skipped, a start by hand is refused, and a webhook gets `409` and is
  recorded as skipped.
- **Only you can make or enable one.** The tools for agents cannot.
- **Restart every open codemason after the update that brought these jobs.** An older one ends
  a waiting run as `error`, though the approval itself stays. It ends a workflow job of the app
  as `error` too, and runs one of the config as your default agent with an empty prompt.

## Jobs of the config

Declare them in the `scheduled` block of the user-global
`~/.config/codemason/codemason.json`. A project-local `.codemason/codemason.json` may not
set `scheduled`: a repository could otherwise schedule unattended runs that post
an environment variable to a URL of its choosing.

```jsonc
{
  "scheduled": {
    "enabled": true,           // switch for all jobs of the config, on when omitted
    "run_history_cap": 500,    // runs kept per job
    "scheduler_tick_secs": 30, // how often due jobs are looked for
    "jobs": [
      {
        "id": "on-issue",              // unique; also part of the webhook address
        "agent": "general",            // agent to run (defaults to defaultAgent)
        "prompt": "Triage {{payload}}", // {{payload}} is the webhook body
        "trigger": { "kind": "webhook" },
        "webhook_secret_env": "ON_ISSUE_WEBHOOK_SECRET", // variable that holds the webhook secret
        "backend": "local",            // where the agent's commands run: a kind or a `backends` id
        "dispatch": [                  // who is told when a run has ended
          { "kind": "slack", "url": "https://hooks.slack.com/...", "token_env": "SLACK_BOT_TOKEN" }
        ]
      },
      {
        "id": "nightly",
        "prompt": "Run the tests and report failures.",
        "trigger": { "kind": "schedule", "schedule": "every 24h" },
        "directory": "~/Projects/site" // folder to work in
      }
    ]
  }
}
```

[config.md, 7.39](../config.md#739-scheduled) lists every field.

- Without the block, or with `"enabled": false` in it, no config job starts and no
  webhook is accepted. Jobs of the app are not affected.
- `scheduler_tick_secs` and `run_history_cap` count for jobs of the app too.
- If two jobs have the same id (upper and lower case count as the same), only the
  first is used. The list and the dialog mark the other one.
- Do not use the id `runs`. The address `/scheduled/runs/<id>` belongs to the
  histories, so such a job cannot be reached over HTTP. It still runs on its schedule,
  in the app and in a shell.

### Folder

`directory` is an absolute path, or a path in your home folder written `~/...`. If
the folder does not exist, the run ends as an error.

Without `directory`, a scheduled run works in the folder the app or server was
started in. A repeating job then has its own times in each such folder, so two
servers in two projects each run it. A run started by hand uses the focused
project in the app, the current folder in a shell, and the server's project over
HTTP. A webhook run uses the server's project too.

A job with one time (`at ...`) runs once overall, with or without `directory`.

If the folder has a `.codemason/codemason.json`, the run uses the agents and model from it.

### Webhook

A job with a webhook starts when a program posts to `/scheduled/<id>/webhook` on
`cdmn serve` or `/webapi`. The body of the request is put into the prompt in place of
`{{payload}}`.

The route is public, so each job needs a secret of its own. `webhook_secret_env` names
the environment variable that holds it. The request must have one of:

- `Authorization: Bearer <secret>`
- `X-Hub-Signature-256: sha256=<HMAC-SHA256 of the body>`, as GitHub sends it

Without a secret every webhook of the job is refused. The list and the dialog warn when
the secret is not set. They show the name of the variable, never its value.

### Notifications

`dispatch` lists who is told when a run has ended. The kinds are `slack`, `github`,
`linear`, `notion` and `webhook` (a generic JSON POST that names the job `job_id`). A
target names the environment variable its credential is read from (`token_env`); the
value is never stored in the config. A target with no `url` is inert. A notification
that fails does not change the outcome of the run.

For a job that runs a workflow, the targets are also told when an approval waits: the job, the
workflow, the step and the command that answers, but not the text of the approval. In the JSON
of the `webhook` kind, `outcome` is then `waiting for approval`. Each message is sent once. It
is lost if:

- the program stops before it has sent it, or the target refuses it;
- the app or server that started the run has the job without its `dispatch` targets. It closes
  the run at once, and nobody is told;
- no app or server that runs has the job with targets, for example because you have removed it
  from the config. Its run is then closed 5 minutes after it ended;
- you resumed the run after it ended as `error`. The notice in the app still comes.

### Backend

`backend` says where the commands of the job's agent run. It is one of:

- a kind: `local` (the default), `docker`, `podman`, `remote` or `kubernetes`. The first
  entry of that kind in `backends` supplies the image, workspace, URL and key.
- the `id` of an entry in `backends`, to choose between several of one kind.

Any other value, such as a typo, fails every run of that job before a tool runs. The
run never moves to this computer. Its outcome is `error`, and the history and the log
name the value. A webhook sender still gets `200`, because the run is accepted before
its backend is resolved.

Good to know:

- **In a container** the job's agent can run commands and work with files. Other tools,
  such as starting sub-agents, are refused.
- **Sub-agents** started on the session of a sandboxed job, for example over HTTP, work
  in the same sandbox, also after the job has ended. If you remove its `backends` entry
  meanwhile, they stop with an error. `/backend` does not switch such a session.
- **Without `backend` a job and its sub-agents run on this computer** (`local`), even
  when `execution_backend` or the project names a sandbox. Name the sandbox in the job.
- **An external ACP agent** (one from `acp.agents`, named by its id or by
  `options.acp` of the agent) always works on this computer. With any backend but
  `local`, its run ends as an error before it starts, and a sub-agent of this kind is
  refused.

### Changing a job

- The app reads the config again at its next check, so a change applies within
  `scheduler_tick_secs`.
- A running `cdmn serve` keeps the config it started with. **Restart it after you
  change a job**, or it may keep running the old version.
- A one-time job that has run does not run again, also when you remove it and add
  it back with exactly the same schedule text. Change the text to run it again.

## When a job runs

- **Once per due time.** The next time is stored in the database. If several apps
  and servers are open, one of them starts the job. The exception is a repeating config
  job without `directory`: it runs once in each folder an app or server was started in.
  Set `directory` to have it run once.
- **After a restart** the stored time still counts. A time that passed while
  nothing was open is made up for by one run at the next start. A repeating job
  then goes on with its interval, however many times it missed.
- **While the previous run is still going** a scheduled run is skipped and noted
  in the history. A one-time job is not lost: it starts when the other run has
  ended. A second start by hand is refused. A webhook always starts a run, so that
  its request is not lost, and such a run does not hold others back. For a job that runs
  a workflow this is [different](#jobs-that-run-a-workflow).
- **A run that was interrupted and waits to be resumed** holds back the next run of an
  app job in the same way.
- **Runs of a config job in different folders** do not hold each other back.
- **The clocks change.** A clock time that is skipped that night runs one hour
  later. One that comes twice runs at the earlier.
- **The server's port is taken.** `cdmn serve` opens its port before it starts
  jobs, so a server that cannot start uses up no due time.

### Switching a job off

**A job of the app:** pause it with `/scheduled disable` or in the dialog. It can still
be started by hand.

- A paused repeating job skips the times that pass, and resuming does not start it at
  once.
- A one-time job that has run, or whose time passed while it was paused, cannot be
  resumed. Add it again with a new time.

**A job of the config:** set `"enabled": false` on the job, or on the `scheduled` block
for all of them. A job that is off never starts, not by hand or by webhook either.

- A **repeating** job skips the times that pass while it is off. Switching it on in
  an open app does not start a run at once; it runs at its next time. A skipped time
  is given up after three checks and at least 60 seconds, so that another app or
  server that has the job on can start it first.
- A **one-time** job whose time passes while it is off is not marked as done. If
  you switch it on while the app that saw the time pass is still open, that time is
  skipped and the job does not run. If you close the app first and switch the job on
  before the next start, it runs once then, as a missed time.

## MCP tools

A run can use the tools of the MCP servers that the app or server connects when it
starts. A run that begins while they are still connecting waits for them, up to 30
seconds. Then it starts without the tools of the servers that are not ready, and the
log has a warning. The run can still end as `success`, so tell the agent in the prompt
to stop when a tool it needs is missing.

## History

`/scheduled log` shows for each run when it started, the job and its source, what
started it (`schedule`, `manual` or `webhook`), the outcome, the backend and the reason.

| Outcome | Meaning |
|---|---|
| `running` | The run is still going |
| `waiting for approval` | The workflow of the run waits for your answer |
| `interrupted` | The workflow of the run was interrupted. The run ends as `error` at the next check |
| `suspended` | The run was interrupted and waits to be resumed |
| `success` | The agent gave its full reply, or the workflow completed |
| `error` | The agent failed, its reply was cut off, it reached its step limit or the time limit, or it could not start |
| `cancelled` | The agent was stopped |
| `skipped` | The run did not start, because the previous one was still going or waits for an approval |

The reason is that of an `error` or a `skipped` run, or the result of a research
update. The reply is elsewhere:

- of an app job, in the job's session;
- of a config job, in `<run id>.md` in `output_dir`, by default `log/scheduled/` in the
  job's folder. The sessions of these runs are not listed in the Sessions pane.

A job that runs a workflow has no reply. Its result is the run: open it with **Show run** in the
history of the dialog.

The reason `interrupted: the process running it stopped` means that the app, server
or shell command was closed or crashed during the run. It is noted about a minute
later by the next app or server that is open. The run is not repeated, because its
agent may already have changed something. For a workflow the reason has the command that
continues the run, `cdmn workflow resume <run>`.

A job's newest 500 runs are kept (`run_history_cap`). One whose workflow was interrupted is
kept longer, until you resume it to its end or cancel it. The run of an agent may take as
long as any background agent: `experimental.background_agent_timeout`, one hour by default.

## Output

`list` shows one row for each job:

| Column | Shows |
|---|---|
| Id, Source, Agent | The job, `app` or `config`, and its agent or workflow |
| Starts | The schedule, a config job's clock time as you typed it, or `Runs on webhook /scheduled/<id>/webhook` |
| State | `on`, `paused` (app) or `Off in config` (config) |
| Next due | The next time and the wait |
| Folder | Where a scheduled run works |
| Notes | A backend other than `local`, the kinds of its notifications, `running` or `waiting for approval`, and warnings |

Next due is `-` for a webhook job, a job that is off, a one-time job that has run, a
job that repeats the id of an earlier one, and a schedule that cannot be read. For a
config job it is also `-` until an app or server has picked the job up in that folder.

`add` prints a table with the job and its next time. `enable`, `disable`, `remove` and
`run` print one line. The commands and the dialog show times on your own clock.

## The Scheduled dialog

The button **Scheduled** at the end of the ribbon's **Agent** tab opens a dialog with one
card for each job. A card has a labelled line **Schedule:** in full words, such as
`every 2 weeks`. A config job that starts at a clock time shows its schedule as you
typed it.

- **Run now** and **History** work for every job. **Run now** asks first.
- **Pause**, **Resume**, **Delete** and **Restart the session before each run** are for
  jobs of the app, the last one only if the job runs an agent. The card of a config job names the file to edit instead.
- **New job** makes a job of the open project. With **A workflow** at **Runs** it shows the
  inputs, the steps and their commands, and what you agree to. It does not show the prompts of
  the agents, and does not notice when one changes while the form is open. If anything else in
  the workflow changes, the form shows it and you create the job again.
- **Show run** in the **History** opens the run of a workflow.

## In a shell

```
cdmn scheduled [list]
cdmn scheduled run <id>
cdmn scheduled log [id]
cdmn scheduled help
```

`cdmn scheduled run <id>` runs a job of either source, waits for it and prints the
reply. An app job runs in its project, a config job in its `directory` or else the
current folder. It needs no open app or server. A paused app job is started too. Add and
change jobs in the app.

| Exit code | Meaning |
|---|---|
| `0` | The run succeeded |
| `1` | The run failed, was cancelled or could not start, for example because the job is off in the config; the reason is on stderr |
| `2` | Wrong usage, no job with this id, or an id that two jobs share |
| `3` | Its workflow waits for your approval. The output has the folder and the command that answers |

## Over HTTP

The routes know the jobs of the config only. Times are in UTC.

| Method | Path | Auth | Purpose |
|---|---|---|---|
| `GET` | `/scheduled` | bearer | List the jobs, their next times and whether they are `running` and `waiting` for an approval |
| `GET` | `/scheduled/runs/<id>` | bearer | List the job's 100 newest runs. `outcome` is what was stored when a run ended; `standing` is how its workflow stands now, for example after you resumed it |
| `POST` | `/scheduled/<id>/run` | bearer | Start a run. `409` while a scheduled or manual run of the job is going in that folder or waits for an approval, `404` for an unknown job or one that is off, `503` when the whole block is off |
| `POST` | `/scheduled/<id>/webhook` | the job's secret | Start a run with the body as payload. `401` for a wrong secret, an unknown job or one that is off, also when the whole block is off; `403` for a job without a secret; `409` while the last run of its workflow is unfinished |

Both `POST` routes answer `200` with `run_id`, `job_id`, `trigger` and `backend` as
soon as the run has started.

## For agents

The tools `scheduled_add`, `scheduled_list`, `scheduled_enable`, `scheduled_disable`
and `scheduled_remove` see and change jobs of the app only. Their permissions are
`scheduled:read` and `scheduled:write`, and their answers show times in UTC. They cannot make
or enable a job that runs a workflow. See
[the tool reference](../tools/scheduling.md).

## Examples

```
/scheduled add nightly-tidy coder at 2am "Review yesterday's changes and update the changelog draft."
Runs once, at the next 02:00.
```

```
/scheduled add hourly-scan explore every 1h "Check for new failing tests and report."
Repeats hourly, the first time one hour from now.
```

```
/scheduled add --keep-session daily-brief general from 9am every 1d "Summarise open tasks."
Repeats daily from the next 09:00, and each run continues the conversation of the last.
```

```
/scheduled add --workflow project-audit weekly-audit every 1w focus=the server
Runs the workflow `project-audit` weekly, with `the server` as its input `focus`.
```

```
/scheduled log hourly-scan
/scheduled run config:nightly
```

```
# A webhook from another program, with the job's own secret
curl -s -X POST http://127.0.0.1:3000/scheduled/on-issue/webhook \
  -H "Authorization: Bearer $ON_ISSUE_WEBHOOK_SECRET" \
  -H "Content-Type: application/json" \
  -d '{"issue":"42","title":"fix login"}'
```

An unquoted prompt is refused with
`[warn] The prompt must be enclosed in double quotes.`

## Related

- `/inbox`  -  findings left by stateful jobs
- `/research`  -  `/research schedule` repeats a research item
- `/task`  -  session task tracking
