# For each and Team steps (visual workflows, phase 4b)

Status: written 2026-12-31, waits for the owner's approval. The owner chose way A below on
2026-12-31. Scope from "4b" in section 6.4 of [VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md).
Two pull requests: For each first, Team second.

## Intent

One step can do the same work for every item of a list, or hand its work to a team of agents.
The person sees how far it is, and what it may cost has a limit.

**Done when** a workflow can list files, treat each one with an agent or a command, and have a
team review the result; a restart repeats only the items that were not finished; and the
step says truthfully whether all of the work was done.

## Not included

- Several linked steps for each item. Phase 6 plans workflows inside workflows.
- Separate worktrees for items that run at the same time.
- Saving a swarm as a workflow (4c).
- A team without a blueprint, or one described in the workflow file.

## Approaches

| Way | Gain | Cost |
| --- | --- | --- |
| **A. One step with parts** (chosen) | Rules engine, links and existing records stay as they are | One agent or command for each item |
| B. Every item is a step of the rules engine | Items are visible everywhere | Changes the engine and the key of stored steps, for the same result on the screen |
| C. A small workflow for each item | Most powerful | Largest, and phase 6 covers it |

This replaces points 4 and 5 of "4b" in the plan where they differ: `RunState` and the key of
`workflow_steps` do not change, and teammates take no place among the workflow's agents (see
Limits, 3).

## Format

A file that uses `foreach`, `team` or `limits.cost_usd` declares `"version": 2`. An older
CodeMason refuses it with "unsupported workflow version 2". Version 1 files stay valid and are
not rewritten. The editor raises the version when the first such thing is added and never
lowers it. A version 1 file that uses one of them has an error that names the fix.

```json
{
  "version": 2,
  "name": "tidy-and-review",
  "limits": { "cost_usd": 5.0 },
  "roles": { "fixer": { "agent": "general" } },
  "steps": {
    "list": { "type": "command", "run": "git ls-files -z '*.md' | jq -Rsc 'split(\"\\u0000\")[:-1]'" },
    "tidy": {
      "type": "foreach",
      "items": "{{steps.list.output}}",
      "max_items": 40,
      "parallel": 3,
      "role": "fixer",
      "prompt": "Correct the spelling in this file: {{item}}"
    },
    "review": {
      "type": "team",
      "blueprint": "code-review",
      "context": "Review these changes: {{steps.tidy.output}}"
    }
  },
  "links": [
    { "from": "list", "on": "done", "to": "tidy" },
    { "from": "tidy", "on": "done", "to": "review" }
  ]
}
```

- **For each** has either `role` with `prompt`, or `run`, as a check does. `items` is exactly
  one placeholder: an input or an earlier output. `max_items` is required, 1 to 500.
  `parallel` is 1 when it is left out. `timeout_secs` counts for each item.
- **Team** has `blueprint` and `context`, and may have `model` and `timeout_secs` (one hour
  when it is left out).
- `{{item}}` is allowed only in the prompt of a For each step.
- Both have the exits `done` and `failed`.

## For each: behaviour

1. **The list** is a JSON array of texts, numbers, booleans or objects. From an agent it is the
   whole reply, or one code fence. From a command it is what it wrote to its standard output;
   the header and the `[stderr]` part that CodeMason adds do not count.
2. A list that is cut off, is not an array, holds `null` or an array, or has more than `max_items`
   entries ends the step as `failed` with the reason. Nothing has run then.
3. An empty list ends the step as `done`, with an empty result.
4. **An item is data.** In a prompt it is inserted marked as data, like the output of a step.
   A command gets it only in the environment: `CODEMASON_ITEM` (a text as it is, anything else
   as JSON) and `CODEMASON_ITEM_NUMBER`, from 1. An item that cannot be an environment value
   (a zero byte, or more than 32 KB) fails that item.
5. A permission question for a command shows the item below the command. An "Always" answer or an
   allow rule judges the command text, so it covers every item; the question says so.
6. **A failed item does not stop the others.** When all have ended, the step is `done` if every
   item was, else `failed` with "2 of 8 items failed" and the first reason.
7. **The output** is a JSON array in the order of the list, on both exits:
   `[{"item": "a.md", "exit": "done", "output": "..."}]`. Each output is cut at 4,000 characters
   there, with a note. The complete one is kept with the item.
8. **After an interruption** a person resumes the run, as today. Finished items keep their
   result, failed ones too; the others run again. The list is the one stored at the start, and
   is not read again.
9. When a check repeats the step, all items run again with a new list.

## Team: behaviour

1. The runner creates the team, seeds it from the blueprint and starts the built-in
   `team-leader` with `context`. Its name comes from the run, the step and the attempt.
2. **The runner cleans up, not the leader.** `team_cleanup` deletes the task list, so this
   leader does not get that tool. The runner reads the tasks and the members when the leader
   ends, stores them as the parts of the step, and only then removes the team.
3. **`done`** needs all of these: the leader gave a complete reply, at least one teammate
   started, every teammate of the blueprint started, no teammate failed, and every task is
   completed. Otherwise it is `failed`, and the reason names the first thing missing. The
   leader's summary is the output, and never decides the exit.
4. A blueprint without tasks is judged by its leader and teammates alone.
5. **After an interruption** a person decides, as today. Resuming stops what is left of the old
   team, removes it and starts a new one. The question says that the team begins again.
6. Cancelling the run, the time limit and closing the app stop the leader and every teammate.

## Rules

