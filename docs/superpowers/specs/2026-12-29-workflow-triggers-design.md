# Workflow triggers (visual workflows, phase 4, first part)

Status: approved 2026-12-29; built 2026-12-30 on branch `claude/workflow-triggers`, not merged.
SPEC.md sections 16A and 19F.7 describe what was built, and count where this text differs. Scope from "Triggers" in section 6.4 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md), widened by the owner on 2026-12-29 to
jobs created in the app.

## Intent

Routine work, such as a nightly check, runs as a workflow without a person at the
keyboard, and calls that person only for a decision.

**Done when** a job can start a workflow on a schedule, by hand or for a webhook; an
approval in such a run is announced and can be answered hours later, after a restart too;
and the job's history says truthfully how each run stands.

## Not included

- Notifications or webhooks for jobs created in the app. Only a config job has them today.
- Approving over HTTP, from a notification or by any tool.
- An execution backend set on the job (see Rules, 6).
- Editing a job after it was created. Today a job is deleted and added again.
- Predicting in the form which commands would be refused. Hooks decide that at run time.
- Team and For each steps, and the desktop tools. They have their own designs.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| Where a job is set up | In the app and in the config file (chosen by the owner) | Config file only: smaller, but no screen |
| Who starts the run | The existing job engine, with a workflow as a second kind of work | A scheduler of its own: a copy of timers, claims and history. A `JobHandler`: made for work this crate cannot reach, and it must stay alive until its work ends |
| A run that waits for days | The job's run points to the workflow run and follows its stored state | The engine keeps the run alive while it waits: closing the app would end it as failed |
| A start while the last run is unfinished | Skip and record it, for webhooks too | Start beside it: two runs change the same folder. Queue it: old work piles up behind an approval |

## Behaviour

### In the config file

```json
{
  "id": "triage",
  "trigger": { "kind": "webhook" },
  "webhook_secret_env": "TRIAGE_SECRET",
  "directory": "~/Projects/shop",
  "workflow": { "name": "triage-issue", "inputs": { "issue": "{{payload}}" } },
  "dispatch": [{ "kind": "slack", "url": "...", "token_env": "SLACK_BOT_TOKEN" }]
}
```

`workflow` stands in place of `agent` and `prompt`. A job that sets `workflow` together
with `agent`, a prompt or `backend` never runs, and the lists, the log and a manual start
say why. Other jobs in the file are not affected.

### In the app

```text
 New job
 Name        [ nightly-check          ]
 Runs        (o) An agent   ( ) A workflow
 ----------------- with "A workflow" -----------------
 Workflow    [ build-and-review     v ]
 goal *      [ Update dependencies    ]
 This will run:
   build   agent "general"
   test    command: cargo nextest run
   accept  asks you
 Nobody is there to answer: a command step that your permission
 rules do not allow fails. Agents can change files and run commands
 without asking, unless a rule denies it.
 (with YOLO on:) YOLO is on: these rules are not checked, so such a
 command runs.
 Schedule    (o) Repeat   ( ) Once   ...
                                 [Back]  [Create job]
```

- The list holds the workflows of the open project and of the user. Each input is a field;
  one that is required is marked, one with a default shows it. The two parts for the agent,
  the prompt and `Restart the session`, are not shown for a workflow.
- `Create job` needs a workflow without errors and every required input.
- The same with a command:
  `/scheduled add --workflow <workflow> <name> <schedule> [input=value ...]`.
- A card and the lists show `Workflow: build-and-review` in place of the agent.
- **History** shows the state `waiting for approval`. A row of a workflow has `Show run`,
  which opens that run in the Workflow tab.
- `cdmn scheduled run <id>` waits for the workflow. It ends with 0, 1 or 2 as today, and
  with 3 when the run waits for an approval, as `cdmn workflow run` does.

### While a run waits

1. The run stops at the approval and takes no memory. It survives closing the app.
2. The app says so: its `approval waiting` marks, plus a notice that names the job, the
   step and the folder. It does this also for a run that another process started. Every
   open app shows the notice once for each approval, and once more after a restart, whether
   or not a notification was sent. `Show run` in it opens the run.
3. A job with notification targets sends one: the job, the workflow, the step, the short
   id of the run and the command that answers it. The approval text is **not** sent,
   because it can hold the output of steps.
4. A person answers in the app, whichever project is open, or at a real terminal in the
   folder of the run. The app refuses this today for a run of another folder, because the
   run would go on under the rules of the open project. Rule 5 removes that reason for a
   run of a job; other runs keep the refusal.
5. At the end the usual notification is sent, whichever process finished the run.

## Rules

1. **Only a person approves.** Nothing here adds a way to answer an approval.
2. **An unfinished run holds back the next one** of the same job in the same folder (for a
   job of the app: in any folder), whatever started either. Unfinished means running or
   waiting for approval.

   | Start | Result while the last run is unfinished |
   | --- | --- |
   | Schedule | Recorded as `skipped` with the reason; a one-time job stays due |
   | Webhook | Recorded as `skipped`; the sender gets `409` |
   | By hand | Refused with the reason; nothing is recorded, as today |

   Jobs that run an agent keep their rules, so their webhook starts always run.
3. **An interrupted run does not hold anything back.** When the process running it stops,
   the job's run ends as `error`, and its reason names the `resume` command. Closing it takes
   the workflow run from its owner in the same transaction, so a runner that wakes later,
   for example after the computer slept, finds it lost and stops. If a person resumes the
   run, it is unfinished again and holds back the next start until it ends.
4. **Commands never ask.** A run that a job started uses `PromptMode::Never` to its end, also
   after an approval or a resume in the app. It has no session where a question would be
   seen. The workflow run therefore records that a job started it. This is about command
   steps. What an agent of a step runs follows the rules for every sub-agent, as in jobs
   that run an agent: a shell command that no rule denies runs without a question.
