# Initiatives How-To Manual

An initiative is a long-term goal that `codemason` remembers between sessions:
"ship API v2", "remove the old login code", "get test coverage to 80%". It has a
title, a description, optional milestones, a progress figure and a history of
notes. This guide shows how to set one up, track it, and finish it.

It covers:

- When to use an initiative, and when to use something else
- A five-minute start
- Writing an initiative that works well
- Tracking progress day to day
- Pausing, changing and closing
- Where initiatives are kept and which sessions see them
- Permissions
- Troubleshooting

For the bare argument list, see [tools/initiatives.md](tools/initiatives.md).

---

## 1) What initiatives are for

Use an initiative for work that will not fit in one session. The agent is
reminded of every active initiative on every turn, so a new session tomorrow
already knows the goal and what is left.

| You want to track | Use | Lasts |
|-------------------|-----|-------|
| A goal that takes days or weeks | **initiative** | Until you close it, across sessions and restarts |
| The steps of the job in hand | [tasks](tools/task-management.md) (`TaskCreate`) | This session |
| A fact or preference to remember | [memory](tools/memory.md) | Across sessions |
| Detailed requirements and a task breakdown | [a spec](spec.md) | In files in your project |
| One run that repeats until a check passes | [`/loop`](loopprogramming.md) | That run |

They work together. A common pattern is one initiative for the goal, a spec for
the details, and session tasks for today's part of it.

An initiative is a record, not a scheduler. It does not start work by itself,
has no due date, and does not measure progress for you.

---

## 2) Five-minute start

There is no slash command and no panel for initiatives. You ask the agent in
plain words, and it uses its `initiative` tool.

1. **Create one.** Open your project and type:

   ```text
   Create an initiative called "Ship API v2" with id api-v2.
   Milestones: design, implement, deprecate v1.
   It is done when every client has moved off v1.
   ```

2. **Approve the prompt.** `codemason` asks before the tool runs. Press `y` for this
   call, or `a` to stop asking for initiatives in this session.

3. **Check it.** Type `Show the api-v2 initiative`. The agent gets back:

   ```text
   ### `api-v2` - Ship API v2

   **Status:** active  **Progress:** 0%

   Done when every client has moved off v1.

   **Milestones:**
   - [ ] `ms-1` design
   - [ ] `ms-2` implement
   - [ ] `ms-3` deprecate v1
   ```

   A last line gives the created and updated times.

4. **Record progress** when something is finished:

   ```text
   Checkpoint api-v2: design is done, the document is merged. Progress 30%.
   ```

5. **Pick it up later.** Start a new session in the same folder and type
   `What is left on api-v2?`. The agent already has the goal in front of it.

---

## 3) Writing an initiative that works well

### The parts

| Part | Set when | Can it change later? |
|------|----------|----------------------|
| Id | Creation | No |
| Title | Creation (required) | Yes |
| Description | Creation | Yes, but replacing it also replaces the note history (section 5) |
| Milestones | Creation | They can only be ticked off, not added, renamed or removed |
| Progress | Starts at 0 | Yes, 0 to 100 |
| Status | Starts `active` | Yes |

### Choose the id

The id is how you refer to the initiative from then on, so pick a short one
such as `api-v2`. It can hold letters, digits, `-` and `_`, up to 64
characters. Without one, you get a generated id such as `initiative-3f9a1c07`.

An id can be used **once on this computer**, not once per project, and closing
an initiative does not free it. If you run similar goals in several projects,
put the project in the id: `shop-api-v2`, `billing-api-v2`.

### Settle the milestones first

Milestones are fixed when the initiative is created. Take a minute to agree
the list before you save it:

```text
I want an initiative for moving our storage layer to Postgres. Suggest 4 to 6
milestones, each with a clear finish line. Do not create it yet.
```

Then, once the list is right:

```text
Good. Create it with id postgres-move and those milestones.
```

Good milestones:

- **can be checked**: "all reads go to Postgres", not "work on reads"
- **are in order**: the reminder the agent sees shows the first three
  unfinished ones
- **are few**: three to seven; put finer detail in a spec or in tasks

### Say what done means

Put the finish line in the description. It is what a later session has to
judge the goal by:

```text
Done when: production reads and writes use Postgres, the SQLite code is
deleted, and the backup job has run cleanly for a week.
```