1. **What will run is shown first.** The start dialog, `cdmn workflow` and the job form list for
   a For each its agent or command and "up to 40 times, 3 at once"; for a Team its blueprint, where
   it was found, and each teammate with its agent.
2. **The blueprint is read once, at the start of the run,** and kept with it, as the workflow
   itself is. Changing the files later does not change a run.
3. **A blueprint is untrusted content.** Starting the run is consent to start the listed teammates,
   as it is for agent steps. Any other tool in a blueprint, such as a shell command, runs only with
   an allow rule. Deny rules always hold.
4. In a run of a job nothing asks: what would need a question fails, as in 4a. The rules of the
   job's folder also count for items, the leader and the teammates.
5. Items and teammates cannot approve anything, and drafting tools still cannot save, run or
   accept a workflow. An agent may propose both new steps, like any other.
6. Two items at once that can change files give the same warning as two parallel steps.

## Limits

1. `agent_starts` counts every item that runs an agent, the leader and every teammate, also one
   the leader adds later. When it is reached nothing new starts, and the run fails with "agent
   limit reached". A blueprint with more teammates than are left does not start.
2. `limits.parallel` counts items, not the For each step: a run never has more agents and commands
   at once than that. A team counts as one.
3. The leader takes one of the places that all runs of the process share. Its teammates do not,
   because a leader that holds the last place would wait for them for ever. The team's own
   `max_teammates` limits them.
4. **`cost_usd`** is optional. The cost of a run is that of all sessions below it. When it reaches
   the limit nothing new starts, what is running may finish, and the run fails with "cost limit
   reached". Cost is known only after an agent's turn, so a run can end above the limit. The
   settings and the start dialog say so.
5. **A model without a known price** is never counted as free. The run then shows "at least $1.20;
   no price for <model>". With a limit set, the start dialog says that the limit does not cover it.

## What the person sees

```text
 +---------------------+      +----------------------+
 | tidy      For each  |      | review       Team    |
 | 3 of 8, 1 failed    |----->| 2 of 4 tasks done    |
 +---------------------+      +----------------------+

 tidy                                 review
  1 README.md       done              Leader     running
  2 docs/a.md       failed: ...       Teammates  security   working
  3 docs/b.md       done                         tests      idle
  4 docs/c.md       running           Tasks      2 of 4 completed
```

- Selecting a card in a run lists its parts. Each opens its session, as an agent step does.
- `cdmn workflow status` prints the count, and the parts that failed or run.
- The editor adds both kinds from the same menus as the others, by keyboard too. For a Team it
  offers the blueprints it finds; an unknown one is an error that names where it looked.
- **Session map** (asked for by the owner on 2026-12-31). A team of a workflow is shown as any other
  team is: the leader's card below the session where the run's questions are answered, and a card
  for each teammate below it, with its state, tooltip and menu. The leader's card is there from the
  start of the team to its end, also after a restart of the run. When the team has ended and is
  removed, its leader stays as a finished agent. Items that run an agent have a card each while they
  run; of finished agents the 3 newest stay, as today. Runs of a job are not on the map today, so
  their teams are not either.
- The dry run treats each as one step: the person chooses `done` or `failed`. It counts agents
  as "up to" the maximum.

## How it works

- **Parts.** A new table `workflow_step_parts`: run, step, attempt, part number, label (item or
  name), status, exit, output, reason, session and times. Every write proves the owner of the run,
  as for steps. Resuming moves the finished parts of the interrupted attempt to the new one. Parts
  are deleted with their run. No stored step changes.
- **Items** are tasks of the runner beside the steps. It starts them in the order of the list while
  limits allow, and stores the result of the step when the last part has ended.
- **Environment.** The `Bash` tool gets the two variables through its context, on every shell and
  backend. They are not an argument, so no model and no hook can set them.
- **Team.** `launch_leader_for_team_with_seed` and the seeding of `team_create` are used as they
  are where possible. Progress is read from the task list at each heartbeat.
- **Cost** is summed from `run_cost_summaries` over the sessions below the run session.

## Tests

Each is shown to fail without its code.

- A version 1 file with a new step; a version 2 file in a build that knows only 1.
- Lists: from an agent, in a fence, from a command that also writes to stderr, empty, over-long,
  cut off, not a list; items with quotes, `$(...)`, line breaks, `{{steps.x.output}}` and the
  closing tag. No item runs as part of a command.
- One failed item of three; the order of the output; a resume in the middle, with one item done,
  one failed and one running.
- `parallel` of the step and of the run; the agent limit in the middle of a list.
- A team with one cancelled task, with a given-up task, with a teammate that did not start, and
  with a leader that says "all done" while a task is open: all `failed`.
- A leader cannot clean up; the team is gone after the run and after a cancel.
- A blueprint changed after the start; one that names a shell command.
- The cost limit, and a model without a price.
- A run of a job in folder B under B's deny rules, for an item and for a teammate.
- A database of the version before opens, and its runs still resume.
- The session map and the Sessions panel with a team of a workflow: leader and teammates below the
  session of the run, a teammate that asks for permission, the state after the team is removed, and
  no cards of the old team after a resume.
- Editor, canvas and list of parts by keyboard only.

SPEC, QUICKSTART, GUI-QUICKSTART, CHANGELOG, the plan and the workflow how-to are updated in the
same pull request as the code.

## Delivery

1. **For each**: format version 2, parts, items, limits with cost, canvas, editor, dry run, CLI.
2. **Team**: the step, the blueprint list, its card, the
   session map. It uses the parts and limits of the first.

## Left to the builder

Names of types and functions, the wording of messages, and the layout of the settings.
