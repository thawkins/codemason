# Tools — Scheduling

Scheduled jobs: one-shot or recurring prompts executed by a named agent. A new
job belongs to the folder of the session that adds it and runs there, under the
app or `cdmn serve`. It is enabled by default. A job that is still running, or
waits to be resumed, skips its next time. Pause it to stop it; a one-shot whose
time has passed must be added again.

These tools see and change jobs of the app only. Jobs with webhooks or notifications
are set up in the user config, and the tools neither list nor change them. A job of the app
that runs a workflow is listed and can be paused or deleted, but only a person makes or
enables one. Their answers
show times in UTC. For the rules of a run see
[the `/scheduled` page](../slashcommands/scheduled.md). The permissions are
`scheduled:read` (`scheduled_list`) and `scheduled:write` (the others).

| Tool | Description |
|------|-------------|
| `scheduled_add` | Create a scheduled job. |
| `scheduled_remove` | Delete a scheduled job. |
| `scheduled_list` | List the scheduled jobs of the app. |
| `scheduled_enable` | Resume a scheduled job. |
| `scheduled_disable` | Pause a scheduled job. |

---

## scheduled_add

Create a scheduled job.

**Schedule grammar:**

- `at <timestamp>` — one-shot
- `from <timestamp> every <duration>` — repeating from a start time
- `every <duration>` — repeating from now

Timestamps accept ISO-8601 (`2027-01-15T09:00:00Z`) or natural language
(`"5pm"`, `"5am tomorrow"`). Durations use `<int><unit>` where unit is
`m`, `h`, `d`, `w`, or `mo`.

**Arguments**

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `id` | string | yes | Job name, unique over all projects (duplicates fail) | `"daily-audit"` |
| `agent` | string | yes | Agent type to run | `"general"`, `"coder"` |
| `schedule` | string | yes | Schedule expression per grammar above | `"every 1h"` |
| `prompt` | string | yes | Prompt executed when the job comes due | `"Run cargo clippy and report new warnings"` |
| `reset_session` | boolean | no | Whether each run restarts the job's session empty (default `true`); `false` continues it | `false` |

**Example:**
```text
scheduled_add id="nightly-test" agent="general" schedule="every 1d" prompt="Run cargo test and summarise failures"
```

---

## scheduled_remove / scheduled_enable / scheduled_disable

Delete a job, or pause and resume it. `scheduled_enable` refuses a job that runs a workflow.

**Arguments**

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `id` | string | yes | Job name |

---

## scheduled_list

List the jobs of the app, of all projects, with id, agent, schedule, enabled status,
session option, next-due timestamp and prompt preview. No arguments required.

**Example:**
```text
scheduled_list
scheduled_disable id="nightly-test"
```
