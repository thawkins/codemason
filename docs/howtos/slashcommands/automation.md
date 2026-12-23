# /automation

> Automation service: /automation [list] | runs <id> | run <id> | help

## Overview

`/automation` is the GUI surface for the automation service (spec `openhands`
T-016; FR-013, FR-014, FR-018, FR-033). An **automation** is a named,
schedulable or webhook-triggered agent run with a durable definition and run
history.

- **Webhook-triggered** automations fire from an inbound HTTP `POST /auto/<id>`
  (FR-013). The request body is supplied to the run as prompt context.
- **Schedule-triggered** automations fire when the scheduler reaches their due
  time, using the same schedule grammar as `/cron` (`every 2m`, `at <ts>`, ...)
  (FR-014).
- Every run is **confined to the automation's configured execution backend**
  (FR-033), and every terminal run is recorded in durable run history with the
  automation id, trigger, start/end times, outcome, backend, and output
  reference (FR-018).

## Definitions

Automations are declared under the `automation` block in the user-global
`~/.config/codemason/codemason.json`. A project-local `.codemason/codemason.json` may not
set `automation`: a repository could otherwise schedule unattended runs that post
an environment variable to a URL of its choosing.

```jsonc
{
  "automation": {
    "enabled": true,           // master switch, on when omitted; no block leaves the service inert
    "run_history_cap": 500,    // run records retained per automation
    "scheduler_tick_secs": 30, // scheduler tick interval
    "automations": [
      {
        "id": "on-issue",              // unique; also the webhook URL segment
        "agent": "general",            // agent to run (defaults to defaultAgent)
        "prompt": "Triage {{payload}}", // {{payload}} is the trigger payload
        "trigger": { "kind": "webhook" },
        "webhook_secret_env": "ON_ISSUE_WEBHOOK_SECRET", // env var holding the webhook secret
        "backend": "local",            // execution backend the run is confined to
        "dispatch": [                  // optional third-party notifications
          { "kind": "slack", "url": "https://hooks.slack.com/...", "token_env": "SLACK_BOT_TOKEN" }
        ]
      },
      {
        "id": "nightly",
        "trigger": { "kind": "schedule", "schedule": "every 2m" },
        "backend": "local"
      }
    ]
  }
}
```

The service is on when the `automation` block is present, unless it sets
`enabled: false`. Without the block it is inert: no scheduler starts and no
webhook is accepted.

Dispatch targets name the environment variable their credential is read from
(`token_env`); the value is never stored in the config (FR-035). Supported kinds
are `slack`, `github`, `linear`, `notion`, and `webhook` (a generic JSON POST).
A target with no `url` is inert.

## Backend

`backend` is one of:

- a kind: `local` (the default), `docker`, `podman` or `remote`. The first entry
  of that kind in `backends` supplies the image, workspace, URL and key.
- the `id` of an entry in `backends`, to choose between several of one kind.

Any other value, such as a typo, fails every run of that automation before a tool
runs; the run never moves to the host. The outcome is `error`, and the run's output
file (`log/automation/<run-id>.md`) and the log name the value. A webhook sender still
gets `202`, because the run is accepted before its backend is resolved.

## Subcommands

| Subcommand | Description |
|---|---|
| `/automation` | List configured automations with trigger, schedule, backend, and next-due time |
| `/automation list` | Alias of `/automation` |
| `/automation runs <id>` | Show an automation's durable run history |
| `/automation run <id>` | Enqueue a manual run now |
| `/automation help` | Show the usage block |

## HTTP surface

| Method | Path | Auth | Purpose |
|---|---|---|---|
| `POST` | `/auto/<id>` | automation secret | Webhook ingress; enqueues a run with the body as context (FR-013). Requires `Authorization: Bearer <secret>` or `X-Hub-Signature-256: sha256=<HMAC-SHA256 of the body>`, where the secret is the value of the env var named by `webhook_secret_env`. An automation without one refuses webhooks (`403`); a wrong credential is `401`. |
| `GET` | `/automation` | bearer | List configured automations and next-due times |
| `GET` | `/automation/runs/<id>` | bearer | List an automation's run history |
| `POST` | `/automation/<id>/run` | bearer | Enqueue a manual run |

## CLI parity

```
codemason automation list
codemason automation runs <id>
codemason automation run <id>
codemason automation help
```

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