5. **The rules of the job's folder apply.** Today the agents of a workflow already take the
   config of their folder, but its commands and the lookup of agents take that of the folder
   the process was started in, and the allow and deny rules of all steps come from one
   checker built from it. A run of a job gets a checker of its own, for commands and agent
   steps: the user's rules plus those of the job's folder. For a folder without a config of
   its own these are the user's rules alone, not those of the launch folder. An "Always"
   answer given in the app does not count, and neither do the rules of a `--config` file.
   Jobs that run an agent and workflows started by hand are not changed here.
6. **Backend.** The run uses the backend its folder sets, as `/workflow run` does. The label
   recorded with the run is that one. A job cannot choose another.
7. **YOLO and `--yes` count**, as for everything else the process runs. With either on, the
   general rules are not checked, deny rules included. The form says so while YOLO is on.
8. **A webhook payload is data.** An input value may contain `{{payload}}`. It is replaced
   once, by the body inside a tag that says it is data and not instructions, cut at 32 KB
   with a note. Text in the body cannot close that tag and is never expanded. It cannot
   reach a command, because commands take no templates. An empty body inserts nothing. In a
   job of the app `{{payload}}` is ordinary text.
9. **The file as it is at the start counts.** Each run reads the workflow when it starts and
   keeps that copy. A workflow that is missing, has errors or does not fit the inputs ends
   the run as `error` with the reason, and the job stays.
10. **An agent cannot make or resume such a job.** `scheduled_add` has no workflow option and
   `scheduled_enable` refuses a workflow job: starting one is the consent for its agents to
   change files. An agent may still list, pause and remove it.
11. **A project with an unfinished run cannot be deleted**, also while the run only waits for
   an approval. The refusal names the job. A person answers or cancels the run first.

## How it works

- **Definition.** A job is either an agent with a prompt or a workflow with inputs. The type
  says so (an enum in `scheduled/job.rs` and in `AppJob`), so no caller can read an empty
  prompt of a workflow job. `scheduled_jobs` gets nullable columns for the workflow and its
  inputs; that column decides, not the agent name. An older version that shares the database
  must fail such a job rather than run an empty prompt.
- **Link.** `scheduled_runs` gets a nullable `workflow_run_id`. It is stored as soon as the
  workflow run exists. A run that died before that is closed as any interrupted run.
- **Settling.** One function compares an open job run with its workflow run:

  | Workflow run | Job run |
  | --- | --- |
  | Running | Stays open |
  | An approval waits that was not announced yet | Stays open; announced |
  | Completed, failed, cancelled | Closed as `success`, `error`, `cancelled` with the reason |
  | Interrupted | Closed as `error` (rule 3) |

  The engine that runs the workflow calls it when its runner stops; every engine calls it for
  all open job runs at each tick, also while there are no jobs left. So an approval given in
  a shell is noticed at the next tick, within 30 seconds by default.
- **Once only.** Closing a run, and marking an approval as announced, is one conditional
  write. The process whose write changed the row sends the notification. The mark names the
  step and the attempt, so a repeated question is announced again. The mark is only for the
  notification targets; each app remembers by itself which notices it has shown.
- **A process without the job.** Its config may lack the job, so it cannot send the
  notification. It leaves the mark to others, and closes a run only when that ended
  more than 5 minutes ago.
- **Liveness.** The rule that closes silent runs skips one with a link; its workflow run has
  a heartbeat of its own. What holds a start back is read through the link, also of a job
  run that is closed, in the same transaction that records the start.
- **Between an answer and the next step** a run looks interrupted for a moment, since nothing
  waits and nobody runs it. It counts as interrupted only 60 seconds after the last answer.
- **Older versions running at the same time** cannot be made safe: an old process closes a
  waiting job run as `error`, and runs a workflow job of the config file as an agent with an
  empty prompt. The changelog says to restart every running codemason after the update. The
  workflow run and its approval survive, and because of the rule above they still hold back
  the next start.
- **Lists** read the state through the link, so they are right before the next tick.
- **History limit.** Pruning never removes an open run, as today.

## Tests

Each is shown to fail without its code.

- A schedule, a webhook and a manual start, each while the last run is running and while it
  waits; the same three for an agent job, whose behaviour must not change.
- A payload with instructions, with `{{steps.x.output}}`, with the closing tag, with 40 KB
  and with nothing.
- A wait that outlives its process, is approved by another one, and is announced once with
  two engines ticking; a second approval in the same run is announced too.
- A process that stops during a step: `error`, and the next start runs.
- A job in folder B run by an engine started in folder A, for a command and for an agent
  step: B's deny rule holds, and A's allow rule and an "Always" answer do not count. The same
  for a B without a config. An approval given while A is open changes none of this.
- YOLO on: the command runs, and the form shows the line.
- A runner that wakes after its run was closed stops. A resumed run holds back the next start.
- A tick between an answer and the next step closes nothing.
- A project with a waiting run is not deleted.
- A command without a rule fails at once and asks nobody.
- `workflow` with `agent`, with a prompt and with `backend`; a missing workflow; a missing
  input; a workflow changed between two runs.
- `scheduled_add` and `scheduled_enable` cannot start a workflow.
- The notification of a wait holds no approval text.
- The form by keyboard only, and its command with the same result.
- A database of the version before opens, and its jobs still run.

SPEC (16A, 19F, 19H), QUICKSTART, CHANGELOG and `docs/howtos` are updated in the same pull
request.

## Left to the builder

Names of columns and functions, the wording of messages, and whether the settling code is a
module of its own.
