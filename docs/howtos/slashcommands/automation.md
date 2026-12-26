# /automation

> Automation service: /automation [list] | runs <id> | run <id> | help

## Overview

An **automation** is a job that runs an agent on its own: at a time, again and
again, or when another program sends a webhook. You declare it in your user
config. Jobs run while the app or `cdmn serve` is open.

- A job with a **schedule** starts when its time comes. The schedule is written as
  for `/cron` (`every 2m`, `at <time>`, ...).
- A job with a **webhook** starts when a program posts to `/auto/<id>`. The body
  of the request is put into the prompt.
- You can also start any job by hand.

The jobs you create with `/cron` are not automations: see the `/cron` page.
`scheduler_tick_secs` sets how often both kinds are looked for, and
`enabled: false` switches off automations only.

Each run works in its own new session, in the job's folder. If that folder has a
`.codemason/codemason.json`, the run uses the agents and model from it. These sessions
are not listed in the Sessions pane. Every run is kept in the run history.

## Definitions

Automations are declared under the `automation` block in the user-global
`~/.config/codemason/codemason.json`. A project-local `.codemason/codemason.json` may not
set `automation`: a repository could otherwise schedule unattended runs that post
an environment variable to a URL of its choosing.

```jsonc
{
  "automation": {
    "enabled": true,           // master switch, on when omitted; no block leaves the service inert
    "run_history_cap": 500,    // run records kept per job
    "scheduler_tick_secs": 30, // how often due jobs are looked for
    "automations": [
      {
        "id": "on-issue",              // unique; also the webhook URL segment
        "agent": "general",            // agent to run (defaults to defaultAgent)
        "prompt": "Triage {{payload}}", // {{payload}} is the webhook body
        "trigger": { "kind": "webhook" },
        "webhook_secret_env": "ON_ISSUE_WEBHOOK_SECRET", // env var holding the webhook secret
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

The service is on when the `automation` block is present, unless it sets
`enabled: false`. Without the block it is inert: no job starts and no webhook is
accepted.

If two jobs have the same id (upper and lower case count as the same), only the
first is used.

Dispatch targets name the environment variable their credential is read from
(`token_env`); the value is never stored in the config. Supported kinds
are `slack`, `github`, `linear`, `notion`, and `webhook` (a generic JSON POST that
names the job `job_id`). A target with no `url` is inert.

### Folder

`directory` is an absolute path, or a path in your home folder written `~/...`. If
the folder does not exist, the run ends as an error.

Without `directory`, a scheduled run works in the folder the app or server was
started in. A repeating job then has its own times in each such folder, so two
servers in two projects each run it. A run started by hand uses the focused
project in the app, the current folder in a shell, and the server's project over
HTTP. A webhook run uses the server's project too.

A job with one time (`at ...`) runs once overall, with or without `directory`.

### Backend

`backend` says where the commands of the job's agent run. It is one of:

- a kind: `local` (the default), `docker`, `podman`, `remote` or `kubernetes`. The first entry
  of that kind in `backends` supplies the image, workspace, URL and key.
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
  and servers are open, one of them starts the job. The exception is a repeating job
  without `directory`: it runs once in each folder an app or server was started in.
  Set `directory` to have it run once.
- **After a restart** the stored time still counts. A time that passed while
  nothing was open is made up for by one run at the next start. A repeating job
  then goes on with its interval, however many times it missed.
- **While the previous run is still going** a scheduled run is skipped and noted
  in the history. A one-time job is not lost: it starts when the other run has
  ended. A second start by hand is refused. A webhook always starts a run, so that
  its request is not lost, and such a run does not hold others back.
- **Runs in different folders** do not hold each other back.
- **The clocks change.** A clock time that is skipped that night runs one hour
  later. One that comes twice runs at the earlier.
- **The server's port is taken.** `cdmn serve` opens its port before it starts
  jobs, so a server that cannot start uses up no due time.

### Switching a job off

Set `"enabled": false` on the job, or on the `automation` block for all jobs. A
job that is off never starts, not by hand or by webhook either.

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

## How a run ends

| Outcome | Meaning |
|---|---|
| `running` | The run is still going |
| `success` | The agent gave its full reply, which is saved as `<run id>.md` in `output_dir` |
| `error` | The agent failed, its reply was cut off, it reached its step limit or the time limit, or it could not start |
| `cancelled` | The agent was stopped |
| `skipped` | The run did not start, because the previous one was still going |

The history gives the reason for an `error` and for a `skipped` run.

The reason `interrupted: the process running it stopped` means that the app, server
or shell command was closed or crashed during the run. It is noted about a minute
later by the next app or server that is open. The run is not repeated, because its
agent may already have changed something.

A run may take as long as any background agent:
`experimental.background_agent_timeout`, one hour by default.

## Subcommands

| Subcommand | Description |
|---|---|
| `/automation` | List the jobs with trigger, schedule, backend, next time, and whether one is running |
| `/automation list` | Alias of `/automation` |
| `/automation runs <id>` | Show the job's 50 newest runs, with the reason of a failed or skipped one |
| `/automation run <id>` | Start a run now, in the focused project unless the job has a `directory` |
| `/automation help` | Show the usage block |

The next time is `-` for a webhook job, a job that is off, and a one-time job that
has run. It is also `-` until an app or server has picked the job up in that folder,
and for a schedule that cannot be read.

## HTTP surface

| Method | Path | Auth | Purpose |
|---|---|---|---|
| `POST` | `/auto/<id>` | automation secret | Webhook ingress; starts a run with the body as context. Requires `Authorization: Bearer <secret>` or `X-Hub-Signature-256: sha256=<HMAC-SHA256 of the body>`, where the secret is the value of the env var named by `webhook_secret_env`. An automation without one refuses webhooks (`403`); a wrong credential is `401`. |
| `GET` | `/automation` | bearer | List the jobs and their next times |
| `GET` | `/automation/runs/<id>` | bearer | List the job's 100 newest runs |
| `POST` | `/automation/<id>/run` | bearer | Start a run. `409` while a scheduled or manual run of the job is going in that folder, `404` for an unknown job or one that is off. |

Both `POST` routes answer `200` with `run_id`, `job_id`, `trigger` and `backend` as
soon as the run has started. They answer `503` (the webhook: `401`) when the whole
block is off.

## In a shell

```
cdmn automation list
cdmn automation runs <id>
cdmn automation run <id>
cdmn automation help
```

`cdmn automation run <id>` runs the job in the current folder (or its `directory`),
waits for it and prints the reply. It needs no open app or server.

| Exit code | Meaning |
|---|---|
| `0` | The run succeeded |
| `1` | The run failed, was cancelled or could not start; the reason is on stderr |
| `2` | Wrong usage, or no job with this id is switched on |

## Examples

```
# Webhook ingress (from an external system), with the automation's secret
curl -s -X POST http://127.0.0.1:3000/auto/on-issue \
  -H "Authorization: Bearer $ON_ISSUE_WEBHOOK_SECRET" \
  -H "Content-Type: application/json" \
  -d '{"issue":"42","title":"fix login"}'

# Inspect from the GUI
/automation
/automation runs on-issue
/automation run nightly
```
