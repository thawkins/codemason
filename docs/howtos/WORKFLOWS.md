# Workflows How-To Manual

A workflow is a saved process for agents, commands and people. You draw it once, as
steps with links between them, and run it as often as you want. codemason starts each
step at the right time, repeats work that fails a check, and stops to ask you where you
said it should.

This manual explains how workflows work and how to set them up, then builds seven of them
step by step:

| Example | Shows | Needs a model |
| --- | --- | --- |
| [1. release-check](#example-1-release-check) | The editor: a command, then your approval | No |
| [2. build-and-review](#example-2-build-and-review) | A builder and a reviewer that repeat until the work is right | Yes |
| [3. project-audit](#example-3-project-audit) | Three agents at the same time, and one that sums up | Yes |
| [4. fix-until-green](#example-4-fix-until-green) | A loop around your tests, with two different endings | Yes |
| [5. test-and-review](#example-5-ask-the-agent) | The agent draws the workflow for you, and changes it | Yes |
| [6. check-scripts](#example-6-check-scripts) | One command for every item of a list | No |
| [7. coverage-gate](#example-7-go-on-only-from-80-per-cent) | A path that depends on a number | No |
| [8. release-details](#example-8-ask-for-the-release-details) | A form that you fill in, and a path by your answer | Yes |

**New to workflows?** Do [Setup](#setup) and then [Example 1](#example-1-release-check).
Come back to [How workflows work](#how-workflows-work) when you want to build your own.

- [How workflows work](#how-workflows-work)
- [Setup](#setup)
- Examples [1](#example-1-release-check), [2](#example-2-build-and-review),
  [3](#example-3-project-audit), [4](#example-4-fix-until-green),
  [5](#example-5-ask-the-agent), [6](#example-6-check-scripts),
  [7](#example-7-go-on-only-from-80-per-cent) and
  [8](#example-8-ask-for-the-release-details)
- [Try a workflow before you run it](#try-a-workflow-before-you-run-it)
- [Follow, stop and continue a run](#follow-stop-and-continue-a-run)
- [Run workflows from a shell or a script](#run-workflows-from-a-shell-or-a-script)
- [Run a workflow on a schedule or for a webhook](#run-a-workflow-on-a-schedule-or-for-a-webhook)
- [Permissions and safety](#permissions-and-safety)
- [File reference](#file-reference)
- [Troubleshooting](#troubleshooting)

---

## How workflows work

### Steps and exits

A workflow has nine types of step. Every step ends with one of its **exits**, and the
exit decides what runs next.

| Step | Does | Exits |
| --- | --- | --- |
| `agent` | Gives a prompt to an agent, which can read, edit and run things | `done`, `failed` |
| `command` | Runs a shell command | `done` (exit code 0), `failed` |
| `check` | Judges the work, with an agent or a command | `confirmed`, `contradicted`, `uncertain` |
| `condition` | Compares a value with a text or a number | `yes`, `no`, `uncertain` |
| `foreach` | Runs an agent or a command once for every item of a list | `done` (every item was), `failed` |
| `approval` | Asks you and waits, for as long as it takes | `approved`, `rejected` |
| `ask` | Shows you a form and waits; later steps read the answers | `answered`, `declined` |
| `team` | Runs a team from a blueprint and waits for it | `done`, `failed` |
| `desktop` | Works in a window that you share, until a goal is seen in it | `confirmed`, `contradicted`, `uncertain` |

A `team` step runs a team from a blueprint: a leader and its teammates, which work on tasks
together. It is `done` only when every task is completed and every teammate finished without a
failure. Add one from the **Team** button in the editor's **Add** box and set its blueprint, context, model and
time limit. The start lists each teammate with its agent, and the run shows the leader, the
teammates and the tasks. The step is `failed` otherwise.

![The editor with a Team step: blueprint pair and the context Look at the parser](images/workflows/team-step.png)

A `desktop` step (Linux) needs `DESK` on and the window shared under the name in `app`; see
[GUI-QUICKSTART.md](../../GUI-QUICKSTART.md#let-a-model-look-at-a-window). A card asks you before each
action: Allow, Deny, or Allow always for the rest of the step. Deny ends the step as `uncertain`. It
fails in a shell and in a scheduled job, where nobody can be asked, and only one desktop step works at
a time: a second one ends as `uncertain` and says so. Before it types or presses a key it clicks the
place in the window that is to get it, and the card names that place. Keep the window uncovered: a
window on top of it would get the click and the text.

![The editor with a desktop step: the shared window Editor and the goal The file is saved](images/workflows/desktop-step.png)

A `condition` compares an input or the output of an earlier step, and runs nothing: no agent, no cost.
It can compare one field of a JSON object, such as `coverage.lines`. Of a command only what it prints
counts, not its errors. Capital letters count, and spaces around a text do not. It is `uncertain` when
there is nothing sound to compare, for example when the field is missing or `80%` stands where a number
is needed.

![The editor with a condition: the field coverage.lines of the output of test, compared with 80](images/workflows/condition-step.png)

An `ask` shows you a form with texts, numbers, choices and ticks. The run waits for you as at an approval,
and only a person can answer. Your answers are stored with the run and can go to the models of later steps,
so do not type a password.

A check by a command is `confirmed` with exit code 0 and `contradicted` with any other
code. If the command cannot run or runs out of time, the check is `uncertain`. A check by
an agent is `uncertain` too when the agent does not give a clear verdict.

### Links

A link says: when this step ends with this exit, go on with that step.

1. Steps that no link leads to start first.
2. A step with several links leading to it waits until all of them are decided. It runs if
   at least one of them was taken. If none was, the step is skipped, and the app shows it as
   `not started`.
3. Steps that do not wait for each other run at the same time, by default up to 4.

An exit does not need a link. What happens without one depends on the exit:

| Exit without a link | What happens |
| --- | --- |
| `done`, `confirmed`, `approved`, `answered`, `yes`, `no` | This path ends well |
| `failed`, `contradicted`, `uncertain`, `rejected`, `declined` | The run fails: no new step starts, and steps that are running finish |

So you only need links for a bad exit if you want to do something about it. A run is
`completed` when no step is left to run.

### Loops

Links cannot go in a circle. To repeat work, give a **check** a `repeat`:

```json
"repeat": { "from": "build", "max_attempts": 3 }
```

When the check is `contradicted`, everything from `build` up to the check runs again.
`max_attempts` counts all attempts, the first one included, and can be 2 to 10. When they
are used up, `contradicted` follows its link, or fails the run if it has none.
`uncertain` never repeats.

### Lists

A **For each** step (`foreach` in the file) does the same work for every item of a list.

- **The list** is an input, or what an earlier step gave back. It must be a JSON array, such as
  `["a.md", "b.md"]`. Its items are texts, numbers, `true`, `false` or objects.
- **`max_items` is needed.** A longer list fails the step before anything runs. So does a list
  that cannot be read. An empty list is `done` at once.
- **One failed item does not stop the others.** When all have ended, the step is `done` if every
  item was, else `failed` with a text such as `1 of 3 items failed`.
- **Items run one after the other,** unless you set `parallel`.
- **The step gives back** a JSON array with `item`, `exit` and `output` for each item, in the order
  of the list. Each output is cut at 4,000 characters there; the run keeps all of it.

An agent gets the item where its prompt has `{{item}}`. A command gets it in the variable
`CODEMASON_ITEM`, and its number, from 1, in `CODEMASON_ITEM_NUMBER`. Write the variable in
double quotes: `"$CODEMASON_ITEM"`.

To make a list with a command, let it print a JSON array. This one lists the Markdown files that
Git knows; it needs [jq](https://jqlang.org):

```sh
git ls-files -z '*.md' | jq -Rsc 'split("\u0000")[:-1]'
```

### Passing text between steps

Prompts and approval messages can have placeholders:

| Placeholder | Becomes |
| --- | --- |
| `{{inputs.goal}}` | The input `goal`, which you give when you start the run |
| `{{steps.build.output}}` | What the step `build` gave back |
| `{{steps.details.answers.version}}` | What you typed in the field `version` of the form `details` |
| `{{item}}` | The item, only in the prompt of a [For each](#lists) step |

What a step gives back depends on its type: the reply of an agent, the exit code of a
command and what it printed, the reason of a check by an agent, or your note on an approval.

- A step can read the steps that come before it. A step in a loop can also read the check
  that repeats it. That is how a builder learns what the reviewer did not like. On the
  first attempt that text is empty.
- The output of a step is marked as data for the agent that reads it, and is cut at 32 KB.
- **Placeholders do not work in commands.** Text from a model must never become part of a
  shell command.

Agents share no memory. An agent knows its prompt and the files in the folder, so put
everything else that it needs into the prompt.

### Roles

Agent steps do not name an agent. They name a **role**, and the workflow says once which
agent has that role. That can be a built-in agent or
[one of your own](custom-agents.md). Two built-in ones do for most workflows:

- `general` can edit files and run commands. Use it for work.
- `explore` [can only read](custom-agents.md#read-only-agents). Use it for reviews and reports.

A role can also have a model, such as `"model": "provider/model"`. Without one, the agent
uses the model that your config gives it.

### Runs

Each start of a workflow is a **run** with an id of its own. A run works with a copy of the
workflow, so changing the file does not change a run that has started. All steps work in
the folder where the run was started.

| A run is | When |
| --- | --- |
| `running` | Steps are running |
| `waiting` | Only your approval or your answers are missing. Nothing is lost if you close the app |
| `interrupted` | The app or shell that ran it is gone. You can resume it |
| `completed`, `failed`, `cancelled` | It is over |

---

## Setup

### 1. Get codemason ready

You need a project folder and, for examples 2 to 5, a provider with a model. If codemason
already answers your prompts, you have both. Otherwise start with
[QUICKSTART.md](../../QUICKSTART.md).

### 2. Make the practice project

The examples use a very small project, so that you can run them without a risk to your own
code. It needs `sh`, which Linux and macOS have; on Windows, Git for Windows brings it.

Make a folder `greeter`, run `git init` in it, and save these two files there. `greet.sh`
prints a greeting:

```sh
#!/bin/sh
echo "Hello, $1!"
```

`test.sh` checks it:

```sh
#!/bin/sh
# Compares what greet.sh prints with what it should print.
check() {
    got=$(sh greet.sh "$1")
    if [ "$got" = "$2" ]; then
        echo "ok: $2"
    else
        echo "FAIL: expected '$2', got '$got'"
        failed=1
    fi
}
check Ada "Hello, Ada!"
exit ${failed:-0}
```

Try it:

```sh
sh test.sh
```

It prints `ok: Hello, Ada!`. Now start codemason in this folder.

### 3. Know where workflows are saved

A workflow is one JSON file. The name of the file must be the `name` in it.

| Place | Who can use it |
| --- | --- |
| `.codemason/workflows/<name>.json` in the project | Everyone who has the project. Commit it with your code |
| `workflows/<name>.json` in your user config folder (`~/.config/codemason` on Linux) | You, in every project |

If both have a workflow of the same name, the one in the project is used.

### 4. Choose how to make one

- **In the app:** the editor in the `Workflow` tab. No JSON needed. [Example 1](#example-1-release-check)
  does it this way.
- **By asking the agent:** describe the job in the chat of the desktop app. The agent hands
  a draft to the editor, unsaved. Check it, then press `Save`.
  [Example 5](#example-5-ask-the-agent) does it this way.
- **By hand:** write the file in any text editor, as in examples 2 to 4. The app opens such
  a file too, and its editor changes only what you change.

---

## Example 1: release-check

```text
test (command) --done--> release? (approval)
```

This workflow runs the tests. If they pass, it asks you whether to release. If they fail,
the run fails and you are not asked. It uses no model, so it costs nothing.

**1. Open the Workflow tab.** Press `Alt+2` (macOS: `Cmd+2`). Type `release-check` as the
name of a new workflow.

![The Workflow tab with no workflow open and release-check typed as the name of a new one](images/workflows/release-check-1-name.png)

**2. Add the steps.** Press `Create`, then `Add command` and `Add approval`. Each step is a
card in the graph. Both have a warning, because they are still empty.

![The editor with the new steps command-1 and approval-1, each with one warning](images/workflows/release-check-2-steps.png)

**3. Say what the first step does.** Click the card `command-1`. In the settings on the
right, type `sh test.sh` as the `Command`. In your own project, this is your test command.

![The card command-1 is selected and its command is sh test.sh](images/workflows/release-check-3-command.png)

**4. Link the steps.** The selected card has its exits below it. Drag `done` to the card
`approval-1`. If you do not want to drag, choose `When` and `Go to` in the
settings and press `Add link`.

**5. Say what you are asked.** Click `approval-1` and type `The tests passed. Release it?` as
the `Message`. Then press `Save`. The editor says `No problems`.

![The saved workflow: command-1 leads to approval-1 through done, and the message is filled in](images/workflows/release-check-4-saved.png)

The file is now in `.codemason/workflows/release-check.json`.

**6. Start it.** Press the `Run` button beside `Save`. codemason shows what it is going to
do. Read the command, then press `Start`.

![The question Start this workflow? with the command and the approval message](images/workflows/release-check-5-start.png)

**7. Allow the command.** codemason asks before it runs a command that is not on its list
of safe commands. Press `Allow`.

![The question Permission required for the command sh test.sh](images/workflows/release-check-6-permission.png)

**8. Decide.** The tab now shows the run. The tests are done and `approval-1` waits. Click
its card, type a note if you want one, and press `Approve`.

![The run waits: command-1 is done, and approval-1 shows its message with Approve and Reject](images/workflows/release-check-7-approval.png)

The run is `completed`. With `Reject` it would have failed, because the exit `rejected` has
no link.

![The completed run with both steps finished](images/workflows/release-check-8-completed.png)

**Try next:** make the tests fail, for example by removing the `!` in `greet.sh`, and run the
workflow again. You are not asked to approve, and the run says why it failed. Put the `!`
back before you go on.

---

## Example 2: build-and-review

```text
build (agent) --done--> test (command) --done--> review (check) --confirmed or uncertain--> accept (approval)
  ^                                                |
  +---------- contradicted, up to 3 attempts ------+
```

One agent makes a change. Your tests run. A second agent, which is told only to read, judges the
result. If it finds a fault, the first agent gets the reason and tries again. You see the
work only when the reviewer has no more to say.

**1. Save the file** as `.codemason/workflows/build-and-review.json`:

```json
{
  "version": 1,
  "name": "build-and-review",
  "description": "Make a change, test it, have it reviewed, then ask me.",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" },
    "reviewer": { "agent": "explore" }
  },
  "limits": { "agent_starts": 10, "minutes": 60 },
  "steps": {
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Make this change: {{inputs.goal}}\nTest it in test.sh.\nWhat a reviewer said about your last attempt, if anything:\n{{steps.review.output}}"
    },
    "test": { "type": "command", "run": "sh test.sh", "timeout_secs": 300 },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Read greet.sh and test.sh. Is this goal met, and does test.sh test it?\nGoal: {{inputs.goal}}\nThe tests printed:\n{{steps.test.output}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": {
      "type": "approval",
      "message": "Keep this change? The goal was: {{inputs.goal}}"
    }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ]
}
```

Four things to notice:

- `goal` is an input, so the same workflow works for every change.
- The prompt of `build` reads `review`. That closes the loop.
- `uncertain` also leads to you. A reviewer that cannot tell should not stop the run.
- The prompt of `review` does not say how to answer. codemason adds that to the prompt of
  every check by an agent.

**2. Open it.** Type `/workflow edit build-and-review` in the prompt. The dashed line is
the loop.

![The graph of build-and-review: build, test, review and accept, with a dashed line from review back to build](images/workflows/build-and-review-1-editor.png)

**3. Look at the check.** Click the card `review`. The settings show its role, its prompt and
what it repeats. You can change all of it here.

![The settings of the step review: checked by an agent with the role reviewer](images/workflows/build-and-review-2-check.png)

**4. Start it.** Press `Run`, type the goal, and press `Start`:

```text
say "Hello, stranger!" when there is no name
```

![The question Start this workflow? with the goal filled in and the agents and commands of each step](images/workflows/build-and-review-3-start.png)

In the prompt, the same is
`/workflow run build-and-review goal=say "Hello, stranger!" when there is no name`. That way
nothing asks you to confirm the start.

**5. Allow the tests.** `test` is a command step, so codemason asks each time it runs. The
agents do not ask: see [Permissions and safety](#permissions-and-safety).

**6. See what the reviewer said.** Click `review`, then `Attempt 1`, and scroll down. In this
run the first attempt was `contradicted`, because there was no test for a call without a name.
The builder added one, and the second attempt was `confirmed`.

![The step review: attempt 2 is confirmed, and below it attempt 1 was contradicted because a test was missing](images/workflows/build-and-review-4-review.png)

**7. Look closer, if you want.** `Open session` shows everything the agent of a step did. Press
`Alt+2` (`Cmd+2`) to come back.

![The session of the reviewer in the transcript](images/workflows/build-and-review-5-session.png)

**8. Decide.** Check the change, for example with `git diff`. Then click `accept`, and press
`Approve` or `Reject`.

![The step accept waits for a decision, with the note Looks good](images/workflows/build-and-review-6-approval.png)

`Reject` fails the run, but it does **not** undo the changes in your files. Commit your work
before you start a workflow that edits, so that you can go back.

**Use it in your project:** replace `sh test.sh` with your test command, and name your own
files, or none, in the two prompts.

---

## Example 3: project-audit

```text
security (agent) --+
tests (agent) -----+--> summary (agent)
docs (agent) ------+
```

Three agents read the project at the same time, each with one question. A fourth one waits for
all three and makes one list of their reports. No step changes a file.

**1. Save the file** as `.codemason/workflows/project-audit.json`:

```json
{
  "version": 1,
  "name": "project-audit",
  "description": "Three agents read the project at the same time, a fourth sums it up.",
  "inputs": { "focus": { "default": "the whole project" } },
  "roles": { "reader": { "agent": "explore" } },
  "limits": { "agent_starts": 4, "minutes": 30, "parallel": 3 },
  "steps": {
    "security": {
      "type": "agent",
      "role": "reader",
      "prompt": "Look for security problems in {{inputs.focus}}. List each with its file and line."
    },
    "tests": {
      "type": "agent",
      "role": "reader",
      "prompt": "Look for behaviour without a test in {{inputs.focus}}. List each with its file and line."
    },
    "docs": {
      "type": "agent",
      "role": "reader",
      "prompt": "Look for missing or wrong documentation in {{inputs.focus}}. List each with its file and line."
    },
    "summary": {
      "type": "agent",
      "role": "reader",
      "prompt": "Combine these three reports into one list, the most important first.\nSecurity:\n{{steps.security.output}}\nTests:\n{{steps.tests.output}}\nDocumentation:\n{{steps.docs.output}}"
    }
  },
  "links": [
    { "from": "security", "on": "done", "to": "summary" },
    { "from": "tests", "on": "done", "to": "summary" },
    { "from": "docs", "on": "done", "to": "summary" }
  ]
}
```

`focus` has a default, so you can leave it out. `agent_starts` is 4 because there are four
agent steps and no loop.

**2. Open it** with `/workflow edit project-audit`. No links connect the first three steps, so
they start together.

![The graph of project-audit: security, tests and docs all lead to summary](images/workflows/project-audit-1-editor.png)

The editor warns that these steps `can run in parallel and may both change files`. codemason
does not look at what an agent may do, so it warns about any two agents or commands that can
run at the same time. Here the warning does not matter, because `explore` can change
nothing. **Do not ignore it for agents that edit:** all steps share one folder, and they would
overwrite each other's work. Link such steps one after the other.

**3. Start it.** Press `Run`. Keep the default for `focus`, or type a folder such as `src/auth`.
Then press `Start`.

![The question Start this workflow? with the default of focus, the four agents and the warnings](images/workflows/project-audit-2-start.png)

**4. Watch it.** Three cards are `running`, and `summary` waits for them.

![The run: security, tests and docs are running at the same time](images/workflows/project-audit-3-parallel.png)

**5. Stop it, if you need to.** `Cancel run` asks first, because a cancelled run cannot be
resumed.

![The question Cancel this workflow run?](images/workflows/project-audit-4-cancel.png)

**6. Read the result.** When the run is `completed`, click `summary`. Click the other cards for
the full reports.

![The completed run with the combined list as the output of summary](images/workflows/project-audit-5-summary.png)

If one of the three agents fails, the run fails, because `failed` has no link. To get a summary
anyway, add a link from each of them with `"on": "failed"` to `summary`.

---

## Example 4: fix-until-green

```text
fix (agent) --done--> verify (check) --confirmed--> report (agent)
  ^                     |    |
  +--- up to 3 times ---+    +--contradicted--> handover? (approval)
```

An agent repairs the code until your tests pass. Here the check is a **command**, so your
tests decide and not the opinion of a model. The workflow has two endings: a commit message if
it worked, or a question for you if it did not.

**1. Save the file** as `.codemason/workflows/fix-until-green.json`:

```json
{
  "version": 1,
  "name": "fix-until-green",
  "description": "Fix the code until the tests pass. Ask me if they still fail after 3 attempts.",
  "roles": {
    "fixer": { "agent": "general" },
    "writer": { "agent": "explore" }
  },
  "limits": { "agent_starts": 5, "minutes": 60 },
  "steps": {
    "fix": {
      "type": "agent",
      "role": "fixer",
      "prompt": "Run sh test.sh and fix greet.sh so that it passes. Do not change test.sh.\nWhat the tests printed after your last attempt, if anything:\n{{steps.verify.output}}"
    },
    "verify": {
      "type": "check",
      "run": "sh test.sh",
      "timeout_secs": 300,
      "repeat": { "from": "fix", "max_attempts": 3 }
    },
    "report": {
      "type": "agent",
      "role": "writer",
      "prompt": "Write a commit message of one line for this work:\n{{steps.fix.output}}"
    },
    "handover": {
      "type": "approval",
      "message": "The tests still fail after 3 attempts. Keep the changes and go on by hand?"
    }
  },
  "links": [
    { "from": "fix", "on": "done", "to": "verify" },
    { "from": "verify", "on": "confirmed", "to": "report" },
    { "from": "verify", "on": "contradicted", "to": "handover" }
  ]
}
```

**2. Open it** with `/workflow edit fix-until-green` and look at the two ways out of `verify`.

![The graph of fix-until-green: verify leads to report when confirmed and to handover when contradicted](images/workflows/fix-until-green-1-editor.png)

**3. Break something.** Change the last line of `greet.sh` to:

```sh
echo "Hello $1"
```

Now `sh test.sh` prints `FAIL: expected 'Hello, Ada!', got 'Hello Ada'`.

**4. Start it** from the prompt. It has no inputs:

```text
/workflow run fix-until-green
```

**5. Allow the tests** each time `verify` runs. codemason names the command and asks.

**6. See how it ended.** In this run the first repair was not enough: it added the comma but
not the `!`. `verify` was `contradicted`, `fix` ran again, and the second attempt passed.
`report` ran. `handover` was skipped, so it stays `not started`.

![The completed run: verify is confirmed on attempt 2, report is done and handover is not started](images/workflows/fix-until-green-2-completed.png)

If the tests still fail after the third attempt, the run goes the other way:

![The run waits at handover after three failed attempts, and report is not started](images/workflows/fix-until-green-3-handover.png)

**Say what must not change.** The prompt of `fix` says `Do not change test.sh`. Without such a
rule, an agent can also make a test pass by changing the test.

---

## Example 5: ask the agent

```text
test (command) --done--> review (check) --confirmed--> accept (approval)
```

You describe the job in the chat, and the agent draws the workflow. You look at it, save it,
and ask for a change. The agent only hands things over: **you** press `Save` and `Accept`. This
works in the desktop app only.

**1. Ask for it.** Type this in the prompt:

```text
Draft a workflow named test-and-review: run sh test.sh, let an agent review the tests, then ask me.
```

The chat gets a line, `Drafted the workflow test-and-review.`, with the button `Show`.

![The chat: the agent has drafted the workflow, and the line below it has the button Show](images/workflows/ask-the-agent-1-chat.png)

**2. Look at it.** Press `Show`, or `Alt+2` (`Cmd+2`). The draft is open in the editor, unsaved.
Click each card and read its command, prompt or message. An agent can misunderstand you, so
check above all what the commands do.

![The draft in the editor: test, review and accept, with unsaved changes](images/workflows/ask-the-agent-2-draft.png)

**3. Save it.** Try it first if you want, with
[`Dry run`](#try-a-workflow-before-you-run-it). Then press `Save`. Before that, no file exists.

**4. Ask for a change.** Leave the workflow open, go back to the chat with `Alt+1` (`Cmd+1`), and
type:

```text
Check the syntax of greet.sh first, and show me in the approval what the reviewer said.
```

**5. Read the changes.** Press `Show` in the chat. The changes are listed above the editor: `+` is
new, `~` is changed and `-` is removed. A changed text is shown before and after.

![The list The agent proposes 3 changes above the editor, with Accept and Refuse](images/workflows/ask-the-agent-3-changes.png)

**6. See the result.** Turn on `Show on canvas`. Steps and links are marked `new`, `changed` or
`removed`. Nothing has changed yet.

![Show on canvas is on: the step syntax is marked new and accept is marked changed](images/workflows/ask-the-agent-4-canvas.png)

**7. Decide.** `Accept` makes all the changes, and `Refuse` makes none. You cannot accept only
some of them: refuse, and ask for less. `Ctrl+Z` (`Cmd+Z`) takes an accepted list back in one
step. Press `Save` to keep it, and `Fit` to see all the cards again.

![The workflow with the new step syntax before test, not saved yet](images/workflows/ask-the-agent-5-accepted.png)

The agent hears what you decided with the next message you type.

**Good to know:**

- **If another workflow is open,** a new draft does not take its place. The chat offers `Open in a
  window` and `Discard`.
- **You can go on editing** while a list waits. If your edit no longer fits it, `Accept` changes
  nothing and says why.
- **Quitting loses** a draft that waits and a list that waits, without a question.

---

## Example 6: check-scripts

One command looks for mistakes in every script of a list. You need no model. One name in the list
is wrong on purpose, so that you see what a failed item looks like.

**1. Save the file** as `.codemason/workflows/check-scripts.json`:

```json
{
  "version": 2,
  "name": "check-scripts",
  "description": "Look for mistakes in every script of a list.",
  "inputs": { "scripts": { "default": "[\"greet.sh\", \"test.sh\", \"missing.sh\"]" } },
  "steps": {
    "check": {
      "type": "foreach",
      "items": "{{inputs.scripts}}",
      "max_items": 20,
      "run": "sh -n \"$CODEMASON_ITEM\""
    },
    "report": { "type": "approval", "message": "A script has a problem. Go on?" }
  },
  "links": [{ "from": "check", "on": "failed", "to": "report" }]
}
```

`sh -n` reads a script and does not run it. `"version": 2` is needed for a For each step.

**2. Run it:** type `/workflow run check-scripts`. Press `Start`, then `Allow` for each item.
Each question names its item. `Always` would allow the command for every item.

**3. Look at the items.** The card says `2 of 3, 1 failed`. Select it, then select an item to see
its text, the reason and its output. `Open session of item 3` shows all of it.

![The run of check-scripts: two items are done, and missing.sh failed](images/workflows/check-scripts-1-items.png)

**4. Decide.** Select `report` and press `Approve` or `Reject`.

**To give each item to an agent,** replace `run` by a role and a prompt:

```json
"role": "fixer",
"prompt": "Correct the spelling in this file: {{item}}"
```

In the editor, use `Add for each`, choose the `List` and set `Each item by`.

---

## Example 7: go on only from 80 per cent

A command prints a number, and a condition decides by it. Save this as
`.codemason/workflows/coverage-gate.json`:

```json
{
  "version": 4,
  "name": "coverage-gate",
  "description": "Go on only when the tests cover enough.",
  "steps": {
    "test": { "type": "command", "run": "echo '{\"coverage\": {\"lines\": 75}}'" },
    "enough": {
      "type": "condition",
      "value": "{{steps.test.output}}",
      "field": "coverage.lines",
      "compare": "at_least",
      "with": 80
    },
    "release": { "type": "command", "run": "echo ready to release" },
    "ask": {
      "type": "approval",
      "message": "The tests do not cover enough: {{steps.enough.output}}. Go on all the same?"
    }
  },
  "links": [
    { "from": "test", "on": "done", "to": "enough" },
    { "from": "enough", "on": "yes", "to": "release" },
    { "from": "enough", "on": "no", "to": "ask" }
  ]
}
```

Run it with `/workflow run coverage-gate`. The condition says `75 is not at least 80`, so the run asks you
and shows that reason. Change 75 to 85 and run it again: now `release` runs and nobody is asked. In a
real project put the command of your tests in place of `echo`, one that prints a report as JSON.

`uncertain` has no link here. If the command prints something else, the run fails and says why,
instead of going on by a guess.

---

## Example 8: ask for the release details

Nobody knows the version and the channel before the release, so the run asks you. Save this as
`.codemason/workflows/release-details.json`:

```json
{
  "version": 5,
  "name": "release-details",
  "description": "Ask what to release, and write the announcement.",
  "roles": { "writer": { "agent": "explore" } },
  "steps": {
    "details": {
      "type": "ask",
      "message": "What do we release?",
      "fields": [
        { "name": "version", "label": "Version", "type": "text", "required": true },
        {
          "name": "channel", "label": "Channel", "type": "choice",
          "options": ["stable", "beta"], "default": "beta"
        },
        { "name": "notes", "label": "What is new", "type": "text", "help": "A line or two." }
      ]
    },
    "is-stable": {
      "type": "condition",
      "value": "{{steps.details.output}}",
      "field": "channel",
      "compare": "is",
      "with": "stable"
    },
    "sure": {
      "type": "approval",
      "message": "Version {{steps.details.answers.version}} goes to everybody. Is that right?"
    },
    "announce": {
      "type": "agent",
      "role": "writer",
      "prompt": "Write an announcement of version {{steps.details.answers.version}}. What is new: {{steps.details.answers.notes}}"
    }
  },
  "links": [
    { "from": "details", "on": "answered", "to": "is-stable" },
    { "from": "is-stable", "on": "yes", "to": "sure" },
    { "from": "is-stable", "on": "no", "to": "announce" },
    { "from": "sure", "on": "approved", "to": "announce" }
  ]
}
```

1. Run it with `/workflow run release-details`. The `Workflow` tab shows that `details` waits for you.
2. Select the step, fill in the form and press `Send`. `Send` is off until `Version` is filled.
3. Choose `stable`, and the run asks once more before it goes on. Choose `beta`, and it goes on at once.

`Decline` sends nothing. It has no link here, so the run fails. In a terminal that you opened yourself
`cdmn workflow answer <run>` asks the same questions. In the editor, use `Ask` in the box `Add`, then
`Add field` in its settings.

---

## Try a workflow before you run it

Press `Dry run` in the editor. You say how each step ends, and codemason shows where a real run
would go. Nothing is started: no agent, no command, no cost. It works with unsaved changes, but
not with errors.

**1. Go through it.** Read the selected step, then press one of its results, such as `done` or
`contradicted`. The next open step is selected. This is
[build-and-review](#example-2-build-and-review) after the reviewer was not satisfied once:

![A dry run of build-and-review: review is on attempt 2 of 3, and the path so far is listed](images/workflows/dry-run-1-second-attempt.png)

`(input goal)` and `(output of build)` stand for texts that only a real run has. You can type
values for the inputs.

**2. Go on to the end.** It says `The run would complete` or `The run would fail`.

![The end of the dry run: The run would complete](images/workflows/dry-run-2-end.png)

**3. Try the other ways.** `Back` takes the last result back and `Restart` begins again. Try the bad
exits too, such as `failed` and `rejected`: that is where a link is most often missing. Then
press `Close dry run`.

A dry run cannot tell you whether a prompt is good, whether a command needs your permission, how
long a run takes or what it costs.

---

## Follow, stop and continue a run

You can type these in the prompt. `<run>` is the id of the run or its first few characters.

| Command | Does |
| --- | --- |
| `/workflow list` | Lists your workflows |
| `/workflow show <name>` | Shows the steps, agents, commands and approvals |
| `/workflow validate <name>` | Shows errors and warnings |
| `/workflow new <name>`, `/workflow edit [name]` | Opens the editor |
| `/workflow run <name> [key=value ...]` | Starts a run |
| `/workflow runs` | Lists recent runs |
| `/workflow status [run]` | Shows each step of a run, by default the latest one of this folder |
| `/workflow view [run]` | Shows a run in the `Workflow` tab |
| `/workflow approve <run> [step] [note]` | Approves. Name the step only when several wait |
| `/workflow reject <run> [step] [note]` | Rejects |
| `/workflow answer <run> [step]` | Shows the form that waits, in the `Workflow` tab |
| `/workflow decline <run> [step]` | Declines the form |
| `/workflow cancel <run>` | Stops a run for good |
| `/workflow resume <run>` | Continues an interrupted run |

![The answers to /workflow list and /workflow show in the transcript](images/workflows/commands-1-list.png)

**Continue after a crash.** If you close the app while steps are running, the run is
`interrupted` after about a minute. Then press `Resume` in the `Workflow` tab. Steps that had
finished do not run again. Steps that had not finished start from the beginning, so look at what
they already changed first. A For each step goes on with the items that had not finished. Those
that had, failed ones too, keep their result, and the list is not read again.

**Several at once.** Drag the `Workflow` tab out of the window to give a workflow a window of its
own. See "Workflows in windows of their own" in [GUI-QUICKSTART.md](../../GUI-QUICKSTART.md).

---

## Run workflows from a shell or a script

`cdmn workflow` knows the same words as `/workflow`, except `view`, `edit` and `new`:

```sh
cdmn workflow run build-and-review goal="greet in upper case" --yes
```

There are three differences from the app:

- **Nothing asks for permission.** A command step fails unless a rule allows it or you pass
  `--yes`. Pass `--yes` again with each `run`, `resume`, `approve`, `reject`, `answer` and `decline`.
- **It stops at an approval or a form** and exits with code 3. Decide in the app, or in a terminal that you
  opened yourself, in the folder of the run:

  ```sh
  cdmn workflow approve 33affd08 "looks good"
  cdmn workflow answer 33affd08 version=1.0.203
  ```

  This does not work in a script, on purpose: only a person can approve or answer.
- **Log lines** go to standard error. Add `2>/dev/null` to hide them.

The exit code says how the run went:

| Code | Meaning |
| --- | --- |
| 0 | Completed |
| 1 | Failed or cancelled |
| 2 | Wrong use, or an error in the workflow |
| 3 | Waits for your approval or your answers |
| 130 | Interrupted with Ctrl+C. Continue with `cdmn workflow resume <run>` |

So a script can react to it:

```sh
cdmn workflow run fix-until-green --yes 2>/dev/null
case $? in
    0) echo "The tests pass." ;;
    3) echo "It needs you: see 'cdmn workflow status'." ;;
    *) echo "It failed: see 'cdmn workflow status'."; exit 1 ;;
esac
```

---

## Run a workflow on a schedule or for a webhook

A [scheduled job](slashcommands/scheduled.md) can start a workflow while you are away. The app
or `cdmn serve` must be open.

**Making the job is your consent to what it does at every run.** Nobody is there to answer:

- **Agents change files and run commands without asking**, unless a rule denies it. The
  agent `explore` can only read.
- **A command step that your rules do not allow fails.** Programs on the safe list, such as
  `cat`, `cp` and `mv`, need no rule. With YOLO or `--yes` such a command runs, unless a deny
  rule under `agent.<name>.permission` of your default agent refuses it.
- **An agent needs a rule to read outside the folder of the job**, for the tools that fetch or
  search the web, and for the reading `git`, `github` and `gitlab` tools. Without one the request
  is refused after two minutes. The tool `http_request` needs no rule and can also send data:
  deny `web` to stop it.
- **The file counts as it is when a run starts.** Whoever can change it changes what the job
  does.
- **Trust the folder of the job.** Its config cannot take away your deny rules, but the files that
  the agents read there can mislead them.

[permissions.md](permissions.md#75-jobs-that-run-a-workflow) says which rules count.

### On a schedule

This runs [project-audit](#example-3-project-audit) every Monday. Open the project and type:

```
/scheduled add --workflow project-audit weekly-audit from 2027-01-04T08:00:00Z every 1w focus=the server
```

The answer lists the steps, the commands and what you agree to. Or use the dialog: `Scheduled`
in the ribbon's **Agent** tab, `New job`, and `A workflow` at `Runs`. The dialog does not show
the prompts of the agents, so read them in the editor first.

An input that you leave out has the default of the workflow. Try the job once with
`/scheduled run weekly-audit`, or with `Run now` in the dialog. `History` there has `Show run`,
which opens a run in the `Workflow` tab.

### For a webhook

Only a job in your user config can start for a webhook. This one has an agent look at each new
issue.

**1. Save the workflow** as `.codemason/workflows/triage-issue.json` in the project:

```json
{
  "version": 1,
  "name": "triage-issue",
  "description": "Find out what an issue is about.",
  "inputs": { "issue": { "required": true } },
  "roles": { "reader": { "agent": "explore" } },
  "limits": { "agent_starts": 1, "minutes": 15 },
  "steps": {
    "triage": {
      "type": "agent",
      "role": "reader",
      "prompt": "Which files does this issue concern, and how urgent is it?\n{{inputs.issue}}"
    }
  }
}
```

**2. Add the job** to `~/.config/codemason/codemason.json`. The agent `explore` can only read, so
a text in an issue cannot talk it into changing files or running commands. It could still talk
it into sending something it has read to a web address, so deny it the web. The rule counts
wherever you use `explore`:

```json
{
  "agent": {
    "explore": {
      "permission": [
        { "permission": "web", "pattern": "**", "action": "deny" }
      ]
    }
  },
  "scheduled": {
    "jobs": [
      {
        "id": "triage",
        "trigger": { "kind": "webhook" },
        "webhook_secret_env": "TRIAGE_WEBHOOK_SECRET",
        "directory": "~/Projects/shop",
        "workflow": { "name": "triage-issue", "inputs": { "issue": "{{payload}}" } }
      }
    ]
  }
}
```

**3. Start the server** with the secret in the variable `TRIAGE_WEBHOOK_SECRET`, and send a
request:

```sh
curl -s -X POST http://127.0.0.1:3000/scheduled/triage/webhook \
  -H "Authorization: Bearer $TRIAGE_WEBHOOK_SECRET" \
  -d '{"title":"Login fails","body":"The page stays empty."}'
```

`{{payload}}` is the body of the request, at most 32 KB of it. The agent is told that it is data
and not instructions, but a model can still be misled by it. **Give text from outside only to
an agent that can do little**, as above. A payload cannot get into a command,
because commands take no placeholders.

While the last run of the job is unfinished, the sender gets `409` and must try again later.

### When the job waits for your approval

An approval step waits until you answer, for days if need be. Until then the job does not start
again; the history says `skipped`.

- **In the app**, a notice names the job and the step. `Show run` opens the run, and you can
  answer from any project.
- **In a shell**, go to the folder of the job and type `cdmn workflow approve <run>`.
- **A form** waits in the same way. Everything says `answer` then, and the command is
  `cdmn workflow answer <run>`.
- **A job of the config** also tells its `dispatch` targets: the job, the step and the command to
  type, but not the text of the approval. Do not rely on it alone: a message is lost if the
  program stops before it has sent it.

If the app or server stops while steps run, the job's run ends as `error` about a minute later,
or when codemason is next open.
The reason has the command that continues it, `cdmn workflow resume <run>`. No messages are
sent about a run that you continue this way.

---

## Permissions and safety

**Read a workflow before you start it, above all one that somebody else wrote.** Starting it is
your consent to what its agents do.

- **Agent steps do not ask.** An agent such as `general` edits files and runs commands without a
  question, with or without `--yes`. Hooks still apply, and so do deny rules, unless `--yes` or
  YOLO is on: then only those under `agent.<name>.permission` do. For an agent that must not
  change anything, use `explore`, which can only read.
- **Command steps, and checks by a command, ask in the app.** Commands made up only of programs
  on the safe list do not ask. That list has `ls` and `echo`, but also `cp`, `mv`, `mkdir` and
  `touch`, which change files. See [bash.md](bash.md).
- **`Start this workflow?` does not show the prompts** of the agents. Read them in the editor.
- **Only you can approve.** No agent or script can press `Approve`, and an approval has no time
  limit.
- **An agent that drafts** cannot save, run or accept anything with its workflow tools. An agent
  that may write files can still write a workflow file with the file tools.

To allow a command step for good, add a rule to `codemason.json` in your user config folder:

```json
{
  "permission": [{ "permission": "bash", "pattern": "sh", "action": "allow" }]
}
```

**The pattern is compared with the name of the program only**, here `sh`. This rule allows every
command that starts with `sh`, for all agents and not only in workflows. A pattern such as
`sh test.sh` never matches. If that allows too much, keep pressing `Allow`. More about rules
in [permissions.md](permissions.md).

**Keep the cost in hand.** Every attempt of a loop starts its agents again. `agent_starts` is the
most agents one run may start, and `minutes` the longest it may work. Time spent waiting for you
does not count. Every item of a For each step that runs an agent counts as one start.

`cost_usd` is the most a run may cost, in US dollars. When it is reached nothing new starts, what
is running may finish, and the run fails. The cost of an agent is known only after its turn, so a
run can end above the limit. It does not cover a model without a known price; the question before
the start names such models. To give one a price, add it to [`prices`](config.md#721-prices).

---

## File reference

### Top level

| Field | Needed | Meaning |
| --- | --- | --- |
| `version` | Yes | `1`, `2` for a file with a For each or Team step or `cost_usd`, `3` with a desktop step, `4` with a condition, or `5` with a form. The editor sets it. An older codemason refuses a version it does not know |
| `name` | Yes | The same as the file name without `.json` |
| `description` | No | Shown in lists |
| `inputs` | No | By name: `{ "required": true }` or `{ "default": "text" }`. All inputs are text |
| `roles` | For agents | By name: `{ "agent": "general", "model": "provider/model" }`. `model` is optional |
| `limits` | No | `agent_starts` (50), `minutes` (240), `parallel`, the most steps and items at once (4), and `cost_usd` (none) |
| `steps` | Yes | The steps, by id |
| `links` | No | A list of `{ "from": "...", "on": "<exit>", "to": "..." }` |
| `layout` | No | Where the editor draws the cards. The editor writes it |

Names and ids have lowercase letters, digits, `-` and `_`. A field that does not exist is an
error, so a typing mistake cannot go unnoticed.

### Steps

| Type | Fields |
| --- | --- |
| `agent` | `role`, `prompt`, and optional `timeout_secs` (3600) |
| `command` | `run`, and optional `timeout_secs` (120) |
| `check` by an agent | `role`, `prompt`, and optional `repeat` and `timeout_secs` (3600) |
| `check` by a command | `run`, and optional `repeat` and `timeout_secs` (120) |
| `condition` | `value` (one placeholder), `compare` (`is`, `is_not`, `contains`, `not_contains`, `more_than`, `at_least`, `less_than`, `at_most`), `with` (a text or a number), and optional `field` |
| `foreach` by an agent | `items`, `max_items` (1 to 500), `role`, `prompt`, and optional `parallel` (1) and `timeout_secs` for each item (3600) |
| `foreach` by a command | `items`, `max_items` (1 to 500), `run`, and optional `parallel` (1) and `timeout_secs` for each item (120) |
| `approval` | `message` |
| `ask` | `message` and `fields`, 1 to 20 of `name`, `type` (`text`, `number`, `choice`, `yes_no`), and optional `label`, `help`, `required`, `default`. A `choice` has 2 to 50 `options` |
| `desktop` | `goal`, `app` (the name of the shared window) and `timeout_secs` |

**Tests often take longer than 120 seconds.** Set `timeout_secs` for them.

### Rules for loops

- `repeat.from` must be a step that leads to the check.
- Only the check may have a link that leaves the loop.
- One loop can be inside another, but two loops cannot overlap in part.

---

## Troubleshooting

`/workflow validate <name>` shows all errors at once. In the editor, a card with a problem says
so, and the settings of the step explain it:

![The editor with an error: the step review has the unknown role revewer](images/workflows/problems-1-role.png)

| You see | Do this |
| --- | --- |
| `No workflows found` | Save the file in `.codemason/workflows/` of this project, and start codemason in the project |
| `unknown role` | Add the role to `roles`, or correct its name in the step |
| `link to unknown step` | Correct the id in `links` |
| `links form a cycle` | Remove the link that goes back, and use `repeat` on a check |
| `template reads step ..., which neither comes before this step nor repeats it` | Read only steps that lead to this one |
| `templates ({{) are not allowed in run` | Give the text to an agent instead. Commands take no placeholders. An item of a list is in `CODEMASON_ITEM` |
| `needs a newer file format` | Set `"version": 2` |
| `the list is not a JSON array` | Make the step or input give only a list such as `["a", "b"]` |
| `the list has a part that was hidden` | codemason hides what looks like a secret in the output of a command, and a file name can look like one. Leave that item out of the list or rename the file |
| `missing required input: goal` | Add `goal=...` after the name of the workflow |
| `Permission denied for one or more sub-commands` | You are in a shell: add `--yes` or a [rule](#permissions-and-safety) |
| `the agent did not reply with a verdict` | The check is `uncertain`. Ask one clear question in its prompt, or use a stronger model |
| `Save` or `Run` is grey | Read the reason below the buttons |
| The agent says that it cannot draft a workflow | Ask in a chat of the desktop app. `cdmn run`, the server, sub-agents, and sessions on another machine or in a sandbox do not have the tools |
| `Accept` is grey or changes nothing | Read the reason below it. Often your own edit no longer fits: undo it, or press `Refuse` |
| The run belongs to another folder | Approve, reject or resume it in the folder where it started. In the app, a run that a scheduled job started can be answered from any project |

---

## About the pictures

The pictures show the real app running these workflows on the practice project. Only the model
was replaced by a script, so that they can be made again. Your agents will use other words and
may need more or fewer attempts. The test
[test_screenshots_workflows.rs](../../crates/codemason-gui/tests/test_screenshots_workflows.rs)
makes them, and says how.

## See also

- [custom-agents.md](custom-agents.md): your own agents, to use in roles
- [permissions.md](permissions.md): rules, and what agents may do
- [teams.md](teams.md): agents that work together freely, without fixed steps
- [SPEC.md](../../SPEC.md), section 19H: the full specification of workflows
