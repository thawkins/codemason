# /cron

> Schedule, inspect, and manage recurring agent runs (scheduled jobs)

## Overview

`/cron` manages the jobs you create in the app. A job pairs an agent with a
schedule and a prompt. Jobs are stored in the database, so they survive a
restart. `/cron list` shows the jobs of all projects, and a name can be used once
across all of them.

The prompt argument must be enclosed in double quotes.

## How jobs run

- A job runs in the project it was added in, whatever project is open. A job added
  in a session with a worktree of its own is tied to that folder: once the worktree
  is deleted, its runs end as `error`.
- Jobs run while the app or `cdmn serve` is open. `cdmn serve` needs no window,
  and it runs the jobs of every project, not only of its own folder.
- With several of them open, each due time still starts one run.
- A time that passed while nothing was open is made up for by one run at the next
  start.
- Runs of a job share one session, listed in the Sessions pane with a clock. It
  restarts empty before each run, unless you add the job with `--keep-session`.
  The run uses the backend of the project. `/backend` is refused in that session;
  change the backend with `/project backend`.
- A research update (`/research schedule`) has no session. Its result is in
  `/cron log`.
- A scheduled run is skipped while the previous one is still going, also when
  that run was interrupted and waits to be resumed. A one-shot then stays due and
  starts after it.
- `automation.scheduler_tick_secs` (default 30) sets how often due jobs are
  looked for. `automation.enabled` does not switch these jobs off.

To stop a job, pause it with `/cron disable` or delete it with `/cron remove`. A
paused repeating job skips the times that pass, and `/cron enable` does not start
it at once. A one-shot that has run, or whose time passed while it was paused,
cannot be enabled: add it again with a new time.

**Delete project** in the project menu of the sidebar deletes the jobs of the
project too, paused ones included, and lists them before it does. It is refused
while one of them, or a config job in a session of the project, is running. Their runs stay in `/cron log`.

`cdmn session export-archive` includes the jobs of a session.
`cdmn session import` leaves them out.

## Syntax

```
/cron add [--keep-session] <cronname> <agent> <schedule> "<prompt>"
/cron remove <cronname>
/cron enable <cronname>
/cron disable <cronname>
/cron list
/cron detail <cronname>
/cron log [event_id]
/cron help
```

## Options / Subcommands

| Form | Description |
|------|-------------|
| `add [--keep-session] <cronname> <agent> <schedule> "<prompt>"` | Create a job in the open project (bare `/cron` shows the same add form) |
| `remove <cronname>` | Delete a job; its run history stays, and a run that is going ends normally |
| `enable <cronname>` | Resume a paused job at its next time |
| `disable <cronname>` | Pause a job without deleting it |
| `list` | Render a table of all events |
| `detail <cronname>` | Show every stored field of one event, prompt untruncated |
| `log [event_id]` | Show the 100 newest runs, optionally of one job |
| `help` | Print the schedule grammar and subcommand table |

### Schedule grammar

| Form | Example | Description |
|------|---------|-------------|
| `at <timestamp>` | `at 2026-01-15T09:00:00Z` | One-shot run at an ISO-8601 timestamp |
| `at <natural time>` | `at 5pm tomorrow` | One-shot run at a natural-language time |
| `from <ts> every <dur>` | `from 9am every 30m` | Repeating, starting at the given time |
| `every <duration>` | `every 6h` | Repeating from now |

Timestamps accept ISO-8601 or natural language (`5pm`, `5:30pm`, `17:00`,
`5am tomorrow`). Durations use `<int><unit>` with units `m` (minutes), `h`
(hours), `d` (days), `w` (weeks), and `mo` (months).

## Examples

```
From: /cron add nightly-tidy coder "at 2am" "Review yesterday's changes and update the changelog draft."
Creates event nightly-tidy with agent coder, one-shot at 02:00.
```

```
From: /cron add hourly-scan explore "every 1h" "Check for new failing tests and report."
Every duration form: repeats hourly from now.
```

```
From: /cron add weekday-brief general "from 9am every 1d" "Summarise open tasks."
Repeating daily, first fire at 09:00 today.
```

```
From: /cron list
| ID | Agent | Schedule | Enabled | Next due | Prompt |
Renders one row per event; prints "No scheduled events." when none exist.
```

```
From: /cron detail nightly-tidy
Every stored field, including the full untruncated prompt.
```

```
From: /cron log
| Started | Event | Trigger | Outcome | Reason |
Recent runs of any job; pass a name to narrow: /cron log hourly-scan.
```

An unquoted prompt is rejected with
`[warn] The prompt must be enclosed in double quotes.`

## Output

`add` prints a Field/Value table with the job and its next time. `list` and
`detail` show each job, with its session option and next time. `enable`, `disable` and
`remove` print one confirmation line.

`log` shows one row for each run: when it started, the job, what started it
(`schedule` or `manual`), how it ended (`success`, `error`, `cancelled`,
`skipped`, or `running`) and, for a failed or skipped run, the reason, or the result
of a research update. The reply of any other run is in the job's session. A job's
newest 500 runs are kept (`automation.run_history_cap`).

## Related

- `/inbox`  -  findings produced by stateful runs
- `/task`  -  session task tracking
- `/automation`  -  the jobs declared in the user config