The reminder on every turn has only the id, title, progress and next
milestones. The agent sees the description when it reads the initiative, so
ask for that when the detail matters: `Read postgres-move before you start`.

---

## 4) Tracking progress

### Record a checkpoint

A checkpoint can tick off a milestone, set the overall progress, add a note, or
all three:

```text
Checkpoint postgres-move: ms-2 is finished, progress 45%.
Note: all reads moved, the nightly report still uses SQLite.
```

The note is added to the end of the description with the time in UTC, so a
history builds up:

```text
Done when: production reads and writes use Postgres, ...
Checkpoint 2026-12-24 09:15: Schema created and reviewed
Checkpoint 2026-12-28 16:40: All reads moved, the nightly report still uses SQLite
```

Three things to know:

- **Progress is separate from milestones.** Ticking off a milestone does not
  move the percentage. Give both.
- **Milestones are ticked off by id** (`ms-1`, `ms-2`, ... in the order you
  listed them), not by title. The agent can look the id up for you.
- **A ticked milestone stays ticked.** There is no undo.

### Make it a habit

The agent does not have to record a checkpoint on its own. To make it routine,
add a line to your project's `AGENTS.md`:

```markdown
- When work finishes a milestone of an active initiative, record a checkpoint
  with a one-line note and an updated progress figure.
- Do not close an initiative without asking me.
```

Or ask at the end of a session:

```text
Record a checkpoint for anything we finished today, and say what is next.
```

### See where things stand

| Ask | You get |
|-----|---------|
| `List my initiatives` | Active ones: id, status, progress, title and milestones done |
| `List all initiatives` | Every one for this folder, closed ones included |
| `List paused initiatives` | One status only; also `completed` or `abandoned` |
| `Show api-v2` | Everything: description, notes, milestones and times |

A list looks like this:

```text
Found 1 active initiative(s) for this project:

| ID                       | Status     | Prog% | Title                                    |
|--------------------------|------------|-------|------------------------------------------|
| api-v2                   | active     |   30% | Ship API v2 [1/3 ms]                     |
```

`[1/3 ms]` means one of three milestones is done.

### What the agent is reminded of

Each active initiative adds one line to the agent's instructions on every turn,
sub-agents included:

```text
- **`api-v2`** ( 30%) - Ship API v2 * remaining: implement, deprecate v1
```

That line costs a few tokens each time, so pause or close goals you are not
working on.

---

## 5) Changing, pausing and closing

### Change the title, description or progress

```text
Update api-v2: the title is now "Ship API v2 and v2.1".
```

**Changing the description replaces all of it, including the checkpoint notes.**
To add something, record a checkpoint with a note instead. If you do need new
wording, ask for the notes to be kept:

```text
Read api-v2, then update its description: change the first line to "Done when
v1 traffic is zero" and keep every Checkpoint line as it is.
```

### Change the milestones

The list cannot be edited. If the plan has changed:

- for a small change, note it in a checkpoint
- for a new plan, close the initiative as `abandoned` and create another with a
  new id, naming the old one in the description

### Statuses

| Status | Reminded every turn | In the normal list | Accepts checkpoints |
|--------|---------------------|--------------------|---------------------|
| `active` | Yes | Yes | Yes |
| `paused` | No | No | No |
| `completed` | No | No | No |
| `abandoned` | No | No | No |

### Pause and resume

```text
Pause postgres-move, we are waiting for the new server.
```

```text
Set postgres-move back to active.
```

A paused goal is out of sight, so check now and then with
`List paused initiatives`.

### Close

```text
Close api-v2 as completed.
```

```text
Close postgres-move as abandoned. First add a note saying why.
```

- `completed` sets progress to 100% unless you give another figure. It does not
  tick off milestones that are still open, so record those first.
- `abandoned` keeps the progress figure as it was.
- Add a closing note **before** closing: a closed initiative takes no
  checkpoints.

Closed by mistake? Ask to set it back to `active`. Progress stays where closing
left it, so correct that too.

Initiatives are closed, not deleted. A closed one stays available under
`List all initiatives` as a record of what was done.

---

## 6) Where they are kept, and who sees them

