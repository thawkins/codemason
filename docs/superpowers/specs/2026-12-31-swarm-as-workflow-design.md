# Save a swarm as a workflow (phase 4c)

**Status:** approved 2026-12-31 with the two defaults below.

## Intent

A finished swarm is a plan of agents: subtasks, dependencies and each agent's type
and model. Saving it as a workflow lets the person run that plan again, edit it on
the canvas and reuse it, without asking the model to decompose the goal again.

## Goals

- `/swarm save <name>` writes the swarm of this session as a workflow draft.
- Each subtask becomes an agent step; its agent type and model become its role.
- Each dependency becomes a `done` link, so a step waits for what it depends on.
- A dependent step's prompt carries its dependencies' output through
  `{{steps.<id>.output}}`, as a swarm teammate receives its predecessors' results.
- The result opens in the workflow editor as an unsaved draft.
- A name that is already a workflow is refused, never replaced.

## Non-goals

- Persisting the swarm to disk. The swarm lives in the session's memory, as now, so a
  restart loses it. Default chosen: keep it that way.
- Saving the swarm's final summary or the messages between its teammates. The workflow
  says so when it is saved.

## Approaches

1. **Convert the in-memory swarm (chosen).** Reads `session.swarm_state`. Small, and it
   matches the rest of the swarm, which is memory-only.
2. Persist the swarm to disk first. Survives a restart, but adds storage for a feature
   that is used once per swarm.

## Design

- `codemason_agent::workflow::swarm_save::workflow_of_swarm` turns a decomposition into a
  version 1 `Workflow`. It refuses an empty swarm, a duplicate or invalid subtask id, and
  a dependency that names no subtask, then runs `codemason_workflow::validate`.
  Warnings (for example two parallel steps that can both write) are kept.
- The slash command calls the drafting path that agents use (`new_draft`), so the draft
  is checked and opened the same way.

## Left to the builder

- The text of the save message and of the lost-items note.
- Whether the draft's description is the swarm's goal, shortened.