Initiatives are stored in `codemason`'s own database on your computer
(`~/.config/codemason/codemason.db` on Linux), not in your project. They are not
committed to git, and teammates do not see them. For a goal to share, use a
[spec](spec.md) or your issue tracker.

An initiative belongs to the **exact folder** the session works in:

| Situation | Same initiatives? |
|-----------|-------------------|
| New session, same folder | Yes |
| After a restart, or after `/compact` | Yes |
| After deleting the session that created it | Yes |
| A session started in a subfolder | No |
| A session with its own git worktree (`/session new --branch ...`) | No |
| The project folder was moved or renamed | No |

In the last case the initiatives are still stored under the old path. Moving the
folder back brings them back.

If you do most of your work in worktrees, create and update initiatives from a
session in the main checkout.

---

## 7) Permissions

The tool has the permission category `storage:write`. No default rule covers
it, so `codemason` asks before each call, reading and listing included. A prompt
nobody answers is refused after 120 seconds.

In the prompt, `a` allows it for the rest of the session. To allow it for good,
add a rule to your own settings file (`~/.config/codemason/codemason.json` on Linux).
An `allow` rule in a project's `codemason.json` is ignored, so that a cloned
repository cannot grant itself permissions:

```json
{
  "permissions": [
    { "permission": "storage:write", "pattern": "tool:initiative", "action": "allow" }
  ]
}
```

If the file already has a `permissions` list, add the rule to the end of it: the
last matching rule wins. Use `"deny"` to block the tool. A rule covers the whole
tool; it cannot allow listing but refuse closing.

Sub-agents that run without a prompt can use the tool without asking, unless a
rule denies it. See [permissions.md](permissions.md).

### With lazy tool loading

If you turned on [lazy tool loading](lazytools.md), the reminder still appears,
but the agent has to load the tool before it can use it. To keep it loaded:

```json
{ "tools": { "lazy_load": { "mode": "on", "always_load": ["storage"] } } }
```

---

## 8) Worked example

A goal that runs over three weeks:

1. **Day 1.** `Create an initiative with id shop-login-cleanup titled "Remove
   the old login code". Milestones: list every caller, move callers to the new
   login, delete the old code, update the docs. Done when a search for LegacyAuth
   finds nothing.`
2. **Day 2, new session.** `Start on shop-login-cleanup. Use tasks for today's
   steps.` The agent works through the first milestone.
3. **End of day 2.** `Checkpoint shop-login-cleanup: ms-1 done, progress 20%,
   note: 14 callers, listed in the issue.`
4. **Week 2.** Another project needs you: `Pause shop-login-cleanup.`
5. **Week 3.** `Set shop-login-cleanup back to active and show it.` The notes
   say where you stopped.
6. **Finish.** `Checkpoint the last milestone with a note that the docs are
   updated, then close shop-login-cleanup as completed.`

---

## 9) Troubleshooting

| What you see | Cause | What to do |
|--------------|-------|------------|
| `Initiative '...' not found for this project` | Wrong id, or it was created in another folder | `List all initiatives`; check the session's folder (section 6) |
| `Initiative '...' already exists for this project` | The id is taken here, perhaps by a closed one | Choose another id, or set the old one back to `active` |
| `UNIQUE constraint failed: initiatives.id` | The id is taken in another project | Choose another id, with the project name in it |
| `... checkpoints are only allowed on active initiatives` | It is paused or closed | Set it back to `active` first |
| `Milestone '...' not found on initiative` | A title was given, not an id | Use the `ms-N` id; the error lists the valid ones |
| `update requires at least one of: ...` | Nothing that can change was given. Milestones cannot | See "Change the milestones" in section 5 |
| `Initiative id '...' must contain only ASCII alphanumerics` | A space or other character in the id | Use letters, digits, `-` and `_` |
| The agent never mentions the goal | It is paused or closed, or the session is in another folder | `List all initiatives` |
| Progress did not move after a milestone | The two are separate | Give a progress figure in the checkpoint |

---

## See also

- [tools/initiatives.md](tools/initiatives.md): every argument of the tool
- [tools/task-management.md](tools/task-management.md): tasks for one session
- [spec.md](spec.md): requirements and task breakdowns
- [loopprogramming.md](loopprogramming.md): repeat a run until a check passes
- [permissions.md](permissions.md): permission rules
